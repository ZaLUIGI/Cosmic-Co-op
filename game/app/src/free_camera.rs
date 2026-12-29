//! The camera: turned all the way around the player with the D-Pad and the mouse, or, with that
//! option off, turned smoothly by the D-Pad instead of in steps of 45 degrees.
//!
//! The game's camera is chosen per area and only the follow and tower cameras listen to the D-Pad.
//! So the turn is made after them: `CameraDirector::createViewMtx` builds the view from the
//! director's pose (watch point, up and eye), and the hook puts the eye and the watch point around
//! the player first. Everything that comes after uses it, and the game's cameras never see the turn,
//! so they cannot undo it. The player's direction is kept in the world and carried along when
//! gravity turns, and the line from the player to the eye is checked against the map.
//!
//! The game's own camera is left to itself in 2D sections, while a scene or another camera man has
//! the view, and until the player first turns it. C eases back to it.

mod vector;

use sb4_code::at;
use crate::region::span;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use sb4_input::button;
use sb4_runtime::{Cpu, Mem, ps::Ps};
use vector::{V, add, cross, dot, join, len, mul, rotate, sideways, split, sub, unit};

unsafe extern "Rust" {
    safe fn orig_fn_8011e0e0(c: &mut Cpu);
    safe fn orig_fn_8011e130(c: &mut Cpu);
    safe fn orig_fn_8002a3a0(c: &mut Cpu);
    safe fn orig_fn_8002a3d0(c: &mut Cpu);
    safe fn orig_fn_8002a370(c: &mut Cpu);
    safe fn orig_fn_8010fdf0(c: &mut Cpu);
    safe fn orig_fn_80118090(c: &mut Cpu);
    safe fn orig_fn_803a4a70(c: &mut Cpu);
    safe fn orig_fn_8002ab80(c: &mut Cpu);
    safe fn orig_fn_801141c0(c: &mut Cpu);
    safe fn orig_fn_804cd7a0(c: &mut Cpu);
    /// `MR::getFirstPolyOnLineToMap(hit, triangle, from, move, partsFilter, triangleFilter)`.
    safe fn fn_80038040(c: &mut Cpu);
}

/// Where the game asks whether the camera should turn a step to the left or the right.
const ASKS_TURN: [Range<u32>; 2] = [span(0x8011_e0e0..0x8011_e12c), span(0x8011_e130..0x8011_e17c)];
/// `CameraFollow::checkShiftStateToRound`, which turns the camera a step.
const SHIFTS_ROUND: Range<u32> = span(0x8011_7970..0x8011_7a90);
/// Where `CameraDirector::controlCameraSE` asks for D-Pad down, to play its "can't turn" beep.
const BEEPS_DOWN: u32 = at(0x8011_52b0) + 0x300;

/// The D-Pad held this many frames turns the camera on, a little each frame.
const HOLD_FRAMES: u64 = 12;
/// How far the camera turns each frame of a held D-Pad, in radians.
const STEP: f64 = 0.035;
const NONE: u64 = u64::MAX;

const DIRECTOR_STACK: u32 = 0x18;
const DIRECTOR_POSE: u32 = 0x20;
const DIRECTOR_TARGET: u32 = 0x3C;
const DIRECTOR_INTERPOLATOR: u32 = 0x44;
const DIRECTOR_GAME_MAN: u32 = 0x50;
const POSE_WATCH: u32 = 0xC;
const POSE_UP: u32 = 0x18;
const POSE_EYE: u32 = 0x24;
const POSE_SIZE: u32 = 0x58;
/// In the game's camera man: the camera it runs now.
const MAN_CAMERA: u32 = 0x58;
const TARGET_PLAYER_ACTOR: u32 = 0x14;
const TARGET_PLAYER_GRAVITY: u32 = 0x3C;
const ACTOR_POSITION: u32 = 0x63C;
/// In the camera interpolator: the binder whose first word is the map filter the game's own camera uses.
const INTERPOLATOR_BINDER: u32 = 0x94;
/// In `Mario`: two flags words; a 2D section sets one of these bits.
const MARIO_FLAGS: u32 = 0x10;
const MARIO_FLAT_BIT: u32 = 0x100;
const MARIO_FLAT_BIT_2: u32 = 0x400;
/// In the star pointer's controller: the mode it was left in.
const POINTER_MODE: u32 = 0xCC;

