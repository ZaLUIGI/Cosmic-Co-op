//! Installing an update: fast-forward the checkout to the new version, then build it on this PC
//! with the project's own command (the game's program contains code made from the player's own
//! disc, so it can never be downloaded: it is made here). Each step stops safely at the first
//! failure and goes back to what was there before.

use super::git::{self, Found, Git, UpdateError};
use super::logic::{self, Aside, BuildLine, Follow, Progress};
use sb4_hd::choices::{Choices, Part, Wanted};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant, SystemTime};

/// The files an update keeps beside the settings file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    /// Everything the build said.
    pub log: PathBuf,
    /// Held while an update runs, here or in another launcher.
    pub lock: PathBuf,
    /// What an update that is not finished was going from and to.
    pub state: PathBuf,
}

impl Files {
    pub fn beside(settings: &Path) -> Files {
        let dir = settings.parent().map(Path::to_path_buf).unwrap_or_default();
        Files { log: dir.join("update.log"), lock: dir.join("update.lock"), state: dir.join("update-state.toml") }
    }

    /// Those of `copy` (a checkout, or a folder the setup program made): the settings may be shared
    /// by several copies, and what was broken off in one of them is no other's to go on with, so
    /// its note is in the copy itself.
    pub fn of(settings: &Path, copy: &Path) -> Files {
        let shared = Files::beside(settings);
        let files = Files { state: copy.join("target").join("update-state.toml"), ..shared.clone() };
        // A launcher from before kept it beside the settings: taken in by the copy whose programs
        // it names (or, where it names none, that has some aside).
        if !files.state.exists()
            && let Some(old) = Saved::read(&shared.state)
            && !Lock::fresh(&files.lock, LOCK_STALE)
        {
            let its_own = match &old.asides {
                Some(asides) => asides.iter().any(|aside| aside.original.starts_with(copy)),
                None => !logic::find_aside(&Plan::program_dirs(copy)).is_empty(),
            };
            if its_own {
                old.write(&files.state);
                if files.state.exists() {
                    let _ = std::fs::remove_file(&shared.state);
                }
            }
        }
        files
    }
}

/// How long a lock goes without a sign of life before the update holding it counts as gone.
pub(super) const LOCK_STALE: Duration = Duration::from_secs(45);
/// How often a running update shows it is alive, however long one of its steps takes.
const BEAT: Duration = Duration::from_secs(5);

/// The lock that lets only one update run at a time, also across two launchers: a file made
/// with "create new", kept fresh while the update runs and removed at its end. One left by a
/// launcher that died goes stale and is taken over.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
    /// Tells the thread that keeps the lock fresh to stop.
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Lock {
    pub fn acquire(path: &Path, stale: Duration) -> Result<Lock, UpdateError> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut file) => {
                    let _ = writeln!(file, "{}", std::process::id());
                    drop(file);
                    let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
                    let (flag, held) = (alive.clone(), path.to_path_buf());
                    // A step of the update (a slow fetch, say) can take longer than the lock stays
                    // fresh by itself, and another update must not take over meanwhile.
                    std::thread::spawn(move || {
                        let mut waited = Duration::ZERO;
                        while flag.load(std::sync::atomic::Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(250));
                            waited += Duration::from_millis(250);
                            if waited >= BEAT {
                                waited = Duration::ZERO;
                                Lock::touch(&held);
                            }
                        }
                    });
                    return Ok(Lock { path: path.to_path_buf(), alive });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !Lock::fresh(path, stale) {
                        Lock::take_over(path, stale);
                    } else {
                        return Err(UpdateError::Refused("Another update is already running, in this launcher or another. Wait for it to finish.".into()));
                    }
                }
                Err(e) => return Err(UpdateError::Other(format!("Could not start an update: {e}"))),
            }
        }
        Err(UpdateError::Refused("Another update is already running, in this launcher or another. Wait for it to finish.".into()))
    }

    /// Whether an update holds the lock `path` right now: it was kept fresh, by a launcher that
    /// still runs.
    pub fn fresh(path: &Path, stale: Duration) -> bool {
        let fresh = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .is_ok_and(|at| SystemTime::now().duration_since(at).map_or(true, |age| age < stale));
        fresh && std::fs::read_to_string(path).ok().and_then(|text| text.trim().parse::<u32>().ok()).is_none_or(process_alive)
    }

    /// Takes the stale lock `path` away: moved aside to a name of this launcher's own first, so
    /// that of two launchers that found it stale at once only one takes it, and the other does
    /// not remove the lock the first then made. (One found fresh once moved, made meanwhile by
    /// another, is put back where it was, if nothing has been made there since.)
    fn take_over(path: &Path, stale: Duration) {
        let nanos = SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let aside = path.with_extension(format!("stale-{}-{nanos}", std::process::id()));
        if std::fs::rename(path, &aside).is_err() {
            return;
        }
        if Lock::fresh(&aside, stale) {
            let _ = std::fs::hard_link(&aside, path);
        }
        let _ = std::fs::remove_file(&aside);
    }

    /// Shows the update is still alive.
    fn touch(path: &Path) {
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
            let _ = file.set_modified(SystemTime::now());
        }
    }
}

/// Whether the process `pid` still runs (or one that has taken its number since).
#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: the handle is checked and closed.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            // No process has that number; any other refusal is about one that is there.
            return GetLastError() != ERROR_INVALID_PARAMETER;
        }
        let running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        CloseHandle(process);
        running
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn process_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return true };
    // SAFETY: signal 0 only asks whether the process could be signalled.
    let reached = unsafe { libc::kill(pid, 0) } == 0;
    // A process of another user is there, but not to be signalled.
    reached || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Linux: its `/proc` entry is there, and it has not ended (a zombie, `Z`, has).
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn process_alive(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
    let state = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().next());
    !matches!(state, Some("Z" | "X"))
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.alive.store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What an update that has begun was going from and to, kept on disk so that a launcher that was
/// closed (or crashed) in the middle can go on or go back at its next start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub from: String,
    pub to: String,
    /// The release being installed, empty for a change of the main branch.
    #[serde(default)]
    pub tag: String,
    /// The build has begun, so that what is said of the game's program may be of a new one (as it
    /// may be where a launcher from before wrote the state, which does not say).
    #[serde(default = "begun")]
    pub built: bool,
    /// The programs moved aside so far, the way back; `None` in a state written by a launcher
    /// from before they were kept in it.
    #[serde(default)]
    pub asides: Option<Vec<Aside>>,
}

fn begun() -> bool {
    true
}

impl Saved {
    pub fn read(path: &Path) -> Option<Saved> {
        toml::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    pub(super) fn write(&self, path: &Path) {
        if let Ok(text) = toml::to_string_pretty(self) {
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(path, text);
        }
    }

    /// What it installs, for the screen.
    pub fn label(&self) -> String {
        if self.tag.is_empty() { self.to.chars().take(7).collect() } else { self.tag.clone() }
    }
}

/// The update that was broken off, if one was: a state is saved and nothing holds the lock.
pub fn interrupted(files: &Files) -> Option<Saved> {
    if Lock::fresh(&files.lock, LOCK_STALE) {
        return None;
    }
    Saved::read(&files.state)
}

/// A text file the build's output is written to, a line at a time.
pub(super) struct Log(Option<std::fs::File>);

impl Log {
    pub(super) fn open(path: &Path) -> Log {
        Log(std::fs::File::create(path).ok())
    }

    pub(super) fn line(&mut self, text: &str) {
        if let Some(file) = &mut self.0 {
            let _ = writeln!(file, "{text}");
        }
    }
}

/// Ends every program it has been given when it is closed, which is also when the launcher ends
/// in any way: an update broken off leaves no build running behind it.
#[cfg(windows)]
pub struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    pub fn new() -> Option<Job> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: plain Windows calls; the structure passed is the one the call names, fully zeroed
        // but for the one flag, and the handle is closed in `drop`.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if set == 0 {
                windows_sys::Win32::Foundation::CloseHandle(job);
                return None;
            }
            Some(Job(job))
        }
    }

    pub fn add(&self, child: &std::process::Child) {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: both handles are live: the job is ours and the child has just been started.
        unsafe {
            windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(self.0, child.as_raw_handle() as _);
        }
    }

    /// A program given to it has ended. (The job follows that itself.)
    pub fn forget(&self, _child: &std::process::Child) {}
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle was made by `new` and is closed once.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// The same on macOS and Linux, which have no job objects: each program the build runs leads a
/// process group of its own (see `run_command`), and the groups are ended when this is dropped,
/// or the launcher closes ([`end_builds`]). A launcher that is killed outright leaves them
/// running on macOS; on Linux the program it started itself ends with it.
#[cfg(unix)]
pub struct Job(std::sync::Mutex<Vec<libc::pid_t>>);

