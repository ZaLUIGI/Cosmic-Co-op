//! Making, remaking and removing the HD texture pack from the launcher.
//!
//! The Graphics settings' HD textures row and the Updates screen's HD Texture Pack row say what
//! is there (nothing, a pack and how big it is, a pack of an older recipe, one not finished and
//! how far), what making it takes (time, room on the drive, the models it downloads) and have
//! the buttons: make it, make it again, go on with one that stopped, stop, remove it. The
//! decisions are in [`sb4_hd::manage`]; this is the part that runs.
//!
//! A build is the pack builder (`tools/hd-pack`, built with Cargo first) run on a thread of its
//! own, by the same Cargo the updates build with, for as long as the launcher is open and used.
//! Stopping it, or closing the launcher, ends it: the builder goes on where it stopped. It keeps
//! the pack in use until the new one is whole, so nothing here ever takes a pack out from under
//! the game while it is made.

use crate::state::State;
use crate::updates::git;
use crate::updates::logic::duration_words;
use crate::updates::update::{BuildCommand, cargo_env};
use sb4_hd::choices::{Choices, HD_TIME_SHORT, Part};
use sb4_hd::manage::{self, Inspection, Lack, Removed, Takes};
use sb4_look::settings::{PackPress, PackRow, PackTone};
use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// How often what is on the drive is looked at again while the screens are open.
const LOOK_AGAIN: Duration = Duration::from_secs(20);

/// Where the pack lives and whether it can be made from here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    /// The checkout (or the copy the setup program made): `hd/` is inside it.
    pub dir: PathBuf,
    /// The pack builder's source is there (a copy made by the program alone has none).
    pub can_build: bool,
}

/// The folder the launcher's pack is looked after in: the checkout a launcher in
/// `<checkout>/target/<profile>` was built in, a copy made by the setup program being one too
/// (it holds the source and has no git history); else the folder beside the launcher, which
/// can hold a pack but not make one.
pub fn find_root(launcher_dir: &Path) -> Option<Root> {
    let checkout = launcher_dir.parent().and_then(Path::parent);
    if let Some(dir) = checkout.filter(|dir| dir.join("game").join("Cargo.toml").is_file() && dir.join("tools").join("hd-pack").join("Cargo.toml").is_file()) {
        return Some(Root { dir: dir.to_path_buf(), can_build: true });
    }
    launcher_dir.join("hd").is_dir().then(|| Root { dir: launcher_dir.to_path_buf(), can_build: false })
}

/// What a press of the main button starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildKind {
    /// No pack: make it.
    Install,
    /// A finished pack: make a new one beside it, which takes its place when whole.
    Rebuild,
    /// One begun: go on where it stopped. (A finished pack of an older recipe is brought up to
    /// date the same way: by the builder's own choice of where.)
    Continue,
    /// A finished pack that has no copies of this version's own textures: make those and keep
    /// the rest, in the pack itself (a few minutes, not the whole pack again).
    Add,
}

impl BuildKind {
    fn of(there: &Inspection) -> BuildKind {
        match (&there.finished, &there.partial) {
            (_, Some(partial)) if !partial.stale => BuildKind::Continue,
            (Some(finished), _) if finished.adding => BuildKind::Continue,
            (Some(finished), _) if finished.up_to_date() => BuildKind::Rebuild,
            // A finished one of an older recipe is brought up to date by the same build that
            // makes a new one, so it is told as making it again.
            (Some(_), _) => BuildKind::Rebuild,
            _ => BuildKind::Install,
        }
    }

    fn button(self) -> &'static str {
        match self {
            BuildKind::Install => "Install",
            BuildKind::Rebuild => "Rebuild",
            BuildKind::Continue => "Continue",
            BuildKind::Add => "Add Textures",
        }
    }
}

/// A build that added to the finished pack was cut off: Continue goes on with it, in the pack itself.
fn adds_on(there: &Inspection) -> bool {
    there.partial.is_none() && there.finished.as_ref().is_some_and(|f| f.adding)
}

/// A question that is up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// The pack as a whole, from the Updates screen: what is there, and what can be done.
    Manage,
    Build(BuildKind),
    /// The game is running: make the pack once it has ended?
    WaitForGame(BuildKind),
    Uninstall,
    /// Whether the models go with the pack.
    Models,
}

/// What the last thing done came to, said under the rows until something else is done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Made { textures: Option<usize>, seconds: u64 },
    /// The textures of one version were added to the pack: how many it lacked, and the version's game ID.
    Added { textures: Option<usize>, game_id: String, seconds: u64 },
    Stopped,
    Failed(String),
    Removed(Removed),
}

/// Where a build is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Cargo building the pack builder (the first time only takes minutes).
    Tool,
    /// The builder starting: reading the game's textures, getting the models.
    Starting,
    Downloading,
    Making,
}

/// What a build has said of how far it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Making {
    pub done: usize,
    pub of: usize,
    /// Texels done and all (millions): the bar goes by these, as the textures are not alike.
    pub texels: (f64, f64),
    /// The seconds left, as the builder works them out.
    pub left: Option<u64>,
}

impl Making {
    pub fn fraction(&self) -> f32 {
        if self.texels.1 > 0.0 { (self.texels.0 / self.texels.1).clamp(0.0, 1.0) as f32 } else if self.of > 0 { self.done as f32 / self.of as f32 } else { 0.0 }
    }
}

/// One line of the pack builder's output, as far as the rows care.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Making(Making),
    /// A model being fetched.
    Downloading(String),
    /// The textures there are to make, and how many are done already.
    Counted { todo: usize, done: usize },
    /// Cargo building something.
    Compiling(String),
    Other(String),
}

/// A time as the builder says it: `45 s` or `12 min`.
fn parse_time(text: &str) -> Option<u64> {
    let (number, unit) = text.trim().split_once(' ')?;
    let number: f64 = number.parse().ok()?;
    match unit.trim() {
        "s" => Some(number as u64),
        "min" => Some((number * 60.0) as u64),
        _ => None,
    }
}

pub fn parse_line(line: &str) -> Line {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("[hd-pack] ") {
        // `1204/4380 textures, 12.3/45.6 M texels, 5 min so far, about 40 min left`
        if let Some((counts, rest)) = rest.split_once(" textures, ")
            && let Some((done, of)) = counts.split_once('/')
            && let (Ok(done), Ok(of)) = (done.trim().parse(), of.trim().parse())
            && let Some((texels, rest)) = rest.split_once(" M texels, ")
            && let Some((texels_done, texels_all)) = texels.split_once('/')
            && let (Ok(texels_done), Ok(texels_all)) = (texels_done.trim().parse(), texels_all.trim().parse())
        {
            // A few hundred tiny textures can be less than a tenth of one
            // percent of the texels. Projecting startup overhead across the
            // whole pack then gives estimates of several days (#84).
            let left = if texels_all > 0.0 && texels_done >= texels_all * 0.01 {
                rest.split_once("about ").and_then(|(_, left)| parse_time(left.strip_suffix(" left")?))
            } else {
                None
            };
            return Line::Making(Making { done, of, texels: (texels_done, texels_all), left });
        }
        // `4380 textures to upscale (45.6 M texels), 120 already done`
        if let Some((todo, rest)) = rest.split_once(" textures to upscale")
            && let Ok(todo) = todo.trim().parse()
        {
            let done = rest.rsplit_once(", ").and_then(|(_, tail)| tail.strip_suffix(" already done")?.trim().parse().ok()).unwrap_or(0);
            return Line::Counted { todo, done };
        }
        if let Some(rest) = rest.strip_prefix("downloading ") {
            return Line::Downloading(rest.split(" from ").next().unwrap_or(rest).to_string());
        }
    }
    if let Some(rest) = line.strip_prefix("Compiling ") {
        return Line::Compiling(rest.to_string());
    }
    Line::Other(line.to_string())
}

/// What went wrong, in plain words, from the last lines the build printed (and what is known
/// of the drive): the usual reasons a build fails on a player's PC.
pub fn explain_failure(tail: &[String], free_gb: Option<f64>, needed_gb: f64) -> String {
    let text = tail.join("\n");
    let has = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
    if has(&["No space left", "not enough space", "os error 112", "There is not enough space on the disk"]) {
        return match free_gb {
            Some(free) => format!("There is not enough room on the drive: {free:.1} GB free, and making the pack needs about {needed_gb:.1} GB. Free some space and try again."),
            None => "There is not enough room on the drive. Free some space and try again.".to_string(),
        };
    }
    if has(&["another build of the HD texture pack is at work"]) {
        return "Another build of the HD texture pack is at work. Wait until it is done, or stop it, and try again.".to_string();
    }
    if has(&["cannot take the place of"]) {
        return "The new HD texture pack is finished but cannot take the place of the old one while the game has its files open. Close the game and press Continue: it puts the new one in place without making anything again.".to_string();
    }
    if has(&["no game files"]) {
        return "No game files were found in the extracted game folder. Choose it again on the Game Files screen.".to_string();
    }
    if has(&["failed to download", "failed to get", "Could not resolve host", "unable to update registry", "spurious network error", "failed to fetch", "error sending request", "dns error", "Connection refused", "timed out", "connection reset", "tcp connect"]) {
        return "Something could not be downloaded: check the network connection and try again. What was downloaded is kept.".to_string();
    }
    if has(&["does not match", "SHA-256"]) && has(&["download"]) {
        return "A downloaded model did not match its checksum, so it was not used. Try again; if it happens again, the model's page may have changed.".to_string();
    }
    if has(&["link.exe` not found", "linker `link.exe`", "LNK1181"]) {
        return "The C++ build tools are missing: install the Visual Studio Build Tools with its \"Desktop development with C++\" part, then try again.".to_string();
    }
    if has(&["linker `cc` not found", "linker `cc`", "cc: not found"]) {
        return "The system's C compiler is missing, which building needs: install your system's build tools (on Debian or Ubuntu, the build-essential package), then try again.".to_string();
    }
    if has(&["Access is denied", "os error 5)", "os error 32", "being used by another process", "Text file busy"]) {
        return "A file of the pack builder is in use by another program. Close the programs of this copy that run, then try again.".to_string();
    }
    // (The builder goes on with smaller pieces of work after a reset, and says this when it stops
    // for them: the words of a reset it went on from are no reason for another failure.)
    if has(&["graphics driver reset again"]) {
        return "The graphics driver reset while the textures were made, even with the smallest pieces of work. Update the graphics driver, then try again: what was made is kept.".to_string();
    }
    if has(&["the graphics card's memory ran out again"]) {
        return "The graphics card's memory ran out while the textures were made, even with the smallest pieces of work. Close other programs that use the graphics card, then try again: what was made is kept.".to_string();
    }
    if has(&["NoSuitableAdapter", "no suitable", "No suitable", "No adapter", "no adapter", "VK_ERROR", "Vulkan"]) {
        return "The graphics card could not be used for the upscaling: it needs Vulkan (Metal on a Mac) and up-to-date drivers. See the log.".to_string();
    }
    let last = tail.iter().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim().trim_start_matches("error: ").to_string()).unwrap_or_default();
    let last = if last.chars().count() > 160 { format!("{}...", last.chars().take(157).collect::<String>()) } else { last };
    format!("The pack builder stopped: {last}. See the log.")
}

