//! A Boo with a bomb on its tail is caught by Mario's spin, swung around and let go. On Yoshi a shake does it. And what a
//! player who is a Boo bumps into.

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::{ACTOR_MARIO, SENSOR_HOST, call, given, has_spun, is_played, is_ram, is_ridden_by, is_true, mode, ram_word, rider, suit};
use crate::coop::write_string;

unsafe extern "Rust" {
    /// `MarioActor::attackOrPushSensor(this, sensor, distance)`: something is near him.
    safe fn orig_fn_803cbde0(c: &mut Cpu);
    /// `HitSensor::receiveMessage(this, message, sender)`.
    safe fn fn_802358f0(c: &mut Cpu);
    /// `LiveActor::getSensor(this, name)`.
    safe fn fn_802379e0(c: &mut Cpu);
    /// `Mario::isDamaging()`.
    safe fn fn_80393b20(c: &mut Cpu);
}

const BOO_CLASS: u32 = at(0x8068_5388);
const SENSOR_RADIUS: u32 = 0x10;
/// A bed of flowers or grass.
const PLANTS_CLASS: u32 = at(0x806A_8238);
const POLE_CLASS: u32 = at(0x806E_DBB8);
/// The kinds of `HitSensor` that are enemies.
const ENEMIES: std::ops::Range<u32> = 0x18..0x3E;
/// How much slimmer Yoshi is as a Boo than Mario.
const SLIMMER: f64 = 28.0;
/// The messages of a spin near by, and of the tongue that holds on to him: he has to let it.
const SPIN_NEAR: u32 = 0x3C;
const TONGUE_HOLDS: u32 = 0x4F;
/// How far Mario's own spin reaches.
const REACH: f64 = 600.0;

#[unsafe(no_mangle)]
pub fn hle_yoshi_near(c: &mut Cpu) {
    let (mem, actor, sensor, distance) = (c.mem, c.r[3], c.r[4], c.f[1].0);
    // Else a Boo is pushed away from the Yoshi who is seen in his place.
    if ram_word(mem, sensor + SENSOR_HOST).is_some_and(|host| super::stood_in_for(mem, host) == Some(actor)) {
        return;
    }
    if mode(mem, actor) == suit::BOO {
        // One sensor is around the whole bed, and a Boo bounces off all that has one.
        if is_of(mem, sensor, PLANTS_CLASS) {
            return;
        }
        if is_played() && (ENEMIES.contains(&mem.r32(sensor)) || is_of(mem, sensor, POLE_CLASS)) {
            c.f[1].0 += SLIMMER;
        }
    }
    let catches = has_spun() && is_ridden_by(mem, actor) && is_boo(mem, sensor) && distance < REACH + f64::from(mem.rf32(sensor + SENSOR_RADIUS));
    orig_fn_803cbde0(c);
    if catches {
        let name = given(c);
        write_string(mem, name, "Body");
        let body = call(c, fn_802379e0, &[actor, name]);
        call(c, fn_802358f0, &[sensor, SPIN_NEAR, body]);
    }
}

fn is_boo(mem: Mem, sensor: u32) -> bool {
    is_of(mem, sensor, BOO_CLASS)
}

fn is_of(mem: Mem, sensor: u32, class: u32) -> bool {
    ram_word(mem, sensor + SENSOR_HOST).is_some_and(|host| mem.r32(host) == class)
}

/// Whether the message is a held Boo's tongue on Yoshi's rider, who holds on unless he is being hurt.
pub fn holds_on(c: &mut Cpu, receiver: u32, message: u32) -> bool {
    let mem = c.mem;
    if message != TONGUE_HOLDS || !is_ram(receiver + SENSOR_HOST, 4) {
        return false;
    }
    let Some(mario) = rider(mem).filter(|&actor| actor == mem.r32(receiver + SENSOR_HOST)).and_then(|actor| ram_word(mem, actor + ACTOR_MARIO)) else {
        return false;
    };
    !is_true(c, fn_80393b20, &[mario])
}
