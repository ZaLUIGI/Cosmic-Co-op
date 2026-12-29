//! Mario's moves on a Yoshi who is played: Z and A together are a backflip, or a long jump when he runs; Z in the air is
//! a ground pound. At a wall he does what Mario does. The game's own meaning of Z and A, getting off, is gone.

use sb4_code::at;
use std::sync::Mutex;

use sb4_input::button;
use sb4_runtime::{Cpu, Mem};

use super::landing::{CONSTANTS, GRAVITY, TABLE_NOW};
use super::{gaits, landing, motions, suit};
use super::{ACTOR_MARIO, MODEL_BASE_MTX, PLAYER_MODE, RIDING, call, give_vector, is_played, mode, model_of, ram_word, rider};
use crate::coop::matrix::{self, Mtx};
use crate::warp::frame;

unsafe extern "Rust" {
    /// `Mario`: on Yoshi, checks for Z and A, with which he gets off.
    safe fn orig_fn_803b0e60(c: &mut Cpu);
    safe fn orig_fn_803b0ef0(c: &mut Cpu);
    /// `Mario::tryForceJumpDelay(this, velocity)`: throws him, as springs do.
    safe fn fn_8039be10(c: &mut Cpu);
    /// `Mario::trySpinJump(kind)`.
    safe fn orig_fn_8039bb20(c: &mut Cpu);
    /// `Mario`: whether he takes hold of the wall he is at.
    safe fn orig_fn_803af4c0(c: &mut Cpu);
    /// `Mario::checkHang`: he takes hold of a ledge if there is one.
    safe fn orig_fn_803979c0(c: &mut Cpu);
    /// `MarioHang::update`.
    safe fn orig_fn_803ece40(c: &mut Cpu);
    /// `Mario`: whether there is anything on the way from a point along a vector.
    safe fn orig_fn_803b2880(c: &mut Cpu);
    /// `MarioActor`: whether A in the air is for a flutter.
    safe fn orig_fn_803b9920(c: &mut Cpu);
    /// `Mario`: whether he begins to flutter, and each frame of it.
    safe fn orig_fn_803b1540(c: &mut Cpu);
    safe fn orig_fn_803b12b0(c: &mut Cpu);
    /// `MarioActor::selectAction(this, name)`: which of the moves of that name the mode has.
    safe fn orig_fn_803db330(c: &mut Cpu);
    /// `MarioWall::update(this)`.
    safe fn orig_fn_80406d70(c: &mut Cpu);
    /// `Yoshi::calcAndSetBaseMtx(this)` and `MarioActor::calcAndSetBaseMtx(this)`.
    safe fn orig_fn_8040f880(c: &mut Cpu);
    safe fn orig_fn_803c4c80(c: &mut Cpu);
}

/// `LiveActor`.
const VELOCITY: u32 = 0x38;
/// `Mario`: more flags, of which this one is set while he is to be thrown.
const MORE_FLAGS: u32 = 0x10;
const THROWN: u32 = 1 << 18;
/// Of these: no shake lifts him any more. A shake in the air sets it, and so does Yoshi's flutter.
const HAS_SPUN: u32 = 1 << 20;
/// `Mario`: flags, of which the top one is set in the air; and that he got off Yoshi.
const FLAGS: u32 = 0x0C;
const IN_AIR: u32 = 1 << 31;
const GOT_OFF: u32 = 0xA91;
/// Of the flags: he touches a wall before him, and one behind him.
const FRONT_WALL: u32 = 1 << 23;
const BACK_WALL: u32 = 1 << 6;
/// Where Mario's step in the air has checked for Z and A.
const ASKED_IN_AIR: u32 = at(0x8038_8E70);
/// Where the check goes on once he got off.
const OFF_BY_BUTTONS: u32 = at(0x803B_0EC8);