/// A size in plain words.
pub fn size_words(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 0.95 {
        format!("{gb:.1} GB")
    } else {
        format!("{} MB", (bytes as f64 / 1e6).round().max(1.0) as u64)
    }
}

/// The room free on the drive that holds `dir`, in gigabytes.
pub fn free_space_gb(dir: &Path) -> Option<f64> {
    let existing = std::path::absolute(dir).ok()?.ancestors().find(|d| d.is_dir())?.to_path_buf();
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = existing.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free = 0u64;
        // SAFETY: `wide` is a null-terminated path and `free` a valid place for the answer; the
        // other two answers are not asked for.
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free as f64 / 1e9)
    }
    #[cfg(target_os = "android")]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(existing.as_os_str().as_bytes()).ok()?;
        // SAFETY: the answer is plain numbers, all zeros until the call fills it in; the path ends
        // in a zero.
        unsafe {
            let mut answer: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(path.as_ptr(), &mut answer) == 0).then(|| answer.f_bavail as f64 * answer.f_frsize as f64 / 1e9)
        }
    }
    #[cfg(not(any(windows, target_os = "android")))]
    {
        // POSIX `df`: the fourth column of its second line is what is free, in 1024-byte blocks.
        let out = Command::new("df").arg("-Pk").arg(existing).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let blocks: f64 = text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()?;
        Some(blocks * 1024.0 / 1e9)
    }
}

// ---------------------------------------------------------------------------------------------
// The build
// ---------------------------------------------------------------------------------------------

/// A message from the build's thread.
enum Event {
    /// The program the build is on: 0 builds the pack builder, 1 runs it.
    Step(usize),
    Line(String),
    Ended(Ended),
}

enum Ended {
    Done,
    Stopped,
    /// The program ended without succeeding.
    Failed,
    /// The program could not be started.
    Could(String),
}

/// A pack build under way.
pub struct Job {
    rx: Receiver<Event>,
    stop: Arc<AtomicBool>,
    pub kind: BuildKind,
    /// It makes a new pack beside the finished one (see [`Manager::again`]).
    again: bool,
    pub started: Instant,
    pub phase: Phase,
    pub making: Option<Making>,
    /// Textures there are, and were done before this run began (from the builder's count).
    pub counted: Option<(usize, usize)>,
    /// The last thing it said, to show.
    pub news: String,
    /// The last lines, to say why it failed.
    tail: Vec<String>,
    pub stopping: bool,
    log: Option<std::fs::File>,
    /// Made up, for a picture: it has no thread and nothing to hear from.
    pretend: bool,
}

impl Job {
    /// The seconds left, as the builder works them out (once it has made a few textures).
    pub fn left(&self) -> Option<u64> {
        self.making.as_ref().and_then(|m| m.left)
    }

    fn feed(&mut self, line: &str) {
        if let Some(log) = &mut self.log {
            let _ = writeln!(log, "{line}");
        }
        if !line.trim().is_empty() {
            self.tail.push(line.trim().to_string());
            if self.tail.len() > 40 {
                self.tail.remove(0);
            }
        }
        match parse_line(line) {
            Line::Making(making) => {
                self.phase = Phase::Making;
                self.making = Some(making);
            }
            Line::Counted { todo, done } => {
                self.phase = Phase::Making;
                self.counted = Some((todo + done, done));
                if self.making.is_none() {
                    self.making = Some(Making { done, of: todo + done, texels: (0.0, 0.0), left: None });
                }
            }
            Line::Downloading(file) => {
                self.phase = Phase::Downloading;
                self.news = file;
            }
            Line::Compiling(what) => self.news = what,
            Line::Other(text) => {
                if text.starts_with("[hd-pack]") {
                    self.news = text;
                }
            }
        }
    }
}

/// Starts a program of the build with no window, at a lower priority than the player's own
/// programs, leading a process group of its own where there are groups, so that stopping the
/// build ends everything it started.
fn spawn(command: &BuildCommand) -> std::io::Result<std::process::Child> {
    let mut process = Command::new(&command.program);
    // (A pipe for its input, which the launcher holds: it is closed when the launcher ends, however
    // abruptly, and the builder, which watches it, ends too; see `--watch-stdin`.)
    process.args(&command.args).current_dir(&command.dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    process.env_remove("CARGO_BUILD_TARGET");
    for (name, value) in &command.env {
        process.env(name, value);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        process.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
        // SAFETY: only `setpriority` and `prctl` run between the fork and the exec, which is safe there.
        unsafe {
            process.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                // Ended with the launcher (its thread that runs the build, which lasts as long as
                // the build does): Cargo does not outlive a launcher that was ended abruptly.
                #[cfg(target_os = "linux")]
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
    }
    process.spawn()
}

/// Runs one program of the build, sending what it prints. Ends it when `stop` is set. Returns the
/// last of what it printed too.
fn run_one(command: &BuildCommand, stop: &AtomicBool, tx: &Sender<Event>) -> (Ended, String) {
    let mut child = match spawn(command) {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Ended::Could(format!("The program {} was not found.", command.program.display())), String::new()),
        Err(e) => return (Ended::Could(format!("Could not start {}: {e}", command.program.display())), String::new()),
    };
    let mut last = std::collections::VecDeque::new();
    // The pipe on its input stays open as long as this runs: closed, the pack builder ends too.
    let _leash = child.stdin.take();
    // On Windows the program and what it starts are one job, which ends with the handle.
    #[cfg(windows)]
    let mut job = crate::updates::update::Job::new();
    #[cfg(windows)]
    if let Some(job) = &job {
        job.add(&child);
    }
    let (lines, rx) = channel::<String>();
    let mut readers = Vec::new();
    for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
        let lines = lines.clone();
        readers.push(std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(pipe);
            let mut bytes = Vec::new();
            // A line ends at a newline or at a carriage return, as a progress bar's does.
            while let Ok(n) = reader.read_until(b'\n', &mut bytes) {
                if n == 0 {
                    break;
                }
                if lines.send(String::from_utf8_lossy(&bytes).replace('\r', "\n")).is_err() {
                    break;
                }
                bytes.clear();
            }
        }));
    }
    drop(lines);
    let ended = loop {
        if stop.load(Ordering::Relaxed) {
            // Everything the program started goes with it, before its pipes are waited for:
            // they stay open as long as any of it lives.
            #[cfg(unix)]
            // SAFETY: the group is the one the child leads, which this launcher made; one that
            // has ended is not there and the call only fails.
            unsafe {
                libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
            }
            let _ = child.kill();
            #[cfg(windows)]
            drop(job.take());
            let _ = child.wait();
            break Ended::Stopped;
        }
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(text) => {
                for line in text.lines() {
                    if last.len() >= 60 {
                        last.pop_front();
                    }
                    last.push_back(line.to_string());
                    if tx.send(Event::Line(line.to_string())).is_err() {
                        break;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let code = child.wait().map(|s| s.code().unwrap_or(-1)).unwrap_or(-1);
                break if code == 0 { Ended::Done } else { Ended::Failed };
            }
        }
    };
    for reader in readers {
        let _ = reader.join();
    }
    (ended, Vec::from(last).join("\n"))
}

/// Runs the programs of a build one after the other, stopping at the first that fails.
fn run(commands: Vec<BuildCommand>, stop: Arc<AtomicBool>, tx: Sender<Event>) {
    for (index, command) in commands.iter().enumerate() {
        let _ = tx.send(Event::Step(index));
        let run = || {
            let _ = tx.send(Event::Line(format!("$ {} {}", command.program.display(), command.args.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" "))));
            run_one(command, &stop, &tx)
        };
        let (mut ended, output) = run();
        // Cargo's build of the pack builder, on crates that are damaged on this drive: they are put
        // right, and it is built once more.
        if index == 0 && matches!(ended, Ended::Failed) && sb4_kits::mend::mend(&command.dir.join("tools").join("hd-pack"), &output, &mut |line| drop(tx.send(Event::Line(line.to_string())))) {
            ended = run().0;
        }
        match ended {
            Ended::Done => {}
            other => {
                let _ = tx.send(Event::Ended(other));
                return;
            }
        }
    }
    let _ = tx.send(Event::Ended(Ended::Done));
}

/// The programs a build runs: Cargo builds the pack builder (its output tells how that goes),
/// then runs it on the player's own game files. The same Cargo the updates build with, found
/// the same way, so wherever one is looked for the other finds it.
pub fn build_commands(root: &Path, cargo: &Path, extracted: &Path, again: bool, limit: Option<&str>) -> Vec<BuildCommand> {
    // (The builder is a workspace of its own, built in its own `target` folder.)
    let env = cargo_env(cargo, &root.join("tools").join("hd-pack"));
    let manifest = root.join("tools").join("hd-pack").join("Cargo.toml");
    let tool = BuildCommand {
        program: cargo.to_path_buf(),
        args: ["build", "--release", "--manifest-path"].map(OsString::from).into_iter().chain([manifest.clone().into_os_string()]).collect(),
        dir: root.to_path_buf(),
        env: env.clone(),
        step: None,
    };
    let hd = root.join("hd");
    let mut args: Vec<OsString> = ["run", "--release", "--quiet", "--manifest-path"].map(OsString::from).to_vec();
    args.extend([manifest.into_os_string(), "--".into(), "build".into(), extracted.as_os_str().to_os_string(), "--watch-stdin".into()]);
    args.extend(["--pack".into(), hd.join("pack").into_os_string(), "--models".into(), hd.join("models").into_os_string()]);
    if again {
        args.push("--again".into());
    }
    if let Some(limit) = limit {
        args.extend(["--limit".into(), limit.into()]);
    }
    let build = BuildCommand { program: cargo.to_path_buf(), args, dir: root.to_path_buf(), env, step: None };
    vec![tool, build]
}

// ---------------------------------------------------------------------------------------------
// What the launcher keeps
// ---------------------------------------------------------------------------------------------

