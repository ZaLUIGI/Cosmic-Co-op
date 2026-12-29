//! Asking GitHub, through the git program, what versions exist, and comparing them with this
//! copy. The launcher never holds a password or a token and never signs in by itself: git on
//! the player's PC is signed in through its own credential manager, and what it can reach the
//! launcher can reach. Nothing about the player is sent: only "which versions are there".
//! (A copy the setup program made has no git history: [`super::copy`] asks GitHub's releases.)

use super::logic::{self, Decision, Follow, Release, Remote};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

/// Why something in updating could not be done, in words for the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    GitMissing,
    NoNetwork,
    NotSignedIn,
    TimedOut,
    /// This launcher runs from neither a checkout of the project nor a copy its setup program made.
    NotCheckout,
    /// GitHub has nothing at the address asked: no release published yet, say.
    NotFound,
    /// RecompLauncher started it (`RECOMPLAUNCHER` is set): it installs each release itself, and
    /// two updaters on one folder would fight.
    ByRecompLauncher,
    /// The checkout has no GitHub address to ask.
    NoOrigin,
    CargoMissing,
    /// The update was not started or went no further, because of this plain reason. Nothing was changed.
    Refused(String),
    /// A build step failed.
    Build { step: String, last: String },
    Other(String),
}

/// What the player calls the machine this runs on, in the launcher's messages.
pub fn this_computer() -> &'static str {
    if cfg!(target_os = "macos") { "Mac" } else { "PC" }
}

impl UpdateError {
    /// What to tell the player.
    pub fn plain(&self) -> String {
        match self {
            Self::GitMissing => format!(
                "Git is not installed on this {}, so the launcher cannot ask GitHub for updates. Install {}, then check again.",
                this_computer(),
                if cfg!(target_os = "macos") { "Git (Xcode's command line tools, or Homebrew's git)" } else if cfg!(target_os = "linux") { "git with your system's packages (for example `sudo apt install git`)" } else { "Git for Windows" }
            ),
            Self::NoNetwork => "Could not reach GitHub. Check the internet connection, then check again.".into(),
            Self::NotSignedIn => "GitHub did not let git in. Sign in to GitHub in git, then check again.".into(),
            Self::TimedOut => "GitHub took too long to answer. Try again in a moment.".into(),
            Self::NotCheckout => "This copy of the launcher is in neither a folder the Cosmic Co-op setup program made nor a git checkout of the project, so it cannot update itself. To update it, run a newer Cosmic Co-op setup program.".into(),
            Self::NotFound => "GitHub had nothing to answer with. Try again later.".into(),
            Self::NoOrigin => "This copy of the project has no GitHub address, so it cannot update itself.".into(),
            Self::ByRecompLauncher => "RecompLauncher keeps Cosmic Co-op up to date: it installs each new release itself.".into(),
            Self::CargoMissing => format!("Rust was not found on this {}, so the update cannot be built. Install it from rustup.rs, then try again.", this_computer()),
            Self::Refused(why) => why.clone(),
            Self::Build { step, last } => {
                if last.is_empty() {
                    format!("The update could not be built: {step} failed.")
                } else {
                    format!("The update could not be built: {step} failed. {last}")
                }
            }
            Self::Other(why) => why.clone(),
        }
    }

    /// This copy can never update itself: the screen stops offering it.
    pub fn is_permanent(&self) -> bool {
        matches!(self, Self::NotCheckout | Self::NoOrigin | Self::ByRecompLauncher)
    }
}

/// Whether RecompLauncher started this program: it gives `RECOMPLAUNCHER=1` to everything it starts.
pub fn under_recomplauncher(value: Option<std::ffi::OsString>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

/// The checkout this launcher updates, as [`find_checkout`] finds it; none when RecompLauncher
/// started it, which updates the folder itself.
pub fn own_checkout(exe: &Path) -> Result<PathBuf, UpdateError> {
    if under_recomplauncher(std::env::var_os("RECOMPLAUNCHER")) {
        return Err(UpdateError::ByRecompLauncher);
    }
    find_checkout(exe)
}

/// The folder this launcher updates, and whether it is a copy the setup program made (updated
/// with a newer setup program, see [`super::copy`]) and not a checkout (updated through git).
/// None when RecompLauncher started it or had the copy made: it installs each release itself.
pub fn own_folder(exe: &Path) -> Result<(PathBuf, bool), UpdateError> {
    match own_checkout(exe) {
        Ok(checkout) => Ok((checkout, false)),
        Err(UpdateError::NotCheckout) => match super::copy::find_copy(exe) {
            Some(copy) if super::copy::recomplaunchers(&copy) => Err(UpdateError::ByRecompLauncher),
            Some(copy) => Ok((copy, true)),
            None => Err(UpdateError::NotCheckout),
        },
        Err(error) => Err(error),
    }
}

/// Which problem a failed git command's message is about.
pub fn classify_failure(message: &str) -> UpdateError {
    let text = message.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&[
        "authentication failed",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
        "repository not found",
        "permission denied",
        "returned error: 401",
        "returned error: 403",
        "http basic: access denied",
        "invalid username or password",
        "logon failed",
        "support for password authentication was removed",
    ]) {
        UpdateError::NotSignedIn
    } else if has(&[
        "could not resolve host",
        "failed to connect",
        "could not connect",
        "connection timed out",
        "connection reset",
        "connection refused",
        "network is unreachable",
        "no route to host",
        "temporary failure in name resolution",
        "unable to access",
        "recv failure",
        "ssl connection",
        "schannel",
        "early eof",
        "the remote end hung up",
    ]) {
        UpdateError::NoNetwork
    } else {
        let line = message
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or("git failed")
            .trim_start_matches("fatal: ")
            .trim_start_matches("error: ")
            .to_string();
        UpdateError::Other(format!("Git said: {line}"))
    }
}

