//! The game's save: where the port keeps it, what is in it, and how the launcher imports, backs
//! up, restores, exports and deletes it.
//!
//! The port keeps the console's internal storage in a host folder (`nand`, found the way the game
//! program finds it) and the save is one file in it, `title/00010000/53423445/data/GameData.bin`,
//! exactly as it is on a Wii's or Dolphin's storage. It is 12,448 bytes of big-endian data: a
//! checksum, a version (3), the number of blocks (7), the size, then the blocks' names and
//! offsets: `user1`, `config1`, `user2`, `config2`, `user3`, `config3` and `sysconf`. Every block
//! starts with the byte 2 and the number of chunks it holds; a chunk is a four-letter tag, a
//! word, its own length (all of it) and its contents. A `userN` block is a file's progress; a
//! `configN` block is what the file select shows for it:
//!
//! - the chunk `CONF` has one byte, which is not zero once the file has been begun;
//! - the chunk `MISC` ends in the time of the last save, a 64-bit count of the console's timer
//!   ticks (60.75 million a second) since the first of January 2000;
//! - in `userN`, the chunk `GALA` holds a record for each galaxy: a hash, the record's length,
//!   the number of missions, two bytes and six bytes for each mission, whose last byte has its
//!   lowest bit set once that mission's Power Star is won. The file select counts those bits.
//!
//! The checksum is two 16-bit sums over everything after it, read as 16-bit words: the sum of the
//! words in its upper half, the sum of the inverted words in its lower half.
//!
//! Everything that reads or writes the save is here, apart from the screens. A file is only ever
//! written whole: beside the old one, flushed, read back, then renamed over it, so a failure
//! leaves the old save as it was. Whatever a change would replace is first copied to a backup in
//! the `saves` folder beside the settings file.

use crate::gamefiles::{Check, GameDir};
use crate::state::State;
use crate::ui::widgets::{self, Rows, TEXT};
use crate::ui::{Cx, color};
use crate::wiisave;
use egui::{self, Id, Rect, Ui, pos2, vec2};
use sb4_look::page::Popup;
pub use sb4_saves::format::{SAVE_SIZE, checksum};
use sb4_saves::format::{BLOCK_NAMES, FILE_COUNT, HEADER_SIZE, be32, chunk, chunks, count_stars};
use sb4_settings::Region as Version;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{SystemTime, UNIX_EPOCH};

/// The folder name of the title of Korea's version on the console (`SB4K`), which FaceShip does not
/// play yet but recognises a save of. The folders of the other versions are `Version::title_folder`.
const KOREA_TITLE: &str = "5342344b";
pub const SAVE_FILE: &str = "GameData.bin";
const BANNER_FILE: &str = "banner.bin";
/// Where the game keeps the pictures of its save's banner and icon: in `ObjectData`, and in Asia's
/// version in `LayoutData`.
pub const SAVE_ICON_ARCHIVES: [&str; 2] = ["ObjectData/SaveIconBanner.arc", "LayoutData/SaveIconBanner.arc"];
/// The picture file the game keeps beside its save, which it will not use a save without.
const BANNER_SIZE: usize = 0x72A0;
/// How many backups the launcher makes by itself are kept; the ones the player makes are all kept.
pub const AUTOMATIC_BACKUPS_KEPT: usize = 10;
/// The console's timer ticks in a second.
const TIMER_CLOCK: u64 = 60_750_000;
/// Seconds from 1 January 1970 to 1 January 2000.
const UNIX_TO_2000: i64 = 946_684_800;
/// Files larger than this are not read: a console's exported save is under a megabyte.
const READ_LIMIT: u64 = 1 << 20;
/// What the first bytes of a console's system settings file (`SYSCONF`) say.
const SYSCONF_MAGIC: &[u8] = b"SCv0";

// ---------------------------------------------------------------------------------------------
// Times
// ---------------------------------------------------------------------------------------------

/// A date and time, to the second, as the player's clock shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl Stamp {
    /// From seconds since 1 January 1970 (UTC).
    pub fn from_unix(secs: i64) -> Stamp {
        let days = secs.div_euclid(86_400);
        let rest = secs.rem_euclid(86_400) as u32;
        // Civil date from a day count, by Howard Hinnant's algorithm.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        Stamp { year, month, day, hour: rest / 3600, minute: rest % 3600 / 60, second: rest % 60 }
    }

    /// The console's clock: timer ticks since 1 January 2000.
    pub fn from_ticks(ticks: u64) -> Stamp {
        Stamp::from_unix(UNIX_TO_2000 + (ticks / TIMER_CLOCK) as i64)
    }

    /// The player's own clock now.
    pub fn now() -> Stamp {
        Stamp::of(SystemTime::now())
    }

    /// A moment on the player's own clock (with its time zone, where the system tells it).
    pub fn of(time: SystemTime) -> Stamp {
        let secs = match time.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        };
        local(Stamp::from_unix(secs))
    }

    /// `2026-12-13 21:30`, which reads the same in every country.
    pub fn short(&self) -> String {
        format!("{:04}-{:02}-{:02} {:02}:{:02}", self.year, self.month, self.day, self.hour, self.minute)
    }

    /// The part of a backup's file name that says when it was made.
    fn file_part(&self) -> String {
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}", self.year, self.month, self.day, self.hour, self.minute, self.second)
    }

    fn from_file_part(text: &str) -> Option<Stamp> {
        let (date, time) = text.split_once('-')?;
        if date.len() != 8 || time.len() != 6 || !text.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            return None;
        }
        let num = |s: &str| s.parse::<u32>().ok();
        Some(Stamp {
            year: date[..4].parse().ok()?,
            month: num(&date[4..6])?,
            day: num(&date[6..8])?,
            hour: num(&time[..2])?,
            minute: num(&time[2..4])?,
            second: num(&time[4..6])?,
        })
    }
}

/// `utc` on the player's clock, where the system can say how far that is from UTC; else as it is.
#[cfg(windows)]
fn local(utc: Stamp) -> Stamp {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
    let from = SYSTEMTIME {
        wYear: utc.year.clamp(1601, 30_000) as u16,
        wMonth: utc.month as u16,
        wDayOfWeek: 0,
        wDay: utc.day as u16,
        wHour: utc.hour as u16,
        wMinute: utc.minute as u16,
        wSecond: utc.second as u16,
        wMilliseconds: 0,
    };
    let mut to = from;
    // SAFETY: both pointers are to live SYSTEMTIMEs; a null zone means the current one.
    let ok = unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &from, &mut to) };
    if ok == 0 {
        return utc;
    }
    Stamp {
        year: i32::from(to.wYear),
        month: u32::from(to.wMonth),
        day: u32::from(to.wDay),
        hour: u32::from(to.wHour),
        minute: u32::from(to.wMinute),
        second: u32::from(to.wSecond),
    }
}

#[cfg(unix)]
fn local(utc: Stamp) -> Stamp {
    // SAFETY: `tm` is plain data that the calls fill in; the time zone is the process's own.
    unsafe {
        let mut from: libc::tm = std::mem::zeroed();
        from.tm_year = utc.year - 1900;
        from.tm_mon = utc.month as i32 - 1;
        from.tm_mday = utc.day as i32;
        from.tm_hour = utc.hour as i32;
        from.tm_min = utc.minute as i32;
        from.tm_sec = utc.second as i32;
        let seconds = libc::timegm(&mut from);
        let mut to: libc::tm = std::mem::zeroed();
        if seconds == -1 || libc::localtime_r(&seconds, &mut to).is_null() {
            return utc;
        }
        Stamp {
            year: to.tm_year + 1900,
            month: to.tm_mon as u32 + 1,
            day: to.tm_mday as u32,
            hour: to.tm_hour as u32,
            minute: to.tm_min as u32,
            second: to.tm_sec as u32,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What is in a save
// ---------------------------------------------------------------------------------------------

/// What a file of the save shows on the game's file select, as far as the bytes say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileSummary {
    /// The file has been begun.
    pub begun: bool,
    /// The Power Stars won; `None` when the save's records are not laid out as expected.
    pub stars: Option<u32>,
    /// When it was last saved, by the console's clock.
    pub saved: Option<Stamp>,
}

impl FileSummary {
    /// `empty`, or the stars and the date, as the page shows it.
    pub fn describe(&self) -> String {
        if !self.begun {
            return "empty".into();
        }
        let mut parts = vec![self.stars.map_or("begun".to_string(), stars_text)];
        parts.extend(self.saved.map(|t| t.short()));
        parts.join(", ")
    }
}

/// The three files of a save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub files: [FileSummary; FILE_COUNT],
}

impl Summary {
    pub fn stars(&self) -> u32 {
        self.files.iter().filter_map(|f| f.stars).sum()
    }

    /// `1: 3 stars, 2000-01-01 00:29   2: empty   3: empty`
    pub fn line(&self) -> String {
        self.files
            .iter()
            .enumerate()
            .map(|(i, f)| format!("{}: {}", i + 1, f.describe()))
            .collect::<Vec<_>>()
            .join("   ")
    }
}

pub fn stars_text(n: u32) -> String {
    if n == 1 { "1 star".into() } else { format!("{n} stars") }
}

/// Why bytes are not a save the game can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    Empty,
    /// A console's exported `data.bin`, locked with the console's keys, and no key file chosen.
    Encrypted,
    /// The chosen key file does not open this `data.bin`.
    WrongKey,
    /// The chosen key file cannot be used; the words say why.
    KeyFile(String),
    /// The save's picture file, not the save.
    Banner,
    /// A zip file with something in it, which the launcher does not open.
    Archive,
    /// The console's system settings file (`SYSCONF`), not the save.
    Settings,
    TooShort(usize),
    TooLong(usize),
    NotASave,
    BadChecksum,
    Damaged(&'static str),
}

impl Problem {
    /// Plain words for a message window.
    pub fn lines(&self) -> Vec<String> {
        let size = format!("{}", SAVE_SIZE);
        match self {
            Problem::Empty => vec!["The file is empty.".into()],
            Problem::Encrypted => vec![
                "This is a save exported from a Wii (a data.bin file). It is locked with".into(),
                "the console's own keys, which the launcher does not carry: it opens the file".into(),
                "with a key file of yours (Save Options, Save Key File), then choose it again.".into(),
                "Or import it into Dolphin first (Tools, Import Wii Save), then choose the".into(),
                "GameData.bin that Dolphin keeps, or Dolphin's save folder.".into(),
            ],
            Problem::WrongKey => vec![
                "The save key file you chose does not open this save (a data.bin file).".into(),
                "Choose another one in Save Options, Save Key File.".into(),
            ],
            Problem::KeyFile(why) => vec![why.clone(), "Choose another one in Save Options, Save Key File.".into()],
            Problem::Banner => vec![
                "This is the save's picture file (banner.bin), not the save.".into(),
                format!("The save itself is called {SAVE_FILE}."),
            ],
            Problem::Archive => vec![
                "This is a zip file, which the launcher does not open.".into(),
                format!("Take {SAVE_FILE} out of it first, then choose that file."),
            ],
            Problem::Settings => vec![
                "This is the console's settings file (SYSCONF), not the save.".into(),
                format!("The save itself is called {SAVE_FILE}."),
            ],
            Problem::TooShort(n) => vec![
                format!("The file is only {n} bytes long; a save is {size} bytes."),
                "It was cut short or damaged.".into(),
            ],
            Problem::TooLong(n) => vec![
                format!("The file is {n} bytes long; a save is {size} bytes."),
                "It is not a save of this game.".into(),
            ],
            Problem::NotASave => vec!["This does not look like a save of this game.".into()],
            Problem::BadChecksum => vec![
                "The save is damaged: its check number does not match what is in it.".into(),
                "The game would not accept it.".into(),
            ],
            Problem::Damaged(what) => vec![format!("The save is damaged: {what}."), "The game would not accept it.".into()],
        }
    }

    /// One line, for the page.
    pub fn short(&self) -> String {
        match self {
            Problem::Empty => "The save file is empty".into(),
            Problem::Encrypted => "This is a console's locked data.bin".into(),
            Problem::WrongKey => "The save key file does not open this data.bin".into(),
            Problem::KeyFile(_) => "The save key file cannot be used".into(),
            Problem::Banner => "This is the picture file, not the save".into(),
            Problem::Archive => "This is a zip file".into(),
            Problem::Settings => "This is the console's settings file, not the save".into(),
            Problem::TooShort(_) => "The save file is cut short".to_string(),
            Problem::TooLong(_) => "The save file is the wrong size".to_string(),
            Problem::NotASave => "This is not a save of this game".into(),
            Problem::BadChecksum => "The save is damaged: its check number is wrong".into(),
            Problem::Damaged(what) => format!("The save is damaged: {what}"),
        }
    }
}

/// What a file that is clearly another thing, not a damaged save, is, from how it starts.
fn foreign(bytes: &[u8]) -> Option<Problem> {
    if wiisave::is_archive(bytes) {
        Some(Problem::Encrypted)
    } else if bytes.starts_with(b"WIBN") {
        Some(Problem::Banner)
    } else if bytes.starts_with(b"PK\x03\x04") {
        Some(Problem::Archive)
    } else if bytes.starts_with(SYSCONF_MAGIC) {
        Some(Problem::Settings)
    } else {
        None
    }
}

/// Checks `bytes` as a save the way the game does (size, header, check number, block layout) and
/// says what each of its three files holds.
pub fn parse(bytes: &[u8]) -> Result<Summary, Problem> {
    if bytes.is_empty() {
        return Err(Problem::Empty);
    }
    if let Some(problem) = foreign(bytes) {
        return Err(problem);
    }
    if bytes.len() < SAVE_SIZE {
        return Err(Problem::TooShort(bytes.len()));
    }
    if bytes.len() > SAVE_SIZE {
        return Err(Problem::TooLong(bytes.len()));
    }
    let word = |at| be32(bytes, at).unwrap_or(0);
    if word(4) != 3 || word(8) != BLOCK_NAMES.len() as u32 || word(12) as usize != SAVE_SIZE {
        return Err(Problem::NotASave);
    }
    let mut offsets = [0usize; 8];
    for (i, name) in BLOCK_NAMES.iter().enumerate() {
        let entry = 16 + 16 * i;
        let stored = &bytes[entry..entry + 12];
        let end = stored.iter().position(|b| *b == 0).unwrap_or(12);
        if &stored[..end] != name.as_bytes() {
            return Err(Problem::NotASave);
        }
        offsets[i] = word(entry + 12) as usize;
    }
    offsets[7] = SAVE_SIZE;
    if offsets[0] < HEADER_SIZE || offsets.windows(2).any(|w| w[0] >= w[1]) {
        return Err(Problem::Damaged("its blocks are not laid out as the game writes them"));
    }
    if word(0) != checksum(bytes) {
        return Err(Problem::BadChecksum);
    }
    let block = |i: usize| &bytes[offsets[i]..offsets[i + 1]];
    let mut files = [FileSummary { begun: false, stars: None, saved: None }; FILE_COUNT];
    for (n, file) in files.iter_mut().enumerate() {
        let config = chunks(block(1 + 2 * n)).ok_or(Problem::Damaged("a file's settings block is broken"))?;
        let user = chunks(block(2 * n)).ok_or(Problem::Damaged("a file's progress block is broken"))?;
        let conf = chunk(&config, b"CONF").ok_or(Problem::Damaged("a file's settings block is missing a part"))?;
        file.begun = conf.get(12).is_some_and(|b| *b != 0);
        if !file.begun {
            continue;
        }
        file.stars = chunk(&user, b"GALA").and_then(count_stars);
        file.saved = chunk(&config, b"MISC")
            .and_then(|misc| misc.get(12..20))
            .map(|t| u64::from_be_bytes(t.try_into().unwrap_or_default()))
            .filter(|t| *t != 0)
            .map(Stamp::from_ticks);
    }
    Ok(Summary { files })
}

// ---------------------------------------------------------------------------------------------
// Where the save is
// ---------------------------------------------------------------------------------------------

/// The console's storage and the folder of backups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub nand: PathBuf,
    /// The folder of the backups of this version's save (`Version::backups_in`).
    pub backups: PathBuf,
    /// The version of the game whose save this is: the storage keeps each in its own title folder.
    pub version: Version,
}

