//! What a ground pound on Yoshi does where it lands. The game only knows Mario's: what asks about his is told of
//! Yoshi's, and what Yoshi or Mario touches is told that it was hit by one.

use std::sync::Mutex;
use std::sync::atomic::Ordering;

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::{ACTOR_MARIO, POSITION, SENSOR_HOST, UP, call, given, has_spun, is_ram, is_true, ram_word, rider, state, yoshi_of};
use crate::coop::write_string;
use crate::warp::frame;

unsafe extern "Rust" {
    /// `MR::isOnPlayer(sensor)` and `MR::getPlayerGroundNormal()`.
    safe fn orig_fn_8004fa40(c: &mut Cpu);
    safe fn orig_fn_8004f4e0(c: &mut Cpu);
    /// `MR::isPlayerHipDropFalling()`, `isPlayerHipDropLand()` and `isPlayerSwingAction()`.
    safe fn orig_fn_8004fdf0(c: &mut Cpu);
    safe fn orig_fn_8004fe00(c: &mut Cpu);
    safe fn orig_fn_8004fed0(c: &mut Cpu);
    /// `HipDropSwitch::isPlayerOnTop(this)`.
    safe fn orig_fn_802af8f0(c: &mut Cpu);
    /// `HitSensor::receiveMessage(this, message, sender)`.
    safe fn orig_fn_802358f0(c: &mut Cpu);
    /// `MR::isBindedGround(actor)`, `getGroundSensor(actor)` and `getGroundNormal(actor)`.
    safe fn fn_80033960(c: &mut Cpu);
    safe fn fn_80016a60(c: &mut Cpu);
    safe fn fn_80033d60(c: &mut Cpu);
    /// `LiveActor::getSensor(this, name)`.
    safe fn fn_802379e0(c: &mut Cpu);
    /// `MarioAccess::getGroundingPolygon(which)`.
    safe fn fn_803b4ea0(c: &mut Cpu);
    /// `MR::sendArbitraryMsg(message, receiver, sender)`.
    safe fn fn_80015e20(c: &mut Cpu);
    /// `MarioModule::playSound(this, name, how)`, `playEffect(this, name)`, `playEffectRT(this, name, up, position)` and
    /// `stopEffect(this, name)`.
    safe fn fn_803ef490(c: &mut Cpu);
    safe fn fn_803ef410(c: &mut Cpu);
    safe fn fn_803ef430(c: &mut Cpu);
    safe fn fn_803ef470(c: &mut Cpu);
    /// `MarioModule::startPadVib(this, name)` and `startCamVib(this, which)`.
    safe fn fn_803ef560(c: &mut Cpu);
    safe fn fn_803ef4b0(c: &mut Cpu);
    /// `MR::startBckPlayer(name, none)`.
    safe fn fn_8004f5a0(c: &mut Cpu);
}

/// The messages of the game: a trample, a ground pound's hit, the same to the floor, and a touch; those of an enemy's
/// attack, one of which is being crushed between walls.
const TRAMPLE: u32 = 2;
const POUND: u32 = 3;
const POUND_FLOOR: u32 = 4;
const TOUCH: u32 = 6;
const ATTACKS: std::ops::RangeInclusive<u32> = 0x5A..=0x6F;
const CRUSHED: u32 = 0x6C;
/// `LiveActor`: what holds it to the ground; in that, the sensor of the ground it touches.
const BINDER: u32 = 0x60;
const BINDER_GROUND: u32 = 0x44;
/// `Triangle`: the sensor of what it is part of.
const TRIANGLE_SENSOR: u32 = 0x08;
/// `Mario`: which way he falls.
pub const GRAVITY: u32 = 0x1D8;
/// `Mario`: how high he is over the ground, the ground's normal, and how fast he walks.
const HEIGHT: u32 = 0x484;
const GROUND_NORMAL: u32 = 0x368;
const WALK_SPEED: u32 = 0x278;
/// `MarioActor`: his constants. In them, which table counts, then the tables; in a table, how much faster his ground
/// pound gets each frame, and its top speed.
pub const CONSTANTS: u32 = 0x590;
pub const TABLE_NOW: u32 = 0x0C;
const POUND_GAINS: u32 = 0xA8;
const POUND_TOP: u32 = 0xAC;

