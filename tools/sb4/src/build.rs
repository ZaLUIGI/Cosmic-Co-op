//! `sb4 build`: everything, in order, from the player's extracted game files.
//!
//! What it builds is the player's choice (the HD texture pack, and each upscaler kit: see
//! `sb4_hd::choices`), given on the command line, asked once on a terminal, and kept in the
//! checkout for the next build and for the launcher's updates. The slow parts that do not
//! depend on each other run together: the launcher and the game compile side by side while the
//! kits download, and the second builds (each with its icon) go side by side too.

use crate::{AnyResult, check_game_folder, dol_file, load_dol, recompile, region_map, region_of, sdl};
use sb4_settings::{Region, built::Programs, product};
use sb4_hd::choices::{Choices, DLSS_GIVES, DLSS_NOTICE, HD_TIME, HD_TIME_SHORT, Part, Wanted};
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What the player gave on the command line for this build.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The model the HD pack is made with, over the default.
    pub model: Option<String>,
    /// The choices given as `--hd`, `--no-dlss` and the like.
    pub given: Choices,
    /// `--no-kits`: no kit this time, whatever was chosen (nothing is kept of it).
    pub no_kits: bool,
    /// `--sequential`: one program at a time.
    pub sequential: bool,
    /// `--dry-run`: say what would be built, and build nothing.
    pub dry_run: bool,
    /// `--no-desktop` (Linux): no entries in the desktop's app menu.
    pub no_desktop: bool,
    /// `--game-only`: the game's program alone, for game files of another version (see
    /// [`build_game_only`]).
    pub game_only: bool,
}

/// What `sb4 build` says of the HD texture pack when it could not be made.
pub const HD_NOT_MADE: &str = "the one from before, if there is one, stays in use; run `sb4 hd-pack` to try again";

/// The note printed where the pack step failed and the build goes on.
pub fn hd_note(error: &dyn Error) -> String {
    format!("note: {error}; {HD_NOT_MADE}")
}

/// A program to start, as every program this tool starts is made: where this process has no
/// console (the setup program's window, on Windows), the program gets none either, so that no
/// console window opens for it; what it prints still comes where this process's output goes.
pub fn command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(unused_mut)] // set only on Windows
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // The processes on this process's console: none when it has no console at all (a
        // windowed program), which is not the same as a console with no window (a hidden one).
        let mut first = 0u32;
        // SAFETY: room for one process id is given, and its size.
        let attached = unsafe { windows_sys::Win32::System::Console::GetConsoleProcessList(&mut first, 1) };
        if attached == 0 {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
    }
    command
}

/// Runs a program in `dir`, with its output going where this program's does, failing with
/// `what` if it does not succeed.
pub fn run_step(what: &str, dir: &Path, program: &str, args: &[&OsStr], extra_env: &[(&str, String)]) -> AnyResult<()> {
    let mut command = command(program);
    command.args(args).current_dir(dir).env_remove("CARGO_BUILD_TARGET");
    for (name, value) in child_env(dir, program) {
        command.env(name, value);
    }
    for (name, value) in extra_env {
        command.env(name, value);
    }
    let status = command.status().map_err(|e| format!("{what}: could not start {program}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{what} failed ({status})").into()) }
}

/// What a build's programs are started with beyond what they inherit: the short build folder
/// for a checkout in a deep folder, cargo's own folder on the path where cargo is not found on
/// it, on Windows rustup's toolchain for Microsoft's tools where the Rust found builds for the
/// GNU one (see [`GnuRust`]), and the `target` folder of the workspace `dir` for what is built:
/// a player's own Cargo settings may send it elsewhere, where nothing here looks for the programs.
pub(crate) fn child_env(dir: &Path, program: &str) -> Vec<(OsString, OsString)> {
    let mut env = Vec::new();
    if program == "cargo" {
        env.push(("CARGO_TARGET_DIR".into(), target_dir(dir).into()));
        if long_checkout(dir) && std::env::var_os("CARGO_BUILD_BUILD_DIR").is_none() {
            // Cargo's own files for a crate sit about 120 characters below the build folder, and
            // the linker cannot open paths past Windows' 260: from a deep checkout they go to a
            // short folder of each workspace's own, under Cargo's home. The programs stay in
            // `target`.
            env.push(("CARGO_BUILD_BUILD_DIR".into(), "{cargo-cache-home}/build/{workspace-path-hash}".into()));
        }
        if let Some(path) = path_with_cargo() {
            env.push(("PATH".into(), path));
        }
        if let Some(toolchain) = msvc_instead(dir) {
            env.push(("RUSTUP_TOOLCHAIN".into(), toolchain.into()));
        }
    }
    env
}

/// The folder Cargo builds the workspace `dir` in.
fn target_dir(dir: &Path) -> PathBuf {
    std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()).join("target")
}

/// The program `name` of the workspace `dir`, and those of the same name in folders named for a
/// target of this system's kind that are newer. (A folder of another system's is a build of that
/// kind asked for by hand.)
fn newer_elsewhere(dir: &Path, name: &str) -> (PathBuf, Vec<PathBuf>) {
    let (target, file) = (target_dir(dir), format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let made = |path: &Path| path.metadata().and_then(|m| m.modified()).ok();
    let here = target.join("release").join(&file);
    let system = if cfg!(target_os = "macos") { "darwin" } else { std::env::consts::OS };
    let folders = std::fs::read_dir(&target).into_iter().flatten().flatten().filter(|entry| {
        let folder = entry.file_name().to_string_lossy().into_owned();
        folder.starts_with(std::env::consts::ARCH) && folder.contains(system)
    });
    let newer = folders.map(|entry| entry.path().join("release").join(&file)).filter(|there| made(there) > made(&here)).collect();
    (here, newer)
}

/// Before `name` of the workspace `dir` is built: one that an earlier build put elsewhere (see
/// [`built_in_place`]) is dated long ago. Cargo then makes it again if that is still where it
/// goes, and leaves it so if not: only the first is an error after the build.
fn before_building(dir: &Path, name: &str) {
    for there in newer_elsewhere(dir, name).1 {
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let _ = std::fs::File::options().write(true).open(there).and_then(|file| file.set_modified(long_ago));
    }
}

/// Fails where Cargo built `name` of the workspace `dir`, but not where the programs are looked
/// for: with a `build.target` of the player's own (in a `config.toml` of Cargo's) they go to a
/// folder named for that target, and an old program would be taken for the new one.
fn built_in_place(dir: &Path, name: &str) -> Result<(), String> {
    let (here, elsewhere) = newer_elsewhere(dir, name);
    match elsewhere.first() {
        Some(there) => Err(format!(
            "Cargo put the program in {}, not in {}: a `build.target` in your own Cargo settings (`config.toml` in the `.cargo` folder of your home folder, or of a folder above this one) sends it there. Take that line out, then build again",
            there.display(),
            here.display()
        )),
        None if !here.is_file() => Err(format!("Cargo built it, but there is no {}", here.display())),
        None => Ok(()),
    }
}

/// The path builds start Rust's programs with: cargo's own folder in front where it is needed
/// (see [`path_with_cargo`]).
fn rust_path() -> Option<OsString> {
    path_with_cargo().or_else(|| std::env::var_os("PATH"))
}

/// A Rust on Windows that builds for Windows' GNU tools (`x86_64-pc-windows-gnu`: rustup's
/// default set so, or a Rust from Chocolatey or MSYS2). FaceShip builds with Microsoft's tools,
/// which setup installs; a GNU Rust uses MinGW's instead, whichever is on the path. (A player's
/// was an old 32-bit MinGW, whose `dlltool` could not make the 64-bit import libraries of
/// `windows-sys` and `getrandom`, "Invalid bfd target", and nothing built: issue 1.) Builds then
/// use rustup's stable Rust for Microsoft's tools, its twin, which rustup keeps beside the other;
/// the player's default stays as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GnuRust {
    /// What it builds for, as `rustc -vV` says: `x86_64-pc-windows-gnu`.
    pub host: String,
    /// The rustup it came with, if it did.
    pub rustup: Option<PathBuf>,
    /// The toolchain builds use instead: `stable-x86_64-pc-windows-msvc`.
    pub twin: String,
    /// Whether rustup has the twin (never, without rustup).
    pub installed: bool,
}

/// For a Rust that builds for Windows' GNU tools, from its host (`x86_64-pc-windows-gnu`, or
/// `-gnullvm`), the toolchain FaceShip builds with instead: rustup's stable one for Microsoft's
/// tools, for the same processor. `None` for any other host.
pub(crate) fn msvc_twin(host: &str) -> Option<String> {
    let arch = ["-pc-windows-gnullvm", "-pc-windows-gnu"].iter().find_map(|gnu| host.strip_suffix(gnu))?;
    Some(format!("stable-{arch}-pc-windows-msvc"))
}

/// What a Rust builds for, from what `rustc -vV` prints (its `host:` line).
pub(crate) fn host_of(verbose: &str) -> Option<&str> {
    verbose.lines().find_map(|line| line.strip_prefix("host:")).map(str::trim).filter(|host| !host.is_empty())
}

/// Whether what `rustup toolchain list` prints lists `toolchain` (each line starts with a
/// toolchain's name: `stable-x86_64-pc-windows-gnu (active, default)`).
pub(crate) fn lists_toolchain(list: &str, toolchain: &str) -> bool {
    list.lines().filter_map(|line| line.split_whitespace().next()).any(|name| name == toolchain)
}

/// Whether a `rust-toolchain` file in `dir` or a folder above it names the toolchain. It is left
/// to: rustup installs by itself whatever such a file names.
pub(crate) fn toolchain_file_above(dir: &Path) -> bool {
    std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()).ancestors().any(|d| d.join("rust-toolchain.toml").is_file() || d.join("rust-toolchain").is_file())
}

/// Whether the toolchain for builds from `dir` is chosen already: by `RUSTUP_TOOLCHAIN`, or by a
/// `rust-toolchain` file (see [`toolchain_file_above`]).
fn toolchain_chosen(dir: &Path) -> bool {
    std::env::var_os("RUSTUP_TOOLCHAIN").is_some() || toolchain_file_above(dir)
}

/// The Rust found from `dir` (this program's own folder for `None`), where it builds for Windows'
/// GNU tools (see [`GnuRust`]). `None` for any other, where the toolchain is chosen already (see
/// [`toolchain_chosen`]), and on other systems.
pub(crate) fn gnu_rust(dir: Option<&Path>) -> Option<GnuRust> {
    if !cfg!(windows) || toolchain_chosen(dir.unwrap_or(Path::new("."))) {
        return None;
    }
    let path = rust_path();
    let run = |program: &Path, args: &[&str]| {
        let mut command = command(program);
        command.args(args);
        if let Some(path) = &path {
            command.env("PATH", path);
        }
        if let Some(dir) = dir {
            command.current_dir(dir);
        }
        command.output().ok().filter(|out| out.status.success()).map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let verbose = run(&find_on_path("rustc", path.as_deref())?, &["-vV"])?;
    let host = host_of(&verbose)?.to_string();
    let twin = msvc_twin(&host)?;
    let rustup = find_on_path("rustup", path.as_deref());
    let installed = rustup.as_deref().and_then(|rustup| run(rustup, &["toolchain", "list"])).is_some_and(|list| lists_toolchain(&list, &twin));
    Some(GnuRust { host, rustup, twin, installed })
}

/// Set once this program has installed the twin (see [`install_msvc_rust`]).
static TWIN_INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The Rust found from `dir`, as [`gnu_rust`] says: looked for once (the toolchain's being chosen
/// already, on every call).
fn found_gnu_rust(dir: &Path) -> Option<&'static GnuRust> {
    static FOUND: std::sync::OnceLock<Option<GnuRust>> = std::sync::OnceLock::new();
    if !cfg!(windows) || toolchain_chosen(dir) {
        return None;
    }
    FOUND.get_or_init(|| gnu_rust(Some(dir))).as_ref()
}

/// The toolchain builds from `dir` use where the Rust found builds for Windows' GNU tools (see
/// [`GnuRust`]): its twin, once rustup has it.
fn msvc_instead(dir: &Path) -> Option<&'static str> {
    let gnu = found_gnu_rust(dir)?;
    let installed = gnu.installed || TWIN_INSTALLED.load(std::sync::atomic::Ordering::Relaxed);
    (gnu.rustup.is_some() && installed).then_some(gnu.twin.as_str())
}

/// Whether a toolchain's name is a twin for Microsoft's tools, as [`msvc_twin`] makes them: the
/// launcher's updates name it already where the default is for the GNU tools.
pub(crate) fn is_msvc_twin(name: &str) -> bool {
    name.strip_prefix("stable-").and_then(|rest| rest.strip_suffix("-pc-windows-msvc")).is_some_and(|arch| !arch.is_empty() && !arch.contains('-'))
}