/// The groups of every [`Job`] there is.
#[cfg(unix)]
static BUILDING: std::sync::Mutex<Vec<libc::pid_t>> = std::sync::Mutex::new(Vec::new());

/// Ends the build that runs, if one does, as the launcher closes: the threads of a program that
/// ends are just gone, and nothing they hold is dropped. The update's thread gets no further
/// than waiting for what was ended (see [`Job::forget`]): the next start offers to go on or to go
/// back, which this one has no time left for.
#[cfg(unix)]
pub fn end_builds() {
    let groups = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
    groups.iter().for_each(|group| end_group(*group));
    std::mem::forget(groups);
}

#[cfg(unix)]
fn end_group(group: libc::pid_t) {
    if group > 1 {
        // SAFETY: the group is one this launcher started; one that has ended is not there and
        // the call only fails.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
    }
}

#[cfg(unix)]
impl Job {
    pub fn new() -> Option<Job> {
        Some(Job(std::sync::Mutex::new(Vec::new())))
    }

    pub fn add(&self, child: &std::process::Child) {
        let group = child.id() as libc::pid_t;
        BUILDING.lock().unwrap_or_else(|e| e.into_inner()).push(group);
        if let Ok(mut groups) = self.0.lock() {
            groups.push(group);
        }
    }

    /// A program given to it has ended and been waited for: its group's number may now be given
    /// to another program's, which must not be ended with the build's.
    pub fn forget(&self, child: &std::process::Child) {
        let ended = child.id() as libc::pid_t;
        BUILDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|group| *group != ended);
        if let Ok(mut groups) = self.0.lock() {
            groups.retain(|group| *group != ended);
        }
    }
}

#[cfg(unix)]
impl Drop for Job {
    fn drop(&mut self) {
        let groups = self.0.get_mut().map(std::mem::take).unwrap_or_default();
        BUILDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|group| !groups.contains(group));
        groups.into_iter().for_each(end_group);
    }
}

/// One program the build runs.
#[derive(Clone, Debug)]
pub struct BuildCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub dir: PathBuf,
    pub env: Vec<(String, String)>,
    /// The update's own step this is, with its words, when the program prints no headings.
    pub step: Option<(u32, String)>,
}

/// A path that is too long for the linker, as the project's own build command works around.
fn long_checkout(dir: &Path) -> bool {
    cfg!(windows) && dir.as_os_str().len() > 110
}

/// What a program that builds with `cargo` (found as [`git::find_cargo`] says) is started with:
/// no colours or progress bars in what it prints, its folder first on the `PATH` (the project's
/// own build command starts Cargo by its name, and it may have been found off the `PATH`), and
/// a short folder for Cargo's files where the checkout's own is deep, on Windows the Rust for
/// Microsoft's tools where the default builds for the GNU ones (see [`msvc_toolchain`]), and the
/// checkout's `target` folder for what is built, whatever the player's own Cargo settings say:
/// the programs are looked for there.
pub fn cargo_env(cargo: &Path, checkout: &Path) -> Vec<(String, String)> {
    let mut env = vec![("CARGO_TERM_COLOR".to_string(), "never".to_string()), ("CARGO_TERM_PROGRESS_WHEN".to_string(), "never".to_string())];
    env.push(("CARGO_TARGET_DIR".into(), std::path::absolute(checkout).unwrap_or_else(|_| checkout.to_path_buf()).join("target").to_string_lossy().into_owned()));
    if let Some(dir) = cargo.parent() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(with) = std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&path))) {
            env.push(("PATH".into(), with.to_string_lossy().into_owned()));
        }
    }
    if long_checkout(checkout) && std::env::var_os("CARGO_BUILD_BUILD_DIR").is_none() {
        env.push(("CARGO_BUILD_BUILD_DIR".into(), "{cargo-cache-home}/build/{workspace-path-hash}".into()));
    }
    if let Some(toolchain) = msvc_toolchain(cargo, checkout) {
        env.push(("RUSTUP_TOOLCHAIN".into(), toolchain));
    }
    env
}

/// Windows: the toolchain builds use where `cargo` is rustup's and its default Rust builds for
/// Windows' GNU tools, which FaceShip does not build with (they find whatever MinGW is on the
/// path: issue 1). It is rustup's stable Rust for Microsoft's tools, which setup and `sb4 build`
/// install beside the default (the build tool's `GnuRust` says more), so rustup has it. Where it
/// does not (taken away since), rustup installs it by itself if its auto-install is on (`rustup
/// set auto-install`), and the build stops with rustup's own message if not: either is plainer
/// than the GNU tools' errors. `None` where the toolchain is chosen otherwise: by
/// `RUSTUP_TOOLCHAIN`, or a `rust-toolchain` file in the checkout or above.
fn msvc_toolchain(cargo: &Path, checkout: &Path) -> Option<String> {
    let checkout = std::path::absolute(checkout).unwrap_or_else(|_| checkout.to_path_buf());
    if !cfg!(windows) || std::env::var_os("RUSTUP_TOOLCHAIN").is_some() || checkout.ancestors().any(|d| d.join("rust-toolchain.toml").is_file() || d.join("rust-toolchain").is_file()) {
        return None;
    }
    rustups_twin(cargo, &checkout)
}

/// [`msvc_toolchain`], with nothing chosen already: what rustup's `rustc` beside `cargo` says of
/// its host. `None` where `cargo` has no rustup beside it.
fn rustups_twin(cargo: &Path, checkout: &Path) -> Option<String> {
    let bin = cargo.parent()?;
    let exe = std::env::consts::EXE_SUFFIX;
    if !bin.join(format!("rustup{exe}")).is_file() {
        return None;
    }
    let mut rustc = std::process::Command::new(bin.join(format!("rustc{exe}")));
    rustc.arg("-vV");
    if checkout.is_dir() {
        rustc.current_dir(checkout);
    }
    git::hide_window(&mut rustc);
    let out = rustc.output().ok().filter(|out| out.status.success())?;
    msvc_twin_of(&String::from_utf8_lossy(&out.stdout))
}

/// From what `rustc -vV` prints, where its host builds for Windows' GNU tools
/// (`x86_64-pc-windows-gnu`, or `-gnullvm`), rustup's stable toolchain for Microsoft's tools on
/// the same processor: `stable-x86_64-pc-windows-msvc`.
fn msvc_twin_of(verbose: &str) -> Option<String> {
    let host = verbose.lines().find_map(|line| line.strip_prefix("host:"))?.trim();
    let arch = ["-pc-windows-gnullvm", "-pc-windows-gnu"].iter().find_map(|gnu| host.strip_suffix(gnu))?;
    Some(format!("stable-{arch}-pc-windows-msvc"))
}

/// Everything an update needs to know.
#[derive(Clone)]
pub struct Plan {
    /// The folder that is updated: a checkout, or a copy the setup program made.
    pub checkout: PathBuf,
    pub follow: Follow,
    pub files: Files,
    /// Without the HD texture pack: the player has not chosen it, or has chosen to go without
    /// (what is built stays in use then).
    pub no_hd: bool,
    pub commands: Vec<BuildCommand>,
    /// Program files a build writes, which are moved aside when they cannot be written over.
    pub programs: Vec<PathBuf>,
    pub in_use: fn(&Path) -> bool,
    /// The game's program, and whether a program is running now: the game may be started while
    /// the new one is being built, and is then moved aside too.
    pub game: PathBuf,
    pub running: fn(&Path) -> bool,
    /// Carry on an update that was broken off instead of starting one.
    pub resume: Option<Saved>,
}