/// The game's names for the sounds, effects and rumble of Mario's ground pound. The trail is Luigi's, which is green.
const SOUND_TURN: u32 = at(0x806C_18B8);
const SOUND_LAND: u32 = at(0x806C_18C8);
const VOICE_START: u32 = at(0x806C_151C);
const VOICE_LAND: u32 = at(0x806C_152C);
const EFFECT_LAND: u32 = at(0x806C_4124);
const EFFECT_TRAIL: u32 = at(0x806C_47EC);
const RUMBLE_STRONGEST: u32 = at(0x806C_4158);

/// The speed the fall begins with, in game units a frame.
pub const FALLS_FROM: f32 = 45.0;
/// He stays where he landed for this many frames.
const PLANTED: u64 = 15;

/// It counts as landing for this many frames, and wins against enemies for a little longer.
const LANDS: u64 = 4;
const WINS: u64 = 6;
/// A fall that never lands is over after this many.
const FALLS: u64 = 90;

#[derive(Clone, Copy)]
struct Pound {
    since: u64,
    /// Nothing has thrown him another way since.
    dives: bool,
    landed: Option<u64>,
    /// The last ground under Yoshi as he fell, and the one he landed on: 0 for none yet.
    under: u32,
    ground: u32,
    /// The ground is still to be told.
    tell: bool,
    /// A switch that has seen him on top of it.
    seen_by: u32,
}

static POUND_NOW: Mutex<Option<Pound>> = Mutex::new(None);

fn now() -> Option<Pound> {
    *POUND_NOW.lock().unwrap()
}

fn change(f: impl FnOnce(&mut Pound)) {
    if let Some(pound) = POUND_NOW.lock().unwrap().as_mut() {
        f(pound);
    }
}

pub fn forget() {
    *POUND_NOW.lock().unwrap() = None;
}

/// Yoshi turns over in the air.
pub fn begins(c: &mut Cpu, mario: u32) {
    for sound in [SOUND_TURN, VOICE_START] {
        call(c, fn_803ef490, &[mario, sound, u32::MAX]);
    }
    call(c, fn_803ef410, &[mario, EFFECT_TRAIL]);
}

/// Yoshi is thrown down.
pub fn falls() {
    let pound = Pound { since: frame(), dives: true, landed: None, under: 0, ground: 0, tell: false, seen_by: 0 };
    *POUND_NOW.lock().unwrap() = Some(pound);
}

/// How fast Yoshi falls in this frame of a ground pound: faster and faster, as Mario does. On the ground he is let go,
/// or he would never land.
pub fn dive_speed(mem: Mem, actor: u32, mario: u32) -> Option<f32> {
    let pound = now().filter(|pound| pound.dives && pound.landed.is_none())?;
    let constants = ram_word(mem, actor + CONSTANTS)?;
    let table = ram_word(mem, constants + 4 * mem.r32(constants + TABLE_NOW))?;
    let speed = FALLS_FROM + mem.rf32(table + POUND_GAINS) * (frame() - pound.since) as f32;
    let height = mem.rf32(mario + HEIGHT);
    // Not through the ground.
    let most = mem.rf32(table + POUND_TOP).min(height.max(FALLS_FROM));
    (height >= 1.0).then_some(speed.min(most))
}

/// Something else throws him: a spring, or an enemy he bounced off.
pub fn dives_no_more() {
    change(|pound| pound.dives = false);
}

/// He bounced off another player's head: the ground pound ends there, with no landing.
pub fn bounces(c: &mut Cpu, mario: u32) {
    if is_falling() {
        call(c, fn_803ef470, &[mario, EFFECT_TRAIL]);
        forget();
    }
}

impl Pound {
    fn landed_within(&self, frames: u64) -> bool {
        self.landed.is_some_and(|at| frame() <= at + frames)
    }
}

