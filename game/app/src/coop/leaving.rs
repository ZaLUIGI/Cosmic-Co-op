//! Leaving a session for the game's title.
//!
//! A joined player whose session ends is playing on a copy of the host's save: the game goes back to its title by the request its
//! own pause menu makes for Save and Quit, and the title says why. From there the player's own saves are the ones on offer; the
//! copy is never listed. A host who goes back to the title ends the session: nobody is left in a stage to share.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_render::title;
use sb4_runtime::Cpu;

use super::place;
use super::puppet::call;

unsafe extern "Rust" {
    /// `GameSequenceFunction::requestChangeStageTitle()`: what the pause menu asks for on "Save and Quit".
    safe fn fn_804d6260(c: &mut Cpu);
}

/// The session ended while the game played the host's copy: the game is to go back to its title.
static PENDING: AtomicBool = AtomicBool::new(false);
/// The title has something to say of the session that ended, and what.
static TELL: AtomicBool = AtomicBool::new(false);
static REASON: Mutex<String> = Mutex::new(String::new());
/// A stage was played in a session since the title was last seen.
static IN_STAGE: AtomicBool = AtomicBool::new(false);

/// What the title says when a session ended for `why`.
fn left_text(why: &str) -> String {
    let why = why.trim();
    if why.is_empty() { "Left the session.".into() } else { format!("Left the session: {why}") }
}

/// The session is over. Called from the thread that looks after it.
pub(super) fn session_over(why: &str) {
    if !crate::saves::on_host_copy() || PENDING.load(Ordering::Acquire) {
        return;
    }
    *REASON.lock().unwrap() = left_text(why);
    PENDING.store(true, Ordering::Release);
}

/// The game's frame, while Mario updates: goes back to the title once a session over has asked for it. A game still on its way
/// into a stage goes on until it is in one.
pub(super) fn frame(c: &mut Cpu) {
    if PENDING.swap(false, Ordering::AcqRel) {
        TELL.store(true, Ordering::Release);
        call(c, fn_804d6260, &[]);
    }
}

/// This player is in `stage` with a session on.
pub(super) fn note_stage(stage: &str) {
    if place::in_stage(stage) {
        IN_STAGE.store(true, Ordering::Relaxed);
    }
}

/// The game's title is waiting for the player.
pub fn at_title() {
    let played = IN_STAGE.swap(false, Ordering::Relaxed);
    if TELL.swap(false, Ordering::Acquire) {
        title::tell(REASON.lock().unwrap().clone());
    } else if played && super::hosting() {
        super::leave();
        title::tell("Stopped hosting: you left the game.".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_says_why_the_session_ended() {
        assert_eq!(left_text("The host closed the room."), "Left the session: The host closed the room.");
        assert_eq!(left_text("  "), "Left the session.");
    }
}
