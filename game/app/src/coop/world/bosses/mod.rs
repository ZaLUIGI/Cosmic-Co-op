//! The bosses of the stages. One player's game leads (see [`lead`]): it runs the bosses and tells what each is doing, and the
//! others' bosses follow it. A guest's hit on a boss goes to the leader, who replays it, or, for a boss whose hits its guests decide
//! themselves, applies what the guest's own game decided. `sync_bosses.txt` says which bosses there are and where their state is.

mod aim;
mod hits;
mod run;
mod scenes;
mod state;
pub(super) mod table;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use sb4_runtime::{Cpu, Mem};

use self::table::Config;
use super::events::{BOSS_AWAITED, BOSS_DEAD, BOSS_HIDDEN};
use super::events::{MOST_NERVES, WorldEvent};
use super::poses::Filter;
use super::placed::{self, Kind};
use super::{actor, lead, send, while_applying, with};
use crate::coop::puppet::{call, is_ram};
use crate::talk;

pub(super) use hits::{Begin, begin_message, end_message, refuses_nerve};

unsafe extern "Rust" {
    /// `operator new(size)`, from the current heap.
    safe fn fn_80501850(c: &mut Cpu);
}

/// A boss's stage switch control (`LiveActor::mStageSwitchCtrl`), and in it the switch that starts the boss and the one it appears on.
const SWITCH_CONTROL: u32 = 0x84;
const START_SWITCHES: [u32; 2] = [0, 8];
/// A switch's ids hold the id, then the zone; and its info has the byte that says it is global.
const ID_ZONE: u32 = 4;
const INFO_GLOBAL: u32 = 4;
/// What the leader's boss tells again: a move every this many frames.
const MOVE_EVERY: u32 = 3;
/// A leader who told of no boss for this many frames stands still (a power-up's message, the pause menu): another player's game takes the
/// bosses. The next id waits a little longer, so that one does.
const SILENT_FRAMES: u64 = 30;
const SILENT_STEP: u64 = 20;

/// The bosses' actors, the actors a hit on a boss reaches first, and the spines that change nerve only as the leader's boss does:
/// what the hooks that run for every actor ask before they take a lock.
pub(super) static OBJECTS: Filter = Filter::new();
pub(super) static HIT_ACTORS: Filter = Filter::new();
pub(super) static SPINES: Filter = Filter::new();
/// How many bosses this scene placed.
static PRESENT: AtomicUsize = AtomicUsize::new(0);
/// A little guest memory the answers about the player are made in: it must outlive the call that returns it.
static BLOCK: AtomicU32 = AtomicU32::new(0);
const BLOCK_SIZE: u32 = aim::BLOCK_SIZE;

/// What the leader last told of a boss: its nerves, the parts that are down and its flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Told {
    nerves: Vec<u32>,
    parts: u32,
    flags: u8,
}

/// What the leader says its boss is like.
pub(super) struct Want {
    pub nerves: Vec<u32>,
    pub parts: u32,
    pub hidden: bool,
    pub dead: bool,
    pub awaited: bool,
}

/// Where the leader's boss is: the words of its last move, how fast it moved between the last two (units a frame) and when.
pub(super) struct Target {
    pub words: Vec<u32>,
    pub velocity: [f32; 3],
    pub at: u64,
}

/// One spine's last nerves: the one it runs, the one before, since when, and the last four it left with when it left them. A hit decided
/// a moment ago, on a nerve the boss has left since, still lands.
#[derive(Clone, Copy, Default)]
pub(super) struct Past {
    pub now: u32,
    pub before: u32,
    pub since: u64,
    pub left: [(u32, u64); 4],
}

