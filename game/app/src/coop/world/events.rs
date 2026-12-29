//! What the players tell each other of the stage they share, and how it looks on the wire: the
//! sender's stage key first, then the kind, then the fields, all numbers big-endian.

use crate::region::{from_wire, to_wire};
use sb4_coop::WORLD_MAX;

const SWITCH: u8 = 1;
const GLOBAL_SWITCH: u8 = 2;
const STAR_APPEARS: u8 = 3;
const STAR_GOT: u8 = 4;
const ACTOR_DEAD: u8 = 5;
const COUNTER: u8 = 7;
const ACTOR_APPEARS: u8 = 8;
const STRAY: u8 = 9;
const SNAPSHOT: u8 = 6;
const BUBBLE_POP: u8 = 14;
const BUBBLE_RESTART: u8 = 15;
const CHEST_OPENED: u8 = 16;
const POSES: u8 = 17;
const CAGE_BROKEN: u8 = 18;
const FED: u8 = 19;
const RACE_GOAL: u8 = 20;
const STAR_KEPT: u8 = 21;
const PANEL_FLIP: u8 = 22;
const STAR_BITS: u8 = 24;
const SCORE: u8 = 25;
const CHECKPOINT: u8 = 26;
const LUMA_DONE: u8 = 27;
const FED_SAVE: u8 = 28;
const BOSS_STATE: u8 = 10;
const BOSS_MOVE: u8 = 11;
const BOSS_HIT: u8 = 12;
const BOSS_LOCAL: u8 = 13;
const BOSS_LEAD: u8 = 23;
const BOSS_HIT_BACK: u8 = 29;
const BOSS_TAKE: u8 = 30;
const BLOCK_STEP: u8 = 31;
const CHILD_DOWN: u8 = 32;
const CLOUD_MADE: u8 = 33;
const OBJECT_BROKEN: u8 = 34;
const COIN_TAKEN: u8 = 35;
const COMET_TIME: u8 = 36;
const CUBE_LANDED: u8 = 37;

/// The most a snapshot holds of each list.
pub const SNAPSHOT_SWITCHES: usize = 4096;
pub const SNAPSHOT_DEAD: usize = 65536;
pub const SNAPSHOT_STARS: usize = 256;
pub const SNAPSHOT_RESCUED: usize = 256;

/// What a snapshot's switch says of itself when it is a global bit.
const WIRE_BIT: u8 = 2;
/// A snapshot's switch on the wire: zone, id, which sort, on.
const HELD_SIZE: usize = 10;

/// The most Star Bits one feeding is, and how many records of Gourmet Lumas a save has.
pub const MOST_FED: u32 = 10_000;
pub const MOST_FED_RECORDS: u32 = 256;
/// The most poses one message holds, and what one takes on the wire: id, position, rotation, nerve, distance.
pub const MOST_POSES: usize = 45;
const POSE_SIZE: usize = 28;

/// What one message about a boss may hold: nerves, requests for a nerve, changes to counters, and the words of its move (its position and
/// turn, then its listed fields).
pub const MOST_NERVES: usize = 48;
pub const MOST_REQUESTS: usize = 48;
pub const MOST_DELTAS: usize = 32;
pub const MOST_MOVE_WORDS: usize = 64;
/// The longest name of a hit sensor.
pub const MOST_SENSOR_NAME: usize = 31;
/// The flags of a boss's state: dead, its model hidden, and not there yet (it appears when a player comes near).
pub const BOSS_DEAD: u8 = 1;
pub const BOSS_HIDDEN: u8 = 2;
pub const BOSS_AWAITED: u8 = 4;
const REQUEST_SIZE: usize = 12;

/// A nerve a guest's boss was refused: the spine, the nerve it was in and the one it asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub spine: u32,
    pub from: u32,
    pub to: u32,
}

/// A moving enemy's or shot's pose as told: floats as their bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pose {
    pub id: u32,
    pub pos: [u32; 3],
    /// The turn packed by `rotation::pack`.
    pub rotation: u32,
    pub nerve: u32,
    /// How far the sender is from it.
    pub distance: u32,
}

impl Pose {
    pub fn position(&self) -> [f32; 3] {
        self.pos.map(f32::from_bits)
    }
}

/// A stage switch as the game names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SwitchKey {
    /// An id in a zone, or in the whole galaxy.
    Stage { zone: i32, id: i32, global: bool },
    /// One of the galaxy's global bits.
    Bit(i32),
}

