//! The bubble, as in Super Mario 3D World. A player who would die while a teammate in the same stage is still up does not: they lose a
//! life and float in a bubble, which they steer (the stick, along the ground as the camera sees it; A rises, B or Z sinks). A teammate's
//! touch pops it (either player's game finds the touch) and they come out there, safe for two seconds. A bubble far from every teammate
//! is taken to the nearest. With no teammate up the bubble's player dies for good, and everyone in the stage starts it again.
//!
//! The death is caught where it starts: health reaching 0 (`fn_803CA210` then `fn_803D9740`), `MarioActor::forceKill`, and the game
//! over itself for the deaths that never pass there (Mario's game-over nerves become his waiting nerve, and the game-over scene is
//! skipped). A death caught also clears a game over waiting to happen and the crush that keeps him flat. In the bubble Mario
//! touches nothing and is put where the bubble is each frame, so the camera follows it. The bubble is kept out of the map: a fall into a
//! pit starts it where he last stood, it moves only where a line against the map is clear and sinks no lower than his feet on the
//! ground, one left alone out of the nearest teammate's sight for three seconds is taken to them, and popped, he comes out on the ground
//! under it or at the popper's feet when the map was between them.

use sb4_code::at;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use sb4_coop::{PlayerState, action};
use sb4_render::coop_panel;
use sb4_runtime::{Cpu, Mem};
use sb4_settings::Character;

use super::bump::{self, Stand, V3};
use super::matrix::{self, Mtx};
use super::puppet::{call, is_ram, ram_word, read_string};

unsafe extern "Rust" {
    safe fn orig_fn_803ca210(c: &mut Cpu);
    safe fn orig_fn_803d9740(c: &mut Cpu);
    safe fn orig_fn_80237980(c: &mut Cpu);
    safe fn orig_fn_8004efd0(c: &mut Cpu);
    safe fn orig_fn_8004f020(c: &mut Cpu);
    safe fn orig_fn_803b90b0(c: &mut Cpu);
    safe fn orig_fn_803c34f0(c: &mut Cpu);
    /// `MR::forceKillPlayer()`.
    safe fn fn_8004efd0(c: &mut Cpu);
    /// `MR::showPlayer()`.
    safe fn fn_80050fc0(c: &mut Cpu);
    /// `MR::offPlayerControl()` and `MR::onPlayerControl(bool)`.
    safe fn fn_800512b0(c: &mut Cpu);
    safe fn fn_800512e0(c: &mut Cpu);
    /// `MR::setPlayerPos(const TVec3f&)`.
    safe fn fn_8004f180(c: &mut Cpu);
    /// `MarioActor::updateGravityVec(actor, true, true)`.
    safe fn fn_803b9b60(c: &mut Cpu);
    /// `MR::decPlayerLeft()` and `GameDataFunction::addPlayerLeft(count)`.
    safe fn fn_800238d0(c: &mut Cpu);
    safe fn fn_804d3ae0(c: &mut Cpu);
    /// `MR::startBckPlayer(name, 0)`.
    safe fn fn_8004f5a0(c: &mut Cpu);
    /// `MR::invalidateHitSensors(actor)` and `MR::validateHitSensors(actor)`.
    safe fn fn_80015690(c: &mut Cpu);
    safe fn fn_80015670(c: &mut Cpu);
    /// `MR::getFirstPolyOnLineToMap(hit, triangle, start, line)`.
    safe fn fn_80037e30(c: &mut Cpu);
    /// `MR::getCameraViewMtx()`.
    safe fn fn_8001cd10(c: &mut Cpu);
}

/// `MarioActor`: health and its most, the frames to a death under way, its centre, the nerve a death sets for later and its frames,
/// the frames left flattened, and whether something carries him.
const MARIO_LIFE: u32 = 0x6B0;
const MARIO_LIFE_MAX: u32 = 0x1AC;
const MARIO_DEATH_COUNT: u32 = 0x6B4;
const MARIO_CENTRE: u32 = 0x5F4;
const MARIO_LATER_NERVE: u32 = 0x54C;
const MARIO_LATER_STEPS: u32 = 0x550;
const MARIO_PRESS: u32 = 0x6BC;
const MARIO_CARRIED: u32 = 0xE24;
const MARIO_MOVER: u32 = 0x584;
const MOVER_STATE: u32 = 0x0C;
const MOVER_ON_GROUND: u32 = 0x4000_0000;
/// `LiveActor`: where it stands, its model manager with the animation player and its current animation's name.
const ACTOR_POSITION: u32 = 0x14;
/// `MarioActor`: the gravity he goes by. The `LiveActor`'s own is not kept up for him.
const MARIO_GRAVITY: u32 = 0x5A0;
const ACTOR_MODEL_MANAGER: u32 = 0x54;
const MANAGER_XANIME: u32 = 0x18;
const XANIME_ANIMATION_NAME: u32 = 0x58;
/// Mario's pose inside a water cannon's bubble.
const POSE: &str = "WaterBulletWait";

