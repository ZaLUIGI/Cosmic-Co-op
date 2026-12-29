//! Keeping the launcher and the game up to date from the project's GitHub page.
//!
//! In a git checkout the launcher never talks to GitHub itself: it asks the git program, which
//! on the player's PC is signed in through its credential manager where it has to be, and
//! whatever git can reach it can reach. A copy the setup program made has the source and no git
//! history: there the launcher asks GitHub's releases, which are public, and installs a new one
//! with that release's own setup program. Either way an update means getting the new source
//! into this copy of the project and building it here with the project's own command, because
//! the game's program contains code made from the player's own disc and can never be part of a
//! release.
//!
//! - [`logic`]: the decisions, on text and files (which release is newest, whether something is
//!   new, what the build printed, programs moved aside), tested without a network.
//! - [`git`]: asking GitHub through git, and the refusals that protect anyone's work.
//! - [`copy`]: asking GitHub's releases, and the newer setup program fetched, checked and run.
//! - [`update`]: installing, step by step, with the way back, the lock and the saved state.
//! - [`screen`]: the Updates screen, the plate on Home and the questions asked over everything.
//!
//! Everything slow runs on a thread and talks to the window through a channel, as reading the
//! game's files does.

pub mod change;
pub mod copy;
pub mod git;
pub mod logic;
mod screen;
pub mod update;

use crate::state::State;
use git::{Checked, Found, Git, Installed, UpdateError};
use logic::{Follow, Progress};
use sb4_hd::choices::{Choices, Part, Wanted};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};
use update::{Back, BuildCommand, Done, Failure, Files, Plan, Saved};

/// Seconds between the update being ready and the launcher starting again by itself.
pub const RESTART_SECONDS: f64 = 5.0;

/// What the Updates screen has to say.
#[derive(Clone, Debug)]
pub enum Status {
    /// Not looked yet.
    Idle,
    Checking,
    /// GitHub was asked: up to date, nothing published, or something new.
    Checked(Checked),
    CheckFailed(UpdateError),
    Updating { progress: Progress, started: Instant },
    Done(Done),
    Failed(Failure),
    /// An update was broken off at the last close and can go on or go back.
    Interrupted(Saved),
    /// Going back from one that was broken off.
    GoingBack,
}

/// A message from a thread to the window.
enum Message {
    Installed(Result<Installed, UpdateError>),
    /// With which versions were asked about.
    Checked(Follow, Result<Checked, UpdateError>),
    Progress(Progress),
    Updated(Result<Done, Failure>),
    Undone(Result<(), UpdateError>),
}

/// The updating part of the launcher's state.
pub struct Updates {
    /// The folder this launcher runs from and updates, a checkout or a copy the setup program
    /// made, or why there is none (then updating is not offered).
    pub checkout: Result<PathBuf, UpdateError>,
    /// It is a copy the setup program made, with no git history: GitHub's releases are asked what
    /// is new, and the newer release's own setup program installs it (see [`copy`]).
    pub by_setup: bool,
    /// How the web is asked, which a test answers in its place.
    pub web: copy::Web,
    /// The release found is one this launcher installed already while staying the version it is
    /// (see [`copy::installed_before`]): offered, and not installed by itself.
    pub installed_before: bool,
    pub files: Files,
    pub status: Status,
    /// An update that is still on record as broken off after going on with it, or back from it,
    /// failed: the ways on and back stay offered beside what went wrong.
    left: Option<Saved>,
    /// [`Updates::wanted`] as the screen last asked for it, and when.
    wanted_shown: std::cell::Cell<Option<(Instant, Wanted)>>,
    /// The game's program being made for another version of the game.
    pub change: change::Change,
    pub installed: Option<Installed>,
    /// Why it could not be told what is installed.
    pub unread: Option<UpdateError>,
    /// What the player chose to have built and fetched (the HD texture pack, the kits), as the
    /// checkout keeps it; the build command reads the same file.
    pub choices: Choices,
    // An explicit HD request in the current Updates screen can override a
    // disabled graphics setting. A past build or interrupted pack cannot.
    hd_requested: bool,
    /// Why a choice could not be kept.
    pub choices_error: Option<String>,
    /// Whether this PC has an NVIDIA graphics card, found on a thread of its own (it asks
    /// Windows), which decides what DLSS is when it has not been chosen.
    nvidia: std::sync::Arc<std::sync::OnceLock<bool>>,
    /// The launcher's program as it was when it started, to start it again after an update.
    pub exe: PathBuf,
    channel: Option<Receiver<Message>>,
    // Requests the window makes of the next tick.
    pub want_check: bool,
    pub want_install: bool,
    pub want_undo: bool,
    pub want_restart: bool,
    /// When the launcher will start again by itself (the window's clock), if it is going to.
    pub restart_at: Option<f64>,
    /// The player stopped the restart: it waits to be asked for.
    pub restart_stopped: bool,
    /// Closing was asked for while an update runs: the question is up.
    pub ask_quit: bool,
    pub quit_confirmed: bool,
    /// The question's choice is Close Anyway rather than Keep Updating.
    pub quit_leave: bool,
    started: bool,
    /// For tests: the build commands to run instead of the project's own.
    pub commands_override: Option<Vec<BuildCommand>>,
}

impl Updates {
    pub fn new(settings_path: &Path) -> Updates {
        let exe = std::env::current_exe().unwrap_or_default();
        let (checkout, by_setup) = match git::own_folder(&exe) {
            Ok((dir, by_setup)) => (Ok(dir), by_setup),
            Err(error) => (Err(error), false),
        };
        // (The tests' own program is in the checkout they all run from, which is not theirs.)
        let files = match &checkout {
            Ok(dir) if !cfg!(test) => Files::of(settings_path, dir),
            _ => Files::beside(settings_path),
        };
        let status = match update::interrupted(&files) {
            Some(saved) => Status::Interrupted(saved),
            None => Status::Idle,
        };
        let choices = checkout.as_deref().map(Choices::read).unwrap_or_default();
        let nvidia = std::sync::Arc::new(std::sync::OnceLock::new());
        if choices.dlss.is_none() && checkout.is_ok() {
            let answer = nvidia.clone();
            std::thread::spawn(move || {
                let _ = answer.set(sb4_hd::choices::nvidia_card());
            });
        }
        Updates {
            checkout,
            by_setup,
            web: copy::Web::default(),
            installed_before: false,
            files,
            status,
            left: None,
            wanted_shown: Default::default(),
            hd_requested: false,
            change: Default::default(),
            // (A copy's version is the launcher's own: nothing to ask git.)
            installed: by_setup.then(copy::installed),
            unread: None,
            choices,
            choices_error: None,
            nvidia,
            exe,
            channel: None,
            want_check: false,
            want_install: false,
            want_undo: false,
            want_restart: false,
            restart_at: None,
            restart_stopped: false,
            ask_quit: false,
            quit_confirmed: false,
            quit_leave: false,
            started: false,
            commands_override: None,
        }
    }

