//! When the game holds still, and when it is silent.
//!
//! The game holds still while the settings menu is open, and, if the player chose so, while
//! its window is in the background; it is silent whenever it holds still, and also in the
//! background if the player chose that. In a co-op session the others play on, so the menu does
//! not stop the game, and choosing to hold still in the background only silences it. Holding still is the guest's clock stopping
//! (`sb4_runtime::clock`): the game's own 60 Hz tick, its alarms and its sound all stop with
//! it, and go on from the same point afterwards.
//!
//! In a headset the window does not count (the player is not at the desk): there the game is
//! in the background while the player is in the headset's own menu, or has taken it off.

use sb4_settings::InBackground;

/// What is asked of the game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// It holds still.
    pub still: bool,
    /// Its sound is faded out (the menu's own sounds are not).
    pub hushed: bool,
}

/// What decides it, and what was last asked for.
#[derive(Clone, Debug)]
pub struct Hold {
    /// The settings menu is open over a picture of the game (see [`Hold::wanted`]).
    pub menu: bool,
    /// The window is the one in use.
    pub focused: bool,
    /// In a headset: whether the player is looking at the game. `None` on a monitor.
    pub headset: Option<bool>,
    pub in_background: InBackground,
    /// The player hosts or has joined a co-op session.
    pub online: bool,
    /// The app is off the screen on a system that may end it there without a word (Android):
    /// nothing of it can be seen or heard, whatever the player chose for the background.
    pub suspended: bool,
    /// The run never holds still: its pictures are being written out, or its window was opened
    /// in the background on purpose (development aids).
    exempt: bool,
    asked: Held,
}

impl Hold {
    pub fn new(in_background: InBackground, exempt: bool) -> Hold {
        Hold { menu: false, focused: true, headset: None, in_background, online: false, suspended: false, exempt, asked: Held::default() }
    }

    /// What the game should be doing now.
    pub fn wanted(&self) -> Held {
        if self.exempt {
            return Held::default();
        }
        let away = !self.headset.unwrap_or(self.focused);
        let in_background = match self.in_background {
            InBackground::Pause if self.online => InBackground::Mute,
            chosen => chosen,
        };
        let still = (self.menu && !self.online) || self.suspended || (away && in_background == InBackground::Pause);
        Held { still, hushed: still || (away && in_background == InBackground::Mute) }
    }

    /// The game goes on, whatever was asked of it last: what is wanted is asked again.
    #[cfg(target_os = "android")]
    pub fn forget(&mut self) {
        self.asked = Held::default();
    }

    /// What to ask of the game now, if it differs from what was last asked.
    pub fn settle(&mut self) -> Option<Held> {
        let wanted = self.wanted();
        (wanted != self.asked).then(|| {
            self.asked = wanted;
            wanted
        })
    }
}

/// Whether the fast-forward input is held: the key or mouse button among those `held` now,
/// or the gamepad's input (`pad_held` says whether a gamepad input is held).
pub fn fast_forward_held(input: &sb4_settings::InputSettings, held: &[sb4_settings::InputBind], pad_held: impl FnOnce(sb4_settings::GamepadBind) -> bool) -> bool {
    input.fast_forward_key.0.is_some_and(|key| held.contains(&key)) || input.fast_forward_button.0.is_some_and(pad_held)
}

/// The other stick's click, where `button` is one: both pressed together open the settings
/// menu, so a stick's click as the fast-forward button counts only held on its own
/// (`sb4_input::StickAlone`).
pub fn other_stick(button: sb4_settings::GamepadBind) -> Option<sb4_settings::PadButton> {
    use sb4_settings::{GamepadBind, PadButton};
    match button {
        GamepadBind::Button(PadButton::LeftThumb) => Some(PadButton::RightThumb),
        GamepadBind::Button(PadButton::RightThumb) => Some(PadButton::LeftThumb),
        _ => None,
    }
}

