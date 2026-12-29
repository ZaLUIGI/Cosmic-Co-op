//! Settings shared by the launcher and the game runtime. Owned by the launcher work; see PLAN.md.
//!
//! The file is TOML at `%APPDATA%\CosmicCoopR\settings.toml` on Windows and at
//! `~/Library/Application Support/CosmicCoopR/settings.toml` on macOS ([`Settings::default_path`]).
//! Every table and field has a default, so a missing file, a missing table or a missing field
//! all load cleanly, and an old file keeps working when fields are added.
//!
//! ```no_run
//! let mut settings = sb4_settings::Settings::load_or_default();
//! settings.graphics.msaa = 4;
//! settings.save().unwrap();
//! ```
#![forbid(unsafe_code)]

mod bindings;
pub mod built;
mod characters;
mod play;
pub mod product;
mod region;

pub use bindings::{
    Action, AxisDirection, Bindings, GamepadBind, Hand, InputBind, Key, MouseButton, PadAxis, PadButton,
    PadKind, ParseBindError, Slot, VrInput, VrPad, Way, swap_face_buttons,
};

pub use characters::{Character, Moves, Portrait, ToadColour, YoshiColour};
pub use region::{DiscLanguage, Region, unknown_version};
pub use play::{
    AimAssist, Bound, CometMode, FAST_FORWARD_SPEEDS, FROM_LAUNCHER, Gameplay, InBackground, LAUNCHER_PIPE, Language,
    PlaySettings, RESTART_EXIT_CODE, SPEEDY_TIMES, STARTER, TextSpeed, restart_event_name, set_system_tag,
};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// Game ID the tools and the launcher accept.
pub const GAME_ID: &str = "SB4E01";

/// The most a settings file is read to be: they are a few kilobytes, so more is not one.
const MOST_SETTINGS_BYTES: u64 = 8 << 20;

/// Folder name under the per-user configuration directory.
pub const APP_DIR_NAME: &str = product::DIR_NAME;

/// The app bundle ([`product::MAC_APP`]) that the program `exe` runs from, when it is one of the
/// programs in the bundle's `Contents/MacOS` folder.
pub fn app_bundle(exe: &Path) -> Option<&Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let named = |path: &Path, name: &str| path.file_name().is_some_and(|n| n == name);
    (named(macos, "MacOS") && named(contents, "Contents") && app.extension().is_some_and(|e| e == "app")).then_some(app)
}

/// File name of the settings file inside [`APP_DIR_NAME`].
pub const SETTINGS_FILE_NAME: &str = "settings.toml";

/// Current value of [`Settings::version`]. Version 2 brought alternate bindings, new default
/// layouts, the automatic pointer and the button prompt setting; version 3 HDR's automatic max
/// brightness, version 4 its automatic midpoint, version 5 the automatic game language, version
/// 6 a gamepad's View (Select) freed from − for the port's menu (see [`Settings::from_toml`]).
pub const SCHEMA_VERSION: u32 = 6;

/// Native output of the game: 16:9 anamorphic.
pub const NATIVE_ASPECT: f32 = 16.0 / 9.0;

/// The narrowest picture: the game's own for a console set to 4:3. A screen or a window
/// narrower than that shows it with bars above and below.
pub const NARROWEST_ASPECT: f32 = 4.0 / 3.0;

// ---------------------------------------------------------------------------------------------
// Root
// ---------------------------------------------------------------------------------------------

/// Everything the launcher writes and the runtime reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Schema version, [`SCHEMA_VERSION`] when written by this crate.
    pub version: u32,
    pub game: GameSettings,
    pub display: DisplaySettings,
    pub graphics: GraphicsSettings,
    pub audio: AudioSettings,
    pub input: InputSettings,
    pub vr: VrSettings,
    /// How the game is played: what it does in the background, its language.
    pub play: PlaySettings,
    /// Launcher-only preferences. The runtime ignores this table.
    pub launcher: LauncherSettings,
    /// How the launcher keeps the game and itself up to date. The runtime ignores this table.
    pub updates: UpdateSettings,
    /// Playing online.
    pub coop: CoopSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            game: GameSettings::default(),
            display: DisplaySettings::default(),
            graphics: GraphicsSettings::default(),
            audio: AudioSettings::default(),
            input: InputSettings::default(),
            vr: VrSettings::default(),
            play: PlaySettings::default(),
            launcher: LauncherSettings::default(),
            updates: UpdateSettings::default(),
            coop: CoopSettings::default(),
        }
    }
}

/// Why settings could not be read or written.
#[derive(Debug)]
pub enum SettingsError {
    Io(std::io::Error),
    Parse(toml::de::Error),
    Serialize(toml::ser::Error),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "settings file I/O failed: {e}"),
            Self::Parse(e) => write!(f, "settings file is not valid: {e}"),
            Self::Serialize(e) => write!(f, "settings could not be written as TOML: {e}"),
        }
    }
}

impl std::error::Error for SettingsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Parse(e) => Some(e),
            Self::Serialize(e) => Some(e),
        }
    }
}

impl From<std::io::Error> for SettingsError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// The folder dumped textures go to (see [`Settings::texture_dump_dir`]).
pub const TEXTURE_DUMP_DIR_NAME: &str = "texture-dump";

/// The variable RecompLauncher gives the programs it starts: the game's own data folder, where
/// everything they write goes, so that the launcher can move, back up and remove it with the game.
pub const LAUNCHER_DATA: &str = "RECOMPLAUNCHER_DATA";

/// The data folder [`LAUNCHER_DATA`] gives, when it gives one.
fn launcher_data_dir(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Settings {
    /// The folder of the settings, and of what goes beside them (the crash reports, the saves'
    /// backups, the texture dump): the game's data folder RecompLauncher gives
    /// (`RECOMPLAUNCHER_DATA`) when it started the program, else `%APPDATA%\CosmicCoopR` on
    /// Windows, `~/Library/Application Support/CosmicCoopR` on macOS, and elsewhere
    /// `$XDG_CONFIG_HOME/CosmicCoopR` or `~/.config/CosmicCoopR`.
    pub fn default_dir() -> PathBuf {
        if let Some(data) = launcher_data_dir(std::env::var_os(LAUNCHER_DATA)) {
            return data;
        }
        #[cfg(target_os = "macos")]
        let base = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
            .unwrap_or_else(|| PathBuf::from("."));
        // (Windows' own variable, which Wine's and others' environments may carry on Linux.)
        #[cfg(not(target_os = "macos"))]
        let base = std::env::var_os("APPDATA")
            .filter(|v| cfg!(windows) && !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_CONFIG_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".config"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        base.join(APP_DIR_NAME)
    }

    /// The settings file: `settings.toml` in [`Settings::default_dir`].
    pub fn default_path() -> PathBuf {
        Self::default_dir().join(SETTINGS_FILE_NAME)
    }

    /// The folder of the mods, beside the settings file `settings_file`.
    pub fn mods_dir(settings_file: &Path) -> PathBuf {
        settings_file.with_file_name("mods")
    }

    /// Resolve relative overrides against the settings file, even when the launcher and
    /// game run from different working directories. An empty override restores the default.
    pub fn selected_mods_dir(&self, settings_file: &Path) -> PathBuf {
        match self.game.mods_dir.as_deref().filter(|p| !p.as_os_str().is_empty()) {
            Some(path) => settings_file.with_file_name(path),
            None => Self::mods_dir(settings_file),
        }
    }

    /// The console's storage (the game's saves) of a program that runs from an app bundle:
    /// `nand` in [`Settings::default_dir`], since the bundle is signed and may be read-only.
    pub fn bundle_nand_dir() -> PathBuf {
        Self::default_dir().join("nand")
    }

    /// Where the game writes its textures when `graphics.dump_textures` is on: `texture-dump`
    /// beside the settings file `settings_file`, wherever that really is (a path given from the
    /// working folder is made whole first). The files are the player's game data and never go
    /// into a git repository: a settings file kept inside one (a checkout the game is run
    /// from) sends them to the usual settings folder instead, and where there is none of
    /// those either (no `APPDATA` or `HOME`) to the system's temporary folder. Never the
    /// working folder as such.
    pub fn texture_dump_dir(settings_file: &Path) -> PathBuf {
        let beside = std::path::absolute(settings_file).ok().and_then(|file| Some(file.parent()?.to_path_buf()));
        // Without `APPDATA` or `HOME` the usual folder is the working folder: not a place.
        let usual = Some(Self::default_dir()).filter(|dir| dir.is_absolute());
        Self::texture_dump_dir_among(beside, usual, std::env::temp_dir().join(APP_DIR_NAME))
    }

    /// The folder a version of the game dumps its textures into: [`Settings::texture_dump_dir`]
    /// with the version's game ID in it, as Dolphin names a game's dump folder.
    pub fn texture_dump_dir_for(settings_file: &Path, game_id: &str) -> PathBuf {
        Self::texture_dump_dir(settings_file).join(game_id)
    }

    /// The first of the folders given that is a whole path outside any git repository, with
    /// `texture-dump` in it; `last` whatever it is.
    fn texture_dump_dir_among(beside: Option<PathBuf>, usual: Option<PathBuf>, last: PathBuf) -> PathBuf {
        let in_repository = |dir: &PathBuf| dir.ancestors().any(|above| above.join(".git").exists());
        [beside, usual].into_iter().flatten().find(|dir| dir.is_absolute() && !in_repository(dir)).unwrap_or(last).join(TEXTURE_DUMP_DIR_NAME)
    }

    /// Reads the default path. A missing or unreadable file gives the defaults.
    pub fn load_or_default() -> Self {
        Self::load_or_default_from(&Self::default_path())
    }

    /// Reads `path`. A missing or unreadable file gives the defaults.
    pub fn load_or_default_from(path: &Path) -> Self {
        Self::load_from(path).unwrap_or_default()
    }

    /// Reads `path`, reporting why it could not be used.
    pub fn load_from(path: &Path) -> Result<Self, SettingsError> {
        use std::io::Read;
        // A settings file is a few kilobytes: one far larger is not one, and is not read whole.
        let mut text = String::new();
        std::fs::File::open(path)?.take(MOST_SETTINGS_BYTES + 1).read_to_string(&mut text)?;
        if text.len() as u64 > MOST_SETTINGS_BYTES {
            return Err(SettingsError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, "the file is too large to be a settings file")));
        }
        Self::from_toml(&text)
    }

    /// Parses TOML text, brings a file of an older version up to this one, and clamps every
    /// value into its valid range. A value this version cannot use (a word only a newer version
    /// knows, a number written as text) reads as its default, and costs none of the others.
    pub fn from_toml(text: &str) -> Result<Self, SettingsError> {
        let mut settings: Settings = match toml::from_str(text) {
            Ok(settings) => settings,
            Err(_) => {
                let table: toml::Table = toml::from_str(text).map_err(SettingsError::Parse)?;
                let usable = usable_part(&table, &|part| part);
                toml::Value::Table(usable).try_into().map_err(SettingsError::Parse)?
            }
        };
        if settings.version < 2 {
            settings.input.from_version_1();
        }
        if settings.version < 3 {
            settings.display.from_version_2();
        }
        if settings.version < 4 {
            settings.display.from_version_3();
        }
        if settings.version < 5 {
            settings.play.from_version_4();
        }
        if settings.version < 6 {
            settings.input.from_version_5();
        }
        settings.sanitize();
        Ok(settings)
    }

    /// The TOML text [`Settings::save`] writes.
    pub fn to_toml(&self) -> Result<String, SettingsError> {
        toml::to_string_pretty(self).map_err(SettingsError::Serialize)
    }

    /// Writes the default path, creating the folder if needed.
    pub fn save(&self) -> Result<PathBuf, SettingsError> {
        let path = Self::default_path();
        self.save_to(&path)?;
        Ok(path)
    }

    /// Keeps a copy of a settings file that cannot be read at all, beside it, before something
    /// writes a new one over it. Returns the copy's path, `None` when there is no such file.
    pub fn keep_unreadable(path: &Path) -> Option<PathBuf> {
        if !path.is_file() || Self::load_from(path).is_ok() {
            return None;
        }
        let copy = path.with_extension("unreadable.toml");
        std::fs::copy(path, &copy).ok().map(|_| copy)
    }

    /// Why a settings file that is there cannot be opened at all, tried for a second: another program
    /// (a backup, a virus scanner) can hold it for a moment, and a drive can fail. A program that
    /// starts asks this first: with the defaults in place of what it holds, the next change would be
    /// written over it. `None` when it can be opened, whatever is in it, or there is none.
    pub fn held(path: &Path) -> Option<std::io::Error> {
        for tries in 0.. {
            match std::fs::File::open(path) {
                Err(e) if path.is_file() => {
                    if tries >= 10 {
                        return Some(e);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                _ => break,
            }
        }
        None
    }

    /// Writes `path` through a temporary file, so a crash never leaves half a file behind. A link
    /// (to a file kept with others of its kind, or in a synced folder) stays one: the file it
    /// leads to is written. (Where that cannot be, in a system's read-only store say, the link's
    /// place gets a file of its own.)
    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        let text = self.to_toml()?;
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
            && let Ok(file) = std::fs::canonicalize(path)
            && Self::write_whole(&file, &text).is_ok()
        {
            return Ok(());
        }
        Self::write_whole(path, &text)
    }

    fn write_whole(path: &Path, text: &str) -> Result<(), SettingsError> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)?;
            }
        }
        // Its own for each program: the launcher and the game may be writing at the same moment.
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".{}.tmp", std::process::id()));
        let tmp = PathBuf::from(tmp);
        // On the disk before it takes the old file's place: a power cut right after the rename
        // would otherwise leave an empty file under the settings' name.
        let written = std::fs::File::create(&tmp).and_then(|mut file| {
            std::io::Write::write_all(&mut file, text.as_bytes())?;
            file.sync_all()
        });
        match written.and_then(|()| std::fs::rename(&tmp, path)) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e.into())
            }
        }
    }

    /// Makes in `self` the changes that turn `before` into `after`, value by value, and leaves
    /// everything else in `self` as it is. For a program that edits settings while another may
    /// have written the file since: the game's own settings menu changes the file it reads
    /// afresh, so what the launcher saved in the meantime is kept.
    pub fn apply_changes(&mut self, before: &Settings, after: &Settings) -> Result<(), SettingsError> {
        let value = |s: &Settings| toml::Value::try_from(s).map_err(SettingsError::Serialize);
        let mut mine = value(self)?;
        merge_changes(&mut mine, &value(before)?, &value(after)?);
        let mut merged: Settings = mine.try_into().map_err(SettingsError::Parse)?;
        merged.sanitize();
        *self = merged;
        Ok(())
    }

    /// Clamps every value into its valid range. Called after loading.
    pub fn sanitize(&mut self) {
        self.version = SCHEMA_VERSION;
        self.display.sanitize();
        self.graphics.sanitize();
        self.audio.sanitize();
        self.input.sanitize();
        self.vr.sanitize();
        self.play.sanitize();
    }
}

/// The values of `table` that settings can be read from, each tried by itself (every one has a
/// default, so none needs another); `whole` puts a part of the table back in its place in the file.
fn usable_part(table: &toml::Table, whole: &dyn Fn(toml::Table) -> toml::Table) -> toml::Table {
    let mut usable = toml::Table::new();
    for (key, value) in table {
        let with = |value: toml::Value| whole(toml::Table::from_iter([(key.clone(), value)]));
        if toml::Value::Table(with(value.clone())).try_into::<Settings>().is_ok() {
            usable.insert(key.clone(), value.clone());
        } else if let toml::Value::Table(inner) = value {
            usable.insert(key.clone(), toml::Value::Table(usable_part(inner, &|part| with(toml::Value::Table(part)))));
        }
    }
    usable
}

/// Puts into `target` every value of `after` that differs from `before`'s, table by table; a
/// key `after` no longer has is taken out.
fn merge_changes(target: &mut toml::Value, before: &toml::Value, after: &toml::Value) {
    use toml::Value::Table;
    match (target, before, after) {
        (Table(target), Table(before), Table(after)) => {
            for (key, new) in after {
                match (before.get(key), target.get_mut(key)) {
                    (Some(old), _) if old == new => {}
                    (Some(old), Some(slot)) => merge_changes(slot, old, new),
                    _ => {
                        target.insert(key.clone(), new.clone());
                    }
                }
            }
            for key in before.keys().filter(|key| !after.contains_key(key.as_str())) {
                target.remove(key);
            }
        }
        (slot, _, new) => *slot = new.clone(),
    }
}

fn clamp_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

fn is_none<T>(v: &Option<T>) -> bool {
    v.is_none()
}

// ---------------------------------------------------------------------------------------------
// Game
// ---------------------------------------------------------------------------------------------

/// Where the game's files come from. Set either `extracted_dir`, or `disc_image` with
/// `common_key`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    /// The user's disc image (`.wbfs` or `.iso`).
    #[serde(skip_serializing_if = "is_none")]
    pub disc_image: Option<PathBuf>,
    /// File holding the 16-byte Wii common key, needed to read `disc_image`.
    #[serde(skip_serializing_if = "is_none")]
    pub common_key: Option<PathBuf>,
    /// File holding the key and starting value (32 bytes, or 64 hex digits) that lock a Wii's
    /// exported save (`data.bin`), needed to import one. The player's own: none is shipped.
    #[serde(skip_serializing_if = "is_none")]
    pub save_key: Option<PathBuf>,
    /// Folder holding an already extracted disc (`sys/main.dol` and `files/`).
    #[serde(skip_serializing_if = "is_none")]
    pub extracted_dir: Option<PathBuf>,
    /// The game program the launcher starts, where it is not where the launcher looks for it
    /// (beside itself, or in its checkout's `game/target`): a launcher run in a sandbox that sees
    /// its own folder elsewhere, for one (issue 31). The game's saves are kept beside it.
    #[serde(skip_serializing_if = "is_none")]
    pub game_program: Option<PathBuf>,
    /// A dedicated mod folder selected in Game Files. Nothing is copied or moved.
    #[serde(skip_serializing_if = "is_none")]
    pub mods_dir: Option<PathBuf>,
    /// The mods turned on: folders in [`Settings::selected_mods_dir`], each laid out as an SD card for
    /// Riivolution (`riivolution/*.xml` and its files), the first winning where two replace
    /// the same file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<String>,
}

/// Which of the [`GameSettings`] paths the runtime should use.
#[derive(Clone, Debug, PartialEq)]
pub enum GameSource {
    /// Read files from this extracted folder.
    Extracted(PathBuf),
    /// Read the disc image with this key file.
    Disc { image: PathBuf, common_key: PathBuf },
}

impl GameSettings {
    /// The extracted folder wins when both are set; `None` when neither is complete.
    pub fn source(&self) -> Option<GameSource> {
        if let Some(dir) = &self.extracted_dir {
            return Some(GameSource::Extracted(dir.clone()));
        }
        match (&self.disc_image, &self.common_key) {
            (Some(image), Some(key)) => Some(GameSource::Disc {
                image: image.clone(),
                common_key: key.clone(),
            }),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Display
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    Windowed,
    #[default]
    Borderless,
    Fullscreen,
}

impl WindowMode {
    pub const ALL: [Self; 3] = [Self::Windowed, Self::Borderless, Self::Fullscreen];

    pub fn label(self) -> &'static str {
        match self {
            Self::Windowed => "Windowed",
            Self::Borderless => "Borderless",
            Self::Fullscreen => "Fullscreen",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AspectRatio {
    /// Follow the window or screen shape.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// The console's other shape: the game lays its screens out 608 units wide for it.
    #[serde(rename = "4:3")]
    Standard4x3,
    #[serde(rename = "16:10")]
    Wide16x10,
    #[serde(rename = "16:9")]
    Wide16x9,
    #[serde(rename = "21:9")]
    Ultrawide21x9,
    #[serde(rename = "32:9")]
    SuperUltrawide32x9,
    /// `custom_aspect_width : custom_aspect_height`.
    #[serde(rename = "custom")]
    Custom,
}

impl AspectRatio {
    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::Standard4x3,
        Self::Wide16x10,
        Self::Wide16x9,
        Self::Ultrawide21x9,
        Self::SuperUltrawide32x9,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Standard4x3 => "4:3",
            Self::Wide16x10 => "16:10",
            Self::Wide16x9 => "16:9",
            Self::Ultrawide21x9 => "21:9",
            Self::SuperUltrawide32x9 => "32:9",
            // ("Custom" is the graphics preset's alone.)
            Self::Custom => "Other",
        }
    }
}

/// Where the 2D HUD goes when the picture is wider than 16:9.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HudPlacement {
    /// Keep the HUD inside a centered 16:9 area.
    #[default]
    #[serde(rename = "centered_16_9")]
    Centered16x9,
    /// Anchor HUD elements to the screen edges.
    #[serde(rename = "edges")]
    Edges,
}

impl HudPlacement {
    pub const ALL: [Self; 2] = [Self::Centered16x9, Self::Edges];

    pub fn label(self) -> &'static str {
        match self {
            Self::Centered16x9 => "Centered 16:9",
            Self::Edges => "Screen edges",
        }
    }
}

/// How finely the picture's colours are kept on their way to the screen while HDR is off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub enum ColorDepth {
    /// 8 bits a channel, as the console's picture has: the picture is the console's bit for bit.
    #[default]
    #[serde(rename = "8")]
    Eight,
    /// The picture is drawn with 16 bits a channel and shown with 10, where the screen takes
    /// them (8, dithered, where it does not): no steps in smooth skies and glows.
    #[serde(rename = "10")]
    Ten,
}

impl ColorDepth {
    pub const ALL: [Self; 2] = [Self::Eight, Self::Ten];

    pub fn label(self) -> &'static str {
        match self {
            Self::Eight => "8-bit",
            Self::Ten => "10-bit",
        }
    }
}