    /// This copy can offer to update itself.
    pub fn can_update(&self) -> bool {
        self.checkout.is_ok()
    }

    /// What an update builds and fetches: what the player chose, and for the rest what is there
    /// already (a pack made or begun, a kit fetched) or the default.
    pub fn wanted(&self) -> Wanted {
        match &self.checkout {
            Ok(dir) => self.choices.wanted(dir, self.nvidia.get().copied().unwrap_or(false)),
            Err(_) => Wanted::default(),
        }
    }

    /// The same for the screen, which shows it in every picture: asked of the drive (the pack's
    /// list, the kits) once a second.
    pub fn wanted_shown(&self, enabled: bool) -> Wanted {
        let wanted = match self.wanted_shown.get() {
            Some((at, wanted)) if at.elapsed() < Duration::from_secs(1) => wanted,
            _ => {
                let wanted = self.wanted();
                self.wanted_shown.set(Some((Instant::now(), wanted)));
                wanted
            }
        };
        update_parts(self.choices, wanted, !self.hd_requested, enabled).1
    }

    /// The update that was broken off, and can be gone on with or back from.
    pub fn broken_off(&self) -> Option<&Saved> {
        match &self.status {
            Status::Interrupted(saved) => Some(saved),
            Status::Failed(_) => self.left.as_ref(),
            _ => None,
        }
    }

    /// Reads the choices again from the checkout, which `sb4 build` at a terminal may have changed.
    pub fn reread_choices(&mut self) {
        self.wanted_shown.set(None);
        if let Ok(dir) = &self.checkout {
            self.choices = Choices::read(dir);
        }
    }

    /// Turns a part of the build on or off, and keeps the choice in the checkout for the build
    /// command and the next update. Turning one off removes nothing that is built.
    pub fn toggle(&mut self, part: Part, hd_enabled: bool) {
        let Ok(dir) = self.checkout.clone() else { return };
        self.reread_choices();
        let mut chosen = self.choices;
        let next = !self.wanted_shown(hd_enabled).get(part);
        chosen.set(part, next);
        match chosen.write(&dir) {
            Ok(()) => {
                if part == Part::Hd {
                    self.hd_requested = next && !hd_enabled;
                }
                self.choices = chosen;
                self.choices_error = None;
                self.wanted_shown.set(None);
            }
            Err(e) => self.choices_error = Some(format!("Could not keep the choice in {}: {e}", Choices::path(&dir).display())),
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self.status, Status::Checking | Status::Updating { .. } | Status::GoingBack) || self.change.running()
    }

    /// The game's program is being built: by an update, or for another version of the game.
    pub fn building(&self) -> bool {
        self.updating() || self.change.running()
    }

