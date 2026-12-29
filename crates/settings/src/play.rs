//! How the game is played on a PC: what it does in the background and the language it is in.

use serde::{Deserialize, Serialize};

use crate::{Character, ToadColour, YoshiColour};

/// The exit code the game ends with when the player chose Restart Game and the launcher
/// started it (`--from-launcher <its process id>`): the launcher then starts it again.
pub const RESTART_EXIT_CODE: i32 = 64;
/// The option the launcher starts the game with, followed by the launcher's process id, so
/// that the game knows to leave a restart to it (while it is still there).
pub const FROM_LAUNCHER: &str = "--from-launcher";

/// The name of the event the launcher makes for the game it runs, and the game raises when it is
/// to be started again and everything it had to write is on disk: the launcher then starts it
/// again at once, without waiting for the system to be done with the old process (a tenth of a
/// second to half a second, longer the more the graphics card holds). `launcher` is the
/// launcher's process id.
pub fn restart_event_name(launcher: u32) -> String {
    format!("Local\\sb4-restart-{launcher}")
}

/// The environment variable that tells the game which program the player starts it with.
pub const STARTER: &str = "SB4_STARTER";

/// Linux: the environment variable that tells the game the number of the descriptor the launcher
/// gave it, the writing end of a pipe. The game writes a byte there when [`restart_event_name`]'s
/// event would be raised; the launcher also sees by it, as it closes, that the game has ended.
pub const LAUNCHER_PIPE: &str = "SB4_LAUNCHER_PIPE";

/// What the game does while its window is not the one in use (or, in a headset, while the
/// player is in the headset's own menu).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InBackground {
    /// It goes on, with its sound.
    KeepRunning,
    /// It holds still, silent, until the player comes back (online it goes on, silent).
    #[default]
    Pause,
    /// It goes on, silent.
    Mute,
}

impl InBackground {
    pub const ALL: [Self; 3] = [Self::KeepRunning, Self::Pause, Self::Mute];

    pub fn label(self) -> &'static str {
        match self {
            Self::KeepRunning => "Keep running",
            Self::Pause => "Pause",
            Self::Mute => "Mute",
        }
    }
}

/// The language the game is in: those a version of it lets its player choose (see [`crate::Region`]
/// for which has which), or the one of the system it runs on. The launcher and the menus are in it
/// too where they have its words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    /// The system's, where the disc has it, else the one the version starts in (see
    /// [`Language::system`] and [`crate::Region::language`]).
    #[default]
    Automatic,
    English,
    French,
    Spanish,
    German,
    Italian,
}

impl Language {
    pub const ALL: [Self; 6] = [Self::Automatic, Self::English, Self::French, Self::Spanish, Self::German, Self::Italian];

    /// Its name, in itself (Automatic's in English, as the look says it in the language shown).
    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::English => "English",
            Self::French => "Français",
            Self::Spanish => "Español",
            Self::German => "Deutsch",
            Self::Italian => "Italiano",
        }
    }

    /// The language it stands for: itself, or for Automatic the system's.
    pub fn resolved(self) -> Self {
        match self {
            Self::Automatic => Self::system(),
            other => other,
        }
    }

    /// The system's language among those of the settings: French for French, Spanish for Spanish
    /// and for the other languages of Spain (Catalan, Galician, Basque), German, Italian, else
    /// English. (Whether the disc has it is the version's to say: [`crate::Region::language`].)
    /// Read once, as the program starts using it: every text drawn asks.
    pub fn system() -> Self {
        static SYSTEM: std::sync::OnceLock<Language> = std::sync::OnceLock::new();
        *SYSTEM.get_or_init(|| Self::for_tag(&system_tag()))
    }

    /// The settings' language for a language tag such as `fr-CA`, `es_ES.UTF-8` or `ca`.
    pub fn for_tag(tag: &str) -> Self {
        let lang = tag.split(['-', '_', '.', '@']).next().unwrap_or("").to_ascii_lowercase();
        match lang.as_str() {
            "fr" => Self::French,
            "es" | "ca" | "gl" | "eu" => Self::Spanish,
            "de" => Self::German,
            "it" => Self::Italian,
            _ => Self::English,
        }
    }
}

/// The system's language tag as the program read it, where it reads it itself (see
/// [`set_system_tag`]).
static GIVEN_TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Tells the settings the system's language as a tag (`es-ES`), for [`Language::Automatic`]: on
/// Windows the launcher and the game read the user's display language at their start
/// (`sb4_look::read_system_language`), as that takes a system call this crate does not make (it
/// has no unsafe code). Once, before a language is resolved; a later call is not heard.
pub fn set_system_tag(tag: String) {
    let _ = GIVEN_TAG.set(tag);
}