/// The file has `"8"` or `"10"`; the plain numbers are taken too, and anything else is 8.
impl<'de> Deserialize<'de> for ColorDepth {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Either;
        impl serde::de::Visitor<'_> for Either {
            type Value = ColorDepth;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("8 or 10")
            }

            fn visit_i64<E: serde::de::Error>(self, bits: i64) -> Result<ColorDepth, E> {
                Ok(if bits == 10 { ColorDepth::Ten } else { ColorDepth::Eight })
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<ColorDepth, E> {
                Ok(if word.trim() == "10" { ColorDepth::Ten } else { ColorDepth::Eight })
            }
        }
        deserializer.deserialize_any(Either)
    }
}

/// The HDR settings' ranges: paper white and max brightness in nits (0 for each is automatic),
/// the midpoint in hundredths, highlights, saturation and the glow strength in percent, the
/// black level (no longer used) in its own steps.
pub const HDR_PAPER_WHITE: (u32, u32) = (80, 500);
pub const HDR_PEAK: (u32, u32) = (200, 4000);
pub const HDR_MIDPOINT: (u32, u32) = (10, 300);
pub const HDR_HIGHLIGHTS: (u32, u32) = (0, 100);
pub const HDR_SATURATION: (u32, u32) = (0, 100);
pub const HDR_BLACK_LEVEL: (i32, i32) = (-50, 50);
pub const HDR_GLOW: (u32, u32) = (100, 400);

/// HDR's reference white (ITU-R BT.2408), in nits: paper white where Windows does not say, and
/// the world's white at midpoint 1.00.
pub const HDR_REFERENCE_WHITE: f32 = 203.0;

/// Max brightness where the screen does not say its own: a common HDR screen's.
pub const HDR_PEAK_UNKNOWN: f32 = 1000.0;

/// What HDR's picture is sent to the screen as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HdrSignal {
    /// Windows' own HDR format: linear light in 16-bit floats, 1 for each 80 nits, in sRGB's
    /// primaries. The same picture; for a screen or driver that shows HDR10 wrongly.
    #[serde(rename = "scrgb")]
    ScRgb,
    /// HDR10: PQ in BT.2020's primaries, 10 bits a channel, what HDR screens take. Last, as serde
    /// wants it so: also what any word the file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Hdr10,
}

impl HdrSignal {
    pub const ALL: [Self; 2] = [Self::Hdr10, Self::ScRgb];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hdr10 => "HDR10",
            Self::ScRgb => "scRGB",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplaySettings {
    pub window_mode: WindowMode,
    /// Window or fullscreen resolution in pixels.
    pub width: u32,
    pub height: u32,
    /// Fullscreen refresh rate in Hz; 0 lets the monitor decide.
    pub refresh_rate: u32,
    /// Index into the system's monitor list; 0 is the primary monitor.
    pub monitor: u32,
    /// The monitor's system device name (`\\.\DISPLAY2` on Windows). Only for files without a
    /// `monitor_id`: Windows gives the names out anew as monitors come and go.
    pub monitor_name: String,
    /// What the system knows the monitor itself by (on Windows its device path, which goes with
    /// the monitor and the socket it is in): the one that counts (see
    /// [`DisplaySettings::choose_monitor`]). Empty in files from before it was kept.
    pub monitor_id: String,
    pub aspect_ratio: AspectRatio,
    /// Used when `aspect_ratio` is `custom`.
    pub custom_aspect_width: f32,
    pub custom_aspect_height: f32,
    pub hud: HudPlacement,
    /// Show the picture in HDR, where the screen and Windows have it on.
    pub hdr: bool,
    /// What HDR's picture is sent as.
    pub hdr_signal: HdrSignal,
    /// How bright the interface's white is in HDR (the game's HUD, menus, text and fades, and
    /// this menu), in nits; 0 is as bright as Windows shows its own windows on that screen.
    pub hdr_paper_white: u32,
    /// The brightest the picture is ever shown in HDR, in nits: the world's highlights are
    /// eased into it. 0 is what the screen says it can show.
    pub hdr_peak: u32,
    /// How bright the world (the 3D scene) is in HDR, in hundredths: at 100 its white is HDR's
    /// reference white ([`HDR_REFERENCE_WHITE`]) and its middle grey 37 nits. 0 is automatic:
    /// its white as bright as the interface's, paper white, as the picture is without HDR.
    pub hdr_midpoint: u32,
    /// How much the world's brightest colours (from half of white up) are raised in HDR, in
    /// percent; 0 shows the console's picture as it is, 100 white surfaces at twice the world's
    /// white.
    pub hdr_highlights: u32,
    /// More colour in the world in HDR, in percent: 0 is the console's colours, 100 half as
    /// much colour again.
    pub hdr_saturation: u32,
    /// How much is seen in the world's shadows in HDR, in hundredths: -50 darker, 50 more; 0 is
    /// the console's (black always stays black). For screens that hide what is near black.
    pub hdr_black_level: i32,
    /// How bright the light the game adds in its 3D scenes is in HDR (glows, sparkles, flames),
    /// in percent of what the game itself draws: 100 to 400.
    pub hdr_glow: u32,
    /// Without HDR: 8 or 10 bits a colour channel.
    pub color_depth: ColorDepth,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            window_mode: WindowMode::Borderless,
            width: 1920,
            height: 1080,
            refresh_rate: 0,
            monitor: 0,
            monitor_name: String::new(),
            monitor_id: String::new(),
            aspect_ratio: AspectRatio::Auto,
            custom_aspect_width: 21.0,
            custom_aspect_height: 9.0,
            hud: HudPlacement::Centered16x9,
            hdr: false,
            hdr_signal: HdrSignal::Hdr10,
            hdr_paper_white: 0,
            hdr_peak: 0,
            hdr_midpoint: 0,
            hdr_highlights: 40,
            hdr_saturation: 0,
            hdr_black_level: 0,
            hdr_glow: 100,
            color_depth: ColorDepth::Eight,
        }
    }
}

impl DisplaySettings {
    /// Which of the connected monitors these settings mean, as a place in `monitors`: each one's
    /// id and device name, the primary one first. The very monitor that was chosen, or the
    /// primary one while that is not connected. A file that does not say which it was has its
    /// place in the list and a name that may be another monitor's by now: the first place was
    /// the primary one, and still is; for another place the name is the better guess.
    pub fn choose_monitor(&self, monitors: &[(&str, &str)]) -> usize {
        if !self.monitor_id.is_empty() {
            return monitors.iter().position(|(id, _)| *id == self.monitor_id).unwrap_or(0);
        }
        if self.monitor == 0 {
            return 0;
        }
        let named = monitors.iter().position(|(_, name)| !self.monitor_name.is_empty() && *name == self.monitor_name);
        named.unwrap_or(self.monitor as usize).min(monitors.len().saturating_sub(1))
    }

    /// Width divided by height of the picture, for an output surface of the given size: never
    /// narrower than 4:3 ([`NARROWEST_ASPECT`]).
    pub fn aspect(&self, surface_width: u32, surface_height: u32) -> f32 {
        let value = match self.aspect_ratio {
            AspectRatio::Auto => surface_width as f32 / surface_height.max(1) as f32,
            AspectRatio::Standard4x3 => 4.0 / 3.0,
            AspectRatio::Wide16x10 => 16.0 / 10.0,
            AspectRatio::Wide16x9 => 16.0 / 9.0,
            // The marketing names are rounded: the panels are 64:27 and 32:9.
            AspectRatio::Ultrawide21x9 => 64.0 / 27.0,
            AspectRatio::SuperUltrawide32x9 => 32.0 / 9.0,
            AspectRatio::Custom => self.custom_aspect_width / self.custom_aspect_height,
        };
        if value.is_finite() && value > 0.0 {
            value.max(NARROWEST_ASPECT)
        } else {
            NATIVE_ASPECT
        }
    }

    fn sanitize(&mut self) {
        self.width = self.width.clamp(320, 16384);
        self.height = self.height.clamp(240, 16384);
        self.refresh_rate = self.refresh_rate.min(1000);
        if !(self.custom_aspect_width.is_finite() && self.custom_aspect_width >= 1.0) {
            self.custom_aspect_width = 21.0;
        }
        if !(self.custom_aspect_height.is_finite() && self.custom_aspect_height >= 1.0) {
            self.custom_aspect_height = 9.0;
        }
        self.custom_aspect_width = self.custom_aspect_width.min(100.0);
        self.custom_aspect_height = self.custom_aspect_height.min(100.0);
        if self.hdr_paper_white != 0 {
            self.hdr_paper_white = self.hdr_paper_white.clamp(HDR_PAPER_WHITE.0, HDR_PAPER_WHITE.1);
        }
        if self.hdr_peak != 0 {
            self.hdr_peak = self.hdr_peak.clamp(HDR_PEAK.0, HDR_PEAK.1);
        }
        if self.hdr_midpoint != 0 {
            self.hdr_midpoint = self.hdr_midpoint.clamp(HDR_MIDPOINT.0, HDR_MIDPOINT.1);
        }
        self.hdr_highlights = self.hdr_highlights.clamp(HDR_HIGHLIGHTS.0, HDR_HIGHLIGHTS.1);
        self.hdr_saturation = self.hdr_saturation.clamp(HDR_SATURATION.0, HDR_SATURATION.1);
        self.hdr_black_level = self.hdr_black_level.clamp(HDR_BLACK_LEVEL.0, HDR_BLACK_LEVEL.1);
        self.hdr_glow = self.hdr_glow.clamp(HDR_GLOW.0, HDR_GLOW.1);
    }

    /// Brings a version 2 file's HDR settings up to date: its max brightness of 1000 nits was
    /// never chosen (it was written for every file), and becomes automatic.
    fn from_version_2(&mut self) {
        if self.hdr_peak == 1000 {
            self.hdr_peak = 0;
        }
    }

    /// Brings a version 3 file's HDR settings up to date: its midpoint of 1.00 was written for
    /// every file (and put the world's white at 203 nits however bright the interface was, so
    /// the 3D scene looked dimmer than without HDR), and becomes automatic.
    fn from_version_3(&mut self) {
        if self.hdr_midpoint == 100 {
            self.hdr_midpoint = 0;
        }
    }

    /// Paper white in nits: the setting, or with 0 what Windows shows its own windows at on
    /// the screen (`system`, where it is known), else [`HDR_REFERENCE_WHITE`].
    pub fn paper_white(&self, system: Option<f32>) -> f32 {
        match self.hdr_paper_white {
            0 => system.filter(|n| n.is_finite()).map_or(HDR_REFERENCE_WHITE, |n| n.clamp(HDR_PAPER_WHITE.0 as f32, HDR_PAPER_WHITE.1 as f32)),
            nits => nits as f32,
        }
    }

    /// Max brightness in nits: the setting, or with 0 the brightest the screen says it shows
    /// (`screen`, where it says), else [`HDR_PEAK_UNKNOWN`].
    pub fn max_brightness(&self, screen: Option<f32>) -> f32 {
        match self.hdr_peak {
            0 => screen.filter(|n| n.is_finite()).map_or(HDR_PEAK_UNKNOWN, |n| n.clamp(HDR_PEAK.0 as f32, HDR_PEAK.1 as f32)),
            nits => nits as f32,
        }
    }

    /// The midpoint, highlights and saturation as the renderer takes them: 1 = 100. An automatic
    /// midpoint puts the world's white at `paper` white (nits).
    pub fn hdr_tone(&self, paper: f32) -> (f32, f32, f32) {
        (self.midpoint(paper), self.hdr_highlights as f32 / 100.0, self.hdr_saturation as f32 / 100.0)
    }

    /// The midpoint, 1 = 100: the setting, or with 0 what puts the world's white at `paper`
    /// white (nits).
    pub fn midpoint(&self, paper: f32) -> f32 {
        match self.hdr_midpoint {
            0 if paper.is_finite() && paper > 0.0 => paper / HDR_REFERENCE_WHITE,
            0 => 1.0,
            m => m as f32 / 100.0,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Graphics
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FramerateCap {
    /// The default on Windows and on a Mac (see [`FramerateCap::default`]).
    Uncapped,
    /// Cap at the monitor's refresh rate. The default on Linux and Android: pictures past the
    /// screen's rate are never seen, and drawing them kept a handheld's graphics card (Radeon
    /// 890M, FSR from 961x541 to 1080p at 120 Hz) busy all the time, its clock held down by its
    /// power limit, for 320 pictures a second of which 120 showed; capped, half as busy and as
    /// smooth. On an AYN Thor at 60 Hz, capped against uncapped: the same 59.5 pictures a
    /// second, steadier (2.08 against 2.53 ms between them), the GPU's p95 12.6 against 14.5 ms.
    Monitor,
    /// Cap at `framerate_custom`.
    Custom,
}

impl Default for FramerateCap {
    /// The monitor's refresh rate on Linux and Android, where it was measured (see
    /// [`FramerateCap::Monitor`]); uncapped elsewhere, as it has been since the first release:
    /// there the cap is the player's to set, and nothing measured asks for another default.
    fn default() -> Self {
        if cfg!(any(target_os = "linux", target_os = "android")) { Self::Monitor } else { Self::Uncapped }
    }
}

impl FramerateCap {
    pub const ALL: [Self; 3] = [Self::Uncapped, Self::Monitor, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Uncapped => "Uncapped",
            Self::Monitor => "Monitor refresh",
            Self::Custom => "Other",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureFilter {
    /// Whatever each of the game's materials asks for. A settings file from when there was a
    /// third choice, "nearest" (point sampling of every texture, which only made the game's
    /// picture blocky and was taken out), reads as this.
    #[default]
    #[serde(alias = "nearest")]
    Game,
    /// Force linear sampling with mipmaps.
    Linear,
}

impl TextureFilter {
    pub const ALL: [Self; 2] = [Self::Game, Self::Linear];

    pub fn label(self) -> &'static str {
        match self {
            Self::Game => "Game default",
            Self::Linear => "Linear",
        }
    }
}

/// What the game draws over the picture to show how it is running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceOverlay {
    /// A small frame-rate counter in the style of the game's own counters.
    Fps,
    /// A panel with frame times, a graph of them, 1% lows, processor, graphics card and memory use.
    Dev,
    /// Last, as serde wants it so: also what any word the file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Off,
}

impl PerformanceOverlay {
    pub const ALL: [Self; 3] = [Self::Off, Self::Fps, Self::Dev];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fps => "On",
            Self::Dev => "Dev",
        }
    }

    /// The word used in the settings file and by the game's `--overlay` option.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Fps => "fps",
            Self::Dev => "dev",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.name().eq_ignore_ascii_case(name.trim()))
    }

    /// The one after this, wrapping round: what the game's overlay key switches to.
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Fps,
            Self::Fps => Self::Dev,
            Self::Dev => Self::Off,
        }
    }
}

/// Whether frames wait for the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Vsync {
    /// Frames are shown as they are drawn.
    #[default]
    Off,
    /// A frame for every refresh of the screen.
    On,
    /// A frame for every second refresh: half the screen's rate, evenly.
    Half,
}

impl Vsync {
    pub const ALL: [Self; 3] = [Self::Off, Self::On, Self::Half];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::On => "On",
            Self::Half => "Half rate",
        }
    }

    /// Whether frames wait for the screen at all.
    pub fn on(self) -> bool {
        self != Self::Off
    }

    /// Refreshes of the screen a frame stays up for, when frames wait for it.
    pub fn refreshes(self) -> Option<u32> {
        match self {
            Self::Off => None,
            Self::On => Some(1),
            Self::Half => Some(2),
        }
    }
}

impl From<bool> for Vsync {
    fn from(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

/// Settings files from before there were three choices say `vsync = true` or `false`; a word
/// that is none of the three reads as off.
impl<'de> Deserialize<'de> for Vsync {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Either;
        impl serde::de::Visitor<'_> for Either {
            type Value = Vsync;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("\"off\", \"on\", \"half\", true or false")
            }

            fn visit_bool<E: serde::de::Error>(self, on: bool) -> Result<Vsync, E> {
                Ok(Vsync::from(on))
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<Vsync, E> {
                Ok(match word.trim().to_ascii_lowercase().as_str() {
                    "on" | "true" => Vsync::On,
                    "half" => Vsync::Half,
                    _ => Vsync::Off,
                })
            }
        }
        deserializer.deserialize_any(Either)
    }
}

/// NVIDIA Reflex Low Latency: frames are started just in time for the graphics card to take
/// them, so none wait in a queue. Used where the graphics card and its driver have it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reflex {
    On,
    /// On, and the graphics card kept at full clock speed while the processor is the limit.
    Boost,
    /// Last, as serde wants it so: also what any word the file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Off,
}

impl Reflex {
    pub const ALL: [Self; 3] = [Self::Off, Self::On, Self::Boost];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::On => "On",
            Self::Boost => "On + Boost",
        }
    }
}

/// An upscaler that works over time: the game is drawn smaller than the window, and each picture
/// shown is made from it and the pictures before, which the upscaler follows by the motion of
/// what they show. Each comes from its maker's kit, fetched when the game is built and used only
/// where it is there. It is the anti-aliasing while it is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Upscaler {
    /// AMD FidelityFX Super Resolution 3.1. (Also what "temporal" reads as: a built-in upscaler
    /// some versions had, which FSR took the place of.)
    #[serde(alias = "temporal")]
    Fsr,
    /// AMD FSR 4: the same kit's network, on a Radeon RX 6000 or newer (3.1 on any other card).
    Fsr4,
    /// Intel Xe Super Sampling.
    Xess,
    /// NVIDIA Deep Learning Super Sampling, through NVIDIA Streamline (an NVIDIA RTX card).
    Dlss,
    /// Apple's MetalFX temporal upscaler, part of macOS (a Mac only).
    #[serde(rename = "metalfx")]
    MetalFx,
    /// Last, as serde wants it so: also what any word the file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Off,
}

impl Upscaler {
    pub const ALL: [Self; 6] = [Self::Off, Self::Fsr, Self::Fsr4, Self::Xess, Self::Dlss, Self::MetalFx];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fsr => "AMD FSR 3.1",
            Self::Fsr4 => "AMD FSR 4",
            Self::Xess => "Intel XeSS",
            Self::Dlss => "NVIDIA DLSS",
            Self::MetalFx => "Apple MetalFX",
        }
    }

    /// The id of its kit, as `sb4 build` fetches it (`hd/kits/<id>/`): none for MetalFX, which
    /// is macOS's own.
    pub fn kit(self) -> Option<&'static str> {
        match self {
            Self::Off | Self::MetalFx => None,
            Self::Fsr | Self::Fsr4 => Some("fsr"),
            Self::Xess => Some("xess"),
            Self::Dlss => Some("dlss"),
        }
    }
}

/// How much smaller than the window an upscaler has the game drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpscaleQuality {
    /// The window's own size: the upscaler only smooths edges (AMD's native AA, Intel's AA).
    Native,
    Balanced,
    Performance,
    UltraPerformance,
    /// `upscale_scale` times the window's size, brought by the upscaler to the window's size:
    /// from the window's own size down to a third of it ([`MAX_UPSCALE_RATIO`]).
    Custom,
    /// Last, as serde wants it so: also what any word the file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Quality,
}

impl UpscaleQuality {
    pub const ALL: [Self; 6] = [Self::Native, Self::Quality, Self::Balanced, Self::Performance, Self::UltraPerformance, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Native",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::UltraPerformance => "Ultra performance",
            Self::Custom => "Your own",
        }
    }

    /// The window's picture's size over the size the game is drawn at, across and down: the
    /// ratios both kits name their modes by. None for Custom, where `upscale_scale` says (see
    /// [`GraphicsSettings::upscale_ratio`]).
    pub fn ratio(self) -> Option<f32> {
        Some(match self {
            Self::Native => 1.0,
            Self::Quality => 1.5,
            Self::Balanced => 1.7,
            Self::Performance => 2.0,
            Self::UltraPerformance => 3.0,
            Self::Custom => return None,
        })
    }
}

/// Frame generation: a picture made between each two the game draws, from the two and the
/// motion between them, so twice as many are shown. Each comes from its maker's kit, with the
/// upscaler of the same kit's maker (whose motion vectors and depth it takes), and replaces the
/// game's own frame interpolation while it is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameGeneration {
    /// AMD FSR 3 frame generation, with AMD FSR 3.1, FSR 4 or Intel XeSS upscaling.
    Fsr,
    /// NVIDIA DLSS frame generation, through NVIDIA Streamline, with DLSS upscaling (an NVIDIA
    /// RTX 40 or later card).
    Dlss,
    /// Last, as serde wants it so: also what any word the file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Off,
}

impl FrameGeneration {
    pub const ALL: [Self; 3] = [Self::Off, Self::Fsr, Self::Dlss];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fsr => "AMD FSR 3",
            Self::Dlss => "NVIDIA DLSS",
        }
    }

    /// The id of the kit its programs come in, as `sb4 build` fetches it (`hd/kits/<id>/`).
    pub fn kit(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Fsr => Some("fsr"),
            Self::Dlss => Some("dlss"),
        }
    }

    /// It works with `upscaler`: the one whose kit's swapchain it shares (DLSS's goes through
    /// Streamline, which FSR's own swapchain cannot), and which gives it motion vectors and depth.
    pub fn works_with(self, upscaler: Upscaler) -> bool {
        match self {
            Self::Off => true,
            Self::Fsr => matches!(upscaler, Upscaler::Fsr | Upscaler::Fsr4 | Upscaler::Xess),
            Self::Dlss => upscaler == Upscaler::Dlss,
        }
    }
}

