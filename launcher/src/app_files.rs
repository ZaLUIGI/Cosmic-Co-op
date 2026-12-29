//! The Game Files screen of a launcher that is an app's (Android), and what it asks the app for:
//! importing a game bundle, extracting the player's disc image, a graphics driver of their own, the
//! licences. There are no folders to choose there: everything has its place in the app's own.
//!
//! The app's answers take as long as the player does, so they are waited for on threads; what
//! arrives is taken in by [`State::tick_app`], each frame and on any screen.

use crate::extract::{Dest, Image, Job};
use crate::gamefiles::Check;
use crate::host::{Host, Import, Pick, Picked, Program};
use crate::state::{PROGRAM_NEEDED, Screen, State, version_words};
use crate::ui::widgets::{self, MenuItem};
use crate::ui::{Cx, NavInput, Sfx, color};
use egui::{Id, Rect, Ui, pos2, vec2};
use sb4_look::page::Popup;
use sb4_look::settings::{Layout, question};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// What came of asking the player for a file.
enum Answer {
    /// They backed out.
    Nothing,
    /// A disc image of the game, and whether it needs its key file.
    Disc(Image, bool),
    Key(PathBuf),
    Mod(PathBuf),
    /// A graphics driver is installed, and what it is called.
    Driver(String),
    /// It is no such file, or could not be read: the message's title and lines.
    Refused(&'static str, String),
}

/// What the app was asked for from the Game Files screen.
#[derive(Default)]
pub struct AppFiles {
    /// The player is picking a file, or it is being read.
    waiting: Option<Receiver<Answer>>,
    /// The import of a game bundle, as it was last told of.
    import: Option<Import>,
    asked_at: f64,
    /// A disc image that needs its key file, while the player is asked for that, and the button
    /// the keys are on.
    locked: Option<(Image, usize)>,
    /// The disc image the key file is being picked for.
    image: Option<Image>,
    /// The copy of the key file the extraction under way reads.
    key: Option<PathBuf>,
    /// The game failed and left a report: what the message says, the report, and the button the
    /// keys are on.
    failed: Option<(Vec<String>, PathBuf, usize)>,
    /// The name of the player's own graphics driver, and when it was last looked for.
    driver: Option<String>,
    driver_read: f64,
    /// The note on Qualcomm's driver before Play (`app_driver`), while it is up: the button the
    /// keys are on.
    pub(crate) driver_note: Option<usize>,
}

impl AppFiles {
    /// The menu must not move: a file is being picked, or a question is up.
    pub fn busy(&self) -> bool {
        self.waiting.is_some() || self.locked.is_some() || self.failed.is_some() || self.driver_note.is_some()
    }

    /// Whether a file is being picked, or read once it is.
    pub fn picking(&self) -> bool {
        self.waiting.is_some()
    }

    /// A game bundle is being imported.
    pub fn importing(&self) -> bool {
        self.import.is_some()
    }

    /// The extraction that read it has ended: the copy of the key file goes.
    pub fn forget_picked(&mut self) {
        if let Some(key) = self.key.take() {
            let _ = std::fs::remove_file(key);
        }
    }
}

#[cfg(test)]
impl AppFiles {
    /// Puts the screen where its import is at `import`.
    pub(crate) fn pretend_import(&mut self, import: Import) {
        self.import = Some(import);
        // (Never asked about.)
        self.asked_at = f64::INFINITY;
    }

    pub(crate) fn pretend_locked(&mut self, image: Image) {
        self.locked = Some((image, 0));
    }

    pub(crate) fn failure(&self) -> Option<&[String]> {
        self.failed.as_ref().map(|(lines, ..)| lines.as_slice())
    }
}

/// What a driver package says of itself (`meta.json`, as AdrenoTools packages have it).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriverMeta {
    name: String,
    library_name: String,
}