    /// Why the HD texture pack is left alone now, when something builds the game's program.
    pub fn build_note(&self) -> Option<&'static str> {
        if self.updating() {
            Some("An update is being installed: it makes the HD texture pack itself, if it is on.")
        } else if self.change.running() {
            Some("The game is being built for another version: make the HD texture pack when that is done.")
        } else {
            None
        }
    }

    pub fn updating(&self) -> bool {
        matches!(self.status, Status::Updating { .. })
    }

    /// There is something new to install, or an update to go on with.
    pub fn available(&self) -> bool {
        match &self.status {
            Status::Checked(c) => matches!(c.found, Found::Release { .. } | Found::Change { .. }),
            _ => self.broken_off().is_some(),
        }
    }

    /// The new version's name, when there is one.
    pub fn new_version(&self) -> Option<String> {
        match &self.status {
            Status::Checked(Checked { found: Found::Release { release, .. }, .. }) => Some(release.tag.clone()),
            Status::Checked(Checked { found: Found::Change { commit, .. }, .. }) => Some(commit.chars().take(7).collect()),
            Status::Interrupted(saved) => Some(saved.label()),
            _ => None,
        }
    }

    /// One short line for the plate on Home: what is going on, when something is.
    pub fn home_line(&self, now: f64) -> Option<(bool, String)> {
        // A change of version is shown where an update is; one at a time, so only one has a line.
        if let Some(line) = self.change.home_line() {
            return Some(line);
        }
        let (problem, text) = match &self.status {
            Status::Updating { progress, .. } => (false, format!("Installing an update: step {} of {}", progress.step.max(1), progress.steps)),
            Status::Done(done) => match self.restart_at {
                Some(at) => (false, format!("Update {} installed: restarting in {} s", done.label, (at - now).ceil().max(0.0) as u32)),
                None => (false, format!("Update {} installed: restart the launcher", done.label)),
            },
            Status::Checked(_) if self.available() => (false, format!("Update {} is available", self.new_version()?)),
            Status::Interrupted(_) => (true, "An update was broken off".to_string()),
            Status::Failed(_) => (true, "The last update did not work".to_string()),
            _ => return None,
        };
        Some((problem, text))
    }

    /// Starts a thread whose messages come back through the channel.
    fn spawn(&mut self, work: impl FnOnce(std::sync::mpsc::Sender<Message>) + Send + 'static) {
        let (tx, rx) = channel();
        self.channel = Some(rx);
        std::thread::spawn(move || work(tx));
    }

    /// Reads which version is installed, on a thread.
    fn read_installed(&mut self) {
        let Ok(dir) = self.checkout.clone() else { return };
        if self.by_setup {
            (self.installed, self.unread) = (Some(copy::installed()), None);
            return;
        }
        // Shares the channel with nothing: its own, taken in by the same loop below once it is the only job.
        if self.channel.is_some() {
            return;
        }
        self.spawn(move |tx| {
            let _ = tx.send(Message::Installed(git::installed(&Git::new(&dir))));
        });
    }

    fn start_check(&mut self, settings: &sb4_settings::Settings) {
        let Ok(dir) = self.checkout.clone() else { return };
        if self.busy() {
            return;
        }
        let follow = settings.updates.follow;
        self.status = Status::Checking;
        if self.by_setup {
            // (Releases whichever is followed: a setup program is made for a release only.)
            let web = self.web;
            self.spawn(move |tx| {
                let _ = tx.send(Message::Installed(Ok(copy::installed())));
                let _ = tx.send(Message::Checked(follow, copy::check(&web)));
            });
            return;
        }
        self.spawn(move |tx| {
            let git = Git::new(&dir);
            // First what is installed, which is worth showing also when GitHub cannot be reached.
            let _ = tx.send(Message::Installed(git::installed(&git)));
            let _ = tx.send(Message::Checked(follow, git::check(&git, follow)));
        });
    }

    /// What the player's own game folder is, for the build: it is made from their files. The one
    /// that holds `files` and `sys`, whichever of the folders around it was chosen.
    fn extracted(settings: &sb4_settings::Settings) -> Result<PathBuf, UpdateError> {
        let refuse = |why: String| Err(UpdateError::Refused(why));
        let chosen = settings.game.extracted_dir.as_deref();
        let Some(game) = chosen.and_then(crate::gamefiles::GameDir::locate) else {
            return refuse("The update is built from your own game files, so choose your extracted game folder on the Game Files screen first.".into());
        };
        use crate::gamefiles::{Check, check_extracted_dir};
        match (check_extracted_dir(chosen), game.root()) {
            (Check::Bad(why) | Check::Warn(why), _) => refuse(format!("The update is built from your own game files. {why}")),
            (_, Some(dir)) => Ok(dir.to_path_buf()),
            (_, None) => refuse("The update is built from your own game files, and the chosen folder has no 'sys' folder. Extract the game again.".into()),
        }
    }

    /// The game's files that a copy the setup program made is built from: those the launcher plays
    /// from, or the copy's own folder of that same version where it has one (nothing is copied
    /// then, and no room asked for). None leaves the setup program to find them itself.
    fn game_for_copy(root: &Path, settings: &sb4_settings::Settings) -> Option<PathBuf> {
        use crate::gamefiles::GameDir;
        let chosen = Updates::extracted(settings).ok()?;
        let version = GameDir::locate(&chosen)?.region()?;
        let own = ["extracted".to_string(), format!("extracted-{}", version.game_id())].map(|name| root.join(name));
        let own = own.into_iter().find(|dir| GameDir::locate(dir).is_some_and(|game| game.root().is_some() && game.region() == Some(version)));
        Some(own.unwrap_or(chosen))
    }

    fn start_install(&mut self, settings: &sb4_settings::Settings, resume: Option<Saved>, settings_path: &Path, automatic: bool) {
        let Ok(dir) = self.checkout.clone() else { return };
        if self.busy() {
            return;
        }
        self.reread_choices();
        let (choices, wanted) = update_parts(self.choices, self.wanted(), automatic || !self.hd_requested, settings.graphics.hd_textures);
        let plan = if self.by_setup {
            Ok(Plan::for_copy(&dir, settings_path, &choices, &wanted, Updates::game_for_copy(&dir, settings).as_deref()))
        } else {
            Updates::extracted(settings).and_then(|extracted| Plan::for_checkout(&dir, settings.updates.follow, settings_path, &extracted, &choices, &wanted))
        };
        let plan = plan.map(|mut plan| {
            plan.resume = resume.clone();
            plan.files = self.files.clone();
            if let Some(commands) = &self.commands_override {
                plan.commands = commands.clone();
                plan.programs.clear();
            }
            plan
        });
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                self.failed(Failure { error, back: Back::NotNeeded });
                return;
            }
        };
        self.restart_at = None;
        self.restart_stopped = false;
        self.status = Status::Updating { progress: Progress::new(plan.no_hd), started: Instant::now() };
        let web = self.by_setup.then_some(self.web);
        self.spawn(move |tx| {
            let report_to = tx.clone();
            let mut report = |progress: &Progress| {
                let _ = report_to.send(Message::Progress(progress.clone()));
            };
            let result = match &web {
                Some(web) => copy::run_update(&plan, web, &mut report),
                None => update::run_update(&plan, &mut report),
            };
            let _ = tx.send(Message::Updated(result));
        });
    }

    fn start_undo(&mut self) {
        let (Ok(dir), Some(saved)) = (self.checkout.clone(), self.broken_off().cloned()) else { return };
        let plan = Plan {
            checkout: dir.clone(),
            follow: Follow::Releases,
            files: self.files.clone(),
            no_hd: true,
            commands: vec![],
            programs: vec![],
            in_use: logic::is_running,
            game: PathBuf::new(),
            running: |_| false,
            resume: None,
        };
        self.status = Status::GoingBack;
        let by_setup = self.by_setup;
        self.spawn(move |tx| {
            let undone = if by_setup { copy::go_back(&plan, &saved) } else { update::go_back_interrupted(&plan, &saved) };
            let _ = tx.send(Message::Undone(undone));
        });
    }

    /// Says what went wrong, with the ways on and back where an update is still on record.
    fn failed(&mut self, failure: Failure) {
        self.status = Status::Failed(failure);
        self.left = update::interrupted(&self.files);
    }

    /// Takes in what the threads have said; `follow` is which versions the player wants now.
    fn take_messages(&mut self, follow: Follow) {
        let Some(rx) = &self.channel else { return };
        loop {
            match rx.try_recv() {
                Ok(Message::Installed(Ok(installed))) => (self.installed, self.unread) = (Some(installed), None),
                Ok(Message::Installed(Err(error))) => {
                    if error.is_permanent() {
                        self.checkout = Err(error.clone());
                    }
                    self.unread = Some(error);
                }
                // The player has chosen to follow the other kind of version meanwhile: the answer
                // is not to the question they have now.
                // (Not in a copy the setup program made: it is offered releases whichever is followed.)
                Ok(Message::Checked(asked, _)) if asked != follow && !self.by_setup => {
                    self.status = Status::Idle;
                    self.want_check = true;
                }
                Ok(Message::Checked(_, Ok(checked))) => {
                    self.installed_before = match (&self.checkout, &checked.found) {
                        (Ok(copy), Found::Release { release, .. }) if self.by_setup => copy::installed_before(copy, &release.tag),
                        _ => false,
                    };
                    (self.installed, self.unread) = (Some(checked.installed.clone()), None);
                    self.status = Status::Checked(checked);
                }
                Ok(Message::Checked(_, Err(error))) => {
                    if error.is_permanent() {
                        self.checkout = Err(error.clone());
                    }
                    self.status = Status::CheckFailed(error);
                }
                Ok(Message::Progress(progress)) => {
                    if let Status::Updating { progress: shown, .. } = &mut self.status {
                        *shown = progress;
                    }
                }
                Ok(Message::Updated(Ok(done))) => self.status = Status::Done(done),
                Ok(Message::Updated(Err(failure))) => (self.status, self.left) = (Status::Failed(failure), update::interrupted(&self.files)),
                Ok(Message::Undone(Ok(()))) => {
                    self.status = Status::Idle;
                    // What is installed is another version again: read anew, once this thread is
                    // done with.
                    self.installed = None;
                    self.channel = None;
                    self.read_installed();
                    return;
                }
                Ok(Message::Undone(Err(error))) => {
                    (self.status, self.left) = (Status::Failed(Failure { error, back: Back::NotNeeded }), update::interrupted(&self.files));
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    // The thread ended without a final word (it panicked): say so instead of
                    // showing progress for ever.
                    if self.updating() {
                        self.failed(Failure { error: UpdateError::Other("The update stopped unexpectedly. See the log.".into()), back: Back::NotNeeded });
                    } else if matches!(self.status, Status::Checking) {
                        self.status = Status::CheckFailed(UpdateError::Other("The check stopped unexpectedly.".into()));
                    } else if matches!(self.status, Status::GoingBack) {
                        self.failed(Failure { error: UpdateError::Other("Going back stopped unexpectedly. See the log.".into()), back: Back::NotNeeded });
                    }
                    self.channel = None;
                    return;
                }
            }
        }
    }

    /// Whether the thread working now has finished (so another may start).
    fn idle(&self) -> bool {
        !self.busy()
    }

    /// The seconds an update has taken so far.
    pub fn elapsed(&self) -> Option<u64> {
        match &self.status {
            Status::Updating { started, .. } => Some(started.elapsed().as_secs()),
            _ => None,
        }
    }
}

