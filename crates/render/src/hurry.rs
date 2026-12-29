//! The game asking for speed: a cutscene or a talk that the player holds + over.

use std::sync::atomic::{AtomicBool, Ordering};

static ASKED: AtomicBool = AtomicBool::new(false);

/// The game wants to run fast, or no longer does.
pub fn set(on: bool) {
    ASKED.store(on, Ordering::Relaxed);
}

/// Whether the game wants to run fast now.
pub fn asked() -> bool {
    ASKED.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ask_stays_until_the_game_takes_it_back() {
        set(true);
        assert!(asked());
        set(false);
        assert!(!asked());
    }
}
