//! Whether the game's sound effects (reverb, voice filters, made tones) are heard.

use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(true);

/// Turns the effects on, or off for dry sound.
pub fn set_effects(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub(crate) fn on() -> bool {
    ON.load(Ordering::Relaxed)
}