/// What the game is drawn at before it is scaled to the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InternalResolution {
    /// The picture's own size on screen.
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "480p")]
    P480,
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "1440p")]
    P1440,
    #[serde(rename = "2160p")]
    P2160,
    #[serde(rename = "2880p")]
    P2880,
    #[serde(rename = "4320p")]
    P4320,
    /// `internal_scale` times the picture's size on screen. Last, as serde wants it so: also
    /// what a file from before there was a choice has, and what an unknown word reads as.
    #[default]
    #[serde(rename = "scale", other)]
    Scale,
}

impl InternalResolution {
    pub const ALL: [Self; 9] =
        [Self::Auto, Self::P480, Self::P720, Self::P1080, Self::P1440, Self::P2160, Self::P2880, Self::P4320, Self::Scale];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Native",
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::P2160 => "2160p",
            Self::P2880 => "2880p",
            Self::P4320 => "4320p",
            // (The multiple is the slider under it.)
            Self::Scale => "Custom",
        }
    }

    /// The lines the picture is drawn with, for the named sizes (its width follows its shape).
    pub fn lines(self) -> Option<u32> {
        match self {
            Self::Auto | Self::Scale => None,
            // The console draws its 480 lines from 456 (`PICTURE_LINES` in the renderer).
            Self::P480 => Some(456),
            Self::P720 => Some(720),
            Self::P1080 => Some(1080),
            Self::P1440 => Some(1440),
            Self::P2160 => Some(2160),
            Self::P2880 => Some(2880),
            Self::P4320 => Some(4320),
        }
    }
}

/// A set of graphics settings chosen together, from the fastest to the finest. Nothing is
/// stored for it: the settings that match one show it, any other mix is "custom".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    Performance,
    Balanced,
    Quality,
    Ultra,
    LowPower,
}

impl Preset {
    pub const ALL: [Self; 5] = [Self::Performance, Self::Balanced, Self::Quality, Self::Ultra, Self::LowPower];

    pub fn label(self) -> &'static str {
        match self {
            Self::Performance => "Performance",
            Self::Balanced => "Balanced",
            Self::Quality => "Quality",
            Self::Ultra => "Ultra",
            Self::LowPower => "Low power",
        }
    }

    /// Internal resolution (and its multiple, for `scale`), MSAA, anisotropic filtering and HD
    /// textures.
    fn values(self) -> (InternalResolution, f32, u8, u8, bool) {
        match self {
            Self::Performance => (InternalResolution::Auto, 1.0, 1, 4, false),
            Self::Balanced => (InternalResolution::Auto, 1.0, 2, 8, true),
            Self::Quality => (InternalResolution::Auto, 1.0, 4, 16, true),
            Self::Ultra => (InternalResolution::Scale, 2.0, 8, 16, true),
            Self::LowPower => (InternalResolution::P720, 1.0, 1, 1, false),
        }
    }

    /// Puts this preset's values into `graphics`; everything else in it stays.
    pub fn apply(self, graphics: &mut GraphicsSettings) {
        if self != Self::LowPower && Self::of(graphics) == Some(Self::LowPower) {
            // Leaving recovery mode must not pin an otherwise faster preset
            // to the simulation rate. Independent custom limits stay intact.
            graphics.framerate_cap = FramerateCap::default();
            graphics.framerate_custom = 144;
            graphics.frame_interpolation = true;
        }
        let (resolution, scale, msaa, anisotropy, hd) = self.values();
        graphics.internal_resolution = resolution;
        graphics.internal_scale = scale;
        graphics.msaa = msaa;
        graphics.anisotropy = anisotropy;
        graphics.hd_textures = hd;
        if self == Self::LowPower {
            graphics.framerate_cap = FramerateCap::Custom;
            graphics.framerate_custom = 60;
            graphics.upscaler = Upscaler::Off;
            graphics.frame_generation = FrameGeneration::Off;
            graphics.reflex = Reflex::Off;
            graphics.frame_interpolation = false;
            graphics.path_tracing = false;
            graphics.side_by_side = false;
            graphics.sharpening = 0;
        }
    }

    /// The preset `graphics` is, if it is one. (The window's size once over is the window's size.)
    pub fn of(graphics: &GraphicsSettings) -> Option<Preset> {
        let size = |resolution: InternalResolution, scale: f32| match resolution {
            InternalResolution::Scale if scale == 1.0 => (InternalResolution::Auto, 1.0),
            InternalResolution::Scale => (resolution, scale),
            other => (other, 1.0),
        };
        let now = (size(graphics.internal_resolution, graphics.internal_scale), graphics.msaa, graphics.anisotropy, graphics.hd_textures);
        Self::ALL.into_iter().find(|preset| {
            if *preset == Self::LowPower && (graphics.framerate_cap != FramerateCap::Custom || graphics.framerate_custom != 60
                || graphics.upscaler != Upscaler::Off || graphics.frame_generation != FrameGeneration::Off
                || graphics.reflex != Reflex::Off || graphics.frame_interpolation || graphics.path_tracing || graphics.side_by_side
                || graphics.sharpening != 0) {
                return false;
            }
            let (resolution, scale, msaa, anisotropy, hd) = preset.values();
            (size(resolution, scale), msaa, anisotropy, hd) == now
        })
    }
}

/// MSAA sample counts the runtime accepts.
pub const MSAA_LEVELS: [u8; 4] = [1, 2, 4, 8];
/// Anisotropic filtering levels the runtime accepts.
pub const ANISOTROPY_LEVELS: [u8; 5] = [1, 2, 4, 8, 16];
/// Largest internal resolution multiplier.
pub const MAX_INTERNAL_SCALE: f32 = 8.0;
/// The most times path-traced light may bounce.
pub const MAX_BOUNCES: u8 = 4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphicsSettings {
    pub framerate_cap: FramerateCap,
    /// Frames per second, used when `framerate_cap` is `custom`.
    pub framerate_custom: u32,
    pub vsync: Vsync,
    /// What the game is drawn at: the window's size, a named size, or `internal_scale` times
    /// the window's.
    pub internal_resolution: InternalResolution,
    /// Internal resolution as a multiple of the output resolution (0.5 to 8.0), with
    /// `internal_resolution = "scale"`.
    pub internal_scale: f32,
    /// MSAA samples: 1 (off), 2, 4 or 8.
    pub msaa: u8,
    /// Sharpening of the picture shown, 0 (none) to 100.
    pub sharpening: u32,
    /// Two off-axis perspective views, horizontally packed for a 3D TV.
    pub side_by_side: bool,
    /// Replace camera-centred skies with a solid background for external keying.
    pub chroma_key: bool,
    /// Mix each line of the picture shown with the line above, as the console's own picture
    /// is (its copy filter): softer, by a console line however fine the picture is drawn.
    pub console_line_blend: bool,
    /// The graphics card to draw with, by the name it gives itself; empty: the fastest there is.
    pub gpu: String,
    /// NVIDIA Reflex Low Latency, where the graphics card has it.
    pub reflex: Reflex,
    /// An upscaler that works over time, where its kit is there, and how much smaller it has
    /// the game drawn. While one is on it decides the internal resolution and is the
    /// anti-aliasing: MSAA is left off.
    pub upscaler: Upscaler,
    pub upscale_quality: UpscaleQuality,
    /// With `upscale_quality = "custom"`: the size the game is drawn at, as a share of the
    /// window's (1/3 to 1).
    pub upscale_scale: f32,
    /// Frame generation, where its kit is there and the upscaler is one it works with (see
    /// [`FrameGeneration::works_with`]); the game's own frame interpolation is off while it is.
    pub frame_generation: FrameGeneration,
    /// Anisotropic filtering: 1 (off), 2, 4, 8 or 16.
    pub anisotropy: u8,
    pub texture_filter: TextureFilter,
    /// Show the HD texture pack's upscaled copies of the game's textures, where it has them.
    pub hd_textures: bool,
    /// Show the pictures of a texture pack made for the Dolphin emulator, from
    /// `texture_pack_folder`, in place of the textures they are named after. A texture the pack
    /// has comes before the HD pack's copy; the others are as without it.
    pub texture_pack: bool,
    /// The folder that pack is in (with any folders inside it).
    #[serde(skip_serializing_if = "is_none")]
    pub texture_pack_folder: Option<PathBuf>,
    /// Write every texture the game shows to the texture dump folder (see
    /// [`Settings::texture_dump_dir`]), once each, as PNG files named as such a pack names them.
    pub dump_textures: bool,
    /// Draw frames between game ticks by interpolating transforms.
    pub frame_interpolation: bool,
    /// The frame-rate counter drawn over the picture: off, a small counter, or the developer panel.
    pub performance_overlay: PerformanceOverlay,
    /// Light the game's 3D scenes by path tracing, where the graphics card traces rays (see
    /// PLAN.md, "Path tracing"); the times the light bounces off a surface, 1 to 4; and denoise
    /// it with NVIDIA's DLSS Ray Reconstruction where that can run (else with the game's own).
    pub path_tracing: bool,
    pub path_tracing_bounces: u8,
    pub ray_reconstruction: bool,
    /// With path tracing: as Mario leaves the ground his traced shadow gives way to the game's own,
    /// laid straight down under him, which shows where he will land (and back as he lands).
    pub path_tracing_jump_shadow: bool,
    // The surfaces are always lit as what they are made of, where the HD texture pack says (see
    // PLAN.md, "Materials"): settings files from when that was a switch still say
    // `path_tracing_materials = ...`; the key is ignored when read.
    // There is no graphics API choice: the PC build renders with Vulkan only. Settings files
    // written before that still say `api = ...`; the key is ignored when read.
}

impl Default for GraphicsSettings {
    fn default() -> Self {
        Self {
            framerate_cap: FramerateCap::default(),
            framerate_custom: 144,
            vsync: Vsync::Off,
            internal_resolution: InternalResolution::Scale,
            // A phone's screen, or a MacBook's, has more pixels than its graphics chip can draw at
            // full speed.
            internal_scale: if cfg!(any(target_os = "android", target_os = "macos")) { 0.5 } else { 1.0 },
            msaa: if cfg!(any(target_os = "android", target_os = "macos")) { 1 } else { 4 },
            sharpening: 0,
            side_by_side: false,
            chroma_key: false,
            console_line_blend: false,
            gpu: String::new(),
            reflex: Reflex::Off,
            upscaler: Upscaler::Off,
            upscale_quality: UpscaleQuality::Quality,
            upscale_scale: 2.0 / 3.0,
            frame_generation: FrameGeneration::Off,
            anisotropy: 16,
            texture_filter: TextureFilter::Game,
            hd_textures: true,
            texture_pack: false,
            texture_pack_folder: None,
            dump_textures: false,
            frame_interpolation: true,
            performance_overlay: PerformanceOverlay::Off,
            path_tracing: false,
            path_tracing_bounces: 2,
            ray_reconstruction: true,
            path_tracing_jump_shadow: true,
        }
    }
}

impl GraphicsSettings {
    /// Frames per second to cap at, or `None` for no cap.
    pub fn framerate_limit(&self, monitor_refresh_hz: f32) -> Option<f32> {
        match self.framerate_cap {
            FramerateCap::Uncapped => None,
            FramerateCap::Monitor => Some(monitor_refresh_hz.max(1.0)),
            FramerateCap::Custom => Some(self.framerate_custom.max(1) as f32),
        }
    }

    /// The window's picture's size over the size an upscaler has the game drawn at: the
    /// quality's, or with Custom `upscale_scale`'s, from 1 to [`MAX_UPSCALE_RATIO`].
    pub fn upscale_ratio(&self) -> f32 {
        upscale_ratio(self.upscale_quality, self.upscale_scale)
    }

    /// The internal resolution as the renderer takes it: a multiple of the picture's size on
    /// screen, and for a named size the lines to draw the picture with in place of it.
    pub fn internal(&self) -> (f32, Option<u32>) {
        match self.internal_resolution {
            InternalResolution::Scale => (self.internal_scale, None),
            InternalResolution::Auto => (1.0, None),
            named => (1.0, named.lines()),
        }
    }

    fn sanitize(&mut self) {
        self.framerate_custom = self.framerate_custom.clamp(20, 1000);
        if !self.internal_scale.is_finite() {
            self.internal_scale = 1.0;
        }
        self.internal_scale = self.internal_scale.clamp(0.5, MAX_INTERNAL_SCALE);
        if !self.upscale_scale.is_finite() {
            self.upscale_scale = 2.0 / 3.0;
        }
        self.upscale_scale = self.upscale_scale.clamp(1.0 / MAX_UPSCALE_RATIO, 1.0);
        self.msaa = nearest_level(self.msaa, &MSAA_LEVELS);
        self.sharpening = self.sharpening.min(100);
        self.anisotropy = nearest_level(self.anisotropy, &ANISOTROPY_LEVELS);
        self.path_tracing_bounces = self.path_tracing_bounces.clamp(1, MAX_BOUNCES);
    }
}

/// The most an upscaler enlarges the picture by, across and down (the kits' Ultra performance).
pub const MAX_UPSCALE_RATIO: f32 = 3.0;

/// [`GraphicsSettings::upscale_ratio`], from the quality and, for Custom, the share of the
/// window's size drawn.
pub fn upscale_ratio(quality: UpscaleQuality, own_scale: f32) -> f32 {
    let ratio = quality.ratio().unwrap_or(1.0 / own_scale.max(0.01));
    if ratio.is_finite() { ratio.clamp(1.0, MAX_UPSCALE_RATIO) } else { 1.0 }
}

/// The largest allowed level that does not exceed `value`.
fn nearest_level(value: u8, levels: &[u8]) -> u8 {
    levels
        .iter()
        .copied()
        .filter(|l| *l <= value)
        .max()
        .unwrap_or(levels[0])
}

// ---------------------------------------------------------------------------------------------
// Audio
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// 0.0 to 1.0.
    pub master_volume: f32,
    /// 0.0 to 1.0, multiplied by `master_volume`.
    pub music_volume: f32,
    /// 0.0 to 1.0, multiplied by `master_volume`.
    pub effects_volume: f32,
    /// Output device name; empty means the system default device.
    pub output_device: String,
    /// Stereo, or the console's surround (see [`Speakers`]). Applied at the next start.
    pub speakers: Speakers,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            master_volume: 1.0,
            music_volume: 0.8,
            effects_volume: 1.0,
            output_device: String::new(),
            speakers: Speakers::Stereo,
        }
    }
}

/// How the game's sound reaches the speakers. The console's sound setting follows it: set to
/// surround for the two last, with which the game mixes each sound by where it is around the
/// player, behind too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speakers {
    /// The console's surround with the sounds behind on the rear speakers, where the output
    /// device has them (5.1, 7.1); on a stereo device they are folded into the front.
    Surround,
    /// The console's surround folded into two channels as Dolby Pro Logic II, as the console
    /// sends it, for a receiver that decodes it.
    #[serde(rename = "pro_logic_ii")]
    ProLogic,
    /// Last, as serde wants it so: also what any word the file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Stereo,
}

impl Speakers {
    pub const ALL: [Self; 3] = [Self::Stereo, Self::Surround, Self::ProLogic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stereo => "Stereo",
            Self::Surround => "Surround",
            Self::ProLogic => "Pro Logic II",
        }
    }

    /// What the choice does, for the note under its row.
    pub fn note(self) -> &'static str {
        match self {
            Self::Stereo => "Two channels, as the console's stereo setting gives them.",
            Self::Surround => {
                "The console's surround: sounds behind you come from the rear speakers of a 5.1 or 7.1 device (folded into the front on a stereo one)."
            }
            Self::ProLogic => "The console's surround in two channels, as Dolby Pro Logic II, for a receiver that decodes it.",
        }
    }
}

impl AudioSettings {
    /// Linear gain for music.
    pub fn music_gain(&self) -> f32 {
        self.master_volume * self.music_volume
    }

    /// Linear gain for sound effects.
    pub fn effects_gain(&self) -> f32 {
        self.master_volume * self.effects_volume
    }

    fn sanitize(&mut self) {
        self.master_volume = clamp_unit(self.master_volume);
        self.music_volume = clamp_unit(self.music_volume);
        self.effects_volume = clamp_unit(self.effects_volume);
    }
}

// ---------------------------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------------------------

/// What moves the Wii Remote pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerSource {
    Mouse,
    /// The gamepad: its right stick, and turning it or its touchpad if it has them (see
    /// [`InputSettings::motion_pointer`]). Called `right_stick` in the file, as before the
    /// gamepad could point any other way.
    RightStick,
    /// The mouse or the gamepad, whichever moved last. Last, as serde wants it
    /// so: also what any word the file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Auto,
}

impl PointerSource {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Mouse, Self::RightStick];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Mouse => "Mouse",
            Self::RightStick => "Gamepad",
        }
    }
}

/// What plays the second player, whose Co-Star Luma helps Mario: it points, holds things and
/// enemies still with A, shoots Star Bits with B and spins with a shake.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoStar {
    /// The mouse: its cursor is the second pointer, the left button A, the right button B and
    /// the middle button the shake. Player 1 keeps the keyboard and the gamepads, and points
    /// with the right stick.
    Mouse,
    /// The second gamepad connected: either stick moves the pointer, A (Cross) or the right
    /// trigger is A, B (Circle) or the left trigger is B, X or Y (Square or Triangle) the shake.
    /// Player 1 keeps the keyboard, the mouse and every other gamepad.
    Gamepad,
    /// A VR headset's hand controllers, for a second player in the headset: the right hand
    /// points at the screen, its lower button (A, or a wand's trackpad press) is A, its trigger
    /// B, a swing of either hand or the right hand's upper button the shake. Player 1 keeps the
    /// keyboard, the mouse and the gamepads, and plays on the computer's screen.
    Headset,
    /// The second real Wii Remote connected, played as on the console: it points by the sensor
    /// bar, its A is A, its B is B and its own shake the shake. Only while real remotes are
    /// read ([`InputSettings::wii_remote`]). Player 1 keeps everything else.
    WiiRemote,
    /// No second player. Last, as serde wants it so: also what any word the file has here that
    /// is not known reads as.
    #[default]
    #[serde(other)]
    Off,
}

impl CoStar {
    pub const ALL: [Self; 5] = [Self::Off, Self::Mouse, Self::Gamepad, Self::WiiRemote, Self::Headset];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Mouse => "Mouse",
            Self::Gamepad => "Gamepad 2",
            Self::Headset => "Headset",
            Self::WiiRemote => "Wii Remote 2",
        }
    }
}

/// Where the sensor bar is, which a real Wii Remote points by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorBar {
    Above,
    /// Under the screen. Last, as serde wants it so: also what any word the file has here that
    /// is not known reads as.
    #[default]
    #[serde(other)]
    Below,
}

impl SensorBar {
    pub const ALL: [Self; 2] = [Self::Below, Self::Above];

    pub fn label(self) -> &'static str {
        match self {
            Self::Below => "Below the screen",
            Self::Above => "Above the screen",
        }
    }
}

/// Whether a phone's touch screen has controls to play on over the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchControls {
    On,
    Off,
    /// While nothing else is played on: a gamepad's first press hides them, and a finger on the
    /// screen brings them back. Last, as serde wants it so: also what any word the file has here
    /// that is not known reads as.
    #[default]
    #[serde(other)]
    Auto,
}

impl TouchControls {
    pub const ALL: [Self; 3] = [Self::Auto, Self::On, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

/// What the player plays on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Device {
    KeyboardMouse,
    Gamepad(PadKind),
    /// A VR headset's hand controllers.
    Vr(VrPad),
}

/// Which buttons the game's prompts show: the ones of what is played on, or one kind always.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptStyle {
    Xbox,
    #[serde(rename = "playstation")]
    PlayStation,
    /// Nintendo Switch pads' letters and their plus and minus.
    Switch,
    /// A Steam Controller's or Steam Deck's: L1, R1, L2, R2, L3, R3 around Xbox letters.
    Steam,
    Keyboard,
    /// A VR headset's hand controllers: those in use, or Touch controllers while none are.
    Vr,
    /// The game's own Wii Remote and Nunchuk pictures.
    Wii,
    /// Those of the device used last. Last, as serde wants it so: also what any word the
    /// file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Auto,
}

impl PromptStyle {
    pub const ALL: [Self; 8] = [Self::Auto, Self::Xbox, Self::PlayStation, Self::Switch, Self::Steam, Self::Keyboard, Self::Vr, Self::Wii];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Xbox => "Xbox",
            Self::PlayStation => "PlayStation",
            Self::Switch => "Nintendo Switch",
            Self::Steam => "Steam Controller",
            Self::Keyboard => "Keyboard and mouse",
            Self::Vr => "VR controllers",
            Self::Wii => "Wii",
        }
    }

    /// The buttons to show while `device` is what the player uses.
    pub fn shown(self, device: Device) -> Prompts {
        match (self, device) {
            (Self::Wii, _) => Prompts::Wii,
            (Self::Xbox, _) => Prompts::Gamepad(PadKind::Xbox),
            (Self::PlayStation, _) => Prompts::Gamepad(PadKind::PlayStation),
            (Self::Switch, _) => Prompts::Gamepad(PadKind::Switch),
            (Self::Steam, _) => Prompts::Gamepad(PadKind::Steam),
            (Self::Keyboard, _) | (Self::Auto, Device::KeyboardMouse) => Prompts::KeyboardMouse,
            (Self::Auto, Device::Gamepad(kind)) => Prompts::Gamepad(kind),
            (Self::Vr | Self::Auto, Device::Vr(kind)) => Prompts::Vr(kind),
            (Self::Vr, _) => Prompts::Vr(VrPad::default()),
        }
    }
}

/// The buttons the prompts show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Prompts {
    /// The game's own pictures, untouched.
    Wii,
    KeyboardMouse,
    Gamepad(PadKind),
    Vr(VrPad),
}

impl Prompts {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wii => "Wii",
            Self::KeyboardMouse => "Keyboard and mouse",
            Self::Gamepad(kind) => kind.label(),
            Self::Vr(kind) => kind.label(),
        }
    }
}