/// The driver package in `folder`, if it is one: its name.
pub(crate) fn driver_in(folder: &Path) -> Result<String, String> {
    let text = std::fs::read(folder.join("meta.json")).map_err(|_| "It has no meta.json: a graphics driver for this app is a package made for AdrenoTools.".to_string())?;
    let meta: DriverMeta = serde_json::from_slice(&text).map_err(|e| format!("Its meta.json can't be read: {e}"))?;
    let plain = !meta.library_name.is_empty() && !meta.library_name.contains(['/', '\\']) && meta.library_name != "..";
    if !plain || !folder.join(&meta.library_name).is_file() {
        return Err("The library its meta.json names is not in it.".into());
    }
    let name: String = meta.name.trim().chars().take(60).collect();
    Ok(if name.is_empty() { meta.library_name } else { name })
}

/// Unpacks the driver package `package` to be the one in `folder`, in the place of any there.
fn install_driver(package: &Path, folder: &Path) -> Result<String, String> {
    let making = folder.with_file_name(".driver-import");
    let _ = std::fs::remove_dir_all(&making);
    std::fs::create_dir_all(&making).map_err(|e| format!("{}: {e}", making.display()))?;
    let done = crate::mod_install::unpack_zip_to(package, &making).and_then(|()| driver_in(&making)).and_then(|name| {
        crate::extract::put_in_place(&making, folder, true).map_err(|e| format!("{}: {e}", folder.display()))?;
        Ok(name)
    });
    let _ = std::fs::remove_dir_all(&making);
    done
}

/// Reads the disc image that was picked: what it is, and whether it needs its key file.
pub(crate) fn read_picked_image(picked: Picked) -> Result<(Image, bool), String> {
    let image = match picked {
        Picked::At(path) => Image::At(path),
        Picked::Open(file, name) => Image::Open(std::sync::Arc::new(file), name),
    };
    // Any of the versions of the game is good: the check says which this is, or why not.
    if let Check::Bad(why) = image.check() {
        return Err(why);
    }
    let locked = crate::extract::needs_key(&image)?;
    Ok((image, locked))
}

fn driver_list() -> Id {
    Id::new("app_driver_list")
}

/// The lines of the menu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    Bundle,
    Disc,
    Reload,
    ImportSave,
    SaveOptions,
    Driver,
    Licences,
    Back,
}

const LINES: [Line; 8] = [Line::Bundle, Line::Disc, Line::Reload, Line::ImportSave, Line::SaveOptions, Line::Driver, Line::Licences, Line::Back];