/// `MarioActor`'s nerves: waiting, and from the first game over to the last (Abyss and its second are a fall into a pit).
const NERVE_WAIT: u32 = at(0x807D_4E34);
const NERVE_GAME_OVER: std::ops::RangeInclusive<u32> = at(0x807D_4E38)..=at(0x807D_4E54);
const NERVE_ABYSS: [u32; 2] = [at(0x807D_4E3C), at(0x807D_4E40)];
/// A power star's message when touched.
const MSG_AUTO_RUSH_BEGIN: u32 = 0x93;
/// Where a comet's timer running out kills the player from: the two functions that do it, and how long each is.
const TIMER_KILL: [(u32, u32); 2] = [(at(0x8037_2110), 0x80), (at(0x8037_2580), 0xC0)];

/// A player's middle above their feet (where a bubble reaches them).
const RISE: f32 = 70.0;
/// A bubble's centre above the feet of the player in it, at Mario's size.
const FLOAT: f32 = 120.0;
/// Walls are kept this far from the bubble's centre (times its size).
const RADIUS: f32 = 60.0;
/// A teammate's middle this close to a bubble pops it.
const POP_REACH: f32 = 190.0;
/// Farther than this from every teammate, a bubble is taken to the nearest.
const TOO_FAR: f32 = 2500.0;
/// Steering, in units a frame, and how fast it rises and sinks.
const SPEED: f32 = 11.0;
const VERTICAL_SPEED: f32 = 6.0;
/// How fast a bubble left alone drifts to the nearest teammate.
const DRIFT_SPEED: f32 = 4.0;
/// The buttons that sink it: B, and Z as for a ground pound.
const SINKS: u32 = sb4_input::button::B | sb4_input::button::Z;
/// Frames left alone before it drifts, and stuck or out of sight before it is taken to a teammate.
const IDLE_FRAMES: u32 = 90;
const TAKEN_FRAMES: u32 = 180;
/// Frames before a new bubble can be popped, and between one player's pops of the same bubble.
const POP_AFTER: u32 = 30;
const POP_EVERY: u32 = 30;
/// Frames safe after coming out, with no teammate up before giving up, and after being carried before a death is the ride's.
const GRACE_FRAMES: u32 = 120;
const ALONE_FRAMES: u32 = 30;
const CARRIED_FRAMES: u32 = 120;
/// A fall's bubble starts where he last stood, if that was this recently and this far.
const GROUND_FRAMES: u32 = 900;
const GROUND_FAR: f32 = 400.0;
/// Gravity that turned further than this (a cosine) in a frame turned sharply.
const SHARP: f32 = 0.9;
/// The most a settling fall under a put position can be.
const SETTLE_MOST: f32 = 100.0;
/// What a line that hits nothing leaves in the hit's place.
const NO_HIT: f32 = 3.0e38;

/// The stages with a Star Ball or a Fluzzard.
const RIDE_STAGES: [&str; 4] = ["TamakoroPlanetGalaxy", "TamakoroSliderGalaxy", "JungleGliderGalaxy", "ChallengeGliderGalaxy"];

/// Guest memory a frame uses, from the address its scratch space gives.
const PUT: u32 = 0x00;
const NAME: u32 = 0x0C;
const FROM: u32 = 0x2C;
const LINE: u32 = 0x38;
const HIT: u32 = 0x44;
const ROOM: u32 = 0x60;

/// What the game's hooks ask of, in atomics: they run on every frame of every actor's life and must not wait for anything.
static ON: AtomicBool = AtomicBool::new(false);
/// A death was just caught: into the bubble this frame.
static ENTER: AtomicBool = AtomicBool::new(false);
/// `fn_803CA210` was skipped: skip the `fn_803D9740` after it too.
static SKIP_DEAD: AtomicBool = AtomicBool::new(false);
/// Dying for good: the game's own death runs.
static DYING: AtomicBool = AtomicBool::new(false);
/// A comet's timer ran out in the bubble.
static TIME_UP: AtomicBool = AtomicBool::new(false);
/// The death caught was a fall into a pit.
static FELL: AtomicBool = AtomicBool::new(false);
static GRACE: AtomicU32 = AtomicU32::new(0);
static MARIO: AtomicU32 = AtomicU32::new(0);
static TEAM_UP: AtomicBool = AtomicBool::new(false);
static TEAM_BUBBLES: AtomicBool = AtomicBool::new(false);
/// Something carried him lately in a stage with a ride.
static CARRIED: AtomicBool = AtomicBool::new(false);
/// A teammate's game popped this player's bubble; the others started the stage again.
static POPPED: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);
/// Where the bubble is, while there is one.
static CENTRE: Mutex<V3> = Mutex::new(V3::ZERO);

/// A teammate in this stage, as their newest state has them.
struct Mate {
    id: u8,
    stand: Stand,
    bubble: bool,
}

impl Mate {
    /// Where their touch reaches from.
    fn middle(&self) -> V3 {
        self.stand.pos + self.stand.up * RISE
    }
}

