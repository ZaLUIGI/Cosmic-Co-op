//! The setup program's window: FaceShip's setup in one small window, for the release's setup
//! programs (built with the `gui` feature). One page asks what `setup.rs` asks in a terminal (the
//! game, where FaceShip goes, the optional parts) and says what is installed first. Install runs
//! this program again, out of sight, as `setup --yes --no-start ...` with the answers, and the
//! window shows how far that has got from what it prints; at the end Play starts the launcher.
//! The window is drawn with Vulkan (Metal on macOS); where none can be opened, setup asks its
//! questions in a terminal instead.

use crate::{android, build, ndk};
use crate::old_game;
use crate::setup::{self, Game};
use sb4_settings::Region;
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Rounding, Stroke, TextStyle, vec2};
use sb4_hd::choices::{Choices, Part, Wanted};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The FaceShip star: the window's icon and the picture at its top.
const STAR: &[u8] = include_bytes!("../setup-icon.png");

/// The window's size as it opens, in points. It is made taller where a page needs more and the
/// screen has the room (`fitted_height`), and a page scrolls where it has not.
const SIZE: [f32; 2] = [560.0, 610.0];
/// The smallest the window can be made.
const LEAST: [f32; 2] = [480.0, 400.0];
/// The room around a page, inside the window.
const EDGE: f32 = 22.0;
/// What the desktop's own bar and the window's title bar take of the screen's height.
const BARS: f32 = 80.0;
/// What the desktop's own bar alone takes of it.
const DESKTOP_BAR: f32 = 48.0;

// The star's colours.
const NAVY: Color32 = Color32::from_rgb(9, 20, 48);
const PANEL: Color32 = Color32::from_rgb(17, 33, 74);
const FIELD: Color32 = Color32::from_rgb(28, 49, 102);
const HOVER: Color32 = Color32::from_rgb(40, 70, 138);
const BLUE: Color32 = Color32::from_rgb(24, 108, 255);
const ORANGE: Color32 = Color32::from_rgb(255, 124, 28);
const TEXT: Color32 = Color32::from_rgb(234, 240, 252);
const DIM: Color32 = Color32::from_rgb(150, 166, 206);
const GOOD: Color32 = Color32::from_rgb(98, 216, 148);
const WARN: Color32 = Color32::from_rgb(255, 192, 84);
const BAD: Color32 = Color32::from_rgb(255, 120, 120);

/// Opens the window and runs setup in it. False when no window could be opened here (no display,
/// no Vulkan), so that the questions are asked in a terminal instead.
pub fn run() -> bool {
    let Some((rgba, width, height)) = decode_png(STAR) else { return false };
    let backends = if cfg!(target_os = "macos") { eframe::wgpu::Backends::METAL } else { eframe::wgpu::Backends::VULKAN };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("Cosmic Co-op {} setup", env!("CARGO_PKG_VERSION")))
            .with_app_id("faceship-setup")
            .with_inner_size(SIZE)
            .with_min_inner_size(LEAST)
            .with_maximize_button(false)
            .with_icon(Arc::new(egui::IconData { rgba: rgba.clone(), width, height })),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration { supported_backends: backends, ..Default::default() },
        centered: true,
        ..Default::default()
    };
    // Once the window is up, setup has started there: an error after that is not a reason to
    // start again in a terminal.
    let opened = Arc::new(AtomicBool::new(false));
    let flag = opened.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        eframe::run_native(
            "Cosmic Co-op setup",
            options,
            Box::new(move |cc| {
                flag.store(true, Ordering::SeqCst);
                Ok(Box::new(Setup::new(&cc.egui_ctx, &rgba, width, height)))
            }),
        )
    }));
    matches!(result, Ok(Ok(()))) || opened.load(Ordering::SeqCst)
}

/// A PNG file as RGBA pixels, with its width and height.
fn decode_png(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut pixels).ok()?;
    pixels.truncate(frame.buffer_size());
    let rgba = match frame.color_type {
        png::ColorType::Rgba => pixels,
        png::ColorType::Rgb => pixels.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => pixels.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some((rgba, frame.width, frame.height))
}

// ---------------------------------------------------------------------------------------------
// What is chosen
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Choose,
    Working,
    Done,
}

/// What is looked for when the window opens, away from it: the copies of the game in the usual
/// places, what building needs that is missing, and whether there is an NVIDIA card (DLSS's
/// default).
struct Scan {
    games: Vec<(PathBuf, Region)>,
    archives: Vec<PathBuf>,
    installs: Result<Needs, String>,
    nvidia: bool,
}

/// What building needs that is missing, as the window says it: each install (its words, whether it
/// accepts Microsoft's licence, the room it takes in gigabytes), and what else the player is told.
struct Needs {
    list: Vec<(String, bool, f64)>,
    notes: Vec<String>,
}

fn scan() -> Scan {
    let installs = setup::planned_installs()
        .map(|needs| Needs { list: needs.listed(), notes: needs.notes })
        .map_err(|e| capital(&e.to_string()));
    let games = setup::found_games()
        .into_iter()
        .map(|found| match found.game {
            Game::Image(path) => (path, found.region),
            Game::Folder(path) => (path, found.region),
        })
        .collect();
    Scan { games, archives: setup::found_archives(), installs, nvidia: sb4_hd::choices::nvidia_card() }
}

enum GameState {
    NotChosen,
    Ready,
    Bad(String),
}

enum KeyState {
    NotNeeded,
    Needed,
    Ready(PathBuf),
    Bad(String),
}

/// What a file picker is for.
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Image,
    GameFolder,
    Key,
    Folder,
}

/// What the player did on this frame, done once the page is drawn.
enum Action {
    Pick(Pick),
    Game(PathBuf),
    Install,
    PhoneFile,
    ShowPhoneFile,
    Stop,
    KeepGoing,
    Play,
    Back,
    Close,
}

/// How setup ended.
struct Finished {
    ok: bool,
    message: String,
    took: Duration,
    root: Option<PathBuf>,
    /// What the game still needs from the system before it can start.
    note: Option<String>,
    /// The file for the phone, where that was made.
    phone: Option<PathBuf>,
    log: Vec<String>,
}

struct Setup {
    star: egui::TextureHandle,
    page: Page,
    scan: Option<Receiver<Scan>>,
    /// The copies of the game found in the usual places, each with its version, and the 7-Zip
    /// archives that look like the game (which setup cannot read).
    games: Vec<(PathBuf, Region)>,
    archives: Vec<PathBuf>,
    /// What is installed first, each with whether it is Microsoft's (and so its licence); `None`
    /// while it is still looked at.
    installs: Option<Result<Needs, String>>,
    nvidia: bool,
    /// The folder chosen, and where FaceShip really goes in it, with whether the source is
    /// unpacked there (not into a git checkout).
    folder: PathBuf,
    root: Result<(PathBuf, bool), String>,
    have_game: bool,
    /// Whether the copy in the folder can make the file for a phone, and whether it first has to
    /// download Google's tools.
    phone: Option<bool>,
    /// How many saves of an older Cosmic Co-op the copy takes over.
    old_saves: usize,
    /// The versions whose game files are in the folder already, and the one in use.
    here: Vec<Region>,
    in_use: Option<Region>,
    game: Option<PathBuf>,
    game_region: Option<Region>,
    game_state: GameState,
    /// The copy was the first one found, and the player did not choose it.
    found_itself: bool,
    key: KeyState,
    wanted: Wanted,
    /// Whether the player changed an optional part: the defaults found later do not undo it.
    touched: bool,
    /// The drive space all of it takes and what is free there, worked out when a choice changes.
    space: Option<(f64, Option<f64>)>,
    shortcuts: bool,
    /// Whether to add the launcher to Steam; `None` where Steam is not found.
    steam: Option<bool>,
    picking: Option<Receiver<(Pick, Option<PathBuf>)>>,
    /// A path being typed in, where there is no file picker (a Linux desktop without zenity or
    /// kdialog).
    typing: Option<(Pick, String)>,
    work: Option<Work>,
    asking_stop: bool,
    stopping: bool,
    /// Closing once the work is stopped.
    closing: bool,
    finished: Option<Finished>,
    /// The height last asked of the window (`fit`): each is asked for once, so that a desktop
    /// that does not give it is not asked again on every frame.
    asked_height: Option<f32>,
    /// The window has not been looked at yet: one that opened taller than its screen is made to
    /// fit then, and never made shorter after that.
    opening: bool,
    /// The window's size on the frame before this one: while it changes (an edge is being
    /// dragged, or a height that was asked for is arriving) no height is asked for.
    last_size: Option<egui::Vec2>,
    /// The field for a typed path has just been shown, and is to be brought into sight.
    typing_fresh: bool,
}

/// How a page was laid out: the room its buttons took at the bottom, the room left above them for
/// the rest, and by how much the rest is taller than that room (it scrolls then).
#[derive(Clone, Copy)]
struct Laid {
    // The two rooms are what the tests look at: that the buttons have theirs, and that the
    // rest ends over it. The window itself needs only `over`.
    #[cfg_attr(not(test), allow(dead_code))]
    bottom: egui::Rect,
    #[cfg_attr(not(test), allow(dead_code))]
    rest: egui::Rect,
    over: f32,
}

impl Laid {
    /// A page with nothing on it.
    const NONE: Laid = Laid { bottom: egui::Rect::NOTHING, rest: egui::Rect::NOTHING, over: 0.0 };
}

impl Setup {
    /// The window as it opens: the folder suggested, and the look at this system started.
    fn new(ctx: &egui::Context, rgba: &[u8], width: u32, height: u32) -> Setup {
        let mut setup = Setup::blank(ctx, rgba, width, height);
        setup.set_folder(setup::suggested_folder());
        setup.rescan(ctx);
        // (Steam is looked for here, not in `blank`, which the window's tests start from: they do
        // not look at this PC's Steam.)
        setup.steam = crate::steam::found().then_some(true);
        setup
    }

