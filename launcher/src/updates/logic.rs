//! The decisions of updating, apart from running anything: which release is newest, whether
//! there is something new, what the build printed, and how a program is moved aside while a
//! new one is built in its place. All of it works on text and files, so it is tested without a
//! network, a build or a window.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// A release's number, ordered the way people order versions: 1.10.0 is above 1.9.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub u64, pub u64, pub u64);

/// Reads a release tag, `v` and three numbers (`v1.2.3`). Anything else (a pre-release such as
/// `v1.2.3-rc1`, a tag that is not a release) is not one.
pub fn parse_tag(name: &str) -> Option<Version> {
    let mut parts = name.strip_prefix('v')?.split('.');
    let mut number = || {
        let text = parts.next()?;
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse::<u64>().ok())?
    };
    let version = Version(number()?, number()?, number()?);
    parts.next().is_none().then_some(version)
}

/// A release on GitHub: its tag, number, and the commit it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub commit: String,
}

/// What the remote has, from `git ls-remote`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remote {
    /// The newest commit of the main branch.
    pub main: Option<String>,
    pub releases: Vec<Release>,
}

impl Remote {
    /// The release with the highest number.
    pub fn newest(&self) -> Option<&Release> {
        self.releases.iter().max_by_key(|r| r.version)
    }
}

/// Reads the output of `git ls-remote --heads --tags`. An annotated tag is listed twice, as
/// itself and (marked `^{}`) as the commit it names: the commit is the one that matters.
pub fn parse_ls_remote(text: &str) -> Remote {
    let mut remote = Remote::default();
    let mut tags: Vec<(String, String, bool)> = Vec::new();
    for line in text.lines() {
        let Some((sha, name)) = line.split_once('\t').or_else(|| line.split_once(' ')) else {
            continue;
        };
        let (sha, name) = (sha.trim(), name.trim());
        if name == "refs/heads/main" {
            remote.main = Some(sha.to_string());
        } else if let Some(tag) = name.strip_prefix("refs/tags/") {
            let (tag, peeled) = match tag.strip_suffix("^{}") {
                Some(tag) => (tag, true),
                None => (tag, false),
            };
            match tags.iter_mut().find(|t| t.0 == tag) {
                Some(known) if peeled || !known.2 => *known = (tag.to_string(), sha.to_string(), peeled),
                Some(_) => {}
                None => tags.push((tag.to_string(), sha.to_string(), peeled)),
            }
        }
    }
    for (tag, commit, _) in tags {
        if let Some(version) = parse_tag(&tag) {
            remote.releases.push(Release { tag, version, commit });
        }
    }
    remote
}

/// What the player wants to hear about, from the settings.
pub use sb4_settings::UpdateFollow as Follow;

/// What the comparison of this copy with the remote came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    UpToDate,
    /// Following releases, and none has been published yet.
    NoRelease,
    /// Following the main branch, and the remote has none.
    NoMain,
    Release(Release),
    /// A newer commit of the main branch.
    Change(String),
}

/// Whether something new is there. `contains` says whether a commit is already part of this
/// copy (it is, or is older than, what is installed).
pub fn decide(follow: Follow, remote: &Remote, contains: impl Fn(&str) -> bool) -> Decision {
    match follow {
        Follow::Releases => match remote.newest() {
            None => Decision::NoRelease,
            Some(release) if contains(&release.commit) => Decision::UpToDate,
            Some(release) => Decision::Release(release.clone()),
        },
        Follow::Nightly => match &remote.main {
            None => Decision::NoMain,
            Some(main) if contains(main) => Decision::UpToDate,
            Some(main) => Decision::Change(main.clone()),
        },
    }
}

/// The nearest release at or before a commit, from `git describe --long`
/// (`v1.2.0-3-g1a2b3c4`): its tag and how many changes came after it.
pub fn parse_describe(text: &str) -> Option<(String, u32)> {
    let text = text.trim();
    let (rest, _sha) = text.rsplit_once("-g")?;
    let (tag, count) = rest.rsplit_once('-')?;
    parse_tag(tag)?;
    Some((tag.to_string(), count.parse().ok()?))
}

/// One line of what a build prints, as far as the screen cares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildLine {
    /// The project's own heading for a step: `==> [3/5] Building the launcher (...)`.
    Step { number: u32, of: u32, what: String },
    /// Anything else worth showing as the latest news: Cargo's `Compiling ...`, the HD texture
    /// pack's `[hd-pack] ...` progress.
    News(String),
    Blank,
}