/// An update should not spend hours making textures the player has
/// switched off. Pass --no-hd explicitly so setup cannot infer a build from a
/// partial pack. Only an explicit manual pack request can override this.
fn update_parts(mut choices: Choices, mut wanted: Wanted, skip_unrequested: bool, hd_enabled: bool) -> (Choices, Wanted) {
    if skip_unrequested && !hd_enabled {
        choices.hd = Some(false);
        wanted.hd = false;
    }
    (choices, wanted)
}

impl State {
    /// Looks after updating once a frame: takes in what the threads said, starts what was asked
    /// for (a check, an update, going back), checks by itself at the start and installs what it
    /// finds when it is allowed to, and counts down to starting the launcher again. `scripted`
    /// is a run that must not look at GitHub (a screenshot); `busy_input` is the player being in
    /// the middle of something.
    pub fn tick_updates(&mut self, now: f64, scripted: bool, busy_input: bool) {
        self.tick_change(now);
        // A pack being made or taken away holds the folders an update builds in and swaps.
        let pack_busy = self.hd.busy();
        let u = &mut self.updates;
        u.take_messages(self.settings.updates.follow);
        if !u.started && !scripted {
            u.started = true;
            u.read_installed();
            if self.settings.updates.check_at_start && u.can_update() && u.idle() && !matches!(u.status, Status::Interrupted(_)) {
                u.want_check = true;
            }
        }
        // An update that was broken off, or waits for its restart, is settled first: what a check
        // found would take its place.
        let settled = u.broken_off().is_none() && !matches!(u.status, Status::Done(_));
        if std::mem::take(&mut u.want_check) && u.idle() && u.can_update() && settled {
            u.start_check(&self.settings);
        }
        // A manual update follows the choices shown on the Updates screen.
        let automatic = !u.want_install;
        // Found something, and allowed to install it by itself.
        if self.settings.updates.install_by_itself && u.idle() && !pack_busy && matches!(&u.status, Status::Checked(_)) && u.available() && !scripted && (u.by_setup || self.settings.game.extracted_dir.is_some()) && !u.installed_before {
            u.want_install = true;
        }
        if pack_busy && u.want_install {
            u.want_install = false;
            self.show_toast("The HD texture pack is being made or removed. Update when it is done, or stop it first.", now);
        }
        let u = &mut self.updates;
        if std::mem::take(&mut u.want_install) && u.idle() && u.can_update() {
            let resume = u.broken_off().cloned();
            u.start_install(&self.settings, resume, &self.settings_path, automatic);
        }
        if std::mem::take(&mut u.want_undo) && u.idle() {
            u.start_undo();
        }

        // Done: start again by itself only when nothing is going on that the player would lose.
        let ready = matches!(u.status, Status::Done(_));
        let in_the_middle = busy_input
            || self.game_running
            || self.popup.is_some()
            || self.modal.is_some()
            || self.capture.is_some()
            || self.dialog.is_some()
            || self.saves.busy()
            || self.mods.busy()
            || self.extraction.is_some()
            || self.hd.busy()
            || self.updates.ask_quit;
        let u = &mut self.updates;
        if ready && self.settings.updates.install_by_itself && !u.restart_stopped && !scripted {
            match u.restart_at {
                None if !in_the_middle => u.restart_at = Some(now + RESTART_SECONDS),
                Some(_) if in_the_middle => u.restart_at = None,
                Some(at) if now >= at => {
                    u.restart_at = None;
                    u.want_restart = true;
                }
                _ => {}
            }
        } else {
            u.restart_at = None;
        }
    }

    /// Closing was asked for: while an update, an extraction or a mod's install runs, ask first. Returns whether
    /// to close now.
    pub fn may_quit(&mut self) -> bool {
        if self.would_ask_to_quit() {
            self.updates.ask_quit = true;
            return false;
        }
        true
    }

    /// Whether closing now would ask first ([`State::may_quit`]), without asking.
    pub fn would_ask_to_quit(&self) -> bool {
        (self.updates.building() || self.extraction.is_some() || self.app.importing() || self.mods.is_installing()) && !self.updates.quit_confirmed
    }
}

/// Shows a status for a screenshot, to see states that are hard to reach.
pub fn pretend(updates: &mut Updates, name: &str) -> bool {
    use logic::{Release, Version};
    let installed = Installed { commit: "0".repeat(40), short: "1a2b3c4".into(), date: "2026-12-10".into(), tag: Some("v1.0.0".into()), after: 0 };
    updates.installed = Some(installed.clone());
    let checked = |found| Status::Checked(Checked { installed: installed.clone(), found, when: SystemTime::now() - Duration::from_secs(190) });
    let release = Release { tag: "v1.1.0".into(), version: Version(1, 1, 0), commit: "f".repeat(40) };
    if !updates.can_update() && name != "notcheckout" {
        updates.checkout = Ok(PathBuf::from("."));
    }
    updates.by_setup = name == "copy";
    updates.status = match name {
        "uptodate" => checked(Found::UpToDate),
        "norelease" => checked(Found::NoRelease),
        "available" => checked(Found::Release {
            release,
            notes: ["Better water in the first galaxy", "", "- Fewer pops in the music", "- The launcher's menu remembers where you were", "- Several fixes to saving"].map(String::from).to_vec(),
        }),
        "changes" => checked(Found::Change {
            commit: "e".repeat(40),
            subjects: ["Fix the shadows near the star launchers", "Make the launcher remember its window", "Speed up loading the HD pack"].map(String::from).to_vec(),
            more: 5,
        }),
        "checking" => Status::Checking,
        "updating" => {
            let mut progress = Progress::new(false);
            progress.at(4, "Making the HD texture pack");
            progress.feed(&logic::BuildLine::News("[hd-pack] 1207/4380 textures".into()));
            progress.steps = 10;
            Status::Updating { progress, started: Instant::now() - Duration::from_secs(437) }
        }
        "done" => Status::Done(Done { from: "1a2b3c4".into(), to: "f".repeat(40), label: "v1.1.0".into(), seconds: 742, note: None }),
        "failed" => Status::Failed(Failure {
            error: UpdateError::Build { step: "Building the game".into(), last: "could not compile `sb4-game` (bin \"sb4-game\") due to 2 previous errors".into() },
            back: Back::Done,
        }),
        "offline" => Status::CheckFailed(UpdateError::NoNetwork),
        "signin" => Status::CheckFailed(UpdateError::NotSignedIn),
        "interrupted" => Status::Interrupted(Saved { from: "a".repeat(40), to: "f".repeat(40), tag: "v1.1.0".into(), built: true, asides: None }),
        "notcheckout" => {
            updates.checkout = Err(UpdateError::NotCheckout);
            Status::Idle
        }
        // A copy the setup program made, with a newer release out.
        "copy" => {
            updates.installed = Some(copy::installed());
            let notes = ["The first update with new features since 1.0. It brings:", "", "- all four versions of the game, each in its own languages;", "- mods, installed from the launcher."].map(String::from).to_vec();
            Status::Checked(Checked { installed: copy::installed(), found: Found::Release { release: Release { tag: "v9.0.0".into(), version: Version(9, 0, 0), commit: String::new() }, notes }, when: SystemTime::now() - Duration::from_secs(190) })
        }
        _ => return false,
    };
    true
}