    /// The window with nothing chosen and nothing looked at.
    fn blank(ctx: &egui::Context, rgba: &[u8], width: u32, height: u32) -> Setup {
        style(ctx);
        let picture = egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], rgba);
        let options = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
        let star = ctx.load_texture("star", picture, options);
        Setup {
            star,
            page: Page::Choose,
            scan: None,
            games: Vec::new(),
            archives: Vec::new(),
            installs: None,
            nvidia: false,
            folder: PathBuf::new(),
            root: Err(String::new()),
            have_game: false,
            phone: None,
            old_saves: 0,
            here: Vec::new(),
            in_use: None,
            game: None,
            game_region: None,
            game_state: GameState::NotChosen,
            found_itself: false,
            key: KeyState::NotNeeded,
            wanted: Wanted::default(),
            touched: false,
            space: None,
            shortcuts: cfg!(windows),
            steam: None,
            picking: None,
            typing: None,
            work: None,
            asking_stop: false,
            stopping: false,
            closing: false,
            finished: None,
            asked_height: None,
            opening: true,
            last_size: None,
            typing_fresh: false,
        }
    }

    fn rescan(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(scan());
            ctx.request_repaint();
        });
        self.installs = None;
        self.scan = Some(receive);
    }

    fn scanned(&mut self, scan: Scan) {
        self.installs = Some(scan.installs);
        self.nvidia = scan.nvidia;
        self.games = scan.games;
        self.archives = scan.archives;
        if !self.touched {
            self.wanted = self.defaults();
        }
        // Where the folder has a game already, that is the one used until another is chosen.
        if self.game.is_none() && !self.have_game {
            self.take_first_found();
        }
        self.space = self.space();
    }

    /// Chooses the first copy of the game found, if one was.
    fn take_first_found(&mut self) {
        if let Some((first, _)) = self.games.first().cloned() {
            self.set_game(first);
            self.found_itself = true;
        }
    }

    /// Lets go of the copy chosen, for the game files that are in the folder.
    fn use_folders_game(&mut self) {
        (self.game, self.game_region, self.found_itself) = (None, None, false);
        (self.game_state, self.key) = (GameState::NotChosen, KeyState::NotNeeded);
    }

    /// Whether the version of the copy chosen has its files in the folder already: they are used,
    /// and nothing is read from the copy.
    fn files_there(&self) -> bool {
        self.game_region.is_some_and(|region| self.here.contains(&region))
    }

    /// The optional parts as chosen before in this folder, else as they come.
    fn defaults(&self) -> Wanted {
        let Ok((root, _)) = &self.root else { return Wanted::default() };
        let choices = Choices::read(root);
        let mut wanted = choices.wanted(root, choices.dlss.is_none() && self.nvidia);
        for part in [Part::Fsr, Part::Xess, Part::Dlss] {
            if !build::kit_here(part) {
                wanted.set(part, false);
            }
        }
        wanted
    }

    fn set_folder(&mut self, folder: PathBuf) {
        self.folder = std::path::absolute(&folder).unwrap_or(folder);
        self.root = setup::folder_for_files(&self.folder).map_err(|e| capital(&e));
        let have = match &self.root {
            Ok((root, _)) => setup::games_in(root),
            Err(_) => Vec::new(),
        };
        self.have_game = !have.is_empty();
        self.in_use = match &self.root {
            Ok((root, _)) if self.have_game => setup::game_version_in_use(root),
            _ => None,
        };
        self.here = have.into_iter().map(|(region, _)| region).collect();
        self.phone = match &self.root {
            Ok((root, _)) if self.have_game && setup::launcher_path(root).exists() && android::is_this_version(root) => Some(!android::has_ndk(root)),
            _ => None,
        };
        self.old_saves = match &self.root {
            Ok((root, true)) if old_game::takes_saves(root) => setup::old_game().map_or(0, |old| old_game::saves(&old).len()),
            _ => 0,
        };
        // A copy that was found, not chosen, is for a folder without the game.
        if self.found_itself && self.have_game {
            self.use_folders_game();
        } else if self.game.is_none() && !self.have_game {
            self.take_first_found();
        }
        if !self.touched {
            self.wanted = self.defaults();
        }
        self.space = self.space();
    }

    fn set_game(&mut self, path: PathBuf) {
        self.found_itself = false;
        self.key = KeyState::NotNeeded;
        let inspected = setup::inspect(&path);
        self.game_region = inspected.as_ref().ok().map(|found| found.region);
        self.game_state = match inspected.map(|found| found.game) {
            Ok(Game::Image(image)) => match setup::needs_key(&image) {
                Ok(false) => GameState::Ready,
                Ok(true) => {
                    self.key = match setup::find_key_file(&image) {
                        Some(file) => KeyState::Ready(file),
                        None => KeyState::Needed,
                    };
                    GameState::Ready
                }
                Err(e) => GameState::Bad(capital(&e.to_string())),
            },
            Ok(Game::Folder(_)) => GameState::Ready,
            Err(e) => GameState::Bad(capital(&e)),
        };
        self.game = Some(path);
    }

    fn set_key(&mut self, file: PathBuf) {
        let Some(image) = &self.game else { return };
        self.key = match setup::check_key_file(image, &file) {
            Ok(()) => KeyState::Ready(file),
            Err(e) => KeyState::Bad(capital(&e)),
        };
    }

    /// Why Install cannot be pressed yet, if it cannot.
    fn not_ready(&self) -> Option<String> {
        match &self.installs {
            None => return Some("Looking at what building needs…".into()),
            Some(Err(e)) => return Some(e.clone()),
            Some(Ok(_)) => {}
        }
        if self.root.is_err() {
            // What is wrong with it is said in full where the folder is shown.
            return Some("Choose another folder first.".into());
        }
        if self.have_game && self.game.is_none() {
            return None;
        }
        match (&self.game_state, &self.key) {
            (GameState::NotChosen, _) => Some("Choose your game first.".into()),
            (GameState::Bad(_), _) => Some("Choose a copy of Super Mario Galaxy 2 (North America, Europe, Japan or Asia).".into()),
            (_, KeyState::Needed | KeyState::Bad(_)) if !self.files_there() => Some("Choose the Wii common key first.".into()),
            _ => None,
        }
    }

    /// Whether the game's files have to be put in the folder: not where the version chosen (or,
    /// with none chosen, the one there) has its files in it already.
    fn game_to_put(&self) -> bool {
        match (&self.game, self.game_region) {
            (None, _) => !self.have_game,
            (Some(_), Some(region)) => !self.here.contains(&region),
            (Some(_), None) => true,
        }
    }

    /// The drive space all of it takes, and what is free there.
    fn space(&self) -> Option<(f64, Option<f64>)> {
        let Ok((root, _)) = &self.root else { return None };
        let mut need = build::needed_gb(root, &self.wanted);
        if self.game_to_put() {
            need += setup::GAME_GB;
        }
        if let Some(Ok(needs)) = &self.installs {
            need += needs.list.iter().map(|(_, _, gb)| gb).sum::<f64>();
            // Microsoft's tools go on the system's drive: they count where FaceShip goes there too.
            if needs.list.iter().any(|(_, microsoft, _)| *microsoft) {
                need += setup::build_tools_gb(root);
            }
        }
        Some((need, build::free_space_gb(root)))
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Ok((root, _)) = &self.root else { return };
        let root = root.clone();
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(e) => return self.fail(format!("This program's own file was not found: {e}"), Some(root)),
        };
        let mut command = Command::new(exe);
        command.args(["setup", "--yes", "--no-start", "--out"]).arg(&root);
        for part in Part::ALL {
            if build::offered_here(part) {
                command.arg(format!("--{}{}", if self.wanted.get(part) { "" } else { "no-" }, part.id()));
            }
        }
        if cfg!(windows) && !self.shortcuts {
            command.arg("--no-shortcuts");
        }
        if self.steam != Some(true) {
            command.arg("--no-steam");
        }
        if let Some(game) = &self.game {
            if let KeyState::Ready(key) = &self.key {
                command.arg("--common-key").arg(key);
            }
            command.arg(game);
        }
        self.work_on(command, self.wanted.hd, root, ctx);
    }

    /// Makes the file for a phone from the copy in the folder. (Pressing the button accepted
    /// Google's licence, where its tools have to be downloaded.)
    fn make_phone_file(&mut self, ctx: &egui::Context) {
        let Ok((root, _)) = &self.root else { return };
        let root = root.clone();
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(e) => return self.fail(format!("This program's own file was not found: {e}"), Some(root)),
        };
        let mut command = Command::new(exe);
        command.args(["android", "--accept-android-license"]).current_dir(&root);
        self.work_on(command, false, root, ctx);
    }

    /// Runs `command`, this program again, out of sight, and shows how far it has got.
    fn work_on(&mut self, mut command: Command, hd: bool, root: PathBuf, ctx: &egui::Context) {
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Its own process group, which Stop ends with everything it started.
            command.process_group(0);
        }
        match Work::start(command, hd, ctx.clone()) {
            Ok(work) => {
                self.work = Some(work);
                self.stopping = false;
                self.page = Page::Working;
            }
            Err(e) => self.fail(format!("Setup could not start its work: {e}"), Some(root)),
        }
    }

    fn fail(&mut self, message: String, root: Option<PathBuf>) {
        self.finished = Some(Finished { ok: false, message, took: Duration::ZERO, root, note: None, phone: None, log: Vec::new() });
        self.page = Page::Done;
    }

    /// Setup's work has ended: how it went, from what it printed.
    fn finish(&mut self, ctx: &egui::Context) {
        let Some(work) = self.work.take() else { return };
        self.asking_stop = false;
        if self.closing && self.stopping {
            // The window was closed while it worked, and the player agreed to stop.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // (Not agreed yet: the work was done first, and the window stays to say how it went.)
        self.closing = false;
        let progress = work.progress.lock().unwrap();
        let ok = progress.exit == Some(true) && !self.stopping;
        let root = progress.root.clone().or_else(|| self.root.as_ref().ok().map(|(root, _)| root.clone()));
        if let Some(root) = root.as_deref().map(setup::main_folder).filter(|folder| folder.is_dir()) {
            let _ = std::fs::write(root.join(setup::LOG), progress.log.join("\n") + "\n");
        }
        let message = if ok {
            String::new()
        } else if self.stopping {
            "Setup was stopped. What it did is kept: run it again to finish.".into()
        } else {
            progress.error.as_deref().map(capital).unwrap_or_else(|| "Setup stopped with an error: the details below say what happened.".into())
        };
        let phone = progress.phone.clone().filter(|_| ok);
        let note = if ok && phone.is_none() { root.as_deref().and_then(setup::missing_to_play).map(|note| capital(&note)) } else { None };
        if ok && let Some(root) = &root {
            setup::remember_folder(root);
        }
        let log = progress.log.iter().rev().take(400).rev().cloned().collect();
        self.finished = Some(Finished { ok, message, took: work.started.elapsed(), root, note, phone, log });
        self.page = Page::Done;
    }

    fn act(&mut self, action: Action, ctx: &egui::Context, frame: &eframe::Frame) {
        match action {
            Action::Pick(kind) => self.pick(kind, frame),
            Action::Game(path) => self.set_game(path),
            Action::Install => self.start(ctx),
            Action::PhoneFile => self.make_phone_file(ctx),
            Action::ShowPhoneFile => {
                if let Some(file) = self.finished.as_ref().and_then(|f| f.phone.as_deref()) {
                    show_file(file);
                }
            }
            Action::Stop => {
                if let Some(work) = &self.work {
                    work.stop();
                    self.stopping = true;
                }
                self.asking_stop = false;
                if self.closing {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Action::KeepGoing => {
                self.asking_stop = false;
                self.closing = false;
            }
            Action::Play => {
                if let Some(root) = self.finished.as_ref().and_then(|f| f.root.clone()) {
                    match setup::start_launcher(&setup::launcher_path(&root), &root) {
                        Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => {
                            if let Some(finished) = &mut self.finished {
                                finished.note = Some(format!("The launcher could not be started: {e}"));
                            }
                        }
                    }
                }
            }
            Action::Back => {
                self.finished = None;
                self.page = Page::Choose;
                let folder = self.folder.clone();
                self.set_folder(folder);
                self.rescan(ctx);
            }
            Action::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    // -----------------------------------------------------------------------------------------
    // File pickers
    // -----------------------------------------------------------------------------------------

    fn pick(&mut self, kind: Pick, frame: &eframe::Frame) {
        let start = match kind {
            Pick::Folder => self.folder.parent().map(Path::to_path_buf),
            _ => self.game.as_ref().and_then(|game| game.parent().map(Path::to_path_buf)),
        };
        #[cfg(any(windows, target_os = "macos"))]
        {
            let picked = pick_native(kind, start.as_deref(), frame);
            self.picked(kind, picked);
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = frame;
            if !linux_picker_found() {
                self.typing = Some((kind, String::new()));
                self.typing_fresh = true;
                return;
            }
            let (send, receive) = channel();
            std::thread::spawn(move || {
                let _ = send.send((kind, pick_linux(kind, start.as_deref())));
            });
            self.picking = Some(receive);
        }
    }

    fn picked(&mut self, kind: Pick, path: Option<PathBuf>) {
        let Some(path) = path else { return };
        match kind {
            Pick::Image | Pick::GameFolder => self.set_game(path),
            Pick::Key => self.set_key(path),
            Pick::Folder => self.set_folder(path),
        }
    }

    /// Files dropped on the window: a small one is the key where one is needed, anything else
    /// the game.
    fn dropped(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            let small = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 128);
            if small && matches!(self.key, KeyState::Needed | KeyState::Bad(_)) {
                self.set_key(path);
            } else {
                self.set_game(path);
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Pages
    // -----------------------------------------------------------------------------------------

    fn header(&self, ui: &mut egui::Ui, line: &str) {
        ui.horizontal(|ui| {
            let star = egui::load::SizedTexture::from_handle(&self.star);
            ui.add(egui::Image::new(star).fit_to_exact_size(vec2(58.0, 58.0)));
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.label(RichText::new("Cosmic Co-op").size(27.0).strong().color(TEXT));
                ui.add(egui::Label::new(RichText::new(line).color(DIM)).wrap());
            });
        });
    }

    fn choose_page(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) -> Laid {
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let bottom = ui.scope(|ui| self.install_row(ui, action)).response.rect;
            above(ui, bottom, |ui| self.choices(ui, action))
        })
        .inner
    }

    /// The bottom of the first page, from the bottom up: Install, with what it waits for (or how
    /// long setup takes) beside it, and over them the drive space it all needs.
    fn install_row(&self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let not_ready = self.not_ready();
        let (line, colour) = match &not_ready {
            Some(why) if self.installs.is_none() => (why.clone(), DIM),
            Some(why) => (why.clone(), WARN),
            None => (time_line(self.wanted.hd, matches!(&self.installs, Some(Ok(needs)) if !needs.list.is_empty())), DIM),
        };
        // The line is laid out first, in the room the button leaves, so that the row is as tall
        // as the taller of the two and both sit in its middle.
        let button = vec2(150.0, 40.0);
        let room = (ui.available_width() - button.x - ui.spacing().item_spacing.x).max(60.0);
        let line = ui.fonts(|fonts| fonts.layout(line, TextStyle::Body.resolve(ui.style()), colour, room));
        buttons_row(ui, line.size().y.max(button.y), |ui| {
            let install = egui::Button::new(RichText::new("Install").size(18.0).strong().color(Color32::WHITE)).fill(BLUE).min_size(button);
            if ui.add_enabled(not_ready.is_none(), install).clicked() {
                *action = Some(Action::Install);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.label(line));
        });
        if let Some((need, free)) = self.space {
            let (text, short) = space_line(need, free);
            let line = RichText::new(text).color(if short { WARN } else { DIM });
            ui.add_space(2.0);
            ui.add(egui::Label::new(line.small()).wrap());
        }
    }

    /// The first page above its Install button: the game, the folder, the optional parts, and
    /// what this system needs first.
    fn choices(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        self.header(ui, &format!("Setup {}: builds the game from your own copy", env!("CARGO_PKG_VERSION")));

        card(ui, "Your game", |ui| {
            // (A file that is no copy of the game, dropped on the window where the folder has the
            // game's files already, is let go of again: Install stayed off, with nothing to
            // press that put it back.)
            let mut use_folders = false;
            if self.game.is_none() && self.have_game {
                let names: Vec<&str> = self.here.iter().map(|region| region.name()).collect();
                status(ui, "✔", GOOD, &format!("Your game's files are in this folder already: {}.", names.join(" and ")));
            } else {
                match &self.game_state {
                    GameState::NotChosen => {
                        ui.add(egui::Label::new(RichText::new("Choose your disc image (ISO, WBFS, CISO, WIA or RVZ) or extracted game folder, or drop it on this window. Any version works: North America, Europe, Japan or Asia.").color(DIM)).wrap());
                        if self.games.is_empty() && !self.archives.is_empty() {
                            let name = self.archives[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            status(ui, "⚠", WARN, &format!("{name} is a .7z archive, which is not read: unpack it first."));
                        }
                    }
                    GameState::Ready => {
                        if let (Some(game), Some(region)) = (&self.game, self.game_region) {
                            status(ui, "✔", GOOD, &setup::version_name(region));
                            let shown = elide(ui, &game.display().to_string(), TextStyle::Small);
                            ui.add(egui::Label::new(RichText::new(shown).small().color(DIM)).truncate()).on_hover_text(game.display().to_string());
                            if self.here.contains(&region) {
                                ui.add(egui::Label::new(RichText::new("Its files are in this folder already: they are used as they are.").small().color(DIM)).wrap());
                            } else if self.have_game && self.in_use.is_some_and(|used| used != region) {
                                ui.add(egui::Label::new(RichText::new("Cosmic Co-op is changed to this version. Saves and the other version's files stay.").small().color(DIM)).wrap());
                            }
                        }
                    }
                    GameState::Bad(e) => {
                        status(ui, "✖", BAD, e);
                    }
                }
                if self.old_saves > 0 && self.game_region.is_none_or(|region| region == Region::NorthAmerica) {
                    let saves = if self.old_saves == 1 { "save" } else { "saves" };
                    status(ui, "✔", GOOD, &format!("{} {saves} from your older Cosmic Co-op will be copied.", self.old_saves));
                }
                if self.have_game && self.game.is_some() && ui.button("Use the files in this folder").clicked() {
                    use_folders = true;
                }
            }
            if use_folders {
                self.use_folders_game();
                self.space = self.space();
            }
            if self.games.len() > 1 || (self.have_game && !self.games.is_empty()) {
                let shown = match self.game.as_ref() {
                    Some(game) => game.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    None => "Copies found…".to_string(),
                };
                egui::ComboBox::from_id_salt("found")
                    .selected_text(shown)
                    .width(ui.available_width() - 8.0)
                    .show_ui(ui, |ui| {
                        for (found, region) in &self.games {
                            let selected = self.game.as_ref() == Some(found);
                            if ui.selectable_label(selected, format!("{}: {}", region.name(), found.display())).clicked() && !selected {
                                *action = Some(Action::Game(found.clone()));
                            }
                        }
                    });
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Choose disc image…").clicked() {
                    *action = Some(Action::Pick(Pick::Image));
                }
                if ui.button("Choose game folder…").clicked() {
                    *action = Some(Action::Pick(Pick::GameFolder));
                }
            });
            match &self.key {
                KeyState::NotNeeded => {}
                KeyState::Ready(file) => {
                    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    status(ui, "✔", GOOD, &format!("Wii common key: {name}"));
                }
                KeyState::Needed | KeyState::Bad(_) if self.files_there() => {}
                KeyState::Needed | KeyState::Bad(_) => {
                    ui.add_space(4.0);
                    if let KeyState::Bad(e) = &self.key {
                        status(ui, "✖", BAD, e);
                    } else {
                        status(ui, "⚠", WARN, "This disc image is encrypted: reading it needs the Wii common key, which Cosmic Co-op does not include.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Choose key file…").clicked() {
                            *action = Some(Action::Pick(Pick::Key));
                        }
                        ui.label(RichText::new("Or use an RVZ made with Dolphin: it needs no key.").small().color(DIM));
                    });
                }
            }
        });

        card(ui, "Where Cosmic Co-op goes", |ui| {
            path_row(ui, &self.folder.display().to_string(), || *action = Some(Action::Pick(Pick::Folder)));
            match &self.root {
                Ok((root, false)) => {
                    let _ = root;
                    ui.add(egui::Label::new(RichText::new("This folder already holds Cosmic Co-op's source: it is built where it is.").small().color(DIM)).wrap());
                }
                Ok((root, true)) if setup::main_folder(root) != setup::main_folder(&self.folder) => {
                    ui.add(egui::Label::new(RichText::new(format!("That folder has other things in it, so Cosmic Co-op goes in {}.", setup::main_folder(root).display())).small().color(DIM)).wrap());
                }
                Ok((root, true)) if setup::is_install(root) => {
                    ui.add(egui::Label::new(RichText::new("Cosmic Co-op is here already: it is updated, and your game's files and choices are kept.").small().color(DIM)).wrap());
                }
                Ok(_) => {}
                Err(e) => status(ui, "✖", BAD, e),
            }
        });

        if let Some(download) = self.phone {
            card(ui, "Android phone", |ui| {
                ui.add(egui::Label::new(RichText::new("The app needs one file made here, from your copy of the game. It takes about 10 minutes.").small().color(DIM)).wrap());
                if download {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.label(RichText::new(format!("Google's Android tools are downloaded first ({} MB). Making the file accepts ", ndk::download_mb())).small().color(DIM));
                        ui.hyperlink_to(RichText::new("Google's licence").small(), ndk::LICENCE);
                        ui.label(RichText::new(".").small().color(DIM));
                    });
                }
                if ui.button("Make the phone file").clicked() {
                    *action = Some(Action::PhoneFile);
                }
            });
        }

        card(ui, "Extras", |ui| {
            let mut wanted = self.wanted;
            ui.checkbox(&mut wanted.hd, "HD texture pack").on_hover_text(format!("{}.", capital(sb4_hd::choices::HD_TIME)));
            ui.add(egui::Label::new(RichText::new("Sharper textures take about 50 minutes on a fast graphics card and can take hours on Steam Deck. You can add them later.").small().color(DIM)).wrap());
            ui.horizontal_wrapped(|ui| {
                if build::kit_here(Part::Dlss) {
                    ui.checkbox(&mut wanted.dlss, "NVIDIA DLSS").on_hover_text(sb4_hd::choices::DLSS_NOTICE);
                }
                if build::kit_here(Part::Fsr) {
                    ui.checkbox(&mut wanted.fsr, "AMD FSR");
                }
                if build::kit_here(Part::Xess) {
                    ui.checkbox(&mut wanted.xess, "Intel XeSS");
                }
            });
            if wanted != self.wanted {
                self.wanted = wanted;
                self.touched = true;
                self.space = self.space();
            }
            if cfg!(windows) {
                ui.checkbox(&mut self.shortcuts, "Shortcuts on the desktop and in the Start menu");
            }
            if let Some(steam) = &mut self.steam {
                ui.checkbox(steam, "Add to Steam, for Big Picture and the Steam Deck's Game Mode")
                    .on_hover_text("Steam has to be closed when the setup ends: while it runs, it writes its own list of games over the one added to.");
            }
        });

        // A path typed in, where there is no file picker.
        if let Some((kind, text)) = &mut self.typing {
            let what = match kind {
                Pick::Image | Pick::GameFolder => "Your disc image or game folder",
                Pick::Key => "The key file",
                Pick::Folder => "Where Cosmic Co-op goes",
            };
            let mut done = false;
            ui.add_space(GAP);
            ui.label(what);
            let fresh = std::mem::take(&mut self.typing_fresh);
            ui.horizontal(|ui| {
                let edit = ui.add(egui::TextEdit::singleline(text).desired_width(ui.available_width() - 60.0));
                if fresh {
                    // It is the page's last line, and may be below what the window shows: it is
                    // brought into sight and typed into at once.
                    edit.request_focus();
                    edit.scroll_to_me(Some(Align::Center));
                }
                done = ui.button("Use").clicked() || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            if done {
                let (kind, text) = self.typing.take().expect("being typed");
                let path = text.trim().trim_matches(['"', '\'']).to_string();
                if !path.is_empty() {
                    self.picked(kind, Some(PathBuf::from(path)));
                }
            }
        }

        // What is installed before the build, and what this system is and lacks that setup cannot
        // install: said before Install is pressed, in the order it was found.
        if let Some(Ok(needs)) = &self.installs
            && (!needs.list.is_empty() || !needs.notes.is_empty())
        {
            card(ui, if needs.list.is_empty() { "On this system" } else { "Setup installs first" }, |ui| {
                if !needs.list.is_empty() {
                    // Each on its own line: their words have commas of their own.
                    for (what, _, _) in &needs.list {
                        ui.add(egui::Label::new(capital(what)).wrap());
                    }
                    if needs.list.iter().any(|(_, microsoft, _)| *microsoft) {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.label(RichText::new("Installing Microsoft's tools accepts ").small().color(DIM));
                            ui.hyperlink_to(RichText::new("Microsoft's licence").small(), setup::MICROSOFT_LICENCE);
                            ui.label(RichText::new(".").small().color(DIM));
                        });
                    }
                }
                for note in &needs.notes {
                    ui.add(egui::Label::new(RichText::new(note).small().color(DIM)).wrap());
                }
            });
        }
    }

    fn working_page(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) -> Laid {
        let _ = action;
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            let bottom = ui
                .scope(|ui| {
                    if ui.add_enabled(!self.stopping, egui::Button::new("Stop").min_size(vec2(90.0, 32.0))).clicked() {
                        self.asking_stop = true;
                    }
                })
                .response
                .rect;
            above(ui, bottom, |ui| {
                let Some(work) = &self.work else { return };
                self.header(ui, if self.stopping { "Stopping…" } else { "This takes a while: you can use your PC meanwhile" });
                let progress = work.progress.lock().unwrap();
                card(ui, "Progress", |ui| {
                    ui.horizontal(|ui| {
                        // The clock at the end of the line, and the stage in what room is left.
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(clock(work.started.elapsed())).color(DIM));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let stage = if progress.stage.is_empty() { "Starting" } else { progress.stage.as_str() };
                                ui.add(egui::Label::new(RichText::new(stage).strong()).truncate());
                            });
                        });
                    });
                    // Not animated: egui then draws every frame, for the whole build. The bar moves with
                    // time (`shown`), and the clock redraws it twice a second.
                    ui.add(egui::ProgressBar::new(progress.shown()).fill(BLUE));
                    ui.add(egui::Label::new(RichText::new(&progress.detail).small().color(DIM)).truncate());
                });
                log_view(ui, &progress.log, false);
            })
        })
        .inner
    }

    fn done_page(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) -> Laid {
        let Some(finished) = &self.finished else { return Laid::NONE };
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            let bottom = ui
                .scope(|ui| {
                    buttons_row(ui, if finished.ok { 40.0 } else { 36.0 }, |ui| {
                        if finished.phone.is_some() {
                            if ui.add(egui::Button::new(RichText::new("Show the file").strong().color(Color32::WHITE)).fill(BLUE).min_size(vec2(150.0, 40.0))).clicked() {
                                *action = Some(Action::ShowPhoneFile);
                            }
                            if ui.add(egui::Button::new("Close").min_size(vec2(90.0, 40.0))).clicked() {
                                *action = Some(Action::Close);
                            }
                        } else if finished.ok {
                            let can_play = finished.note.is_none() && finished.root.as_deref().is_some_and(|root| setup::launcher_path(root).exists());
                            let play = egui::Button::new(RichText::new("Play").size(18.0).strong().color(Color32::WHITE)).fill(ORANGE).min_size(vec2(150.0, 40.0));
                            if ui.add_enabled(can_play, play).clicked() {
                                *action = Some(Action::Play);
                            }
                            if ui.add(egui::Button::new("Close").min_size(vec2(90.0, 40.0))).clicked() {
                                *action = Some(Action::Close);
                            }
                            if finished.note.is_none() && ui.add(egui::Button::new("Android phone…").min_size(vec2(130.0, 40.0))).clicked() {
                                *action = Some(Action::Back);
                            }
                        } else {
                            if ui.add(egui::Button::new(RichText::new("Back").strong()).fill(BLUE).min_size(vec2(110.0, 36.0))).clicked() {
                                *action = Some(Action::Back);
                            }
                            if ui.add(egui::Button::new("Close").min_size(vec2(90.0, 36.0))).clicked() {
                                *action = Some(Action::Close);
                            }
                        }
                    });
                })
                .response
                .rect;
            above(ui, bottom, |ui| {
                if let Some(file) = &finished.phone {
                    self.header(ui, "The phone file is made");
                    card(ui, "What to do with it", |ui| {
                        for step in [
                            "1. Install the Cosmic Co-op app on the phone (Android 13 or newer).",
                            "2. Copy the file to the phone, to its Downloads folder say.",
                            "3. In the app choose Game Files, Import Game Bundle, and pick the file.",
                        ] {
                            ui.add(egui::Label::new(step).wrap());
                        }
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(file.display().to_string()).small().color(DIM)).wrap());
                        ui.add(egui::Label::new(RichText::new("It holds your copy of the game: keep it on your own devices.").small().color(WARN)).wrap());
                    });
                } else if finished.ok {
                    self.header(ui, "Setup is finished");
                    card(ui, if finished.note.is_none() { "Ready" } else { "One thing is missing" }, |ui| {
                        // Ready is said only where it is so: with something still missing, Play
                        // cannot be pressed, and the line under this one says what to do.
                        let (line, colour) = if finished.note.is_none() { ("✔  Cosmic Co-op is ready to play.", GOOD) } else { ("Cosmic Co-op is built, but it cannot start yet.", WARN) };
                        ui.add(egui::Label::new(RichText::new(line).size(20.0).strong().color(colour)).wrap());
                        if finished.took > Duration::ZERO {
                            ui.label(RichText::new(format!("Set up in {}.", clock(finished.took))).color(DIM));
                        }
                        let later = if cfg!(windows) && self.shortcuts {
                            "To play later, use the Cosmic Co-op shortcut on your desktop or in the Start menu.".to_string()
                        } else if cfg!(target_os = "linux") {
                            "To play later, start Cosmic Co-op Launcher from your app menu.".to_string()
                        } else {
                            match &finished.root {
                                Some(root) => format!("To play later, start {}.", setup::player_path(root).display()),
                                None => String::new(),
                            }
                        };
                        ui.add(egui::Label::new(RichText::new(later).color(DIM)).wrap());
                        ui.add(egui::Label::new(RichText::new("To update Cosmic Co-op later, run a newer setup program and choose the same folder.").small().color(DIM)).wrap());
                        if let Some(note) = &finished.note {
                            ui.add_space(4.0);
                            status(ui, "⚠", WARN, note);
                        }
                    });
                } else {
                    self.header(ui, "Setup did not finish");
                    card(ui, "What happened", |ui| {
                        ui.add(egui::Label::new(RichText::new(&finished.message).color(if self.stopping { WARN } else { BAD })).wrap());
                        if let Some(root) = finished.root.as_deref().map(setup::main_folder).filter(|folder| folder.join(setup::LOG).is_file()) {
                            ui.add(egui::Label::new(RichText::new(format!("All it printed is in {}.", root.join(setup::LOG).display())).small().color(DIM)).wrap());
                        }
                    });
                    log_view(ui, &finished.log, !self.stopping);
                }
            })
        })
        .inner
    }

    /// Draws the page, and over it the question that is being asked, if one is. Returns how the
    /// page was laid out and what the player did.
    fn draw(&mut self, ctx: &egui::Context) -> (Laid, Option<Action>) {
        let mut action = None;
        let laid = egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(NAVY).inner_margin(Margin::same(EDGE)))
            .show(ctx, |ui| match self.page {
                Page::Choose => self.choose_page(ui, &mut action),
                Page::Working => self.working_page(ui, &mut action),
                Page::Done => self.done_page(ui, &mut action),
            })
            .inner;
        if self.asking_stop {
            self.stop_question(ctx, &mut action);
        }
        (laid, action)
    }

    /// Gives the window the height its page needs (`fitted_height`). Each height is asked for
    /// once: a desktop that does not give it is not asked again, and a player who then makes the
    /// window smaller keeps it so.
    fn fit(&mut self, ctx: &egui::Context, over: f32) {
        let (screen, top, filled) = ctx.input(|i| {
            let window = i.viewport();
            (window.monitor_size, window.inner_rect.map(|inside| inside.min.y), window.maximized == Some(true) || window.fullscreen == Some(true))
        });
        let now = ctx.screen_rect().size();
        let steady = self.last_size == Some(now);
        self.last_size = Some(now);
        // Not every desktop says its screen's size at once: until it does the window is left alone.
        let Some(screen) = screen.filter(|screen| screen.y > 1.0) else { return };
        let opening = std::mem::take(&mut self.opening);
        if filled {
            return;
        }
        if !steady && !opening {
            // Its size is changing: it is looked at again once it has stopped.
            ctx.request_repaint();
            return;
        }
        let height = fitted_height(now.y, over, tallest(screen.y, top), opening);
        if (height - now.y).abs() >= 1.0 && self.asked_height != Some(height) {
            self.asked_height = Some(height);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(now.x, height)));
        }
    }

    fn stop_question(&self, ctx: &egui::Context, action: &mut Option<Action>) {
        egui::Window::new("Stop setup?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("Setup is still working. What it did so far is kept, and running it again finishes the rest.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Stop setup").color(Color32::WHITE)).fill(Color32::from_rgb(190, 60, 60))).clicked() {
                        *action = Some(Action::Stop);
                    }
                    if ui.button("Keep going").clicked() {
                        *action = Some(Action::KeepGoing);
                    }
                });
            });
    }
}

