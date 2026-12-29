//! Updating a copy the setup program made.
//!
//! Such a copy has the project's source and no git history, so there is nothing to fast-forward.
//! It is updated as its player would by hand: with the newer release's own setup program, which
//! writes the new source over the old and builds it, keeping the game's files, the choices and
//! the HD texture pack. The launcher asks GitHub which release is the newest (the project's page
//! is public: no git and no signing in), downloads that release's setup program for this
//! system, checks it against the checksums the release publishes, and runs it on this folder
//! with its questions answered (`setup --yes --no-start --out <folder>`), showing what it prints
//! as the update's progress. The programs in use are moved aside first and the launcher starts
//! again at the end, as in a checkout ([`super::update`]).
//!
//! What is trusted: GitHub's answer about the project's own repository, over HTTPS; a setup
//! program only from that release's own downloads on GitHub, and only when its SHA-256 is the
//! one the release's `SHA256SUMS.txt` gives (and GitHub's own digest of the file, where it gives
//! one). Nothing about the player is sent: only the question which release is the newest.

use super::git::{Checked, Found, Installed, UpdateError};
use super::logic::{self, Progress, Release, Version};
use super::update::{self, Back, BuildCommand, Done, Failure, LOCK_STALE, Lock, Log, Plan, Saved};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use ureq::ResponseExt;

/// The project's repository on GitHub, as its API names it.
pub const REPOSITORY: &str = "ZaLUIGI/Cosmic-Co-op";
/// Where a player finds the releases, for the messages that send them there.
pub const RELEASES_PAGE: &str = "https://github.com/ZaLUIGI/Cosmic-Co-op/releases";
const USER_AGENT: &str = "Cosmic Co-op launcher (+https://github.com/ZaLUIGI/Cosmic-Co-op)";

/// The list the setup program keeps, in the folder it made, of the source files it wrote there.
const MANIFEST: &str = ".setup-files";
/// What RecompLauncher's setup step leaves beside the folder it had FaceShip built in.
const STAMP: &str = "faceship-built.txt";

/// The most GitHub's answer about a release, and a release's checksum file, may come to.
const MAX_ANSWER: u64 = 4 << 20;
const MAX_SUMS: u64 = 1 << 16;
/// The most a setup program may come to, whatever its release says of its size.
const MAX_SETUP: u64 = 512 << 20;

/// The folder of a copy the setup program made that the launcher program `exe` is in: the one
/// above `target/<profile>` that has the project's own folders and setup's list of the files it
/// wrote, and no git repository (a checkout is updated through git, see [`super::git`]).
pub fn find_copy(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .find(|dir| dir.join("game").join("Cargo.toml").is_file() && dir.join("tools").join("sb4").join("Cargo.toml").is_file() && dir.join(MANIFEST).is_file() && !dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Whether the copy in `root` is one RecompLauncher had made: it installs each release there
/// itself, also when this launcher was started by hand.
pub fn recomplaunchers(root: &Path) -> bool {
    root.parent().is_some_and(|data| data.join(STAMP).is_file())
}

/// This copy's version: the release its source is of, which is the launcher's own.
/// (`SB4_UPDATE_AS=<n.n.n>` names another, to try an update without an older copy at hand.)
pub fn own_version() -> Version {
    let named = std::env::var("SB4_UPDATE_AS").ok().and_then(|v| logic::parse_tag(&format!("v{}", v.trim().trim_start_matches('v'))));
    named.or_else(|| logic::parse_tag(concat!("v", env!("CARGO_PKG_VERSION")))).unwrap_or(Version(0, 0, 0))
}

/// A version as releases are named: `v1.2.3`.
pub fn tag_of(version: Version) -> String {
    format!("v{}.{}.{}", version.0, version.1, version.2)
}

/// What is installed, in the words a checkout has for it: the release, and no commit.
pub fn installed() -> Installed {
    Installed { commit: String::new(), short: String::new(), date: String::new(), tag: Some(tag_of(own_version())), after: 0 }
}

/// A file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// GitHub's own SHA-256 of it, where it gives one.
    pub sha256: Option<String>,
}

/// The newest release, as GitHub tells of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Latest {
    pub tag: String,
    pub version: Version,
    pub notes: Vec<String>,
    pub assets: Vec<Asset>,
}