/// Speeds of the moves, in game units a frame: up, and back or forward.
const FLIP: [f32; 2] = [30.0, 4.0];
const LONG_JUMP: [f32; 2] = [19.0, 30.0];
/// Where he feels for the wall he is about to take hold of, and how much further than Mario Yoshi has to.
const FEELS_FOR_WALL: u32 = at(0x803A_F9B8);
const FEELS_FURTHER: f32 = 1.6;
/// Up, against the fall, while he hangs in the air before a ground pound.
const HANG: f32 = 0.5;
/// Faster than this he runs.
const RUNS: f32 = 3.0;
/// The suits in which he flutters: in the others A does something else in the air.
const FLUTTERS_IN: [u16; 3] = [suit::ICE, suit::ROCK, suit::FLYING];
const HANG_FRAMES: u32 = 10;
/// The name of a shake's moves, and the one that lifts him.
const SPIN_ATTACK: u32 = at(0x806C_5CC8);
const LIFTING_SPIN: u32 = 1;
/// The table of Mario's speeds on foot.
const ON_FOOT: u32 = 0;
/// What turns Mario's root joint: his base stays as it was while something carries him.
const ROOT_TURN: u32 = 0x4A8;
/// The middle of a turn, above Yoshi's feet.
const PIVOT: f32 = 55.0;

/// A turn head over heels.
#[derive(Clone, Copy)]
struct Turn {
    since: u64,
    frames: u64,
    /// 1 forwards, -1 backwards.
    way: f32,
}

#[derive(Clone, Copy)]
struct Moves {
    /// Z and A were pressed on the ground.
    asked: bool,
    turn: Option<Turn>,
    /// This frame's part of the turn, for Yoshi and then for Mario.
    turned: Option<Mtx>,
    /// Frames he has hung in the air before a ground pound.
    hanging: Option<u32>,
    /// When he was last at a wall.
    on_wall: u64,
    /// A shake has lifted him since he left the ground, and the game's mark for that was seen.
    lifted: bool,
    marked: bool,
}

const STILL: Moves = Moves { asked: false, turn: None, turned: None, hanging: None, on_wall: 0, lifted: false, marked: false };
static MOVES: Mutex<Moves> = Mutex::new(STILL);

fn moves() -> Moves {
    *MOVES.lock().unwrap()
}

fn change(f: impl FnOnce(&mut Moves)) {
    f(&mut MOVES.lock().unwrap());
}

pub fn forget() {
    change(|moves| *moves = STILL);
    landing::forget();
    motions::forget();
}

/// Whether the player is on Yoshi and in the air.
pub fn is_in_air(mem: Mem) -> bool {
    rider(mem).is_some_and(|actor| is_in_the_air(mem, actor))
}

/// The same for a `MarioActor`, on Yoshi or not.
pub fn is_in_the_air(mem: Mem, actor: u32) -> bool {
    ram_word(mem, actor + ACTOR_MARIO).is_some_and(|mario| mem.r32(mario + FLAGS) & IN_AIR != 0)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let length = dot(v, v).sqrt();
    (length > 1e-6).then(|| v.map(|x| x / length))
}

/// `v` without its part along `up`.
fn level(v: [f32; 3], up: [f32; 3]) -> [f32; 3] {
    let along = dot(v, up);
    std::array::from_fn(|i| v[i] - along * up[i])
}

fn along(up: [f32; 3], by: f32, other: [f32; 3], other_by: f32) -> [f32; 3] {
    std::array::from_fn(|i| up[i] * by + other[i] * other_by)
}

fn vector(mem: Mem, at: u32) -> [f32; 3] {
    std::array::from_fn(|i| mem.rf32(at + 4 * i as u32))
}

fn column(m: &Mtx, i: usize) -> [f32; 3] {
    [m[i], m[4 + i], m[8 + i]]
}

/// Up for a `MarioActor`.
pub fn up_of(mem: Mem, actor: u32) -> Option<[f32; 3]> {
    unit(column(&matrix::read(mem, model_of(mem, actor)? + MODEL_BASE_MTX), 1))
}

pub fn speed(mem: Mem, actor: u32) -> f32 {
    let velocity = vector(mem, actor + VELOCITY);
    dot(velocity, velocity).sqrt()
}

fn throw(c: &mut Cpu, mario: u32, velocity: [f32; 3]) {
    let at = give_vector(c, velocity);
    call(c, fn_8039be10, &[mario, at]);
}

