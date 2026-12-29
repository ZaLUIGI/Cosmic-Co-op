//! The app the launcher is the screen of, where it is one's: on Android what only the system
//! gives out (its file picker, its message boxes, another activity to play in) is asked of the
//! app's Java side, through one call by name with texts in and a text out ([`Calls`]). What is
//! said over it is put into words and taken apart here, so that it can be tried without a phone;
//! `android/front` carries the calls over, and `LauncherHost.kt` answers them.
//!
//! The app's folder (`home`) holds everything: the game (`extracted`), the saves (`nand`), the HD
//! texture pack (`hd/pack`), a graphics driver of the player's own (`driver`), the settings
//! (`sb4-recomp`), and `import`, where a game bundle copied in over USB is looked for.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// One call to the app: its name, its texts, and the text it answers. `Err` where the app could
/// not do it, with why.
pub trait Calls: Send + Sync {
    fn call(&self, what: &str, args: &[&str]) -> Result<String, String>;
}

/// The app, as the launcher asks things of it. A copy is the same app.
#[derive(Clone)]
pub struct Host {
    home: PathBuf,
    calls: Arc<dyn Calls>,
    /// The game's folder, where it is not the one in `home` (a test's own).
    game: Option<PathBuf>,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host").field("home", &self.home).finish_non_exhaustive()
    }
}

/// What the player is to pick with the system's file picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Opened where it is: an image is gigabytes, and is never copied.
    DiscImage,
    /// These are small, or are unpacked from: a copy is made, which has a path.
    KeyFile,
    SaveFile,
    ModArchive,
    Driver,
}

impl Pick {
    fn name(self) -> &'static str {
        match self {
            Pick::DiscImage => "disc",
            Pick::KeyFile => "key",
            Pick::SaveFile => "save",
            Pick::ModArchive => "mod",
            Pick::Driver => "driver",
        }
    }
}

/// What was picked.
#[derive(Debug)]
pub enum Picked {
    /// A copy, or a file that can be opened by its path.
    At(PathBuf),
    /// Opened by the system, and its name.
    Open(File, String),
}

impl Picked {
    /// `path:<path>`, `fd:<number>:<name>`, or nothing where the player backed out.
    fn parse(answer: &str) -> Result<Option<Picked>, String> {
        if answer.is_empty() {
            return Ok(None);
        }
        if let Some(path) = answer.strip_prefix("path:") {
            return Ok(Some(Picked::At(PathBuf::from(path))));
        }
        #[cfg(unix)]
        if let Some((number, name)) = answer.strip_prefix("fd:").and_then(|rest| rest.split_once(':'))
            && let Ok(number) = number.parse::<i32>()
            && number >= 0
        {
            use std::os::fd::FromRawFd;
            // SAFETY: the app has let go of this descriptor to hand it over, and says it once.
            return Ok(Some(Picked::Open(unsafe { File::from_raw_fd(number) }, name.to_string())));
        }
        Err(format!("the file picker's answer was not understood ({answer})"))
    }

    /// Its file name.
    pub fn name(&self) -> String {
        match self {
            Picked::At(path) => path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            Picked::Open(_, name) => name.clone(),
        }
    }
}

/// The game's program: a library the app loads, made from the player's own disc.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Program {
    Ready(PathBuf),
    Missing,
    /// It is there and cannot be loaded, and why in a sentence.
    Unusable(&'static str),
}

impl Program {
    /// `ready:<path>`, `missing` or `unusable:<reason>`.
    fn parse(answer: &str) -> Program {
        if let Some(path) = answer.strip_prefix("ready:") {
            return Program::Ready(PathBuf::from(path));
        }
        match answer.strip_prefix("unusable:") {
            None => Program::Missing,
            Some("Mismatch") => Program::Unusable("The game program was built for another version of this app: make your game bundle again."),
            Some("LinkFailed") => Program::Unusable("The game program could not be started here: make your game bundle again."),
            Some("NoSdlMain" | "NotElf" | "Not64Bit" | "WrongArchitecture") => Program::Unusable("The game program is not one for this device: make your game bundle again."),
            Some(_) => Program::Unusable("The game program can't be read: import your game bundle again."),
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Program::Ready(_))
    }
}

/// How the game is to be started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    /// Draw with the device's own graphics driver, though the player has put another there.
    pub system_driver: bool,
    /// More arguments for the game.
    pub args: Vec<String>,
}

