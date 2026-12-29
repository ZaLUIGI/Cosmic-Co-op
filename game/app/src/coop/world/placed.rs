//! The actors the stage's placement files make that the players share. Each gets an id that every player's copy of the stage works
//! out alike, from the placement entry that made it: a hash of the entry's bytes, and how many times that entry came up before in
//! this scene (a zone placed twice).

use crate::region::span;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use sb4_runtime::{Cpu, Mem};

use super::bosses;
use super::poses::Drive;
use super::with;
use crate::coop::puppet::{is_ram, read_string};

unsafe extern "Rust" {
    /// `MR::initialize(actor, iter)`: sets up an actor from its placement entry, before its own init.
    safe fn orig_fn_8004ab70(c: &mut Cpu);
    /// `KeySwitch::KeySwitch(this, name)`.
    safe fn orig_fn_802bdd50(c: &mut Cpu);
    /// `Jugem::init(this, iter)`, which does not go through `MR::initialize`.
    safe fn orig_fn_8019b100(c: &mut Cpu);
    /// `MR::initChildObj(parent, iter, index)`.
    safe fn orig_fn_80057b40(c: &mut Cpu);
    /// `LiveActor::LiveActor(this, name)`.
    safe fn orig_fn_80237320(c: &mut Cpu);
    /// `TubeSliderCoinCreator::init(this, iter)`, which does not go through `MR::initialize` either.
    safe fn orig_fn_8044e680(c: &mut Cpu);
    /// `Coin::Coin(this, name)`.
    safe fn orig_fn_8028bc70(c: &mut Cpu);
}

/// What a placed actor's being defeated or taken does for the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Defeated, and comes back for everyone when it respawns.
    Enemy,
    /// Taken, broken or opened.
    Item,
    /// A star chip: got, so its group counts it.
    Chip,
    /// The holder of the Silver Stars: each rescued is rescued for everyone.
    Stray,
    /// A launcher: not shared itself, its shots are.
    Launcher,
    /// What makes a group of enemies as it is set up: not shared itself, they are.
    Group,
    /// An actor a launcher fires from its own set.
    Shot,
    /// An actor another throws from a placed set, an enemy once it lands (a Lakitu's Spiny).
    Thrown,
    /// What a boss throws or calls up: its leader's game runs it, or that of the player who hit it last.
    Minion,
    /// A Gourmet Luma: what it is fed counts for everyone.
    Fed,
    /// A flip panel: which side is up is shared.
    Panel,
    /// A block that a ground pound moves: which step of its way it is at is shared.
    Block,
    /// A great cube that rolls along a rail: each game rolls its own, and they land together.
    Cube,
    /// An object that breaks and stays broken, or comes back whole: told by its nerve.
    Breakable,
    /// What makes coins as it is set up, a circle, a rail or a slide: not shared itself, its coins are.
    CoinMaker,
    /// One of those coins, told by its taking: it can run out of time and come back.
    Coin,
    /// A Luma that eats coins and becomes a planet.
    Luma,
    /// Known by its id only.
    Marker,
}

/// A placed actor the players share.
pub struct Tracked {
    pub id: u32,
    pub name: String,
    pub kind: Kind,
    /// A flip panel's side, a block's step, or whether an object is broken, as last seen or applied.
    pub side: u8,
    /// Frames in which a flip panel's or an actor's changes are not told: one applied from another player settles. For a block, those
    /// since this player moved it.
    pub quiet: u8,
    /// The dead flag as last seen here: `DEAD_UNSEEN` before it is looked at.
    pub dead: u8,
    /// Who drives a moving enemy or shot, and what it is shown as.
    pub drive: Drive,
    /// Where another player's cube landed last.
    pub landing: Option<super::cubes::Landing>,
}

impl Tracked {
    pub fn new(id: u32, name: &str, kind: Kind) -> Tracked {
        Tracked { id, name: name.into(), kind, side: SIDE_UNKNOWN, quiet: 0, dead: DEAD_UNSEEN, drive: Drive::default(), landing: None }
    }
}

pub const DEAD_UNSEEN: u8 = 0xFF;

/// What a flip panel's side is before it is looked at, and when it is neither.
pub const SIDE_UNKNOWN: u8 = 0xFF;

