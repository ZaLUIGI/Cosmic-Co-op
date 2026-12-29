//! What the launcher knows and is doing, apart from drawing: the settings being edited, which
//! screen is up, where the menu cursor is, and any prompt in progress.

use crate::capture::Pads;
use crate::gamefiles::GameChecks;
use crate::host::{Host, Program};
use crate::monitors::Monitor;
use egui::Id;
use sb4_settings::{Action, InputBind, Settings, SettingsError};
// The settings screen's own types, shared with the game's settings menu.
pub use sb4_look::settings::{CAPTURE_SECONDS, Capture, CaptureKind, Focus, Tab};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    /// The main menu.
    Home,
    /// Where the game files are, and what was read from them.
    Files,
    Settings,
    /// The game's music to play in the launcher.
    Music,
    /// Checking GitHub for a new version, and installing it.
    Updates,
    /// The mods in the mods folder, and GameBanana's.
    Mods,
}

impl Screen {
    pub(crate) fn index(self) -> usize {
        self as usize
    }

    /// Looks a screen (and for settings, a page) up by the name used on the command line.
    pub fn from_name(name: &str) -> Option<(Screen, Option<Tab>)> {
        Some(match name.to_ascii_lowercase().as_str() {
            "home" | "title" | "main" => (Screen::Home, None),
            "game" | "files" | "game-files" => (Screen::Files, None),
            "music" | "jukebox" => (Screen::Music, None),
            "updates" | "update" => (Screen::Updates, None),
            "mods" | "mod" | "gamebanana" => (Screen::Mods, None),
            "settings" => (Screen::Settings, None),
            other => (Screen::Settings, Some(Tab::from_name(other).filter(|t| settings_tabs().contains(t))?)),
        })
    }
}

/// The settings pages this system has. macOS and Android have no VR runtime, so they have no VR
/// page.
pub fn settings_tabs() -> &'static [Tab] {
    Tab::offered()
}

/// Which of the upscalers' kits are there, and can be used on this system.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct KitFiles {
    pub fsr: bool,
    pub fsr4: bool,
    pub xess: bool,
    pub dlss: bool,
    pub fsr_frame_generation: bool,
    pub dlss_frame_generation: bool,
}

impl KitFiles {
    /// Looks in the folder `kits` (none: there are none). The kits are Windows programs, but FSR's
    /// upscaler, which Linux has built from AMD's open source, and NVIDIA's DLSS there: frame
    /// generation is offered on Windows only, and on a Mac no kit.
    fn of(kits: Option<&std::path::Path>) -> KitFiles {
        let Some(kits) = kits.filter(|_| cfg!(any(windows, target_os = "linux"))) else { return KitFiles::default() };
        let usable = |name| sb4_hd::upscaler_usable(kits, name);
        let generates = |name| cfg!(windows) && sb4_hd::frame_generation_fetched(kits, name);
        let fsr = usable("fsr");
        let fsr4 = fsr && (cfg!(windows) || sb4_hd::modular_fsr(kits).is_some());
        KitFiles { fsr, fsr4, xess: usable("xess"), dlss: usable("dlss"), fsr_frame_generation: generates("fsr"), dlss_frame_generation: generates("dlss") }
    }
}

/// What a look at the game paths and the folders beside the launcher found: everything that asks
/// the disk, so that it can be made on a thread of its own.
pub struct Looked {
    checks: GameChecks,
    files_version: Option<sb4_settings::Region>,
    disc_version: Option<sb4_settings::Region>,
    game_exe: PathBuf,
    game_built: bool,
    /// The app's word on the program, where the launcher is an app's.
    program: Option<Program>,
    hd_pack: Option<PathBuf>,
    kits: Option<PathBuf>,
    kit_files: KitFiles,
}

impl Looked {
    /// Looks at `game`'s paths, and for the game's program (`game_exe` is where it was).
    fn of(game: &sb4_settings::GameSettings, game_exe: &std::path::Path, host: Option<&Host>) -> Looked {
        let checks = GameChecks::run(game);
        let files_version = crate::gamefiles::chosen_version(game);
        let disc_version = game.disc_image.as_deref().and_then(crate::gamefiles::disc_image_version);
        if let Some(host) = host {
            let program = host.program();
            return Looked {
                checks,
                files_version,
                disc_version,
                game_built: program.is_ready(),
                game_exe: program_file(&program, host),
                program: Some(program),
                hd_pack: host.hd_pack(),
                kits: None,
                kit_files: KitFiles::default(),
            };
        }
        let dir = launcher_dir();
        let kits = dir.as_deref().and_then(find_kits);
        let kit_files = KitFiles::of(kits.as_deref());
        // The game may be built while the launcher is open; look again where it could appear,
        // unless the settings say where it is.
        if let Some(chosen) = &game.game_program {
            return Looked {
                checks,
                files_version,
                disc_version,
                game_built: chosen.is_file(),
                game_exe: chosen.clone(),
                program: None,
                hd_pack: dir.as_deref().and_then(find_hd_pack),
                kits,
                kit_files,
            };
        }
        let mut game_exe = game_exe.to_path_buf();
        if !game_exe.is_file()
            && let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()))
        {
            let found = find_game_exe(&dir);
            if found.is_file() {
                game_exe = found;
            }
        }
        Looked {
            checks,
            files_version,
            disc_version,
            game_built: game_exe.is_file(),
            game_exe,
            program: None,
            hd_pack: dir.as_deref().and_then(find_hd_pack),
            kits,
            kit_files,
        }
    }
}

/// The program's file, or where an app would have it.
fn program_file(program: &Program, host: &Host) -> PathBuf {
    match program {
        Program::Ready(path) => path.clone(),
        _ => host.home().join("import").join("libmain.so"),
    }
}

/// Seconds after the last change before settings are written by themselves.
pub const AUTOSAVE_SECONDS: f64 = 0.6;

/// Seconds between two looks at which monitors and sound devices there are, while the settings
/// are up.
const DEVICES_SECONDS: f64 = 3.0;

/// Seconds each world's sky stays behind the screens, and how long one takes to blend into the
/// next.
pub const SKY_SECONDS: f64 = 10.0;
pub const SKY_FADE: f64 = 2.0;

/// Which world's sky is behind the screens: the one blending in, the one it replaces, and when
/// the blend began.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sky {
    pub from: usize,
    pub to: usize,
    pub since: f64,
}

impl Sky {
    /// How far the newer sky has blended in, 0 to 1.
    pub fn blend(&self, now: f64) -> f32 {
        ((now - self.since) / SKY_FADE).clamp(0.0, 1.0) as f32
    }

    /// Starts blending to world `index` (counting from 0) unless it is already showing.
    pub fn show(&mut self, index: usize, now: f64) {
        if index != self.to {
            self.from = self.to;
            self.to = index;
            self.since = now;
        }
    }

    /// Every [`SKY_SECONDS`], blends to another of the `count` worlds, picked at random.
    pub fn advance(&mut self, now: f64, count: usize) {
        if count == 0 || now - self.since < SKY_SECONDS {
            return;
        }
        if count == 1 {
            self.show(0, now);
            return;
        }
        // A world other than the one showing, chosen by mixing the time's bits.
        let mut x = now.to_bits() ^ 0x9E37_79B9_7F4A_7C15;
        x ^= x >> 30;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 31;
        let others = (x % (count as u64 - 1)) as usize;
        let next = (self.to.min(count - 1) + 1 + others) % count;
        self.show(next, now);
    }
}

/// Which path a file dialog is choosing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathTarget {
    ExtractedDir,
    DiscImage,
    CommonKey,
    GameProgram,
    ModsDir,
    /// The folder of the player's own texture pack (Graphics settings).
    TexturePack,
}

/// An open drop-down list.
pub use sb4_look::page::Popup;

/// A message the player must dismiss.
pub struct Modal {
    pub title: String,
    pub lines: Vec<String>,
}

