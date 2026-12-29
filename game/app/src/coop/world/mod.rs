//! The shared world: what one player does to the stage happens for everyone in it.
//!
//! Hooks catch what this player's game does (a switch turned, a star appearing) and tell the others, each event tagged with the
//! stage it happened in. What the others tell is applied once a frame by calling the game's own functions, with [`applying`] set
//! so that what an applied event sets off is not told back.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};

use sb4_runtime::{Cpu, Mem};

mod actor;
mod blocks;
mod bosses;
mod broken;
mod checkpoints;
mod clouds;
mod coins;
mod comet_time;
mod counters;
mod cubes;
mod deaths;
mod events;
mod fed;
mod lead;
mod mandibug;
mod opened;
mod panels;
mod placed;
mod poses;
mod races;
mod rotation;
mod snapshot;
mod stars;
mod stray;
mod switches;
mod ways;

use events::{SwitchKey, WorldEvent, stage_key};
use placed::Placed;

pub use stars::star_kept;

/// Events waiting to be applied at most, and applied in one frame at most.
const MOST_PENDING: usize = 100_000;
const APPLIED_PER_FRAME: usize = 128;
/// Received messages kept while no frame takes them in.
const MOST_RECEIVED: usize = 4096;

/// The game's room for a function's calls: below the stack pointer, in the frame the hook was called in.
const SCRATCH: u32 = 32;
/// Where in the scratch space the hooks' arguments go.
const SCRATCH_AT: u32 = 8;

#[derive(Default)]
struct World {
    /// This player's stage as [`stage_key`] names it; 0 between stages.
    stage: u32,
    /// Received for this stage, not applied yet, with who sent it.
    pending: VecDeque<(u8, WorldEvent)>,
    /// Each switch as last known here, sent or applied: it is told only when it changes.
    switches: HashMap<SwitchKey, bool>,
    /// The Cosmic Clone generators' switches: a switch area turning one on is shared.
    clone_switches: HashSet<i32>,
    /// The arenas whose way in stands again for this player, by the switch that starts the boss.
    ways: HashSet<(i32, i32, bool)>,
    /// The switches that switch areas turned on here, the boss's own that a timer did, and those off until the player is in again.
    area_switches: HashSet<(i32, i32, bool)>,
    timer_switches: HashSet<(i32, i32, bool)>,
    waiting_switches: HashSet<(i32, i32, bool)>,
    stars_appeared: BTreeSet<i32>,
    /// Ids of the placed actors defeated or taken here.
    dead_ids: BTreeSet<u32>,
    /// Ids of the purple coins, and of those in circles, rails and slides, that anyone took.
    coins_taken: BTreeSet<u32>,
    placed: Placed,
    /// The frame this player's race began.
    race_start: Option<u64>,
    /// Who reached the race's goal, in order.
    race_finished: Vec<String>,
    /// Where each other player was when last looked at, as a stage key.
    remote_stage: HashMap<u8, u32>,
    /// Someone came into this stage since the leader last said who leads.
    newcomer: bool,
    /// The frame this player came into the stage, and this player's Mario.
    stage_since: u64,
    mario: u32,
    /// What everyone counted here, the Silver Stars rescued, and what is opened or done for good.
    counts: counters::Counts,
    rescued: BTreeSet<u32>,
    /// The big Mandibugs whose small one was knocked off.
    childless: BTreeSet<u32>,
    /// The Nigeros that took something in this scene: one may hold a Silver Star rescued elsewhere.
    carriers: Vec<u32>,
    opened: opened::Opened,
    /// Gourmet Luma feedings from other stages that wait for this save.
    fed_saves: fed::Waiting,
    comet_time: comet_time::CometTime,
    follow: poses::Follow,
    lead: lead::Lead,
    bosses: bosses::Bosses,
}

impl World {
    /// A new stage: what was known of the last one goes.
    fn new_stage(&mut self) {
        self.pending.clear();
        self.switches.clear();
        self.stars_appeared.clear();
        self.dead_ids.clear();
        self.coins_taken.clear();
        self.race_start = None;
        self.race_finished.clear();
        self.comet_time = comet_time::CometTime::default();
        self.counts = counters::Counts::default();
        self.rescued.clear();
        self.childless.clear();
        self.opened = opened::Opened::default();
        self.placed.owner = 0;
    }

    /// A new scene: no stage until its first frame names it, and the actors of the last one are gone.
    fn new_scene(&mut self) {
        self.stage = 0;
        self.new_stage();
        self.clone_switches.clear();
        self.ways.clear();
        self.area_switches.clear();
        self.timer_switches.clear();
        self.waiting_switches.clear();
        self.placed = Placed::default();
        self.carriers.clear();
        self.follow.new_scene();
        self.lead.forget();
        self.bosses = bosses::Bosses::default();
        bosses::forget();
    }