/// The import of a game bundle (the game's files, its program, and the HD texture pack), or of
/// the program by itself: what it is at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Import {
    /// None is under way: none was asked for, or the player picked no file.
    Idle,
    /// The system's file picker is up.
    Picking,
    Running { step: Step, done: u64, total: u64 },
    /// It is in place, with the HD texture pack or without.
    Done { hd: bool },
    /// It was the game's program by itself, and is in place.
    ProgramDone,
    /// Stopped by the player: nothing was changed.
    Stopped,
    /// It failed and nothing was changed: why, in a sentence.
    Failed(String),
}

/// What an import does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Checking,
    /// Counted in bytes.
    Unpacking,
    /// It can't be stopped now.
    Finishing,
    /// What a stopped one had unpacked is removed.
    CleaningUp,
}

impl Import {
    /// `idle`, `picking`, `running:<step>:<done>:<total>`, `done:<hd, 0 or 1, or program>`, `stopped` or
    /// `failed:<problem>` with the problem's own numbers after it.
    fn parse(answer: &str) -> Import {
        let mut parts = answer.split(':');
        match parts.next().unwrap_or_default() {
            "picking" => Import::Picking,
            "running" => {
                let step = match parts.next().unwrap_or_default() {
                    "Unpacking" => Step::Unpacking,
                    "Finishing" => Step::Finishing,
                    "CleaningUp" => Step::CleaningUp,
                    _ => Step::Checking,
                };
                let mut number = || parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                Import::Running { step, done: number(), total: number() }
            }
            "done" => match parts.next() {
                Some("program") => Import::ProgramDone,
                hd => Import::Done { hd: hd == Some("1") },
            },
            "stopped" => Import::Stopped,
            "failed" => {
                let problem = parts.next().unwrap_or_default();
                let numbers: Vec<u64> = parts.filter_map(|n| n.parse().ok()).collect();
                Import::Failed(bundle_problem(problem, &numbers))
            }
            _ => Import::Idle,
        }
    }

    /// What it is at, in words.
    pub fn said(&self) -> String {
        match self {
            Import::Running { step: Step::Unpacking, done, total } => format!("Unpacking your game: {} of {} MB", done / 1_000_000, total / 1_000_000),
            Import::Running { step: Step::Checking, .. } => "Checking the game bundle...".into(),
            Import::Running { step: Step::Finishing, .. } => "Moving the files into place...".into(),
            Import::Running { step: Step::CleaningUp, .. } => "Removing what was unpacked...".into(),
            _ => String::new(),
        }
    }
}

/// Why a game bundle was not imported (`GameBundle.kt`'s `BundleProblem`, by name), in a sentence.
fn bundle_problem(problem: &str, numbers: &[u64]) -> String {
    let gigabytes = |i: usize| numbers.get(i).copied().unwrap_or(0) as f64 / 1e9;
    match problem {
        "CantRead" => "The file couldn't be read.",
        "NotAZip" => "It isn't a whole zip file: it may be damaged, or still being copied.",
        "Unsupported" => "It is a zip this app can't read. Make the game bundle again.",
        "NoManifest" => "It isn't a game bundle. Make one on your computer first.",
        "BadManifest" | "NoGameFiles" | "NoHdManifest" | "NoLibrary" => "The game bundle isn't whole. Make it again.",
        "NewerFormat" => "The game bundle was made for a newer version of this app: update the app first.",
        "ContractMismatch" => "The game program in it was built for another version of this app. Make the game bundle again.",
        "UnsafePath" | "TooLarge" => "It isn't a game bundle the app can trust, so nothing was unpacked.",
        "NoSpace" => return crate::extract::no_room(gigabytes(0), gigabytes(1)),
        "LibraryChecksum" | "Damaged" => "The game bundle is damaged: copy it to this device again.",
        "LibraryUnusable" => "The game program in it can't run on this device. Make the game bundle again.",
        "CantSave" => "The files couldn't be written. Is the storage full?",
        _ => "Something went wrong as it was read.",
    }
    .into()
}

/// How a crash begins in words (see [`End::parse`]): the one kind of failure that can be a driver's.
pub(crate) const CRASHED: &str = "The game crashed";

/// What the game's end is told as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// By itself, or closed by the player.
    Closed,
    /// To be started again: Restart Game, in the game's own menu.
    Restart,
    /// It failed, and how in a sentence.
    Failed(String),
}