/// The system's language as a tag (`es-ES`), empty where it says none: the one the program gave
/// ([`set_system_tag`]: on Windows the user's display language), else on macOS the first of the
/// user's preferred languages (an app started from the Finder has no locale variables), elsewhere
/// the locale's variables, as a program started from the desktop has them (`LANGUAGE`'s first
/// entry, as gettext reads it, then `LC_ALL`, `LC_MESSAGES` and `LANG`; `C` and `POSIX` say none).
fn system_tag() -> String {
    GIVEN_TAG.get().cloned().unwrap_or_else(own_system_tag)
}

/// (Windows: none without the program's word.)
#[cfg(windows)]
fn own_system_tag() -> String {
    String::new()
}

#[cfg(target_os = "macos")]
fn own_system_tag() -> String {
    objc2_foundation::NSLocale::preferredLanguages().firstObject().map(|tag| tag.to_string()).unwrap_or_default()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn own_system_tag() -> String {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|name| std::env::var(name).ok()).find(|v| !v.is_empty());
    let none = |v: &str| v == "C" || v.starts_with("C.") || v == "POSIX";
    // gettext reads LANGUAGE first, but not under a C locale, and no locale at all is C.
    if locale.as_deref().is_none_or(none) {
        return String::new();
    }
    let language = std::env::var("LANGUAGE").ok().and_then(|v| v.split(':').next().filter(|s| !s.is_empty()).map(str::to_owned));
    language.or(locale).unwrap_or_default()
}

/// How fast the game's text appears in its talk balloons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSpeed {
    /// Letter by letter, as the game has it.
    #[default]
    Normal,
    /// Twice as fast.
    Fast,
    /// Four times as fast.
    Faster,
    /// All of a page at once.
    Instant,
}

impl TextSpeed {
    pub const ALL: [Self; 4] = [Self::Normal, Self::Fast, Self::Faster, Self::Instant];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Fast => "Fast",
            Self::Faster => "Faster",
            Self::Instant => "Instant",
        }
    }

    /// How many frames' worth a text appears by in each frame; `None`: all of it.
    pub fn steps(self) -> Option<u32> {
        match self {
            Self::Normal => Some(1),
            Self::Fast => Some(2),
            Self::Faster => Some(4),
            Self::Instant => None,
        }
    }
}

/// The speeds fast-forward can run the game at, as multiples of its own.
pub const FAST_FORWARD_SPEEDS: [u32; 4] = [2, 3, 4, 8];

/// The `[play]` table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaySettings {
    /// What the game does while its window is in the background.
    pub in_background: InBackground,
    /// The language the game is in, from its next start.
    pub language: Language,
    /// How many times its own speed the game runs at while the fast-forward input is held
    /// (one of [`FAST_FORWARD_SPEEDS`]).
    pub fast_forward_speed: u32,
    /// How fast the game's text appears.
    pub text_speed: TextSpeed,
    pub gameplay: Gameplay,
    /// The title menu's button picked last (not Exit), where the menu opens again.
    pub last_menu_item: u8,
    /// Whether the player's Discord shows what they are playing (while the game runs).
    pub discord_status: bool,
}

/// How strongly the gamepad's pointer is drawn to what it can point at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AimAssist {
    Off,
    #[default]
    Light,
    Strong,
}

impl AimAssist {
    pub const ALL: [Self; 3] = [Self::Off, Self::Light, Self::Strong];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Light => "Light",
            Self::Strong => "Strong",
        }
    }
}

/// The comet that missions without one of their own are played under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CometMode {
    #[default]
    Off,
    Daredevil,
    Speedy,
    Both,
}

impl CometMode {
    pub const ALL: [Self; 4] = [Self::Off, Self::Daredevil, Self::Speedy, Self::Both];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Daredevil => "Daredevil",
            Self::Speedy => "Speedy",
            Self::Both => "Both",
        }
    }

    /// One health.
    pub fn daredevil(self) -> bool {
        matches!(self, Self::Daredevil | Self::Both)
    }

    /// Against the clock.
    pub fn speedy(self) -> bool {
        matches!(self, Self::Speedy | Self::Both)
    }
}

/// The times a Speedy comet can give, in seconds.
pub const SPEEDY_TIMES: [u32; 8] = [60, 90, 120, 180, 240, 300, 420, 600];