    /// Takes in what arrived: the events of this stage wait to be applied, those of others are dropped.
    fn take_in(&mut self, mem: Mem, received: Vec<(u8, Vec<u8>)>) {
        for (from, bytes) in received {
            let Some((stage, event)) = WorldEvent::decode(&bytes).filter(|(_, event)| is_told(event)) else { continue };
            if let WorldEvent::FedSave { index, bits } = event {
                fed::keep(&mut self.fed_saves, index, bits);
                continue;
            }
            if self.stage == 0 || stage != self.stage {
                continue;
            }
            match event {
                WorldEvent::Snapshot(snapshot) => self.pending.extend(snapshot::events(snapshot).map(|event| (from, event))),
                WorldEvent::Poses { tick, poses } => poses::receive(&mut self.placed, &mut self.follow, mem, from, tick, &poses),
                event @ (WorldEvent::BossState { .. }
                | WorldEvent::BossMove { .. }
                | WorldEvent::BossHit { .. }
                | WorldEvent::BossLocal { .. }
                | WorldEvent::BossLead
                | WorldEvent::BossTake
                | WorldEvent::BossHitBack { .. }) => bosses::received(self, mem, from, event),
                event => self.pending.push_back((from, event)),
            }
        }
        while self.pending.len() > MOST_PENDING {
            self.pending.pop_front();
        }
    }
}

static WORLD: LazyLock<Mutex<World>> = LazyLock::new(Mutex::default);
static RECEIVED: Mutex<VecDeque<(u8, Vec<u8>)>> = Mutex::new(VecDeque::new());
/// This player's stage key, for the hooks that ask before taking the lock.
static STAGE: AtomicU32 = AtomicU32::new(0);
static APPLYING: AtomicBool = AtomicBool::new(false);

fn with<R>(f: impl FnOnce(&mut World) -> R) -> R {
    f(&mut WORLD.lock().unwrap())
}

/// What another player's game told, to be applied in the next frame.
pub fn received(from: u8, bytes: Vec<u8>) {
    let mut queue = RECEIVED.lock().unwrap();
    if queue.len() >= MOST_RECEIVED {
        // A game that stood still for long must still learn that another took the bosses.
        let oldest = queue.iter().position(|(_, bytes)| !matches!(WorldEvent::decode(bytes), Some((_, WorldEvent::BossTake))));
        queue.remove(oldest.unwrap_or(0));
    }
    queue.push_back((from, bytes));
}

/// Once a frame on the game's thread, after the players' states were exchanged.
pub fn frame(c: &mut Cpu, stage: &str, scenario: u8, mario: u32) {
    super::party::frame(c, stage, scenario, mario);
    if !super::active() {
        return;
    }
    let key = if super::place::in_stage(stage) { stage_key(stage, scenario) } else { 0 };
    let received: Vec<_> = RECEIVED.lock().unwrap().drain(..).collect();
    let events = with(|w| {
        if key != w.stage {
            w.stage = key;
            w.stage_since = crate::warp::frame();
            STAGE.store(key, Ordering::Release);
            w.new_stage();
        }
        w.mario = mario;
        w.take_in(c.mem, received);
        let boss_scene = w.bosses.scene_plays(c.mem);
        let in_scene = mandibug::in_scene(c.mem, &w.placed);
        next_events(&mut w.pending, boss_scene, &in_scene)
    });
    fed::add_waiting(c);
    if !events.is_empty() {
        APPLYING.store(true, Ordering::Release);
        for (from, event) in events {
            apply(c, from, event);
        }
        APPLYING.store(false, Ordering::Release);
    }
    if !is_shared() {
        return;
    }
    panels::watch(c);
    blocks::watch(c);
    cubes::watch(c);
    broken::watch(c);
    mandibug::watch(c);
    deaths::watch(c);
    poses::frame(c, key, mario);
    bosses::frame(c, key, mario);
    snapshot::offer(c);
}

/// The events to apply in this frame. What may start a scene of its own, a launch star's or a Power Star's, waits for the end of a
/// boss's scene: with both at once neither ends. So does the defeat of an enemy that is in a scene of its own here.
fn next_events(pending: &mut VecDeque<(u8, WorldEvent)>, boss_scene: bool, in_scene: &BTreeSet<u32>) -> Vec<(u8, WorldEvent)> {
    let waits = |event: &WorldEvent| match event {
        WorldEvent::Switch { .. } | WorldEvent::StarAppears { .. } => boss_scene || !in_scene.is_empty(),
        WorldEvent::ActorDead { id } => in_scene.contains(id),
        _ => false,
    };
    let (mut now, mut later) = (Vec::new(), VecDeque::new());
    for (from, event) in pending.drain(..) {
        if now.len() < APPLIED_PER_FRAME && !waits(&event) {
            now.push((from, event));
        } else {
            later.push_back((from, event));
        }
    }
    *pending = later;
    now
}