/// Each frame, before the game's own control.
pub fn control(c: &mut Cpu, actor: u32, yoshi: u32, pressed: u32, shaken: bool) {
    let mem = c.mem;
    let Some(mario) = ram_word(mem, actor + ACTOR_MARIO) else { return };
    let asked = std::mem::take(&mut MOVES.lock().unwrap().asked);
    if mode(mem, actor) != RIDING || crate::coop::bubble::action() != 0 {
        change(|moves| moves.hanging = None);
        if super::stands_in() && flutters_in(mode(mem, actor)) {
            keep_shake(mem, mario, mem.r32(mario + FLAGS) & IN_AIR != 0, shaken);
        }
        landing::control(c, actor, mario, yoshi, false);
        return;
    }
    let flags = mem.r32(mario + FLAGS);
    let in_air = flags & IN_AIR != 0;
    if !in_air {
        motions::end_flight(c, yoshi);
    }
    keep_shake(mem, mario, in_air, shaken);
    let axes = model_of(mem, actor).map(|model| matrix::read(mem, model + MODEL_BASE_MTX));
    if let Some((up, front)) = axes.and_then(|m| Some((unit(column(&m, 1))?, unit(column(&m, 2))?))) {
        let now = moves();
        if asked {
            jump(c, actor, mario, yoshi, up, front);
        } else if let Some(frames) = now.hanging {
            hang(c, mario, up, frames);
        } else if in_air && let Some(speed) = landing::dive_speed(mem, actor, mario) {
            dive(c, actor, mario, up, speed);
        } else if in_air && now.turn.is_none() && frame() > now.on_wall + 1 && pressed & button::Z != 0 {
            landing::begins(c, mario);
            motions::forget();
            change(|moves| moves.hanging = Some(0));
            turn_over();
        }
    }
    landing::control(c, actor, mario, yoshi, !in_air);
}

/// Yoshi's flutter does not take the shake from him.
fn keep_shake(mem: Mem, mario: u32, in_air: bool, shaken: bool) {
    let flags = mem.r32(mario + MORE_FLAGS);
    let mut marked = flags & HAS_SPUN != 0;
    let now = moves();
    let lifted = now.lifted && in_air && (marked || !now.marked);
    if marked && shaken && in_air && !lifted && now.hanging.is_none() && !landing::is_falling() {
        mem.w32(mario + MORE_FLAGS, flags & !HAS_SPUN);
        marked = false;
    }
    change(|moves| (moves.lifted, moves.marked) = (lifted, marked));
}

/// The turn a ground pound starts with.
pub fn turn_over() {
    change(|moves| moves.turn = Some(Turn { since: frame(), frames: u64::from(HANG_FRAMES) + 2, way: 1.0 }));
}

fn jump(c: &mut Cpu, actor: u32, mario: u32, yoshi: u32, up: [f32; 3], front: [f32; 3]) {
    let running = level(vector(c.mem, actor + VELOCITY), up);
    let speed = dot(running, running).sqrt();
    if speed > RUNS {
        motions::start(c, yoshi, motions::LONG_JUMP);
        throw(c, mario, along(up, LONG_JUMP[0], running, LONG_JUMP[1] / speed));
    } else {
        motions::start(c, yoshi, motions::BACKFLIP);
        throw(c, mario, along(up, FLIP[0], front, -FLIP[1]));
    }
}

fn hang(c: &mut Cpu, mario: u32, up: [f32; 3], frames: u32) {
    let falls = frames >= HANG_FRAMES;
    change(|moves| moves.hanging = (!falls).then_some(frames + 1));
    if falls {
        landing::falls();
    }
    throw(c, mario, up.map(|x| x * if falls { -landing::FALLS_FROM } else { HANG }));
}

fn dive(c: &mut Cpu, actor: u32, mario: u32, up: [f32; 3], speed: f32) {
    let mem = c.mem;
    // Where gravity turns over, down is another way before he has turned with it.
    let turned_over = dot(vector(mem, mario + GRAVITY), up) > -0.5;
    if turned_over || mem.r32(mario + MORE_FLAGS) & THROWN != 0 || dot(vector(mem, actor + VELOCITY), up) > 0.0 {
        landing::dives_no_more();
    } else {
        throw(c, mario, up.map(|x| x * -speed));
    }
}

