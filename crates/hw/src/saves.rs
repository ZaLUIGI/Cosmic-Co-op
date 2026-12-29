//! Backups of the game's save, made while playing.
//!
//! Before the game overwrites its save, the save as it was is copied into a folder of dated
//! backups (the launcher's `saves` folder beside the settings file, where its own backups are):
//! once per run of the game, when the game first saves, so each backup is the save as it stood
//! before a play session, and again when the last one of the run is over an hour old. The
//! newest few are kept. The launcher lists them with its own and restores any of them.
//!
//! Nothing here can fail a save: a backup that cannot be made is reported and left out.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What the names of these backups start with; the date and time follow, then `.bin`.
pub const PREFIX: &str = "playing-";
/// How many of them are kept.
pub const KEPT: usize = 10;
/// Within a run, the save is backed up again when the last backup is this old.
const AGAIN_AFTER: Duration = Duration::from_secs(3600);

pub struct SaveBackups {
    /// The folder the backups go in.
    dir: PathBuf,
    /// The save's path in the console's storage.
    guest_path: String,
    /// When this run last made one.
    last: Mutex<Option<Instant>>,
}

impl SaveBackups {
    pub fn new(dir: PathBuf, guest_path: &str) -> SaveBackups {
        SaveBackups { dir, guest_path: guest_path.to_string(), last: Mutex::new(None) }
    }

    /// Whether `guest_path` is the save these backups are of.
    pub fn covers(&self, guest_path: &str) -> bool {
        guest_path.trim_end_matches('/').eq_ignore_ascii_case(&self.guest_path)
    }

    /// The save is about to change from `old` to `new`: keeps `old`, if it is due.
    pub fn before_overwrite(&self, old: &[u8], new: &[u8]) {
        self.before_overwrite_at(old, new, Instant::now(), &stamp_now());
    }

    fn before_overwrite_at(&self, old: &[u8], new: &[u8], now: Instant, stamp: &str) {
        let mut last = self.last.lock().unwrap();
        // Nothing to keep of a save just created (nor, for the hour after, of what this run
        // makes of it), or of one written again as it is.
        if old.is_empty() {
            *last = Some(now);
            return;
        }
        if old == new {
            return;
        }
        if last.is_some_and(|at| now.saturating_duration_since(at) < AGAIN_AFTER) {
            return;
        }
        match self.write(old, stamp) {
            Ok(path) => {
                *last = Some(now);
                eprintln!("[save] the save as it was is kept as {}", path.display());
                prune(&self.dir, KEPT);
            }
            Err(e) => eprintln!("[save] no backup of the save could be made in {}: {e}", self.dir.display()),
        }
    }

    /// Writes `bytes` whole under a name of its own: beside, flushed, then renamed.
    fn write(&self, bytes: &[u8], stamp: &str) -> io::Result<PathBuf> {
        fs::create_dir_all(&self.dir)?;
        let mut path = self.dir.join(format!("{PREFIX}{stamp}.bin"));
        let mut again = 2;
        while path.exists() {
            path = self.dir.join(format!("{PREFIX}{stamp}-{again}.bin"));
            again += 1;
        }
        let beside = path.with_extension("bin.new");
        let written = (|| {
            let mut file = fs::File::create(&beside)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&beside, &path)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&beside);
        }
        written.map(|()| path)
    }
}

/// Whether `name` is one of these backups: the prefix, `YYYYMMDD-HHMMSS`, perhaps `-N`, `.bin`.
fn is_backup(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(PREFIX).and_then(|rest| rest.strip_suffix(".bin")) else { return false };
    if !rest.is_ascii() {
        return false;
    }
    let (stamp, again) = rest.split_at(rest.len().min(15));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    stamp.len() == 15
        && digits(&stamp[..8])
        && stamp.as_bytes()[8] == b'-'
        && digits(&stamp[9..])
        && (again.is_empty() || again.strip_prefix('-').is_some_and(digits))
}

/// Deletes the oldest of these backups in `dir` beyond `kept`; any other file is left alone.
fn prune(dir: &Path, kept: usize) {
    prune_oldest(dir, kept, is_backup);
}

