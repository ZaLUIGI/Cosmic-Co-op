//! What this player's game does in a round, once a frame: goes to the round's map and says it is there, holds the seekers while
//! the hiders hide, watches the round when it began without them, keeps the places to return to, claims catches, and plays the
//! round's end. What to do is worked out first ([`plan`]) and done after, so that nothing is held while the game runs.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use sb4_coop::party::{CATCH_REACH, MAPS, Phase, Refusal, Request, ReturnLimits, Role, SCENARIO, SEEKER_REACH, State};
use sb4_render::coop_panel::PartyReturns;
use sb4_runtime::{Cpu, Mem};

use super::seeing::{Other, distance, others};
use super::{ask, clock_ms, effects, host, left_ms, with};
use crate::coop::{COOP, spectate};

/// `LiveActor`: where it stands and which way gravity pulls.
const ACTOR_POSITION: u32 = 0x14;
const ACTOR_GRAVITY: u32 = 0x44;
/// `MarioActor`: his middle, his health, the death counter and whether he is carried; in the mover, the status bits.
const MARIO_MIDDLE: u32 = 0x5F4;
const MARIO_LIFE: u32 = 0x6B0;
const MARIO_DEATH_COUNT: u32 = 0x6B4;
const MARIO_CARRIED: u32 = 0xE24;

/// Frames (60 to the second) before a stage change is asked for again.
const RETRY_FRAMES: u64 = 900;
/// Frames after the scene is made before the stage counts as loaded.
const LOADED_AFTER: u64 = 90;
/// Frames of a new scene its opening takes, before a seeker is held or a watcher's camera moves.
const OPENING_FRAMES: u64 = 240;
/// Nobody is caught this soon after Seek begins, and a catch is claimed again at this gap.
const GRACE_MS: u64 = 2_000;
const CLAIM_GAP_MS: u64 = 1_000;
/// The sound's choice in the timer's ticks and swells: see [`effects::Tick`].
const SWELLS: [u32; 5] = [300, 180, 60, 30, 10];
const LAST_TICKS: u32 = 10;
/// A returning player is put down this far above the place, along its up.
pub(super) const RETURN_RISE: f32 = 120.0;
const FILE_SELECT: &str = "FileSelect";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Spot {
    pub pos: [f32; 3],
    pub up: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Flag {
    spot: Spot,
    id: u32,
    zone: u32,
}

/// What to do now.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Act {
    Restart,
    GoTo { galaxy: String, scenario: u8 },
    Loaded(u16),
    Watch(u8),
    StopWatching,
    Notice(String),
    Freeze,
    Unfreeze,
    Jingle { won: bool },
    LobbyMusic,
    RaceEnd { won: bool },
    RaceKill,
    Tick(u8),
    Claim { hider: u8, seeker: u8 },
    Return(Spot),
}

#[derive(Default)]
pub(super) struct Flow {
    scene: u32,
    scene_frame: u64,
    travel_round: u16,
    travel_scene: u32,
    travel_frame: u64,
    loaded_sent: bool,
    home: Option<(String, u8)>,
    watching: bool,
    watch_last: Option<u8>,
    spots_round: u16,
    start: Option<Spot>,
    flags: Vec<Flag>,
    limits: ReturnLimits,
    frozen: bool,
    jingle_round: u16,
    jingle_on: bool,
    pub(super) race: effects::Race,
    tick_phase: Phase,
    tick_left: u32,
    died_scene: Option<u32>,
    claim_sent: HashMap<u8, u64>,
    return_to: Option<u8>,
    seek_began: u64,
    last_phase: Phase,
}

impl Flow {
    pub(super) fn scene(&self) -> u32 {
        self.scene
    }
}

static FLOW: Mutex<Option<Flow>> = Mutex::new(None);

pub(super) fn flow() -> MutexGuard<'static, Option<Flow>> {
    FLOW.lock().unwrap_or_else(|e| e.into_inner())
}

fn with_flow<R>(f: impl FnOnce(&mut Flow) -> R) -> R {
    f(flow().get_or_insert_with(Flow::default))
}

/// A session ends: nothing of the round is kept.
pub(super) fn forget() {
    let was_frozen = with_flow(|f| std::mem::take(&mut f.frozen));
    *flow() = None;
    effects::hold_released(was_frozen);
}

