//! The graphics driver the game draws with in an app (Android), where the player can choose one of
//! their own (Game Files, Graphics Driver). Qualcomm's own driver loses the graphics card in the
//! game's first frames on an AYN Thor's Adreno 740, and Mesa's Turnip, loaded through
//! libadrenotools, does not. So the player is told of it before Play on an Adreno 7xx, until they
//! choose Graphics Driver or Play Anyway, and when the game stops that way; and a driver of theirs
//! that crashes the game before its first picture is set aside for the device's own, which is said.

use crate::host::Host;
use crate::state::{Screen, State};
use crate::ui::Cx;
use sb4_look::settings::choose;
use std::time::{Duration, SystemTime};

/// How far a file's time may lag the clock it is compared with.
const LOG_CLOCK_SLACK: Duration = Duration::from_secs(2);

/// What the game writes once its first picture is on the screen (`[start]` in `crates/render`).
const FIRST_PICTURE: &str = "[start] first picture handed to the screen";
/// What the renderer writes as it loads the player's driver (`Gpu`'s `android_driver`).
const OWN_DRIVER_LOADED: &str = "(through libadrenotools)";
/// Vulkan's lost device, as the renderer's failure words it.
const DEVICE_LOST: &str = "device has been lost";
/// The end of the renderer's own advice for a lost device (`fail` in `crates/render/src/window`),
/// which another driver, not another start, answers on an Adreno.
const START_AGAIN: &str = "start the game again";

const NOTE_TITLE: &str = "Graphics driver";
const NOTE: &str = "Qualcomm's own driver for this graphics chip may stop the game at its first pictures. Game Files, Graphics Driver takes another: Mesa's Turnip, as a driver package.";

/// Whether `gpu`, as Vulkan names it, is one of Qualcomm's Adreno 7xx: "Adreno (TM) 740".
pub(crate) fn adreno_7xx(gpu: &str) -> bool {
    let Some(at) = gpu.find("Adreno") else { return false };
    let model: String = gpu[at..].chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    model.len() == 3 && model.starts_with('7')
}

/// What a game that failed says of the driver it drew with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Advice {
    Nothing,
    /// The player's driver, by name, was loaded and the game stopped before its first picture: the
    /// device's own is used from now on.
    SetAside(String),
    /// The device's own driver lost an Adreno: the player can choose another.
    ChooseAnother,
}

/// `log` is what the game wrote; `crashed`, whether it crashed (and was not closed by Android, for
/// memory say, which no driver answers for); `own`, the name of the player's driver where the game
/// was given it; `adreno`, whether the chip is Qualcomm's.
pub(crate) fn advice(log: &str, crashed: bool, own: Option<&str>, adreno: bool) -> Advice {
    let lost = log.contains(DEVICE_LOST);
    match own {
        Some(name) if (crashed || lost) && log.contains(OWN_DRIVER_LOADED) && !log.contains(FIRST_PICTURE) => Advice::SetAside(name.to_string()),
        None if adreno && lost => Advice::ChooseAnother,
        _ => Advice::Nothing,
    }
}

impl Advice {
    /// In a sentence, first in the message that the game stopped.
    pub(crate) fn line(&self) -> Option<String> {
        match self {
            Advice::Nothing => None,
            Advice::SetAside(name) => Some(format!(
                "The game stopped before its first picture with {name}: it draws with the device's own driver from its next start. Game Files, Graphics Driver chooses it again."
            )),
            Advice::ChooseAnother => Some(
                "Qualcomm's own driver lost the graphics chip. Game Files, Graphics Driver takes another: Mesa's Turnip, as a driver package.".into(),
            ),
        }
    }
}

impl State {
    /// The name of the player's driver, where the game is given it.
    pub(crate) fn own_driver(&self, host: &Host) -> Option<String> {
        crate::app_files::driver_in(&host.driver_folder()).ok().filter(|_| !self.settings.launcher.system_driver)
    }

    /// Before Play: whether the player is first told of Qualcomm's driver (on an Adreno 7xx, with no
    /// driver of their own, until they choose Graphics Driver or Play Anyway).
    pub(crate) fn driver_note_due(&self, host: &Host) -> bool {
        !self.settings.launcher.driver_note_shown && self.gpus.iter().any(|gpu| adreno_7xx(gpu)) && self.own_driver(host).is_none()
    }