/// What a look at the drive found, in the order it is told.
enum Look {
    /// What is there, which is known at once.
    There { there: Inspection, takes: Takes, free_gb: Option<f64>, swap_waits: Option<String> },
    /// What the pack lacks of the version chosen, which can take the reading of every game file.
    Lack { lack: Option<Lack>, adding: Option<Takes>, lack_asked: Option<(String, Option<Lack>)> },
}

/// The HD texture pack as the launcher looks after it.
#[derive(Default)]
pub struct Manager {
    pub root: Option<Root>,
    pub there: Inspection,
    pub takes: Option<Takes>,
    /// The free room on the drive, as last looked.
    free_gb: Option<f64>,
    looked: Option<Instant>,
    looking: Option<Receiver<Look>>,
    look_again: bool,
    /// What the finished pack lacks of the version of the game files chosen, when it does.
    pub lack: Option<Lack>,
    /// What adding it takes (the room, the models still to be fetched).
    pub adding: Option<Takes>,
    /// The lack was asked for these game files and this pack, and answered so (not asked again
    /// until one of them changes: it reads every game file).
    lack_asked: Option<(String, Option<Lack>)>,
    /// The pack is known to be there, and what it lacks is being asked for the first time: whether
    /// it is to be made again or added to is not known yet.
    lack_pending: bool,
    /// A swap of the pack's folders that a power cut or a program ended left unfinished, put
    /// right but for what is in the way (a program with the old pack's files open).
    pub swap_waits: Option<String>,
    /// For tests: what the pack lacks, in place of asking.
    pub lack_override: Option<Option<Lack>>,
    pub job: Option<Job>,
    pub outcome: Option<Outcome>,
    pub ask: Option<Ask>,
    /// The button the keys are on in a question.
    pub focus: usize,
    /// A build waits for the game to end.
    pub waiting: Option<BuildKind>,
    /// The build was stopped because the game started: the game needs the graphics card the build
    /// was using, and the build goes on by itself when the game ends. While the program of the
    /// build is ending this says so, and after it `waiting` does.
    pub paused_for_game: bool,
    /// What waits for the game was a build that was paused, not one the player started late.
    pub was_paused: bool,
    /// Whether that build goes on beside the finished pack (the builder's `--again`) or adds to it.
    resume: Option<bool>,
    /// The player had the build go on while a game runs (Build Now): it is not stopped for that
    /// game, which would undo what the player just asked for.
    pub despite_game: bool,
    /// Removing the pack, on a thread.
    removing: Option<Receiver<Result<Removed, String>>>,
    /// Something changed that the launcher's pictures and the game's path depend on.
    changed: bool,
    /// For tests: what is run in place of the builder.
    pub commands_override: Option<Vec<BuildCommand>>,
    /// The game ran when last looked (it is not asked every frame).
    game_seen: Option<(Instant, bool)>,
    /// What the player asked of the next tick.
    want: Option<Want>,
    /// Shown in a made-up state, for a picture: nothing is looked at on the drive.
    pretended: bool,
    /// Make only this many textures (for trying things out; `SB4_HD_LIMIT` says the same).
    pub limit: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    Main,
    Remove,
    BuildNow,
}

impl Manager {
    pub fn new(root: Option<Root>) -> Manager {
        Manager { root, look_again: true, ..Manager::default() }
    }

    /// Nothing is being looked at on the drive now (for tests).
    #[cfg(test)]
    pub fn looking_done(&self) -> bool {
        self.looking.is_none() && !self.look_again
    }

    pub fn building(&self) -> bool {
        self.job.is_some()
    }

    pub fn busy(&self) -> bool {
        self.job.is_some() || self.removing.is_some()
    }

    /// Takes the note that the pack changed, for the launcher to look for it again.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Asks for what is on the drive to be looked at again.
    pub fn look_again(&mut self) {
        self.look_again = true;
    }

    /// The game files are of another version now: what the pack lacks was asked for the others, and
    /// Add Textures would add the textures of a version that is not played.
    pub fn files_changed(&mut self) {
        if self.lack_override.is_none() {
            self.lack = None;
            self.adding = None;
        }
        self.look_again = true;
    }

    #[cfg(test)]
    pub fn kind_for_test(&self) -> BuildKind {
        self.kind()
    }

    #[cfg(test)]
    pub fn again_for_test(&self, kind: BuildKind) -> bool {
        self.again(kind)
    }

    fn kind(&self) -> BuildKind {
        match BuildKind::of(&self.there) {
            // A pack that lacks the textures of the version chosen is added to, not made again.
            BuildKind::Rebuild if self.lacks() => BuildKind::Add,
            kind => kind,
        }
    }

    /// The finished pack is as the builder makes it now and lacks this version's own textures.
    /// (One that is not all done is gone on with, which makes them too.)
    fn lacks(&self) -> bool {
        self.lack.is_some() && self.there.finished.as_ref().is_some_and(|f| f.up_to_date() && !f.adding)
    }

    /// The pack builder's way of going on: beside a finished pack that is as the builder makes
    /// it now, which it does not touch until the new one is whole (textures are added to it in
    /// place instead, and a build that did so and was cut off goes on there).
    fn again(&self, kind: BuildKind) -> bool {
        let in_place = kind == BuildKind::Add || (kind == BuildKind::Continue && self.there.partial.is_none());
        self.there.finished.as_ref().is_some_and(|f| f.up_to_date()) && !in_place
    }

    /// Whether a build of `kind` adds to the finished pack, in place.
    fn adds(&self, kind: BuildKind) -> bool {
        kind == BuildKind::Add || (kind == BuildKind::Continue && adds_on(&self.there))
    }

    /// What a build of `kind` takes: of adding to the pack, only where what is left to add is known
    /// (it is far from what a whole pack takes).
    fn build_words(&self, kind: BuildKind) -> Option<String> {
        match (&self.adding, &self.lack) {
            _ if !self.adds(kind) => self.takes.as_ref().map(takes_words),
            (Some(adding), Some(lack)) => Some(adding_words(adding, lack)),
            _ => None,
        }
    }

    /// The rows' notes, bar and buttons. `blocked` is why nothing can be started now (an update
    /// is being installed), if so.
    pub fn row(&self, game_running: bool, blocked: Option<&str>) -> Option<PackRow> {
        let root = self.root.as_ref()?;
        let mut notes: Vec<(PackTone, String)> = Vec::new();
        let there = &self.there;
        let mut bar = None;
        // What is there.
        match (&there.finished, &there.partial) {
            (Some(f), partial) => {
                let size = size_words(f.bytes);
                if f.up_to_date() {
                    notes.push((PackTone::Good, format!("HD texture pack installed: {} textures, {size}.", f.textures)));
                } else {
                    notes.push((PackTone::Warn, format!("HD texture pack installed: {} textures, {size}. It was made with an older recipe: Rebuild brings it up to date, and this one stays in use until the new one is whole.", f.textures)));
                }
                if let (Some(p), None) = (partial, &self.job) {
                    notes.push((PackTone::Warn, partial_words(p, true)));
                }
                if f.adding && partial.is_none() && self.job.is_none() {
                    notes.push((PackTone::Warn, "The build that added to it did not finish. Continue goes on where it stopped.".to_string()));
                }
                if let (Some(lack), true, true) = (&self.lack, self.lacks(), self.job.is_none() && partial.is_none()) {
                    notes.push((PackTone::Warn, lack_words(lack)));
                }
                if let Some(waits) = &self.swap_waits {
                    notes.push((PackTone::Warn, waits.clone()));
                }
            }
            // (Under way, the bar says how far it is; "not finished, Continue" beside a Stop button
            // would say two things at once.)
            (None, Some(_)) if self.job.is_some() => {}
            (None, Some(p)) => notes.push((PackTone::Warn, partial_words(p, false))),
            (None, None) => notes.push((PackTone::Plain, "HD texture pack not installed. Install makes it from your own game files.".to_string())),
        }
        // What making it takes, before it starts.
        if self.job.is_none()
            && self.removing.is_none()
            && let Some(words) = self.build_words(self.kind())
        {
            notes.push((PackTone::Plain, words));
        }
        // A build under way.
        if let Some(job) = &self.job {
            let (fraction, words) = job_words(job);
            bar = Some((fraction, words));
            if job.stopping {
                notes.push((PackTone::Plain, "Stopping...".to_string()));
            } else {
                notes.push((
                    PackTone::Plain,
                    if self.adds(job.kind) {
                        "The build goes on while you use the launcher, and adds to the pack in use. Stop ends it, and started again it goes on where it stopped; closing the launcher stops it too."
                    } else {
                        "The build goes on while you use the launcher. Stop ends it, and Continue goes on where it stopped; closing the launcher stops it too. The pack in use stays until the new one is whole."
                    }
                    .to_string(),
                ));
            }
            if game_running {
                notes.push((PackTone::Warn, "The game is running: it uses the same graphics card as the build, so both slow down. Stop the build, or close the game.".to_string()));
            }
        } else if let (Some(_), true) = (self.waiting, self.was_paused) {
            notes.push((PackTone::Warn, "The build is paused while the game runs: both use the same graphics card, and the game's frames come first. It goes on by itself when the game ends, and keeps what it made.".to_string()));
        } else if let Some(kind) = self.waiting {
            notes.push((
                PackTone::Warn,
                match kind {
                    BuildKind::Install => "Waiting for the game to end, then the installation starts: it uses the same graphics card.",
                    BuildKind::Rebuild => "Waiting for the game to end, then the rebuild starts: it uses the same graphics card.",
                    BuildKind::Continue => "Waiting for the game to end, then the build goes on: it uses the same graphics card.",
                    BuildKind::Add => "Waiting for the game to end, then the textures are added: it uses the same graphics card.",
                }
                .to_string(),
            ));
        } else if self.removing.is_some() {
            notes.push((PackTone::Plain, "Removing the pack...".to_string()));
        }
        // How the last thing ended.
        if self.job.is_none() {
            match &self.outcome {
                Some(Outcome::Made { textures: Some(n), seconds }) => {
                    notes.push((PackTone::Good, format!("The HD texture pack is made: {n} textures, in {}.", duration_words(*seconds))));
                }
                Some(Outcome::Made { textures: None, seconds }) => {
                    notes.push((PackTone::Good, format!("The HD texture pack is made: in {}.", duration_words(*seconds))));
                }
                Some(Outcome::Added { textures, game_id, seconds }) => {
                    let name = version_name(game_id);
                    notes.push((
                        PackTone::Good,
                        match textures {
                            Some(n) => format!("{n} textures of the version for {name} were added to the HD texture pack, in {}.", duration_words(*seconds)),
                            None => format!("The textures of the version for {name} were added to the HD texture pack, in {}.", duration_words(*seconds)),
                        },
                    ));
                }
                Some(Outcome::Stopped) => notes.push((PackTone::Plain, "The build was stopped. Continue goes on where it stopped.".to_string())),
                Some(Outcome::Failed(why)) => notes.push((PackTone::Bad, why.clone())),
                Some(Outcome::Removed(removed)) => {
                    let freed = size_words(removed.bytes);
                    let text = if removed.left_in_use > 0 {
                        format!(
                            "HD texture pack removed: {freed} freed. The game and the launcher use the game's own textures. {} files are in use by a program and go with the next removal or build.",
                            removed.left_in_use
                        )
                    } else {
                        format!("HD texture pack removed: {freed} freed. The game and the launcher use the game's own textures.")
                    };
                    notes.push((PackTone::Good, text));
                    if let Some(error) = &removed.choice_error {
                        notes.push((PackTone::Bad, error.clone()));
                    }
                }
                None => {}
            }
        }
        // A game that is running has read the pack's list when it started: it shows what was made
        // from its next start.
        if self.job.is_none() && game_running && matches!(self.outcome, Some(Outcome::Made { .. } | Outcome::Added { .. })) {
            notes.push((PackTone::Warn, "The game is running: it shows these textures only when it is started again.".to_string()));
        }
        if !root.can_build && self.there.finished.is_none() {
            notes.push((PackTone::Plain, "This copy has no source to make the pack with: `sb4 build --hd` in a copy with the source makes it.".to_string()));
        }
        if let Some(why) = blocked {
            notes.push((PackTone::Warn, why.to_string()));
        }
        // The buttons.
        let free = blocked.is_none() && self.removing.is_none();
        let main = if self.job.is_some() {
            Some(("Stop".to_string(), self.job.as_ref().is_some_and(|j| !j.stopping)))
        } else if self.waiting.is_some() {
            Some(("Build Now".to_string(), free))
        } else if root.can_build {
            Some((self.kind().button().to_string(), free && self.takes.is_some() && !self.lack_pending))
        } else {
            None
        };
        let remove = (!there.is_absent()).then(|| ("Uninstall".to_string(), free && self.job.is_none() && self.waiting.is_none()));
        Some(PackRow { notes, bar, main, remove })
    }
}