/// Whether Yoshi falls in a ground pound.
pub fn is_falling() -> bool {
    now().is_some_and(|pound| pound.landed.is_none())
}

fn is_landing() -> bool {
    now().is_some_and(|pound| pound.landed_within(LANDS))
}

fn is_sensor(at: u32) -> bool {
    at != 0 && is_ram(at + SENSOR_HOST, 4)
}

/// Each frame, before the game's own control.
pub fn control(c: &mut Cpu, actor: u32, mario: u32, yoshi: u32, on_ground: bool) {
    let mem = c.mem;
    let Some(pound) = now() else { return };
    // A bubble has brought him back to a teammate.
    if crate::coop::bubble::action() != 0 {
        call(c, fn_803ef470, &[mario, EFFECT_TRAIL]);
        return forget();
    }
    // Yoshi has it only in the frames he touches the ground.
    if let Some(under) = ram_word(mem, yoshi + BINDER).map(|binder| mem.r32(binder + BINDER_GROUND)).filter(|&under| is_sensor(under)) {
        change(|pound| pound.under = under);
    }
    if pound.tell {
        change(|pound| pound.tell = false);
        tell_ground(c, actor, yoshi);
    }
    if pound.landed.is_none() && on_ground && frame() > pound.since + 1 {
        change(|pound| (pound.landed, pound.tell) = (Some(frame()), true));
        lands(c, actor, mario);
    }
    if on_ground && pound.landed.is_some() {
        mem.wf32(mario + WALK_SPEED, 0.0);
    }
    let over = match pound.landed {
        Some(at) => frame() > at + PLANTED,
        None => frame() > pound.since + FALLS,
    };
    if over {
        call(c, fn_803ef470, &[mario, EFFECT_TRAIL]);
        forget();
    }
}

/// What Mario's own landing does, but for its pose, which Yoshi has none of.
fn lands(c: &mut Cpu, actor: u32, mario: u32) {
    for sound in [SOUND_LAND, VOICE_LAND] {
        call(c, fn_803ef490, &[mario, sound, u32::MAX]);
    }
    call(c, fn_803ef470, &[mario, EFFECT_TRAIL]);
    call(c, fn_803ef430, &[mario, EFFECT_LAND, mario + GROUND_NORMAL, actor + POSITION]);
    call(c, fn_803ef560, &[mario, RUMBLE_STRONGEST]);
    call(c, fn_803ef4b0, &[mario, 0]);
    let name = given(c);
    write_string(c.mem, name, "LandStiffen");
    call(c, fn_8004f5a0, &[name, 0]);
}