/// A switch as a late joiner is told of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub key: SwitchKey,
    pub on: bool,
}

/// The stage as one player has it, for a player who arrives later.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub switches: Vec<Held>,
    /// Ids of the placed actors that are defeated or taken.
    pub dead: Vec<u32>,
    pub coins: i32,
    pub purple_coins: u32,
    pub stars: Vec<i32>,
    /// Ids of the Silver Stars rescued.
    pub rescued: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldEvent {
    Switch {
        zone: i32,
        id: i32,
        global: bool,
        on: bool,
    },
    GlobalSwitch {
        bit: i32,
    },
    StarAppears {
        id: i32,
    },
    StarGot {
        id: i32,
    },
    ActorDead {
        id: u32,
    },
    Snapshot(Snapshot),
    RaceGoal {
        frames: u32,
    },
    /// This player touched the bubble of `player`.
    BubblePop {
        player: u32,
    },
    /// No one is left up: everyone starts the stage again.
    BubbleRestart,
    StarKept {
        id: i32,
    },
    /// A flip panel turned: side 1 yellow, 0 back.
    PanelFlip {
        id: u32,
        side: u8,
    },
    /// A block was ground pounded to this step of its way.
    BlockStep {
        id: u32,
        step: u8,
    },
    /// A crate, a cage or another object of that sort broke.
    ObjectBroken {
        id: u32,
    },
    /// A purple coin, or one of a circle, a rail or a slide, was taken.
    CoinTaken {
        id: u32,
    },
    /// The small Mandibug was knocked off this big one's back.
    ChildDown {
        id: u32,
    },
    /// A Cloud's platform came to be here: the position's three floats as bits.
    CloudMade {
        at: [u32; 3],
    },
    Checkpoint {
        id: u32,
        zone: u32,
    },
    /// Coins and purple coins counted, and lives gained.
    Counter {
        coins: i32,
        purple: u32,
        lives: i32,
    },
    /// An enemy came back.
    ActorAppears {
        id: u32,
    },
    /// A Silver Star was rescued.
    Stray {
        id: u32,
    },
    ChestOpened {
        id: u32,
    },
    CageBroken {
        id: u32,
    },
    LumaDone {
        id: u32,
    },
    /// Star Bits gained or lost, and points of the Chimp's score.
    StarBits {
        bits: i32,
    },
    Score {
        points: i32,
    },
    /// How many frames the comet's timer has left.
    CometTime {
        left: u32,
    },
    /// A great cube landed on a corner of its rail.
    CubeLanded {
        id: u32,
        corner: u8,
    },
    /// A Gourmet Luma was fed.
    Fed {
        id: u32,
        bits: u32,
    },
    /// What a Gourmet Luma was fed goes in the save's record of it.
    FedSave {
        index: u32,
        bits: u32,
    },
    /// Where the sender's enemies are, at the sender's frame `tick`.
    Poses {
        tick: u32,
        poses: Vec<Pose>,
    },
    /// A boss as its leader has it: its nerves (its own, its states' and its actors'), the parts that are down, and the flags.
    BossState {
        boss: u32,
        nerves: Vec<u32>,
        parts: u32,
        flags: u8,
    },
    /// Where a boss is, how it is turned, and its listed fields, as words.
    BossMove {
        boss: u32,
        words: Vec<u32>,
    },
    /// A guest's hit on a boss, to its leader: the message, the name of the sensor it touched, where the guest was.
    BossHit {
        boss: u32,
        message: u32,
        sensor: String,
        position: [u32; 3],
    },
    /// What a guest's own game decided of a hit on a boss: the nerves it was refused, the changes of its counters, the parts it killed.
    BossLocal {
        boss: u32,
        requests: Vec<Request>,
        deltas: Vec<i32>,
        kills: u32,
    },
    /// The sender's arena switch started the bosses here: they run on its game.
    BossLead,
    /// The leader's game stands still, and the sender's runs the bosses from now on.
    BossTake,
    /// The leader's boss took a hit: how it reacted (the address of the name of its reaction) and the sensor of the boss it touched.
    BossHitBack {
        boss: u32,
        message: u32,
        reaction: u32,
        sensor: String,
    },
}