/// Virtual tables of the game's cameras the free camera leaves alone: 2D and scene cameras.
const SLIDE_CAMERA: u32 = at(0x8067_E098);
const SCENE_CAMERAS: [u32; 7] = [at(0x8067_BF40), at(0x8067_C010), at(0x8067_C308), at(0x8067_DE60), at(0x8067_E168), at(0x8067_E1D0), at(0x8067_E238)];

const MIN_DISTANCE: f64 = 500.0;
const MAX_DISTANCE: f64 = 2400.0;
/// How far the eye may look down at the player, and up from above, in radians.
const LOWEST: f64 = -30.0 * std::f64::consts::PI / 180.0;
const HIGHEST: f64 = 75.0 * std::f64::consts::PI / 180.0;
/// Looking up past this the eye stays at that height and the view tilts up instead.
const TILT_FROM: f64 = -12.0 * std::f64::consts::PI / 180.0;
/// The turn the D-Pad makes, in radians a frame, and how fast it builds up.
const DPAD_YAW: f64 = 2.4 / 60.0;
const DPAD_PITCH: f64 = 1.6 / 60.0;
const TURN_EASE: f64 = 0.35;
/// Where the eye stops short of a wall, and the least it may come to the player.
const WALL_MARGIN: f64 = 60.0;
const LEAST_DISTANCE: f64 = 80.0;
/// How much of the way back out the eye goes each frame once the way is clear.
const PULL_BACK: f64 = 0.08;
/// The height of the player's middle above his feet.
const MIDDLE: f64 = 100.0;

/// The game's own turning, for the smooth turn: when each side was pressed, and whether this frame's
/// press is a held repeat.
static PRESSED_AT: [AtomicU64; 2] = [AtomicU64::new(NONE), AtomicU64::new(NONE)];
static REPEAT: AtomicBool = AtomicBool::new(false);
static FROM_SHIFT: AtomicBool = AtomicBool::new(false);
static ANGLE: AtomicU32 = AtomicU32::new(0);

static FLAT: AtomicBool = AtomicBool::new(false);
/// The free camera takes turns now, and the star pointer is in play mode.
static LIVE: AtomicBool = AtomicBool::new(false);
static PLAYING: AtomicBool = AtomicBool::new(false);

fn free_camera_on() -> bool {
    crate::conveniences::choices().free_camera
}

fn is_ram(address: u32, len: u32) -> bool {
    Mem::is_ram(address, len)
}

fn publish() {
    sb4_input::camera::live(LIVE.load(Ordering::Relaxed) && PLAYING.load(Ordering::Relaxed));
}

/// Whether the game's mode of the star pointer is the one for play (not a menu's).
fn plays(mode: u32) -> bool {
    mode == 0x18 || (0x10..=0x13).contains(&mode)
}

fn turns_the_game_camera() -> bool {
    !free_camera_on()
}

fn asks_for_a_turn(c: &mut Cpu, orig: fn(&mut Cpu)) {
    let link = c.lr;
    if free_camera_on() {
        if LIVE.load(Ordering::Relaxed) {
            c.r[3] = 0;
            return;
        }
    } else {
        FROM_SHIFT.store(SHIFTS_ROUND.contains(&c.lr), Ordering::Relaxed);
    }
    orig(c);
    c.lr = link;
}

/// `CameraLocalUtil::testCameraPadTriggerRoundLeft`: with the free camera it does not turn in steps.
#[unsafe(no_mangle)]
pub fn hle_turn_left_asked(c: &mut Cpu) {
    asks_for_a_turn(c, orig_fn_8011e0e0);
}

