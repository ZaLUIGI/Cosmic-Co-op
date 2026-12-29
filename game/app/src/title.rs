//! When the game's title waits for the player, and when it goes on.

use std::sync::atomic::{AtomicBool, Ordering};

use sb4_render::title::{set_waiting, skip_intro};
use sb4_runtime::Cpu;

unsafe extern "Rust" {
    safe fn orig_fn_804a5180(c: &mut Cpu);
    safe fn orig_fn_804a5310(c: &mut Cpu);
    safe fn orig_fn_8013cf50(c: &mut Cpu);
}

/// The title has been reached since the game started.
static TITLE_SEEN: AtomicBool = AtomicBool::new(false);

#[unsafe(no_mangle)]
pub fn hle_title_waits(c: &mut Cpu) {
    set_waiting(true);
    TITLE_SEEN.store(true, Ordering::Relaxed);
    let title = c.r[3];
    crate::coop::leaving::at_title();
    crate::saves::at_title(c);
    c.r[3] = title;
    orig_fn_804a5180(c);
}

#[unsafe(no_mangle)]
pub fn hle_title_decided(c: &mut Cpu) {
    set_waiting(false);
    orig_fn_804a5310(c);
}

#[unsafe(no_mangle)]
pub fn hle_title_intro(c: &mut Cpu) {
    set_waiting(false);
    // It plays once, as the player chose; coming back to the title does not play it again.
    let plays = crate::conveniences::choices().play_intro;
    if !plays || TITLE_SEEN.load(Ordering::Relaxed) {
        skip_intro();
    }
    orig_fn_8013cf50(c);
}