pub fn parse_build_line(line: &str) -> BuildLine {
    let line = line.trim();
    if line.is_empty() {
        return BuildLine::Blank;
    }
    if let Some(rest) = line.strip_prefix("==> [")
        && let Some((counts, what)) = rest.split_once(']')
        && let Some((number, of)) = counts.split_once('/')
        && let (Ok(number), Ok(of)) = (number.trim().parse(), of.trim().parse())
    {
        return BuildLine::Step { number, of, what: what.trim().to_string() };
    }
    BuildLine::News(line.to_string())
}

/// How far along an update is: which step of how many, what it is doing, and the latest line
/// of news from the build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub step: u32,
    pub steps: u32,
    /// The steps that come before the build command's own headings: the update's, or a change
    /// of version's.
    pub own: u32,
    pub what: String,
    pub news: String,
}

/// Steps the update has of its own before the project's build command starts: checking this
/// copy, getting the new version, and building the build command itself.
pub const OWN_STEPS: u32 = 3;
/// The one step of a change of version before the build command's: the build tool.
pub const CHANGE_OWN_STEPS: u32 = 1;
/// Steps of the project's own build command, with and without the HD texture pack: recompiling,
/// the launcher with the game's code (the upscaler kits are fetched during it), the icons (on
/// Windows built into both programs, which takes a step more; on Linux pictures beside them; a
/// Mac's programs have none), one more: SDL beside the game (Windows and macOS), or the system's
/// SDL 3 and the desktop's app menu (Linux), and on macOS the last: the app.
pub const BUILD_STEPS_WITH_HD: u32 = BUILD_STEPS_WITHOUT_HD + 1;
pub const BUILD_STEPS_WITHOUT_HD: u32 = 2 + ICON_STEPS + 1 + APP_STEP;
const ICON_STEPS: u32 = if cfg!(windows) {
    2
} else if cfg!(target_os = "macos") {
    0
} else {
    1
};
const APP_STEP: u32 = cfg!(target_os = "macos") as u32;

impl Progress {
    pub fn new(no_hd: bool) -> Progress {
        let build = if no_hd { BUILD_STEPS_WITHOUT_HD } else { BUILD_STEPS_WITH_HD };
        Progress { step: 0, steps: OWN_STEPS + build, own: OWN_STEPS, what: String::new(), news: String::new() }
    }

    /// A change of the game's version: the build tool first, then `sb4 build --game-only`, which has
    /// one step where it brings a program built before back and two where it builds one (the number
    /// of the last is told by its first heading).
    pub fn for_change() -> Progress {
        Progress { step: 0, steps: CHANGE_OWN_STEPS + 2, own: CHANGE_OWN_STEPS, what: String::new(), news: String::new() }
    }

    /// One of the update's own steps.
    pub fn at(&mut self, step: u32, what: &str) {
        self.step = step;
        self.what = what.to_string();
        self.news.clear();
    }

    /// Takes in a line of the build command's output.
    pub fn feed(&mut self, line: &BuildLine) {
        match line {
            BuildLine::Step { number, of, what } => {
                self.step = self.own + number;
                self.steps = self.own + of;
                // What a heading ends with in brackets (its folders, the SDL version) is for
                // the terminal: the screen says what the step does.
                let what = match what.strip_suffix(')').and_then(|w| w.rsplit_once(" (")) {
                    Some((said, _)) => said,
                    None => what,
                };
                self.what = what.to_string();
                self.news.clear();
            }
            BuildLine::News(text) => self.news = text.clone(),
            BuildLine::Blank => {}
        }
    }

    /// How much is done, 0 to 1: the steps before this one count whole.
    pub fn fraction(&self) -> f32 {
        if self.steps == 0 {
            return 0.0;
        }
        (self.step.saturating_sub(1) as f32 / self.steps as f32).clamp(0.0, 1.0)
    }
}

/// A time taken in plain words: "42 s", "3 min 05 s", "1 h 02 min".
pub fn duration_words(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds} s"),
        60..=3599 => format!("{} min {:02} s", seconds / 60, seconds % 60),
        _ => format!("{} h {:02} min", seconds / 3600, seconds / 60 % 60),
    }
}

// ---------------------------------------------------------------------------------------------
// Programs moved aside
// ---------------------------------------------------------------------------------------------