impl eframe::App for Setup {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(receive) = &self.scan
            && let Ok(scan) = receive.try_recv()
        {
            self.scan = None;
            self.scanned(scan);
        }
        if let Some(receive) = &self.picking
            && let Ok((kind, path)) = receive.try_recv()
        {
            self.picking = None;
            self.picked(kind, path);
        }
        if self.work.as_ref().is_some_and(|work| work.progress.lock().unwrap().exit.is_some()) {
            self.finish(ctx);
        }
        if self.page == Page::Choose {
            let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|file| file.path.clone()).collect());
            if !dropped.is_empty() {
                self.dropped(dropped);
            }
        }
        // Closing while setup works asks first; the work stops with the window.
        if ctx.input(|i| i.viewport().close_requested()) && self.work.is_some() && !self.stopping {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.asking_stop = true;
            self.closing = true;
        }

        let (laid, action) = self.draw(ctx);
        if let Some(action) = action {
            self.act(action, ctx, frame);
        }
        self.fit(ctx, laid.over);
        if self.work.is_some() {
            // The clock.
            ctx.request_repaint_after(Duration::from_millis(500));
        } else if self.scan.is_some() || self.picking.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The look
// ---------------------------------------------------------------------------------------------

fn style(ctx: &egui::Context) {
    // The window has one look, its own, on every system. Left to follow the system, the toolkit
    // keeps what is set here for a dark system only, and where the system is set to a light look
    // (Windows as it comes, macOS by day) draws its own light one: grey buttons, and dark words
    // on this window's dark blue.
    ctx.set_theme(egui::Theme::Dark);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = NAVY;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0_f32, HOVER);
    visuals.extreme_bg_color = FIELD;
    visuals.faint_bg_color = PANEL;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = Color32::from_rgb(120, 172, 255);
    visuals.selection.bg_fill = BLUE;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    for (widget, fill) in [
        (&mut visuals.widgets.inactive, FIELD),
        (&mut visuals.widgets.hovered, HOVER),
        (&mut visuals.widgets.active, BLUE),
        (&mut visuals.widgets.open, HOVER),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.rounding = Rounding::same(5.0);
    }
    // An empty checkbox shows as a box, not a dot.
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, HOVER);
    visuals.widgets.noninteractive.rounding = Rounding::same(6.0);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        use egui::FontId;
        style.text_styles.insert(TextStyle::Body, FontId::proportional(15.0));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(15.0));
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(22.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0));
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(12.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        // A page that is taller than its window shows that it scrolls: a thin bar that is always
        // in sight, over the page's edge, where it takes no room from the text.
        style.spacing.scroll = egui::style::ScrollStyle { dormant_handle_opacity: 0.55, ..egui::style::ScrollStyle::floating() };
    });
}