fn partial_words(p: &manage::Partial, beside: bool) -> String {
    if p.stale {
        return "A pack left by an older version is in the way: it is made again from the start.".to_string();
    }
    // (Whole sentences, so that each can be said in the other languages.)
    match (beside, p.progress) {
        (true, Some(done)) => format!(
            "A new one is not finished: {} of {} textures made. Continue goes on where it stopped; the pack in use stays until it is whole.",
            done.done, done.of
        ),
        (true, None) => format!("A new one is not finished: {} made so far. Continue goes on where it stopped; the pack in use stays until it is whole.", size_words(p.bytes)),
        (false, Some(done)) => format!("Not finished: {} of {} textures made. Continue goes on where it stopped.", done.done, done.of),
        (false, None) => format!("Not finished: {} made so far. Continue goes on where it stopped.", size_words(p.bytes)),
    }
}

/// The name of a version of the game as a sentence has it: "Europe".
fn version_name(game_id: &str) -> String {
    sb4_settings::Region::from_game_id(game_id).map_or_else(|| game_id.to_string(), |region| region.name().to_string())
}

/// What a pack lacks of a version's own textures, in a few words.
fn lack_words(lack: &Lack) -> String {
    let name = version_name(&lack.game_id);
    match lack.textures {
        Some(n) => format!("The pack lacks {n} textures of the version for {name}: Add Textures makes them."),
        None => format!("The pack was not made for the version for {name}: Add Textures makes the textures it has of its own."),
    }
}

/// The room a build asks for, as a size is told: "4.3 GB" (said in French as "4,3 Go").
fn room_words(takes: &Takes) -> String {
    format!("{:.1} GB", takes.room_gb)
}

/// What adding the textures `lack` names takes.
fn adding_words(takes: &Takes, lack: &Lack) -> String {
    let time = left_words(manage::adding_seconds(lack.texels.unwrap_or(0)));
    if takes.downloads.is_empty() {
        format!("Adding them takes about {time}, and about {} of room on the drive. The models are on the drive already.", room_words(takes))
    } else {
        format!("Adding them takes about {time}, about {} of room on the drive, and it downloads {} models ({}).", room_words(takes), takes.downloads.len(), size_words(takes.download_bytes()))
    }
}

fn takes_words(takes: &Takes) -> String {
    if takes.downloads.is_empty() {
        format!("Making it takes {HD_TIME_SHORT}, and about {} of room on the drive. The models are on the drive already.", room_words(takes))
    } else {
        format!(
            "Making it takes {HD_TIME_SHORT}, about {} of room on the drive, and it downloads {} models ({}).",
            room_words(takes),
            takes.downloads.len(),
            size_words(takes.download_bytes())
        )
    }
}

/// A time left as a build says it: to the minute from a minute and a half on.
fn left_words(seconds: u64) -> String {
    match seconds {
        0..=89 => format!("{seconds} s"),
        90..=5399 => format!("{} min", (seconds + 30) / 60),
        _ => format!("{} h {:02} min", seconds / 3600, seconds / 60 % 60),
    }
}

/// How a build is getting on: the bar's fill and its words.
fn job_words(job: &Job) -> (f32, String) {
    let elapsed = duration_words(job.started.elapsed().as_secs());
    match (job.phase, &job.making) {
        (Phase::Making, Some(m)) => {
            let words = match job.left() {
                Some(seconds) => format!("{} of {} textures, about {} left, {elapsed} so far", m.done, m.of, left_words(seconds)),
                None => format!("{} of {} textures, working out the time left, {elapsed} so far", m.done, m.of),
            };
            (m.fraction(), words)
        }
        (Phase::Downloading, _) => (0.0, format!("Downloading the models: {}, {elapsed} so far", job.news)),
        (Phase::Tool, _) => (0.0, format!("Building the pack builder with Cargo (the first time takes a while): {elapsed} so far")),
        _ => (0.0, format!("Starting: reading your game's textures and the models, {elapsed} so far")),
    }
}

// ---------------------------------------------------------------------------------------------
// In the launcher
// ---------------------------------------------------------------------------------------------