/// `--check-updates` and `--install-update` on the command line: the same work as the screen, with
/// its progress printed, for scripts and for trying it without a window. Returns the exit code.
pub fn run_from_command_line(settings_path: &Path, install: bool) -> i32 {
    let settings = sb4_settings::Settings::load_or_default_from(settings_path);
    let exe = std::env::current_exe().unwrap_or_default();
    let (checkout, by_setup) = match git::own_folder(&exe) {
        Ok(found) => found,
        Err(error) => {
            println!("{}", error.plain());
            return 2;
        }
    };
    let web = copy::Web::default();
    let git = Git::new(&checkout);
    // (A copy the setup program made is offered releases, whichever is followed.)
    println!("Looking for updates ({})...", if by_setup { Follow::Releases.label() } else { settings.updates.follow.label() });
    let checked = match if by_setup { copy::check(&web) } else { git::check(&git, settings.updates.follow) } {
        Ok(checked) => checked,
        Err(error) => {
            println!("{}", error.plain());
            return 2;
        }
    };
    let now = checked.installed.version();
    if by_setup {
        println!("Installed: {now} (by the setup program, in {})", checkout.display());
    } else {
        println!("Installed: {now} ({} {}, {} change(s) after the release)", checked.installed.short, checked.installed.date, checked.installed.after);
    }
    match &checked.found {
        Found::UpToDate => {
            println!("Up to date.");
            return 0;
        }
        Found::NoRelease => {
            println!("No release has been published yet.");
            return 0;
        }
        Found::Release { release, notes } => {
            println!("New release: {}", release.tag);
            notes.iter().for_each(|line| println!("  {line}"));
        }
        Found::Change { commit, subjects, more } => {
            println!("New change: {}", &commit[..7.min(commit.len())]);
            subjects.iter().for_each(|line| println!("  {line}"));
            if *more > 0 {
                println!("  and {more} more");
            }
        }
    }
    if !install {
        return 0;
    }
    let choices = Choices::read(&checkout);
    let wanted = choices.wanted(&checkout, choices.dlss.is_none() && sb4_hd::choices::nvidia_card());
    let (choices, wanted) = update_parts(choices, wanted, true, settings.graphics.hd_textures);
    let plan = if by_setup {
        Ok(Plan::for_copy(&checkout, settings_path, &choices, &wanted, Updates::game_for_copy(&checkout, &settings).as_deref()))
    } else {
        Updates::extracted(&settings).and_then(|extracted| Plan::for_checkout(&checkout, settings.updates.follow, settings_path, &extracted, &choices, &wanted))
    };
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => {
            println!("{}", error.plain());
            return 2;
        }
    };
    let started = Instant::now();
    let mut shown = (0, String::new(), String::new());
    let mut report = |progress: &Progress| {
        let now = (progress.step, progress.what.clone(), progress.news.clone());
        if now != shown {
            if now.0 != shown.0 || now.1 != shown.1 {
                println!("[{}/{}] {} ({})", progress.step, progress.steps, progress.what, logic::duration_words(started.elapsed().as_secs()));
            }
            shown = now;
        }
    };
    let result = if by_setup { copy::run_update(&plan, &web, &mut report) } else { update::run_update(&plan, &mut report) };
    match result {
        Ok(done) => {
            println!("Updated to {} in {}. Restart the launcher.", done.label, logic::duration_words(done.seconds));
            done.note.iter().for_each(|note| println!("{note}"));
            0
        }
        Err(failure) => {
            println!("{}", failure.error.plain());
            match failure.back {
                Back::Done => println!("The old version is back and still works."),
                Back::NotNeeded => println!("Nothing was changed."),
                Back::Failed(why) => println!("Going back did not work by itself: {why}"),
            }
            println!("Log: {}", plan.files.log.display());
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use git::testing::*;

    fn updates_for(f: &Fixture) -> Updates {
        let mut u = Updates::new(&f.root.join("settings").join("settings.toml"));
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        u.checkout = Ok(f.clone.clone());
        u
    }

    /// Runs ticks until the work on the thread is over. It is given minutes, not a count of
    /// ticks: the work is git and a build script, which take as long as the machine lets them
    /// when the other tests of the workspace are running too.
    fn settle(state: &mut State, now: &mut f64) {
        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_secs(300) {
            *now += 0.05;
            state.tick_updates(*now, false, false);
            if !state.updates.busy() && !state.updates.want_install && !state.updates.want_check {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the update never finished: {:?}", state.updates.status);
    }

    fn state_for(f: &Fixture) -> State {
        let mut state = State::new(f.root.join("settings").join("settings.toml"));
        state.updates = updates_for(f);
        state
    }

    fn fake_command(dir: &Path, code: i32) -> BuildCommand {
        let script = dir.join(if cfg!(windows) { "fake.cmd" } else { "fake.sh" });
        let text = if cfg!(windows) {
            format!("@echo off\r\necho ==^> [1/1] Doing it\r\nexit /b {code}\r\n")
        } else {
            format!("echo '==> [1/1] Doing it'\nexit {code}\n")
        };
        std::fs::write(&script, text).unwrap();
        let (program, args): (&str, Vec<std::ffi::OsString>) = if cfg!(windows) { ("cmd", vec!["/C".into(), script.into_os_string()]) } else { ("sh", vec![script.into_os_string()]) };
        BuildCommand { program: program.into(), args, dir: dir.to_path_buf(), env: vec![], step: Some((3, "Building the build tool".into())) }
    }

    /// The game-shaped folder the update's build is made from.
    fn game_folder(f: &Fixture) -> PathBuf {
        let root = f.root.join("extracted");
        for folder in ["files/AudioRes", "files/LayoutData", "files/ObjectData", "files/StageData", "sys"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let mut boot = vec![0u8; 0x60];
        boot[..6].copy_from_slice(b"SB4E01");
        std::fs::write(root.join("sys/boot.bin"), boot).unwrap();
        for name in ["main.dol", "bi2.bin", "fst.bin"] {
            std::fs::write(root.join("sys").join(name), b"x").unwrap();
        }
        for name in ["tmd.bin", "ticket.bin"] {
            std::fs::write(root.join(name), b"x").unwrap();
        }
        root
    }

    #[test]
    fn the_build_is_given_the_folder_that_holds_the_game_whichever_was_chosen() {
        let f = Fixture::new("extracted");
        let game = game_folder(&f);
        let mut settings = sb4_settings::Settings::default();
        assert!(Updates::extracted(&settings).unwrap_err().plain().contains("choose your extracted game folder"));
        for chosen in [game.clone(), game.join("files")] {
            settings.game.extracted_dir = Some(chosen);
            assert_eq!(Updates::extracted(&settings).unwrap(), game);
        }
        std::fs::remove_file(game.join("sys/fst.bin")).unwrap();
        assert!(Updates::extracted(&settings).unwrap_err().plain().contains("sys/fst.bin missing"));
    }

    #[test]
    fn a_copy_is_built_from_the_version_the_launcher_plays() {
        let f = Fixture::new("copy-version");
        let game = game_folder(&f);
        let of = |dir: &Path, id: &str| {
            let mut boot = vec![0u8; 0x60];
            boot[..6].copy_from_slice(id.as_bytes());
            std::fs::write(dir.join("sys/boot.bin"), boot).unwrap();
        };
        let copy = f.root.join("copy");
        let mut settings = sb4_settings::Settings::default();
        // Nothing chosen: the setup program looks itself.
        assert_eq!(Updates::game_for_copy(&copy, &settings), None);
        // A folder of the player's own, of a version the copy has no files of.
        settings.game.extracted_dir = Some(game.clone());
        of(&game, "SB4P01");
        assert_eq!(Updates::game_for_copy(&copy, &settings), Some(game.clone()));
        let put = |name: &str, id: &str| {
            for folder in ["files/AudioRes", "files/LayoutData", "files/ObjectData", "sys"] {
                std::fs::create_dir_all(copy.join(name).join(folder)).unwrap();
            }
            of(&copy.join(name), id);
        };
        put("extracted", "SB4E01");
        assert_eq!(Updates::game_for_copy(&copy, &settings), Some(game));
        // The copy has them: nothing is to be copied.
        put("extracted-SB4P01", "SB4P01");
        assert_eq!(Updates::game_for_copy(&copy, &settings), Some(copy.join("extracted-SB4P01")));
    }

    #[test]
    fn a_broken_off_update_is_gone_back_from_once_and_checks_wait_for_it() {
        let f = Fixture::new("tick-back");
        f.tag("v1.0.0", "First");
        let first = git_in(&f.work, &["rev-parse", "HEAD"]);
        let second = f.commit("second", "two\n");
        f.tag("v1.1.0", "Second");
        f.push();
        git_in(&f.clone, &["pull", "--quiet", "--ff-only", "--tags"]);
        let mut state = state_for(&f);
        std::fs::write(&state.updates.files.state, format!("from = \"{first}\"\nto = \"{second}\"\ntag = \"v1.1.0\"\n")).unwrap();
        state.updates = updates_for(&f);
        assert!(matches!(state.updates.status, Status::Interrupted(_)));
        // Asking for a check does not make the way back go away.
        state.updates.want_check = true;
        state.tick_updates(0.0, true, false);
        assert!(matches!(state.updates.status, Status::Interrupted(_)));
        // Nor does going on with it, refused before it starts (no game files are chosen); and the
        // game is not changed for another version meanwhile, which going back would undo.
        state.updates.want_install = true;
        state.tick_updates(0.05, true, false);
        assert!(matches!(state.updates.status, Status::Failed(_)) && state.updates.broken_off().is_some(), "{:?}", state.updates.status);
        assert_eq!(state.change_refused().map(|(title, _)| title), Some("An update was broken off"));
        state.updates.want_undo = true;
        state.tick_updates(0.1, true, false);
        assert!(matches!(state.updates.status, Status::GoingBack) && state.updates.busy());
        // Pressed again: the first one goes on.
        state.updates.want_undo = true;
        state.updates.want_install = true;
        let mut now = 0.1;
        for _ in 0..2000 {
            now += 0.05;
            state.tick_updates(now, true, false);
            if state.updates.installed.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(state.updates.status, Status::Idle), "{:?}", state.updates.status);
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), first);
        assert_eq!(state.updates.installed.as_ref().unwrap().commit, first, "what is installed is read anew");
        state.updates.failed(Failure { error: UpdateError::NoNetwork, back: Back::NotNeeded });
        assert!(state.updates.broken_off().is_none(), "gone back from: no longer on record");
    }

    #[test]
    fn automatic_updates_skip_disabled_textures_even_with_a_partial_pack() {
        for hd in [Some(true), None] {
            let choices = Choices { hd, fsr: Some(true), ..Default::default() };
            let wanted = Wanted { hd: true, fsr: true, ..Default::default() };
            let (skip, building) = update_parts(choices, wanted, true, false);
            assert_eq!(skip.hd, Some(false));
            assert!(!building.hd && building.fsr);
            let plan = Plan::for_copy(Path::new("test"), Path::new("settings.toml"), &skip, &building, None);
            assert!(plan.no_hd && plan.commands[0].args.iter().any(|a| a == "--no-hd"));
            assert_eq!(update_parts(choices, wanted, false, false), (choices, wanted));
            assert_eq!(update_parts(choices, wanted, true, true), (choices, wanted));
        }
    }

    #[test]
    fn disabled_hd_requires_a_fresh_explicit_request_even_for_manual_updates() {
        let f = Fixture::new("hd-manual");
        let mut state = state_for(&f);
        let u = &mut state.updates;
        u.toggle(Part::Hd, false);
        assert!(u.wanted_shown(false).hd);
        assert!(!update_parts(u.choices, u.wanted(), true, false).1.hd);
        u.toggle(Part::Hd, false);
        assert!(!u.wanted_shown(false).hd);
        assert_eq!(update_parts(Choices::default(), Wanted::default(), true, false).0.hd, Some(false));
    }

    #[test]
    fn an_answer_about_the_other_kind_of_version_is_asked_for_again() {
        let f = Fixture::new("tick-follow");
        f.commit("second", "two\n");
        f.push();
        let mut state = state_for(&f);
        state.settings.updates.install_by_itself = false;
        state.settings.updates.follow = Follow::Releases;
        state.updates.want_check = true;
        let mut now = 0.0;
        state.tick_updates(now, true, false);
        assert!(matches!(state.updates.status, Status::Checking));
        // Changed while the check is under way. (Two checks, each a few runs of git: given a
        // minute, as a busy PC takes its time over them.)
        state.settings.updates.follow = Follow::Nightly;
        let waiting = std::time::Instant::now();
        while waiting.elapsed() < Duration::from_secs(60) {
            now += 0.05;
            state.tick_updates(now, true, false);
            if matches!(state.updates.status, Status::Checked(_)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(&state.updates.status, Status::Checked(c) if matches!(c.found, Found::Change { .. })), "{:?}", state.updates.status);
    }

    #[test]
    fn what_is_installed_is_shown_also_when_github_cannot_be_reached() {
        let f = Fixture::new("tick-offline");
        std::fs::remove_dir_all(&f.origin).unwrap();
        let mut state = state_for(&f);
        state.updates.want_check = true;
        let mut now = 0.0;
        settle(&mut state, &mut now);
        assert!(matches!(state.updates.status, Status::CheckFailed(_)), "{:?}", state.updates.status);
        assert!(state.updates.installed.is_some());
    }

    #[test]
    fn a_check_by_hand_finds_a_release_and_waits_to_be_asked_when_installing_by_itself_is_off() {
        let f = Fixture::new("tick-check");
        f.tag("v1.0.0", "First\n\n- a thing");
        f.commit("second", "two\n");
        f.tag("v1.1.0", "Second");
        f.push();
        let mut state = state_for(&f);
        state.settings.updates.install_by_itself = false;
        assert!(matches!(state.updates.status, Status::Idle));
        state.updates.want_check = true;
        let mut now = 0.0;
        state.tick_updates(now, false, false);
        assert!(matches!(state.updates.status, Status::Checking) && state.updates.busy());
        settle(&mut state, &mut now);
        assert!(state.updates.available());
        assert_eq!(state.updates.new_version().as_deref(), Some("v1.1.0"));
        assert_eq!(state.updates.home_line(now), Some((false, "Update v1.1.0 is available".into())));
        assert!(state.updates.installed.is_some());
        // Nothing was installed by itself.
        let before = git_in(&f.clone, &["rev-parse", "HEAD"]);
        for _ in 0..5 {
            now += 0.1;
            state.tick_updates(now, false, false);
        }
        assert!(matches!(state.updates.status, Status::Checked(_)));
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), before);
    }

    #[test]
    fn a_check_by_itself_at_the_start_then_an_install_by_itself_then_a_restart_when_nothing_is_going_on() {
        let f = Fixture::new("tick-auto");
        f.tag("v1.0.0", "First");
        let second = f.commit("second", "two\n");
        f.tag("v1.1.0", "Second");
        f.push();
        let mut state = state_for(&f);
        state.settings.game.extracted_dir = Some(game_folder(&f));
        state.updates.commands_override = Some(vec![fake_command(&f.root, 0)]);
        assert!(state.settings.updates.check_at_start && state.settings.updates.install_by_itself, "on by default");
        let mut now = 0.0;
        // The first tick looks by itself; the finding is installed by itself.
        state.tick_updates(now, false, false);
        assert!(matches!(state.updates.status, Status::Checking));
        settle(&mut state, &mut now);
        for _ in 0..4000 {
            now += 0.05;
            state.tick_updates(now, false, false);
            if matches!(state.updates.status, Status::Done(_)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let Status::Done(done) = &state.updates.status else { panic!("{:?}", state.updates.status) };
        assert_eq!(done.label, "v1.1.0");
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), second);
        // Restarting in 5 seconds, counted down, unless the player is in the middle of something.
        let at = state.updates.restart_at.expect("a restart is planned");
        assert!((at - now - RESTART_SECONDS).abs() < 0.2);
        assert_eq!(state.updates.home_line(now).unwrap().1, "Update v1.1.0 installed: restarting in 5 s");
        state.tick_updates(now + 1.0, false, true);
        assert_eq!(state.updates.restart_at, None, "the player is busy");
        assert!(!state.updates.want_restart);
        state.tick_updates(now + 1.1, false, false);
        let at = state.updates.restart_at.expect("planned again");
        state.tick_updates(at + 0.01, false, false);
        assert!(state.updates.want_restart);
        // The game running keeps it from restarting at all.
        state.updates.want_restart = false;
        state.game_running = true;
        state.tick_updates(at + 1.0, false, false);
        assert_eq!(state.updates.restart_at, None);
        state.game_running = false;
        // So does a question about the save.
        state.saves.put_question();
        state.tick_updates(at + 1.5, false, false);
        assert_eq!(state.updates.restart_at, None);
        state.saves.dismiss_question();
        // And the player can stop it.
        state.updates.restart_stopped = true;
        state.tick_updates(at + 2.0, false, false);
        assert_eq!(state.updates.restart_at, None);
        assert_eq!(state.updates.home_line(at).unwrap().1, "Update v1.1.0 installed: restart the launcher");
    }

    #[test]
    fn a_failed_build_is_shown_with_the_old_version_back() {
        let f = Fixture::new("tick-fail");
        f.tag("v1.0.0", "First");
        f.commit("second", "two\n");
        f.tag("v1.1.0", "Second");
        f.push();
        let before = git_in(&f.clone, &["rev-parse", "HEAD"]);
        let mut state = state_for(&f);
        state.settings.game.extracted_dir = Some(game_folder(&f));
        state.updates.commands_override = Some(vec![fake_command(&f.root, 1)]);
        state.updates.want_check = true;
        let mut now = 0.0;
        settle(&mut state, &mut now);
        for _ in 0..4000 {
            now += 0.05;
            state.tick_updates(now, false, false);
            if matches!(state.updates.status, Status::Failed(_)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let Status::Failed(failure) = &state.updates.status else { panic!("{:?}", state.updates.status) };
        assert_eq!(failure.back, Back::Done);
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), before);
        assert_eq!(state.updates.home_line(now), Some((true, "The last update did not work".into())));
        // It stays failed: nothing starts again by itself.
        for _ in 0..5 {
            now += 0.1;
            state.tick_updates(now, false, false);
        }
        assert!(matches!(state.updates.status, Status::Failed(_)));
    }

    #[test]
    fn without_the_players_game_folder_the_update_says_so_and_changes_nothing() {
        let f = Fixture::new("tick-nofolder");
        f.commit("second", "two\n");
        f.tag("v1.1.0", "Second");
        f.push();
        let mut state = state_for(&f);
        state.settings.game.extracted_dir = None;
        state.updates.want_check = true;
        let mut now = 0.0;
        settle(&mut state, &mut now);
        // Not started by itself without the folder: what was found waits to be asked for.
        state.tick_updates(now + 0.1, false, false);
        assert!(matches!(state.updates.status, Status::Checked(_)) && state.updates.available());
        state.updates.want_install = true;
        state.tick_updates(now + 0.2, false, false);
        let Status::Failed(failure) = &state.updates.status else { panic!("{:?}", state.updates.status) };
        assert!(failure.error.plain().contains("extracted game folder"), "{}", failure.error.plain());
        assert_eq!(failure.back, Back::NotNeeded);
    }

    #[test]
    fn a_launcher_outside_a_checkout_cannot_update_and_a_scripted_run_never_looks() {
        let f = Fixture::new("tick-scripted");
        let mut state = state_for(&f);
        state.updates.checkout = Err(UpdateError::NotCheckout);
        state.updates.want_check = true;
        state.tick_updates(1.0, false, false);
        assert!(matches!(state.updates.status, Status::Idle), "never starts one");
        assert!(!state.updates.can_update());
        let mut state = state_for(&f);
        state.tick_updates(1.0, true, false);
        state.tick_updates(2.0, true, false);
        assert!(matches!(state.updates.status, Status::Idle), "a scripted run does not look by itself");
    }

    #[test]
    fn closing_while_an_update_runs_asks_first() {
        let f = Fixture::new("tick-quit");
        let mut state = state_for(&f);
        assert!(state.may_quit(), "nothing is running");
        state.updates.status = Status::Updating { progress: Progress::new(true), started: Instant::now() };
        assert!(!state.may_quit());
        assert!(state.updates.ask_quit);
        state.updates.quit_confirmed = true;
        assert!(state.may_quit());
    }

    #[test]
    fn a_broken_off_update_is_found_at_the_next_start() {
        let f = Fixture::new("tick-broken");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let files = Files::beside(&f.root.join("settings").join("settings.toml"));
        std::fs::write(&files.state, "from = \"aaaa\"\nto = \"bbbb\"\ntag = \"v1.1.0\"\n").unwrap();
        let u = Updates::new(&f.root.join("settings").join("settings.toml"));
        assert!(matches!(&u.status, Status::Interrupted(s) if s.label() == "v1.1.0"));
        assert!(u.available(), "going on is offered");
        assert_eq!(u.home_line(0.0), Some((true, "An update was broken off".into())));
        // While another launcher's update holds the lock it is that one's, not broken off.
        let _lock = update::Lock::acquire(&files.lock, Duration::from_secs(45)).unwrap();
        assert!(matches!(Updates::new(&f.root.join("settings").join("settings.toml")).status, Status::Idle));
    }

    #[test]
    fn every_pretended_status_can_be_shown() {
        let mut u = Updates::new(&std::env::temp_dir().join("sb4-updates-pretend").join("settings.toml"));
        for name in ["uptodate", "norelease", "available", "changes", "checking", "updating", "done", "failed", "offline", "signin", "interrupted", "notcheckout", "copy"] {
            assert!(pretend(&mut u, name), "{name}");
            assert_eq!(u.by_setup, name == "copy", "{name}");
        }
        assert!(!pretend(&mut u, "nonsense"));
    }

    /// A state whose launcher is in a copy the setup program made, at `f`'s root, and whose
    /// GitHub is the made-up `web`.
    fn copy_state(f: &Fixture, web: copy::Web) -> State {
        let mut state = state_for(f);
        let copy = f.root.join("Cosmic Co-op");
        std::fs::create_dir_all(copy.join("target").join("release")).unwrap();
        state.updates.checkout = Ok(copy);
        state.updates.by_setup = true;
        state.updates.web = web;
        state.updates.installed = Some(copy::installed());
        // (What it would install is offered, not installed by itself, until the test says so.)
        state.settings.updates.install_by_itself = false;
        state
    }

    #[test]
    fn a_copy_the_setup_program_made_finds_a_release_and_installs_it() {
        if copy::setup_name(copy::testing::NEWER).is_none() || cfg!(target_os = "macos") {
            return;
        }
        let f = Fixture::new("tick-copy");
        let mut state = copy_state(&f, copy::testing::web());
        let mut now = 0.0;
        // The start looks by itself, as in a checkout, and offers what it finds.
        state.tick_updates(now, false, false);
        assert!(matches!(state.updates.status, Status::Checking), "{:?}", state.updates.status);
        settle(&mut state, &mut now);
        assert_eq!(state.updates.new_version().as_deref(), Some(copy::testing::NEWER));
        assert_eq!(state.updates.home_line(now), Some((false, format!("Update {} is available", copy::testing::NEWER))));
        assert_eq!(state.updates.installed.as_ref().and_then(|i| i.tag.clone()), Some(copy::tag_of(copy::own_version())));
        // No game folder is asked for: the setup program finds the game's files in the copy.
        assert!(state.settings.game.extracted_dir.is_none());
        state.updates.commands_override = Some(vec![fake_command(&f.root, 0)]);
        state.updates.want_install = true;
        settle(&mut state, &mut now);
        match &state.updates.status {
            Status::Done(done) => assert_eq!(done.label, copy::testing::NEWER),
            other => panic!("{other:?}"),
        }
        assert!(!state.updates.files.state.exists());
    }

    #[test]
    fn a_copy_installs_by_itself_when_allowed_and_says_why_it_could_not_look() {
        if copy::setup_name(copy::testing::NEWER).is_none() || cfg!(target_os = "macos") {
            return;
        }
        let f = Fixture::new("tick-copy-self");
        let mut state = copy_state(&f, copy::testing::web());
        state.settings.updates.install_by_itself = true;
        state.updates.commands_override = Some(vec![fake_command(&f.root, 0)]);
        let mut now = 0.0;
        settle(&mut state, &mut now);
        // Found and installed in one go, with no game folder chosen in the settings.
        settle(&mut state, &mut now);
        assert!(matches!(&state.updates.status, Status::Done(done) if done.label == copy::testing::NEWER), "{:?}", state.updates.status);
        // The launcher that starts next is still this version (here always; out there, where a
        // release's programs do not say its number): the release is offered, and not installed
        // by itself again, which would go on at every start.
        let mut state = copy_state(&f, copy::testing::web());
        state.settings.updates.install_by_itself = true;
        state.updates.commands_override = Some(vec![fake_command(&f.root, 0)]);
        settle(&mut state, &mut now);
        settle(&mut state, &mut now);
        assert!(state.updates.installed_before && state.updates.available(), "{:?}", state.updates.status);
        assert!(matches!(state.updates.status, Status::Checked(_)), "{:?}", state.updates.status);
        // Asked for by hand, it is installed again.
        state.updates.want_install = true;
        settle(&mut state, &mut now);
        assert!(matches!(&state.updates.status, Status::Done(done) if done.label == copy::testing::NEWER), "{:?}", state.updates.status);
        // GitHub out of reach: said, and nothing offered.
        let f = Fixture::new("tick-copy-away");
        let mut state = copy_state(&f, copy::testing::web_out_of_reach());
        state.updates.want_check = true;
        settle(&mut state, &mut now);
        assert!(matches!(state.updates.status, Status::CheckFailed(UpdateError::NoNetwork)), "{:?}", state.updates.status);
        assert!(!state.updates.available() && state.updates.can_update());
        // Nothing newer: up to date.
        let f = Fixture::new("tick-copy-same");
        let mut state = copy_state(&f, copy::testing::web_with_an_old_release());
        state.updates.want_check = true;
        settle(&mut state, &mut now);
        assert!(matches!(&state.updates.status, Status::Checked(Checked { found: Found::UpToDate, .. })), "{:?}", state.updates.status);
    }
}