impl State {
    /// Why no file of the game can be changed now, if so.
    fn files_held(&self) -> Option<&'static str> {
        if self.app.importing() {
            Some("A game bundle is being imported.")
        } else if self.extraction.is_some() {
            Some("The game is being extracted.")
        } else if self.game_running || self.game_process_up() {
            Some("Close the game first: it reads its files while it runs.")
        } else {
            None
        }
    }

    /// Asks the player for a file on a thread, which also reads what it takes to say what it is.
    fn ask_app(&mut self, ask: impl FnOnce() -> Answer + Send + 'static) {
        if self.app.waiting.is_some() {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(ask());
        });
        self.app.waiting = Some(rx);
    }

    /// Starts importing a game bundle, or stops the one being imported.
    fn import_or_stop(&mut self, host: &Host, now: f64) {
        if self.app.importing() {
            host.stop_import();
            return;
        }
        if let Some(why) = self.files_held() {
            self.show_toast(why, now);
            return;
        }
        host.start_import();
        self.app.import = Some(Import::Picking);
        self.app.asked_at = now;
    }

    /// Stops an import, and waits up to `patience` for it to have cleared away what it unpacked: for
    /// an app that is closed.
    pub(crate) fn stop_import_and_wait(&mut self, patience: std::time::Duration) {
        let Some(host) = self.host.clone().filter(|_| self.app.importing()) else { return };
        host.stop_import();
        let until = std::time::Instant::now() + patience;
        while matches!(host.import(), Import::Picking | Import::Running { .. }) && std::time::Instant::now() < until {
            std::thread::sleep(LOOK_EVERY);
        }
        self.app.import = None;
    }

    fn pick_disc(&mut self, host: &Host, now: f64) {
        if let Some(why) = self.files_held() {
            self.show_toast(why, now);
            return;
        }
        let host = host.clone();
        self.ask_app(move || match host.pick(Pick::DiscImage).map(|picked| picked.map(read_picked_image)) {
            Ok(None) => Answer::Nothing,
            Ok(Some(Ok((image, locked)))) => Answer::Disc(image, locked),
            Ok(Some(Err(why))) | Err(why) => Answer::Refused("This disc image can't be used", why),
        });
    }

    fn pick_key(&mut self, host: &Host, image: Image) {
        self.app.image = Some(image);
        let host = host.clone();
        self.ask_app(move || match host.pick(Pick::KeyFile) {
            Ok(Some(Picked::At(key))) => match crate::gamefiles::check_common_key(Some(&key)) {
                Check::Bad(why) => {
                    let _ = std::fs::remove_file(key);
                    Answer::Refused("This key file can't be used", why)
                }
                _ => Answer::Key(key),
            },
            Ok(_) => Answer::Nothing,
            Err(why) => Answer::Refused("This key file can't be used", why),
        });
    }

    /// Asks the player for a mod's archive, which is installed as one from GameBanana is.
    pub(crate) fn pick_mod(&mut self, host: &Host) {
        let host = host.clone();
        self.ask_app(move || match host.pick(Pick::ModArchive) {
            Ok(Some(Picked::At(archive))) => Answer::Mod(archive),
            Ok(_) => Answer::Nothing,
            Err(why) => Answer::Refused("This file can't be used", why),
        });
    }

    fn pick_driver(&mut self, host: &Host) {
        let host = host.clone();
        self.ask_app(move || match host.pick(Pick::Driver) {
            Ok(Some(Picked::At(package))) => {
                let done = install_driver(&package, &host.driver_folder());
                let _ = std::fs::remove_file(package);
                match done {
                    Ok(name) => Answer::Driver(name),
                    Err(why) => Answer::Refused("This graphics driver can't be used", why),
                }
            }
            Ok(_) => Answer::Nothing,
            Err(why) => Answer::Refused("This graphics driver can't be used", why),
        });
    }

    /// Extracts the game from `image` to be the app's game folder, in the place of the one there.
    fn extract_in_app(&mut self, host: &Host, image: Image, key: Option<PathBuf>, now: f64) {
        self.app.key = key.clone();
        self.extraction = Some(Job::start(image, key, Dest { folder: host.game_folder(), replace: true }));
        self.show_toast("Extracting the game from your disc image", now);
    }

    /// Takes in what the player picked and how the import of a game bundle does.
    pub fn tick_app(&mut self, now: f64) {
        let Some(host) = self.host.clone() else { return };
        let answer = match self.app.waiting.as_ref().map(Receiver::try_recv) {
            Some(Ok(answer)) => Some(answer),
            Some(Err(TryRecvError::Disconnected)) => Some(Answer::Nothing),
            Some(Err(TryRecvError::Empty)) | None => None,
        };
        if let Some(answer) = answer {
            self.app.waiting = None;
            let image = self.app.image.take();
            match answer {
                Answer::Nothing => {}
                Answer::Disc(image, true) => self.app.locked = Some((image, 0)),
                Answer::Disc(image, false) => self.extract_in_app(&host, image, None, now),
                Answer::Key(key) => {
                    if let Some(image) = image {
                        self.extract_in_app(&host, image, Some(key), now);
                    }
                }
                Answer::Mod(archive) => self.install_mod_file(archive),
                Answer::Driver(name) => {
                    self.settings.launcher.system_driver = false;
                    self.app.driver_read = f64::NEG_INFINITY;
                    self.show_toast(format!("The game draws with {name} from its next start."), now);
                }
                Answer::Refused(title, why) => self.show_modal(title, vec![why]),
            }
        }
        if self.app.import.is_some() && now - self.app.asked_at >= 0.2 {
            self.app.asked_at = now;
            match host.import() {
                state @ (Import::Picking | Import::Running { .. }) => self.app.import = Some(state),
                ended => {
                    self.app.import = None;
                    self.imported(ended, now);
                }
            }
        }
        if let Some((id, index)) = self.popup_result
            && id == driver_list()
        {
            self.popup_result = None;
            let own = self.app.driver.is_some();
            match index {
                0 => self.settings.launcher.system_driver = true,
                1 if own => self.settings.launcher.system_driver = false,
                _ => self.pick_driver(&host),
            }
        }
    }

    /// An import has ended.
    fn imported(&mut self, ended: Import, now: f64) {
        match ended {
            Import::Done { hd } => {
                self.adopt_checkout_game_folder();
                self.game_files_replaced();
                self.hd_changed();
                self.show_toast(if hd { "Your game is in place, with the HD texture pack." } else { "Your game is in place." }, now);
            }
            Import::ProgramDone => {
                self.refresh_checks();
                self.show_toast("The game program is in place.", now);
            }
            Import::Stopped => self.show_toast("The import was stopped: nothing was changed.", now),
            Import::Failed(why) => self.show_modal("The game bundle was not imported", vec![why]),
            _ => {}
        }
    }

    /// The game's folder has other files in it than before, in the same place.
    pub(crate) fn game_files_replaced(&mut self) {
        self.remember_game_folder();
        self.files_scan = None;
        self.refresh_checks();
        self.want_reload_look = true;
    }

    /// The game has failed: says so, offering to send on the report it left.
    pub(crate) fn game_failed(&mut self, lines: Vec<String>, report: Option<PathBuf>) {
        match report {
            Some(report) if self.host.is_some() => {
                self.popup = None;
                self.app.failed = Some((lines, report, 1));
            }
            _ => self.show_modal("The game stopped", lines),
        }
    }

    /// The questions of this screen, and the word that a file is being picked.
    pub(crate) fn draw_app_overlays(&mut self, ctx: &egui::Context, cx: &Cx) {
        let Some(host) = self.host.clone() else { return };
        let below = crate::app::below_title(ctx, cx);
        if self.app.driver_note.is_some() {
            self.draw_driver_note(ctx, cx, below);
        } else if let Some((_, focus)) = &mut self.app.locked {
            let lines = ["This disc image keeps the game encrypted. Choose its key file: 16 bytes, or the same written in 32 hex digits.".to_string()];
            let answer = question(ctx, cx, below, "app_key", "Key file needed", &lines, ["Choose Key File", "Cancel"], focus);
            if let Some(yes) = answer
                && let Some((image, _)) = self.app.locked.take()
                && yes
            {
                self.pick_key(&host, image);
            }
        } else if let Some((lines, _, focus)) = &mut self.app.failed {
            let answer = question(ctx, cx, below, "app_failed", "The game stopped", lines, ["Send the Report", "Close"], focus);
            if let Some(yes) = answer
                && let Some((_, report, _)) = self.app.failed.take()
                && yes
                && let Err(why) = host.share(&report)
            {
                self.show_modal("The report couldn't be sent on", vec![why]);
            }
        }
    }

    pub(crate) fn open_driver_list(&mut self, now: f64) {
        let mut items = vec!["The device's own".to_string()];
        items.extend(self.app.driver.clone());
        items.push("Choose a driver package...".into());
        let own = self.app.driver.is_some() && !self.settings.launcher.system_driver;
        let anchor = self.saves.anchor.unwrap_or(Rect::from_min_size(pos2(40.0, 100.0), vec2(400.0, 40.0)));
        self.popup = Some(Popup { id: driver_list(), anchor, items, selected: Some(usize::from(own)), cursor: usize::from(own), opened_at: now });
    }

    pub(crate) fn draw_app_files(&mut self, ui: &mut Ui, cx: &Cx, l: &Layout, nav: NavInput) {
        let Some(host) = self.host.clone() else { return };
        let now = cx.time;
        // The lists open over the window at the right.
        let anchor_width = (l.panel.width() - 80.0 * cx.s).max(200.0 * cx.s);
        self.saves.anchor = Some(Rect::from_min_size(l.panel.min + vec2(40.0 * cx.s, 96.0 * cx.s), vec2(anchor_width, 40.0 * cx.s)));
        self.poll_saves(now);
        if now - self.app.driver_read >= 2.0 || now < self.app.driver_read {
            self.app.driver_read = now;
            self.app.driver = driver_in(&host.driver_folder()).ok();
        }
        if nav.back {
            cx.sfx(Sfx::Back);
            self.go(Screen::Home, now);
            return;
        }
        let stoppable = !matches!(self.app.import, Some(Import::Running { step: crate::host::Step::Finishing | crate::host::Step::CleaningUp, .. }));
        let can_reload = self.checks.extracted_dir.is_usable() && !self.look_loading;
        let items: Vec<MenuItem> = LINES
            .iter()
            .map(|line| match line {
                Line::Bundle if self.app.importing() => MenuItem::new("Stop Importing").enabled(stoppable),
                Line::Bundle => MenuItem::new("Import Game Bundle").enabled(self.extraction.is_none()),
                Line::Disc => MenuItem::new("Extract Disc Image").enabled(self.extraction.is_none() && !self.app.importing()),
                Line::Reload => MenuItem::new("Reload Look").enabled(can_reload),
                Line::ImportSave => MenuItem::new("Import Save"),
                Line::SaveOptions => MenuItem::new("Save Options"),
                Line::Driver => MenuItem::new("Graphics Driver"),
                Line::Licences => MenuItem::new("Licenses"),
                Line::Back => MenuItem::new("Back").back(),
            })
            .collect();
        let picked = self.screen_menu(ui, cx, l, "app_files_menu", &items, nav);
        match picked.map(|i| LINES[i]) {
            Some(Line::Bundle) => self.import_or_stop(&host, now),
            Some(Line::Disc) => self.pick_disc(&host, now),
            Some(Line::Reload) => self.want_reload_look = true,
            Some(Line::ImportSave) => self.open_import_list(now),
            Some(Line::SaveOptions) => self.open_options_list(now),
            Some(Line::Driver) => self.open_driver_list(now),
            Some(Line::Licences) => host.show_licences(&cx.theme.say("Licenses")),
            Some(Line::Back) => self.go(Screen::Home, now),
            None => {}
        }
        // On the save's own menu items the save comes first in the window (see `draw_files`).
        let save_first = LINES.get(*self.cursor()).is_some_and(|line| matches!(line, Line::ImportSave | Line::SaveOptions));

        let s = cx.s;
        widgets::panel(ui, cx, l.panel);
        widgets::panel_title(ui, cx, l.panel, "Game Files");
        let inner = Rect::from_min_max(
            l.panel.min + vec2(12.0 * s, (widgets::BAND_TOP + 10.0) * s),
            l.panel.max - vec2(24.0 * s, (widgets::BAND_BOTTOM + 8.0) * s),
        );
        self.scrolled_rows(ui, cx, inner, "app_files_panel", NavInput::default(), |state, ui, rows| {
            if save_first {
                state.save_data_section(ui, cx, rows);
                rows.space(12.0);
            }
            rows.heading(ui, cx, "Your game");
            if let Some(import) = state.app.import.as_ref().map(Import::said).filter(|said| !said.is_empty()) {
                rows.note(ui, cx, &import, color::ACCENT);
            } else if let Some(job) = &state.extraction {
                let (done, total) = job.progress();
                let text = if total == 0 {
                    "Extracting the game from your disc image...".to_string()
                } else {
                    format!("Extracting the game from your disc image: {done} of {total} files")
                };
                rows.note(ui, cx, &text, color::ACCENT);
            } else {
                let check = match &state.checks.extracted_dir {
                    Check::Empty => Check::Warn("Your game files are not here yet".into()),
                    check => check.clone(),
                };
                rows.status(ui, cx, &check);
            }
            rows.note(
                ui,
                cx,
                "A game bundle is made on your computer from your own disc. It brings the game files, the game program and the HD texture pack. Your disc image has the game files only.",
                color::DIM,
            );
            rows.space(8.0);
            rows.heading(ui, cx, "Game program");
            let check = match (&state.program, state.version_mismatch()) {
                (Some(Program::Ready(_)), Some((files, program))) => Check::Warn(version_words(files, program)),
                (Some(Program::Ready(_)), None) => Check::Good("Ready to play".into()),
                (Some(Program::Unusable(why)), _) => Check::Bad((*why).into()),
                _ => Check::Warn(PROGRAM_NEEDED.into()),
            };
            rows.status(ui, cx, &check);
            rows.space(8.0);
            rows.heading(ui, cx, "HD textures");
            let check = match &state.hd_pack {
                Some(_) => Check::Good("The HD texture pack is here".into()),
                None => Check::Note("Not here: a game bundle brings them, if they were built on your computer".into()),
            };
            rows.status(ui, cx, &check);
            rows.space(8.0);
            rows.heading(ui, cx, "Graphics driver");
            let driver = state.app.driver.clone().filter(|_| !state.settings.launcher.system_driver);
            rows.note(ui, cx, driver.as_deref().unwrap_or("The device's own"), color::DIM);
            if !save_first {
                rows.space(12.0);
                state.save_data_section(ui, cx, rows);
            }
            rows.space(8.0);
            rows.heading(ui, cx, "Read from your game");
            for note in &cx.theme.notes {
                rows.note(ui, cx, &format!("  {note}"), color::FAINT);
            }
            rows.note(ui, cx, &format!("The app's folder: {}", host.home().display()), color::FAINT);
        });
    }
}