impl State {
    /// Why nothing about the pack can be started now: an update is being installed, and it
    /// builds the pack itself.
    fn hd_blocked(&self) -> Option<&'static str> {
        self.updates.build_note()
    }

    /// Whether a program of the game runs now: asked at most every two seconds.
    fn game_runs(&mut self) -> bool {
        if self.game_running {
            return true;
        }
        let now = Instant::now();
        match self.hd.game_seen {
            Some((at, runs)) if now.duration_since(at) < Duration::from_secs(2) => runs,
            _ => {
                let runs = self.game_process_up();
                self.hd.game_seen = Some((now, runs));
                runs
            }
        }
    }

    /// The rows of the Graphics page and the Updates screen about the pack.
    pub fn hd_row(&self) -> Option<PackRow> {
        let running = self.game_running || self.hd.game_seen.is_some_and(|(_, runs)| runs);
        self.hd.row(running, self.hd_blocked())
    }

    /// The Updates menu's line for the pack: its state in a word or two, or nothing where this
    /// copy has no place for a pack.
    pub fn hd_menu_value(&self) -> Option<String> {
        let root = self.hd.root.as_ref()?;
        let there = &self.hd.there;
        Some(if let Some(job) = &self.hd.job {
            match (&job.making, job.phase) {
                (Some(m), Phase::Making) => format!("{} %", (m.fraction() * 100.0).round() as u32),
                _ => "Building".to_string(),
            }
        } else if self.hd.waiting.is_some() {
            "Waiting".to_string()
        } else if there.partial.is_some() {
            "Not finished".to_string()
        } else {
            match &there.finished {
                Some(f) if f.adding => "Not finished".to_string(),
                Some(f) if f.up_to_date() && self.hd.lacks() => "Add textures".to_string(),
                Some(f) if f.up_to_date() => "Installed".to_string(),
                Some(_) => "Older".to_string(),
                None if root.can_build || !there.is_absent() => "Not installed".to_string(),
                None => return None,
            }
        })
    }

    /// The Updates menu's line for the pack was chosen: what can be done with it.
    pub fn hd_menu_pressed(&mut self) {
        self.hd.focus = 0;
        self.hd.ask = Some(Ask::Manage);
    }

    /// A button of the Graphics page's rows.
    pub fn hd_pressed(&mut self, press: PackPress) {
        self.hd.want = Some(match press {
            PackPress::Main => Want::Main,
            PackPress::Remove => Want::Remove,
        });
    }

    /// Starts the build as if its question had been answered Yes (for timing a build unattended:
    /// `--start hd-build`).
    pub fn hd_build_now(&mut self) {
        self.hd.want = Some(Want::BuildNow);
    }

    /// A question is up over the screens.
    pub fn hd_question_up(&self) -> bool {
        self.hd.ask.is_some()
    }

    /// Looks at the folders when asked (and now and then while the screens are open), takes in
    /// what the build says, acts on the buttons and starts a build that waited for the game.
    pub fn tick_hd(&mut self, now: f64) {
        let _ = now;
        if self.hd.root.is_none() || self.hd.pretended {
            return;
        }
        self.hd_take_looks();
        self.hd_take_job();
        self.hd_pause_for_game();
        self.hd_take_removal();
        match self.hd.want.take() {
            Some(Want::Main) => self.hd_main_pressed(),
            Some(Want::Remove) => self.hd_remove_pressed(),
            Some(Want::BuildNow) => {
                self.hd.despite_game = self.game_runs();
                self.hd_begin(self.hd.waiting.unwrap_or_else(|| self.hd.kind()));
            }
            None => {}
        }
        // (The game it went on beside has ended: the next one pauses it as any does.)
        if self.hd.despite_game && !self.game_runs() {
            self.hd.despite_game = false;
        }
        // (Not while an update is making the pack itself: it goes on when that is over.)
        if let Some(kind) = self.hd.waiting
            && self.hd.job.is_none()
            && !self.game_runs()
            && self.hd_blocked().is_none()
        {
            self.hd.waiting = None;
            self.hd_begin(kind);
        }
        if self.hd.take_changed() {
            self.hd_changed();
        }
    }

    /// Stops a build whose program is using the graphics card when a game starts, and has it go
    /// on when the game ends. Both on the card, the build made the game's frames uneven (see
    /// PLAN.md, "Performance"), and the game is what the player is here for. What the build made
    /// is kept, so only the textures it was in the middle of and the loading of its networks
    /// (half a minute) are lost.
    fn hd_pause_for_game(&mut self) {
        let on_the_card = self.hd.job.as_ref().is_some_and(|job| !job.stopping && !job.pretend && matches!(job.phase, Phase::Starting | Phase::Downloading | Phase::Making));
        if on_the_card && !self.hd.despite_game && self.game_runs() {
            if let Some(job) = &mut self.hd.job {
                job.stop_now();
            }
            self.hd.paused_for_game = true;
        }
    }

    /// Notes at the screens that the pack may be another now: the launcher's pictures and the
    /// choice updates are made by.
    pub(crate) fn hd_changed(&mut self) {
        self.refresh_checks();
        if let Some(host) = &self.host {
            self.hd_pack = host.hd_pack();
        } else if let Some(dir) = crate::state::launcher_dir() {
            self.hd_pack = crate::state::find_hd_pack(&dir);
        }
        self.use_hd_pack();
        self.updates.reread_choices();
    }

    /// Called as the Graphics page or the Updates screen is drawn: looks again at what is on the
    /// drive when it has not been for a while.
    pub fn hd_seen(&mut self) {
        if self.hd.root.is_some() && !self.hd.pretended && self.hd.looking.is_none() && self.hd.job.is_none() && self.hd.looked.is_none_or(|at| at.elapsed() >= LOOK_AGAIN) {
            self.hd.look_again = true;
        }
    }

    fn hd_take_looks(&mut self) {
        while let Some(rx) = &self.hd.looking {
            match rx.try_recv() {
                Ok(Look::There { there, takes, free_gb, swap_waits }) => {
                    self.hd.lack_pending = self.hd.lack_asked.is_none() && there.finished.as_ref().is_some_and(|f| f.up_to_date());
                    self.hd.there = there;
                    self.hd.takes = Some(takes);
                    self.hd.free_gb = free_gb;
                    self.hd.swap_waits = swap_waits;
                }
                Ok(Look::Lack { lack, adding, lack_asked }) => {
                    // A look begun before the files were changed answers for the old ones: asked again.
                    let stale = self.hd.look_again;
                    self.hd.lack = lack.filter(|_| !stale);
                    self.hd.adding = adding.filter(|_| !stale);
                    self.hd.lack_asked = lack_asked;
                    self.hd.lack_pending = false;
                    self.hd.looked = Some(Instant::now());
                    self.hd.looking = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.hd.lack_pending = false;
                    self.hd.looking = None;
                }
            }
        }
        if self.hd.look_again && self.hd.looking.is_none() {
            let Some(root) = self.hd.root.clone() else { return };
            self.hd.look_again = false;
            let (tx, rx) = channel();
            self.hd.looking = Some(rx);
            let version = self.hd_version();
            let asked = self.hd.lack_asked.clone();
            let over = self.hd.lack_override.clone();
            let kept = self.settings_path.with_file_name(LACK_FILE);
            std::thread::spawn(move || {
                // What an earlier removal could not delete goes now, if it can; and a swap of the
                // pack's folders that was cut off is finished, so that the pack there is shows as one.
                manage::sweep(&root.dir);
                let swap_waits = manage::finish_swap(&root.dir);
                let there = manage::inspect(&root.dir);
                let takes = manage::takes(&root.dir, &there);
                let _ = tx.send(Look::There { there: there.clone(), takes, free_gb: free_space_gb(&root.dir), swap_waits });
                let (lack, adding, lack_asked) = look_for_lack(&root, &there, version, asked, over, &kept);
                let _ = tx.send(Look::Lack { lack, adding, lack_asked });
            });
        }
    }

    fn hd_take_job(&mut self) {
        let Some(job) = self.hd.job.as_mut().filter(|job| !job.pretend) else { return };
        let mut ended = None;
        loop {
            match job.rx.try_recv() {
                Ok(Event::Step(index)) => job.phase = if index == 0 { Phase::Tool } else { Phase::Starting },
                Ok(Event::Line(line)) => job.feed(&line),
                Ok(Event::Ended(how)) => {
                    ended = Some(how);
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    ended = Some(Ended::Could("The build stopped unexpectedly. See the log.".to_string()));
                    break;
                }
            }
        }
        let Some(how) = ended else { return };
        let Some(job) = self.hd.job.take() else { return };
        let seconds = job.started.elapsed().as_secs();
        let needed = self.hd.takes.as_ref().map_or(manage::PACK_ROOM_GB, |t| t.room_gb);
        let free = self.hd.root.as_ref().and_then(|r| free_space_gb(&r.dir));
        let adding = job.kind == BuildKind::Add;
        let added = self.hd.lack.clone().filter(|_| adding);
        self.hd.outcome = Some(match how {
            Ended::Done => match added {
                Some(lack) => Outcome::Added { textures: lack.textures, game_id: lack.game_id, seconds },
                None => Outcome::Made { textures: None, seconds },
            },
            Ended::Stopped => Outcome::Stopped,
            Ended::Failed => Outcome::Failed(explain_failure(&job.tail, free, needed)),
            Ended::Could(why) => Outcome::Failed(why),
        });
        // A build that was stopped for the game goes on when the game ends (a build that ended by
        // itself first, or failed, is what it is).
        let paused = std::mem::take(&mut self.hd.paused_for_game);
        if let (Some(Outcome::Made { .. } | Outcome::Added { .. }), Some(root)) = (&self.hd.outcome, &self.hd.root) {
            // What was made is what updates keep up to date from now on.
            let mut choices = Choices::read(&root.dir);
            choices.set(Part::Hd, true);
            if let Err(e) = choices.write(&root.dir) {
                self.updates.choices_error = Some(format!("Could not keep the choice in {}: {e}", Choices::path(&root.dir).display()));
            }
        }
        self.hd.changed = true;
        self.hd.look_again = true;
        // The count of textures of the pack that is there now.
        if let Some(root) = self.hd.root.clone() {
            let there = manage::inspect(&root.dir);
            if let (Some(Outcome::Made { textures, .. }), Some(finished)) = (&mut self.hd.outcome, &there.finished) {
                *textures = Some(finished.textures);
            }
            self.hd.there = there;
        }
        if paused && matches!(self.hd.outcome, Some(Outcome::Stopped)) {
            self.hd.outcome = None;
            // A new pack that was finished and in its place already (its maps were being made) is
            // not made from nothing again: what is left is done to it where it is.
            let finished = job.again && job.counted.is_some() && self.hd.there.partial.is_none();
            let again = job.again && !finished;
            let whole = self.hd.there.finished.as_ref().is_some_and(|f| f.up_to_date());
            self.hd.waiting = Some(if whole && !again { BuildKind::Add } else { self.hd.kind() });
            self.hd.resume = Some(again);
            self.hd.was_paused = true;
        }
    }

    fn hd_take_removal(&mut self) {
        let Some(rx) = &self.hd.removing else { return };
        match rx.try_recv() {
            Ok(result) => {
                self.hd.removing = None;
                self.hd.outcome = Some(match result {
                    Ok(removed) => Outcome::Removed(removed),
                    Err(why) => Outcome::Failed(why),
                });
                self.hd.changed = true;
                self.hd.look_again = true;
                // The pack is not there at once for the rows either.
                if let Some(root) = self.hd.root.clone() {
                    self.hd.there = manage::inspect(&root.dir);
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.hd.removing = None;
                self.hd.outcome = Some(Outcome::Failed("Removing the pack stopped unexpectedly.".to_string()));
            }
        }
    }

    fn hd_main_pressed(&mut self) {
        if let Some(job) = &mut self.hd.job {
            // Stop ends it at once, and says so: nothing is lost that cannot be gone on with.
            job.stop_now();
            return;
        }
        if self.hd.waiting.is_some() {
            self.hd.want = Some(Want::BuildNow);
            return;
        }
        if self.hd_blocked().is_some() || self.hd.removing.is_some() {
            return;
        }
        self.hd.focus = 0;
        self.hd.outcome = None;
        self.hd.ask = Some(Ask::Build(self.hd.kind()));
    }

    fn hd_remove_pressed(&mut self) {
        if self.hd.job.is_some() || self.hd_blocked().is_some() || self.hd.removing.is_some() || self.hd.there.is_absent() {
            return;
        }
        self.hd.focus = 1;
        self.hd.ask = Some(Ask::Uninstall);
    }

    /// Starts the build the player asked for: after the checks that save a long wait for an
    /// error that does not say what to do.
    fn hd_begin(&mut self, kind: BuildKind) {
        self.hd.waiting = None;
        self.hd.was_paused = false;
        self.hd.outcome = None;
        let resume = self.hd.resume.take();
        let Some(root) = self.hd.root.clone() else { return };
        let fail = |this: &mut State, why: &str| this.hd.outcome = Some(Outcome::Failed(why.to_string()));
        if !root.can_build {
            return fail(self, "This copy has no source to make the pack with: `sb4 build --hd` in a copy with the source makes it.");
        }
        // (A test's own builder needs none.)
        let cargo = match git::find_cargo() {
            Some(cargo) => cargo,
            None if self.hd.commands_override.is_some() => PathBuf::new(),
            None => return fail(self, "Rust (Cargo) was not found, and the pack builder is built with it. Install it from rustup.rs, or run the setup program again, then try again."),
        };
        let extracted = match self.hd_extracted() {
            Ok(dir) => dir,
            Err(why) => return fail(self, &why),
        };
        // Look at the drive now, not as it was a while ago.
        let there = manage::inspect(&root.dir);
        let takes = match (kind, &self.hd.lack) {
            (BuildKind::Add, Some(lack)) => manage::takes_adding(&root.dir, lack.texels.unwrap_or(0)),
            (BuildKind::Add, None) if resume.is_some() => manage::takes_adding(&root.dir, 0),
            (BuildKind::Continue, Some(lack)) if adds_on(&there) => manage::takes_adding(&root.dir, lack.texels.unwrap_or(0)),
            _ => manage::takes(&root.dir, &there),
        };
        if let Some(free) = free_space_gb(&root.dir).filter(|free| *free < takes.room_gb) {
            let why = format!("There is not enough room on the drive: {free:.1} GB free, and making the pack needs about {:.1} GB. Free some space and try again.", takes.room_gb);
            return fail(self, &why);
        }
        self.hd.there = there;
        self.hd.takes = Some(takes);
        let limit = self.hd.limit.clone().or_else(|| std::env::var("SB4_HD_LIMIT").ok()).filter(|v| v.parse::<usize>().is_ok());
        let again = resume.unwrap_or_else(|| self.hd.again(kind));
        let commands = match self.hd.commands_override.clone() {
            Some(commands) => commands,
            None => build_commands(&root.dir, &cargo, &extracted, again, limit.as_deref()),
        };
        let log = self.settings_path.parent().map(|dir| dir.join("hd-pack.log")).and_then(|path| std::fs::File::create(path).ok());
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || run(commands, flag, tx));
        self.hd.job = Some(Job { rx, stop, kind, again, started: Instant::now(), phase: Phase::Tool, making: None, counted: None, news: String::new(), tail: Vec::new(), stopping: false, log, pretend: false });
    }

    /// The folder of the player's game files and the game ID in it, when it is a version of the
    /// game that is known (the pack is made for the version of the files it is made from).
    fn hd_version(&self) -> Option<(PathBuf, String)> {
        let game = self.settings.game.extracted_dir.as_deref().and_then(crate::gamefiles::GameDir::locate)?;
        let id = game.game_id().filter(|id| sb4_settings::Region::from_game_id(id).is_some())?;
        Some((game.root()?.to_path_buf(), id))
    }

    /// The player's own game files, which the pack is made from.
    fn hd_extracted(&self) -> Result<PathBuf, String> {
        use crate::gamefiles::{Check, GameDir, check_extracted_dir};
        let chosen = self.settings.game.extracted_dir.as_deref();
        let Some(game) = chosen.and_then(GameDir::locate) else {
            return Err("The pack is made from your own game files, so choose your extracted game folder on the Game Files screen first.".to_string());
        };
        match (check_extracted_dir(chosen), game.root()) {
            (Check::Bad(why) | Check::Warn(why), _) => Err(format!("The pack is made from your own game files. {why}")),
            (_, Some(dir)) => Ok(dir.to_path_buf()),
            (_, None) => Err("The pack is made from your own game files, and the chosen folder has no 'sys' folder. Extract the game again.".to_string()),
        }
    }

    /// The questions over the screens.
    pub fn draw_hd_overlays(&mut self, ctx: &egui::Context, cx: &crate::ui::Cx) {
        let Some(ask) = self.hd.ask.clone() else { return };
        if ask == Ask::Manage {
            return self.draw_hd_manage(ctx, cx);
        }
        let there = self.hd.there.clone();
        let mut lines: Vec<String> = Vec::new();
        let (title, buttons): (&str, [&str; 2]) = match &ask {
            Ask::Manage => return,
            Ask::Build(kind) => {
                match kind {
                    BuildKind::Install => lines.push("It upscales every texture of your game on the graphics card, from your own game files.".to_string()),
                    BuildKind::Rebuild => {
                        lines.push("It makes the whole pack again from your own game files. The pack in use stays in use until the new one is whole.".to_string());
                    }
                    BuildKind::Continue => {
                        let done = there.partial.as_ref().and_then(|p| p.progress).map(|p| format!(" {} of {} textures are made.", p.done, p.of)).unwrap_or_default();
                        lines.push(format!("It goes on where it stopped.{done}"));
                    }
                    BuildKind::Add => {
                        let name = self.hd.lack.as_ref().map(|lack| version_name(&lack.game_id)).unwrap_or_default();
                        lines.push(format!("It makes copies, from your own game files, of the textures of the version for {name} that the pack has none of, and adds them to the pack."));
                    }
                }
                lines.extend(self.hd.build_words(*kind));
                if *kind == BuildKind::Add {
                    lines.push("The textures that are in the pack stay as they are. A game that is running shows the new ones when it is started again.".to_string());
                }
                lines.push("You can use the launcher meanwhile.".to_string());
                (
                    match kind {
                        BuildKind::Install => "Install the HD texture pack?",
                        BuildKind::Rebuild => "Make the HD texture pack again?",
                        BuildKind::Continue => "Finish the HD texture pack?",
                        BuildKind::Add => "Add the textures of this version?",
                    },
                    [kind.button(), "Cancel"],
                )
            }
            Ask::WaitForGame(_) => {
                lines.push("Making the pack uses the same graphics card as the game, so both would be slow.".to_string());
                lines.push("The build can wait until the game has ended, and start by itself then.".to_string());
                ("The game is running", ["Wait for the Game", "Cancel"])
            }
            Ask::Uninstall => {
                let size = size_words(there.pack_bytes());
                lines.push(format!("It removes the pack ({size}) and what is left of an unfinished one."));
                lines.push("The game and the launcher use the game's own textures from then on, also while the game runs, and updates do not make the pack again.".to_string());
                lines.push("Your own texture pack folder and texture dumps are not touched.".to_string());
                ("Uninstall the HD texture pack?", ["Uninstall", "Keep It"])
            }
            Ask::Models => {
                lines.push(format!("They are {} that were downloaded to make the pack, and nothing else uses them.", size_words(there.models_bytes)));
                lines.push("Making the pack again downloads them again.".to_string());
                ("Remove the models too?", ["Remove Them", "Keep Them"])
            }
        };
        let below = crate::app::below_title(ctx, cx);
        let answer = sb4_look::settings::question(ctx, cx, below, "hd_ask", title, &lines, buttons, &mut self.hd.focus);
        let Some(yes) = answer else { return };
        self.hd.ask = None;
        match (ask, yes) {
            (Ask::Build(kind), true) => {
                self.hd.resume = None;
                if self.game_runs() {
                    self.hd.focus = 0;
                    self.hd.ask = Some(Ask::WaitForGame(kind));
                } else {
                    self.hd_begin(kind);
                }
            }
            (Ask::WaitForGame(kind), true) => self.hd.waiting = Some(kind),
            (Ask::Uninstall, true) => {
                if self.hd.there.models_bytes > 0 {
                    self.hd.focus = 1;
                    self.hd.ask = Some(Ask::Models);
                } else {
                    self.hd_uninstall(false);
                }
            }
            (Ask::Models, models) => self.hd_uninstall(models),
            _ => {}
        }
    }

    /// The pack as a whole, over the Updates screen: what is there and what making it takes, with
    /// the buttons of the Graphics page's rows.
    fn draw_hd_manage(&mut self, ctx: &egui::Context, cx: &crate::ui::Cx) {
        let running = self.game_running || self.hd.game_seen.is_some_and(|(_, runs)| runs);
        let Some(row) = self.hd.row(running, self.hd_blocked()) else {
            self.hd.ask = None;
            return;
        };
        let mut lines: Vec<String> = row.notes.iter().filter(|(tone, _)| *tone != PackTone::Plain || row.bar.is_none()).map(|(_, text)| text.clone()).take(3).collect();
        if let Some((_, words)) = &row.bar {
            lines.insert(0, words.clone());
        }
        let main = row.main.clone().unwrap_or_default();
        let remove = row.remove.clone().unwrap_or_default();
        let (main_label, remove_label) = (main.0.clone(), if remove.0.is_empty() { "Uninstall".to_string() } else { remove.0.clone() });
        let buttons = [(main_label.as_str(), main.1 && row.main.is_some()), (remove_label.as_str(), remove.1 && row.remove.is_some()), ("Close", true)];
        if !buttons[self.hd.focus.min(2)].1 {
            self.hd.focus = 2;
        }
        let below = crate::app::below_title(ctx, cx);
        let Some(chosen) = sb4_look::settings::choose(ctx, cx, below, "hd_manage", "HD texture pack", &lines, &buttons, &mut self.hd.focus) else { return };
        self.hd.ask = None;
        match chosen {
            0 => self.hd.want = Some(Want::Main),
            1 => self.hd.want = Some(Want::Remove),
            _ => {}
        }
    }

    /// Removes the pack on a thread of its own: it is thousands of files.
    fn hd_uninstall(&mut self, models: bool) {
        let Some(root) = self.hd.root.clone() else { return };
        // At once for the launcher's own pictures; the files go behind them.
        crate::formats::hd::use_pack(None);
        self.hd_pack = None;
        self.hd.outcome = None;
        let (tx, rx) = channel();
        self.hd.removing = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(manage::uninstall(&root.dir, models));
        });
    }
}