/// Tells the ground Yoshi landed on, as Mario's own landing does: switches, stakes and floors that break wait for it.
fn tell_ground(c: &mut Cpu, actor: u32, yoshi: u32) {
    let mem = c.mem;
    let mut ground = call(c, fn_80016a60, &[yoshi]);
    if ground == 0 {
        ground = now().map_or(0, |pound| pound.under);
    }
    if ground == 0 {
        let polygon = call(c, fn_803b4ea0, &[0]);
        ground = if is_ram(polygon + TRIANGLE_SENSOR, 4) { mem.r32(polygon + TRIANGLE_SENSOR) } else { 0 };
    }
    let name = given(c);
    write_string(mem, name, "Body");
    let body = call(c, fn_802379e0, &[actor, name]);
    if is_sensor(ground) && is_sensor(body) {
        change(|pound| pound.ground = ground);
        call(c, fn_80015e20, &[POUND_FLOOR, ground, body]);
    } else if is_landing() {
        change(|pound| pound.tell = true);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_pound_falling(c: &mut Cpu) {
    orig_fn_8004fdf0(c);
    if is_falling() {
        c.r[3] = 1;
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_pound_landing(c: &mut Cpu) {
    orig_fn_8004fe00(c);
    if is_landing() {
        c.r[3] = 1;
    }
}

/// A shake on Yoshi is a spin to what waits for one, such as the red and blue panels.
#[unsafe(no_mangle)]
pub fn hle_yoshi_spin_asked(c: &mut Cpu) {
    let mem = c.mem;
    orig_fn_8004fed0(c);
    if c.r[3] & 0xFF == 0 && rider(mem).is_some() && has_spun() {
        c.r[3] = 1;
    }
}

fn ridden(mem: Mem) -> Option<(u32, u32)> {
    let actor = rider(mem)?;
    Some((actor, yoshi_of(mem, actor)?))
}

/// The game asks Mario's feet, but on Yoshi it is mostly Yoshi's that touch something.
#[unsafe(no_mangle)]
pub fn hle_yoshi_stands_on(c: &mut Cpu) {
    let Some((_, yoshi)) = ridden(c.mem) else { return orig_fn_8004fa40(c) };
    let sensor = c.r[3];
    let ground = if is_true(c, fn_80033960, &[yoshi]) { call(c, fn_80016a60, &[yoshi]) } else { 0 };
    if ground == 0 {
        return orig_fn_8004fa40(c);
    }
    c.r[3] = (ground == sensor).into();
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_ground_normal(c: &mut Cpu) {
    let mem = c.mem;
    let Some((actor, yoshi)) = ridden(mem) else { return orig_fn_8004f4e0(c) };
    let normal = call(c, fn_80033d60, &[yoshi]);
    let length: f32 = if is_ram(normal, 12) { (0..3).map(|i| mem.rf32(normal + 4 * i).powi(2)).sum() } else { 0.0 };
    // A ridden Yoshi often has no ground: then it is the way up.
    let up = UP.load(Ordering::Relaxed);
    c.r[3] = match ram_word(mem, actor + ACTOR_MARIO) {
        Some(mario) if length < 0.25 && up != 0 => {
            (0..3).for_each(|i| mem.wf32(up + 4 * i, -mem.rf32(mario + GRAVITY + 4 * i)));
            up
        }
        _ => normal,
    };
}

/// A switch asks a frame after it is told, when Yoshi has already bounced off it.
#[unsafe(no_mangle)]
pub fn hle_yoshi_on_switch(c: &mut Cpu) {
    let switch = c.r[3];
    orig_fn_802af8f0(c);
    if !is_landing() {
        return;
    }
    if c.r[3] & 0xFF != 0 {
        change(|pound| pound.seen_by = switch);
    } else if now().is_some_and(|pound| pound.seen_by == switch) {
        c.r[3] = 1;
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_message(c: &mut Cpu) {
    if let Some(pound) = now() {
        pounded(c, &pound);
    }
    let (receiver, message) = (c.r[3], c.r[4]);
    if super::boos::holds_on(c, receiver, message) {
        c.r[3] = 1;
        return;
    }
    orig_fn_802358f0(c);
}

/// Changes a message sent while Yoshi pounds the ground.
fn pounded(c: &mut Cpu, pound: &Pound) {
    let (mem, receiver, message, sender) = (c.mem, c.r[3], c.r[4], c.r[5]);
    let actor = state().actor;
    let Some(yoshi) = yoshi_of(mem, actor).filter(|_| is_sensor(receiver) && is_sensor(sender)) else { return };
    let ours = |sensor: u32| [actor, yoshi].contains(&mem.r32(sensor + SENSOR_HOST));
    if pound.landed_within(WINS) && ATTACKS.contains(&message) && message != CRUSHED && ours(receiver) {
        // An enemy beside the landing takes the hit it meant to give.
        (c.r[3], c.r[4], c.r[5]) = (sender, POUND, receiver);
    } else if pound.landed_within(LANDS) && mem.r32(sender + SENSOR_HOST) == actor && [TRAMPLE, TOUCH].contains(&message) {
        c.r[4] = if pound.ground == 0 || pound.ground == receiver { POUND_FLOOR } else { POUND };
    } else if message == TRAMPLE && ours(sender) && (pound.landed.is_none() || pound.landed_within(WINS)) {
        c.r[4] = POUND;
    }
}