/// The first start of an app that has no game yet, before the launcher can draw anything: the
/// system's own boxes ask the player for a game bundle or their disc image, and show how it does.
/// False where they closed the app instead.
pub(crate) fn ask_for_game(state: &mut State, host: &Host, problem: Option<&str>) -> bool {
    let language = state.settings.play.language;
    let say = move |text: &str| sb4_look::words::say_in(language, text);
    const ABOUT: &str = "This app plays your own copy of the game, and draws everything on screen from its files.\n\nGame bundle: made on your computer from your own disc. It brings the game files, the game program and the HD texture pack.\nDisc image: the game files only. The game program still has to come in a game bundle.";
    let about = match problem {
        Some(problem) => format!("{}\n\n{}", say(problem), say(ABOUT)),
        None => say(ABOUT),
    };
    let choice = host.ask(crate::app::WINDOW_TITLE, &about, &[&say("Game bundle"), &say("Disc image"), &say("Close")]);
    let done = match choice {
        Some(0) => import_at_start(host, &say),
        Some(1) => extract_at_start(host, &say),
        _ => return false,
    };
    host.progress_ended();
    match done {
        Ok(true) => state.files_scan = None,
        Ok(false) => {}
        Err(why) => {
            host.ask(&say("Something went wrong"), &say(&why), &[&say("OK")]);
        }
    }
    true
}