/// What the gamepad's right stick moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightStick {
    #[default]
    Pointer,
    /// The camera, as the D-Pad does.
    Camera,
}

impl RightStick {
    pub const ALL: [Self; 2] = [Self::Pointer, Self::Camera];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pointer => "Pointer",
            Self::Camera => "Camera",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputSettings {
    pub pointer_source: PointerSource,
    /// What the gamepad's right stick moves.
    pub right_stick: RightStick,
    /// Which buttons the game's prompts and the menus' hints show.
    pub prompts: PromptStyle,
    /// Speed of the pointer on the right stick, as a multiplier (0.1 to 5.0). The mouse
    /// points where its cursor is.
    pub pointer_sensitivity: f32,
    /// Left stick (Nunchuk stick) deadzone, 0.0 to 0.9.
    pub stick_deadzone: f32,
    /// Right stick deadzone when it drives the pointer, 0.0 to 0.9.
    pub pointer_deadzone: f32,
    /// How far an analog trigger or stick must travel to count as a button press, 0.05 to 0.95.
    pub trigger_threshold: f32,
    /// The stick moves the pointer the other way up and down: pushed up, the pointer goes down.
    pub invert_pointer: bool,
    /// Turning a gamepad that feels its turns (a PlayStation or Switch pad) moves the pointer
    /// as turning the Wii Remote did, while the gamepad points.
    pub motion_pointer: bool,
    /// How far a turn moves the pointer, as a multiplier (0.25 to 4.0); at 1 a turn of 35
    /// degrees crosses the picture.
    pub motion_speed: f32,
    /// A finger drawn across a gamepad's touchpad drags the pointer, while the gamepad points.
    pub touchpad_pointer: bool,
    /// A sharp shake of a gamepad that feels it is the Wii Remote's shake.
    pub motion_shake: bool,
    /// Tilting a gamepad that feels which way is up tilts the Wii Remote, for the Star Ball
    /// and Fluzzard (the stick still does too); so does turning a headset's right controller.
    pub motion_tilt: bool,
    /// The gamepad shakes when the game runs the Wii Remote's motor.
    pub rumble: bool,
    /// How hard it shakes, 0.1 to 1.0.
    pub rumble_strength: f32,
    /// The Wii Remote's speaker plays from a gamepad that can play sound in the hands, as the
    /// remote's did (a Steam Controller of 2026, from its grips), instead of the PC's speakers,
    /// while that gamepad is played on.
    pub pad_speaker: bool,
    /// What plays the second player (the Co-Star Luma), if anything. (Before the bindings: in
    /// the file a plain value comes before the tables.)
    pub co_star: CoStar,
    /// A real Wii Remote paired with the computer is read and played as on the console: its
    /// buttons, its pointer by a sensor bar's lights, its own shakes and tilts, its Nunchuk and
    /// its motor. Off until the player switches it on: looking for remotes is not for everyone.
    pub wii_remote: bool,
    /// Send the existing remote audio stream through a paired physical remote.
    pub wii_remote_speaker: bool,
    /// How far a turn of the real remote moves the pointer, as a multiplier (0.5 to 2.0); at 1
    /// a turn of about 13 degrees crosses the picture from top to bottom.
    pub wii_remote_sensitivity: f32,
    /// Where the sensor bar is.
    pub sensor_bar: SensorBar,
    /// The controls on a phone's touch screen: whether there are any, how large, as a multiplier
    /// (0.6 to 1.6), and how well they are seen (0.2 to 1.0).
    pub touch_controls: TouchControls,
    pub touch_size: f32,
    pub touch_opacity: f32,
    /// Keyboard and mouse bindings for each action.
    pub keyboard: Bindings<InputBind>,
    /// Gamepad bindings for each action.
    pub gamepad: Bindings<GamepadBind>,
    /// Held to fast-forward the game (not a Wii Remote action, so not in the tables above):
    /// a key or mouse button, and a gamepad input.
    pub fast_forward_key: Bound<InputBind>,
    pub fast_forward_button: Bound<GamepadBind>,
}

impl InputSettings {
    /// A stick at rest reads up to a fifth of its travel off centre on a worn pad (XInput's
    /// own advice is 0.24 for the left stick and 0.27 for the right); the travel beyond is
    /// rescaled, so nothing is lost at the rim.
    pub const STICK_DEADZONE: f32 = 0.2;
    /// A third of the trigger's travel: star bits are shot by tapping it.
    pub const TRIGGER_THRESHOLD: f32 = 0.35;
    /// What version 1 of the settings file had for the two above.
    const STICK_DEADZONE_V1: f32 = 0.15;
    const TRIGGER_THRESHOLD_V1: f32 = 0.5;
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            pointer_source: PointerSource::Auto,
            right_stick: RightStick::Pointer,
            prompts: PromptStyle::Auto,
            pointer_sensitivity: 1.0,
            stick_deadzone: Self::STICK_DEADZONE,
            pointer_deadzone: Self::STICK_DEADZONE,
            trigger_threshold: Self::TRIGGER_THRESHOLD,
            invert_pointer: false,
            motion_pointer: true,
            motion_speed: 1.0,
            touchpad_pointer: true,
            motion_shake: true,
            motion_tilt: true,
            rumble: true,
            rumble_strength: 1.0,
            pad_speaker: true,
            co_star: CoStar::Off,
            wii_remote: false,
            wii_remote_speaker: false,
            wii_remote_sensitivity: 1.0,
            sensor_bar: SensorBar::Below,
            touch_controls: TouchControls::Auto,
            touch_size: 1.0,
            touch_opacity: 0.6,
            keyboard: bindings::default_keyboard(),
            gamepad: bindings::default_gamepad(),
            fast_forward_key: Bound(Some(InputBind::Key(Key::Backquote))),
            // The left stick's click, which no action has: held on its own (pressed with the
            // right one it opens the settings menu instead).
            fast_forward_button: Bound(Some(GamepadBind::Button(PadButton::LeftThumb))),
        }
    }
}

impl InputSettings {
    fn sanitize(&mut self) {
        let fix = |v: f32, lo: f32, hi: f32, default: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                default
            }
        };
        self.pointer_sensitivity = fix(self.pointer_sensitivity, 0.1, 5.0, 1.0);
        self.stick_deadzone = fix(self.stick_deadzone, 0.0, 0.9, Self::STICK_DEADZONE);
        self.pointer_deadzone = fix(self.pointer_deadzone, 0.0, 0.9, Self::STICK_DEADZONE);
        self.trigger_threshold = fix(self.trigger_threshold, 0.05, 0.95, Self::TRIGGER_THRESHOLD);
        self.rumble_strength = fix(self.rumble_strength, 0.1, 1.0, 1.0);
        self.motion_speed = fix(self.motion_speed, 0.25, 4.0, 1.0);
        self.wii_remote_sensitivity = fix(self.wii_remote_sensitivity, 0.5, 2.0, 1.0);
        self.touch_size = fix(self.touch_size, 0.6, 1.6, 1.0);
        self.touch_opacity = fix(self.touch_opacity, 0.2, 1.0, 0.6);
        self.keep_fast_forward_apart();
    }

    /// One input does one thing: a fast-forward input that an action has as well (a file from
    /// before fast-forward, whose player had bound its default key; a page put back to its
    /// defaults) is given up, and the action keeps it.
    pub fn keep_fast_forward_apart(&mut self) {
        if self.fast_forward_key.0.is_some_and(|key| self.keyboard.user_of(key).is_some()) {
            self.fast_forward_key.0 = None;
        }
        if self.fast_forward_button.0.is_some_and(|button| self.gamepad.user_of(button).is_some()) {
            self.fast_forward_button.0 = None;
        }
    }

    /// Brings a version 5 file's gamepad layout up to date: − on View was the default until
    /// version 6, a second pause button beside + on Menu. View, freed, opens the port's menu.
    /// A − the player put elsewhere stays, and so does one on View where nothing is + (it is
    /// then the only pause button they have).
    fn from_version_5(&mut self) {
        if self.gamepad.get(Action::Minus) == Some(GamepadBind::Button(PadButton::Select)) && self.gamepad.shown(Action::Plus).is_some() {
            self.gamepad.set(Action::Minus, None);
        }
    }

    /// Brings what a version 1 file held up to date. Whatever still has version 1's default
    /// takes today's: a layout that was never changed, the pointer on the mouse (the automatic
    /// pointer follows the mouse too), the dead zones and the trigger threshold. Everything the
    /// player changed stays; a changed layout keeps its bindings and gains only the alternates
    /// whose inputs it left free (see [`Bindings`]'s reading).
    fn from_version_1(&mut self) {
        if self.pointer_source == PointerSource::Mouse {
            self.pointer_source = PointerSource::Auto;
        }
        if self.keyboard.same_mains(&bindings::keyboard_v1()) {
            self.keyboard = bindings::default_keyboard();
        }
        if self.gamepad.same_mains(&bindings::gamepad_v1()) {
            self.gamepad = bindings::default_gamepad();
        }
        let was = |v: f32, old: f32| (v - old).abs() < 1e-4;
        if was(self.stick_deadzone, Self::STICK_DEADZONE_V1) {
            self.stick_deadzone = Self::STICK_DEADZONE;
        }
        if was(self.pointer_deadzone, Self::STICK_DEADZONE_V1) {
            self.pointer_deadzone = Self::STICK_DEADZONE;
        }
        if was(self.trigger_threshold, Self::TRIGGER_THRESHOLD_V1) {
            self.trigger_threshold = Self::TRIGGER_THRESHOLD;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// VR
// ---------------------------------------------------------------------------------------------

/// The place the screen stands in, in VR: a world of the game, or Starship Mario.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum VrTheme {
    World1,
    World2,
    World3,
    World4,
    World5,
    World6,
    WorldS,
    /// The deck of Starship Mario: the room a new settings file starts with.
    #[default]
    Starship,
}

impl VrTheme {
    pub const ALL: [Self; 8] =
        [Self::World1, Self::World2, Self::World3, Self::World4, Self::World5, Self::World6, Self::WorldS, Self::Starship];

    pub fn label(self) -> &'static str {
        match self {
            Self::World1 => "World 1",
            Self::World2 => "World 2",
            Self::World3 => "World 3",
            Self::World4 => "World 4",
            Self::World5 => "World 5",
            Self::World6 => "World 6",
            Self::WorldS => "World S",
            Self::Starship => "Starship Mario",
        }
    }

    /// The word in the settings file.
    pub fn name(self) -> &'static str {
        match self {
            Self::World1 => "world1",
            Self::World2 => "world2",
            Self::World3 => "world3",
            Self::World4 => "world4",
            Self::World5 => "world5",
            Self::World6 => "world6",
            Self::WorldS => "world_s",
            Self::Starship => "starship",
        }
    }

    /// The game's world map it is, 1 to 7, or `None` for Starship Mario.
    pub fn world(self) -> Option<u8> {
        match self {
            Self::Starship => None,
            other => Some(Self::ALL.iter().position(|t| *t == other).unwrap_or(0) as u8 + 1),
        }
    }
}

impl From<String> for VrTheme {
    /// A word this does not know reads as Starship Mario.
    fn from(name: String) -> Self {
        Self::ALL.into_iter().find(|t| t.name().eq_ignore_ascii_case(name.trim())).unwrap_or_default()
    }
}

impl From<VrTheme> for String {
    fn from(theme: VrTheme) -> String {
        theme.name().into()
    }
}

/// How the game is seen in VR: on a screen in a room of its own (the theater); all round you from
/// the game's own camera, which your head looks round in (immersive); or all round you from
/// Mario's own eyes (full dive, shown as First person; `full_dive` in the settings file).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum VrView {
    #[default]
    Theater,
    Immersive,
    FullDive,
}

impl VrView {
    pub const ALL: [Self; 3] = [Self::Theater, Self::Immersive, Self::FullDive];

    /// The game's world all round the player (immersive or full dive), not the theater.
    pub fn all_round(self) -> bool {
        self != Self::Theater
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Theater => "Theater",
            Self::Immersive => "Immersive",
            Self::FullDive => "First person",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Theater => "theater",
            Self::Immersive => "immersive",
            Self::FullDive => "full_dive",
        }
    }
}

impl From<String> for VrView {
    fn from(name: String) -> Self {
        Self::ALL.into_iter().find(|v| v.name().eq_ignore_ascii_case(name.trim())).unwrap_or_default()
    }
}

impl From<VrView> for String {
    fn from(view: VrView) -> String {
        view.name().into()
    }
}

/// Which VR server's runtime is tried first. Auto tries the system's active runtime first, then
/// the runtimes of the servers that are running; a server chosen here is tried before both. One
/// that is not running, or whose runtime finds no headset, gives way to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum VrServer {
    #[default]
    Auto,
    WiVRn,
    Monado,
    SteamVr,
    VirtualDesktop,
    MetaLink,
}

impl VrServer {
    pub const ALL: [Self; 6] = [Self::Auto, Self::WiVRn, Self::Monado, Self::SteamVr, Self::VirtualDesktop, Self::MetaLink];

    /// The choices on this system: the servers that run on it.
    pub fn offered() -> &'static [Self] {
        if cfg!(windows) {
            &[Self::Auto, Self::VirtualDesktop, Self::MetaLink, Self::SteamVr]
        } else {
            &[Self::Auto, Self::WiVRn, Self::Monado, Self::SteamVr]
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::WiVRn => "WiVRn",
            Self::Monado => "Monado",
            Self::SteamVr => "SteamVR / ALVR",
            Self::VirtualDesktop => "Virtual Desktop",
            Self::MetaLink => "Meta Link",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::WiVRn => "wivrn",
            Self::Monado => "monado",
            Self::SteamVr => "steamvr",
            Self::VirtualDesktop => "virtual_desktop",
            Self::MetaLink => "meta_link",
        }
    }
}

impl From<String> for VrServer {
    fn from(name: String) -> Self {
        Self::ALL.into_iter().find(|v| v.name().eq_ignore_ascii_case(name.trim())).unwrap_or_default()
    }
}

impl From<VrServer> for String {
    fn from(server: VrServer) -> String {
        server.name().into()
    }
}

/// How the screen curves round you, in VR.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ScreenCurve {
    Flat,
    #[default]
    Slight,
    Curved,
    Strong,
    /// Part of a circle round where you sit: every point of it is as far from you.
    AroundYou,
}

impl ScreenCurve {
    pub const ALL: [Self; 5] = [Self::Flat, Self::Slight, Self::Curved, Self::Strong, Self::AroundYou];

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::Slight => "Slight",
            Self::Curved => "Curved",
            Self::Strong => "Strong",
            Self::AroundYou => "Around you",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Slight => "slight",
            Self::Curved => "curved",
            Self::Strong => "strong",
            Self::AroundYou => "around_you",
        }
    }

    /// The radius of the circle the screen is part of, as a multiple of its distance; `None`
    /// for a flat screen.
    pub fn radius_per_distance(self) -> Option<f32> {
        match self {
            Self::Flat => None,
            Self::Slight => Some(4.0),
            Self::Curved => Some(2.0),
            Self::Strong => Some(1.0 / 0.7),
            Self::AroundYou => Some(1.0),
        }
    }

    /// The preset's place on the Curve slider (see [`VrSettings::curve_bend`]): its distance over
    /// its radius, 0 flat to 1 round you.
    pub fn bend(self) -> f32 {
        self.radius_per_distance().map_or(0.0, |k| 1.0 / k)
    }

    /// The preset a bend is, if it is one exactly (to [`BEND_SAME`]).
    pub fn of_bend(bend: f32) -> Option<Self> {
        Self::ALL.into_iter().find(|c| (c.bend() - bend).abs() < BEND_SAME)
    }

    /// The preset nearest a bend.
    pub fn nearest(bend: f32) -> Self {
        Self::ALL.into_iter().min_by(|a, b| (a.bend() - bend).abs().total_cmp(&(b.bend() - bend).abs())).unwrap_or_default()
    }
}

/// Two bends closer than this are the same (the slider moves by hundredths).
pub const BEND_SAME: f32 = 0.001;

/// The Curve slider's range: flat to round you.
pub const VR_CURVE_BEND: (f32, f32) = (0.0, 1.0);

impl From<String> for ScreenCurve {
    fn from(name: String) -> Self {
        Self::ALL.into_iter().find(|c| c.name().eq_ignore_ascii_case(name.trim())).unwrap_or_default()
    }
}

impl From<ScreenCurve> for String {
    fn from(curve: ScreenCurve) -> String {
        curve.name().into()
    }
}

/// Common per-eye resolutions, with headsets that use them, for a fixed size in VR.
pub const EYE_RESOLUTIONS: [(u32, u32, &str); 8] = [
    (1440, 1600, "Valve Index, HTC Vive Pro"),
    (1832, 1920, "Meta Quest 2, Quest 3S"),
    (2064, 2208, "Meta Quest 3"),
    (2160, 2160, "Pico 4, Steam Frame"),
    (2448, 2448, "HTC Vive Pro 2"),
    (2560, 2560, "Bigscreen Beyond 2"),
    (2880, 2720, "Varjo Aero"),
    (2880, 2880, "Pimax Crystal"),
];

/// The size, in pixels, each eye is drawn at in VR.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum EyeResolution {
    /// What the VR runtime recommends (SteamVR's resolution setting, or Meta Link's).
    #[default]
    Auto,
    Fixed { width: u32, height: u32 },
}

impl EyeResolution {
    /// The smallest and largest side a fixed size may have.
    pub const SIDE: (u32, u32) = (512, 8192);

    pub fn label(self) -> String {
        match self {
            Self::Auto => "Auto".into(),
            Self::Fixed { width, height } => format!("{width} × {height}"),
        }
    }
}

impl From<String> for EyeResolution {
    /// "auto", or a size such as "2064x2208"; anything else reads as auto.
    fn from(text: String) -> Self {
        let text = text.trim().to_ascii_lowercase();
        let size = text.split_once(['x', '×']).and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)));
        match size {
            Some((width, height)) => Self::Fixed { width, height },
            None => Self::Auto,
        }
    }
}

impl From<EyeResolution> for String {
    fn from(resolution: EyeResolution) -> String {
        match resolution {
            EyeResolution::Auto => "auto".into(),
            EyeResolution::Fixed { width, height } => format!("{width}x{height}"),
        }
    }
}

/// The named event the launcher's Recenter button sets, for the game running in VR to put the
/// screen in front of where the player is looking.
pub const VR_RECENTER_EVENT: &str = product::VR_RECENTER_EVENT;

/// Linux, in place of [`VR_RECENTER_EVENT`]: the file the game running in VR keeps, with its
/// process id, and the one the launcher's Recenter button makes beside it, which the game takes
/// away as it puts the screen in front of the player. Both are in the user's runtime folder
/// (`XDG_RUNTIME_DIR`), or the temporary folder with the user's name on them.
#[cfg(not(windows))]
pub fn vr_recenter_files() -> (PathBuf, PathBuf) {
    let (folder, user) = match std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => (PathBuf::from(dir), String::new()),
        None => (std::env::temp_dir(), format!("-{}", std::env::var("USER").unwrap_or_default())),
    };
    (folder.join(format!("{APP_DIR_NAME}-vr{user}")), folder.join(format!("{APP_DIR_NAME}-vr-recenter{user}")))
}

/// Screen widths and distances allowed in VR, in metres.
pub const VR_SCREEN_WIDTH: (f32, f32) = (1.0, 8.0);
/// The immersive panel's width and distance, in metres.
pub const VR_PANEL_WIDTH: (f32, f32) = (0.8, 6.0);
pub const VR_PANEL_DISTANCE: (f32, f32) = (0.5, 6.0);
/// Full dive's smooth turn, in degrees a second; and the snap turn's steps, in degrees.
pub const VR_TURN_SPEED: (f32, f32) = (30.0, 360.0);
/// Full dive's world size, a share of life size (see [`VrSettings::world_size`]).
pub const VR_WORLD_SIZE: (f32, f32) = (0.25, 1.0);
/// The game's units to a metre at life size: Mario (about 160 tall) as tall as a person.
pub const LIFE_SIZE_UNITS_PER_METRE: f32 = 100.0;
pub const VR_SNAP_ANGLES: [f32; 5] = [15.0, 30.0, 45.0, 60.0, 90.0];
pub const VR_SCREEN_DISTANCE: (f32, f32) = (0.6, 6.0);
/// The most of its circle a curved screen may go round, in radians (300°).
pub const VR_MAX_ARC: f32 = 300.0 * std::f32::consts::PI / 180.0;

/// The VR theater: the game on a big screen in one of its own places, seen in a headset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VrSettings {
    /// Play in a VR headset, through the OpenXR runtime, instead of on the monitor.
    pub enabled: bool,
    /// On a screen in a room, or all round you.
    pub view: VrView,
    pub theme: VrTheme,
    /// The screen's width, in metres. Its height keeps the game's 16:9.
    pub screen_width: f32,
    /// How far in front of you the middle of the screen is, in metres.
    pub screen_distance: f32,
    pub curve: ScreenCurve,
    /// How much the screen curves, 0 flat to 1 round you (the screen's distance over the
    /// radius of its circle): the Curve slider. `None` in a file from before the slider: the
    /// preset's own bend ([`ScreenCurve::bend`]). [`VrSettings::curve`] is kept as the
    /// nearest preset, for a build without the slider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve_bend: Option<f32>,
    pub eye_resolution: EyeResolution,
    /// The VR server whose runtime is tried first.
    pub server: VrServer,
    /// Immersive and full dive: the panel the game's interface is shown on, its width and how
    /// far in front of you, in metres.
    pub panel_width: f32,
    pub panel_distance: f32,
    /// Full dive: the right stick turns in steps of [`VrSettings::snap_angle`] instead of
    /// smoothly.
    pub snap_turn: bool,
    /// Full dive: how fast the right stick turns, pushed all the way, in degrees a second.
    pub turn_speed: f32,
    /// Full dive: each step of a snap turn, in degrees (one of [`VR_SNAP_ANGLES`]).
    pub snap_angle: f32,
    /// Full dive, in play: how far the view darkens in from its edges while the player turns or
    /// moves, 0 (never) to 1.
    pub vignette: f32,
    /// Full dive: a second player plays at the window, which shows the game's own camera (third
    /// person) rather than what the headset sees.
    pub two_players: bool,
    /// Full dive: how big the game's world is round the player, a share of life size (1: Mario
    /// as tall as a person). Smaller is calmer to move round in.
    pub world_size: f32,
    /// Immersive has its own scale so existing players keep the original view.
    pub immersive_world_size: f32,
    /// In Immersive the game camera can follow the headset while keeping its position.
    pub immersive_aim: bool,
    pub camera_follow: f32,
}

