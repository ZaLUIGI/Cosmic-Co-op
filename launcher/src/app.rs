//! The launcher window: owns the audio, the gamepads and the look, runs the background jobs,
//! and draws the screens with their overlays (drop-down lists, prompts, messages).
//!
//! On Windows the window has no system frame: its title strip, its minimise, maximise and close
//! buttons and its edges are drawn and handled here, from the game's pieces. On macOS the system
//! keeps its own title bar buttons and edges, and the title strip is drawn under them. The
//! launcher draws with Vulkan, or with Metal on macOS.
//!
//! The launcher has no look of its own, so no window is opened until the game's look has been
//! read from the game files. If there is no usable game folder yet, the operating system's own
//! message and folder dialogs ask for one first.

use crate::assets::{self, Music, THEME_FILE_NAME, ThemeAssets, ThemeOverrides};
use crate::audio::Audio;
use crate::egui_wgpu::{self, wgpu};
use crate::capture::{self, Pads};
use crate::gamefiles::GameDir;
use crate::host::{End, Host, Run};
use crate::pages::LAUNCHER_NAME;
use crate::state::{PathTarget, Screen, State, Tab};
use crate::ui::theme::{Face, Ink, Pic, Theme};
use crate::ui::{Cx, NavInput, Sfx, color, fade};
use egui::viewport::ResizeDirection;
use egui::{
    self, Align2, Color32, CursorIcon, Id, PointerButton, Rect, Sense, ViewportCommand,
    pos2, vec2,
};
use sb4_look::page;
use sb4_look::settings::message_box;
use sb4_settings::Settings;
use std::cell::Cell;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, channel};

/// How the launcher was started.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The app the launcher is the screen of (Android).
    pub host: Option<Host>,
    /// Settings file to use instead of the default one.
    pub settings_path: Option<PathBuf>,
    /// The extracted game folder, as if chosen in the first start's dialog (kept once it works).
    pub game_folder: Option<PathBuf>,
    /// Do not open an audio device.
    pub silent: bool,
    /// Save a picture of the window here after it has settled, then quit.
    pub screenshot: Option<PathBuf>,
    /// Open on this screen (and settings page) instead of Home.
    pub page: Option<(Screen, Option<Tab>)>,
    /// Open the Mods screen on GameBanana's list (`Some(None)`), or on a mod's page there.
    pub gamebanana: Option<Option<u64>>,
    /// What to search GameBanana's list for, with `gamebanana`.
    pub gamebanana_search: Option<String>,
    /// Open the Mods screen asking whether to uninstall the mod in this folder.
    pub mods_uninstall: Option<String>,
    /// Press Play once the window is up (for checking the missing-game message).
    pub press_play: bool,
    /// Show the screen the game's run has, with no game started (for screenshots).
    pub pretend_running: bool,
    /// Show the Updates screen as it is in this state: uptodate, norelease, available, changes,
    /// checking, updating, done, failed, offline, signin, interrupted, notcheckout (for screenshots).
    pub pretend_update: Option<String>,
    /// Put the window here, in points from the desktop's corner (for scripted runs).
    pub window_at: Option<(f32, f32)>,
    /// Show the HD texture pack's rows as they are in this state (see `hdpack::pretend`; for
    /// screenshots).
    pub pretend_hd: Option<String>,
    /// Show the Mods screen in a state that is hard to reach (for screenshots).
    pub pretend_mods: Option<String>,
    /// Show the game's program as built for another version than the files are, and a question
    /// about it or a change under way or failed (see `updates::change::pretend`; for screenshots).
    pub pretend_version: Option<String>,
    /// Open the drop-down list with this name once the window is up.
    pub open_list: Option<String>,
    /// Window size in points.
    pub size: Option<(f32, f32)>,
    /// Draw the pointer here (for checking the game's pointer art in a screenshot).
    pub pointer_at: Option<(f32, f32)>,
    /// Draw it closed, as while the mouse button is held.
    pub pointer_held: bool,
    /// Keep the game's save in this storage folder instead of where the game program keeps it.
    pub nand: Option<PathBuf>,
    /// Look for Dolphin's save in this user folder only.
    pub dolphin: Option<PathBuf>,
    /// Open this save list once the Game Files window is up: import, options or restore.
    pub save_list: Option<String>,
    /// Import this save as if it had been picked in the file window.
    pub import_save: Option<PathBuf>,
    /// Do not look for game programs started elsewhere before changing the save.
    pub own_game_only: bool,
    /// More arguments for the game program, as the game takes them (for scripted runs).
    pub game_args: Vec<String>,
    /// Write how long each frame took to this file (a development aid, see `framelog`).
    pub frame_log: Option<PathBuf>,
    /// Start these at the start, as if the player had asked: `hd-build`, `check` (for timing what
    /// they cost the launcher's frames).
    pub start: Vec<String>,
    /// Go to the next screen every this many seconds, unattended (for timing every screen).
    pub tour: Option<f64>,
}

pub const WINDOW_TITLE: &str = LAUNCHER_NAME;

/// Frames to wait before a requested screenshot, so animations have settled.
const SCREENSHOT_AFTER_FRAMES: u64 = 90;

/// Height of the window's title strip at scale 1.
pub use sb4_look::settings::TITLE_STRIP;
/// Width of the window's grab edges at scale 1.
const EDGE: f32 = 6.0;

fn overrides_for(state: &State) -> ThemeOverrides {
    ThemeOverrides::load(&state.settings_path.with_file_name(THEME_FILE_NAME))
}

/// Reads the look from the game folder in the settings, starting with the music the player
/// chose. `None` when there is no game there.
fn load_look(state: &State) -> Option<ThemeAssets> {
    state.use_hd_pack();
    let game = state
        .settings
        .game
        .extracted_dir
        .as_deref()
        .and_then(GameDir::locate)?;
    Some(assets::load_with_music(
        &game,
        &overrides_for(state),
        &state.settings.launcher.music_track,
    ))
}

/// Why the launcher cannot open yet, in words for a system message box.
fn startup_problem(state: &State, found: Option<&ThemeAssets>) -> String {
    const NEEDS: &str = "This launcher draws everything on screen from your game's own files, so it needs \
        your extracted game folder (the one that holds 'files' and 'sys') before it can open, or \
        your disc image to extract that folder from.";
    match (&state.settings.game.extracted_dir, found) {
        (None, _) => NEEDS.to_string(),
        (Some(dir), None) => format!(
            "{}\n\n{}\n\n{NEEDS}",
            dir.display(),
            state.checks.extracted_dir.message()
        ),
        (Some(dir), Some(assets)) => format!(
            "{}\n\nThe game's font and button art could not be read from this folder, and the \
             launcher has nothing else to draw with.\n\n{}",
            dir.display(),
            assets.notes.join("\n")
        ),
    }
}

/// The first start's way in with only a disc image: asks for the image (and its key file, where
/// it keeps the game encrypted), extracts the game into a new folder beside the launcher, and
/// makes that the game folder. `Ok(false)` when the player backed out.
#[cfg(not(target_os = "android"))]
fn extract_at_start(state: &mut State) -> Result<bool, String> {
    let language = state.settings.play.language;
    let say = |text: &str| sb4_look::words::say_in(language, text);
    let Some(image) = rfd::FileDialog::new()
        .set_title(say("Choose your disc image"))
        .add_filter(say("Disc images"), &["wbfs", "iso", "rvz", "wia", "ciso"])
        .add_filter(say("All files"), &["*"])
        .pick_file()
    else {
        return Ok(false);
    };
    // Any of the versions of the game is good: the check says which this is, or why not.
    if let crate::gamefiles::Check::Bad(why) = crate::gamefiles::check_disc_image(Some(&image)) {
        return Err(format!("{}\n\n{why}", image.display()));
    }
    let disc = crate::extract::Image::At(image.clone());
    let key = if crate::extract::needs_key(&disc)? {
        let chosen = state.settings.game.common_key.clone().filter(|key| crate::gamefiles::check_common_key(Some(key)).is_usable());
        let picked = chosen.or_else(|| {
            rfd::FileDialog::new()
                .set_title(say("Choose the common key file for this disc image"))
                .add_filter(say("Key files"), &["bin", "key", "txt"])
                .add_filter(say("All files"), &["*"])
                .pick_file()
        });
        let Some(key) = picked else { return Ok(false) };
        Some(key)
    } else {
        None
    };
    let dir = crate::state::extraction_dir().ok_or_else(|| say("The launcher's own folder can't be told."))?;
    let dest = crate::extract::destination(&dir);
    let go = rfd::MessageDialog::new()
        .set_title(WINDOW_TITLE)
        .set_level(rfd::MessageLevel::Info)
        .set_description(say(&format!(
            "The launcher will copy the game out of\n{}\ninto\n{}\n(about 1.3 GB).\n\nThis takes up to a minute, with nothing on screen; the launcher opens when it is done.",
            image.display(),
            dest.display()
        )))
        .set_buttons(rfd::MessageButtons::OkCancel)
        .show();
    if go != rfd::MessageDialogResult::Ok {
        return Ok(false);
    }
    crate::extract::run(&disc, key.as_deref(), &dest.clone().into(), |_, _| true)?;
    state.set_path(PathTarget::DiscImage, Some(image));
    if let Some(key) = key {
        state.set_path(PathTarget::CommonKey, Some(key));
    }
    state.set_path(PathTarget::ExtractedDir, Some(dest));
    Ok(true)
}

/// Gets a usable look before any window exists. Asks for the game folder with the operating
/// system's own dialogs for as long as there is none; `Ok(None)` means the player backed out.
/// When `interactive` is false (scripted runs) a missing look is an error instead.
fn startup_look(state: &mut State, interactive: bool) -> Result<Option<ThemeAssets>, String> {
    let mut picked = false;
    loop {
        let found = load_look(state);
        if found.as_ref().is_some_and(ThemeAssets::usable) {
            if picked {
                // Remember the folder that worked, so the next start goes straight in.
                state.remember_game_folder();
            }
            return Ok(found);
        }
        let problem = startup_problem(state, found.as_ref());
        if !interactive {
            return Err(problem);
        }
        if let Some(host) = state.host.clone() {
            // (What is wrong with the files that are there is said; that there are none is not.)
            let wrong = state.settings.game.extracted_dir.is_some().then_some(match &found {
                Some(_) => "The game's font and button art could not be read from the game files that are here.",
                None => state.checks.extracted_dir.message(),
            });
            let wrong = wrong.map(str::to_string);
            if !crate::app_files::ask_for_game(state, &host, wrong.as_deref()) {
                return Ok(None);
            }
            state.adopt_checkout_game_folder();
            state.refresh_checks_now();
            picked = true;
            continue;
        }
        match ask_for_game(state, problem)? {
            Asked::Chosen => picked = true,
            Asked::Again => {}
            Asked::Close => return Ok(None),
        }
    }
}

/// What came of asking for the game's files.
#[cfg_attr(target_os = "android", allow(dead_code))]
enum Asked {
    /// There is a folder in the settings now.
    Chosen,
    /// The player backed out of choosing one: they are asked again.
    Again,
    /// They closed the launcher instead.
    Close,
}

/// An app asks through its own side (`app_files::ask_for_game`).
#[cfg(target_os = "android")]
fn ask_for_game(_: &mut State, problem: String) -> Result<Asked, String> {
    Err(problem)
}

/// Asks for the game's folder, or a disc image to extract it from, with the system's own message
/// box, which first says what the `problem` is.
#[cfg(not(target_os = "android"))]
fn ask_for_game(state: &mut State, problem: String) -> Result<Asked, String> {
    // On Linux the system's message box is zenity's: where zenity is not installed it cannot
    // be shown and reads as Cancel, which closed the launcher with nothing said (issue 61).
    if !message_boxes_shown() {
        return Err(format!(
            "{problem}\n\nThe launcher asks for the game's folder in a message box, which on this system needs the program zenity, and zenity is not installed. Install it, or start the launcher once with --game-folder <your extracted game folder> (or set extracted_dir under [game] in {}).",
            state.settings_path.display()
        ));
    }
    // Windows' own message box: its buttons say Yes, No and Cancel, so the text says which
    // is which.
    let language = state.settings.play.language;
    let say = |text: &str| sb4_look::words::say_in(language, text);
    let answer = rfd::MessageDialog::new()
        .set_title(WINDOW_TITLE)
        .set_level(rfd::MessageLevel::Info)
        .set_description(say(&format!(
            "{problem}\n\nYes: choose the extracted game folder.\nNo: choose your disc image (.wbfs, .iso, .rvz or .wia) for the launcher to extract.\nCancel: close."
        )))
        .set_buttons(rfd::MessageButtons::YesNoCancel)
        .show();
    Ok(match answer {
        rfd::MessageDialogResult::Yes => {
            let Some(folder) = rfd::FileDialog::new()
                .set_title(say("Choose your extracted game folder"))
                .pick_folder()
            else {
                return Ok(Asked::Again);
            };
            state.set_path(PathTarget::ExtractedDir, Some(folder));
            Asked::Chosen
        }
        rfd::MessageDialogResult::No => match extract_at_start(state) {
            Ok(true) => Asked::Chosen,
            Ok(false) => Asked::Again,
            Err(why) => {
                rfd::MessageDialog::new()
                    .set_title(WINDOW_TITLE)
                    .set_level(rfd::MessageLevel::Error)
                    .set_description(say(&format!("Couldn't extract the game.\n\n{why}")))
                    .set_buttons(rfd::MessageButtons::Ok)
                    .show();
                Asked::Again
            }
        },
        _ => Asked::Close,
    })
}

/// Tells the player that the settings file can't be opened, and why. Whether to try again.
fn ask_about_held_settings(host: Option<&Host>, problem: &str) -> bool {
    if let Some(host) = host {
        // (The settings say which language to say it in, so this is in English.)
        return host.ask(WINDOW_TITLE, problem, &["Try Again", "Close"]) == Some(0);
    }
    #[cfg(target_os = "android")]
    return false;
    #[cfg(not(target_os = "android"))]
    {
        let answer = rfd::MessageDialog::new()
            .set_title(WINDOW_TITLE)
            .set_level(rfd::MessageLevel::Warning)
            .set_description(format!("{problem}\n\nAnother program may be using it (a backup, a sync or a virus scanner). OK tries again; Cancel closes the launcher, and your settings stay as they are."))
            .set_buttons(rfd::MessageButtons::OkCancel)
            .show();
        matches!(answer, rfd::MessageDialogResult::Ok)
    }
}

/// Whether the system's message boxes can be shown. On Linux and the BSDs they are the program
/// zenity's (rfd runs it), so only where that is installed. (An app shows them itself.)
fn message_boxes_shown() -> bool {
    cfg!(any(windows, target_os = "macos")) || zenity_in(&std::env::var_os("PATH").unwrap_or_default())
}

/// Whether one of the folders of `path` (as `PATH` lists them) has the program zenity.
fn zenity_in(path: &std::ffi::OsStr) -> bool {
    std::env::split_paths(path).any(|dir| dir.join("zenity").is_file())
}

/// The graphics API the launcher draws with: Vulkan, or Metal on macOS, where eframe's wgpu has
/// no Vulkan.
fn renderer_backends() -> wgpu::Backends {
    if cfg!(target_os = "macos") {
        wgpu::Backends::METAL
    } else {
        wgpu::Backends::VULKAN
    }
}

/// The renderer: wgpu on that one API, and nothing else. The frames wait for the screen (Fifo),
/// with one frame at most waiting to be shown: the launcher's frames come a little faster than
/// the screen refreshes ([`AHEAD_OF_REFRESH`]), so a longer queue fills up and stays full, and
/// the pointer, which is drawn into each frame, was shown two or three refreshes after the mouse
/// moved (a lagging cursor, as a player said).
pub(crate) fn renderer_config() -> egui_wgpu::WgpuConfiguration {
    egui_wgpu::WgpuConfiguration {
        supported_backends: renderer_backends(),
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: Some(1),
        // A phone's card may not have all a computer's has, most of which is not needed to draw
        // pages: asked for no more than the least of them give.
        #[cfg(target_os = "android")]
        device_descriptor: std::sync::Arc::new(|adapter| wgpu::DeviceDescriptor {
            label: Some("launcher"),
            required_features: wgpu::Features::default(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::default(),
        }),
        ..Default::default()
    }
}

/// The graphics cards the game can be told to draw with: the ones the renderer lists here
/// (Metal's names are the ones MoltenVK gives the game), but not a driver that draws on the
/// processor (the game passes over those). Each with whether it traces rays.
pub(crate) fn cards_of(adapters: &[wgpu::Adapter]) -> Vec<(String, bool)> {
    let mut cards: Vec<(String, bool)> = Vec::new();
    for adapter in adapters {
        let info = adapter.get_info();
        let card = info.device_type != wgpu::DeviceType::Cpu;
        let listed = info.backend == if cfg!(target_os = "macos") { wgpu::Backend::Metal } else { wgpu::Backend::Vulkan };
        if listed && card && !cards.iter().any(|(name, _)| *name == info.name) {
            // MoltenVK has no ray tracing, whatever Metal says of the card.
            let rays = wgpu::Features::RAY_QUERY | wgpu::Features::RAY_TRACING_ACCELERATION_STRUCTURE;
            cards.push((info.name, !cfg!(target_os = "macos") && adapter.features().contains(rays)));
        }
    }
    cards
}

/// What the launcher is given as its window opens, whichever library has opened it: eframe on a
/// PC, SDL on Android (`sdl_window`).
pub struct Opened {
    pub ctx: egui::Context,
    /// The graphics cards there are (see [`cards_of`]).
    pub cards: Vec<(String, bool)>,
    /// The window's handle on Windows, for [`window_in_view`]; none elsewhere.
    pub window: Option<isize>,
}

/// The room on the primary monitor without the menu bar and the Dock, in points.
#[cfg(target_os = "macos")]
fn desktop_size() -> Option<(f32, f32)> {
    use objc2_app_kit::NSScreen;
    use objc2_foundation::MainThreadMarker;
    // The window is made on the main thread, and so is this asked.
    let screen = NSScreen::mainScreen(MainThreadMarker::new()?)?;
    let size = screen.visibleFrame().size;
    let size = (size.width as f32, size.height as f32);
    (size.0 >= 320.0 && size.1 >= 240.0).then_some(size)
}

/// The window's size at the start and the smallest it can be made, in points, on a desktop with
/// this much room (without the taskbar): both fit on it, also on a small or much enlarged screen.
fn start_size(room: Option<(f32, f32)>) -> ((f32, f32), (f32, f32)) {
    let (w, h) = room.unwrap_or((f32::INFINITY, f32::INFINITY));
    ((1280f32.min(w), 800f32.min(h)), (960f32.min(w), 600f32.min(h)))
}

/// The room on the primary monitor without the taskbar, in points.
#[cfg(windows)]
fn desktop_size() -> Option<(f32, f32)> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};
    let mut area = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: each call fills in what it is given. The monitor is asked for its scaling: the
    // system's own is the one it had when the player signed in.
    let ok = unsafe {
        GetDpiForMonitor(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY), MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut RECT as *mut _, 0)
    };
    let points = |pixels: i32| pixels as f32 * 96.0 / dpi.max(96) as f32;
    let size = (points(area.right - area.left), points(area.bottom - area.top));
    (ok != 0 && size.0 >= 320.0 && size.1 >= 240.0).then_some(size)
}