#[unsafe(no_mangle)]
pub fn hle_turn_right_asked(c: &mut Cpu) {
    asks_for_a_turn(c, orig_fn_8011e130);
}

/// The press the camera's turn asked for: the D-Pad held long enough keeps answering "pressed", so the camera keeps turning.
fn pad_trigger(c: &mut Cpu, orig: fn(&mut Cpu), side: usize) {
    let link = c.lr;
    if !ASKS_TURN[side].contains(&link) || !turns_the_game_camera() {
        return orig(c);
    }
    orig(c);
    c.lr = link;
    let bit = if side == 0 { button::LEFT } else { button::RIGHT };
    let held = crate::remote::buttons() & bit != 0;
    let now = crate::warp::frame();
    let at = PRESSED_AT[side].load(Ordering::Relaxed);
    if c.r[3] & 0xff != 0 {
        PRESSED_AT[side].store(now, Ordering::Relaxed);
        REPEAT.store(false, Ordering::Relaxed);
    } else if held && FROM_SHIFT.load(Ordering::Relaxed) && at != NONE && now >= at + HOLD_FRAMES {
        c.r[3] = 1;
        REPEAT.store(true, Ordering::Relaxed);
    } else if !held {
        PRESSED_AT[side].store(NONE, Ordering::Relaxed);
    }
}

/// `MR::testCorePadTriggerLeft`.
#[unsafe(no_mangle)]
pub fn hle_left_pressed(c: &mut Cpu) {
    pad_trigger(c, orig_fn_8002a3a0, 0);
}

/// `MR::testCorePadTriggerRight`.
#[unsafe(no_mangle)]
pub fn hle_right_pressed(c: &mut Cpu) {
    pad_trigger(c, orig_fn_8002a3d0, 1);
}

/// `MR::testCorePadTriggerDown`: with the free camera D-Pad down tilts it, without the game's "can't" beep.
#[unsafe(no_mangle)]
pub fn hle_down_pressed(c: &mut Cpu) {
    if c.lr == BEEPS_DOWN && free_camera_on() && LIVE.load(Ordering::Relaxed) {
        c.r[3] = 0;
        return;
    }
    orig_fn_8002a370(c);
}

/// `MR::crossToPolar(a, b, &radius, &angleX, &angleY)`: the camera's angle around its target, for the smooth turn.
#[unsafe(no_mangle)]
pub fn hle_cross_to_polar(c: &mut Cpu) {
    let (link, angle_out) = (c.lr, c.r[7]);
    let wanted = SHIFTS_ROUND.contains(&link) && REPEAT.load(Ordering::Relaxed) && turns_the_game_camera();
    orig_fn_8010fdf0(c);
    c.lr = link;
    if wanted && is_ram(angle_out, 4) {
        ANGLE.store(c.mem.r32(angle_out), Ordering::Relaxed);
    }
}

/// `CameraFollow::startRound(angle, speed)`: a held D-Pad asks for an angle just a step ahead.
#[unsafe(no_mangle)]
pub fn hle_start_round(c: &mut Cpu) {
    if SHIFTS_ROUND.contains(&c.lr) && turns_the_game_camera() && REPEAT.swap(false, Ordering::Relaxed) {
        let angle = f64::from(f32::from_bits(ANGLE.load(Ordering::Relaxed)));
        // The game asked for the angle plus or minus 45 degrees.
        let direction = if c.f[1].0 > angle { 1.0 } else { -1.0 };
        c.f[1] = Ps::s(angle + direction * STEP);
    }
    orig_fn_80118090(c);
}

/// `Mario::check2DMode`: whether Mario is in a 2D section.
#[unsafe(no_mangle)]
pub fn hle_check_2d(c: &mut Cpu) {
    let (mario, link) = (c.r[3], c.lr);
    orig_fn_803a4a70(c);
    c.lr = link;
    if free_camera_on() && is_ram(mario + MARIO_FLAGS, 8) {
        let flat = c.mem.r32(mario + MARIO_FLAGS) & MARIO_FLAT_BIT != 0 || c.mem.r32(mario + MARIO_FLAGS + 4) & MARIO_FLAT_BIT_2 != 0;
        FLAT.store(flat, Ordering::Relaxed);
    }
}

