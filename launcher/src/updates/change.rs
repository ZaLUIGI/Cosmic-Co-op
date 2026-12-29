//! Changing the game's program to the one for another version.
//!
//! One build of the game is of one version of it: the program holds code made from that version's
//! own files, and refuses files of another. A player who chooses the game files of another version
//! (Europe's after North America's) needs the program for it. If it was built before from these
//! sources, the copy kept for it is put in place in a second; else it is built, with
//! `sb4 build <folder> --game-only`, in the way an update's build runs: the same lock, the same
//! log, the same progress and the same question when the launcher is closed meanwhile.
//!
//! The change is shown where an update is: a line on the plate on Home, the Updates screen's rows,
//! and a question when Play is pressed while the files and the program are of two versions.

use super::git;
use super::logic::Progress;
use super::update::{BuildCommand, Files, Job, LOCK_STALE, Lock, Log, cargo_env, run_command, short_line};
use crate::gamefiles::{Check, GameDir, check_extracted_dir};
use crate::state::State;
use sb4_settings::Region;
use sb4_settings::built::{Programs, built_for};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

/// The version in words that go with "game": "the European game".
pub fn adjective(region: Region) -> &'static str {
    match region {
        Region::NorthAmerica => "North American",
        Region::Europe => "European",
        Region::Japan => "Japanese",
        Region::Asia => "Asian",
    }
}

/// The version as a phrase of its own: "the European version". (A language with genders cannot say
/// it with the adjective of "the European game".)
pub fn version_phrase(region: Region) -> &'static str {
    match region {
        Region::NorthAmerica => "the North American version",
        Region::Europe => "the European version",
        Region::Japan => "the Japanese version",
        Region::Asia => "the Asian version",
    }
}

/// What a program was looked at as: its place, size and time, so that one built again is read again.
type Stamp = (PathBuf, u64, Option<SystemTime>);

fn stamp_of(program: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(program).ok().filter(|m| m.is_file())?;
    Some((program.to_path_buf(), meta.len(), meta.modified().ok()))
}

/// The version the game's program was built for. Reading it takes the whole file (some 60 MB), so
/// it is done on a thread, once for each state the file is in.
#[derive(Default)]
pub struct Built {
    /// The program as it was when it was read, and what it said.
    known: Option<(Stamp, Option<Region>)>,
    job: Option<(Stamp, Receiver<Option<Region>>)>,
    /// What `known` says is made up, for a picture.
    pretending: bool,
    /// When the program was last looked at ([`Self::look_now_and_then`]).
    looked: Option<Instant>,
}

impl Built {
    /// Looks at `program`: begins reading it where it is another file or changed since it was read.
    pub fn look(&mut self, program: &Path) {
        if self.pretending {
            return;
        }
        let Some(stamp) = stamp_of(program) else {
            self.known = None;
            self.job = None;
            return;
        };
        if self.known.as_ref().is_some_and(|(read, _)| *read == stamp) || self.job.as_ref().is_some_and(|(reading, _)| *reading == stamp) {
            return;
        }
        // What was read of the file as it was is of no use now.
        self.known = None;
        let (tx, rx) = channel();
        let path = program.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(built_for(&path));
        });
        self.job = Some((stamp, rx));
    }

    /// [`Self::look`] once a second, for the screen that asks in every picture: a drive that is busy
    /// or asleep would hold it up. At once where nothing is known, or of another program.
    pub fn look_now_and_then(&mut self, program: &Path) {
        let known = self.known.as_ref().is_some_and(|((of, ..), _)| of == program);
        if known && self.looked.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.looked = Some(Instant::now());
        self.look(program);
    }

    /// Takes in what the thread found.
    pub fn poll(&mut self) {
        let Some((stamp, rx)) = &self.job else { return };
        match rx.try_recv() {
            Ok(region) => {
                self.known = Some((stamp.clone(), region));
                self.job = None;
            }
            Err(TryRecvError::Disconnected) => self.job = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    /// The version, once it has been read.
    pub fn region(&self) -> Option<Region> {
        self.known.as_ref().and_then(|(_, region)| *region)
    }

    /// The version of `program` now, waiting for the reading where it is not done.
    pub fn region_now(&mut self, program: &Path) -> Option<Region> {
        self.look(program);
        if let Some((stamp, rx)) = self.job.take() {
            let region = rx.recv().ok().flatten();
            self.known = Some((stamp, region));
        }
        self.region()
    }

    /// Reads the program again at the next look: it was just written.
    pub fn forget(&mut self) {
        self.known = None;
        self.job = None;
    }

    /// For a picture of a state that is hard to reach: the program is said to be of `region`.
    pub fn pretend(&mut self, program: &Path, region: Region) {
        self.job = None;
        self.pretending = true;
        self.known = Some((stamp_of(program).unwrap_or_else(|| (program.to_path_buf(), 0, None)), Some(region)));
    }
}

/// A change that did not go through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub to: Region,
    /// What went wrong, in a sentence.
    pub why: String,
    /// The version the game's program is of now, where it can be told: what a failed build leaves
    /// is the program that was there.
    pub still: Option<Region>,
    /// The log has the build's own words.
    pub log: bool,
}