#[derive(Default)]
struct Walk {
    stage: String,
    scenario: u8,
    frame: u32,
    pos: V3,
    up: V3,
    last_put: V3,
    /// The last move along the ground.
    level: V3,
    put_last: bool,
    idle: u32,
    no_one: u32,
    age: u32,
    stuck: u32,
    hidden: u32,
    ride_at: u32,
    /// Where he last stood on the ground (out of a bubble), and when.
    ground: V3,
    ground_up: V3,
    ground_at: u32,
    pop_sent: [u32; super::MOST_PLAYERS],
}

static WALK: Mutex<Option<Walk>> = Mutex::new(None);

/// How big a character's bubble is, Mario's 1: their height, Wario his width, Yoshi a little more.
pub(super) fn scale_of(character: Character) -> f32 {
    match character {
        Character::Yoshi => 1.15,
        Character::Wario => 1.3,
        _ => match character.height() {
            height if height < 1.0 => 0.9,
            height => height,
        },
    }
}

/// How far under the bubble's centre a character's base is put: Yoshi stands in it.
fn drop_of(character: Character) -> f32 {
    if character == Character::Yoshi { 90.0 } else { 0.0 }
}

/// This player is in a bubble: what the others are told of them.
pub fn action() -> u8 {
    if ON.load(Relaxed) { action::BUBBLE } else { 0 }
}

/// The middle of this player's bubble, while they are in one.
pub(super) fn centre() -> Option<V3> {
    ON.load(Relaxed).then(|| *CENTRE.lock().unwrap())
}

/// How big the bubble around another player is, if they are in one.
pub(super) fn around(state: &PlayerState) -> Option<f32> {
    (state.actions & action::BUBBLE != 0).then(|| scale_of(bump::character_of(state.player)))
}

/// The model's base as it is sent: in a bubble the pose is measured from its centre, where both sides draw it.
pub(super) fn seat(mut base: Mtx) -> Mtx {
    if let Some(centre) = centre() {
        base[3] = centre.x;
        base[7] = centre.y;
        base[11] = centre.z;
    }
    base
}

/// A new scene, or none: the bubble (or the death) is over.
pub(super) fn forget() {
    for flag in [&ON, &ENTER, &SKIP_DEAD, &DYING, &TIME_UP, &FELL, &TEAM_UP, &TEAM_BUBBLES, &CARRIED] {
        flag.store(false, Relaxed);
    }
    GRACE.store(0, Relaxed);
    MARIO.store(0, Relaxed);
    *WALK.lock().unwrap() = None;
}

/// Their touch popped this player's bubble.
pub(super) fn pop_received(player: u32) {
    if super::COOP.lock().unwrap().as_ref().and_then(|coop| coop.session.my_id()).is_some_and(|me| u32::from(me) == player) {
        POPPED.store(true, Relaxed);
    }
}

/// No one was left up: everyone in the stage starts it again.
pub(super) fn restart_received() {
    RESTART.store(true, Relaxed);
}

fn in_bubble_or_safe() -> bool {
    super::active() && (ON.load(Relaxed) || GRACE.load(Relaxed) > 0)
}

/// Whether this player is in a bubble, about to be in one or just out of it.
pub(super) fn is_safe() -> bool {
    in_bubble_or_safe() || ENTER.load(Relaxed)
}

/// A death about to start: this player floats in a bubble instead, unless no one could pop it. Whether it was caught.
fn caught(mem: Mem, mario: u32) -> bool {
    // A party has no bubbles: a death is the game's own, and a hider's in Seek makes them a seeker.
    if super::party::on() {
        super::party::died();
        return false;
    }
    // In a race no one waits for another: a death is the game's own.
    if super::worlds_apart() || DYING.load(Relaxed) {
        return false;
    }
    let on = ON.load(Relaxed);
    // Carried by a Star Ball or a Fluzzard, or just thrown off one: no bubble, it got stuck there. The game's own death for this player
    // alone; the others ride on.
    if !on && CARRIED.load(Relaxed) {
        DYING.store(true, Relaxed);
        return false;
    }
    if !on && GRACE.load(Relaxed) == 0 && !TEAM_UP.load(Relaxed) {
        // Dying for good: teammates in bubbles start the stage again with it.
        DYING.store(true, Relaxed);
        if TEAM_BUBBLES.load(Relaxed) {
            super::world::bubble_restart();
        }
        return false;
    }
    if !on {
        ENTER.store(true, Relaxed);
    }
    // Health back, no death counting down, no game over waiting to happen, not flattened.
    if is_ram(mario + MARIO_PRESS, 4) {
        let most = mem.r32(mario + MARIO_LIFE_MAX);
        mem.w32(mario + MARIO_LIFE, if (1..3).contains(&most) { most } else { 3 });
        mem.w32(mario + MARIO_DEATH_COUNT, 0);
        mem.w32(mario + MARIO_LATER_NERVE, 0);
        mem.w16(mario + MARIO_LATER_STEPS, 0);
        mem.w32(mario + MARIO_PRESS, 0);
    }
    true
}

/// Taking a health point: only the last one's is a death. Each hit would otherwise put a player in a bubble.
#[unsafe(no_mangle)]
pub fn hle_bubble_health(c: &mut Cpu) {
    if super::active() && catches_last_point(c) {
        return;
    }
    orig_fn_803ca210(c);
}