impl End {
    /// Nothing where it ended well, else `<reason>:<status>`, the reason as Android names it.
    fn parse(answer: &str) -> End {
        let (reason, status) = answer.split_once(':').unwrap_or((answer, ""));
        End::Failed(match reason {
            "" => return End::Closed,
            _ if status.parse() == Ok(sb4_settings::RESTART_EXIT_CODE) => return End::Restart,
            "crash_native" if !status.is_empty() => format!("{CRASHED} (signal {status})"),
            "crash" | "crash_native" => CRASHED.into(),
            "anr" => "The game stopped answering, and Android closed it.".into(),
            "low_memory" => "Android closed the game to free memory.".into(),
            _ => format!("Exit code {status}"),
        })
    }
}

fn flag(on: bool) -> &'static str {
    if on { "1" } else { "0" }
}

impl Host {
    pub fn new(home: PathBuf, calls: Arc<dyn Calls>) -> Host {
        Host { home, calls, game: None }
    }

    /// The same, with the game in another folder.
    pub fn with_game(mut self, game: PathBuf) -> Host {
        self.game = Some(game);
        self
    }

    /// The app's own folder.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Where the game's files are, or are to be.
    pub fn game_folder(&self) -> PathBuf {
        self.game.clone().unwrap_or_else(|| self.home.join("extracted"))
    }

    /// Where the game keeps its saves.
    pub fn nand(&self) -> PathBuf {
        self.home.join("nand")
    }

    /// The finished HD texture pack, where there is one.
    pub fn hd_pack(&self) -> Option<PathBuf> {
        Some(sb4_hd::pack_dir_in_checkout(&self.home)).filter(|dir| sb4_hd::is_complete(dir))
    }

    /// What the game wrote as it ran.
    pub fn game_log(&self) -> PathBuf {
        self.home.join("game.log")
    }

    /// Where a graphics driver of the player's own is put.
    pub fn driver_folder(&self) -> PathBuf {
        self.home.join("driver")
    }

    /// The call that cannot fail but by the app's own fault: what went wrong is written down, and
    /// the answer is nothing.
    fn told(&self, what: &str, args: &[&str]) -> String {
        self.calls.call(what, args).unwrap_or_else(|why| {
            eprintln!("[app] {what}: {why}");
            String::new()
        })
    }

    /// Shows the system's message box and waits for its answer: the button pressed (three at
    /// most), or `None` for Back. For before the launcher can draw anything itself.
    pub fn ask(&self, title: &str, text: &str, buttons: &[&str]) -> Option<usize> {
        let mut args = vec![title, text];
        args.extend(buttons);
        self.told("ask", &args).parse().ok().filter(|&i| i < buttons.len())
    }

    /// Shows how far something is in the system's own box, with a button named `stop`, until
    /// [`Host::progress_ended`]. False once that button was pressed.
    pub fn progress(&self, text: &str, done: u64, total: u64, stop: &str) -> bool {
        self.told("progress", &[text, &done.to_string(), &total.to_string(), stop]) != "stop"
    }

    pub fn progress_ended(&self) {
        self.told("progress_ended", &[]);
    }

    /// The system's file picker, waited for: `None` where the player backed out.
    pub fn pick(&self, what: Pick) -> Result<Option<Picked>, String> {
        Picked::parse(&self.calls.call("pick", &[what.name()])?)
    }

    /// Asks the player where to save a copy of `file`, named `name` unless they say otherwise, and
    /// saves it there. False where they backed out.
    pub fn save_as(&self, file: &Path, name: &str) -> Result<bool, String> {
        Ok(!self.calls.call("save", &[&file.to_string_lossy(), name])?.is_empty())
    }

    /// Offers `file` to the player's other apps, to send it on.
    pub fn share(&self, file: &Path) -> Result<(), String> {
        self.calls.call("share", &[&file.to_string_lossy()]).map(drop)
    }

    /// Starts importing a game bundle: the one waiting in the `import` folder, else the one the
    /// player picks. Followed with [`Host::import`].
    pub fn start_import(&self) {
        self.told("import", &[]);
    }

    /// How the import does. One that has ended is told of once.
    pub fn import(&self) -> Import {
        Import::parse(&self.told("import_state", &[]))
    }