impl Plan {
    /// The plan for a checkout: cargo builds the project's build command, which then builds the
    /// launcher and the game from the player's own game files in `extracted`.
    ///
    /// `choices` is what the player chose to build and fetch (the build command is told of each
    /// choice, so that it builds what the launcher showed), and `wanted` what that comes to with
    /// the choices not made left to their defaults.
    pub fn for_checkout(checkout: &Path, follow: Follow, settings: &Path, extracted: &Path, choices: &Choices, wanted: &Wanted) -> Result<Plan, UpdateError> {
        let no_hd = !wanted.hd;
        let cargo = git::find_cargo().ok_or(UpdateError::CargoMissing)?;
        let release = checkout.join("target").join("release");
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut env = cargo_env(&cargo, checkout);
        // From inside the app the update must make the app again, or it restarts from the old one.
        #[cfg(target_os = "macos")]
        if std::env::current_exe().is_ok_and(|exe| sb4_settings::app_bundle(&exe).is_some()) {
            env.push(("SB4_APP_REQUIRED".to_string(), "1".to_string()));
        }
        let tool = BuildCommand {
            program: cargo,
            args: ["build", "--release", "--locked", "-p", "sb4"].map(OsString::from).to_vec(),
            dir: checkout.to_path_buf(),
            env: env.clone(),
            step: Some((3, "Building the build tool".into())),
        };
        let mut args = vec![OsString::from("build"), extracted.as_os_str().to_os_string()];
        for part in Part::ALL {
            if let Some(on) = choices.get(part) {
                args.push(format!("--{}{}", if on { "" } else { "no-" }, part.id()).into());
            }
        }
        let build = BuildCommand {
            program: release.join(format!("sb4{}", std::env::consts::EXE_SUFFIX)),
            args,
            dir: checkout.to_path_buf(),
            env,
            step: None,
        };
        let mut programs = logic::program_files(&release, "sb4-launcher");
        programs.extend(logic::program_files(&release, "sb4"));
        let game = logic::program_files(&checkout.join("game").join("target").join("release"), "sb4-game");
        let game_exe = game[0].clone();
        programs.extend(game);
        Ok(Plan {
            checkout: checkout.to_path_buf(),
            follow,
            files: Files::of(settings, checkout),
            no_hd,
            commands: vec![tool, build],
            programs,
            in_use: logic::is_running,
            game: game_exe,
            running: |exe| crate::saves::process_running(exe).is_some(),
            resume: None,
        })
    }

    /// The plan for a copy the setup program made, in the folder `root`: the newer release's setup
    /// program is run on it with its questions answered (see [`super::copy`]), told the same
    /// choices as the build command is in a checkout. Which program that is, is known once it
    /// has been downloaded: its command has no program until then.
    ///
    /// Nothing but the programs is touched outside the folder: the shortcuts, the Steam entry
    /// and the desktop's menu entry stay as the player has them.
    ///
    /// `game` is the folder of the game's files the launcher plays from. The setup program is told of
    /// it: left to itself it takes what is in the copy's own folder, which may be another version
    /// than the one the player has changed to since.
    pub fn for_copy(root: &Path, settings: &Path, choices: &Choices, wanted: &Wanted, game: Option<&Path>) -> Plan {
        let release = root.join("target").join("release");
        // (The setup program finds Rust itself, and installs or renews it where it has to; told
        // of the Cargo found here, it builds with the one the launcher would.)
        let mut env = match git::find_cargo() {
            Some(cargo) => cargo_env(&cargo, root),
            None => vec![("CARGO_TERM_COLOR".to_string(), "never".to_string()), ("CARGO_TERM_PROGRESS_WHEN".to_string(), "never".to_string())],
        };
        #[cfg(target_os = "macos")]
        if std::env::current_exe().is_ok_and(|exe| sb4_settings::app_bundle(&exe).is_some()) {
            env.push(("SB4_APP_REQUIRED".to_string(), "1".to_string()));
        }
        // `--yes` lets the setup program renew what it installed itself (Rust, its own toolchain
        // and libraries); what the system's administrator has to allow (a password for the
        // system's packages, Windows' question for Microsoft's tools, Apple's installer) is not
        // for a run nobody may be watching, which an update that installs by itself is.
        env.push(("SB4_NO_ADMIN".to_string(), "1".to_string()));
        let mut args: Vec<OsString> = ["setup", "--yes", "--no-start", "--no-shortcuts", "--no-steam", "--no-desktop", "--out"].map(OsString::from).to_vec();
        args.push(root.as_os_str().to_os_string());
        if let Some(game) = game {
            args.insert(1, game.as_os_str().to_os_string());
        }
        for part in Part::ALL {
            if let Some(on) = choices.get(part) {
                args.push(format!("--{}{}", if on { "" } else { "no-" }, part.id()).into());
            }
        }
        let setup = BuildCommand { program: PathBuf::new(), args, dir: root.to_path_buf(), env, step: Some((3, "Running the setup program".into())) };
        let mut programs = logic::program_files(&release, "sb4-launcher");
        programs.extend(logic::program_files(&release, "sb4"));
        let game = logic::program_files(&root.join("game").join("target").join("release"), "sb4-game");
        let game_exe = game[0].clone();
        programs.extend(game);
        Plan {
            checkout: root.to_path_buf(),
            follow: Follow::Releases,
            files: Files::of(settings, root),
            no_hd: !wanted.hd,
            commands: vec![setup],
            programs,
            in_use: logic::is_running,
            game: game_exe,
            running: |exe| crate::saves::process_running(exe).is_some(),
            resume: None,
        }
    }

    /// The folders programs are built into, where leftovers of an update are looked for.
    pub fn program_dirs(checkout: &Path) -> Vec<PathBuf> {
        vec![checkout.join("target").join("release"), checkout.join("game").join("target").join("release")]
    }
}

/// An update that went through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub from: String,
    pub to: String,
    /// The release, or the short commit.
    pub label: String,
    pub seconds: u64,
    /// What the build could not do, though the rest of it went through: the HD texture pack.
    pub note: Option<String>,
}

/// Whether what was there before is back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Back {
    /// Nothing had been changed.
    NotNeeded,
    /// The old version is back, and works.
    Done,
    /// It could not be put back by itself, for this reason.
    Failed(String),
}

/// An update that did not go through, and what became of this copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub error: UpdateError,
    pub back: Back,
}

fn plain_failure(error: UpdateError) -> Failure {
    Failure { error, back: Back::NotNeeded }
}

/// Whether a line of the build's output only says which of its steps failed: the lines before it
/// say why.
fn only_names_the_step(line: &str) -> bool {
    line.contains(" failed (exit code") || line.contains(" failed (exit status")
}