pub struct State {
    pub settings: Settings,
    /// The settings as last written to disk, to tell whether there are unsaved changes.
    pub saved: Settings,
    pub settings_path: PathBuf,
    pub screen: Screen,
    pub tab: Tab,
    pub checks: GameChecks,
    /// The version of the game the chosen files are (the game's program must be built for it).
    pub files_version: Option<sb4_settings::Region>,
    /// The version the chosen disc image is, where it can be read.
    pub disc_version: Option<sb4_settings::Region>,
    pub monitors: Vec<Monitor>,
    pub audio_devices: Vec<String>,
    /// Both lists being read again on a thread, and when that was last begun.
    devices_job: Option<Receiver<(Vec<Monitor>, Vec<String>)>>,
    devices_checked: f64,
    /// The graphics cards the game could draw with, by name (those Vulkan lists).
    pub gpus: Vec<String>,
    /// How far a phone's cutouts and rounded corners reach into the window, in points: left, top,
    /// right, bottom. Nothing elsewhere.
    pub insets: [f32; 4],
    /// One of them traces rays (Vulkan's ray queries): the game can path trace.
    pub ray_tracing: bool,
    pub popup: Option<Popup>,
    /// The item picked from a drop-down list, waiting for the control that opened it.
    pub popup_result: Option<(Id, usize)>,
    pub modal: Option<Modal>,
    /// A short message and the time it disappears.
    pub toast: Option<(String, f64)>,
    pub capture: Option<Capture>,
    /// A file dialog running on its own thread.
    pub dialog: Option<(PathTarget, Receiver<Option<PathBuf>>)>,
    /// The app the launcher is the screen of, where it is one's (Android).
    pub host: Option<Host>,
    /// Its word on the game's program.
    pub program: Option<Program>,
    /// What the app was asked for from the Game Files screen (see `app_files`).
    pub app: crate::app_files::AppFiles,
    /// Where the game program is expected: next to the launcher.
    pub game_exe: PathBuf,
    pub game_built: bool,
    /// The finished HD texture pack, when `sb4 build` has made one.
    pub hd_pack: Option<PathBuf>,
    /// How many textures the chosen texture pack folder has pictures for, once counted, and
    /// the folder that count is of.
    pub texture_pack_files: Option<(PathBuf, usize)>,
    /// A count being made on its own thread: a large pack has thousands of files.
    texture_pack_count: Option<(PathBuf, Receiver<usize>)>,
    /// Where the game writes dumped textures (see `Settings::texture_dump_dir`).
    pub texture_dump: PathBuf,
    /// The folder `sb4 build` fetched the upscaler kits into, if it has.
    pub kits: Option<PathBuf>,
    /// What is in it, by the last look at the disk (see [`State::kit_files`]).
    kit_files: Option<(Option<PathBuf>, KitFiles)>,
    /// The look is being read from the game files right now.
    pub look_loading: bool,
    /// When the screen last changed, for the transition.
    pub screen_changed: f64,
    /// The world sky behind the screens.
    pub sky: Sky,
    /// The menu cursor of each screen.
    pub cursors: [usize; 6],
    /// Where the Game Files menu's Back item was when it was last drawn: Change Version comes and goes
    /// before it, and the cursor that was on Back stays on Back.
    pub files_back: usize,
    /// What the Updates menu's cursor was on when it was last drawn, and at which line: lines come
    /// and go above it, and it stays on what it was on.
    pub updates_on: Option<(u8, usize)>,
    /// The Mods screen's lists and downloads.
    pub mods: crate::mods_page::ModsPage,
    /// Checking for and installing new versions.
    pub updates: crate::updates::Updates,
    pub focus: Focus,
    /// The panel row the keyboard or gamepad is on, and how many rows the panel had last frame.
    pub row: usize,
    pub row_count: usize,
    /// The row must be scrolled into view.
    pub row_moved: bool,
    /// On the controls page: the keyboard (0) or gamepad (1) column.
    pub bind_column: usize,
    /// For writing settings by themselves: what they were last frame, when they last changed,
    /// and when they were last written.
    last_seen: Settings,
    changed_at: f64,
    pub saved_at: Option<f64>,
    /// When the settings file was last looked at for settings the game changed, and when it
    /// was last written then.
    disk_checked: f64,
    disk_modified: Option<std::time::SystemTime>,
    /// The game the launcher started is running: the screens give way to the "playing now" one.
    pub game_running: bool,
    // Requests the app shell acts on after drawing.
    pub want_play: bool,
    /// The Display page's Calibrate HDR button was pressed: the game is to show the calibration.
    pub calibrate_hdr: bool,
    /// Bring the running game's window to the front.
    pub want_show_game: bool,
    pub want_quit: bool,
    pub want_reload_look: bool,
    /// Music to switch to: a stream under `files/`, or empty for the title music.
    pub want_track: Option<String>,
    /// The game's save: what the Game Files screen shows of it and its lists and questions.
    pub saves: crate::saves::SaveUi,
    /// What the extracted folder lacks of its disc's files, with the folder it was counted for
    /// (`gamefiles::missing_files`): counted when the folder is chosen, the first time the paths
    /// are looked at and at Play, not each time they are looked at again.
    pub files_scan: Option<(PathBuf, Option<String>)>,
    /// The folder being counted on a thread of its own, and where its count arrives (the first
    /// count of a start was waited for before the first picture).
    files_job: Option<(PathBuf, Receiver<Option<String>>)>,
    /// A look at the game paths being made on a thread of its own (see [`State::look_at_paths_later`]),
    /// with the paths it was started for.
    paths_job: Option<(sb4_settings::GameSettings, Receiver<Looked>)>,
    /// The disc image being extracted into a folder beside the launcher (Extract Disc).
    pub extraction: Option<crate::extract::Job>,
    /// The HD texture pack: what is there, a build under way, removing it.
    pub hd: crate::hdpack::Manager,
}

/// What is said in an app that has no game program.
pub const PROGRAM_NEEDED: &str = "The game program is made on your computer from your own disc. Import the game bundle that has it on the Game Files screen.";

/// What is said in an app whose game program is of another version than the files.
pub fn version_words(files: sb4_settings::Region, program: sb4_settings::Region) -> String {
    format!("Your game files are the {} version, and the game program is for the {} version. Import a game bundle made from your disc.", files.name(), program.name())
}

/// File name of the game program the launcher starts.
pub fn game_exe_name() -> &'static str {
    if cfg!(windows) {
        "sb4-game.exe"
    } else {
        "sb4-game"
    }
}

/// Where the game program is, or where it is expected. A release puts it beside the launcher;
/// in a development checkout the launcher is in `target/<profile>` and the game builds into
/// its own workspace at `game/target/<profile>`.
pub fn find_game_exe(launcher_dir: &std::path::Path) -> PathBuf {
    let beside = launcher_dir.join(game_exe_name());
    let profile = launcher_dir
        .file_name()
        .map(PathBuf::from)
        .unwrap_or_default();
    let checkout = launcher_dir.parent().and_then(|target| target.parent());
    let mut candidates = vec![beside.clone()];
    if let Some(root) = checkout {
        candidates.push(
            root.join("game")
                .join("target")
                .join(&profile)
                .join(game_exe_name()),
        );
        candidates.push(
            root.join("game")
                .join("target")
                .join("release")
                .join(game_exe_name()),
        );
    }
    if let Some(built) = candidates.iter().find(|p| p.is_file()) {
        return built.clone();
    }
    // Not built yet: in a checkout it will be in the game's own workspace, and its save beside it.
    match checkout {
        Some(root) if root.join("game").join("Cargo.toml").is_file() => candidates.swap_remove(1),
        _ => beside,
    }
}

/// The folder the launcher's program counts as being in, to find what lies beside it or in its
/// checkout (the HD texture pack, the kits, the extracted game). For a program in an app bundle
/// that is the folder that holds the bundle (`target/release` for the one `sb4 build` makes),
/// since nothing is kept inside a signed bundle.
pub fn launcher_dir() -> Option<PathBuf> {
    program_dir(&std::env::current_exe().ok()?)
}

fn program_dir(exe: &std::path::Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") && let Some(app) = sb4_settings::app_bundle(exe) {
        return app.parent().map(PathBuf::from);
    }
    exe.parent().map(PathBuf::from)
}

/// The folder a new extraction of the game is made in: beside the launcher, or for an app bundle
/// outside a checkout (in `/Applications`, say, where nothing can be written) the folder of the
/// settings.
pub fn extraction_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = program_dir(&exe)?;
    let in_checkout = dir.parent().and_then(std::path::Path::parent).is_some_and(|root| root.join("game").join("Cargo.toml").is_file());
    if cfg!(target_os = "macos") && sb4_settings::app_bundle(&exe).is_some() && !in_checkout {
        return Some(Settings::default_dir());
    }
    Some(dir)
}

/// The finished HD texture pack: `hd/pack` beside the launcher, else in the development checkout
/// it was built in (the launcher being in `target/<profile>`).
pub fn find_hd_pack(launcher_dir: &std::path::Path) -> Option<PathBuf> {
    let checkout = launcher_dir.parent().and_then(|target| target.parent());
    [Some(launcher_dir), checkout]
        .into_iter()
        .flatten()
        .map(sb4_hd::pack_dir_in_checkout)
        .find(|dir| sb4_hd::is_complete(dir))
}

/// The upscaler kits' folder, as the game finds it: `hd/kits` beside the launcher (and the game),
/// else in the development checkout it was built in.
pub fn find_kits(launcher_dir: &std::path::Path) -> Option<PathBuf> {
    let checkout = launcher_dir.parent().and_then(|target| target.parent());
    [Some(launcher_dir), checkout]
        .into_iter()
        .flatten()
        .map(sb4_hd::kits_dir_in_checkout)
        .find(|dir| dir.is_dir() || (cfg!(target_os = "linux") && sb4_hd::modular_fsr(dir).is_some()))
}