/// A new scene: its control is the game's again, and its own pieces are not made yet.
pub fn scene_made() {
    with_flow(|f| {
        f.scene += 1;
        f.scene_frame = crate::warp::frame();
        f.frozen = false;
        f.race = effects::Race::default();
    });
}

/// This player died: once a scene, a hider in Seek is out.
pub(super) fn died() {
    let round = with(|s| {
        (s.view.phase == Phase::Seek && s.view.role_of(super::ME.load(std::sync::atomic::Ordering::Acquire)) == Role::Hider).then_some(s.view.round)
    });
    let Some(round) = round else { return };
    let first = with_flow(|f| f.died_scene.replace(f.scene) != Some(f.scene));
    if first {
        ask(Request::Out { round });
    }
}

pub(super) fn return_to(to: u8) {
    with_flow(|f| f.return_to = Some(to));
}

pub(super) fn watching() -> bool {
    with_flow(|f| f.watching)
}

pub(super) fn returns(role: Role) -> PartyReturns {
    let now = clock_ms();
    with_flow(|f| PartyReturns { left: f.limits.left(role), wait_secs: f.limits.wait_secs(now) as u32, flags: f.flags.len().min(255) as u8 })
}

/// A checkpoint flag this player touched in a round is a place to return to.
pub fn note_flag(mem: Mem, mario: u32, id: u32, zone: u32) {
    if !super::playing() || !Mem::is_ram(mario + ACTOR_GRAVITY, 12) {
        return;
    }
    let spot = spot_of(mem, mario);
    with_flow(|f| {
        if !f.watching && !f.flags.iter().any(|flag| flag.id == id && flag.zone == zone) {
            f.flags.push(Flag { spot, id, zone });
        }
    });
}

fn spot_of(mem: Mem, actor: u32) -> Spot {
    let read = |at: u32| [mem.rf32(at), mem.rf32(at + 4), mem.rf32(at + 8)];
    let down = read(actor + ACTOR_GRAVITY);
    let length = down.iter().map(|v| v * v).sum::<f32>().sqrt();
    let up = if length > 1e-3 { down.map(|v| -v / length) } else { [0.0, 1.0, 0.0] };
    Spot { pos: read(actor + ACTOR_POSITION), up }
}

/// What the frame has to know of the game and of the party.
pub(super) struct Inputs {
    pub view: State,
    pub me: u8,
    pub left_ms: u32,
    pub stage: String,
    pub scenario: u8,
    pub vi: u64,
    pub now: u64,
    pub standing: bool,
    pub alive: bool,
    pub spot: Spot,
    pub middle: [f32; 3],
    pub others: Vec<Other>,
    pub spectating: bool,
}

/// The game's frame, while Mario updates.
pub fn frame(c: &mut Cpu, stage: &str, scenario: u8, mario: u32) {
    if !crate::coop::active() {
        effects::release_if_held(c);
        return;
    }
    if !Mem::is_ram(mario + MARIO_MIDDLE + 12, 4) {
        return;
    }
    let mem = c.mem;
    let middle = [mem.rf32(mario + MARIO_MIDDLE), mem.rf32(mario + MARIO_MIDDLE + 4), mem.rf32(mario + MARIO_MIDDLE + 8)];
    let me = super::ME.load(std::sync::atomic::Ordering::Acquire);
    let (view, left) = with(|s| {
        host::note_middle(s, stage, scenario, middle);
        (s.view.clone(), left_ms(s))
    });
    let others = COOP.lock().unwrap().as_ref().map(others).unwrap_or_default();
    let alive = mem.r32(mario + MARIO_LIFE) != 0
        && mem.r32(mario + MARIO_DEATH_COUNT) == 0
        && mem.r8(mario + MARIO_CARRIED) == 0
        && !crate::talk::demo_going();
    let inputs = Inputs {
        view,
        me,
        left_ms: left,
        stage: stage.to_owned(),
        scenario,
        vi: crate::warp::frame(),
        now: clock_ms(),
        standing: crate::coop::warp_to::standing(mem, mario),
        alive,
        spot: spot_of(mem, mario),
        middle,
        others,
        spectating: spectate::spectating(),
    };
    let acts = with_flow(|f| plan(f, &inputs));
    for act in acts {
        effects::perform(c, mario, act);
    }
}

fn map_of(map: u8) -> Option<(&'static str, &'static str)> {
    MAPS.get(usize::from(map).wrapping_sub(1)).copied()
}