/// Reads GitHub's answer about a release (`/repos/<repository>/releases/latest`).
pub fn parse_latest(json: &str) -> Result<Latest, UpdateError> {
    let unreadable = || UpdateError::Other("GitHub's answer about the newest release could not be read. Try again later.".into());
    let answer: serde_json::Value = serde_json::from_str(json).map_err(|_| unreadable())?;
    let tag = answer.get("tag_name").and_then(|v| v.as_str()).ok_or_else(unreadable)?.to_string();
    let version = logic::parse_tag(&tag).ok_or_else(|| UpdateError::Other(format!("The newest release is named {tag}, which this launcher cannot compare with its own version. See {RELEASES_PAGE}")))?;
    let notes = notes_from_markdown(answer.get("body").and_then(|v| v.as_str()).unwrap_or(""));
    let assets = answer
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|assets| {
            assets
                .iter()
                .filter_map(|asset| {
                    let text = |key: &str| asset.get(key).and_then(|v| v.as_str()).map(str::to_string);
                    let sha256 = text("digest").and_then(|d| d.strip_prefix("sha256:").map(str::to_ascii_lowercase)).filter(|d| is_sha256(d));
                    Some(Asset { name: text("name")?, url: text("browser_download_url")?, size: asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0), sha256 })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Latest { tag, version, notes, assets })
}

/// A release's notes as plain lines for the screen: its page is written in Markdown, whose marks
/// (headings' `#`, `**`, backticks, links) are taken out; the title, which names the release
/// again, is left out, and blank lines are kept single. A paragraph or a list item is one line,
/// however its page was wrapped as it was typed: the screen wraps for itself.
pub fn notes_from_markdown(body: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    // Whether the last line taken can be gone on with: a paragraph or a list item, not a heading.
    let mut open = false;
    for (number, line) in body.lines().enumerate() {
        let line = line.trim_end();
        let marked = line.trim_start();
        let heading = marked.starts_with('#');
        if number == 0 && heading {
            continue;
        }
        let text = if heading { marked.trim_start_matches('#').trim_start() } else { line };
        let plain = without_links(text).replace("**", "").replace('`', "");
        if plain.trim().is_empty() {
            if lines.last().is_some_and(|last| !last.is_empty()) {
                lines.push(String::new());
            }
            open = false;
            continue;
        }
        match lines.last_mut() {
            Some(last) if open && !heading && !starts_an_item(marked) => {
                last.push(' ');
                last.push_str(plain.trim_start());
            }
            _ => lines.push(plain),
        }
        open = !heading;
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

/// Whether a line of Markdown, its indent taken off, begins an item of a list: `- `, `* `, `+ `,
/// or a number and `. `.
fn starts_an_item(marked: &str) -> bool {
    let numbered = marked.split_once(". ").is_some_and(|(number, _)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
    marked.starts_with("- ") || marked.starts_with("* ") || marked.starts_with("+ ") || numbered
}

/// `[words](address)` as its words.
fn without_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        match after.find("](").and_then(|close| after[close + 2..].find(')').map(|end| (close, close + 2 + end))) {
            // (Only where the words hold no bracket of their own: `[a [b](c)` keeps its first.)
            Some((close, end)) if !after[..close].contains('[') => {
                out.push_str(&rest[..open]);
                out.push_str(&after[..close]);
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The name of a release's setup program for the system this launcher was built for; none where
/// releases have none (another processor). Linux's is an AppImage from 1.1.3 on (see
/// [`older_setup_name`]).
pub fn setup_name(tag: &str) -> Option<String> {
    let system = if cfg!(all(windows, target_arch = "x86_64")) {
        "windows-x64.exe"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x86_64.AppImage"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macos-arm64.zip"
    } else {
        return None;
    };
    Some(format!("Cosmic-Co-op-Setup-{tag}-{system}"))
}

/// The name this system's setup program had in a release before it had [`setup_name`]: Linux's
/// was a plain program up to 1.1.2 (and 1.1.3 has that too, for 1.1.2's launchers, which look for
/// it by that name). Taken where a release has no other.
fn older_setup_name(tag: &str) -> Option<String> {
    cfg!(all(target_os = "linux", target_arch = "x86_64")).then(|| format!("Cosmic-Co-op-Setup-{tag}-linux-x86_64"))
}

/// Whether a setup program is an AppImage (Linux's: see [`setup_name`]).
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn is_appimage(program: &Path) -> bool {
    program.extension().is_some_and(|ext| ext == "AppImage")
}

/// The folder of the download's folder an AppImage is unpacked into to be run (see [`runnable`]),
/// as its runtime names it; gone once the update is done with it.
const UNPACKED: &str = "squashfs-root";

const SUMS: &str = "SHA256SUMS.txt";

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The SHA-256 a release's `SHA256SUMS.txt` gives for the file `name`: a line of the hash, then
/// the name (after two spaces, or a space and a `*`).
pub fn sum_of(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name && is_sha256(hash)).then(|| hash.to_ascii_lowercase())
    })
}

/// The host of an `https` address, in lower case; none for any other kind of address, and for
/// one with a name before the host (`https://github.com@elsewhere/` is elsewhere).
fn https_host(url: &str) -> Option<String> {
    let authority = url.strip_prefix("https://")?.split(['/', '?', '#', '\\']).next().unwrap_or("");
    if authority.contains('@') {
        return None;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        Some(_) => return None,
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    (!host.is_empty() && host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')).then_some(host)
}

/// Whether `url` is on GitHub: its site, its API, or the hosts its downloads come from.
fn on_github(url: &str) -> bool {
    https_host(url).is_some_and(|host| host == "github.com" || host == "api.github.com" || host.ends_with(".githubusercontent.com"))
}

/// Whether `url` is the download of the file `name` of the release `tag`, on GitHub's own site.
fn release_download(url: &str, tag: &str, name: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    https_host(url).as_deref() == Some("github.com") && path.ends_with(&format!("/releases/download/{tag}/{name}"))
}

/// The release's setup program for this system, and its checksum file.
fn setup_of(latest: &Latest) -> Result<(&Asset, &Asset), UpdateError> {
    let tag = &latest.tag;
    let other = |why: String| UpdateError::Other(why);
    let name = setup_name(tag).ok_or_else(|| other(format!("Cosmic Co-op {tag} is out, but its releases have no setup program for this kind of computer. See {RELEASES_PAGE}")))?;
    let find = |name: &str| latest.assets.iter().find(|asset| asset.name == name);
    let setup = find(&name).or_else(|| older_setup_name(tag).and_then(|older| find(&older)));
    let (Some(setup), Some(sums)) = (setup, find(SUMS)) else {
        // (The Mac's setup program is added to a release some minutes after the others.)
        return Err(other(format!("Cosmic Co-op {tag} is out, but its setup program for this system is not on its page yet. Check again later, or see {RELEASES_PAGE}")));
    };
    if !release_download(&setup.url, tag, &setup.name) || !release_download(&sums.url, tag, SUMS) {
        return Err(other(format!("Cosmic Co-op {tag} is out, but its setup program is offered from somewhere other than its release's page, so it is not downloaded. See {RELEASES_PAGE}")));
    }
    Ok((setup, sums))
}

// ---------------------------------------------------------------------------------------------
// The web
// ---------------------------------------------------------------------------------------------

/// Gives the text at an address, of at most so many bytes.
pub type AskText = fn(url: &str, max: u64) -> Result<String, UpdateError>;
/// Writes what is at an address to a file, of at most so many bytes; `progress` hears the bytes so far.
pub type FetchFile = fn(url: &str, to: &Path, max: u64, progress: &mut dyn FnMut(u64)) -> Result<(), UpdateError>;

/// How the web is asked, so that a test can answer in its place.
#[derive(Clone, Copy)]
pub struct Web {
    pub text: AskText,
    pub file: FetchFile,
}

impl Default for Web {
    fn default() -> Web {
        Web { text: get_text, file: get_file }
    }
}

/// An agent for GitHub, over HTTPS only (a redirect to anything else is refused): an answer
/// comes whole within two minutes; a download may take as long as it takes, but not a minute
/// without a byte.
fn agent(download: bool) -> ureq::Agent {
    let minute = Some(Duration::from_secs(60));
    let config = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .https_only(true)
        .timeout_resolve(Some(Duration::from_secs(20)))
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_send_request(minute)
        .timeout_recv_response(minute);
    let config = if download { config.timeout_per_read(minute) } else { config.timeout_global(Some(Duration::from_secs(120))) };
    config.build().into()
}

/// What a request that failed says, in the words the Updates screen has.
fn explain(error: &ureq::Error) -> UpdateError {
    match error {
        ureq::Error::Timeout(_) => UpdateError::TimedOut,
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Io(_) => UpdateError::NoNetwork,
        ureq::Error::StatusCode(404) => UpdateError::NotFound,
        // (GitHub answers so many questions an hour from one network address, and says so with these.)
        ureq::Error::StatusCode(403 | 429) => UpdateError::Refused("GitHub is taking no more questions from this network for now: it answers only so many an hour. Try again later.".into()),
        ureq::Error::StatusCode(code) => UpdateError::Other(format!("GitHub answered with an error ({code}). Try again later.")),
        other => UpdateError::Other(format!("GitHub could not be asked: {other}")),
    }
}

fn elsewhere(url: &str) -> UpdateError {
    UpdateError::Other(format!("{url} is not on GitHub, so it is not fetched."))
}

fn get_text(url: &str, max: u64) -> Result<String, UpdateError> {
    if !on_github(url) {
        return Err(elsewhere(url));
    }
    // (Asked plainly, with no kind of answer named: GitHub's API then answers in JSON, and was
    // seen to answer 500 for a while to the same question with its own media type named. A
    // server's error is asked about twice more, a moment later each time.)
    let mut tries = 0;
    let mut response = loop {
        match agent(false).get(url).call() {
            Err(ureq::Error::StatusCode(500..=599)) if tries < 2 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(1500 * tries));
            }
            answer => break answer.map_err(|e| explain(&e))?,
        }
    };
    let at = response.get_uri().to_string();
    if !on_github(&at) {
        return Err(elsewhere(&at));
    }
    response.body_mut().with_config().limit(max).read_to_string().map_err(|e| explain(&e))
}

fn get_file(url: &str, to: &Path, max: u64, progress: &mut dyn FnMut(u64)) -> Result<(), UpdateError> {
    if !on_github(url) {
        return Err(elsewhere(url));
    }
    let mut response = agent(true).get(url).call().map_err(|e| explain(&e))?;
    // Where the redirect led: GitHub's own hosts for release files, and nowhere else.
    let at = response.get_uri().to_string();
    if !on_github(&at) {
        return Err(elsewhere(&at));
    }
    let unwritten = |e: std::io::Error| UpdateError::Other(format!("Could not write {}: {e}", to.display()));
    let mut reader = response.body_mut().with_config().limit(max).reader();
    let mut writer = std::fs::File::create(to).map_err(unwritten)?;
    let (mut buffer, mut done) = (vec![0u8; 1 << 16], 0u64);
    loop {
        let n = match reader.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Err(UpdateError::TimedOut),
            Err(e) => return Err(UpdateError::Other(format!("The download stopped: {e}. Check the internet connection, then try again."))),
        };
        if n == 0 {
            break;
        }
        writer.write_all(&buffer[..n]).map_err(unwritten)?;
        done += n as u64;
        progress(done);
    }
    writer.flush().and_then(|()| writer.sync_all()).map_err(unwritten)
}

/// A file's SHA-256, in lower-case hexadecimal.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut sha = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
    }
    Ok(sha.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

// ---------------------------------------------------------------------------------------------
// Checking and updating
// ---------------------------------------------------------------------------------------------

fn latest(web: &Web) -> Result<Latest, UpdateError> {
    parse_latest(&(web.text)(&format!("https://api.github.com/repos/{REPOSITORY}/releases/latest"), MAX_ANSWER)?)
}

/// What [`check`] makes of the newest release for a copy of the version `own`.
fn found_in(latest: Latest, own: Version) -> Result<Found, UpdateError> {
    if latest.version <= own {
        return Ok(Found::UpToDate);
    }
    // Said now, not when Update is pressed: a release this system cannot be updated with.
    setup_of(&latest)?;
    Ok(Found::Release { release: Release { tag: latest.tag, version: latest.version, commit: String::new() }, notes: latest.notes })
}

/// Asks GitHub which release is the newest and says whether it is newer than this copy.
pub fn check(web: &Web) -> Result<Checked, UpdateError> {
    let found = match latest(web) {
        // No release at all: GitHub has none to call the newest.
        Err(UpdateError::NotFound) => Found::NoRelease,
        Err(error) => return Err(error),
        Ok(latest) => found_in(latest, own_version())?,
    };
    Ok(Checked { installed: installed(), found, when: SystemTime::now() })
}

/// Where it is kept which release this copy's launcher last installed, and as which version:
/// in the copy's own build folder, which is the copy's alone and outlasts a setup program's run.
fn record_path(root: &Path) -> PathBuf {
    root.join("target").join("update-installed.txt")
}

/// Whether this launcher has installed the release `tag` before and is still the version it was
/// then: the update went through, and the launcher is no newer for it (a release whose programs
/// do not say its number, or a program that could not be replaced). Such a release is offered,
/// and never installed by itself again: the launcher would install it at every start.
pub fn installed_before(root: &Path, tag: &str) -> bool {
    std::fs::read_to_string(record_path(root)).is_ok_and(|text| {
        let mut words = text.split_whitespace();
        words.next() == Some(tag_of(own_version()).as_str()) && words.next() == Some(tag)
    })
}

/// Where a setup program is downloaded to: in the copy's own build folder, which the setup
/// program leaves alone and which is on the drive the programs run from.
pub fn download_dir(root: &Path) -> PathBuf {
    root.join("target").join("update")
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1u64 << 20) as f64)
}