/// The room between the parts of a page.
const GAP: f32 = 12.0;

/// A titled box on the page, with the room over it: none follows it, so that a page ends where
/// its last line does and is measured right.
fn card(ui: &mut egui::Ui, title: &str, content: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(GAP);
    ui.label(RichText::new(title.to_uppercase()).size(12.0).strong().color(ORANGE));
    ui.add_space(2.0);
    egui::Frame::none().fill(PANEL).rounding(Rounding::same(8.0)).inner_margin(Margin::symmetric(14.0, 10.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        content(ui);
    });
}

/// A page's row of buttons, from the right, each in the middle of a row `height` tall. The height
/// is given because a row cannot find it out here: it is laid out from the window's bottom up,
/// and one that guessed too little would put its buttons below their room.
fn buttons_row(ui: &mut egui::Ui, height: f32, buttons: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), height), Layout::right_to_left(Align::Center), buttons);
}

/// The rest of a page, over its buttons. The buttons took `bottom`: they were laid out first, from
/// the window's bottom up, so they have their room whatever is above them. The rest scrolls where
/// the window is too short to show it all.
fn above(ui: &mut egui::Ui, bottom: egui::Rect, rest: impl FnOnce(&mut egui::Ui)) -> Laid {
    ui.add_space(4.0);
    let shown = ui.with_layout(Layout::top_down(Align::Min), |ui| egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, rest)).inner;
    Laid { bottom, rest: shown.inner_rect, over: shown.content_size.y - shown.inner_rect.height() }
}