impl Place {
    pub fn data_dir(&self) -> PathBuf {
        self.nand.join("title").join("00010000").join(self.version.title_folder()).join("data")
    }

    pub fn save_file(&self) -> PathBuf {
        self.data_dir().join(SAVE_FILE)
    }

    fn banner_file(&self) -> PathBuf {
        self.data_dir().join(BANNER_FILE)
    }

    fn content_dir(&self) -> PathBuf {
        self.nand.join("title").join("00010000").join(self.version.title_folder()).join("content")
    }
}

/// The console's storage as the game program finds it: for a program in an app bundle the
/// `nand` folder of the settings (nothing is kept inside the signed bundle), in a checkout (the
/// program being in `game/target/<profile>`) `game/nand`, else `nand` beside the program.
pub fn find_nand(game_exe: &Path) -> PathBuf {
    if cfg!(target_os = "macos") && sb4_settings::app_bundle(game_exe).is_some() {
        return sb4_settings::Settings::bundle_nand_dir();
    }
    let beside = game_exe.parent();
    let checkout = beside.and_then(Path::parent).and_then(Path::parent);
    if let Some(game) = checkout
        && game.join("app").is_dir()
        && game.join("Cargo.toml").is_file()
    {
        return game.join("nand");
    }
    beside.unwrap_or(Path::new(".")).join("nand")
}

/// Where the launcher keeps backups: `saves` beside the settings file.
pub fn backups_beside(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name("saves")
}

/// What the save in a place is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Present {
    /// There is none (never played, or deleted).
    Missing,
    Valid(Summary),
    Damaged(Problem),
    Unreadable(String),
}

pub fn read_present(place: &Place) -> Present {
    match read_whole(&place.save_file()) {
        Ok(None) => Present::Missing,
        Ok(Some(bytes)) => match parse(&bytes) {
            Ok(summary) => Present::Valid(summary),
            Err(problem) => Present::Damaged(problem),
        },
        Err(e) => Present::Unreadable(e.to_string()),
    }
}

/// A file's bytes, or `None` when there is no such file.
fn read_whole(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Takes the read-only mark off a file that is about to be replaced. Windows refuses to rename over
/// a marked file (deleting one is allowed), and one comes from a card or an archive marked so; the
/// player has asked for the change, and what is there is backed up first.
fn allow_replacing(path: &Path) {
    if let Ok(meta) = fs::metadata(path)
        && meta.permissions().readonly()
    {
        let mut permissions = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
}

/// Writes `bytes` as the file `path` whole or not at all: beside it, flushed, read back, then
/// renamed over it. Where `path` is a link of the player's (to a synced folder, say) the file it
/// leads to is the one written, as the game does, and the link stays.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let link = fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    let target = link.then(|| fs::canonicalize(path).ok()).flatten();
    let path = target.as_deref().unwrap_or(path);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let beside = path.with_file_name(name);
    let written = (|| {
        let mut file = fs::File::create(&beside)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        if fs::read(&beside)? != bytes {
            return Err(io::Error::other("what was written does not read back the same"));
        }
        allow_replacing(path);
        fs::rename(&beside, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&beside);
    }
    written
}

// ---------------------------------------------------------------------------------------------
// Backups
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupKind {
    /// Made by the player.
    ByHand,
    /// Made by the launcher before it changed the save.
    Automatic,
    /// Made by the game before it saved for the first time in a play session (and hourly in
    /// a long one): the save as it was before. The game keeps the newest few itself
    /// (`crates/hw/src/saves.rs`).
    Playing,
}

impl BackupKind {
    const ALL: [BackupKind; 3] = [BackupKind::ByHand, BackupKind::Automatic, BackupKind::Playing];

    fn prefix(self) -> &'static str {
        match self {
            BackupKind::ByHand => "by-hand-",
            BackupKind::Automatic => "automatic-",
            BackupKind::Playing => "playing-",
        }
    }

    fn label(self) -> &'static str {
        match self {
            BackupKind::ByHand => "by hand",
            BackupKind::Automatic => "automatic",
            BackupKind::Playing => "before playing",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Backup {
    pub path: PathBuf,
    pub kind: BackupKind,
    pub stamp: Stamp,
    /// What it holds, or why it cannot be used.
    pub summary: Result<Summary, Problem>,
}

impl Backup {
    /// A line for a list: when, how, and the stars.
    pub fn line(&self) -> String {
        let what = match &self.summary {
            Ok(s) => stars_text(s.stars()),
            Err(_) => "damaged".into(),
        };
        format!("{}   {}   {}", self.stamp.short(), self.kind.label(), what)
    }
}

fn parse_backup_name(name: &str) -> Option<(BackupKind, Stamp)> {
    let stem = name.strip_suffix(".bin")?;
    BackupKind::ALL.into_iter().find_map(|kind| {
        let rest = stem.strip_prefix(kind.prefix())?;
        // A second backup in the same second has "-2" and so on after the time.
        let rest = rest.get(..15)?;
        Some((kind, Stamp::from_file_part(rest)?))
    })
}

/// The backups in the folder, newest first. Files that are not backups are left out (and never
/// touched).
pub fn list_backups(place: &Place) -> Vec<Backup> {
    let Ok(entries) = fs::read_dir(&place.backups) else {
        return Vec::new();
    };
    let mut found: Vec<Backup> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let (kind, stamp) = parse_backup_name(&name)?;
            let path = entry.path();
            let summary = match read_whole(&path) {
                Ok(Some(bytes)) => parse(&bytes),
                Ok(None) => return None,
                Err(_) => Err(Problem::Damaged("it cannot be read")),
            };
            Some(Backup { path, kind, stamp, summary })
        })
        .collect();
    found.sort_by(|a, b| (b.stamp, &b.path).cmp(&(a.stamp, &a.path)));
    found
}

/// How many backups there are, and how many of them were made by hand, without reading them.
pub fn count_backups(place: &Place) -> (usize, usize) {
    let names = fs::read_dir(&place.backups)
        .map(|entries| entries.flatten().filter_map(|e| parse_backup_name(&e.file_name().to_string_lossy())).collect::<Vec<_>>())
        .unwrap_or_default();
    (names.len(), names.iter().filter(|(kind, _)| *kind == BackupKind::ByHand).count())
}

/// Writes `bytes` into the backups folder under a name that says how and when, and returns it.
fn make_backup(place: &Place, kind: BackupKind, now: Stamp, bytes: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(&place.backups)?;
    let mut path = place.backups.join(format!("{}{}.bin", kind.prefix(), now.file_part()));
    let mut again = 2;
    while path.exists() {
        path = place.backups.join(format!("{}{}-{again}.bin", kind.prefix(), now.file_part()));
        again += 1;
    }
    write_whole(&path, bytes)?;
    Ok(path)
}

/// The line under the save's files saying how many backups there are. The game keeps its own
/// last ten "before playing" backups (`sb4_hw::saves`) as the launcher keeps its automatic ones.
fn backup_summary(all: usize, by_hand: usize) -> String {
    let kept = format!("The launcher and the game each keep their own last {AUTOMATIC_BACKUPS_KEPT}.");
    match (all, by_hand) {
        (0, _) => "No backups yet.".to_string(),
        (1, 1) => "1 backup, made by hand.".to_string(),
        (1, _) => format!("1 backup. {kept}"),
        (n, 0) => format!("{n} backups. {kept}"),
        (n, by_hand) => format!("{n} backups, {by_hand} made by hand. {kept}"),
    }
}

/// Deletes the oldest automatic backups beyond the number kept; the player's own stay.
fn prune_backups(place: &Place) {
    let automatic = list_backups(place).into_iter().filter(|b| b.kind == BackupKind::Automatic);
    for old in automatic.skip(AUTOMATIC_BACKUPS_KEPT) {
        let _ = fs::remove_file(old.path);
    }
}

// ---------------------------------------------------------------------------------------------
// Changing the save
// ---------------------------------------------------------------------------------------------

/// What a change did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Done {
    /// The backup made of the save that was there, if there was one.
    pub backup: Option<PathBuf>,
}

/// The picture file (banner.bin) found beside a save, if it is one.
pub fn banner_beside(save_file: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(save_file.with_file_name(BANNER_FILE)).ok()?;
    (bytes.len() == BANNER_SIZE && bytes.starts_with(b"WIBN")).then_some(bytes)
}

/// The game's picture file for its saves, made from the player's own game files the way the game
/// makes it: its two lines of title from the system messages, the banner picture and the icon
/// of the save, which are stored in the format the file wants.
pub fn compose_banner(game: &GameDir) -> Option<Vec<u8>> {
    let text = |s: &str| {
        let mut bytes: Vec<u8> = s.encode_utf16().take(32).flat_map(u16::to_be_bytes).collect();
        bytes.resize(64, 0);
        bytes
    };
    let language = crate::assets::languages(game).into_iter().next()?;
    let messages = crate::assets::open_archive(game, &format!("LocalizeData/{language}/MessageData/SystemMessage.arc"))?;
    let messages = crate::formats::msbt::decode(messages.bytes(messages.find_suffix("Banner.msbt")?))?;
    let pictures = SAVE_ICON_ARCHIVES.iter().find_map(|archive| crate::assets::open_archive(game, archive))?;
    let banner = pictures.bytes(pictures.find_suffix("SaveBanner.bti")?).get(0x20..0x20 + 0x6000)?;
    let icon = pictures.bytes(pictures.find_suffix("SaveIcon00.bti")?).get(0x20..0x20 + 0x1200)?;
    let mut out = b"WIBN".to_vec();
    out.extend([0, 0, 0, 0, 0, 3]);
    out.resize(0x20, 0);
    out.extend(text(crate::formats::msbt::find(&messages, "TITLE_MAIN")?));
    out.extend(text(crate::formats::msbt::find(&messages, "TITLE_SUB")?));
    out.extend(banner);
    out.extend(icon);
    (out.len() == BANNER_SIZE).then_some(out)
}

/// The picture file a save needs beside it, when the place has none: the one the save came with
/// (inside a console's `data.bin`), else the one beside the save being imported, else one made
/// from the player's game files.
pub fn banner_for(place: &Place, carried: Option<Vec<u8>>, source: Option<&Path>, game: Option<&GameDir>) -> Option<Vec<u8>> {
    if place.banner_file().exists() {
        return None;
    }
    carried
        .filter(|b| b.len() == BANNER_SIZE && b.starts_with(b"WIBN"))
        .or_else(|| source.and_then(banner_beside))
        .or_else(|| compose_banner(game?))
}

/// Puts `new` in as the save, or takes the save away when `None`. The save that was there is
/// copied to an automatic backup first; if that cannot be done nothing is changed. A save
/// needs the picture file beside it: `banner` is written when there is none (and is needed then).
fn replace_save(place: &Place, new: Option<&[u8]>, banner: Option<&[u8]>, now: Stamp) -> Result<Done, String> {
    let save = place.save_file();
    let backup = match read_whole(&save) {
        Ok(Some(old)) => Some(make_backup(place, BackupKind::Automatic, now, &old).map_err(|e| {
            format!("A backup of your save could not be made first ({e}). Your save was not changed.")
        })?),
        Ok(None) => None,
        Err(e) => return Err(format!("Your save could not be read to back it up ({e}). It was not changed.")),
    };
    let untouched = |e: io::Error| format!("{e}. Your save was not changed.");
    match new {
        Some(bytes) => {
            fs::create_dir_all(place.data_dir()).map_err(untouched)?;
            // The folders the game expects for its title.
            let _ = fs::create_dir_all(place.content_dir());
            let mut wrote_banner = false;
            if !place.banner_file().exists() {
                let banner = banner.ok_or("The picture file the game keeps beside its save could not be made. Your save was not changed.")?;
                write_whole(&place.banner_file(), banner).map_err(untouched)?;
                wrote_banner = true;
            }
            if let Err(e) = write_whole(&save, bytes) {
                // A picture file with no save is a state the game never leaves behind.
                if wrote_banner {
                    let _ = fs::remove_file(place.banner_file());
                }
                return Err(untouched(e));
            }
        }
        None => {
            fs::remove_file(&save).map_err(untouched)?;
            let _ = fs::remove_file(place.banner_file());
        }
    }
    prune_backups(place);
    Ok(Done { backup })
}

/// Makes `bytes` (already checked with [`parse`]) the save.
pub fn import(place: &Place, bytes: &[u8], banner: Option<&[u8]>, now: Stamp) -> Result<Done, String> {
    parse(bytes).map_err(|p| p.lines().join(" "))?;
    replace_save(place, Some(bytes), banner, now)
}

/// Makes a backup the save; the save that was there is backed up first.
pub fn restore(place: &Place, backup: &Path, banner: Option<&[u8]>, now: Stamp) -> Result<Done, String> {
    let bytes = fs::read(backup).map_err(|e| format!("The backup could not be read ({e})."))?;
    parse(&bytes).map_err(|p| p.lines().join(" "))?;
    replace_save(place, Some(&bytes), banner, now)
}

/// Removes the save, after backing it up.
pub fn delete(place: &Place, now: Stamp) -> Result<Done, String> {
    if !place.save_file().exists() {
        return Err("There is no save to delete.".into());
    }
    replace_save(place, None, None, now)
}

/// Copies the save into a backup made by hand.
pub fn back_up(place: &Place, now: Stamp) -> Result<PathBuf, String> {
    match read_whole(&place.save_file()) {
        Ok(Some(bytes)) => make_backup(place, BackupKind::ByHand, now, &bytes).map_err(|e| format!("The backup could not be made ({e}).")),
        Ok(None) => Err("There is no save to back up yet.".into()),
        Err(e) => Err(format!("Your save could not be read ({e}).")),
    }
}