pub(super) struct Boss {
    pub id: u32,
    pub config: &'static Config,
    /// Its nerves when first looked at: a boss whose nerves still are these has not started.
    pub first_nerves: Vec<u32>,
    /// The player it goes for.
    aim: aim::Aim,
    pub aim_since: u32,
    // As the leader's.
    pub told: Option<Told>,
    pub moved_dead: bool,
    pub unclipped: bool,
    pub past: Vec<Past>,
    // As a follower of the leader's.
    pub want: Option<Want>,
    pub target: Option<Target>,
    /// Where it is shown, eased towards the leader's.
    pub shown: Option<[f32; 3]>,
    /// The frames left in which its own code may still run as in a scene.
    pub after_scene: u8,
    /// Since when it is in a scene, and its animation's frame then (the wait for the end of a scene's action).
    pub scene_since: u64,
    pub scene_frame: u32,
    /// The scenes a hit of this player asked for, which are followed from the leader's.
    pub learned: Vec<u32>,
    /// Each state's nerve as it was last frame, the nerve one moved on from by itself (the leader's, not taken back) and until when.
    pub seen: Vec<u32>,
    pub left: Vec<u32>,
    pub left_until: Vec<u64>,
    /// Whether this player is in its arena.
    pub near: bool,
    /// The hits its model shows the marks of.
    pub wounds_shown: i32,
    /// Its model was shown in the last frame, and a scene has hidden it here since.
    pub was_shown: bool,
    pub hid_itself: bool,
    /// It was not there when first looked at: it appears when a player comes near.
    pub appears: bool,
    /// Beaten elsewhere, and so gone here without a fight.
    pub beaten: bool,
    /// Whether what it throws has its ids.
    minions_known: bool,
    /// When this player's boss last asked the leader's to begin.
    asked_at: u64,
}

impl Boss {
    fn new(id: u32, config: &'static Config) -> Boss {
        Boss {
            id,
            config,
            first_nerves: Vec::new(),
            aim: aim::Aim::Me,
            aim_since: 0,
            told: None,
            moved_dead: false,
            unclipped: false,
            wounds_shown: 0,
            was_shown: false,
            hid_itself: false,
            appears: false,
            beaten: false,
            past: Vec::new(),
            want: None,
            target: None,
            shown: None,
            after_scene: 0,
            scene_since: 0,
            scene_frame: 0,
            learned: Vec::new(),
            seen: Vec::new(),
            left: Vec::new(),
            left_until: Vec::new(),
            near: true,
            minions_known: false,
            asked_at: 0,
        }
    }

    /// Whether it plays a scene that takes the camera here, or its entrance: it is this player's own until it ends.
    fn in_scene(&self, mem: Mem, obj: u32) -> bool {
        let entering = self.config.entrance.is_some_and(|nerve| actor::spine_nerve(mem, state::spine(mem, obj, self.config, 0)) == nerve);
        entering || state::scene_nerve(mem, obj, self.config).is_some_and(|nerve| !scenes::is_quiet(self.config, nerve, self.near))
    }

    /// Whether it stands where the level put it and its fight has yet to begin: no scene, though its nerve is listed with them.
    fn waits(&self, nerves: &[u32]) -> bool {
        !self.appears && !nerves.is_empty() && nerves == self.first_nerves
    }

    /// Whether its nerve is one of a scene that does not run: it waits, or the game put it to sleep with nobody near. Some go on in the
    /// nerve they waited in when their opening begins.
    fn is_idle(&self, mem: Mem, obj: u32) -> bool {
        !talk::in_scene(mem) && (actor::is_clipped(mem, obj) || self.waits(&state::nerves(mem, obj, self.config)))
    }

    /// Notes a scene here that hid the model: the leader's, a few frames behind, still tells of it as shown.
    fn note_hidden(&mut self, hidden: bool, in_scene: bool) {
        let leaders = self.want.as_ref().is_some_and(|want| want.hidden);
        self.hid_itself = in_scene && hidden && !leaders && (self.hid_itself || self.was_shown);
        self.was_shown = !hidden;
    }

    /// Whether the leader's boss has left the nerves it started with.
    fn started(&self) -> bool {
        let (first, Some(want)) = (&self.first_nerves, &self.want) else { return false };
        !first.is_empty() && want.nerves.len() >= first.len() && want.nerves[..first.len()] != first[..]
    }