/// The stage's placed actors that are shared.
#[derive(Default)]
pub struct Placed {
    /// By the actor's address.
    pub actors: HashMap<u32, Tracked>,
    by_id: HashMap<u32, u32>,
    /// A placement entry's hash, and how many times it was seen this scene.
    seen: HashMap<u32, u32>,
    /// The id of the actor being set up now: a key it makes belongs to it.
    pub(super) owner: u32,
    /// A launcher being set up now: the actors made meanwhile are its shots.
    launcher: u32,
    launcher_id: u32,
    shots: Vec<u32>,
    /// The id of a coin maker being set up now, and the coins made meanwhile.
    coin_maker: u32,
    coins: Vec<u32>,
}

/// The launcher being set up, for the hook on every actor made.
static LAUNCHER: AtomicU32 = AtomicU32::new(0);

impl Placed {
    /// The address of the actor with this id.
    pub fn actor(&self, id: u32) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    pub(super) fn track(&mut self, actor: u32, id: u32, name: &str, kind: Kind) {
        if self.by_id.contains_key(&id) {
            eprintln!("[coop] two placed actors with one id ({name}): the second is not shared");
            return;
        }
        self.actors.insert(actor, Tracked::new(id, name, kind));
        self.by_id.insert(id, actor);
    }

    /// The set-up of an actor is over: the actors a launcher made meanwhile are its shots, a group's are enemies, each with an id from
    /// its maker's and its order, and a key made later is not this actor's.
    fn after_initialize(&mut self) {
        let (launcher, kind) = match self.actors.get(&self.launcher) {
            Some(t) if t.kind == Kind::Group => (t.name.clone(), Kind::Enemy),
            Some(t) => (format!("{} shot", t.name), Kind::Shot),
            None => ("shot".to_string(), Kind::Shot),
        };
        for (i, shot) in std::mem::take(&mut self.shots).into_iter().enumerate() {
            let id = made_id(self.launcher_id, i);
            self.track(shot, id, &format!("{launcher} {i}"), kind);
        }
        for (i, coin) in std::mem::take(&mut self.coins).into_iter().enumerate() {
            self.track(coin, made_id(self.coin_maker, i), "coin of a set", Kind::Coin);
        }
        self.launcher = 0;
        self.coin_maker = 0;
        self.owner = 0;
        LAUNCHER.store(0, Ordering::Release);
    }
}

/// The placed actors by their names in the placement files, from `sync_actors.txt`.
fn kinds() -> &'static HashMap<&'static str, Kind> {
    static KINDS: OnceLock<HashMap<&'static str, Kind>> = OnceLock::new();
    KINDS.get_or_init(|| parse_kinds(include_str!("sync_actors.txt")))
}

fn parse_kinds(text: &'static str) -> HashMap<&'static str, Kind> {
    let mut kinds = HashMap::new();
    let mut section = Kind::Enemy;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        section = match line {
            "[items]" => Kind::Item,
            "[chips]" => Kind::Chip,
            "[silver stars]" => Kind::Stray,
            "[enemies]" => Kind::Enemy,
            "[groups]" => Kind::Group,
            "[projectiles]" => Kind::Launcher,
            "[thrown]" => Kind::Thrown,
            "[panels]" => Kind::Panel,
            "[blocks]" => Kind::Block,
            "[cubes]" => Kind::Cube,
            "[breakable]" => Kind::Breakable,
            "[fed]" => Kind::Fed,
            "[coin sets]" => Kind::CoinMaker,
            "[coin lumas]" => Kind::Luma,
            "[markers]" => Kind::Marker,
            name => {
                kinds.insert(name, section);
                continue;
            }
        };
    }
    kinds
}

/// A field's name as `JMapInfo` looks it up.
fn field_hash(name: &str) -> u32 {
    name.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)))
}

/// The most fields and the biggest entry a placement table may have.
const MOST_FIELDS: u32 = 256;
const MOST_ENTRY_SIZE: u32 = 0x1000;
/// `JMapData`: the entry count, field count, where the entries start and their size; then each field's 12 bytes.
const DATA_FIELDS: u32 = 4;
const DATA_ENTRIES_AT: u32 = 8;
const DATA_ENTRY_SIZE: u32 = 12;
const DATA_FIELD_LIST: u32 = 16;
const FIELD_SIZE: u32 = 12;
/// A field's offset in an entry (u16), and its type (u8).
const FIELD_OFFSET: u32 = 8;
const FIELD_TYPE: u32 = 11;
const TYPE_INLINE_STRING: u8 = 0;
const TYPE_STRING: u8 = 6;
const MOST_NAME: u32 = 47;