/// Copies the save to `dest`. Where the file is to be called as the game calls it, as it must be
/// to be put in a Dolphin's storage, the picture file the game wants beside its save goes
/// beside it too, unless there is one there already.
pub fn export(place: &Place, dest: &Path) -> Result<(), String> {
    match read_whole(&place.save_file()) {
        Ok(Some(bytes)) => write_whole(dest, &bytes).map_err(|e| format!("The save could not be written there ({e})."))?,
        Ok(None) => return Err("There is no save to export yet.".into()),
        Err(e) => return Err(format!("Your save could not be read ({e}).")),
    }
    if dest.file_name().is_some_and(|name| name == SAVE_FILE) {
        let beside = dest.with_file_name(BANNER_FILE);
        if !beside.exists()
            && let Some(banner) = banner_beside(&place.save_file())
        {
            // Nothing depends on it: a failure here leaves the exported save as it is.
            let _ = write_whole(&beside, &banner);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Finding a save to import
// ---------------------------------------------------------------------------------------------

/// Which game a save is from, where the folder it was found in says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    NorthAmerica,
    Europe,
    Japan,
    Asia,
    Korea,
    Unknown,
}

impl Region {
    /// The version of the game that is this, where FaceShip plays it.
    pub fn version(self) -> Option<Version> {
        match self {
            Region::NorthAmerica => Some(Version::NorthAmerica),
            Region::Europe => Some(Version::Europe),
            Region::Japan => Some(Version::Japan),
            Region::Asia => Some(Version::Asia),
            Region::Korea | Region::Unknown => None,
        }
    }
}

impl From<Version> for Region {
    fn from(version: Version) -> Region {
        match version {
            Version::NorthAmerica => Region::NorthAmerica,
            Version::Europe => Region::Europe,
            Version::Japan => Region::Japan,
            Version::Asia => Region::Asia,
        }
    }
}

pub fn region_of(path: &Path) -> Region {
    for part in path.components() {
        let part = part.as_os_str().to_string_lossy();
        if let Some(version) = Version::ALL.into_iter().find(|v| part.eq_ignore_ascii_case(v.title_folder())) {
            return version.into();
        }
        if part.eq_ignore_ascii_case(KOREA_TITLE) {
            return Region::Korea;
        }
    }
    Region::Unknown
}

/// A save read for importing.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub file: PathBuf,
    pub bytes: Vec<u8>,
    pub summary: Summary,
    pub region: Region,
    /// The save's picture file, when the file it came from carried one inside (a console's
    /// `data.bin` does).
    pub picture: Option<Vec<u8>>,
}

/// The game's title as a console names its folder on a memory card or in a save archive: four
/// letters, for each region.
const CARD_NAMES: [&str; 5] = ["SB4E", "SB4P", "SB4J", "SB4W", "SB4K"];

/// The places a folder may keep the console's storage: itself, the `Wii` folder of a Dolphin
/// user folder, the port's own `nand`, and the same inside the `User` folder of a Dolphin that
/// is kept beside its program (portable).
fn storage_bases(root: &Path) -> Vec<PathBuf> {
    let user = root.join("User");
    vec![root.to_path_buf(), root.join("Wii"), root.join("nand"), user.join("Wii"), user]
}

/// Where a save would be under a Wii-style storage folder.
fn save_paths_under(root: &Path) -> Vec<PathBuf> {
    // The folder of a title is named in lower case by a console and by Dolphin; some tools write it in
    // capitals, which a system that tells them apart (Linux) does not find as the other.
    let ids: Vec<String> = Version::ALL.iter().map(|v| v.title_folder()).chain([KOREA_TITLE]).flat_map(|id| [id.to_string(), id.to_ascii_uppercase()]).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let mut found = vec![root.join(SAVE_FILE), root.join("data").join(SAVE_FILE)];
    for id in &ids {
        for base in storage_bases(root) {
            // From the storage's top, from `title`, or from the folder of title 0001 0000.
            for lead in [&["title", "00010000"][..], &["00010000"], &[]] {
                let mut path = base.clone();
                path.extend(lead);
                found.push(path.join(id).join("data").join(SAVE_FILE));
            }
        }
    }
    found
}

/// Where a console's exported save (`data.bin`) would be: in the folder itself, or where a
/// memory card keeps it (`private/wii/title/SB4E`).
fn locked_paths_under(root: &Path) -> Vec<PathBuf> {
    let mut found = vec![root.join("data.bin")];
    for name in CARD_NAMES {
        for lead in [&[][..], &["title"], &["wii", "title"], &["private", "wii", "title"]] {
            let mut path = root.to_path_buf();
            path.extend(lead);
            found.push(path.join(name).join("data.bin"));
        }
    }
    found
}

/// The save in a folder, where the places a console or Dolphin keeps it say: a plain one first,
/// then a console's locked one.
fn save_in_folder(folder: &Path) -> Option<PathBuf> {
    save_paths_under(folder)
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| locked_paths_under(folder).into_iter().find(|p| p.is_file()))
}

/// How deep, and through how many folders, the search below a folder goes: a backup of a whole
/// Wii or memory card is a few folders down, and a disk is not to be walked.
const SEARCH_DEPTH: usize = 7;
const SEARCH_FOLDERS: usize = 3000;

/// The save nearest to the top of `top`, looking folder by folder (the nearest first, in name
/// order) when it is not in the places it is usually found.
fn save_below(top: &Path) -> Option<PathBuf> {
    // The names a save's place can begin with, in a folder: only one that holds any of them is
    // looked into for all the places there are, which is over a hundred files to ask for.
    let here = Path::new("");
    let leads: Vec<std::ffi::OsString> = save_paths_under(here).iter().chain(&locked_paths_under(here)).filter_map(|p| p.components().next()).map(|lead| lead.as_os_str().to_ascii_lowercase()).collect();
    // Whether `folder` holds one, and the folders in it.
    let look = |folder: &Path| {
        let (mut may, mut folders) = (false, Vec::new());
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            may = may || leads.contains(&entry.file_name().to_ascii_lowercase());
            // (A link is asked for what it leads to.)
            if entry.file_type().is_ok_and(|kind| kind.is_dir() || kind.is_symlink() && entry.path().is_dir()) {
                folders.push(entry.path());
            }
        }
        folders.sort();
        (may, folders)
    };
    let mut level = look(top).1;
    let mut seen = 0;
    for _ in 0..SEARCH_DEPTH {
        let mut next = Vec::new();
        for sub in level {
            seen += 1;
            if seen > SEARCH_FOLDERS {
                return None;
            }
            let (may, folders) = look(&sub);
            if may && let Some(found) = save_in_folder(&sub) {
                return Some(found);
            }
            next.extend(folders);
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    None
}

/// The file to read for what the player picked: the file itself, or the save in the folder (in
/// the usual places, else anywhere below it).
pub fn find_save_in(picked: &Path) -> Result<PathBuf, Vec<String>> {
    if picked.is_file() {
        return Ok(picked.to_path_buf());
    }
    if let Some(found) = save_in_folder(picked).or_else(|| save_below(picked)) {
        return Ok(found);
    }
    Err(vec![
        "No save was found there.".into(),
        format!("Choose the {SAVE_FILE} file itself, or a folder that holds it."),
    ])
}

/// Why a file could not be read, in words for the player.
fn why_unread(e: &io::Error) -> String {
    // Windows' "in use by another process" and "another process has locked a part of it".
    if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) {
        return "Another program has the file open (Dolphin does while it plays a game). Close it there, then try again.".into();
    }
    format!("The file could not be read ({e}).")
}

/// The words for an archive that would not open.
fn failure_problem(failure: wiisave::Failure) -> Problem {
    match failure {
        wiisave::Failure::WrongKey => Problem::WrongKey,
        wiisave::Failure::OtherGame => Problem::NotASave,
        wiisave::Failure::NoSave => Problem::Damaged("the archive holds no GameData.bin"),
        wiisave::Failure::Damaged(what) => Problem::Damaged(what),
    }
}

/// Which game a console's save is for, from the four letters of its title.
fn region_of_title(title: &[u8; 4]) -> Region {
    match title[3] {
        b'E' => Region::NorthAmerica,
        b'P' => Region::Europe,
        b'J' => Region::Japan,
        b'W' => Region::Asia,
        b'K' => Region::Korea,
        _ => Region::Unknown,
    }
}

/// Reads a save to import and checks it, without a key: a console's locked `data.bin` is only
/// recognised.
pub fn open_candidate(picked: &Path) -> Result<Candidate, Vec<String>> {
    open_candidate_with(picked, None)
}

/// Reads a save to import and checks it; a console's locked `data.bin` is opened with `key`.
pub fn open_candidate_with(picked: &Path, key: Option<&wiisave::Key>) -> Result<Candidate, Vec<String>> {
    let file = find_save_in(picked)?;
    let unread = |e: io::Error| vec![why_unread(&e)];
    let size = fs::metadata(&file).map_err(unread)?.len();
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut io::Read::take(fs::File::open(&file).map_err(unread)?, READ_LIMIT), &mut bytes).map_err(unread)?;
    if size > READ_LIMIT {
        // Far too big to be a save: only say what it looks like.
        return Err(foreign(&bytes).unwrap_or(Problem::TooLong(size as usize)).lines());
    }
    if wiisave::is_archive(&bytes) {
        let key = key.ok_or_else(|| Problem::Encrypted.lines())?;
        let opened = wiisave::open(&bytes, key).map_err(|f| failure_problem(f).lines())?;
        let summary = parse(&opened.save).map_err(|p| p.lines())?;
        let region = region_of_title(&opened.title);
        return Ok(Candidate { file, bytes: opened.save, summary, region, picture: opened.picture });
    }
    let summary = parse(&bytes).map_err(|p| p.lines())?;
    let region = region_of(&file);
    Ok(Candidate { file, bytes, summary, region, picture: None })
}

/// The places the player's Dolphin keeps its files, where they exist: the folder it is told to
/// (in the registry, as the system's settings dialog of Dolphin writes it), the system's
/// Documents folder, wherever it has been moved to (OneDrive does), and `%APPDATA%`.
fn dolphin_roots() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut roots = Vec::new();
    #[cfg(windows)]
    {
        roots.extend(windows_folders::dolphin_configured());
        roots.extend(windows_folders::documents().map(|d| d.join("Dolphin Emulator")));
    }
    if let Some(appdata) = var("APPDATA") {
        roots.push(appdata.join("Dolphin Emulator"));
    }
    if let Some(home) = var("USERPROFILE").or_else(|| var("HOME")) {
        roots.push(home.join("Documents").join("Dolphin Emulator"));
        roots.push(home.join(".local").join("share").join("dolphin-emu"));
        roots.push(home.join(".dolphin-emu"));
        roots.push(home.join("Library").join("Application Support").join("Dolphin"));
    }
    if let Some(data) = var("XDG_DATA_HOME") {
        roots.push(data.join("dolphin-emu"));
    }
    // Linux: the Flatpak's own.
    if let Some(home) = var("HOME") {
        roots.push(home.join(FLATPAK).join("data").join("dolphin-emu"));
    }
    let mut seen = Vec::new();
    roots.retain(|root| root.is_dir() && !seen.contains(root) && { seen.push(root.clone()); true });
    roots
}

/// What a Flatpak of Dolphin's keeps, in the home folder.
const FLATPAK: &str = ".var/app/org.DolphinEmu.dolphin-emu";

/// Where the Dolphin whose user folder is `root` keeps its settings: in it, or, on Linux where the
/// user folder is the system's place for data (or the Flatpak's), in the place for settings
/// (`config`, else `.config` in `home`).
fn dolphin_config(root: &Path, home: Option<&Path>, config: Option<&Path>) -> PathBuf {
    let own = root.join("Config");
    let Some(home) = home.filter(|_| !own.is_dir() && root.ends_with("dolphin-emu")) else { return own };
    let place = match root.starts_with(home.join(FLATPAK)) {
        true => home.join(FLATPAK).join("config"),
        false => config.map_or_else(|| home.join(".config"), Path::to_path_buf),
    };
    place.join("dolphin-emu")
}

/// Where a Dolphin user folder keeps its Wii storage: the folder its settings name
/// (`NANDRootPath` in its `Dolphin.ini`), then `Wii` in it.
fn dolphin_storages(root: &Path) -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let config = dolphin_config(root, var("HOME").as_deref(), var("XDG_CONFIG_HOME").as_deref());
    let named = fs::read_to_string(config.join("Dolphin.ini")).ok().and_then(|ini| {
        ini.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            (key.trim().eq_ignore_ascii_case("NANDRootPath") && !value.is_empty()).then(|| PathBuf::from(value))
        })
    });
    named.into_iter().chain(std::iter::once(root.join("Wii"))).collect()
}

/// The save of the version in the first of these Dolphin user folders that has one.
pub fn dolphin_save_in(roots: &[PathBuf], version: Version) -> Option<PathBuf> {
    roots
        .iter()
        .flat_map(|root| dolphin_storages(root))
        .map(|storage| storage.join("title").join("00010000").join(version.title_folder()).join("data").join(SAVE_FILE))
        .find(|p| p.is_file())
}

/// Folders the system knows by number, which can have been moved from where they are by default.
#[cfg(windows)]
mod windows_folders {
    use std::path::PathBuf;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};

    /// The user's Documents folder where it really is.
    pub fn documents() -> Option<PathBuf> {
        // SAFETY: the call gives a string it allocates, copied and freed here.
        unsafe {
            let mut text: *mut u16 = std::ptr::null_mut();
            if SHGetKnownFolderPath(&FOLDERID_Documents, 0, std::ptr::null_mut(), &mut text) != 0 || text.is_null() {
                return None;
            }
            let len = (0..).take_while(|i| *text.add(*i) != 0).count();
            let path = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            CoTaskMemFree(text.cast());
            Some(PathBuf::from(path))
        }
    }

    /// The folder Dolphin keeps its files in when it was told to keep them elsewhere
    /// (`HKEY_CURRENT_USER\Software\Dolphin Emulator`, `UserConfigPath`).
    pub fn dolphin_configured() -> Option<PathBuf> {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
        let key: Vec<u16> = "Software\\Dolphin Emulator\0".encode_utf16().collect();
        let name: Vec<u16> = "UserConfigPath\0".encode_utf16().collect();
        let mut text = vec![0u16; 1024];
        let mut bytes = (text.len() * 2) as u32;
        // SAFETY: the buffer and its size in bytes are the ones passed.
        let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), text.as_mut_ptr().cast(), &mut bytes) };
        if status != 0 {
            return None;
        }
        let len = text.iter().position(|c| *c == 0).unwrap_or(0);
        (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&text[..len])))
    }
}

// ---------------------------------------------------------------------------------------------
// The game running
// ---------------------------------------------------------------------------------------------

/// Whether a game program of this name is running on the machine, started by the launcher or
/// not.
#[cfg(windows)]
pub fn game_process_running(exe_name: &str) -> bool {
    !processes_named(exe_name).is_empty()
}

/// Whether `path` is the program file `exe`, or that file as an update has moved it aside
/// (`sb4-game.exe.old`): the program goes on running from there. (Names are told apart by
/// case only where the system does: not on Windows or macOS.)
fn is_program(path: &Path, exe: &Path) -> bool {
    let name = |path: &Path| {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        if cfg!(any(windows, target_os = "macos")) { name.to_ascii_lowercase() } else { name }
    };
    let rest = name(path).strip_prefix(&name(exe)).map(str::to_string);
    let aside = rest.is_some_and(|rest| rest.is_empty() || rest.strip_prefix(".old").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())));
    aside && path.parent() == exe.parent()
}

/// The process running this very program file, if there is one: a game left running by a launcher
/// that was closed, which a second one would share its save with.
#[cfg(windows)]
pub fn process_running(exe: &Path) -> Option<u32> {
    process_running_besides(exe, None)
}

/// The same, not counting the process `leaving` (a game that has told the launcher that it is to
/// be started again, and is being ended by the system meanwhile).
#[cfg(windows)]
pub fn process_running_besides(exe: &Path, leaving: Option<u32>) -> Option<u32> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let path_of = |pid: u32| -> Option<PathBuf> {
        let mut text = vec![0u16; 32768];
        let mut len = text.len() as u32;
        // SAFETY: the process handle is checked and closed, and the length passed is the buffer's.
        let read = unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let read = QueryFullProcessImageNameW(process, 0, text.as_mut_ptr(), &mut len);
            CloseHandle(process);
            read
        };
        (read != 0).then(|| PathBuf::from(String::from_utf16_lossy(&text[..len as usize])))
    };
    let wanted = fs::canonicalize(exe).ok()?;
    processes_named(&exe.file_name()?.to_string_lossy())
        .into_iter()
        .filter(|&pid| Some(pid) != leaving)
        .find(|&pid| path_of(pid).and_then(|path| fs::canonicalize(path).ok()).is_some_and(|path| is_program(&path, &wanted)))
}

/// The process running this very program file, if there is one: a game left running by a launcher
/// that was closed, which a second one would share its save with.
#[cfg(target_os = "macos")]
pub fn process_running(exe: &Path) -> Option<u32> {
    process_running_besides(exe, None)
}

/// The same, not counting the process `leaving` (a game that has told the launcher that it is to
/// be started again, and is being ended by the system meanwhile).
#[cfg(target_os = "macos")]
pub fn process_running_besides(exe: &Path, leaving: Option<u32>) -> Option<u32> {
    let wanted = fs::canonicalize(exe).ok()?;
    let name = exe.file_name()?.to_string_lossy().to_ascii_lowercase();
    // The name first, since it is cheap to look at, and only then the whole path.
    running_programs()
        .into_iter()
        .filter(|(pid, _)| Some(*pid) != leaving)
        .filter(|(_, path)| path.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with(&name)))
        .find(|(_, path)| fs::canonicalize(path).is_ok_and(|path| is_program(&path, &wanted)))
        .map(|(pid, _)| pid)
}

/// The process running this very program file, if there is one (see the Windows one).
#[cfg(not(any(windows, target_os = "macos")))]
pub fn process_running(exe: &Path) -> Option<u32> {
    process_running_besides(exe, None)
}