/// Downloads the release's setup program into the copy, checked against the release's checksum
/// file, and gives the program to run. One downloaded before, and whole, is used as it is.
fn fetch_setup(root: &Path, web: &Web, latest: &Latest, log: &mut Log, progress: &mut Progress, report: &mut dyn FnMut(&Progress)) -> Result<PathBuf, UpdateError> {
    let (setup, sums) = setup_of(latest)?;
    let refuse = |why: &str| UpdateError::Refused(why.to_string());
    // (A file the release lists and GitHub no longer has: said as that, not as nothing to answer with.)
    let gone = |error: UpdateError| match error {
        UpdateError::NotFound => UpdateError::Other(format!("A file of the release {} is not on its page any more. Check again later, or see {RELEASES_PAGE}", latest.tag)),
        other => other,
    };
    let expect = sum_of(&(web.text)(&sums.url, MAX_SUMS).map_err(gone)?, &setup.name).ok_or_else(|| refuse(&format!("The release {} gives no checksum for its setup program, so it is not used.", latest.tag)))?;
    if setup.sha256.as_ref().is_some_and(|githubs| *githubs != expect) {
        return Err(refuse("The release's checksum file and GitHub do not agree about its setup program, so it is not used."));
    }
    let dir = download_dir(root);
    let file = dir.join(&setup.name);
    let whole = |path: &Path| path.is_file() && sha256_file(path).is_ok_and(|got| got == expect);
    if !whole(&file) {
        // What an earlier try left, of this release or another, goes first.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| UpdateError::Other(format!("Could not make the folder {}: {e}", dir.display())))?;
        let part = dir.join(format!("{}.part", setup.name));
        let total = setup.size;
        let mut told = Instant::now().checked_sub(Duration::from_secs(1));
        let mut tell = |done: u64| {
            if told.is_none_or(|at| at.elapsed() >= Duration::from_millis(250)) || done >= total {
                told = Some(Instant::now());
                progress.news = format!("Downloading Cosmic Co-op's setup program: {} of {} MB", megabytes(done), megabytes(total.max(done)));
                report(progress);
            }
        };
        let most = if total == 0 { MAX_SETUP } else { (total + (1 << 20)).min(MAX_SETUP) };
        let fetched = (web.file)(&setup.url, &part, most, &mut tell).map_err(gone).and_then(|()| match sha256_file(&part) {
            Ok(got) if got == expect => Ok(()),
            Ok(_) => Err(refuse("The setup program that came is not the one the release lists (its checksum is another), so it is not used. Try again.")),
            Err(e) => Err(UpdateError::Other(format!("Could not read {}: {e}", part.display()))),
        });
        if let Err(error) = fetched {
            let _ = std::fs::remove_file(&part);
            return Err(error);
        }
        std::fs::rename(&part, &file).map_err(|e| UpdateError::Other(format!("Could not keep {}: {e}", file.display())))?;
    }
    log.line(&format!("setup program: {} (sha256 {expect})", file.display()));
    runnable(&file, &dir)
}