/// What the finished pack lacks of the version of the game files chosen (`version`: the folder and
/// the game ID), and what adding it takes. Asked of the pack builder, which reads the game's files
/// (a few seconds, of the whole processor), so the answer is kept for as long as the files chosen,
/// the pack and the builder stay as they are (`asked`; and in the file `kept`, for the next time
/// the launcher is started, which is as a rule just before the game loads). A pack that is not as the builder makes it now is made again whole, and
/// says nothing of it.
fn look_for_lack(
    root: &Root,
    there: &Inspection,
    version: Option<(PathBuf, String)>,
    asked: Option<(String, Option<Lack>)>,
    over: Option<Option<Lack>>,
    kept: &Path,
) -> (Option<Lack>, Option<Takes>, Option<(String, Option<Lack>)>) {
    let finished = there.finished.as_ref().filter(|f| f.up_to_date());
    let (Some(finished), Some((extracted, game_id)), true) = (finished, version, root.can_build) else { return (None, None, None) };
    let lack = match over {
        Some(lack) => lack,
        None => {
            let pack = sb4_hd::pack_dir_in_checkout(&root.dir);
            let made = std::fs::read_to_string(pack.join(sb4_hd::MANIFEST)).unwrap_or_default();
            let builder = manage::builder_in_checkout(&root.dir);
            let of = |path: &Path| std::fs::metadata(path).map(|m| (m.len(), m.modified().ok())).ok();
            let files = [builder.clone(), extracted.join("sys").join("fst.bin"), extracted.join("sys").join("main.dol")].map(|path| of(&path));
            let sign = format!("{}|{game_id}|{made}|{}|{}|{files:?}", extracted.display(), finished.bytes, std::fs::metadata(pack.join(sb4_hd::manage::MADE_NOTE)).map_or(0, |m| m.len()));
            match asked {
                Some((then, lack)) if then == sign => return with_adding(root, lack.clone(), Some((then, lack))),
                _ => {
                    if let Some(lack) = lack_kept(kept, &sign) {
                        return with_adding(root, lack.clone(), Some((sign, lack)));
                    }
                    // (Only the builder's own answer is kept in the file, not the guess made
                    // without it.)
                    let told = builder.is_file().then(|| manage::told_lacking(&builder, &root.dir, &extracted)).flatten();
                    if let Some(lack) = &told {
                        keep_lack(kept, &sign, lack.as_ref());
                    }
                    let lack = told.unwrap_or_else(|| manage::lacking_by_manifest(&game_id, finished));
                    return with_adding(root, lack.clone(), Some((sign, lack)));
                }
            }
        }
    };
    with_adding(root, lack, None)
}

/// The file beside the settings that keeps what the pack lacks from one start to the next.
const LACK_FILE: &str = "hd-pack-lack.txt";