    /// The game started at `since` failed (`crashed`, or ended otherwise): `lines` say so. What is to
    /// be said of the driver goes first, and a driver of the player's that crashed it before its
    /// first picture is set aside, at once.
    pub(crate) fn driver_after_failure(&mut self, host: &Host, crashed: bool, since: SystemTime, lines: &mut Vec<String>) {
        let log = host.game_log();
        // A game that died before it opened its log left the last run's, which says nothing of this one.
        let fresh = std::fs::metadata(&log).and_then(|m| m.modified()).is_ok_and(|written| written + LOG_CLOCK_SLACK >= since);
        // (Drivers and libraries write there too, not always in UTF-8.)
        let text = if fresh { String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).into_owned() } else { String::new() };
        let adreno = self.gpus.iter().any(|gpu| gpu.contains("Adreno"));
        let advice = advice(&text, crashed, self.own_driver(host).as_deref(), adreno);
        if let Advice::SetAside(_) = advice {
            self.settings.launcher.system_driver = true;
            // (Autosave would too, a moment later: the app may be closed before then.)
            if let Err(why) = self.save() {
                eprintln!("[launcher] the settings could not be saved: {why}");
            }
        }
        if advice == Advice::ChooseAnother {
            lines.retain(|line| !line.ends_with(START_AGAIN));
        }
        if let Some(line) = advice.line() {
            lines.insert(0, line);
        }
    }

    /// The note of [`State::driver_note_due`], while it is up. Graphics Driver opens the list of
    /// drivers; Play Anyway starts the game; Back (Cancel) neither, and asks again at the next Play.
    pub(crate) fn draw_driver_note(&mut self, ctx: &egui::Context, cx: &Cx, below: egui::Rect) {
        let Some(focus) = &mut self.app.driver_note else { return };
        let buttons = [("Graphics Driver", true), ("Play Anyway", true), ("Cancel", true)];
        let answer = choose(ctx, cx, below, "app_driver_note", NOTE_TITLE, &[NOTE.to_string()], &buttons, focus);
        let Some(answer) = answer else { return };
        self.app.driver_note = None;
        match answer {
            0 => {
                self.settings.launcher.driver_note_shown = true;
                self.go(Screen::Files, cx.time);
                self.open_driver_list(cx.time);
            }
            1 => {
                self.settings.launcher.driver_note_shown = true;
                self.want_play = true;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adreno_7xx_is_told_by_its_vulkan_name() {
        assert!(adreno_7xx("Adreno (TM) 740"));
        assert!(adreno_7xx("Adreno (TM) 750"));
        assert!(adreno_7xx("Turnip Adreno (TM) 740"));
        assert!(!adreno_7xx("Adreno (TM) 660"));
        assert!(!adreno_7xx("Adreno (TM) 8"));
        assert!(!adreno_7xx("Mali-G715"));
        assert!(!adreno_7xx("NVIDIA GeForce RTX 4070"));
    }

    const LOADED: &str = "[render] Vulkan driver: vulkan.turnip.so (through libadrenotools)\n";
    const SHOWN: &str = "[start] first picture handed to the screen: 792 ms\n";
    const LOST: &str = "error: the graphics card was reset, or its driver was replaced, while the game ran: start the game again\nerror: Vulkan: The logical device has been lost\n";

    #[test]
    fn the_players_driver_is_set_aside_only_when_it_stopped_the_game_before_its_first_picture() {
        assert_eq!(advice(LOADED, true, Some("Turnip"), true), Advice::SetAside("Turnip".into()));
        assert_eq!(advice(&format!("{LOADED}{LOST}"), false, Some("Turnip"), true), Advice::SetAside("Turnip".into()), "a lost device, whatever the exit");
        assert_eq!(advice(LOADED, false, Some("Turnip"), true), Advice::Nothing, "closed by Android (memory) or an exit of its own: not the driver's");
        assert_eq!(advice(&format!("{LOADED}{SHOWN}{LOST}"), true, Some("Turnip"), true), Advice::Nothing, "it ran: a crash later is not the driver's to answer for");
        assert_eq!(advice("[mods] a mod's file could not be read\n", true, Some("Turnip"), true), Advice::Nothing, "it stopped before the driver was loaded");
    }

    #[test]
    fn the_devices_own_driver_losing_an_adreno_names_graphics_driver() {
        let advice = advice(&format!("{SHOWN}{LOST}"), false, None, true);
        assert_eq!(advice, Advice::ChooseAnother);
        assert!(advice.line().unwrap().contains("Graphics Driver"));
        assert_eq!(super::advice(LOST, true, None, false), Advice::Nothing, "a driver package is for Qualcomm's chips only");
        assert_eq!(super::advice("error: out of memory\n", true, None, true), Advice::Nothing);
    }
}