/// Installs the twin through rustup (`rustup toolchain install`, with its minimal profile): for
/// setup, and for `sb4 build`.
pub(crate) fn install_msvc_rust(rustup: &Path, twin: &str) -> AnyResult<()> {
    let mut install = command(rustup);
    install.args(["toolchain", "install", twin, "--profile", "minimal"]);
    if let Some(path) = rust_path() {
        install.env("PATH", path);
    }
    if !install.status().is_ok_and(|status| status.success()) {
        return Err(format!("`rustup toolchain install {twin} --profile minimal` did not succeed: run it in a terminal, then try again").into());
    }
    TWIN_INSTALLED.store(true, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Windows: where the Rust found builds for Windows' GNU tools (see [`GnuRust`]), rustup's twin
/// for Microsoft's tools is installed if it is not there, as a Rust too old is updated; a Rust
/// without rustup is reported with what to do.
fn ensure_msvc_rust(root: &Path) -> AnyResult<()> {
    let Some(gnu) = found_gnu_rust(root) else { return Ok(()) };
    let Some(rustup) = &gnu.rustup else {
        return Err(format!(
            "this Rust builds for Windows' GNU tools ({}), and Cosmic Co-op builds with Microsoft's. Install Rust from https://rustup.rs (its default choices are right, and it goes beside this one), then run `sb4 build` again",
            gnu.host
        )
        .into());
    };
    if !gnu.installed && !TWIN_INSTALLED.load(std::sync::atomic::Ordering::Relaxed) {
        println!("This Rust builds for Windows' GNU tools ({}), and Cosmic Co-op builds with Microsoft's: adding rustup's {} beside it (about 1 GB).", gnu.host, gnu.twin);
        install_msvc_rust(rustup, &gnu.twin)?;
    }
    Ok(())
}

/// The path with cargo's own folder (`~/.cargo/bin`) in front, when cargo is not found on the path
/// as it is but is there: a terminal opened before Rust was installed has no such entry.
fn path_with_cargo() -> Option<OsString> {
    let home = sb4_kits::mend::cargo_home()?;
    rustup_first(&home.join("bin"), &std::env::var_os("PATH").unwrap_or_default())
}

/// `path` with rustup's folder `bin` in front, when it has cargo and that is not the cargo found first
/// on `path` already: where cargo is not on the path at all, and where another is first (an older Rust
/// from the system's packages, which rustup's is meant to replace).
fn rustup_first(bin: &Path, path: &OsStr) -> Option<OsString> {
    let own = find_on_path("cargo", Some(bin.as_os_str()))?;
    if find_on_path("cargo", Some(path)) == Some(own) {
        return None;
    }
    std::env::join_paths(std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(path))).ok()
}

/// Whether cargo is there to build with: on the path, or in its own folder (`~/.cargo/bin`).
pub(crate) fn cargo_found() -> bool {
    find_on_path("cargo", std::env::var_os("PATH").as_deref()).is_some() || path_with_cargo().is_some()
}

/// The program `name` in one of the folders of `path`.
pub(crate) fn find_on_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(path?).map(|dir| dir.join(&file)).find(|candidate| candidate.is_file())
}

/// A Rust version as `(major, minor, patch, is_release)`; a nightly, beta or development build
/// of a version is older than its release, which has the point releases' fixes.
pub(crate) type RustVersion = (u32, u32, u32, bool);

/// The oldest Rust that FaceShip asks for: 1.99.1. Its dependencies need 1.95 and its code the
/// 2024 edition's `let` chains, but Rust's point releases 1.96.1 (a miscompiled MIR
/// optimization), 1.97.1 (a miscompiled LLVM optimization) and 1.99.1 (a `bool` returned
/// through FFI, as SDL does, not zero-extended on x86-64) fix compiler bugs that can silently
/// break the game, so an older Rust is not used. 1.100.0 and newer have all of them.
pub(crate) const OLDEST_RUST: RustVersion = (1, 99, 1, true);

/// `OLDEST_RUST` as a player reads it.
pub(crate) fn oldest_rust_text() -> String {
    rust_version_text(OLDEST_RUST)
}

/// A version as written, `1.99.1`.
pub(crate) fn rust_version_text(version: RustVersion) -> String {
    format!("{}.{}.{}{}", version.0, version.1, version.2, if version.3 { "" } else { " (a pre-release)" })
}

/// Rust's version as `rustc --version` or `cargo --version` says it, `rustc 1.99.1 (…)`.
pub(crate) fn rust_version(text: &str) -> Option<RustVersion> {
    let word = text.split_whitespace().nth(1)?;
    let (numbers, pre) = match word.split_once('-') {
        Some((numbers, _)) => (numbers, true),
        None => (word, false),
    };
    let mut numbers = numbers.split('.');
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?, !pre))
}

/// Makes sure the cargo found is a Rust that is new enough. A Rust that came with rustup is
/// updated to the newest stable one (the only channel used, never nightly); any other is
/// reported with what to do. A cargo that does not run is reported by the caller.
fn ensure_rust(root: &Path) -> AnyResult<()> {
    ensure_msvc_rust(root)?;
    let version = |root: &Path| {
        let out = command("cargo").arg("--version").envs(child_env(root, "cargo")).output().ok()?;
        rust_version(&String::from_utf8_lossy(&out.stdout))
    };
    let Some(found) = version(root) else { return Ok(()) };
    if found >= OLDEST_RUST {
        return Ok(());
    }
    let oldest = oldest_rust_text();
    let home = sb4_kits::mend::cargo_home();
    let cargo = find_on_path("cargo", std::env::var_os("PATH").as_deref()).or_else(|| find_on_path("cargo", home?.join("bin").as_os_str().into()));
    let rustup = cargo.and_then(|cargo| find_on_path("rustup", cargo.parent()?.as_os_str().into()));
    let Some(rustup) = rustup else {
        return Err(format!("Rust {} is here, and Cosmic Co-op needs {oldest} or newer (older ones have compiler bugs that were fixed since). This Rust did not come with rustup: install Rust from https://rustup.rs, then run `sb4 build` again", rust_version_text(found)).into());
    };
    // (The toolchain builds use: the twin for Microsoft's tools where the default is for GNU's,
    // found here or named already by the launcher's update.)
    let named = std::env::var("RUSTUP_TOOLCHAIN").ok().filter(|name| is_msvc_twin(name));
    let channel = msvc_instead(root).map(str::to_string).or(named).unwrap_or_else(|| "stable".to_string());
    println!("Rust {} is here, and Cosmic Co-op needs {oldest} or newer: updating it (rustup update {channel}).", rust_version_text(found));
    let updated = command(rustup).args(["update", &channel]).status().is_ok_and(|status| status.success());
    match version(root) {
        Some(now) if now >= OLDEST_RUST => Ok(()),
        _ if updated => Err(format!("Rust is still older than {oldest} after the update: its default is probably not the stable one. Run `rustup default stable`, then run `sb4 build` again").into()),
        _ => Err(format!("`rustup update {channel}` did not succeed: run it in a terminal (Cosmic Co-op needs Rust {oldest} or newer), then run `sb4 build` again").into()),
    }
}

/// A checkout deep enough that Cargo's files in its `target` folder (and in
/// `tools/hd-pack/target`) would pass Windows' 260-character path limit.
pub fn long_checkout(dir: &Path) -> bool {
    cfg!(windows) && std::path::absolute(dir).map_or(dir.as_os_str().len(), |p| p.as_os_str().len()) > 110
}

// ---------------------------------------------------------------------------------------------
// Running programs together
// ---------------------------------------------------------------------------------------------

/// Whether programs may run at the same time here: with the cores for it (the launcher's and
/// the game's compilers each want several) and not told otherwise.
fn may_run_together(options: &Options) -> bool {
    !options.sequential && std::env::var_os("SB4_BUILD_SEQUENTIAL").is_none() && std::thread::available_parallelism().map_or(1, |n| n.get()) >= 6
}

/// The cores a build uses.
fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// The memory, in gigabytes, one compiler of the game takes at its most: 0.85 GB was the largest
/// seen (and 0.3 on average) over a clean build (see PLAN.md, "Build choices and build speed"), and the rest is
/// room. A PC with many cores and little memory would otherwise fill it with as many compilers as
/// it has cores, and then crawl or fail.
const GAME_GB_PER_JOB: f64 = 1.0;

/// The memory free now, in gigabytes; none where it cannot be told.
pub fn free_memory_gb() -> Option<f64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: `status` is a valid, initialised structure with its length set, as the call needs.
        let status = unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            (GlobalMemoryStatusEx(&mut status) != 0).then_some(status)
        }?;
        Some(status.ullAvailPhys as f64 / 1e9)
    }
    #[cfg(not(windows))]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
        Some(line.split_whitespace().nth(1)?.parse::<f64>().ok()? / 1e6)
    }
}

/// How many compilers of the game to run: as many as there are cores, unless the memory
/// free would not hold them (at least two, and never more than the cores). A job count the
/// player set in `CARGO_BUILD_JOBS` is theirs.
pub fn game_jobs(cores: usize, free_gb: Option<f64>) -> usize {
    match free_gb {
        Some(gb) => ((gb / GAME_GB_PER_JOB) as usize).clamp(2, cores.max(2)),
        None => cores,
    }
}

/// The environment that limits the jobs of a cargo that builds the game, where memory is short.
fn game_jobs_env(cores: usize) -> Vec<(&'static str, String)> {
    if std::env::var_os("CARGO_BUILD_JOBS").is_some() {
        return Vec::new();
    }
    let jobs = game_jobs(cores, free_memory_gb());
    if jobs < cores {
        println!("note: {:.0} GB of memory is free, so the game is compiled {jobs} at a time instead of {cores}", free_memory_gb().unwrap_or(0.0));
        vec![("CARGO_BUILD_JOBS", jobs.to_string())]
    } else {
        Vec::new()
    }
}

/// The lines a program printed last, kept to tell why it failed.
#[derive(Default)]
struct Tail(Vec<String>);

impl Tail {
    fn push(&mut self, line: String) {
        if self.0.len() >= 60 {
            self.0.remove(0);
        }
        self.0.push(line);
    }

    fn text(&self) -> String {
        self.0.join("\n")
    }
}

/// A program of the build that failed.
#[derive(Debug)]
struct Failed {
    /// What the player is told.
    words: String,
    /// The last of what it printed.
    output: String,
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.words)
    }
}

impl Error for Failed {}

impl From<String> for Failed {
    fn from(words: String) -> Failed {
        Failed { words, output: String::new() }
    }
}

/// Builds the tools (this program) of the copy of FaceShip in `root`, and gives their program.
pub fn own_tools(root: &Path) -> AnyResult<PathBuf> {
    let args: Vec<OsString> = ["build", "--release", "--locked", "-p", "sb4"].map(OsString::from).to_vec();
    run_cargo("tools", "building that copy's tools", root, root, &args, &[]).map_err(|failed| failed.words)?;
    Ok(root.join("target").join("release").join(format!("sb4{}", std::env::consts::EXE_SUFFIX)))
}

/// Runs a Cargo build as `run_tagged` does, with nothing else of the build running beside it, and
/// once more where it failed on crates that are damaged on this drive (see [`sb4_kits::mend`]):
/// `workspace` is the folder with its `Cargo.lock`.
fn run_cargo(tag: &str, what: &str, dir: &Path, workspace: &Path, args: &[OsString], env: &[(&str, String)]) -> Result<(), Failed> {
    let run = || run_tagged(tag, what, dir, "cargo", args, env);
    run().or_else(|failed| if mend(workspace, &failed) { run() } else { Err(failed) })
}

/// Puts right the crates of `workspace` that are damaged, if its build failed on one.
fn mend(workspace: &Path, failed: &Failed) -> bool {
    sb4_kits::mend::mend(workspace, &failed.output, &mut |line| println!("{line}"))
}

/// Runs a program as `run_step` does, but with its output taken in line by line and printed
/// with `tag` before each, so that programs run together stay readable; on failure the words
/// of the build's own say what to do about it.
fn run_tagged(tag: &str, what: &str, dir: &Path, program: &str, args: &[OsString], extra_env: &[(&str, String)]) -> Result<(), Failed> {
    use std::process::Stdio;
    let mut command = command(program);
    command.args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.env_remove("CARGO_BUILD_TARGET");
    for (name, value) in child_env(dir, program) {
        command.env(name, value);
    }
    // Two programs drawing a progress bar each would write over one another.
    command.env("CARGO_TERM_PROGRESS_WHEN", "never");
    for (name, value) in extra_env {
        command.env(name, value);
    }
    let mut child = command.spawn().map_err(|e| format!("{what}: could not start {program}: {e}"))?;
    let tail = std::sync::Mutex::new(Tail::default());
    std::thread::scope(|scope| {
        let relay = |stream: Box<dyn std::io::Read + Send>| {
            let tail = &tail;
            // (Read to its end whatever it says: a line not in UTF-8, in the system's own code page
            // say, is shown as near as it can be, not taken for the end of the output.)
            scope.spawn(move || {
                let mut reader = std::io::BufReader::new(stream);
                let mut raw = Vec::new();
                while reader.read_until(b'\n', &mut raw).is_ok_and(|read| read > 0) {
                    let line = String::from_utf8_lossy(&raw).trim_end_matches(['\r', '\n']).to_string();
                    raw.clear();
                    println!("[{tag}] {line}");
                    tail.lock().unwrap().push(line);
                }
            });
        };
        relay(Box::new(child.stdout.take().expect("piped")));
        relay(Box::new(child.stderr.take().expect("piped")));
    });
    let status = child.wait().map_err(|e| format!("{what}: {e}"))?;
    if status.success() {
        return Ok(());
    }
    let tail = tail.into_inner().unwrap().text();
    let hint = explain_failure(&tail).map(|hint| format!(". {hint}")).unwrap_or_default();
    let cause = compiler_cause(&tail);
    let cause = if cause.is_empty() { String::new() } else { format!("\nWhat the compiler said:\n{}", cause.join("\n")) };
    Err(Failed { words: format!("{what} failed ({status}){hint}{cause}"), output: tail })
}

/// The lines of a failed build's output that say what went wrong, as the compiler printed them
/// (the first of each error and what follows it), for the window and the log: the last of the
/// output is mostly crates that were stopped because another failed.
pub fn compiler_cause(output: &str) -> Vec<String> {
    let mut cause: Vec<String> = Vec::new();
    let mut follows = 0;
    for line in output.lines() {
        let line = line.trim_end();
        let shown = if line.chars().count() > 240 { format!("{}…", line.chars().take(240).collect::<String>()) } else { line.to_string() };
        let inner = line.trim_start();
        if line.starts_with("error") {
            follows = 2;
        } else if follows > 0 && inner.starts_with('=') {
            follows -= 1;
        } else if follows > 0 && (inner.starts_with('|') || inner.is_empty()) {
            // The frame cargo draws around a note: skipped, the note after it is still part of the error.
            continue;
        } else {
            follows = 0;
            continue;
        }
        if !cause.contains(&shown) {
            cause.push(shown);
        }
    }
    // The compiler's own summary lines, each only a count of what was stopped.
    cause.retain(|line| !line.contains("aborting due to") && !line.contains("build failed, waiting"));
    cause.truncate(10);
    cause
}