/// Runs one program of the build, feeding what it prints to the progress and calling `meanwhile`
/// about twice a second. Returns its exit code and the last line that said what went wrong.
pub(super) fn run_command(
    command: &BuildCommand,
    job: Option<&Job>,
    log: &mut Log,
    progress: &mut Progress,
    report: &mut dyn FnMut(&Progress),
    meanwhile: &mut dyn FnMut(&mut Log),
    note: &mut Option<String>,
) -> Result<(i32, String), UpdateError> {
    let mut process = Command::new(&command.program);
    process.args(&command.args).current_dir(&command.dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // (It would send what Cargo builds to a folder named for it, where nothing looks.)
    process.env_remove("CARGO_BUILD_TARGET");
    for (name, value) in &command.env {
        process.env(name, value);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Below normal, so that the PC stays pleasant to use while it builds; what it starts
        // takes the same priority.
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        process.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A group of its own, so that the `Job` can end it with everything it has started; and
        // a lower priority, so that the computer stays pleasant to use while it builds.
        process.process_group(0);
        // SAFETY: only system calls that are safe there run between the fork and the exec.
        unsafe {
            process.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                // A group of its own does not hear Ctrl+C in the launcher's terminal: it ends
                // with the launcher however that ends. (With the thread that started it, to be
                // exact, which waits for it.)
                #[cfg(target_os = "linux")]
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong);
                Ok(())
            });
        }
    }
    let mut child = process.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => UpdateError::Other(format!("The program {} was not found.", command.program.display())),
        _ => UpdateError::Other(format!("Could not start {}: {e}", command.program.display())),
    })?;
    if let Some(job) = job {
        job.add(&child);
    }
    let (tx, rx) = channel::<String>();
    let mut readers = Vec::new();
    for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(pipe);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                match reader.read_until(b'\n', &mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(String::from_utf8_lossy(&bytes).into_owned()).is_err() {
                            break;
                        }
                    }
                }
            }
        }));
    }
    drop(tx);
    let mut last_error = String::new();
    let mut looked = Instant::now();
    loop {
        if looked.elapsed() >= Duration::from_millis(400) {
            looked = Instant::now();
            meanwhile(log);
        }
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(line) => {
                log.line(line.trim_end());
                let parsed = logic::parse_build_line(&line);
                if let BuildLine::News(text) = &parsed
                    && text.starts_with("error")
                    && (last_error.is_empty() || !only_names_the_step(text))
                {
                    last_error = text.clone();
                }
                if let BuildLine::News(text) = &parsed
                    && text.starts_with("The HD texture pack is not finished")
                {
                    *note = Some(text.clone());
                }
                progress.feed(&parsed);
                if parsed != BuildLine::Blank {
                    report(progress);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    for reader in readers {
        let _ = reader.join();
    }
    let code = child.wait().map(|s| s.code().unwrap_or(-1)).unwrap_or(-1);
    if let Some(job) = job {
        job.forget(&child);
    }
    if last_error.is_empty() && code != 0 {
        last_error = progress.news.clone();
    }
    Ok((code, last_error))
}

/// Cuts a line of the build's complaint to something that fits a screen.
pub(super) fn short_line(text: &str) -> String {
    let text = text.trim();
    let text = text.strip_prefix("error: ").unwrap_or(text);
    if text.chars().count() > 150 {
        format!("{}...", text.chars().take(147).collect::<String>())
    } else {
        text.to_string()
    }
}

/// Which programs are moved aside before the build: those that run, whose files it could not write
/// over, and the game's in any case. (The build links the game before it is done: one that fails or
/// is broken off after that would leave the new game to the old launcher.)
pub(super) fn to_put_aside(plan: &Plan) -> impl Fn(&Path) -> bool + '_ {
    |program| program == plan.game || (plan.in_use)(program)
}

/// Puts the programs moved aside back, and with the game's the note of what it was built from away,
/// which is the new one's once a build has begun (`built`): the next try would take the old game
/// for the new.
pub(super) fn put_back(plan: &Plan, asides: &[Aside], built: bool) {
    logic::put_back(asides);
    if !built {
        return;
    }
    let game = logic::program_files(&plan.checkout.join("game").join("target").join("release"), "sb4-game");
    if let Some(program) = asides.iter().map(|aside| &aside.original).find(|program| **program == plan.game || Some(*program) == game.first()) {
        sb4_settings::built::Programs::forget(program);
    }
}

/// Keeps in the saved state which programs were moved aside: the way back, also for the next
/// start should this launcher be ended now.
pub(super) fn note_asides(plan: &Plan, saved: &mut Saved, moved: Vec<Aside>, log: &mut Log) {
    for aside in &moved {
        log.line(&format!("moved aside: {} -> {}", aside.original.display(), aside.aside.display()));
    }
    if !moved.is_empty() {
        saved.asides.get_or_insert_default().extend(moved);
        saved.write(&plan.files.state);
    }
}

/// Everything after the checks: the programs in use moved aside, the new version taken in, the
/// build run. Any error leaves it to the caller to go back.
#[allow(clippy::too_many_arguments)]
fn apply(
    plan: &Plan,
    git: &Git,
    target: &str,
    saved: &mut Saved,
    log: &mut Log,
    progress: &mut Progress,
    report: &mut dyn FnMut(&Progress),
) -> Result<Option<String>, UpdateError> {
    // The running program (and a running game) holds its file: Windows lets it be renamed but not
    // written over, so a new one is linked into the place it leaves.
    let moved = logic::put_aside(&plan.programs, to_put_aside(plan)).map_err(|e| UpdateError::Refused(format!("A running program could not be moved out of the way: {e}. Nothing was changed.")))?;
    note_asides(plan, saved, moved, log);
    progress.at(2, "Getting the new version");
    report(progress);
    if git.run(&["cat-file", "-e", &format!("{target}^{{commit}}")])?.code != 0 {
        git.ok_network(&["fetch", "--quiet", "origin"])?;
    }
    git::move_to(git, target)?;
    log.line(&format!("now at {target}"));
    run_commands(plan, &plan.commands, saved, log, progress, report)
}

/// Runs the build's programs in turn, stopping at the first that fails. Returns what the build
/// could not do though the rest of it went through.
pub(super) fn run_commands(
    plan: &Plan,
    commands: &[BuildCommand],
    saved: &mut Saved,
    log: &mut Log,
    progress: &mut Progress,
    report: &mut dyn FnMut(&Progress),
) -> Result<Option<String>, UpdateError> {
    if !commands.is_empty() {
        saved.built = true;
        saved.write(&plan.files.state);
    }
    // The game's program files, which are moved aside too when the game is started meanwhile, from
    // the old program: else the new one could not be put in its place.
    let of_the_game: Vec<&PathBuf> = plan.programs.iter().filter(|p| plan.game.parent().is_some_and(|dir| p.starts_with(dir))).collect();
    // (One that ran before is aside already, and the copy in its place is not in use.)
    let mut playing = false;
    let mut meanwhile = |log: &mut Log| {
        let runs = (plan.running)(&plan.game);
        if runs && !playing {
            for program in &of_the_game {
                if let Ok(moved) = logic::put_aside(&[(*program).clone()], plan.in_use) {
                    note_asides(plan, saved, moved, log);
                }
            }
        }
        playing = runs;
    };
    let job = Job::new();
    let mut note = None;
    for command in commands {
        if let Some((number, what)) = &command.step {
            progress.at(*number, what);
            report(progress);
        }
        log.line(&format!("$ {} {}", command.program.display(), command.args.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")));
        let (code, last) = run_command(command, job.as_ref(), log, progress, report, &mut meanwhile, &mut note)?;
        log.line(&format!("exit code {code}"));
        if code != 0 {
            return Err(UpdateError::Build { step: progress.what.clone(), last: short_line(&last) });
        }
    }
    Ok(note)
}

/// Installs the new version, step by step, stopping at the first failure and going back to the
/// commit from before. `report` hears of every change in progress.
pub fn run_update(plan: &Plan, report: &mut dyn FnMut(&Progress)) -> Result<Done, Failure> {
    let started = Instant::now();
    let mut progress = Progress::new(plan.no_hd);
    let _lock = Lock::acquire(&plan.files.lock, LOCK_STALE).map_err(plain_failure)?;
    let mut log = Log::open(&plan.files.log);
    let git = Git::new(&plan.checkout);
    progress.at(1, "Checking this copy");
    report(&progress);

    let head = git.ok(&["rev-parse", "HEAD"]).map_err(plain_failure)?.trim().to_string();
    // One that was broken off and is still on record is what is gone on with, also when it was not
    // asked for as that: starting afresh would throw away its way back, the old programs.
    let broken_off = plan.resume.clone().or_else(|| Saved::read(&plan.files.state)).filter(|saved| head == saved.from || head == saved.to);
    if plan.resume.is_some() && broken_off.is_none() {
        let _ = std::fs::remove_file(&plan.files.state);
        return Err(plain_failure(UpdateError::Refused("This copy has moved on since the update was broken off, so it is left as it is.".into())));
    }
    let (from, target, tag) = match &plan.resume {
        Some(saved) => (saved.from.clone(), saved.to.clone(), saved.tag.clone()),
        None => {
            // The newest there is, from where the broken-off one began.
            let checked = git::check(&git, plan.follow).map_err(plain_failure)?;
            let from = broken_off.as_ref().map_or(checked.installed.commit, |saved| saved.from.clone());
            match (checked.found, &broken_off) {
                (Found::Release { release, .. }, _) => (from, release.commit, release.tag),
                (Found::Change { commit, .. }, _) => (from, commit, String::new()),
                (Found::UpToDate | Found::NoRelease, Some(saved)) => (from, saved.to.clone(), saved.tag.clone()),
                (Found::UpToDate | Found::NoRelease, None) => return Err(plain_failure(UpdateError::Refused("There is nothing new to install.".into()))),
            }
        }
    };
    git::refuse_unsafe(&git, broken_off.is_some()).map_err(plain_failure)?;
    let asides = match &broken_off {
        // With a state that does not say, they are looked for beside the programs.
        Some(saved) => saved.asides.clone().unwrap_or_else(|| logic::find_aside(&Plan::program_dirs(&plan.checkout))),
        // Old programs of an update that went through are no way back from this one.
        None => {
            logic::discard(&logic::find_aside(&Plan::program_dirs(&plan.checkout)));
            Vec::new()
        }
    };
    let built = broken_off.as_ref().is_some_and(|saved| saved.built);
    let mut saved = Saved { from: from.clone(), to: target.clone(), tag: tag.clone(), built, asides: Some(asides) };
    saved.write(&plan.files.state);
    log.line(&format!("update from {from} to {target} {tag}"));

    match apply(plan, &git, &target, &mut saved, &mut log, &mut progress, report) {
        Ok(note) => {
            logic::discard(saved.asides.as_deref().unwrap_or_default());
            let _ = std::fs::remove_file(&plan.files.state);
            let label = if tag.is_empty() { target.chars().take(7).collect() } else { tag };
            Ok(Done { from: from.chars().take(7).collect(), to: target, label, seconds: started.elapsed().as_secs(), note })
        }
        Err(error) => {
            log.line(&format!("failed: {}", error.plain()));
            put_back(plan, saved.asides.as_deref().unwrap_or_default(), saved.built);
            let moved = git.ok(&["rev-parse", "HEAD"]).map(|h| h.trim() != from).unwrap_or(true);
            let back = if !moved {
                let _ = std::fs::remove_file(&plan.files.state);
                Back::NotNeeded
            } else {
                match git::go_back_to(&git, &from) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&plan.files.state);
                        log.line("went back to the version from before");
                        Back::Done
                    }
                    Err(e) => {
                        log.line(&format!("could not go back: {}", e.plain()));
                        Back::Failed(e.plain())
                    }
                }
            };
            Err(Failure { error, back })
        }
    }
}