/// What the change of version is doing.
#[derive(Clone, Debug, Default)]
pub enum Status {
    #[default]
    Idle,
    /// Being made. `quick`: the program kept for the version is being put in place.
    Running { to: Region, progress: Progress, started: Instant, quick: bool },
    Done { to: Region, seconds: u64, quick: bool },
    Failed(Failed),
}

/// A message from the thread to the window.
enum Message {
    Progress(Progress),
    Finished(Result<u64, Failed>),
}

/// How the program for the version is made.
#[derive(Clone)]
pub enum How {
    /// The program kept for it is put in place.
    BringBack,
    /// It is built: these programs are run one after the other.
    Build(Vec<BuildCommand>),
}

/// Everything a change needs to know.
#[derive(Clone)]
pub struct Plan {
    pub to: Region,
    pub files: Files,
    pub programs: Programs,
    pub how: How,
}

/// The version-changing part of the launcher's state.
#[derive(Default)]
pub struct Change {
    pub status: Status,
    /// What the game's program was built for.
    pub built: Built,
    /// The question is up: build the game for this version?
    pub asking: Option<Region>,
    /// The button the keys are on: 0 is the first.
    pub focus: usize,
    channel: Option<Receiver<Message>>,
    /// For tests: the folder of the sources, instead of the one the launcher's own program is in,
    /// and the build commands to run instead of the project's own.
    pub root_override: Option<PathBuf>,
    pub commands_override: Option<Vec<BuildCommand>>,
    /// For tests: where Cargo is found (`Some(None)`: nowhere), instead of looking for it.
    pub cargo: Option<Option<PathBuf>>,
}

impl Change {
    /// A change is being made now.
    pub fn running(&self) -> bool {
        matches!(self.status, Status::Running { .. })
    }

    /// The seconds it has taken so far.
    pub fn elapsed(&self) -> Option<u64> {
        match &self.status {
            Status::Running { started, .. } => Some(started.elapsed().as_secs()),
            _ => None,
        }
    }

    /// One short line for the plate on Home: what is going on or went wrong, when something is.
    pub fn home_line(&self) -> Option<(bool, String)> {
        match &self.status {
            Status::Running { to, progress, quick: false, .. } => Some((false, format!("Building the game for {}: step {} of {}", version_phrase(*to), progress.step.max(1), progress.steps))),
            Status::Running { to, quick: true, .. } => Some((false, format!("Changing the game to {}", version_phrase(*to)))),
            Status::Failed(failed) => Some((true, format!("The change to {} did not work", version_phrase(failed.to)))),
            _ => None,
        }
    }
}