/// What to do about a build that failed, from the last of what it printed: the usual reasons a
/// build fails on a player's PC, which is not the code's fault. None for any other.
pub fn explain_failure(output: &str) -> Option<&'static str> {
    let has = |needles: &[&str]| needles.iter().any(|n| output.contains(n));
    if has(&["No space left", "not enough space", "os error 112", "There is not enough space on the disk"]) {
        Some("The drive is full: free some space on it (a clean build needs about 4 GB, more with the HD texture pack) and run `sb4 build` again")
    } else if has(&["Access is denied", "os error 5)", "os error 32", "being used by another process"]) {
        Some("A program of this checkout is still running, so its file cannot be replaced: close the launcher and the game, then run `sb4 build` again")
    } else if has(&["LNK1104", "path too long", "os error 206", "filename or extension is too long"]) {
        Some("Windows could not open a file: either a program of this checkout is still running (close the launcher and the game), or the checkout's folder is too deep (paths pass 260 characters): move it to a short one such as C:\\Cosmic Co-op")
    } else if has(&["linker `cc` not found", "faceship-cc` not found"]) && cfg!(target_os = "linux") {
        Some("There is no C compiler that works here. Run Cosmic Co-op's setup again (or `sb4 build`): it downloads a C toolchain of its own into the toolchain folder, which needs no password, and builds with it")
    } else if has(&["linker `cc` not found", "xcrun: error", "invalid active developer path"]) && cfg!(target_os = "macos") {
        Some("Apple's command line tools are missing or not finished installing: run `xcode-select --install` in Terminal, wait for it to finish, then run setup again")
    } else if has(&["Read-only file system", "os error 30"]) {
        Some("The drive is read-only, so nothing can be written there: choose a folder on a drive that can be written to, and run setup again")
    } else if has(&["Permission denied (os error 13)", "Operation not permitted (os error 1)"]) && cfg!(unix) {
        Some("Linux would not let a program of the build run or be written, which happens on a drive mounted so that programs cannot run from it (an SD card often is) or in a folder you may not write to: use a folder in your home folder on the internal drive, and run setup again")
    } else if has(&["link.exe` not found", "linker `link.exe`", "LNK1181"]) {
        Some("The C++ build tools are missing: install the Visual Studio Build Tools with its \"Desktop development with C++\" part, then run `sb4 build` again")
    } else if has(&["failed to download", "failed to get", "Could not resolve host", "unable to update registry", "spurious network error", "failed to fetch"]) {
        Some("Cargo could not get its crates: check the network connection, then run `sb4 build` again (what was downloaded is kept)")
    } else if has(&["unknown start of token: \\u{0}", "failed to unpack package"]) {
        // (What `mend` could not put right.)
        Some("A part of the build that Cargo fetched is damaged on this drive, as a PC that went off or crashed while it was written leaves it: delete the folder `registry` in the folder `.cargo` of your user folder, then run `sb4 build` again")
    } else if has(&["found invalid metadata files for crate"]) {
        Some("A file of an earlier build is damaged, as a PC that went off or crashed while it was written leaves it: delete the folders `target` and `game/target` in FaceShip's folder, then run `sb4 build` again")
    } else {
        None
    }
}

// ---------------------------------------------------------------------------------------------
// Questions
// ---------------------------------------------------------------------------------------------

/// What the player is told of one part before choosing it.
pub fn describe(part: Part) -> String {
    match part {
        Part::Hd => format!("HD texture pack: every texture upscaled four times in each direction; {HD_TIME}."),
        Part::Dlss => {
            let size = sb4_kits::for_this_system("dlss").or(sb4_kits::find("dlss")).map(|k| k.download_words()).unwrap_or_default();
            let from = if cfg!(windows) { "NVIDIA's Streamline kit" } else { "NVIDIA's DLSS SDK, run by NVIDIA's driver" };
            format!("NVIDIA DLSS ({size} to download): {DLSS_GIVES}, from {from}, for GeForce RTX cards only. {DLSS_NOTICE}")
        }
        Part::Fsr => {
            let size = sb4_kits::for_this_system("fsr").or(sb4_kits::find("fsr")).map(|k| k.download_words()).unwrap_or_default();
            if cfg!(windows) {
                format!("AMD FSR ({size} to download): FSR 3.1 upscaling and FSR 3 frame generation, which run on any graphics card, and FSR 4 upscaling, a neural network for Radeon RX 6000 cards and newer.")
            } else {
                format!("AMD FSR ({size} to download): FSR 3.1 upscaling, which runs on any graphics card.")
            }
        }
        Part::Xess => {
            let size = sb4_kits::find("xess").map(|k| k.download_words()).unwrap_or_default();
            format!("Intel XeSS ({size} to download): XeSS upscaling, which runs on any graphics card.")
        }
    }
}

/// `text` broken into lines of at most `width` characters, at the spaces.
pub fn wrap(text: &str, width: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.len() + 1 + word.len() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines.join("\n")
}

/// Asks about each part in `parts` that is not decided, taking the answers from `input`: yes or
/// no, or nothing for the default (`defaults`). A line that is neither is asked again, and the
/// end of the input answers with the default.
pub fn ask(parts: &[Part], defaults: &Wanted, input: &mut dyn BufRead, out: &mut dyn Write) -> Vec<(Part, bool)> {
    let mut answers = Vec::new();
    if parts.is_empty() {
        return answers;
    }
    let _ = writeln!(out, "\nWhat should be built and fetched? Each can be added later with `sb4 build --{}` and the like, and your answers are kept in hd/choices.txt.", parts[0].id());
    for &part in parts {
        let default = defaults.get(part);
        let _ = writeln!(out, "\n{}", wrap(&describe(part), 78));
        let answer = loop {
            let _ = write!(out, "{}? {} ", if part == Part::Hd { "Build it now" } else { "Fetch it" }, if default { "[Y/n]" } else { "[y/N]" });
            let _ = out.flush();
            let mut line = String::new();
            match input.read_line(&mut line) {
                Ok(0) | Err(_) => {
                    let _ = writeln!(out);
                    break default;
                }
                Ok(_) => match line.trim().to_ascii_lowercase().as_str() {
                    "" => break default,
                    "y" | "yes" => break true,
                    "n" | "no" => break false,
                    _ => {
                        let _ = writeln!(out, "Please answer y or n.");
                    }
                },
            }
        };
        answers.push((part, answer));
    }
    answers
}

/// Whether the build may ask: only where a person is typing at it.
pub(crate) fn on_a_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// The choices for this build: what is kept, over which the command line has its say, and for
/// the parts still undecided the answers of a person at a terminal (kept too) or else the
/// defaults. Returns what is kept (to write) and what the build does about each part.
pub fn settle(root: &Path, options: &Options, can_ask: bool, input: &mut dyn BufRead, out: &mut dyn Write, nvidia: &dyn Fn() -> bool) -> (Choices, Wanted, bool) {
    let mut choices = Choices::read(root);
    let mut changed = false;
    for part in Part::ALL {
        if let Some(on) = options.given.get(part) {
            changed |= choices.get(part) != Some(on);
            choices.set(part, on);
        }
    }
    let mut undecided = choices.undecided();
    undecided.retain(|part| offered_here(*part));
    // What a part is where nobody says: DLSS only where there is an NVIDIA card (asked once, and
    // only when DLSS is left to the default).
    let card = choices.dlss.is_none() && nvidia();
    let defaults = choices.wanted(root, card);
    if can_ask && !undecided.is_empty() {
        for (part, on) in ask(&undecided, &defaults, input, out) {
            choices.set(part, on);
            changed = true;
        }
    }
    let mut wanted = choices.wanted(root, card);
    for part in [Part::Fsr, Part::Xess, Part::Dlss] {
        if options.no_kits || !kit_here(part) {
            wanted.set(part, false);
        }
    }
    (choices, wanted, changed)
}

// ---------------------------------------------------------------------------------------------
// Checks before the long work starts
// ---------------------------------------------------------------------------------------------

/// What a clean build of the launcher, the game and the tools takes on the drive (measured: 2.4 GB
/// for the launcher's and the tools' folder, 0.8 GB for the game's, 0.1 GB for its code), with a
/// margin.
const CLEAN_BUILD_GB: f64 = 3.7;
/// What a build needs on top of the programs already built (their changed parts, the copies kept
/// while they are replaced), with a margin: a second build or an update is not refused for
/// room that a clean build would need.
const REBUILD_GB: f64 = 1.0;
/// What each kit adds when it is not fetched yet: the two kits of FSR and XeSS together came to
/// 0.15 GB; DLSS is a 276 MB download that is kept beside its unpacked files.
const FSR_GB: f64 = 0.1;
const XESS_GB: f64 = 0.1;
const DLSS_GB: f64 = 0.8;
/// What the HD texture pack adds: what is still to be made of it, the models that are not there
/// and, until it is built, the pack builder's own build folder (see `sb4_hd::manage::takes`). A
/// finished pack that this version's builder would make no differently adds nothing, and one that
/// it only adds to (recipe 7's) little.
fn pack_gb(root: &Path) -> f64 {
    use sb4_hd::manage;
    let there = manage::inspect(root);
    match (&there.finished, &there.partial) {
        (Some(finished), None) if finished.up_to_date() => 0.0,
        (Some(finished), None) if finished.recipe == Some(manage::PACK_RECIPE - 1) => manage::takes(root, &there).room_gb - manage::PACK_ROOM_GB + PAINTED_GB,
        _ => manage::takes(root, &there).room_gb,
    }
}

/// What recipe 8 adds to a pack of recipe 7, with a margin: the copies of the painted mip levels.
const PAINTED_GB: f64 = 0.3;

/// Whether the drive has room for this build, but not for its HD texture pack too: the pack is
/// left as it is then, and the programs are built.
fn no_room_for_pack(root: &Path, wanted: &Wanted) -> Option<String> {
    if !wanted.hd {
        return None;
    }
    let (needed, without) = (needed_gb(root, wanted), needed_gb(root, &Wanted { hd: false, ..*wanted }));
    let free = free_space_gb(root)?;
    (free < needed && free >= without)
        .then(|| format!("there is not enough room on the drive for the HD texture pack: {free:.1} GB free, and this build needs about {needed:.1} GB with it"))
}

/// What the drive must have free for this build: only what is not on it yet, so that a build that
/// changes little is not refused for room that it does not use.
pub fn needed_gb(root: &Path, wanted: &Wanted) -> f64 {
    let suffix = std::env::consts::EXE_SUFFIX;
    let built = root.join("target").join("release").join(format!("sb4-launcher{suffix}")).is_file()
        && root.join("game").join("target").join("release").join(format!("sb4-game{suffix}")).is_file();
    let kits = root.join("hd").join("kits");
    let missing = |wanted: bool, id: &str, gb: f64| if wanted && !kits.join(id).is_dir() { gb } else { 0.0 };
    let pack = if wanted.hd { pack_gb(root) } else { 0.0 };
    (if built { REBUILD_GB } else { CLEAN_BUILD_GB })
        + missing(wanted.fsr, "fsr", FSR_GB)
        + missing(wanted.xess, "xess", XESS_GB)
        + missing(wanted.dlss, "dlss", DLSS_GB)
        + pack
}

/// The longest path of a file in the checkout's own folders, with the checkout's path in front:
/// what Windows has to open.
pub fn longest_path(root: &Path) -> usize {
    fn walk(dir: &Path, base: usize, longest: &mut usize, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let path = entry.path();
            // Build output and the player's own game files are not the source's.
            if depth == 0 && (["target", "hd", "sdl", ".git", "nand"].iter().any(|skip| name == *skip) || name.to_string_lossy().starts_with("extracted")) {
                continue;
            }
            if name == "target" {
                continue;
            }
            if path.is_dir() {
                if depth < 12 {
                    walk(&path, base, longest, depth + 1);
                }
            } else {
                *longest = (*longest).max(path.as_os_str().len() - base);
            }
        }
    }
    let base = root.as_os_str().len();
    let mut longest = 0;
    walk(root, base, &mut longest, 0);
    base + longest
}

/// The checks that save a player a long wait for an error that does not say what to do: cargo,
/// the game's files, room on the drive and the folder's depth ([`none_running`] is the one for
/// programs still running). Fails with what to do; says what to be careful about otherwise.
pub fn preflight(root: &Path, game: &Path, wanted: &Wanted) -> AnyResult<()> {
    let cargo = command("cargo").arg("--version").envs(child_env(root, "cargo")).output();
    if !cargo.is_ok_and(|out| out.status.success()) {
        return Err("cargo was not found. Install Rust from https://rustup.rs (the default choices are right), open a new terminal so that it is on the path, and run `sb4 build` again".into());
    }
    ensure_rust(root)?;
    if !game.is_dir() {
        return Err(format!(
            "there is no game folder at {}. Extract your game first (the launcher's Game Files screen does it, or `sb4 extract <disc image>`), then run `sb4 build <folder>`; the folder holds `sys` and `files`",
            game.display()
        )
        .into());
    }
    check_game_folder(game)?;
    if let Err(e) = load_dol(game) {
        return Err(format!("{e}: the folder must be your extracted game (it holds `sys/main.dol`); extract the disc again with `sb4 extract <disc image>` or the launcher's Game Files screen").into());
    }
    let longest = if cfg!(windows) { longest_path(root) } else { 0 };
    if longest > 255 {
        return Err(format!(
            "this folder is too deep for Windows: its longest file path would be {longest} characters, and Windows opens at most 260. Move the checkout to a short folder such as C:\\Cosmic Co-op and run `sb4 build` there"
        )
        .into());
    }
    let needed = needed_gb(root, wanted);
    if let Some(free) = free_space_gb(root).filter(|free| *free < needed) {
        return Err(format!(
            "there is not enough room on the drive: {free:.1} GB free, and this build needs about {needed:.1} GB{}. Free some space, or put the checkout on another drive, and run `sb4 build` again",
            if wanted.hd { " (turn the HD texture pack off with --no-hd to save about 4)" } else { "" }
        )
        .into());
    }
    // macOS: Apple's compiler really compiles and links (the command line tools may be missing, or
    // half installed).
    #[cfg(target_os = "macos")]
    if let Err(why) = crate::toolchain::system_cc_works() {
        return Err(format!(
            "the C compiler does not work ({}): Apple's command line tools are missing or broken. Run `xcode-select --install` in Terminal, wait for it to finish, then run `sb4 build` again",
            why.lines().next().unwrap_or("it did not start")
        )
        .into());
    }
    // Linux: a C compiler that links, the system's or FaceShip's own, which is fetched here when
    // there is none (never a build that cannot succeed).
    #[cfg(target_os = "linux")]
    {
        crate::toolchain::allows_programs(root)?;
        crate::toolchain::ensure(root)?;
    }
    Ok(())
}