/// The downloaded setup program as something to run: itself, allowed to run where a file needs
/// that; on a Mac the program inside the app the download is a zip of; on Linux, where it is an
/// AppImage, the AppImage unpacked by its own runtime (`--appimage-extract`, into [`UNPACKED`])
/// and its `AppRun`. An AppImage run as it is mounts itself, which needs FUSE:
/// not every system has it (Batocera, a container), and an update that runs by itself cannot ask
/// for it. (Run unpacked by its runtime in place, it leaves that copy in the temporary folder.)
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn runnable(file: &Path, dir: &Path) -> Result<PathBuf, UpdateError> {
    #[cfg(target_os = "macos")]
    {
        let app = dir.join("app");
        let _ = std::fs::remove_dir_all(&app);
        // (`ditto` unpacks as Finder does: the app keeps its signature and what may run.)
        let unpacked = std::process::Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(file).arg(&app).status();
        if !unpacked.as_ref().is_ok_and(|status| status.success()) {
            return Err(UpdateError::Other(format!("The setup program could not be unpacked ({}).", file.display())));
        }
        let programs = std::fs::read_dir(&app).ok().into_iter().flatten().flatten().map(|entry| entry.path().join("Contents").join("MacOS")).filter(|dir| dir.is_dir());
        let program = programs.flat_map(|dir| std::fs::read_dir(dir).ok().into_iter().flatten().flatten().map(|entry| entry.path())).find(|path| path.is_file());
        program.ok_or_else(|| UpdateError::Other(format!("The setup program's download holds no program ({}).", file.display())))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).map_err(|e| UpdateError::Other(format!("Could not allow {} to run: {e}", file.display())))?;
        if !is_appimage(file) {
            return Ok(file.to_path_buf());
        }
        let unpacked = dir.join(UNPACKED);
        let _ = std::fs::remove_dir_all(&unpacked);
        let status = std::process::Command::new(file)
            .arg("--appimage-extract")
            .current_dir(dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let program = unpacked.join("AppRun");
        if !status.as_ref().is_ok_and(|status| status.success()) || !program.is_file() {
            let _ = std::fs::remove_dir_all(&unpacked);
            return Err(UpdateError::Other(format!("The setup program could not be unpacked ({}).", file.display())));
        }
        Ok(program)
    }
    #[cfg(windows)]
    {
        Ok(file.to_path_buf())
    }
}