/// Linux: the room on the primary screen without the desktop's panels, in points. SDL gives it
/// in points on Wayland, and in pixels on X11, where the desktop's scale (as the window takes
/// it too) makes them points.
#[cfg(not(any(windows, target_os = "macos")))]
fn desktop_size() -> Option<(f32, f32)> {
    let screen = sb4_sdl::screens().ok()?.into_iter().next()?;
    let scale = if sb4_sdl::video_driver() == "x11" { sb4_sdl::content_scale(screen.id) } else { 1.0 };
    let size = (screen.usable.w as f32 / scale, screen.usable.h as f32 / scale);
    (size.0 >= 320.0 && size.1 >= 240.0).then_some(size)
}

/// Linux: the screens are read through SDL, as the game reads them, so the settings name them
/// as it does. Started on this thread, before the window: SDL's video belongs to the thread
/// that starts it, which asks it about the screens from then on.
#[cfg(not(any(windows, target_os = "macos")))]
fn start_sdl() {
    // Ctrl+C in a terminal, and the desktop's request to end, end the launcher as they would
    // have: SDL would take them for itself.
    sb4_sdl::hint(c"SDL_NO_SIGNAL_HANDLERS", c"1");
    if let Err(e) = sb4_sdl::init(sb4_sdl::INIT_VIDEO).and_then(|()| sb4_look::monitors::read_through_sdl()) {
        eprintln!("[launcher] the screens could not be read: {e}");
    }
}