    /// Whether this player is in the fight that the leader has yet to go into.
    fn is_ahead(&self, nerves: &[u32]) -> bool {
        let (Some((scene, fight)), Some(want)) = (self.config.alone, &self.want) else { return false };
        nerves.iter().zip(&want.nerves).any(|(&own, &leaders)| own == fight && leaders == scene)
    }

    /// Whether this player is in the scene that each ends alone: the leader's, further on, tells nothing of what shows in it here.
    fn is_in_own_scene(&self, nerves: &[u32]) -> bool {
        self.config.alone.is_some_and(|(scene, _)| nerves.contains(&scene))
    }

    /// Whether the leader's has woken and is not beaten, whatever this player's own game has seen of it.
    fn leaders_fights(&self) -> bool {
        let over = |want: &Want| self.config.over.is_some() && want.nerves.first().copied() == self.config.over;
        self.want.as_ref().is_some_and(|want| !want.dead && !want.awaited && !over(want) && (self.appears || self.started()))
    }
}

/// The bosses of this scene, by their actor.
#[derive(Default)]
pub(super) struct Bosses {
    pub list: HashMap<u32, Boss>,
    by_id: HashMap<u32, u32>,
    pub tick: u32,
    /// The teammates in this stage, as last looked at.
    mates: Vec<aim::Mate>,
    /// Where this player is.
    mario: Option<[f32; 3]>,
    hits: hits::Hits,
}

impl Bosses {
    /// The boss with this id, as another player named it.
    fn actor(&self, id: u32) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    /// Whether a switch is one that wakes a boss here: the same id, in the same zone (a global one is the same in all).
    pub(super) fn is_start_switch(&self, mem: Mem, info: u32) -> bool {
        let ids_of = |info: u32| (is_ram(info, 8) && is_ram(mem.r32(info), 8)).then(|| mem.r32(info));
        let Some(ids) = ids_of(info) else { return false };
        let (id, zone) = (mem.r32(ids), mem.r32(ids + ID_ZONE));
        let wakes = |own: u32| {
            let Some(own_ids) = (own != 0).then(|| ids_of(own)).flatten() else { return false };
            let global = mem.r8(own + INFO_GLOBAL) != 0 || mem.r8(info + INFO_GLOBAL) != 0;
            mem.r32(own_ids) == id && (global || mem.r32(own_ids + ID_ZONE) == zone)
        };
        self.list.keys().any(|&boss| {
            let control = if is_ram(boss + SWITCH_CONTROL, 4) { mem.r32(boss + SWITCH_CONTROL) } else { 0 };
            control != 0 && START_SWITCHES.iter().any(|at| is_ram(control + at, 4) && wakes(mem.r32(control + at)))
        })
    }
}

/// A boss was placed: it is looked after from now on, and the hooks that run for every actor know of it.
pub(super) fn register(w: &mut super::World, actor: u32, id: u32, config: &'static Config) {
    w.bosses.list.insert(actor, Boss::new(id, config));
    w.bosses.by_id.insert(id, actor);
    OBJECTS.add(actor);
    PRESENT.store(w.bosses.list.len(), Ordering::Release);
}

/// A new scene: no boss of the last one stands.
pub(super) fn forget() {
    for filter in [&OBJECTS, &HIT_ACTORS, &SPINES] {
        filter.clear();
    }
    PRESENT.store(0, Ordering::Release);
    BLOCK.store(0, Ordering::Release);
    hits::forget();
}

/// Whether an actor is a boss that is looked after.
pub(super) fn is_boss(actor: u32) -> bool {
    OBJECTS.may_hold(actor) && with(|w| w.bosses.list.contains_key(&actor))
}

/// Whether this scene has bosses, that may throw things.
pub(super) fn has_minions() -> bool {
    PRESENT.load(Ordering::Acquire) != 0
}