/// The launcher's program.
fn launcher_program(root: &Path) -> PathBuf {
    root.join("target").join("release").join(format!("sb4-launcher{}", std::env::consts::EXE_SUFFIX))
}

/// Fails where one of `programs`, which this build would replace, is running.
fn none_running(programs: &[PathBuf]) -> Result<(), String> {
    let running = running_programs(programs);
    if running.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = running.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    let are = if programs.len() > 1 { "the launcher and the game" } else { "the game" };
    Err(format!("{} of this checkout is running, and a running program's file cannot be replaced. Close {are}, then run `sb4 build` again", names.join(" and ")))
}

/// Those of `programs` that cannot be written to, which is so while they run (the launcher's
/// updater moves them aside first, and finds none).
pub fn running_programs(programs: &[PathBuf]) -> Vec<PathBuf> {
    programs.iter().filter(|p| p.is_file() && std::fs::OpenOptions::new().write(true).open(p).is_err()).cloned().collect()
}

/// The free space, in gigabytes, on the drive that holds `dir`; none where it cannot be told.
pub fn free_space_gb(dir: &Path) -> Option<f64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        // The nearest folder that exists: the drive's free space is the same for all of them.
        let existing = std::path::absolute(dir).ok()?.ancestors().find(|d| d.is_dir())?.to_path_buf();
        let wide: Vec<u16> = existing.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free = 0u64;
        // SAFETY: `wide` is a null-terminated path and `free` a valid place for the answer; the
        // other two answers are not asked for.
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free as f64 / 1e9)
    }
    #[cfg(not(windows))]
    {
        // POSIX `df`: the fourth column of its second line is what is free, in 1024-byte blocks.
        let existing = std::path::absolute(dir).ok()?.ancestors().find(|d| d.is_dir())?.to_path_buf();
        let out = std::process::Command::new("df").arg("-Pk").arg(existing).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let blocks: f64 = text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()?;
        Some(blocks * 1024.0 / 1e9)
    }
}

// ---------------------------------------------------------------------------------------------
// The build
// ---------------------------------------------------------------------------------------------

/// How many crates the generated code is split into.
const RECOMPILE_PARTS: usize = 96;

/// The file in `game/code` that says what its code was made from.
const CODE_STAMP: &str = "made-from.txt";

/// A sum of everything the game's program is built from but the player's game files, and the icon
/// made of them: two builds with the same one differ only where the versions of the game do. None
/// where a file cannot be read. (The icon is there from the first build's end on: with it, the sum
/// was another then, and the first version's program was not known again.)
pub fn game_sources(root: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    fn add(hash: &mut Sha256, root: &Path, path: &Path) -> std::io::Result<()> {
        if path.is_dir() {
            let mut inside: Vec<_> = std::fs::read_dir(path)?.map(|entry| entry.map(|e| e.path())).collect::<Result<_, _>>()?;
            inside.sort();
            return inside.iter().filter(|p| !p.ends_with("target") && **p != icon_files(root).0).try_for_each(|p| add(hash, root, p));
        }
        let bytes = std::fs::read(path)?;
        hash.update(path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/"));
        hash.update([0]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
        Ok(())
    }
    let mut hash = Sha256::new();
    let game = root.join("game");
    for part in [root.join("Cargo.toml"), root.join("Cargo.lock"), root.join("crates"), game.join("Cargo.toml"), game.join("Cargo.lock"), game.join("sb4.cfg"), game.join("regions"), game.join("commit.rs"), game.join("app")] {
        add(&mut hash, root, &part).ok()?;
    }
    if let Ok(rustc) = command("rustc").arg("--version").envs(child_env(root, "cargo")).output() {
        hash.update(rustc.stdout);
    }
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The game's program, and those kept for its other versions.
pub fn game_programs(root: &Path) -> Programs {
    Programs::in_folder(root.join("game").join("target").join("release"))
}

/// Makes `game/code` from the player's game files, or finds that it holds what they give already.
pub(crate) fn recompile_for(root: &Path, game: &Path) -> AnyResult<()> {
    let (code, config) = (root.join("game").join("code"), root.join("game").join("sb4.cfg"));
    let stamp = recompile_stamp(&dol_file(game)?, &config, RECOMPILE_PARTS);
    if stamp.is_some() && code_is_current(&code, stamp.as_deref()) {
        println!("Up to date: made already from these game files by this sb4 (game/code).");
        return Ok(());
    }
    forget_stamp(&code);
    recompile(&load_dol(game)?, &code, RECOMPILE_PARTS, &config, region_map(game, &config)?)?;
    if let Some(stamp) = &stamp {
        // Kept for the next build, which skips the whole step when nothing it depends on changed.
        let _ = std::fs::write(code.join(CODE_STAMP), stamp);
    }
    Ok(())
}

/// Takes away the note of what `code` was made from, before it is made again: a recompile that is
/// stopped half way leaves some files of the new version among those of the old one, and the old
/// note would then say that all of it is the old version's.
pub(crate) fn forget_stamp(code: &Path) {
    let _ = std::fs::remove_file(code.join(CODE_STAMP));
}

/// Keeps a copy of the game's program that was just built for `region`, so that the player can come
/// back to this version from another without a build. One that cannot be kept is a build more, then.
fn keep_program(root: &Path, region: Region, sources: Option<&str>) {
    if let Some(sources) = sources
        && let Err(e) = game_programs(root).keep(region, sources)
    {
        println!("note: no copy of the game's program could be kept for {}: {e}", region.name());
    }
}

/// Puts in place the program kept for `region` when it was built from these `sources`: whether it did.
fn put_back(programs: &Programs, region: Region, sources: Option<&str>) -> AnyResult<bool> {
    if !sources.is_some_and(|sources| programs.has(region, sources)) {
        return Ok(false);
    }
    // (It may be the one in place already: an update that brought nothing new to the game.)
    if programs.sources().as_deref() == sources && sb4_settings::built::built_for(&programs.program()) == Some(region) {
        return Ok(true);
    }
    programs.bring_back(region).map_err(|e| format!("the game's program could not be changed (is the game open?): {e}"))?;
    Ok(true)
}

/// `sb4 build --game-only`: the game's program for the version of the game that `game` holds, and
/// nothing else of the build. What the launcher runs when the player picks game files of another
/// version than the program was built for. One built before from the same sources is brought back
/// instead.
fn build_game_only(root: &Path, game: &Path) -> AnyResult<()> {
    let started = Instant::now();
    preflight(root, game, &Wanted::default())?;
    // (Not the launcher's: it is not built here, and is the one that runs this.)
    none_running(&[game_programs(root).program()])?;
    let region = region_of(root, game)?;
    let (programs, sources) = (game_programs(root), game_sources(root));
    let steps = 1 + usize::from(APP_BUNDLE);
    if put_back(&programs, region, sources.as_deref())? {
        println!("\n==> [1/{steps}] The game for {}, built before from the same sources", region.name());
    } else {
        let steps = steps + 1;
        println!("\n==> [1/{steps}] Recompiling the game's code for {} (game/code)", region.name());
        recompile_for(root, game)?;
        println!("\n==> [2/{steps}] Building the game for {} (game/target/release)", region.name());
        programs.begin();
        let dir = root.join("game");
        before_building(&dir, "sb4-game");
        run_cargo("game", "building the game", &dir, &dir, &["build".into(), "--release".into()], &game_jobs_env(cores()))?;
        built_in_place(&dir, "sb4-game")?;
        keep_program(root, region, sources.as_deref());
    }
    #[cfg(target_os = "macos")]
    {
        println!("\n==> The app (target/release/CosmicCoop.app)");
        crate::bundle::make(root, game).map_err(|e| format!("the app could not be made: {e}"))?;
    }
    println!("\nThe game is the one for {} now ({}).", region.name(), seconds(started.elapsed()));
    Ok(())
}

/// The game as Android's library (`game/android`), built for `target` with `env`: where it is.
pub(crate) fn android_library(root: &Path, target: &str, env: &[(&str, String)]) -> AnyResult<PathBuf> {
    let dir = root.join("game");
    let args = ["build", "--release", "-p", "sb4-game-android", "--target", target].map(OsString::from);
    let mut all = game_jobs_env(cores());
    all.extend(env.iter().map(|(name, value)| (*name, value.clone())));
    run_cargo("game", "building the game for Android", &dir, &dir, &args, &all)?;
    let library = target_dir(&dir).join(target).join("release").join("libmain.so");
    if library.is_file() { Ok(library) } else { Err(format!("the build ended without {}", library.display()).into()) }
}

/// What the generated code depends on: the game's executable, the recompiler's configuration and
/// its maps of the game's versions,
/// this program itself (a newer recompiler makes other code) and the number of parts. None where
/// any of them cannot be read.
pub fn recompile_stamp(dol: &Path, config: &Path, parts: usize) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(std::fs::read(dol).ok()?);
    hash.update([0]);
    hash.update(std::fs::read(config).unwrap_or_default());
    for region in sb4_settings::Region::ALL {
        hash.update([0]);
        hash.update(std::fs::read(config.with_file_name("regions").join(format!("{}.map", region.game_id()))).unwrap_or_default());
    }
    hash.update([0]);
    hash.update(std::fs::read(std::env::current_exe().ok()?).ok()?);
    hash.update((parts as u64).to_le_bytes());
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether `code` holds the whole of what the recompiler makes, from the same inputs as `stamp`
/// says: its own note matches, and the first and last crates and the table are there.
pub fn code_is_current(code: &Path, stamp: Option<&str>) -> bool {
    let noted = std::fs::read_to_string(code.join(CODE_STAMP)).ok();
    let whole = ["p000", &format!("p{:03}", RECOMPILE_PARTS - 1), "table"].iter().all(|dir| code.join(dir).join("Cargo.toml").is_file() && code.join(dir).join("src").is_dir());
    whole && stamp.is_some() && noted.as_deref() == stamp
}

/// How long each step took, for the account at the end.
#[derive(Default)]
struct Timings(Vec<(String, Duration)>);

impl Timings {
    fn add(&mut self, what: &str, started: Instant) {
        self.0.push((what.to_string(), started.elapsed()));
    }
}

fn seconds(duration: Duration) -> String {
    let s = duration.as_secs_f64();
    if s >= 120.0 { format!("{} min {:02} s", s as u64 / 60, s as u64 % 60) } else { format!("{s:.0} s") }
}

/// Whether `part` is a kit this system takes, so asked about and fetched: on Windows each kit's
/// own programs; on Linux FSR's upscaler, built for it by this project, once its release is
/// pinned (see `sb4_kits::fsr_linux`), and on x86-64 DLSS's Linux programs; elsewhere none.
pub fn kit_here(part: Part) -> bool {
    part.is_kit() && sb4_kits::for_this_system(part.id()).is_some()
}

/// Whether `part` is asked about, chosen and told of here: what is not a kit, and the kits this
/// system takes.
pub fn offered_here(part: Part) -> bool {
    !part.is_kit() || kit_here(part)
}

/// Why a kit is not there on this system, in a few words.
fn not_here_why(part: Part) -> &'static str {
    if cfg!(target_os = "linux") && part == Part::Fsr { "not built for Linux yet" } else { "a Windows program" }
}

/// The programs have icons from the game's files: on Windows built into each program, on Linux
/// pictures beside them. A Mac's programs have none.
pub const ICONS: bool = !cfg!(target_os = "macos");

/// The icons are built into the programs (Windows resources), which are built again to take
/// them in.
pub const ICONS_BUILT_IN: bool = cfg!(windows);

/// Linux: the game uses the system's SDL 3, which the build looks for, and the launcher is put
/// in the desktop's app menu.
pub const DESKTOP: bool = !cfg!(any(windows, target_os = "macos"));

/// Whether the game takes SDL 3 from a file beside its program: it does on Windows and on macOS.
pub const SDL_BESIDE_GAME: bool = cfg!(any(windows, target_os = "macos"));

/// The file name SDL 3 has beside the game on this system.
pub const SDL_FILE: &str = if cfg!(target_os = "macos") { "libSDL3.dylib" } else { "SDL3.dll" };

/// Whether the build ends by making the app (`target/release/CosmicCoop.app`): on macOS it does.
pub const APP_BUNDLE: bool = cfg!(target_os = "macos");

/// The environment variable the launcher sets when it runs from the app, so that a build that
/// cannot make the app fails instead of leaving the old app in place.
#[cfg(target_os = "macos")]
pub const APP_REQUIRED: &str = "SB4_APP_REQUIRED";

/// The number of steps (headings) a build with these choices prints: recompiling, the HD pack,
/// the launcher and the game, the icons (not on macOS) and both again with them (Windows), and
/// SDL beside the game (Windows and macOS) or the desktop's (Linux), and on macOS the app.
pub fn step_count(wanted: &Wanted) -> usize {
    2 + usize::from(wanted.hd) + usize::from(ICONS) + usize::from(ICONS_BUILT_IN) + usize::from(SDL_BESIDE_GAME) + usize::from(DESKTOP) + usize::from(APP_BUNDLE)
}

/// `sb4 hd-pack`: builds the pack builder, then the pack. The builder skips the work when the
/// pack is up to date and resumes where an earlier run stopped.
pub fn hd_pack(root: &Path, game: &Path, model: Option<&str>, limit: Option<&str>) -> AnyResult<()> {
    let tool = root.join("tools").join("hd-pack");
    let manifest = tool.join("Cargo.toml");
    // The builder first, on its own: what the compiler says of a build that fails is told, and a
    // crate damaged on this drive is put right.
    let build: Vec<OsString> = vec!["build".into(), "--release".into(), "--manifest-path".into(), manifest.clone().into()];
    // (Cargo runs in the checkout, whose own `target` folder is not the builder's.)
    let env = [("CARGO_TARGET_DIR", target_dir(&tool).to_string_lossy().into_owned())];
    run_cargo("hd-pack", "building the HD texture pack's builder", root, &tool, &build, &env)?;
    let (pack, models) = (root.join("hd").join("pack"), root.join("hd").join("models"));
    let mut args: Vec<&OsStr> = ["run", "--release", "--quiet", "--manifest-path"].into_iter().map(OsStr::new).collect();
    args.extend([manifest.as_os_str(), OsStr::new("--"), OsStr::new("build"), game.as_os_str()]);
    args.extend([OsStr::new("--pack"), pack.as_os_str(), OsStr::new("--models"), models.as_os_str()]);
    if let Some(model) = model {
        args.extend([OsStr::new("--model"), OsStr::new(model)]);
    }
    if let Some(limit) = limit {
        args.extend([OsStr::new("--limit"), OsStr::new(limit)]);
    }
    run_step("the HD texture pack", root, "cargo", &args, &env)
}

/// The kits that are wanted, as the table has them.
fn wanted_kits(wanted: &Wanted) -> Vec<&'static sb4_kits::Kit> {
    Part::ALL.into_iter().filter(|part| part.is_kit() && wanted.get(*part)).filter_map(|part| sb4_kits::for_this_system(part.id())).collect()
}

/// What the plan says, for `--dry-run` and the start of a build.
pub fn plan_lines(wanted: &Wanted, root: &Path, parallel: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let line = |part: Part, on: bool, why: &str| format!("  {:<16} {}{why}", part.title(), if on { "yes" } else { "no" });
    let pack_done = sb4_hd::is_complete(&sb4_hd::pack_dir_in_checkout(root));
    lines.push(line(Part::Hd, wanted.hd, if wanted.hd { "" } else if pack_done { " (the pack already made stays in use)" } else { "" }));
    for part in [Part::Dlss, Part::Fsr, Part::Xess] {
        let fetched = sb4_hd::kit_fetched(&sb4_hd::kits_dir_in_checkout(root), part.id());
        let why = match (wanted.get(part), fetched) {
            _ if !kit_here(part) => if not_here_why(part).starts_with('a') { " (a Windows program)" } else { " (not built for Linux yet)" },
            (true, true) => " (already fetched)",
            (false, true) => " (the kit already fetched stays in use)",
            _ => "",
        };
        lines.push(line(part, wanted.get(part), why));
    }
    lines.push(format!("  {:<16} {}", "Run together", if parallel { "yes (the launcher beside the game)" } else { "no" }));
    lines
}

/// The account at the end: what was installed, what was not, and how to add it.
pub fn summary(root: &Path, wanted: &Wanted, hd_failed: bool, kits_failed: &[String], sdl_failed: bool) -> Vec<String> {
    let mut lines = vec!["Installed:".to_string()];
    let exe = |dir: PathBuf, name: &str| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)).is_file();
    lines.push(format!("  launcher           {}", if exe(root.join("target").join("release"), "sb4-launcher") { "yes: target/release/sb4-launcher" } else { "no" }));
    lines.push(format!("  game               {}", if exe(root.join("game").join("target").join("release"), "sb4-game") { "yes: game/target/release/sb4-game" } else { "no" }));
    let pack = sb4_hd::pack_dir_in_checkout(root);
    let hd = match sb4_hd::read_manifest(&pack) {
        Some(m) if hd_failed => format!("an earlier pack ({} textures) stays in use; the new one is not finished: run `sb4 hd-pack` to try again", m.textures),
        Some(m) if wanted.hd => format!("yes ({} textures)", m.textures),
        Some(m) => format!("not updated; the pack made earlier ({} textures) stays in use. Update it with `sb4 build --hd`", m.textures),
        None if hd_failed => "not finished: run `sb4 hd-pack` to try again".to_string(),
        None => format!("no. Add it with `sb4 build --hd` ({HD_TIME_SHORT})"),
    };
    lines.push(format!("  {:<18} {hd}", Part::Hd.title()));
    for part in [Part::Dlss, Part::Fsr, Part::Xess] {
        let kit = sb4_kits::for_this_system(part.id());
        let there = sb4_hd::kit_fetched(&sb4_hd::kits_dir_in_checkout(root), part.id());
        let state = if !kit_here(part) {
            format!("no ({})", not_here_why(part))
        } else if kits_failed.iter().any(|id| id == part.id()) {
            let had = if there { "the one fetched before stays in use; this one could not be fetched" } else { "not fetched (it could not be)" };
            format!("{had}: run `sb4 build --{}` to try again", part.id())
        } else if there {
            "yes".to_string()
        } else {
            format!("no. Add it with `sb4 build --{}` ({} to download)", part.id(), kit.map(|k| k.download_words()).unwrap_or_default())
        };
        lines.push(format!("  {:<18} {state}", part.title()));
    }
    if SDL_BESIDE_GAME {
        let there = root.join("game").join("target").join("release").join(SDL_FILE).is_file();
        let state = match (there, sdl_failed) {
            (true, _) => "yes",
            (false, true) => "no (it could not be fetched): run `sb4 sdl` to try again",
            (false, false) => "no",
        };
        lines.push(format!("  {:<18} {state}", "Gamepad motion"));
    }
    if DESKTOP {
        let state = match crate::desktop::sdl3(&root.join("game").join("target").join("release")) {
            Some(found) => format!("yes: {}", found.display()),
            None => "no: install your system's SDL 3 (3.2 or newer); the game needs it for its window, sound and gamepads".to_string(),
        };
        lines.push(format!("  {:<18} {state}", "SDL 3"));
    }
    #[cfg(target_os = "macos")]
    lines.push(format!("  {:<18} {}", "app", if crate::bundle::app_path(root).is_dir() { "yes: target/release/CosmicCoop.app" } else { "no: run `sb4 app`" }));
    lines
}