/// Linux: through each process's `/proc/<id>/exe`, which names its program file (where it is
/// now, if an update moved it aside; " (deleted)" after it, if it was taken away), not counting
/// the process `leaving`.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn process_running_besides(exe: &Path, leaving: Option<u32>) -> Option<u32> {
    let wanted = fs::canonicalize(exe).ok()?;
    fs::read_dir("/proc").ok()?.flatten().find_map(|entry| {
        let pid = entry.file_name().to_str()?.parse::<u32>().ok().filter(|&pid| Some(pid) != leaving)?;
        let path = fs::read_link(entry.path().join("exe")).ok()?;
        let text = path.to_string_lossy();
        let path = text.strip_suffix(" (deleted)").map_or_else(|| path.clone(), PathBuf::from);
        is_program(&path, &wanted).then_some(pid)
    })
}

/// Every process on the machine whose program file can be told, with that file: the ones of
/// other users and of the system are left out, as macOS does not say.
#[cfg(target_os = "macos")]
fn running_programs() -> Vec<(u32, PathBuf)> {
    use std::os::unix::ffi::OsStringExt;
    // SAFETY: the buffer passed is as long as the length given with it; a process that ends
    // between the two calls only makes a path call fail.
    unsafe {
        let wanted = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if wanted <= 0 {
            return Vec::new();
        }
        // Room for the processes started since, too.
        let mut pids = vec![0 as libc::pid_t; wanted as usize + 64];
        let size = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        let listed = libc::proc_listallpids(pids.as_mut_ptr().cast(), size);
        pids.truncate(listed.max(0) as usize);
        let mut found = Vec::new();
        for pid in pids.into_iter().filter(|pid| *pid > 0) {
            let mut text = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
            let len = libc::proc_pidpath(pid, text.as_mut_ptr().cast(), text.len() as u32);
            if len > 0 {
                text.truncate(len as usize);
                found.push((pid as u32, PathBuf::from(std::ffi::OsString::from_vec(text))));
            }
        }
        found
    }
}

/// The processes on the machine whose program has this file name.
#[cfg(windows)]
fn processes_named(exe_name: &str) -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    // SAFETY: the snapshot handle is checked and closed; the entry is plain data whose size is
    // set as the calls need.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = Vec::new();
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(exe_name) {
                found.push(entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        found
    }
}

#[cfg(target_os = "macos")]
pub fn game_process_running(exe_name: &str) -> bool {
    running_programs().iter().any(|(_, path)| path.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(exe_name)))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn game_process_running(exe_name: &str) -> bool {
    fs::read_dir("/proc").is_ok_and(|entries| {
        entries.flatten().any(|e| {
            fs::read_to_string(e.path().join("comm")).is_ok_and(|name| name.trim() == exe_name.chars().take(15).collect::<String>())
        })
    })
}

/// Shows a folder in the system's file browser. (An app on Android has none to show it in: nothing
/// there offers it.)
pub(crate) fn open_folder(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let (program, path) = ("explorer", PathBuf::from(path.to_string_lossy().replace('/', "\\")));
    #[cfg(target_os = "macos")]
    let (program, path) = ("open", path.to_path_buf());
    #[cfg(all(unix, not(target_os = "macos")))]
    let (program, path) = ("xdg-open", path.to_path_buf());
    std::process::Command::new(program).arg(path).spawn().map(|_| ())
}

// ---------------------------------------------------------------------------------------------
// The launcher's part: lists, questions and the page
// ---------------------------------------------------------------------------------------------

/// What a file dialog is choosing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    ImportFile,
    ImportFolder,
    ExportTo,
    /// The player's key file for a console's locked `data.bin`.
    SaveKey,
}

/// The copy an app's file picker made.
fn path_of(picked: Option<crate::host::Picked>) -> Option<PathBuf> {
    match picked {
        Some(crate::host::Picked::At(path)) => Some(path),
        _ => None,
    }
}

/// A change waiting for the player's yes.
enum Pending {
    /// The bytes, the file they were read from, and the picture file that came inside it.
    Import(Vec<u8>, PathBuf, Option<Vec<u8>>),
    Restore(PathBuf),
    Delete,
}

struct Confirm {
    pending: Pending,
    title: String,
    lines: Vec<String>,
    yes: &'static str,
    no: &'static str,
    /// The button the keyboard or gamepad is on: 0 is the first. It starts on the safe one.
    focus: usize,
}

/// What the Import Save list offers.
#[derive(Clone, Debug)]
enum ImportChoice {
    Dolphin(PathBuf),
    /// The save of another version in the launcher's own storage.
    Own(PathBuf),
    File,
    Folder,
}

/// The save as the Game Files page shows it.
struct View {
    place: Place,
    present: Present,
    modified: Option<Stamp>,
    backups: (usize, usize),
}

/// What the launcher is doing with the save: what the page shows, the open lists, the questions
/// and the file dialogs.
#[derive(Default)]
pub struct SaveUi {
    /// Where the storage is when it is not where the game program says (for tests and pictures).
    pub nand: Option<PathBuf>,
    /// Where to look for Dolphin's user folder, instead of the usual places (for tests).
    pub dolphin_roots: Option<Vec<PathBuf>>,
    /// Where the lists open: set by the page each frame.
    pub anchor: Option<Rect>,
    /// A list to open once the page is up (for pictures): `import`, `options` or `restore`.
    pub open_list: Option<String>,
    /// A save to import as if it had been picked (for pictures).
    pub import_path: Option<PathBuf>,
    /// A console's locked `data.bin` that could not be opened for want of a key file; it is
    /// tried again once one is chosen.
    waiting_for_key: Option<PathBuf>,
    /// Only the game this launcher started counts as running (for tests, which must not depend
    /// on what else runs on the machine).
    pub own_game_only: bool,
    view: Option<View>,
    next_read: f64,
    dialog: Option<(Pick, Receiver<Result<Option<PathBuf>, String>>)>,
    confirm: Option<Confirm>,
    import_choices: Vec<ImportChoice>,
    restore_choices: Vec<PathBuf>,
}

impl SaveUi {
    /// A file dialog or a question is up, so the menu must not move.
    pub fn busy(&self) -> bool {
        self.dialog.is_some() || self.confirm.is_some()
    }

    /// Puts a question up, as deleting the save does.
    #[cfg(test)]
    pub(crate) fn put_question(&mut self) {
        self.confirm = Some(Confirm { pending: Pending::Delete, title: String::new(), lines: Vec::new(), yes: "Delete", no: "Keep it", focus: 1 });
    }

    /// Whether a question about the save is up.
    #[cfg(test)]
    pub(crate) fn question_up(&self) -> bool {
        self.confirm.is_some()
    }

    /// Takes the question away without answering it.
    #[cfg(test)]
    pub(crate) fn dismiss_question(&mut self) {
        self.confirm = None;
    }

    /// Forgets what was read, so the page reads the save again.
    pub(crate) fn changed(&mut self) {
        self.next_read = 0.0;
    }
}

fn import_list() -> Id {
    Id::new("save_import_list")
}

fn options_list() -> Id {
    Id::new("save_options_list")
}

fn restore_list() -> Id {
    Id::new("save_restore_list")
}

const OPTIONS: [&str; 6] = ["Back Up Save", "Restore a Backup", "Export Save", OPEN_FOLDER, "Delete Save", "Save Key File"];
const OPEN_FOLDER: &str = "Open Save Folder";

impl State {
    /// The version of the game whose save the page works on: the files chosen are of it, and so is the
    /// game that plays them.
    pub fn save_version(&self) -> Version {
        self.files_version.unwrap_or_default()
    }

    fn save_place(&self) -> Place {
        self.place_of(self.save_version())
    }

    /// Where the save of `version` is: the same storage, its own title folder.
    fn place_of(&self, version: Version) -> Place {
        let nand = self.saves.nand.clone().or_else(|| self.host.as_ref().map(crate::host::Host::nand)).unwrap_or_else(|| find_nand(&self.game_exe));
        Place { nand, backups: version.backups_in(&backups_beside(&self.settings_path)), version }
    }