    pub fn stop_import(&self) {
        self.told("import_stop", &[]);
    }

    pub fn program(&self) -> Program {
        Program::parse(&self.told("program", &[]))
    }

    /// Starts the game, over the launcher.
    pub fn play(&self, run: &Run) -> Result<(), String> {
        let mut args = vec![flag(run.system_driver)];
        args.extend(run.args.iter().map(String::as_str));
        self.calls.call("play", &args).map(drop)
    }

    /// Brings the running game back over the launcher.
    pub fn show_game(&self) {
        self.told("show_game", &[]);
    }

    /// Whether the game's process is there.
    pub fn playing(&self) -> bool {
        self.told("playing", &[]) == "1"
    }

    /// How the game that was started at `since` ended.
    pub fn end(&self, since: SystemTime) -> End {
        let since = since.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis().to_string();
        End::parse(&self.told("ended", &[&since]))
    }

    /// When the game was started whose end was never asked for ([`Host::end`]): the launcher's own
    /// process went while it ran, as Android lets the ones behind a game go first.
    pub fn left_playing(&self) -> Option<SystemTime> {
        let since = self.told("left_playing", &[]).parse().ok()?;
        SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_millis(since))
    }

    /// Shows the licences of what the app is made with, under `title`.
    pub fn show_licences(&self, title: &str) {
        self.told("licences", &[title]);
    }
}

/// An app that is not one, for tests, and for the launcher's phone version on a PC
/// (`--app-home`): there is nothing to pick, and the game is not started.
#[cfg(any(test, feature = "sdl-window"))]
#[derive(Default)]
pub struct Pretend {
    /// What each call answers, by its name; any other answers nothing.
    pub answers: std::sync::Mutex<std::collections::HashMap<String, Result<String, String>>>,
    /// The calls made, with their texts.
    pub made: std::sync::Mutex<Vec<(String, Vec<String>)>>,
}

#[cfg(any(test, feature = "sdl-window"))]
impl Pretend {
    pub fn answer(&self, what: &str, answer: &str) {
        self.answers.lock().unwrap().insert(what.into(), Ok(answer.into()));
    }

    pub fn fail(&self, what: &str, why: &str) {
        self.answers.lock().unwrap().insert(what.into(), Err(why.into()));
    }

    /// The texts of each call named `what`, in order.
    pub fn calls(&self, what: &str) -> Vec<Vec<String>> {
        self.made.lock().unwrap().iter().filter(|(name, _)| name == what).map(|(_, args)| args.clone()).collect()
    }
}

#[cfg(any(test, feature = "sdl-window"))]
impl Calls for Pretend {
    fn call(&self, what: &str, args: &[&str]) -> Result<String, String> {
        self.made.lock().unwrap().push((what.into(), args.iter().map(|a| a.to_string()).collect()));
        self.answers.lock().unwrap().get(what).cloned().unwrap_or_else(|| Ok(String::new()))
    }
}

/// The program an answer of the app's tells of, and the import, for the tests of the screens.
#[cfg(test)]
pub(crate) fn tests_program(answer: &str) -> Program {
    Program::parse(answer)
}