/// What a failed git command that only works on this PC said went wrong. (The words
/// [`classify_failure`] looks for mean something else here: a file that may not be written is no
/// failed sign-in.)
fn local_failure(output: &Output) -> UpdateError {
    let said: Vec<&str> = output.err.lines().chain(output.out.lines()).map(str::trim).filter(|l| !l.is_empty()).collect();
    // From the first line that says what is wrong: the names of the files follow it.
    let first = said.iter().position(|l| l.starts_with("error: ") || l.starts_with("fatal: ")).unwrap_or(0);
    let told = said[first..].iter().take(3).map(|l| l.trim_start_matches("fatal: ").trim_start_matches("error: ")).collect::<Vec<_>>().join(" ");
    UpdateError::Other(format!("Git said: {}", if told.is_empty() { "git failed" } else { &told }))
}

/// Where `name` is: on the PATH, else in the places it is usually installed.
pub fn find_program(name: &str, extra: &[PathBuf]) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let on_path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    on_path.iter().chain(extra).map(|dir| dir.join(&file)).find(|p| p.is_file())
}

/// Where git is, when it is not on the PATH: where its installer puts it. On macOS that is
/// Homebrew's folders (for either kind of Mac), then the system's own, which a program started
/// from the Finder has on its PATH but a build may not.
#[cfg(target_os = "macos")]
fn git_places() -> Vec<PathBuf> {
    ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from).into()
}

/// Where git is, when it is not on the PATH: where its installer puts it.
#[cfg(not(target_os = "macos"))]
fn git_places() -> Vec<PathBuf> {
    ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"]
        .iter()
        .filter_map(|var| std::env::var_os(var))
        .flat_map(|base| {
            let base = PathBuf::from(base);
            [base.join("Git").join("cmd"), base.join("Programs").join("Git").join("cmd")]
        })
        .collect()
}

/// The Cargo the builds use (the updates, and the HD texture pack's): rustup's own (in cargo's folder) first, which is the Rust
/// setup made sure is new enough, then any on the PATH or in the usual places (an older Rust from
/// the system's packages may come first on the PATH). Anything that builds with Cargo finds it
/// through this.
pub fn find_cargo() -> Option<PathBuf> {
    let file = format!("cargo{}", std::env::consts::EXE_SUFFIX);
    let homes = std::env::var_os("CARGO_HOME").map(PathBuf::from).into_iter().chain(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join(".cargo")));
    homes.map(|home| home.join("bin").join(&file)).find(|path| path.is_file()).or_else(|| find_program("cargo", &cargo_places()))
}

/// Cargo's own folder, where its installer puts the programs, for a launcher started from a place
/// that has no `cargo` on its PATH.
pub fn cargo_places() -> Vec<PathBuf> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut places: Vec<PathBuf> = std::env::var_os("CARGO_HOME")
        .map(|h| PathBuf::from(h).join("bin"))
        .into_iter()
        .chain(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join(".cargo").join("bin")))
        .collect();
    // Homebrew's rustup and rust put theirs here; a program started from the Finder does not
    // have these folders on its PATH.
    #[cfg(target_os = "macos")]
    places.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    places
}