/// Goes back to where an update that was broken off began, and puts the old programs back.
pub fn go_back_interrupted(plan: &Plan, saved: &Saved) -> Result<(), UpdateError> {
    go_back_in(plan, saved, &Plan::program_dirs(&plan.checkout))
}

/// [`go_back_interrupted`], looking for the old programs in `dirs`.
fn go_back_in(plan: &Plan, saved: &Saved, dirs: &[PathBuf]) -> Result<(), UpdateError> {
    let _lock = Lock::acquire(&plan.files.lock, LOCK_STALE)?;
    let git = Git::new(&plan.checkout);
    let head = git.ok(&["rev-parse", "HEAD"])?.trim().to_string();
    if head != saved.from && head != saved.to {
        // Someone has worked on this copy since: going back would lose their changes.
        let _ = std::fs::remove_file(&plan.files.state);
        return Err(UpdateError::Refused("This copy has moved on since the update was broken off, so it is left as it is.".into()));
    }
    git::go_back_to(&git, &saved.from)?;
    let asides = saved.asides.clone().unwrap_or_else(|| logic::find_aside(dirs));
    put_back(plan, &asides, saved.built);
    let _ = std::fs::remove_file(&plan.files.state);
    Ok(())
}

/// At the launcher's start: leftovers of an earlier update are settled, so that a program that
/// was moved aside is deleted once its replacement is there, or comes back when it is not.
pub fn settle_at_start(checkout: &Path, files: &Files) {
    let broken = interrupted(files).is_some();
    if !Lock::fresh(&files.lock, LOCK_STALE) {
        logic::settle_leftovers(&Plan::program_dirs(checkout), broken);
    }
}

#[cfg(test)]
mod tests {
    use super::super::git::testing::*;
    use super::*;

    /// A fake build command: prints headings and progress as the project's own does, writes a
    /// file to show it ran, and ends with the code given.
    fn fake_build(dir: &Path, name: &str, code: i32, writes: Option<&Path>) -> BuildCommand {
        let script = dir.join(format!("{name}{}", if cfg!(windows) { ".cmd" } else { ".sh" }));
        let write = writes.map(|p| p.display().to_string());
        let body = if cfg!(windows) {
            let mut text = String::from("@echo off\r\necho ==^> [1/2] Making the first thing\r\necho [hd-pack] 3/9\r\n");
            if let Some(path) = &write {
                text += &format!("echo new> \"{path}\"\r\n");
            }
            text += &format!("echo ==^> [2/2] Making the second thing\r\nif {code} NEQ 0 echo error: the second thing broke 1>&2\r\nexit /b {code}\r\n");
            text
        } else {
            let mut text = String::from("echo '==> [1/2] Making the first thing'\necho '[hd-pack] 3/9'\n");
            if let Some(path) = &write {
                text += &format!("echo new > '{path}'\n");
            }
            text += &format!("echo '==> [2/2] Making the second thing'\n[ {code} -ne 0 ] && echo 'error: the second thing broke' >&2\nexit {code}\n");
            text
        };
        std::fs::write(&script, body).unwrap();
        let (program, args): (&str, Vec<OsString>) = if cfg!(windows) { ("cmd", vec!["/C".into(), script.into_os_string()]) } else { ("sh", vec![script.into_os_string()]) };
        BuildCommand { program: program.into(), args, dir: dir.to_path_buf(), env: vec![], step: Some((3, "Building the build tool".into())) }
    }

    fn plan(f: &Fixture, build: BuildCommand, programs: Vec<PathBuf>) -> Plan {
        Plan {
            checkout: f.clone.clone(),
            follow: Follow::Releases,
            files: Files::beside(&f.root.join("settings").join("settings.toml")),
            no_hd: true,
            commands: vec![build],
            programs,
            in_use: |_| true,
            game: PathBuf::new(),
            running: |_| false,
            resume: None,
        }
    }

    /// An origin with a first release that the clone has and a second one that it has not.
    fn two_releases(name: &str) -> (Fixture, String, String) {
        let f = Fixture::new(name);
        let first = git_in(&f.clone, &["rev-parse", "HEAD"]);
        f.tag("v1.0.0", "First");
        f.push();
        git_in(&f.clone, &["fetch", "--quiet", "--tags"]);
        let second = f.commit("second", "two\n");
        f.tag("v1.1.0", "Second release\n\n- new things");
        f.push();
        (f, first, second)
    }

    fn head(f: &Fixture) -> String {
        git_in(&f.clone, &["rev-parse", "HEAD"])
    }

    #[test]
    fn an_update_gets_the_release_builds_it_and_replaces_the_running_program() {
        let (f, first, second) = two_releases("run");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let program = f.root.join("sb4-launcher.exe");
        std::fs::write(&program, "old program").unwrap();
        let build = fake_build(&f.root, "ok", 0, Some(&program));
        let plan = plan(&f, build, vec![program.clone()]);
        let mut seen: Vec<Progress> = Vec::new();
        let done = run_update(&plan, &mut |p| seen.push(p.clone())).unwrap();
        assert_eq!(head(&f), second, "the copy is on the release");
        assert_eq!(git_in(&f.clone, &["symbolic-ref", "--short", "HEAD"]), "main");
        assert_eq!((done.label.as_str(), done.from.as_str()), ("v1.1.0", &first[..7]));
        // The program that was running was moved aside while the new one was made, and is gone after.
        assert_eq!(std::fs::read_to_string(&program).unwrap().trim(), "new");
        assert!(logic::find_aside(&[f.root.clone()]).is_empty());
        // Its progress went from checking this copy through the build's own headings.
        assert_eq!(seen.first().map(|p| (p.step, p.steps)), Some((1, logic::OWN_STEPS + logic::BUILD_STEPS_WITHOUT_HD)));
        assert!(seen.iter().any(|p| p.what == "Getting the new version" && p.step == 2));
        assert!(seen.iter().any(|p| p.step == 4 && p.what == "Making the first thing"), "{seen:?}");
        assert!(seen.iter().any(|p| p.news == "[hd-pack] 3/9"));
        assert_eq!(seen.last().map(|p| p.what.as_str()), Some("Making the second thing"));
        // Nothing is left to go on or back from, and nothing holds the lock.
        assert!(!plan.files.state.exists() && !plan.files.lock.exists());
        assert!(interrupted(&plan.files).is_none());
        let log = std::fs::read_to_string(&plan.files.log).unwrap();
        assert!(log.contains("==> [1/2] Making the first thing") && log.contains("exit code 0"), "{log}");
    }