/// What this frame asks for. Pure: the game is only read, in `i`.
pub(super) fn plan(f: &mut Flow, i: &Inputs) -> Vec<Act> {
    let mut acts = Vec::new();
    let phase = i.view.phase;
    if matches!(phase, Phase::Off | Phase::Lobby) {
        f.travel_round = 0;
        f.loaded_sent = false;
    }
    if i.stage.is_empty() || i.stage == FILE_SELECT {
        return acts;
    }
    let role = i.view.role_of(i.me);
    let map = map_of(i.view.map);
    let there = map.is_some_and(|(galaxy, _)| i.stage == galaxy && i.scenario == SCENARIO);
    let arrived = f.scene > f.travel_scene;
    travel(f, i, &mut acts, map, there);
    if phase == Phase::Loading && f.travel_round == i.view.round && !f.loaded_sent && arrived && there && i.vi > f.scene_frame + LOADED_AFTER {
        f.loaded_sent = true;
        acts.push(Act::Loaded(i.view.round));
    }
    let watch = matches!(phase, Phase::Loading | Phase::Hide | Phase::Seek) && role == Role::None && i.view.round > 0;
    let settled = i.vi > f.scene_frame + OPENING_FRAMES;
    follow_players(f, i, &mut acts, watch && there && settled, watch);
    spots(f, i, there && !watch && arrived);
    let freeze = ((phase == Phase::Hide && role == Role::Seeker) || (watch && settled)) && arrived && there;
    if freeze {
        acts.push(Act::Freeze);
        f.frozen = true;
    } else if std::mem::take(&mut f.frozen) {
        acts.push(Act::Unfreeze);
    }
    ending(f, i, &mut acts, role);
    ticks(f, i, &mut acts);
    if phase == Phase::Seek && f.last_phase != Phase::Seek {
        f.seek_began = i.now;
    }
    f.last_phase = phase;
    claims(f, i, &mut acts, role);
    if let Some(to) = f.return_to.take() {
        acts.push(returning(f, i, role, to));
    }
    acts
}

fn travel(f: &mut Flow, i: &Inputs, acts: &mut Vec<Act>, map: Option<(&'static str, &'static str)>, there: bool) {
    let phase = i.view.phase;
    let go = |acts: &mut Vec<Act>| {
        if let Some((galaxy, _)) = map {
            acts.push(Act::GoTo { galaxy: galaxy.to_owned(), scenario: SCENARIO });
        }
    };
    let begin = |f: &mut Flow| {
        f.travel_round = i.view.round;
        f.travel_scene = f.scene;
        f.travel_frame = i.vi;
    };
    let stuck = i.vi > f.travel_frame + RETRY_FRAMES;
    if phase == Phase::Loading && f.travel_round != i.view.round {
        begin(f);
        f.loaded_sent = false;
        if f.home.is_none() {
            f.home = Some((i.stage.clone(), i.scenario));
        }
        if there { acts.push(Act::Restart) } else { go(acts) }
    } else if phase == Phase::Loading && f.scene == f.travel_scene && stuck {
        f.travel_round = 0;
    } else if matches!(phase, Phase::Loading | Phase::Hide | Phase::Seek) && !there && stuck {
        begin(f);
        go(acts);
    } else if matches!(phase, Phase::Off | Phase::Lobby)
        && let Some((galaxy, scenario)) = f.home.take()
        && (galaxy != i.stage || scenario != i.scenario)
    {
        acts.push(Act::GoTo { galaxy, scenario });
    }
}

/// A player who came in mid-round watches the others until the next round counts them in.
fn follow_players(f: &mut Flow, i: &Inputs, acts: &mut Vec<Act>, may_pick: bool, watch: bool) {
    if may_pick && !i.spectating {
        let candidates: Vec<u8> =
            i.others.iter().filter(|o| o.stage == i.stage && o.scenario == i.scenario && i.view.role_of(o.id) != Role::None).map(|o| o.id).collect();
        if let Some(next) = next_to_watch(&candidates, f.watch_last) {
            if !f.watching {
                acts.push(Act::Notice("A round is on: watching until the next one (Tab: the next player)".to_owned()));
            }
            acts.push(Act::Watch(next));
            f.watch_last = Some(next);
            f.watching = true;
        }
    } else if !watch && f.watching {
        f.watching = false;
        f.watch_last = None;
        acts.push(Act::StopWatching);
    }
}