    /// Looks at the save now and then, answers the lists and file dialogs. Called while the Game
    /// Files page is up.
    pub fn poll_saves(&mut self, now: f64) {
        if now >= self.saves.next_read {
            let place = self.save_place();
            self.saves.view = Some(View {
                present: read_present(&place),
                modified: fs::metadata(place.save_file()).and_then(|m| m.modified()).ok().map(Stamp::of),
                backups: count_backups(&place),
                place,
            });
            self.saves.next_read = now + 2.0;
        }
        if let Some((pick, rx)) = &self.saves.dialog {
            let pick = *pick;
            match rx.try_recv() {
                Ok(picked) => {
                    self.saves.dialog = None;
                    match picked {
                        Ok(Some(path)) => self.picked(pick, path, now),
                        Ok(None) => {}
                        Err(why) if pick == Pick::ExportTo => self.show_modal("Couldn't export your save", vec![why]),
                        Err(why) => self.show_modal("This file can't be used", vec![why]),
                    }
                }
                Err(TryRecvError::Disconnected) => self.saves.dialog = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some((id, index)) = self.popup_result {
            if id == import_list() {
                self.popup_result = None;
                self.chose_import(index);
            } else if id == options_list() {
                self.popup_result = None;
                self.chose_option(index, now);
            } else if id == restore_list() {
                self.popup_result = None;
                self.chose_backup(index);
            }
        }
        if let Some(path) = self.saves.import_path.take() {
            self.import_from(&path);
        }
        if let Some(name) = self.saves.open_list.take() {
            // As if the menu item had been chosen: the cursor is on it.
            // (Import Save and Save Options, after Extract Disc and Reload Look.)
            *self.cursor() = if name == "import" { 5 } else { 6 };
            match name.as_str() {
                "import" => self.open_import_list(now),
                "options" => self.open_options_list(now),
                "restore" => self.open_restore_list(now),
                _ => {}
            }
        }
    }

    /// The reason the save must not be touched now, in words for a message, if there is one.
    fn game_is_running(&mut self) -> bool {
        let elsewhere = || match &self.host {
            Some(host) => host.playing(),
            None => game_process_running(crate::state::game_exe_name()),
        };
        if !self.game_running && (self.saves.own_game_only || !elsewhere()) {
            return false;
        }
        self.show_modal(
            "The game is running",
            vec![
                "The game writes the save while you play, so changing it now".into(),
                "could lose or damage it. Close the game first, then try again.".into(),
            ],
        );
        true
    }

    fn open_list(&mut self, id: Id, items: Vec<String>, now: f64) {
        self.popup = Some(Popup { id, anchor: self.saves.anchor.unwrap_or(Rect::from_min_size(pos2(40.0, 100.0), vec2(400.0, 40.0))), items, selected: None, cursor: 0, opened_at: now });
    }

    /// Import Save: where the save is to come from.
    pub fn open_import_list(&mut self, now: f64) {
        let app = self.host.is_some();
        let roots = self.saves.dolphin_roots.clone().unwrap_or_else(|| if app { Vec::new() } else { dolphin_roots() });
        let version = self.save_version();
        let mut choices = Vec::new();
        let mut items = Vec::new();
        if let Some(path) = dolphin_save_in(&roots, version) {
            let shown = match fs::read(&path).map(|b| parse(&b)) {
                Ok(Ok(s)) => format!("From Dolphin: {}", dolphin_line(&s)),
                _ => "From Dolphin: not usable as it is".to_string(),
            };
            items.push(shown);
            choices.push(ImportChoice::Dolphin(path));
        }
        // A player who has changed the version finds the other one's save here, in the storage the
        // launcher and the game share: any version's save works in the others.
        for other in Version::ALL.into_iter().filter(|other| *other != version) {
            let file = self.place_of(other).save_file();
            if let Ok(Some(bytes)) = read_whole(&file)
                && let Ok(summary) = parse(&bytes)
            {
                items.push(format!("Bring my save from the {} game: {}", crate::updates::change::adjective(other), dolphin_line(&summary)));
                choices.push(ImportChoice::Own(file));
            }
        }
        items.push("Choose a save file...".into());
        choices.push(ImportChoice::File);
        // (An app is given files, one at a time.)
        if !app {
            items.push("Choose a save folder...".into());
            choices.push(ImportChoice::Folder);
        }
        self.saves.import_choices = choices;
        self.open_list(import_list(), items, now);
    }

    pub fn open_options_list(&mut self, now: f64) {
        self.open_list(options_list(), self.save_options().map(|(_, s)| s.to_string()).collect(), now);
    }

    /// The options there are, each with its number: an app has no folder to open.
    fn save_options(&self) -> impl Iterator<Item = (usize, &'static str)> + use<> {
        let app = self.host.is_some();
        OPTIONS.into_iter().enumerate().filter(move |(_, name)| !(app && *name == OPEN_FOLDER))
    }

    fn open_restore_list(&mut self, now: f64) {
        let backups = list_backups(&self.save_place());
        if backups.is_empty() {
            self.show_toast("There are no backups yet.", now);
            return;
        }
        let items = backups.iter().map(Backup::line).collect();
        self.saves.restore_choices = backups.into_iter().map(|b| b.path).collect();
        self.open_list(restore_list(), items, now);
    }

    fn chose_import(&mut self, index: usize) {
        match self.saves.import_choices.get(index).cloned() {
            Some(ImportChoice::Dolphin(path) | ImportChoice::Own(path)) => self.import_from(&path),
            Some(ImportChoice::File) => self.ask(Pick::ImportFile),
            Some(ImportChoice::Folder) => self.ask(Pick::ImportFolder),
            None => {}
        }
    }

    fn chose_option(&mut self, index: usize, now: f64) {
        let Some((option, _)) = self.save_options().nth(index) else { return };
        match option {
            0 => {
                if self.game_is_running() {
                    return;
                }
                match back_up(&self.save_place(), Stamp::now()) {
                    Ok(path) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        self.show_toast(format!("Backed up your save: {name}"), now);
                    }
                    Err(e) => self.show_modal("Couldn't back up your save", vec![e]),
                }
                self.saves.changed();
            }
            1 => {
                if !self.game_is_running() {
                    self.open_restore_list(now);
                }
            }
            2 => {
                if !self.game_is_running() {
                    self.ask(Pick::ExportTo);
                }
            }
            3 => {
                let place = self.save_place();
                let dir = [place.data_dir(), place.nand.clone()].into_iter().find(|d| d.is_dir());
                match dir.map(|d| open_folder(&d)) {
                    Some(Ok(())) => {}
                    Some(Err(e)) => self.show_modal("Couldn't open the folder", vec![e.to_string()]),
                    None => self.show_toast("There is no save folder yet: the game makes it when you start a file.", now),
                }
            }
            4 => self.ask_delete(),
            5 => self.ask(Pick::SaveKey),
            _ => {}
        }
    }

    fn chose_backup(&mut self, index: usize) {
        let Some(path) = self.saves.restore_choices.get(index).cloned() else {
            return;
        };
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) => return self.show_modal("Couldn't read the backup", vec![e.to_string()]),
        };
        let summary = match parse(&bytes) {
            Ok(s) => s,
            Err(p) => return self.show_modal("This backup can't be used", p.lines()),
        };
        let mut lines = self.comparison("The backup", &summary);
        lines.push(String::new());
        lines.push("Your present save is kept first as a backup of its own.".into());
        self.saves.confirm = Some(Confirm {
            pending: Pending::Restore(path),
            title: "Restore this backup?".into(),
            lines,
            yes: "Restore",
            no: "Cancel",
            focus: 1,
        });
    }

    /// Asks the player for a file with the app's file picker; the save to export is written first,
    /// and the player says where a copy of it goes.
    fn ask_app_for(&mut self, host: crate::host::Host, pick: Pick) {
        let made = host.home().join("tmp").join(SAVE_FILE);
        if pick == Pick::ExportTo {
            let done = fs::create_dir_all(host.home().join("tmp")).map_err(|e| e.to_string()).and_then(|()| export(&self.save_place(), &made));
            if let Err(e) = done {
                return self.show_modal("Couldn't export your save", vec![e]);
            }
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let answer = match pick {
                Pick::ExportTo => {
                    let saved = host.save_as(&made, SAVE_FILE);
                    let _ = fs::remove_file(&made);
                    saved.map(|saved| saved.then(|| PathBuf::from(SAVE_FILE)))
                }
                Pick::ImportFile | Pick::ImportFolder => host.pick(crate::host::Pick::SaveFile).map(path_of),
                Pick::SaveKey => host.pick(crate::host::Pick::KeyFile).map(path_of),
            };
            let _ = tx.send(answer);
        });
        self.saves.dialog = Some((pick, rx));
    }

    fn ask(&mut self, pick: Pick) {
        if self.saves.dialog.is_some() {
            return;
        }
        if let Some(host) = self.host.clone() {
            return self.ask_app_for(host, pick);
        }
        #[cfg(not(target_os = "android"))]
        self.ask_system_for(pick);
    }

    /// Asks the player for a file with the system's file window.
    #[cfg(not(target_os = "android"))]
    fn ask_system_for(&mut self, pick: Pick) {
        let (tx, rx) = channel();
        let language = self.settings.play.language;
        let say = move |text: &str| sb4_look::words::say_in(language, text);
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let picked = match pick {
                Pick::ImportFile => dialog
                    .set_title(&say("Choose the save to import"))
                    .add_filter(&say("Save files"), &["bin"])
                    .add_filter("All files", &["*"])
                    .pick_file(),
                Pick::ImportFolder => dialog.set_title(&say("Choose the folder that holds the save")).pick_folder(),
                Pick::ExportTo => dialog.set_title(&say("Export your save")).set_file_name(SAVE_FILE).save_file(),
                Pick::SaveKey => dialog
                    .set_title(&say("Choose the key file for a console's data.bin"))
                    .add_filter(&say("Key files"), &["bin", "key", "txt"])
                    .add_filter("All files", &["*"])
                    .pick_file(),
            };
            let _ = tx.send(Ok(picked));
        });
        self.saves.dialog = Some((pick, rx));
    }

    /// The player chose a key file in the file dialog.
    #[cfg(test)]
    pub(crate) fn chose_save_key(&mut self, path: PathBuf, now: f64) {
        self.picked(Pick::SaveKey, path, now);
    }

    fn picked(&mut self, pick: Pick, path: PathBuf, now: f64) {
        match pick {
            Pick::ImportFile | Pick::ImportFolder => self.import_from(&path),
            Pick::SaveKey => {
                // What an app is given is a copy for the moment: the key file is kept with the settings.
                let kept = self.settings_path.with_file_name("save-key.bin");
                let path = if self.host.is_some() && crate::mod_install::replace_file(&path, &kept).is_ok() { kept } else { path };
                self.settings.game.save_key = Some(path);
                self.show_toast("The save key file is chosen.", now);
                // The save that was waiting for it is tried again.
                if let Some(waiting) = self.saves.waiting_for_key.take() {
                    self.import_from(&waiting);
                }
            }
            // (Saved by the app already.)
            Pick::ExportTo if self.host.is_some() => self.show_toast("Exported your save.", now),
            Pick::ExportTo => {
                if self.game_is_running() {
                    return;
                }
                match export(&self.save_place(), &path) {
                    Ok(()) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        self.show_toast(format!("Exported your save to {name}"), now);
                    }
                    Err(e) => self.show_modal("Couldn't export your save", vec![e]),
                }
            }
        }
    }

    /// Reads and checks what the player picked, and asks before replacing the save with it.
    pub fn import_from(&mut self, picked: &Path) {
        if self.game_is_running() {
            return;
        }
        self.saves.waiting_for_key = None;
        let key = self.settings.game.save_key.as_deref().map(wiisave::load_key);
        let candidate = match open_candidate_with(picked, key.as_ref().and_then(|key| key.as_ref().ok())) {
            Ok(c) => c,
            Err(mut lines) => {
                if lines == Problem::Encrypted.lines() || lines == Problem::WrongKey.lines() {
                    self.saves.waiting_for_key = Some(picked.to_path_buf());
                    // The key file chosen once is gone, or is none: only a console's locked save
                    // needs one, and the others go on without it.
                    if let Some(Err(why)) = key {
                        lines = Problem::KeyFile(why).lines();
                    }
                }
                return self.show_modal("This can't be imported", lines);
            }
        };
        let place = self.save_place();
        if let Ok(Some(present)) = read_whole(&place.save_file())
            && present == candidate.bytes
        {
            return self.show_modal("Nothing to import", vec!["That is the same save as the one you have.".into()]);
        }
        let mut lines = self.comparison("The save to import", &candidate.summary);
        lines.push(String::new());
        // A save of any of the versions works in the others (the game reads the same file), so what is
        // said is where it is from, and that it works here too.
        match (candidate.region, candidate.region.version()) {
            (_, Some(from)) if from == self.save_version() => {}
            (Region::Unknown, _) => lines.push("Where it comes from is not known. If it is from one of the game's versions, it works here.".into()),
            (_, Some(from)) => lines.push(format!("It comes from the {} game, and works in this version too.", crate::updates::change::adjective(from))),
            (_, None) => {
                lines.push("It comes from the Korean game, which is not supported yet,".into());
                lines.push("so the game may not accept it.".into());
            }
        }
        lines.push("Your present save is kept first as a backup.".into());
        self.saves.confirm = Some(Confirm {
            pending: Pending::Import(candidate.bytes, candidate.file, candidate.picture),
            title: "Replace your save?".into(),
            lines,
            yes: "Replace",
            no: "Keep mine",
            focus: 1,
        });
    }

    fn ask_delete(&mut self) {
        if self.game_is_running() {
            return;
        }
        let place = self.save_place();
        let present = match read_present(&place) {
            Present::Missing => return self.show_modal("Nothing to delete", vec!["There is no save yet.".into()]),
            other => other,
        };
        let mut lines = vec!["This removes all three files from the game.".into()];
        if let Present::Valid(s) = &present {
            lines.extend(summary_lines("Your save", s));
        }
        lines.push("A backup is kept first, and Restore a Backup brings it back.".into());
        self.saves.confirm = Some(Confirm {
            pending: Pending::Delete,
            title: "Delete your save?".into(),
            lines,
            yes: "Delete Save",
            no: "Cancel",
            focus: 1,
        });
    }

    /// What is there now beside what `summary` holds, as lines for the question.
    fn comparison(&self, what: &str, summary: &Summary) -> Vec<String> {
        let mut lines = match read_present(&self.save_place()) {
            Present::Valid(now) => summary_lines("Your save now", &now),
            Present::Missing => vec!["You have no save yet.".into()],
            _ => vec!["Your save now can't be read.".into()],
        };
        lines.push(String::new());
        lines.extend(summary_lines(what, summary));
        lines
    }

    /// The picture file a save needs beside it, when the place has none.
    fn banner_for(&self, place: &Place, carried: Option<Vec<u8>>, source: Option<&Path>) -> Option<Vec<u8>> {
        let game = self.settings.game.extracted_dir.as_deref().and_then(GameDir::locate);
        banner_for(place, carried, source, game.as_ref())
    }

    /// The lines of the question that is up.
    #[cfg(test)]
    pub(crate) fn saves_question_lines(&self) -> Option<Vec<String>> {
        self.saves.confirm.as_ref().map(|c| c.lines.clone())
    }

    /// Answers the question that is up.
    #[cfg(test)]
    pub(crate) fn saves_answer(&mut self, yes: bool, now: f64) {
        if let Some(confirm) = self.saves.confirm.take()
            && yes
        {
            self.apply(confirm.pending, now);
        }
    }

    /// The player said yes.
    fn apply(&mut self, pending: Pending, now: f64) {
        // The game may have been started while the question was up.
        if self.game_is_running() {
            return;
        }
        let place = self.save_place();
        let stamp = Stamp::now();
        let (result, done) = match pending {
            Pending::Import(bytes, from, picture) => {
                let banner = self.banner_for(&place, picture, Some(&from));
                (import(&place, &bytes, banner.as_deref(), stamp), "Your save was replaced.")
            }
            Pending::Restore(path) => {
                let banner = self.banner_for(&place, None, None);
                (restore(&place, &path, banner.as_deref(), stamp), "The backup was restored.")
            }
            Pending::Delete => (delete(&place, stamp), "Your save was deleted."),
        };
        match result {
            Ok(Done { backup: Some(_) }) => self.show_toast(format!("{done} The old one is kept in the backups."), now),
            Ok(Done { backup: None }) => self.show_toast(done, now),
            Err(e) => self.show_modal("Your save was not changed", vec![e]),
        }
        self.saves.changed();
    }

    // -----------------------------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------------------------

    /// The "Save data" part of the Game Files window: where the save is, when it was last
    /// written, its three files and the backups.
    pub fn save_data_section(&self, ui: &Ui, cx: &Cx, rows: &mut Rows) {
        let s = cx.s;
        rows.heading(ui, cx, "Save data");
        let Some(view) = &self.saves.view else {
            rows.note(ui, cx, "Looking for your save...", color::DIM);
            return;
        };
        // (Not said for North America's: the screen is as it was for the one version there was.)
        if view.place.version != Version::NorthAmerica {
            rows.note(ui, cx, &format!("The save of the {} game", crate::updates::change::adjective(view.place.version)), color::DIM);
        }
        rows.note(ui, cx, &format!("Kept in: {}", view.place.data_dir().display()), color::FAINT);
        let check = match &view.present {
            Present::Missing => Check::Note("No save yet. The game makes one when you start a file.".into()),
            Present::Valid(_) => Check::Good(format!("Found: {SAVE_FILE}")),
            Present::Damaged(problem) => Check::Bad(problem.short()),
            Present::Unreadable(why) => Check::Bad(format!("The save could not be read: {why}")),
        };
        rows.status(ui, cx, &check);
        if let Some(when) = view.modified {
            rows.note(ui, cx, &format!("Last written: {}", when.short()), color::DIM);
        }
        if let Present::Valid(summary) = &view.present {
            rows.space(4.0);
            for (i, file) in summary.files.iter().enumerate() {
                let strip = rows.strip(24.0);
                let label = Rect::from_min_size(strip.min, vec2(80.0 * s, strip.height()));
                let text = Rect::from_min_max(pos2(label.right() + 8.0 * s, strip.top()), strip.max);
                widgets::left_text(ui, cx, label, &format!("File {}", i + 1), TEXT * s, color::CHOSEN);
                let ink = if file.begun { color::TEXT } else { color::DIM };
                widgets::left_text(ui, cx, text, &file.describe(), TEXT * s, ink);
            }
        }
        rows.space(4.0);
        let (all, by_hand) = view.backups;
        let backups = backup_summary(all, by_hand);
        rows.note(ui, cx, &backups, color::DIM);
        rows.note(ui, cx, &format!("Backups are kept in: {}", view.place.backups.display()), color::FAINT);
    }
}

/// `The save to import` and then its files, as lines for a question: on one line when they fit.
fn summary_lines(heading: &str, summary: &Summary) -> Vec<String> {
    let line = summary.line();
    if line.len() <= 66 {
        return vec![format!("{heading}:"), line];
    }
    let mut lines = vec![format!("{heading}:")];
    lines.extend(summary.files.iter().enumerate().map(|(i, f)| format!("File {}: {}", i + 1, f.describe())));
    lines
}

/// A save in Dolphin's folder, by when it was last written and its stars.
fn dolphin_line(summary: &Summary) -> String {
    let latest = summary.files.iter().filter_map(|f| f.saved).max();
    match latest {
        Some(t) => format!("{}, {}", t.short(), stars_text(summary.stars())),
        None => stars_text(summary.stars()),
    }
}

/// The overlays of the save: the wait for a file dialog and the question.
pub fn draw_overlays(state: &mut State, ctx: &egui::Context, cx: &Cx) {
    if state.saves.dialog.is_some() {
        crate::app::overlay(ctx, cx, "save_dialog", 0.6, |ui| {
            sb4_look::settings::message_box(ui, cx, "Choose a file", &["Pick it in the file window that just opened.".to_string()], false);
        });
    }
    let Some(mut confirm) = state.saves.confirm.take() else {
        return;
    };
    let below = crate::app::below_title(ctx, cx);
    let buttons = [confirm.yes, confirm.no];
    let answer = sb4_look::settings::question(ctx, cx, below, "save_confirm", &confirm.title, &confirm.lines, buttons, &mut confirm.focus);
    match answer {
        Some(yes) => {
            if yes {
                state.apply(confirm.pending, cx.time);
            }
        }
        None => state.saves.confirm = Some(confirm),
    }
}


/// Saves made up for tests: laid out as the game lays them out, with invented contents.
#[cfg(test)]
pub(crate) mod made {
    use super::*;

    /// What a made-up file holds: its Power Stars per mission and when it was last saved.
    #[derive(Clone, Copy)]
    pub struct Made {
        pub stars: u32,
        pub seconds: u64,
    }

    /// Adds to a game-shaped folder what the picture file is made from: the two lines of the
    /// title in the system messages, and the pictures, raw texels after a 32-byte header.
    pub fn add_banner_sources(game: &Path) {
        use crate::formats::encode::{rarc_build, yaz0_encode};
        let put = |rel: &str, bytes: Vec<u8>| {
            let path = game.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        };
        let messages = crate::formats::msbt::tests::build(&[("TITLE_MAIN", "A GAME"), ("TITLE_SUB", "Go and play!")]);
        put("files/LocalizeData/UsEnglish/MessageData/SystemMessage.arc", yaz0_encode(&rarc_build("MessageData", &[("Banner.msbt", messages)])));
        let texels = |n: u8, len: usize| [vec![0xEE; 0x20], vec![n; len]].concat();
        put(
            "files/ObjectData/SaveIconBanner.arc",
            rarc_build("SaveIconBanner", &[("SaveBanner.bti", texels(1, 0x6000)), ("SaveIcon00.bti", texels(2, 0x1200))]),
        );
    }

    /// A made-up picture file.
    pub fn picture() -> Vec<u8> {
        let mut bytes = b"WIBN".to_vec();
        bytes.resize(BANNER_SIZE, 7);
        bytes
    }

    pub fn chunk(tag: &[u8; 4], word: u32, payload: &[u8]) -> Vec<u8> {
        let mut c = tag.to_vec();
        c.extend(word.to_be_bytes());
        c.extend((12 + payload.len() as u32).to_be_bytes());
        c.extend(payload);
        c
    }

    pub fn block(chunks: &[Vec<u8>], len: usize) -> Vec<u8> {
        let mut b = vec![2, chunks.len() as u8, 0, 0];
        chunks.iter().for_each(|c| b.extend(c));
        assert!(b.len() <= len);
        b.resize(len, 0);
        b
    }

    /// A galaxy table of 49 records, `stars` of the missions of the first records won.
    pub fn galaxies(stars: u32, header: usize) -> Vec<u8> {
        let mut payload = 49u16.to_be_bytes().to_vec();
        payload.extend(std::iter::repeat_n(0xA5, header));
        let mut left = stars;
        for galaxy in 0..49u32 {
            let missions = [2u8, 4, 6][galaxy as usize % 3];
            let mut record = (0x1000 + galaxy as u16).to_be_bytes().to_vec();
            record.extend((7 + 6 * u16::from(missions)).to_be_bytes());
            record.push(missions);
            record.extend([0, 0]);
            for _ in 0..missions {
                // Other bits of the last byte are not Power Stars.
                let won = left > 0;
                left = left.saturating_sub(1);
                record.extend([0, 0, 0, 0x76, 0xCC, 0x04 | u8::from(won)]);
            }
            payload.extend(record);
        }
        chunk(b"GALA", 0x20, &payload)
    }