/// Starts the launcher and runs it until it closes.
pub fn run(mut options: Options) -> Result<(), String> {
    // (A pretend app's game may be elsewhere than in its folder.)
    if let (Some(host), Some(dir)) = (&options.host, &options.game_folder) {
        options.host = Some(host.clone().with_game(dir.clone()));
    } else if let Some(host) = &options.host {
        crate::extract::mend(&host.game_folder());
        crate::extract::mend(&host.driver_folder());
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    start_sdl();
    let settings_path = options
        .settings_path
        .clone()
        .unwrap_or_else(Settings::default_path);
    // The game is started in another folder and is given this path.
    let settings_path = std::path::absolute(&settings_path).unwrap_or(settings_path);
    let first_run = !settings_path.exists();
    // A settings file that cannot be opened is not written over with the defaults: what holds it is
    // given time, or the player is asked.
    while let Some(why) = Settings::held(&settings_path) {
        let problem = format!("The settings file can't be opened: {why}\n\n{}", settings_path.display());
        if options.screenshot.is_some() || (options.host.is_none() && !message_boxes_shown()) {
            return Err(problem);
        }
        if !ask_about_held_settings(options.host.as_ref(), &problem) {
            return Ok(());
        }
    }
    // Steam's controls, should a game started without the launcher have left them changed.
    if let Some(folder) = settings_path.parent() {
        sb4_input::steam::keep_note_in(folder, false);
    }
    let mut state = State::in_app(settings_path, options.host.clone());
    if options.screenshot.is_none()
        && let Ok(checkout) = &state.updates.checkout
    {
        // Programs an update left aside are put right before anything else.
        crate::updates::update::settle_at_start(checkout, &state.updates.files);
    }
    if first_run {
        // Start from the primary monitor's own resolution rather than a guess.
        state.use_desktop_resolution();
        state.saved = state.settings.clone();
    }
    state.adopt_checkout_game_folder();
    // A folder given on the command line, as if chosen in the first start's dialog: for a system
    // where no dialog can be shown (issue 61). Kept in the settings once it is found to work.
    let given = options.game_folder.clone().map(|dir| std::path::absolute(&dir).unwrap_or(dir));
    if let Some(dir) = &given {
        state.set_path(PathTarget::ExtractedDir, Some(dir.clone()));
    }

    let Some(look) = startup_look(&mut state, options.screenshot.is_none())? else {
        return Ok(());
    };
    if given.is_some() {
        state.remember_game_folder();
    }

    open(options, state, look)
}

/// Opens the window and runs the launcher in it until it closes.
#[cfg(any(target_os = "android", feature = "sdl-window"))]
fn open(options: Options, state: State, look: ThemeAssets) -> Result<(), String> {
    // (On Android it is the whole screen, whatever is asked for.)
    let size = options.size.unwrap_or(start_size(desktop_size()).0);
    crate::sdl_window::run(WINDOW_TITLE, size, move |opened| LauncherApp::new(opened, options, state, look))
}

/// Opens the window and runs the launcher in it until it closes.
#[cfg(not(any(target_os = "android", feature = "sdl-window")))]
fn open(options: Options, state: State, look: ThemeAssets) -> Result<(), String> {
    let (size, smallest) = start_size(desktop_size());
    let (width, height) = options.size.unwrap_or(size);
    // The window's icon is the game's picture of the player's ship (failing that, a picture
    // from its logo); with none, the system's default.
    let icon = match look.icon() {
        Some((rgba, side)) => egui::IconData {
            rgba,
            width: side,
            height: side,
        },
        None => egui::IconData::default(),
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title(WINDOW_TITLE)
        .with_inner_size([width, height])
        .with_min_inner_size([smallest.0, smallest.1])
        .with_icon(std::sync::Arc::new(icon))
        // Linux: the desktop finds the launcher's entry (`cosmic-coop-r-launcher.desktop`) by this.
        .with_app_id(sb4_settings::product::LAUNCHER_APP_ID);
    // On Windows and Linux the title strip and edges are the launcher's own, drawn from the game's pieces.
    #[cfg(not(target_os = "macos"))]
    let viewport = viewport.with_decorations(false);
    // On macOS the system's own buttons and edges stay, over the title strip: the window's
    // content reaches up under a title bar that shows nothing but its buttons.
    #[cfg(target_os = "macos")]
    let viewport = viewport
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    let viewport = match options.window_at {
        Some((x, y)) => viewport.with_position([x, y]),
        None => viewport,
    };
    let native = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: renderer_config(),
        vsync: true,
        // Where Windows would put it, its lower edge can be off a small screen.
        centered: options.window_at.is_none(),
        ..Default::default()
    };
    eframe::run_native(
        WINDOW_TITLE,
        native,
        Box::new(move |cc| {
            let cards = cc.wgpu_render_state.as_ref().map(|render| cards_of(&render.available_adapters)).unwrap_or_default();
            let opened = Opened { ctx: cc.egui_ctx.clone(), cards, window: window_of(cc) };
            match LauncherApp::new(opened, options, state, look) {
                Some(app) => Ok(Box::new(app) as Box<dyn eframe::App>),
                None => Err("the game's look could not be uploaded to the graphics card".into()),
            }
        }),
    )
    .map_err(|e| match e {
        #[cfg(not(target_os = "macos"))]
        eframe::Error::Wgpu(e) => format!(
            "The launcher draws with Vulkan, and no Vulkan graphics driver could be used ({e}). \
             Installing your graphics card maker's current driver usually fixes this."
        ),
        #[cfg(target_os = "macos")]
        eframe::Error::Wgpu(e) => format!(
            "The launcher draws with Metal, and no Metal graphics device could be used ({e}). \
             Updating macOS usually fixes this."
        ),
        e => e.to_string(),
    })
}

pub struct LauncherApp {
    state: State,
    theme: Theme,
    audio: Audio,
    pads: Pads,
    /// Which device is in use, for the hints' buttons.
    device: sb4_input::device::Tracker,
    echo: Echo,
    options: Options,
    last_hovered: Option<Id>,
    /// A replacement look being decoded on a worker thread.
    look_job: Option<Receiver<ThemeAssets>>,
    /// A music track being decoded on a worker thread.
    music_job: Option<Receiver<Option<Music>>>,
    /// Length of the music playing, in seconds, for shuffling; and when another may be picked
    /// after one that could not be read, and how many could not in a row.
    music_seconds: f32,
    next_shuffle: f64,
    shuffle_failed: u32,
    /// The game we started, while it runs. The launcher stays open behind it.
    child: Option<Child>,
    /// The game, where the app started it.
    in_app: Option<InApp>,
    /// The screen is kept from going dark, for what is under way.
    kept_awake: bool,
    /// When the game that is running (or last ran) was started: a crash report written since
    /// is its own.
    game_started: std::time::SystemTime,
    frame: u64,
    next_check: f64,
    screenshot_requested: bool,
    scripted: bool,
    /// For picking shuffled tracks.
    seed: u64,
    /// The window, for asking Windows whether any of it can be seen.
    window: Option<isize>,
    /// Gives the frames their times, from the desktop's refreshes.
    pacer: Pacer,
    /// How long the frame being drawn was held back, and how long after it the next one is due
    /// (see [`LauncherApp::pace`]).
    held: std::time::Duration,
    next_frame: std::time::Duration,
    /// How the frame being drawn is drawn (see [`drawing`]), and whether, held still, it waits
    /// only as long as a read of the gamepads (see [`still_wait`]).
    drawing: Drawing,
    reading_pads: bool,
    /// The clock the sky and everything else that only moves go by: held still while the game runs.
    motion: Motion,
    /// How long the screen's refresh is.
    refresh: Refresh,
    /// To wake the window when the game ends, however seldom it is looking.
    ctx: egui::Context,
    /// Whether any of it could be seen when last looked, and when that was (`ui time`).
    seen: Seen,
    /// Raised by a game that is to be started again, once its work is on disk.
    leaving: Leaving,
    /// The game that raised it, and is being ended by the system meanwhile: not one that runs.
    leaving_pid: Option<u32>,
    /// The record of each frame's time, when asked for.
    frame_log: Option<crate::framelog::FrameLog>,
}

/// The event a game raises when it is to be started again and has written everything it had to
/// (see [`sb4_settings::restart_event_name`]). Made once, and kept until the launcher ends.
struct Leaving {
    #[cfg(windows)]
    event: isize,
    /// Linux: what the game said through its pipe (see [`launcher_pipe`]).
    #[cfg(not(any(windows, target_os = "macos")))]
    said: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Leaving {
    #[cfg(windows)]
    fn new() -> Leaving {
        use windows_sys::Win32::System::Threading::CreateEventW;
        let name: Vec<u16> = sb4_settings::restart_event_name(std::process::id()).encode_utf16().chain(Some(0)).collect();
        // SAFETY: the name ends in a zero; the handle is kept for as long as the program runs.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
        Leaving { event: event as isize }
    }

    #[cfg(target_os = "macos")]
    fn new() -> Leaving {
        Leaving {}
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn new() -> Leaving {
        Leaving { said: std::sync::Arc::default() }
    }

    /// A game is about to start: what an earlier one raised is over.
    fn clear(&self) {
        #[cfg(windows)]
        // SAFETY: the handle is the event's, or null, which the call refuses.
        unsafe {
            windows_sys::Win32::System::Threading::ResetEvent(self.event as _);
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        self.said.store(false, std::sync::atomic::Ordering::Release);
    }

    /// A game has said that it is to be started again.
    fn raised(&self) -> bool {
        #[cfg(windows)]
        // SAFETY: as above.
        return unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(self.event as _, 0) == 0 };
        #[cfg(target_os = "macos")]
        return false;
        #[cfg(not(any(windows, target_os = "macos")))]
        self.said.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// How long the process of a game the app was asked to start may take to be there, in seconds.
const APP_GAME_STARTS_WITHIN: f64 = 10.0;

/// The game the app has started, in an activity over the launcher's.
struct InApp {
    asked_at: f64,
    /// Its process has been there (or the launcher has been away for it).
    seen: bool,
    next_look: f64,
}

/// What the launcher last found out about whether anyone can see it.
#[derive(Clone, Copy, Debug)]
struct Seen {
    in_view: bool,
    looked_at: f64,
}

impl LauncherApp {
    /// `None` if the look turns out not to be usable after all.
    pub fn new(
        opened: Opened,
        options: Options,
        mut state: State,
        look: ThemeAssets,
    ) -> Option<LauncherApp> {
        let Opened { ctx, cards, window } = opened;
        ctx.set_visuals(egui::Visuals::dark());
        use_fingers(&ctx);
        round_window(window);
        state.game_running = options.pretend_running;
        for (name, rays) in cards {
            state.ray_tracing |= rays;
            state.gpus.push(name);
        }
        if let Some(name) = &options.pretend_update {
            crate::updates::pretend(&mut state.updates, name);
        }
        if let Some(name) = &options.pretend_hd
            && !crate::hdpack::pretend(&mut state.hd, name)
        {
            eprintln!("unknown --hd-state `{name}`");
        }
        if let Some(name) = &options.pretend_mods
            && !state.pretend_mods(name)
        {
            eprintln!("unknown --mods-state `{name}`");
        }
        if let Some(name) = &options.pretend_version
            && !crate::updates::change::pretend(&mut state, name)
        {
            eprintln!("unknown --version-state `{name}`");
        }
        state.saves.nand = options.nand.clone();
        state.saves.dolphin_roots = options.dolphin.clone().map(|d| vec![d]);
        state.saves.open_list = options.save_list.clone();
        state.saves.import_path = options.import_save.clone();
        state.saves.own_game_only = options.own_game_only;
        if let Some((screen, tab)) = options.page {
            state.screen = screen;
            if let Some(tab) = tab {
                state.tab = tab;
                state.cursors[2] = crate::state::settings_tabs().iter().position(|t| *t == tab).unwrap_or(0);
            }
        }
        // (On a small phone's screen a page is up once it is opened from its menu.)
        if options.page.is_some_and(|(_, tab)| tab.is_some()) && phone() {
            state.enter_panel();
        }
        if let Some(open) = options.gamebanana {
            state.show_gamebanana(open);
        }
        if let Some(words) = &options.gamebanana_search {
            state.search_gamebanana(words);
        }
        if let Some(name) = &options.mods_uninstall {
            state.refresh_mods();
            state.ask_uninstall(name);
        }
        state.want_reload_look = false;
        // The sound devices are listed beside the start (it takes a third of a second or more),
        // which a screenshot waits for instead, so that it shows the same list every time.
        if options.screenshot.is_some() {
            state.audio_devices = Audio::output_devices();
        } else {
            state.list_devices(Audio::output_devices);
        }

        let frame_log = options.frame_log.as_deref().and_then(|path| match crate::framelog::FrameLog::create(path) {
            Ok(log) => Some(log),
            Err(e) => {
                eprintln!("[launcher] the frame log {} could not be made: {e}", path.display());
                None
            }
        });
        let audio = Audio::new(&state.settings.audio.output_device, options.silent);
        let music_seconds = look.music.as_ref().map_or(0.0, Music::seconds);
        audio.set_music(look.music.clone());
        let theme = Theme::from_assets(&ctx, look)?;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64)
            | 1;

        // (Windows: SDL's library is looked for beside the game's program too, where a build
        // puts it.)
        #[cfg(windows)]
        let pads = Pads::for_game(&state.game_exe);
        #[cfg(not(windows))]
        let pads = Pads::new();

        let mut app = LauncherApp {
            state,
            theme,
            audio,
            pads,
            device: sb4_input::device::Tracker::default(),
            echo: Echo::default(),
            options,
            last_hovered: None,
            look_job: None,
            music_job: None,
            music_seconds,
            next_shuffle: 0.0,
            shuffle_failed: 0,
            child: None,
            in_app: None,
            kept_awake: false,
            game_started: std::time::SystemTime::now(),
            frame: 0,
            next_check: 0.0,
            screenshot_requested: false,
            scripted: false,
            seed,
            window,
            pacer: Pacer::default(),
            held: std::time::Duration::ZERO,
            next_frame: std::time::Duration::ZERO,
            drawing: Drawing::Smoothly,
            reading_pads: false,
            motion: Motion::default(),
            refresh: Refresh::default(),
            ctx,
            seen: Seen { in_view: true, looked_at: f64::NEG_INFINITY },
            leaving: Leaving::new(),
            leaving_pid: None,
            frame_log,
        };
        if let Some(host) = app.state.host.clone() {
            app.find_app_game(&host);
        }
        Some(app)
    }

    /// Whether the launcher takes text now, for the keyboard on the screen.
    #[cfg(any(target_os = "android", feature = "sdl-window"))]
    pub(crate) fn typing(&self) -> bool {
        self.state.typing_text()
    }

    /// The keyboard on the screen was put away: the next touch of the search box brings it again.
    #[cfg(any(target_os = "android", feature = "sdl-window"))]
    pub(crate) fn stop_typing(&mut self) {
        self.state.stop_typing();
    }

    /// How far the screen's cutouts and rounded corners reach in, in points (left, top, right,
    /// bottom): the sky goes under them, and nothing else.
    #[cfg(any(target_os = "android", feature = "sdl-window"))]
    pub(crate) fn set_insets(&mut self, insets: [f32; 4]) {
        self.state.insets = insets;
    }

    /// The app is off the screen, and may be ended before it is back: what was changed is written.
    #[cfg(any(target_os = "android", feature = "sdl-window"))]
    pub(crate) fn off_screen(&mut self) {
        // (No frame comes to say so while it is: the music would go on under the game, or under
        // whatever else the player went to. The first frame back sets the levels again.)
        self.audio.set_levels(0.0, 0.0);
        if self.options.screenshot.is_none() {
            self.state.save_before_closing();
        }
    }

    /// The app is on the screen again.
    #[cfg(any(target_os = "android", feature = "sdl-window"))]
    pub(crate) fn back_on_screen(&mut self) {
        self.next_check = 0.0;
        if let Some(game) = &mut self.in_app {
            // The game was over it: it is there, or has ended.
            game.seen = true;
            game.next_look = 0.0;
        }
        // What the game's own menu has written is shown at once.
        self.state.look_at_disk_now();
    }

    fn game(&self) -> Option<GameDir> {
        self.state
            .settings
            .game
            .extracted_dir
            .as_deref()
            .and_then(GameDir::locate)
    }

    /// Starts decoding the look from the game folder now in the settings. The look on screen
    /// stays until a usable replacement arrives; the launcher never falls back to a stand-in.
    fn reload_look(&mut self, now: f64) {
        self.state.want_reload_look = false;
        let Some(game) = self.game() else {
            self.state
                .show_toast("No game files there; keeping the look already loaded", now);
            return;
        };
        let overrides = overrides_for(&self.state);
        let track = self.state.settings.launcher.music_track.clone();
        self.state.use_hd_pack();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(assets::load_with_music(&game, &overrides, &track));
        });
        self.look_job = Some(rx);
        self.state.look_loading = true;
    }

    /// Starts decoding a music track: a stream under `files/`, or the title music when empty.
    fn load_track(&mut self, track: String) {
        let Some(game) = self.game() else { return };
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let music = if track.is_empty() {
                assets::find_title_music(&game)
            } else {
                assets::load_music(&game, &track)
            };
            let _ = tx.send(music);
        });
        self.music_job = Some(rx);
    }

    /// A different track than the one playing, at random.
    fn shuffle_pick(&mut self) -> Option<String> {
        let tracks = &self.theme.tracks;
        let playing = self.audio.music_source();
        let others: Vec<&str> = tracks
            .iter()
            .map(|t| t.stream.as_str())
            .filter(|s| !s.is_empty())
            .filter(|s| !playing.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(s)))
            .collect();
        if others.is_empty() {
            return None;
        }
        // xorshift
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        Some(others[(self.seed % others.len() as u64) as usize].to_string())
    }

    fn poll_jobs(&mut self, ctx: &egui::Context, now: f64) {
        if self.state.want_reload_look {
            self.reload_look(now);
        }
        if let Some(job) = &self.look_job {
            match job.try_recv() {
                Ok(look) => {
                    self.look_job = None;
                    self.state.look_loading = false;
                    let music = look.music.clone();
                    match Theme::from_assets(ctx, look) {
                        Some(theme) => {
                            self.theme = theme;
                            self.music_seconds = music.as_ref().map_or(0.0, Music::seconds);
                            self.audio.set_music(music);
                            self.state.show_toast("Loaded the look from your game files", now);
                        }
                        None => self.state.show_toast(
                            "That folder lacks the game's font or button art; keeping the look already loaded",
                            now,
                        ),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.look_job = None;
                    self.state.look_loading = false;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }

        // Music: the track asked for, or the next one when shuffling.
        let launcher = &self.state.settings.launcher;
        if launcher.music_shuffle
            && !launcher.mute_music
            && self.music_job.is_none()
            && self.state.want_track.is_none()
            && self.music_seconds > 0.0
            && now >= self.next_shuffle
            && self.shuffle_failed < 3
            && self.audio.music_seconds_played() >= self.music_seconds as f64
        {
            self.state.want_track = self.shuffle_pick();
        }
        if let Some(track) = self.state.want_track.take() {
            self.load_track(track);
        }
        if let Some(job) = &self.music_job {
            match job.try_recv() {
                Ok(music) => {
                    self.music_job = None;
                    if let Some(music) = music {
                        self.music_seconds = music.seconds();
                        self.shuffle_failed = 0;
                        self.audio.set_music(Some(music));
                    } else {
                        // Shuffling, another is picked, but not at once, and not for ever: they may
                        // all be like it.
                        self.next_shuffle = now + 10.0;
                        self.shuffle_failed += 1;
                        self.state
                            .show_toast("That music could not be read from your game files", now);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.music_job = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        self.part("music");
        self.state.poll_dialog();
        if self.options.screenshot.is_none() {
            self.state.refresh_devices(now, Audio::output_devices);
        }
        self.part("devices");
        let busy = ctx.input(|i| i.pointer.any_down());
        self.state.tick_updates(now, self.options.screenshot.is_some() || self.options.pretend_update.is_some(), busy);
        self.part("tick_updates");
        self.state.tick_hd(now);
        self.part("tick_hd");

        // Files can appear or vanish while the launcher is open; look again now and then.
        if now >= self.next_check {
            self.next_check = now + 2.0;
            self.state.look_at_paths_later();
        }
        self.state.take_paths_look();
        self.part("checks");
        self.state.poll_extraction(now);
        self.state.poll_mods();

        self.state.tick_app(now);
        // (A phone left to itself would go to sleep, and stop what it does.)
        if self.state.host.is_some() {
            let working = self.state.app.importing() || self.state.extraction.is_some();
            if working != std::mem::replace(&mut self.kept_awake, working) {
                #[cfg(any(target_os = "android", feature = "sdl-window"))]
                sb4_sdl::let_screen_sleep(!working);
            }
        }
        if let Some(host) = self.state.host.clone() {
            self.watch_app_game(&host, now);
        }

        // The launcher stays behind the game; note when the game ends, and come back.
        if let Some(child) = &mut self.child {
            let ended = child.try_wait();
            // A game to be started again says so when everything is on disk, before the system
            // is done with its process (which takes a tenth of a second and more).
            let leaving = matches!(ended, Ok(None)) && self.leaving.raised();
            if leaving {
                self.leaving_pid = Some(child.id());
            }
            if !matches!(ended, Ok(None)) || leaving {
                let child = self.child.take();
                // (Linux keeps a process that has ended until it is waited for.)
                #[cfg(not(any(windows, target_os = "macos")))]
                if let Some(mut child) = child.filter(|_| leaving) {
                    std::thread::spawn(move || child.wait());
                }
                #[cfg(any(windows, target_os = "macos"))]
                drop(child);
                self.state.game_running = false;
                // The window moves again from the next frame, which is not left to the next look.
                ctx.request_repaint();
                // Restart Game, chosen in the game's settings menu: started again from here,
                // the launcher staying behind it as it was.
                let restart = leaving || matches!(&ended, Ok(Some(status)) if status.code() == Some(sb4_settings::RESTART_EXIT_CODE));
                if restart {
                    self.start_game(now, false, true);
                    if self.child.is_some() {
                        return;
                    }
                }
                // Steam's controls, should the game have ended without giving them back.
                if let Some(folder) = self.state.settings_path.parent() {
                    sb4_input::steam::keep_note_in(folder, false);
                }
                self.state.screen_changed = now;
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                // It could not be started again: what `play` said about that stands.
                if restart {
                    return;
                }
                // Closing the game's window ends it with 0; anything else is a failure, which
                // would otherwise only show in the log.
                if let Ok(Some(status)) = ended
                    && !status.success()
                {
                    let log = game_log_path(&self.state.settings_path);
                    let report = crash_report_since(&crash_reports_dir(&self.state.settings_path), self.game_started);
                    self.state
                        .show_modal("The game stopped", game_failure_lines(&log, status, report.as_deref()));
                }
            }
        }
    }

    /// Starts the game through the app, which shows it over the launcher; or brings the one that
    /// runs back.
    fn play_in_app(&mut self, host: &Host, now: f64, calibrate: bool, again: bool) {
        self.state.want_play = false;
        if self.in_app.is_some() || host.playing() {
            self.in_app.get_or_insert(InApp { asked_at: now, seen: true, next_look: now });
            self.state.game_running = true;
            host.show_game();
            return;
        }
        if self.state.app.importing() || self.state.extraction.is_some() {
            self.state.show_toast("Your game files are still being put in place.", now);
            return;
        }
        if self.state.prepare_play(now, again).is_none() {
            return;
        }
        let mut args = self.options.game_args.clone();
        if calibrate {
            args.push("--hdr-calibration".into());
        }
        let run = Run { system_driver: self.state.settings.launcher.system_driver, args };
        self.game_started = std::time::SystemTime::now();
        match host.play(&run) {
            Ok(()) => {
                if let Some(sound) = &self.theme.sounds.play {
                    self.audio.play(sound, 1.0);
                }
                self.in_app = Some(InApp { asked_at: now, seen: false, next_look: now });
                self.state.game_running = true;
                self.state.mods.forget_pictures();
                self.state.screen_changed = now;
            }
            Err(why) => self.state.show_modal("Couldn't start the game", vec![why]),
        }
    }

    /// Goes on with a game this launcher's last process started: Android lets that one go to make
    /// room for the game. The game is still there, or how it ended is yet to be said.
    fn find_app_game(&mut self, host: &Host) {
        let Some(since) = host.left_playing() else { return };
        self.game_started = since;
        self.in_app = Some(InApp { asked_at: 0.0, seen: true, next_look: 0.0 });
        self.state.game_running = host.playing();
    }

    /// Looks whether the game the app started is still there, and comes back when it is not.
    fn watch_app_game(&mut self, host: &Host, now: f64) {
        let Some(game) = &mut self.in_app else { return };
        if now < game.next_look {
            return;
        }
        game.next_look = now + 0.25;
        if host.playing() {
            game.seen = true;
            return;
        }
        // Its process takes a moment to be there.
        if !game.seen && now - game.asked_at < APP_GAME_STARTS_WITHIN {
            return;
        }
        self.in_app = None;
        self.state.game_running = false;
        self.state.screen_changed = now;
        let end = host.end(self.game_started);
        if end == End::Restart {
            return self.play_in_app(host, now, false, true);
        }
        if let End::Failed(how) = end {
            let report = crash_report_since(&crash_reports_dir(&self.state.settings_path), self.game_started);
            // The files themselves are out of the player's sight here: they are offered to other
            // apps instead, the crash report or, without one, the game's log.
            let log = host.game_log();
            let mut lines = failure_lines(&log, &how, report.as_deref()).into_iter().filter(|l| !l.starts_with(REPORT_AT) && !l.starts_with(LOG_AT)).collect();
            self.state.driver_after_failure(host, how.starts_with(crate::host::CRASHED), self.game_started, &mut lines);
            let report = report.or_else(|| log.is_file().then_some(log));
            self.state.game_failed(lines, report);
        }
    }

    /// Saves the settings and starts the game, or explains what is missing.
    fn play(&mut self, now: f64) {
        self.start_game(now, false, false);
    }

    /// Starts the game; with `calibrate`, only to show the HDR calibration on the game's own
    /// screen (the launcher's window is not HDR), after which it ends by itself. With `again`, it
    /// is the one that just ended, started again (Restart Game), from the same files.
    fn start_game(&mut self, now: f64, calibrate: bool, again: bool) {
        if let Some(host) = self.state.host.clone() {
            return self.play_in_app(&host, now, calibrate, again);
        }
        // One game at a time: Play while it runs brings it to the front instead.
        if self.child.is_some() {
            self.state.want_play = false;
            self.show_game(now);
            return;
        }
        let began = std::time::Instant::now();
        let Some(exe) = self.state.prepare_play(now, again) else {
            return;
        };
        let prepared = began.elapsed();
        // Nor a second one beside a game that an earlier launcher started: both would write the
        // same save.
        if let Some(pid) = crate::saves::process_running_besides(&exe, self.leaving_pid) {
            let shown = raise_window_of(pid);
            self.state.show_toast(
                if shown { "The game is already running." } else { "The game is already running, but its window isn't open yet." },
                now,
            );
            return;
        }
        let checked = began.elapsed();
        let mut command = build_game_command(
            &exe,
            &self.state.settings_path,
            self.options.nand.as_deref(),
            &self.options.game_args,
            calibrate,
            again,
            Some((prepared, checked - prepared)),
        );
        self.leaving.clear();
        #[cfg(not(any(windows, target_os = "macos")))]
        let pipe = launcher_pipe(&mut command);
        let spawned = command.spawn();
        match spawned {
            Ok(child) => {
                if let Some(sound) = &self.theme.sounds.play {
                    self.audio.play(sound, 1.0);
                }
                // The launcher never closes itself: it waits behind the game, saying so.
                #[cfg(any(windows, target_os = "macos"))]
                wake_when_ended(child.id(), &self.leaving, self.ctx.clone());
                #[cfg(not(any(windows, target_os = "macos")))]
                if let Some((reader, writer)) = pipe {
                    // The game has its own copy of this end: with it gone here, the pipe ends
                    // as the game does.
                    drop(writer);
                    wake_when_ended(child.id(), reader, &self.leaving, self.ctx.clone());
                }
                self.child = Some(child);
                self.game_started = std::time::SystemTime::now();
                self.state.game_running = true;
                self.state.mods.forget_pictures();
                self.state.screen_changed = now;
            }
            Err(e) => self.state.show_modal(
                "Couldn't start the game",
                vec![e.to_string(), format!("Program: {}", exe.display())],
            ),
        }
    }

    /// Starts the launcher again, with the arguments it was started with, and ends this one: the
    /// program on disk is the new one after an update.
    fn restart(&mut self, now: f64) {
        if self.child.is_some() {
            self.state.show_toast("Close the game first, then restart the launcher.", now);
            return;
        }
        if self.state.extraction.is_some() {
            self.state.show_toast("The game is being extracted: restart the launcher when it is done.", now);
            return;
        }
        if self.state.mods.busy() {
            self.state.show_toast("A mod is being installed: restart the launcher when it is done.", now);
            return;
        }
        // What is being changed is kept for the next one.
        let saved = self.state.save().is_ok();
        let exe = self.state.updates.exe.clone();
        let mut command = again(&exe);
        // The game's folder is in the settings, where they could be written.
        if let (false, Some(dir)) = (saved, &self.state.settings.game.extracted_dir) {
            command.arg(GAME_FOLDER).arg(dir);
        }
        match command.spawn() {
            Ok(_) => {
                self.state.updates.quit_confirmed = true;
                self.state.want_quit = true;
            }
            Err(e) => self.state.show_modal(
                "Couldn't restart the launcher",
                vec![e.to_string(), format!("Program: {}", exe.display())],
            ),
        }
    }

    /// Brings the running game's window to the front, restored if it was minimised.
    fn show_game(&mut self, now: f64) {
        if let Some(host) = &self.state.host {
            return host.show_game();
        }
        let Some(child) = &self.child else {
            return;
        };
        if !raise_window_of(child.id()) {
            self.state
                .show_toast("The game's window isn't open yet.", now);
        }
    }

    /// Carries out the one-off actions requested on the command line, once the window is up.
    fn run_script(&mut self, ctx: &egui::Context) {
        if self.scripted || self.frame < 12 {
            return;
        }
        self.scripted = true;
        if self.options.press_play {
            self.state.want_play = true;
        }
        for what in self.options.start.clone() {
            match what.as_str() {
                "hd-build" => self.state.hd_build_now(),
                "check" => self.state.updates.want_check = true,
                other => eprintln!("[launcher] unknown --start `{other}`"),
            }
        }
        if let Some(name) = self.options.open_list.clone() {
            // Ask the page to open the list as if its button had been clicked.
            ctx.data_mut(|d| d.insert_temp(Id::new("scripted_open_list"), name));
        }
    }

    /// Gives the frame that is about to be drawn its time, and says when the next is to come.
    ///
    /// The sky and the prompts animate, so the launcher draws continuously, as long as anyone can
    /// see them and no game runs. Minimised, or under the game's window, nothing shows, and the
    /// game wants the graphics card: then it only looks now and then (the game's end, the next
    /// track, the window coming back). Beside the game, on another monitor or in the part of the
    /// screen it leaves, nothing moves either (see [`Drawing::Still`]): a frame is drawn for
    /// input, at the pace the screen's rate or an even share of it of 60 a second or more gives,
    /// and otherwise only for the same looks, or, in front with a gamepad connected, for a read
    /// of the gamepads (see [`still_wait`]).
    ///
    /// Where the screen's refresh is known, a frame that was asked for ahead of its time (see
    /// [`Pacer`]) waits here until then; it is drawn for the time it is then, and shows the
    /// pointer where it is then. Where no refresh is known (elsewhere than on Windows, and on
    /// Windows where neither the compositor nor the display mode says), such a frame is drawn as
    /// it comes, the presenting waiting for the screen as it did there.
    fn pace(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let (minimised, focused) = (raw_input.viewport().minimized == Some(true), raw_input.focused);
        let at = raw_input.time.unwrap_or(0.0);
        if let Some(window) = self.window
            && !minimised
            && !focused
            && self.options.screenshot.is_none()
            && at - self.seen.looked_at >= SELDOM_MS as f64 / 1000.0
        {
            self.seen = Seen { in_view: window_in_view(window), looked_at: at };
        }
        self.held = std::time::Duration::ZERO;
        self.reading_pads = false;
        // (A run that times the frames is looked at in a window that may well be covered, and is
        // drawn as if it were seen.)
        let in_view = if self.window.is_some() { self.seen.in_view } else { counts_as_seen(self.state.game_running) };
        self.drawing = drawing(minimised, focused, in_view || self.frame_log.is_some(), holds_still(&self.state, self.options.screenshot.is_some()));
        if self.drawing == Drawing::Seldom {
            self.pacer = Pacer::default();
            self.next_frame = std::time::Duration::from_millis(SELDOM_MS);
            return;
        }
        let (period, from) = self.refresh.period(self.window);
        // (Linux: the screen's rate, as SDL lists the screens, by the size of the one the window
        // is on.)
        #[cfg(not(any(windows, target_os = "macos")))]
        let (period, from) = match period {
            Some(period) => (Some(period), from),
            None => {
                let viewport = raw_input.viewport();
                let size = viewport.monitor_size.map(|size| size * viewport.native_pixels_per_point.unwrap_or(1.0));
                let period = refresh_period(&self.state.monitors, size.map(|size| (size.x.round() as u32, size.y.round() as u32)));
                (period, if period.is_some() { RefreshFrom::Mode } else { RefreshFrom::Nowhere })
            }
        };
        if let Some(log) = &mut self.frame_log {
            log.refresh(period, from.name());
        }
        let interval = frame_interval(period, self.state.game_running);
        let began = std::time::Instant::now();
        let paced = self.pacer.frame(began, interval, period.is_some());
        // Held still, the next frame is the next look (or read of the gamepads), unless input
        // comes first.
        let look = (self.drawing == Drawing::Still).then(|| {
            let pad = self.pads.name().is_some();
            self.reading_pads = focused && pad;
            still_wait(focused, pad)
        });
        self.next_frame = look.unwrap_or(paced.next);
        if paced.hold.is_zero() {
            return;
        }
        std::thread::sleep(paced.hold);
        self.held = began.elapsed();
        // (What the wait overran is not passed on to the next frame.)
        self.next_frame = look.unwrap_or(paced.next.saturating_sub(self.held.saturating_sub(paced.hold)));
        raw_input.time = raw_input.time.map(|time| time + self.held.as_secs_f64());
        if let Some((x, y)) = self.window.and_then(pointer_in_window) {
            let points = ctx.pixels_per_point();
            show_pointer_where_it_is(&mut raw_input.events, pos2(x / points, y / points));
        }
    }

    /// Notes in the frame log that a part of the frame's work ended (see `framelog`).
    fn part(&mut self, name: &str) {
        if let Some(log) = &mut self.frame_log {
            log.part(name);
        }
    }

    /// The unattended walk through the screens that `--tour` asks for.
    fn tour(&mut self, now: f64) {
        let Some(seconds) = self.options.tour.filter(|s| *s > 0.0) else {
            return;
        };
        let (screen, tab) = crate::framelog::TOUR[(now / seconds) as usize % crate::framelog::TOUR.len()];
        if let Some(tab) = tab {
            self.state.tab = tab;
            self.state.cursors[2] = crate::state::settings_tabs().iter().position(|t| *t == tab).unwrap_or(0);
        }
        self.state.go(screen, now);
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.options.screenshot.clone() else {
            return;
        };
        // GameBanana's list and its pictures come over the network: waited for, for so long.
        let waiting = self.state.mods.loading() && self.frame < SCREENSHOT_AFTER_FRAMES + 60 * 30;
        if !self.screenshot_requested && self.frame >= SCREENSHOT_AFTER_FRAMES && !waiting {
            self.screenshot_requested = true;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot);
        }
        let image = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let rgba: Vec<u8> = image
                .pixels
                .iter()
                .flat_map(|p| p.to_srgba_unmultiplied())
                .collect();
            match crate::util::write_png(&path, image.width() as u32, image.height() as u32, &rgba)
            {
                Ok(()) => println!("screenshot saved: {}", path.display()),
                Err(e) => eprintln!("screenshot failed: {e}"),
            }
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

/// Draws one frame of the interface: the sky, the title strip, the current screen, and any
/// overlay (drop-down list, prompt, message). Independent of the window, so tests can drive it.
pub fn draw_frame(ctx: &egui::Context, state: &mut State, cx: &Cx) {
    // The launcher's words follow the game's language as it is chosen.
    cx.theme.set_language(state.settings.play.language);
    // Every move with the keys or the D-pad is heard, on whichever screen or list it lands:
    // the game's tick for a direction, its cancel sound for Back (B or Circle on a gamepad).
    if cx.nav.up || cx.nav.down || cx.nav.left || cx.nav.right {
        cx.sfx(crate::ui::Sfx::Hover);
    }
    if cx.nav.back {
        cx.sfx(crate::ui::Sfx::Back);
    }
    let screen = ctx.screen_rect();
    let s = cx.s;
    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show(ctx, |ui| {
            let sky = state.sky;
            cx.theme.paint_sky(
                ui.painter(),
                screen,
                cx.motion(),
                sky.from,
                sky.to,
                sky.blend(cx.motion()),
            );
            shade(ui, cx, screen);
            // A dark fade behind the menu column, so its white lettering reads over any sky.
            sb4_look::settings::column_shade(ui.painter(), cx, screen);

            let strip = Rect::from_min_size(screen.min, vec2(screen.width(), TITLE_STRIP * s));
            // (A phone's screen has no window to move or close.)
            let area = if phone() { state.clear_of_insets(screen) } else { Rect::from_min_max(pos2(screen.left(), strip.bottom()), screen.max) };
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(area), |ui| {
                state.draw_screen(ui, cx);
            });
            if !phone() {
                title_strip(ui, cx, state, strip);
            }

            // A quick fade whenever the screen changes; none into the game's running screen,
            // where nothing moves.
            let since = (cx.time - state.screen_changed) as f32;
            if since < 0.25 && state.screen_changed > 0.0 && !state.game_running {
                let alpha = (1.0 - since / 0.25) * 0.5;
                cx.theme.fill(ui.painter(), if phone() { screen } else { area }, fade(color::NIGHT_BOTTOM, alpha));
            }
            // macOS draws its own edge and resizes from it.
            if !cfg!(target_os = "macos") && !phone() {
                window_border(ui, cx);
                window_edges(ui, cx);
            }
        });
    draw_overlays(state, ctx, cx);
    // Last, so nothing set earlier in the frame brings the system pointer back.
    cx.theme.paint_pointer(ctx, cx.s);
}

/// Pixels to a point on a screen of `size` pixels that the system enlarges `scale` times.
#[cfg(any(target_os = "android", feature = "sdl-window"))]
pub(crate) fn pixels_per_point(_size: (u32, u32), scale: f32) -> f32 {
    scale
}

/// Darkens the sky where text sits, so it reads: down the left behind the menu, and along the
/// top and bottom.
fn shade(ui: &egui::Ui, cx: &Cx, screen: Rect) {
    let painter = ui.painter();
    let night = |a: f32| fade(Color32::from_rgb(4, 6, 26), a);
    let left = Rect::from_min_max(screen.min, pos2(screen.left() + screen.width() * 0.5, screen.bottom()));
    cx.theme.fill_h(painter, left, night(0.62), night(0.0));
    let top = Rect::from_min_max(screen.min, pos2(screen.right(), screen.top() + screen.height() * 0.22));
    cx.theme.fill_v(painter, top, night(0.55), night(0.0));
    let bottom = Rect::from_min_max(
        pos2(screen.left(), screen.bottom() - screen.height() * 0.18),
        screen.max,
    );
    cx.theme.fill_v(painter, bottom, night(0.0), night(0.6));
}

/// How far from the window's left edge the macOS title bar buttons reach, in points at the
/// launcher's smallest scale: the room the title strip leaves for them.
const TRAFFIC_LIGHTS: f32 = 76.0;

/// The window's own title strip: the launcher's name on the left, the window buttons on the
/// right (the HOME Menu's minus, the world map's frame, the guidance cross), straight over the
/// sky with nothing dividing it from the rest of the window. Dragging it moves the window; a
/// double click maximises it. On macOS the system's buttons sit over the strip's left end, so
/// the launcher's name starts after them and it has none of its own.
fn title_strip(ui: &egui::Ui, cx: &Cx, state: &mut State, strip: Rect) {
    let s = cx.s;
    let painter = ui.painter();

    // The game's picture of the player's ship beside the launcher's name.
    let side = strip.height() * sb4_look::settings::SHIP_SHARE;
    let left = strip.left() + if cfg!(target_os = "macos") { TRAFFIC_LIGHTS * s } else { 0.0 };
    let ship = Rect::from_center_size(
        pos2(left + 12.0 * s + side * 0.5, strip.center().y + 1.0 * s),
        vec2(side, side),
    );
    let has_ship = cx
        .theme
        .pic(painter, Pic::Ship, ship, Color32::WHITE, false)
        .is_some();
    let name_left = if has_ship {
        ship.right() + 7.0 * s
    } else {
        left + 16.0 * s
    };
    cx.theme.text_ink(
        painter,
        Face::Body,
        pos2(name_left, strip.center().y),
        Align2::LEFT_CENTER,
        LAUNCHER_NAME,
        17.0 * s,
        Ink::plain(color::SKY_DIM).shadowed(Color32::from_black_alpha(100)),
    );

    let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
    let mac = cfg!(target_os = "macos");
    let button = vec2(50.0 * s, strip.height());
    let close = Rect::from_min_size(pos2(strip.right() - button.x, strip.top()), button);
    let max = close.translate(vec2(-button.x, 0.0));
    let min = max.translate(vec2(-button.x, 0.0));

    // The strip itself moves the window, and a double click on it zooms it.
    let grab = Rect::from_min_max(strip.min, pos2(if mac { strip.right() } else { min.left() }, strip.bottom()));
    let response = ui.interact(grab, Id::new("title_strip"), Sense::click_and_drag());
    if response.double_clicked() {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if response.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }

    for (rect, id, pic, fallback, danger) in [
        (min, "window_minimize", Pic::Minus, "-", false),
        (max, "window_maximize", Pic::Square, "o", false),
        (close, "window_close", Pic::Cross, "x", true),
    ] {
        // The system's own buttons do this on macOS.
        if mac {
            break;
        }
        let id = Id::new(id);
        let response = ui.interact(rect, id, Sense::click());
        if response.hovered() {
            cx.hover(id);
        }
        // Lit by the mark itself, a size up and white (the cross red), with no box behind it.
        let hot = response.hovered();
        let side = strip.height()
            * if pic == Pic::Square { 0.42 } else { 0.38 }
            * if hot { 1.15 } else { 1.0 };
        let mark = Rect::from_center_size(rect.center(), vec2(side, side));
        let tint = match (hot, danger) {
            (false, _) => color::SKY_DIM,
            (true, false) => Color32::WHITE,
            (true, true) => Color32::from_rgb(255, 96, 80),
        };
        if cx.theme.pic(painter, pic, mark, tint, false).is_none() {
            cx.theme.text(
                painter,
                Face::Body,
                rect.center(),
                Align2::CENTER_CENTER,
                fallback,
                18.0 * s,
                tint,
            );
        }
        if response.clicked() {
            match pic {
                Pic::Minus => ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true)),
                Pic::Square => ui
                    .ctx()
                    .send_viewport_cmd(ViewportCommand::Maximized(!maximized)),
                _ => {
                    cx.sfx(Sfx::Back);
                    state.want_quit = true;
                }
            }
        }
    }
}

/// Brings the top-level window of process `pid` to the front, restoring it if minimised. False when
/// the process has no visible window (yet). Allowed because the launcher is in front when its
/// button is pressed, and Windows lets the foreground program hand the front to another.
#[cfg(windows)]
fn raise_window_of(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SW_RESTORE, SetForegroundWindow, ShowWindow,
    };

    struct Search {
        pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Search` passed to `EnumWindows` below, alive for its call.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: `hwnd` is a window Windows is enumerating; `owner` outlives the call.
        let is_main = unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
            owner == search.pid && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null()
        };
        if is_main {
            search.found = hwnd;
            0
        } else {
            1
        }
    }

    let mut search = Search {
        pid,
        found: std::ptr::null_mut(),
    };
    // SAFETY: the callback only reads windows and writes `search`, which outlives the call; the
    // window found is used at once, while the game that owns it is running.
    unsafe {
        EnumWindows(Some(each), &mut search as *mut Search as LPARAM);
        if search.found.is_null() {
            return false;
        }
        if IsIconic(search.found) != 0 {
            ShowWindow(search.found, SW_RESTORE);
        }
        SetForegroundWindow(search.found);
    }
    true
}

/// Brings the program of process `pid` to the front. False when there is no such program, or
/// macOS did not bring it forward. (A program is found by its process, not by a window, so one
/// that has not opened its window yet is brought forward too.)
#[cfg(target_os = "macos")]
fn raise_window_of(pid: u32) -> bool {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    let Ok(pid) = i32::try_from(pid) else { return false };
    // (Before macOS 14 the second flag is what lets the launcher hand the front over.)
    #[allow(deprecated)]
    let options = NSApplicationActivationOptions::NSApplicationActivateAllWindows
        | NSApplicationActivationOptions::NSApplicationActivateIgnoringOtherApps;
    // SAFETY: both calls are plain requests to the system about a process.
    unsafe { NSRunningApplication::runningApplicationWithProcessIdentifier(pid).is_some_and(|app| app.activateWithOptions(options)) }
}

/// Linux: a desktop gives the front only to the program the player is using (Wayland's never to
/// another program's window): the game's window is left where it is. True while the game
/// runs, so the launcher does not say its window is not open.
#[cfg(not(any(windows, target_os = "macos")))]
fn raise_window_of(pid: u32) -> bool {
    crate::updates::update::process_alive(pid)
}

/// Quitting from the system: Cmd+Q, the Dock's menu, logging out. AppKit ends the launcher at
/// once, past the question closing asks while an update or an extraction runs. While there is
/// nothing to ask it still does (so a logout goes on); while there is, the system's quit is
/// turned down and the window is asked to close instead, which asks.
#[cfg(target_os = "macos")]
mod system_quit {
    use egui::{Context, ViewportCommand};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Sel};
    use objc2::sel;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::MainThreadMarker;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The launcher's window, once the answer is in place.
    static WINDOW: OnceLock<Context> = OnceLock::new();
    /// Closing now would ask first.
    static ASKS: AtomicBool = AtomicBool::new(false);

    /// `applicationShouldTerminate:`: 0 is "do not quit", 1 "quit now".
    extern "C" fn should_terminate(_this: &AnyObject, _command: Sel, _app: &AnyObject) -> usize {
        match WINDOW.get() {
            Some(window) if ASKS.load(Ordering::Relaxed) => {
                window.send_viewport_cmd(ViewportCommand::Close);
                window.request_repaint();
                0
            }
            _ => 1,
        }
    }

    /// Every frame, on the main thread: whether closing would ask now; the first time, the
    /// system's question is answered from here on.
    pub(super) fn follow(ctx: &Context, asks: bool) {
        ASKS.store(asks, Ordering::Relaxed);
        if WINDOW.get().is_some() {
            return;
        }
        let Some(main) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(main);
        // SAFETY: winit's delegate answers no such message; one is added to its class, on the
        // main thread, and the delegate set again so the application asks it.
        unsafe {
            let Some(delegate) = app.delegate() else { return };
            let class: &AnyClass = (*Retained::as_ptr(&delegate).cast::<AnyObject>()).class();
            let imp: unsafe extern "C" fn() = std::mem::transmute(should_terminate as extern "C" fn(&AnyObject, Sel, &AnyObject) -> usize);
            objc2::ffi::class_addMethod(class as *const AnyClass as *mut _, sel!(applicationShouldTerminate:).as_ptr(), Some(imp), c"Q@:@".as_ptr());
            app.setDelegate(Some(&delegate));
        }
        let _ = WINDOW.set(ctx.clone());
    }
}

/// Where the length of a refresh came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefreshFrom {
    /// The desktop's compositor.
    Compositor,
    /// The display mode of the screen the window is on.
    Mode,
    /// Nowhere: a sixtieth of a second is taken.
    Nowhere,
}

impl RefreshFrom {
    fn name(self) -> &'static str {
        match self {
            RefreshFrom::Compositor => "dwm",
            RefreshFrom::Mode => "mode",
            RefreshFrom::Nowhere => "none",
        }
    }
}

/// How long one refresh of the screen the window is on takes, in seconds, and who said so. The
/// compositor is asked every frame; where it does not say (it refuses a window that has not
/// presented yet, or one on a desktop it does not draw), the screen's display mode is, looked at
/// again every two seconds since the system takes its time over that.
#[derive(Default)]
struct Refresh {
    mode: Option<(std::time::Instant, Option<f64>)>,
}

impl Refresh {
    fn period(&mut self, window: Option<isize>) -> (Option<f64>, RefreshFrom) {
        if let Some(period) = compositor_period(window) {
            return (Some(period), RefreshFrom::Compositor);
        }
        let now = std::time::Instant::now();
        let mode = match self.mode {
            Some((at, mode)) if now.duration_since(at) < std::time::Duration::from_secs(2) => mode,
            _ => {
                let mode = mode_period(window);
                self.mode = Some((now, mode));
                mode
            }
        };
        match mode {
            Some(period) => (Some(period), RefreshFrom::Mode),
            None => (None, RefreshFrom::Nowhere),
        }
    }
}

#[cfg(windows)]
fn compositor_period(window: Option<isize>) -> Option<f64> {
    use windows_sys::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    // SAFETY: the structure is filled in by the call, which is told its size.
    let rate = unsafe {
        let mut info: DWM_TIMING_INFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<DWM_TIMING_INFO>() as u32;
        let hwnd = window.map_or(std::ptr::null_mut(), |window| window as windows_sys::Win32::Foundation::HWND);
        if DwmGetCompositionTimingInfo(hwnd, &mut info) != 0 {
            return None;
        }
        f64::from(info.rateRefresh.uiNumerator) / f64::from(info.rateRefresh.uiDenominator.max(1))
    };
    (20.0..=1000.0).contains(&rate).then(|| 1.0 / rate)
}

/// The rate of a screen Windows calls `told` Hz. It cuts the fraction off: 59 is 59.94, and one
/// paced at 59 falls behind the screen by a refresh every few seconds, a hitch each time.
/// (Above these the fraction is less than the pace runs ahead by, see `AHEAD_OF_REFRESH`.)
#[cfg(windows)]
fn real_rate(told: u32) -> f64 {
    f64::from(told + u32::from(matches!(told, 23 | 29 | 47 | 59 | 71 | 74 | 89)))
}

/// The refresh rate of the display mode of the screen most of the window is on.
#[cfg(windows)]
fn mode_period(window: Option<isize>) -> Option<f64> {
    use windows_sys::Win32::Graphics::Gdi::{
        DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromWindow,
    };
    let hwnd = window? as windows_sys::Win32::Foundation::HWND;
    // SAFETY: both structures are filled in by the calls, each told its size; the device name is
    // the one the first call wrote, with its end.
    let rate = unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut _) == 0 {
            return None;
        }
        let mut mode: DEVMODEW = std::mem::zeroed();
        mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) == 0 {
            return None;
        }
        real_rate(mode.dmDisplayFrequency)
    };
    // (0 and 1 mean the hardware's default, not a rate.)
    (20.0..=1000.0).contains(&rate).then(|| 1.0 / rate)
}

/// Elsewhere vsync is left to do it, and a sixtieth of a second is the pace.
#[cfg(not(windows))]
fn compositor_period(_window: Option<isize>) -> Option<f64> {
    None
}

#[cfg(not(windows))]
fn mode_period(_window: Option<isize>) -> Option<f64> {
    None
}

/// Linux: how long one refresh of the screen the window is on takes, in seconds, from the
/// `monitors` as SDL lists them. Which of them it is, the window system tells by its size in
/// pixels alone (`size`); where that fits several, or none, it is the fastest of those, as vsync
/// holds the launcher back to the screen's own rate.
#[cfg(not(any(windows, target_os = "macos")))]
fn refresh_period(monitors: &[crate::monitors::Monitor], size: Option<(u32, u32)>) -> Option<f64> {
    let fastest = |fits: &dyn Fn(&crate::monitors::Mode) -> bool| monitors.iter().map(|m| &m.current).filter(|mode| fits(mode)).map(|mode| mode.refresh).max();
    let rate = fastest(&|mode| Some((mode.width, mode.height)) == size).or_else(|| fastest(&|_| true))?;
    (20..=1000).contains(&rate).then(|| 1.0 / f64::from(rate))
}

/// Has the window look at once when the process `pid` (the game) ends: while nobody sees the
/// launcher it looks only now and then, and a game that is to be started again (Restart Game)
/// would wait for that look.
#[cfg(windows)]
fn wake_when_ended(pid: u32, leaving: &Leaving, ctx: egui::Context) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{INFINITE, OpenProcess, WaitForMultipleObjects};
    // The right to wait for the process to end.
    const SYNCHRONIZE: u32 = 0x0010_0000;
    let event = leaving.event;
    let _ = std::thread::Builder::new().name("game-ends".into()).spawn(move || {
        // SAFETY: the process handle is used only here, and closed after the wait; the event
        // is the launcher's, which stays until the program ends.
        unsafe {
            let process = OpenProcess(SYNCHRONIZE, 0, pid);
            if process.is_null() {
                return;
            }
            // Either: the process ends, or it says that it is to be started again.
            WaitForMultipleObjects(2, [process, event as _].as_ptr(), 0, INFINITE);
            CloseHandle(process);
        }
        ctx.request_repaint();
    });
}

/// Linux: gives the game about to be started by `command` the writing end of a pipe, and says
/// which it is in [`sb4_settings::LAUNCHER_PIPE`]. A byte through it says that the game is to be
/// started again and everything it had to write is on disk; its end, that the game has ended.
/// None where no pipe could be made: the launcher's own looks do then.
#[cfg(not(any(windows, target_os = "macos")))]
fn launcher_pipe(command: &mut Command) -> Option<(std::io::PipeReader, std::io::PipeWriter)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (reader, writer) = std::io::pipe().ok()?;
    let fd = writer.as_raw_fd();
    command.env(sb4_settings::LAUNCHER_PIPE, fd.to_string());
    // SAFETY: only `fcntl` runs between the fork and the exec, which is safe there. It is the
    // game's own copy that is kept through the exec: no other program started here gets one.
    unsafe {
        command.pre_exec(move || match libc::fcntl(fd, libc::F_SETFD, 0) {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    Some((reader, writer))
}

/// Linux: the same, from the game's pipe (see [`launcher_pipe`]).
#[cfg(not(any(windows, target_os = "macos")))]
fn wake_when_ended(pid: u32, mut pipe: std::io::PipeReader, leaving: &Leaving, ctx: egui::Context) {
    use std::io::Read;
    let said = leaving.said.clone();
    let _ = std::thread::Builder::new().name("game-ends".into()).spawn(move || {
        if matches!(pipe.read(&mut [0]), Ok(1)) {
            said.store(true, std::sync::atomic::Ordering::Release);
        } else {
            // The pipe ends a moment before the process can be waited for. It is left to be
            // waited for by the launcher, which asks how it ended.
            // SAFETY: the structure is plain data, filled in by the call.
            unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT);
            }
        }
        ctx.request_repaint();
    });
}

/// On macOS the launcher's own looks do (at most a quarter of a second late).
#[cfg(target_os = "macos")]
fn wake_when_ended(_pid: u32, _leaving: &Leaving, _ctx: egui::Context) {}

/// The window's handle, as a number, for [`window_in_view`].
#[cfg(all(windows, not(feature = "sdl-window")))]
fn window_of(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(any(windows, target_os = "android", feature = "sdl-window")))]
fn window_of(_cc: &eframe::CreationContext<'_>) -> Option<isize> {
    None
}

/// Whether anyone can see any of the window: it is not minimised, not on another virtual
/// desktop, and some of it is not under other windows (the game's, mostly, which covers all of it
/// or the part of the screen it has). Found by asking which window is on top at a grid of points
/// over it; a window that cannot be asked about counts as seen.
#[cfg(windows)]
fn window_in_view(window: isize) -> bool {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetWindowRect, IsIconic, IsWindowVisible, WindowFromPoint};
    let hwnd = window as windows_sys::Win32::Foundation::HWND;
    let mut area = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut cloaked = 0u32;
    // SAFETY: each call only reads the window or fills in what it is given.
    unsafe {
        if IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
            return false;
        }
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as _, &mut cloaked as *mut u32 as *mut _, 4) == 0 && cloaked != 0 {
            return false;
        }
        if GetWindowRect(hwnd, &mut area) == 0 {
            return true;
        }
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        if width < 8 || height < 8 {
            return true;
        }
        // Inside the edge, where the rounded corners and the shadow are not.
        for row in 0..6 {
            for column in 0..9 {
                let at = POINT { x: area.left + 4 + (width - 8) * column / 8, y: area.top + 4 + (height - 8) * row / 5 };
                let top = WindowFromPoint(at);
                if !top.is_null() && GetAncestor(top, GA_ROOT) == hwnd {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(not(windows))]
fn window_in_view(_window: isize) -> bool {
    true
}

/// Whether a window that cannot be asked about (see [`window_of`]) counts as seen while it is not
/// in front. Linux: Wayland tells no program what covers its window, and the game mostly covers
/// all of it, so it does not while a game runs, and the game keeps the graphics card.
fn counts_as_seen(beside_game: bool) -> bool {
    cfg!(any(windows, target_os = "macos")) || !beside_game
}

/// How many frames a second the launcher draws at least while a game runs beside it: no more
/// than the screen's own rate, as an even share of it (a screen of 175 a second shows every
/// second refresh, 87 a second).
const BESIDE_GAME_FPS: f64 = 60.0;

/// Gives the launcher's frames their times, from the desktop's refreshes. A driver setting can
/// override vsync and present at once, which drew thousands of frames a second, so the frames are
/// not left to the presenting; and the program does not wait for the desktop to refresh (which it
/// does not while the screen is locked, or off), but is asked to look again at the time. Where a
/// game runs, each frame takes several refreshes (see [`refreshes_per_frame`]), as each frame the
/// launcher draws takes a share of the graphics card the game would have: about 1.3 per cent of it
/// for every 60 a second.
///
/// Not every frame comes when it was asked to: the window library draws one at once for every
/// move of the mouse, key and click, and egui asks for one at once while something of its own
/// moves. Such a frame is ahead of its time, and is held until then (see [`Paced::hold`]), so that
/// the frames are an interval apart whoever asked for them.
#[derive(Default)]
struct Pacer {
    /// When the next frame is due.
    due: Option<std::time::Instant>,
}

/// What the [`Pacer`] says of a frame that is about to be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Paced {
    /// How long the frame is held back first: it was asked for ahead of its time.
    hold: std::time::Duration,
    /// How long after it begins (once held) the next one is due.
    next: std::time::Duration,
}

impl Pacer {
    /// A frame is about to be drawn at `now`, the frames being `interval` apart. One that comes
    /// ahead of its time is held until then where `hold_early` says so, and is otherwise drawn
    /// at once, the next being due an interval after it. Either way no frame that was not waited
    /// for moves the ones after it further off: counting each as an interval of its own, as this
    /// did, left the launcher without a frame for about six seconds after every thousand drawn
    /// for the mouse on a screen of 165 refreshes a second. The next is due an interval after
    /// this one was due, not after it was taken up (the lateness of the wake-ups does not add
    /// up); one taken up more than an interval late is not made up for, and begins the beat
    /// afresh: the next is an interval after it. (Drawn at once, as it was, the next was only
    /// drawn over; and the first frame for input after a still window's look, which is late by
    /// all the time since it, let the one after it through at once as well.)
    fn frame(&mut self, now: std::time::Instant, interval: std::time::Duration, hold_early: bool) -> Paced {
        // When this frame is due: no further off than an interval (it may have become shorter
        // since the last frame), and now where it is not to wait.
        let due = self.due.map_or(now, |due| due.min(now + if hold_early { interval } else { std::time::Duration::ZERO }));
        let begins = due.max(now);
        let next = if due + interval < begins { begins + interval } else { due + interval };
        self.due = Some(next);
        Paced { hold: begins - now, next: next - begins }
    }
}

/// Asks for the next frame in `wait`. egui takes the length of the frame it expects off what it
/// is asked for (a sixtieth of a second, however the frames really come) so as not to come late,
/// and draws a frame asked for in less than that at once: that much is added first, so that the
/// window library is told the wait itself.
fn ask_for_frame_in(ctx: &egui::Context, wait: std::time::Duration) {
    let taken_off = std::time::Duration::try_from_secs_f32(ctx.input(|i| i.predicted_dt)).unwrap_or_default();
    ctx.request_repaint_after(wait + taken_off);
}

/// A frame that was held back shows the pointer where it is by now: the last place the mouse
/// was moved to among the frame's `events` becomes `pointer` (in points), unless a click or
/// the pointer's leaving came after it, which stand as they were.
fn show_pointer_where_it_is(events: &mut [egui::Event], pointer: egui::Pos2) {
    let last = events
        .iter_mut()
        .rev()
        .find(|event| matches!(event, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::PointerGone));
    if let Some(egui::Event::PointerMoved(pos)) = last {
        *pos = pointer;
    }
}

/// Where the mouse pointer is over the window's inside, in pixels from its top left corner; none
/// while it is elsewhere.
#[cfg(windows)]
fn pointer_in_window(window: isize) -> Option<(f32, f32)> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos};
    let hwnd = window as windows_sys::Win32::Foundation::HWND;
    let mut at = POINT { x: 0, y: 0 };
    let mut inside = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: each call only fills in what it is given.
    let known = unsafe { GetCursorPos(&mut at) != 0 && ScreenToClient(hwnd, &mut at) != 0 && GetClientRect(hwnd, &mut inside) != 0 };
    (known && at.x >= 0 && at.y >= 0 && at.x < inside.right && at.y < inside.bottom).then_some((at.x as f32, at.y as f32))
}

/// Elsewhere the frames are not held back (see [`LauncherApp::pace`]), and this is not asked.
#[cfg(not(windows))]
fn pointer_in_window(_window: isize) -> Option<(f32, f32)> {
    None
}

/// How much shorter than a refresh the launcher's frames are apart where it alone draws. The
/// presenting waits for the screen (Fifo): a frame that comes a little early waits for its
/// refresh, so the screen is never left without a new one. Frames spaced exactly a refresh apart,
/// by a length that is a hair off the screen's (the system gives whole hertz, panels run a
/// hundredth off), slide against the refreshes and leave one with the old frame every few
/// seconds, which is seen as a hitch in the sky's slow movement.
const AHEAD_OF_REFRESH: f64 = 0.99;

/// How long the launcher's frames are apart: a little under a refresh of the screen, or where a
/// game runs the share of the refreshes that [`refreshes_per_frame`] gives (there the pace is
/// the only thing that holds the launcher back: nothing waits for the screen between them).
fn frame_interval(period: Option<f64>, beside_game: bool) -> std::time::Duration {
    // (Without a refresh to go by: a sixtieth of a second.)
    let period = period.unwrap_or(1.0 / BESIDE_GAME_FPS);
    if beside_game {
        std::time::Duration::from_secs_f64(period * f64::from(refreshes_per_frame(period).max(1)))
    } else {
        std::time::Duration::from_secs_f64(period * AHEAD_OF_REFRESH)
    }
}

/// How many of the desktop's refreshes, `period` seconds apart, one frame of the launcher takes
/// while a game runs: as many as leave it [`BESIDE_GAME_FPS`] frames a second or more, at least
/// one, and no more than eight.
fn refreshes_per_frame(period: f64) -> u32 {
    ((1.0 / period / BESIDE_GAME_FPS + 1e-6).floor() as u32).clamp(1, 8)
}

/// How the launcher draws, given what it can tell about who sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawing {
    /// Every frame, as the screen shows them: the screen is seen, and the sky and the prompts
    /// move on it.
    Smoothly,
    /// Seen while the game runs, and still: nothing on it moves (the [`Motion`] clock stops), a
    /// frame is drawn for input (paced as [`Drawing::Smoothly`]'s are), and otherwise only for
    /// the looks of [`Drawing::Seldom`], which draw the same picture.
    Still,
    /// A look every so often (the game's end, the next track, a window brought back): nobody
    /// sees it, and a game that runs beside it keeps the graphics card.
    Seldom,
}

/// How long the launcher waits between looks while nobody sees it, in milliseconds.
const SELDOM_MS: u64 = 250;

/// How long a still window in front waits between reads of the gamepads, in milliseconds: often
/// enough that a press of A on "Show the game" is not missed (on Linux a pad's state is read, and
/// a press shorter than the wait would not be seen) nor answered late.
const PAD_READ_MS: u64 = 16;

/// How long a still window waits for its next frame when no input asks for one: until the next
/// look, or, in front with a gamepad connected, until the gamepads are read again, as they are
/// only read in a frame. Such frames draw the same picture.
fn still_wait(focused: bool, pad: bool) -> std::time::Duration {
    std::time::Duration::from_millis(if focused && pad { PAD_READ_MS } else { SELDOM_MS })
}

/// Whether nothing on the window is to move: a game runs (one this launcher started, or one the
/// screen pretends runs). A scripted screenshot draws as it always did.
fn holds_still(state: &State, screenshot: bool) -> bool {
    state.game_running && !screenshot
}

/// Moves what only moves on to the frame drawn at `now` (seconds on the launcher's clock): the
/// clock it goes by (see [`Motion`]), held while the game runs (see [`holds_still`]), is handed to
/// the look, and the sky changes worlds by it, of `worlds`. Returns the time on it.
pub(crate) fn move_on(motion: &mut Motion, state: &mut State, now: f64, worlds: usize, screenshot: bool) -> f64 {
    let at = motion.at(now, holds_still(state, screenshot));
    sb4_look::ui::set_motion_clock(Some(at));
    state.sky.advance(at, worlds);
    at
}

/// How the launcher draws now. A window that is in front, or that shows some of itself beside the
/// game's, is drawn at the screen's rate, and is held still while a game runs; one nobody can
/// see, or that is minimised, hardly at all.
fn drawing(minimised: bool, focused: bool, in_view: bool, game_runs: bool) -> Drawing {
    match (minimised, focused || in_view) {
        (false, true) if game_runs => Drawing::Still,
        (false, true) => Drawing::Smoothly,
        _ => Drawing::Seldom,
    }
}

/// The clock the sky and everything else that only moves on the window go by (handed to the
/// look by [`sb4_look::ui::set_motion_clock`]): the launcher's own, less the time it was held
/// still. It stops while the game runs, and goes on from there when the game ends, so that
/// nothing jumps.
#[derive(Default)]
pub(crate) struct Motion {
    /// Where it stopped, while it is held.
    stopped: Option<f64>,
    /// How far behind the launcher's clock it is.
    behind: f64,
}

impl Motion {
    /// The time on it at `now` (seconds on the launcher's clock), held still or not.
    fn at(&mut self, now: f64, still: bool) -> f64 {
        match (still, self.stopped) {
            (true, Some(stopped)) => stopped,
            (true, None) => *self.stopped.insert(now - self.behind),
            (false, Some(stopped)) => {
                self.stopped = None;
                self.behind = now - stopped;
                stopped
            }
            (false, None) => now - self.behind,
        }
    }
}

/// Asks Windows to round the window's corners, to draw its one-pixel edge in the sky's blue,
/// and to keep the window's shadow (which needs its frame reaching one pixel into the window).
/// Elsewhere, and on Windows before 11, nothing happens and the corners stay square.
#[cfg(windows)]
fn round_window(window: Option<isize>) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::Controls::MARGINS;

    let Some(window) = window else {
        return;
    };
    let hwnd = window as HWND;
    let corner = DWMWCP_ROUND;
    let [r, g, b, _] = color::WINDOW_EDGE.to_array();
    // COLORREF: 0x00BBGGRR.
    let border: u32 = r as u32 | (g as u32) << 8 | (b as u32) << 16;
    let margins = MARGINS {
        cxLeftWidth: 1,
        cxRightWidth: 1,
        cyTopHeight: 1,
        cyBottomHeight: 1,
    };
    // SAFETY: `hwnd` is this window's live handle; each attribute is passed with its own size.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as _,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as _,
            &border as *const _ as *const _,
            std::mem::size_of_val(&border) as u32,
        );
        DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

#[cfg(not(windows))]
fn round_window(_window: Option<isize>) {}

/// Where the game's messages go when the launcher starts it: `game.log` beside the settings.
fn game_log_path(settings_path: &Path) -> PathBuf {
    settings_path
        .parent()
        .map(|dir| dir.join("game.log"))
        .unwrap_or_else(|| PathBuf::from("game.log"))
}

/// The menu moves of a Steam Controller, which arrive twice while Steam runs: from the controller
/// itself, and as the keys Steam's desktop layout makes of it (which only the game has Steam stop).
#[derive(Default)]
struct Echo {
    /// For each move, when it was last made and whether the controller made it, until its echo.
    made: [Option<(f64, bool)>; 6],
}

impl Echo {
    /// How long after a move the same one from the other side is its echo (seconds).
    const WITHIN: f64 = 0.15;

    /// This frame's moves, from the keys and from the controller, each heard once.
    fn heard_once(&mut self, now: f64, keys: NavInput, pad: NavInput) -> NavInput {
        let each = |n: NavInput| [n.up, n.down, n.left, n.right, n.select, n.back];
        let (keys, pad) = (each(keys), each(pad));
        let mut heard = [false; 6];
        for (i, heard) in heard.iter_mut().enumerate() {
            if !(keys[i] || pad[i]) {
                continue;
            }
            // (Both in one frame are one move whole, and nothing follows.)
            let both = keys[i] && pad[i];
            let echo = !both && self.made[i].take().is_some_and(|(at, by_pad)| by_pad != pad[i] && now - at < Self::WITHIN);
            *heard = !echo;
            self.made[i] = (!both && !echo).then_some((now, pad[i]));
        }
        let [up, down, left, right, select, back] = heard;
        NavInput { up, down, left, right, select, back }
    }
}

/// Where the game keeps its crash reports: `crashes` beside the settings.
fn crash_reports_dir(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name("crashes")
}

/// The newest crash report (`crash-<date>-<time>.txt`) in `dir` written since `since`: the one
/// the game that just stopped left, if it left one.
fn crash_report_since(dir: &Path, since: std::time::SystemTime) -> Option<PathBuf> {
    // A little before: the clock a file's time is taken from can lag the one read here.
    let since = since.checked_sub(std::time::Duration::from_secs(2)).unwrap_or(since);
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("crash-") && name.ends_with(".txt")
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .filter(|(written, _)| *written >= since)
        .max()
        .map(|(_, path)| path)
}

/// The signal that ended the program, where the system tells one apart from an exit code.
#[cfg(unix)]
fn signal_of(status: &std::process::ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(status)
}

#[cfg(not(unix))]
fn signal_of(_status: &std::process::ExitStatus) -> Option<i32> {
    None
}

/// Whether a program ended by `signal` crashed: a fault, an abort or a trap.
#[cfg(unix)]
fn is_crash_signal(signal: i32) -> bool {
    [libc::SIGILL, libc::SIGTRAP, libc::SIGABRT, libc::SIGFPE, libc::SIGBUS, libc::SIGSEGV].contains(&signal)
}

#[cfg(not(unix))]
fn is_crash_signal(_signal: i32) -> bool {
    false
}

/// How the line starts with which the game says where it wrote a crash report (`announce` in
/// `crates/hw/src/crash.rs`).
const REPORT_WRITTEN: &str = "[crash] a report of this was written to";

/// What to show when the game ends with a failure: its error lines, the exit code, the crash
/// report it left (if it left one) and where the full log is. Without an error line, a game that
/// left a report is shown by what it said of the crash itself (its "[crash]" lines, but for the
/// one that gives the report's path, which is given once, below): the report has the log's last
/// lines. One that left none is shown by its last lines, the only clue there is.
fn game_failure_lines(log: &Path, status: std::process::ExitStatus, report: Option<&Path>) -> Vec<String> {
    failure_lines(log, &ending(status), report)
}

/// How a program that failed ended, in words.
fn ending(status: std::process::ExitStatus) -> String {
    match status.code() {
        // One of Windows' own (a crash, a missing DLL), which is known by its hexadecimal form.
        Some(code) if code < 0 => format!("Exit code {:#010X}", code as u32),
        Some(code) => format!("Exit code {code}"),
        None => match signal_of(&status) {
            // A fault, an abort or a trap of the game's own, and not one sent to end it (from
            // Activity Monitor, say).
            Some(signal) if is_crash_signal(signal) => format!("The game crashed (signal {signal})"),
            Some(signal) => format!("The game was stopped (signal {signal})"),
            None => "The game was stopped".into(),
        },
    }
}

/// [`game_failure_lines`], of a game that ended as `ending` says.
fn failure_lines(log: &Path, ending: &str, report: Option<&Path>) -> Vec<String> {
    // (Drivers and libraries write there too, not always in UTF-8.)
    let text = String::from_utf8_lossy(&std::fs::read(log).unwrap_or_default()).into_owned();
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    let mut shown = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("error") {
            shown.push(line.to_string());
        } else if line.contains("panicked at") {
            // The panic's message is on the line after its location.
            shown.extend(lines.get(i + 1).map(|m| m.to_string()));
        }
    }
    if shown.is_empty() {
        shown = match report {
            Some(_) => lines.iter().filter(|l| l.starts_with("[crash]") && !l.starts_with(REPORT_WRITTEN)).map(|l| l.to_string()).collect(),
            None => lines[lines.len().saturating_sub(3)..].iter().map(|l| l.to_string()).collect(),
        };
    }
    shown.truncate(4);
    if shown.iter().any(|line| sb4_hd::device_lost(line)) {
        shown.push("Try the Low power preset in Graphics before launching again.".to_string());
    }
    shown.push(ending.to_string());
    if let Some(report) = report {
        shown.push(format!("{REPORT_AT}{}", report.display()));
    }
    shown.push(format!("{LOG_AT}{}", log.display()));
    shown
}

/// How the lines that say where the files are begin.
const REPORT_AT: &str = "Crash report: ";
const LOG_AT: &str = "Full log: ";

/// Builds the command that starts `exe`, sending its console output to `game.log` beside
/// `settings_path`. When `again` is true (Restart Game), the earlier log stays as
/// `game.previous.log`.
fn build_game_command(
    exe: &Path,
    settings_path: &Path,
    nand: Option<&Path>,
    game_args: &[String],
    calibrate: bool,
    again: bool,
    timings: Option<(std::time::Duration, std::time::Duration)>,
) -> Command {
    let mut command = Command::new(exe);
    // Whole, since the game starts in its own folder: it finds the same settings file, and
    // the same dump folder beside it, as the launcher shows.
    let settings = std::path::absolute(settings_path).unwrap_or_else(|_| settings_path.to_path_buf());
    command.arg("--settings").arg(settings);
    // The game leaves Restart Game to the launcher: it ends, and is started again here.
    command.arg(sb4_settings::FROM_LAUNCHER).arg(std::process::id().to_string());
    // The save is where the launcher shows it, also when that was asked for on its command line.
    if let Some(nand) = nand {
        command.arg("--nand").arg(std::path::absolute(nand).unwrap_or_else(|_| nand.to_path_buf()));
    }
    command.args(game_args);
    if calibrate {
        command.arg("--hdr-calibration");
    }
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    // The game is a console program, so that run from a terminal its messages show there.
    // Started from here it gets no console window, and its messages go to `game.log` beside
    // the settings.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let log_path = game_log_path(settings_path);
    if again {
        // The end of the game that is started again stays to be read beside the new one's log.
        let _ = std::fs::rename(&log_path, log_path.with_file_name("game.previous.log"));
    }
    if let Ok(mut log) = std::fs::File::create(&log_path)
        && let Ok(err) = log.try_clone()
    {
        if let Some((prepared, found)) = timings {
            let _ = writeln!(
                log,
                "[start] launcher: files and settings checked in {} ms, game's program found in {} ms",
                prepared.as_millis(),
                found.as_millis()
            );
        }
        command.stdout(log).stderr(err);
    }
    command
}

/// Starts the launcher again after its window could not go on (see `main.rs`). `exe` is its
/// program as it was at the start: Linux gives the file's name of now, and an update moves the
/// running one aside.
pub fn start_again(exe: &Path) -> std::io::Result<()> {
    // (Without starting the game: one may be running still.)
    let mut command = again(exe);
    let args: Vec<_> = command.get_args().filter(|arg| *arg != "--play").map(std::ffi::OsStr::to_os_string).collect();
    let dir = command.get_current_dir().map(Path::to_path_buf);
    command = Command::new(exe);
    command.args(args);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command.spawn().map(drop)
}

/// The command for the launcher `exe` in this one's place, with the arguments this one was given.
fn again(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    command.args(whole_paths(std::env::args_os().skip(1)));
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    command
}

/// The option that names the game's folder. It is not given on: the folder is in the settings, and
/// the player may have chosen another since.
const GAME_FOLDER: &str = "--game-folder";

/// The options of a run with a window (see `main.rs`) that take a value, and whether that
/// value names a file or folder: a restarted launcher, started in its own folder, would
/// otherwise look for it there.
const VALUE_OPTIONS: [(&str, bool); 19] = [
    ("--settings", true),
    ("--screenshot", true),
    ("--nand", true),
    ("--dolphin", true),
    ("--import-save", true),
    ("--frame-log", true),
    ("--page", false),
    ("--updates-state", false),
    ("--hd-state", false),
    ("--mods-state", false),
    ("--version-state", false),
    ("--start", false),
    ("--tour", false),
    ("--game-arg", false),
    ("--open-list", false),
    ("--save-list", false),
    ("--size", false),
    ("--scroll", false),
    ("--pointer", false),
];

/// The launcher's own arguments, for the one that takes its place, read as `main.rs` reads
/// them (an option's value is the argument after it, whatever it says): the files and folders
/// among the values made whole, so it finds the same settings file, saves and folders. The game's
/// folder is left out (see `GAME_FOLDER`).
fn whole_paths(mut args: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let mut out = Vec::new();
    while let Some(arg) = args.next() {
        if arg == GAME_FOLDER {
            if args.next().is_none() {
                out.push(arg);
            }
            continue;
        }
        let takes = VALUE_OPTIONS.iter().find(|(name, _)| arg == *name).map(|&(_, path)| path);
        out.push(arg);
        if let Some(path) = takes
            && let Some(value) = args.next()
        {
            out.push(if path { std::path::absolute(&value).map_or(value, PathBuf::into_os_string) } else { value });
        }
    }
    out
}

/// The blue line around the window, while it is not maximised. On Windows 11 the corners are
/// rounded by Windows, which carries the same blue round them.
fn window_border(ui: &egui::Ui, cx: &Cx) {
    if ui.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let screen = ui.ctx().screen_rect();
    let width = (2.0 * cx.s).max(1.5);
    cx.theme.outline(ui.painter(), screen, width, color::WINDOW_EDGE);
}

/// The window's edges and corners, which resize it (while it is not maximised).
fn window_edges(ui: &egui::Ui, cx: &Cx) {
    if ui.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let screen = ui.ctx().screen_rect();
    let e = (EDGE * cx.s).max(4.0);
    let c = e * 2.5;
    let (l, r, t, b) = (screen.left(), screen.right(), screen.top(), screen.bottom());
    let zones = [
        (Rect::from_min_max(pos2(l, t), pos2(l + c, t + c)), ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest),
        (Rect::from_min_max(pos2(r - c, t), pos2(r, t + c)), ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast),
        (Rect::from_min_max(pos2(l, b - c), pos2(l + c, b)), ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest),
        (Rect::from_min_max(pos2(r - c, b - c), pos2(r, b)), ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast),
        (Rect::from_min_max(pos2(l + c, t), pos2(r - c, t + e)), ResizeDirection::North, CursorIcon::ResizeVertical),
        (Rect::from_min_max(pos2(l + c, b - e), pos2(r - c, b)), ResizeDirection::South, CursorIcon::ResizeVertical),
        (Rect::from_min_max(pos2(l, t + c), pos2(l + e, b - c)), ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (Rect::from_min_max(pos2(r - e, t + c), pos2(r, b - c)), ResizeDirection::East, CursorIcon::ResizeHorizontal),
    ];
    for (i, (rect, direction, cursor)) in zones.into_iter().enumerate() {
        let response = ui.interact(rect, Id::new(("window_edge", i)), Sense::drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(cursor);
        }
        if response.drag_started_by(PointerButton::Primary) {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}

pub use sb4_look::ui::interface_scale;
use sb4_look::ui::{note_hand, phone, use_fingers};

/// The window below the title strip: what an overlay covers, so the window can still be moved
/// and closed while one is up. (On a phone, which has no strip, the whole screen.)
pub(crate) fn below_title(ctx: &egui::Context, cx: &Cx) -> Rect {
    let screen = ctx.screen_rect();
    if phone() {
        return screen;
    }
    Rect::from_min_max(pos2(screen.left(), screen.top() + TITLE_STRIP * cx.s), screen.max)
}

/// Runs `draw` on a layer above the screens, with a catcher under it covering the window below
/// the title strip, so clicks never reach the controls below. Returns true when the catcher
/// itself was clicked.
pub(crate) fn overlay(
    ctx: &egui::Context,
    cx: &Cx,
    name: &str,
    dim: f32,
    draw: impl FnOnce(&mut egui::Ui),
) -> bool {
    page::overlay(ctx, cx, name, below_title(ctx, cx), dim, draw)
}

fn draw_popup(state: &mut State, ctx: &egui::Context, cx: &Cx) {
    let below = below_title(ctx, cx);
    page::draw_popup(&mut state.popup, &mut state.popup_result, ctx, cx, below);
}

fn draw_overlays(state: &mut State, ctx: &egui::Context, cx: &Cx) {
    draw_popup(state, ctx, cx);
    state.draw_app_overlays(ctx, cx);
    state.draw_update_overlays(ctx, cx);
    state.draw_hd_overlays(ctx, cx);
    state.draw_mods_overlays(ctx, cx);

    // "Press a key or button" prompt.
    sb4_look::settings::draw_capture(&mut state.capture, ctx, cx, below_title(ctx, cx));

    // The app's file picker covers the screen; this is up as it comes and goes, and while what was
    // picked is read.
    if state.app.picking() {
        overlay(ctx, cx, "app_picking", 0.6, |ui| {
            message_box(ui, cx, "One moment", &["Reading what you picked...".to_string()], false);
        });
    }

    // Waiting for the system file dialog, which is its own window.
    if state.dialog.is_some() {
        overlay(ctx, cx, "dialog", 0.6, |ui| {
            message_box(
                ui,
                cx,
                "Choose a file",
                &["Pick it in the file window that just opened.".to_string()],
                false,
            );
        });
    }

    crate::saves::draw_overlays(state, ctx, cx);

    if let Some(modal) = &state.modal {
        let mut close = cx.nav.select || cx.nav.back;
        overlay(ctx, cx, "modal", 0.65, |ui| {
            close |= message_box(ui, cx, &modal.title, &modal.lines, true);
        });
        if close {
            state.modal = None;
        }
    }

    // A short message at the bottom, in the game's talk balloon, that fades away by itself.
    page::draw_toast(ctx, cx, &mut state.toast);
}

#[cfg(not(target_os = "android"))]
impl eframe::App for LauncherApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.prepare_frame(ctx, raw_input);
    }

    fn on_exit(&mut self) {
        self.close();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw(ctx);
    }
}

/// What the window calls: before each frame, for each frame, and as it closes.
impl LauncherApp {
    /// A scripted screenshot shows the page untouched, wherever the real mouse is: its moves,
    /// clicks and wheel are left out, and it counts as off the window.
    pub fn prepare_frame(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // (Before anything of the frame is drawn, and before egui is told the time.)
        self.pace(ctx, raw_input);
        if self.options.screenshot.is_some() {
            raw_input.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::MouseMoved(_)
                )
            });
            raw_input.events.push(egui::Event::PointerGone);
        }
    }

    /// However the launcher is closed, a change made just before is written.
    pub fn close(&mut self) {
        if self.options.screenshot.is_none() {
            self.state.save_before_closing();
        }
        // A build that is under way ends with the launcher.
        #[cfg(unix)]
        crate::updates::update::end_builds();
    }

    pub fn draw(&mut self, ctx: &egui::Context) {
        if let Some(log) = &mut self.frame_log {
            log.begin();
            log.held(self.held);
            if self.drawing == Drawing::Still {
                log.mark(if self.reading_pads { "still pads" } else { "still" });
            }
        }
        // (When this frame came and when the next is to: see `pace`, which ran just before.)
        ask_for_frame_in(ctx, self.next_frame);
        self.frame += 1;
        crate::ui::theme::show_hd(self.state.settings.graphics.hd_textures);
        let now = ctx.input(|i| i.time);
        move_on(&mut self.motion, &mut self.state, now, self.theme.world_count(), self.options.screenshot.is_some());

        self.poll_jobs(ctx, now);
        self.pads.poll(now);
        self.part("pads");
        let mut pad_nav = self.pads.take_nav();
        let stick_nav = self.pads.take_stick_nav();
        // On Controls the right stick is being tried out: moved there, it would change the rows.
        if !(self.state.screen == Screen::Settings && self.state.tab == Tab::Controls) {
            pad_nav.extend(stick_nav);
        }
        let focused = ctx.input(|i| i.focused);
        let held = if focused {
            capture::held_inputs(ctx)
        } else {
            Vec::new()
        };
        // The press that answers a binding prompt is the binding, and nothing else. (Not one made
        // in another window: the gamepads are read in the background too, as the game plays.)
        let binding = self.state.capture.is_some();
        if !focused {
            self.pads.clear_pressed();
        }
        self.state.update_capture(now, &held, &mut self.pads);
        // The hints show the buttons of the device in use, or those the prompt setting names.
        if focused {
            self.device.update(now, !held.is_empty(), &self.pads.connected());
        }
        self.theme.show_prompts(self.state.settings.input.prompts.shown(self.device.device()));
        // While a binding prompt is open, presses belong to it.
        let nav = if binding || self.state.capture.is_some() || !focused {
            NavInput::default()
        } else if self.state.typing_text() {
            // The keys type into a box (the search, a loadout's name): only the gamepad still moves.
            NavInput::from_pad(&pad_nav)
        } else if self.pads.kind() == sb4_settings::PadKind::Steam {
            self.echo.heard_once(now, NavInput::read(ctx, &[]), NavInput::from_pad(&pad_nav))
        } else {
            NavInput::read(ctx, &pad_nav)
        };

        // Audio follows the settings as they are edited, so sliders are heard at once.
        let audio = &self.state.settings.audio;
        let quiet = self.state.settings.launcher.mute_music || self.child.is_some();
        self.audio.set_device(&audio.output_device);
        self.audio.keep_playing(now);
        self.audio.set_levels(
            if quiet { 0.0 } else { audio.music_gain() },
            audio.effects_gain(),
        );

        self.part("audio");
        self.run_script(ctx);
        self.tour(now);

        self.part("setup");
        note_hand(ctx, &nav);
        let s = interface_scale(self.state.clear_of_insets(ctx.screen_rect()));
        let cx = Cx {
            look: sb4_look::ui::Cx {
                theme: &self.theme,
                sounds: &self.audio,
                s,
                time: now,
                nav,
                last_hovered: self.last_hovered,
                hovered: Cell::new(None),
            },
            audio: &self.audio,
            pads: &self.pads,
            held: &held,
        };
        draw_frame(ctx, &mut self.state, &cx);
        self.last_hovered = cx.hovered.get();
        self.part("draw");
        if let Some((x, y)) = self.options.pointer_at {
            self.theme.paint_pointer_at(
                ctx,
                pos2(x, y),
                self.options.pointer_held,
                s,
            );
        }

        // Settings are written by themselves once a change is finished.
        let busy = ctx.input(|i| i.pointer.any_down())
            || self.state.capture.is_some()
            || self.state.popup.is_some();
        if self.options.screenshot.is_none() {
            // The game's own settings menu may have changed the settings file.
            self.state.follow_disk(now);
            self.state.autosave(now, busy);
        }
        self.part("settings_file");

        if self.state.want_play {
            self.play(now);
        }
        if std::mem::take(&mut self.state.calibrate_hdr) {
            self.start_game(now, true, false);
        }
        if std::mem::take(&mut self.state.want_show_game) {
            self.show_game(now);
        }
        if std::mem::take(&mut self.state.updates.want_restart) {
            self.restart(now);
        }
        // Closing while an update runs asks first, however it was asked for.
        let scripted = self.options.screenshot.is_some();
        #[cfg(target_os = "macos")]
        system_quit::follow(ctx, !scripted && self.state.would_ask_to_quit());
        if !scripted && ctx.input(|i| i.viewport().close_requested()) && !self.state.may_quit() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        if self.state.want_quit {
            if scripted || self.state.may_quit() {
                // An update closed on purpose leaves no lock behind, so that the next start
                // offers to go on or go back at once.
                if self.state.updates.building() {
                    let _ = std::fs::remove_file(&self.state.updates.files.lock);
                }
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                self.state.want_quit = false;
            }
        }
        self.handle_screenshot(ctx);
        if let Some(log) = &mut self.frame_log {
            log.end(&crate::framelog::screen_name(self.state.screen, self.state.tab));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steam_controllers_move_is_heard_once_whichever_way_comes_first() {
        let none = NavInput::default();
        let down = NavInput { down: true, ..none };
        let mut echo = Echo::default();
        assert_eq!(echo.heard_once(1.0, none, down), down, "the controller's");
        assert_eq!(echo.heard_once(1.02, down, none), none, "Steam's key for the same press");
        assert_eq!(echo.heard_once(1.10, down, none), down, "a second key press is one of its own");
        assert_eq!(echo.heard_once(1.12, none, down), none, "and the controller's echo of it is not");
        assert_eq!(echo.heard_once(2.0, down, down), down, "both in one frame");
        assert_eq!(echo.heard_once(2.05, down, none), down, "nothing was left to follow");
        assert_eq!(echo.heard_once(3.0, none, down), down);
        assert_eq!(echo.heard_once(3.5, down, none), down, "too late for an echo");
        // Each move has its own.
        let up = NavInput { up: true, ..none };
        assert_eq!(echo.heard_once(4.0, none, up), up);
        assert_eq!(echo.heard_once(4.01, down, none), down);
        assert_eq!(echo.heard_once(4.02, up, none), none);
    }

    #[test]
    fn scale_follows_the_smaller_window_side() {
        let at = |w: f32, h: f32| interface_scale(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h)));
        assert_eq!(at(1180.0, 720.0), 1.0);
        assert_eq!(at(2360.0, 1440.0), 2.0);
        assert_eq!(at(1180.0, 1440.0), 1.0);
        assert_eq!(at(400.0, 300.0), 0.7);
        assert_eq!(at(9000.0, 9000.0), 2.5);
    }

    #[test]
    fn the_window_fits_the_desktop_it_opens_on() {
        assert_eq!(start_size(Some((3440.0, 1392.0))), ((1280.0, 800.0), (960.0, 600.0)));
        assert_eq!(start_size(None), ((1280.0, 800.0), (960.0, 600.0)));
        // 1920x1080 at 150 %, less the taskbar; and a small laptop's screen enlarged.
        assert_eq!(start_size(Some((1280.0, 672.0))), ((1280.0, 672.0), (960.0, 600.0)));
        assert_eq!(start_size(Some((910.0, 464.0))), ((910.0, 464.0), (910.0, 464.0)));
    }

    #[cfg(windows)]
    #[test]
    fn a_rate_told_without_its_fraction_is_the_one_above_it() {
        assert_eq!([59, 60, 74, 143, 144, 165].map(real_rate), [60.0, 60.0, 75.0, 143.0, 144.0, 165.0]);
    }

    #[test]
    fn a_crash_is_told_by_the_code_windows_is_known_for() {
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            let lines = |code: u32| game_failure_lines(Path::new("no-such.log"), std::process::ExitStatus::from_raw(code), None).join(" ");
            assert!(lines(0xC000_0135).contains("Exit code 0xC0000135"), "{}", lines(0xC000_0135));
            assert!(lines(1).contains("Exit code 1 "), "{}", lines(1));
        }
    }

    #[test]
    fn a_crash_with_a_report_is_shown_without_the_logs_last_lines_and_its_path_once() {
        #[cfg(windows)]
        let status = {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(0xC000_0005)
        };
        #[cfg(unix)]
        let status = {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(11)
        };
        let dir = std::env::temp_dir().join(format!("sb4-crash-box-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (log, report) = (dir.join("game.log"), dir.join("crash-20261217-203142.txt"));
        // What a player on Linux saw: the last lines before the crash, which say nothing of it,
        // and the report's path twice.
        let said = format!(
            "[start] swapchain created by the driver: 682 ms\n[render] 1.14 s waiting for a pipeline being compiled; the rest of the program ran on; 36 pipelines were still to be compiled\n{REPORT_WRITTEN} {}\n",
            report.display()
        );
        std::fs::write(&log, &said).unwrap();
        let lines = game_failure_lines(&log, status, Some(&report));
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].starts_with("The game crashed") || lines[0].starts_with("Exit code"), "{lines:?}");
        assert_eq!(lines[1..], [format!("Crash report: {}", report.display()), format!("Full log: {}", log.display())]);
        // What the game said of the crash itself stays.
        std::fs::write(&log, format!("[crash] guest read of physical 0x93000000, outside the console's memory\n{said}")).unwrap();
        let lines = game_failure_lines(&log, status, Some(&report));
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[0].starts_with("[crash] guest read"), "{lines:?}");
        assert_eq!(lines.iter().filter(|line| line.contains("crash-20261217-203142.txt")).count(), 1, "{lines:?}");
        // A line in no encoding known (a path in the system's own) does not hide the others.
        std::fs::write(&log, b"one\nC:\\Jos\xe9\nthree\nerror: the disc\n").unwrap();
        let lines = game_failure_lines(&log, status, None);
        assert!(lines.iter().any(|line| line == "error: the disc"), "{lines:?}");
        // Without a report the last lines are the only clue, and are shown.
        std::fs::write(&log, "one\ntwo\nthree\nfour\n").unwrap();
        let lines = game_failure_lines(&log, status, None);
        assert_eq!(lines[..3], ["two", "three", "four"], "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_crash_is_told_by_its_signal_where_there_is_no_exit_code() {
        use std::os::unix::process::ExitStatusExt;
        let lines = |raw: i32| game_failure_lines(Path::new("no-such.log"), std::process::ExitStatus::from_raw(raw), None).join(" ");
        assert!(lines(11).contains("The game crashed (signal 11)"), "{}", lines(11));
        // Ended from outside (SIGTERM, SIGKILL), it did not crash.
        assert!(lines(15).contains("The game was stopped (signal 15)"), "{}", lines(15));
        assert!(lines(9).contains("The game was stopped (signal 9)"), "{}", lines(9));
        assert!(lines(101 << 8).contains("Exit code 101"), "{}", lines(101 << 8));
    }

    #[test]
    fn the_window_is_drawn_smoothly_wherever_it_is_seen() {
        // In front, or beside another window: the screen's rate.
        assert_eq!(drawing(false, true, true, false), Drawing::Smoothly);
        assert_eq!(drawing(false, true, false, false), Drawing::Smoothly);
        assert_eq!(drawing(false, false, true, false), Drawing::Smoothly);
        // Under another, or minimised: hardly at all.
        assert_eq!(drawing(false, false, false, false), Drawing::Seldom);
        assert_eq!(drawing(true, false, false, false), Drawing::Seldom);
        assert_eq!(drawing(true, true, true, false), Drawing::Seldom);
    }

    #[test]
    fn while_the_game_runs_a_window_that_is_seen_is_held_still() {
        // In front, or beside the game's window: still, drawn for input and the looks.
        assert_eq!(drawing(false, true, true, true), Drawing::Still);
        assert_eq!(drawing(false, true, false, true), Drawing::Still);
        assert_eq!(drawing(false, false, true, true), Drawing::Still);
        // Under it, or minimised: hardly at all, so that the game has the graphics card.
        assert_eq!(drawing(false, false, false, true), Drawing::Seldom);
        assert_eq!(drawing(true, true, true, true), Drawing::Seldom);
    }

    #[test]
    fn a_still_window_in_front_reads_the_gamepads_often_enough_for_a_press() {
        // In front with a gamepad: a read every 16 ms, shorter than any press of a button.
        assert_eq!(still_wait(true, true), std::time::Duration::from_millis(16));
        // Without one, or not in front, where the pads do not move its menus: the looks.
        assert_eq!(still_wait(true, false), std::time::Duration::from_millis(SELDOM_MS));
        assert_eq!(still_wait(false, true), std::time::Duration::from_millis(SELDOM_MS));
    }

    #[test]
    fn what_only_moves_stops_while_the_game_runs_and_goes_on_from_there_after() {
        let mut motion = Motion::default();
        assert_eq!(motion.at(10.0, false), 10.0);
        assert_eq!(motion.at(12.5, false), 12.5);
        // The game starts at 12.5 s and runs for 100 s: it stands at 12.5 all the while.
        for now in [12.5, 13.0, 60.0, 112.5] {
            assert_eq!(motion.at(now, true), 12.5, "at {now} s");
        }
        // It ends: the clock goes on from where it stopped, not from where the launcher's is.
        assert_eq!(motion.at(112.5, false), 12.5);
        assert_eq!(motion.at(113.0, false), 13.0);
        // A second game holds it again where it is then.
        assert_eq!(motion.at(200.0, true), 100.0);
        assert_eq!(motion.at(250.0, true), 100.0);
        assert_eq!(motion.at(251.0, false), 100.0);
        assert_eq!(motion.at(252.0, false), 101.0);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn beside_a_game_a_launcher_that_is_not_in_front_hardly_draws() {
        assert_eq!(drawing(false, false, counts_as_seen(true), true), Drawing::Seldom);
        assert_eq!(drawing(false, true, counts_as_seen(true), true), Drawing::Still);
        // With no game, it moves on beside whatever else is on the desktop.
        assert_eq!(drawing(false, false, counts_as_seen(false), false), Drawing::Smoothly);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn the_pace_is_the_refresh_rate_of_the_screen_the_window_is_on() {
        use crate::monitors::{Mode, Monitor};
        let monitor = |width, height, refresh| {
            let current = Mode { width, height, refresh };
            Monitor { device: String::new(), id: String::new(), label: String::new(), primary: false, current, modes: vec![current] }
        };
        let monitors = [monitor(1920, 1080, 60), monitor(2560, 1440, 165), monitor(1920, 1080, 75)];
        let rate = |size| refresh_period(&monitors, size).map(|period| (1.0 / period).round() as u32);
        assert_eq!(rate(Some((2560, 1440))), Some(165));
        assert_eq!(rate(Some((1920, 1080))), Some(75));
        assert_eq!(rate(Some((800, 600))), Some(165));
        assert_eq!(rate(None), Some(165));
        assert_eq!(refresh_period(&[], None), None);
    }

    /// The game's side of the pipe is played by a shell, which has the descriptor it is told of.
    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn a_game_says_through_its_pipe_that_it_is_to_start_again_and_its_end_is_heard() {
        for (says, again) in [("printf r >&$FD; sleep 5", true), ("exit 3", false)] {
            let leaving = Leaving::new();
            let mut command = Command::new("sh");
            command.arg("-c").arg(format!("FD=${}; {says}", sb4_settings::LAUNCHER_PIPE));
            let (reader, writer) = launcher_pipe(&mut command).unwrap();
            let mut child = command.spawn().unwrap();
            drop(writer);
            let ctx = egui::Context::default();
            let (woken, wakes) = std::sync::mpsc::channel();
            ctx.set_request_repaint_callback(move |_| {
                let _ = woken.send(());
            });
            wake_when_ended(child.id(), reader, &leaving, ctx);
            wakes.recv_timeout(std::time::Duration::from_secs(4)).expect("the launcher is woken");
            assert_eq!(leaving.raised(), again, "{says}");
            // Still running where it is to start again; else there to be waited for at once.
            assert_eq!(child.try_wait().unwrap().and_then(|status| status.code()), (!again).then_some(3));
            let _ = child.kill();
            let _ = child.wait();
            leaving.clear();
            assert!(!leaving.raised());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_window_that_is_not_there_is_not_in_view() {
        // A handle that names no window cannot be seen.
        assert!(!window_in_view(0x7fff_fff0));
    }

    #[test]
    fn beside_a_game_the_launcher_takes_an_even_share_of_the_refreshes_of_at_least_sixty_a_second() {
        // Screens of 60, 75, 100, 120, 144, 165, 175 and 240 refreshes a second.
        for (hz, takes) in [(60.0, 1), (75.0, 1), (100.0, 1), (120.0, 2), (144.0, 2), (165.0, 2), (175.0, 2), (240.0, 4)] {
            let frames = hz / f64::from(refreshes_per_frame(1.0 / hz));
            assert_eq!(refreshes_per_frame(1.0 / hz), takes, "{hz} Hz");
            assert!(frames >= BESIDE_GAME_FPS - 1e-9, "{hz} Hz gives {frames} frames");
        }
        // Never none, never more than eight.
        assert_eq!(refreshes_per_frame(0.0001), 8);
        assert_eq!(refreshes_per_frame(0.5), 1);
    }

    #[test]
    fn frames_come_one_interval_apart_and_a_late_one_is_not_made_up_for() {
        use std::time::{Duration, Instant};
        let ms = Duration::from_millis;
        let start = Instant::now();
        let mut pacer = Pacer::default();
        let on_time = |next| Paced { hold: ms(0), next: ms(next) };
        // Each an interval after the one before, not after the time it was taken up (a frame
        // takes 3 ms to draw).
        assert_eq!(pacer.frame(start, ms(10), true), on_time(10));
        assert_eq!(pacer.frame(start + ms(10), ms(10), true), on_time(10));
        assert_eq!(pacer.frame(start + ms(21), ms(10), true), on_time(9));
        // A frame taken up 25 ms late: the next an interval after it, not at once (it would only
        // be drawn over), and the ones after in step with it.
        assert_eq!(pacer.frame(start + ms(55), ms(10), true), on_time(10));
        assert_eq!(pacer.frame(start + ms(65), ms(10), true), on_time(10));
        // A frame drawn for input ahead of that is held until then.
        assert_eq!(pacer.frame(start + ms(66), ms(10), true), Paced { hold: ms(9), next: ms(10) });
    }

    #[test]
    fn input_after_a_long_wait_begins_the_beat_afresh() {
        use std::time::{Duration, Instant};
        let ms = Duration::from_millis;
        let start = Instant::now();
        let mut pacer = Pacer::default();
        // A still window's look, then nothing for a quarter of a second.
        assert_eq!(pacer.frame(start, ms(12), true), Paced { hold: ms(0), next: ms(12) });
        // The mouse moves: its first frame is drawn at once; the second, a millisecond later,
        // waits for the interval (it begins at 262 ms), and the one after that is due at 274.
        assert_eq!(pacer.frame(start + ms(250), ms(12), true), Paced { hold: ms(0), next: ms(12) });
        assert_eq!(pacer.frame(start + ms(251), ms(12), true), Paced { hold: ms(11), next: ms(12) });
        assert_eq!(pacer.frame(start + ms(274), ms(12), true), Paced { hold: ms(0), next: ms(12) });
    }

    #[test]
    fn a_frame_asked_for_ahead_of_its_time_is_held_until_then() {
        use std::time::{Duration, Instant};
        let ms = Duration::from_millis;
        let start = Instant::now();
        let mut pacer = Pacer::default();
        assert_eq!(pacer.frame(start, ms(10), true), Paced { hold: ms(0), next: ms(10) });
        // The mouse moved 2 ms after that frame: its frame waits for the 8 that are left, and the
        // one after it is an interval on.
        assert_eq!(pacer.frame(start + ms(2), ms(10), true), Paced { hold: ms(8), next: ms(10) });
        // The frames were made half as far apart meanwhile (the game beside it ended): one waits
        // no longer than the new interval.
        assert_eq!(pacer.frame(start + ms(11), ms(5), true), Paced { hold: ms(5), next: ms(5) });
        // Where frames are not held (no refresh to go by), it is drawn at once and the next is
        // an interval after it.
        assert_eq!(pacer.frame(start + ms(17), ms(5), false), Paced { hold: ms(0), next: ms(5) });
    }

    /// The launcher's frames on a made-up clock (milliseconds): for `moving` milliseconds the
    /// mouse moves, each move asking for a frame at once as the window library does, `every`
    /// milliseconds; then nothing asks, and the frames come when the pacer says. A frame takes
    /// 0.3 ms to draw and nothing else holds it back (the presenting does not wait for the
    /// screen). Gives when each frame began, the held ones after their wait.
    fn frames_while_and_after_the_mouse_moves(interval: f64, hold_early: bool, every: f64, moving: f64, seconds: f64) -> Vec<f64> {
        use std::time::{Duration, Instant};
        let base = Instant::now();
        let at = |t: f64| base + Duration::from_secs_f64(t / 1000.0);
        let mut pacer = Pacer::default();
        let (mut began, mut t) = (Vec::new(), 0.0f64);
        while t < seconds * 1000.0 {
            let paced = pacer.frame(at(t), Duration::from_secs_f64(interval / 1000.0), hold_early);
            let begins = t + paced.hold.as_secs_f64() * 1000.0;
            began.push(begins);
            let drawn = begins + 0.3;
            // The next frame: when it was asked to come, or at the first move of the mouse after
            // this one was drawn, whichever is first.
            let asked = begins + paced.next.as_secs_f64() * 1000.0;
            let moved = (drawn / every).ceil() * every;
            t = if moved < moving { asked.min(moved) } else { asked }.max(drawn);
        }
        began
    }

    #[test]
    fn frames_drawn_for_the_mouse_are_an_interval_apart_and_none_is_missing_after_them() {
        let interval = 1000.0 / 165.0 * AHEAD_OF_REFRESH;
        // A mouse that reports a thousand times a second, moved for three seconds.
        let began = frames_while_and_after_the_mouse_moves(interval, true, 1.0, 3000.0, 8.0);
        let gaps: Vec<f64> = began.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let (shortest, longest) = gaps.iter().fold((f64::MAX, 0.0f64), |(low, high), gap| (low.min(*gap), high.max(*gap)));
        // No more frames than the screen shows, whoever asked, and no pause once the mouse is
        // still (it drew a thousand a second here, and then none for fifteen seconds).
        assert!(shortest > interval - 0.01, "the shortest gap: {shortest} ms");
        assert!(longest < interval + 0.5, "the longest gap: {longest} ms");
        assert!((began.len() as f64 - 8000.0 / interval).abs() < 3.0, "{} frames in 8 s", began.len());
    }

    #[test]
    fn where_frames_are_not_held_the_ones_after_the_mouse_still_come_on_time() {
        // No refresh to go by: a sixtieth of a second, and the mouse's frames are drawn as they
        // come (the presenting holds them to the screen's rate there, 144 a second in this one).
        let interval = 1000.0 / 60.0 * AHEAD_OF_REFRESH;
        let began = frames_while_and_after_the_mouse_moves(interval, false, 1000.0 / 144.0, 3000.0, 8.0);
        let after: Vec<f64> = began.windows(2).filter(|pair| pair[0] > 3000.0).map(|pair| pair[1] - pair[0]).collect();
        let first = began.iter().find(|begin| **begin > 3000.0).unwrap() - began.iter().rev().find(|begin| **begin <= 3000.0).unwrap();
        // (They were 4.1 s apart: each frame for the mouse had put the next timed one off by the
        // 9.6 ms it came early.)
        assert!(first <= interval + 0.01, "the first frame after the mouse stopped came {first} ms after the last one for it");
        assert!(after.iter().all(|gap| (gap - interval).abs() < 0.01), "{after:?}");
    }

    #[test]
    fn the_window_library_is_told_the_wait_that_was_asked_for() {
        use std::time::Duration;
        let ctx = egui::Context::default();
        let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let into = told.clone();
        ctx.set_request_repaint_callback(move |info| into.lock().unwrap().push(info.delay));
        // (egui alone turns anything under a sixtieth of a second into "at once".)
        for wait in [Duration::ZERO, Duration::from_micros(5714), Duration::from_millis(12), Duration::from_millis(250)] {
            told.lock().unwrap().clear();
            let _ = ctx.run(egui::RawInput::default(), |ctx| ask_for_frame_in(ctx, wait));
            assert_eq!(*told.lock().unwrap(), [wait]);
        }
    }

    #[test]
    fn a_held_frame_shows_the_pointer_where_it_is_by_then() {
        use egui::Event;
        let button = |pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Default::default() };
        let (old, new) = (pos2(10.0, 10.0), pos2(40.0, 25.0));
        // The last move is brought up to date, not the ones before it.
        let mut events = vec![Event::PointerMoved(pos2(1.0, 1.0)), Event::PointerMoved(old)];
        show_pointer_where_it_is(&mut events, new);
        assert_eq!(events, [Event::PointerMoved(pos2(1.0, 1.0)), Event::PointerMoved(new)]);
        // A click, or the pointer leaving, after the last move stands where it was.
        for after in [button(old), Event::PointerGone] {
            let mut events = vec![Event::PointerMoved(old), after.clone()];
            show_pointer_where_it_is(&mut events, new);
            assert_eq!(events, [Event::PointerMoved(old), after]);
        }
        // A frame in which the mouse did not move gets no move.
        let mut events = vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, 1.0), modifiers: Default::default() }];
        show_pointer_where_it_is(&mut events, new);
        assert_eq!(events.len(), 1);
    }

    /// The pacer against a screen that shows one queued frame at each refresh (Fifo presenting,
    /// two frames deep): how many refreshes had no new frame to show, after the first seconds.
    /// The times are milliseconds on a made-up clock; a frame takes half a millisecond to draw
    /// and its wake-up is up to `late` milliseconds behind the time asked for.
    fn refreshes_left_without_a_new_frame(refresh: f64, interval: f64, late: f64, seconds: f64) -> usize {
        use std::time::{Duration, Instant};
        let base = Instant::now();
        let at = |t: f64| base + Duration::from_secs_f64(t / 1000.0);
        let mut pacer = Pacer::default();
        let (mut queued, mut next_refresh, mut missed) = (0usize, 0.3 * refresh, 0usize);
        let mut seed = 12345u64;
        let mut t = 0.0;
        let until_refresh = |upto: f64, queued: &mut usize, next: &mut f64, missed: &mut usize| {
            while *next <= upto {
                if *queued > 0 {
                    *queued -= 1;
                } else if *next > 3000.0 {
                    *missed += 1;
                }
                *next += refresh;
            }
        };
        while t < seconds * 1000.0 {
            let wait = pacer.frame(at(t), Duration::from_secs_f64(interval / 1000.0), true).next.as_secs_f64() * 1000.0;
            let mut done = t + 0.5;
            until_refresh(done, &mut queued, &mut next_refresh, &mut missed);
            if queued >= 2 {
                // The presenting waits for a refresh to free a place.
                done = next_refresh;
                until_refresh(done + 1e-9, &mut queued, &mut next_refresh, &mut missed);
            }
            queued += 1;
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let behind = late * ((seed >> 33) as f64 / (1u64 << 31) as f64);
            t = (t + wait + behind).max(done);
            until_refresh(t, &mut queued, &mut next_refresh, &mut missed);
        }
        missed
    }

    #[test]
    fn frames_a_hair_longer_than_the_refresh_leave_refreshes_without_one_and_a_little_shorter_do_not() {
        let refresh = 1000.0 / 175.0;
        // Spaced as long as the refresh is thought to be, which is a hair off the screen's real
        // one: it slides against the refreshes and one is missed every few seconds.
        assert!(refreshes_left_without_a_new_frame(refresh, refresh * 1.0005, 1.0, 30.0) >= 2);
        assert!(refreshes_left_without_a_new_frame(refresh, refresh * 1.003, 1.0, 30.0) >= 10);
        // Spaced by what the launcher does, the presenting holds the frames back instead, however
        // late they are woken (half a hundredth faster or a hundredth slower than the refresh, a millisecond late).
        for error in [0.995, 1.0, 1.005, 1.01] {
            let missed = refreshes_left_without_a_new_frame(refresh * error, frame_interval(Some(refresh / 1000.0), false).as_secs_f64() * 1000.0, 1.0, 30.0);
            assert_eq!(missed, 0, "the screen's refresh {error} times what the launcher was told");
        }
    }

    #[test]
    fn the_interval_is_a_refresh_or_the_share_of_them_beside_a_game() {
        let ms = |t: f64| std::time::Duration::from_secs_f64(t / 1000.0);
        assert_eq!(frame_interval(Some(1.0 / 144.0), false), ms(1000.0 / 144.0 * AHEAD_OF_REFRESH));
        assert_eq!(frame_interval(Some(1.0 / 144.0), true), ms(2000.0 / 144.0));
        assert_eq!(frame_interval(Some(1.0 / 60.0), true), ms(1000.0 / 60.0));
        assert_eq!(frame_interval(None, false), ms(1000.0 / 60.0 * AHEAD_OF_REFRESH));
    }

    #[test]
    fn the_renderer_draws_with_the_graphics_api_of_the_system() {
        let config = renderer_config();
        let expected = if cfg!(target_os = "macos") { wgpu::Backends::METAL } else { wgpu::Backends::VULKAN };
        assert_eq!(config.supported_backends, expected);
    }

    #[test]
    fn startup_says_what_is_missing() {
        let dir = std::env::temp_dir().join(format!("sb4-launcher-startup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = State::new(dir.join("settings.toml"));
        state.settings = Settings::default();

        // No folder at all: a scripted start fails with the reason; nothing is opened.
        let problem = startup_look(&mut state, false).unwrap_err();
        assert!(problem.contains("extracted game folder"), "{problem}");

        // A folder that is not a game.
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        state.set_path(PathTarget::ExtractedDir, Some(dir.join("empty")));
        let problem = startup_look(&mut state, false).unwrap_err();
        assert!(problem.contains("No game files here"), "{problem}");

        // A game folder without the font the launcher needs.
        let root = crate::assets::tests::build_test_game("startup");
        std::fs::remove_file(root.join("files/LayoutData/Font.arc")).unwrap();
        state.set_path(PathTarget::ExtractedDir, Some(root.clone()));
        let problem = startup_look(&mut state, false).unwrap_err();
        assert!(problem.contains("font and button art"), "{problem}");
        assert!(problem.contains("No usable font"), "{problem}");
        let _ = std::fs::remove_dir_all(&root);

        // A complete game folder: the look is ready, with the music the player chose.
        let root = crate::assets::tests::build_test_game("startup-ok");
        state.set_path(PathTarget::ExtractedDir, Some(root.clone()));
        state.settings.launcher.music_track = "AudioRes/Stream/Test_boss_strm.ast".into();
        let look = startup_look(&mut state, false).unwrap().unwrap();
        assert!(look.usable());
        assert_eq!(
            look.music.as_ref().unwrap().source,
            "AudioRes/Stream/Test_boss_strm.ast"
        );
        assert!(look.icon().is_some());
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Issue 61: zenity is looked for in each of `PATH`'s folders.
    #[test]
    fn zenity_is_looked_for_on_the_path() {
        let dir = std::env::temp_dir().join(format!("sb4-launcher-zenity-{}", std::process::id()));
        let (empty, bin) = (dir.join("empty"), dir.join("bin"));
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let path = std::env::join_paths([&empty, &bin]).unwrap();
        assert!(!zenity_in(&path));
        std::fs::write(bin.join("zenity"), b"").unwrap();
        assert!(zenity_in(&path));
        assert!(!zenity_in(&std::env::join_paths([&empty]).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_game_that_stopped_names_its_own_crash_report() {
        let dir = std::env::temp_dir().join(format!("sb4-launcher-crashes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let crashes = dir.join("crashes");
        std::fs::create_dir_all(&crashes).unwrap();
        assert_eq!(crash_reports_dir(&dir.join("settings.toml")), crashes);
        let hour = std::time::Duration::from_secs(3600);
        let now = std::time::SystemTime::now();
        // No folder, or nothing in it: no report.
        assert_eq!(crash_report_since(&dir.join("none"), now), None);
        assert_eq!(crash_report_since(&crashes, now), None);
        // A report left by an earlier game, and files that are not reports.
        let old = crashes.join("crash-20261213-090000.txt");
        std::fs::write(&old, "old").unwrap();
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(now - hour).unwrap();
        std::fs::write(crashes.join("notes.txt"), "mine").unwrap();
        std::fs::write(crashes.join("crash-20261214-100000.log"), "not a report").unwrap();
        assert_eq!(crash_report_since(&crashes, now), None, "an earlier game's report is not this one's");
        // The game started a minute ago and has just left one.
        let new = crashes.join("crash-20261214-100000.txt");
        std::fs::write(&new, "new").unwrap();
        assert_eq!(crash_report_since(&crashes, now - std::time::Duration::from_secs(60)), Some(new.clone()));
        assert_eq!(crash_report_since(&crashes, now - 2 * hour), Some(new.clone()), "the newest of those since");

        // The message: the error lines, the exit code, the report, the log.
        let log = dir.join("game.log");
        std::fs::write(&log, "sound on Speakers\nerror: rendering: device lost\n").unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            let status = std::process::ExitStatus::from_raw(101);
            let lines = game_failure_lines(&log, status, Some(&new));
            assert_eq!(lines, [
                "error: rendering: device lost".to_string(),
                "Try the Low power preset in Graphics before launching again.".to_string(),
                "Exit code 101".to_string(),
                format!("Crash report: {}", new.display()),
                format!("Full log: {}", log.display()),
            ]);
            let lines = game_failure_lines(&log, status, None);
            assert!(!lines.iter().any(|l| l.starts_with("Crash report")), "{lines:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a game does to say that it is to be started again (see `announce_leaving` in the
    /// game's program): opens the event by its name and raises it.
    #[cfg(windows)]
    #[test]
    fn a_game_that_is_to_start_again_says_so_and_the_launcher_hears_it() {
        use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent};
        let leaving = Leaving::new();
        assert!(!leaving.raised());
        let name: Vec<u16> = sb4_settings::restart_event_name(std::process::id()).encode_utf16().chain(Some(0)).collect();
        // SAFETY: the name ends in a zero; the handle is not used after the call.
        unsafe {
            let event = OpenEventW(0x0002, 0, name.as_ptr());
            assert!(!event.is_null(), "the launcher's event is there to be opened by name");
            SetEvent(event);
            windows_sys::Win32::Foundation::CloseHandle(event);
        }
        assert!(leaving.raised());
        // The next game that starts begins with it down.
        leaving.clear();
        assert!(!leaving.raised());
    }

    #[test]
    fn a_restarted_launcher_is_given_whole_paths() {
        let whole = |path: &str| std::path::absolute(path).unwrap().into_os_string();
        let args = ["--settings", "rel\\settings.toml", "--play", "--dolphin", "Dolphin Emulator", "--page", "music"].map(std::ffi::OsString::from);
        let out = whole_paths(args.clone().into_iter());
        assert_eq!(out, [args[0].clone(), whole("rel\\settings.toml"), args[2].clone(), args[3].clone(), whole("Dolphin Emulator"), args[5].clone(), args[6].clone()]);
        // A value is the argument after its option, whatever it says, as `main.rs` reads it.
        let args = ["--screenshot", "--settings", "--play", "--page", "--nand"].map(std::ffi::OsString::from);
        let out = whole_paths(args.clone().into_iter());
        assert_eq!(out, [args[0].clone(), whole("--settings"), args[2].clone(), args[3].clone(), args[4].clone()]);
        // An option left without its value is passed on as it is.
        let args = ["--play", "--nand"].map(std::ffi::OsString::from);
        assert_eq!(whole_paths(args.clone().into_iter()), args);
        // The game's folder is in the settings by then, and may be another; without its value the
        // option is passed on as it is.
        let args = ["--game-folder", "rel", "--play", "--game-folder"].map(std::ffi::OsString::from);
        assert_eq!(whole_paths(args.clone().into_iter()), [args[2].clone(), args[3].clone()]);
        // The frame log's file too; and what is given on to the game, whatever it says, is not read
        // as the launcher's own.
        let args = ["--frame-log", "log.txt", "--game-arg", "--settings", "--play"].map(std::ffi::OsString::from);
        let out = whole_paths(args.clone().into_iter());
        assert_eq!(out, [args[0].clone(), whole("log.txt"), args[2].clone(), args[3].clone(), args[4].clone()]);
    }
}