/// Does it with Mario's speeds on foot, if Yoshi is played: a ridden one has others, and none for walls.
fn as_on_foot(c: &mut Cpu, does: fn(&mut Cpu)) {
    let mem = c.mem;
    let table = rider(mem).filter(|_| is_played()).and_then(|actor| ram_word(mem, actor + CONSTANTS)).map(|constants| constants + TABLE_NOW);
    let was = table.map(|at| mem.r32(at));
    if let Some(at) = table {
        mem.w32(at, ON_FOOT);
    }
    does(c);
    if let (Some(at), Some(was)) = (table, was) {
        mem.w32(at, was);
    }
}

/// A shake in the air lifts a Yoshi who is played as it does Mario on foot: a ridden one only hops.
#[unsafe(no_mangle)]
pub fn hle_yoshi_spins_in_air(c: &mut Cpu) {
    change(|moves| moves.lifted = true);
    as_on_foot(c, orig_fn_8039bb20);
}

/// Only of a wall he faces: Mario also takes hold of one behind him.
#[unsafe(no_mangle)]
pub fn hle_yoshi_takes_hold(c: &mut Cpu) {
    if is_played() && c.mem.r32(c.r[3] + FLAGS) & (FRONT_WALL | BACK_WALL) != FRONT_WALL {
        c.r[3] = 0;
        return;
    }
    as_on_foot(c, orig_fn_803af4c0);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_at_ledge(c: &mut Cpu) {
    as_on_foot(c, orig_fn_803979c0);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_on_ledge(c: &mut Cpu) {
    change(|moves| moves.on_wall = frame());
    as_on_foot(c, orig_fn_803ece40);
}

/// His snout keeps him further from walls than Mario is.
#[unsafe(no_mangle)]
pub fn hle_yoshi_feels(c: &mut Cpu) {
    if c.lr == FEELS_FOR_WALL && is_played() {
        let further = vector(c.mem, c.r[5]).map(|x| x * FEELS_FURTHER);
        (0..).zip(further).for_each(|(i, x)| c.mem.wf32(c.r[5] + 4 * i, x));
    }
    orig_fn_803b2880(c);
}

fn flutters_in(suit: u16) -> bool {
    FLUTTERS_IN.contains(&suit) && !motions::is_in_flight()
}

/// Does it as on Yoshi, if Yoshi has a suit on that leaves him his flutter.
fn as_on_yoshi(c: &mut Cpu, does: fn(&mut Cpu)) {
    let mem = c.mem;
    let suited = super::stood_in_player().map(|actor| (actor + PLAYER_MODE, mode(mem, actor))).filter(|&(_, suit)| flutters_in(suit));
    if let Some((at, _)) = suited {
        mem.w16(at, RIDING);
    }
    does(c);
    if let Some((at, suit)) = suited.filter(|&(at, _)| mem.r16(at) == RIDING) {
        mem.w16(at, suit);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_may_flutter(c: &mut Cpu) {
    as_on_yoshi(c, orig_fn_803b9920);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_flutter_begins(c: &mut Cpu) {
    as_on_yoshi(c, orig_fn_803b1540);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_flutters(c: &mut Cpu) {
    as_on_yoshi(c, orig_fn_803b12b0);
}

/// Ice has a shake of its own, too weak in the air to be felt in a flutter.
#[unsafe(no_mangle)]
pub fn hle_yoshi_move_chosen(c: &mut Cpu) {
    let (mem, name) = (c.mem, c.r[4]);
    orig_fn_803db330(c);
    let ice = super::stood_in_player().filter(|&actor| name == SPIN_ATTACK && mode(mem, actor) == suit::ICE);
    if ice.and_then(|actor| ram_word(mem, actor + ACTOR_MARIO)).is_some_and(|mario| mem.r32(mario + FLAGS) & IN_AIR != 0) {
        c.r[3] = LIFTING_SPIN;
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_on_wall(c: &mut Cpu) {
    change(|moves| moves.on_wall = frame());
    as_on_foot(c, orig_fn_80406d70);
}

/// Z and A take nobody off a Yoshi who is played: they are kept for the next frame, unless he is in the air.
#[unsafe(no_mangle)]
pub fn hle_yoshi_off_checked(c: &mut Cpu) {
    if !is_played() {
        return orig_fn_803b0e60(c);
    }
    let (mem, mario, in_air) = (c.mem, c.r[3], c.lr == ASKED_IN_AIR);
    let was = mem.r8(mario + GOT_OFF);
    change(|moves| moves.asked = false);
    orig_fn_803b0e60(c);
    if moves().asked {
        mem.w8(mario + GOT_OFF, was);
        change(|moves| moves.asked = !in_air);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_off(c: &mut Cpu) {
    if is_played() && c.lr == OFF_BY_BUTTONS {
        change(|moves| moves.asked = true);
    } else {
        orig_fn_803b0ef0(c);
    }
}

/// `base` turned `angle` about its own side axis, around a point over its feet: the turn alone, in the world.
fn turn_about(base: &Mtx, angle: f32) -> Option<Mtx> {
    let (axis, up) = (unit(column(base, 0))?, unit(column(base, 1))?);
    let (sin, cos) = angle.sin_cos();
    let mut m = [0.0; 12];
    for i in 0..3 {
        for j in 0..3 {
            m[4 * i + j] = (1.0 - cos) * axis[i] * axis[j] + if i == j { cos } else { 0.0 };
        }
    }
    for (i, j, k) in [(0, 1, 2), (1, 2, 0), (2, 0, 1)] {
        m[4 * i + j] -= sin * axis[k];
        m[4 * j + i] += sin * axis[k];
    }
    let pivot = along(up, PIVOT, column(base, 3), 1.0);
    for i in 0..3 {
        m[4 * i + 3] = pivot[i] - dot([m[4 * i], m[4 * i + 1], m[4 * i + 2]], pivot);
    }
    Some(m)
}

fn apply(mem: Mem, actor: u32, turn: &Mtx) {
    if let Some(model) = model_of(mem, actor) {
        matrix::write(mem, model + MODEL_BASE_MTX, &matrix::mul(turn, &matrix::read(mem, model + MODEL_BASE_MTX)));
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_placed(c: &mut Cpu) {
    let (mem, yoshi) = (c.mem, c.r[3]);
    orig_fn_8040f880(c);
    motions::plain_hands(c, yoshi);
    gaits::keep_hold(c, yoshi);
    if let Some((actor, from, to)) = super::stood_in_for(mem, yoshi).and_then(|actor| Some((actor, model_of(mem, actor)?, model_of(mem, yoshi)?))) {
        matrix::write(mem, to + MODEL_BASE_MTX, &matrix::mul(&matrix::read(mem, from + MODEL_BASE_MTX), &matrix::read(mem, actor + ROOT_TURN)));
    }
    let Some(turn) = moves().turn else { return };
    let now = frame().saturating_sub(turn.since);
    if now >= turn.frames {
        return change(|moves| (moves.turn, moves.turned) = (None, None));
    }
    let part = (now + 1) as f32 / turn.frames as f32;
    // Slow to start and to end.
    let angle = turn.way * std::f32::consts::TAU * part * part * (3.0 - 2.0 * part);
    let turned = model_of(mem, yoshi).and_then(|model| turn_about(&matrix::read(mem, model + MODEL_BASE_MTX), angle));
    // Mario, unseen in a suit, is where Yoshi's place is taken from.
    change(|moves| moves.turned = turned.filter(|_| !super::stands_in()));
    if let Some(turned) = turned {
        apply(mem, yoshi, &turned);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_rider_placed(c: &mut Cpu) {
    let (mem, actor) = (c.mem, c.r[3]);
    orig_fn_803c4c80(c);
    if let Some(turned) = moves().turned {
        apply(mem, actor, &turned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STANDING: Mtx = [1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 20.0, 0.0, 0.0, 1.0, 30.0];

    #[test]
    fn a_half_turn_puts_the_feet_over_the_pivot() {
        let turn = turn_about(&STANDING, std::f32::consts::PI).unwrap();
        let feet = column(&matrix::mul(&turn, &STANDING), 3);
        assert!(feet.iter().zip([10.0, 20.0 + 2.0 * PIVOT, 30.0]).all(|(a, b)| (a - b).abs() < 1e-3), "{feet:?}");
    }

    #[test]
    fn a_backflip_starts_with_the_head_going_back() {
        let turn = turn_about(&STANDING, -0.1).unwrap();
        assert!(column(&matrix::mul(&turn, &STANDING), 1)[2] < 0.0);
    }
}