/// Deletes the oldest files in `dir` whose names `ours` knows, beyond the newest `kept`. The
/// oldest by when they were written, not by the date in their names: a clock put back (the
/// end of summer time, a wrong date corrected) must not make the newest look the oldest.
/// Files written in the same moment go by their names (a second one of a second, `-2`, is
/// the longer).
pub(crate) fn prune_oldest(dir: &Path, kept: usize, ours: fn(&str) -> bool) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, usize, String)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let written = e.metadata().ok()?.modified().ok()?;
            ours(&name).then(|| (written, name.len(), name))
        })
        .collect();
    files.sort();
    let excess = files.len().saturating_sub(kept);
    for (_, _, name) in &files[..excess] {
        let _ = fs::remove_file(dir.join(name));
    }
}

/// The date and time now on the player's own clock, as the backups' names have it:
/// `YYYYMMDD-HHMMSS`, as the launcher writes its own.
fn stamp_now() -> String {
    let (year, month, day, hour, minute, second) = local_time();
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

/// The date and time on the player's own clock: year, month, day, hour, minute, second.
#[cfg(windows)]
pub(crate) fn local_time() -> (u32, u32, u32, u32, u32, u32) {
    /// `SYSTEMTIME`.
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut SystemTime);
    }
    let mut t = SystemTime::default();
    // SAFETY: the call fills the structure it is given, which is the size it expects.
    unsafe { GetLocalTime(&mut t) };
    (t.year.into(), t.month.into(), t.day.into(), t.hour.into(), t.minute.into(), t.second.into())
}

/// On Unix, the time `localtime_r` gives for the player's time zone.
#[cfg(unix)]
pub(crate) fn local_time() -> (u32, u32, u32, u32, u32, u32) {
    // SAFETY: `localtime_r` fills the structure it is given and keeps no pointer to it.
    let t = unsafe {
        let now = libc::time(core::ptr::null_mut());
        let mut local: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut local).is_null() {
            return utc_time();
        }
        local
    };
    ((t.tm_year + 1900) as u32, (t.tm_mon + 1) as u32, t.tm_mday as u32, t.tm_hour as u32, t.tm_min as u32, t.tm_sec as u32)
}

/// Elsewhere: the time in UTC.
#[cfg(not(any(windows, unix)))]
pub(crate) fn local_time() -> (u32, u32, u32, u32, u32, u32) {
    utc_time()
}