/// The answer in the file `kept`, if it was for this `sign`.
fn lack_kept(kept: &Path, sign: &str) -> Option<Option<Lack>> {
    let text = std::fs::read_to_string(kept).ok()?;
    let (of, answer) = text.trim_end().split_once('\n')?;
    if of.trim() != sign_words(sign) {
        return None;
    }
    if answer.trim() == "nothing" {
        return Some(None);
    }
    let mut parts = answer.split_whitespace();
    let (textures, texels, game_id) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.to_string());
    Some(Some(Lack { game_id, textures: Some(textures), texels: Some(texels) }))
}

fn keep_lack(kept: &Path, sign: &str, lack: Option<&Lack>) {
    let answer = match lack {
        Some(Lack { game_id, textures: Some(textures), texels: Some(texels) }) => format!("{textures} {texels} {game_id}"),
        Some(_) => return,
        None => "nothing".to_string(),
    };
    let _ = std::fs::write(kept, format!("{}\n{answer}\n", sign_words(sign)));
}

/// A sign as one short line.
fn sign_words(sign: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    sign.hash(&mut hasher);
    format!("{:016x} {}", hasher.finish(), sign.len())
}

fn with_adding(root: &Root, lack: Option<Lack>, asked: Option<(String, Option<Lack>)>) -> (Option<Lack>, Option<Takes>, Option<(String, Option<Lack>)>) {
    let adding = lack.as_ref().map(|lack| manage::takes_adding(&root.dir, lack.texels.unwrap_or(0)));
    (lack, adding, asked)
}