/// A stage as the events name it: its galaxy and scenario, the same on every player's copy.
pub fn stage_key(galaxy: &str, scenario: u8) -> u32 {
    let hash = galaxy.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    hash ^ u32::from(scenario).wrapping_mul(0x9E37_79B1)
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }

    fn address(&mut self, v: u32) {
        self.u32(to_wire(v));
    }

    fn i32(&mut self, v: i32) {
        self.u32(v as u32);
    }

    /// A short name: its length, then its bytes.
    fn name(&mut self, name: &str) {
        let bytes = &name.as_bytes()[..name.len().min(MOST_SENSOR_NAME)];
        self.u8(bytes.len() as u8);
        self.0.extend_from_slice(bytes);
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn u8(&mut self) -> Option<u8> {
        let (&first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(first)
    }

    fn u32(&mut self) -> Option<u32> {
        let (head, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(u32::from_be_bytes(*head))
    }

    /// A place, as the bits of its three numbers.
    fn place(&mut self) -> Option<[u32; 3]> {
        let place = [self.u32()?, self.u32()?, self.u32()?];
        is_place(&place).then_some(place)
    }

    fn address(&mut self) -> Option<u32> {
        self.u32().map(from_wire)
    }

    fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }

    fn name(&mut self) -> Option<String> {
        let len = usize::from(self.u8()?);
        if len > MOST_SENSOR_NAME || len > self.0.len() {
            return None;
        }
        let (name, rest) = self.0.split_at(len);
        self.0 = rest;
        String::from_utf8(name.to_vec()).ok()
    }

    /// Reads a count of at most `most` items of `size` bytes, and that many items by `one`; none if the bytes are not there.
    fn list<T>(&mut self, most: usize, size: usize, mut one: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let n = self.u32()? as usize;
        if n > most || n.checked_mul(size)? > self.0.len() {
            return None;
        }
        (0..n).map(|_| one(self)).collect()
    }
}

/// Whether these are the bits of real numbers: with anything else a thing put there would be nowhere.
fn is_place(words: &[u32]) -> bool {
    words.iter().all(|&word| f32::from_bits(word).is_finite())
}

impl WorldEvent {
    /// The event as sent from the stage with this key.
    pub fn encode(&self, stage: u32) -> Vec<u8> {
        let mut w = Writer(Vec::new());
        w.u32(stage);
        match self {
            WorldEvent::Switch { zone, id, global, on } => {
                w.u8(SWITCH);
                w.i32(*zone);
                w.i32(*id);
                w.u32(u32::from(*global));
                w.u32(u32::from(*on));
            }
            WorldEvent::GlobalSwitch { bit } => {
                w.u8(GLOBAL_SWITCH);
                w.i32(*bit);
            }
            WorldEvent::StarAppears { id } => {
                w.u8(STAR_APPEARS);
                w.i32(*id);
            }
            WorldEvent::StarGot { id } => {
                w.u8(STAR_GOT);
                w.i32(*id);
            }
            WorldEvent::ActorDead { id } => {
                w.u8(ACTOR_DEAD);
                w.u32(*id);
            }
            WorldEvent::Snapshot(snapshot) => {
                w.u8(SNAPSHOT);
                write_snapshot(&mut w, snapshot);
            }
            WorldEvent::RaceGoal { frames } => {
                w.u8(RACE_GOAL);
                w.u32(*frames);
            }
            WorldEvent::BubblePop { player } => {
                w.u8(BUBBLE_POP);
                w.u32(*player);
            }
            WorldEvent::BubbleRestart => w.u8(BUBBLE_RESTART),
            WorldEvent::StarKept { id } => {
                w.u8(STAR_KEPT);
                w.i32(*id);
            }
            WorldEvent::PanelFlip { id, side } => {
                w.u8(PANEL_FLIP);
                w.u32(*id);
                w.u32(u32::from(*side));
            }
            WorldEvent::BlockStep { id, step } => {
                w.u8(BLOCK_STEP);
                w.u32(*id);
                w.u8(*step);
            }
            WorldEvent::ObjectBroken { id } => {
                w.u8(OBJECT_BROKEN);
                w.u32(*id);
            }
            WorldEvent::CoinTaken { id } => {
                w.u8(COIN_TAKEN);
                w.u32(*id);
            }
            WorldEvent::ChildDown { id } => {
                w.u8(CHILD_DOWN);
                w.u32(*id);
            }
            WorldEvent::CloudMade { at } => {
                w.u8(CLOUD_MADE);
                at.iter().for_each(|&v| w.u32(v));
            }
            WorldEvent::Checkpoint { id, zone } => {
                w.u8(CHECKPOINT);
                w.u32(*id);
                w.u32(*zone);
            }
            WorldEvent::Counter { coins, purple, lives } => {
                w.u8(COUNTER);
                w.i32(*coins);
                w.u32(*purple);
                w.i32(*lives);
            }
            WorldEvent::ActorAppears { id } => {
                w.u8(ACTOR_APPEARS);
                w.u32(*id);
            }
            WorldEvent::Stray { id } => {
                w.u8(STRAY);
                w.u32(*id);
            }
            WorldEvent::ChestOpened { id } => {
                w.u8(CHEST_OPENED);
                w.u32(*id);
            }
            WorldEvent::CageBroken { id } => {
                w.u8(CAGE_BROKEN);
                w.u32(*id);
            }
            WorldEvent::LumaDone { id } => {
                w.u8(LUMA_DONE);
                w.u32(*id);
            }
            WorldEvent::StarBits { bits } => {
                w.u8(STAR_BITS);
                w.i32(*bits);
            }
            WorldEvent::Score { points } => {
                w.u8(SCORE);
                w.i32(*points);
            }
            WorldEvent::CometTime { left } => {
                w.u8(COMET_TIME);
                w.u32(*left);
            }
            WorldEvent::CubeLanded { id, corner } => {
                w.u8(CUBE_LANDED);
                w.u32(*id);
                w.u8(*corner);
            }
            WorldEvent::Fed { id, bits } => {
                w.u8(FED);
                w.u32(*id);
                w.u32(*bits);
            }
            WorldEvent::FedSave { index, bits } => {
                w.u8(FED_SAVE);
                w.u32(*index);
                w.u32(*bits);
            }
            WorldEvent::BossState { boss, nerves, parts, flags } => {
                w.u8(BOSS_STATE);
                w.u32(*boss);
                w.u32(nerves.len().min(MOST_NERVES) as u32);
                nerves.iter().take(MOST_NERVES).for_each(|&nerve| w.address(nerve));
                w.u32(*parts);
                w.u8(*flags);
            }
            WorldEvent::BossMove { boss, words } => {
                w.u8(BOSS_MOVE);
                w.u32(*boss);
                w.u32(words.len().min(MOST_MOVE_WORDS) as u32);
                words.iter().take(MOST_MOVE_WORDS).for_each(|&word| w.u32(word));
            }
            WorldEvent::BossHit { boss, message, sensor, position } => {
                w.u8(BOSS_HIT);
                w.u32(*boss);
                w.u32(*message);
                w.name(sensor);
                position.iter().for_each(|&bits| w.u32(bits));
            }
            WorldEvent::BossLocal { boss, requests, deltas, kills } => {
                w.u8(BOSS_LOCAL);
                w.u32(*boss);
                w.u32(requests.len().min(MOST_REQUESTS) as u32);
                for request in requests.iter().take(MOST_REQUESTS) {
                    w.u32(request.spine);
                    w.address(request.from);
                    w.address(request.to);
                }
                w.u32(deltas.len().min(MOST_DELTAS) as u32);
                deltas.iter().take(MOST_DELTAS).for_each(|&delta| w.i32(delta));
                w.u32(*kills);
            }
            WorldEvent::BossLead => w.u8(BOSS_LEAD),
            WorldEvent::BossTake => w.u8(BOSS_TAKE),
            WorldEvent::BossHitBack { boss, message, reaction, sensor } => {
                w.u8(BOSS_HIT_BACK);
                w.u32(*boss);
                w.u32(*message);
                w.address(*reaction);
                w.name(sensor);
            }
            WorldEvent::Poses { tick, poses } => {
                w.u8(POSES);
                w.u32(*tick);
                w.u8(poses.len().min(MOST_POSES) as u8);
                for pose in poses.iter().take(MOST_POSES) {
                    w.u32(pose.id);
                    pose.pos.iter().for_each(|&bits| w.u32(bits));
                    w.u32(pose.rotation);
                    w.address(pose.nerve);
                    w.u32(pose.distance);
                }
            }
        }
        w.0
    }

    /// The stage key an event came from, and the event. Nothing for what is cut short, has bytes left over,
    /// asks for more than is allowed or is of a kind not known.
    pub fn decode(bytes: &[u8]) -> Option<(u32, WorldEvent)> {
        if bytes.len() > WORLD_MAX {
            return None;
        }
        let mut r = Reader(bytes);
        let stage = r.u32()?;
        let event = match r.u8()? {
            SWITCH => WorldEvent::Switch { zone: r.i32()?, id: r.i32()?, global: r.u32()? != 0, on: r.u32()? != 0 },
            GLOBAL_SWITCH => WorldEvent::GlobalSwitch { bit: r.i32()? },
            STAR_APPEARS => WorldEvent::StarAppears { id: r.i32()? },
            STAR_GOT => WorldEvent::StarGot { id: r.i32()? },
            ACTOR_DEAD => WorldEvent::ActorDead { id: r.u32()? },
            SNAPSHOT => WorldEvent::Snapshot(read_snapshot(&mut r)?),
            RACE_GOAL => WorldEvent::RaceGoal { frames: r.u32()? },
            BUBBLE_POP => WorldEvent::BubblePop { player: r.u32()? },
            BUBBLE_RESTART => WorldEvent::BubbleRestart,
            STAR_KEPT => WorldEvent::StarKept { id: r.i32()? },
            PANEL_FLIP => {
                let (id, side) = (r.u32()?, r.u32()?);
                WorldEvent::PanelFlip { id, side: u8::try_from(side).ok().filter(|&s| s <= 1)? }
            }
            BLOCK_STEP => WorldEvent::BlockStep { id: r.u32()?, step: r.u8()? },
            OBJECT_BROKEN => WorldEvent::ObjectBroken { id: r.u32()? },
            COIN_TAKEN => WorldEvent::CoinTaken { id: r.u32()? },
            CHILD_DOWN => WorldEvent::ChildDown { id: r.u32()? },
            CLOUD_MADE => WorldEvent::CloudMade { at: r.place()? },
            CHECKPOINT => WorldEvent::Checkpoint { id: r.u32()?, zone: r.u32()? },
            COUNTER => WorldEvent::Counter { coins: r.i32()?, purple: r.u32()?, lives: r.i32()? },
            ACTOR_APPEARS => WorldEvent::ActorAppears { id: r.u32()? },
            STRAY => WorldEvent::Stray { id: r.u32()? },
            CHEST_OPENED => WorldEvent::ChestOpened { id: r.u32()? },
            CAGE_BROKEN => WorldEvent::CageBroken { id: r.u32()? },
            LUMA_DONE => WorldEvent::LumaDone { id: r.u32()? },
            STAR_BITS => WorldEvent::StarBits { bits: r.i32()? },
            SCORE => WorldEvent::Score { points: r.i32()? },
            COMET_TIME => WorldEvent::CometTime { left: r.u32()? },
            CUBE_LANDED => WorldEvent::CubeLanded { id: r.u32()?, corner: r.u8()? },
            FED => {
                let (id, bits) = (r.u32()?, r.u32()?);
                WorldEvent::Fed { id, bits: (1..=MOST_FED).contains(&bits).then_some(bits)? }
            }
            FED_SAVE => {
                let (index, bits) = (r.u32()?, r.u32()?);
                if index >= MOST_FED_RECORDS || !(1..=MOST_FED).contains(&bits) {
                    return None;
                }
                WorldEvent::FedSave { index, bits }
            }
            POSES => {
                let tick = r.u32()?;
                let count = usize::from(r.u8()?);
                if count > MOST_POSES || count * POSE_SIZE > r.0.len() {
                    return None;
                }
                let poses = (0..count)
                    .map(|_| Some(Pose { id: r.u32()?, pos: [r.u32()?, r.u32()?, r.u32()?], rotation: r.u32()?, nerve: r.address()?, distance: r.u32()? }))
                    .collect::<Option<Vec<_>>>()?;
                WorldEvent::Poses { tick, poses }
            }
            BOSS_STATE => {
                let boss = r.u32()?;
                let nerves = r.list(MOST_NERVES, 4, Reader::address)?;
                WorldEvent::BossState { boss, nerves, parts: r.u32()?, flags: r.u8()? }
            }
            BOSS_MOVE => {
                let boss = r.u32()?;
                let words = r.list(MOST_MOVE_WORDS, 4, Reader::u32)?;
                // Its place and turn come first.
                is_place(&words[..words.len().min(6)]).then_some(WorldEvent::BossMove { boss, words })?
            }
            BOSS_HIT => WorldEvent::BossHit { boss: r.u32()?, message: r.u32()?, sensor: r.name()?, position: r.place()? },
            BOSS_LOCAL => {
                let boss = r.u32()?;
                let requests = r.list(MOST_REQUESTS, REQUEST_SIZE, |r| Some(Request { spine: r.u32()?, from: r.address()?, to: r.address()? }))?;
                let deltas = r.list(MOST_DELTAS, 4, Reader::i32)?;
                WorldEvent::BossLocal { boss, requests, deltas, kills: r.u32()? }
            }
            BOSS_LEAD => WorldEvent::BossLead,
            BOSS_TAKE => WorldEvent::BossTake,
            BOSS_HIT_BACK => WorldEvent::BossHitBack { boss: r.u32()?, message: r.u32()?, reaction: r.address()?, sensor: r.name()? },
            _ => return None,
        };
        r.0.is_empty().then_some((stage, event))
    }
}

/// How many of the switches, the dead, the stars and the rescued go in a snapshot that must fit in one message.
fn snapshot_fits(snapshot: &Snapshot) -> (usize, usize, usize, usize) {
    let stars = snapshot.stars.len().min(SNAPSHOT_STARS);
    let rescued = snapshot.rescued.len().min(SNAPSHOT_RESCUED);
    // The stage key and kind, the four counts, the two counters, and the two short lists.
    let fixed = 4 + 1 + 4 * 4 + 8 + 4 * stars + 4 * rescued;
    let room = WORLD_MAX.saturating_sub(fixed);
    let switches = snapshot.switches.len().min(SNAPSHOT_SWITCHES).min(room / HELD_SIZE);
    let dead = snapshot.dead.len().min(SNAPSHOT_DEAD).min((room - switches * HELD_SIZE) / 4);
    (switches, dead, stars, rescued)
}

fn write_snapshot(w: &mut Writer, snapshot: &Snapshot) {
    let (switches, dead, stars, rescued) = snapshot_fits(snapshot);
    w.u32(switches as u32);
    for held in &snapshot.switches[..switches] {
        match held.key {
            SwitchKey::Stage { zone, id, global } => {
                w.i32(zone);
                w.i32(id);
                w.u8(u8::from(global));
            }
            SwitchKey::Bit(bit) => {
                w.u32(0);
                w.i32(bit);
                w.u8(WIRE_BIT);
            }
        }
        w.u8(u8::from(held.on));
    }
    w.u32(dead as u32);
    for id in &snapshot.dead[..dead] {
        w.u32(*id);
    }
    w.i32(snapshot.coins);
    w.u32(snapshot.purple_coins);
    w.u32(stars as u32);
    for id in &snapshot.stars[..stars] {
        w.i32(*id);
    }
    w.u32(rescued as u32);
    for id in &snapshot.rescued[..rescued] {
        w.u32(*id);
    }
}

fn read_snapshot(r: &mut Reader) -> Option<Snapshot> {
    let switches = r.list(SNAPSHOT_SWITCHES, HELD_SIZE, |r| {
        let (zone, id, sort, on) = (r.i32()?, r.i32()?, r.u8()?, r.u8()?);
        let key = match sort {
            0 | 1 => SwitchKey::Stage { zone, id, global: sort == 1 },
            WIRE_BIT => SwitchKey::Bit(id),
            _ => return None,
        };
        Some(Held { key, on: on != 0 })
    })?;
    let dead = r.list(SNAPSHOT_DEAD, 4, Reader::u32)?;
    let (coins, purple_coins) = (r.i32()?, r.u32()?);
    let stars = r.list(SNAPSHOT_STARS, 4, Reader::i32)?;
    let rescued = r.list(SNAPSHOT_RESCUED, 4, Reader::u32)?;
    Some(Snapshot { switches, dead, coins, purple_coins, stars, rescued })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_code::at;

    fn snapshot() -> Snapshot {
        Snapshot {
            switches: vec![
                Held { key: SwitchKey::Stage { zone: 3, id: 17, global: false }, on: true },
                Held { key: SwitchKey::Stage { zone: -1, id: 4, global: true }, on: false },
                Held { key: SwitchKey::Bit(9), on: true },
            ],
            dead: vec![0x1234_5679, 7],
            coins: 42,
            purple_coins: 5,
            stars: vec![0, 2],
            rescued: vec![99],
        }
    }

    fn pose(id: u32) -> Pose {
        Pose { id, pos: [1.5f32.to_bits(), (-2.0f32).to_bits(), 0], rotation: 0xC0DE_0001, nerve: at(0x807D_2634), distance: 30.0f32.to_bits() }
    }

    fn every_kind() -> Vec<WorldEvent> {
        vec![
            WorldEvent::Switch { zone: 2, id: 31, global: true, on: false },
            WorldEvent::GlobalSwitch { bit: 12 },
            WorldEvent::StarAppears { id: 1 },
            WorldEvent::StarGot { id: 3 },
            WorldEvent::ActorDead { id: 0xDEAD_BEEF },
            WorldEvent::Snapshot(snapshot()),
            WorldEvent::Snapshot(Snapshot::default()),
            WorldEvent::RaceGoal { frames: 4321 },
            WorldEvent::BubblePop { player: 2 },
            WorldEvent::BubbleRestart,
            WorldEvent::StarKept { id: 5 },
            WorldEvent::PanelFlip { id: 77, side: 1 },
            WorldEvent::BlockStep { id: 79, step: 2 },
            WorldEvent::ObjectBroken { id: 80 },
            WorldEvent::CoinTaken { id: 82 },
            WorldEvent::ChildDown { id: 81 },
            WorldEvent::CloudMade { at: [1.5f32.to_bits(), (-200.0f32).to_bits(), 0] },
            WorldEvent::Checkpoint { id: 6, zone: 2 },
            WorldEvent::Counter { coins: -3, purple: 2, lives: 1 },
            WorldEvent::ActorAppears { id: 9 },
            WorldEvent::Stray { id: 10 },
            WorldEvent::ChestOpened { id: 11 },
            WorldEvent::CageBroken { id: 12 },
            WorldEvent::LumaDone { id: 13 },
            WorldEvent::CometTime { left: 1200 },
            WorldEvent::CubeLanded { id: 80, corner: 5 },
            WorldEvent::StarBits { bits: -50 },
            WorldEvent::Score { points: 300 },
            WorldEvent::Fed { id: 14, bits: 25 },
            WorldEvent::FedSave { index: 7, bits: 25 },
            WorldEvent::Poses { tick: 99, poses: vec![] },
            WorldEvent::Poses { tick: 100, poses: vec![pose(1), pose(2)] },
            WorldEvent::BossState { boss: 0x1234_5679, nerves: vec![at(0x807D_1520), 0, at(0x807D_1958)], parts: 0b101, flags: BOSS_DEAD | BOSS_HIDDEN },
            WorldEvent::BossState { boss: 3, nerves: vec![], parts: 0, flags: 0 },
            WorldEvent::BossMove { boss: 8, words: vec![1.5f32.to_bits(), 2.5f32.to_bits(), 7, 0, 0, 9] },
            WorldEvent::BossHit { boss: 9, message: 4, sensor: "Body".into(), position: [1.0f32.to_bits(), 2.0f32.to_bits(), 3.0f32.to_bits()] },
            WorldEvent::BossLocal {
                boss: 10,
                requests: vec![Request { spine: 0, from: at(0x807D_1C48), to: at(0x807D_1C4C) }, Request { spine: 2, from: 1, to: 2 }],
                deltas: vec![-1, 0, 0x1FF],
                kills: 0b10,
            },
            WorldEvent::BossLead,
            WorldEvent::BossTake,
            WorldEvent::BossHitBack { boss: 11, message: 1, reaction: at(0x8065_D224), sensor: "Body".into() },
        ]
    }

    #[test]
    fn every_kind_comes_back_as_it_went() {
        for event in every_kind() {
            let bytes = event.encode(0xA1B2_C3D4);
            assert_eq!(WorldEvent::decode(&bytes), Some((0xA1B2_C3D4, event.clone())), "{event:?}");
        }
    }

    #[test]
    fn the_stage_comes_first_and_then_the_kind() {
        let bytes = WorldEvent::StarGot { id: 3 }.encode(0x0102_0304);
        assert_eq!(bytes, [1, 2, 3, 4, STAR_GOT, 0, 0, 0, 3]);
    }

    #[test]
    fn what_is_cut_short_is_refused() {
        for event in every_kind() {
            let bytes = event.encode(1);
            for len in 0..bytes.len() {
                assert_eq!(WorldEvent::decode(&bytes[..len]), None, "{event:?} cut to {len}");
            }
        }
    }

    #[test]
    fn what_has_bytes_left_over_is_refused() {
        for event in every_kind() {
            let mut bytes = event.encode(1);
            bytes.push(0);
            assert_eq!(WorldEvent::decode(&bytes), None, "{event:?}");
        }
    }

    #[test]
    fn a_feeding_of_nothing_or_too_much_is_refused() {
        for bits in [0, MOST_FED + 1] {
            assert_eq!(WorldEvent::decode(&WorldEvent::Fed { id: 1, bits }.encode(1)), None);
            assert_eq!(WorldEvent::decode(&WorldEvent::FedSave { index: 1, bits }.encode(1)), None);
        }
        assert_eq!(WorldEvent::decode(&WorldEvent::FedSave { index: MOST_FED_RECORDS, bits: 1 }.encode(1)), None);
    }

    #[test]
    fn poses_are_kept_to_the_most_and_to_the_bytes_there() {
        let many = WorldEvent::Poses { tick: 1, poses: (0..MOST_POSES as u32 + 5).map(pose).collect() };
        let Some((_, WorldEvent::Poses { poses, .. })) = WorldEvent::decode(&many.encode(1)) else { panic!("did not come back") };
        assert_eq!(poses.len(), MOST_POSES);
        let mut bytes = WorldEvent::Poses { tick: 1, poses: vec![pose(1)] }.encode(1);
        bytes[9] = 2;
        assert_eq!(WorldEvent::decode(&bytes), None, "a count of what the bytes do not hold");
    }

    #[test]
    fn a_boss_message_with_too_many_things_or_a_long_name_is_refused() {
        let nerves = WorldEvent::BossState { boss: 1, nerves: vec![5; MOST_NERVES], parts: 0, flags: 0 }.encode(1);
        let mut more = nerves.clone();
        more[9..13].copy_from_slice(&(MOST_NERVES as u32 + 1).to_be_bytes());
        assert!(WorldEvent::decode(&nerves).is_some());
        assert_eq!(WorldEvent::decode(&more), None);
        let mut hit = WorldEvent::BossHit { boss: 1, message: 1, sensor: "Body".into(), position: [0; 3] }.encode(1);
        hit[13] = (MOST_SENSOR_NAME + 1) as u8;
        assert_eq!(WorldEvent::decode(&hit), None);
        let long = WorldEvent::BossHit { boss: 1, message: 1, sensor: "x".repeat(100), position: [0; 3] };
        let Some((_, WorldEvent::BossHit { sensor, .. })) = WorldEvent::decode(&long.encode(1)) else { panic!("did not come back") };
        assert_eq!(sensor.len(), MOST_SENSOR_NAME);
    }

    #[test]
    fn what_is_too_long_is_refused() {
        let mut bytes = WorldEvent::RaceGoal { frames: 1 }.encode(1);
        bytes.resize(WORLD_MAX + 1, 0);
        assert_eq!(WorldEvent::decode(&bytes), None);
    }

    #[test]
    fn an_unknown_kind_or_side_is_refused() {
        assert_eq!(WorldEvent::decode(&[0, 0, 0, 1, 200]), None);
        assert_eq!(WorldEvent::decode(&[0, 0, 0, 1, PANEL_FLIP, 0, 0, 0, 5, 0, 0, 0, 2]), None);
    }

    #[test]
    fn a_list_longer_than_allowed_or_than_the_bytes_is_refused() {
        let mut bytes = WorldEvent::Snapshot(Snapshot::default()).encode(1);
        let switch_count = 5..9;
        bytes[switch_count.clone()].copy_from_slice(&(SNAPSHOT_SWITCHES as u32 + 1).to_be_bytes());
        assert_eq!(WorldEvent::decode(&bytes), None);
        bytes[switch_count].copy_from_slice(&1000u32.to_be_bytes());
        assert_eq!(WorldEvent::decode(&bytes), None);
    }

    #[test]
    fn a_snapshot_of_a_huge_stage_still_fits() {
        let huge = Snapshot {
            switches: (0..10_000).map(|id| Held { key: SwitchKey::Stage { zone: 0, id, global: false }, on: true }).collect(),
            dead: (0..100_000).collect(),
            stars: vec![0; 1000],
            rescued: vec![1; 1000],
            ..Snapshot::default()
        };
        let bytes = WorldEvent::Snapshot(huge).encode(1);
        assert!(bytes.len() <= WORLD_MAX);
        let Some((_, WorldEvent::Snapshot(back))) = WorldEvent::decode(&bytes) else { panic!("did not come back") };
        assert_eq!(back.switches.len(), SNAPSHOT_SWITCHES);
        assert_eq!(back.stars.len(), SNAPSHOT_STARS);
    }

    #[test]
    fn a_stage_is_told_by_its_galaxy_and_scenario() {
        let key = stage_key("HoneyBeeKingdomGalaxy", 2);
        assert_eq!(key, stage_key("HoneyBeeKingdomGalaxy", 2));
        assert_ne!(key, stage_key("HoneyBeeKingdomGalaxy", 1));
        assert_ne!(key, stage_key("HoneyBeeKingdomGalaxy2", 2));
        assert_eq!(stage_key("", 0), 0x811C_9DC5);
    }
}