/// One entry of a placement file, as the iterator `{JMapInfo*, index}` points to it.
pub struct Entry {
    data: u32,
    fields: u32,
    entry: u32,
    size: u32,
    /// The strings that follow the entries.
    strings: u32,
}

impl Entry {
    pub fn of(mem: Mem, iter: u32) -> Option<Entry> {
        if !is_ram(iter, 8) {
            return None;
        }
        let info = mem.r32(iter);
        let index = mem.r32(iter + 4);
        if !is_ram(info, 4) {
            return None;
        }
        let data = mem.r32(info);
        if !is_ram(data, DATA_FIELD_LIST) {
            return None;
        }
        let (entries, fields, first, size) =
            (mem.r32(data), mem.r32(data + DATA_FIELDS), mem.r32(data + DATA_ENTRIES_AT), mem.r32(data + DATA_ENTRY_SIZE));
        if index >= entries || fields > MOST_FIELDS || size > MOST_ENTRY_SIZE {
            return None;
        }
        let entry = data.wrapping_add(first).wrapping_add(index.wrapping_mul(size));
        let strings = data.wrapping_add(first).wrapping_add(entries.wrapping_mul(size));
        is_ram(entry, size).then_some(Entry { data, fields, entry, size, strings })
    }

    /// The offset in the entry and the type of the field with this hash.
    fn field(&self, mem: Mem, hash: u32) -> Option<(u32, u8)> {
        (0..self.fields)
            .map(|i| self.data + DATA_FIELD_LIST + i * FIELD_SIZE)
            .find(|&f| mem.r32(f) == hash)
            .map(|f| (u32::from(mem.r16(f + FIELD_OFFSET)), mem.r8(f + FIELD_TYPE)))
    }

    pub fn name(&self, mem: Mem) -> String {
        match self.field(mem, field_hash("name")) {
            Some((at, TYPE_STRING)) => read_string(mem, self.strings + mem.r32(self.entry + at), MOST_NAME),
            Some((at, TYPE_INLINE_STRING)) => read_string(mem, self.entry + at, 31),
            _ => String::new(),
        }
    }

    /// A whole-number field.
    pub fn int(&self, mem: Mem, name: &str) -> Option<i32> {
        let (at, _) = self.field(mem, field_hash(name))?;
        Some(mem.r32(self.entry + at) as i32)
    }

    /// A hash of the entry's bytes, the same on every copy of the stage.
    fn hash(&self, mem: Mem) -> u32 {
        (0..self.size).fold(0x811C_9DC5u32, |h, i| (h ^ u32::from(mem.r8(self.entry + i))).wrapping_mul(0x0100_0193))
    }
}

/// The id of the `seen`th actor placed by an entry with this hash.
fn placed_id(hash: u32, seen: u32) -> u32 {
    (hash ^ seen.wrapping_mul(0x9E37_79B1)) | 1
}

/// The id of the `i`th actor that the one with the id `maker` made.
pub(super) fn made_id(maker: u32, i: usize) -> u32 {
    (maker ^ (i as u32 + 1).wrapping_mul(0x85EB_CA6B)) | 1
}