/// The folder of the project's sources that the program `exe` is in: the one above `target/<profile>`
/// that has the game's and the build tool's folders. (Not the checkout of the updates: that has to
/// be one of git's, and a copy without its history can build the game as well.)
pub fn find_sources(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .find(|dir| dir.join("game").join("Cargo.toml").is_file() && dir.join("tools").join("sb4").join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// Where `sb4 build` puts the game's program, and keeps those for the other versions.
pub fn programs_in(root: &Path) -> Programs {
    Programs::in_folder(root.join("game").join("target").join("release"))
}

impl State {
    /// The version the game's files are, as the game would take them.
    pub fn files_version(&self) -> Option<Region> {
        self.files_version
    }

    /// The version the game's program was built for, as last read.
    pub fn program_version(&self) -> Option<Region> {
        self.updates.change.built.region()
    }

    /// The version of the files and of the program, where they are two: Play does not start such a
    /// game, and the launcher says so.
    pub fn version_mismatch(&self) -> Option<(Region, Region)> {
        let (files, program) = (self.files_version?, self.program_version()?);
        (files != program).then_some((files, program))
    }

    /// Where the project's sources are, if this copy has them.
    fn sources(&self) -> Option<PathBuf> {
        if let Some(root) = &self.updates.change.root_override {
            return Some(root.clone());
        }
        // A test never builds in the checkout it runs in.
        if cfg!(test) {
            return None;
        }
        find_sources(&self.updates.exe)
    }

    /// The folder the build is given: the one that holds `files` and `sys` of the files chosen.
    fn folder_to_build_from(&self) -> Result<PathBuf, String> {
        let chosen = self.settings.game.extracted_dir.as_deref();
        let Some(game) = chosen.and_then(GameDir::locate) else {
            return Err("The game is built from your own game files, so choose your extracted game folder on the Game Files screen first.".into());
        };
        match (check_extracted_dir(chosen), game.root()) {
            (Check::Bad(why) | Check::Warn(why), _) => Err(format!("The game is built from your own game files. {why}")),
            (_, Some(dir)) => Ok(dir.to_path_buf()),
            (_, None) => Err("The game is built from your own game files, and the chosen folder has no 'sys' folder. Extract the game again.".into()),
        }
    }

    /// Why a change cannot be made now, in words for the player; `None` where it can. Nothing is
    /// changed by asking.
    pub(super) fn change_refused(&mut self) -> Option<(&'static str, Vec<String>)> {
        if self.game_running || (!self.saves.own_game_only && crate::saves::process_running(&self.game_exe).is_some()) {
            return Some((
                "The game is running",
                vec![
                    "The game's program cannot be changed while it runs: Windows does not allow".into(),
                    "it, and the launcher does not move a running game out of the way.".into(),
                    "Close the game first, then try again.".into(),
                ],
            ));
        }
        let u = &self.updates;
        if u.broken_off().is_some() {
            return Some(("An update was broken off", vec!["Go on with the update or go back first, on the Updates screen: it builds the game as well.".into()]));
        }
        if matches!(u.status, super::Status::Done(_)) {
            return Some(("An update is installed", vec!["Restart the launcher first, to use it: then change the game's version.".into()]));
        }
        if u.updating() || u.change.running() || matches!(u.status, super::Status::GoingBack) {
            let what = if u.change.running() { "The game is being built for another version." } else { "An update is being installed." };
            return Some(("Not now", vec![what.into(), "Change the game's version when it is done.".into()]));
        }
        if self.hd.busy() {
            return Some((
                "Not now",
                vec!["The HD texture pack is being made or removed.".into(), "Change the game's version when it is done, or stop it first.".into()],
            ));
        }
        None
    }

    /// The plan to change to `to`, or why it cannot be made.
    fn change_plan(&self, to: Region) -> Result<Plan, Vec<String>> {
        let Some(root) = self.sources() else {
            return Err(vec![
                "This copy of Cosmic Co-op was made without the project's files, so it can only".into(),
                "play the version it was built for.".into(),
                "To play another, make a new copy with the Cosmic Co-op setup program.".into(),
            ]);
        };
        let programs = programs_in(&root);
        // The program the launcher starts must be the one the build writes, or the change would not
        // be the one that is played (the app on a Mac is made again by the build itself).
        if !cfg!(target_os = "macos") && !same_file(&programs.program(), &self.game_exe) {
            return Err(vec![
                "The game's program is not where the build puts it, so changing it would".into(),
                format!("not change the one that starts: {}", self.game_exe.display()),
            ]);
        }
        let files = Files::beside(&self.settings_path);
        // The program kept for the version, from the same sources, is put in place at once. (Not on a
        // Mac, where the app has to be made again with it.)
        if !cfg!(target_os = "macos") && programs.can_change_to(to) {
            return Ok(Plan { to, files, programs, how: How::BringBack });
        }
        let folder = self.folder_to_build_from().map_err(|why| vec![why])?;
        if let Some(commands) = &self.updates.change.commands_override {
            return Ok(Plan { to, files, programs, how: How::Build(commands.clone()) });
        }
        let cargo = match &self.updates.change.cargo {
            Some(found) => found.clone(),
            None => git::find_cargo(),
        };
        let Some(cargo) = cargo else {
            return Err(vec![
                format!("The game has to be built for the {} version, once, with Rust's tools,", adjective(to)),
                format!("and Rust was not found on this {}.", git::this_computer()),
                "Install it from rustup.rs, then try again.".into(),
            ]);
        };
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut env = cargo_env(&cargo, &root);
        // From inside the app the build must make the app again, or the game that starts is the old one.
        #[cfg(target_os = "macos")]
        if std::env::current_exe().is_ok_and(|exe| sb4_settings::app_bundle(&exe).is_some()) {
            env.push(("SB4_APP_REQUIRED".to_string(), "1".to_string()));
        }
        // The build tool first: its program may be missing, or older than the sources (cargo knows,
        // and has nothing to do when it is not).
        let tool = BuildCommand {
            program: cargo,
            args: ["build", "--release", "--locked", "-p", "sb4"].map(OsString::from).to_vec(),
            dir: root.clone(),
            env: env.clone(),
            step: Some((1, "Building the build tool".into())),
        };
        let build = BuildCommand {
            program: root.join("target").join("release").join(format!("sb4{}", std::env::consts::EXE_SUFFIX)),
            args: vec!["build".into(), folder.into_os_string(), "--game-only".into()],
            dir: root,
            env,
            step: None,
        };
        Ok(Plan { to, files, programs, how: How::Build(vec![tool, build]) })
    }

    /// The player wants the game for `to`: the button on the Updates and Game Files screens, and Play
    /// when the files and the program differ. Says why not, or makes the change at once, or asks.
    pub fn ask_version_change(&mut self, to: Region, now: f64) {
        if let Some((title, lines)) = self.change_refused() {
            self.show_modal(title, lines);
            return;
        }
        let plan = match self.change_plan(to) {
            Ok(plan) => plan,
            Err(lines) => {
                self.show_modal("The game can't be changed", lines);
                return;
            }
        };
        match plan.how {
            How::BringBack => self.start_change(plan, now),
            How::Build(_) => {
                self.popup = None;
                self.updates.change.asking = Some(to);
                self.updates.change.focus = 0;
            }
        }
    }

    /// Starts the change on a thread.
    fn start_change(&mut self, plan: Plan, now: f64) {
        let quick = matches!(plan.how, How::BringBack);
        let to = plan.to;
        self.updates.change.status = Status::Running { to, progress: Progress::for_change(), started: Instant::now(), quick };
        let (tx, rx) = channel();
        self.updates.change.channel = Some(rx);
        std::thread::spawn(move || {
            let report_to = tx.clone();
            let result = run(&plan, &mut |progress| {
                let _ = report_to.send(Message::Progress(progress.clone()));
            });
            let _ = tx.send(Message::Finished(result));
        });
        if quick {
            self.show_toast(format!("Changing the game to {}", version_phrase(to)), now);
        }
    }

    /// Looks after the change once a frame: reads the program's version, takes in what the thread
    /// said and answers the question.
    pub fn tick_change(&mut self, now: f64) {
        let exe = self.game_exe.clone();
        let change = &mut self.updates.change;
        // (While the program is being written it is not looked at: what it was is shown until
        // that is over, and it is read again then.)
        if !change.running() {
            change.built.look_now_and_then(&exe);
            change.built.poll();
        }
        let Some(rx) = &change.channel else { return };
        let mut finished = None;
        loop {
            match rx.try_recv() {
                Ok(Message::Progress(progress)) => {
                    if let Status::Running { progress: shown, .. } = &mut change.status {
                        *shown = progress;
                    }
                }
                Ok(Message::Finished(result)) => {
                    finished = Some(result);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished = Some(Err(Failed {
                        to: match &change.status {
                            Status::Running { to, .. } => *to,
                            _ => Region::default(),
                        },
                        why: "The change stopped unexpectedly. See the log.".into(),
                        still: None,
                        log: true,
                    }));
                    break;
                }
            }
        }
        let Some(result) = finished else { return };
        let (to, quick) = match &change.status {
            Status::Running { to, quick, .. } => (*to, *quick),
            _ => (Region::default(), false),
        };
        change.channel = None;
        change.built.forget();
        match result {
            Ok(seconds) => {
                change.status = Status::Done { to, seconds, quick };
                // The player chose other files while it was made: the plate says so, and Play asks.
                let note = if self.files_version.is_some_and(|files| files != to) {
                    format!("The game is built for {} now, but your game files are of another version", version_phrase(to))
                } else {
                    format!("The game is built for {} now: press Play", version_phrase(to))
                };
                self.show_toast(note, now);
            }
            Err(mut failed) => {
                failed.still = built_for(&self.game_exe);
                self.updates.change.status = Status::Failed(failed);
            }
        }
        self.updates.change.built.look(&self.game_exe.clone());
    }

    /// The question about building the game for another version, drawn over every screen.
    pub(crate) fn draw_change_question(&mut self, ctx: &egui::Context, cx: &crate::ui::Cx) {
        let Some(to) = self.updates.change.asking else { return };
        // It was answered elsewhere, or the files went back to the version the program is of.
        if self.files_version != Some(to) || self.updates.change.running() {
            self.updates.change.asking = None;
            return;
        }
        let from = self.program_version();
        let below = crate::app::below_title(ctx, cx);
        let mut lines = match from {
            Some(from) => vec![format!("Your game files are of {},", version_phrase(to)), format!("and the game was built for {}.", version_phrase(from))],
            None => vec![format!("Your game files are of {}.", version_phrase(to))],
        };
        lines.push("The game has to be built once for each version, which takes some minutes.".into());
        lines.push("You can use the launcher meanwhile, but not play. Changing back later takes a second.".into());
        let title = format!("Build the game for {}?", version_phrase(to));
        let mut focus = self.updates.change.focus;
        let answer = sb4_look::settings::question(ctx, cx, below, "change_question", &title, &lines, ["Build", "Not Now"], &mut focus);
        self.updates.change.focus = focus;
        match answer {
            Some(true) => {
                self.updates.change.asking = None;
                self.change_confirmed(to, cx.time);
            }
            Some(false) => self.updates.change.asking = None,
            None => {}
        }
    }

    /// The player said yes to building: the plan is made again, as things may have changed while the
    /// question was up.
    fn change_confirmed(&mut self, to: Region, now: f64) {
        if let Some((title, lines)) = self.change_refused() {
            self.show_modal(title, lines);
            return;
        }
        match self.change_plan(to) {
            Ok(plan) => self.start_change(plan, now),
            Err(lines) => self.show_modal("The game can't be changed", lines),
        }
    }

    /// A question is up.
    pub(crate) fn change_question_up(&self) -> bool {
        self.updates.change.asking.is_some()
    }
}

/// Whether two paths are the one file.
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        // One is not there yet (not built): the places are compared as they are.
        _ => std::path::absolute(a).ok() == std::path::absolute(b).ok(),
    }
}