/// The tallest the window may be made on a screen `screen` tall, so that its bottom stays on the
/// screen. The window opened in the screen's middle at `SIZE`, so half of what the screen has over
/// that is below it, less the desktop's bar and the window's title bar (`BARS`). Where the desktop
/// says where the window is now (`top`, the top of its inside; Wayland does not say), a window
/// that was moved down has less: what is between its top and the desktop's bar. A top that is not
/// on this screen (another screen's, whose place is not known) is left out of account.
fn tallest(screen: f32, top: Option<f32>) -> f32 {
    let opened = (screen + SIZE[1]) / 2.0 - BARS;
    let here = top.filter(|top| (0.0..screen).contains(top)).map_or(opened, |top| screen - top - DESKTOP_BAR);
    opened.min(here).floor().max(LEAST[1])
}

/// The height for a window that is `now` tall, whose page is `over` taller than the window shows,
/// and that may be `most` tall at most (`tallest`): as tall as its page, up to that; past it the
/// page scrolls. A window is never made shorter than it is, but for one that opened taller than
/// its screen shows (`opening`), on a small or much scaled screen.
fn fitted_height(now: f32, over: f32, most: f32, opening: bool) -> f32 {
    if opening && now > most + 4.0 {
        most
    } else if over > 0.5 {
        (now + over).ceil().min(most).max(now)
    } else {
        now
    }
}

/// A line that starts with a mark in its colour.
fn status(ui: &mut egui::Ui, mark: &str, colour: Color32, text: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(mark).strong().color(colour));
        ui.add(egui::Label::new(RichText::new(text).color(if colour == GOOD { TEXT } else { colour })).wrap());
    });
}

/// `path` shortened in its middle to fit the room there is, so that its end, the name of the
/// folder or file, is what stays.
fn elide(ui: &egui::Ui, path: &str, style: TextStyle) -> String {
    let font = style.resolve(ui.style());
    let width = ui.available_width();
    let wide = |text: &str| ui.fonts(|fonts| fonts.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x);
    if wide(path) <= width {
        return path.to_string();
    }
    let chars: Vec<char> = path.chars().collect();
    // The start up to its first separator (a drive, or the first folder).
    let head_len = chars.iter().skip(1).position(|c| matches!(c, '/' | '\\')).map_or(0, |at| at + 2).min(chars.len());
    let head: String = chars[..head_len].iter().collect();
    let shown = |tail: usize| format!("{head}…{}", chars[chars.len() - tail..].iter().collect::<String>());
    let (mut fits, mut over) = (0, chars.len() - head_len);
    while fits < over {
        let middle = (fits + over).div_ceil(2);
        if wide(&shown(middle)) <= width { fits = middle } else { over = middle - 1 }
    }
    shown(fits)
}

/// A path, with a Change button at the end of its line.
fn path_row(ui: &mut egui::Ui, path: &str, mut change: impl FnMut()) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Change…").clicked() {
                change();
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let shown = elide(ui, path, TextStyle::Body);
                ui.add(egui::Label::new(RichText::new(shown).strong()).truncate()).on_hover_text(path);
            });
        });
    });
}

/// What setup printed, in a box that can be opened.
fn log_view(ui: &mut egui::Ui, log: &[String], open: bool) {
    ui.add_space(GAP);
    egui::CollapsingHeader::new(RichText::new("Details").color(DIM)).default_open(open).show(ui, |ui| {
        egui::Frame::none().fill(Color32::from_rgb(6, 13, 32)).rounding(Rounding::same(6.0)).inner_margin(Margin::same(8.0)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("log").max_height(190.0).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                let start = log.len().saturating_sub(400);
                for line in &log[start..] {
                    ui.add(egui::Label::new(RichText::new(line).monospace().color(DIM)).wrap());
                }
            });
        });
    });
}

/// The drive space setup needs and what is free where FaceShip goes, as the line over Install says
/// them, and whether that is too little. What is needed is rounded up and what is free down, so
/// that too little never reads as "needs 10 GB, and only 10 GB is free".
fn space_line(need: f64, free: Option<f64>) -> (String, bool) {
    let Some(free) = free else { return (format!("Needs about {:.0} GB of space.", need.ceil()), false) };
    let short = free < need;
    // Whole gigabytes where they tell the two apart the right way round; where there is just
    // enough (10.3 free for 10.2), tenths, or it would read "needs 11, 10 free".
    let (need_shown, free_shown) = if short || free.floor() >= need.ceil() { (format!("{:.0}", need.ceil()), format!("{:.0}", free.floor())) } else { (format!("{need:.1}"), format!("{free:.1}")) };
    if short {
        (format!("Needs about {need_shown} GB of space, and only {free_shown} GB is free where Cosmic Co-op goes."), true)
    } else {
        (format!("Needs about {need_shown} GB of space ({free_shown} GB free)."), false)
    }
}

/// How long the work takes, as the line beside Install says it: the build, what is installed
/// before it (`installs`), and the HD pack (`hd`), whose time is a fast graphics card's.
fn time_line(hd: bool, installs: bool) -> String {
    match (hd, installs) {
        (false, false) => "About 15 minutes the first time.".into(),
        (false, true) => "About 15 minutes, and more for what is installed first.".into(),
        (true, false) => "About 15 minutes, and about 50 more on a fast graphics card for the HD pack.".into(),
        (true, true) => "About 15 minutes, more for what is installed first, and about 50 more on a fast graphics card for the HD pack.".into(),
    }
}

/// A time as minutes and seconds (hours too, past one).
fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

/// A message with its first letter a capital, as the window shows it.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// Setup's work
// ---------------------------------------------------------------------------------------------

/// How many lines of what setup prints are kept, and how many of them from its start.
const LOG_LINES: usize = 100_000;
const LOG_START: usize = 2_000;