/// `sb4 build`.
pub fn build(root: &Path, game: &Path, options: &Options) -> AnyResult<()> {
    if options.game_only {
        return build_game_only(root, game);
    }
    let started = Instant::now();
    let can_ask = on_a_terminal() && !options.dry_run;
    let (choices, wanted, changed) = settle(root, options, can_ask, &mut std::io::stdin().lock(), &mut std::io::stdout(), &sb4_hd::choices::nvidia_card);
    let together = may_run_together(options);
    println!("Building with:");
    for line in plan_lines(&wanted, root, together) {
        println!("{line}");
    }
    if options.dry_run {
        println!("(a dry run: nothing was built or kept)");
        return Ok(());
    }
    let no_room_for_pack = no_room_for_pack(root, &wanted);
    preflight(root, game, &Wanted { hd: wanted.hd && no_room_for_pack.is_none(), ..wanted })?;
    none_running(&[launcher_program(root), game_programs(root).program()])?;
    // Kept once the build can begin: a build that stops at once (no game files, say) has not
    // used the answers, and asks again.
    if changed {
        if let Err(e) = choices.write(root) {
            println!("note: your choices could not be kept ({}: {e}); the next build asks again", Choices::path(root).display());
        }
    }

    let steps = step_count(&wanted);
    let mut step = 0;
    let mut heading = |what: &str| {
        step += 1;
        println!("\n==> [{step}/{steps}] {what}");
    };
    let mut timings = Timings::default();
    let os = |s: &'static str| -> OsString { s.into() };

    heading("Recompiling the game's code (game/code)");
    let t = Instant::now();
    let (region, sources) = (region_of(root, game)?, game_sources(root));
    // A program built before for this version from the same sources is put back instead of built
    // again, which is most of a full build: the code for it is not made again either.
    let programs = game_programs(root);
    let kept = put_back(&programs, region, sources.as_deref())?;
    if kept {
        println!("The game for {} was built before from the same sources: that program is put back, not built again.", region.name());
    } else {
        recompile_for(root, game)?;
        programs.begin();
    }
    timings.add("recompile", t);

    // The pack is optional: when it cannot be made, the launcher and the game are built all the
    // same. A pack that is not wanted is left as it is: a finished one stays in use, and one
    // begun is gone on with when the player turns the pack on.
    let mut hd_failed = false;
    if wanted.hd {
        heading("HD texture pack (hd/pack)");
        let t = Instant::now();
        let made = match no_room_for_pack {
            Some(why) => Err(why.into()),
            None => hd_pack(root, game, options.model.as_deref(), None),
        };
        if let Err(e) = made {
            println!("{}", hd_note(&*e));
            hd_failed = true;
        }
        timings.add("HD texture pack", t);
    }

    // The launcher is the program that writes both icons, and each program takes its icon in as
    // it is built. So the game is built first without a new icon, beside the launcher's first
    // build (nearly all of its compile time is in this step), and once the icons are written
    // each is built again, which is nothing to do where the icon is the one it had. The upscaler
    // kits are fetched meanwhile too: their makers' programs, never kept in the repository, each
    // optional, so the game is built without one that cannot be fetched.
    heading("Building the launcher and the game (target/release, game/target/release)");
    let t = Instant::now();
    let mut launcher_args: Vec<OsString> = vec![os("build"), os("--release"), os("-p"), os("sb4-launcher")];
    if cfg!(windows) {
        launcher_args.extend([os("-p"), os("cosmic-coop-starter")]);
    }
    let game_dir = root.join("game");
    let game_args: Vec<OsString> = vec![os("build"), os("--release")];
    let kits = wanted_kits(&wanted);
    let mut kits_failed: Vec<String> = Vec::new();
    let mut launcher_built: Result<(), Failed> = Ok(());
    let mut code_built: Result<(), Failed> = Ok(());
    before_building(root, "sb4-launcher");
    before_building(&game_dir, "sb4-game");
    // The launcher is the smaller job: beside the game it takes a share of the cores, so
    // that the game, which is not, keeps most of them.
    let launcher_env = if together { vec![("CARGO_BUILD_JOBS", (cores() / 4).max(2).to_string())] } else { Vec::new() };
    let game_env = game_jobs_env(cores());
    if together {
        std::thread::scope(|scope| {
            let launcher = scope.spawn(|| run_tagged("launcher", "building the launcher", root, "cargo", &launcher_args, &launcher_env));
            let fetch = (!kits.is_empty()).then(|| scope.spawn(|| fetch_kits(root, &kits)));
            code_built = if kept { Ok(()) } else { run_tagged("game", "building the game", &game_dir, "cargo", &game_args, &game_env) };
            launcher_built = launcher.join().unwrap_or_else(|_| Err("building the launcher stopped unexpectedly".to_string().into()));
            if let Some(fetch) = fetch {
                kits_failed = fetch.join().unwrap_or_default();
            }
        });
        // Crates damaged on this drive are put right once neither build runs (they share Cargo's
        // folder, so that one's repair is the other's), and what failed is built again.
        let mended = [(&launcher_built, root), (&code_built, &game_dir)].map(|(built, dir)| built.as_ref().is_err_and(|failed| mend(dir, failed)));
        if mended.contains(&true) {
            if launcher_built.is_err() {
                launcher_built = run_cargo("launcher", "building the launcher", root, root, &launcher_args, &launcher_env);
            }
            if code_built.is_err() && launcher_built.is_ok() {
                code_built = run_cargo("game", "building the game", &game_dir, &game_dir, &game_args, &game_env);
            }
        }
    } else {
        launcher_built = run_cargo("launcher", "building the launcher", root, root, &launcher_args, &launcher_env);
        if launcher_built.is_ok() && !kept {
            code_built = run_cargo("game", "building the game", &game_dir, &game_dir, &game_args, &game_env);
        }
        kits_failed = fetch_kits(root, &kits);
    }
    for id in &kits_failed {
        println!("note: the {id} kit could not be fetched; the game is built without it");
    }
    launcher_built?;
    code_built?;
    built_in_place(root, "sb4-launcher")?;
    if !kept {
        built_in_place(&game_dir, "sb4-game")?;
    }
    timings.add("launcher and game", t);

    if ICONS {
        icons(root, game, kept, &mut heading, &mut timings, together, (&launcher_args, &launcher_env), (&game_dir, &game_args, &game_env))?;
    }

    if !kept {
        keep_program(root, region, sources.as_deref());
    }
    // Optional: a game without SDL 3 beside it reads gamepads as it always has, so a download
    // that fails (no network, say) leaves the build done.
    let mut sdl_failed = false;
    if SDL_BESIDE_GAME {
        // (On macOS the one Homebrew has is copied, whatever its version.)
        let version = if cfg!(windows) { sdl::VERSION } else { "3" };
        heading(&format!("Gamepad motion, touchpad and vibration (SDL {version} beside the game)"));
        let t = Instant::now();
        if let Err(e) = sdl::place(&root.join("sdl"), &crate::sdl_dirs(root)) {
            let release = root.join("game").join("target").join("release").join(SDL_FILE);
            let kept = if release.is_file() {
                "the game keeps the SDL library it has"
            } else {
                "the game reads PlayStation and Switch pads without their motion, touchpad and vibration"
            };
            println!("note: {e}; {kept}");
            sdl_failed = true;
        }
        // A Mac with no Vulkan loader, or no MoltenVK for it to load, runs the game from here on
        // MoltenVK alone, beside it (and the app is made with the one downloaded).
        #[cfg(target_os = "macos")]
        if (crate::bundle::homebrew_library("vulkan-loader", "libvulkan.1.dylib").is_none() || crate::bundle::homebrew_library("molten-vk", "libMoltenVK.dylib").is_none())
            && let Err(e) = sdl::place_moltenvk(&root.join("sdl"), &crate::sdl_dirs(root))
        {
            println!("note: {e}");
        }
        timings.add("SDL", t);
    }

    if DESKTOP {
        heading("SDL 3 and the desktop's app menu");
        desktop(root, options.no_desktop);
    }

    // The app is made of what is built and what SDL put in place, so that it comes after them. Like
    // SDL it is a part that can fail with the programs themselves built, which are used from
    // target/release as they were.
    #[cfg(target_os = "macos")]
    {
        heading("The app (target/release/CosmicCoop.app)");
        let t = Instant::now();
        if let Err(e) = crate::bundle::make(root, game) {
            // An update run from the app itself is told to fail here: it would restart from the
            // old app and say it had updated.
            if std::env::var_os(APP_REQUIRED).is_some() {
                return Err(format!("the app could not be made: {e}").into());
            }
            println!("note: {e}; run `sb4 app` to try again");
        }
        timings.add("app", t);
    }

    if let Err(e) = place_starter(root) {
        println!("note: {} could not be put in the main folder: {e}", starter_path(root).display());
    }

    println!("\nBuilt in {}.", seconds(started.elapsed()));
    for (what, took) in &timings.0 {
        println!("  {what:<34} {}", seconds(*took));
    }
    println!();
    for line in summary(root, &wanted, hd_failed, &kits_failed, sdl_failed) {
        println!("{line}");
    }
    #[cfg(target_os = "macos")]
    if crate::bundle::app_path(root).is_dir() {
        println!("\nStart the app: {}", crate::setup::player_path(root).display());
        return Ok(());
    }
    if starter_path(root).is_file() {
        println!("\nStart the game: {}", starter_path(root).display());
    }
    println!("\nStart the launcher: target/release/sb4-launcher");
    Ok(())
}