fn catches_last_point(c: &Cpu) -> bool {
    let mario = c.r[3];
    if is_ram(mario + MARIO_LIFE, 4) && c.mem.r32(mario + MARIO_LIFE) as i32 > 1 {
        return false;
    }
    let caught = caught(c.mem, mario);
    SKIP_DEAD.store(caught, Relaxed);
    caught
}

#[unsafe(no_mangle)]
pub fn hle_bubble_dead(c: &mut Cpu) {
    if super::active() && SKIP_DEAD.swap(false, Relaxed) {
        return;
    }
    orig_fn_803d9740(c);
}

/// `MarioActor::forceKill(this, kind)`: death areas, drowning. Whether it was caught, so that the game goes on without it.
pub fn catches_kill(c: &Cpu) -> bool {
    if !super::active() || !caught(c.mem, c.r[3]) {
        return false;
    }
    // (Kind 0: a pit.)
    if c.r[4] == 0 {
        FELL.store(true, Relaxed);
    }
    true
}

/// The game-over scene, after a forceKill already caught (in case).
pub fn catches_game_over(c: &Cpu) -> bool {
    let mario = MARIO.load(Relaxed);
    if !super::active() || mario == 0 || !caught(c.mem, mario) {
        return false;
    }
    FELL.store(true, Relaxed);
    true
}

/// A power star's touch is refused in the bubble, as by a star not ready.
pub fn refuses_star(c: &Cpu) -> bool {
    c.r[4] == MSG_AUTO_RUSH_BEGIN && super::active() && (ON.load(Relaxed) || super::party::playing())
}

/// `LiveActor::setNerve`, hit by every actor: only Mario's game overs matter, and they become his waiting nerve.
#[unsafe(no_mangle)]
pub fn hle_bubble_nerve(c: &mut Cpu) {
    let mario = MARIO.load(Relaxed);
    if mario != 0 && c.r[3] == mario && NERVE_GAME_OVER.contains(&c.r[4]) && super::active() {
        let abyss = NERVE_ABYSS.contains(&c.r[4]);
        // (Right after a pop: nothing, as damage is then.)
        if !ON.load(Relaxed) && GRACE.load(Relaxed) > 0 {
            c.r[4] = NERVE_WAIT;
        } else if caught(c.mem, mario) {
            c.r[4] = NERVE_WAIT;
            if abyss {
                FELL.store(true, Relaxed);
            }
        }
    }
    orig_fn_80237980(c);
}

/// A comet's timer run out: the game kills the player every frame while it reads 0, so a bubble would be killed again at once. No
/// bubble then: the game's own death (from a bubble: out of it first).
fn note_time_up(c: &Cpu) {
    let from = c.lr;
    let timer = TIMER_KILL.iter().any(|&(start, size)| from.wrapping_sub(start) < size);
    if !super::active() || !timer || DYING.load(Relaxed) {
        return;
    }
    if ON.load(Relaxed) {
        TIME_UP.store(true, Relaxed);
    } else {
        DYING.store(true, Relaxed);
    }
}

#[unsafe(no_mangle)]
pub fn hle_bubble_time_up(c: &mut Cpu) {
    note_time_up(c);
    orig_fn_8004efd0(c);
}

#[unsafe(no_mangle)]
pub fn hle_bubble_time_up_race(c: &mut Cpu) {
    note_time_up(c);
    orig_fn_8004f020(c);
}