/// In a development checkout, the folder the tools extract the disc into (`extracted/` at the
/// checkout root), when it holds a usable game. Lets a first run start with the game's look
/// without anyone having to browse for the folder.
pub fn find_checkout_game_folder(launcher_dir: &std::path::Path) -> Option<PathBuf> {
    let root = launcher_dir.parent()?.parent()?;
    let folder = root.join("extracted");
    crate::gamefiles::check_extracted_dir(Some(&folder))
        .is_usable()
        .then_some(folder)
}

/// When `path` was last written, if it can be told.
fn modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl State {
    pub fn new(settings_path: PathBuf) -> State {
        State::in_app(settings_path, None)
    }

    /// The same for a launcher that is the screen of the app `host`: the game, its program and all
    /// the rest are in the app's folder.
    pub fn in_app(settings_path: PathBuf, host: Option<Host>) -> State {
        // A file that cannot be read at all gives the defaults, which are soon written over it: what
        // it held is kept beside it, and the player is told.
        let unreadable = Settings::keep_unreadable(&settings_path);
        let settings = Settings::load_or_default_from(&settings_path);
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let launcher_dir = launcher_dir().unwrap_or_else(|| exe_dir.clone());
        let program = host.as_ref().map(Host::program);
        let game_exe = match (&host, &program) {
            (Some(host), Some(program)) => program_file(program, host),
            _ => settings.game.game_program.clone().unwrap_or_else(|| find_game_exe(&exe_dir)),
        };
        let monitors = crate::monitors::enumerate();
        // Written with the next change, or as the game is started.
        let mut settings = settings;
        sb4_look::settings::adopt_monitor(&mut settings.display, &monitors);
        let disk_modified = modified(&settings_path);
        let mut updates = crate::updates::Updates::new(&settings_path);
        if host.is_some() {
            // An app is updated as one, by the system.
            updates.checkout = Err(crate::updates::git::UpdateError::NotCheckout);
        }
        let texture_dump = Settings::texture_dump_dir(&settings_path);
        State {
            checks: GameChecks::run(&settings.game),
            files_version: crate::gamefiles::chosen_version(&settings.game),
            disc_version: settings.game.disc_image.as_deref().and_then(crate::gamefiles::disc_image_version),
            saved: settings.clone(),
            last_seen: settings.clone(),
            settings,
            settings_path,
            screen: Screen::Home,
            tab: Tab::Display,
            sky: Sky {
                from: 0,
                to: 0,
                since: -SKY_FADE,
            },
            cursors: [0; 6],
            files_back: 0,
            updates_on: None,
            mods: Default::default(),
            updates,
            focus: Focus::Menu,
            row: 0,
            row_count: 0,
            row_moved: false,
            bind_column: 0,
            changed_at: 0.0,
            saved_at: None,
            disk_checked: f64::NEG_INFINITY,
            disk_modified,
            want_track: None,
            monitors,
            audio_devices: Vec::new(),
            devices_job: None,
            devices_checked: f64::NEG_INFINITY,
            gpus: Vec::new(),
            insets: [0.0; 4],
            ray_tracing: false,
            popup: None,
            popup_result: None,
            modal: unreadable.map(|copy| Modal {
                title: "Settings file damaged".into(),
                lines: vec![
                    "Your settings file could not be read, so the launcher started with the standard settings.".into(),
                    format!("The damaged file was kept: {}", copy.display()),
                ],
            }),
            toast: None,
            capture: None,
            dialog: None,
            game_built: program.as_ref().map_or_else(|| game_exe.is_file(), Program::is_ready),
            game_exe,
            program,
            app: Default::default(),
            hd_pack: match &host {
                Some(host) => host.hd_pack(),
                None => find_hd_pack(&launcher_dir),
            },
            texture_pack_files: None,
            texture_pack_count: None,
            texture_dump,
            kits: if host.is_some() { None } else { find_kits(&launcher_dir) },
            kit_files: None,
            look_loading: false,
            screen_changed: 0.0,
            game_running: false,
            want_play: false,
            calibrate_hdr: false,
            want_show_game: false,
            want_quit: false,
            want_reload_look: false,
            saves: Default::default(),
            files_scan: None,
            files_job: None,
            paths_job: None,
            extraction: None,
            hd: crate::hdpack::Manager::new(if host.is_some() { None } else { crate::hdpack::find_root(&launcher_dir) }),
            host,
        }
    }

    /// When no game files have been chosen yet and the launcher runs from a development
    /// checkout that has an extracted game, starts with that folder filled in (not yet saved).
    /// In an app the game's folder is always the app's own.
    pub fn adopt_checkout_game_folder(&mut self) {
        if let Some(host) = &self.host {
            let folder = Some(host.game_folder()).filter(|folder| folder.is_dir());
            if self.settings.game.extracted_dir != folder {
                self.set_path(PathTarget::ExtractedDir, folder);
            }
            return;
        }
        if self.settings.game.source().is_some() {
            return;
        }
        let Some(dir) = launcher_dir() else { return };
        if let Some(folder) = find_checkout_game_folder(&dir) {
            self.set_path(PathTarget::ExtractedDir, Some(folder));
        }
    }

    /// Writes the game section now in the settings (the game folder, and the disc image and key
    /// it may have come from) to the settings file straight away, leaving every other unsaved
    /// change alone, so the next start finds the game without asking.
    pub fn remember_game_folder(&mut self) {
        // What the game's own menu wrote a moment ago, not yet followed, is taken in first, so
        // that it is not written over.
        self.take_in_disk();
        let mut on_disk = self.saved.clone();
        // With the disc image and key it may have come from.
        on_disk.game = self.settings.game.clone();
        if on_disk.save_to(&self.settings_path).is_ok() {
            self.saved = on_disk;
        }
    }

    /// Points the display settings at the primary monitor and its desktop resolution.
    pub fn use_desktop_resolution(&mut self) {
        sb4_look::settings::use_desktop_resolution(&mut self.settings.display, &self.monitors);
    }

    pub fn dirty(&self) -> bool {
        self.settings != self.saved
    }

    /// Writes the settings file.
    pub fn save(&mut self) -> Result<(), SettingsError> {
        self.settings.sanitize();
        self.settings.save_to(&self.settings_path)?;
        self.saved = self.settings.clone();
        self.last_seen = self.settings.clone();
        Ok(())
    }

    /// Writes the settings by themselves a moment after the last change, unless something is
    /// still being changed (`busy`: a slider held, a prompt or list open). Returns true when it
    /// wrote them.
    pub fn autosave(&mut self, now: f64, busy: bool) -> bool {
        if self.settings != self.last_seen {
            self.last_seen = self.settings.clone();
            self.changed_at = now;
        }
        if !self.dirty() || busy || now - self.changed_at < AUTOSAVE_SECONDS {
            return false;
        }
        // What the game's own settings menu wrote a moment ago, on other pages, is kept.
        self.take_in_disk();
        match self.save() {
            Ok(()) => {
                self.saved_at = Some(now);
                true
            }
            Err(e) => {
                // Say so once, and try again a little later.
                self.changed_at = now + 10.0;
                self.show_toast(format!("Couldn't save settings: {e}"), now);
                false
            }
        }
    }

    /// Writes a change that [`State::autosave`] was still waiting to write, as the launcher closes.
    pub fn save_before_closing(&mut self) {
        if self.dirty() {
            self.take_in_disk();
            let _ = self.save();
        }
    }

    /// Takes in settings changed in the settings file by the game's own settings menu (looked
    /// for once a second), page by page, unless that page has changes of its own not yet
    /// written: else the launcher's next save would put the old ones back. Returns true when
    /// it took any.
    pub fn follow_disk(&mut self, now: f64) -> bool {
        if now - self.disk_checked < 1.0 {
            return false;
        }
        self.disk_checked = now;
        self.take_in_disk()
    }

    /// [`State::follow_disk`], without waiting for its next look.
    pub fn look_at_disk_now(&mut self) {
        self.disk_checked = f64::NEG_INFINITY;
    }

    /// Takes in what the settings file has that the launcher did not write, if the file was
    /// written since it was last looked at.
    fn take_in_disk(&mut self) -> bool {
        let modified = modified(&self.settings_path);
        if modified == self.disk_modified {
            return false;
        }
        // One that cannot be read just now (something else has it open) is looked at again.
        let Ok(on_disk) = Settings::load_from(&self.settings_path) else {
            return false;
        };
        self.disk_modified = modified;
        let mut took = false;
        macro_rules! follow {
            ($($part:ident).+) => {
                if on_disk.$($part).+ != self.saved.$($part).+ && self.settings.$($part).+ == self.saved.$($part).+ {
                    self.settings.$($part).+ = on_disk.$($part).+.clone();
                    self.last_seen.$($part).+ = on_disk.$($part).+.clone();
                    self.saved.$($part).+ = on_disk.$($part).+.clone();
                    took = true;
                }
            };
        }
        follow!(display);
        follow!(graphics);
        follow!(audio);
        follow!(input);
        follow!(vr);
        follow!(play);
        // Of the launcher's own table, the music switch alone is on a settings page (Audio).
        follow!(launcher.mute_music);
        took
    }

    /// The menu cursor of the screen that is up.
    pub fn cursor(&mut self) -> &mut usize {
        &mut self.cursors[self.screen.index()]
    }

    /// Moves the keyboard and gamepad into the panel's rows, starting at the top.
    pub fn enter_panel(&mut self) {
        self.focus = Focus::Panel;
        self.row = 0;
        self.row_moved = true;
    }

    /// Moves the panel row by `delta`, staying within the rows the panel has.
    pub fn move_row(&mut self, delta: i32) {
        let last = self.row_count.saturating_sub(1) as i32;
        self.row = (self.row as i32 + delta).clamp(0, last) as usize;
        self.row_moved = true;
    }

    /// Does everything Play needs short of starting the program: re-checks the game files,
    /// saves the settings, and makes sure the game program exists. Returns the program to start,
    /// or shows a message saying what is missing and returns `None`.
    pub fn prepare_play(&mut self, now: f64, again: bool) -> Option<PathBuf> {
        self.want_play = false;
        // The program is being written: whatever it says now, it is not one to start (and it could
        // not be replaced under a game that runs).
        if self.updates.change.running() {
            self.show_modal("Not now", vec!["The game is being built for another version.".into(), "Play when it is done.".into()]);
            return None;
        }
        if self.hd.building() {
            self.show_toast("The HD texture pack is being made on the same graphics card: the game may run slowly.", now);
        }
        // Every file counted again: one may have gone since the folder was chosen. (Not for the
        // game started again right after it ran from the same files: that counting was half a
        // second of waiting.)
        if !again {
            self.files_scan = None;
        }
        self.refresh_checks_now();
        if !self.checks.ready() && self.host.is_some() {
            self.show_modal("Game files needed", vec!["Import your game bundle or extract your disc image on the Game Files screen, then press Play again.".into()]);
            self.go(Screen::Files, now);
            return None;
        }
        if !self.checks.ready() {
            let summary = self.checks.summary();
            self.show_modal(
                "Game files needed",
                vec![
                    summary,
                    "Choose them on the Game Files screen, then press Play again.".into(),
                ],
            );
            self.go(Screen::Files, now);
            return None;
        }
        // What the game's own settings menu wrote since the file was last looked at (it may
        // have just asked to be restarted): taken in first, or the save would undo it.
        self.take_in_disk();
        if let Err(e) = self.save() {
            self.show_modal("Couldn't save settings", vec![e.to_string()]);
            return None;
        }
        match &self.program {
            Some(Program::Ready(_)) => {
                // Another version's program would refuse these files, and none can be made here.
                if let Some((files, program)) = self.version_mismatch() {
                    self.show_modal("The game can't start", vec![version_words(files, program)]);
                    return None;
                }
                // In an app on an Adreno 7xx, a word on Qualcomm's driver first (`app_driver`).
                if !again
                    && let Some(host) = self.host.clone()
                    && self.driver_note_due(&host)
                {
                    self.app.driver_note = Some(0);
                    return None;
                }
                return Some(self.game_exe.clone());
            }
            Some(program) => {
                let why = match program {
                    Program::Unusable(why) => *why,
                    _ => PROGRAM_NEEDED,
                };
                self.show_modal("Game program needed", vec![why.into()]);
                self.go(Screen::Files, now);
                return None;
            }
            None => {}
        }
        if !self.game_exe.is_file() {
            self.show_modal(
                "Game not built yet",
                vec![
                    "The game program hasn't been built yet, so there is nothing to start.".into(),
                    "Your settings are saved and will be used once it exists.".into(),
                    format!("Expected: {}", self.game_exe.display()),
                ],
            );
            return None;
        }
        // The game's program is of one version and refuses the files of another: it is changed
        // first, with the player's yes where that means building it.
        let program = self.game_exe.clone();
        if let (Some(files), Some(built)) = (self.files_version, self.updates.change.built.region_now(&program))
            && files != built
        {
            self.ask_version_change(files, now);
            return None;
        }
        Some(self.game_exe.clone())
    }

    /// Whether Extract Disc is to be offered: the image can be read, and the game folder is not a
    /// whole one of the same version. (A folder that plays is never replaced by its own version, but a
    /// player who owns another version's disc has no other way to its folder here.)
    pub fn can_extract_now(&self) -> bool {
        let other_version = self.disc_version.is_some_and(|disc| Some(disc) != self.files_version);
        self.extraction.is_none() && self.checks.can_extract() && (!self.checks.ready() || other_version)
    }

    /// Starts taking the game out of the chosen disc image into a new folder beside the launcher
    /// (Extract Disc on the Game Files screen), when the image can be read and nothing is being
    /// extracted already.
    pub fn start_extraction(&mut self, now: f64) {
        if !self.can_extract_now() {
            return;
        }
        let Some(image) = self.settings.game.disc_image.clone() else { return };
        let Some(dir) = extraction_dir() else {
            self.show_modal("Couldn't extract the game", vec!["The launcher's own folder can't be told.".into()]);
            return;
        };
        let dest = crate::extract::destination(&dir);
        let mut job = crate::extract::Job::start(image.into(), self.settings.game.common_key.clone(), dest.into());
        job.folder_before = self.settings.game.extracted_dir.clone();
        self.extraction = Some(job);
        self.show_toast("Extracting the game from your disc image", now);
    }

    /// Takes in an extraction that has ended: its folder becomes the game folder, saved to the
    /// settings file at once, unless another folder was chosen while it ran, which stays; or
    /// what went wrong is shown.
    pub fn poll_extraction(&mut self, now: f64) {
        let Some(job) = &self.extraction else { return };
        let Some(outcome) = job.finished() else { return };
        let (dest, before) = (job.dest.clone(), job.folder_before.clone());
        self.extraction = None;
        self.app.forget_picked();
        match outcome {
            Ok(_) if self.host.is_some() => {
                self.settings.game.extracted_dir = Some(dest);
                self.game_files_replaced();
                self.show_toast("Your game files are in place.", now);
            }
            Ok(summary) if self.settings.game.extracted_dir == before => {
                self.set_path(PathTarget::ExtractedDir, Some(dest.clone()));
                self.remember_game_folder();
                self.show_toast(format!("Game extracted: {} files, in {}", summary.files, dest.display()), now);
            }
            Ok(_) => self.show_toast(
                format!("Game extracted into {}; the folder you chose meanwhile stays the game folder", dest.display()),
                now,
            ),
            Err(why) => self.show_modal("Couldn't extract the game", vec![why]),
        }
    }

    /// Whether the game's process is there, whoever started it.
    pub(crate) fn game_process_up(&self) -> bool {
        match &self.host {
            Some(host) => host.playing(),
            None => crate::saves::process_running(&self.game_exe).is_some(),
        }
    }

    pub fn show_toast(&mut self, text: impl Into<String>, now: f64) {
        sb4_look::page::show_toast(&mut self.toast, text, now);
    }

    pub fn show_modal(&mut self, title: &str, lines: Vec<String>) {
        self.popup = None;
        self.modal = Some(Modal {
            title: title.to_string(),
            lines,
        });
    }

    pub fn go(&mut self, screen: Screen, now: f64) {
        if self.screen != screen {
            self.screen = screen;
            self.screen_changed = now;
            self.popup = None;
            self.focus = Focus::Menu;
            self.row = 0;
        }
    }

    /// What of a phone's `screen` its rounded corners and its camera leave free: where the screens'
    /// lines go. (The sky is behind all of it.)
    pub fn clear_of_insets(&self, screen: egui::Rect) -> egui::Rect {
        let [left, top, right, bottom] = self.insets;
        egui::Rect::from_min_max(screen.min + egui::vec2(left, top), screen.max - egui::vec2(right, bottom))
    }

    /// Looks at the game paths again. The files the folder lacks are counted on a thread of its
    /// own, when they are not known: nothing is said of them until the count is in.
    pub fn refresh_checks(&mut self) {
        self.check(false);
    }

    /// As [`State::refresh_checks`], waiting for the count of the files if it is to be made.
    pub fn refresh_checks_now(&mut self) {
        self.check(true);
    }

    fn check(&mut self, wait: bool) {
        // A look begun on a thread is of what was, and this one is of what is.
        self.paths_job = None;
        let looked = Looked::of(&self.settings.game, &self.game_exe, self.host.as_ref());
        self.take_in(looked, wait);
    }

    /// For a test that puts a kit there: it is looked for again.
    #[cfg(all(test, target_os = "linux"))]
    pub fn forget_kit_files(&mut self) {
        self.kit_files = None;
    }

    /// Which of the upscalers' kits there are: as the last look at the paths found them, and not
    /// asked of the disk in every picture of the Settings page.
    pub fn kit_files(&mut self) -> KitFiles {
        match &self.kit_files {
            Some((kits, files)) if *kits == self.kits => *files,
            _ => {
                let files = KitFiles::of(self.kits.as_deref());
                self.kit_files = Some((self.kits.clone(), files));
                files
            }
        }
    }

    /// Looks at the game paths again on a thread of its own, if no such look is under way: the
    /// disk is asked many times (the folder's files, the disc image's header, the HD pack's list),
    /// and a drive that is busy (a pack being written, a virus scan) takes tens of milliseconds
    /// and more for each, which the screen must not wait for. Taken in by
    /// [`State::take_paths_look`], a few frames later.
    pub fn look_at_paths_later(&mut self) {
        if self.paths_job.is_some() {
            return;
        }
        let (game, exe, host) = (self.settings.game.clone(), self.game_exe.clone(), self.host.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Looked::of(&game, &exe, host.as_ref()));
        });
        self.paths_job = Some((self.settings.game.clone(), rx));
    }

    /// Takes in the look that [`State::look_at_paths_later`] began, once it is made. One made for
    /// paths that have been changed since is of no use: it is left out, and the next look is of
    /// the paths as they are.
    pub fn take_paths_look(&mut self) {
        let Some((paths, rx)) = &self.paths_job else { return };
        match rx.try_recv() {
            Ok(looked) => {
                let current = *paths == self.settings.game;
                self.paths_job = None;
                if current {
                    self.take_in(looked, false);
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.paths_job = None,
        }
    }

    /// Makes what a look at the paths found what the launcher knows.
    fn take_in(&mut self, looked: Looked, wait: bool) {
        let Looked { checks, files_version, disc_version, game_exe, game_built, program, hd_pack, kits, kit_files } = looked;
        self.kit_files = Some((kits.clone(), kit_files));
        // A count made meanwhile, for the folder that is chosen still.
        if let Some((folder, job)) = &self.files_job {
            match job.try_recv() {
                Ok(missing) => {
                    if self.settings.game.extracted_dir.as_ref() == Some(folder) {
                        self.files_scan = Some((folder.clone(), missing));
                    }
                    self.files_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.files_job = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let missing = match (&checks.extracted_dir, &self.settings.game.extracted_dir) {
            (crate::gamefiles::Check::Good(_), Some(folder)) => match &self.files_scan {
                Some((counted, missing)) if counted == folder => missing.clone(),
                _ if wait => {
                    let missing = crate::gamefiles::GameDir::locate(folder).and_then(|game| crate::gamefiles::missing_files(&game));
                    self.files_scan = Some((folder.clone(), missing.clone()));
                    // A count still going on in the background is older than this one: were it
                    // taken in when it ends, it would put back what it found.
                    self.files_job = None;
                    missing
                }
                _ => {
                    if self.files_job.as_ref().is_none_or(|(counting, _)| counting != folder) {
                        let (tx, rx) = std::sync::mpsc::channel();
                        let counting = folder.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(crate::gamefiles::GameDir::locate(&counting).and_then(|game| crate::gamefiles::missing_files(&game)));
                        });
                        self.files_job = Some((folder.clone(), rx));
                    }
                    None
                }
            },
            _ => None,
        };
        self.checks = checks.with_missing_files(missing);
        let version_before = self.files_version;
        self.files_version = files_version;
        // The HD pack's lack of textures is of the version chosen: asked again for this one.
        if self.files_version != version_before {
            self.hd.files_changed();
        }
        self.disc_version = disc_version;
        self.game_exe = game_exe;
        self.game_built = game_built;
        self.program = program;
        self.hd_pack = hd_pack;
        self.kits = kits;
    }

    /// Draws the launcher's pictures from the HD texture pack, when there is one.
    pub fn use_hd_pack(&self) {
        crate::formats::hd::use_pack(self.hd_pack.as_deref());
    }

    pub fn path_editable(&self, target: PathTarget) -> bool {
        match target {
            PathTarget::GameProgram => !self.game_running && !self.saves.busy() && !self.updates.busy(),
            PathTarget::ModsDir => !self.mods.busy(),
            _ => true,
        }
    }

    /// Sets one of the game paths and re-checks them.
    pub fn set_path(&mut self, target: PathTarget, path: Option<PathBuf>) {
        if !self.path_editable(target) {
            return;
        }
        let game = &mut self.settings.game;
        match target {
            PathTarget::GameProgram => {
                game.game_program = path;
                // The previous program can still exist after Clear. Do not reuse it.
                if game.game_program.is_none() {
                    self.game_exe = find_game_exe(&launcher_dir().unwrap_or_else(|| PathBuf::from(".")));
                }
                self.saves.changed();
            }
            PathTarget::ModsDir => {
                if game.mods_dir != path {
                    game.mods_dir = path;
                    self.mods = Default::default();
                    self.refresh_mods();
                }
                return;
            }
            PathTarget::ExtractedDir => {
                game.extracted_dir = path;
                self.want_reload_look = true;
                self.files_scan = None;
            }
            PathTarget::DiscImage => game.disc_image = path,
            PathTarget::CommonKey => game.common_key = path,
            PathTarget::TexturePack => {
                // Choosing a folder is asking for the pack: it is switched on with it.
                self.settings.graphics.texture_pack |= path.is_some();
                self.settings.graphics.texture_pack_folder = path;
                // Counted afresh, even when it is the same folder again (its files may be new).
                self.texture_pack_files = None;
                self.texture_pack_count = None;
            }
        }
        self.refresh_checks();
        if target == PathTarget::GameProgram {
            self.updates.change.built.look(&self.game_exe);
        }
    }

    pub fn path(&self, target: PathTarget) -> Option<&PathBuf> {
        let game = &self.settings.game;
        match target {
            PathTarget::ExtractedDir => game.extracted_dir.as_ref(),
            PathTarget::DiscImage => game.disc_image.as_ref(),
            PathTarget::GameProgram => game.game_program.as_ref(),
            PathTarget::ModsDir => game.mods_dir.as_ref(),
            PathTarget::CommonKey => game.common_key.as_ref(),
            PathTarget::TexturePack => self.settings.graphics.texture_pack_folder.as_ref(),
        }
    }

    /// The number of textures the chosen texture pack folder has pictures for, counted on a
    /// thread of its own whenever the folder is another; `None` until it is known.
    pub fn texture_pack_count(&mut self) -> Option<usize> {
        let folder = self.settings.graphics.texture_pack_folder.clone()?;
        if let Some((counted, count)) = &self.texture_pack_files
            && *counted == folder
        {
            return Some(*count);
        }
        match &self.texture_pack_count {
            Some((counting, result)) if *counting == folder => {
                match result.try_recv() {
                    Ok(count) => {
                        self.texture_pack_files = Some((folder, count));
                        self.texture_pack_count = None;
                        return Some(count);
                    }
                    // The count's thread died: counted again at the next asking.
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => self.texture_pack_count = None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
            _ => {
                let (tx, rx) = std::sync::mpsc::channel();
                let scanned = folder.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(sb4_hd::community::Pack::scan(&scanned).len());
                });
                self.texture_pack_count = Some((folder, rx));
            }
        }
        None
    }

    /// Nothing is chosen by its path on Android: what the app is given is on the Game Files screen.
    #[cfg(target_os = "android")]
    pub fn browse(&mut self, _target: PathTarget) {}

    /// Opens the system file dialog for `target` on its own thread, so the window keeps drawing.
    #[cfg(not(target_os = "android"))]
    pub fn browse(&mut self, target: PathTarget) {
        if self.dialog.is_some() || !self.path_editable(target) {
            return;
        }
        let start = self
            .path(target)
            .and_then(|p| {
                if p.is_dir() {
                    Some(p.clone())
                } else {
                    p.parent().map(|d| d.to_path_buf())
                }
            })
            .filter(|d| d.is_dir());
        let (tx, rx) = std::sync::mpsc::channel();
        let language = self.settings.play.language;
        let say = move |text: &str| sb4_look::words::say_in(language, text);
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new();
            if let Some(dir) = start {
                dialog = dialog.set_directory(dir);
            }
            let picked = match target {
                PathTarget::GameProgram => {
                    let dialog = dialog.set_title(say("Choose the game program"));
                    #[cfg(windows)]
                    let dialog = dialog.add_filter("sb4-game.exe", &["exe"]);
                    dialog.pick_file()
                }
                PathTarget::ModsDir => dialog.set_title(say("Choose the mods folder")).pick_folder(),
                PathTarget::ExtractedDir => dialog
                    .set_title(say("Choose your extracted game folder"))
                    .pick_folder(),
                PathTarget::DiscImage => dialog
                    .set_title(say("Choose your disc image"))
                    .add_filter(say("Disc images"), &["wbfs", "iso", "rvz", "wia", "ciso"])
                    .add_filter(say("All files"), &["*"])
                    .pick_file(),
                PathTarget::CommonKey => dialog
                    .set_title(say("Choose your common key file"))
                    .add_filter(say("Key files"), &["bin", "key"])
                    .add_filter(say("All files"), &["*"])
                    .pick_file(),
                PathTarget::TexturePack => dialog
                    .set_title(say("Choose the texture pack's folder"))
                    .pick_folder(),
            };
            let _ = tx.send(picked);
        });
        self.dialog = Some((target, rx));
    }

    /// Takes the file dialog's answer once it has one.
    pub fn poll_dialog(&mut self) {
        let Some((target, rx)) = &self.dialog else {
            return;
        };
        let target = *target;
        match rx.try_recv() {
            Ok(picked) => {
                self.dialog = None;
                if let Some(path) = picked {
                    self.set_path(target, Some(path));
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.dialog = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Looks again which monitors and sound devices there are, on a thread, while the settings are
    /// up: one may have been plugged in or taken out since the launcher opened. `devices` lists
    /// the sound devices.
    pub fn refresh_devices(&mut self, now: f64, devices: fn() -> Vec<String>) {
        if let Some(job) = &self.devices_job {
            // An open list keeps what it shows: a pick from it is a place in these lists.
            if self.popup.is_some() || self.popup_result.is_some() {
                return;
            }
            match job.try_recv() {
                Ok((monitors, audio_devices)) => {
                    self.monitors = monitors;
                    self.audio_devices = audio_devices;
                    self.devices_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.devices_job = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            return;
        }
        if self.screen != Screen::Settings {
            // Looked for at once when the settings are opened.
            self.devices_checked = f64::NEG_INFINITY;
            return;
        }
        if now - self.devices_checked < DEVICES_SECONDS {
            return;
        }
        self.devices_checked = now;
        self.list_devices(devices);
    }

    /// Starts looking for the monitors and sound devices on a thread (see [`State::refresh_devices`],
    /// which takes what it finds). The launcher does so as it starts, beside its first picture, so
    /// that the sound devices are listed before anyone opens the settings.
    pub fn list_devices(&mut self, devices: fn() -> Vec<String>) {
        // Linux: SDL hears of screens coming and going as its events are read, on this thread. (On
        // Android the window reads them, which is SDL's.)
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            if cfg!(not(target_os = "android")) {
                sb4_sdl::catch_up();
            }
            let _ = sb4_look::monitors::read_through_sdl();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send((crate::monitors::enumerate(), devices()));
        });
        self.devices_job = Some(rx);
    }

    /// Advances a "press a key or button" prompt. `held` is what the keyboard and mouse are
    /// holding this frame.
    pub fn update_capture(&mut self, now: f64, held: &[InputBind], pads: &mut Pads) {
        sb4_look::settings::update_capture(&mut self.capture, &mut self.settings.input, &mut self.toast, now, held, pads);
    }

    pub fn start_capture(&mut self, kind: CaptureKind, action: Action, now: f64) {
        self.popup = None;
        self.capture = Some(Capture {
            kind,
            action,
            slot: sb4_settings::Slot::Main,
            started: now,
            armed: false,
            fresh: true,
            fast_forward: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_settings::{Key, MouseButton};

    fn state(name: &str) -> State {
        let path = std::env::temp_dir()
            .join(format!("sb4-launcher-state-{}-{name}", std::process::id()))
            .join("settings.toml");
        let _ = std::fs::remove_file(&path);
        State::new(path)
    }

    /// Takes in the look at the paths that was begun, waiting for its thread.
    fn take_the_look(s: &mut State) {
        for _ in 0..500 {
            s.take_paths_look();
            if s.paths_job.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the look at the paths did not end");
    }

    #[test]
    fn the_paths_are_looked_at_on_a_thread_and_taken_in_a_frame_later() {
        let mut s = state("paths-later");
        let missing = std::env::temp_dir().join(format!("sb4-launcher-no-such-image-{}.wbfs", std::process::id()));
        s.settings.game.disc_image = Some(missing);
        s.look_at_paths_later();
        // Nothing is taken in until the frame that takes it, and only one look is under way.
        assert_eq!(s.checks.disc_image, crate::gamefiles::Check::Empty);
        assert!(s.paths_job.is_some());
        s.look_at_paths_later();
        take_the_look(&mut s);
        assert_eq!(s.checks.disc_image, crate::gamefiles::Check::Bad("File not found".into()));
        let _ = std::fs::remove_dir_all(s.settings_path.parent().unwrap());
    }

    #[test]
    fn a_look_at_paths_that_were_changed_since_is_left_out() {
        let mut s = state("paths-stale");
        let folder = std::env::temp_dir();
        s.settings.game.disc_image = Some(folder.join(format!("sb4-launcher-stale-{}.wbfs", std::process::id())));
        s.look_at_paths_later();
        // The player chooses another before the look is taken in: it answers for the old one.
        s.settings.game.disc_image = None;
        take_the_look(&mut s);
        assert_eq!(s.checks.disc_image, crate::gamefiles::Check::Empty, "what was looked at is not what is chosen");
        // A look made for what is chosen is taken in.
        s.settings.game.disc_image = Some(folder.join(format!("sb4-launcher-stale2-{}.wbfs", std::process::id())));
        s.look_at_paths_later();
        take_the_look(&mut s);
        assert_eq!(s.checks.disc_image, crate::gamefiles::Check::Bad("File not found".into()));
        // A look made at once (a button was pressed) puts an unfinished one away.
        s.settings.game.disc_image = None;
        s.look_at_paths_later();
        s.refresh_checks();
        assert!(s.paths_job.is_none());
        assert_eq!(s.checks.disc_image, crate::gamefiles::Check::Empty);
        let _ = std::fs::remove_dir_all(s.settings_path.parent().unwrap());
    }

    #[test]
    fn save_writes_the_file_and_clears_dirty() {
        let mut s = state("save");
        assert!(!s.dirty());
        s.settings.graphics.msaa = 8;
        assert!(s.dirty());
        s.save().unwrap();
        assert!(!s.dirty());
        assert_eq!(
            Settings::load_from(&s.settings_path).unwrap().graphics.msaa,
            8
        );
        // A fresh state reads what was saved.
        assert_eq!(
            State::new(s.settings_path.clone()).settings.graphics.msaa,
            8
        );
        let _ = std::fs::remove_dir_all(s.settings_path.parent().unwrap());
    }

    #[test]
    fn keyboard_capture_waits_for_release_then_takes_the_first_input() {
        let mut s = state("kb");
        let mut pads = Pads::new();
        let click = InputBind::Mouse(MouseButton::Left);
        let q = InputBind::Key(Key::KeyQ);
        s.start_capture(CaptureKind::Keyboard, Action::A, 10.0);

        // The click that opened the prompt is still held: it must not become the binding.
        s.update_capture(10.0, &[click], &mut pads);
        assert!(s.capture.is_some());
        s.update_capture(10.1, &[click], &mut pads);
        assert!(s.capture.is_some());
        // Released: now armed.
        s.update_capture(10.2, &[], &mut pads);
        assert!(s.capture.as_ref().unwrap().armed);
        s.update_capture(10.3, &[], &mut pads);
        assert!(s.capture.is_some());
        // The next press is the binding.
        s.update_capture(10.4, &[q], &mut pads);
        assert!(s.capture.is_none());
        assert_eq!(s.settings.input.keyboard.get(Action::A), Some(q));
    }

    #[test]
    fn rebinding_to_a_used_input_unbinds_the_other_action_and_says_so() {
        let mut s = state("steal");
        let mut pads = Pads::new();
        let space = InputBind::Key(Key::Space);
        assert_eq!(s.settings.input.keyboard.get(Action::A), Some(space));
        s.start_capture(CaptureKind::Keyboard, Action::Shake, 1.0);
        s.update_capture(1.0, &[], &mut pads);
        s.update_capture(1.1, &[space], &mut pads);
        assert_eq!(s.settings.input.keyboard.get(Action::Shake), Some(space));
        assert_eq!(s.settings.input.keyboard.get(Action::A), None);
        // Jump keeps its alternate, and the message names what the input was taken from.
        assert!(s.toast.as_ref().unwrap().0.contains("Jump"));
    }

    #[test]
    fn a_device_plugged_in_later_is_listed_once_the_settings_are_open() {
        let mut s = state("devices");
        let found = || vec!["New headset".to_string()];
        let wait = |s: &mut State, now: f64| {
            for _ in 0..500 {
                s.refresh_devices(now, found);
                if s.devices_job.is_none() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait(&mut s, 1.0);
        assert!(s.audio_devices.is_empty(), "not looked for on other screens");
        s.go(Screen::Settings, 2.0);
        s.refresh_devices(2.0, found);
        // A list that is open keeps what it shows until it is closed.
        s.popup = Some(Popup { id: Id::new("list"), anchor: egui::Rect::NOTHING, items: vec![], selected: None, cursor: 0, opened_at: 2.0 });
        std::thread::sleep(std::time::Duration::from_millis(50));
        s.refresh_devices(2.1, found);
        assert!(s.audio_devices.is_empty());
        s.popup = None;
        wait(&mut s, 2.2);
        assert_eq!(s.audio_devices, ["New headset"]);
        assert!(!s.monitors.is_empty());
    }

    #[test]
    fn devices_listed_at_the_start_are_there_before_the_settings_are_opened() {
        let mut s = state("devices-at-start");
        s.list_devices(|| vec!["Speakers".to_string()]);
        for _ in 0..500 {
            // (On the home screen, which looks for nothing itself.)
            s.refresh_devices(1.0, || Vec::new());
            if s.devices_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(s.audio_devices, ["Speakers"]);
    }

    #[test]
    fn capture_times_out() {
        let mut s = state("timeout");
        let mut pads = Pads::new();
        s.start_capture(CaptureKind::Gamepad, Action::B, 5.0);
        let before = s.settings.input.gamepad.get(Action::B);
        s.update_capture(5.0 + CAPTURE_SECONDS - 0.1, &[], &mut pads);
        assert!(s.capture.is_some());
        s.update_capture(5.0 + CAPTURE_SECONDS + 0.1, &[], &mut pads);
        assert!(s.capture.is_none());
        assert_eq!(s.settings.input.gamepad.get(Action::B), before);
    }

    #[test]
    fn custom_program_and_mod_paths_survive_reload_and_clear_without_moving_files() {
        let mut s = state("custom-paths");
        let root = s.settings_path.parent().unwrap().to_owned();
        let default = s.game_exe.clone();
        let program = root.join(game_exe_name());
        let mods = root.join("My Mods");
        std::fs::create_dir_all(mods.join("Mod/Riivolution")).unwrap();
        std::fs::create_dir_all(mods.join("Documents")).unwrap();
        std::fs::write(mods.join("Mod/Riivolution/mod.XML"), b"<wiidisc/>").unwrap();
        std::fs::write(&program, b"test").unwrap();
        s.set_path(PathTarget::GameProgram, Some(program.clone()));
        s.set_path(PathTarget::ModsDir, Some(mods.clone()));
        assert_eq!(s.mods.installed, ["Mod"]);
        assert!(s.game_built && s.game_exe == program);
        s.save().unwrap();
        let mut s = State::new(s.settings_path.clone());
        assert_eq!(s.mods_dir(), mods);
        assert_eq!(s.game_exe, program);
        s.set_path(PathTarget::ModsDir, Some("My Mods".into()));
        assert_eq!(s.mods_dir(), mods);
        s.set_path(PathTarget::GameProgram, None);
        s.set_path(PathTarget::ModsDir, None);
        assert_eq!(s.game_exe, default);
        assert_eq!(s.mods_dir(), root.join("mods"));
        assert!(program.is_file() && mods.join("Mod/Riivolution/mod.XML").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn setting_paths_rechecks_and_asks_for_the_look() {
        let mut s = state("paths");
        assert!(!s.want_reload_look);
        s.set_path(
            PathTarget::DiscImage,
            Some(PathBuf::from("/no/such/image.wbfs")),
        );
        assert!(!s.want_reload_look);
        assert!(matches!(
            s.checks.disc_image,
            crate::gamefiles::Check::Bad(_)
        ));
        s.set_path(
            PathTarget::ExtractedDir,
            Some(PathBuf::from("/no/such/folder")),
        );
        assert!(s.want_reload_look);
        assert_eq!(
            s.path(PathTarget::ExtractedDir),
            Some(&PathBuf::from("/no/such/folder"))
        );
        s.set_path(PathTarget::ExtractedDir, None);
        assert_eq!(s.path(PathTarget::ExtractedDir), None);
        assert!(s.dirty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_launcher_in_an_app_bundle_looks_from_the_folder_that_holds_the_bundle() {
        let bundle = std::path::Path::new("/code/target/release/FaceShip.app");
        assert_eq!(program_dir(&bundle.join("Contents/MacOS/sb4-launcher")), Some(PathBuf::from("/code/target/release")));
        assert_eq!(program_dir(std::path::Path::new("/code/target/release/sb4-launcher")), Some(PathBuf::from("/code/target/release")));
        // The game it starts is the one in the bundle, whose folder is the launcher's own.
        let own = bundle.join("Contents/MacOS");
        assert_eq!(find_game_exe(&own), own.join(game_exe_name()));
    }

    #[test]
    fn game_program_is_found_beside_the_launcher_or_in_a_checkout() {
        let root = std::env::temp_dir().join(format!("sb4-launcher-exe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let launcher_dir = root.join("target").join("release");
        std::fs::create_dir_all(&launcher_dir).unwrap();
        let beside = launcher_dir.join(game_exe_name());
        // Nothing built yet: the expected place is beside the launcher.
        assert_eq!(find_game_exe(&launcher_dir), beside);

        // A development checkout builds the game in its own workspace, and it is expected there
        // before it has been built: the save the launcher imports goes where that game looks.
        let checkout = root.join("game").join("target").join("release");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::create_dir_all(root.join("game").join("app")).unwrap();
        std::fs::write(root.join("game").join("Cargo.toml"), b"").unwrap();
        assert_eq!(find_game_exe(&launcher_dir), checkout.join(game_exe_name()));
        assert_eq!(crate::saves::find_nand(&find_game_exe(&launcher_dir)), root.join("game").join("nand"));
        std::fs::write(checkout.join(game_exe_name()), b"x").unwrap();
        assert_eq!(find_game_exe(&launcher_dir), checkout.join(game_exe_name()));

        // A copy beside the launcher wins.
        std::fs::write(&beside, b"x").unwrap();
        assert_eq!(find_game_exe(&launcher_dir), beside);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn checkout_game_folder_is_only_offered_when_it_holds_a_game() {
        let root =
            std::env::temp_dir().join(format!("sb4-launcher-checkout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let launcher_dir = root.join("target").join("release");
        std::fs::create_dir_all(&launcher_dir).unwrap();
        assert_eq!(find_checkout_game_folder(&launcher_dir), None);
        // An empty `extracted` folder is not a game.
        std::fs::create_dir_all(root.join("extracted")).unwrap();
        assert_eq!(find_checkout_game_folder(&launcher_dir), None);
        // A Dolphin-style extraction is.
        for folder in [
            "DATA/files/AudioRes",
            "DATA/files/LayoutData",
            "DATA/files/ObjectData",
            "DATA/sys",
        ] {
            std::fs::create_dir_all(root.join("extracted").join(folder)).unwrap();
        }
        let mut boot = vec![0u8; 0x60];
        boot[..6].copy_from_slice(b"SB4E01");
        std::fs::write(root.join("extracted/DATA/sys/boot.bin"), boot).unwrap();
        std::fs::write(root.join("extracted/DATA/sys/main.dol"), b"x").unwrap();
        assert_eq!(
            find_checkout_game_folder(&launcher_dir),
            Some(root.join("extracted"))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn screens_and_pages_have_command_line_names() {
        for tab in Tab::ALL {
            assert!(!tab.label().is_empty());
        }
        assert_eq!(settings_tabs().contains(&Tab::Vr), !cfg!(target_os = "macos"));
        assert_eq!(Screen::from_name("vr").is_some(), !cfg!(target_os = "macos"));
        assert_eq!(Tab::from_name("Display"), Some(Tab::Display));
        assert_eq!(Tab::from_name("nope"), None);
        assert_eq!(Screen::from_name("game"), Some((Screen::Files, None)));
        assert_eq!(Screen::from_name("Music"), Some((Screen::Music, None)));
        assert_eq!(Screen::from_name("title"), Some((Screen::Home, None)));
        assert_eq!(Screen::from_name("Updates"), Some((Screen::Updates, None)));
        assert_eq!(
            Screen::from_name("controls"),
            Some((Screen::Settings, Some(Tab::Controls)))
        );
        assert_eq!(Screen::from_name("nope"), None);
    }

    #[test]
    fn settings_are_written_by_themselves_once_changes_stop() {
        let mut s = state("autosave");
        assert!(!s.autosave(1.0, false), "nothing changed");
        s.settings.graphics.msaa = 8;
        assert!(!s.autosave(2.0, false), "just changed");
        assert!(!s.autosave(2.0 + AUTOSAVE_SECONDS + 0.1, true), "still being changed");
        s.settings.graphics.msaa = 2;
        assert!(!s.autosave(3.0, false), "changed again: wait again");
        assert!(s.autosave(3.0 + AUTOSAVE_SECONDS + 0.1, false));
        assert!(!s.dirty());
        assert_eq!(s.saved_at, Some(3.0 + AUTOSAVE_SECONDS + 0.1));
        assert_eq!(
            Settings::load_from(&s.settings_path).unwrap().graphics.msaa,
            2
        );
        assert!(!s.autosave(9.0, false), "nothing new to write");
        let _ = std::fs::remove_dir_all(s.settings_path.parent().unwrap());
    }

    #[test]
    fn a_change_just_made_is_written_as_the_launcher_closes() {
        let mut s = state("closing");
        s.save().unwrap();
        s.settings.graphics.msaa = 8;
        assert!(!s.autosave(1.0, false), "still waiting for another change");
        // The game changed another page meanwhile: that is kept.
        let mut theirs = Settings::load_from(&s.settings_path).unwrap();
        theirs.audio.master_volume = 0.3;
        std::thread::sleep(std::time::Duration::from_millis(20));
        theirs.save_to(&s.settings_path).unwrap();
        s.save_before_closing();
        let written = Settings::load_from(&s.settings_path).unwrap();
        assert_eq!((written.graphics.msaa, written.audio.master_volume), (8, 0.3));
        // Nothing to write: the file is left as it is.
        let before = modified(&s.settings_path);
        std::thread::sleep(std::time::Duration::from_millis(20));
        s.save_before_closing();
        assert_eq!(modified(&s.settings_path), before);
        let _ = std::fs::remove_dir_all(s.settings_path.parent().unwrap());
    }

    #[test]
    fn a_damaged_settings_file_is_kept_and_said() {
        let s = state("damaged");
        assert!(s.modal.is_none(), "no file yet is not a damaged one");
        std::fs::create_dir_all(s.settings_path.parent().unwrap()).unwrap();
        std::fs::write(&s.settings_path, "[display\nwidth = ").unwrap();
        let mut s = State::new(s.settings_path.clone());
        let said = s.modal.take().expect("a message").lines.join(" ");
        assert!(said.contains("settings.unreadable.toml"), "{said}");
        s.save().unwrap();
        assert!(State::new(s.settings_path.clone()).modal.is_none(), "said once");
        assert_eq!(std::fs::read_to_string(s.settings_path.with_file_name("settings.unreadable.toml")).unwrap(), "[display\nwidth = ");
        let _ = std::fs::remove_dir_all(s.settings_path.parent().unwrap());
    }

    #[test]
    fn settings_the_game_changed_are_taken_in_and_kept() {
        let mut s = state("follow");
        s.save().unwrap();
        let mut theirs = Settings::load_from(&s.settings_path).unwrap();
        theirs.vr.screen_width = 6.5;
        theirs.vr.theme = sb4_settings::VrTheme::World3;
        theirs.audio.master_volume = 0.4;
        theirs.launcher.mute_music = !theirs.launcher.mute_music;
        theirs.launcher.music_shuffle = !theirs.launcher.music_shuffle;
        // Written a moment later, as the game would.
        std::thread::sleep(std::time::Duration::from_millis(20));
        theirs.save_to(&s.settings_path).unwrap();
        assert!(s.follow_disk(10.0));
        assert_eq!(s.settings.vr, theirs.vr);
        assert_eq!(s.settings.audio, theirs.audio);
        assert_eq!(s.settings.launcher.mute_music, theirs.launcher.mute_music, "the Audio page's music switch");
        assert_ne!(s.settings.launcher.music_shuffle, theirs.launcher.music_shuffle, "the rest of the launcher's own table is its own");
        theirs.launcher.music_shuffle = s.settings.launcher.music_shuffle;
        assert!(!s.dirty(), "taken in, not a change of the launcher's");
        // A later save of something else keeps them.
        s.settings.graphics.msaa = 8;
        s.save().unwrap();
        theirs.graphics.msaa = 8;
        assert_eq!(Settings::load_from(&s.settings_path).unwrap(), theirs);
        assert!(!s.follow_disk(10.5), "looked once a second at most");

        // A page's own unsaved change wins on that page; the other pages are still taken in.
        s.settings.vr.screen_distance = 1.0;
        theirs.vr.screen_width = 2.0;
        theirs.display.hud = sb4_settings::HudPlacement::Edges;
        std::thread::sleep(std::time::Duration::from_millis(20));
        theirs.save_to(&s.settings_path).unwrap();
        assert!(s.follow_disk(12.0));
        assert_eq!(s.settings.vr.screen_width, 6.5);
        assert_eq!(s.settings.display.hud, sb4_settings::HudPlacement::Edges);
        let _ = std::fs::remove_dir_all(s.settings_path.parent().unwrap());
    }

    #[test]
    fn a_file_that_could_not_be_read_is_looked_at_again() {
        let mut s = state("follow-retry");
        s.save().unwrap();
        let mut theirs = Settings::load_from(&s.settings_path).unwrap();
        assert!(!s.follow_disk(1.0));
        std::thread::sleep(std::time::Duration::from_millis(20));
        theirs.audio.master_volume = 0.3;
        theirs.save_to(&s.settings_path).unwrap();
        let (good, written) = (std::fs::read(&s.settings_path).unwrap(), modified(&s.settings_path).unwrap());
        let path = s.settings_path.clone();
        let put = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(written).unwrap();
        };
        put(b"[display\nwidth = ");
        assert!(!s.follow_disk(3.0), "not readable just now");
        put(&good);
        assert!(s.follow_disk(5.0));
        assert_eq!(s.settings.audio.master_volume, 0.3);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn saving_by_itself_keeps_what_the_game_wrote_a_moment_before() {
        let mut s = state("autosave-follow");
        s.save().unwrap();
        // The launcher's change on one page, waiting to be written...
        s.settings.graphics.msaa = 2;
        assert!(!s.autosave(1.0, false));
        // ...and the game's on another, written to the file in the meantime.
        let mut theirs = Settings::load_from(&s.settings_path).unwrap();
        theirs.audio.master_volume = 0.3;
        std::thread::sleep(std::time::Duration::from_millis(20));
        theirs.save_to(&s.settings_path).unwrap();
        assert!(s.autosave(1.0 + AUTOSAVE_SECONDS + 0.1, false));
        let written = Settings::load_from(&s.settings_path).unwrap();
        assert_eq!((written.graphics.msaa, written.audio.master_volume), (2, 0.3));
        let _ = std::fs::remove_dir_all(s.settings_path.parent().unwrap());
    }

    #[test]
    fn skies_shuffle_every_few_seconds() {
        let mut sky = Sky {
            from: 0,
            to: 0,
            since: 0.0,
        };
        sky.advance(SKY_SECONDS - 1.0, 7);
        assert_eq!((sky.from, sky.to), (0, 0));
        sky.advance(SKY_SECONDS, 7);
        assert_eq!((sky.from, sky.since), (0, SKY_SECONDS));
        assert_ne!(sky.to, 0, "a different world comes in");
        assert_eq!(sky.blend(SKY_SECONDS), 0.0);
        assert_eq!(sky.blend(SKY_SECONDS + SKY_FADE * 0.5), 0.5);
        assert_eq!(sky.blend(SKY_SECONDS + SKY_FADE * 4.0), 1.0);
        // It never repeats the sky showing, and in time every world comes round.
        let mut seen = [false; 7];
        let mut now = SKY_SECONDS;
        for _ in 0..200 {
            let before = sky.to;
            now += SKY_SECONDS + 0.137;
            sky.advance(now, 7);
            assert_ne!(sky.to, before);
            assert!(sky.to < 7);
            seen[sky.to] = true;
        }
        assert!(seen.iter().all(|s| *s), "{seen:?}");
        // One world just stays; none leaves things alone.
        sky.advance(now + SKY_SECONDS, 1);
        assert_eq!(sky.to, 0);
        sky.advance(now + SKY_SECONDS * 3.0, 0);
        assert_eq!(sky.to, 0);
    }

    #[test]
    fn panel_rows_stay_in_range() {
        let mut s = state("rows");
        s.row_count = 3;
        s.enter_panel();
        assert_eq!((s.focus, s.row), (Focus::Panel, 0));
        s.move_row(-1);
        assert_eq!(s.row, 0);
        s.move_row(5);
        assert_eq!(s.row, 2);
        s.go(Screen::Music, 1.0);
        assert_eq!((s.focus, s.row), (Focus::Menu, 0));
    }
}