/// What a player starts, in the main folder where they look for it: a program of its own on
/// Windows, a link to the app on macOS and to the launcher on Linux.
pub(crate) fn starter_path(root: &Path) -> PathBuf {
    let ending = if cfg!(target_os = "macos") { ".app" } else { std::env::consts::EXE_SUFFIX };
    crate::setup::main_folder(root).join(format!("{}{ending}", sb4_settings::product::NAME))
}

#[cfg(unix)]
pub(crate) fn place_starter(root: &Path) -> std::io::Result<()> {
    let program = crate::setup::launcher_path(root);
    if cfg!(target_os = "macos") && !program.is_dir() {
        return Ok(());
    }
    let link = starter_path(root);
    match std::fs::remove_file(&link) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    // (From the main folder on, so that it still leads there once the folder is moved.)
    let program = program.strip_prefix(crate::setup::main_folder(root)).unwrap_or(&program);
    std::os::unix::fs::symlink(program, link)
}

#[cfg(windows)]
fn place_starter(root: &Path) -> std::io::Result<()> {
    let built = root.join("target").join("release").join(format!("CosmicCoopR{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(built, starter_path(root)).map(drop)
}

/// The cargo command line and environment of a program's build.
type Cargo<'a> = (&'a [OsString], &'a [(&'static str, String)]);