impl Job {
    /// Ends the build now (what it made is kept, and it goes on from there next time).
    pub fn stop_now(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stopping = true;
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // The launcher closing, or the build being left: the thread ends the programs.
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The states [`pretend`] knows.
pub const PRETENDS: &[&str] = &[
    "none",
    "installed",
    "older",
    "partial",
    "partial-size",
    "replacing",
    "tool",
    "downloading",
    "starting",
    "making",
    "making-first",
    "stopping",
    "waiting",
    "failed",
    "failed-other",
    "stopped",
    "made",
    "removed",
    "lacking",
    "lacking-unknown",
    "adding",
    "added",
    "added-running",
    "asking-manage",
    "asking-install",
    "asking-rebuild",
    "asking-continue",
    "asking-add",
    "asking-game",
    "asking-uninstall",
    "asking-models",
];

/// Shows the pack's rows in a state that is hard to reach (for pictures and the checks of how
/// the words fit): none, installed, older, partial, replacing, tool, downloading, starting,
/// making, stopping, waiting, failed, stopped, made, removed, lacking (the pack lacks the textures of
/// the version of the game files, with how many and without), adding, added, added-running (the game
/// runs), and the questions asking-manage, asking-install, asking-rebuild, asking-continue, asking-add,
/// asking-game, asking-uninstall, asking-models.
pub fn pretend(manager: &mut Manager, name: &str) -> bool {
    use manage::{Finished, Partial, Progress};
    let finished = |recipe| Finished { textures: 3399, bytes: 1_310_000_000, recipe: Some(recipe), versions: vec!["SB4E01".to_string()], adding: false };
    let lack = Lack { game_id: "SB4P01".to_string(), textures: Some(165), texels: Some(4_631_040) };
    let partial = |progress| Partial { progress, bytes: 1_100_000_000, stale: false };
    let begun = Some(Progress { done: 1207, of: 3553 });
    let all: Vec<(&'static str, u64)> = manage::MODELS.to_vec();
    let mut there = Inspection { finished: None, partial: None, models_bytes: 276_000_000 };
    let mut takes = Takes { room_gb: manage::PACK_ROOM_GB, downloads: Vec::new() };
    let mut lacking = None;
    let mut adding = None;
    let mut job = None;
    let mut waiting = None;
    let mut outcome = None;
    let mut ask = None;
    let making = |done| Making { done, of: 3553, texels: (done as f64 * 0.016, 58.6), left: Some(2520) };
    let running = |kind, phase, making: Option<Making>, news: &str, stopping| {
        let (_, rx) = channel();
        Job {
            rx,
            stop: Arc::new(AtomicBool::new(false)),
            kind,
            again: false,
            started: Instant::now() - Duration::from_secs(754),
            phase,
            making,
            counted: None,
            news: news.to_string(),
            tail: Vec::new(),
            stopping,
            log: None,
            pretend: true,
        }
    };
    match name {
        "none" => {
            there.models_bytes = 0;
            takes = Takes { room_gb: manage::PACK_ROOM_GB + 0.28 + manage::BUILDER_ROOM_GB, downloads: all };
        }
        "installed" => there.finished = Some(finished(manage::PACK_RECIPE)),
        "older" => there.finished = Some(finished(7)),
        "partial" => there.partial = Some(partial(begun)),
        "partial-size" => there.partial = Some(partial(None)),
        "replacing" => {
            there.finished = Some(finished(manage::PACK_RECIPE));
            there.partial = Some(partial(begun));
        }
        "tool" => job = Some(running(BuildKind::Install, Phase::Tool, None, "burn v0.22.1", false)),
        "downloading" => {
            takes.downloads = all;
            job = Some(running(BuildKind::Install, Phase::Downloading, None, "4x-PBRify_UpscalerV4.safetensors", false));
        }
        "starting" => job = Some(running(BuildKind::Install, Phase::Starting, None, "", false)),
        "making" => {
            there.partial = Some(partial(begun));
            job = Some(running(BuildKind::Continue, Phase::Making, Some(making(1207)), "", false));
        }
        "making-first" => job = Some(running(BuildKind::Install, Phase::Making, Some(Making { left: None, ..making(3) }), "", false)),
        "stopping" => job = Some(running(BuildKind::Rebuild, Phase::Making, Some(making(2900)), "", true)),
        "waiting" => {
            there.partial = Some(partial(begun));
            waiting = Some(BuildKind::Continue);
        }
        "failed" => {
            outcome = Some(Outcome::Failed("There is not enough room on the drive: 1.5 GB free, and making the pack needs about 5.1 GB. Free some space and try again.".to_string()));
        }
        "failed-other" => outcome = Some(Outcome::Failed(explain_failure(&["error: something nobody foresaw".to_string()], None, 4.0))),
        "stopped" => {
            there.partial = Some(partial(begun));
            outcome = Some(Outcome::Stopped);
        }
        "made" => {
            there.finished = Some(finished(manage::PACK_RECIPE));
            outcome = Some(Outcome::Made { textures: Some(3399), seconds: 3012 });
        }
        "removed" => outcome = Some(Outcome::Removed(Removed { bytes: 1_310_000_000, left_in_use: 2, ..Removed::default() })),
        "asking-manage" => {
            there.finished = Some(finished(manage::PACK_RECIPE));
            ask = Some(Ask::Manage);
        }
        "asking-install" => ask = Some(Ask::Build(BuildKind::Install)),
        "asking-rebuild" => {
            there.finished = Some(finished(manage::PACK_RECIPE));
            ask = Some(Ask::Build(BuildKind::Rebuild));
        }
        "asking-continue" => {
            there.partial = Some(partial(begun));
            ask = Some(Ask::Build(BuildKind::Continue));
        }
        "lacking" | "lacking-unknown" | "adding" | "added" | "added-running" | "asking-add" => {
            there.finished = Some(finished(manage::PACK_RECIPE));
            let lack = if name == "lacking-unknown" { Lack { textures: None, texels: None, ..lack } } else { lack };
            adding = Some(manage::takes_adding(Path::new("."), lack.texels.unwrap_or(0)));
            match name {
                "adding" => {
                    let making = Making { done: 3540, of: 3682, texels: (1.4, 4.6), left: Some(190) };
                    job = Some(running(BuildKind::Add, Phase::Making, Some(making), "", false));
                }
                "added" | "added-running" => outcome = Some(Outcome::Added { textures: lack.textures, game_id: lack.game_id.clone(), seconds: 281 }),
                "asking-add" => ask = Some(Ask::Build(BuildKind::Add)),
                _ => {}
            }
            lacking = Some(lack);
            if name == "added" || name == "added-running" {
                // (Made: nothing is lacking now.)
                lacking = None;
            }
        }
        "asking-game" => ask = Some(Ask::WaitForGame(BuildKind::Install)),
        "asking-uninstall" => {
            there.finished = Some(finished(manage::PACK_RECIPE));
            ask = Some(Ask::Uninstall);
        }
        "asking-models" => {
            there.finished = Some(finished(manage::PACK_RECIPE));
            ask = Some(Ask::Models);
        }
        _ => return false,
    }
    manager.root = Some(Root { dir: PathBuf::from("."), can_build: true });
    manager.pretended = true;
    manager.there = there;
    manager.takes = Some(takes);
    manager.lack = lacking;
    manager.adding = adding;
    manager.job = job;
    manager.waiting = waiting;
    manager.outcome = outcome;
    manager.focus = 0;
    manager.ask = ask;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the launcher says of the pack and NVIDIA's kit comes from constants shared with the
    /// setup tool: one changed there without its line in the table would be English inside a
    /// French or Spanish sentence.
    #[test]
    fn the_shared_texts_are_translated() {
        use sb4_hd::choices::{DLSS_GIVES, DLSS_NOTICE, HD_TIME, HD_TIME_SHORT};
        use sb4_settings::Language;
        for text in [DLSS_GIVES, DLSS_NOTICE, HD_TIME, HD_TIME_SHORT] {
            for language in [Language::French, Language::Spanish] {
                assert_ne!(sb4_look::words::say_in(language, text), text, "{text:?} is English in {language:?}");
            }
        }
    }

    #[test]
    fn a_tiny_first_sample_does_not_predict_days_of_work() {
        let Line::Making(early) = parse_line("[hd-pack] 388/3553 textures, 0.1/200.0 M texels, 6 min so far, about 9935 min left") else { panic!() };
        assert_eq!((early.done, early.of, early.left), (388, 3553, None));
        let Line::Making(later) = parse_line("[hd-pack] 450/3553 textures, 2.0/200.0 M texels, 8 min so far, about 230 min left") else { panic!() };
        assert_eq!(later.left, Some(230 * 60));
    }

    #[test]
    fn the_builders_lines_are_read() {
        assert_eq!(
            parse_line("[hd-pack] 1204/4380 textures, 12.3/45.6 M texels, 5 min so far, about 40 min left"),
            Line::Making(Making { done: 1204, of: 4380, texels: (12.3, 45.6), left: Some(2400) })
        );
        assert_eq!(
            parse_line("[hd-pack] 4/9 textures, 0.1/0.5 M texels, 12 s so far, about 45 s left"),
            Line::Making(Making { done: 4, of: 9, texels: (0.1, 0.5), left: Some(45) })
        );
        assert_eq!(parse_line("[hd-pack] 4380 textures to upscale (45.6 M texels), 120 already done"), Line::Counted { todo: 4380, done: 120 });
        assert_eq!(
            parse_line("[hd-pack] downloading 4xHDcube3_500k.pth from https://example.org/x.pth"),
            Line::Downloading("4xHDcube3_500k.pth".to_string())
        );
        assert_eq!(parse_line("   Compiling burn v0.22.1"), Line::Compiling("burn v0.22.1".to_string()));
        assert!(matches!(parse_line("[hd-pack] models ready in 12 s"), Line::Other(_)));
        let fraction = Making { done: 1, of: 4, texels: (1.0, 4.0), left: None }.fraction();
        assert!((fraction - 0.25).abs() < 1e-6);
    }

    #[test]
    fn what_a_pack_lacks_is_kept_for_the_same_files_and_pack_only() {
        let dir = std::env::temp_dir().join(format!("sb4-lack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let kept = dir.join(LACK_FILE);
        assert_eq!(lack_kept(&kept, "one"), None);
        let lack = Lack { game_id: "SB4P01".into(), textures: Some(165), texels: Some(4_630_000) };
        keep_lack(&kept, "one", Some(&lack));
        assert_eq!(lack_kept(&kept, "one"), Some(Some(lack)));
        assert_eq!(lack_kept(&kept, "two"), None);
        keep_lack(&kept, "two", None);
        assert_eq!((lack_kept(&kept, "one"), lack_kept(&kept, "two")), (None, Some(None)));
        std::fs::write(&kept, "nonsense").unwrap();
        assert_eq!(lack_kept(&kept, "two"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failure_is_told_in_plain_words() {
        let tail = |text: &str| vec![text.to_string()];
        assert!(explain_failure(&tail("error: No space left on device (os error 28)"), Some(1.5), 4.3).contains("1.5 GB free"));
        assert!(explain_failure(&tail("error: failed to download from `https://index.crates.io/`"), None, 4.0).contains("network"));
        assert!(explain_failure(&tail("error: another build of the HD texture pack is at work in hd/pack"), None, 4.0).starts_with("Another build"));
        assert!(explain_failure(&tail("error: linker `link.exe` not found"), None, 4.0).contains("C++ build tools"));
        assert!(explain_failure(&tail("error: no game files (sys/main.dol and files/) in x"), None, 4.0).contains("Game Files"));
        let reset = "error: the graphics driver reset again (the device was lost), with the smallest pieces of work; the textures made are kept";
        assert!(explain_failure(&tail(reset), None, 4.0).contains("Update the graphics driver"));
        let went_on = "[hd-pack] the graphics driver reset as textures were made (the device was lost): going on where the build stopped";
        assert!(!explain_failure(&[went_on.to_string(), "error: something nobody foresaw".to_string()], None, 4.0).contains("graphics driver"));
        let other = explain_failure(&tail("error: something nobody foresaw"), None, 4.0);
        assert!(other.contains("something nobody foresaw") && other.ends_with("See the log."), "{other}");
    }

    #[test]
    fn a_time_left_is_told_to_the_minute_from_a_minute_and_a_half() {
        assert_eq!(left_words(45), "45 s");
        assert_eq!(left_words(89), "89 s");
        assert_eq!(left_words(2520), "42 min");
        assert_eq!(left_words(3 * 3600 + 25 * 60 + 40), "3 h 25 min");
    }

    #[test]
    fn sizes_are_told_in_plain_words() {
        assert_eq!(size_words(276_000_000), "276 MB");
        assert_eq!(size_words(3_900_000_000), "3.9 GB");
        assert_eq!(size_words(10), "1 MB");
    }

    #[test]
    fn the_root_is_the_checkout_or_the_folder_beside_the_launcher() {
        let dir = std::env::temp_dir().join(format!("sb4-hd-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let release = dir.join("target").join("release");
        std::fs::create_dir_all(&release).unwrap();
        assert_eq!(find_root(&release), None);
        std::fs::create_dir_all(release.join("hd")).unwrap();
        assert_eq!(find_root(&release), Some(Root { dir: release.clone(), can_build: false }));
        // A copy made by the setup program has the source and no history.
        std::fs::create_dir_all(dir.join("game")).unwrap();
        std::fs::create_dir_all(dir.join("tools").join("hd-pack")).unwrap();
        std::fs::write(dir.join("game").join("Cargo.toml"), b"x").unwrap();
        std::fs::write(dir.join("tools").join("hd-pack").join("Cargo.toml"), b"x").unwrap();
        assert_eq!(find_root(&release), Some(Root { dir: dir.clone(), can_build: true }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_build_commands_use_the_cargo_given_and_say_where_the_pack_goes() {
        // (Paths as each system writes them: elsewhere than on Windows a colon parts the PATH's
        // folders, so a folder of Windows' cannot be put on it.)
        let (root, cargo, extracted) = if cfg!(windows) {
            (Path::new("C:/games/faceship"), Path::new("C:/tools/cargo/bin/cargo.exe"), Path::new("C:/games/extracted"))
        } else {
            (Path::new("/games/faceship"), Path::new("/tools/cargo/bin/cargo"), Path::new("/games/extracted"))
        };
        let commands = build_commands(root, cargo, extracted, true, Some("5"));
        assert_eq!(commands.len(), 2);
        assert!(commands.iter().all(|c| c.program == cargo));
        let run: Vec<String> = commands[1].args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(run.contains(&"--again".to_string()) && run.windows(2).any(|w| w[0] == "--limit" && w[1] == "5"));
        assert!(run.iter().any(|a| a.replace('\\', "/").ends_with("hd/pack")) && run.iter().any(|a| a.replace('\\', "/").ends_with("hd/models")));
        // Built where it is looked for, in its own workspace's folder.
        let target = &commands[0].env.iter().find(|(name, _)| name == "CARGO_TARGET_DIR").unwrap().1;
        assert!(sb4_hd::manage::builder_in_checkout(root).starts_with(target), "{target}");
        let path = &commands[0].env.iter().find(|(name, _)| name == "PATH").unwrap().1;
        assert_eq!(std::env::split_paths(path).next().as_deref(), cargo.parent());
        let plain = build_commands(root, cargo, extracted, false, None);
        assert!(!plain[1].args.iter().any(|a| a == "--again" || a == "--limit"));
    }

    #[test]
    fn a_build_is_started_with_a_pipe_for_its_input_and_asked_to_end_when_it_closes() {
        let commands = build_commands(Path::new("C:/games/faceship"), Path::new("cargo"), Path::new("C:/games/extracted"), false, None);
        assert!(commands[1].args.iter().any(|a| a == "--watch-stdin"), "the builder watches its input");
        assert!(!commands[0].args.iter().any(|a| a == "--watch-stdin"), "(Cargo building the builder does not take it)");
        // The program is given a pipe that the launcher holds (the system closes it when the launcher
        // ends, however abruptly), not the null device, whose end is there at once.
        let (program, args): (&str, &[&str]) = if cfg!(windows) { ("cmd", &["/C", "exit 0"]) } else { ("sh", &["-c", "exit 0"]) };
        let command = BuildCommand { program: program.into(), args: args.iter().map(OsString::from).collect(), dir: std::env::temp_dir(), env: Vec::new(), step: None };
        let mut child = spawn(&command).unwrap();
        assert!(child.stdin.is_some());
        let _ = child.wait();
    }

    #[test]
    fn the_folders_a_texture_pack_has_for_the_versions_are_the_versions_game_ids() {
        let ids: Vec<&str> = sb4_settings::Region::ALL.iter().map(|region| region.game_id()).collect();
        assert_eq!(ids, sb4_hd::GAME_IDS);
        assert_eq!(sb4_hd::FIRST_VERSION, sb4_settings::GAME_ID, "a pack that does not say was made from the version the first builds were of");
        assert_eq!(version_name("SB4P01"), "Europe");
        assert_eq!(version_name("SB4W01"), "Asia");
    }

    #[test]
    fn the_main_button_goes_by_what_is_there() {
        let finished = |recipe| manage::Finished { textures: 10, bytes: 100, recipe, versions: Vec::new(), adding: false };
        let partial = |stale| manage::Partial { progress: None, bytes: 5, stale };
        let at = |finished: Option<manage::Finished>, partial: Option<manage::Partial>| BuildKind::of(&Inspection { finished, partial, models_bytes: 0 });
        assert_eq!(at(None, None), BuildKind::Install);
        assert_eq!(at(Some(finished(Some(manage::PACK_RECIPE))), None), BuildKind::Rebuild);
        assert_eq!(at(Some(finished(Some(7))), None), BuildKind::Rebuild);
        assert_eq!(at(None, Some(partial(false))), BuildKind::Continue);
        assert_eq!(at(Some(finished(Some(manage::PACK_RECIPE))), Some(partial(false))), BuildKind::Continue);
        assert_eq!(at(None, Some(partial(true))), BuildKind::Install);
        // One that was being added to is gone on with where it is, and not made again.
        let adding = |recipe| manage::Finished { adding: true, ..finished(Some(recipe)) };
        // What is left to add is little beside a whole pack: its own time is told, or none.
        let takes = || Some(Takes { room_gb: 0.2, downloads: Vec::new() });
        let mut hd = Manager { root: Some(Root { dir: PathBuf::new(), can_build: true }), takes: takes(), ..Manager::default() };
        hd.there = Inspection { finished: Some(adding(manage::PACK_RECIPE)), partial: None, models_bytes: 0 };
        let told = |hd: &Manager| hd.row(false, None).unwrap().notes.into_iter().map(|(_, text)| text).collect::<Vec<_>>().join("\n");
        assert!(told(&hd).contains("did not finish. Continue goes on") && !told(&hd).contains("takes about"), "{}", told(&hd));
        hd.lack = Some(Lack { game_id: "SB4P01".into(), textures: Some(40), texels: Some(1_000_000) });
        hd.adding = takes();
        assert!(told(&hd).contains("Adding them takes about") && !told(&hd).contains("Making it"), "{}", told(&hd));
        for recipe in [manage::PACK_RECIPE, 7] {
            let mut manager = Manager { there: Inspection { finished: Some(adding(recipe)), partial: None, models_bytes: 0 }, ..Manager::default() };
            assert_eq!(manager.kind_for_test(), BuildKind::Continue);
            assert!(!manager.again_for_test(BuildKind::Continue));
            manager.there.partial = Some(partial(false));
            assert_eq!((manager.kind_for_test(), manager.again_for_test(BuildKind::Continue)), (BuildKind::Continue, recipe == manage::PACK_RECIPE), "the new one beside it goes on");
        }
    }
}