/// The time in UTC.
#[cfg(not(windows))]
fn utc_time() -> (u32, u32, u32, u32, u32, u32) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400) as u32);
    // Civil date from a day count, by Howard Hinnant's algorithm.
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as u32;
    (year, month, day, rest / 3600, rest % 3600 / 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVE: &str = "/title/00010000/53423445/data/GameData.bin";

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-hw-saves-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn the_first_save_of_a_run_keeps_the_save_as_it_was() {
        let dir = temp("first");
        let backups = SaveBackups::new(dir.clone(), SAVE);
        assert!(backups.covers(SAVE) && !backups.covers("/title/00010000/53423445/data/banner.bin"));
        let start = Instant::now();
        // A save being created has nothing before it; one written again as it is, nothing new.
        backups.before_overwrite_at(b"same", b"same", start, "20261214-101500");
        assert!(names(&dir).is_empty());
        backups.before_overwrite_at(b"before", b"after", start, "20261214-101500");
        assert_eq!(names(&dir), ["playing-20261214-101500.bin"]);
        assert_eq!(fs::read(dir.join("playing-20261214-101500.bin")).unwrap(), b"before");
        // The saves that follow in the same hour of the same run are not kept one by one,
        backups.before_overwrite_at(b"after", b"later", start + Duration::from_secs(1800), "20261214-104500");
        assert_eq!(names(&dir).len(), 1);
        // but an hour on, the save as it is then is.
        backups.before_overwrite_at(b"later", b"latest", start + Duration::from_secs(3601), "20261214-111501");
        assert_eq!(names(&dir), ["playing-20261214-101500.bin", "playing-20261214-111501.bin"]);
        assert_eq!(fs::read(dir.join("playing-20261214-111501.bin")).unwrap(), b"later");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_this_run_created_is_not_backed_up_at_its_next_save() {
        let dir = temp("created");
        let backups = SaveBackups::new(dir.clone(), SAVE);
        let start = Instant::now();
        // The game makes its save (nothing was there), then saves again a moment later.
        backups.before_overwrite_at(b"", b"new", start, "20261214-101500");
        backups.before_overwrite_at(b"new", b"newer", start + Duration::from_secs(5), "20261214-101505");
        assert!(names(&dir).is_empty());
        // An hour into the session there is something worth keeping.
        backups.before_overwrite_at(b"newer", b"newest", start + Duration::from_secs(3700), "20261214-111640");
        assert_eq!(names(&dir), ["playing-20261214-111640.bin"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_backup_of_the_same_second_gets_a_name_of_its_own() {
        let dir = temp("second");
        let now = Instant::now();
        SaveBackups::new(dir.clone(), SAVE).before_overwrite_at(b"one", b"x", now, "20261214-101500");
        SaveBackups::new(dir.clone(), SAVE).before_overwrite_at(b"two", b"x", now, "20261214-101500");
        assert_eq!(names(&dir), ["playing-20261214-101500-2.bin", "playing-20261214-101500.bin"]);
        assert_eq!(fs::read(dir.join("playing-20261214-101500.bin")).unwrap(), b"one");
        assert_eq!(fs::read(dir.join("playing-20261214-101500-2.bin")).unwrap(), b"two");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_newest_are_kept_and_other_files_are_left_alone() {
        let dir = temp("prune");
        fs::create_dir_all(&dir).unwrap();
        for (i, name) in ["automatic-20200101-000000.bin", "by-hand-20200101-000000.bin", "notes.txt", "playing-old.bin"].iter().enumerate() {
            fs::write(dir.join(name), [i as u8]).unwrap();
        }
        let now = Instant::now();
        let clock = std::time::SystemTime::now();
        // Each run of the game makes one: fourteen runs, a minute apart.
        for run in 0..14u8 {
            let stamp = format!("20261214-10{run:02}00");
            let backups = SaveBackups { dir: dir.clone(), guest_path: SAVE.into(), last: Mutex::new(None) };
            let path = backups.write(&[run], &stamp).unwrap();
            fs::File::options().write(true).open(&path).unwrap().set_modified(clock - Duration::from_secs(3600) + Duration::from_secs(60 * run as u64)).unwrap();
            prune(&dir, KEPT);
        }
        // A fifteenth, by a clock that has been put back a year meanwhile: by its name the
        // oldest of all, but the one just written, and kept.
        SaveBackups::new(dir.clone(), SAVE).before_overwrite_at(b"latest", b"x", now, "20251214-100000");
        let kept = names(&dir);
        let playing: Vec<&String> = kept.iter().filter(|n| is_backup(n)).collect();
        assert_eq!(playing.len(), KEPT);
        assert_eq!(playing[0], "playing-20251214-100000.bin", "the newest written stays, whatever its name says");
        assert_eq!(playing[1], "playing-20261214-100500.bin", "the five oldest are gone");
        assert_eq!(playing[KEPT - 1], "playing-20261214-101300.bin");
        for other in ["automatic-20200101-000000.bin", "by-hand-20200101-000000.bin", "notes.txt", "playing-old.bin"] {
            assert!(kept.iter().any(|n| n == other), "{other} was not touched");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_names_are_told_from_other_files() {
        for (name, is) in [
            ("playing-20261214-101500.bin", true),
            ("playing-20261214-101500-2.bin", true),
            ("playing-20261214-101500-x.bin", false),
            ("playing-20261214-1015.bin", false),
            ("playing-2026121x-101500.bin", false),
            ("playing-20261214-101500.bin.new", false),
            ("automatic-20261214-101500.bin", false),
            ("playing-.bin", false),
        ] {
            assert_eq!(is_backup(name), is, "{name}");
        }
        let stamp = stamp_now();
        assert!(is_backup(&format!("{PREFIX}{stamp}.bin")), "{stamp}");
    }

    #[test]
    fn a_folder_that_cannot_be_made_fails_no_save() {
        // A file where the folder should be.
        let blocked = temp("blocked");
        fs::write(&blocked, b"in the way").unwrap();
        let backups = SaveBackups::new(blocked.clone(), SAVE);
        backups.before_overwrite_at(b"before", b"after", Instant::now(), "20261214-101500");
        assert!(backups.last.lock().unwrap().is_none(), "tried again at the next save");
        let _ = fs::remove_file(&blocked);
    }
}