/// Development aid, `SB4_FAST=<from>-<to>,...`: the game is fast-forwarded between those
/// times, in seconds after the window opened, as if the input were held.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FastScript(Vec<(f64, f64)>);

impl FastScript {
    /// What cannot be read of `text` is left out.
    pub fn new(text: &str) -> FastScript {
        let span = |part: &str| {
            let (from, to) = part.trim().split_once('-')?;
            let (from, to) = (from.trim().parse::<f64>().ok()?, to.trim().parse::<f64>().ok()?);
            (from.is_finite() && to.is_finite() && 0.0 <= from && from < to).then_some((from, to))
        };
        FastScript(text.split(',').filter_map(span).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the script holds the input `seconds` after the window opened.
    pub fn held(&self, seconds: f64) -> bool {
        self.0.iter().any(|&(from, to)| (from..to).contains(&seconds))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_forward_is_held_by_its_key_or_its_button() {
        use sb4_settings::{Bound, GamepadBind, InputBind, InputSettings, Key, PadButton};
        let mut input = InputSettings::default();
        let key = InputBind::Key(Key::Backquote);
        let other = InputBind::Key(Key::Space);
        assert_eq!(input.fast_forward_key, Bound(Some(key)));
        assert_eq!(input.fast_forward_button, Bound(Some(GamepadBind::Button(PadButton::LeftThumb))));
        assert!(fast_forward_held(&input, &[other, key], |_| false));
        input.fast_forward_button = Bound(None);
        assert!(!fast_forward_held(&input, &[other], |_| true), "no button is bound, whatever is held on the gamepad");
        let button = GamepadBind::Button(PadButton::Mode);
        input.fast_forward_button = Bound(Some(button));
        assert!(fast_forward_held(&input, &[], |b| b == button));
        assert!(!fast_forward_held(&input, &[], |_| false));
        input.fast_forward_key = Bound(None);
        assert!(!fast_forward_held(&input, &[key], |_| false), "unbound");
    }

    #[test]
    fn a_stick_click_is_held_on_its_own_or_not_at_all() {
        use sb4_input::{STICK_ALONE_AFTER as AFTER, StickAlone};
        use sb4_settings::{GamepadBind, PadButton};
        assert_eq!(other_stick(GamepadBind::Button(PadButton::LeftThumb)), Some(PadButton::RightThumb));
        assert_eq!(other_stick(GamepadBind::Button(PadButton::RightThumb)), Some(PadButton::LeftThumb));
        assert_eq!(other_stick(GamepadBind::Button(PadButton::Mode)), None);
        // Alone: counts once held long enough, and until let go.
        let mut alone = StickAlone::default();
        assert!(!alone.read(true, false, 0));
        assert!(!alone.read(true, false, AFTER - 1));
        assert!(alone.read(true, false, AFTER));
        assert!(!alone.read(false, false, AFTER + 1));
        // The other joins before it counts (opening the menu): not at all until let go.
        assert!(!alone.read(true, false, 10 * AFTER));
        assert!(!alone.read(true, true, 10 * AFTER + AFTER / 2));
        assert!(!alone.read(true, false, 20 * AFTER), "the other let go first: still not");
        assert!(!alone.read(false, false, 20 * AFTER + 1));
        // The other already held when it is pressed.
        assert!(!alone.read(true, true, 30 * AFTER));
        assert!(!alone.read(true, true, 40 * AFTER));
        // Held alone again afterwards.
        assert!(!alone.read(false, false, 41 * AFTER));
        assert!(!alone.read(true, false, 42 * AFTER));
        assert!(alone.read(true, false, 43 * AFTER));
    }

    #[test]
    fn the_fast_forward_script_reads_its_spans() {
        let script = FastScript::new("5-8, 20-21.5,x,9-3,-1-2");
        assert_eq!(script, FastScript(vec![(5.0, 8.0), (20.0, 21.5)]));
        assert!(!script.held(4.9) && script.held(5.0) && script.held(7.99) && !script.held(8.0));
        assert!(script.held(21.0) && !script.held(30.0));
        assert!(FastScript::new("").is_empty());
    }

    const RUNS: Held = Held { still: false, hushed: false };
    const STILL: Held = Held { still: true, hushed: true };
    const MUTED: Held = Held { still: false, hushed: true };

    #[test]
    fn an_app_off_the_screen_holds_still_whatever_the_background_setting() {
        for setting in InBackground::ALL {
            let mut hold = Hold::new(setting, false);
            hold.suspended = true;
            assert_eq!(hold.settle(), Some(STILL), "{setting:?}");
            hold.suspended = false;
            assert_eq!(hold.settle(), Some(RUNS), "{setting:?}");
        }
    }

    #[test]
    fn the_menu_holds_the_game_still_and_silent_whatever_the_background_setting() {
        for setting in InBackground::ALL {
            let mut hold = Hold::new(setting, false);
            assert_eq!(hold.settle(), None, "running to start with");
            hold.menu = true;
            assert_eq!(hold.settle(), Some(STILL));
            assert_eq!(hold.settle(), None, "asked once");
            hold.menu = false;
            assert_eq!(hold.settle(), Some(RUNS));
        }
    }

    #[test]
    fn in_the_background_it_does_what_the_player_chose() {
        for (setting, away) in [(InBackground::KeepRunning, RUNS), (InBackground::Pause, STILL), (InBackground::Mute, MUTED)] {
            let mut hold = Hold::new(setting, false);
            hold.focused = false;
            assert_eq!(hold.wanted(), away, "{setting:?}");
            hold.focused = true;
            assert_eq!(hold.wanted(), RUNS, "{setting:?}");
        }
    }

    #[test]
    fn the_menu_closing_in_the_background_leaves_what_the_background_asks() {
        let mut hold = Hold::new(InBackground::Mute, false);
        hold.menu = true;
        hold.focused = false;
        assert_eq!(hold.settle(), Some(STILL));
        hold.menu = false;
        assert_eq!(hold.settle(), Some(MUTED));
        hold.in_background = InBackground::Pause;
        assert_eq!(hold.settle(), Some(STILL), "a new choice counts at once");
        hold.focused = true;
        assert_eq!(hold.settle(), Some(RUNS));
    }

    #[test]
    fn online_pausing_in_the_background_only_mutes() {
        let mut hold = Hold::new(InBackground::Pause, false);
        hold.focused = false;
        hold.online = true;
        assert_eq!(hold.wanted(), MUTED);
        hold.menu = true;
        assert_eq!(hold.wanted(), MUTED, "the settings menu does not stop an online game");
        hold.focused = true;
        assert_eq!(hold.wanted(), RUNS);
        hold.focused = false;
        hold.menu = false;
        hold.online = false;
        assert_eq!(hold.wanted(), STILL);
    }

    #[test]
    fn in_a_headset_the_window_does_not_count_and_the_headsets_menu_does() {
        let mut hold = Hold::new(InBackground::Pause, false);
        hold.headset = Some(true);
        hold.focused = false;
        assert_eq!(hold.wanted(), RUNS, "the desktop's focus is elsewhere; the player is in the headset");
        hold.headset = Some(false);
        hold.focused = true;
        assert_eq!(hold.wanted(), STILL, "in the headset's own menu, or with it off");
        hold.in_background = InBackground::KeepRunning;
        assert_eq!(hold.wanted(), RUNS);
        hold.menu = true;
        assert_eq!(hold.wanted(), STILL);
    }

    #[test]
    fn an_exempt_run_never_holds() {
        let mut hold = Hold::new(InBackground::Pause, true);
        hold.menu = true;
        hold.focused = false;
        assert_eq!(hold.wanted(), RUNS);
        assert_eq!(hold.settle(), None);
    }
}