fn apply(c: &mut Cpu, from: u8, event: WorldEvent) {
    match event {
        WorldEvent::Switch { zone, id, global, on } => switches::apply(c, SwitchKey::Stage { zone, id, global }, on),
        WorldEvent::GlobalSwitch { bit } => switches::apply(c, SwitchKey::Bit(bit), true),
        WorldEvent::StarAppears { id } => stars::appears(c, id),
        WorldEvent::StarGot { id } => stars::got(c, from, id),
        WorldEvent::StarKept { id } => stars::kept(c, from, id),
        WorldEvent::ActorDead { id } => deaths::apply_dead(c, id),
        WorldEvent::ActorAppears { id } => deaths::apply_appears(c, id),
        WorldEvent::PanelFlip { id, side } => panels::apply(c, id, side),
        WorldEvent::BlockStep { id, step } => blocks::apply(c, from, id, step),
        WorldEvent::CubeLanded { id, corner } => cubes::apply(from, id, corner),
        WorldEvent::ObjectBroken { id } => broken::apply(c, id),
        WorldEvent::CoinTaken { id } => coins::apply(c, id),
        WorldEvent::ChildDown { id } => mandibug::apply(c, id),
        WorldEvent::CloudMade { at } => clouds::apply(c, at),
        WorldEvent::Checkpoint { id, zone } => checkpoints::apply(c, from, id, zone),
        WorldEvent::RaceGoal { frames } => races::apply(from, frames),
        WorldEvent::BubblePop { player } => super::bubble::pop_received(player),
        WorldEvent::BubbleRestart => super::bubble::restart_received(),
        WorldEvent::Counter { coins, purple, lives } => counters::apply_counter(c, coins, purple, lives),
        WorldEvent::StarBits { bits } => counters::apply_star_bits(c, bits),
        WorldEvent::Score { points } => counters::apply_score(c, points),
        WorldEvent::CometTime { left } => comet_time::apply(left),
        WorldEvent::Stray { id } => stray::apply(c, id),
        WorldEvent::ChestOpened { id } => opened::apply_chest(c, id),
        WorldEvent::CageBroken { id } => opened::apply_cage(c, id),
        WorldEvent::LumaDone { id } => opened::apply_luma(c, id),
        WorldEvent::Fed { id, bits } => fed::apply(c, id, bits),
        // Taken in when they arrive.
        WorldEvent::Poses { .. }
        | WorldEvent::BossState { .. }
        | WorldEvent::BossMove { .. }
        | WorldEvent::BossHit { .. }
        | WorldEvent::BossLocal { .. }
        | WorldEvent::BossLead
        | WorldEvent::BossTake
        | WorldEvent::BossHitBack { .. }
        | WorldEvent::FedSave { .. }
        | WorldEvent::Snapshot(_) => {}
    }
}

/// A scene is being made: nothing of the last one stands, and switches set while this one loads stay each player's own.
pub fn scene_made() {
    super::party::scene_made();
    STAGE.store(0, Ordering::Release);
    with(World::new_scene);
}

/// What another player did is being applied now: it is not this player's own doing.
pub fn applying() -> bool {
    APPLYING.load(Ordering::Acquire)
}

/// The players of this session have one world between them.
fn is_shared() -> bool {
    super::active() && !super::worlds_apart()
}

/// Whether an event goes between the players: in a race only who got what, and in what time.
fn is_told(event: &WorldEvent) -> bool {
    is_news(event) || !super::worlds_apart()
}

/// Said of a player, and changes nothing in another's world.
fn is_news(event: &WorldEvent) -> bool {
    matches!(event, WorldEvent::StarGot { .. } | WorldEvent::StarKept { .. } | WorldEvent::RaceGoal { .. })
}

/// Tells everyone in this stage.
pub(super) fn send(event: WorldEvent) {
    send_to_whom(None, event);
}

pub(super) fn send_to(player: u8, event: WorldEvent) {
    send_to_whom(Some(player), event);
}

/// This player touched the bubble of `player`.
pub(super) fn bubble_popped(player: u8) {
    send_to(player, WorldEvent::BubblePop { player: u32::from(player) });
}