/// The player after `last` in id order, going round; the first when there was none.
pub(super) fn next_to_watch(candidates: &[u8], last: Option<u8>) -> Option<u8> {
    let mut sorted = candidates.to_vec();
    sorted.sort_unstable();
    last.and_then(|last| sorted.iter().copied().find(|&id| id > last)).or_else(|| sorted.first().copied())
}

/// Where each round's returns go: the start is where the player first stands on the ground in it (the arrival glides in from
/// the sky first).
fn spots(f: &mut Flow, i: &Inputs, in_the_stage: bool) {
    if f.spots_round != i.view.round {
        f.spots_round = i.view.round;
        f.start = None;
        f.flags.clear();
        f.limits.reset();
    }
    if i.view.phase.playing() && in_the_stage && f.start.is_none() && i.standing {
        f.start = Some(i.spot);
    }
}

/// The round's end plays the race's jingle for each side, the stage's music again in the lobby, and the race's goal for the winners.
fn ending(f: &mut Flow, i: &Inputs, acts: &mut Vec<Act>, role: Role) {
    let phase = i.view.phase;
    if phase == Phase::Off {
        f.jingle_round = 0;
    }
    let won = side_won(&i.view, i.me);
    if phase == Phase::End && f.jingle_round != i.view.round && role != Role::None {
        f.jingle_round = i.view.round;
        f.jingle_on = true;
        acts.push(Act::Jingle { won });
    } else if f.jingle_on && phase != Phase::End {
        f.jingle_on = false;
        if phase == Phase::Lobby {
            acts.push(Act::LobbyMusic);
        }
    }
    let ours = f.race.made_in(f.scene);
    if phase == Phase::End && i.view.winner != 0 && ours && f.race.shown != i.view.round {
        f.race.shown = i.view.round;
        f.race.killed = false;
        acts.push(Act::RaceEnd { won });
    } else if phase != Phase::End && ours && f.race.shown != 0 && !f.race.killed {
        f.race.killed = true;
        acts.push(Act::RaceKill);
    }
}

/// Whether the player's side won: a player with no part in the round counts as a winner.
pub(super) fn side_won(state: &State, me: u8) -> bool {
    match state.member(me) {
        Some(m) if m.role != Role::None => {
            if state.winner == 1 {
                m.role == Role::Seeker && m.free_secs == 0
            } else {
                m.role == Role::Hider
            }
        }
        _ => true,
    }
}

/// The timer's sounds: a tick each second of the last ten, quicker from six and from two, and a swell as the clock grows.
fn ticks(f: &mut Flow, i: &Inputs, acts: &mut Vec<Act>) {
    let phase = i.view.phase;
    let timed = phase.playing();
    let left = i.left_ms.div_ceil(1000);
    if timed && f.tick_phase == phase && left < f.tick_left {
        if SWELLS.contains(&left) {
            acts.push(Act::Tick(effects::Tick::SWELL));
        }
        if (1..=LAST_TICKS).contains(&left) {
            acts.push(Act::Tick(match left {
                ..=2 => effects::Tick::QUICKEST,
                3..=6 => effects::Tick::QUICK,
                _ => effects::Tick::SLOW,
            }));
        }
    }
    f.tick_phase = if timed { phase } else { Phase::Off };
    f.tick_left = left;
}

/// A catch seen from here: a seeker's middle on a hider's, in one stage. Either of the two claims it, once a second.
fn claims(f: &mut Flow, i: &Inputs, acts: &mut Vec<Act>, role: Role) {
    if i.view.phase != Phase::Seek {
        f.claim_sent.clear();
        return;
    }
    if i.now < f.seek_began + GRACE_MS || !matches!(role, Role::Seeker | Role::Hider) {
        return;
    }
    for o in i.others.iter().filter(|o| o.stage == i.stage && o.scenario == i.scenario) {
        let theirs = i.view.role_of(o.id);
        let pair = match (role, theirs) {
            (Role::Seeker, Role::Hider) => (o.id, i.me),
            (Role::Hider, Role::Seeker) => (i.me, o.id),
            _ => continue,
        };
        let waited = f.claim_sent.get(&o.id).is_none_or(|at| i.now >= at + CLAIM_GAP_MS);
        if waited && distance(i.middle, o.middle) <= CATCH_REACH {
            f.claim_sent.insert(o.id, i.now);
            acts.push(Act::Claim { hider: pair.0, seeker: pair.1 });
        }
    }
}