/// A program file renamed out of the way, so that a new one can be built in its place. Windows
/// lets a running program's file be renamed but not written over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aside {
    pub original: PathBuf,
    pub aside: PathBuf,
}

/// The suffix of a file moved aside, possibly followed by a number.
const ASIDE_SUFFIX: &str = ".old";

/// Whether a program's file cannot be written over, which is so while it runs.
pub fn is_running(path: &Path) -> bool {
    path.is_file() && std::fs::OpenOptions::new().write(true).open(path).is_err()
}

/// Where `path` would be moved to: beside it, with `.old` added (and a number when an earlier
/// one is still there: a program that still runs, or the way back of an update that was broken
/// off).
fn aside_name(path: &Path) -> PathBuf {
    let mut n = 0u32;
    loop {
        let mut name = path.as_os_str().to_owned();
        name.push(ASIDE_SUFFIX);
        if n > 0 {
            name.push(n.to_string());
        }
        let candidate = PathBuf::from(name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// The program files of `name` (`sb4-launcher`) a build under `release` (`target/release`)
/// writes: the one it is started from and the copy Cargo keeps in `deps`, which are one file
/// under two names while Cargo links them.
pub fn program_files(release: &Path, name: &str) -> Vec<PathBuf> {
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let mut files = vec![release.join(&exe)];
    let stem = name.replace('-', "_");
    if let Ok(entries) = std::fs::read_dir(release.join("deps")) {
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            // A name like `sb4_launcher-0123456789abcdef.exe`: the name, a hash, the program suffix.
            let hash = file
                .strip_suffix(std::env::consts::EXE_SUFFIX)
                .and_then(|base| base.strip_prefix(&format!("{stem}-")));
            if hash.is_some_and(|hash| !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_hexdigit())) {
                files.push(entry.path());
            }
        }
    }
    files
}

/// Moves aside each of `files` for which `in_use` says so, leaving a copy in its place. Stops at the first that cannot be
/// moved, putting back those already moved.
pub fn put_aside(files: &[PathBuf], in_use: impl Fn(&Path) -> bool) -> io::Result<Vec<Aside>> {
    let mut moved: Vec<Aside> = Vec::new();
    for file in files.iter().filter(|f| f.is_file() && in_use(f)) {
        let aside = aside_name(file);
        // The program stays where it was as a copy that nothing holds open: a build that is broken
        // off (closed, crashed, power lost) before it makes a new one leaves a program to start.
        // When the copy cannot be made (a full disk) nothing has been changed yet.
        if let Err(e) = std::fs::rename(file, &aside) {
            put_back(&moved);
            return Err(e);
        }
        if let Err(e) = std::fs::copy(&aside, file) {
            let _ = std::fs::remove_file(file);
            let _ = std::fs::rename(&aside, file);
            put_back(&moved);
            return Err(e);
        }
        moved.push(Aside { original: file.clone(), aside });
    }
    Ok(moved)
}

/// Puts each program back, over whatever was built in its place; one moved aside more than once
/// comes back as it was the first time.
pub fn put_back(moved: &[Aside]) {
    for item in moved.iter().rev() {
        if item.aside.is_file() {
            // What was built runs itself (it is the launcher going back): it is moved out of the
            // way too, and goes at the next start.
            if item.original.exists() && std::fs::remove_file(&item.original).is_err() {
                let _ = std::fs::rename(&item.original, aside_name(&item.original));
            }
            let _ = std::fs::rename(&item.aside, &item.original);
        }
    }
}

/// The update worked: the old programs are no longer wanted. One that still runs cannot be
/// deleted and is left for the next start.
pub fn discard(moved: &[Aside]) {
    for item in moved {
        let _ = std::fs::remove_file(&item.aside);
    }
}

/// Every program found moved aside in `dirs` (and in their `deps` folders), as left by an
/// update that did not finish or whose old program was still running.
pub fn find_aside(dirs: &[PathBuf]) -> Vec<Aside> {
    let mut found = Vec::new();
    for dir in dirs {
        for folder in [dir.clone(), dir.join("deps")] {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(at) = name.rfind(ASIDE_SUFFIX) else { continue };
                let digits = &name[at + ASIDE_SUFFIX.len()..];
                if !digits.bytes().all(|b| b.is_ascii_digit()) || at == 0 {
                    continue;
                }
                found.push((digits.parse::<u32>().unwrap_or(0), Aside { original: folder.join(&name[..at]), aside: entry.path() }));
            }
        }
    }
    // The first one moved aside first, which is the one that comes back (see `put_back`).
    found.sort_by_key(|(n, _)| *n);
    found.into_iter().map(|(_, aside)| aside).collect()
}