/// Tells what a boss threw whose it is, as the throw itself would have: a player whose own boss did not throw it runs it too.
pub(super) fn give_owner(mem: Mem, minion: u32) {
    with(|w| {
        for (&obj, boss) in &w.bosses.list {
            let Some((path, offset)) = &boss.config.owner else { continue };
            if state::group(mem, state::object(mem, obj, path)).contains(&minion) {
                mem.w32(minion + offset, obj);
            }
        }
    });
}

impl super::World {
    /// What each boss throws or calls up gets its id once the boss is set up.
    fn track_minions(&mut self, mem: Mem) {
        for (&obj, boss) in self.bosses.list.iter_mut().filter(|(_, boss)| !boss.minions_known) {
            boss.minions_known = true;
            let made = state::minions(mem, obj, boss.config);
            for (i, minion) in made.into_iter().enumerate().filter(|&(_, minion)| is_ram(minion, 4)) {
                self.placed.track(minion, placed::made_id(boss.id, i), &format!("{} minion {i}", boss.config.name), Kind::Minion);
            }
        }
    }
}

/// Whether this scene has bosses and a stage to be in.
fn present() -> bool {
    PRESENT.load(Ordering::Acquire) != 0 && super::STAGE.load(Ordering::Acquire) != 0 && super::is_shared()
}

/// Once a frame, after the lead was looked at: the leader tells what its bosses do, the others' follow, and the hits are dealt with.
pub(super) fn frame(c: &mut Cpu, stage: u32, mario: u32) {
    if PRESENT.load(Ordering::Acquire) == 0 || stage == 0 {
        return;
    }
    let Some(me) = lead::local() else { return };
    if BLOCK.load(Ordering::Acquire) == 0 {
        BLOCK.store(call(c, fn_80501850, &[BLOCK_SIZE]), Ordering::Release);
    }
    let mem = c.mem;
    let mates = aim::mates(stage);
    let now = crate::warp::frame();
    if with(|w| w.takes_over(mem, me, now)) {
        send(WorldEvent::BossTake);
    }
    let plan = with(|w| {
        w.track_minions(mem);
        let lead = w.lead.who();
        let frame = run::Frame { mem, me, lead, now, mario, mates };
        w.bosses.plan(&frame)
    });
    plan.tell.into_iter().for_each(send);
    plan.moves.into_iter().for_each(super::send_fast);
    while_applying(|| plan.calls.into_iter().for_each(|queued| run::perform(c, queued)));
    hits::replay(c, plan.replays);
    hits::react(c, plan.reactions);
}

impl super::World {
    /// Takes the lead for this player, `me`, where the leader's game stands still or the fight goes on without the leader.
    fn takes_over(&mut self, mem: Mem, me: u8, now: u64) -> bool {
        let Some(leader) = self.lead.who().filter(|&leader| leader != me) else { return false };
        let before = (0..me).filter(|&id| id != leader).count() as u64;
        let alone = self.bosses.list.iter().any(|(&obj, boss)| boss.is_ahead(&state::nerves(mem, obj, boss.config)));
        let takes = alone || self.bosses.leader_silent(mem, now, SILENT_FRAMES + before * SILENT_STEP);
        if takes {
            self.lead.take(me, now);
        }
        takes
    }
}

/// A switch area turned the switch at `info` on. When it starts a boss here, and the leader is not in a fight, this player's game leads
/// the bosses from now on: the others follow it, and so do not play the boss's intro, which moves their player into the arena.
pub(super) fn arena_entered(c: &Cpu, info: u32) {
    let claimed = with(|w| {
        let me = lead::local()?;
        let open = w.stage != 0 && w.lead.who() != Some(me);
        let starts = open && w.bosses.is_start_switch(c.mem, info) && !w.bosses.in_fight(c.mem, w.lead.who());
        starts.then(|| {
            // The boss may ask to begin in this same frame, and asks once.
            w.bosses.follow_nobody();
            if w.lead.has_claim() {
                w.lead.take(me, crate::warp::frame());
                WorldEvent::BossTake
            } else {
                w.lead.claim(me);
                WorldEvent::BossLead
            }
        })
    });
    if let Some(event) = claimed {
        send(event);
    }
}