    /// A save as the game lays it out, with made-up contents.
    pub fn make_save(files: [Option<Made>; 3]) -> Vec<u8> {
        let mut blocks = Vec::new();
        for file in files {
            let stars = file.map_or(0, |f| f.stars);
            blocks.push(block(
                &[
                    chunk(b"PLAY", 0x20, &[0; 32]),
                    chunk(b"FLG1", 0x65020442, &[0; 8]),
                    chunk(b"STF1", 0x8F32A6A4, &[0; 8]),
                    chunk(b"VLE1", 0x564C4531, &[0; 8]),
                    galaxies(stars, 40),
                    chunk(b"SSWM", 0x12DC670E, &[0; 9]),
                ],
                0xF80,
            ));
            let begun = [u8::from(file.is_some())];
            let ticks = file.map_or(0, |f| f.seconds * TIMER_CLOCK);
            blocks.push(block(
                &[chunk(b"CONF", 0x2432DA, &begun), chunk(b"MII ", 0x2836E9, &[0; 10]), chunk(b"MISC", 1, &ticks.to_be_bytes())],
                0x60,
            ));
        }
        blocks.push(block(&[chunk(b"SYSC", 3, &[0; 40])], 0x80));
        assemble(blocks)
    }

    pub fn assemble(blocks: Vec<Vec<u8>>) -> Vec<u8> {
        let mut out = vec![0u8; HEADER_SIZE];
        out[4..8].copy_from_slice(&3u32.to_be_bytes());
        out[8..12].copy_from_slice(&7u32.to_be_bytes());
        for (i, b) in blocks.iter().enumerate() {
            let entry = 16 + 16 * i;
            out[entry..entry + BLOCK_NAMES[i].len()].copy_from_slice(BLOCK_NAMES[i].as_bytes());
            let at = out.len() as u32;
            out[entry + 12..entry + 16].copy_from_slice(&at.to_be_bytes());
            out.extend(b);
        }
        let size = out.len() as u32;
        out[12..16].copy_from_slice(&size.to_be_bytes());
        refresh_checksum(&mut out);
        out
    }

    pub fn refresh_checksum(bytes: &mut [u8]) {
        let sum = checksum(bytes);
        bytes[..4].copy_from_slice(&sum.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::made::*;
    use super::*;

    fn imp(place: &Place, bytes: &[u8], now: Stamp) -> Result<Done, String> {
        import(place, bytes, Some(&picture()), now)
    }

    fn res(place: &Place, backup: &Path, now: Stamp) -> Result<Done, String> {
        restore(place, backup, Some(&picture()), now)
    }

    fn one() -> Vec<u8> {
        make_save([Some(Made { stars: 5, seconds: 1767 }), None, None])
    }

    fn other() -> Vec<u8> {
        make_save([Some(Made { stars: 12, seconds: 86_400 * 400 + 3600 * 18 + 20 * 60 }), Some(Made { stars: 1, seconds: 90 }), None])
    }

    /// A made-up storage and backups folder, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("sb4-saves-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn place(&self) -> Place {
            Place { nand: self.0.join("nand"), backups: self.0.join("saves"), version: Version::NorthAmerica }
        }

        fn put_save(&self, bytes: &[u8]) {
            let place = self.place();
            fs::create_dir_all(place.data_dir()).unwrap();
            fs::write(place.save_file(), bytes).unwrap();
        }

        fn saved(&self) -> Vec<u8> {
            fs::read(self.place().save_file()).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn at(second: u32) -> Stamp {
        Stamp { year: 2026, month: 12, day: 13, hour: 21, minute: 30, second }
    }

    #[test]
    fn the_check_number_is_two_sums_over_the_words_after_it() {
        let mut bytes = vec![0u8; 4];
        bytes.extend([0x00, 0x01, 0xFF, 0xFF, 0x80, 0x00]);
        // Sum of the words: 1 + 0xFFFF + 0x8000 = 0x8000; of their complements: 0xFFFE + 0 + 0x7FFF = 0x7FFD.
        assert_eq!(checksum(&bytes), 0x8000_7FFD);
        // The first four bytes are not part of it.
        bytes[..4].copy_from_slice(&[9, 9, 9, 9]);
        assert_eq!(checksum(&bytes), 0x8000_7FFD);
        assert_eq!(checksum(&[]), 0);
    }

    #[test]
    fn a_save_with_hostile_numbers_in_it_is_refused_or_read_and_never_stops_the_launcher() {
        let good = other();
        let started = std::time::Instant::now();
        for at in (0..SAVE_SIZE - 4).step_by(6) {
            for value in [0xFFFF_FFFFu32, 0x8000_0000, 0x7FFF_FFFF, 0x0000_FFFF, 0x0100_0000, 0] {
                let mut bad = good.clone();
                bad[at..at + 4].copy_from_slice(&value.to_be_bytes());
                // The check number is made right again, so that what is read is the layout.
                let sum = checksum(&bad);
                bad[..4].copy_from_slice(&sum.to_be_bytes());
                let _ = parse(&bad);
            }
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "took {:?}", started.elapsed());
        // An archive that claims files of every size and a count of them far past the end.
        let key = wiisave::tests::test_key();
        let archive = wiisave::tests::build(&key, b"SB4E", &picture(), &[("GameData.bin", &good)]);
        // (The first 0xF0C0 bytes are the picture and the title, then come the list and the files.)
        for at in (0xF000..archive.len()).step_by(4) {
            let mut bad = archive.clone();
            bad[at..at + 4].copy_from_slice(&0xFFFF_FFF0u32.to_be_bytes());
            let _ = wiisave::open(&bad, &key);
        }
    }

    #[test]
    fn a_save_is_read_for_its_files_stars_and_times() {
        let summary = parse(&other()).unwrap();
        assert!(summary.files[0].begun && summary.files[1].begun && !summary.files[2].begun);
        assert_eq!(summary.files.map(|f| f.stars), [Some(12), Some(1), None]);
        assert_eq!(summary.stars(), 13);
        assert_eq!(summary.files[0].saved, Some(Stamp { year: 2001, month: 2, day: 4, hour: 18, minute: 20, second: 0 }));
        assert_eq!(summary.files[1].saved, Some(Stamp { year: 2000, month: 1, day: 1, hour: 0, minute: 1, second: 30 }));
        assert_eq!(summary.files[2].describe(), "empty");
        assert_eq!(summary.files[0].describe(), "12 stars, 2001-02-04 18:20");
        assert_eq!(summary.line(), "1: 12 stars, 2001-02-04 18:20   2: 1 star, 2000-01-01 00:01   3: empty");
        // A save with no file begun is still a save.
        assert_eq!(parse(&make_save([None, None, None])).unwrap().stars(), 0);
    }

    #[test]
    fn the_galaxy_records_are_found_whatever_the_length_of_their_header() {
        for header in [0, 8, 40, 41, 60] {
            let mut payload = galaxies(7, header);
            // The stars are counted from the chunk alone.
            assert_eq!(count_stars(&payload), Some(7), "header of {header} bytes");
            // A record cut short is not guessed at.
            payload.truncate(payload.len() - 3);
            assert_eq!(count_stars(&payload), None);
        }
    }

    #[test]
    fn a_stars_of_a_file_never_begun_are_not_counted_and_unknown_layouts_are_not_an_error() {
        let mut bytes = one();
        // Break the galaxy table of the first file: the save is still good, the stars unknown.
        let at = bytes.windows(4).position(|w| w == b"GALA").unwrap();
        bytes[at + 12] = 0;
        bytes[at + 13] = 0;
        refresh_checksum(&mut bytes);
        let summary = parse(&bytes).unwrap();
        assert!(summary.files[0].begun);
        assert_eq!(summary.files[0].stars, None);
        assert_eq!(summary.files[0].describe(), "begun, 1970-01-01 00:00".replace("1970-01-01 00:00", &summary.files[0].saved.unwrap().short()));
    }

    #[test]
    fn times_come_from_the_consoles_clock() {
        // 1767 seconds after the first of January 2000 is 00:29, as the game's file select shows.
        assert_eq!(Stamp::from_ticks(1767 * TIMER_CLOCK + 5).short(), "2000-01-01 00:29");
        assert_eq!(Stamp::from_unix(0).short(), "1970-01-01 00:00");
        // Leap days.
        let feb29 = Stamp::from_unix(UNIX_TO_2000 + 86_400 * (31 + 28));
        assert_eq!((feb29.year, feb29.month, feb29.day), (2000, 2, 29));
        let mar1 = Stamp::from_unix(UNIX_TO_2000 + 86_400 * (31 + 29));
        assert_eq!((mar1.year, mar1.month, mar1.day), (2000, 3, 1));
        let later = Stamp::from_unix(1_709_210_096);
        assert_eq!(later.short(), "2024-02-29 12:34");
        // Backup names carry the time and give it back.
        let name = format!("by-hand-{}.bin", at(7).file_part());
        assert_eq!(name, "by-hand-20261213-213007.bin");
        assert_eq!(parse_backup_name(&name), Some((BackupKind::ByHand, at(7))));
        assert_eq!(parse_backup_name("automatic-20261213-213007-2.bin"), Some((BackupKind::Automatic, at(7))));
        // The game's own, made before it saves, are listed with the launcher's.
        assert_eq!(parse_backup_name("playing-20261213-213007.bin"), Some((BackupKind::Playing, at(7))));
        assert_eq!(parse_backup_name("notes.txt"), None);
        assert_eq!(parse_backup_name("by-hand-2026121-213007.bin"), None);
    }

    #[test]
    fn the_backup_line_counts_in_words_that_fit() {
        assert_eq!(backup_summary(0, 0), "No backups yet.");
        assert_eq!(backup_summary(1, 1), "1 backup, made by hand.");
        // One of the game's, before it saved: one, and nothing about the hand.
        assert!(backup_summary(1, 0).starts_with("1 backup. "), "{}", backup_summary(1, 0));
        assert!(backup_summary(4, 0).starts_with("4 backups. "));
        assert!(backup_summary(4, 2).starts_with("4 backups, 2 made by hand. "));
        assert!(backup_summary(4, 2).ends_with("each keep their own last 10."));
    }

    #[test]
    fn damaged_cut_short_and_wrong_files_are_refused_with_the_reason() {
        let good = one();
        assert_eq!(parse(&[]), Err(Problem::Empty));
        assert_eq!(parse(&good[..100]), Err(Problem::TooShort(100)));
        assert_eq!(parse(&good[..SAVE_SIZE - 1]), Err(Problem::TooShort(SAVE_SIZE - 1)));
        let mut long = good.clone();
        long.push(0);
        assert_eq!(parse(&long), Err(Problem::TooLong(SAVE_SIZE + 1)));
        assert_eq!(parse(&vec![0; SAVE_SIZE]), Err(Problem::NotASave));

        // One changed byte anywhere after the check number.
        let mut bad = good.clone();
        bad[0x2000] ^= 1;
        assert_eq!(parse(&bad), Err(Problem::BadChecksum));
        let mut bad = good.clone();
        bad[0] ^= 0x80;
        assert_eq!(parse(&bad), Err(Problem::BadChecksum));

        // A header that is not the game's, even with a matching check number.
        for (at, value) in [(7usize, 4u8), (11, 6), (13, 0x31), (16, b'x')] {
            let mut bad = good.clone();
            bad[at] = value;
            refresh_checksum(&mut bad);
            assert_eq!(parse(&bad), Err(Problem::NotASave), "byte {at}");
        }
        // Blocks that do not follow one another.
        let mut bad = good.clone();
        bad[16 + 16 * 3 + 15] = 0x10;
        refresh_checksum(&mut bad);
        assert!(matches!(parse(&bad), Err(Problem::Damaged(_))));
        // A block whose chunks run past its end.
        let mut bad = good.clone();
        bad[0x80 + 4 + 11] = 0xFF;
        bad[0x80 + 4 + 10] = 0xFF;
        refresh_checksum(&mut bad);
        assert!(matches!(parse(&bad), Err(Problem::Damaged(_))));
        // Every refusal says something.
        for problem in [Problem::Empty, Problem::Encrypted, Problem::Banner, Problem::TooShort(3), Problem::TooLong(9), Problem::NotASave, Problem::BadChecksum] {
            assert!(!problem.lines().is_empty() && !problem.short().is_empty());
        }
    }

    /// The shape of a console's exported save: 0xF0C0 locked bytes (the title and the picture),
    /// then the header that starts with its length and "Bk", then the files, locked too.
    fn locked_export() -> Vec<u8> {
        let mut locked = vec![0x5A; wiisave::BK_AT];
        locked.extend([0, 0, 0, 0x70, b'B', b'k', 0, 1]);
        locked.extend(vec![0xA5; 44_000]);
        locked
    }

    #[test]
    fn a_consoles_locked_data_bin_is_recognised_and_explained() {
        let locked = locked_export();
        assert_eq!(parse(&locked), Err(Problem::Encrypted));
        let text = Problem::Encrypted.lines().join(" ");
        assert!(text.contains("Save Key File") && text.contains("Dolphin") && text.contains("GameData.bin"), "{text}");
        // The letters are not at the start of the file: a file that has them there is not one.
        let mut early = vec![0, 0, 0xF0, 0xC0, b'B', b'k', 0, 1];
        early.extend(vec![0x5A; 80_000]);
        assert_eq!(parse(&early), Err(Problem::TooLong(early.len())));

        // Chosen as a file, and found in a folder.
        let folder = Folder::new("locked");
        let file = folder.0.join("data.bin");
        fs::write(&file, &locked).unwrap();
        assert_eq!(open_candidate(&file).unwrap_err(), Problem::Encrypted.lines());
        assert_eq!(open_candidate(&folder.0).unwrap_err(), Problem::Encrypted.lines());
        // A file much too big to be a save is not read whole, and still said to be what it is.
        let mut big = locked.clone();
        big.resize(3 << 20, 1);
        fs::write(&file, &big).unwrap();
        assert_eq!(open_candidate(&file).unwrap_err(), Problem::Encrypted.lines());
        fs::write(&file, vec![0u8; 3 << 20]).unwrap();
        assert_eq!(open_candidate(&file).unwrap_err(), Problem::TooLong(3 << 20).lines());
    }

    /// A console's save as it is exported, built with a made-up key and holding `save`.
    fn exported(key: &wiisave::Key, title: &[u8; 4], save: &[u8]) -> Vec<u8> {
        wiisave::tests::build(key, title, &picture(), &[("GameData.bin", save)])
    }

    #[test]
    fn a_locked_data_bin_opens_with_the_players_key_and_brings_its_picture() {
        let key = wiisave::tests::test_key();
        let save = other();
        let folder = Folder::new("unlock");
        let dir = folder.0.join("private").join("wii").join("title").join("SB4P");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("data.bin"), exported(&key, b"SB4P", &save)).unwrap();
        // As a file, as the title's folder, and as the card.
        for picked in [dir.join("data.bin"), dir.clone(), folder.0.clone()] {
            let found = open_candidate_with(&picked, Some(&key)).unwrap();
            assert_eq!(found.bytes, save, "{picked:?}");
            assert_eq!(found.region, Region::Europe);
            assert_eq!(found.summary.stars(), 13);
            assert_eq!(found.picture, Some(picture()));
            // Without the key it is only said what it is and what to do.
            assert_eq!(open_candidate(&picked).unwrap_err(), Problem::Encrypted.lines());
        }
        // Another key, or an archive of another game, or a save that is not one, are said.
        let other_key = wiisave::tests::other_key();
        assert_eq!(open_candidate_with(&dir, Some(&other_key)).unwrap_err(), Problem::WrongKey.lines());
        fs::write(dir.join("data.bin"), wiisave::tests::build(&key, b"RMGE", &picture(), &[("GameData.bin", &save)])).unwrap();
        assert_eq!(open_candidate_with(&dir, Some(&key)).unwrap_err(), Problem::NotASave.lines());
        fs::write(dir.join("data.bin"), exported(&key, b"SB4E", &save[..500])).unwrap();
        assert_eq!(open_candidate_with(&dir, Some(&key)).unwrap_err(), Problem::TooShort(500).lines());
        let mut broken = save.clone();
        broken[40] ^= 1;
        fs::write(dir.join("data.bin"), exported(&key, b"SB4E", &broken)).unwrap();
        assert_eq!(open_candidate_with(&dir, Some(&key)).unwrap_err(), Problem::BadChecksum.lines());
    }

    #[test]
    fn the_picture_file_that_came_inside_a_locked_save_is_the_one_put_beside_it() {
        let folder = Folder::new("carried");
        let place = folder.place();
        assert_eq!(banner_for(&place, Some(picture()), None, None), Some(picture()));
        // A carried one that is not a picture file is not used; with nothing else there is none.
        assert_eq!(banner_for(&place, Some(vec![1; 10]), None, None), None);
        // A place that has one keeps it.
        fs::create_dir_all(place.data_dir()).unwrap();
        fs::write(place.banner_file(), b"WIBN the game's own").unwrap();
        assert_eq!(banner_for(&place, Some(picture()), None, None), None);
    }

    #[test]
    fn each_dolphin_on_linux_is_read_with_its_own_settings() {
        let folder = Folder::new("dolphin-config");
        let home = &folder.0;
        let at = |path: &str| home.join(path);
        assert_eq!(dolphin_config(&at(".local/share/dolphin-emu"), Some(home), None), at(".config/dolphin-emu"));
        assert_eq!(dolphin_config(&at(".local/share/dolphin-emu"), Some(home), Some(&at("conf"))), at("conf/dolphin-emu"));
        let flatpak = at(".var/app/org.DolphinEmu.dolphin-emu");
        assert_eq!(dolphin_config(&flatpak.join("data/dolphin-emu"), Some(home), Some(&at("conf"))), flatpak.join("config/dolphin-emu"));
        // One that keeps them in its own folder: the older place, and Windows.
        assert_eq!(dolphin_config(&at(".dolphin-emu"), Some(home), None), at(".dolphin-emu/Config"));
        assert_eq!(dolphin_config(&at("Dolphin Emulator"), None, None), at("Dolphin Emulator/Config"));
    }

    #[test]
    fn a_save_is_found_anywhere_below_a_folder_and_the_nearest_wins() {
        let folder = Folder::new("below");
        let save = other();
        let deep = folder.0.join("Backups").join("My Wii 2024").join("Wii").join("title").join("00010000").join("53423445").join("data");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join(SAVE_FILE), &save).unwrap();
        assert_eq!(open_candidate(&folder.0).unwrap().bytes, save);
        // A nearer one is the one chosen.
        let near = folder.0.join("Backups").join("data");
        fs::create_dir_all(&near).unwrap();
        fs::write(near.join(SAVE_FILE), &save).unwrap();
        assert_eq!(find_save_in(&folder.0).unwrap(), near.join(SAVE_FILE));
        // Too far down is not looked for, and nor is a folder with many folders walked for ever.
        let far = folder.0.join("far");
        let mut at = far.clone();
        for level in 0..SEARCH_DEPTH + 2 {
            at = at.join(format!("d{level}"));
        }
        fs::create_dir_all(&at).unwrap();
        fs::write(at.join(SAVE_FILE), &save).unwrap();
        assert!(find_save_in(&far).is_err());
    }