/// No one is left up to pop the bubbles: everyone in this stage starts it again.
pub(super) fn bubble_restart() {
    send(WorldEvent::BubbleRestart);
}

/// Tells everyone in this stage what the next such message replaces, without waiting for it to arrive.
pub(super) fn send_fast(event: WorldEvent) {
    let stage = STAGE.load(Ordering::Acquire);
    if applying() || stage == 0 || !super::active() || !is_told(&event) {
        return;
    }
    if let Some(coop) = super::COOP.lock().unwrap().as_ref() {
        coop.session.send_world_fast(&event.encode(stage));
    }
}

/// Runs what the game is asked to do for another player's doing, so that what it sets off is not told back.
fn while_applying(f: impl FnOnce()) {
    APPLYING.store(true, Ordering::Release);
    f();
    APPLYING.store(false, Ordering::Release);
}

/// This player's doing is the others' news: not what was done for another player, and in a stage.
fn tells_others() -> bool {
    !applying() && STAGE.load(Ordering::Acquire) != 0 && super::active()
}

fn send_to_whom(to: Option<u8>, event: WorldEvent) {
    let stage = STAGE.load(Ordering::Acquire);
    if !tells_others() || !is_told(&event) {
        return;
    }
    if let Some(coop) = super::COOP.lock().unwrap().as_ref() {
        coop.session.send_world(to, &event.encode(stage));
    }
}

/// This player's id and each other player's stage key as they last said, 0 for those in no stage.
fn whereabouts() -> Option<(u8, Vec<(u8, u32)>)> {
    let guard = super::COOP.lock().unwrap();
    let coop = guard.as_ref()?;
    let me = coop.session.my_id()?;
    let others = coop.infos.iter().filter(|(id, _)| **id != me).map(|(&id, info)| (id, info_key(info))).collect();
    Some((me, others))
}

fn info_key(info: &sb4_coop::Info) -> u32 {
    if super::place::in_stage(&info.stage) { stage_key(&info.stage, info.scenario as u8) } else { 0 }
}

/// What a player's name is for the notices; this player's own too.
fn who(player: u8) -> String {
    let name = super::name_of(player);
    if name.is_empty() { "someone".into() } else { name }
}

fn my_name() -> String {
    super::COOP.lock().unwrap().as_ref().map_or_else(String::new, |coop| coop.name.clone())
}

fn notice(text: &str) {
    sb4_render::coop_panel::notice(text);
}

/// Calls the game function at `addr` (a virtual one too) with these arguments and gives back its result, every register as it was.
fn call_at(c: &mut Cpu, addr: u32, args: &[u32]) -> u32 {
    let saved = c.save_registers();
    c.r[1] -= 128;
    for (i, a) in args.iter().enumerate() {
        c.r[3 + i] = *a;
    }
    c.call_indirect(addr);
    let out = c.r[3];
    c.restore_registers(&saved);
    out
}

/// Runs `f` with room for its arguments in guest memory, at the address it is given.
fn with_scratch<R>(c: &mut Cpu, f: impl FnOnce(&mut Cpu, u32) -> R) -> R {
    c.r[1] -= SCRATCH;
    let at = c.r[1] + SCRATCH_AT;
    let out = f(c, at);
    c.r[1] += SCRATCH;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_star_waits_for_the_end_of_a_bosss_scene() {
        let switch = (1, WorldEvent::Switch { zone: 3, id: 1020, global: true, on: true });
        let bits = (1, WorldEvent::StarBits { bits: 1 });
        let mut pending = VecDeque::from([switch.clone(), bits.clone()]);
        assert_eq!(next_events(&mut pending, true, &BTreeSet::new()), vec![bits]);
        assert_eq!(next_events(&mut pending, false, &BTreeSet::new()), vec![switch]);
        assert!(pending.is_empty());
    }

    #[test]
    fn a_race_tells_of_stars_and_times_only() {
        assert!(is_news(&WorldEvent::StarGot { id: 1 }) && is_news(&WorldEvent::RaceGoal { frames: 1 }));
        assert!(!is_news(&WorldEvent::StarAppears { id: 1 }) && !is_news(&WorldEvent::ActorDead { id: 1 }));
    }

    #[test]
    fn an_enemy_in_its_own_scene_here_is_defeated_after_it() {
        let (it, another) = ((1, WorldEvent::ActorDead { id: 7 }), (1, WorldEvent::ActorDead { id: 9 }));
        let mut pending = VecDeque::from([it.clone(), another.clone()]);
        assert_eq!(next_events(&mut pending, false, &BTreeSet::from([7])), vec![another]);
        assert_eq!(next_events(&mut pending, false, &BTreeSet::new()), vec![it]);
    }
}