/// Makes the change: the lock taken, the program put in place or built, and the program looked at
/// once more to see that it is of the version.
pub fn run(plan: &Plan, report: &mut dyn FnMut(&Progress)) -> Result<u64, Failed> {
    let started = Instant::now();
    let failed = |why: String, log: bool| Failed { to: plan.to, why, still: None, log };
    let _lock = Lock::acquire(&plan.files.lock, LOCK_STALE).map_err(|e| failed(e.plain(), false))?;
    let mut log = Log::open(&plan.files.log);
    log.line(&format!("change of the game to the version for {} ({})", plan.to.name(), plan.to.game_id()));
    let mut progress = Progress::for_change();
    match &plan.how {
        How::BringBack => {
            progress.at(1, "Putting the game's program for this version in place");
            report(&progress);
            plan.programs.bring_back(plan.to).map_err(|e| {
                log.line(&format!("failed: {e}"));
                failed(format!("The game's program for this version could not be put in place ({e}). The one that was there is still there."), false)
            })?;
        }
        How::Build(commands) => {
            let job = Job::new();
            let mut note = None;
            for command in commands {
                if let Some((number, what)) = &command.step {
                    progress.at(*number, what);
                    report(&progress);
                }
                log.line(&format!("$ {} {}", command.program.display(), command.args.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")));
                let (code, last) = run_command(command, job.as_ref(), &mut log, &mut progress, report, &mut |_| {}, &mut note).map_err(|e| failed(e.plain(), true))?;
                log.line(&format!("exit code {code}"));
                if code != 0 {
                    let last = short_line(&last);
                    let why = match (progress.what.as_str(), last.is_empty()) {
                        (step, true) => format!("The game could not be built for {}: {step} failed.", version_phrase(plan.to)),
                        (step, false) => format!("The game could not be built for {}: {step} failed: {last}", version_phrase(plan.to)),
                    };
                    log.line(&format!("failed: {why}"));
                    return Err(failed(why, true));
                }
            }
        }
    }
    // The build said it was done: the program is looked at, not taken on trust.
    match built_for(&plan.programs.program()) {
        Some(region) if region == plan.to => {}
        found => {
            let why = match found {
                Some(other) => format!("The build ended, but the game's program is built for {}, not for {}.", version_phrase(other), version_phrase(plan.to)),
                None => "The build ended, but the game's program is not there, or cannot be read.".to_string(),
            };
            log.line(&format!("failed: {why}"));
            return Err(failed(why, true));
        }
    }
    log.line("done");
    Ok(started.elapsed().as_secs())
}

/// Shows a state for a picture, where it is hard to reach: the program is said to be built for
/// another version than the files are, and a question, a change under way or one that failed is up.
pub fn pretend(state: &mut State, name: &str) -> bool {
    let files = state.files_version.unwrap_or_default();
    let other = Region::ALL.into_iter().find(|r| *r != files).unwrap_or_default();
    let program = state.game_exe.clone();
    state.updates.change.built.pretend(&program, other);
    let started = Instant::now() - std::time::Duration::from_secs(95);
    let building = |step: u32| {
        let mut progress = Progress::for_change();
        progress.at(1, "Building the build tool");
        if step > 1 {
            progress.feed(&super::logic::BuildLine::Step { number: step - 1, of: 2, what: "Building the game for the version (game/target/release)".into() });
            progress.feed(&super::logic::BuildLine::News("Compiling sb4-code-p017 v1.0.0".into()));
        }
        Status::Running { to: files, progress, started, quick: false }
    };
    match name {
        "mismatch" => {}
        "asking" => state.updates.change.asking = Some(files),
        "running" => state.updates.change.status = building(3),
        "running-quick" => state.updates.change.status = Status::Running { to: files, progress: Progress::for_change(), started, quick: true },
        "done" => state.updates.change.status = Status::Done { to: files, seconds: 487, quick: false },
        "failed" => {
            state.updates.change.status = Status::Failed(Failed {
                to: files,
                why: format!("The game could not be built for {}: Building the game for Europe failed: could not compile `sb4-game` due to 2 previous errors", version_phrase(files)),
                still: Some(other),
                log: true,
            });
        }
        _ => return false,
    }
    true
}