    #[test]
    fn a_save_archive_is_found_where_a_memory_card_keeps_it() {
        let locked = locked_export();
        for lead in [&["private", "wii", "title", "SB4E"][..], &["wii", "title", "SB4P"], &["title", "SB4J"], &["SB4K"]] {
            let folder = Folder::new("card");
            let dir = lead.iter().fold(folder.0.clone(), |p, part| p.join(part));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("data.bin"), &locked).unwrap();
            // The card's top, and the folder of the title.
            for picked in [folder.0.clone(), dir.clone()] {
                assert_eq!(open_candidate(&picked).unwrap_err(), Problem::Encrypted.lines(), "{picked:?}");
            }
        }
    }

    #[test]
    fn files_that_are_other_things_are_said_to_be() {
        let mut zip = b"PK\x03\x04".to_vec();
        zip.resize(20_000, 0);
        assert_eq!(parse(&zip), Err(Problem::Archive));
        let mut settings = SYSCONF_MAGIC.to_vec();
        settings.resize(0x4000, 0);
        assert_eq!(parse(&settings), Err(Problem::Settings));
        // The game's own files beside the save, chosen by mistake, and another game's file of
        // the same size, never pass for a save.
        let folder = Folder::new("others");
        for (name, bytes, problem) in [("a.zip", zip, Problem::Archive), ("SYSCONF", settings, Problem::Settings), ("banner.bin", picture(), Problem::Banner)] {
            fs::write(folder.0.join(name), &bytes).unwrap();
            assert_eq!(open_candidate(&folder.0.join(name)).unwrap_err(), problem.lines(), "{name}");
        }
        let mut wrong = vec![0u8; SAVE_SIZE];
        wrong[..8].copy_from_slice(b"RMGE01\0\0");
        fs::write(folder.0.join("other.bin"), &wrong).unwrap();
        assert!(open_candidate(&folder.0.join("other.bin")).is_err());
    }

    #[test]
    fn saves_are_found_in_folders_the_way_a_wii_or_dolphin_keeps_them() {
        let folder = Folder::new("find");
        let save = other();
        let wii = folder.0.join("Wii").join("title").join("00010000").join("53423445").join("data");
        fs::create_dir_all(&wii).unwrap();
        fs::write(wii.join(SAVE_FILE), &save).unwrap();
        // The Dolphin user folder, the storage folder inside it, and the file itself.
        for picked in [folder.0.clone(), folder.0.join("Wii"), wii.clone(), wii.join(SAVE_FILE)] {
            let found = open_candidate(&picked).unwrap();
            assert_eq!(found.bytes, save, "{picked:?}");
            assert_eq!(found.region, Region::NorthAmerica);
            assert_eq!(found.summary.stars(), 13);
        }
        assert_eq!(dolphin_save_in(&[folder.0.join("nowhere"), folder.0.clone()], Version::NorthAmerica), Some(wii.join(SAVE_FILE)));
        assert_eq!(dolphin_save_in(&[folder.0.join("nowhere")], Version::NorthAmerica), None);
        // An empty folder, and a folder that is not there.
        let empty = folder.0.join("empty");
        fs::create_dir_all(&empty).unwrap();
        for picked in [empty, folder.0.join("missing")] {
            let lines = open_candidate(&picked).unwrap_err();
            assert!(lines[0].contains("No save was found"), "{lines:?}");
        }
        // A European save folder is found too, and its region said.
        let europe = folder.0.join("eu").join("title").join("00010000").join("53423450").join("data");
        fs::create_dir_all(&europe).unwrap();
        fs::write(europe.join(SAVE_FILE), &save).unwrap();
        assert_eq!(open_candidate(&folder.0.join("eu")).unwrap().region, Region::Europe);
        assert_eq!(region_of(Path::new("/x/title/00010000/5342344a/data/GameData.bin")), Region::Japan);
        assert_eq!(region_of(Path::new("/x/title/00010000/5342344B/data")), Region::Korea);
        assert_eq!(region_of(Path::new("/somewhere/GameData.bin")), Region::Unknown);
    }

    #[test]
    fn a_portable_dolphin_and_other_layouts_are_found() {
        let save = other();
        let title = |base: PathBuf, id: &str| base.join("title").join("00010000").join(id).join("data");
        // A Dolphin kept beside its program has everything in `User`.
        let folder = Folder::new("portable");
        let data = title(folder.0.join("Dolphin-x64").join("User").join("Wii"), "53423445");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join(SAVE_FILE), &save).unwrap();
        for picked in [folder.0.join("Dolphin-x64"), folder.0.join("Dolphin-x64").join("User"), folder.0.join("Dolphin-x64").join("User").join("Wii")] {
            assert_eq!(open_candidate(&picked).unwrap().bytes, save, "{picked:?}");
        }
        // The folders of a title, picked part of the way down.
        for picked in [data.parent().unwrap().to_path_buf(), data.parent().unwrap().parent().unwrap().to_path_buf(), data.ancestors().nth(3).unwrap().to_path_buf()] {
            assert_eq!(open_candidate(&picked).unwrap().bytes, save, "{picked:?}");
        }
        // A Dolphin told to keep its storage somewhere else says so in its settings.
        let user = folder.0.join("User");
        let moved = title(folder.0.join("Elsewhere").join("My Wii"), "53423445");
        fs::create_dir_all(&moved).unwrap();
        fs::write(moved.join(SAVE_FILE), &save).unwrap();
        fs::create_dir_all(user.join("Config")).unwrap();
        fs::write(user.join("Config").join("Dolphin.ini"), format!("[General]\nNANDRootPath = {}\nOther = 1\n", folder.0.join("Elsewhere").join("My Wii").display())).unwrap();
        assert_eq!(dolphin_save_in(&[user.clone()], Version::NorthAmerica), Some(moved.join(SAVE_FILE)));
        // Its own `Wii` folder is looked at too, when the settings name another or none.
        let own = title(user.join("Wii"), "53423445");
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join(SAVE_FILE), one()).unwrap();
        fs::remove_dir_all(folder.0.join("Elsewhere")).unwrap();
        assert_eq!(dolphin_save_in(&[user], Version::NorthAmerica), Some(own.join(SAVE_FILE)));
    }

    #[test]
    fn a_save_in_a_long_path_with_letters_of_every_script_is_read_and_replaced() {
        let folder = Folder::new("long");
        let mut deep = folder.0.clone();
        for part in ["Résumé de Mario ★ ゲーム", "Mи́р", "ä".repeat(60).as_str(), "x".repeat(60).as_str(), "y".repeat(60).as_str()] {
            deep = deep.join(part);
        }
        assert!(deep.as_os_str().len() > 280, "longer than the old limit of Windows paths");
        let nand = deep.join("nand");
        let place = Place { nand: nand.clone(), backups: deep.join("saves"), version: Version::NorthAmerica };
        imp(&place, &one(), at(1)).unwrap();
        let found = open_candidate(&nand).unwrap();
        assert_eq!(found.bytes, one());
        // Replaced, with the backup of the first in the folder beside.
        let done = imp(&place, &other(), at(2)).unwrap();
        assert_eq!(fs::read(done.backup.unwrap()).unwrap(), one());
        assert_eq!(fs::read(place.save_file()).unwrap(), other());
        let out = deep.join("Exportéd ★.bin");
        export(&place, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), other());
    }

    #[test]
    fn a_save_marked_read_only_is_replaced_and_read_all_the_same() {
        let folder = Folder::new("readonly");
        let place = folder.place();
        imp(&place, &one(), at(1)).unwrap();
        let mark = |path: &Path, on: bool| {
            let mut permissions = fs::metadata(path).unwrap().permissions();
            permissions.set_readonly(on);
            fs::set_permissions(path, permissions).unwrap();
        };
        mark(&place.save_file(), true);
        // To import from: only read.
        let source = folder.0.join("theirs").join(SAVE_FILE);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, other()).unwrap();
        mark(&source, true);
        assert_eq!(open_candidate(&source).unwrap().bytes, other());
        // To replace, as an SD card's or a zip's files come: the player asked for it, and the
        // old one is kept first.
        let done = imp(&place, &fs::read(&source).unwrap(), at(2)).unwrap();
        assert_eq!(fs::read(done.backup.unwrap()).unwrap(), one());
        assert_eq!(folder.saved(), other());
        assert!(!fs::metadata(place.save_file()).unwrap().permissions().readonly(), "the game must be able to write its save");
        // And deleted.
        mark(&place.save_file(), true);
        delete(&place, at(3)).unwrap();
        assert!(!place.save_file().exists());
        mark(&source, false);
    }

    #[cfg(windows)]
    #[test]
    fn the_system_is_asked_where_documents_are_and_what_dolphin_was_told() {
        // Where the system has put the Documents folder (OneDrive moves it from the user's
        // folder), not where it would be by default.
        let documents = windows_folders::documents().expect("the system knows the folder");
        assert!(documents.is_dir(), "{documents:?}");
        // Dolphin's own registry entry is there only if it was told to keep its files elsewhere;
        // asking for what is not there is not an error.
        if let Some(folder) = windows_folders::dolphin_configured() {
            assert!(!folder.as_os_str().is_empty());
        }
        assert!(dolphin_roots().iter().all(|root| root.is_dir()));
    }

    #[cfg(windows)]
    #[test]
    fn a_save_another_program_holds_open_says_so() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = Folder::new("held");
        let file = folder.0.join(SAVE_FILE);
        fs::write(&file, one()).unwrap();
        // Opened for writing with no sharing, as a program that is running the game may.
        let _held = fs::OpenOptions::new().write(true).share_mode(0).open(&file).unwrap();
        let lines = open_candidate(&file).unwrap_err();
        assert!(lines[0].contains("Another program has the file open"), "{lines:?}");
    }

    #[test]
    fn an_export_named_as_the_game_names_it_takes_the_picture_file_along() {
        let folder = Folder::new("export-banner");
        let place = folder.place();
        imp(&place, &one(), at(1)).unwrap();
        let dolphin = folder.0.join("dolphin-data");
        fs::create_dir_all(&dolphin).unwrap();
        export(&place, &dolphin.join(SAVE_FILE)).unwrap();
        assert_eq!(fs::read(dolphin.join(SAVE_FILE)).unwrap(), one());
        assert_eq!(fs::read(dolphin.join("banner.bin")).unwrap(), picture());
        // One already there is left as it is, and a file called otherwise is alone.
        fs::write(dolphin.join("banner.bin"), b"theirs").unwrap();
        export(&place, &dolphin.join(SAVE_FILE)).unwrap();
        assert_eq!(fs::read(dolphin.join("banner.bin")).unwrap(), b"theirs");
        export(&place, &dolphin.join("mine.bin")).unwrap();
        assert_eq!(fs::read_dir(&dolphin).unwrap().count(), 3);
        // What comes back through the launcher's own import is the same save, picture included.
        let found = open_candidate(&dolphin).unwrap();
        assert_eq!(found.bytes, one());
    }

    #[test]
    fn importing_into_a_console_that_never_played_makes_the_folders() {
        let folder = Folder::new("fresh");
        let place = folder.place();
        assert_eq!(read_present(&place), Present::Missing);
        assert!(count_backups(&place) == (0, 0));
        let done = imp(&place, &one(), at(0)).unwrap();
        assert_eq!(done.backup, None, "there was nothing to back up");
        assert!(place.data_dir().is_dir() && place.content_dir().is_dir());
        assert_eq!(fs::read(place.banner_file()).unwrap(), picture(), "the game does not take a save without its picture file");
        assert_eq!(folder.saved(), one());
        assert!(matches!(read_present(&place), Present::Valid(s) if s.stars() == 5));
        // The temporary file is gone.
        assert!(!place.data_dir().join("GameData.bin.new").exists());
    }

    #[test]
    fn importing_keeps_the_save_that_was_there_as_a_dated_backup() {
        let folder = Folder::new("replace");
        let place = folder.place();
        folder.put_save(&one());
        let done = imp(&place, &other(), at(5)).unwrap();
        assert_eq!(folder.saved(), other());
        let backup = done.backup.unwrap();
        assert_eq!(backup.file_name().unwrap(), "automatic-20261213-213005.bin");
        assert_eq!(fs::read(&backup).unwrap(), one());
        let listed = list_backups(&place);
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].kind, listed[0].stamp), (BackupKind::Automatic, at(5)));
        assert_eq!(listed[0].line(), "2026-12-13 21:30   automatic   5 stars");
        // Two changes in the same second do not overwrite one another's backups.
        imp(&place, &one(), at(5)).unwrap();
        let names: Vec<_> = list_backups(&place).iter().map(|b| b.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"automatic-20261213-213005-2.bin".to_string()), "{names:?}");
        // A damaged save that is there is kept too, as it is.
        let mut broken = one();
        broken[500] ^= 1;
        folder.put_save(&broken);
        assert!(matches!(read_present(&place), Present::Damaged(Problem::BadChecksum)));
        let done = imp(&place, &other(), at(9)).unwrap();
        assert_eq!(fs::read(done.backup.unwrap()).unwrap(), broken);
    }

    #[test]
    fn an_import_that_is_not_a_save_changes_nothing() {
        let folder = Folder::new("refuse");
        let place = folder.place();
        folder.put_save(&one());
        let mut bad = other();
        bad[0x500] ^= 1;
        for bytes in [vec![], bad, other()[..500].to_vec()] {
            assert!(imp(&place, &bytes, at(0)).is_err());
        }
        assert_eq!(folder.saved(), one());
        assert_eq!(count_backups(&place), (0, 0), "nothing was backed up for nothing");
    }

    #[test]
    fn a_failed_write_leaves_the_old_save_whole() {
        let folder = Folder::new("fail");
        let place = folder.place();
        folder.put_save(&one());
        // The place the new file is written is taken by a folder.
        fs::create_dir_all(place.data_dir().join("GameData.bin.new")).unwrap();
        let error = imp(&place, &other(), at(0)).unwrap_err();
        assert!(error.contains("Your save was not changed"), "{error}");
        assert_eq!(folder.saved(), one());
        assert_eq!(read_present(&place), Present::Valid(parse(&one()).unwrap()));
        // The same when the backup cannot be made: nothing is changed.
        fs::remove_dir_all(place.data_dir().join("GameData.bin.new")).unwrap();
        let _ = fs::remove_dir_all(&place.backups);
        fs::write(&place.backups, b"a file where the folder should be").unwrap();
        let error = imp(&place, &other(), at(0)).unwrap_err();
        assert!(error.contains("backup") && error.contains("not changed"), "{error}");
        assert_eq!(folder.saved(), one());
        // A failed export leaves the file it would have replaced.
        let target = folder.0.join("out.bin");
        fs::write(&target, b"old").unwrap();
        fs::create_dir_all(folder.0.join("out.bin.new")).unwrap();
        assert!(export(&place, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"old");
    }

    #[test]
    fn a_failed_write_into_new_storage_leaves_no_picture_file_behind() {
        let folder = Folder::new("failnew");
        let place = folder.place();
        fs::create_dir_all(place.data_dir().join("GameData.bin.new")).unwrap();
        assert!(imp(&place, &one(), at(0)).is_err());
        assert!(!place.banner_file().exists());
        assert!(!place.save_file().exists());
    }

    #[test]
    fn backups_by_hand_are_kept_for_good_and_the_automatic_ones_are_few() {
        let folder = Folder::new("prune");
        let place = folder.place();
        folder.put_save(&one());
        for second in 0..3 {
            back_up(&place, at(second)).unwrap();
        }
        // More changes than are kept.
        for n in 0..(AUTOMATIC_BACKUPS_KEPT as u32 + 5) {
            let stamp = Stamp { minute: 31 + n % 20, hour: 22 + n / 20, ..at(0) };
            let bytes = if n % 2 == 0 { other() } else { one() };
            imp(&place, &bytes, stamp).unwrap();
        }
        let all = list_backups(&place);
        let by_hand: Vec<_> = all.iter().filter(|b| b.kind == BackupKind::ByHand).collect();
        let automatic: Vec<_> = all.iter().filter(|b| b.kind == BackupKind::Automatic).collect();
        assert_eq!(by_hand.len(), 3, "the player's own are never removed");
        assert_eq!(automatic.len(), AUTOMATIC_BACKUPS_KEPT);
        // The newest are the ones kept, and the list is newest first.
        assert!(all.windows(2).all(|w| w[0].stamp >= w[1].stamp));
        assert_eq!(automatic[0].stamp.minute, 31 + (AUTOMATIC_BACKUPS_KEPT as u32 + 4) % 20);
        assert_eq!(count_backups(&place), (3 + AUTOMATIC_BACKUPS_KEPT, 3));
        // Other files in the folder are left alone.
        fs::write(place.backups.join("notes.txt"), b"mine").unwrap();
        imp(&place, &one(), at(0)).unwrap();
        assert!(place.backups.join("notes.txt").is_file());
    }

    #[test]
    fn restoring_a_backup_backs_up_the_present_save_first() {
        let folder = Folder::new("restore");
        let place = folder.place();
        folder.put_save(&one());
        let hand = back_up(&place, at(1)).unwrap();
        assert!(hand.file_name().unwrap().to_string_lossy().starts_with("by-hand-"));
        imp(&place, &other(), at(2)).unwrap();
        assert_eq!(folder.saved(), other());
        let done = res(&place, &hand, at(3)).unwrap();
        assert_eq!(folder.saved(), one());
        assert_eq!(fs::read(done.backup.unwrap()).unwrap(), other(), "the save that was there is kept");
        assert!(hand.is_file(), "the backup restored stays");
        // A backup that is damaged is not restored.
        let mut damaged = one();
        damaged[0x2000] ^= 0x10;
        let broken = place.backups.join("by-hand-20261213-213009.bin");
        fs::write(&broken, &damaged).unwrap();
        assert!(res(&place, &broken, at(10)).is_err());
        assert_eq!(folder.saved(), one());
        assert!(matches!(list_backups(&place)[0].summary, Err(Problem::BadChecksum)));
        assert_eq!(list_backups(&place)[0].line(), "2026-12-13 21:30   by hand   damaged");
        // One that is not there.
        assert!(res(&place, &place.backups.join("by-hand-20200101-000000.bin"), at(11)).is_err());
    }

    #[test]
    fn deleting_the_save_keeps_a_backup_and_nothing_to_delete_is_said() {
        let folder = Folder::new("delete");
        let place = folder.place();
        assert!(delete(&place, at(0)).unwrap_err().contains("no save"));
        assert!(back_up(&place, at(0)).unwrap_err().contains("no save"));
        folder.put_save(&other());
        fs::write(place.banner_file(), b"picture").unwrap();
        let done = delete(&place, at(1)).unwrap();
        assert_eq!(read_present(&place), Present::Missing);
        assert!(!place.banner_file().exists());
        assert_eq!(fs::read(done.backup.unwrap()).unwrap(), other());
        // And it can be restored.
        let backup = list_backups(&place).remove(0);
        res(&place, &backup.path, at(2)).unwrap();
        assert_eq!(folder.saved(), other());
    }

    #[test]
    fn a_save_is_exported_whole_to_where_the_player_picks() {
        let folder = Folder::new("export");
        let place = folder.place();
        assert!(export(&place, &folder.0.join("x.bin")).unwrap_err().contains("no save"));
        folder.put_save(&other());
        let target = folder.0.join("copy").join("mine.bin");
        assert!(export(&place, &target).is_err(), "the folder must be there");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        export(&place, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), other());
        assert_eq!(folder.saved(), other(), "the save itself is as it was");
    }

    #[test]
    fn the_storage_is_where_the_game_program_keeps_it() {
        let root = Folder::new("nand");
        // A development checkout: the program is in game/target/<profile>.
        let game = root.0.join("game");
        let release = game.join("target").join("release");
        fs::create_dir_all(&release).unwrap();
        fs::create_dir_all(game.join("app")).unwrap();
        fs::write(game.join("Cargo.toml"), b"").unwrap();
        assert_eq!(find_nand(&release.join("sb4-game.exe")), game.join("nand"));
        // A release folder: beside the program.
        let beside = root.0.join("FaceShip");
        assert_eq!(find_nand(&beside.join("sb4-game.exe")), beside.join("nand"));
        assert_eq!(backups_beside(Path::new("/a/b/settings.toml")), PathBuf::from("/a/b/saves"));
        let place = Place { nand: PathBuf::from("n"), backups: PathBuf::from("b"), version: Version::NorthAmerica };
        assert_eq!(place.save_file(), PathBuf::from("n/title/00010000/53423445/data/GameData.bin"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_game_in_an_app_bundle_keeps_its_saves_in_the_settings_folder() {
        let in_checkout = Path::new("/code/target/release/FaceShip.app/Contents/MacOS/sb4-game");
        let moved = Path::new("/Applications/FaceShip.app/Contents/MacOS/sb4-game");
        for game in [in_checkout, moved] {
            assert_eq!(find_nand(game), sb4_settings::Settings::default_dir().join("nand"));
        }
    }

    #[test]
    fn a_program_that_is_not_running_is_not_found() {
        assert!(!game_process_running("sb4-no-such-program.exe"));
        // A running program is found by its own file, not by a file elsewhere of the same name.
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let me = std::env::current_exe().unwrap();
            assert_eq!(process_running(&me), Some(std::process::id()));
            let twin = Folder::new("twin");
            let copy = twin.0.join(me.file_name().unwrap());
            fs::write(&copy, b"x").unwrap();
            assert_eq!(process_running(&copy), None);
            // One that an update has moved aside while it runs is still the game.
            let exe = twin.0.join("probe");
            fs::copy("/bin/sleep", &exe).unwrap();
            let mut child = std::process::Command::new(&exe).arg("5").spawn().unwrap();
            fs::rename(&exe, twin.0.join("probe.old1")).unwrap();
            fs::write(&exe, b"the new one").unwrap();
            let found = process_running(&exe);
            let _ = child.kill();
            let _ = child.wait();
            assert_eq!(found, Some(child.id()));
        }
        #[cfg(windows)]
        {
            let me = std::env::current_exe().unwrap();
            assert_eq!(process_running(&me), Some(std::process::id()));
            // A game that is leaving (to be started again) is not counted.
            assert_eq!(process_running_besides(&me, Some(std::process::id())), None);
            let twin = Folder::new("twin");
            let copy = twin.0.join(me.file_name().unwrap());
            fs::write(&copy, b"x").unwrap();
            assert_eq!(process_running(&copy), None);
            assert_eq!(process_running(&twin.0.join("sb4-no-such-program.exe")), None);
            // One that an update has moved aside while it runs is still the game.
            let exe = twin.0.join("probe.exe");
            let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("PING.EXE");
            fs::copy(ping, &exe).unwrap();
            let mut child = std::process::Command::new(&exe).args(["-n", "6", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
            fs::rename(&exe, twin.0.join("probe.exe.old1")).unwrap();
            fs::write(&exe, b"the new one").unwrap();
            let found = process_running(&exe);
            let _ = child.kill();
            let _ = child.wait();
            assert_eq!(found, Some(child.id()));
            assert!(!is_program(Path::new("/a/probe.exe.older"), Path::new("/a/probe.exe")) && !is_program(Path::new("/b/probe.exe"), Path::new("/a/probe.exe")));
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn a_running_program_is_found_by_its_own_file_on_macos() {
        let me = std::env::current_exe().unwrap();
        assert_eq!(process_running(&me), Some(std::process::id()));
        assert!(game_process_running(&me.file_name().unwrap().to_string_lossy()));
        let twin = Folder::new("twin");
        let copy = twin.0.join(me.file_name().unwrap());
        fs::write(&copy, b"x").unwrap();
        assert_eq!(process_running(&copy), None);
        assert_eq!(process_running(&twin.0.join("sb4-no-such-program")), None);
        // A program an update has moved aside is the same one; another folder's is not.
        assert!(is_program(Path::new("/a/probe.old1"), Path::new("/a/probe")));
        assert!(!is_program(Path::new("/a/probe.older"), Path::new("/a/probe")) && !is_program(Path::new("/b/probe"), Path::new("/a/probe")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_save_stamps_follow_the_clock_of_the_machine() {
        // Local time is UTC plus an offset of at most a day, a whole number of quarter hours.
        let utc = Stamp::from_unix(1_800_000_000);
        let here = local(utc);
        let seconds = |s: &Stamp| ((s.day * 24 + s.hour) * 60 + s.minute) as i64 * 60 + s.second as i64;
        let offset = seconds(&here) - seconds(&utc);
        let offset = (offset + 20 * 86400) % 86400;
        assert!(offset % 900 == 0, "{here:?} {utc:?}");
    }

    #[test]
    fn the_picture_file_is_made_only_where_there_is_none() {
        let folder = Folder::new("picture");
        let place = folder.place();
        // A save with no picture file and none to give is not imported: the game would call it damaged.
        let error = import(&place, &one(), None, at(0)).unwrap_err();
        assert!(error.contains("picture file") && error.contains("not changed"), "{error}");
        assert_eq!(read_present(&place), Present::Missing);
        // With one, it is written beside the save.
        imp(&place, &one(), at(1)).unwrap();
        assert_eq!(fs::read(place.banner_file()).unwrap(), picture());
        // One already there is the game's own and stays, whatever is offered.
        fs::write(place.banner_file(), b"WIBN the game's own").unwrap();
        import(&place, &other(), Some(&picture()), at(2)).unwrap();
        import(&place, &one(), None, at(3)).unwrap();
        assert_eq!(fs::read(place.banner_file()).unwrap(), b"WIBN the game's own");
        // Deleting the save takes it too; restoring brings the save back with a picture file.
        delete(&place, at(4)).unwrap();
        assert!(!place.banner_file().exists());
        let backup = list_backups(&place).remove(0);
        assert!(restore(&place, &backup.path, None, at(5)).is_err());
        assert_eq!(read_present(&place), Present::Missing);
        res(&place, &backup.path, at(6)).unwrap();
        assert_eq!(fs::read(place.banner_file()).unwrap(), picture());
    }

    #[test]
    fn a_picture_file_beside_a_save_is_taken_when_it_is_one() {
        let folder = Folder::new("beside");
        let save = folder.0.join(SAVE_FILE);
        assert_eq!(banner_beside(&save), None);
        fs::write(folder.0.join(BANNER_FILE), b"WIBN short").unwrap();
        assert_eq!(banner_beside(&save), None, "the wrong size");
        let mut wrong = picture();
        wrong[0] = b'X';
        fs::write(folder.0.join(BANNER_FILE), &wrong).unwrap();
        assert_eq!(banner_beside(&save), None, "not a picture file");
        fs::write(folder.0.join(BANNER_FILE), picture()).unwrap();
        assert_eq!(banner_beside(&save), Some(picture()));
    }

    #[test]
    fn the_picture_file_is_made_from_the_games_own_files() {
        let game = Folder(crate::assets::tests::build_test_game("saves-compose"));
        add_banner_sources(&game.0);
        let found = compose_banner(&GameDir::locate(&game.0).unwrap()).unwrap();
        assert_eq!(found.len(), BANNER_SIZE);
        assert_eq!(&found[..4], b"WIBN");
        assert_eq!(&found[8..10], &[0, 3]);
        let title: Vec<u16> = found[0x20..0x60].chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        assert_eq!(String::from_utf16(&title).unwrap(), "A GAME");
        assert_eq!(&found[0x60..0x60 + 4], &[0, b'G', 0, b'o']);
        assert!(found[0xA0..0xA0 + 0x6000].iter().all(|b| *b == 1));
        assert!(found[0x60A0..].iter().all(|b| *b == 2));
        // Asia's version keeps them in another folder.
        fs::create_dir_all(game.0.join("files/LayoutData")).unwrap();
        fs::rename(game.0.join("files/ObjectData/SaveIconBanner.arc"), game.0.join("files/LayoutData/SaveIconBanner.arc")).unwrap();
        assert_eq!(compose_banner(&GameDir::locate(&game.0).unwrap()), Some(found));
        // Without the pictures there is nothing to make it from.
        fs::remove_file(game.0.join("files/LayoutData/SaveIconBanner.arc")).unwrap();
        assert_eq!(compose_banner(&GameDir::locate(&game.0).unwrap()), None);
    }

    /// Development aid: `SB4_REAL_SAVE=<a GameData.bin> cargo test -p sb4-launcher a_real_save -- --ignored --nocapture` takes a real
    /// save through the Saves page's own steps (pick, check, import into a temporary console storage) and says what it found.
    #[test]
    #[ignore]
    fn a_real_save_is_taken_in_by_the_saves_page() {
        let Some(path) = std::env::var_os("SB4_REAL_SAVE") else { return };
        let candidate = open_candidate(Path::new(&path)).unwrap_or_else(|why| panic!("refused: {why:?}"));
        println!("{} | {:?}", candidate.summary.line(), candidate.region);
        let folder = Folder::new("real");
        let place = folder.place();
        import(&place, &candidate.bytes, Some(b"banner"), Stamp::now()).unwrap();
        assert_eq!(fs::read(place.save_file()).unwrap(), fs::read(&path).unwrap());
        assert!(matches!(read_present(&place), Present::Valid(_)), "{:?}", read_present(&place));
    }
}