    #[test]
    fn a_failed_build_goes_back_to_the_old_version_and_the_old_program() {
        let (f, first, _second) = two_releases("fail");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let program = f.root.join("sb4-launcher.exe");
        std::fs::write(&program, "old program").unwrap();
        // The build writes a half-made program and then fails.
        let build = fake_build(&f.root, "bad", 3, Some(&program));
        let plan = plan(&f, build, vec![program.clone()]);
        let failure = run_update(&plan, &mut |_| {}).unwrap_err();
        assert_eq!(failure.back, Back::Done);
        match &failure.error {
            UpdateError::Build { step, last } => {
                assert_eq!(step, "Making the second thing");
                assert!(last.contains("the second thing broke"), "{last}");
            }
            other => panic!("{other:?}"),
        }
        assert!(failure.error.plain().contains("could not be built"));
        assert_eq!(head(&f), first, "back on the version from before");
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "old program", "the old program is back");
        assert!(logic::find_aside(&[f.root.clone()]).is_empty());
        assert!(!plan.files.state.exists() && !plan.files.lock.exists());
        assert!(std::fs::read_to_string(&plan.files.log).unwrap().contains("went back to the version from before"));
        // And it can be tried again.
        let again = run_update(&plan, &mut |_| {}).unwrap_err();
        assert_eq!(again.back, Back::Done);
    }

    #[test]
    fn what_fails_before_the_build_leaves_the_games_note_of_its_sources() {
        let (f, first, _) = two_releases("early");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let (game, note) = (f.root.join("sb4-game.exe"), f.root.join("sources.txt"));
        std::fs::write(&game, "old game").unwrap();
        std::fs::write(&note, "of the old game").unwrap();
        // The new version has a file that is the player's own here, which git does not write over.
        std::fs::write(f.work.join("new.txt"), "new\n").unwrap();
        git_in(&f.work, &["add", "new.txt"]);
        git_in(&f.work, &["commit", "--quiet", "-m", "third"]);
        f.tag("v1.2.0", "Third");
        f.push();
        std::fs::write(f.clone.join("new.txt"), "mine\n").unwrap();
        let mut plan = plan(&f, fake_build(&f.root, "bad", 3, None), vec![game.clone()]);
        plan.game = game.clone();
        run_update(&plan, &mut |_| {}).unwrap_err();
        assert_eq!((head(&f), std::fs::read_to_string(&game).unwrap()), (first.clone(), "old game".to_string()));
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "of the old game", "nothing was built");
        // Once the build has begun, it may be of the new one.
        std::fs::remove_file(f.clone.join("new.txt")).unwrap();
        run_update(&plan, &mut |_| {}).unwrap_err();
        assert_eq!((head(&f), std::fs::read_to_string(&game).unwrap()), (first, "old game".to_string()));
        assert!(!note.exists());
    }

    #[test]
    fn a_build_that_cannot_start_goes_back_too() {
        let (f, first, _) = two_releases("nostart");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let mut build = fake_build(&f.root, "never", 0, None);
        build.program = f.root.join("no-such-program.exe");
        let plan = plan(&f, build, vec![]);
        let failure = run_update(&plan, &mut |_| {}).unwrap_err();
        assert!(failure.error.plain().contains("no-such-program"), "{:?}", failure.error);
        assert_eq!(failure.back, Back::Done);
        assert_eq!(head(&f), first);
    }

    #[test]
    fn nothing_is_touched_when_the_copy_has_work_of_its_own() {
        let (f, first, _) = two_releases("refused");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let program = f.root.join("sb4-launcher.exe");
        std::fs::write(&program, "old program").unwrap();
        let build = fake_build(&f.root, "ok", 0, Some(&program));
        let plan = plan(&f, build, vec![program.clone()]);
        // A tracked file changed by hand.
        std::fs::write(f.clone.join("file.txt"), "mine\n").unwrap();
        let failure = run_update(&plan, &mut |_| {}).unwrap_err();
        assert!(matches!(failure.error, UpdateError::Refused(_)), "{:?}", failure.error);
        assert_eq!(failure.back, Back::NotNeeded);
        assert_eq!(head(&f), first);
        assert_eq!(std::fs::read_to_string(f.clone.join("file.txt")).unwrap().replace("\r\n", "\n"), "mine\n", "the change is still there");
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "old program");
        assert!(!plan.files.state.exists() && !plan.files.lock.exists(), "a refusal leaves nothing behind");
        git_in(&f.clone, &["checkout", "--quiet", "--", "file.txt"]);
        // Local commits that origin does not have.
        std::fs::write(f.clone.join("mine.txt"), "mine\n").unwrap();
        git_in(&f.clone, &["add", "mine.txt"]);
        git_in(&f.clone, &["commit", "--quiet", "-m", "mine"]);
        let failure = run_update(&plan, &mut |_| {}).unwrap_err();
        assert!(failure.error.plain().contains("of its own"), "{}", failure.error.plain());
        assert!(f.clone.join("mine.txt").is_file());
    }

    #[test]
    fn a_new_release_that_does_not_continue_from_this_copy_is_refused() {
        let f = Fixture::new("diverged");
        let first = head(&f);
        // The release is made from a different history than the clone's main.
        git_in(&f.work, &["checkout", "--quiet", "--orphan", "other"]);
        std::fs::write(f.work.join("file.txt"), "unrelated\n").unwrap();
        git_in(&f.work, &["add", "."]);
        git_in(&f.work, &["commit", "--quiet", "-m", "unrelated"]);
        f.tag("v2.0.0", "Unrelated");
        git_in(&f.work, &["push", "--quiet", "origin", "other", "--tags"]);
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let build = fake_build(&f.root, "ok", 0, None);
        let plan = plan(&f, build, vec![]);
        let failure = run_update(&plan, &mut |_| {}).unwrap_err();
        assert!(failure.error.plain().contains("does not continue"), "{}", failure.error.plain());
        assert_eq!(failure.back, Back::NotNeeded);
        assert_eq!(head(&f), first);
        assert!(!plan.files.state.exists());
    }

    #[test]
    fn nothing_new_is_not_an_update() {
        let f = Fixture::new("nothing");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let plan = plan(&f, fake_build(&f.root, "ok", 0, None), vec![]);
        let failure = run_update(&plan, &mut |_| {}).unwrap_err();
        assert_eq!(failure.error, UpdateError::Refused("There is nothing new to install.".into()));
    }

    #[test]
    fn following_every_change_installs_the_newest_commit_of_main() {
        let f = Fixture::new("every");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let newest = f.commit("a change", "changed\n");
        f.push();
        let mut plan = plan(&f, fake_build(&f.root, "ok", 0, None), vec![]);
        plan.follow = Follow::Nightly;
        let done = run_update(&plan, &mut |_| {}).unwrap();
        assert_eq!(head(&f), newest);
        assert_eq!(done.label, newest[..7]);
    }

    #[test]
    fn only_one_update_runs_at_a_time() {
        let (f, first, _) = two_releases("lock");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let plan = plan(&f, fake_build(&f.root, "ok", 0, None), vec![]);
        // Another launcher holds the lock.
        let other = Lock::acquire(&plan.files.lock, LOCK_STALE).unwrap();
        let failure = run_update(&plan, &mut |_| {}).unwrap_err();
        assert!(failure.error.plain().contains("Another update is already running"), "{}", failure.error.plain());
        assert_eq!(head(&f), first);
        assert!(plan.files.lock.exists(), "the other update still has its lock");
        // A lock from a launcher that died goes stale and is taken over.
        let stale = Duration::from_millis(0);
        std::thread::sleep(Duration::from_millis(20));
        let taken = Lock::acquire(&plan.files.lock, stale).unwrap();
        std::mem::forget(other);
        drop(taken);
        assert!(!plan.files.lock.exists());
        assert!(run_update(&plan, &mut |_| {}).is_ok());
    }

    #[test]
    fn a_broken_off_update_can_go_on_or_go_back() {
        let (f, first, second) = two_releases("interrupted");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let program = f.root.join("sb4-launcher.exe");
        std::fs::write(&program, "old program").unwrap();
        let build = fake_build(&f.root, "ok", 0, Some(&program));
        let mut plan = plan(&f, build, vec![program.clone()]);
        plan.checkout = f.clone.clone();
        // What a launcher closed in the middle leaves: the new version taken in, the old program
        // aside and a new half-made one, the state saved, no lock held.
        git_in(&f.clone, &["fetch", "--quiet", "--tags"]);
        git_in(&f.clone, &["merge", "--quiet", "--ff-only", &second]);
        let saved = Saved { from: first.clone(), to: second.clone(), tag: "v1.1.0".into(), built: true, asides: None };
        saved.write(&plan.files.state);
        std::fs::rename(&program, f.root.join("sb4-launcher.exe.old")).unwrap();
        std::fs::write(&program, "half made").unwrap();
        assert_eq!(interrupted(&plan.files), Some(saved.clone()));
        assert_eq!(saved.label(), "v1.1.0");
        // Going on builds again from where it is.
        let mut going = plan.clone();
        going.resume = Some(saved.clone());
        let done = run_update(&going, &mut |_| {}).unwrap();
        assert_eq!(done.label, "v1.1.0");
        assert_eq!(head(&f), second);
        assert_eq!(std::fs::read_to_string(&program).unwrap().trim(), "new");
        assert!(interrupted(&plan.files).is_none());

        // Going back, from the same state.
        git_in(&f.clone, &["reset", "--quiet", "--keep", &first]);
        git_in(&f.clone, &["merge", "--quiet", "--ff-only", &second]);
        saved.write(&plan.files.state);
        std::fs::write(f.root.join("sb4-launcher.exe.old"), "old program").unwrap();
        std::fs::write(&program, "half made").unwrap();
        go_back_in(&plan, &saved, &[f.root.clone()]).unwrap();
        assert_eq!(head(&f), first);
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "old program");
        assert!(!plan.files.state.exists());

        // Someone worked on the copy since: it is left as it is.
        git::move_to(&f.git(), &second).unwrap();
        std::fs::write(f.clone.join("mine.txt"), "mine").unwrap();
        git_in(&f.clone, &["add", "mine.txt"]);
        git_in(&f.clone, &["commit", "--quiet", "-m", "mine"]);
        let mine = head(&f);
        saved.write(&plan.files.state);
        assert!(go_back_in(&plan, &saved, &[f.root.clone()]).unwrap_err().plain().contains("moved on"));
        assert_eq!(head(&f), mine);
        assert!(!plan.files.state.exists(), "not offered again");
    }

    #[test]
    fn going_on_and_failing_still_brings_back_the_program_from_before_it_all() {
        let (f, first, second) = two_releases("resume-fail");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let program = f.root.join("sb4-launcher.exe");
        // Broken off once: the old program is aside, and the new one is in its place and runs.
        git_in(&f.clone, &["fetch", "--quiet", "--tags"]);
        git_in(&f.clone, &["merge", "--quiet", "--ff-only", &second]);
        let aside = f.root.join("sb4-launcher.exe.old");
        std::fs::write(&aside, "old program").unwrap();
        std::fs::write(&program, "new program").unwrap();
        let build = fake_build(&f.root, "bad", 3, Some(&program));
        let mut plan = plan(&f, build, vec![program.clone()]);
        plan.resume = Some(Saved { from: first.clone(), to: second, tag: "v1.1.0".into(), built: true, asides: Some(vec![Aside { original: program.clone(), aside }]) });
        assert_eq!(run_update(&plan, &mut |_| {}).unwrap_err().back, Back::Done);
        assert_eq!(head(&f), first);
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "old program");
    }

    #[test]
    fn a_broken_off_update_is_gone_on_with_though_it_was_not_asked_for_as_that() {
        let (f, first, second) = two_releases("resume-unasked");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let game = f.root.join("sb4-game.exe");
        git_in(&f.clone, &["fetch", "--quiet", "--tags"]);
        git_in(&f.clone, &["merge", "--quiet", "--ff-only", &second]);
        let aside = f.root.join("sb4-game.exe.old");
        std::fs::write(&aside, "old game").unwrap();
        std::fs::write(&game, "new game").unwrap();
        std::fs::write(f.root.join("sources.txt"), "of the new game").unwrap();
        let mut plan = plan(&f, fake_build(&f.root, "bad", 3, None), vec![game.clone()]);
        plan.game = game.clone();
        plan.in_use = |_| false;
        let saved = Saved { from: first.clone(), to: second.clone(), tag: "v1.1.0".into(), built: true, asides: Some(vec![Aside { original: game.clone(), aside }]) };
        saved.write(&plan.files.state);
        // Refused (a file changed by hand): what was broken off stays on record.
        std::fs::write(f.clone.join("file.txt"), "by hand").unwrap();
        assert!(matches!(run_update(&plan, &mut |_| {}).unwrap_err().error, UpdateError::Refused(_)));
        assert_eq!(interrupted(&plan.files), Some(saved));
        git_in(&f.clone, &["checkout", "--quiet", "--", "file.txt"]);
        // Asked for as an update of a copy whose source is the newest: it is built all the same, and
        // what does not work goes back to where the first one began, with the game from then.
        assert_eq!(run_update(&plan, &mut |_| {}).unwrap_err().back, Back::Done);
        assert_eq!(head(&f), first);
        assert_eq!(std::fs::read_to_string(&game).unwrap(), "old game");
        assert!(!f.root.join("sources.txt").exists(), "the note was of the new game");
    }

    #[test]
    fn what_was_broken_off_is_kept_in_the_copy_it_is_of() {
        let root = std::env::temp_dir().join(format!("sb4-updates-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let settings = root.join("settings").join("settings.toml");
        std::fs::create_dir_all(root.join("settings")).unwrap();
        let (one, two) = (root.join("one"), root.join("two"));
        let program = one.join("target").join("release").join("a.exe");
        let saved = Saved { from: "a".into(), to: "b".into(), tag: String::new(), built: true, asides: Some(vec![Aside { aside: program.with_extension("exe.old"), original: program }]) };
        // Kept beside the settings by an earlier launcher: the other copy leaves it alone, and the
        // one whose programs it names takes it.
        let shared = Files::beside(&settings);
        saved.write(&shared.state);
        assert_eq!(interrupted(&Files::of(&settings, &two)), None);
        assert!(shared.state.exists());
        assert_eq!(interrupted(&Files::of(&settings, &one)), Some(saved.clone()));
        assert!(!shared.state.exists());
        assert_eq!(interrupted(&Files::of(&settings, &one)), Some(saved));
        assert_eq!(interrupted(&Files::of(&settings, &two)), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn going_on_from_a_state_that_names_no_programs_finds_them_beside_the_new_ones() {
        let (f, first, second) = two_releases("resume-old-state");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        git_in(&f.clone, &["fetch", "--quiet", "--tags"]);
        git_in(&f.clone, &["merge", "--quiet", "--ff-only", &second]);
        let release = f.clone.join("target").join("release");
        std::fs::create_dir_all(&release).unwrap();
        let program = release.join("sb4-launcher.exe");
        std::fs::write(release.join("sb4-launcher.exe.old"), "old program").unwrap();
        std::fs::write(&program, "new program").unwrap();
        let mut plan = plan(&f, fake_build(&f.root, "bad", 3, Some(&program)), vec![program.clone()]);
        plan.resume = Some(Saved { from: first.clone(), to: second, tag: "v1.1.0".into(), built: true, asides: None });
        assert_eq!(run_update(&plan, &mut |_| {}).unwrap_err().back, Back::Done);
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "old program");
    }

    #[test]
    fn a_build_without_its_hd_pack_is_an_update_that_says_so() {
        let (f, _, second) = two_releases("no-pack");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let script = f.root.join(if cfg!(windows) { "nopack.cmd" } else { "nopack.sh" });
        let line = "The HD texture pack is not finished: run `sb4 hd-pack`";
        std::fs::write(&script, if cfg!(windows) { format!("@echo off\r\necho {line}\r\n") } else { format!("echo '{line}'\n") }).unwrap();
        let mut build = fake_build(&f.root, "unused2", 0, None);
        *build.args.last_mut().unwrap() = script.into_os_string();
        let done = run_update(&plan(&f, build, vec![]), &mut |_| {}).unwrap();
        assert_eq!((head(&f), done.note.as_deref()), (second, Some(line)));
    }

    #[test]
    fn the_game_started_during_the_build_is_moved_aside_too() {
        let (f, _, _) = two_releases("playing");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let program = f.root.join("sb4-game.exe");
        std::fs::write(&program, "old game").unwrap();
        // The build: a program that says it has begun and takes a moment, during which the game
        // is started. (Not after a time: the steps before the build can take any while.)
        let begun = f.root.join("build-begun");
        let script = f.root.join(if cfg!(windows) { "slow.cmd" } else { "slow.sh" });
        let body = if cfg!(windows) {
            format!("@echo off\r\necho begun> \"{}\"\r\nping -n 4 127.0.0.1 > nul\r\n", begun.display())
        } else {
            format!("echo begun > '{}'\nsleep 3\n", begun.display())
        };
        std::fs::write(&script, body).unwrap();
        let mut build = fake_build(&f.root, "unused", 0, None);
        (build.program, build.args) = if cfg!(windows) { (script.into(), Vec::new()) } else { ("sh".into(), vec![script.into()]) };
        let mut plan = plan(&f, build, vec![program.clone()]);
        plan.game = program.clone();
        plan.in_use = |path| path.with_extension("playing").exists();
        plan.running = |path| path.with_extension("playing").exists();
        let start = program.with_extension("playing");
        let starts = std::thread::spawn(move || {
            let waited = std::time::Instant::now();
            while !begun.exists() && waited.elapsed() < Duration::from_secs(120) {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(500));
            std::fs::write(start, "").unwrap();
        });
        run_update(&plan, &mut |_| {}).unwrap();
        starts.join().unwrap();
        let log = std::fs::read_to_string(&plan.files.log).unwrap();
        // (Once before the build, as always, and again when it started from the copy left there.)
        assert_eq!(log.matches("moved aside").count(), 2, "{log}");
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "old game", "and a copy stays in its place");
    }

    #[test]
    fn what_went_wrong_is_told_not_only_where() {
        let (f, _, _) = two_releases("told");
        std::fs::create_dir_all(f.root.join("settings")).unwrap();
        let script = f.root.join(if cfg!(windows) { "told.cmd" } else { "told.sh" });
        let lines = ["error: could not compile `sb4-game` due to 2 previous errors", "error: building the game failed, exit code: 101"];
        let lines = [lines[0].to_string(), lines[1].replace(", exit code: 101", if cfg!(windows) { " ^(exit code: 101^)" } else { " (exit code: 101)" })];
        let text = if cfg!(windows) { format!("@echo off\r\necho {} 1>&2\r\necho {} 1>&2\r\nexit /b 1\r\n", lines[0], lines[1]) } else { format!("echo '{}' >&2\necho '{}' >&2\nexit 1\n", lines[0], lines[1]) };
        std::fs::write(&script, text).unwrap();
        let mut build = fake_build(&f.root, "unused", 0, None);
        *build.args.last_mut().unwrap() = script.into_os_string();
        let plan = plan(&f, build, vec![]);
        let failure = run_update(&plan, &mut |_| {}).unwrap_err();
        assert!(failure.error.plain().contains("could not compile"), "{}", failure.error.plain());
        assert!(std::fs::read_to_string(&plan.files.log).unwrap().contains("building the game failed (exit code: 101)"));
    }

    #[cfg(unix)]
    #[test]
    fn a_job_that_is_dropped_ends_what_its_programs_started_too() {
        use std::os::unix::process::CommandExt;
        // A program that starts another, says which, and waits for it, as cargo does rustc.
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 60 & echo $!; wait"]).stdout(Stdio::piped()).process_group(0);
        let mut child = command.spawn().unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let started: u32 = line.trim().parse().unwrap();
        assert!(process_alive(started));
        let job = Job::new().unwrap();
        job.add(&child);
        drop(job);
        assert!(child.wait().unwrap().code().is_none(), "ended by a signal");
        let since = Instant::now();
        while process_alive(started) && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!process_alive(started));
        assert!(!BUILDING.lock().unwrap().contains(&(child.id() as libc::pid_t)));
    }

    #[cfg(windows)]
    #[test]
    fn the_lock_of_a_launcher_that_is_gone_holds_nobody_up() {
        let dir = std::env::temp_dir().join(format!("sb4-updates-dead-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("update.lock");
        let mut child = Command::new("cmd").args(["/C", "exit"]).spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        drop(child);
        std::fs::write(&lock, format!("{pid}\n")).unwrap();
        assert!(!Lock::fresh(&lock, LOCK_STALE), "just written, but by a program that has ended");
        std::fs::write(&lock, format!("{}\n", std::process::id())).unwrap();
        assert!(Lock::fresh(&lock, LOCK_STALE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leftovers_are_settled_at_start_unless_an_update_is_running() {
        let root = std::env::temp_dir().join(format!("sb4-updates-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("target").join("release");
        std::fs::create_dir_all(&release).unwrap();
        std::fs::create_dir_all(root.join("settings")).unwrap();
        let files = Files::beside(&root.join("settings").join("settings.toml"));
        std::fs::write(release.join("a.exe"), "new").unwrap();
        std::fs::write(release.join("a.exe.old"), "old").unwrap();
        // An update is running (its lock is fresh): leave everything alone.
        let lock = Lock::acquire(&files.lock, LOCK_STALE).unwrap();
        settle_at_start(&root, &files);
        assert!(release.join("a.exe.old").exists());
        drop(lock);
        // Broken off: the old one is kept as a way back.
        Saved { from: "a".into(), to: "b".into(), tag: String::new(), built: true, asides: None }.write(&files.state);
        settle_at_start(&root, &files);
        assert!(release.join("a.exe.old").exists());
        // Finished (no state): it goes.
        let _ = std::fs::remove_file(&files.state);
        settle_at_start(&root, &files);
        assert!(!release.join("a.exe.old").exists());
        assert_eq!(std::fs::read_to_string(release.join("a.exe")).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_real_plan_runs_cargo_and_then_the_project_build_command() {
        let (checkout, settings, extracted) = (Path::new("C:/some/checkout"), Path::new("C:/data/settings.toml"), Path::new("C:/games/extracted"));
        // Nothing chosen: the build command is told nothing and decides as it does by itself.
        let nothing = Choices::default();
        let plan = Plan::for_checkout(checkout, Follow::Releases, settings, extracted, &nothing, &Wanted { fsr: true, xess: true, ..Wanted::default() });
        // Cargo is on the PATH of every machine that builds this project, which includes this one.
        let plan = plan.unwrap();
        assert!(plan.no_hd);
        let cargo: Vec<String> = plan.commands[0].args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(cargo, ["build", "--release", "--locked", "-p", "sb4"]);
        assert_eq!(plan.commands[0].step.as_ref().map(|s| s.0), Some(3));
        let build: Vec<String> = plan.commands[1].args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(build, ["build", "C:/games/extracted"]);
        assert_eq!(plan.files.log, Path::new("C:/data/update.log"));
        assert!(plan.programs.iter().any(|p| p.ends_with(format!("sb4-launcher{}", std::env::consts::EXE_SUFFIX))));
        assert!(plan.programs.iter().any(|p| p.ends_with(format!("sb4-game{}", std::env::consts::EXE_SUFFIX))));
        // What the player chose is passed on, part by part, in the build command's own words.
        let chosen = Choices { hd: Some(true), fsr: None, xess: Some(false), dlss: Some(false) };
        let with_hd = Plan::for_checkout(checkout, Follow::Releases, settings, extracted, &chosen, &chosen.wanted(Path::new("C:/none"), false)).unwrap();
        assert!(!with_hd.no_hd);
        let build: Vec<String> = with_hd.commands[1].args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(build, ["build", "C:/games/extracted", "--hd", "--no-xess", "--no-dlss"]);
        // The build command starts cargo by name: its folder comes first on the PATH given.
        let path = &with_hd.commands[1].env.iter().find(|(name, _)| name == "PATH").unwrap().1;
        assert_eq!(std::env::split_paths(path).next().as_deref(), with_hd.commands[0].program.parent());
        assert_eq!(short_line("error: could not compile `sb4-look` (lib) due to 1 previous error"), "could not compile `sb4-look` (lib) due to 1 previous error");
        assert!(short_line(&"x".repeat(400)).chars().count() <= 150);
    }

    #[test]
    fn a_rust_for_the_gnu_tools_builds_with_its_twin_for_microsofts() {
        let gnu = "rustc 1.100.1 (3acc79c0c 2026-11-27)\nbinary: rustc\nhost: x86_64-pc-windows-gnu\nrelease: 1.100.1\n";
        assert_eq!(msvc_twin_of(gnu).as_deref(), Some("stable-x86_64-pc-windows-msvc"));
        assert_eq!(msvc_twin_of(&gnu.replace("x86_64-pc-windows-gnu", "aarch64-pc-windows-gnullvm")).as_deref(), Some("stable-aarch64-pc-windows-msvc"));
        for host in ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-apple-darwin"] {
            assert_eq!(msvc_twin_of(&gnu.replace("x86_64-pc-windows-gnu", host)), None, "{host}");
        }
        assert_eq!(msvc_twin_of(""), None);
        // A cargo that is not rustup's (none beside it) is left as it is: nothing is run. (Asked
        // past the check of `RUSTUP_TOOLCHAIN`, which rustup sets for the tests it runs.)
        let lone = std::env::temp_dir().join(format!("sb4-lone-cargo-{}", std::process::id()));
        std::fs::create_dir_all(&lone).unwrap();
        std::fs::write(lone.join(format!("rustc{}", std::env::consts::EXE_SUFFIX)), b"not run").unwrap();
        assert_eq!(rustups_twin(&lone.join("cargo"), &lone), None);
        assert_eq!(msvc_toolchain(&lone.join("cargo"), &lone), None);
        assert!(cargo_env(&lone.join("cargo"), &lone).iter().all(|(name, _)| name != "RUSTUP_TOOLCHAIN"));
        let _ = std::fs::remove_dir_all(&lone);
    }
}