/// The `[play.gameplay]` table: where the game is made easier on the player, or harder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gameplay {
    /// The Cosmic Guide may offer to finish a level after many lost tries.
    pub cosmic_guide: bool,
    /// The beep that repeats while one health is left.
    pub low_health_beep: bool,
    /// A galaxy's opening can be skipped on the first visit too.
    pub skip_intros: bool,
    /// A cutscene that can be skipped once seen can be skipped the first time too.
    pub skip_cutscenes: bool,
    pub aim_assist: AimAssist,
    /// The D-Pad and the mouse turn the camera all the way around, and it stays there.
    pub free_camera: bool,
    /// A Green Star is kept and play goes on while another new one is in the stage.
    pub nonstop_green: bool,
    pub comet_mode: CometMode,
    /// What a Speedy comet gives, in seconds (one of [`SPEEDY_TIMES`]).
    pub speedy_time: u32,
    /// A chime near a Green Star the save does not have yet.
    pub green_radar: bool,
    /// Any Power Star but a Grand Star is kept and play goes on.
    pub odyssey: bool,
    /// The game's echo, filters and made tones.
    pub audio_effects: bool,
    /// Buttons 1 and 2, and a bar along the bottom, change power-ups.
    pub power_up_switcher: bool,
    /// The other players' name tags, and the arrows to those off the screen.
    pub player_names: bool,
    /// The game's opening logos and intro play when it starts, and not again when its title comes back.
    pub play_intro: bool,
    /// The Cosmic Co-op logo is on the title. From the next start.
    pub show_logo: bool,
    /// The title menu opens on the button picked last time.
    pub remember_menu_item: bool,
    /// Play Solo goes to the game's own file select, with its three files, in place of the saves'
    /// list. From the next start.
    pub classic_file_select: bool,
    /// Who the player plays as, from the next stage.
    pub character: Character,
    /// Toad's colour, his and his icons'.
    pub toad_colour: ToadColour,
    /// The colour of the Yoshis the player rides, whoever they play as.
    pub yoshi_colour: YoshiColour,
}

impl Gameplay {
    /// The game as it is on the console.
    pub const AS_THE_GAME: Gameplay = Gameplay {
        cosmic_guide: true,
        low_health_beep: true,
        skip_intros: false,
        skip_cutscenes: false,
        aim_assist: AimAssist::Off,
        free_camera: false,
        nonstop_green: false,
        comet_mode: CometMode::Off,
        speedy_time: 240,
        green_radar: false,
        odyssey: false,
        audio_effects: true,
        power_up_switcher: false,
        player_names: true,
        play_intro: true,
        show_logo: false,
        remember_menu_item: false,
        classic_file_select: true,
        character: Character::Mario,
        toad_colour: ToadColour::Red,
        yoshi_colour: YoshiColour::Green,
    };
}

impl Default for Gameplay {
    fn default() -> Self {
        Gameplay {
            low_health_beep: false,
            skip_intros: true,
            skip_cutscenes: true,
            aim_assist: AimAssist::Light,
            free_camera: true,
            nonstop_green: true,
            show_logo: true,
            remember_menu_item: true,
            classic_file_select: false,
            ..Gameplay::AS_THE_GAME
        }
    }
}

impl Default for PlaySettings {
    fn default() -> Self {
        PlaySettings {
            in_background: InBackground::default(),
            language: Language::default(),
            fast_forward_speed: 4,
            text_speed: TextSpeed::default(),
            gameplay: Gameplay::default(),
            last_menu_item: 0,
            discord_status: true,
        }
    }
}

impl PlaySettings {
    /// A file from before the automatic language: it says English because that was the only
    /// default, chosen or not, so it takes Automatic, which is English where the system's
    /// language is not on the disc. French and Spanish were chosen, and stay.
    pub(crate) fn from_version_4(&mut self) {
        if self.language == Language::English {
            self.language = Language::Automatic;
        }
    }

    pub fn sanitize(&mut self) {
        if !FAST_FORWARD_SPEEDS.contains(&self.fast_forward_speed) {
            self.fast_forward_speed = Self::default().fast_forward_speed;
        }
        if !SPEEDY_TIMES.contains(&self.gameplay.speedy_time) {
            self.gameplay.speedy_time = Gameplay::default().speedy_time;
        }
    }
}

/// One input that may be bound or not, written in the settings file as a binding is in the
/// bindings tables: its name, or an empty string for "not bound". A name that cannot be read
/// reads as not bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bound<T>(pub Option<T>);