impl Default for VrSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            view: VrView::Theater,
            theme: VrTheme::Starship,
            screen_width: 4.0,
            screen_distance: 3.0,
            curve: ScreenCurve::Slight,
            curve_bend: None,
            eye_resolution: EyeResolution::Auto,
            server: VrServer::Auto,
            panel_width: 2.2,
            panel_distance: 2.0,
            snap_turn: true,
            turn_speed: 120.0,
            snap_angle: 30.0,
            vignette: 0.4,
            two_players: false,
            world_size: 0.8,
            immersive_world_size: 1.0,
            immersive_aim: false,
            camera_follow: 1.0,
        }
    }
}

impl VrSettings {
    /// The defaults, keeping whether VR is on and the server: what the VR page's reset gives.
    pub fn reset(&self) -> Self {
        Self { enabled: self.enabled, view: self.view, server: self.server, ..Self::default() }
    }

    /// The screen's height, in metres.
    pub fn screen_height(&self) -> f32 {
        self.screen_width / NATIVE_ASPECT
    }

    /// How much the screen curves, 0 flat to 1 round you: the Curve slider's value.
    pub fn bend(&self) -> f32 {
        self.curve_bend.unwrap_or_else(|| self.curve.bend())
    }

    /// Sets the Curve slider; the preset kept is the nearest.
    pub fn set_bend(&mut self, bend: f32) {
        let bend = bend.clamp(VR_CURVE_BEND.0, VR_CURVE_BEND.1);
        self.curve_bend = Some(bend);
        self.curve = ScreenCurve::nearest(bend);
    }

    /// Sets a preset: the slider goes to its exact bend.
    pub fn set_curve(&mut self, curve: ScreenCurve) {
        self.curve = curve;
        self.curve_bend = Some(curve.bend());
    }

    /// The radius of the circle the curved screen is part of, in metres (never so small that
    /// the screen goes more than [`VR_MAX_ARC`] round it), or `None` for a flat screen.
    pub fn curve_radius(&self) -> Option<f32> {
        let bend = self.bend();
        if bend < BEND_SAME {
            return None;
        }
        Some((self.screen_distance / bend).max(self.screen_width / VR_MAX_ARC))
    }

    /// How many degrees of your view the screen fills from side to side.
    pub fn degrees_wide(&self) -> f32 {
        let (w, d) = (self.screen_width, self.screen_distance);
        let half = match self.curve_radius() {
            None => (w / 2.0).atan2(d),
            Some(r) => {
                // The circle's centre is r behind the screen's middle; the edges are half the
                // arc round from it.
                let a = w / (2.0 * r);
                let behind = r - d;
                (r * a.sin()).atan2(r * a.cos() - behind)
            }
        };
        (2.0 * half).to_degrees()
    }

    /// World scale for the current view, shared by both eyes, the hands and the pointer.
    pub fn units_per_metre(&self) -> f32 {
        let size = match self.view {
            VrView::Theater => return LIFE_SIZE_UNITS_PER_METRE,
            VrView::Immersive => self.immersive_world_size,
            VrView::FullDive => self.world_size,
        };
        let size = if size.is_finite() { size.clamp(VR_WORLD_SIZE.0, VR_WORLD_SIZE.1) } else { 1.0 };
        LIFE_SIZE_UNITS_PER_METRE / size
    }

    fn sanitize(&mut self) {
        let fix = |v: f32, (lo, hi): (f32, f32), default: f32| if v.is_finite() { v.clamp(lo, hi) } else { default };
        let defaults = Self::default();
        self.screen_width = fix(self.screen_width, VR_SCREEN_WIDTH, defaults.screen_width);
        self.screen_distance = fix(self.screen_distance, VR_SCREEN_DISTANCE, defaults.screen_distance);
        self.curve_bend = self.curve_bend.map(|b| fix(b, VR_CURVE_BEND, self.curve.bend()));
        self.panel_width = fix(self.panel_width, VR_PANEL_WIDTH, defaults.panel_width);
        self.panel_distance = fix(self.panel_distance, VR_PANEL_DISTANCE, defaults.panel_distance);
        self.turn_speed = fix(self.turn_speed, VR_TURN_SPEED, defaults.turn_speed);
        self.vignette = fix(self.vignette, (0.0, 1.0), defaults.vignette);
        self.world_size = fix(self.world_size, VR_WORLD_SIZE, defaults.world_size);
        self.camera_follow = fix(self.camera_follow, (0.0, 1.0), defaults.camera_follow);
        self.immersive_world_size = fix(self.immersive_world_size, VR_WORLD_SIZE, defaults.immersive_world_size);
        if !VR_SNAP_ANGLES.contains(&self.snap_angle) {
            self.snap_angle = defaults.snap_angle;
        }
        if let EyeResolution::Fixed { width, height } = &mut self.eye_resolution {
            *width = (*width).clamp(EyeResolution::SIDE.0, EyeResolution::SIDE.1);
            *height = (*height).clamp(EyeResolution::SIDE.0, EyeResolution::SIDE.1);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Launcher
// ---------------------------------------------------------------------------------------------

/// Launcher-only preferences; the runtime ignores them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherSettings {
    /// Launcher background music muted.
    pub mute_music: bool,
    /// The game's music stream the launcher plays, as its path under the game's `files`
    /// folder (for example `AudioRes/Stream/SMG2_worldmap06_multi.ast`). Empty: the title
    /// screen's music.
    pub music_track: String,
    /// Move on through the game's tracks in a random order instead of repeating one.
    pub music_shuffle: bool,
    /// Android: draw the game with the device's own graphics driver, though the player has put
    /// another one in the app.
    pub system_driver: bool,
    /// Android: the player was told, before a first Play, that Qualcomm's own driver for an Adreno
    /// 7xx stops the game, and where to choose another.
    pub driver_note_shown: bool,
    /// The player's saved sets of mods, each by an id of its own (see [`Loadout`]). A table and
    /// not a list, so that one a version cannot read is left out by itself and costs none of the
    /// others. Not written while there are none.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "each_loadout")]
    pub loadouts: BTreeMap<String, Loadout>,
}

impl Default for LauncherSettings {
    fn default() -> Self {
        Self {
            mute_music: false,
            music_track: String::new(),
            music_shuffle: false,
            system_driver: false,
            driver_note_shown: false,
            loadouts: BTreeMap::new(),
        }
    }
}

/// A set of mods saved by name: the mod folders turned on, in their order (the first wins where
/// two replace the same file), to turn on again together.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loadout {
    pub name: String,
    /// Folders in [`Settings::mods_dir`], as [`GameSettings::mods`] has them.
    pub mods: Vec<String>,
}

/// The loadouts of a file, less any that cannot be read as one: each is read by itself.
fn each_loadout<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Loadout>, D::Error> {
    let table = BTreeMap::<String, toml::Value>::deserialize(d)?;
    Ok(table.into_iter().filter_map(|(id, value)| Some((id, value.try_into().ok()?))).collect())
}

// ---------------------------------------------------------------------------------------------
// Updates
// ---------------------------------------------------------------------------------------------

/// Which new versions the launcher offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateFollow {
    /// Every change the moment it lands on the project's main branch, for those who want each
    /// one. (Called `every_change` at first: files that say so still mean it.)
    #[serde(alias = "every_change")]
    Nightly,
    /// Only the numbered releases (`v1.2.3`). Last, as serde wants it so: also what any word the
    /// file has here that is not known reads as.
    #[default]
    #[serde(other)]
    Releases,
}

impl UpdateFollow {
    pub const ALL: [Self; 2] = [Self::Releases, Self::Nightly];

    pub fn label(self) -> &'static str {
        match self {
            Self::Releases => "Releases",
            Self::Nightly => "Nightly",
        }
    }
}

/// What the Host Co-op and Join Co-op pages were last left with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CoopSettings {
    /// The name the other players see.
    pub name: String,
    /// The host joined last: its room code, or its address and port.
    pub address: String,
    /// The port to host on.
    pub port: u16,
    /// How many may play together when hosting.
    pub players: u8,
    /// Whether a hosted game is on everyone's list of public games.
    pub public: bool,
    /// Whether a star one player gets counts for everyone.
    pub stars: CoopStars,
    /// What happens when two players touch.
    pub touching: CoopTouching,
    /// Whether the session is a Hide and Seek party, and what its rounds are played by.
    pub party: bool,
    pub party_hide_secs: u16,
    pub party_seek_secs: u16,
    pub party_next: CoopNext,
}

/// How long hiders hide and seekers seek, in seconds: the range, the step the page moves by, and the start.
pub const PARTY_HIDE_SECS: std::ops::RangeInclusive<u16> = 10..=120;
pub const PARTY_HIDE_STEP: u16 = 5;
pub const PARTY_HIDE_DEFAULT: u16 = 45;
pub const PARTY_SEEK_SECS: std::ops::RangeInclusive<u16> = 60..=900;
pub const PARTY_SEEK_STEP: u16 = 30;
pub const PARTY_SEEK_DEFAULT: u16 = 300;

impl Default for CoopSettings {
    fn default() -> Self {
        Self {
            name: String::new(),
            address: String::new(),
            port: product::NET_PORT,
            players: 4,
            public: false,
            stars: CoopStars::Shared,
            touching: CoopTouching::Bounce,
            party: false,
            party_hide_secs: PARTY_HIDE_DEFAULT,
            party_seek_secs: PARTY_SEEK_DEFAULT,
            party_next: CoopNext::Random,
        }
    }
}

/// Who seeks the next round of a party.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoopNext {
    #[default]
    Random,
    FirstCaught,
    LastFound,
}

impl CoopNext {
    pub const ALL: [Self; 3] = [Self::Random, Self::FirstCaught, Self::LastFound];

    pub fn label(self) -> &'static str {
        match self {
            Self::Random => "Random",
            Self::FirstCaught => "First caught",
            Self::LastFound => "Last hider",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Self::Random => "Anyone at random (not the same player twice in a row)",
            Self::FirstCaught => "The first hider caught last round",
            Self::LastFound => "The last hider found last round (the one who stayed free longest)",
        }
    }
}

/// Who a Power Star belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoopStars {
    /// One player gets a star and everyone gets it.
    #[default]
    Shared,
    /// Only the player who grabs a star gets it, and each has a world of their own.
    Race,
}

impl CoopStars {
    pub const ALL: [Self; 2] = [Self::Shared, Self::Race];

    pub fn label(self) -> &'static str {
        match self {
            Self::Shared => "Shared",
            Self::Race => "Race",
        }
    }
}

/// What two players touching do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoopTouching {
    /// They pass through each other.
    Off,
    /// Jumping on a friend's head bounces higher.
    #[default]
    Bounce,
    /// Bouncing, and spins and ground pounds knock friends away.
    Push,
}

impl CoopTouching {
    pub const ALL: [Self; 3] = [Self::Off, Self::Bounce, Self::Push];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Bounce => "Bounce",
            Self::Push => "Push",
        }
    }
}