/// Gives the actor being set up an id when it is one of those shared, and gives back it has.
fn note_placed(mem: Mem, actor: u32, iter: u32) -> bool {
    // A key made after this one's set-up, or after another actor's, is not the last actor's.
    with(|w| w.placed.owner = 0);
    let Some(entry) = Entry::of(mem, iter) else { return false };
    let name = entry.name(mem);
    if let Some(config) = bosses::table::named(&name) {
        let hash = entry.hash(mem);
        with(|w| {
            let seen = w.placed.seen.entry(hash).or_insert(0);
            let id = placed_id(hash, *seen);
            *seen += 1;
            bosses::register(w, actor, id, config);
        });
        return false;
    }
    let Some(&kind) = kinds().get(name.as_str()) else { return false };
    let hash = entry.hash(mem);
    with(|w| {
        let placed = &mut w.placed;
        if placed.actors.contains_key(&actor) {
            return false;
        }
        let seen = placed.seen.entry(hash).or_insert(0);
        let id = placed_id(hash, *seen);
        *seen += 1;
        if kind == Kind::Stray {
            return false;
        }
        placed.owner = id;
        placed.track(actor, id, &name, kind);
        if matches!(kind, Kind::Launcher | Kind::Group) {
            (placed.launcher, placed.launcher_id) = (actor, id);
            placed.shots.clear();
            LAUNCHER.store(actor, Ordering::Release);
        }
        if kind == Kind::CoinMaker {
            placed.coin_maker = id;
            placed.coins.clear();
        }
        true
    })
}

#[unsafe(no_mangle)]
pub fn hle_world_placed(c: &mut Cpu) {
    let active = super::is_shared();
    if active {
        note_placed(c.mem, c.r[3], c.r[4]);
    }
    orig_fn_8004ab70(c);
    if active {
        with(|w| w.placed.after_initialize());
    }
}

/// A Lakitu's init does not go through `MR::initialize`: it gets its id the same way.
#[unsafe(no_mangle)]
pub fn hle_world_jugem(c: &mut Cpu) {
    if super::is_shared() {
        note_placed(c.mem, c.r[3], c.r[4]);
    }
    orig_fn_8019b100(c);
}

/// The coins of a slide, made row by row.
#[unsafe(no_mangle)]
pub fn hle_world_slide_coins(c: &mut Cpu) {
    let shared = super::is_shared();
    if shared {
        note_placed(c.mem, c.r[3], c.r[4]);
    }
    orig_fn_8044e680(c);
    if shared {
        with(|w| w.placed.after_initialize());
    }
}

/// Every actor made while a launcher is set up, but the launcher, is one of its shots.
#[unsafe(no_mangle)]
pub fn hle_world_actor_made(c: &mut Cpu) {
    let launcher = LAUNCHER.load(Ordering::Acquire);
    if launcher != 0 && c.r[3] != launcher {
        with(|w| w.placed.shots.push(c.r[3]));
    }
    orig_fn_80237320(c);
}

/// Every coin made while a coin maker is set up is one of its own.
#[unsafe(no_mangle)]
pub fn hle_world_coin_made(c: &mut Cpu) {
    if super::is_shared() {
        with(|w| {
            if w.placed.coin_maker != 0 {
                w.placed.coins.push(c.r[3]);
            }
        });
    }
    orig_fn_8028bc70(c);
}

/// A Silver Star a placed holder makes, with an id from the holder's entry and its index there.
#[unsafe(no_mangle)]
pub fn hle_world_stray_child(c: &mut Cpu) {
    if super::is_shared() {
        note_stray(c.mem, c.r[3], c.r[4], c.r[5]);
    }
    orig_fn_80057b40(c);
}

fn note_stray(mem: Mem, child: u32, iter: u32, index: u32) {
    let Some(entry) = Entry::of(mem, iter) else { return };
    let name = entry.name(mem);
    if kinds().get(name.as_str()) != Some(&Kind::Stray) {
        return;
    }
    let hash = entry.hash(mem);
    with(|w| {
        let seen = w.placed.seen.get(&hash).copied().unwrap_or(0);
        let id = (hash ^ seen.wrapping_mul(0x9E37_79B1) ^ index.wrapping_add(1).wrapping_mul(0x85EB_CA6B)) | 1;
        w.placed.track(child, id, "SilverStar", Kind::Stray);
    });
}

/// Where the stage's own factory makes a key switch.
const KEY_FACTORY: Range<u32> = span(0x8034_21D0..0x8034_2210);