/// `MR::testFpViewStartTrigger`: with the free camera D-Pad up tilts it, so it starts no first-person view.
#[unsafe(no_mangle)]
pub fn hle_first_person_asked(c: &mut Cpu) {
    if free_camera_on() && LIVE.load(Ordering::Relaxed) {
        c.r[3] = 0;
        return;
    }
    orig_fn_8002ab80(c);
}

/// `StarPointerOnOffController::updateMode`: the free camera only turns while the pointer is for play.
#[unsafe(no_mangle)]
pub fn hle_pointer_mode(c: &mut Cpu) {
    let (this, link) = (c.r[3], c.lr);
    crate::character_icons::frame(c.mem);
    crate::yoshi::pointer_is(this);
    orig_fn_804cd7a0(c);
    c.lr = link;
    if is_ram(this + POINTER_MODE, 4) {
        PLAYING.store(plays(c.mem.r32(this + POINTER_MODE)), Ordering::Relaxed);
        publish();
    }
}

struct State {
    /// The scene's camera director: a new one is a new stage, which starts over.
    director: u32,
    /// The player turned the camera: their direction is used.
    engaged: bool,
    /// Easing back to the game's camera.
    leaving: bool,
    /// 0 to 1: how much of the player's pivot and distance is used.
    weight: f64,
    /// The eye's direction from the pivot (unit, world) and the up vector it was last carried with.
    dir: V,
    up: V,
    /// The D-Pad's turn, smoothed (radians a frame).
    yaw_speed: f64,
    pitch_speed: f64,
    c_was_down: bool,
    /// How far out the eye may be now: in at once, back out slowly.
    pull: f64,
}