/// Everything after the checks: the new release's setup program fetched, the programs in use
/// moved aside, the setup program run. `ran` is set once it has been started, from when this
/// copy is no longer as it was.
#[allow(clippy::too_many_arguments)]
fn apply(
    plan: &Plan,
    web: &Web,
    latest: &Latest,
    saved: &mut Saved,
    log: &mut Log,
    progress: &mut Progress,
    report: &mut dyn FnMut(&Progress),
    ran: &mut bool,
) -> Result<Option<String>, UpdateError> {
    progress.at(2, "Getting the new version");
    report(progress);
    // An AppImage's unpacked files are done with however this ends, the run's failure or a step
    // before it (see `runnable`).
    struct Unpacked(PathBuf);
    impl Drop for Unpacked {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _unpacked = Unpacked(download_dir(&plan.checkout).join(UNPACKED));
    let program = fetch_setup(&plan.checkout, web, latest, log, progress, report)?;
    // From here on a launcher that is closed finds the update broken off at its next start.
    saved.write(&plan.files.state);
    let moved = logic::put_aside(&plan.programs, update::to_put_aside(plan)).map_err(|e| UpdateError::Refused(format!("A running program could not be moved out of the way: {e}.")))?;
    update::note_asides(plan, saved, moved, log);
    // The plan's one program has no name until now (see `Plan::for_copy`).
    let commands: Vec<BuildCommand> = plan
        .commands
        .iter()
        .cloned()
        .map(|mut command| {
            if command.program.as_os_str().is_empty() {
                command.program = program.clone();
            }
            command
        })
        .collect();
    *ran = true;
    update::run_commands(plan, &commands, saved, log, progress, report)
}

/// Installs the newest release with its own setup program, step by step, stopping at the first
/// failure with the programs from before back in their places. `report` hears of every change
/// in progress.
pub fn run_update(plan: &Plan, web: &Web, report: &mut dyn FnMut(&Progress)) -> Result<Done, Failure> {
    let started = Instant::now();
    let plain = |error| Failure { error, back: Back::NotNeeded };
    let mut progress = Progress::new(plan.no_hd);
    let _lock = Lock::acquire(&plan.files.lock, LOCK_STALE).map_err(plain)?;
    let mut log = Log::open(&plan.files.log);
    progress.at(1, "Checking this copy");
    report(&progress);

    // One that was broken off and is still on record is what is gone on with, also when it was
    // not asked for as that (an Update pressed after going on with it had failed, while its
    // state stayed): starting afresh would throw away its way back, the old programs.
    let resume = plan.resume.clone().or_else(|| Saved::read(&plan.files.state));
    let nothing_new = || UpdateError::Refused("There is nothing new to install.".into());
    let latest = latest(web).map_err(|error| plain(if error == UpdateError::NotFound { nothing_new() } else { error }))?;
    // (One that was broken off is gone on with also where the launcher is the new one already:
    // the game's program may not be.)
    if resume.is_none() && latest.version <= own_version() {
        return Err(plain(nothing_new()));
    }
    let dirs = Plan::program_dirs(&plan.checkout);
    let asides = match &resume {
        Some(saved) => saved.asides.clone().unwrap_or_else(|| logic::find_aside(&dirs)),
        // Old programs of an update that went through are no way back from this one.
        None => {
            logic::discard(&logic::find_aside(&dirs));
            Vec::new()
        }
    };
    // (One that was broken off began from the version it says, whatever the launcher is by now.)
    let from = resume.as_ref().map_or_else(|| tag_of(own_version()), |saved| saved.from.clone());
    let mut saved = Saved { from: from.clone(), to: latest.tag.clone(), tag: latest.tag.clone(), built: resume.as_ref().is_some_and(|saved| saved.built), asides: Some(asides) };
    log.line(&format!("update from {from} to {} with its setup program", latest.tag));

    let mut ran = false;
    match apply(plan, web, &latest, &mut saved, &mut log, &mut progress, report, &mut ran) {
        Ok(note) => {
            logic::discard(saved.asides.as_deref().unwrap_or_default());
            let _ = std::fs::remove_file(&plan.files.state);
            let _ = std::fs::remove_dir_all(download_dir(&plan.checkout));
            // (For `installed_before`: which version installed which release.)
            let _ = std::fs::write(record_path(&plan.checkout), format!("{} {}\n", tag_of(own_version()), latest.tag));
            Ok(Done { from, to: latest.tag.clone(), label: latest.tag, seconds: started.elapsed().as_secs(), note })
        }
        Err(error) => {
            log.line(&format!("failed: {}", error.plain()));
            // One that was broken off and could not even be gone on with (GitHub out of reach)
            // stays broken off as it was, its old programs aside: nothing was changed.
            if ran || resume.is_none() {
                update::put_back(plan, saved.asides.as_deref().unwrap_or_default(), saved.built);
                let _ = std::fs::remove_file(&plan.files.state);
            }
            // The setup program writes the new source before it builds: what did not get built is
            // built by the next try. The programs from before are in their places either way.
            Err(Failure { error, back: if ran { Back::Done } else { Back::NotNeeded } })
        }
    }
}

/// Puts the old programs back after an update that was broken off. (The source the setup
/// program had written stays: the next update builds it.)
pub fn go_back(plan: &Plan, saved: &Saved) -> Result<(), UpdateError> {
    let _lock = Lock::acquire(&plan.files.lock, LOCK_STALE)?;
    let asides = saved.asides.clone().unwrap_or_else(|| logic::find_aside(&Plan::program_dirs(&plan.checkout)));
    update::put_back(plan, &asides, saved.built);
    let _ = std::fs::remove_file(&plan.files.state);
    Ok(())
}

/// For tests, here and of the screens: GitHub's answers, made up.
#[cfg(test)]
pub mod testing {
    use super::{REPOSITORY, SUMS, UpdateError, Web, setup_name};
    use sha2::{Digest, Sha256};
    use std::path::Path;

    /// The release the made-up GitHub has as its newest.
    pub const NEWER: &str = "v99.0.0";
    /// What the made-up setup program is: a script that says a step of the build and ends well
    /// (run as a program where a script can be; where it cannot, only fetched and checked). As
    /// Linux's AppImage, it unpacks itself as its `AppRun`.
    pub const SETUP: &[u8] = b"#!/bin/sh\nif [ \"$1\" = --appimage-extract ]; then mkdir -p squashfs-root && cp \"$0\" squashfs-root/AppRun && exit 0; fi\necho '==> [1/1] Doing it'\nexit 0\n";

    pub fn sha256(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A release's answer with its setup program for this system and its checksum file.
    fn release(tag: &str, digest: Option<&str>) -> String {
        let name = setup_name(tag).unwrap_or_else(|| format!("Cosmic-Co-op-Setup-{tag}-other"));
        answer(tag, &[(&name, SETUP.len() as u64, digest), (SUMS, 100, None)])
    }

    fn text_with(url: &str, tag: &str, sum: &str) -> Result<String, UpdateError> {
        if url.starts_with("https://api.github.com/") {
            Ok(release(tag, None))
        } else if url.ends_with(SUMS) {
            Ok(format!("{sum}  {}\n", setup_name(tag).unwrap_or_default()))
        } else {
            Err(UpdateError::NotFound)
        }
    }

    fn file(_url: &str, to: &Path, _max: u64, progress: &mut dyn FnMut(u64)) -> Result<(), UpdateError> {
        std::fs::write(to, SETUP).map_err(|e| UpdateError::Other(e.to_string()))?;
        progress(SETUP.len() as u64);
        Ok(())
    }

    /// A GitHub whose newest release is [`NEWER`], with its setup program and the right checksum.
    pub fn web() -> Web {
        Web { text: |url, _| text_with(url, NEWER, &sha256(SETUP)), file }
    }

    /// The same, but the checksum file names another program's checksum.
    pub fn web_with_another_checksum() -> Web {
        Web { text: |url, _| text_with(url, NEWER, &sha256(b"another program")), file }
    }

    /// One whose newest release is older than any launcher.
    pub fn web_with_an_old_release() -> Web {
        Web { text: |url, _| text_with(url, "v0.0.1", &sha256(SETUP)), file }
    }

    /// One that cannot be reached.
    pub fn web_out_of_reach() -> Web {
        Web { text: |_, _| Err(UpdateError::NoNetwork), file: |_, _, _, _| Err(UpdateError::NoNetwork) }
    }

    /// GitHub's answer about a release, as far as the launcher reads it: its tag, and its files
    /// by name, size and GitHub's own SHA-256.
    pub fn answer(tag: &str, assets: &[(&str, u64, Option<&str>)]) -> String {
        let assets: Vec<serde_json::Value> = assets
            .iter()
            .map(|(name, size, digest)| {
                serde_json::json!({
                    "name": name,
                    "size": size,
                    "digest": digest.map(|d| format!("sha256:{d}")),
                    "browser_download_url": format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{name}"),
                })
            })
            .collect();
        serde_json::json!({
            "tag_name": tag,
            "name": format!("Cosmic Co-op {}", tag.trim_start_matches('v')),
            "draft": false,
            "prerelease": false,
            "body": format!("# Cosmic Co-op {}\r\n\r\n**The first update.** It brings:\r\n\r\n- a `real` thing;\r\n- see [the page](https://example.org/x).\r\n\r\n\r\n## Before you update\r\n", tag.trim_start_matches('v')),
            "assets": assets,
        })
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{NEWER, SETUP, answer, sha256};
    use super::*;
    use sb4_hd::choices::{Choices, Wanted};

    /// A folder made up as a copy, with a plan to update it whose build is `command` in place of
    /// the setup program downloaded (none: the downloaded one itself).
    fn copy_and_plan(name: &str, command: Option<i32>) -> (PathBuf, Plan) {
        let root = std::env::temp_dir().join(format!("sb4-updates-copyrun-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let copy = root.join("Cosmic Co-op");
        std::fs::create_dir_all(copy.join("target").join("release")).unwrap();
        std::fs::create_dir_all(root.join("settings")).unwrap();
        let mut plan = Plan::for_copy(&copy, &root.join("settings").join("settings.toml"), &Choices::default(), &Wanted::default(), None);
        // (No program of the copy runs, and none is there to move aside.)
        plan.programs.clear();
        if let Some(code) = command {
            let script = root.join(if cfg!(windows) { "fake.cmd" } else { "fake.sh" });
            let text = if cfg!(windows) { format!("@echo off\r\necho ==^> [1/1] Doing it\r\necho error: it broke\r\nexit /b {code}\r\n") } else { format!("echo '==> [1/1] Doing it'\necho 'error: it broke'\nexit {code}\n") };
            std::fs::write(&script, text).unwrap();
            let (program, args): (&str, Vec<std::ffi::OsString>) = if cfg!(windows) { ("cmd", vec!["/C".into(), script.into_os_string()]) } else { ("sh", vec![script.into_os_string()]) };
            plan.commands = vec![BuildCommand { program: program.into(), args, dir: root.clone(), env: vec![], step: Some((3, "Running the setup program".into())) }];
        }
        (root, plan)
    }

    #[test]
    fn the_plan_runs_the_setup_program_on_the_copy_with_no_question() {
        let (root, plan) = copy_and_plan("plan", None);
        let [setup] = &plan.commands[..] else { panic!("one program: {:?}", plan.commands) };
        assert!(setup.program.as_os_str().is_empty(), "named once it is downloaded");
        // It is told to install nothing that the system's administrator has to allow.
        assert!(setup.env.contains(&("SB4_NO_ADMIN".to_string(), "1".to_string())), "{:?}", setup.env);
        let args: Vec<String> = setup.args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[..7], ["setup", "--yes", "--no-start", "--no-shortcuts", "--no-steam", "--no-desktop", "--out"]);
        assert_eq!(Path::new(&args[7]), plan.checkout);
        // The choices not made are left to the setup program, which keeps them in the copy.
        assert_eq!(args.len(), 8);
        let chosen = Choices { hd: Some(false), dlss: Some(true), ..Choices::default() };
        let told = Plan::for_copy(&plan.checkout, &root.join("settings.toml"), &chosen, &Wanted::default(), Some(Path::new("my game")));
        let args: Vec<String> = told.commands[0].args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(args.contains(&"--no-hd".to_string()) && args.contains(&"--dlss".to_string()), "{args:?}");
        assert_eq!(args[..3], ["setup", "my game", "--yes"], "the game's files are the first thing it is told");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_newer_release_is_installed_with_its_setup_program() {
        // (Not on a Mac, whose setup program comes as a zip of an app: the made-up one is none.)
        if setup_name(NEWER).is_none() || cfg!(target_os = "macos") {
            return;
        }
        let (root, plan) = copy_and_plan("done", Some(0));
        let mut seen = Vec::new();
        let done = run_update(&plan, &testing::web(), &mut |progress| seen.push((progress.step, progress.what.clone(), progress.news.clone()))).unwrap();
        assert_eq!((done.label.as_str(), done.to.as_str(), done.from.as_str()), (NEWER, NEWER, tag_of(own_version()).as_str()));
        // Its steps, with the download told in megabytes and the build's own heading after them.
        let whats: Vec<&str> = seen.iter().map(|(_, what, _)| what.as_str()).collect();
        assert!(whats.contains(&"Checking this copy") && whats.contains(&"Getting the new version") && whats.contains(&"Running the setup program") && whats.contains(&"Doing it"), "{whats:?}");
        assert!(seen.iter().any(|(_, _, news)| news.starts_with("Downloading Cosmic Co-op's setup program: ")), "{seen:?}");
        // Nothing is left: no state to go on from, no lock, no download.
        assert!(!plan.files.state.exists() && !plan.files.lock.exists() && !download_dir(&plan.checkout).exists());
        // But for the note of what was installed, by which version: a launcher that is still that
        // version at its next start is not to install the same release by itself again.
        assert!(installed_before(&plan.checkout, NEWER));
        assert!(!installed_before(&plan.checkout, "v98.0.0"));
        assert!(!installed_before(&root.join("another copy"), NEWER), "each copy has its own note");
        std::fs::write(record_path(&plan.checkout), format!("v0.0.1 {NEWER}\n")).unwrap();
        assert!(!installed_before(&plan.checkout, NEWER), "another version's doing");
        let log = std::fs::read_to_string(&plan.files.log).unwrap();
        assert!(log.contains(&format!("update from {} to {NEWER}", tag_of(own_version()))) && log.contains(&sha256(SETUP)) && log.contains("exit code 0"), "{log}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Where a script is a program: the plan's own command, which is the program downloaded.
    #[cfg(unix)]
    #[test]
    fn the_downloaded_setup_program_is_the_one_run() {
        if setup_name(NEWER).is_none() || cfg!(target_os = "macos") {
            return;
        }
        let (root, plan) = copy_and_plan("own", None);
        let done = run_update(&plan, &testing::web(), &mut |_| {}).unwrap();
        assert_eq!(done.label, NEWER);
        let log = std::fs::read_to_string(&plan.files.log).unwrap();
        let file = download_dir(&plan.checkout).join(setup_name(NEWER).unwrap());
        // (Linux's is an AppImage: run unpacked, from its `AppRun`, which is gone after.)
        let unpacked = download_dir(&plan.checkout).join(UNPACKED);
        let program = if is_appimage(&file) { unpacked.join("AppRun") } else { file };
        assert!(log.contains(&format!("$ {} setup --yes --no-start", program.display())) && log.contains("==> [1/1] Doing it"), "{log}");
        assert!(!unpacked.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_setup_program_with_another_checksum_is_not_run() {
        if setup_name(NEWER).is_none() {
            return;
        }
        let (root, plan) = copy_and_plan("sum", Some(0));
        let failure = run_update(&plan, &testing::web_with_another_checksum(), &mut |_| {}).unwrap_err();
        assert!(matches!(&failure.error, UpdateError::Refused(why) if why.contains("checksum is another")), "{failure:?}");
        assert_eq!(failure.back, Back::NotNeeded);
        // What came is gone, nothing was run, and no update is left broken off.
        let left: Vec<_> = std::fs::read_dir(download_dir(&plan.checkout)).map(|dir| dir.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
        assert!(left.is_empty(), "{left:?}");
        assert!(!plan.files.state.exists());
        assert!(!std::fs::read_to_string(&plan.files.log).unwrap().contains("$ "));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_is_installed_where_nothing_is_newer_or_github_is_out_of_reach() {
        if setup_name(NEWER).is_none() {
            return;
        }
        let (root, plan) = copy_and_plan("none", Some(0));
        let old = run_update(&plan, &testing::web_with_an_old_release(), &mut |_| {}).unwrap_err();
        assert_eq!((old.error.plain().as_str(), &old.back), ("There is nothing new to install.", &Back::NotNeeded));
        let away = run_update(&plan, &testing::web_out_of_reach(), &mut |_| {}).unwrap_err();
        assert_eq!((away.error, away.back), (UpdateError::NoNetwork, Back::NotNeeded));
        assert!(!plan.files.state.exists() && !download_dir(&plan.checkout).exists());
        // The check says the same without installing.
        assert_eq!(check(&testing::web_with_an_old_release()).unwrap().found, Found::UpToDate);
        assert_eq!(check(&testing::web_out_of_reach()).unwrap_err(), UpdateError::NoNetwork);
        assert!(matches!(check(&testing::web()).unwrap().found, Found::Release { release, .. } if release.tag == NEWER));
        assert_eq!(check(&Web { text: |_, _| Err(UpdateError::NotFound), file: |_, _, _, _| Ok(()) }).unwrap().found, Found::NoRelease);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_setup_program_that_fails_leaves_the_programs_from_before() {
        if setup_name(NEWER).is_none() || cfg!(target_os = "macos") {
            return;
        }
        let (root, plan) = copy_and_plan("fails", Some(3));
        let failure = run_update(&plan, &testing::web(), &mut |_| {}).unwrap_err();
        assert!(matches!(&failure.error, UpdateError::Build { step, last } if step == "Doing it" && last == "it broke"), "{failure:?}");
        // The setup program ran: the programs from before are what is back, the source may be new.
        assert_eq!(failure.back, Back::Done);
        assert!(!plan.files.state.exists(), "nothing is left broken off");
        // The setup program stays, whole, for the next try: it is not fetched again.
        let kept = download_dir(&plan.checkout).join(setup_name(NEWER).unwrap());
        assert_eq!(std::fs::read(&kept).unwrap(), SETUP);
        let refetched = Web { text: testing::web().text, file: |_, _, _, _| Err(UpdateError::Other("fetched again".into())) };
        assert!(matches!(run_update(&plan, &refetched, &mut |_| {}).unwrap_err().error, UpdateError::Build { .. }));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn one_broken_off_that_cannot_be_gone_on_with_stays_broken_off() {
        let (root, mut plan) = copy_and_plan("resume", Some(0));
        let release = plan.checkout.join("target").join("release");
        let (program, aside) = (release.join("sb4-launcher.exe"), release.join("sb4-launcher.exe.old"));
        std::fs::write(&program, b"new").unwrap();
        std::fs::write(&aside, b"old").unwrap();
        let saved = Saved { from: "v1.0.0".into(), to: NEWER.into(), tag: NEWER.into(), built: true, asides: Some(vec![logic::Aside { original: program.clone(), aside: aside.clone() }]) };
        saved.write(&plan.files.state);
        plan.resume = Some(saved.clone());
        // GitHub out of reach: nothing is changed, and the next start still offers to go on or back.
        let as_it_was = |plan: &Plan| {
            assert_eq!((std::fs::read(&program).unwrap(), std::fs::read(&aside).unwrap()), (b"new".to_vec(), b"old".to_vec()));
            assert_eq!(Saved::read(&plan.files.state), Some(saved.clone()));
        };
        let failure = run_update(&plan, &testing::web_out_of_reach(), &mut |_| {}).unwrap_err();
        assert_eq!((failure.error, failure.back), (UpdateError::NoNetwork, Back::NotNeeded));
        as_it_was(&plan);
        // The same where GitHub answers about the release and the download then fails: the
        // programs from before are not put back over the new ones, and it stays on record.
        if setup_name(NEWER).is_some() {
            let web = Web { text: testing::web().text, file: |_, _, _, _| Err(UpdateError::TimedOut) };
            let failure = run_update(&plan, &web, &mut |_| {}).unwrap_err();
            assert_eq!((failure.error, failure.back), (UpdateError::TimedOut, Back::NotNeeded));
            as_it_was(&plan);
            // Update pressed afresh after that (not as going on) goes on with it all the same:
            // the old program is still the way back, not thrown away as a leftover.
            let mut afresh = plan.clone();
            afresh.resume = None;
            let failure = run_update(&afresh, &web, &mut |_| {}).unwrap_err();
            assert_eq!(failure.error, UpdateError::TimedOut);
            as_it_was(&plan);
        }
        // Gone on with once GitHub answers: done from the version it began from, the old program gone.
        if setup_name(NEWER).is_some() && !cfg!(target_os = "macos") {
            let done = run_update(&plan, &testing::web(), &mut |_| {}).unwrap();
            assert_eq!((done.from.as_str(), done.label.as_str()), ("v1.0.0", NEWER));
            assert!(!aside.exists() && !plan.files.state.exists());
            assert_eq!(std::fs::read(&program).unwrap(), b"new");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_release_file_that_is_gone_is_said_as_that() {
        if setup_name(NEWER).is_none() {
            return;
        }
        let (root, plan) = copy_and_plan("gone", Some(0));
        // The release is listed, and its checksum file is not there when asked for.
        let web = Web { text: |url, max| if url.starts_with("https://api.github.com/") { (testing::web().text)(url, max) } else { Err(UpdateError::NotFound) }, file: testing::web().file };
        let failure = run_update(&plan, &web, &mut |_| {}).unwrap_err();
        assert!(matches!(&failure.error, UpdateError::Other(why) if why.contains("is not on its page any more")), "{failure:?}");
        assert_eq!(failure.back, Back::NotNeeded);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn going_back_from_one_broken_off_puts_the_programs_back() {
        let (root, plan) = copy_and_plan("back", Some(0));
        let release = plan.checkout.join("target").join("release");
        let (program, aside) = (release.join("sb4-launcher.exe"), release.join("sb4-launcher.exe.old"));
        std::fs::write(&program, b"new, half made").unwrap();
        std::fs::write(&aside, b"old").unwrap();
        let saved = Saved { from: "v1.0.0".into(), to: NEWER.into(), tag: NEWER.into(), built: true, asides: Some(vec![logic::Aside { original: program.clone(), aside: aside.clone() }]) };
        saved.write(&plan.files.state);
        go_back(&plan, &saved).unwrap();
        assert_eq!(std::fs::read(&program).unwrap(), b"old");
        assert!(!aside.exists() && !plan.files.state.exists() && !plan.files.lock.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Linux's setup program is an AppImage; a release from before, with only the plain program,
    /// is still installed with that (going back to it).
    #[test]
    fn an_older_releases_plain_program_serves_where_there_is_no_appimage() {
        let named = |tag: &str, names: &[&str]| {
            let assets: Vec<(&str, u64, Option<&str>)> = names.iter().map(|name| (*name, 5, None)).chain([(SUMS, 1, None)]).collect();
            parse_latest(&answer(tag, &assets)).unwrap()
        };
        let both = named("v1.1.3", &["Cosmic-Co-op-Setup-v1.1.3-linux-x86_64.AppImage", "Cosmic-Co-op-Setup-v1.1.3-linux-x86_64", "Cosmic-Co-op-Setup-v1.1.3-windows-x64.exe"]);
        let older = named("v1.1.2", &["Cosmic-Co-op-Setup-v1.1.2-linux-x86_64", "Cosmic-Co-op-Setup-v1.1.2-windows-x64.exe"]);
        let taken = |latest: &Latest| setup_of(latest).ok().map(|(setup, _)| setup.name.clone());
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(taken(&both).as_deref(), Some("Cosmic-Co-op-Setup-v1.1.3-linux-x86_64.AppImage"));
            assert_eq!(taken(&older).as_deref(), Some("Cosmic-Co-op-Setup-v1.1.2-linux-x86_64"));
        } else if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(taken(&both).as_deref(), Some("Cosmic-Co-op-Setup-v1.1.3-windows-x64.exe"));
            assert_eq!(taken(&older).as_deref(), Some("Cosmic-Co-op-Setup-v1.1.2-windows-x64.exe"));
        }
        assert!(is_appimage(Path::new("/c/target/update/Cosmic-Co-op-Setup-v1.1.3-linux-x86_64.AppImage")));
        assert!(!is_appimage(Path::new("/c/target/update/Cosmic-Co-op-Setup-v1.1.2-linux-x86_64")));
    }

    #[test]
    fn githubs_answer_about_a_release_is_read() {
        let name = setup_name("v1.2.0");
        let sum = "ab".repeat(32);
        let assets = [(name.as_deref().unwrap_or("Cosmic-Co-op-Setup-v1.2.0-other"), 20_000_000, Some(sum.as_str())), (SUMS, 604, None)];
        let latest = parse_latest(&answer("v1.2.0", &assets)).unwrap();
        assert_eq!((latest.tag.as_str(), latest.version), ("v1.2.0", Version(1, 2, 0)));
        assert_eq!(latest.assets.len(), 2);
        assert_eq!((latest.assets[0].size, latest.assets[0].sha256.as_deref()), (20_000_000, Some(sum.as_str())));
        assert_eq!(latest.assets[1].sha256, None);
        assert!(latest.assets[1].url.ends_with("/releases/download/v1.2.0/SHA256SUMS.txt"));
        // The notes: plain, the title left out, blank lines single.
        assert_eq!(latest.notes, ["The first update. It brings:", "", "- a real thing;", "- see the page.", "", "Before you update"]);
        // What is no answer about a release, and a release named as none of ours is.
        assert!(parse_latest("<html>").is_err() && parse_latest("{}").is_err());
        assert!(parse_latest(&answer("v1.2.0-rc1", &[])).unwrap_err().plain().contains("v1.2.0-rc1"));
        assert!(parse_latest(&answer("nightly", &[])).is_err());
    }

    #[test]
    fn links_are_read_as_their_words() {
        assert_eq!(without_links("see [Status](#status) and [PLAN.md](PLAN.md)."), "see Status and PLAN.md.");
        assert_eq!(without_links("a [b] c (d)"), "a [b] c (d)");
        assert_eq!(without_links("[[x](y)"), "[x");
        assert_eq!(without_links("[open"), "[open");
        assert_eq!(notes_from_markdown("no title\n\n\n### A heading\ntext\n\n"), ["no title", "", "A heading", "text"]);
        // A paragraph or an item wrapped over lines is one line, and each item its own.
        let wrapped = "a line\nwrapped here\n\n- a bullet\n  goes on\n  - nested\n    too\n- another\n1. first\n   more\n## Head\nafter\nmore\n\n  under it\n  still";
        assert_eq!(notes_from_markdown(wrapped), ["a line wrapped here", "", "- a bullet goes on", "  - nested too", "- another", "1. first more", "Head", "after more", "", "  under it still"]);
        assert!(starts_an_item("- a") && starts_an_item("12. a") && !starts_an_item("-a") && !starts_an_item("a. b") && !starts_an_item("1.5 of them"));
        assert!(notes_from_markdown("").is_empty() && notes_from_markdown("# Only a title\n").is_empty());
    }

    #[test]
    fn a_newer_release_is_offered_and_an_older_or_the_same_is_not() {
        let Some(name) = setup_name("v1.2.0") else { return };
        let whole = parse_latest(&answer("v1.2.0", &[(&name, 5, None), (SUMS, 1, None)])).unwrap();
        assert!(matches!(found_in(whole.clone(), Version(1, 1, 9)), Ok(Found::Release { release, notes }) if release.tag == "v1.2.0" && release.commit.is_empty() && !notes.is_empty()));
        assert_eq!(found_in(whole.clone(), Version(1, 2, 0)).unwrap(), Found::UpToDate);
        assert_eq!(found_in(whole.clone(), Version(2, 0, 0)).unwrap(), Found::UpToDate);
        // A release whose setup program is not there (yet) is said so, and only where it is newer.
        let bare = parse_latest(&answer("v1.2.0", &[(SUMS, 1, None)])).unwrap();
        assert!(found_in(bare.clone(), Version(1, 0, 0)).unwrap_err().plain().contains("not on its page yet"));
        assert_eq!(found_in(bare, Version(1, 2, 0)).unwrap(), Found::UpToDate);
        // One offered from elsewhere than the release's own page is not taken.
        let mut moved = whole;
        moved.assets[0].url = format!("https://example.org/releases/download/v1.2.0/{name}");
        assert!(found_in(moved, Version(1, 0, 0)).unwrap_err().plain().contains("somewhere other"));
    }

    #[test]
    fn a_setup_program_is_named_for_this_system_and_its_checksum_is_found() {
        if let Some(name) = setup_name("v1.1.1") {
            assert!(name.starts_with("Cosmic-Co-op-Setup-v1.1.1-"));
            assert_eq!(name.ends_with(".exe"), cfg!(windows));
            assert_eq!(name.ends_with(".AppImage"), cfg!(target_os = "linux"));
        }
        let (a, b) = ("0f".repeat(32), "A1".repeat(32));
        let sums = format!("{a}  Cosmic-Co-op-Setup-v1.1.1-windows-x64.exe\n{b} *Cosmic-Co-op-Setup-v1.1.1-linux-x86_64\r\nshort  x\n");
        assert_eq!(sum_of(&sums, "Cosmic-Co-op-Setup-v1.1.1-windows-x64.exe"), Some(a));
        assert_eq!(sum_of(&sums, "Cosmic-Co-op-Setup-v1.1.1-linux-x86_64"), Some(b.to_ascii_lowercase()));
        assert_eq!(sum_of(&sums, "x"), None);
        assert_eq!(sum_of(&sums, "Cosmic-Co-op-Setup-v1.1.1-macos-arm64.zip"), None);
        // A name that only ends like the one asked for is another file.
        assert_eq!(sum_of(&sums, "v1.1.1-windows-x64.exe"), None);
    }

    #[test]
    fn only_githubs_own_addresses_are_asked() {
        for good in ["https://github.com/a/b", "https://api.github.com/repos/a/b/releases/latest", "https://release-assets.githubusercontent.com/x?y=1", "https://GitHub.com:443/a"] {
            assert!(on_github(good), "{good}");
        }
        for bad in ["http://github.com/a", "https://github.com.example.org/a", "https://github.com@example.org/a", "https://example.org/github.com", "https://githubusercontent.com.evil/a", "ftp://github.com/a", "https://github.com:x/a", ""] {
            assert!(!on_github(bad), "{bad}");
        }
        assert!(release_download("https://github.com/o/r/releases/download/v1.2.0/f.exe", "v1.2.0", "f.exe"));
        assert!(release_download("https://github.com/o/r/releases/download/v1.2.0/f.exe?x=1", "v1.2.0", "f.exe"));
        assert!(!release_download("https://github.com/o/r/releases/download/v1.1.0/f.exe", "v1.2.0", "f.exe"));
        assert!(!release_download("https://api.github.com/o/r/releases/download/v1.2.0/f.exe", "v1.2.0", "f.exe"));
        assert!(!release_download("https://example.org/o/r/releases/download/v1.2.0/f.exe", "v1.2.0", "f.exe"));
    }

    #[test]
    fn a_copy_is_the_setup_programs_folder_without_git() {
        let root = std::env::temp_dir().join(format!("sb4-updates-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join("Cosmic Co-op").join("target").join("release").join("sb4-launcher.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let copy = root.join("Cosmic Co-op");
        assert_eq!(find_copy(&exe), None);
        for dir in ["game", "tools/sb4"] {
            std::fs::create_dir_all(copy.join(dir)).unwrap();
            std::fs::write(copy.join(dir).join("Cargo.toml"), "").unwrap();
        }
        // The project's folders alone are a copy of the source, built by hand.
        assert_eq!(find_copy(&exe), None);
        std::fs::write(copy.join(MANIFEST), "Cargo.toml\n").unwrap();
        assert_eq!(find_copy(&exe), Some(copy.clone()));
        assert!(!recomplaunchers(&copy));
        // RecompLauncher's copy has its stamp beside it.
        std::fs::write(root.join(STAMP), "v1.1.1").unwrap();
        assert!(recomplaunchers(&copy));
        // A checkout that setup was once run on is a checkout: git updates it.
        std::fs::create_dir_all(copy.join(".git")).unwrap();
        assert_eq!(find_copy(&exe), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn this_copys_version_is_the_launchers_own() {
        // (Not with the variable set, which a test must not do to the others.)
        if std::env::var_os("SB4_UPDATE_AS").is_none() {
            assert_eq!(tag_of(own_version()), concat!("v", env!("CARGO_PKG_VERSION")));
            assert_eq!(installed().tag.as_deref(), Some(concat!("v", env!("CARGO_PKG_VERSION"))));
        }
        assert_eq!(tag_of(Version(1, 10, 2)), "v1.10.2");
    }
}