/// The result of a git command.
#[derive(Clone, Debug)]
pub struct Output {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// How long a command that only reads this copy may take.
const LOCAL_LIMIT: Duration = Duration::from_secs(30);
/// How long one that writes the copy's files may take: ended half way, it would leave them half
/// changed.
const MOVE_LIMIT: Duration = Duration::from_secs(600);
/// How long asking GitHub a question may take.
const NETWORK_LIMIT: Duration = Duration::from_secs(45);
/// How long getting the new version's history may take, on a slow connection. (One that has
/// stopped is given up on sooner, by git itself.)
const FETCH_LIMIT: Duration = Duration::from_secs(900);

/// Runs a program to the end, giving up (and ending it) after `limit`. No console window opens
/// and nothing is read from the keyboard.
pub fn run_quiet(mut command: Command, limit: Duration) -> Result<Output, std::io::Error> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_window(&mut command);
    let mut child = command.spawn()?;
    // (Told through a channel, not waited for as threads: the pipes close only when everything the
    // program started has ended too, and an ssh that waits at a question of its own never does.)
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            let _ = tell.send(String::from_utf8_lossy(&bytes).into_owned());
        });
        told
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let err = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let started = std::time::Instant::now();
    let too_long = || Output { code: -2, out: String::new(), err: "sb4-timeout".into() };
    let code = loop {
        if let Some(status) = child.try_wait()? {
            break status.code().unwrap_or(-1);
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(too_long());
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    // What it wrote last is still in the pipes, a moment's reading.
    let rest = || limit.saturating_sub(started.elapsed()).max(Duration::from_secs(5));
    match (out.recv_timeout(rest()), err.recv_timeout(rest())) {
        (Ok(out), Ok(err)) => Ok(Output { code, out, err }),
        _ => Ok(too_long()),
    }
}

/// Keeps a program that is started from showing a console window.
pub fn hide_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// The git program, working in one checkout.
#[derive(Clone, Debug)]
pub struct Git {
    pub exe: PathBuf,
    pub dir: PathBuf,
}

impl Git {
    pub fn new(dir: &Path) -> Git {
        let exe = find_program("git", &git_places()).unwrap_or_else(|| PathBuf::from("git"));
        Git { exe, dir: dir.to_path_buf() }
    }

    fn command(&self, args: &[&str], network: bool) -> Command {
        let mut command = Command::new(&self.exe);
        // Never ask anything: a git that wants a password or a sign-in window fails instead, and
        // the English messages are the ones read for what went wrong.
        command
            .current_dir(&self.dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("LC_ALL", "C")
            .env("LANGUAGE", "C")
            // Git for Windows stops at 260 characters unless told otherwise, and its own files in
            // a deep checkout pass that. Its housekeeping would run within the command, and the
            // time it takes would count as the command's.
            .args(["-c", "core.longpaths=true", "-c", "gc.auto=0", "-c", "maintenance.auto=false"]);
        if network {
            // A connection that has gone quiet is given up on, rather than waited for.
            command.args(["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=25"]);
        }
        command.args(args);
        command
    }

    /// Whether the player has said how git is to run ssh.
    fn ssh_is_set(&self) -> bool {
        ["GIT_SSH_COMMAND", "GIT_SSH"].iter().any(|name| std::env::var_os(name).is_some())
            || run_quiet(self.command(&["config", "core.sshCommand"], false), LOCAL_LIMIT).is_ok_and(|told| !told.out.trim().is_empty())
    }

    fn run_with(&self, args: &[&str], network: bool, limit: Duration) -> Result<Output, UpdateError> {
        let mut command = self.command(args, network);
        if network && !self.ssh_is_set() {
            // Nor may ssh ask (for a key's passphrase, about a host not known): it fails instead.
            command.env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes");
        }
        let output = run_quiet(command, limit).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => UpdateError::GitMissing,
            _ => UpdateError::Other(format!("Could not start git: {e}")),
        })?;
        if output.err.ends_with("sb4-timeout") {
            let local = UpdateError::Other(format!("Git took too long on this {}. Try again in a moment.", this_computer()));
            return Err(if network { UpdateError::TimedOut } else { local });
        }
        Ok(output)
    }

    /// Runs a command that works on this PC; the answer is whatever it came to.
    pub fn run(&self, args: &[&str]) -> Result<Output, UpdateError> {
        self.run_with(args, false, LOCAL_LIMIT)
    }

    /// Runs one that writes this copy's files.
    fn run_moving(&self, args: &[&str]) -> Result<Output, UpdateError> {
        self.run_with(args, false, MOVE_LIMIT)
    }

    /// Runs one that must succeed, and gives its output.
    pub fn ok(&self, args: &[&str]) -> Result<String, UpdateError> {
        let output = self.run(args)?;
        if output.code == 0 { Ok(output.out) } else { Err(local_failure(&output)) }
    }

    /// Runs one that talks to GitHub and must succeed.
    pub fn ok_network(&self, args: &[&str]) -> Result<String, UpdateError> {
        let limit = if args.first() == Some(&"fetch") { FETCH_LIMIT } else { NETWORK_LIMIT };
        let output = self.run_with(args, true, limit)?;
        if output.code == 0 { Ok(output.out) } else { Err(classify_failure(&format!("{}\n{}", output.err, output.out))) }
    }

    /// Whether the commit `sha` is already part of this copy's version.
    pub fn contains(&self, sha: &str) -> bool {
        self.run(&["merge-base", "--is-ancestor", sha, "HEAD"]).is_ok_and(|o| o.code == 0)
    }
}

/// The checkout the launcher program is in: the folder above `target/<profile>` that has the
/// project's own folders and a git repository.
pub fn find_checkout(exe: &Path) -> Result<PathBuf, UpdateError> {
    exe.ancestors()
        .skip(1)
        .find(|dir| dir.join("game").join("Cargo.toml").is_file() && dir.join("tools").join("sb4").join("Cargo.toml").is_file() && dir.join(".git").exists())
        .map(Path::to_path_buf)
        .ok_or(UpdateError::NotCheckout)
}

/// What is installed: this copy's commit and, when it is at or after a release, which.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub commit: String,
    pub short: String,
    /// The date the commit was made, as `2026-12-13`.
    pub date: String,
    /// The newest release at or before this commit.
    pub tag: Option<String>,
    /// Changes made after that release.
    pub after: u32,
}

impl Installed {
    /// The version to show: the release, else the launcher's own version number.
    pub fn version(&self) -> String {
        self.tag.clone().unwrap_or_else(|| format!("v{}", env!("CARGO_PKG_VERSION")))
    }
}

pub fn installed(git: &Git) -> Result<Installed, UpdateError> {
    let origin = git.run(&["remote", "get-url", "origin"])?;
    match origin.code {
        0 => {}
        // Git's own answer for a remote it does not have; anything else is another trouble (a
        // copy that belongs to another user, which git then says how to allow).
        2 => return Err(UpdateError::NoOrigin),
        _ => return Err(local_failure(&origin)),
    }
    let log = git.ok(&["log", "-1", "--format=%H%n%h%n%cs", "HEAD"])?;
    let mut lines = log.lines().map(|l| l.trim().to_string());
    let (commit, short, date) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
    if commit.is_empty() {
        return Err(UpdateError::Other("This copy of the project has no commits.".into()));
    }
    let described = git.run(&["describe", "--tags", "--long", "--match", "v[0-9]*", "--exclude", "v*-*"])?;
    let (tag, after) = match (described.code, logic::parse_describe(&described.out)) {
        (0, Some((tag, after))) => (Some(tag), after),
        _ => (None, 0),
    };
    Ok(Installed { commit, short, date, tag, after })
}

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    UpToDate,
    /// Following releases, and none has been published yet.
    NoRelease,
    Release { release: Release, notes: Vec<String> },
    Change { commit: String, subjects: Vec<String>, more: u32 },
}