/// What another player told of the bosses. Only the leader's word on where they are counts, and only the leader takes hits.
pub(super) fn received(w: &mut super::World, mem: Mem, from: u8, event: WorldEvent) {
    let leader = w.lead.who() == Some(from);
    let leading = w.lead.who().is_some() && w.lead.who() == lead::local();
    match event {
        WorldEvent::BossLead => w.lead.claim(from),
        WorldEvent::BossTake => w.lead.take(from, crate::warp::frame()),
        WorldEvent::BossState { boss, nerves, parts, flags } if leader => w.bosses.take_state(mem, boss, nerves, parts, flags),
        WorldEvent::BossMove { boss, words } if leader => w.bosses.take_move(boss, words),
        WorldEvent::BossHit { boss, message, sensor, position } if leading => {
            w.bosses.hits.take_hit(&w.bosses.by_id, boss, message, sensor, position, from);
        }
        WorldEvent::BossLocal { boss, requests, deltas, kills } if leading => {
            let requests = requests.into_iter().filter(|r| r.to == 0 || actor::is_nerve(mem, r.to)).collect();
            w.bosses.hits.take_local(&w.bosses.by_id, boss, requests, deltas, kills);
        }
        WorldEvent::BossHitBack { boss, message, reaction, sensor } if leader => {
            w.bosses.hits.take_back(&w.bosses.by_id, boss, message, reaction, sensor);
        }
        _ => {}
    }
}

impl Bosses {
    /// Has the leader tell of every boss anew, the dead ones too: for a player who comes in later.
    pub(super) fn tell_again(&mut self) {
        self.list.values_mut().for_each(|boss| boss.told = None);
    }

    /// Whether a boss here plays a scene that takes over the game. One that is idle must not count: what the others do in the level would
    /// never arrive.
    pub(super) fn scene_plays(&self, mem: Mem) -> bool {
        self.list.iter().any(|(&obj, boss)| !actor::is_dead(mem, obj) && boss.in_scene(mem, obj) && !boss.is_idle(mem, obj))
    }

    /// Whether the leader is in the arena of a boss that has started.
    fn in_fight(&self, mem: Mem, leader: Option<u8>) -> bool {
        let Some(place) = self.mates.iter().find(|mate| Some(mate.id) == leader).map(aim::Mate::position) else { return false };
        let near = |obj: u32| actor::distance(actor::position(mem, obj), place) < scenes::ARENA;
        self.list.iter().any(|(&obj, boss)| boss.leaders_fights() && near(obj))
    }

    /// Whether the leader told of a living boss and stopped. Not in a boss's scenes, where its player stands still too.
    fn leader_silent(&self, mem: Mem, now: u64, frames: u64) -> bool {
        let mut living = self.list.iter().filter(|&(&obj, boss)| boss.target.is_some() && !actor::is_dead(mem, obj)).peekable();
        living.peek().is_some()
            && living.all(|(&obj, boss)| {
                let scene = boss.want.as_ref().is_some_and(|want| want.nerves.iter().any(|nerve| boss.config.demos.contains(nerve)));
                let quiet = boss.target.as_ref().is_some_and(|target| now.saturating_sub(target.at) >= frames);
                quiet && !scene && !boss.in_scene(mem, obj)
            })
    }

    fn take_state(&mut self, mem: Mem, boss: u32, nerves: Vec<u32>, parts: u32, flags: u8) {
        let Some(boss) = self.actor(boss).and_then(|actor| self.list.get_mut(&actor)) else { return };
        // A nerve that is none is skipped when applied.
        let nerves = nerves.into_iter().take(MOST_NERVES).map(|nerve| if nerve != 0 && !actor::is_nerve(mem, nerve) { 0 } else { nerve }).collect();
        boss.want = Some(Want { nerves, parts, hidden: flags & BOSS_HIDDEN != 0, dead: flags & BOSS_DEAD != 0, awaited: flags & BOSS_AWAITED != 0 });
    }