impl<T: std::fmt::Display> Serialize for Bound<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Some(bind) => serializer.collect_str(bind),
            None => serializer.serialize_str(""),
        }
    }
}

impl<'de, T: std::str::FromStr> Deserialize<'de> for Bound<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Bound(text.trim().parse().ok()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    #[test]
    fn a_file_without_the_table_plays_the_usual_way() {
        let settings = Settings::from_toml("version = 2\n").unwrap();
        assert_eq!(settings.play, PlaySettings::default());
        assert_eq!(settings.play.in_background, InBackground::Pause);
        assert_eq!(settings.play.language, Language::Automatic, "the system's, where the disc has it");
    }

    #[test]
    fn the_table_reads_back_as_written() {
        let mut settings = Settings::default();
        settings.play.in_background = InBackground::Mute;
        settings.play.language = Language::Spanish;
        let text = settings.to_toml().unwrap();
        assert!(text.contains("[play]") && text.contains("in_background = \"mute\"") && text.contains("language = \"spanish\""), "{text}");
        assert_eq!(Settings::from_toml(&text).unwrap().play, settings.play);
    }

    #[test]
    fn fast_forward_has_a_speed_and_an_input_on_each_device() {
        let settings = Settings::from_toml("version = 2\n").unwrap();
        assert_eq!(settings.play.fast_forward_speed, 4);
        assert_eq!(settings.input.fast_forward_key, Bound(Some(crate::InputBind::Key(crate::Key::Backquote))));
        let left_stick = crate::GamepadBind::Button(crate::PadButton::LeftThumb);
        assert_eq!(settings.input.fast_forward_button, Bound(Some(left_stick)));
        // The default key and button are no action's, in either column.
        assert_eq!(settings.input.keyboard.user_of(crate::InputBind::Key(crate::Key::Backquote)), None);
        assert_eq!(settings.input.gamepad.user_of(left_stick), None);
        // Written as bindings are: a name, or nothing.
        let text = settings.to_toml().unwrap();
        assert!(text.contains("fast_forward_key = \"Backquote\"") && text.contains("fast_forward_button = \"Button:LeftThumb\""), "{text}");
        let changed = text.replace("fast_forward_key = \"Backquote\"", "fast_forward_key = \"Mouse:Extra1\"").replace("fast_forward_button = \"Button:LeftThumb\"", "fast_forward_button = \"Button:Mode\"");
        let read = Settings::from_toml(&changed).unwrap();
        assert_eq!(read.input.fast_forward_key, Bound(Some(crate::InputBind::Mouse(crate::MouseButton::Extra1))));
        assert_eq!(read.input.fast_forward_button, Bound(Some(crate::GamepadBind::Button(crate::PadButton::Mode))));
        assert_eq!(Settings::from_toml(&read.to_toml().unwrap()).unwrap(), read);
        // A file from when the gamepad had none keeps it unbound: a cleared button is written so.
        let before = Settings::from_toml("version = 2\n[input]\nfast_forward_button = \"\"\n").unwrap();
        assert_eq!(before.input.fast_forward_button, Bound(None));
        // A file from before fast-forward whose player had the default key do something:
        // the action keeps it, and fast-forward starts unbound.
        let taken = Settings::from_toml("version = 2\n[input.keyboard]\nc = \"Backquote\"\n").unwrap();
        assert_eq!(taken.input.keyboard.get(crate::Action::C), Some(crate::InputBind::Key(crate::Key::Backquote)));
        assert_eq!(taken.input.fast_forward_key, Bound(None));
        // Unbound, and what cannot be read.
        let none = Settings::from_toml("[input]\nfast_forward_key = \"\"\nfast_forward_button = \"Nonsense\"\n[play]\nfast_forward_speed = 5\n").unwrap();
        assert_eq!((none.input.fast_forward_key, none.input.fast_forward_button), (Bound(None), Bound(None)));
        assert_eq!(none.play.fast_forward_speed, 4, "a speed that is not offered reads as the usual one");
        for speed in FAST_FORWARD_SPEEDS {
            assert_eq!(Settings::from_toml(&format!("[play]\nfast_forward_speed = {speed}\n")).unwrap().play.fast_forward_speed, speed);
        }
    }

    #[test]
    fn gameplay_choices_read_back_and_missing_ones_are_the_usual() {
        let play = Settings::from_toml("[play.gameplay]\nlow_health_beep = true\n").unwrap().play;
        assert_eq!(play.gameplay, Gameplay { low_health_beep: true, ..Gameplay::default() });
        let mut settings = Settings::default();
        settings.play.gameplay = Gameplay::AS_THE_GAME;
        assert_eq!(Settings::from_toml(&settings.to_toml().unwrap()).unwrap().play, settings.play);
    }

    #[test]
    fn the_title_starts_as_it_always_did_and_remembers_what_was_picked() {
        let play = Settings::from_toml("version = 2\n").unwrap().play;
        assert!(play.gameplay.play_intro && play.gameplay.show_logo && play.gameplay.remember_menu_item);
        assert!(!play.gameplay.classic_file_select);
        assert_eq!(play.last_menu_item, 0);
        let read = Settings::from_toml("[play]\nlast_menu_item = 3\n[play.gameplay]\nplay_intro = false\nclassic_file_select = true\n").unwrap().play;
        assert_eq!((read.last_menu_item, read.gameplay.play_intro, read.gameplay.classic_file_select), (3, false, true));
        assert!(read.gameplay.show_logo);
        assert_eq!(Settings::from_toml(&Settings { play: read.clone(), ..Settings::default() }.to_toml().unwrap()).unwrap().play, read);
    }

    #[test]
    fn text_speeds_are_written_by_name_and_say_how_fast() {
        assert_eq!(Settings::from_toml("version = 2\n").unwrap().play.text_speed, TextSpeed::Normal);
        for (speed, name, steps) in [(TextSpeed::Normal, "normal", Some(1)), (TextSpeed::Fast, "fast", Some(2)), (TextSpeed::Faster, "faster", Some(4)), (TextSpeed::Instant, "instant", None)] {
            let read = Settings::from_toml(&format!("[play]\ntext_speed = \"{name}\"\n")).unwrap();
            assert_eq!(read.play.text_speed, speed);
            assert_eq!(speed.steps(), steps);
            assert!(read.to_toml().unwrap().contains(&format!("text_speed = \"{name}\"")));
        }
    }

    #[test]
    fn the_discord_status_is_on_unless_it_is_turned_off() {
        assert!(Settings::from_toml("version = 2\n").unwrap().play.discord_status);
        let off = Settings::from_toml("[play]\ndiscord_status = false\n").unwrap();
        assert!(!off.play.discord_status);
        assert!(off.to_toml().unwrap().contains("discord_status = false"));
    }

    #[test]
    fn automatic_stands_for_a_language_each_version_plays_in() {
        // Automatic is one of the settings' languages, and each version plays it as one of its own.
        assert!(Language::ALL[1..].contains(&Language::Automatic.resolved()));
        for region in crate::Region::ALL {
            let played = region.language(Language::Automatic);
            assert!(Language::ALL.iter().any(|l| region.language(*l) == played), "{region:?}");
        }
    }

    #[test]
    fn automatic_takes_the_systems_language_among_the_settings() {
        for (tag, language) in [
            ("fr-FR", Language::French),
            ("fr_CA.UTF-8", Language::French),
            ("es-ES", Language::Spanish),
            ("es_MX.UTF-8", Language::Spanish),
            ("ca_ES.UTF-8@valencia", Language::Spanish),
            ("gl", Language::Spanish),
            ("eu-ES", Language::Spanish),
            ("en-GB", Language::English),
            ("de_DE.UTF-8", Language::German),
            ("de-AT", Language::German),
            ("it-IT", Language::Italian),
            ("it_CH.UTF-8", Language::Italian),
            ("ja-JP", Language::English),
            ("", Language::English),
        ] {
            assert_eq!(Language::for_tag(tag), language, "{tag}");
        }
    }

    #[test]
    fn a_settings_file_without_a_language_is_automatic_and_a_chosen_one_stays() {
        assert_eq!(Settings::from_toml("version = 2\n").unwrap().play.language, Language::Automatic);
        // Before version 5, English was the default written into every file: it takes Automatic.
        let old = |language: &str| Settings::from_toml(&format!("version = 4\n[play]\nlanguage = \"{language}\"\n")).unwrap().play.language;
        assert_eq!(old("english"), Language::Automatic);
        assert_eq!(old("french"), Language::French);
        assert_eq!(old("spanish"), Language::Spanish);
        assert_eq!(old("german"), Language::German);
        assert_eq!(old("italian"), Language::Italian);
        // From version 5 a chosen English stays.
        let read = Settings::from_toml("version = 5\n[play]\nlanguage = \"english\"\n").unwrap();
        assert_eq!(read.play.language, Language::English);
    }
}