#[derive(Clone, Debug)]
pub struct Checked {
    pub installed: Installed,
    pub found: Found,
    pub when: SystemTime,
}

/// The lines of a release's notes: its tag message, without blank lines at the ends.
pub fn notes_lines(message: &str) -> Vec<String> {
    let mut lines: Vec<String> = message.lines().map(|l| l.trim_end().to_string()).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let first = lines.iter().position(|l| !l.is_empty()).unwrap_or(lines.len());
    lines.drain(..first);
    lines
}

/// Asks GitHub which versions exist and says whether one is new to this copy. Gets the new
/// version's history and notes (fetching, which changes no file in the checkout).
pub fn check(git: &Git, follow: Follow) -> Result<Checked, UpdateError> {
    let installed = installed(git)?;
    let listing = git.ok_network(&["ls-remote", "--heads", "--tags", "origin"])?;
    let remote: Remote = logic::parse_ls_remote(&listing);
    let found = match logic::decide(follow, &remote, |sha| git.contains(sha)) {
        Decision::UpToDate => Found::UpToDate,
        Decision::NoRelease => Found::NoRelease,
        Decision::NoMain => return Err(UpdateError::Other("GitHub has no main branch for this project.".into())),
        Decision::Release(release) => {
            // The release's own history and its tag, which carries the notes. (The plus takes
            // them as GitHub has them now, also where they were made anew there.)
            let tag_ref = format!("+refs/tags/{0}:refs/tags/{0}", release.tag);
            let mut fetch = vec!["fetch", "--quiet", "origin"];
            let main_ref = "+refs/heads/main:refs/remotes/origin/main";
            if remote.main.is_some() {
                fetch.push(main_ref);
            }
            fetch.push(&tag_ref);
            git.ok_network(&fetch)?;
            let message = git.ok(&["for-each-ref", "--format=%(contents)", &format!("refs/tags/{}", release.tag)])?;
            Found::Release { notes: notes_lines(&message), release }
        }
        Decision::Change(commit) => {
            git.ok_network(&["fetch", "--quiet", "origin", "+refs/heads/main:refs/remotes/origin/main"])?;
            let range = format!("HEAD..{commit}");
            let subjects = git.ok(&["log", "--format=%s", "-n", "8", &range])?;
            let count = git.ok(&["rev-list", "--count", &range])?.trim().parse::<u32>().unwrap_or(0);
            let subjects: Vec<String> = subjects.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
            let more = count.saturating_sub(subjects.len() as u32);
            Found::Change { commit, subjects, more }
        }
    };
    Ok(Checked { installed, found, when: SystemTime::now() })
}

/// Whether this copy may be updated: refuses, with a plain reason, whenever an update could lose
/// anyone's work. Never changes anything.
pub fn refuse_unsafe(git: &Git, resuming: bool) -> Result<(), UpdateError> {
    let refuse = |why: String| Err(UpdateError::Refused(why));
    let changed = git.ok(&["status", "--porcelain", "--untracked-files=no"])?;
    let files: Vec<&str> = changed.lines().filter(|l| l.len() > 3).map(|l| l[3..].trim()).collect();
    if !files.is_empty() {
        let shown = files.iter().copied().take(3).collect::<Vec<&str>>().join(", ");
        // Two sentences, not "and N more" put in one value: a value is translated only whole.
        return refuse(match files.len() {
            n if n > 3 => format!(
                "Files of this copy were changed by hand ({shown} and {} more), and updating could lose those changes, so nothing was changed. Put the files back or save them elsewhere, then update again.",
                n - 3
            ),
            _ => format!(
                "Files of this copy were changed by hand ({shown}), and updating could lose those changes, so nothing was changed. Put the files back or save them elsewhere, then update again."
            ),
        });
    }
    let branch = git.run(&["symbolic-ref", "-q", "--short", "HEAD"])?;
    let branch = branch.out.trim();
    if branch.is_empty() {
        let at_release = git.run(&["describe", "--exact-match", "--tags", "--match", "v[0-9]*", "HEAD"])?;
        if at_release.code != 0 && !resuming {
            return refuse("This copy is not on main or on a release, so the launcher leaves it alone. Nothing was changed.".into());
        }
    } else if branch != "main" {
        return refuse(format!("This copy is on the branch '{branch}', not on main, so the launcher leaves it alone. Nothing was changed."));
    }
    if !resuming {
        let ahead = git.run(&["rev-list", "--count", "refs/remotes/origin/main..HEAD"])?;
        let ahead = if ahead.code == 0 { ahead.out.trim().parse::<u32>().unwrap_or(0) } else { 0 };
        match ahead {
            0 => {}
            1 => return refuse("This copy has 1 change of its own that GitHub does not have, and updating could lose it, so nothing was changed.".into()),
            n => {
                return refuse(format!(
                    "This copy has {n} changes of its own that GitHub does not have, and updating could lose them, so nothing was changed."
                ));
            }
        }
    }
    Ok(())
}