/// The programs' icons, and the game and the launcher built again to take them in.
fn icons(
    root: &Path,
    game: &Path,
    game_kept: bool,
    heading: &mut dyn FnMut(&str),
    timings: &mut Timings,
    together: bool,
    (launcher_args, launcher_env): Cargo,
    (game_dir, game_args, game_env): (&Path, &[OsString], &[(&'static str, String)]),
) -> AnyResult<()> {
    // Each program's icon is a picture from the player's game files (its HD copy when the pack
    // is built): the ship for the launcher, the save file's icon for the game. A program whose
    // icon cannot be written is built all the same. On Windows each goes into its program file;
    // on Linux it is a picture beside the program, which the game's window and the desktop's
    // entries show.
    let (game_icon, launcher_icon) = icon_files(root);
    let shown = |icon: &Path| icon.strip_prefix(root).unwrap_or(icon).to_string_lossy().replace('\\', "/");
    heading(&format!("The programs' icons ({}, {})", shown(&launcher_icon), shown(&game_icon)));
    let t = Instant::now();
    let launcher_exe = root.join("target").join("release").join(format!("sb4-launcher{}", std::env::consts::EXE_SUFFIX));
    let write_icon = |flag: &'static str, icon: &Path, program: &str| -> bool {
        // The program as it was built, not through cargo: cargo would build it again first.
        let args = [OsStr::new(flag), game.as_os_str(), icon.as_os_str()];
        let status = command(&launcher_exe).args(args).current_dir(root).status();
        match status {
            Ok(status) if status.success() => true,
            other => {
                let why = match other {
                    Ok(status) => format!("writing the icon failed ({status})"),
                    Err(e) => format!("writing the icon: could not start {}: {e}", launcher_exe.display()),
                };
                let kept = if icon.is_file() { "keeps the icon it had" } else { "gets no program icon" };
                println!("note: {why}; {program} {kept}");
                false
            }
        }
    };
    write_icon("--write-game-icon", &game_icon, "the game");
    let launcher_icon = write_icon("--write-icon", &launcher_icon, "the launcher");
    timings.add("icons", t);
    if !ICONS_BUILT_IN {
        return Ok(());
    }

    // The launcher is built again for its icon (the file is left alone when it holds the same
    // icon, and then there is nothing to build), beside the game's own last build. If it fails (a
    // launcher left open cannot be written over), the game is still built, and the launcher keeps
    // the program file it has.
    heading("Building the game and the launcher again, with their icons");
    let t = Instant::now();
    let mut relaunched: Result<(), Failed> = Ok(());
    let built: Result<(), Failed>;
    // The program put back has its icon in it, and cargo would build it again for sources it takes to be new.
    let build_game = || if game_kept { Ok(()) } else { run_tagged("game", "building the game", game_dir, "cargo", game_args, game_env) };
    if together && launcher_icon {
        built = std::thread::scope(|scope| {
            let launcher = scope.spawn(|| run_tagged("launcher", "building the launcher again", root, "cargo", launcher_args, launcher_env));
            let built = build_game();
            relaunched = launcher.join().unwrap_or_else(|_| Err("building the launcher stopped unexpectedly".to_string().into()));
            built
        });
    } else {
        built = build_game();
        if launcher_icon {
            relaunched = run_tagged("launcher", "building the launcher again", root, "cargo", launcher_args, launcher_env);
        }
    }
    if let Err(e) = relaunched {
        println!("note: {e}; the launcher's program file keeps the icon it had");
    }
    built?;
    timings.add("with their icons", t);
    Ok(())
}

/// Where the game's icon and the launcher's are written: on Windows the files built into the
/// programs, on Linux pictures beside them.
fn icon_files(root: &Path) -> (PathBuf, PathBuf) {
    if ICONS_BUILT_IN {
        (root.join("game").join("app").join("icon.ico"), root.join("launcher").join("icon.ico"))
    } else {
        (root.join("game").join("target").join("release").join("sb4-game.png"), root.join("target").join("release").join("sb4-launcher.png"))
    }
}

/// The launcher in the desktop's app menu.
const LAUNCHER_ENTRY: &str = "Cosmic Co-op Launcher";

/// Linux: says where the game's SDL 3 is (or what to install), and puts the programs' entries in
/// the desktop's app menu (not with `--no-desktop`).
fn desktop(root: &Path, no_desktop: bool) {
    use crate::desktop;
    let (release, game_release) = (root.join("target").join("release"), root.join("game").join("target").join("release"));
    // SDL 3 where the system has none: Debian's package, unpacked here, beside the programs.
    if let Err(e) = sdl::place(&root.join("sdl"), &crate::sdl_dirs(root)) {
        println!("note: {e}");
    }
    match desktop::sdl3(&game_release) {
        Some(found) => println!("The game's SDL 3: {}", found.display()),
        None => println!(
            "note: SDL 3 (libSDL3.so.0, 3.2 or newer) was not found. The game needs it for its window, sound \
             and gamepads: install your system's SDL 3 (libsdl3-0 on Debian and Ubuntu, SDL3 on Fedora, \
             sdl3 on Arch), or put a libSDL3.so.0 you built beside the game"
        ),
    }
    if no_desktop {
        return;
    }
    let (game_icon, launcher_icon) = icon_files(root);
    let (launcher, game) = (release.join("sb4-launcher"), game_release.join("sb4-game"));
    let entries = [
        desktop::Entry {
            id: product::LAUNCHER_APP_ID,
            name: LAUNCHER_ENTRY,
            comment: "Settings, game files and Play",
            program: &launcher,
            icon: &launcher_icon,
            listed: true,
        },
        desktop::Entry { id: product::GAME_APP_ID, name: product::NAME, comment: "The game, started from the launcher", program: &game, icon: &game_icon, listed: false },
    ];
    match desktop::install(&entries) {
        Ok(files) => {
            for file in files {
                println!("wrote {}", file.display());
            }
            println!("The launcher is in your desktop's app menu as {LAUNCHER_ENTRY}.");
        }
        Err(e) => println!("note: {e}; start the launcher from target/release/sb4-launcher"),
    }
}

/// Fetches the kits in `kits` into the checkout's `hd/kits`, each told of as it goes; the names
/// of those that could not be had.
fn fetch_kits(root: &Path, kits: &[&sb4_kits::Kit]) -> Vec<String> {
    let dir = sb4_hd::kits_dir_in_checkout(root);
    let mut failed = Vec::new();
    for kit in kits {
        if sb4_kits::fetch(&[kit], &dir).is_err() {
            failed.push(kit.id.to_string());
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-build-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn asks(parts: &[Part], defaults: &Wanted, typed: &str) -> (Vec<(Part, bool)>, String) {
        let mut out = Vec::new();
        let answers = ask(parts, defaults, &mut typed.as_bytes(), &mut out);
        (answers, String::from_utf8(out).unwrap())
    }

    #[test]
    fn the_sum_of_the_games_sources_is_of_the_sources_alone() {
        let root = std::env::temp_dir().join(format!("sb4-sources-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |file: &str, text: &str| {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        assert_eq!(game_sources(&root), None, "nothing is there");
        for file in ["Cargo.toml", "Cargo.lock", "crates/a/src/lib.rs", "game/Cargo.toml", "game/Cargo.lock", "game/sb4.cfg", "game/regions/SB4E01.map", "game/commit.rs", "game/app/src/main.rs"] {
            write(file, file);
        }
        let sum = game_sources(&root).unwrap();
        // What a build leaves beside them, the icon from the player's files among it, is none of them.
        write("crates/a/target/x", "built");
        write("game/code/p000/src/lib.rs", "the game's");
        std::fs::write(icon_files(&root).0, "icon").unwrap_or_default();
        assert_eq!(game_sources(&root).unwrap(), sum);
        write("crates/a/src/lib.rs", "changed");
        assert_ne!(game_sources(&root).unwrap(), sum);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_full_build_puts_back_the_program_kept_for_the_version_when_the_sources_are_the_same() {
        let dir = std::env::temp_dir().join(format!("sb4-putback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let programs = Programs::in_folder(&dir);
        let program = |region: Region| String::from_utf8(sb4_settings::built::mark(region.game_id()).to_vec()).unwrap();
        for region in [Region::NorthAmerica, Region::Europe] {
            programs.begin();
            std::fs::write(programs.program(), program(region)).unwrap();
            programs.keep(region, "one").unwrap();
        }
        let there = || std::fs::read_to_string(programs.program()).unwrap();
        let europe = program(Region::Europe);
        assert_eq!(there(), europe);
        assert!(!put_back(&programs, Region::NorthAmerica, None).unwrap(), "sources that cannot be read");
        assert!(!put_back(&programs, Region::NorthAmerica, Some("two")).unwrap(), "other sources");
        assert!(!put_back(&programs, Region::Japan, Some("one")).unwrap(), "no program of that version");
        assert_eq!(there(), europe);
        assert!(put_back(&programs, Region::NorthAmerica, Some("one")).unwrap());
        assert_eq!((there(), programs.sources().as_deref()), (program(Region::NorthAmerica), Some("one")));
        // The one in place already is left as it is.
        std::fs::write(programs.program(), program(Region::NorthAmerica) + " itself").unwrap();
        assert!(put_back(&programs, Region::NorthAmerica, Some("one")).unwrap());
        assert!(there().ends_with("itself"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_question_tells_what_each_part_is_and_takes_a_yes_or_no_or_the_default() {
        let defaults = Wanted { hd: false, fsr: true, xess: true, dlss: false };
        let (answers, shown) = asks(&[Part::Hd, Part::Dlss, Part::Fsr], &defaults, "y\n\nmaybe\nNo\n");
        // HD yes; DLSS: the empty line is its default, no; FSR: "maybe" asked again, then No.
        assert_eq!(answers, [(Part::Hd, true), (Part::Dlss, false), (Part::Fsr, false)]);
        assert!(shown.contains("[y/N]") && shown.contains("[Y/n]"), "the default is shown: {shown}");
        assert!(shown.contains("Please answer y or n."), "{shown}");
        // What each is for, how long or how big, and NVIDIA's words where DLSS is chosen.
        assert!(shown.contains("takes") || shown.contains("about 50 minutes"), "{shown}");
        // (On x86-64 Linux the kit is the DLSS SDK's Linux programs.)
        let size = if cfg!(all(target_os = "linux", target_arch = "x86_64")) { "108 MB" } else { "276 MB" };
        assert!(shown.contains(size) && shown.contains("Ray Reconstruction") && shown.contains("driver updater runs at each start"), "{shown}");
        assert!(shown.contains("sb4 build --hd"), "how to add it later: {shown}");
        // The end of the input answers with the defaults.
        let (answers, _) = asks(&[Part::Hd, Part::Fsr], &defaults, "");
        assert_eq!(answers, [(Part::Hd, false), (Part::Fsr, true)]);
        assert!(asks(&[], &defaults, "y\n").0.is_empty());
    }

    #[test]
    fn the_questions_are_broken_into_lines_a_terminal_shows_whole() {
        let wrapped = wrap(&describe(Part::Dlss), 78);
        assert!(wrapped.lines().count() > 3 && wrapped.lines().all(|line| line.len() <= 78), "{wrapped}");
        assert_eq!(wrapped.split_whitespace().collect::<Vec<_>>(), describe(Part::Dlss).split_whitespace().collect::<Vec<_>>(), "no word lost");
        assert_eq!(wrap("", 78), "");
        assert_eq!(wrap("one-long-word-that-does-not-fit", 5), "one-long-word-that-does-not-fit");
    }

    #[test]
    fn nothing_is_asked_where_nobody_is_typing_and_the_choices_are_kept_only_when_made() {
        let root = dir("settle");
        let none = Options::default();
        // Not a terminal: the defaults, and nothing to keep. DLSS follows the card (where there are
        // kits).
        let (choices, wanted, changed) = settle(&root, &none, false, &mut "y\ny\ny\ny\n".as_bytes(), &mut Vec::new(), &|| true);
        assert_eq!((choices, changed), (Choices::default(), false));
        assert_eq!(wanted, Wanted { hd: false, fsr: kit_here(Part::Fsr), xess: kit_here(Part::Xess), dlss: kit_here(Part::Dlss) });
        let (_, wanted, _) = settle(&root, &none, false, &mut "".as_bytes(), &mut Vec::new(), &|| false);
        assert!(!wanted.dlss && !wanted.hd);
        if !cfg!(windows) {
            // Where the kits are not programs of the system, none is asked about or wanted, even
            // one the command line names (on Linux, FSR's and, on x86-64, DLSS's may be).
            let mut given = Options::default();
            given.given.set(Part::Dlss, true);
            given.given.set(Part::Xess, true);
            let mut out = Vec::new();
            let (_, wanted, _) = settle(&root, &given, true, &mut "n\n".as_bytes(), &mut out, &|| true);
            assert!(!wanted.xess && !wanted.hd);
            assert_eq!(wanted.dlss, kit_here(Part::Dlss));
            assert_eq!(wanted.fsr, kit_here(Part::Fsr));
            let shown = String::from_utf8(out).unwrap();
            assert!(!shown.contains("Intel XeSS") && !shown.contains("NVIDIA DLSS"), "named, so not asked: {shown}");
            assert_eq!(shown.contains("AMD FSR"), kit_here(Part::Fsr), "{shown}");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        // The command line decides what it names, is kept, and the rest is asked.
        let mut given = Options::default();
        given.given.set(Part::Hd, false);
        given.given.set(Part::Dlss, true);
        let mut out = Vec::new();
        let (choices, wanted, changed) = settle(&root, &given, true, &mut "n\nn\n".as_bytes(), &mut out, &|| false);
        assert!(changed);
        assert_eq!(choices, Choices { hd: Some(false), fsr: Some(false), xess: Some(false), dlss: Some(true) });
        assert_eq!(wanted, Wanted { hd: false, fsr: false, xess: false, dlss: true });
        let shown = String::from_utf8(out).unwrap();
        assert!(shown.contains("AMD FSR") && shown.contains("Intel XeSS") && !shown.contains("HD texture pack") && !shown.contains("NVIDIA DLSS"), "only what is undecided: {shown}");
        // Kept, and not asked again.
        choices.write(&root).unwrap();
        let (again, wanted_again, changed) = settle(&root, &none, true, &mut "y\ny\ny\ny\n".as_bytes(), &mut Vec::new(), &|| false);
        assert_eq!((again, wanted_again, changed), (choices, wanted, false));
        // --no-kits leaves every kit out this time, and keeps nothing of it.
        let (kept, wanted, changed) = settle(&root, &Options { no_kits: true, ..Options::default() }, false, &mut "".as_bytes(), &mut Vec::new(), &|| true);
        assert!(!wanted.any_kit() && kept == choices && !changed);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn turning_the_pack_off_asks_nothing_of_it_and_touches_nothing_of_it() {
        let root = dir("hd-off");
        let pack = sb4_hd::pack_dir_in_checkout(&root);
        std::fs::create_dir_all(&pack).unwrap();
        let manifest = sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: "m".into(), textures: 7, versions: Vec::new() };
        std::fs::write(pack.join(sb4_hd::MANIFEST), manifest.to_text()).unwrap();
        std::fs::write(pack.join("0000000000000001.dds"), b"dds").unwrap();
        let mut options = Options::default();
        options.given.set(Part::Hd, false);
        let (_, wanted, _) = settle(&root, &options, false, &mut "".as_bytes(), &mut Vec::new(), &|| false);
        assert!(!wanted.hd);
        assert_eq!(step_count(&wanted) + 1, step_count(&Wanted { hd: true, ..wanted }), "no pack step");
        let lines = plan_lines(&wanted, &root, true);
        assert!(lines[0].contains("no") && lines[0].contains("already made stays in use"), "{lines:?}");
        // The finished pack is as it was, and in use, and the summary says so and how to update it.
        assert!(sb4_hd::is_complete(&pack) && pack.join("0000000000000001.dds").is_file());
        let said = summary(&root, &wanted, false, &[], false).join("\n");
        assert!(said.contains("not updated; the pack made earlier (7 textures) stays in use") && said.contains("sb4 build --hd"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_account_says_what_was_installed_and_what_was_not_and_how_to_add_it() {
        let root = dir("summary");
        let wanted = Wanted { hd: false, fsr: true, xess: true, dlss: false };
        let kits = sb4_hd::kits_dir_in_checkout(&root);
        std::fs::create_dir_all(kits.join("fsr")).unwrap();
        std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"x").unwrap();
        let said = summary(&root, &wanted, false, &["xess".to_string()], false).join("\n");
        assert!(said.contains("HD texture pack") && said.contains("no. Add it with `sb4 build --hd`"), "{said}");
        if cfg!(windows) {
            assert!(said.contains("AMD FSR") && said.contains("yes"), "{said}");
            assert!(said.contains("Intel XeSS") && said.contains("not fetched (it could not be)") && said.contains("sb4 build --xess"), "{said}");
            assert!(said.contains("NVIDIA DLSS") && said.contains("sb4 build --dlss") && said.contains("276 MB"), "{said}");
        } else {
            // Elsewhere each kit says why it is not there, and nothing says how to add one (but
            // DLSS's on x86-64 Linux, which is there to fetch).
            assert!(said.lines().any(|line| line.contains("Intel XeSS") && line.contains("no (a Windows program)")), "{said}");
            if kit_here(Part::Dlss) {
                let dlss = format!("sb4 build --dlss` ({} to download)", sb4_hd::choices::DLSS_DOWNLOAD);
                assert!(said.lines().any(|line| line.contains("NVIDIA DLSS") && line.contains(&dlss)), "{said}");
            } else {
                assert!(said.lines().any(|line| line.contains("NVIDIA DLSS") && line.contains("no (a Windows program)")), "{said}");
                assert!(!said.contains("sb4 build --dlss"), "{said}");
            }
            // FSR's, on Linux, once it is released for it; till then, it says so.
            let fsr = if kit_here(Part::Fsr) { "yes" } else if cfg!(target_os = "linux") { "no (not built for Linux yet)" } else { "no (a Windows program)" };
            assert!(said.lines().any(|line| line.contains("AMD FSR") && line.contains(fsr)), "{said}");
            assert!(!said.contains("sb4 build --xess"), "{said}");
        }
        assert!(summary(&root, &wanted, true, &[], false).join("\n").contains("sb4 hd-pack"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_build_says_what_to_do() {
        assert!(explain_failure("error: linking failed\n = note: LINK : fatal error LNK1104: cannot open file").unwrap().contains("too deep"));
        assert!(explain_failure("error: failed to write: Access is denied. (os error 5)").unwrap().contains("close the launcher and the game"));
        assert!(explain_failure("error: No space left on device (os error 28)").unwrap().contains("drive is full"));
        assert!(explain_failure("error: failed to download `x`\n  Could not resolve host: index.crates.io").unwrap().contains("network"));
        assert!(explain_failure("error: linker `link.exe` not found").unwrap().contains("Build Tools"));
        assert!(explain_failure("error: unknown start of token: \\u{0}\n --> x\\openxr-sys-0.15.0\\src\\lib.rs:1:1").unwrap().contains("damaged on this drive"));
        assert_eq!(explain_failure("error[E0308]: mismatched types"), None);
    }

    /// The end of the Steam Deck player's build, as the programs printed it.
    const STEAM_DECK_BUILD: &str = "   Compiling quote v1.0.47\nerror: linker `cc` not found\n  |\n  = note: No such file or directory (os error 2)\n\nerror: could not compile `quote` (build script) due to 1 previous error\nwarning: build failed, waiting for other jobs to finish...\nerror: linker `cc` not found\n  |\n  = note: No such file or directory (os error 2)\n\nerror: could not compile `serde_core` (build script) due to 1 previous error";

    #[test]
    fn a_failed_build_gives_the_lines_the_compiler_said_and_not_the_crates_stopped_after_it() {
        assert_eq!(
            compiler_cause(STEAM_DECK_BUILD),
            [
                "error: linker `cc` not found",
                "  = note: No such file or directory (os error 2)",
                "error: could not compile `quote` (build script) due to 1 previous error",
                "error: could not compile `serde_core` (build script) due to 1 previous error"
            ]
        );
        assert!(compiler_cause("Compiling a v1\nFinished").is_empty());
        let long = format!("error: {}", "x".repeat(500));
        assert!(compiler_cause(&long)[0].chars().count() <= 241);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn no_compiler_on_linux_says_setup_brings_one_and_a_drive_that_will_not_run_programs_is_named() {
        assert!(explain_failure(STEAM_DECK_BUILD).unwrap().contains("toolchain of its own"));
        assert!(explain_failure("error: could not execute process `build-script-build` (never executed)\nCaused by: Permission denied (os error 13)").unwrap().contains("programs cannot run from it"));
        assert!(explain_failure("error: failed to write: Read-only file system (os error 30)").unwrap().contains("read-only"));
    }

    /// A program that prints on both its outputs and ends with `code`.
    fn shell(script: &str) -> (&'static str, Vec<OsString>) {
        if cfg!(windows) { ("cmd", vec!["/C".into(), script.into()]) } else { ("sh", vec!["-c".into(), script.into()]) }
    }

    #[test]
    fn a_program_run_beside_others_is_taken_in_line_by_line_and_its_failure_explained() {
        let here = std::env::temp_dir();
        let (program, args) = shell("echo first line& echo second line 1>&2& exit 0");
        let script = if cfg!(windows) { args } else { shell("echo first line; echo second line >&2").1 };
        assert!(run_tagged("test", "a step", &here, program, &script, &[]).is_ok());
        // Failing, with what a full drive prints: the error says what to do.
        let (program, args) = if cfg!(windows) { shell("echo error: No space left on device (os error 112) 1>&2& exit 3") } else { shell("echo 'error: No space left on device (os error 28)' >&2; exit 3") };
        let error = run_tagged("test", "building the game", &here, program, &args, &[]).unwrap_err().words;
        assert!(error.starts_with("building the game failed") && error.contains("drive is full"), "{error}");
        // Failing for another reason: no advice that does not fit.
        let (program, args) = if cfg!(windows) { shell("echo error[E0308]: mismatched types 1>&2& exit 1") } else { shell("echo 'error[E0308]: mismatched types' >&2; exit 1") };
        let error = run_tagged("test", "building the launcher", &here, program, &args, &[]).unwrap_err().words;
        assert!(error.starts_with("building the launcher failed") && !error.contains("Free some") && !error.contains("close the launcher"), "{error}");
        // A program that is not there.
        let error = run_tagged("test", "a step", &here, "sb4-no-such-program", &[], &[]).unwrap_err().words;
        assert!(error.contains("could not start sb4-no-such-program"), "{error}");
        // What it is given in its environment reaches it.
        let (program, args) = if cfg!(windows) { shell("if \"%SB4_TEST_JOBS%\"==\"3\" (exit 0) else (exit 9)") } else { shell("test \"$SB4_TEST_JOBS\" = 3") };
        assert!(run_tagged("test", "a step", &here, program, &args, &[("SB4_TEST_JOBS", "3".to_string())]).is_ok());
    }

    #[test]
    fn rust_versions_are_read_and_compared() {
        assert_eq!(rust_version("rustc 1.100.1 (3acc79c0c 2026-11-27)"), Some((1, 100, 1, true)));
        assert_eq!(rust_version("cargo 1.99.1 (abc 2026-10-15)"), Some((1, 99, 1, true)));
        assert_eq!(rust_version("rustc 1.101.0-nightly (abc 2026-12-01)"), Some((1, 101, 0, false)));
        assert_eq!(rust_version("rustc 1.75"), None);
        assert_eq!(rust_version(""), None);
        // The point release is what counts: 1.99.0 has the bug 1.99.1 fixes.
        for older in [(1, 95, 0, true), (1, 99, 0, true), (1, 99, 1, false)] {
            assert!(older < OLDEST_RUST, "{older:?} is older than the oldest Rust asked for");
        }
        for new_enough in [(1, 99, 1, true), (1, 100, 0, true), (1, 101, 0, false), (2, 0, 0, true)] {
            assert!(new_enough >= OLDEST_RUST, "{new_enough:?} is new enough");
        }
        assert_eq!(oldest_rust_text(), "1.99.1");
    }

    #[test]
    fn a_rust_for_the_gnu_tools_is_told_from_its_host() {
        // What `rustc -vV` prints for rustup's GNU Rust (issue 1's), and for the Rust FaceShip uses.
        let gnu = "rustc 1.100.1 (3acc79c0c 2026-11-27)\nbinary: rustc\ncommit-hash: 3acc79c0c\nhost: x86_64-pc-windows-gnu\nrelease: 1.100.1\nLLVM version: 21.1.2\n";
        let msvc = gnu.replace("windows-gnu", "windows-msvc");
        assert_eq!(host_of(gnu), Some("x86_64-pc-windows-gnu"));
        assert_eq!(host_of(&msvc), Some("x86_64-pc-windows-msvc"));
        assert_eq!(host_of("host:  \nrelease: 1.100.1"), None, "an empty host is none");
        assert_eq!(host_of(""), None);
        // A GNU host has a twin for Microsoft's tools, always the stable one, for the same processor.
        assert_eq!(msvc_twin("x86_64-pc-windows-gnu").as_deref(), Some("stable-x86_64-pc-windows-msvc"));
        assert_eq!(msvc_twin("x86_64-pc-windows-gnullvm").as_deref(), Some("stable-x86_64-pc-windows-msvc"));
        assert_eq!(msvc_twin("aarch64-pc-windows-gnullvm").as_deref(), Some("stable-aarch64-pc-windows-msvc"));
        assert_eq!(msvc_twin("i686-pc-windows-gnu").as_deref(), Some("stable-i686-pc-windows-msvc"));
        for other in ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-apple-darwin", ""] {
            assert_eq!(msvc_twin(other), None, "{other}");
        }
        // The twin, as the launcher's update names it, is told from other toolchains.
        assert!(is_msvc_twin("stable-x86_64-pc-windows-msvc") && is_msvc_twin("stable-aarch64-pc-windows-msvc"));
        for other in ["stable-x86_64-pc-windows-gnu", "1.100.1-x86_64-pc-windows-msvc", "nightly-x86_64-pc-windows-msvc", "stable", "stable--pc-windows-msvc", "stable-x86_64-pc-windows-msvc-old"] {
            assert!(!is_msvc_twin(other), "{other}");
        }
        // Whether rustup has it, from `rustup toolchain list`: names only, whole.
        let list = "stable-x86_64-pc-windows-gnu (active, default)\nstable-x86_64-pc-windows-msvc\n";
        assert!(lists_toolchain(list, "stable-x86_64-pc-windows-msvc"));
        assert!(lists_toolchain(list, "stable-x86_64-pc-windows-gnu"));
        assert!(!lists_toolchain("stable-x86_64-pc-windows-gnu (active, default)\n", "stable-x86_64-pc-windows-msvc"));
        assert!(!lists_toolchain("stable-x86_64-pc-windows-msvc-old\n", "stable-x86_64-pc-windows-msvc"));
        assert!(!lists_toolchain("no installed toolchains\n", "stable-x86_64-pc-windows-msvc"));
    }

    #[test]
    fn a_toolchain_file_leaves_the_toolchain_to_it() {
        let top = dir("toolchain-file");
        let deep = top.join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        assert!(!toolchain_file_above(&deep));
        std::fs::write(top.join("rust-toolchain.toml"), "[toolchain]\nchannel = \"1.100.1-x86_64-pc-windows-gnu\"\n").unwrap();
        assert!(toolchain_file_above(&deep), "from a folder above");
        assert!(toolchain_file_above(&top), "in the folder itself");
        std::fs::remove_file(top.join("rust-toolchain.toml")).unwrap();
        std::fs::write(deep.join("rust-toolchain"), "stable\n").unwrap();
        assert!(toolchain_file_above(&deep), "the older name");
        assert!(!toolchain_file_above(&top), "not from below");
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn cargo_is_found_where_rustup_puts_it_when_the_path_lacks_it() {
        let bin = dir("cargo-home").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let name = format!("cargo{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(find_on_path("cargo", Some(bin.as_os_str())), None, "an empty folder");
        std::fs::write(bin.join(&name), b"x").unwrap();
        assert_eq!(find_on_path("cargo", Some(bin.as_os_str())), Some(bin.join(&name)));
        let path = std::env::join_paths([PathBuf::from("/nowhere"), bin.clone()]).unwrap();
        assert_eq!(find_on_path("cargo", Some(path.as_os_str())), Some(bin.join(&name)), "second in the list");
        assert_eq!(find_on_path("cargo", None), None);
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn rustups_cargo_goes_first_over_an_older_one_of_the_systems_packages() {
        let root = dir("rustup-first");
        let (bin, system) = (root.join("cargo-home").join("bin"), root.join("usr").join("bin"));
        for folder in [&bin, &system] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let name = format!("cargo{}", std::env::consts::EXE_SUFFIX);
        let join = |parts: &[&Path]| std::env::join_paths(parts.iter().copied()).unwrap();
        // No cargo in rustup's folder yet: nothing to put first.
        assert_eq!(rustup_first(&bin, &join(&[&system])), None);
        std::fs::write(bin.join(&name), b"rustup's").unwrap();
        std::fs::write(system.join(&name), b"the system's").unwrap();
        // The system's is first on the path: rustup's is put in front of it.
        let path = join(&[&system, Path::new("/elsewhere")]);
        assert_eq!(std::env::split_paths(&rustup_first(&bin, &path).unwrap()).next(), Some(bin.clone()));
        // Already first, or later in the list but the only one: left alone, or put first.
        assert_eq!(rustup_first(&bin, &join(&[&bin, &system])), None);
        assert!(rustup_first(&bin, &join(&[Path::new("/elsewhere")])).is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_checkout_in_a_deep_folder_gets_cargo_files_in_a_short_one() {
        let deep = PathBuf::from(format!("C:\\{}", "a-folder\\".repeat(14)));
        let short = PathBuf::from("C:\\Cosmic Co-op");
        assert_eq!(long_checkout(&deep), cfg!(windows));
        assert!(!long_checkout(&short));
        if cfg!(windows) && std::env::var_os("CARGO_BUILD_BUILD_DIR").is_none() {
            let env = child_env(&deep, "cargo");
            assert!(env.iter().any(|(name, value)| name == "CARGO_BUILD_BUILD_DIR" && value.to_string_lossy().contains("{workspace-path-hash}")));
            assert!(child_env(&short, "cargo").iter().all(|(name, _)| name != "CARGO_BUILD_BUILD_DIR"));
            assert!(child_env(&deep, "sb4").is_empty(), "only cargo is told");
        }
    }

    #[test]
    fn a_folder_that_is_too_deep_is_found_before_the_build_starts() {
        let root = dir("deep");
        let deep = root.join("crates").join("render").join("src");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("some_file.rs"), b"x").unwrap();
        // Build output and the player's game files are not counted.
        let output = root.join("target").join("release").join("a-long-name-".repeat(8)).join("another-long-name-".repeat(6));
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(output.join("x"), b"x").unwrap();
        let longest = longest_path(&root);
        assert_eq!(longest, root.join("crates").join("render").join("src").join("some_file.rs").as_os_str().len());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_games_code_is_made_again_only_when_what_it_depends_on_changed() {
        let root = dir("stamp");
        let (dol, config, code) = (root.join("main.dol"), root.join("sb4.cfg"), root.join("code"));
        std::fs::write(&dol, b"dol one").unwrap();
        std::fs::write(&config, b"hook 1").unwrap();
        let stamp = recompile_stamp(&dol, &config, 96).unwrap();
        assert_eq!(recompile_stamp(&dol, &config, 96).as_deref(), Some(stamp.as_str()), "the same inputs, the same stamp");
        // Nothing there yet, then all of it (the first and last part crates and the table).
        assert!(!code_is_current(&code, Some(&stamp)));
        for part in ["p000", "p095", "table"] {
            std::fs::create_dir_all(code.join(part).join("src")).unwrap();
            std::fs::write(code.join(part).join("Cargo.toml"), b"x").unwrap();
        }
        assert!(!code_is_current(&code, Some(&stamp)), "made, but not noted as made from these");
        std::fs::write(code.join(CODE_STAMP), &stamp).unwrap();
        assert!(code_is_current(&code, Some(&stamp)));
        // A recompile for another version that is stopped half way must not leave the note of the old one.
        forget_stamp(&code);
        assert!(!code_is_current(&code, Some(&stamp)));
        std::fs::write(code.join(CODE_STAMP), &stamp).unwrap();
        // Another game file, another configuration, another number of parts: made again.
        std::fs::write(&dol, b"dol two").unwrap();
        assert!(!code_is_current(&code, recompile_stamp(&dol, &config, 96).as_deref()));
        std::fs::write(&dol, b"dol one").unwrap();
        std::fs::write(&config, b"hook 2").unwrap();
        assert!(!code_is_current(&code, recompile_stamp(&dol, &config, 96).as_deref()));
        std::fs::write(&config, b"hook 1").unwrap();
        assert!(!code_is_current(&code, recompile_stamp(&dol, &config, 64).as_deref()));
        assert!(code_is_current(&code, recompile_stamp(&dol, &config, 96).as_deref()));
        // A crate gone is made again; a stamp that cannot be made means making them.
        std::fs::remove_dir_all(code.join("p095")).unwrap();
        assert!(!code_is_current(&code, Some(&stamp)));
        assert_eq!(recompile_stamp(&root.join("none.dol"), &config, 96), None);
        assert!(!code_is_current(&code, None));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_game_folder_says_how_to_get_one() {
        let root = dir("nogame");
        let wanted = Wanted::default();
        let error = preflight(&root, &root.join("extracted"), &wanted).unwrap_err().to_string();
        // (A machine without cargo says that first: both say what to do.)
        assert!(error.contains("cargo was not found") || (error.contains("no game folder") && error.contains("sb4 extract")), "{error}");
        std::fs::create_dir_all(root.join("extracted")).unwrap();
        let error = preflight(&root, &root.join("extracted"), &wanted).unwrap_err().to_string();
        assert!(error.contains("cargo was not found") || error.contains("sys/main.dol"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_running_program_is_found_before_the_build_starts() {
        let root = dir("running");
        let release = root.join("target").join("release");
        std::fs::create_dir_all(&release).unwrap();
        let exe = release.join(format!("sb4-launcher{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&exe, b"x").unwrap();
        let game = game_programs(&root).program();
        std::fs::create_dir_all(game.parent().unwrap()).unwrap();
        std::fs::write(&game, b"x").unwrap();
        assert_eq!(launcher_program(&root), exe);
        let both = [exe.clone(), game.clone()];
        assert!(running_programs(&both).is_empty(), "a file that can be written is not running");
        assert_eq!(none_running(&both), Ok(()));
        #[cfg(windows)]
        {
            // Windows holds a running program's file; opening it without sharing does the same.
            use std::os::windows::fs::OpenOptionsExt;
            let _held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&exe).unwrap();
            assert_eq!(running_programs(&both), [exe.clone()]);
            assert!(none_running(&both).unwrap_err().contains("Close the launcher and the game"));
            // The launcher runs while it has the game built for another version of the game.
            assert_eq!(none_running(std::slice::from_ref(&game)), Ok(()));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_program_cargo_put_elsewhere_is_not_taken_for_built() {
        let root = dir("elsewhere");
        let file = format!("sb4-game{}", std::env::consts::EXE_SUFFIX);
        assert!(built_in_place(&root, "sb4-game").unwrap_err().contains("there is no"));
        let write = |folder: &str, age: u64| {
            let path = root.join("target").join(folder).join(&file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"x").unwrap();
            let when = std::time::SystemTime::now() - Duration::from_secs(age);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(when).unwrap();
        };
        write("release", 100);
        assert_eq!(built_in_place(&root, "sb4-game"), Ok(()));
        // Another system's, built by hand, says nothing; this one's own folder does.
        write("riscv64-unknown-none/release", 10);
        assert_eq!(built_in_place(&root, "sb4-game"), Ok(()));
        let system = if cfg!(target_os = "macos") { "darwin" } else { std::env::consts::OS };
        write(&format!("{}-any-{system}/release", std::env::consts::ARCH), 10);
        assert!(built_in_place(&root, "sb4-game").unwrap_err().contains("build.target"));
        // Before the next build it is made old: one that Cargo does not make again there says nothing.
        before_building(&root, "sb4-game");
        assert_eq!(built_in_place(&root, "sb4-game"), Ok(()));
        write(&format!("{}-any-{system}/release", std::env::consts::ARCH), 0);
        assert!(built_in_place(&root, "sb4-game").is_err());
        // Whatever the player's own settings say, what is built goes to the workspace's own folder.
        let env = child_env(&root, "cargo");
        assert!(env.iter().any(|(name, value)| name == "CARGO_TARGET_DIR" && Path::new(value) == root.join("target")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_game_is_compiled_as_many_at_a_time_as_the_memory_holds() {
        // Plenty of memory: one per core. Little: fewer, never below two, never above the cores.
        assert_eq!(game_jobs(16, Some(64.0)), 16);
        assert_eq!(game_jobs(16, Some(8.0)), 8);
        assert_eq!(game_jobs(16, Some(2.0)), 2, "at least two");
        assert_eq!(game_jobs(4, Some(64.0)), 4);
        assert_eq!(game_jobs(1, Some(0.5)), 2, "two at least");
        assert_eq!(game_jobs(12, None), 12, "not told: as before");
        if cfg!(windows) {
            assert!(free_memory_gb().is_some_and(|gb| gb > 0.0));
        }
    }

    #[test]
    fn a_build_needs_only_the_room_for_what_is_not_there_yet() {
        let root = dir("room");
        let none = Wanted::default();
        let clean = needed_gb(&root, &none);
        assert!((3.0..6.0).contains(&clean), "a clean build is about 4 GB, not 12: {clean}");
        // Programs built before: a rebuild or an update needs little more than a margin.
        let suffix = std::env::consts::EXE_SUFFIX;
        for exe in [root.join("target").join("release").join(format!("sb4-launcher{suffix}")), root.join("game").join("target").join("release").join(format!("sb4-game{suffix}"))] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&exe, b"x").unwrap();
        }
        let rebuild = needed_gb(&root, &none);
        assert!(rebuild <= 1.5, "{rebuild}");
        // A kit or the pack adds its room only while it is missing.
        let dlss = Wanted { dlss: true, ..Wanted::default() };
        let hd = Wanted { hd: true, ..Wanted::default() };
        assert!(needed_gb(&root, &dlss) > rebuild + 0.5);
        assert!(needed_gb(&root, &hd) >= rebuild + 4.5, "the pack, the models and the builder's own build");
        std::fs::create_dir_all(root.join("hd").join("kits").join("dlss")).unwrap();
        assert_eq!(needed_gb(&root, &dlss), rebuild);
        // A pack only begun still takes its room, less what it holds; a finished one takes none,
        // and one the recipe before made a little.
        let pack = sb4_hd::pack_dir_in_checkout(&root);
        std::fs::create_dir_all(&pack).unwrap();
        assert!(needed_gb(&root, &hd) >= rebuild + 4.5);
        let note = |recipe: u32| std::fs::write(pack.join(sb4_hd::BUILD_NOTE), format!("recipe = {recipe}\n")).unwrap();
        note(sb4_hd::manage::PACK_RECIPE);
        let manifest = sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: "m".into(), textures: 1, versions: Vec::new() };
        std::fs::write(pack.join(sb4_hd::MANIFEST), manifest.to_text()).unwrap();
        assert_eq!(needed_gb(&root, &hd), rebuild);
        let builder = sb4_hd::manage::builder_in_checkout(&root);
        std::fs::create_dir_all(builder.parent().unwrap()).unwrap();
        std::fs::write(&builder, b"x").unwrap();
        note(sb4_hd::manage::PACK_RECIPE - 1);
        let added = needed_gb(&root, &hd) - rebuild;
        assert!((0.2..0.8).contains(&added), "{added}");
        note(1);
        assert!(needed_gb(&root, &hd) >= rebuild + 1.9, "made anew, beside it");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_free_space_of_a_drive_is_told() {
        let free = free_space_gb(&std::env::temp_dir().join("not-made-yet").join("deeper"));
        assert!(free.is_some_and(|gb| gb > 0.0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_build_has_four_steps_without_the_pack_and_the_account_names_the_app() {
        let wanted = Wanted { hd: false, ..Wanted::default() };
        // Recompiling, the launcher and the game, SDL, the app.
        assert_eq!(step_count(&wanted), 4);
        let root = dir("mac-app");
        let said = summary(&root, &wanted, false, &[], false).join("\n");
        assert!(said.contains("no: run `sb4 app`"), "{said}");
        let app = crate::bundle::app_path(&root);
        std::fs::create_dir_all(&app).unwrap();
        assert!(summary(&root, &wanted, false, &[], false).join("\n").contains("yes: target/release/CosmicCoop.app"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