/// The Return button: to the round's start or a checkpoint, if the round's limits let it.
fn returning(f: &mut Flow, i: &Inputs, role: Role, to: u8) -> Act {
    let spot = if to == 0 { f.start } else { f.flags.get(usize::from(to) - 1).map(|flag| flag.spot) };
    let phase = i.view.phase;
    if !phase.playing() || role == Role::None || f.watching {
        return Act::Notice(Refusal::NotNow.text());
    }
    let near = i.others.iter().any(|o| {
        i.view.role_of(o.id) == Role::Seeker && map_of(i.view.map).is_some_and(|m| o.stage == m.0) && distance(i.spot.pos, o.feet) < SEEKER_REACH
    });
    match f.limits.check(phase, role, i.now, i.alive, spot.is_some(), near) {
        Ok(()) => {
            f.limits.spend(i.now);
            Act::Return(spot.unwrap_or_default())
        }
        Err(why) => Act::Notice(why.text()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_coop::party::Member;

    fn member(id: u8, role: Role) -> Member {
        Member { id, role, ..Member::default() }
    }

    fn inputs(phase: Phase, stage: &str) -> Inputs {
        let view = State { phase, round: 1, map: 1, members: vec![member(0, Role::Hider), member(1, Role::Seeker)], ..State::default() };
        Inputs {
            view,
            me: 0,
            left_ms: 30_000,
            stage: stage.to_owned(),
            scenario: 1,
            vi: 1_000,
            now: 50_000,
            standing: true,
            alive: true,
            spot: Spot::default(),
            middle: [0.0; 3],
            others: Vec::new(),
            spectating: false,
        }
    }

    fn other(id: u8, stage: &str, middle: [f32; 3]) -> Other {
        Other { id, stage: stage.to_owned(), scenario: 1, feet: [middle[0], middle[1] - 70.0, middle[2]], middle }
    }

    #[test]
    fn loading_goes_to_the_map_once_and_again_after_a_quiet_quarter_minute() {
        let mut f = Flow::default();
        let mut i = inputs(Phase::Loading, "HomeGalaxy");
        assert_eq!(plan(&mut f, &i), [Act::GoTo { galaxy: "TropicalResortGalaxy".into(), scenario: 1 }]);
        assert!(plan(&mut f, &i).is_empty(), "asked once");
        i.vi += RETRY_FRAMES + 1;
        assert!(plan(&mut f, &i).is_empty(), "the ask is taken back first");
        assert_eq!(plan(&mut f, &i).len(), 1, "then asked again");
        assert_eq!(f.home, Some(("HomeGalaxy".to_owned(), 1)));
    }

    #[test]
    fn already_in_the_map_the_stage_starts_again() {
        let mut f = Flow::default();
        let i = inputs(Phase::Loading, "TropicalResortGalaxy");
        assert_eq!(plan(&mut f, &i), [Act::Restart]);
    }

    #[test]
    fn loaded_is_told_a_moment_into_the_new_scene() {
        let mut f = Flow::default();
        let mut i = inputs(Phase::Loading, "HomeGalaxy");
        plan(&mut f, &i);
        f.scene += 1;
        f.scene_frame = i.vi;
        i.stage = "TropicalResortGalaxy".into();
        assert!(plan(&mut f, &i).is_empty(), "too soon");
        i.vi += LOADED_AFTER + 1;
        assert_eq!(plan(&mut f, &i), [Act::Loaded(1)]);
        assert!(plan(&mut f, &i).is_empty());
    }

    #[test]
    fn the_lobby_sends_the_player_home() {
        let mut f = Flow { home: Some(("HomeGalaxy".into(), 2)), ..Flow::default() };
        let i = inputs(Phase::Lobby, "TropicalResortGalaxy");
        assert_eq!(plan(&mut f, &i), [Act::GoTo { galaxy: "HomeGalaxy".into(), scenario: 2 }]);
        assert!(f.home.is_none());
    }

    #[test]
    fn nothing_is_asked_of_the_file_select() {
        let mut f = Flow::default();
        assert!(plan(&mut f, &inputs(Phase::Loading, "FileSelect")).is_empty());
        assert!(plan(&mut f, &inputs(Phase::Loading, "")).is_empty());
    }

    #[test]
    fn a_seeker_is_held_in_hide_and_let_go_after() {
        let mut f = Flow { scene: 2, travel_scene: 1, ..Flow::default() };
        let mut i = inputs(Phase::Hide, "TropicalResortGalaxy");
        i.me = 1;
        assert!(plan(&mut f, &i).contains(&Act::Freeze));
        i.view.phase = Phase::Seek;
        assert_eq!(plan(&mut f, &i).first(), Some(&Act::Unfreeze));
    }

    #[test]
    fn a_catch_is_claimed_by_either_side_at_reach_and_not_again_for_a_second() {
        let mut f = Flow { scene: 2, travel_scene: 1, last_phase: Phase::Seek, ..Flow::default() };
        let mut i = inputs(Phase::Seek, "TropicalResortGalaxy");
        i.others = vec![other(1, "TropicalResortGalaxy", [100.0, 0.0, 0.0])];
        assert_eq!(plan(&mut f, &i), [Act::Claim { hider: 0, seeker: 1 }], "a hider claims too");
        i.now += 500;
        assert!(plan(&mut f, &i).is_empty());
        i.now += 600;
        assert_eq!(plan(&mut f, &i).len(), 1);
        i.others = vec![other(1, "TropicalResortGalaxy", [CATCH_REACH + 1.0, 0.0, 0.0])];
        i.now += 2000;
        assert!(plan(&mut f, &i).is_empty(), "out of reach");
    }

    #[test]
    fn a_watcher_follows_the_players_in_turn() {
        assert_eq!(next_to_watch(&[3, 1, 2], None), Some(1));
        assert_eq!(next_to_watch(&[3, 1, 2], Some(1)), Some(2));
        assert_eq!(next_to_watch(&[3, 1, 2], Some(3)), Some(1));
        assert_eq!(next_to_watch(&[], Some(3)), None);
    }

    #[test]
    fn the_start_is_where_the_player_first_stands_in_the_round() {
        let mut f = Flow { scene: 2, travel_scene: 1, ..Flow::default() };
        let mut i = inputs(Phase::Hide, "TropicalResortGalaxy");
        i.standing = false;
        plan(&mut f, &i);
        assert!(f.start.is_none());
        i.standing = true;
        i.spot.pos = [1.0, 2.0, 3.0];
        plan(&mut f, &i);
        i.spot.pos = [9.0, 9.0, 9.0];
        plan(&mut f, &i);
        assert_eq!(f.start.map(|s| s.pos), Some([1.0, 2.0, 3.0]));
    }

    #[test]
    fn return_goes_to_the_start_inside_the_limits() {
        let mut f = Flow { scene: 2, travel_scene: 1, ..Flow::default() };
        let mut i = inputs(Phase::Hide, "TropicalResortGalaxy");
        i.spot.pos = [1.0, 2.0, 3.0];
        plan(&mut f, &i);
        f.return_to = Some(0);
        assert_eq!(plan(&mut f, &i), [Act::Return(Spot { pos: [1.0, 2.0, 3.0], up: [0.0; 3] })]);
        f.return_to = Some(2);
        assert_eq!(plan(&mut f, &i), [Act::Notice("That place isn't known yet".into())]);
        i.others = vec![other(1, "TropicalResortGalaxy", [1.0, 72.0, 3.0])];
        f.return_to = Some(0);
        assert_eq!(plan(&mut f, &i), [Act::Notice("A seeker is too close to return".into())]);
    }

    #[test]
    fn the_end_plays_the_jingle_once_and_the_stage_music_comes_back_in_the_lobby() {
        let mut f = Flow { scene: 2, travel_scene: 1, ..Flow::default() };
        let mut i = inputs(Phase::End, "TropicalResortGalaxy");
        i.view.winner = 2;
        assert_eq!(plan(&mut f, &i), [Act::Jingle { won: true }]);
        assert!(plan(&mut f, &i).is_empty());
        i.view.phase = Phase::Lobby;
        assert_eq!(plan(&mut f, &i), [Act::LobbyMusic]);
    }

    #[test]
    fn the_timer_ticks_in_the_last_ten_seconds() {
        let mut f = Flow { scene: 2, travel_scene: 1, ..Flow::default() };
        let mut i = inputs(Phase::Seek, "TropicalResortGalaxy");
        i.left_ms = 11_000;
        plan(&mut f, &i);
        i.left_ms = 10_000;
        assert_eq!(plan(&mut f, &i), [Act::Tick(effects::Tick::SWELL), Act::Tick(effects::Tick::SLOW)]);
        i.left_ms = 2_000;
        assert_eq!(plan(&mut f, &i), [Act::Tick(effects::Tick::QUICKEST)]);
    }
}