/// How far setup's work has got, from what it prints. Each stage (and each step of the build)
/// has a part of the bar, as long as it usually takes: a step that tells how far it is (copying
/// the game's files) moves the bar as it says, and the others fill their part as time goes, never
/// quite to its end, so that the bar does not stand still through a long build.
#[derive(Default)]
struct Progress {
    /// What was printed: all of it, or past `LOG_LINES` lines its start and its latest lines.
    log: Vec<String>,
    /// How many lines between those were left out.
    left_out: usize,
    stage: String,
    /// The bar as far as what was printed puts it.
    fraction: f32,
    /// The part of the bar the current stage or step fills, and how quickly (the time it takes to
    /// fill about two thirds of it), from when it began.
    part: (f32, f32),
    pace: f32,
    began: Option<Instant>,
    /// Whether the HD texture pack is built, which takes the longest.
    hd: bool,
    detail: String,
    error: Option<String>,
    root: Option<PathBuf>,
    phone: Option<PathBuf>,
    exit: Option<bool>,
}

impl Progress {
    fn new(hd: bool) -> Progress {
        Progress { hd, ..Progress::default() }
    }

    /// The bar as shown: what was printed, and the time spent in the current part.
    fn shown(&self) -> f32 {
        let (from, to) = self.part;
        let filled = match self.began {
            Some(began) if self.pace > 0.0 => from + (to - from) * (1.0 - (-began.elapsed().as_secs_f32() / self.pace).exp()),
            _ => 0.0,
        };
        self.fraction.max(filled).min(1.0)
    }

    /// The bar's part from here to `to`, filled as time goes at `pace` (0: only as printed).
    fn begin(&mut self, from: f32, to: f32, pace: f32) {
        self.fraction = self.fraction.max(self.shown()).max(from);
        self.part = (self.fraction, to.max(self.fraction));
        self.pace = pace;
        self.began = (pace > 0.0).then(Instant::now);
    }

    fn line(&mut self, text: &str) {
        let line = text.trim_end();
        if line.trim().is_empty() {
            return;
        }
        if let Some(heading) = line.strip_prefix("== ") {
            let stage = match heading {
                "Installing what building needs" => {
                    self.begin(0.0, 0.12, 240.0);
                    "Installing what building needs"
                }
                "Cosmic Co-op's source" => {
                    self.begin(0.12, 0.14, 3.0);
                    "Unpacking Cosmic Co-op"
                }
                "The game's files" => {
                    // Extracted from a disc image, or copied from a folder.
                    self.begin(0.14, 0.25, 0.0);
                    "Getting the game's files ready"
                }
                "Google's Android tools" => {
                    self.begin(0.0, 0.25, 180.0);
                    "Getting Google's Android tools"
                }
                "Building" => {
                    self.begin(0.25, 0.25, 0.0);
                    "Building"
                }
                "Done" => {
                    self.begin(1.0, 1.0, 0.0);
                    "Done"
                }
                // The questions' headings, which setup prints though the window answered them.
                "Where Cosmic Co-op goes" | "Your game" | "What building needs" | "Optional parts" => "Checking your choices",
                other => other,
            };
            self.stage = stage.to_string();
        } else if let Some(rest) = line.strip_prefix("==> [")
            && let Some((_, what)) = rest.split_once("] ")
        {
            // The build's steps, by what they usually take.
            let now = self.fraction.max(self.shown());
            if what.starts_with("Recompiling") {
                self.begin(0.25, 0.30, 20.0);
            } else if what.starts_with("HD texture pack") {
                self.begin(0.30, 0.70, 1500.0);
            } else if what.starts_with("Building the launcher and the game") {
                self.begin(if self.hd { 0.70 } else { 0.30 }, if self.hd { 0.93 } else { 0.92 }, 240.0);
            } else if what.starts_with("Building the game for Android") {
                self.begin(0.30, 0.90, 240.0);
            } else if what.starts_with("Building the game and the launcher again") {
                self.begin(now, now + 0.04, 20.0);
            } else {
                self.begin(now, (now + 0.015).min(0.98), 10.0);
            }
            self.stage = what.split(" (").next().unwrap_or(what).to_string();
        } else if let Some(percent) = line.trim().strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()) {
            let (from, to) = self.part;
            self.advance(from + (to - from) * percent / 100.0);
            self.detail = format!("{percent:.0}%");
            return;
        } else if let Some(error) = line.strip_prefix("error: ") {
            self.error = Some(error.to_string());
        } else if let Some(more) = line.strip_prefix("  ").filter(|_| self.error.is_some()) {
            // What follows an error, indented: what the compiler said (`print_error`).
            if let Some(error) = &mut self.error {
                error.push('\n');
                error.push_str(more);
            }
        } else if let Some(folder) = line.strip_prefix("Folder: ") {
            self.root = Some(PathBuf::from(folder));
        } else if let Some((file, _)) = line.strip_prefix("Made: ").and_then(|made| made.rsplit_once(" (")) {
            self.phone = Some(PathBuf::from(file));
        }
        self.detail = line.to_string();
        if self.log.len() >= LOG_LINES {
            // The start says what it does; the latest lines, what went wrong. The ones between
            // go, half the limit at a time, and a line says how many.
            let drained = self.log.drain(LOG_START..LOG_START + LOG_LINES / 2).count();
            self.left_out += drained - usize::from(self.left_out > 0);
            self.log.insert(LOG_START, format!("... {} lines left out ...", self.left_out));
        }
        self.log.push(line.to_string());
    }

    fn advance(&mut self, to: f32) {
        self.fraction = self.fraction.max(to.clamp(0.0, 1.0));
    }
}

/// Setup's work: this program again, run out of sight.
struct Work {
    progress: Arc<Mutex<Progress>>,
    started: Instant,
    pid: u32,
    /// Everything the work starts is in it: ended by Stop, and with this window.
    #[cfg(windows)]
    job: Option<job::Job>,
}

impl Work {
    fn start(mut command: Command, hd: bool, ctx: egui::Context) -> std::io::Result<Work> {
        #[cfg(windows)]
        let job = job::Job::new();
        let mut child = command.spawn()?;
        #[cfg(windows)]
        let job = job.filter(|job| job.add(&child));
        let progress = Arc::new(Mutex::new(Progress::new(hd)));
        let streams: Vec<Box<dyn Read + Send>> = [
            child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
            child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        .collect();
        let readers: Vec<_> = streams
            .into_iter()
            .map(|stream| {
                let (progress, ctx) = (progress.clone(), ctx.clone());
                std::thread::spawn(move || relay(stream, &progress, &ctx))
            })
            .collect();
        let pid = child.id();
        let waiting = progress.clone();
        std::thread::spawn(move || {
            let ok = child.wait().is_ok_and(|status| status.success());
            // What it printed last, before its end is told (a program it left running may hold
            // the output open: not waited for long).
            let until = Instant::now() + Duration::from_secs(2);
            while readers.iter().any(|reader| !reader.is_finished()) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            waiting.lock().unwrap().exit = Some(ok);
            ctx.request_repaint();
        });
        Ok(Work {
            progress,
            started: Instant::now(),
            pid,
            #[cfg(windows)]
            job,
        })
    }

    fn stop(&self) {
        #[cfg(windows)]
        match &self.job {
            Some(job) if job.stop() => {}
            // No job to end it all at once: the work and what it started, by Windows' taskkill.
            _ => {
                let _ = build::command("taskkill").args(["/T", "/F", "/PID", &self.pid.to_string()]).status();
            }
        }
        #[cfg(unix)]
        {
            let _ = Command::new("kill").args(["-TERM", &format!("-{}", self.pid)]).status();
        }
    }
}

/// Reads what the work prints, line by line (a line ends at a carriage return too: the
/// percentages), into its progress.
fn relay(mut stream: Box<dyn Read + Send>, progress: &Mutex<Progress>, ctx: &egui::Context) {
    let mut pending = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let n = match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut lines = Vec::new();
        for &byte in &buffer[..n] {
            if byte == b'\n' || byte == b'\r' {
                lines.push(String::from_utf8_lossy(&pending).into_owned());
                pending.clear();
            } else {
                pending.push(byte);
            }
        }
        if !lines.is_empty() {
            let mut progress = progress.lock().unwrap();
            for line in &lines {
                progress.line(line);
            }
            drop(progress);
            // At most ten times a second, however quickly the build prints.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    if !pending.is_empty() {
        progress.lock().unwrap().line(&String::from_utf8_lossy(&pending));
    }
    ctx.request_repaint();
}

#[cfg(windows)]
mod job {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };

    /// A Windows job object that ends what is in it when it is closed.
    pub struct Job(HANDLE);

