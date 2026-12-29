//! Text speed: how fast the game's text appears.
//!
//! The game's text boxes that appear letter by letter (the talk balloons, and what else uses
//! the same text former) keep one counter each: frames since the text began to appear. One
//! routine adds one to it every frame, up to the frame by which the last letter has come
//! (`(a constant + the number of letters x the delay per letter) / the fade's speed`, past
//! the text's start); each letter's opacity is worked out from the counter as it is drawn,
//! and the game asks the same counter whether all of the text has appeared (which is when
//! the A button's picture comes, and when a press turns the page instead of hurrying it).
//!
//! That routine is hooked. At the player's text speed it runs more than once a frame, so the
//! counter goes that many times as fast; for instant text it runs until the counter stops
//! moving, so the text is all there in the frame it starts. Nothing else is touched: the
//! game's own code moves the counter, and everything that reads it sees a text that simply
//! appeared sooner.

use sb4_runtime::Cpu;
use sb4_settings::TextSpeed;
use std::sync::atomic::{AtomicU32, Ordering};

unsafe extern "Rust" {
    safe fn orig_fn_80466870(c: &mut Cpu);
}

/// The counter, in the text's state (the routine's argument).
const COUNTER: u32 = 8;
/// The number of letters, in the same.
const LETTERS: u32 = 0x14;
/// Instant text: the routine is run until the counter stops, and no more often than this (a
/// text takes a few hundred frames to appear at most).
const MOST_STEPS: u32 = 100_000;

/// How many times a frame the counter moves: 1 as the game has it, `u32::MAX` for instant.
static STEPS: AtomicU32 = AtomicU32::new(1);

/// Puts the player's text speed in effect, from the next frame.
pub fn set_speed(speed: TextSpeed) {
    STEPS.store(speed.steps().unwrap_or(u32::MAX), Ordering::Relaxed);
}

/// The text former's "one more frame has passed" for a text that is appearing: `(state)`.
#[unsafe(no_mangle)]
pub fn hle_text_appear(c: &mut Cpu) {
    let state = c.r[3];
    let before = c.mem.r32(state + COUNTER);
    orig_fn_80466870(c);
    let steps = STEPS.load(Ordering::Relaxed);
    let mut at = c.mem.r32(state + COUNTER);
    let mut done = 1;
    // On while the counter moves: stopped, it has reached the frame the last letter comes by.
    while done < steps.min(MOST_STEPS) && at != before {
        c.r[3] = state;
        orig_fn_80466870(c);
        let now = c.mem.r32(state + COUNTER);
        if now == at {
            break;
        }
        at = now;
        done += 1;
    }
    c.r[3] = state;
    if before == 0 && at != 0 {
        sb4_hw::log_at!(2, "[text] a text of {} letters begins to appear ({} frames of it in its first)", c.mem.r32(state + LETTERS), at);
    }
}