/// What to do about programs left aside when the launcher starts. After an update that was
/// finished (`interrupted` false) the new program is in place: the old one goes, and if there is
/// no new one the old comes back so there is a program at all. After one that was broken off,
/// the old ones are kept (a way back) except where nothing else is there.
pub fn settle_leftovers(dirs: &[PathBuf], interrupted: bool) {
    for item in find_aside(dirs) {
        if !item.original.exists() {
            let _ = std::fs::rename(&item.aside, &item.original);
        } else if !interrupted {
            let _ = std::fs::remove_file(&item.aside);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-updates-logic-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn release_tags_are_three_numbers_after_a_v() {
        assert_eq!(parse_tag("v1.2.3"), Some(Version(1, 2, 3)));
        assert_eq!(parse_tag("v10.0.12"), Some(Version(10, 0, 12)));
        for not in ["1.2.3", "v1.2", "v1.2.3.4", "v1.2.x", "v1.2.3-rc1", "v", "vv1.2.3", "v1..3", "v-1.2.3", "release-1", ""] {
            assert_eq!(parse_tag(not), None, "{not}");
        }
    }

    #[test]
    fn the_newest_release_is_the_highest_number_not_the_last_text() {
        let text = "\
aaaa\trefs/heads/main
bbbb\trefs/heads/other
1111\trefs/tags/v1.9.0
2222\trefs/tags/v1.10.0
3333\trefs/tags/v1.2.0
4444\trefs/tags/nightly
5555\trefs/tags/v2.0.0-rc1
";
        let remote = parse_ls_remote(text);
        assert_eq!(remote.main.as_deref(), Some("aaaa"));
        assert_eq!(remote.releases.len(), 3, "only whole release tags");
        let newest = remote.newest().unwrap();
        assert_eq!((newest.tag.as_str(), newest.commit.as_str()), ("v1.10.0", "2222"));
        assert_eq!(Remote::default().newest(), None);
    }

    #[test]
    fn an_annotated_tag_names_the_commit_it_points_at() {
        // The tag object comes first, the commit it names after it, in either order.
        for text in [
            "tagobj\trefs/tags/v1.0.0\ncommit\trefs/tags/v1.0.0^{}\n",
            "commit\trefs/tags/v1.0.0^{}\ntagobj\trefs/tags/v1.0.0\n",
        ] {
            let remote = parse_ls_remote(text);
            assert_eq!(remote.releases, vec![Release { tag: "v1.0.0".into(), version: Version(1, 0, 0), commit: "commit".into() }], "{text}");
        }
        assert_eq!(parse_ls_remote(""), Remote::default());
        assert_eq!(parse_ls_remote("garbage line\n\n"), Remote::default());
    }

    #[test]
    fn something_new_is_there_only_when_it_is_not_already_part_of_this_copy() {
        let remote = parse_ls_remote("m1\trefs/heads/main\nr1\trefs/tags/v1.0.0\nr2\trefs/tags/v1.1.0\n");
        // This copy has the first release only.
        let has = |sha: &str| sha == "r1";
        assert_eq!(decide(Follow::Releases, &remote, has), Decision::Release(remote.releases[1].clone()));
        // It has the newest, or a later change that includes it.
        assert_eq!(decide(Follow::Releases, &remote, |s| s == "r1" || s == "r2"), Decision::UpToDate);
        // Following every change, the main branch's newest commit is what counts.
        assert_eq!(decide(Follow::Nightly, &remote, has), Decision::Change("m1".into()));
        assert_eq!(decide(Follow::Nightly, &remote, |s| s == "m1"), Decision::UpToDate);
        // No release published yet is not an error; nor is a remote with no main (a different thing to say).
        let none = parse_ls_remote("m1\trefs/heads/main\n");
        assert_eq!(decide(Follow::Releases, &none, |_| false), Decision::NoRelease);
        assert_eq!(decide(Follow::Nightly, &none, |_| true), Decision::UpToDate);
        assert_eq!(decide(Follow::Nightly, &Remote::default(), |_| false), Decision::NoMain);
    }

    #[test]
    fn the_release_this_copy_is_at_or_after_is_read_from_describe() {
        assert_eq!(parse_describe("v1.2.0-0-g1a2b3c4\n"), Some(("v1.2.0".into(), 0)));
        assert_eq!(parse_describe("v1.2.0-13-gabcdef0"), Some(("v1.2.0".into(), 13)));
        assert_eq!(parse_describe("1a2b3c4"), None);
        assert_eq!(parse_describe("nightly-3-g1a2b3c4"), None);
        assert_eq!(parse_describe(""), None);
    }

    #[test]
    fn the_builds_progress_is_read_from_its_headings() {
        assert_eq!(
            parse_build_line("==> [2/5] HD texture pack (hd/pack)"),
            BuildLine::Step { number: 2, of: 5, what: "HD texture pack (hd/pack)".into() }
        );
        assert_eq!(parse_build_line("\r\n"), BuildLine::Blank);
        assert_eq!(parse_build_line("[hd-pack] 120/4000 textures"), BuildLine::News("[hd-pack] 120/4000 textures".into()));
        assert_eq!(parse_build_line("   Compiling sb4-look v0.1.0 (C:\\x)"), BuildLine::News("Compiling sb4-look v0.1.0 (C:\\x)".into()));
        // Something that only looks like a heading is news.
        assert!(matches!(parse_build_line("==> [x/5] nope"), BuildLine::News(_)));

        // Without the HD pack, the build has 5 steps on Windows (the icons built in, SDL3.dll
        // last), 4 on Linux (icon pictures, SDL 3 and the app menu last), and 4 on macOS (no
        // icons; libSDL3.dylib, then the app).
        let without_hd = if cfg!(windows) { 8 } else { 7 };
        let mut progress = Progress::new(true);
        assert_eq!((progress.step, progress.steps), (0, without_hd));
        progress.at(3, "Building the tools");
        progress.feed(&parse_build_line("   Compiling a v1"));
        assert_eq!(progress.news, "Compiling a v1");
        progress.feed(&parse_build_line("==> [1/4] Recompiling the game's code"));
        assert_eq!((progress.step, progress.steps, progress.what.as_str()), (4, 7, "Recompiling the game's code"), "the heading's own count wins");
        assert!(progress.news.is_empty(), "a new step starts without news");
        // The folders in brackets at a heading's end are left out.
        progress.feed(&parse_build_line("==> [4/5] The programs' icons (launcher/icon.ico, game/app/icon.ico)"));
        assert_eq!(progress.what, "The programs' icons");
        // The build's own count wins, with the HD pack.
        progress.feed(&parse_build_line("==> [5/5] Building the game"));
        assert_eq!((progress.step, progress.steps), (8, 8));
        assert!((progress.fraction() - 7.0 / 8.0).abs() < 1e-6);
        assert_eq!(Progress::new(false).steps, if cfg!(windows) { 9 } else { 8 });
        assert_eq!(Progress::default().fraction(), 0.0);
    }

    #[test]
    fn times_are_told_in_plain_words() {
        assert_eq!(duration_words(0), "0 s");
        assert_eq!(duration_words(59), "59 s");
        assert_eq!(duration_words(65), "1 min 05 s");
        assert_eq!(duration_words(3725), "1 h 02 min");
    }

    #[test]
    fn a_program_is_moved_aside_and_put_back_if_the_build_fails() {
        let dir = folder("aside");
        let exe = dir.join("sb4-launcher.exe");
        let other = dir.join("sb4.exe");
        std::fs::write(&exe, b"old launcher").unwrap();
        std::fs::write(&other, b"old tool").unwrap();
        // Only the program in use is moved.
        let moved = put_aside(&[exe.clone(), other.clone(), dir.join("missing.exe")], |p| p == exe).unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(std::fs::read(&other).unwrap(), b"old tool");
        assert_eq!(std::fs::read(&moved[0].aside).unwrap(), b"old launcher");
        // A copy stays in its place (nothing holds it open), so that a program is there even if the build is broken off.
        assert_eq!(std::fs::read(&exe).unwrap(), b"old launcher");
        std::fs::remove_file(&exe).unwrap();
        // A build writes a new one in its place, which fails in the end: the old one comes back.
        std::fs::write(&exe, b"half built").unwrap();
        put_back(&moved);
        assert_eq!(std::fs::read(&exe).unwrap(), b"old launcher");
        assert!(!moved[0].aside.exists());
        // When it works the old one is thrown away.
        let moved = put_aside(&[exe.clone()], |_| true).unwrap();
        std::fs::write(&exe, b"new launcher").unwrap();
        discard(&moved);
        assert_eq!(std::fs::read(&exe).unwrap(), b"new launcher");
        assert!(!moved[0].aside.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_program_moved_aside_twice_comes_back_as_it_was_first() {
        let dir = folder("twice");
        let exe = dir.join("sb4-game.exe");
        std::fs::write(&exe, b"old").unwrap();
        let mut moved = put_aside(&[exe.clone()], |_| true).unwrap();
        std::fs::write(&exe, b"half built").unwrap();
        moved.extend(put_aside(&[exe.clone()], |_| true).unwrap());
        assert_ne!(moved[0].aside, moved[1].aside, "the way back is not written over");
        std::fs::write(&exe, b"built").unwrap();
        // Found again by name after the launcher was closed, in the same order.
        assert_eq!(find_aside(&[dir.clone()]), moved);
        put_back(&moved);
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_new_program_that_runs_makes_way_for_the_old_one() {
        let dir = folder("running-back");
        let ping = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("PING.EXE")).unwrap();
        let exe = dir.join("probe.exe");
        std::fs::write(&exe, b"old").unwrap();
        let moved = put_aside(&[exe.clone()], |_| true).unwrap();
        std::fs::copy(&ping, &exe).unwrap();
        let mut child = std::process::Command::new(&exe).args(["-n", "6", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        put_back(&moved);
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leftovers_are_settled_when_the_launcher_starts() {
        let dir = folder("leftovers");
        std::fs::create_dir_all(dir.join("deps")).unwrap();
        let (a, b, c) = (dir.join("a.exe"), dir.join("deps").join("b_1234.exe"), dir.join("c.exe"));
        for (path, text) in [(&a, "new a"), (&b, "new b")] {
            std::fs::write(path, text).unwrap();
            std::fs::write(format!("{}.old", path.display()), "old").unwrap();
        }
        // An old copy whose new program never arrived is the only program there is.
        std::fs::write(format!("{}.old2", c.display()), "old c").unwrap();
        let found = find_aside(&[dir.clone()]);
        assert_eq!(found.len(), 3);
        // After an update that was broken off, the old ones stay as a way back, but one with no
        // program in its place comes back at once.
        settle_leftovers(&[dir.clone()], true);
        assert_eq!(std::fs::read(&c).unwrap(), b"old c");
        assert!(PathBuf::from(format!("{}.old", a.display())).exists());
        // After a finished update they are deleted.
        settle_leftovers(&[dir.clone()], false);
        assert!(find_aside(&[dir.clone()]).is_empty());
        assert_eq!(std::fs::read(&a).unwrap(), b"new a");
        assert_eq!(std::fs::read(&b).unwrap(), b"new b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_program_and_its_copy_in_deps_are_found_by_name() {
        let dir = folder("program-files");
        std::fs::create_dir_all(dir.join("deps")).unwrap();
        let suffix = std::env::consts::EXE_SUFFIX;
        for file in [
            format!("sb4_launcher-0123456789abcdef{suffix}"),
            format!("sb4_launcher-0123456789abcdef.d"),
            format!("sb4_launcher_extra-0123456789abcdef{suffix}"),
            format!("sb4_launcher-0123456789abcdef.pdb"),
        ] {
            std::fs::write(dir.join("deps").join(file), b"x").unwrap();
        }
        let files = program_files(&dir, "sb4-launcher");
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files[0].ends_with(format!("sb4-launcher{suffix}")));
        assert!(files[1].to_string_lossy().contains("sb4_launcher-0123456789abcdef"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_running_program_is_told_by_its_file_not_opening_for_writing() {
        let dir = folder("running");
        // A program of Windows' own, copied: `ping` runs for a few seconds.
        let ping = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("PING.EXE")).unwrap();
        let copy = dir.join("probe.exe");
        std::fs::copy(&ping, &copy).unwrap();
        assert!(!is_running(&copy));
        let mut child = std::process::Command::new(&copy).args(["-n", "6", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert!(is_running(&copy), "its file cannot be written over while it runs");
        // But it can be moved aside, and a new one put in its place.
        let moved = put_aside(&[copy.clone()], is_running).unwrap();
        assert_eq!(moved.len(), 1);
        std::fs::write(&copy, b"new").unwrap();
        assert!(!is_running(&copy));
        put_back(&moved);
        let _ = child.kill();
        let _ = child.wait();
        assert!(!is_running(&copy));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