    fn take_move(&mut self, boss: u32, words: Vec<u32>) {
        let Some(boss) = self.actor(boss).and_then(|actor| self.list.get_mut(&actor)) else { return };
        let now = crate::warp::frame();
        let mut velocity = [0.0; 3];
        if let (Some(old), true) = (&boss.target, words.len() >= 3) {
            let frames = now.saturating_sub(old.at).clamp(1, 10) as f32;
            for (i, v) in velocity.iter_mut().enumerate() {
                let speed = (f32::from_bits(words[i]) - f32::from_bits(old.words.get(i).copied().unwrap_or(words[i]))) / frames;
                // A jump is no speed.
                *v = if speed.abs() < MOST_SPEED { speed } else { 0.0 };
            }
        }
        boss.target = Some(Target { words, velocity, at: now });
    }
}

/// A faster move between two of a boss's is a jump, not a speed.
const MOST_SPEED: f32 = 200.0;

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_code::at;

    fn told(name: &str, first: u32, nerve: u32, flags: u8) -> Boss {
        let mut boss = Boss::new(1, table::named(name).unwrap());
        boss.first_nerves = vec![first];
        boss.want = Some(Want { nerves: vec![nerve], parts: 0, hidden: false, dead: flags & BOSS_DEAD != 0, awaited: false });
        boss
    }

    #[test]
    fn a_leader_beside_a_beaten_boss_is_not_in_a_fight() {
        let (waits, throws, beaten) = (at(0x807D_19A8), at(0x807D_19B8), at(0x807D_19D4));
        assert!(!told("OtaKing", waits, waits, 0).leaders_fights());
        assert!(told("OtaKing", waits, throws, 0).leaders_fights());
        assert!(!told("OtaKing", waits, beaten, 0).leaders_fights(), "he stays there and never dies to the game");
        assert!(!told("OtaKing", waits, throws, BOSS_DEAD).leaders_fights());
    }

    #[test]
    fn a_boss_gone_at_the_end_of_its_scene_is_not_shown_again() {
        let (walks, explodes) = (at(0x807D_1C34), at(0x807D_1C54));
        let mut leg = told("TwoLegs", walks, explodes, 0);
        leg.note_hidden(true, true);
        assert!(!leg.hid_itself, "hidden from the start, as one whose fight reveals it");
        leg.note_hidden(false, true);
        leg.note_hidden(true, true);
        leg.note_hidden(true, true);
        assert!(leg.hid_itself);
        leg.note_hidden(true, false);
        assert!(!leg.hid_itself, "the scene is over");
    }

    #[test]
    fn a_player_goes_into_the_last_battle_ahead_of_the_leader() {
        let (throne, battle, ending) = (at(0x807D_1998), at(0x807D_199C), at(0x807D_19A0));
        let ahead = |own, leaders| told("KoopaLv3", throne, leaders, 0).is_ahead(&[own]);
        assert!(ahead(battle, throne));
        assert!(!ahead(throne, throne) && !ahead(throne, battle) && !ahead(battle, battle));
        assert!(!ahead(battle, ending), "the leader has won it");
        let in_own_scene = |own| told("KoopaLv3", throne, throne, 0).is_in_own_scene(&[own]);
        assert!(in_own_scene(throne) && !in_own_scene(battle) && !in_own_scene(ending));
    }

    #[test]
    fn a_boss_waits_until_its_nerves_change() {
        let (asleep, opening) = (at(0x807D_0E68), at(0x807D_0E6C));
        let mut whomp = told("BattanKing", asleep, asleep, 0);
        assert!(whomp.waits(&[asleep]));
        assert!(!whomp.waits(&[opening]), "his opening scene");
        whomp.appears = true;
        assert!(!whomp.waits(&[asleep]), "one that appears is in its scene at once");
    }
}