#[cfg(test)]
pub(crate) fn tests_import(answer: &str) -> Import {
    Import::parse(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pretend() -> (Host, Arc<Pretend>) {
        let calls = Arc::new(Pretend::default());
        (Host::new(PathBuf::from("home"), calls.clone()), calls)
    }

    #[test]
    fn the_apps_answers_are_taken_apart() {
        assert_eq!(Program::parse("missing"), Program::Missing);
        assert_eq!(Program::parse(""), Program::Missing);
        // (A path has colons of its own on Windows, and may on Android.)
        assert_eq!(Program::parse("ready:/data/user/0/a:b/libmain.so"), Program::Ready("/data/user/0/a:b/libmain.so".into()));
        assert!(matches!(Program::parse("unusable:Mismatch"), Program::Unusable(why) if why.contains("another version of this app")));
        assert!(matches!(Program::parse("unusable:SomethingNew"), Program::Unusable(_)));

        assert_eq!(Import::parse("idle"), Import::Idle);
        assert_eq!(Import::parse(""), Import::Idle);
        assert_eq!(Import::parse("picking"), Import::Picking);
        assert_eq!(Import::parse("running:Unpacking:12000000:34000000"), Import::Running { step: Step::Unpacking, done: 12_000_000, total: 34_000_000 });
        assert_eq!(Import::parse("running:Unpacking:12000000:34000000").said(), "Unpacking your game: 12 of 34 MB");
        assert_eq!(Import::parse("running:Finishing"), Import::Running { step: Step::Finishing, done: 0, total: 0 });
        assert_eq!(Import::parse("done:1"), Import::Done { hd: true });
        assert_eq!(Import::parse("done:0"), Import::Done { hd: false });
        assert_eq!(
            Import::parse("failed:NoSpace:3500000000:1200000000"),
            Import::Failed("There isn't enough free space for the game: it needs 3.5 GB, and 1.2 GB is free.".into())
        );
        assert!(matches!(Import::parse("failed:NotOneOfThese"), Import::Failed(why) if !why.is_empty()));

        assert_eq!(End::parse(""), End::Closed);
        assert_eq!(End::parse("other:64"), End::Restart);
        assert_eq!(End::parse("crash_native:11"), End::Failed("The game crashed (signal 11)".into()));
        assert_eq!(End::parse("exit:1"), End::Failed("Exit code 1".into()));
    }

    /// The problems the app has names for, as `GameBundle.kt` lists them: each is said in words of
    /// its own, and not as something nobody foresaw.
    #[test]
    fn every_problem_the_app_names_has_its_sentence() {
        let source = include_str!("../../android/app/src/main/java/jr/brian/faceship/game/GameBundle.kt");
        let names: Vec<&str> = source
            .lines()
            .filter(|line| line.contains(": BundleProblem"))
            .filter_map(|line| line.trim().strip_prefix("data object ").or(line.trim().strip_prefix("data class ")))
            .map(|rest| rest.split(['(', ' ', ':']).next().unwrap())
            .collect();
        assert!(names.len() > 12, "{names:?}");
        let unforeseen = bundle_problem("", &[]);
        for name in names {
            assert_ne!(bundle_problem(name, &[1, 2]), unforeseen, "{name}");
        }
    }

    #[test]
    fn a_picked_file_is_a_path_or_an_open_file() {
        assert!(Picked::parse("").unwrap().is_none());
        let Some(Picked::At(path)) = Picked::parse("path:/files/tmp/data:1.bin").unwrap() else { panic!("a path") };
        assert_eq!(path, PathBuf::from("/files/tmp/data:1.bin"));
        assert!(Picked::parse("fd:x:disc.rvz").is_err());
        assert!(Picked::parse("something").is_err());
        #[cfg(unix)]
        {
            use std::os::fd::IntoRawFd;
            let path = std::env::temp_dir().join(format!("sb4-launcher-picked-{}", std::process::id()));
            std::fs::write(&path, b"disc").unwrap();
            let number = File::open(&path).unwrap().into_raw_fd();
            let Some(picked) = Picked::parse(&format!("fd:{number}:My: disc.rvz")).unwrap() else { panic!("a file") };
            assert_eq!(picked.name(), "My: disc.rvz");
            let Picked::Open(mut file, _) = picked else { panic!("an open file") };
            let mut text = String::new();
            std::io::Read::read_to_string(&mut file, &mut text).unwrap();
            assert_eq!(text, "disc");
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn what_is_asked_of_the_app_is_what_it_is_given() {
        let (host, calls) = pretend();
        calls.answer("ask", "1");
        assert_eq!(host.ask("Title", "Text", &["One", "Two"]), Some(1));
        assert_eq!(calls.calls("ask"), [["Title", "Text", "One", "Two"]]);
        // Back, and a button that was not there.
        calls.answer("ask", "");
        assert_eq!(host.ask("Title", "Text", &["One"]), None);
        calls.answer("ask", "4");
        assert_eq!(host.ask("Title", "Text", &["One"]), None);
        // What the app cannot do is an error where it matters, and nothing where it does not.
        calls.fail("play", "no activity");
        let run = Run { system_driver: true, args: vec!["--one".into()] };
        assert_eq!(host.play(&run), Err("no activity".into()));
        assert_eq!(calls.calls("play"), [["1", "--one"]]);
        calls.fail("playing", "gone");
        assert!(!host.playing());
        assert!(host.progress("Working", 1, 2, "Stop"));
        calls.answer("progress", "stop");
        assert!(!host.progress("Working", 1, 2, "Stop"));
    }
}