/// Keeping the launcher and the game up to date from the project's GitHub page. Nothing about
/// the player is ever sent: the launcher only asks which versions exist.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Look for a new version each time the launcher starts.
    pub check_at_start: bool,
    /// Install a new version as soon as one is found, instead of waiting to be asked.
    pub install_by_itself: bool,
    /// Which new versions count.
    pub follow: UpdateFollow,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            check_at_start: true,
            install_by_itself: true,
            follow: UpdateFollow::Releases,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_in_an_app_bundle_is_told_from_one_beside_it() {
        let bundle = Path::new("/Applications/FaceShip.app");
        assert_eq!(app_bundle(&bundle.join("Contents/MacOS/sb4-game")), Some(bundle));
        assert_eq!(app_bundle(Path::new("/code/target/release/FaceShip.app/Contents/MacOS/sb4-launcher")), Some(Path::new("/code/target/release/FaceShip.app")));
        // Beside the bundle, in a folder that only looks like one, or too near the root.
        assert_eq!(app_bundle(Path::new("/code/target/release/sb4-game")), None);
        assert_eq!(app_bundle(Path::new("/Applications/FaceShip.app/Contents/Resources/sb4-game")), None);
        assert_eq!(app_bundle(Path::new("/Applications/FaceShip/Contents/MacOS/sb4-game")), None);
        assert_eq!(app_bundle(Path::new("/sb4-game")), None);
    }

    #[test]
    fn vsync_reads_the_old_switch_and_the_three_choices() {
        let vsync = |text: &str| Settings::from_toml(&format!("[graphics]\nvsync = {text}\n")).unwrap().graphics.vsync;
        // Files from before there were three choices.
        assert_eq!(vsync("true"), Vsync::On);
        assert_eq!(vsync("false"), Vsync::Off);
        assert_eq!(vsync("\"on\""), Vsync::On);
        assert_eq!(vsync("\"half\""), Vsync::Half);
        assert_eq!(vsync("\"off\""), Vsync::Off);
        assert_eq!(vsync("\"sometimes\""), Vsync::Off, "an unknown word is off");
        assert_eq!(Settings::from_toml("").unwrap().graphics.vsync, Vsync::Off);
        // Written as a word, and read back as it was.
        let mut s = Settings::default();
        s.graphics.vsync = Vsync::Half;
        let text = s.to_toml().unwrap();
        assert!(text.contains("vsync = \"half\""), "{text}");
        assert_eq!(Settings::from_toml(&text).unwrap().graphics.vsync, Vsync::Half);
        assert_eq!((Vsync::Off.refreshes(), Vsync::On.refreshes(), Vsync::Half.refreshes()), (None, Some(1), Some(2)));
    }

    #[test]
    fn the_colour_depth_is_a_word_or_a_number() {
        let depth = |text: &str| Settings::from_toml(&format!("[display]\ncolor_depth = {text}\n")).unwrap().display.color_depth;
        assert_eq!(depth("\"10\""), ColorDepth::Ten);
        assert_eq!(depth("10"), ColorDepth::Ten);
        assert_eq!(depth("\"8\""), ColorDepth::Eight);
        assert_eq!(depth("8"), ColorDepth::Eight);
        assert_eq!(depth("12"), ColorDepth::Eight);
        assert_eq!(Settings::default().display.color_depth, ColorDepth::Eight);
        let mut s = Settings::default();
        s.display.color_depth = ColorDepth::Ten;
        assert_eq!(Settings::from_toml(&s.to_toml().unwrap()).unwrap().display.color_depth, ColorDepth::Ten);
    }

    #[test]
    fn hdr_settings_are_kept_in_range_and_automatic_paper_white_follows_the_system() {
        let s = Settings::from_toml(
            "version = 3\n[display]\nhdr = true\nhdr_paper_white = 20\nhdr_peak = 90000\nhdr_midpoint = 5000\nhdr_highlights = 900\nhdr_saturation = 101\nhdr_black_level = -400\nhdr_glow = 5\n",
        )
        .unwrap();
        let d = &s.display;
        assert!(d.hdr);
        assert_eq!((d.hdr_paper_white, d.hdr_peak, d.hdr_black_level, d.hdr_glow), (HDR_PAPER_WHITE.0, HDR_PEAK.1, HDR_BLACK_LEVEL.0, HDR_GLOW.0));
        assert_eq!((d.hdr_midpoint, d.hdr_highlights, d.hdr_saturation), (HDR_MIDPOINT.1, HDR_HIGHLIGHTS.1, HDR_SATURATION.1));
        // 0 is "automatic", and stays so: as bright as the system shows SDR, where it says, and
        // the screen's own peak.
        let auto = DisplaySettings::default();
        assert_eq!((auto.hdr, auto.hdr_paper_white, auto.hdr_peak, auto.hdr_signal), (false, 0, 0, HdrSignal::Hdr10));
        assert_eq!(auto.paper_white(Some(480.0)), 480.0);
        assert_eq!(auto.paper_white(None), HDR_REFERENCE_WHITE);
        assert_eq!(auto.paper_white(Some(f32::NAN)), HDR_REFERENCE_WHITE);
        assert_eq!(auto.paper_white(Some(5000.0)), HDR_PAPER_WHITE.1 as f32);
        assert_eq!(auto.max_brightness(Some(1000.0)), 1000.0);
        assert_eq!(auto.max_brightness(Some(329.2)), 329.2);
        assert_eq!(auto.max_brightness(None), HDR_PEAK_UNKNOWN);
        assert_eq!(auto.max_brightness(Some(f32::INFINITY)), HDR_PEAK_UNKNOWN);
        assert_eq!(auto.max_brightness(Some(50_000.0)), HDR_PEAK.1 as f32);
        assert_eq!(auto.hdr_tone(HDR_REFERENCE_WHITE), (1.0, 0.4, 0.0));
        // The automatic midpoint puts the world's white at paper white.
        assert_eq!(auto.hdr_midpoint, 0);
        assert_eq!(auto.midpoint(480.0) * HDR_REFERENCE_WHITE, 480.0);
        assert_eq!(auto.midpoint(f32::NAN), 1.0);
        assert_eq!(DisplaySettings { hdr_midpoint: 200, ..DisplaySettings::default() }.midpoint(480.0), 2.0);
        let set = DisplaySettings { hdr_paper_white: 250, hdr_peak: 600, ..DisplaySettings::default() };
        assert_eq!((set.paper_white(Some(480.0)), set.max_brightness(Some(1000.0))), (250.0, 600.0));
        // A word for the signal this version does not know is HDR10.
        assert_eq!(Settings::from_toml("[display]\nhdr_signal = \"hdr12\"\n").unwrap().display.hdr_signal, HdrSignal::Hdr10);
        assert_eq!(Settings::from_toml("[display]\nhdr_signal = \"scrgb\"\n").unwrap().display.hdr_signal, HdrSignal::ScRgb);
    }

    #[test]
    fn a_version_2_files_max_brightness_of_1000_becomes_automatic() {
        // Version 2 wrote 1000 for everyone; another number was chosen, and stays.
        let d = Settings::from_toml("version = 2\n[display]\nhdr_peak = 1000\n").unwrap().display;
        assert_eq!(d.hdr_peak, 0);
        let d = Settings::from_toml("version = 2\n[display]\nhdr_peak = 600\n").unwrap().display;
        assert_eq!(d.hdr_peak, 600);
        // From this version on, 1000 is a choice.
        let d = Settings::from_toml("version = 3\n[display]\nhdr_peak = 1000\n").unwrap().display;
        assert_eq!(d.hdr_peak, 1000);
        // A file without HDR settings gets the new ones' defaults.
        let d = Settings::from_toml("version = 2\n[display]\nwidth = 1280\n").unwrap().display;
        assert_eq!((d.hdr_peak, d.hdr_midpoint, d.hdr_highlights, d.hdr_saturation), (0, 0, 40, 0));
    }

    #[test]
    fn a_version_3_files_midpoint_of_1_becomes_automatic() {
        // Version 3 wrote 100 for everyone; another number was chosen, and stays.
        let d = Settings::from_toml("version = 3\n[display]\nhdr_midpoint = 100\n").unwrap().display;
        assert_eq!(d.hdr_midpoint, 0);
        let d = Settings::from_toml("version = 3\n[display]\nhdr_midpoint = 200\n").unwrap().display;
        assert_eq!(d.hdr_midpoint, 200);
        // From this version on, 100 is a choice, and 0 stays automatic.
        let d = Settings::from_toml("version = 4\n[display]\nhdr_midpoint = 100\n").unwrap().display;
        assert_eq!(d.hdr_midpoint, 100);
        let d = Settings::from_toml("version = 4\n[display]\nhdr_midpoint = 0\n").unwrap().display;
        assert_eq!(d.hdr_midpoint, 0);
    }

    #[test]
    fn a_version_5_files_minus_on_view_frees_view_for_the_menu() {
        let minus = |text: &str| Settings::from_toml(text).unwrap().input.gamepad.get(Action::Minus);
        assert_eq!(minus("version = 5\n[input.gamepad]\nminus = \"Button:Select\"\n"), None);
        // Put elsewhere by the player, it stays; and from version 6 on, View is a choice.
        let north = Some(GamepadBind::Button(PadButton::North));
        assert_eq!(minus("version = 5\n[input.gamepad]\nminus = \"Button:North\"\n"), north);
        let view = Some(GamepadBind::Button(PadButton::Select));
        assert_eq!(minus("version = 6\n[input.gamepad]\nminus = \"Button:Select\"\n"), view);
        // With nothing on +, it is the only pause button there is, and stays.
        assert_eq!(minus("version = 5\n[input.gamepad]\nplus = \"\"\nminus = \"Button:Select\"\n"), view);
        // The default leaves it free.
        assert_eq!(Settings::default().input.gamepad.get(Action::Minus), None);
    }

    #[test]
    fn presets_are_the_settings_they_set() {
        // A new settings file is the Quality preset, but on a phone or a Mac draws less than any.
        let mut g = GraphicsSettings::default();
        let less = cfg!(any(target_os = "android", target_os = "macos"));
        assert_eq!(Preset::of(&g), (!less).then_some(Preset::Quality));
        g.path_tracing = true;
        g.side_by_side = true;
        g.sharpening = 55;
        Preset::LowPower.apply(&mut g);
        assert_eq!(g.internal_resolution, InternalResolution::P720);
        assert_eq!((g.msaa, g.anisotropy, g.framerate_custom), (1, 1, 60));
        assert!(!g.path_tracing && !g.frame_interpolation && !g.side_by_side && !g.hd_textures);
        Preset::Performance.apply(&mut g);
        assert_eq!(g.framerate_cap, FramerateCap::default());
        assert!(g.frame_interpolation);
        Preset::LowPower.apply(&mut g);
        g.path_tracing = true;
        assert_eq!(Preset::of(&g), None);
        for preset in Preset::ALL {
            preset.apply(&mut g);
            assert_eq!(Preset::of(&g), Some(preset));
        }
        // Anything else is no preset; what a preset does not set does not matter.
        g.msaa = 2;
        assert_eq!(Preset::of(&g), None);
        Preset::Performance.apply(&mut g);
        g.vsync = Vsync::Half;
        g.sharpening = 40;
        assert_eq!(Preset::of(&g), Some(Preset::Performance));
        assert_eq!((g.msaa, g.hd_textures), (1, false));
        // The window's size once over is the window's size.
        Preset::Quality.apply(&mut g);
        g.internal_resolution = InternalResolution::Scale;
        g.internal_scale = 1.0;
        assert_eq!(Preset::of(&g), Some(Preset::Quality));
        g.internal_scale = 1.5;
        assert_eq!(Preset::of(&g), None);
    }

    #[test]
    fn an_upscaler_and_its_quality_round_trip_and_unknown_words_read_as_off() {
        let read = |text: &str| Settings::from_toml(&format!("[graphics]\n{text}\n")).unwrap().graphics;
        assert_eq!(read("").upscaler, Upscaler::Off, "a file from before there were upscalers");
        assert_eq!(read("").upscale_quality, UpscaleQuality::Quality);
        assert_eq!(read("upscaler = \"fsr\"").upscaler, Upscaler::Fsr);
        assert_eq!(read("upscaler = \"fsr4\"").upscaler, Upscaler::Fsr4);
        assert_eq!(read("upscaler = \"dlss\"").upscaler, Upscaler::Dlss);
        assert_eq!(read("upscaler = \"temporal\"").upscaler, Upscaler::Fsr, "the built-in one some versions had");
        assert_eq!(read("upscaler = \"metalfx\"").upscaler, Upscaler::MetalFx);
        assert_eq!(read("upscaler = \"pssr\"").upscaler, Upscaler::Off, "one there is no kit for");
        assert_eq!(read("upscale_quality = \"ultra_performance\"").upscale_quality, UpscaleQuality::UltraPerformance);
        assert_eq!(read("upscale_quality = \"best\"").upscale_quality, UpscaleQuality::Quality);
        for (upscaler, quality) in Upscaler::ALL.into_iter().zip(UpscaleQuality::ALL.into_iter().cycle()) {
            let mut s = Settings::default();
            (s.graphics.upscaler, s.graphics.upscale_quality) = (upscaler, quality);
            let back = Settings::from_toml(&s.to_toml().unwrap()).unwrap().graphics;
            assert_eq!((back.upscaler, back.upscale_quality), (upscaler, quality));
        }
        assert!(UpscaleQuality::ALL[..5].windows(2).all(|w| w[0].ratio() < w[1].ratio()), "listed from the finest");
        assert_eq!(UpscaleQuality::ALL.last(), Some(&UpscaleQuality::Custom), "then Custom");
        assert_eq!(read("upscale_quality = \"custom\"").upscale_quality, UpscaleQuality::Custom);
    }

    #[test]
    fn a_custom_upscale_is_its_own_share_within_the_upscalers_range() {
        assert_eq!(upscale_ratio(UpscaleQuality::Quality, 0.5), 1.5, "a preset's own");
        assert_eq!(upscale_ratio(UpscaleQuality::Custom, 0.5), 2.0);
        assert_eq!(upscale_ratio(UpscaleQuality::Custom, 1.0), 1.0);
        assert_eq!(upscale_ratio(UpscaleQuality::Custom, 0.1), MAX_UPSCALE_RATIO, "at most a third");
        assert_eq!(upscale_ratio(UpscaleQuality::Custom, 2.0), 1.0, "at least the window's size");
        let read = |text: &str| Settings::from_toml(&format!("[graphics]\nupscale_scale = {text}\n")).unwrap().graphics.upscale_scale;
        assert_eq!(read("0.1"), 1.0 / MAX_UPSCALE_RATIO);
        assert_eq!(read("5.0"), 1.0);
        assert_eq!(Settings::default().graphics.upscale_scale, 2.0 / 3.0);
    }

    #[test]
    fn frame_generation_round_trips_and_goes_with_its_makers_upscalers() {
        let read = |text: &str| Settings::from_toml(&format!("[graphics]\n{text}\n")).unwrap().graphics;
        assert_eq!(read("").frame_generation, FrameGeneration::Off, "a file from before there was frame generation");
        assert_eq!(read("frame_generation = \"fsr\"").frame_generation, FrameGeneration::Fsr);
        assert_eq!(read("frame_generation = \"dlss\"").frame_generation, FrameGeneration::Dlss);
        assert_eq!(read("frame_generation = \"xess\"").frame_generation, FrameGeneration::Off, "one there is no Vulkan kit for");
        for generation in FrameGeneration::ALL {
            let mut s = Settings::default();
            s.graphics.frame_generation = generation;
            assert_eq!(Settings::from_toml(&s.to_toml().unwrap()).unwrap().graphics.frame_generation, generation);
        }
        use FrameGeneration as G;
        use Upscaler as U;
        assert!(U::ALL.iter().all(|&u| G::Off.works_with(u)));
        assert_eq!(U::ALL.map(|u| G::Fsr.works_with(u)), [false, true, true, true, false, false], "FSR's with both FSRs and XeSS");
        assert_eq!(U::ALL.map(|u| G::Dlss.works_with(u)), [false, false, false, false, true, false], "DLSS's with DLSS");
    }

    #[test]
    fn the_speakers_round_trip_and_an_old_file_is_stereo() {
        let read = |text: &str| Settings::from_toml(&format!("[audio]\n{text}\n")).unwrap().audio;
        assert_eq!(read("").speakers, Speakers::Stereo, "a file from before there was surround");
        assert_eq!(read("speakers = \"surround\"").speakers, Speakers::Surround);
        assert_eq!(read("speakers = \"pro_logic_ii\"").speakers, Speakers::ProLogic);
        assert_eq!(read("speakers = \"quadraphonic\"").speakers, Speakers::Stereo);
        for speakers in Speakers::ALL {
            let mut s = Settings::default();
            s.audio.speakers = speakers;
            assert_eq!(Settings::from_toml(&s.to_toml().unwrap()).unwrap().audio.speakers, speakers);
        }
    }

    #[test]
    fn the_internal_resolution_is_a_multiple_or_a_number_of_lines() {
        let mut g = GraphicsSettings { internal_scale: 2.5, ..GraphicsSettings::default() };
        assert_eq!(g.internal(), (2.5, None), "a file from before there was a choice");
        g.internal_resolution = InternalResolution::Auto;
        assert_eq!(g.internal(), (1.0, None));
        g.internal_resolution = InternalResolution::P1440;
        assert_eq!(g.internal(), (1.0, Some(1440)));
        let read = |text: &str| Settings::from_toml(&format!("[graphics]\ninternal_resolution = \"{text}\"\n")).unwrap().graphics.internal_resolution;
        assert_eq!(read("2160p"), InternalResolution::P2160);
        assert_eq!(read("auto"), InternalResolution::Auto);
        assert_eq!(read("scale"), InternalResolution::Scale);
        assert_eq!(read("999p"), InternalResolution::Scale, "an unknown size is the multiple");
        for size in InternalResolution::ALL {
            let mut s = Settings::default();
            s.graphics.internal_resolution = size;
            assert_eq!(Settings::from_toml(&s.to_toml().unwrap()).unwrap().graphics.internal_resolution, size);
        }
    }

    #[test]
    fn the_picture_options_load_and_are_kept_in_range() {
        // A file from when FXAA and SMAA were offered (`post_aa`) still loads, the word left out.
        let s = Settings::from_toml("[graphics]\npost_aa = \"smaa\"\nmsaa = 4\nsharpening = 250\ngpu = \"Some Card\"\n[display]\naspect_ratio = \"4:3\"\n").unwrap();
        assert_eq!((s.graphics.msaa, s.graphics.sharpening, s.graphics.gpu.as_str()), (4, 100, "Some Card"));
        assert!(!s.to_toml().unwrap().contains("post_aa"), "and is not written again");
        assert!((s.display.aspect(1920, 1080) - 4.0 / 3.0).abs() < 1e-6);
        let s = Settings::from_toml("[graphics]\npost_aa = \"fxaa\"\n[display]\naspect_ratio = \"16:10\"\n").unwrap();
        assert!((s.display.aspect(1920, 1080) - 1.6).abs() < 1e-6);
        let d = GraphicsSettings::default();
        assert_eq!((d.sharpening, d.gpu.as_str()), (0, ""));
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sb4-settings-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("nested").join(SETTINGS_FILE_NAME)
    }

    #[test]
    fn a_file_that_opens_or_is_not_there_is_not_held() {
        let path = temp_file("held");
        assert!(Settings::held(&path).is_none(), "there is none yet");
        Settings::default().save_to(&path).unwrap();
        assert!(Settings::held(&path).is_none());
        std::fs::write(&path, "not settings at all").unwrap();
        assert!(Settings::held(&path).is_none(), "what is in it is another matter");
        // Held by a program that shares it with nobody, as some virus scanners and backups do.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let holder = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
            assert!(Settings::held(&path).is_some());
            drop(holder);
            assert!(Settings::held(&path).is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_settings_stays_a_link() {
        let path = temp_file("link");
        let kept = path.with_file_name("kept-elsewhere.toml");
        Settings::default().save_to(&kept).unwrap();
        std::os::unix::fs::symlink(&kept, &path).unwrap();
        let mut changed = Settings::default();
        changed.audio.master_volume = 0.25;
        changed.save_to(&path).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert_eq!(Settings::load_from(&kept).unwrap().audio.master_volume, 0.25);
    }

    fn customized() -> Settings {
        let mut s = Settings::default();
        s.game.disc_image = Some(PathBuf::from(r"D:\Games\My Disc\game.wbfs"));
        s.game.common_key = Some(PathBuf::from(r"D:\Games\keys\common-key.bin"));
        s.game.extracted_dir = Some(PathBuf::from(r"D:\Games\extracted"));
        s.display.window_mode = WindowMode::Fullscreen;
        s.display.width = 5120;
        s.display.height = 1440;
        s.display.refresh_rate = 240;
        s.display.monitor = 1;
        s.display.monitor_name = r"\\.\DISPLAY2".into();
        s.display.aspect_ratio = AspectRatio::Custom;
        s.display.custom_aspect_width = 48.0;
        s.display.custom_aspect_height = 9.0;
        s.display.hud = HudPlacement::Edges;
        s.graphics.framerate_cap = FramerateCap::Custom;
        s.graphics.framerate_custom = 240;
        s.graphics.vsync = Vsync::On;
        s.graphics.internal_scale = 2.5;
        s.graphics.msaa = 8;
        s.graphics.anisotropy = 4;
        s.graphics.texture_filter = TextureFilter::Linear;
        s.graphics.hd_textures = false;
        s.graphics.texture_pack = true;
        s.graphics.texture_pack_folder = Some(PathBuf::from(r"D:\Games\Packs\SB4E01"));
        s.graphics.dump_textures = true;
        s.graphics.frame_interpolation = false;
        s.graphics.performance_overlay = PerformanceOverlay::Dev;
        s.audio.master_volume = 0.5;
        s.audio.music_volume = 0.25;
        s.audio.effects_volume = 0.75;
        s.audio.output_device = "Speakers (USB Audio)".into();
        s.input.pointer_source = PointerSource::RightStick;
        s.input.pointer_sensitivity = 2.0;
        s.input.stick_deadzone = 0.3;
        s.input.pointer_deadzone = 0.05;
        s.input.trigger_threshold = 0.7;
        s.input.prompts = PromptStyle::PlayStation;
        s.input.keyboard.assign(Action::A, InputBind::Key(Key::Enter));
        s.input.keyboard.set(Action::Shake, None);
        s.input.keyboard.assign(Action::Minus, InputBind::Mouse(MouseButton::Extra2));
        s.input.keyboard.assign_slot(Action::Z, Slot::Alt, InputBind::Key(Key::KeyV));
        s.input.gamepad.assign(Action::Shake, GamepadBind::Axis(PadAxis::RightZ, AxisDirection::Positive));
        s.input.gamepad.set(Action::C, None);
        s.vr.enabled = true;
        s.vr.theme = VrTheme::WorldS;
        s.vr.screen_width = 6.5;
        s.vr.screen_distance = 1.25;
        s.vr.curve = ScreenCurve::AroundYou;
        s.vr.eye_resolution = EyeResolution::Fixed { width: 2064, height: 2208 };
        s.launcher.mute_music = true;
        s.launcher.music_track = "AudioRes/Stream/SMG2_galaxy07_strm.ast".into();
        s.launcher.music_shuffle = true;
        s
    }

    #[test]
    fn rumble_is_on_at_full_strength_unless_the_file_says_otherwise() {
        let s = Settings::from_toml("").unwrap();
        assert_eq!((s.input.rumble, s.input.rumble_strength, s.input.invert_pointer), (true, 1.0, false));
        let s = Settings::from_toml("[input]\nrumble = false\nrumble_strength = 0.4\ninvert_pointer = true\n").unwrap();
        assert_eq!((s.input.rumble, s.input.rumble_strength, s.input.invert_pointer), (false, 0.4, true));
        // A strength out of range is brought into it; one that is no number is the default.
        for (text, strength) in [("7.0", 1.0), ("0.0", 0.1), ("-3.0", 0.1), ("nan", 1.0)] {
            let s = Settings::from_toml(&format!("[input]\nrumble_strength = {text}\n")).unwrap();
            assert_eq!(s.input.rumble_strength, strength, "{text}");
        }
    }

    #[test]
    fn a_gamepad_points_and_shakes_by_motion_unless_the_file_says_otherwise() {
        let s = Settings::from_toml("").unwrap();
        let i = &s.input;
        assert_eq!((i.motion_pointer, i.motion_speed, i.touchpad_pointer, i.motion_shake, i.motion_tilt), (true, 1.0, true, true, true));
        let s = Settings::from_toml("[input]\nmotion_pointer = false\nmotion_speed = 2.5\ntouchpad_pointer = false\nmotion_shake = false\nmotion_tilt = false\n").unwrap();
        let i = &s.input;
        assert_eq!((i.motion_pointer, i.motion_speed, i.touchpad_pointer, i.motion_shake, i.motion_tilt), (false, 2.5, false, false, false));
        for (text, speed) in [("9.0", 4.0), ("0.0", 0.25), ("nan", 1.0)] {
            let s = Settings::from_toml(&format!("[input]\nmotion_speed = {text}\n")).unwrap();
            assert_eq!(s.input.motion_speed, speed, "{text}");
        }
    }

    #[test]
    fn the_consoles_line_blending_is_off_unless_the_file_turns_it_on() {
        assert!(!Settings::default().graphics.console_line_blend);
        let s = Settings::from_toml("[graphics]\nconsole_line_blend = true\n").unwrap();
        assert!(s.graphics.console_line_blend);
    }

    #[test]
    fn a_real_wii_remote_is_read_only_when_the_file_says_so() {
        let i = Settings::default().input;
        assert_eq!((i.wii_remote, i.wii_remote_sensitivity, i.sensor_bar), (false, 1.0, SensorBar::Below));
        let s = Settings::from_toml("[input]\nwii_remote = true\nwii_remote_sensitivity = 1.5\nsensor_bar = \"above\"\n").unwrap();
        assert_eq!((s.input.wii_remote, s.input.wii_remote_sensitivity, s.input.sensor_bar), (true, 1.5, SensorBar::Above));
        // A reach no hand has, and a place no bar is: the nearest there is, and under the screen.
        for (text, reach) in [("0.1", 0.5), ("9", 2.0), ("nan", 1.0)] {
            let s = Settings::from_toml(&format!("[input]\nwii_remote_sensitivity = {text}\nsensor_bar = \"behind\"\n")).unwrap();
            assert_eq!((s.input.wii_remote_sensitivity, s.input.sensor_bar), (reach, SensorBar::Below), "{text}");
        }
        // They are written before the binding tables, and read back as they were.
        let mut s = Settings::default();
        (s.input.wii_remote, s.input.sensor_bar, s.input.co_star) = (true, SensorBar::Above, CoStar::WiiRemote);
        let back = Settings::from_toml(&s.to_toml().unwrap()).unwrap();
        assert_eq!((back.input.wii_remote, back.input.sensor_bar, back.input.co_star), (true, SensorBar::Above, CoStar::WiiRemote));
    }

    #[test]
    fn the_second_player_is_off_unless_the_file_says_who_plays_it() {
        assert_eq!(Settings::default().input.co_star, CoStar::Off);
        // The touch screen's controls, kept within what there is room for.
        let touch = |text: &str| {
            let i = Settings::from_toml(&format!("[input]\n{text}")).unwrap().input;
            (i.touch_controls, i.touch_size, i.touch_opacity)
        };
        assert_eq!(touch(""), (TouchControls::Auto, 1.0, 0.6));
        assert_eq!(touch("touch_controls = \"off\"\ntouch_size = 9.0\ntouch_opacity = 0.0\n"), (TouchControls::Off, 1.6, 0.2));
        assert_eq!(touch("touch_controls = \"sometimes\"\ntouch_size = 1.25\n"), (TouchControls::Auto, 1.25, 0.6));
        for how in TouchControls::ALL {
            let mut s = Settings::default();
            s.input.touch_controls = how;
            assert_eq!(Settings::from_toml(&s.to_toml().unwrap()).unwrap().input.touch_controls, how);
        }
        assert_eq!(Settings::from_toml("").unwrap().input.co_star, CoStar::Off);
        for (word, who) in
            [("mouse", CoStar::Mouse), ("gamepad", CoStar::Gamepad), ("headset", CoStar::Headset), ("wii_remote", CoStar::WiiRemote), ("off", CoStar::Off), ("balance_board", CoStar::Off)]
        {
            let s = Settings::from_toml(&format!("[input]\nco_star = \"{word}\"\n")).unwrap();
            assert_eq!(s.input.co_star, who, "{word}");
        }
        // It is written before the binding tables, and read back as it was.
        let mut s = Settings::default();
        s.input.co_star = CoStar::Mouse;
        let text = s.to_toml().unwrap();
        assert!(text.contains("co_star = \"mouse\""), "{text}");
        assert_eq!(Settings::from_toml(&text).unwrap().input.co_star, CoStar::Mouse);
    }

    #[test]
    fn a_file_with_the_old_nearest_texture_filter_reads_as_game_default() {
        // "nearest" was a third choice once; it is gone, and a file that names it still loads.
        let s = Settings::from_toml("[graphics]\ntexture_filter = \"nearest\"\nmsaa = 2\n").unwrap();
        assert_eq!(s.graphics.texture_filter, TextureFilter::Game);
        assert_eq!(s.graphics.msaa, 2, "the rest of the file is read");
        // It is written back as the choice it now is.
        assert!(s.to_toml().unwrap().contains("texture_filter = \"game\""));
        assert_eq!(Settings::from_toml("[graphics]\ntexture_filter = \"linear\"\n").unwrap().graphics.texture_filter, TextureFilter::Linear);
        assert_eq!(TextureFilter::ALL, [TextureFilter::Game, TextureFilter::Linear]);
    }

    #[test]
    fn the_hosts_rules_default_to_the_originals_and_are_kept() {
        let d = Settings::default().coop;
        assert_eq!((d.stars, d.touching), (CoopStars::Shared, CoopTouching::Bounce));
        assert!(!d.public);
        // A file from before the rules existed keeps what it had.
        let old = Settings::from_toml("[coop]\nname = \"Ann\"\nplayers = 6\n").unwrap().coop;
        assert_eq!((old.name.as_str(), old.players, old.touching), ("Ann", 6, CoopTouching::Bounce));
        let mut s = Settings::default();
        s.coop.stars = CoopStars::Race;
        s.coop.touching = CoopTouching::Push;
        let text = s.to_toml().unwrap();
        assert!(text.contains("touching = \"push\""), "{text}");
        assert_eq!(Settings::from_toml(&text).unwrap().coop, s.coop);
        assert_eq!(CoopStars::ALL.map(CoopStars::label), ["Shared", "Race"]);
        assert_eq!(CoopTouching::ALL.map(CoopTouching::label), ["Off", "Bounce", "Push"]);
    }

    #[test]
    fn update_settings_default_to_checking_and_installing_releases_and_survive_a_round_trip() {
        let d = Settings::default().updates;
        assert!(d.check_at_start && d.install_by_itself);
        assert_eq!(d.follow, UpdateFollow::Releases);
        // A file from before the table existed reads as the defaults.
        assert_eq!(Settings::from_toml("[launcher]\nmute_music = true\n").unwrap().updates, d);
        let mut s = Settings::default();
        s.updates = UpdateSettings { check_at_start: false, install_by_itself: false, follow: UpdateFollow::Nightly };
        let text = s.to_toml().unwrap();
        assert!(text.contains("[updates]") && text.contains("follow = \"nightly\""), "{text}");
        assert_eq!(Settings::from_toml(&text).unwrap().updates, s.updates);
        // Its first name is still read.
        assert_eq!(Settings::from_toml("[updates]\nfollow = \"every_change\"\n").unwrap().updates.follow, UpdateFollow::Nightly);
        // A word the file has that is not known reads as the default, and the rest is kept.
        let odd = Settings::from_toml("[updates]\nfollow = \"weekly\"\ncheck_at_start = false\n").unwrap().updates;
        assert_eq!((odd.follow, odd.check_at_start, odd.install_by_itself), (UpdateFollow::Releases, false, true));
        for follow in UpdateFollow::ALL {
            assert!(!follow.label().is_empty());
        }
        // The game's own settings menu writes only what it changed: the launcher's table stays.
        let mut theirs = s.clone();
        theirs.graphics.msaa = 2;
        let mut mine = s.clone();
        mine.updates.follow = UpdateFollow::Releases;
        mine.apply_changes(&s, &theirs).unwrap();
        assert_eq!((mine.graphics.msaa, mine.updates.follow), (2, UpdateFollow::Releases));
    }

    #[test]
    fn defaults_match_the_plan() {
        let s = Settings::default();
        let monitor = cfg!(any(target_os = "linux", target_os = "android"));
        assert_eq!(s.graphics.framerate_cap, if monitor { FramerateCap::Monitor } else { FramerateCap::Uncapped });
        assert!(s.graphics.frame_interpolation);
        assert!(s.graphics.hd_textures, "the HD texture pack is on by default");
        assert!(!s.graphics.texture_pack && s.graphics.texture_pack_folder.is_none(), "no pack of the player's own until they choose one");
        assert!(!s.graphics.dump_textures);
        assert_eq!(s.graphics.performance_overlay, PerformanceOverlay::Off);
        assert_eq!(s.display.aspect_ratio, AspectRatio::Auto);
        assert_eq!(s.display.hud, HudPlacement::Centered16x9);
        assert_eq!(s.input.pointer_source, PointerSource::Auto);
        assert_eq!(s.input.prompts, PromptStyle::Auto);
        assert_eq!(s.game.source(), None);
        assert!(!s.vr.enabled, "VR is off until asked for");
        assert_eq!(s.vr.eye_resolution, EyeResolution::Auto);
        for action in Action::ALL {
            assert!(
                action == Action::CenterPointer || s.input.keyboard.get(action).is_some(),
                "no default keyboard binding for {action:?}"
            );
        }
    }

    #[test]
    fn default_round_trips_through_toml() {
        let s = Settings::default();
        let text = s.to_toml().unwrap();
        assert_eq!(Settings::from_toml(&text).unwrap(), s);
    }

    #[test]
    fn customized_round_trips_through_toml() {
        let s = customized();
        let text = s.to_toml().unwrap();
        let back = Settings::from_toml(&text).unwrap();
        assert_eq!(back, s, "TOML was:\n{text}");
    }

    #[test]
    fn round_trips_through_a_file() {
        let path = temp_file("file");
        let s = customized();
        s.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), s);
        assert_eq!(Settings::load_or_default_from(&path), s);
        // Saving again replaces the file rather than failing on the existing one.
        let mut changed = s.clone();
        changed.graphics.msaa = 2;
        changed.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap().graphics.msaa, 2);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn vr_words_read_leniently() {
        let s = Settings::from_toml(
            "[vr]\nenabled = true\ntheme = \"starship\"\ncurve = \"around_you\"\neye_resolution = \"2880X2720\"\n",
        )
        .unwrap();
        assert!(s.vr.enabled);
        assert_eq!(s.vr.theme, VrTheme::Starship);
        assert_eq!(s.vr.curve, ScreenCurve::AroundYou);
        assert_eq!(s.vr.eye_resolution, EyeResolution::Fixed { width: 2880, height: 2720 });
        // Words it does not know keep the rest of the file.
        let s = Settings::from_toml("[vr]\ntheme = \"world9\"\ncurve = \"wavy\"\neye_resolution = \"big\"\n[graphics]\nmsaa = 2\n")
            .unwrap();
        assert_eq!(s.vr.theme, VrTheme::Starship);
        assert_eq!(s.vr.curve, ScreenCurve::Slight);
        assert_eq!(s.vr.server, VrServer::Auto, "a settings file from before the row: Auto");
        assert_eq!(s.vr.eye_resolution, EyeResolution::Auto);
        assert_eq!(s.graphics.msaa, 2);
        for theme in VrTheme::ALL {
            assert_eq!(VrTheme::from(String::from(theme)), theme);
        }
        assert_eq!(VrTheme::WorldS.world(), Some(7));
        assert_eq!(VrTheme::Starship.world(), None);
    }

    #[test]
    fn the_curve_slider_holds_any_bend_and_the_presets_are_points_on_it() {
        // A file from before the slider keeps its preset's curve, and is written as it was.
        let old = Settings::from_toml("[vr]\ncurve = \"curved\"\nscreen_distance = 2.0\n").unwrap();
        assert_eq!((old.vr.curve_bend, old.vr.bend()), (None, 0.5));
        assert_eq!(old.vr.curve_radius(), Some(4.0));
        assert!(!old.to_toml().unwrap().contains("curve_bend"));
        // Each preset puts the slider exactly on its own bend, and is found there again.
        let mut vr = VrSettings::default();
        for preset in ScreenCurve::ALL {
            vr.set_curve(preset);
            assert_eq!(ScreenCurve::of_bend(vr.bend()), Some(preset));
            assert_eq!(vr.curve_radius().is_none(), preset == ScreenCurve::Flat);
        }
        // Between presets: no preset is lit, the nearest is kept for older builds, the radius
        // follows the slider, and both are written.
        vr.screen_distance = 3.0;
        vr.set_bend(0.4);
        assert_eq!((ScreenCurve::of_bend(vr.bend()), vr.curve), (None, ScreenCurve::Curved));
        assert!((vr.curve_radius().unwrap() - 7.5).abs() < 1e-4);
        let mut file = Settings::default();
        file.vr = vr.clone();
        let back = Settings::from_toml(&file.to_toml().unwrap()).unwrap();
        assert_eq!(back.vr.bend(), 0.4);
        assert_eq!(back.vr.curve, ScreenCurve::Curved);
        // More bend, more of the view.
        let less = VrSettings { curve_bend: Some(0.2), ..vr.clone() }.degrees_wide();
        let more = VrSettings { curve_bend: Some(0.8), ..vr.clone() }.degrees_wide();
        assert!(more > less);
        // Out of range, or not a number: held to the range, or the preset's.
        let wild = Settings::from_toml("[vr]\ncurve = \"strong\"\ncurve_bend = 3.0\n").unwrap();
        assert_eq!(wild.vr.bend(), 1.0);
        let nan = Settings::from_toml("[vr]\ncurve = \"slight\"\ncurve_bend = nan\n").unwrap();
        assert_eq!(nan.vr.bend(), 0.25);
    }

    #[test]
    fn vr_values_are_clamped_and_reset_keeps_the_mode() {
        let mut s = Settings::default();
        s.vr.enabled = true;
        s.vr.screen_width = 50.0;
        s.vr.screen_distance = f32::NAN;
        s.vr.eye_resolution = EyeResolution::Fixed { width: 100, height: 99_999 };
        s.sanitize();
        assert_eq!(s.vr.screen_width, VR_SCREEN_WIDTH.1);
        assert_eq!(s.vr.screen_distance, VrSettings::default().screen_distance);
        assert_eq!(s.vr.eye_resolution, EyeResolution::Fixed { width: 512, height: 8192 });
        s.vr.theme = VrTheme::World4;
        let reset = s.vr.reset();
        assert!(reset.enabled);
        assert_eq!(reset, VrSettings { enabled: true, ..VrSettings::default() });
    }

    #[test]
    fn immersive_scale_is_independent_and_old_files_stay_life_size() {
        let mut s = Settings::from_toml("[vr]\nworld_size = 0.65\n").unwrap();
        s.vr.view = VrView::Immersive;
        assert_eq!(s.vr.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE);
        s.vr.immersive_world_size = 0.75;
        let mut vr = Settings::from_toml(&s.to_toml().unwrap()).unwrap().vr;
        assert_eq!(vr.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE / 0.75);
        vr.view = VrView::FullDive;
        assert_eq!(vr.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE / 0.65);
        vr.view = VrView::Theater;
        assert_eq!(vr.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE);
    }

    #[test]
    fn full_dive_turns_in_snaps_and_its_world_is_four_fifths_life_size_by_default() {
        let vr = VrSettings::default();
        assert!(vr.snap_turn && vr.snap_angle == 30.0);
        assert_eq!(vr.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE, "the theater has no world to size");
        let dive = VrSettings { view: VrView::FullDive, ..vr.clone() };
        assert_eq!(dive.world_size, 0.8, "80% of life size, at the player's asking (19 Dec)");
        assert_eq!(dive.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE / 0.8);
        assert_eq!(VrSettings { world_size: 1.0, ..dive.clone() }.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE);
        assert_eq!(VrSettings { view: VrView::Immersive, ..dive.clone() }.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE);
        // Out of range or not a number: kept within the slider's range.
        let mut s = Settings::default();
        s.vr.world_size = 0.0;
        s.sanitize();
        assert_eq!(s.vr.world_size, VR_WORLD_SIZE.0);
        assert_eq!(VrSettings { world_size: f32::NAN, ..dive }.units_per_metre(), LIFE_SIZE_UNITS_PER_METRE);
        // A file from before the setting: the default.
        let old = Settings::from_toml("[vr]\nsnap_turn = false\n").unwrap();
        assert_eq!(old.vr.world_size, 0.8);
    }

    #[test]
    fn vr_screen_angles() {
        let flat = VrSettings { screen_width: 2.0, screen_distance: 1.0, curve: ScreenCurve::Flat, ..VrSettings::default() };
        assert!((flat.degrees_wide() - 90.0).abs() < 0.01);
        assert_eq!(flat.curve_radius(), None);
        // Round you: every point as far, so the arc's angle is what you see.
        let around = VrSettings { curve: ScreenCurve::AroundYou, ..flat.clone() };
        assert_eq!(around.curve_radius(), Some(1.0));
        assert!((around.degrees_wide() - 2.0f32.to_degrees()).abs() < 0.01);
        // Curving it brings the edges nearer, so it fills more than flat.
        let curved = VrSettings { curve: ScreenCurve::Curved, ..flat.clone() };
        assert!(curved.degrees_wide() > flat.degrees_wide() && curved.degrees_wide() < around.degrees_wide());
        // Too wide to go round you: the circle grows so the screen keeps its width.
        let wide = VrSettings { screen_width: 8.0, screen_distance: 0.6, curve: ScreenCurve::AroundYou, ..VrSettings::default() };
        let r = wide.curve_radius().unwrap();
        assert!((8.0 / r - VR_MAX_ARC).abs() < 1e-4);
        assert!(wide.degrees_wide() > 300.0 && wide.degrees_wide() < 360.0, "{}", wide.degrees_wide());
        assert!((wide.screen_height() - 4.5).abs() < 1e-5);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let path = temp_file("missing");
        assert!(matches!(
            Settings::load_from(&path),
            Err(SettingsError::Io(_))
        ));
        assert_eq!(Settings::load_or_default_from(&path), Settings::default());
    }

    #[test]
    fn invalid_file_gives_defaults() {
        assert!(matches!(
            Settings::from_toml("this is = not [valid"),
            Err(SettingsError::Parse(_))
        ));
        let path = temp_file("invalid");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "display = 7").unwrap();
        assert_eq!(Settings::load_or_default_from(&path), Settings::default());
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_value_that_cannot_be_used_costs_none_of_the_others() {
        let mut mine = customized();
        mine.game.extracted_dir = Some(PathBuf::from("D:/My Games/extracted"));
        let text = mine.to_toml().unwrap();
        // A word from a newer version, a number as text, a table that is none, and a key that is not a key.
        let mut table: toml::Table = toml::from_str(&text).unwrap();
        table["display"].as_table_mut().unwrap().insert("window_mode".into(), "holographic".into());
        table["graphics"].as_table_mut().unwrap().insert("msaa".into(), "four".into());
        table["vr"] = toml::Value::Integer(7);
        let read = Settings::from_toml(&toml::to_string(&table).unwrap()).unwrap();
        mine.display.window_mode = DisplaySettings::default().window_mode;
        mine.graphics.msaa = GraphicsSettings::default().msaa;
        mine.vr = VrSettings::default();
        mine.sanitize();
        assert_eq!(read, mine);
    }

    #[test]
    fn a_file_far_larger_than_any_settings_file_is_refused_unread() {
        let path = temp_file("huge");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(&path).unwrap().set_len(MOST_SETTINGS_BYTES + 1).unwrap();
        assert!(matches!(Settings::load_from(&path), Err(SettingsError::Io(_))));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_kept_as_a_copy() {
        let path = temp_file("unreadable");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert_eq!(Settings::keep_unreadable(&path), None, "no file, nothing to keep");
        customized().save_to(&path).unwrap();
        assert_eq!(Settings::keep_unreadable(&path), None, "a good file needs no copy");
        // Cut off in the middle of a line, and filled with zeros as after a power cut.
        for broken in ["[display]\nwindow_mode = \"bor", "\0\0\0\0"] {
            std::fs::write(&path, broken).unwrap();
            let copy = Settings::keep_unreadable(&path).expect("a copy");
            assert_ne!(copy, path);
            assert_eq!(std::fs::read_to_string(copy).unwrap(), broken);
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn partial_file_fills_in_defaults() {
        let s = Settings::from_toml(
            r#"
            [display]
            aspect_ratio = "32:9"

            [graphics]
            msaa = 2
            # Written before the PC build went Vulkan-only: ignored.
            api = "dx12"
            # Written when the materials were a switch: ignored (they are always on).
            path_tracing_materials = false

            [input.keyboard]
            a = "Space"
            # Written before the PC port dropped the HOME button: ignored.
            home = "Escape"

            [input.gamepad]
            home = "Guide"

            [launcher]
            music_track = "AudioRes/Stream/SMG2_worldmap06_multi.ast"
            "#,
        )
        .unwrap();
        assert_eq!(s.display.aspect_ratio, AspectRatio::SuperUltrawide32x9);
        assert_eq!(s.display.width, DisplaySettings::default().width);
        assert_eq!(s.graphics.msaa, 2);
        assert!(!s.to_toml().unwrap().contains("path_tracing_materials"));
        assert!(s.graphics.frame_interpolation);
        assert_eq!(
            s.launcher.music_track,
            "AudioRes/Stream/SMG2_worldmap06_multi.ast"
        );
        assert!(!s.launcher.music_shuffle);
        assert!(!s.to_toml().unwrap().contains("\napi ="));
        assert!(!s.to_toml().unwrap().contains("\nhome ="));
        assert_eq!(
            s.input.keyboard.get(Action::A),
            Some(InputBind::Key(Key::Space))
        );
        // Actions the file does not mention keep their default binding.
        assert_eq!(
            s.input.keyboard.get(Action::B),
            Settings::default().input.keyboard.get(Action::B)
        );
        // A gamepad table holding only the dropped HOME button is all defaults.
        assert_eq!(s.input.gamepad, Settings::default().input.gamepad);
    }

    #[test]
    fn a_texture_pack_folder_is_kept_until_it_is_cleared() {
        let text = customized().to_toml().unwrap();
        assert!(text.contains("texture_pack = true") && text.contains("dump_textures = true"), "{text}");
        assert!(text.contains(r"texture_pack_folder = 'D:\Games\Packs\SB4E01'") || text.contains(r#"texture_pack_folder = "D:\\Games\\Packs\\SB4E01""#), "{text}");
        // A file from before these settings reads as no pack and no dump.
        let old = Settings::from_toml("[graphics]\nhd_textures = true\n").unwrap();
        assert_eq!((old.graphics.texture_pack, old.graphics.texture_pack_folder.clone(), old.graphics.dump_textures), (false, None, false));
        assert!(!old.to_toml().unwrap().contains("texture_pack_folder"));
        // The game's menu turning the pack off leaves the folder the launcher chose; clearing
        // the folder takes it out of the file.
        let before = customized();
        let mut after = before.clone();
        after.graphics.texture_pack = false;
        let mut on_disk = before.clone();
        on_disk.apply_changes(&before, &after).unwrap();
        assert_eq!(on_disk.graphics.texture_pack_folder, before.graphics.texture_pack_folder);
        assert!(!on_disk.graphics.texture_pack);
        after.graphics.texture_pack_folder = None;
        on_disk.apply_changes(&before, &after).unwrap();
        assert_eq!(on_disk.graphics.texture_pack_folder, None);
        // The dump folder is beside the settings file, wherever that is.
        let folder = std::env::temp_dir().join("sb4-recomp-dump-beside");
        assert_eq!(Settings::texture_dump_dir(&folder.join("settings.toml")), folder.join("texture-dump"));
        #[cfg(windows)]
        assert_eq!(Settings::texture_dump_dir(Path::new(r"C:\Users\me\AppData\Roaming\sb4-recomp\settings.toml")), PathBuf::from(r"C:\Users\me\AppData\Roaming\sb4-recomp\texture-dump"));
        #[cfg(not(windows))]
        assert_eq!(Settings::texture_dump_dir(Path::new("/home/me/.config/sb4-recomp/settings.toml")), PathBuf::from("/home/me/.config/sb4-recomp/texture-dump"));
    }

    #[test]
    fn dumped_textures_never_go_into_a_repository_or_the_working_folder() {
        // A checkout (it has `.git`) with a settings file somewhere inside it, the usual
        // settings folder, and a last resort.
        let root = temp_file("dump-dir");
        let _ = std::fs::remove_dir_all(&root);
        let (checkout, usual, last) = (root.join("checkout"), root.join("usual"), root.join("last"));
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
        std::fs::create_dir_all(checkout.join("game")).unwrap();
        let among = Settings::texture_dump_dir_among;
        // Beside the settings file, where that is not in a repository.
        assert_eq!(among(Some(root.join("mine")), Some(usual.clone()), last.clone()), root.join("mine").join("texture-dump"));
        // A settings file in a checkout, at its top or deeper: the usual folder instead.
        for inside in [checkout.clone(), checkout.join("game")] {
            assert_eq!(among(Some(inside), Some(usual.clone()), last.clone()), usual.join("texture-dump"));
        }
        // No usual folder (no `APPDATA`, no `HOME`), or one that is itself in a checkout: the
        // last resort. A path that is not whole is never used: it would be the working folder.
        assert_eq!(among(Some(checkout.clone()), None, last.clone()), last.join("texture-dump"));
        assert_eq!(among(Some(checkout.clone()), Some(checkout.join("game")), last.clone()), last.join("texture-dump"));
        assert_eq!(among(Some(PathBuf::from("settings")), Some(PathBuf::from(".")), last.clone()), last.join("texture-dump"));
        assert_eq!(among(None, None, last.clone()), last.join("texture-dump"));
        // A settings file named from the working folder is found where it really is: these
        // tests run inside the project's own repository, so its dump goes elsewhere.
        let named = Settings::texture_dump_dir(Path::new("test-settings.toml"));
        assert!(named.is_absolute() && named.ends_with("texture-dump"));
        if std::env::current_dir().is_ok_and(|here| here.ancestors().any(|above| above.join(".git").exists())) {
            assert!(!named.starts_with(std::env::current_dir().unwrap()), "{}", named.display());
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn enum_spellings_are_stable() {
        let text = customized().to_toml().unwrap();
        for needle in [
            "window_mode = \"fullscreen\"",
            "aspect_ratio = \"custom\"",
            "hud = \"edges\"",
            "framerate_cap = \"custom\"",
            "texture_filter = \"linear\"",
            "hd_textures = false",
            "performance_overlay = \"dev\"",
            "music_shuffle = true",
            "pointer_source = \"right_stick\"",
            "prompts = \"playstation\"",
            "z_alt = \"KeyV\"",
            "a = \"Enter\"",
            "shake = \"\"",
            "minus = \"Mouse:Extra2\"",
            "shake = \"Axis:RightZ+\"",
        ] {
            assert!(text.contains(needle), "missing `{needle}` in:\n{text}");
        }
        let defaults = Settings::default().to_toml().unwrap();
        for needle in [
            "aspect_ratio = \"auto\"",
            "hud = \"centered_16_9\"",
            if cfg!(any(target_os = "linux", target_os = "android")) { "framerate_cap = \"monitor\"" } else { "framerate_cap = \"uncapped\"" },
            "performance_overlay = \"off\"",
            "window_mode = \"borderless\"",
        ] {
            assert!(
                defaults.contains(needle),
                "missing `{needle}` in:\n{defaults}"
            );
        }
    }

    #[test]
    fn performance_overlay_names_and_cycle() {
        for overlay in PerformanceOverlay::ALL {
            assert_eq!(PerformanceOverlay::from_name(overlay.name()), Some(overlay));
        }
        assert_eq!(PerformanceOverlay::from_name(" DEV "), Some(PerformanceOverlay::Dev));
        assert_eq!(PerformanceOverlay::from_name("on"), None);
        let mut seen = vec![PerformanceOverlay::Off];
        for _ in 0..3 {
            seen.push(seen.last().unwrap().next());
        }
        assert_eq!(seen, [PerformanceOverlay::Off, PerformanceOverlay::Fps, PerformanceOverlay::Dev, PerformanceOverlay::Off]);
        let s = Settings::from_toml("[graphics]\nperformance_overlay = \"fps\"").unwrap();
        assert_eq!(s.graphics.performance_overlay, PerformanceOverlay::Fps);
        let s = Settings::from_toml("[graphics]\nmsaa = 4\nperformance_overlay = \"loud\"").unwrap();
        assert_eq!(s.graphics.performance_overlay, PerformanceOverlay::Off);
    }

    #[test]
    fn the_overlay_key_cannot_collide_with_a_default_binding() {
        let s = Settings::default();
        for action in Action::ALL {
            assert_ne!(s.input.keyboard.get(action), Some(InputBind::Key(Key::F3)), "{action:?}");
        }
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let s = Settings::from_toml(
            r#"
            [display]
            width = 1
            custom_aspect_height = 0.0

            [graphics]
            msaa = 3
            anisotropy = 200
            internal_scale = 99.0
            framerate_custom = 5

            [audio]
            master_volume = 4.0
            music_volume = -1.0

            [input]
            stick_deadzone = 2.0
            "#,
        )
        .unwrap();
        assert_eq!(s.display.width, 320);
        assert_eq!(s.display.custom_aspect_height, 9.0);
        assert_eq!(s.graphics.msaa, 2);
        assert_eq!(s.graphics.anisotropy, 16);
        assert_eq!(s.graphics.internal_scale, MAX_INTERNAL_SCALE);
        assert_eq!(s.graphics.framerate_custom, 20);
        assert_eq!(s.audio.master_volume, 1.0);
        assert_eq!(s.audio.music_volume, 0.0);
        assert_eq!(s.input.stick_deadzone, 0.9);
    }

    /// A settings file as version 1 of the launcher wrote it, with these input values.
    fn version_1_file(input: &str, keyboard: &Bindings<InputBind>, gamepad: &Bindings<GamepadBind>) -> String {
        let table = |name: &str, lines: Vec<String>| format!("[input.{name}]\n{}\n", lines.join("\n"));
        let line = |action: Action, bind: Option<String>| format!("{} = \"{}\"", action.name(), bind.unwrap_or_default());
        format!(
            "version = 1\n[input]\n{input}\n{}{}",
            table("keyboard", keyboard.iter().map(|(a, b)| line(a, b.map(|b| b.to_string()))).collect()),
            table("gamepad", gamepad.iter().map(|(a, b)| line(a, b.map(|b| b.to_string()))).collect()),
        )
    }

    const VERSION_1_INPUT: &str =
        "pointer_source = \"mouse\"\npointer_sensitivity = 1.0\nstick_deadzone = 0.15\npointer_deadzone = 0.15\ntrigger_threshold = 0.5";

    #[test]
    fn a_version_1_file_on_the_old_defaults_takes_the_new_ones() {
        let text = version_1_file(VERSION_1_INPUT, &bindings::keyboard_v1(), &bindings::gamepad_v1());
        let s = Settings::from_toml(&text).unwrap();
        assert_eq!(s.version, SCHEMA_VERSION);
        assert_eq!(s.input, InputSettings::default());
        // Written back, it is a file of this version that reads the same.
        let again = Settings::from_toml(&s.to_toml().unwrap()).unwrap();
        assert_eq!(again, s);
        assert!(s.to_toml().unwrap().contains(&format!("version = {SCHEMA_VERSION}")));
    }

    #[test]
    fn a_version_1_file_the_player_changed_keeps_what_they_chose() {
        let mut keyboard = bindings::keyboard_v1();
        keyboard.assign(Action::A, InputBind::Key(Key::KeyJ));
        let mut gamepad = bindings::gamepad_v1();
        gamepad.set(Action::One, None);
        let input = "pointer_source = \"right_stick\"\npointer_sensitivity = 2.5\nstick_deadzone = 0.3\npointer_deadzone = 0.15\ntrigger_threshold = 0.5";
        let s = Settings::from_toml(&version_1_file(input, &keyboard, &gamepad)).unwrap();
        assert_eq!(s.input.pointer_source, PointerSource::RightStick);
        assert_eq!(s.input.pointer_sensitivity, 2.5);
        assert_eq!(s.input.stick_deadzone, 0.3);
        // What still had the old default takes the new one.
        assert_eq!(s.input.pointer_deadzone, InputSettings::STICK_DEADZONE);
        assert_eq!(s.input.trigger_threshold, InputSettings::TRIGGER_THRESHOLD);
        // Every binding of theirs is as it was, but − on View, the old default (version 6).
        assert!(s.input.keyboard.same_mains(&keyboard));
        gamepad.set(Action::Minus, None);
        assert!(s.input.gamepad.same_mains(&gamepad));
        assert_eq!(s.input.keyboard.get(Action::Plus), Some(InputBind::Key(Key::Enter)));
        // Alternates come only on inputs their layout left free: Enter, Backspace and the
        // arrows are taken, E and Left Ctrl are not; East and North are taken on the pad.
        assert_eq!(s.input.keyboard.alt(Action::A), None);
        assert_eq!(s.input.keyboard.alt(Action::B), None);
        assert_eq!(s.input.keyboard.alt(Action::StickUp), None);
        assert_eq!(s.input.keyboard.alt(Action::Shake), Some(InputBind::Key(Key::KeyE)));
        assert_eq!(s.input.keyboard.alt(Action::Z), Some(InputBind::Key(Key::ControlLeft)));
        assert_eq!(s.input.gamepad.alt(Action::B), None);
        // North was freed by the player, so Spin's alternate may have it.
        assert_eq!(s.input.gamepad.alt(Action::Shake), Some(GamepadBind::Button(PadButton::North)));
        assert_eq!(s.input.gamepad.alt(Action::A), Some(GamepadBind::Button(PadButton::RightTrigger)));
        // No input is left with two actions.
        for (action, slot, bind) in s.input.keyboard.iter_all() {
            if let Some(bind) = bind {
                assert_eq!(s.input.keyboard.user_of(bind), Some((action, slot)));
            }
        }
    }

    #[test]
    fn a_file_of_this_version_is_read_as_it_is() {
        let mut s = Settings::default();
        s.input.pointer_source = PointerSource::Mouse;
        s.input.keyboard = bindings::keyboard_v1();
        s.input.gamepad = bindings::gamepad_v1();
        s.input.stick_deadzone = 0.15;
        s.input.trigger_threshold = 0.5;
        let back = Settings::from_toml(&s.to_toml().unwrap()).unwrap();
        assert_eq!(back, s);
        // Changes made by the game's menu to a version 1 file leave a file of this version.
        let text = version_1_file(VERSION_1_INPUT, &bindings::keyboard_v1(), &bindings::gamepad_v1());
        let mut on_disk = Settings::from_toml(&text).unwrap();
        let before = on_disk.clone();
        let mut after = before.clone();
        after.input.prompts = PromptStyle::Wii;
        on_disk.apply_changes(&before, &after).unwrap();
        assert_eq!(on_disk, after);
        assert_eq!(on_disk.version, SCHEMA_VERSION);
    }

    #[test]
    fn words_this_version_does_not_know_read_as_automatic() {
        let s = Settings::from_toml("[input]\npointer_source = \"gyro\"\nprompts = \"steam_deck\"\n").unwrap();
        assert_eq!(s.input.pointer_source, PointerSource::Auto);
        assert_eq!(s.input.prompts, PromptStyle::Auto);
        let s = Settings::from_toml("[input]\nprompts = \"switch\"\n").unwrap();
        assert_eq!(s.input.prompts, PromptStyle::Switch);
        assert_eq!(s.input.prompts.shown(Device::KeyboardMouse), Prompts::Gamepad(PadKind::Switch));
        let defaults = Settings::default().to_toml().unwrap();
        assert!(defaults.contains("pointer_source = \"auto\"") && defaults.contains("prompts = \"auto\""), "{defaults}");
        for style in PromptStyle::ALL {
            let mut s = Settings::default();
            s.input.prompts = style;
            assert_eq!(Settings::from_toml(&s.to_toml().unwrap()).unwrap().input.prompts, style);
        }
    }

    #[test]
    fn prompts_follow_the_device_only_when_automatic() {
        let pad = Device::Gamepad(PadKind::PlayStation);
        assert_eq!(PromptStyle::Auto.shown(pad), Prompts::Gamepad(PadKind::PlayStation));
        assert_eq!(PromptStyle::Auto.shown(Device::KeyboardMouse), Prompts::KeyboardMouse);
        assert_eq!(PromptStyle::Xbox.shown(pad), Prompts::Gamepad(PadKind::Xbox));
        assert_eq!(PromptStyle::Keyboard.shown(pad), Prompts::KeyboardMouse);
        assert_eq!(PromptStyle::Wii.shown(Device::KeyboardMouse), Prompts::Wii);
        assert_eq!(PromptStyle::PlayStation.shown(Device::KeyboardMouse), Prompts::Gamepad(PadKind::PlayStation));
        // A headset's controllers: their own kind when they are what is in use.
        let hands = Device::Vr(VrPad::Index);
        assert_eq!(PromptStyle::Auto.shown(hands), Prompts::Vr(VrPad::Index));
        assert_eq!(PromptStyle::Vr.shown(hands), Prompts::Vr(VrPad::Index));
        assert_eq!(PromptStyle::Vr.shown(pad), Prompts::Vr(VrPad::Touch));
        assert_eq!(PromptStyle::Xbox.shown(hands), Prompts::Gamepad(PadKind::Xbox));
        assert_eq!(PromptStyle::Wii.shown(hands), Prompts::Wii);
    }

    #[test]
    fn vr_controllers_have_an_input_for_what_they_can_do() {
        use bindings::{Hand, VrInput, Way};
        assert_eq!(VrPad::detect("/interaction_profiles/oculus/touch_controller"), VrPad::Touch);
        assert_eq!(VrPad::detect("/interaction_profiles/valve/index_controller"), VrPad::Index);
        assert_eq!(VrPad::detect("/interaction_profiles/htc/vive_controller"), VrPad::Wand);
        assert_eq!(VrPad::detect("/interaction_profiles/microsoft/motion_controller"), VrPad::Wmr);
        assert_eq!(VrPad::detect("/interaction_profiles/khr/simple_controller"), VrPad::Simple);
        assert_eq!(VrPad::detect("/interaction_profiles/somebody/new_controller"), VrPad::Touch);
        // Touch and Index do everything but 2: the left stick's click is fast-forward.
        for kind in [VrPad::Touch, VrPad::Index] {
            assert!(Action::ALL.iter().all(|&a| kind.shown(a).is_some() == !matches!(a, Action::Two | Action::PowerUpBar | Action::PlayerList | Action::Chat | Action::CenterPointer)), "{kind:?}");
            assert_eq!(kind.shown(Action::Shake), Some(VrInput::Secondary(Hand::Right)));
            assert_eq!(kind.menu(false), VrInput::Secondary(Hand::Right));
        }
        assert_eq!(VrPad::Touch.shown(Action::DpadDown), Some(VrInput::Push(Hand::Right, Way::Down)));
        assert_eq!(VrPad::Touch.shown(Action::StickLeft), Some(VrInput::Push(Hand::Left, Way::Left)));
        // A wand has no second button: the spin is a swing, plus and going back the menu button.
        assert_eq!(VrPad::Wand.shown(Action::Shake), Some(VrInput::Itself(Hand::Right)));
        assert_eq!(VrPad::Wand.shown(Action::Plus), Some(VrInput::Menu(Hand::Right)));
        assert_eq!((VrPad::Wand.shown(Action::One), VrPad::Wand.shown(Action::Minus)), (None, None));
        assert_eq!(VrPad::Wand.menu(false), VrInput::Menu(Hand::Right));
        assert_eq!(VrPad::Wmr.shown(Action::Minus), Some(VrInput::Primary(Hand::Left)));
        // A simple controller: A, Z, plus and a swing.
        let simple: Vec<_> = Action::ALL.into_iter().filter(|&a| VrPad::Simple.shown(a).is_some()).collect();
        assert_eq!(simple, [Action::A, Action::Z, Action::Plus, Action::Shake]);
        for kind in VrPad::ALL {
            assert_eq!(kind.menu(true), VrInput::Primary(Hand::Right));
        }
    }

    #[test]
    fn game_source_prefers_the_extracted_folder() {
        let mut g = GameSettings::default();
        g.disc_image = Some("a.wbfs".into());
        assert_eq!(g.source(), None, "a disc image alone needs a key");
        g.common_key = Some("key.bin".into());
        assert_eq!(
            g.source(),
            Some(GameSource::Disc {
                image: "a.wbfs".into(),
                common_key: "key.bin".into()
            })
        );
        g.extracted_dir = Some("extracted".into());
        assert_eq!(g.source(), Some(GameSource::Extracted("extracted".into())));
    }

    #[test]
    fn the_monitor_that_was_chosen_is_found_whatever_windows_calls_it_now() {
        // As one desk had them one evening, and the next morning: the names have changed places.
        let evening = [("wide", r"\\.\DISPLAY1"), ("upright", r"\\.\DISPLAY2")];
        let morning = [("wide", r"\\.\DISPLAY2"), ("upright", r"\\.\DISPLAY1")];
        let chosen = |monitor, name: &str, id: &str| DisplaySettings { monitor, monitor_name: name.into(), monitor_id: id.into(), ..Default::default() };
        for now in [&evening, &morning] {
            assert_eq!(chosen(0, r"\\.\DISPLAY1", "wide").choose_monitor(now), 0);
            assert_eq!(chosen(1, r"\\.\DISPLAY2", "upright").choose_monitor(now), 1);
            // A file from before the id was kept: the primary one was chosen, and is meant.
            assert_eq!(chosen(0, r"\\.\DISPLAY1", "").choose_monitor(now), 0);
        }
        // Another one than the primary, by the name it had.
        assert_eq!(chosen(1, r"\\.\DISPLAY2", "").choose_monitor(&evening), 1);
        // The other one is the primary one now: the monitor counts, not its place.
        assert_eq!(chosen(0, "", "wide").choose_monitor(&[("upright", "a"), ("wide", "b")]), 1);
        // Not connected, or no monitor known at all.
        assert_eq!(chosen(1, r"\\.\DISPLAY2", "gone").choose_monitor(&morning), 0);
        assert_eq!(chosen(5, "", "").choose_monitor(&morning), 1);
        assert_eq!(chosen(5, "", "").choose_monitor(&[]), 0);
    }

    #[test]
    fn helpers_compute_limits_and_aspect() {
        let mut s = Settings::default();
        s.graphics.framerate_cap = FramerateCap::Uncapped;
        assert_eq!(s.graphics.framerate_limit(144.0), None);
        s.graphics.framerate_cap = FramerateCap::Monitor;
        assert_eq!(s.graphics.framerate_limit(144.0), Some(144.0));
        s.graphics.framerate_cap = FramerateCap::Custom;
        s.graphics.framerate_custom = 90;
        assert_eq!(s.graphics.framerate_limit(144.0), Some(90.0));

        assert!((s.display.aspect(3440, 1440) - 3440.0 / 1440.0).abs() < 1e-6);
        s.display.aspect_ratio = AspectRatio::SuperUltrawide32x9;
        assert!((s.display.aspect(1920, 1080) - 32.0 / 9.0).abs() < 1e-6);
        s.display.aspect_ratio = AspectRatio::Custom;
        s.display.custom_aspect_width = 4.0;
        s.display.custom_aspect_height = 3.0;
        assert!((s.display.aspect(1920, 1080) - 4.0 / 3.0).abs() < 1e-6);
        // Nothing narrower than 4:3: a screen on its side, or a custom 9:16, gets the 4:3
        // picture with bars above and below.
        s.display.custom_aspect_width = 9.0;
        s.display.custom_aspect_height = 16.0;
        assert!((s.display.aspect(1920, 1080) - 4.0 / 3.0).abs() < 1e-6);
        s.display.aspect_ratio = AspectRatio::Auto;
        assert!((s.display.aspect(1080, 1920) - 4.0 / 3.0).abs() < 1e-6);
        assert!((s.display.aspect(1280, 1024) - 4.0 / 3.0).abs() < 1e-6, "5:4");

        assert!((s.audio.music_gain() - 0.8).abs() < 1e-6);
    }

    #[test]
    fn changes_are_applied_value_by_value_over_what_another_program_wrote() {
        // The game's menu opened on these, and changed three things.
        let before = customized();
        let mut after = before.clone();
        after.graphics.msaa = 2;
        after.audio.master_volume = 0.25;
        after.input.keyboard.set(Action::A, None);
        after.game.common_key = None;
        // Meanwhile the launcher wrote other things to the file.
        let mut on_disk = before.clone();
        on_disk.graphics.vsync = Vsync::from(!before.graphics.vsync.on());
        on_disk.vr.screen_width = 6.5;
        on_disk.launcher.mute_music = !before.launcher.mute_music;
        on_disk.input.keyboard.set(Action::B, Some(InputBind::Key(Key::KeyQ)));
        let theirs = on_disk.clone();

        on_disk.apply_changes(&before, &after).unwrap();
        assert_eq!(on_disk.graphics.msaa, 2);
        assert_eq!(on_disk.audio.master_volume, 0.25);
        assert_eq!(on_disk.input.keyboard.get(Action::A), None);
        assert_eq!(on_disk.game.common_key, None, "a value taken away is taken away");
        // Everything else is as the file had it.
        let mut expected = theirs;
        expected.graphics.msaa = 2;
        expected.audio.master_volume = 0.25;
        expected.input.keyboard.set(Action::A, None);
        expected.game.common_key = None;
        assert_eq!(on_disk, expected);

        // Nothing changed: nothing is touched.
        let mut same = expected.clone();
        same.apply_changes(&after, &after).unwrap();
        assert_eq!(same, expected);
    }

    #[test]
    fn default_path_ends_with_the_documented_name() {
        let path = Settings::default_path();
        if std::env::var_os(LAUNCHER_DATA).is_none() {
            assert!(path.ends_with(Path::new(APP_DIR_NAME).join(SETTINGS_FILE_NAME)));
        }
        assert_eq!(path.file_name(), Some(std::ffi::OsStr::new(SETTINGS_FILE_NAME)));
    }

    #[test]
    fn recomplaunchers_data_folder_is_the_settings_folder() {
        let data = std::env::temp_dir().join("Games").join("FaceShip").join("recompdata");
        assert_eq!(launcher_data_dir(Some(data.clone().into_os_string())), Some(data));
        assert_eq!(launcher_data_dir(Some(std::ffi::OsString::new())), None, "set, but empty");
        assert_eq!(launcher_data_dir(None), None);
    }

    fn loadout(name: &str, mods: &[&str]) -> Loadout {
        Loadout { name: name.into(), mods: mods.iter().map(|m| m.to_string()).collect() }
    }

    #[test]
    fn loadouts_round_trip_with_their_names_and_order_as_written() {
        let mut s = Settings::default();
        let none = s.to_toml().unwrap();
        assert!(!none.contains("loadouts"), "none: nothing is written, so a file is as it was");
        s.launcher.loadouts.insert("1".into(), loadout("Été à Château-d'Œx", &["Zeta", "Alpha", "Mid"]));
        s.launcher.loadouts.insert("2".into(), loadout("星のかけら \"Speedrun\"", &["Alpha"]));
        s.launcher.loadouts.insert("3".into(), loadout("Nothing On", &[]));
        let back = Settings::from_toml(&s.to_toml().unwrap()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.launcher.loadouts["1"].mods, ["Zeta", "Alpha", "Mid"], "in their order");
        // A file from before there were loadouts reads as none.
        assert!(Settings::from_toml("[launcher]\nmute_music = true\n").unwrap().launcher.loadouts.is_empty());
        assert_eq!(Settings::from_toml(&none).unwrap(), Settings::default());
    }

    #[test]
    fn a_loadout_that_cannot_be_read_costs_only_itself() {
        let mut s = Settings::default();
        s.launcher.mute_music = true;
        s.launcher.loadouts.insert("1".into(), loadout("Good", &["A", "B"]));
        s.launcher.loadouts.insert("3".into(), loadout("Also Good", &["C"]));
        let text = s.to_toml().unwrap();
        for bad in ["[launcher.loadouts.2]\nname = \"Bad\"\nmods = 5\n", "[launcher.loadouts.2]\nmods = [\"A\"]\n", "[launcher.loadouts]\n2 = \"not a table\"\n"] {
            let read = Settings::from_toml(&format!("{text}{bad}")).unwrap_or_else(|e| panic!("{bad}: {e}"));
            assert_eq!(read.launcher, s.launcher, "{bad}");
        }
        // Loadouts that are not a table at all: none, and the rest of the table kept.
        let read = Settings::from_toml("[launcher]\nmute_music = true\nloadouts = 7\n").unwrap();
        assert!(read.launcher.mute_music && read.launcher.loadouts.is_empty());
    }

    #[test]
    fn loadouts_survive_the_games_own_settings_menu() {
        let path = temp_file("loadouts");
        let mut s = Settings::default();
        s.game.mods = vec!["B".into(), "A".into()];
        s.launcher.loadouts.insert("1".into(), loadout("Mine", &["B", "A"]));
        s.save_to(&path).unwrap();
        // As the game's menu writes a change: the file read afresh, its change made, written.
        let before = Settings::load_from(&path).unwrap();
        let mut after = before.clone();
        after.audio.master_volume = 0.5;
        let mut on_disk = Settings::load_from(&path).unwrap();
        on_disk.apply_changes(&before, &after).unwrap();
        on_disk.save_to(&path).unwrap();
        let read = Settings::load_from(&path).unwrap();
        assert_eq!(read.launcher.loadouts, s.launcher.loadouts);
        assert_eq!(read.audio.master_volume, 0.5);
        // And a loadout the launcher saved meanwhile is kept by the game's next change.
        let mut launcher = read.clone();
        launcher.launcher.loadouts.insert("2".into(), loadout("New", &["A"]));
        launcher.save_to(&path).unwrap();
        let mut on_disk = Settings::load_from(&path).unwrap();
        let mut later = after.clone();
        later.audio.master_volume = 0.75;
        on_disk.apply_changes(&after, &later).unwrap();
        assert_eq!(on_disk.launcher.loadouts.len(), 2);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }
}