/// Puts this copy on the commit `target`, only by going forward: on the main branch it moves
/// the branch, on a release it moves to the new one. Refuses rather than lose anything.
pub fn move_to(git: &Git, target: &str) -> Result<(), UpdateError> {
    if git.contains(target) {
        return Ok(());
    }
    let branch = git.run(&["symbolic-ref", "-q", "--short", "HEAD"])?;
    let forward = git.run(&["merge-base", "--is-ancestor", "HEAD", target])?;
    if forward.code != 0 {
        return Err(UpdateError::Refused("The new version does not continue from this copy's version, so it cannot be put on top without losing something. Nothing was changed.".into()));
    }
    let moved = if branch.out.trim().is_empty() {
        git.run_moving(&["checkout", "--quiet", "--detach", target])?
    } else {
        git.run_moving(&["merge", "--quiet", "--ff-only", target])?
    };
    if moved.code == 0 {
        Ok(())
    } else {
        let why = local_failure(&moved).plain();
        Err(UpdateError::Refused(format!("The copy could not be moved to the new version, and nothing was changed. {why}")))
    }
}

/// Goes back to the commit `commit`, with git's own care: `reset --keep` refuses instead of
/// losing a change.
pub fn go_back_to(git: &Git, commit: &str) -> Result<(), UpdateError> {
    let head = git.ok(&["rev-parse", "HEAD"])?;
    if head.trim() == commit {
        return Ok(());
    }
    let back = git.run_moving(&["reset", "--quiet", "--keep", commit])?;
    if back.code == 0 { Ok(()) } else { Err(local_failure(&back)) }
}

#[cfg(test)]
pub mod testing {
    //! Throwaway repositories for the tests: a bare "origin", a working copy that makes the
    //! commits and tags and pushes them, and a clone that plays the player's checkout.
    use super::*;

    pub struct Fixture {
        pub root: PathBuf,
        pub origin: PathBuf,
        pub work: PathBuf,
        pub clone: PathBuf,
    }