    impl Job {
        pub fn new() -> Option<Job> {
            // SAFETY: a new unnamed job, with default security; the limits are a plain struct of
            // the size given.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
                let job = Job(job);
                // A job that would not end its work with the window is no use.
                let set = SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), size);
                (set != 0).then_some(job)
            }
        }

        /// Puts the work in the job: false when it could not be.
        pub fn add(&self, child: &std::process::Child) -> bool {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: both handles are open for as long as this call.
            unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) != 0 }
        }

        /// Ends everything in the job: false when it could not.
        pub fn stop(&self) -> bool {
            // SAFETY: the job's handle is open until it is dropped.
            unsafe { TerminateJobObject(self.0, 1) != 0 }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: closed once, here.
            unsafe { CloseHandle(self.0) };
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The system's file pickers
// ---------------------------------------------------------------------------------------------

/// Opens the folder `file` is in, with the file chosen where the system can.
fn show_file(file: &Path) {
    #[cfg(windows)]
    let shown = {
        use std::os::windows::process::CommandExt;
        Command::new("explorer").raw_arg(format!("/select,\"{}\"", file.display())).spawn()
    };
    #[cfg(target_os = "macos")]
    let shown = Command::new("open").arg("-R").arg(file).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let shown = Command::new("xdg-open").arg(file.parent().unwrap_or(file)).spawn();
    let _ = shown;
}

#[cfg(any(windows, target_os = "macos"))]
fn pick_native(kind: Pick, start: Option<&Path>, frame: &eframe::Frame) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_parent(frame);
    if let Some(dir) = start.filter(|dir| dir.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    match kind {
        Pick::Image => dialog.set_title("Your disc image").add_filter("Disc images", setup::IMAGE_EXTENSIONS).add_filter("All files", &["*"]).pick_file(),
        Pick::GameFolder => dialog.set_title("Your extracted game folder").pick_folder(),
        Pick::Key => dialog.set_title("The Wii common key").pick_file(),
        Pick::Folder => dialog.set_title("Where Cosmic Co-op goes").pick_folder(),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn linux_picker_found() -> bool {
    let path = std::env::var_os("PATH");
    portal_picks_files() || ["zenity", "kdialog"].iter().any(|name| build::find_on_path(name, path.as_deref()).is_some())
}

/// Whether the desktop's portal (xdg-desktop-portal) is installed with a part that picks files,
/// which not every desktop's has: Hyprland's, for one, leaves it to GTK's beside it.
#[cfg(not(any(windows, target_os = "macos")))]
fn portal_picks_files() -> bool {
    let dirs = std::env::var_os("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let dirs: Vec<PathBuf> = std::env::split_paths(&dirs).chain([PathBuf::from("/usr/share")]).collect();
    portal_in(&dirs)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn portal_in(dirs: &[PathBuf]) -> bool {
    let service = dirs.iter().any(|dir| dir.join("dbus-1/services/org.freedesktop.portal.Desktop.service").is_file());
    let parts = dirs.iter().filter_map(|dir| std::fs::read_dir(dir.join("xdg-desktop-portal/portals")).ok()).flatten().flatten();
    service && parts.into_iter().any(|part| std::fs::read_to_string(part.path()).is_ok_and(|text| text.contains("org.freedesktop.impl.portal.FileChooser")))
}

/// The desktop's file picker: its portal's, else GNOME's zenity, else KDE's kdialog.
#[cfg(not(any(windows, target_os = "macos")))]
fn pick_linux(kind: Pick, start: Option<&Path>) -> Option<PathBuf> {
    let path = std::env::var_os("PATH");
    let start = start.filter(|dir| dir.is_dir()).map(Path::to_path_buf).or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("/"));
    let folder = matches!(kind, Pick::GameFolder | Pick::Folder);
    let title = match kind {
        Pick::Image => "Your disc image",
        Pick::GameFolder => "Your extracted game folder",
        Pick::Key => "The Wii common key",
        Pick::Folder => "Where Cosmic Co-op goes",
    };
    if portal_picks_files() {
        let mut dialog = rfd::FileDialog::new().set_title(title).set_directory(&start);
        if kind == Pick::Image {
            let both: Vec<String> = setup::IMAGE_EXTENSIONS.iter().flat_map(|e| [e.to_string(), e.to_ascii_uppercase()]).collect();
            dialog = dialog.add_filter("Disc images", &both).add_filter("All files", &["*"]);
        }
        return if folder { dialog.pick_folder() } else { dialog.pick_file() };
    }
    let patterns: Vec<String> = setup::IMAGE_EXTENSIONS.iter().flat_map(|e| [format!("*.{e}"), format!("*.{}", e.to_ascii_uppercase())]).collect();
    let mut command = if build::find_on_path("zenity", path.as_deref()).is_some() {
        let mut zenity = Command::new("zenity");
        zenity.args(["--file-selection", &format!("--title={title}")]);
        zenity.arg(format!("--filename={}/", start.display()));
        if folder {
            zenity.arg("--directory");
        }
        if kind == Pick::Image {
            zenity.arg(format!("--file-filter=Disc images | {}", patterns.join(" "))).arg("--file-filter=All files | *");
        }
        zenity
    } else {
        let mut kdialog = Command::new("kdialog");
        kdialog.args(["--title", title]);
        if folder {
            kdialog.arg("--getexistingdirectory").arg(&start);
        } else {
            kdialog.arg("--getopenfilename").arg(&start);
            if kind == Pick::Image {
                kdialog.arg(format!("{}|Disc images", patterns.join(" ")));
            }
        }
        kdialog
    };
    let out = command.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim_end_matches(['\n', '\r']).to_string();
    (out.status.success() && !text.is_empty()).then(|| PathBuf::from(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn the_portal_is_asked_only_where_a_part_of_it_picks_files() {
        let dir = std::env::temp_dir().join(format!("sb4-portal-{}", std::process::id()));
        let (services, parts) = (dir.join("dbus-1/services"), dir.join("xdg-desktop-portal/portals"));
        std::fs::create_dir_all(&services).unwrap();
        std::fs::create_dir_all(&parts).unwrap();
        let there = || portal_in(std::slice::from_ref(&dir));
        std::fs::write(services.join("org.freedesktop.portal.Desktop.service"), "").unwrap();
        std::fs::write(parts.join("hyprland.portal"), "[portal]\nInterfaces=org.freedesktop.impl.portal.Screenshot;\n").unwrap();
        assert!(!there());
        std::fs::write(parts.join("gtk.portal"), "[portal]\nInterfaces=org.freedesktop.impl.portal.FileChooser;\n").unwrap();
        assert!(there());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_star_is_a_picture() {
        let (rgba, width, height) = decode_png(STAR).expect("the star decodes");
        assert_eq!((width, height), (256, 256));
        assert_eq!(rgba.len(), 256 * 256 * 4);
    }

    #[test]
    fn progress_follows_what_setup_prints() {
        let mut progress = Progress::default();
        progress.line("Folder: /home/a/Cosmic Co-op");
        assert_eq!(progress.root.as_deref(), Some(Path::new("/home/a/Cosmic Co-op")));
        progress.line("== The game's files");
        assert_eq!(progress.stage, "Getting the game's files ready");
        progress.line("  50%");
        assert!((progress.shown() - (0.14 + 0.11 * 0.5)).abs() < 1e-4);
        progress.line("== Building");
        progress.line("==> [1/5] Recompiling the game's code (game/code)");
        progress.line("==> [2/5] Building the launcher and the game (target/release, game/target/release)");
        assert_eq!(progress.stage, "Building the launcher and the game");
        assert!(progress.shown() >= 0.30 && progress.shown() < 0.92);
        // A part fills as time goes, never past its end.
        progress.began = Some(Instant::now() - Duration::from_secs(100_000));
        assert!((progress.shown() - 0.92).abs() < 1e-3);
        // A stage never takes the bar back.
        progress.line("== Cosmic Co-op's source");
        assert!(progress.shown() > 0.9);
        progress.line("error: the build failed");
        assert_eq!(progress.error.as_deref(), Some("the build failed"));
        // What follows it, indented, is part of it: what the compiler said.
        progress.line("  error: linker `cc` not found");
        assert_eq!(progress.error.as_deref(), Some("the build failed\nerror: linker `cc` not found"));
        assert!(!progress.log.iter().any(|line| line.ends_with('%')));
    }

    #[test]
    fn a_long_log_keeps_its_start_and_its_end() {
        let mut progress = Progress::new(false);
        let total = LOG_LINES * 2 + 7;
        for n in 0..total {
            progress.line(&format!("line {n}"));
        }
        assert!(progress.log.len() <= LOG_LINES);
        assert_eq!(progress.log[0], "line 0");
        assert_eq!(progress.log[LOG_START - 1], format!("line {}", LOG_START - 1));
        assert_eq!(progress.log.last().unwrap(), &format!("line {}", total - 1));
        // Every line is either kept or counted as left out, once.
        let kept = progress.log.len() - 1;
        assert_eq!(kept + progress.left_out, total);
        assert_eq!(progress.log[LOG_START], format!("... {} lines left out ...", progress.left_out));
        let first_after = format!("line {}", LOG_START + progress.left_out);
        assert_eq!(progress.log[LOG_START + 1], first_after);
    }

    /// The window with nothing chosen, and the context it is drawn in: no screen is needed.
    fn window() -> (egui::Context, Setup) {
        let ctx = egui::Context::default();
        let setup = Setup::blank(&ctx, &[255; 4], 1, 1);
        (ctx, setup)
    }

    /// The page as a window of `size` lays it out. It is drawn three times, as a window that
    /// stays open is: what scrolls is measured on one frame and used on the next.
    fn drawn(setup: &mut Setup, ctx: &egui::Context, size: [f32; 2]) -> Laid {
        let mut laid = Laid::NONE;
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())), ..Default::default() };
            let _ = ctx.run(input, |ctx| laid = setup.draw(ctx).0);
        }
        laid
    }

    /// The first page with all it can say at once: a game with its key asked for, a second copy
    /// to choose from, a path being typed, every install and every note a Linux system can have
    /// (no C compiler, no SDL, no Vulkan loader, no Rust, on a system that boots from an image).
    fn fullest(setup: &mut Setup) {
        let root = PathBuf::from("/var/home/someone/A folder with a long name/and another inside it/Cosmic Co-op");
        setup.folder = root.parent().unwrap().to_path_buf();
        setup.root = Ok((root, true));
        setup.game = Some(PathBuf::from("/var/home/someone/Downloads/Super Mario Galaxy 2 (USA) (En,Fr,Es).iso"));
        setup.game_region = Some(Region::NorthAmerica);
        setup.games = vec![(setup.game.clone().unwrap(), Region::NorthAmerica), (PathBuf::from("/var/home/someone/Desktop/another copy.rvz"), Region::Europe)];
        // The folder holds another version's files already: the line that says it is changed.
        setup.have_game = true;
        setup.here = vec![Region::Japan];
        setup.in_use = Some(Region::Japan);
        setup.game_state = GameState::Ready;
        setup.key = KeyState::Needed;
        setup.typing = Some((Pick::Key, String::new()));
        setup.space = Some((12.4, Some(10.2)));
        setup.wanted.hd = true;
        setup.phone = Some(true);
        setup.old_saves = 2;
        let list = [
            "the system's package for the Vulkan loader and SDL 3 (with your password)",
            "a C toolchain, Zig (about 54 MB, no password)",
            "SDL 3 (under 1 MB, no password)",
            "Rust (about 1 GB)",
        ];
        let notes = [
            "This system's files are read-only (it boots from an image), so nothing is installed into the system: what building needs is downloaded into Cosmic Co-op's own folder, and no password is asked.",
            "No C compiler that works (cc could not be started: No such file or directory (os error 2)). Cosmic Co-op downloads its own, Zig 0.15.2 from ziglang.org (about 54 MB, 0.5 GB on the drive), into its folder: no password is needed.",
            "SDL 3 is not installed (3.2 or newer is needed). Cosmic Co-op takes Debian's build of it (under 1 MB), unpacks it beside the programs, and needs no password.",
            "The Vulkan loader (libvulkan.so.1) is not installed, and cannot be installed from here. Building does not need it, but the game does not start without it: install it with your system's packages (docs/BUILDING.md, \"Building on Linux\").",
        ];
        setup.installs = Some(Ok(Needs { list: list.iter().map(|what| (what.to_string(), false, 0.5)).collect(), notes: notes.iter().map(|note| note.to_string()).collect() }));
    }

    /// The buttons have their room at the window's bottom and the rest ends over them.
    fn buttons_have_their_room(laid: Laid, size: [f32; 2], least: f32) {
        assert!(laid.bottom.height() >= least, "the buttons' room is {} tall", laid.bottom.height());
        assert!(laid.bottom.max.y <= size[1] - EDGE + 0.5, "the buttons end at {} in a window {} tall", laid.bottom.max.y, size[1]);
        assert!(laid.bottom.min.x >= EDGE - 0.5 && laid.bottom.max.x <= size[0] - EDGE + 0.5, "the buttons span {}..{} in a window {} wide", laid.bottom.min.x, laid.bottom.max.x, size[0]);
        assert!(laid.rest.max.y <= laid.bottom.min.y, "the rest reaches {} and the buttons start at {}", laid.rest.max.y, laid.bottom.min.y);
        assert!(laid.rest.min.y >= EDGE - 0.5 && laid.rest.height() > 0.0);
    }

    #[test]
    fn a_copy_of_the_version_in_the_folder_needs_no_key_and_can_be_let_go_of() {
        let (_, mut setup) = window();
        fullest(&mut setup);
        assert_eq!(setup.not_ready().as_deref(), Some("Choose the Wii common key first."), "another version's files are there");
        setup.here = vec![Region::NorthAmerica];
        assert_eq!(setup.not_ready(), None, "nothing is read from the copy");
        setup.use_folders_game();
        assert!(setup.game.is_none() && setup.not_ready().is_none());
    }

    #[test]
    fn a_copy_nobody_chose_makes_way_for_the_game_in_the_folder() {
        let root = std::env::temp_dir().join(format!("sb4-found-{}", std::process::id()));
        let (empty, full) = (root.join("empty"), root.join("full"));
        std::fs::create_dir_all(&empty).unwrap();
        let game = full.join("FaceShip").join("extracted").join("sys");
        std::fs::create_dir_all(&game).unwrap();
        let (_, mut setup) = window();
        let found = root.join("a copy.iso");
        setup.games = vec![(found.clone(), Region::Europe)];
        setup.set_folder(empty.clone());
        assert_eq!((setup.game.as_ref(), setup.found_itself), (Some(&found), true));
        setup.have_game = true;
        setup.here = vec![Region::NorthAmerica];
        // (As `set_folder` does for a folder that has the game.)
        setup.use_folders_game();
        assert!(setup.game.is_none() && !setup.found_itself);
        // One the player chose stays chosen, whatever folder comes after it.
        setup.set_game(found.clone());
        setup.set_folder(empty);
        assert_eq!((setup.game.as_ref(), setup.found_itself), (Some(&found), false));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nothing_is_drawn_over_install_however_much_the_page_says() {
        // The page a player on Bazzite saw drawn over itself: more lines than the window has room
        // for. They scroll, in their own room, and Install keeps its own, at every size.
        for size in [SIZE, LEAST, [SIZE[0], LEAST[1]], [900.0, 1000.0]] {
            let (ctx, mut setup) = window();
            fullest(&mut setup);
            let laid = drawn(&mut setup, &ctx, size);
            buttons_have_their_room(laid, size, 40.0);
        }
        // At the size it opens at, that page is taller than the window: it says by how much, and
        // a window made taller by that much shows all of it.
        let (ctx, mut setup) = window();
        fullest(&mut setup);
        let over = drawn(&mut setup, &ctx, SIZE).over;
        assert!(over > 40.0, "{over}");
        let taller = [SIZE[0], (SIZE[1] + over).ceil()];
        let (ctx, mut setup) = window();
        fullest(&mut setup);
        let laid = drawn(&mut setup, &ctx, taller);
        assert!(laid.over <= 0.5, "still {} over in a window {} tall", laid.over, taller[1]);
        buttons_have_their_room(laid, taller, 40.0);
    }

    #[test]
    fn the_window_has_its_own_look_whatever_the_systems_is() {
        // Where the system is set to a light look (Windows as it comes, macOS by day) the window
        // took the toolkit's light one: grey buttons, and dark words on its own dark blue.
        let (ctx, mut setup) = window();
        for system in [egui::Theme::Light, egui::Theme::Dark] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE.into())), system_theme: Some(system), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                setup.draw(ctx);
                let look = &ctx.style().visuals;
                assert_eq!(look.override_text_color, Some(TEXT), "{system:?}");
                assert_eq!(look.widgets.inactive.bg_fill, FIELD, "{system:?}");
                assert_eq!(look.panel_fill, NAVY, "{system:?}");
                assert_eq!(ctx.style().text_styles[&TextStyle::Body].size, 15.0, "{system:?}");
            });
        }
    }

    #[test]
    fn a_page_that_fits_does_not_scroll() {
        // Nothing chosen, nothing to install: the page as most players first see it.
        let (ctx, mut setup) = window();
        setup.folder = PathBuf::from("/home/someone/Cosmic Co-op");
        setup.root = Ok((setup.folder.clone(), true));
        setup.installs = Some(Ok(Needs { list: Vec::new(), notes: Vec::new() }));
        setup.space = Some((8.0, Some(200.0)));
        let laid = drawn(&mut setup, &ctx, SIZE);
        assert!(laid.over <= 0.5, "{}", laid.over);
        buttons_have_their_room(laid, SIZE, 40.0);
    }

    #[test]
    fn the_other_pages_keep_their_buttons_too() {
        // Setup stopped with a long message, the longest setup has: the page scrolls rather than
        // draw its buttons over it.
        let (ctx, mut setup) = window();
        let message = "The C++ build tools were not installed. ".repeat(24);
        setup.fail(message, None);
        let laid = drawn(&mut setup, &ctx, [SIZE[0], LEAST[1]]);
        buttons_have_their_room(laid, [SIZE[0], LEAST[1]], 36.0);
        assert!(laid.over > 0.0);
        // And a page that says it went well.
        let (ctx, mut setup) = window();
        setup.finished = Some(Finished { ok: true, message: String::new(), took: Duration::from_secs(700), root: None, note: Some("The game needs SDL 3.2 or newer.".repeat(6)), phone: None, log: Vec::new() });
        setup.page = Page::Done;
        let laid = drawn(&mut setup, &ctx, SIZE);
        buttons_have_their_room(laid, SIZE, 40.0);
        // And the one that says what to do with the phone's file.
        let (ctx, mut setup) = window();
        let mut progress = Progress::default();
        progress.line("Made: /home/a/Cosmic Co-op phone file/faceship-game-SB4E01-c2.zip (1.4 GB)");
        assert_eq!(progress.phone.as_deref(), Some(Path::new("/home/a/Cosmic Co-op phone file/faceship-game-SB4E01-c2.zip")));
        setup.finished = Some(Finished { ok: true, message: String::new(), took: Duration::ZERO, root: None, note: None, phone: progress.phone, log: Vec::new() });
        setup.page = Page::Done;
        buttons_have_their_room(drawn(&mut setup, &ctx, SIZE), SIZE, 40.0);
    }

    #[test]
    fn the_window_is_as_tall_as_its_page_where_the_screen_has_room() {
        // A screen 1080 tall leaves a window that opened in its middle 155 more: (1080 + 610) / 2 - 80 = 765.
        let fitted = |now: f32, over: f32, screen: f32, opening: bool| fitted_height(now, over, tallest(screen, None), opening);
        assert_eq!(tallest(1080.0, None), 765.0);
        assert_eq!(fitted(610.0, 100.0, 1080.0, false), 710.0);
        assert_eq!(fitted(610.0, 99.2, 1080.0, false), 710.0);
        assert_eq!(fitted(610.0, 400.0, 1080.0, false), 765.0);
        // A page that fits leaves the window as it is.
        assert_eq!(fitted(610.0, 0.0, 1080.0, false), 610.0);
        assert_eq!(fitted(610.0, -80.0, 1080.0, false), 610.0);
        // A Steam Deck's screen (800) has room for 15 more, and one 768 tall for none: there the page scrolls.
        assert_eq!(fitted(610.0, 100.0, 800.0, false), 625.0);
        assert_eq!(fitted(610.0, 100.0, 768.0, false), 610.0);
        // A window the player made taller is not made shorter, whatever the page needs.
        assert_eq!(fitted(900.0, 0.0, 1080.0, false), 900.0);
        assert_eq!(fitted(900.0, 50.0, 1080.0, false), 900.0);
        // A window that opened taller than its screen shows is made to fit it, once.
        assert_eq!(fitted(610.0, 0.0, 614.0, true), 532.0);
        assert_eq!(fitted(610.0, 120.0, 614.0, true), 532.0);
        assert_eq!(fitted(610.0, 0.0, 614.0, false), 610.0);
        // One a few points over is left alone, and no screen makes it smaller than the least.
        assert_eq!(fitted(610.0, 0.0, 768.0, true), 610.0);
        assert_eq!(fitted(610.0, 0.0, 300.0, true), LEAST[1]);
        // Where the desktop says where the window is: one still where it opened (its inside 266
        // down a screen 1080 tall) has the same room, and one moved down has what is left under
        // it, so that its buttons do not go below the screen.
        assert_eq!(tallest(1080.0, Some(266.0)), 765.0);
        assert_eq!(tallest(1080.0, Some(100.0)), 765.0);
        assert_eq!(tallest(1080.0, Some(400.0)), 632.0);
        assert_eq!(fitted_height(610.0, 200.0, tallest(1080.0, Some(400.0)), false), 632.0);
        assert_eq!(fitted_height(610.0, 200.0, tallest(1080.0, Some(700.0)), false), 610.0);
        // A window on another screen, whose place is not known, is treated as where it opened.
        assert_eq!(tallest(1080.0, Some(-900.0)), 765.0);
        assert_eq!(tallest(1080.0, Some(1500.0)), 765.0);
    }

    #[test]
    fn the_headings_of_the_questions_are_not_shown_as_work() {
        let mut progress = Progress::default();
        for heading in ["Where Cosmic Co-op goes", "Your game", "What building needs", "Optional parts"] {
            progress.line(&format!("== {heading}"));
            assert_eq!(progress.stage, "Checking your choices", "{heading}");
        }
    }

    #[test]
    fn times_and_messages_read_well() {
        // Too little room never reads as the same two numbers.
        assert_eq!(space_line(10.4, Some(10.2)), ("Needs about 11 GB of space, and only 10 GB is free where Cosmic Co-op goes.".to_string(), true));
        assert_eq!(space_line(8.0, Some(633.9)), ("Needs about 8 GB of space (633 GB free).".to_string(), false));
        assert_eq!(space_line(7.2, None), ("Needs about 8 GB of space.".to_string(), false));
        // Just enough is not shown as too little.
        assert_eq!(space_line(10.2, Some(10.3)), ("Needs about 10.2 GB of space (10.3 GB free).".to_string(), false));
        assert_eq!(space_line(10.0, Some(10.0)), ("Needs about 10 GB of space (10 GB free).".to_string(), false));
        assert!(time_line(true, true).contains("installed first") && time_line(true, false).contains("fast graphics card") && !time_line(false, false).contains("more"));
        assert_eq!(clock(Duration::from_secs(75)), "1:15");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
        assert_eq!(capital("the key"), "The key");
        assert_eq!(capital(""), "");
    }
}