/// A key an enemy makes while it is set up (not one the stage places): shared too, with an id from the enemy's.
#[unsafe(no_mangle)]
pub fn hle_world_key_switch(c: &mut Cpu) {
    if super::is_shared() && !KEY_FACTORY.contains(&c.lr) {
        let key = c.r[3];
        with(|w| match w.placed.owner {
            0 => {}
            owner => w.placed.track(key, (owner ^ 0x4B65_7953) | 1, "KeySwitch", Kind::Item),
        });
    }
    orig_fn_802bdd50(c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_come_with_what_is_done_to_them() {
        let kinds = parse_kinds("# a comment\n[items]\nCoin # taken\n\n[enemies]\nKuribo\r\n[panels]\nFlipPanel\n");
        assert_eq!(kinds.len(), 3);
        assert_eq!(kinds["Coin"], Kind::Item);
        assert_eq!(kinds["Kuribo"], Kind::Enemy);
        assert_eq!(kinds["FlipPanel"], Kind::Panel);
    }

    #[test]
    fn the_shipped_list_knows_its_sections() {
        let kinds = kinds();
        assert_eq!(kinds["Coin"], Kind::Item);
        assert_eq!(kinds["YellowChip"], Kind::Chip);
        assert_eq!(kinds["CollectTico"], Kind::Stray);
        assert_eq!(kinds["Kuribo"], Kind::Enemy);
        assert_eq!(kinds["HomingKiller"], Kind::Launcher);
        assert_eq!(kinds["Togezo"], Kind::Thrown);
        assert_eq!(kinds["BreakableCage"], Kind::Breakable);
        assert_eq!(kinds["FlipPanel"], Kind::Panel);
        assert_eq!(kinds["FlipPanelReverse"], Kind::Panel);
        assert_eq!(kinds["HipDropMoveBlockHShape"], Kind::Block);
        assert_eq!(kinds["Onimasu"], Kind::Cube);
        assert_eq!(kinds["TicoFatStarPiece"], Kind::Fed);
        assert_eq!(kinds["TicoFatCoin"], Kind::Luma);
        assert_eq!(kinds["PurpleRailCoin"], Kind::CoinMaker);
        assert_eq!(kinds["RestartObj"], Kind::Marker);
        assert!(!kinds.contains_key("Mario"));
    }

    #[test]
    fn a_launchers_shots_get_ids_from_its_own_and_their_order() {
        let mut placed = Placed::default();
        placed.track(100, 0x1001, "HomingKiller", Kind::Launcher);
        (placed.launcher, placed.launcher_id, placed.owner) = (100, 0x1001, 0x1001);
        placed.shots = vec![200, 300];
        placed.after_initialize();
        let (first, second) = (placed.actors[&200].id, placed.actors[&300].id);
        assert_ne!(first, second);
        assert!(first & 1 == 1 && second & 1 == 1);
        assert_eq!(placed.actors[&200].name, "HomingKiller shot 0");
        assert_eq!(placed.actors[&300].kind, Kind::Shot);
        assert_eq!((placed.owner, placed.launcher, placed.shots.len()), (0, 0, 0));
    }

    #[test]
    fn what_a_group_makes_are_enemies() {
        let mut placed = Placed::default();
        placed.track(100, 0x1001, "TereboGroup", Kind::Group);
        (placed.launcher, placed.launcher_id, placed.shots) = (100, 0x1001, vec![200]);
        placed.after_initialize();
        assert_eq!(placed.actors[&200].kind, Kind::Enemy);
        assert_eq!(placed.actors[&200].name, "TereboGroup 0");
    }

    #[test]
    fn the_coins_of_a_set_get_ids_from_its_own_and_their_order() {
        let mut placed = Placed::default();
        (placed.coin_maker, placed.coins) = (0x1001, vec![200, 300]);
        placed.after_initialize();
        assert_ne!(placed.actors[&200].id, placed.actors[&300].id);
        assert_eq!(placed.actors[&300].kind, Kind::Coin);
        assert_eq!((placed.coin_maker, placed.coins.len()), (0, 0));
    }

    #[test]
    fn a_field_is_found_by_the_hash_the_game_uses() {
        assert_eq!(field_hash("name"), 3_373_707);
        assert_eq!(field_hash(""), 0);
    }

    #[test]
    fn an_entry_placed_again_gets_another_id_and_none_is_zero() {
        let first = placed_id(0xABCD_1234, 0);
        let again = placed_id(0xABCD_1234, 1);
        assert_ne!(first, again);
        assert!(first & 1 == 1 && again & 1 == 1);
        assert_eq!(first, placed_id(0xABCD_1234, 0));
    }
}