/// In the bubble and just out of it: no damage. And a squash takes one point only.
#[unsafe(no_mangle)]
pub fn hle_bubble_dec_life(c: &mut Cpu) {
    if !in_bubble_or_safe() && !super::squash::spares() {
        orig_fn_803b90b0(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_bubble_hurt(c: &mut Cpu) {
    if !in_bubble_or_safe() {
        orig_fn_803c34f0(c);
    }
}

fn read_v3(mem: Mem, at: u32) -> V3 {
    V3::read(mem, at)
}

/// Runs `f` with a little room in guest memory, at the address it is given.
fn with_room<R>(c: &mut Cpu, f: impl FnOnce(&mut Cpu, u32) -> R) -> R {
    c.r[1] -= ROOM;
    let at = c.r[1] + 8;
    let out = f(c, at);
    c.r[1] += ROOM;
    out
}

/// Puts Mario's feet at `feet`.
fn put(c: &mut Cpu, at: u32, feet: V3) {
    feet.write(c.mem, at + PUT);
    call(c, fn_8004f180, &[at + PUT]);
}

/// Where a line from `start` along `along` first meets the map, if it does.
fn ray(c: &mut Cpu, at: u32, start: V3, along: V3) -> Option<V3> {
    start.write(c.mem, at + FROM);
    along.write(c.mem, at + LINE);
    V3 { x: NO_HIT, y: 0.0, z: 0.0 }.write(c.mem, at + HIT);
    call(c, fn_80037e30, &[at + HIT, 0, at + FROM, at + LINE]);
    let hit = read_v3(c.mem, at + HIT);
    (hit.x != NO_HIT).then_some(hit)
}

fn updates_gravity(c: &mut Cpu, mario: u32) {
    call(c, fn_803b9b60, &[mario, 1, 1]);
}

/// Back among the living: shown, touching, in control.
fn come_back(c: &mut Cpu, mario: u32) {
    call(c, fn_80050fc0, &[]);
    call(c, fn_80015670, &[mario]);
    call(c, fn_800512e0, &[1]);
}

/// The bubble is over for good: the game's own death runs, taking the life the bubble took.
fn die_for_good(c: &mut Cpu, mario: u32) {
    ON.store(false, Relaxed);
    TIME_UP.store(false, Relaxed);
    DYING.store(true, Relaxed);
    come_back(c, mario);
    call(c, fn_804d3ae0, &[1]);
    call(c, fn_8004efd0, &[]);
}

/// The session ended with this player in a bubble: there is no one left to pop it.
pub(super) fn session_over(c: &mut Cpu, mario: u32) {
    if ON.load(Relaxed) {
        die_for_good(c, mario);
    }
}

fn notice(text: &str) {
    coop_panel::notice(text);
}

/// Once a frame after the players' states were exchanged and the world's events applied.
pub(super) fn frame(c: &mut Cpu, stage: &str, scenario: u8, mario: u32, players: &HashMap<u8, PlayerState>) {
    let mut walk = WALK.lock().unwrap().take().unwrap_or_default();
    let mates = mates_in(stage, scenario, players);
    with_room(c, |c, at| {
        run(c, at, &mut walk, (stage, scenario), mario, &mates);
    });
    *WALK.lock().unwrap() = Some(walk);
}

fn mates_in(stage: &str, scenario: u8, players: &HashMap<u8, PlayerState>) -> Vec<Mate> {
    let mut mates: Vec<Mate> = players
        .iter()
        .filter(|(_, s)| s.stage == stage && s.scenario == scenario)
        .map(|(&id, s)| Mate { id, stand: bump::stand_of(s), bubble: s.actions & action::BUBBLE != 0 })
        .collect();
    mates.sort_by_key(|m| m.id);
    mates
}

fn run(c: &mut Cpu, at: u32, w: &mut Walk, (stage, scenario): (&str, u8), mario: u32, mates: &[Mate]) {
    let mem = c.mem;
    w.frame += 1;
    GRACE.store(GRACE.load(Relaxed).saturating_sub(1), Relaxed);
    // (A pop or a restart counts only for a bubble that is there.)
    let (popped, restart) = (POPPED.swap(false, Relaxed), RESTART.swap(false, Relaxed));
    if w.stage != stage || w.scenario != scenario {
        DYING.store(false, Relaxed);
        w.stage = stage.into();
        w.scenario = scenario;
    }
    let in_stage = super::place::in_stage(stage);
    TEAM_UP.store(in_stage && mates.iter().any(|m| !m.bubble), Relaxed);
    TEAM_BUBBLES.store(mates.iter().any(|m| m.bubble), Relaxed);
    if !is_ram(mario + MARIO_LIFE, 4) {
        return;
    }
    MARIO.store(mario, Relaxed);
    if mem.r8(mario + MARIO_CARRIED) != 0 {
        w.ride_at = w.frame;
    }
    CARRIED.store(w.ride_at != 0 && RIDE_STAGES.contains(&stage) && w.frame - w.ride_at < CARRIED_FRAMES, Relaxed);
    let character = crate::character::shown();
    let (scale, lift) = (scale_of(character), FLOAT * scale_of(character));
    if !ON.load(Relaxed) && !ENTER.load(Relaxed) && GRACE.load(Relaxed) == 0 {
        remember_ground(mem, w, mario);
    }
    if !ON.load(Relaxed) {
        pop_touched(mem, w, mario, mates);
    }
    if ENTER.swap(false, Relaxed) {
        enter(c, w, mario, lift);
    }
    FELL.store(false, Relaxed);
    if !ON.load(Relaxed) {
        return;
    }
    float(c, at, w, mario, mates, (popped, restart), (scale, lift, drop_of(character)));
    *CENTRE.lock().unwrap() = w.pos;
}

fn is_grounded(mem: Mem, mario: u32) -> bool {
    let mover = mem.r32(mario + MARIO_MOVER);
    is_ram(mover + MOVER_STATE, 4) && mem.r32(mover + MOVER_STATE) & MOVER_ON_GROUND != 0
}

/// Whether the player stands on the ground, in no bubble.
pub(super) fn stands(mem: Mem) -> bool {
    let mario = MARIO.load(Relaxed);
    mario != 0 && !ON.load(Relaxed) && is_grounded(mem, mario)
}

/// Where he last stood: on the ground, not carried, not in a bubble.
fn remember_ground(mem: Mem, w: &mut Walk, mario: u32) {
    if is_grounded(mem, mario) && mem.r8(mario + MARIO_CARRIED) == 0 {
        w.ground = read_v3(mem, mario + ACTOR_POSITION);
        w.ground_up = (-read_v3(mem, mario + MARIO_GRAVITY)).norm_or(V3::Y);
        w.ground_at = w.frame;
    }
}

/// Teammates' bubbles: this player's touch pops them.
fn pop_touched(mem: Mem, w: &mut Walk, mario: u32, mates: &[Mate]) {
    let me = read_v3(mem, mario + MARIO_CENTRE);
    for m in mates.iter().filter(|m| m.bubble) {
        let sent = &mut w.pop_sent[usize::from(m.id) % super::MOST_PLAYERS];
        if (m.stand.pos - me).len() > POP_REACH || w.frame - *sent < POP_EVERY {
            continue;
        }
        *sent = w.frame;
        super::world::bubble_popped(m.id);
        super::dust::burst(m.stand.pos, m.stand.up);
        notice(&format!("you popped {}'s bubble", super::name_of(m.id)));
    }
}

/// Into the bubble: a life less, Mario hidden where he was.
fn enter(c: &mut Cpu, w: &mut Walk, mario: u32, lift: f32) {
    let mem = c.mem;
    ON.store(true, Relaxed);
    (w.idle, w.no_one, w.age, w.stuck, w.hidden, w.put_last, w.level) = (0, 0, 0, 0, 0, false, V3::ZERO);
    let feet = read_v3(mem, mario + ACTOR_POSITION);
    w.up = (-read_v3(mem, mario + MARIO_GRAVITY)).norm_or(V3::Y);
    w.pos = feet + w.up * lift;
    // A fall into a pit: from where he last stood (the bubble deep under the stage could not be reached).
    if FELL.load(Relaxed) && w.ground_at != 0 && w.frame - w.ground_at < GROUND_FRAMES && (w.ground - feet).len() > GROUND_FAR {
        w.up = w.ground_up;
        w.pos = w.ground + w.up * lift;
    }
    *CENTRE.lock().unwrap() = w.pos;
    call(c, fn_800238d0, &[]);
    call(c, fn_800512b0, &[]);
    call(c, fn_80015690, &[mario]);
    notice("In a bubble: a teammate's touch pops it");
}

/// In the bubble: his pose, the teammates, the way it goes.
fn float(c: &mut Cpu, at: u32, w: &mut Walk, mario: u32, mates: &[Mate], (popped, restart): (bool, bool), (scale, lift, drop): (f32, f32, f32)) {
    w.age += 1;
    keep_pose(c, at, mario);
    let nearest = mates.iter().filter(|m| !m.bubble).map(|m| (m, (m.stand.pos - w.pos).len())).min_by(|a, b| a.1.total_cmp(&b.1));
    w.no_one = if nearest.is_some() { 0 } else { w.no_one + 1 };
    // No one up to pop it (or the others started the stage again): dying for good, as the game does.
    if restart || w.no_one > ALONE_FRAMES || TIME_UP.load(Relaxed) {
        let time_up = TIME_UP.load(Relaxed) && !restart && w.no_one <= ALONE_FRAMES;
        die_for_good(c, mario);
        if !time_up {
            super::world::bubble_restart();
            notice("No one left to pop the bubble: starting again");
        }
        return;
    }
    // The map as the nearest teammate sees the bubble, and the ground under it.
    let seen_by_them = nearest.and_then(|(m, _)| ray(c, at, m.middle(), w.pos - m.middle()));
    let ground = ray(c, at, w.pos, w.up * -(lift + 60.0));
    if w.age > POP_AFTER && (popped || nearest.is_some_and(|(m, _)| (m.middle() - w.pos).len() < POP_REACH)) {
        come_out(c, at, w, mario, nearest.map(|(m, _)| m), (seen_by_them.is_some(), ground), lift);
        return;
    }
    w.hidden = if seen_by_them.is_some() && w.idle > IDLE_FRAMES { w.hidden + 1 } else { 0 };
    // Too far from everyone, or for three seconds stuck on its way to a teammate or left alone out of the nearest one's sight: to the
    // nearest teammate, just above them.
    if let Some((m, _)) = nearest.filter(|&(_, far)| far > TOO_FAR || w.stuck > TAKEN_FRAMES || w.hidden > TAKEN_FRAMES) {
        w.pos = m.stand.pos + m.stand.up * (RISE + 160.0);
        w.up = m.stand.up;
        (w.stuck, w.hidden, w.level) = (0, 0, V3::ZERO);
        put(c, at, w.pos);
        updates_gravity(c, mario);
        return;
    }
    move_on(c, at, w, mario, nearest.map(|(m, _)| m), ground, (scale, lift));
    // He settles a frame's fall under where he is put: put that much higher, so water and other gravity are covered too.
    let target = w.pos - w.up * drop;
    let mut settle = if w.put_last { (read_v3(c.mem, mario + ACTOR_POSITION) - w.last_put).dot(w.up) } else { 0.0 };
    if settle.abs() > SETTLE_MOST {
        settle = 0.0;
    }
    w.last_put = target - w.up * settle;
    w.put_last = true;
    put(c, at, w.last_put);
    updates_gravity(c, mario);
}

/// Floating in the water cannon's bubble pose, started again whenever his own moves put another (he is in the air, with no control).
fn keep_pose(c: &mut Cpu, at: u32, mario: u32) {
    let mem = c.mem;
    let name = ram_word(mem, mario + ACTOR_MODEL_MANAGER)
        .and_then(|manager| ram_word(mem, manager + MANAGER_XANIME))
        .and_then(|player| ram_word(mem, player + XANIME_ANIMATION_NAME))
        .map(|at| read_string(mem, at, 31));
    if name.as_deref() != Some(POSE) {
        mem.write_bytes(at + NAME, POSE.as_bytes());
        mem.w8(at + NAME + POSE.len() as u32, 0);
        call(c, fn_8004f5a0, &[at + NAME, 0]);
    }
}

/// Popped: out where it is safe. Behind the map from the popper (sunk into the ground, in a wall): at the popper's feet. Else on the
/// ground under it when his feet would be in it, or where his feet are in the bubble.
fn come_out(c: &mut Cpu, at: u32, w: &mut Walk, mario: u32, popper: Option<&Mate>, (seen_blocked, ground): (bool, Option<V3>), lift: f32) {
    ON.store(false, Relaxed);
    GRACE.store(GRACE_FRAMES, Relaxed);
    let mut feet = w.pos - w.up * lift;
    match (popper, ground) {
        (Some(m), _) if seen_blocked => feet = m.stand.pos + m.stand.up * 30.0,
        (_, Some(g)) if (w.pos - g).dot(w.up) < lift => feet = g + w.up * 5.0,
        _ => {}
    }
    put(c, at, feet);
    updates_gravity(c, mario);
    come_back(c, mario);
    super::dust::burst(w.pos, w.up);
    notice("Popped!");
}

/// Steered: along the ground as the camera sees it, A rises, B or Z sinks; left alone, it drifts towards the nearest teammate.
fn move_on(c: &mut Cpu, at: u32, w: &mut Walk, mario: u32, nearest: Option<&Mate>, ground: Option<V3>, (scale, lift): (f32, f32)) {
    let gravity = read_v3(c.mem, mario + MARIO_GRAVITY);
    if gravity.len() > 0.5 {
        w.up = turned(w.up, (-gravity).norm_or(w.up));
    }
    let view = matrix::read(c.mem, call(c, fn_8001cd10, &[]));
    let stick = crate::remote::stick();
    let buttons = crate::remote::buttons();
    let mut step = steer(&view, w.up, stick, buttons);
    let mut level = step - w.up * step.dot(w.up);
    if stick[0].abs() + stick[1].abs() < 0.2 && !pressing_vertical(buttons) {
        w.idle += 1;
    } else {
        w.idle = 0;
    }
    // Left alone it waits just out of the nearest teammate's reach: only their touch pops it.
    let mut drifting = false;
    if let Some(m) = nearest.filter(|_| w.idle > IDLE_FRAMES) {
        let mut to = m.middle() - w.pos;
        if to.len() > POP_REACH + 60.0 {
            // Never down: it goes through the ground. Up to a teammate higher up it may.
            let down = to.dot(w.up);
            if down < 0.0 {
                to = to - w.up * down;
            }
            let drift = to.norm_or(V3::ZERO) * DRIFT_SPEED;
            step = step + drift;
            level = level + drift - w.up * drift.dot(w.up);
            drifting = true;
        }
    }
    step = step - w.up * climbed(w.level, w.up);
    // The ground under it: it sinks no lower than his feet on the ground, and it rises out when the ground is higher.
    if let Some(g) = ground {
        let room = (w.pos - g).dot(w.up) - lift;
        let v = step.dot(w.up);
        let want = if room < 0.0 { VERTICAL_SPEED.min(-room) } else { v.max(-room) };
        if v < want {
            step = step + w.up * (want - v);
        }
    }
    // The move is made where a line along it, to a bubble's edge past it, is clear of the map.
    let blocked = step.len() > 0.01 && ray(c, at, w.pos, step + step.norm_or(V3::ZERO) * (RADIUS * scale)).is_some();
    w.stuck = if drifting && blocked { w.stuck + 1 } else { 0 };
    w.level = if blocked { V3::ZERO } else { level };
    if !blocked {
        w.pos = w.pos + step;
    }
}

/// `up` as gravity has it now: followed at once round a planet, but over a few frames where gravity turns sharply. Turned right over
/// there is no way between the two to go.
fn turned(up: V3, want: V3) -> V3 {
    if up.dot(want).abs() > SHARP { want } else { (want + up * 3.0).norm_or(want) }
}

/// How far a level move took the bubble off round ground, now that `up` has turned with it.
fn climbed(level: V3, up: V3) -> f32 {
    level.dot(up) * 0.5
}

fn pressing_vertical(buttons: u32) -> bool {
    buttons & (sb4_input::button::A | SINKS) != 0
}

/// How the stick and the buttons move the bubble, along the camera's view (`view` is its matrix) and `up`.
fn steer(view: &Mtx, up: V3, stick: [f32; 2], buttons: u32) -> V3 {
    let flat = |v: V3, fallback: V3| (v - up * v.dot(up)).norm_or(fallback);
    let right = flat(V3 { x: view[0], y: view[1], z: view[2] }, V3 { x: 1.0, y: 0.0, z: 0.0 });
    // Not the way the camera looks: that turns round where the bubble passes under the camera, and would hold it there.
    let forward = up.cross(right);
    let mut step = (right * stick[0] + forward * stick[1]) * SPEED;
    if buttons & sb4_input::button::A != 0 {
        step = step + up * VERTICAL_SPEED;
    }
    if buttons & SINKS != 0 {
        step = step - up * VERTICAL_SPEED;
    }
    step
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_view() -> Mtx {
        [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]
    }

    #[test]
    fn the_stick_steers_along_the_ground_as_the_camera_sees_it() {
        let step = steer(&identity_view(), V3::Y, [1.0, 0.0], 0);
        assert_eq!(step, V3 { x: SPEED, y: 0.0, z: 0.0 });
        let step = steer(&identity_view(), V3::Y, [0.0, 1.0], 0);
        assert_eq!(step, V3 { x: 0.0, y: 0.0, z: -SPEED });
    }

    #[test]
    fn a_camera_tilted_down_still_steers_flat() {
        // Looking down the way a high camera does: its forward has a downward part that the ground takes out.
        let view = [1.0, 0.0, 0.0, 0.0, 0.0, 0.8, -0.6, 0.0, 0.0, 0.6, 0.8, 0.0];
        let step = steer(&view, V3::Y, [0.0, 1.0], 0);
        assert!(step.y.abs() < 1e-4 && (step.len() - SPEED).abs() < 1e-3, "{step:?}");
    }

    #[test]
    fn a_rises_and_b_or_z_sinks_it() {
        let a = steer(&identity_view(), V3::Y, [0.0, 0.0], sb4_input::button::A);
        let b = steer(&identity_view(), V3::Y, [0.0, 0.0], sb4_input::button::B);
        let z = steer(&identity_view(), V3::Y, [0.0, 0.0], sb4_input::button::Z);
        assert_eq!((a.y, b.y, z.y), (VERTICAL_SPEED, -VERTICAL_SPEED, -VERTICAL_SPEED));
        let both = steer(&identity_view(), V3::Y, [0.0, 0.0], sb4_input::button::A | sb4_input::button::B);
        assert_eq!(both, V3::ZERO);
    }

    #[test]
    fn steered_round_a_small_planet_it_keeps_its_height() {
        let (mut pos, mut up, mut level) = (V3 { x: 0.0, y: 570.0, z: 0.0 }, V3::Y, V3::ZERO);
        let mut ahead = V3 { x: 1.0, y: 0.0, z: 0.0 };
        for _ in 0..1200 {
            up = turned(up, pos.norm_or(up));
            ahead = (ahead - up * ahead.dot(up)).norm_or(ahead);
            let step = ahead * SPEED - up * climbed(level, up);
            level = ahead * SPEED;
            pos = pos + step;
        }
        assert!((pos.len() - 570.0).abs() < 5.0, "{}", pos.len());
    }

    #[test]
    fn the_stick_held_one_way_takes_it_past_the_point_under_the_camera() {
        let near_side = |down: f32| V3 { x: 0.0, y: -down, z: 1.0 }.norm_or(V3::Y);
        for down in [-0.5, 0.0, 0.5, 5.0] {
            let step = steer(&identity_view(), near_side(down), [0.0, -1.0], 0);
            assert!(step.y < 0.0, "{down}: {step:?}");
        }
    }

    #[test]
    fn a_sharp_turn_of_gravity_is_followed_over_a_few_frames_and_a_flip_at_once() {
        let side = V3 { x: 1.0, y: 0.0, z: 0.0 };
        let mut up = turned(V3::Y, side);
        assert!(up.dot(side) < SHARP);
        (0..60).for_each(|_| up = turned(up, side));
        assert!(up.dot(side) > 0.999);
        assert_eq!(turned(V3::Y, -V3::Y), -V3::Y);
    }

    #[test]
    fn a_camera_with_no_view_steers_by_the_world_axes() {
        let step = steer(&[0.0; 12], V3::Y, [1.0, 1.0], 0);
        assert!((step.x - SPEED).abs() < 1e-4 && (step.z + SPEED).abs() < 1e-4);
    }

    #[test]
    fn the_bubble_is_sized_by_the_character() {
        assert_eq!(scale_of(Character::Mario), 1.0);
        assert_eq!(scale_of(Character::Wario), 1.3);
        assert_eq!(scale_of(Character::Yoshi), 1.15);
        assert_eq!(scale_of(Character::Toad), 0.9, "Toad's would be smaller than a bubble can be");
        assert_eq!(scale_of(Character::Rosalina), 1.45);
        assert_eq!(drop_of(Character::Yoshi), 90.0);
        assert_eq!(drop_of(Character::Mario), 0.0);
    }

    #[test]
    fn a_teammates_middle_is_above_their_feet_along_their_up() {
        let mate = Mate { id: 1, stand: Stand { pos: V3 { x: 0.0, y: 10.0, z: 0.0 }, up: V3 { x: 1.0, y: 0.0, z: 0.0 }, scale: 1.0 }, bubble: false };
        assert_eq!(mate.middle(), V3 { x: RISE, y: 10.0, z: 0.0 });
    }
}
