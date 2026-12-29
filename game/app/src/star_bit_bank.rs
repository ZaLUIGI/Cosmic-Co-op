//! The Star Bit bank's arrows move Star Bits five times as fast.

use crate::region::span;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use sb4_runtime::Cpu;

unsafe extern "Rust" {
    safe fn orig_fn_80030480(c: &mut Cpu);
    safe fn orig_fn_80030400(c: &mut Cpu);
    safe fn orig_fn_800085c0(c: &mut Cpu);
    safe fn orig_fn_8004e1c0(c: &mut Cpu);
}

/// The bank's whole code, one unnamed function.
const BANK_CODE: Range<u32> = span(0x8049_7ac0..0x8049_7e48);
/// The part of it that moves the Star Bits and plays their sound and rumble.
const BANK_MOVES: Range<u32> = span(0x8049_7c3c..0x8049_7e48);

/// Sound and rumble of the moves are kept to this many frames apart.
const FEEDBACK_GAP: u64 = 4;
/// How much sooner the bank's hold thresholds come.
const SPEED_UP: i32 = 5;

static LAST_SOUND: AtomicU64 = AtomicU64::new(0);
static LAST_RUMBLE: AtomicU64 = AtomicU64::new(0);

/// Whether this frame may play a bank feedback, noting it if so.
fn feedback_due(last: &AtomicU64) -> bool {
    let now = crate::warp::frame();
    let before = last.load(Ordering::Relaxed);
    let due = now >= before + FEEDBACK_GAP || now < before;
    if due {
        last.store(now, Ordering::Relaxed);
    }
    due
}

/// `MR::isIntervalStep(actor, interval)`: the bank moves every frame.
#[unsafe(no_mangle)]
pub fn hle_interval_step(c: &mut Cpu) {
    if BANK_CODE.contains(&c.lr) {
        c.r[3] = 1;
    } else {
        orig_fn_80030480(c);
    }
}

/// `MR::isGreaterStep(actor, step)`: the bank's thresholds come sooner.
#[unsafe(no_mangle)]
pub fn hle_greater_step(c: &mut Cpu) {
    if BANK_CODE.contains(&c.lr) {
        c.r[4] = (c.r[4] as i32 / SPEED_UP) as u32;
    }
    orig_fn_80030400(c);
}

/// Plays a system sound.
#[unsafe(no_mangle)]
pub fn hle_system_sound(c: &mut Cpu) {
    if !BANK_MOVES.contains(&c.lr) || feedback_due(&LAST_SOUND) {
        orig_fn_800085c0(c);
    }
}

/// `MR::tryRumblePadVeryWeak(actor, pad)`.
#[unsafe(no_mangle)]
pub fn hle_very_weak_rumble(c: &mut Cpu) {
    if !BANK_MOVES.contains(&c.lr) || feedback_due(&LAST_RUMBLE) {
        orig_fn_8004e1c0(c);
    }
}