    pub fn git_in(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=Tester", "-c", "user.email=tester@example.com", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("git runs");
        assert!(output.status.success(), "git {args:?} in {dir:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    impl Fixture {
        /// A bare origin whose main has one commit, and a clone of it.
        pub fn new(name: &str) -> Fixture {
            let root = std::env::temp_dir().join(format!("sb4-updates-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let (origin, work, clone) = (root.join("origin.git"), root.join("work"), root.join("clone"));
            std::fs::create_dir_all(&origin).unwrap();
            git_in(&origin, &["init", "--quiet", "--bare", "--initial-branch=main"]);
            std::fs::create_dir_all(&work).unwrap();
            git_in(&work, &["init", "--quiet", "--initial-branch=main"]);
            git_in(&work, &["remote", "add", "origin", &origin.to_string_lossy()]);
            let fixture = Fixture { root, origin, work, clone };
            fixture.commit("first", "one\n");
            fixture.push();
            git_in(&fixture.root, &["clone", "--quiet", &fixture.origin.to_string_lossy(), "clone"]);
            fixture
        }

        /// Commits a change to `file.txt` in the working copy.
        pub fn commit(&self, message: &str, text: &str) -> String {
            std::fs::write(self.work.join("file.txt"), text).unwrap();
            git_in(&self.work, &["add", "file.txt"]);
            git_in(&self.work, &["commit", "--quiet", "-m", message]);
            git_in(&self.work, &["rev-parse", "HEAD"])
        }

        /// An annotated tag on the working copy's newest commit, the message being the notes.
        pub fn tag(&self, tag: &str, notes: &str) {
            git_in(&self.work, &["tag", "-a", tag, "-m", notes]);
        }

        pub fn push(&self) {
            git_in(&self.work, &["push", "--quiet", "origin", "main", "--tags"]);
        }

        pub fn git(&self) -> Git {
            Git::new(&self.clone)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn a_program_given_up_on_is_not_waited_for_through_what_it_started() {
        // One that starts another, which has its pipes and lives on for ten seconds.
        let (shell, args) = if cfg!(windows) { ("cmd", ["/C", "ping -n 11 127.0.0.1"]) } else { ("sh", ["-c", "sleep 10; true"]) };
        let mut command = Command::new(shell);
        command.args(args);
        let started = std::time::Instant::now();
        let told = run_quiet(command, Duration::from_millis(300)).unwrap();
        assert!(told.err.ends_with("sb4-timeout"), "{told:?}");
        assert!(started.elapsed() < Duration::from_secs(8), "{:?}", started.elapsed());
    }

    #[test]
    fn failures_are_told_in_plain_words() {
        let case = |text: &str| classify_failure(text);
        assert_eq!(case("fatal: unable to access 'https://github.com/x/y/': Could not resolve host: github.com"), UpdateError::NoNetwork);
        assert_eq!(case("fatal: unable to access 'https://github.com/x/y/': Failed to connect to github.com port 443 after 21044 ms"), UpdateError::NoNetwork);
        assert_eq!(case("ssh: connect to host github.com port 22: Network is unreachable"), UpdateError::NoNetwork);
        assert_eq!(case("fatal: could not read Username for 'https://github.com': terminal prompts disabled"), UpdateError::NotSignedIn);
        assert_eq!(case("remote: Repository not found.\nfatal: repository 'https://github.com/x/y/' not found"), UpdateError::NotSignedIn);
        assert_eq!(case("fatal: Authentication failed for 'https://github.com/x/y/'"), UpdateError::NotSignedIn);
        assert_eq!(case("fatal: unable to access 'https://github.com/x/y/': The requested URL returned error: 403"), UpdateError::NotSignedIn, "a refusal is not a missing network");
        assert!(matches!(case("fatal: bad object abc"), UpdateError::Other(text) if text == "Git said: bad object abc"));
        for error in [
            UpdateError::GitMissing,
            UpdateError::NoNetwork,
            UpdateError::NotSignedIn,
            UpdateError::TimedOut,
            UpdateError::NotCheckout,
            UpdateError::NotFound,
            UpdateError::NoOrigin,
            UpdateError::ByRecompLauncher,
            UpdateError::CargoMissing,
        ] {
            assert!(error.plain().ends_with('.'), "{error:?}");
        }
        assert!(UpdateError::NotCheckout.is_permanent() && !UpdateError::NoNetwork.is_permanent());
        assert!(UpdateError::ByRecompLauncher.is_permanent() && UpdateError::ByRecompLauncher.plain().contains("RecompLauncher keeps Cosmic Co-op up to date"));
        assert!(under_recomplauncher(Some("1".into())) && !under_recomplauncher(Some("".into())) && !under_recomplauncher(None));
        assert!(UpdateError::NotSignedIn.plain().contains("Sign in to GitHub"));
    }

    #[test]
    fn a_missing_git_program_is_said_plainly() {
        let git = Git { exe: PathBuf::from("sb4-no-such-git-program"), dir: std::env::temp_dir() };
        assert_eq!(git.run(&["status"]).unwrap_err(), UpdateError::GitMissing);
    }

    #[test]
    fn a_program_that_takes_too_long_is_ended() {
        let (program, args): (&str, &[&str]) = if cfg!(windows) { ("ping", &["-n", "30", "127.0.0.1"]) } else { ("sleep", &["30"]) };
        let mut command = Command::new(program);
        command.args(args);
        let started = std::time::Instant::now();
        let output = run_quiet(command, Duration::from_millis(300)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(output.err.ends_with("sb4-timeout"));
    }

    #[test]
    fn the_checkout_is_found_above_the_programs_folder() {
        let root = std::env::temp_dir().join(format!("sb4-updates-checkout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join("target").join("release").join("sb4-launcher.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        assert_eq!(find_checkout(&exe), Err(UpdateError::NotCheckout));
        for dir in ["game", "tools/sb4", ".git"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        // The project's folders alone are not enough: it must be a git checkout too.
        std::fs::write(root.join("game/Cargo.toml"), b"").unwrap();
        std::fs::write(root.join("tools/sb4/Cargo.toml"), b"").unwrap();
        assert_eq!(find_checkout(&exe), Ok(root.clone()));
        // A copy of the launcher somewhere else is not in one.
        assert_eq!(find_checkout(&std::env::temp_dir().join("sb4-launcher.exe")), Err(UpdateError::NotCheckout));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copy_git_will_not_open_is_not_one_without_an_address() {
        let f = Fixture::new("owner");
        // As git answers in a copy that belongs to another user.
        let output = Output { code: 128, out: String::new(), err: "fatal: detected dubious ownership in repository at 'C:/x'\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory C:/x\n".into() };
        let told = local_failure(&output).plain();
        assert!(told.contains("dubious ownership") && told.contains("safe.directory"), "{told}");
        // Nor is a folder that is no repository at all said to have no address.
        let git = Git::new(&f.root);
        let error = installed(&git).unwrap_err();
        assert!(!error.is_permanent(), "{error:?}");
        // A file that may not be written is no failed sign-in.
        let output = Output { code: 128, out: String::new(), err: "fatal: Unable to create 'C:/x/.git/index.lock': Permission denied".into() };
        assert!(local_failure(&output).plain().contains("index.lock"));
    }

    #[test]
    fn a_file_in_the_way_of_the_new_version_is_named() {
        let f = Fixture::new("intheway");
        std::fs::write(f.work.join("new.txt"), "theirs").unwrap();
        git_in(&f.work, &["add", "new.txt"]);
        git_in(&f.work, &["commit", "--quiet", "-m", "adds a file"]);
        let second = git_in(&f.work, &["rev-parse", "HEAD"]);
        f.push();
        let git = f.git();
        git.ok_network(&["fetch", "--quiet", "origin"]).unwrap();
        std::fs::write(f.clone.join("new.txt"), "mine").unwrap();
        let told = move_to(&git, &second).unwrap_err().plain();
        assert!(told.contains("new.txt") && told.contains("nothing was changed"), "{told}");
        assert_eq!(std::fs::read_to_string(f.clone.join("new.txt")).unwrap(), "mine");
    }

    #[test]
    fn a_main_branch_and_a_release_made_anew_are_still_found() {
        let f = Fixture::new("anew");
        f.tag("v1.0.0", "First");
        f.commit("second", "two\n");
        f.tag("v1.1.0", "Second");
        f.push();
        assert!(matches!(check(&f.git(), Follow::Releases).unwrap().found, Found::Release { .. }));
        // The second change and its release are made again, differently.
        git_in(&f.work, &["reset", "--quiet", "--hard", "HEAD~1"]);
        let second = f.commit("second, better", "two!\n");
        git_in(&f.work, &["tag", "-f", "-a", "v1.1.0", "-m", "Second, better"]);
        git_in(&f.work, &["push", "--quiet", "--force", "origin", "main", "--tags"]);
        match check(&f.git(), Follow::Releases).unwrap().found {
            Found::Release { release, notes } => assert_eq!((release.commit, notes), (second.clone(), vec!["Second, better".to_string()])),
            other => panic!("{other:?}"),
        }
        assert!(matches!(check(&f.git(), Follow::Nightly).unwrap().found, Found::Change { commit, .. } if commit == second));
    }

    #[test]
    fn a_release_still_being_tried_out_is_not_the_one_installed() {
        let f = Fixture::new("candidate");
        f.tag("v1.0.0", "First");
        f.commit("second", "two\n");
        f.tag("v1.1.0-rc1", "Nearly");
        f.push();
        git_in(&f.clone, &["pull", "--quiet", "--ff-only", "--tags"]);
        let now = installed(&f.git()).unwrap();
        assert_eq!((now.tag.as_deref(), now.after), (Some("v1.0.0"), 1));
    }

    #[test]
    fn notes_are_the_tag_message_without_blank_ends() {
        assert_eq!(notes_lines("\n\nBetter water\n\n- one\n- two\n\n\n"), vec!["Better water", "", "- one", "- two"]);
        assert!(notes_lines("").is_empty());
    }

    #[test]
    fn what_is_installed_is_the_release_it_is_at_or_after() {
        let f = Fixture::new("installed");
        let before = installed(&f.git()).unwrap();
        assert_eq!((before.tag.clone(), before.after), (None, 0));
        assert_eq!(before.version(), format!("v{}", env!("CARGO_PKG_VERSION")));
        assert_eq!(before.short.len(), 7);
        assert_eq!(before.date.len(), 10);
        f.tag("v1.0.0", "First");
        f.commit("second", "two\n");
        f.push();
        git_in(&f.clone, &["pull", "--quiet", "--ff-only"]);
        let after = installed(&f.git()).unwrap();
        assert_eq!((after.tag.as_deref(), after.after), (Some("v1.0.0"), 1));
        assert_eq!(after.version(), "v1.0.0");
    }

    #[test]
    fn a_new_release_is_found_with_its_notes_and_nothing_in_the_checkout_changes() {
        let f = Fixture::new("release");
        let head = git_in(&f.clone, &["rev-parse", "HEAD"]);
        // Nothing published: not an error.
        assert_eq!(check(&f.git(), Follow::Releases).unwrap().found, Found::NoRelease);
        f.tag("v1.0.0", "First release\n\n- one\n- two");
        f.commit("second", "two\n");
        f.tag("v1.10.0", "The big one");
        f.commit("third", "three\n");
        f.tag("v1.9.0", "Older, tagged later");
        f.push();
        let checked = check(&f.git(), Follow::Releases).unwrap();
        match &checked.found {
            Found::Release { release, notes } => {
                assert_eq!(release.tag, "v1.10.0", "the highest number, not the last tag");
                assert_eq!(notes, &vec!["The big one".to_string()]);
                assert_eq!(release.commit, git_in(&f.work, &["rev-parse", "v1.10.0^{commit}"]));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), head, "looking changes nothing");
        assert_eq!(std::fs::read_to_string(f.clone.join("file.txt")).unwrap().replace("\r\n", "\n"), "one\n");
        // Following every change finds the newest commit and the words of those after this copy's.
        match check(&f.git(), Follow::Nightly).unwrap().found {
            Found::Change { subjects, more, .. } => assert_eq!((subjects, more), (vec!["third".to_string(), "second".to_string()], 0)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_copy_that_has_the_newest_release_is_up_to_date() {
        let f = Fixture::new("uptodate");
        f.tag("v1.0.0", "First");
        f.push();
        git_in(&f.clone, &["pull", "--quiet", "--ff-only"]);
        assert_eq!(check(&f.git(), Follow::Releases).unwrap().found, Found::UpToDate);
        assert_eq!(check(&f.git(), Follow::Nightly).unwrap().found, Found::UpToDate);
        // A change after the release: still up to date by releases, behind by every change.
        f.commit("later", "x\n");
        f.push();
        assert_eq!(check(&f.git(), Follow::Releases).unwrap().found, Found::UpToDate);
        assert!(matches!(check(&f.git(), Follow::Nightly).unwrap().found, Found::Change { .. }));
    }

    #[test]
    fn a_checkout_in_a_deep_folder_is_updated_too() {
        let f = Fixture::new("deep");
        // As deep as git can still be started in, its own object files passing 260 characters.
        let mut deep = f.root.clone();
        while deep.as_os_str().len() < 215 {
            deep = deep.join("a-folder-of-some-depth".chars().take(215usize.saturating_sub(deep.as_os_str().len()).clamp(1, 22)).collect::<String>());
        }
        std::fs::create_dir_all(&deep).unwrap();
        git_in(&deep, &["-c", "core.longpaths=true", "clone", "--quiet", &f.origin.to_string_lossy(), "."]);
        let second = f.commit("second", "two\n");
        f.push();
        let git = Git::new(&deep);
        match check(&git, Follow::Nightly).unwrap().found {
            Found::Change { commit, .. } => assert_eq!(commit, second),
            other => panic!("{other:?}"),
        }
        move_to(&git, &second).unwrap();
        assert_eq!(std::fs::read_to_string(deep.join("file.txt")).unwrap().replace("\r\n", "\n"), "two\n");
    }

    #[test]
    fn many_changes_are_counted_beyond_the_ones_listed() {
        let f = Fixture::new("many");
        for n in 0..11 {
            f.commit(&format!("change {n}"), &format!("{n}\n"));
        }
        f.push();
        match check(&f.git(), Follow::Nightly).unwrap().found {
            Found::Change { subjects, more, .. } => assert_eq!((subjects.len(), more), (8, 3)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn no_network_and_no_origin_are_told_apart() {
        let f = Fixture::new("errors");
        // The origin is gone: git cannot reach it.
        std::fs::remove_dir_all(&f.origin).unwrap();
        let error = check(&f.git(), Follow::Releases).unwrap_err();
        assert!(matches!(error, UpdateError::Other(_) | UpdateError::NoNetwork), "{error:?}");
        // No origin at all: this copy cannot update itself.
        git_in(&f.clone, &["remote", "remove", "origin"]);
        assert_eq!(check(&f.git(), Follow::Releases).unwrap_err(), UpdateError::NoOrigin);
    }

    #[test]
    fn nothing_is_updated_when_work_could_be_lost() {
        let f = Fixture::new("refuse");
        f.tag("v1.0.0", "x");
        f.commit("second", "two\n");
        f.push();
        let git = f.git();
        git.ok_network(&["fetch", "--quiet", "origin"]).unwrap();
        assert_eq!(refuse_unsafe(&git, false), Ok(()));

        // A tracked file edited by hand.
        std::fs::write(f.clone.join("file.txt"), "mine\n").unwrap();
        let why = refuse_unsafe(&git, false).unwrap_err().plain();
        assert!(why.contains("changed by hand") && why.contains("file.txt") && why.contains("nothing was changed"), "{why}");
        git_in(&f.clone, &["checkout", "--quiet", "--", "file.txt"]);
        // An untracked file is nobody's loss.
        std::fs::write(f.clone.join("notes.txt"), "mine\n").unwrap();
        assert_eq!(refuse_unsafe(&git, false), Ok(()));

        // A commit of the player's own.
        std::fs::write(f.clone.join("file.txt"), "mine\n").unwrap();
        git_in(&f.clone, &["commit", "--quiet", "-am", "mine"]);
        let why = refuse_unsafe(&git, false).unwrap_err().plain();
        assert!(why.contains("1 change of its own") && why.contains("could lose it"), "{why}");
        git_in(&f.clone, &["reset", "--quiet", "--hard", "origin/main"]);

        // Another branch.
        git_in(&f.clone, &["checkout", "--quiet", "-b", "feature"]);
        assert!(refuse_unsafe(&git, false).unwrap_err().plain().contains("branch 'feature'"));
        git_in(&f.clone, &["checkout", "--quiet", "main"]);
        // Detached at a commit that is no release.
        git_in(&f.clone, &["checkout", "--quiet", "--detach", "HEAD"]);
        assert!(refuse_unsafe(&git, false).unwrap_err().plain().contains("not on main or on a release"));
        // Detached at a release, as an earlier update leaves it: fine.
        git_in(&f.clone, &["checkout", "--quiet", "--detach", "v1.0.0"]);
        assert_eq!(refuse_unsafe(&git, false), Ok(()));
    }

    #[test]
    fn the_copy_only_ever_moves_forward() {
        let f = Fixture::new("forward");
        let first = git_in(&f.clone, &["rev-parse", "HEAD"]);
        let second = f.commit("second", "two\n");
        f.push();
        let git = f.git();
        git.ok_network(&["fetch", "--quiet", "origin"]).unwrap();
        move_to(&git, &second).unwrap();
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), second);
        assert_eq!(git_in(&f.clone, &["symbolic-ref", "--short", "HEAD"]), "main", "the branch moves, no detached state");
        // Already there, or older: nothing to do.
        move_to(&git, &second).unwrap();
        move_to(&git, &first).unwrap();
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), second);
        // A commit that is not on top of this copy's is refused, and nothing moves.
        git_in(&f.work, &["checkout", "--quiet", "-b", "side", &first]);
        std::fs::write(f.work.join("other.txt"), "x").unwrap();
        git_in(&f.work, &["add", "other.txt"]);
        git_in(&f.work, &["commit", "--quiet", "-m", "side"]);
        let side = git_in(&f.work, &["rev-parse", "HEAD"]);
        git_in(&f.work, &["push", "--quiet", "origin", "side"]);
        git.ok_network(&["fetch", "--quiet", "origin"]).unwrap();
        let error = move_to(&git, &side).unwrap_err();
        assert!(error.plain().contains("does not continue"), "{error:?}");
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), second);
        // Going back is by `reset --keep`.
        go_back_to(&git, &first).unwrap();
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), first);
        go_back_to(&git, &first).unwrap();
    }

    #[test]
    fn going_back_refuses_rather_than_lose_a_change() {
        let f = Fixture::new("keep");
        let first = git_in(&f.clone, &["rev-parse", "HEAD"]);
        let second = f.commit("second", "two\n");
        f.push();
        let git = f.git();
        git.ok_network(&["fetch", "--quiet", "origin"]).unwrap();
        move_to(&git, &second).unwrap();
        // The player edits the file the old version has differently while the update ran.
        std::fs::write(f.clone.join("file.txt"), "edited\n").unwrap();
        assert!(go_back_to(&git, &first).is_err());
        assert_eq!(std::fs::read_to_string(f.clone.join("file.txt")).unwrap().replace("\r\n", "\n"), "edited\n");
        assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"]), second);
    }
}