/// How often the first start looks at how something does.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_millis(150);

fn import_at_start(host: &Host, say: &dyn Fn(&str) -> String) -> Result<bool, String> {
    host.start_import();
    loop {
        match host.import() {
            Import::Picking => {}
            state @ Import::Running { done, total, .. } => {
                if !host.progress(&say(&state.said()), done, total, &say("Stop")) {
                    host.stop_import();
                }
            }
            Import::Done { .. } | Import::ProgramDone => return Ok(true),
            Import::Failed(why) => return Err(why),
            Import::Idle | Import::Stopped => return Ok(false),
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

fn extract_at_start(host: &Host, say: &dyn Fn(&str) -> String) -> Result<bool, String> {
    let Some(picked) = host.pick(Pick::DiscImage)? else { return Ok(false) };
    host.progress(&say("Reading your disc image..."), 0, 0, &say("Stop"));
    let (image, locked) = read_picked_image(picked)?;
    let key = if locked {
        host.progress_ended();
        let text = say("This disc image keeps the game encrypted. Choose its key file: 16 bytes, or the same written in 32 hex digits.");
        if host.ask(&say("Key file needed"), &text, &[&say("Choose Key File"), &say("Cancel")]) != Some(0) {
            return Ok(false);
        }
        match host.pick(Pick::KeyFile)? {
            Some(Picked::At(key)) => Some(key),
            _ => return Ok(false),
        }
    } else {
        None
    };
    let mut stopped = false;
    let mut told = std::time::Instant::now() - LOOK_EVERY;
    let done = crate::extract::run(&image, key.as_deref(), &Dest { folder: host.game_folder(), replace: true }, |done, total| {
        // (Every file is told of, and there are thousands: the box is told now and then.)
        if told.elapsed() >= LOOK_EVERY {
            told = std::time::Instant::now();
            let text = format!("Extracting the game from your disc image: {done} of {total} files");
            stopped = !host.progress(&say(&text), done as u64, total as u64, &say("Stop"));
        }
        !stopped
    });
    if let Some(key) = key {
        let _ = std::fs::remove_file(key);
    }
    match done {
        Ok(_) => Ok(true),
        Err(_) if stopped => Ok(false),
        Err(why) => Err(why),
    }
}