impl State {
    const fn new() -> Self {
        Self {
            director: 0,
            engaged: false,
            leaving: false,
            weight: 0.0,
            dir: [0.0, 0.0, 1.0],
            up: [0.0, 1.0, 0.0],
            yaw_speed: 0.0,
            pitch_speed: 0.0,
            c_was_down: false,
            pull: f64::MAX,
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::new());

/// The line from the player to the eye that the map is asked about.
struct Sight {
    pose: u32,
    from: V,
    to_eye: V,
    watch: V,
    filter: u32,
}

fn read_v(m: &Mem, at: u32) -> V {
    [0, 4, 8].map(|k| f64::from(m.rf32(at + k)))
}

fn write_v(m: &Mem, at: u32, v: V) {
    for (k, x) in v.into_iter().enumerate() {
        m.wf32(at + 4 * k as u32, x as f32);
    }
}

/// `CameraDirector::createViewMtx`: puts the eye where the player turned it, then lets the game build the view.
#[unsafe(no_mangle)]
pub fn hle_free_camera_view(c: &mut Cpu) {
    let (director, link) = (c.r[3], c.lr);
    // The turn is taken every frame so none piles up while unused.
    let drag = sb4_input::camera::take_drag();
    LIVE.store(false, Ordering::Relaxed);
    let sight = if !free_camera_on() {
        let mut state = STATE.lock().unwrap();
        (state.engaged, state.leaving, state.weight) = (false, false, 0.0);
        None
    } else if is_ram(director, 0x60) {
        place_eye(c, director, drag)
    } else {
        None
    };
    publish();
    if let Some(sight) = sight {
        keep_out_of_walls(c, &sight);
    }
    c.r[3] = director;
    c.lr = link;
    orig_fn_801141c0(c);
}

/// Whether a scene has the view (a camera man other than the game's, or a scene-like camera of it), and whether the
/// game's camera is the 2D slide one.
fn in_charge(m: &Mem, director: u32) -> Option<(bool, bool)> {
    let stack = m.r32(director + DIRECTOR_STACK);
    if !is_ram(stack, 12) {
        return None;
    }
    let (elements, count) = (m.r32(stack), m.r32(stack + 8));
    if count == 0 || count > 8 || !is_ram(elements + (count - 1) * 4, 4) {
        return None;
    }
    let man = m.r32(elements + (count - 1) * 4);
    let game = m.r32(director + DIRECTOR_GAME_MAN);
    if man != game || !is_ram(game + MAN_CAMERA, 4) {
        return Some((man != game, false));
    }
    let camera = m.r32(game + MAN_CAMERA);
    let table = if is_ram(camera, 4) { m.r32(camera) } else { 0 };
    Some((SCENE_CAMERAS.contains(&table), table == SLIDE_CAMERA))
}

/// What the D-Pad and the mouse turn the camera by this frame, in radians (+ yaw looks right, + pitch looks up).
fn turn_wanted(state: &mut State, buttons: u32, drag: [f32; 2]) -> (f64, f64) {
    let pressed = |bit: u32| if buttons & bit != 0 { 1.0 } else { 0.0 };
    let want_yaw = (pressed(button::RIGHT) - pressed(button::LEFT)) * DPAD_YAW;
    let want_pitch = (pressed(button::UP) - pressed(button::DOWN)) * DPAD_PITCH;
    state.yaw_speed += (want_yaw - state.yaw_speed) * TURN_EASE;
    state.pitch_speed += (want_pitch - state.pitch_speed) * TURN_EASE;
    for speed in [&mut state.yaw_speed, &mut state.pitch_speed] {
        if speed.abs() < 1e-5 {
            *speed = 0.0;
        }
    }
    (state.yaw_speed + f64::from(drag[0]), state.pitch_speed + f64::from(drag[1]))
}

/// Up is against the player's gravity, not the game camera's up (some cameras tilt it). It eases there, and the
/// player's direction is carried along, so walking around a planet turns the view smoothly.
fn carry_up(state: &mut State, want: V) {
    let mut axis = cross(state.up, want);
    let mut s = len(axis);
    let angle = s.atan2(dot(state.up, want));
    let step = angle.min(0.02 + angle * 0.15);
    if s < 1e-7 && angle > 1.0 {
        // Turned right over: around the side.
        axis = cross(state.up, state.dir);
        s = len(axis);
        if s < 1e-7 {
            axis = sideways(state.up);
            s = len(axis);
        }
    }
    if s > 1e-7 && step > 0.0 {
        let k = mul(axis, 1.0 / s);
        state.up = unit(rotate(state.up, k, step));
        state.dir = unit(rotate(state.dir, k, step));
    }
}

/// Eases the eye's direction toward the game's, and hands the view back when it is there.
fn ease_back(state: &mut State, game_dir: V) {
    let axis = cross(state.dir, game_dir);
    let s = len(axis);
    let angle = s.atan2(dot(state.dir, game_dir));
    let step = angle.min(0.03 + angle * 0.12);
    if s > 1e-7 {
        state.dir = unit(rotate(state.dir, mul(axis, 1.0 / s), step));
    }
    state.weight = (state.weight - 0.06).max(0.0);
    if angle - step < 0.004 && state.weight <= 0.0 {
        state.engaged = false;
        state.leaving = false;
    }
}

/// Turns the player's direction by `yaw` and `pitch`, within the tilt limits (a game angle outside them is left alone
/// until turned back inside).
fn turn(state: &mut State, game_dir: V, yaw: f64, pitch: f64) {
    let up = state.up;
    let (elevation, flat) = split(state.dir, up).unwrap_or_else(|| {
        // Straight above or below: the game's side for the horizontal part.
        let flat = split(game_dir, up).map_or_else(|| sideways(up), |(_, flat)| flat);
        (dot(state.dir, up).clamp(-1.0, 1.0).asin(), flat)
    });
    // Looking right turns the eye clockwise seen from above.
    let flat = unit(rotate(flat, up, -yaw));
    let mut lowered = elevation - pitch;
    if lowered > HIGHEST && lowered > elevation {
        lowered = elevation.max(HIGHEST);
    }
    if lowered < LOWEST && lowered < elevation {
        lowered = elevation.min(LOWEST);
    }
    state.dir = unit(join(lowered, flat, up));
}

/// The player's position (the camera target's actor), if the camera is on the player.
fn player_position(m: &Mem, target: u32, on_player: bool) -> Option<u32> {
    if !on_player || !is_ram(target + TARGET_PLAYER_ACTOR, 4) {
        return None;
    }
    let actor = m.r32(target + TARGET_PLAYER_ACTOR);
    is_ram(actor + ACTOR_POSITION, 12).then_some(actor + ACTOR_POSITION)
}

/// Puts the eye and the watch point where the player turned them. Returns the line to check against the map.
fn place_eye(c: &Cpu, director: u32, drag: [f32; 2]) -> Option<Sight> {
    let m = &c.mem;
    let mut state = STATE.lock().unwrap();
    if director != state.director {
        *state = State::new();
        state.director = director;
        FLAT.store(false, Ordering::Relaxed);
    }
    let pose = m.r32(director + DIRECTOR_POSE);
    if !is_ram(pose, POSE_SIZE) {
        return None;
    }
    let (scene, slide) = in_charge(m, director)?;
    if scene {
        // Left as it is, the player's direction kept for after.
        return None;
    }
    let flat = slide || FLAT.load(Ordering::Relaxed);
    let buttons = crate::remote::buttons();
    let c_down = buttons & button::C != 0;
    let c_pressed = c_down && !state.c_was_down;
    state.c_was_down = c_down;

    let watch = read_v(m, pose + POSE_WATCH);
    let game_up = unit(read_v(m, pose + POSE_UP));
    let game_eye = read_v(m, pose + POSE_EYE);
    let game_offset = sub(game_eye, watch);
    let game_distance = len(game_offset);
    if len(game_up) < 0.5 || game_distance < 1.0 {
        return None;
    }
    let game_dir = mul(game_offset, 1.0 / game_distance);
    let holder = m.r32(director + DIRECTOR_TARGET);
    let target = if is_ram(holder, 16) { m.r32(holder + 4) } else { 0 };
    let on_player = target != 0 && target == m.r32(holder + 12);

    let (yaw, pitch) = turn_wanted(&mut state, buttons, drag);
    // A turn still gliding to a stop does not count as steering.
    let steering = buttons & (button::LEFT | button::RIGHT | button::UP | button::DOWN) != 0 || drag != [0.0, 0.0];
    if flat {
        state.leaving |= state.engaged;
    } else {
        LIVE.store(true, Ordering::Relaxed);
        if (yaw != 0.0 || pitch != 0.0) && (!state.engaged || state.leaving) {
            if !state.engaged {
                (state.dir, state.up) = (game_dir, game_up);
            }
            (state.engaged, state.leaving) = (true, false);
        }
    }
    if !state.engaged {
        (state.weight, state.pull) = (0.0, f64::MAX);
        return None;
    }

    let mut want_up = game_up;
    if on_player && is_ram(target + TARGET_PLAYER_GRAVITY, 12) {
        let gravity = read_v(m, target + TARGET_PLAYER_GRAVITY);
        if len(gravity) > 0.5 {
            want_up = unit(mul(gravity, -1.0));
        }
    }
    carry_up(&mut state, want_up);
    let up = state.up;
    if state.leaving {
        ease_back(&mut state, game_dir);
        if !state.engaged {
            return None;
        }
    } else {
        state.weight = (state.weight + 0.06).min(1.0);
        if c_pressed && !steering {
            // C, not while steering: back to the game's own camera, eased like a 2D section's.
            (state.yaw_speed, state.pitch_speed, state.leaving) = (0.0, 0.0, true);
        }
        turn(&mut state, game_dir, yaw, pitch);
    }

    // The pivot is the player, at the height of the game's watch point.
    let (mut pivot, mut from) = (watch, watch);
    if let Some(at) = player_position(m, target, on_player) {
        let feet = read_v(m, at);
        pivot = add(feet, mul(up, dot(sub(watch, feet), up).clamp(-50.0, 350.0)));
        from = add(feet, mul(up, MIDDLE));
    }
    let distance = game_distance.clamp(MIN_DISTANCE, MAX_DISTANCE);
    let w = state.weight * state.weight * (3.0 - 2.0 * state.weight);
    let mut watch_at = add(watch, mul(sub(pivot, watch), w));
    let d = game_distance + (distance - game_distance) * w;
    // Looking up past TILT_FROM the eye stays at that height and the view tilts up instead, so the sky comes into view
    // and the eye stays out of the ground.
    let mut eye_dir = state.dir;
    let mut rise = 0.0;
    if let Some((elevation, level)) = split(state.dir, up).filter(|&(e, _)| e < TILT_FROM) {
        eye_dir = unit(join(TILT_FROM, level, up));
        rise = d * (TILT_FROM.cos() * (-elevation).tan() + TILT_FROM.sin()) * w;
    }
    let eye = add(watch_at, mul(eye_dir, d));
    watch_at = add(watch_at, mul(up, rise));
    write_v(m, pose + POSE_WATCH, watch_at);
    write_v(m, pose + POSE_EYE, eye);
    let up_out = unit(add(game_up, mul(sub(up, game_up), w)));
    write_v(m, pose + POSE_UP, if len(up_out) > 0.5 { up_out } else { up });

    // The map is checked first: the game's own check only nudges the eye out of a surface it touches.
    let to_eye = sub(eye, from);
    let interpolator = m.r32(director + DIRECTOR_INTERPOLATOR);
    let binder = if is_ram(interpolator + INTERPOLATOR_BINDER, 4) { m.r32(interpolator + INTERPOLATOR_BINDER) } else { 0 };
    let filter = if is_ram(binder, 4) { m.r32(binder) } else { 0 };
    (len(to_eye) >= 1.0 && is_ram(filter, 4)).then_some(Sight { pose, from, to_eye, watch: watch_at, filter })
}

/// Asks the map what is between the player and the eye and pulls the eye in front of it.
fn keep_out_of_walls(c: &mut Cpu, sight: &Sight) {
    const FRAME: u32 = 96;
    let saved = c.r[1];
    c.r[1] -= FRAME;
    let (hit, from, to_eye) = (c.r[1] + 16, c.r[1] + 32, c.r[1] + 48);
    write_v(&c.mem, from, sight.from);
    write_v(&c.mem, to_eye, sight.to_eye);
    (c.r[3], c.r[4], c.r[5], c.r[6], c.r[7], c.r[8]) = (hit, 0, from, to_eye, 0, sight.filter);
    fn_80038040(c);
    let found = c.r[3] & 0xff != 0;
    let hit_at = read_v(&c.mem, hit);
    c.r[1] = saved;

    let full = len(sight.to_eye);
    let limit = if found { (len(sub(hit_at, sight.from)) - WALL_MARGIN).max(LEAST_DISTANCE).min(full) } else { full };
    let mut state = STATE.lock().unwrap();
    state.pull = if limit < state.pull { limit } else { state.pull + (limit - state.pull) * PULL_BACK };
    if state.pull < full {
        // Pulled in: the eye comes along the line, and the watch point down to the player as much, so close up
        // a watch point above him would not leave him out of view.
        let t = 1.0 - state.pull / full;
        write_v(&c.mem, sight.pose + POSE_EYE, add(sight.from, mul(unit(sight.to_eye), state.pull)));
        write_v(&c.mem, sight.pose + POSE_WATCH, add(sight.watch, mul(sub(sight.from, sight.watch), t)));
    }
}
