//! Taking the game out of the player's disc image into a folder the game can run from, laid out as
//! Dolphin's "Extract Entire Disc" lays it out (`sys`, `files`, `tmd.bin`, `ticket.bin`...): the
//! game reads its files from a folder, never from the image itself. For a player who has only the
//! image (WBFS, ISO, CISO, WIA or RVZ); the Game Files screen's Extract Disc, and the first start.
//!
//! The folder goes beside the launcher (`game-files`, or `game-files-2`... when that name is taken:
//! a folder that is already there is never written into or removed). It is made under a
//! `.partial` name and renamed only once every file is in it, so a folder of that name is whole.

use crate::gamefiles::Check;
use sb4_disc::{DiscHeader, DiscImage, ExtractSummary, open_image, open_image_file};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

/// The name of the folder an extraction goes into, beside the launcher.
pub const FOLDER: &str = "game-files";
/// Left in a folder the launcher extracts into: names the image, and marks a `.partial` folder
/// as the launcher's own, to clear away when an extraction is started again after one was cut
/// off (the program closed, the power gone).
const MARKER: &str = "extracted-by-faceship.txt";
/// The same, as versions before the launcher's new name wrote it.
const OLD_MARKER: &str = "extracted-by-starship.txt";

/// A disc image to extract.
#[derive(Clone, Debug)]
pub enum Image {
    /// A file, by its path.
    At(PathBuf),
    /// One the system's file picker opened, and its name: on Android there is no path that would
    /// open it again. Read in one place at a time, as its place in the file is shared.
    Open(Arc<File>, String),
}

impl From<PathBuf> for Image {
    fn from(path: PathBuf) -> Image {
        Image::At(path)
    }
}

impl std::fmt::Display for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Image::At(path) => write!(f, "{}", path.display()),
            Image::Open(_, name) => f.write_str(name),
        }
    }
}

impl Image {
    fn open(&self) -> sb4_disc::Result<Box<dyn DiscImage>> {
        match self {
            Image::At(path) => open_image(path),
            Image::Open(file, _) => open_image_file(file.try_clone()?),
        }
    }

    /// Which game it is, in words, or why it is none that can be used.
    pub fn check(&self) -> Check {
        match self {
            Image::At(path) => crate::gamefiles::check_disc_image(Some(path)),
            Image::Open(file, _) => match file.try_clone() {
                Ok(file) => crate::gamefiles::check_open_disc_image(file),
                Err(e) => Check::Bad(e.to_string()),
            },
        }
    }
}

/// Whether the image keeps the game encrypted, so that reading it needs the console's common
/// key: WBFS, ISO and CISO images do; WIA and RVZ keep the data decrypted.
pub fn needs_key(image: &Image) -> Result<bool, String> {
    let mut disc = image.open().map_err(|e| format!("The disc image can't be read: {e}"))?;
    let header = DiscHeader::read(disc.as_mut()).map_err(|e| format!("The disc image can't be read: {e}"))?;
    Ok(!header.encryption_disabled && !disc.keeps_decrypted())
}

/// Where a new extraction goes in `dir`: `game-files`, else the first of `game-files-2`,
/// `game-files-3`... that is not there yet.
pub fn destination(dir: &Path) -> PathBuf {
    (1..)
        .map(|n| dir.join(if n == 1 { FOLDER.to_string() } else { format!("{FOLDER}-{n}") }))
        .find(|path| !path.exists())
        .expect("some name is free")
}

/// The folder an extraction into `dest` is made in until it is whole.
fn partial(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    dest.with_file_name(name)
}

/// Room to be left on the drive beyond the files themselves (their folders, and what the drive
/// keeps for itself), in bytes.
const ROOM_LEFT: u64 = 64 << 20;

/// Where an extraction goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dest {
    pub folder: PathBuf,
    /// The folder may be there already, and this one takes its place once it is whole: the app on
    /// Android has one place for the game. Elsewhere a folder that is there is never written over.
    pub replace: bool,
}

impl From<PathBuf> for Dest {
    fn from(folder: PathBuf) -> Dest {
        Dest { folder, replace: false }
    }
}

/// That the game needs `wanted` gigabytes, and `free` are free.
pub(crate) fn no_room(wanted: f64, free: f64) -> String {
    format!("There isn't enough free space for the game: it needs {wanted:.1} GB, and {free:.1} GB is free.")
}

/// Whether the drive that holds `dir` has room for `bytes`; the error says how much is wanted.
fn room_for(bytes: u64, dir: &Path) -> Result<(), String> {
    let wanted = (bytes + ROOM_LEFT) as f64 / 1e9;
    match crate::hdpack::free_space_gb(dir) {
        Some(free) if free < wanted => Err(no_room(wanted, free)),
        _ => Ok(()),
    }
}

/// Our characters and pictures, which `sb4 android` packs with the game's files. No disc has them.
const OURS: &str = "cosmic";

/// Where the folder that `dest` takes the place of is until the new one is there.
fn replaced(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".replaced");
    dest.with_file_name(name)
}

/// Puts right what [`put_in_place`] and an extraction that may replace `dest` left when the app was
/// ended in the middle of them: what was there is back unless the new one is there, and the rest
/// goes (on a thread of its own: a game is gigabytes).
pub fn mend(dest: &Path) {
    let before = replaced(dest);
    if before.exists() && !dest.exists() {
        match std::fs::rename(&before, dest) {
            Ok(()) => eprintln!("[extract] what was to be replaced is back: {}", dest.display()),
            Err(e) => return eprintln!("[extract] {} could not be put back: {e}", before.display()),
        }
    }
    let making = partial(dest);
    let ours = [MARKER, OLD_MARKER].iter().any(|marker| making.join(marker).is_file());
    // (Each under another name first, so that an extraction started meanwhile is not in its way.
    // One whose removal was cut off as well still has such a name.)
    let mut left = Vec::new();
    for (dir, ours) in [(before, true), (making, ours)] {
        let going = format!("{}.old-", dir.file_name().unwrap_or_default().to_string_lossy());
        let beside = dir.parent().and_then(|parent| std::fs::read_dir(parent).ok());
        left.extend(beside.into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&going)).map(|e| e.path()));
        if ours && dir.exists() {
            let old = dir.with_file_name(format!("{going}{}", std::process::id()));
            left.push(if std::fs::rename(&dir, &old).is_ok() { old } else { dir });
        }
    }
    if !left.is_empty() {
        let _ = std::thread::Builder::new().name("extract-mend".into()).spawn(move || {
            for dir in left {
                if let Err(e) = std::fs::remove_dir_all(&dir) {
                    eprintln!("[extract] {} could not be removed: {e}", dir.display());
                }
            }
        });
    }
}

/// Puts the finished folder `made` at `dest`. A folder that is there goes where it may be replaced,
/// and is back if that fails; elsewhere nothing is done to it, also where it came while this one
/// was made.
pub(crate) fn put_in_place(made: &Path, dest: &Path, replace: bool) -> std::io::Result<()> {
    if !dest.exists() {
        return crate::mod_install::rename_soon(made, dest);
    }
    if !replace {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "a folder of this name is there now"));
    }
    let before = replaced(dest);
    let _ = std::fs::remove_dir_all(&before);
    crate::mod_install::rename_soon(dest, &before)?;
    crate::mod_install::rename_soon(made, dest).inspect_err(|_| {
        let _ = std::fs::rename(&before, dest);
    })?;
    let ours = before.join(OURS);
    if ours.is_dir()
        && !dest.join(OURS).exists()
        && let Err(e) = std::fs::rename(&ours, dest.join(OURS))
    {
        eprintln!("[extract] {} could not be kept: {e}", ours.display());
    }
    if let Err(e) = std::fs::remove_dir_all(&before) {
        eprintln!("[extract] {} could not be removed: {e}", before.display());
    }
    Ok(())
}

/// Extracts the game from `image` into `dest`, reading the image with the key in `key` where it
/// needs one. Blocking; `progress(done, total)` counts the files, and stops the extraction where it
/// returns false. On a failure, or when stopped, `dest` is as it was (not there, unless it was to
/// be replaced), nothing is left in its `.partial` folder, and the error says what happened in a
/// sentence.
pub fn run(
    image: &Image,
    key: Option<&Path>,
    dest: &Dest,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<ExtractSummary, String> {
    let Dest { folder: dest, replace } = dest;
    let key = if needs_key(image)? {
        let file = key.ok_or("This disc image keeps the game encrypted: choose its common key file first.")?;
        Some(sb4_disc::load_key_file(file).map_err(|e| format!("The common key file can't be used: {e}"))?)
    } else {
        None
    };
    if dest.exists() && !replace {
        return Err(format!("{} is already there: the game is never extracted over a folder.", dest.display()));
    }
    let making = partial(dest);
    if making.exists() {
        if [MARKER, OLD_MARKER].iter().any(|marker| making.join(marker).is_file()) {
            // What an extraction that was cut off left: the launcher's own, started again.
            std::fs::remove_dir_all(&making).map_err(|e| format!("{} can't be cleared away: {e}", making.display()))?;
        } else if std::fs::remove_dir(&making).is_err() {
            // Only an empty one is cleared away without the marker (one cut off before it was
            // written); one with anything in it may be someone's.
            return Err(format!("{} is in the way: move it, then extract again.", making.display()));
        }
    }
    // (What cannot be read for this is told of by the extraction itself.)
    if let Ok(bytes) = image.open().and_then(|mut disc| sb4_disc::extracted_size(disc.as_mut(), key.as_ref())) {
        room_for(bytes, dest)?;
    }
    let made = (|| {
        std::fs::create_dir_all(&making)?;
        std::fs::write(making.join(MARKER), format!("Extracted by the Cosmic Co-op launcher from {image}\n"))?;
        let summary = sb4_disc::extract_opened(image.open()?.as_mut(), key.as_ref(), &making, |done, total, _| {
            if progress(done, total) {
                Ok(())
            } else {
                Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "stopped").into())
            }
        })?;
        put_in_place(&making, dest, *replace)?;
        Ok::<_, sb4_disc::Error>(summary)
    })();
    made.map_err(|e| {
        let _ = std::fs::remove_dir_all(&making);
        match e {
            sb4_disc::Error::Io(e) if e.kind() == std::io::ErrorKind::Interrupted => "The extraction was stopped.".into(),
            // Reading the image or writing the folder: the system's words say which.
            sb4_disc::Error::Io(e) => {
                format!("The game couldn't be copied out of {image} into {}: {e}", dest.display())
            }
            sb4_disc::Error::Key(why) => format!("The game couldn't be read from the image: {why}."),
            sb4_disc::Error::Format(why) => format!("The disc image can't be read: {why}."),
        }
    })
}

/// An extraction running on a thread of its own, for the Game Files screen.
pub struct Job {
    pub image: Image,
    pub dest: PathBuf,
    /// The game folder set when it started: the one the extracted folder takes the place of,
    /// unless another was chosen while it ran.
    pub folder_before: Option<PathBuf>,
    done: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    result: Receiver<Result<ExtractSummary, String>>,
    /// A pretend job's sender, kept so that it never ends until stopped.
    #[cfg(test)]
    hold: Option<std::sync::mpsc::Sender<Result<ExtractSummary, String>>>,
}

impl Job {
    pub fn start(image: Image, key: Option<PathBuf>, dest: Dest) -> Job {
        let (done, total) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (send, result) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (counted, of, stopped, from, to) = (done.clone(), total.clone(), stop.clone(), image.clone(), dest.clone());
        let _ = std::thread::Builder::new().name("extract-disc".into()).spawn(move || {
            let outcome = run(&from, key.as_deref(), &to, |d, t| {
                counted.store(d, Ordering::Relaxed);
                of.store(t, Ordering::Relaxed);
                !stopped.load(Ordering::Relaxed)
            });
            let _ = send.send(outcome);
        });
        Job {
            image,
            dest: dest.folder,
            folder_before: None,
            done,
            total,
            stop,
            result,
            #[cfg(test)]
            hold: None,
        }
    }

    /// Stops the extraction and waits, up to `within`, for it to clear away what it wrote.
    /// Returns how it ended, or None when it had not by then.
    pub fn stop_and_wait(#[cfg_attr(not(test), allow(unused_mut))] mut self, within: Duration) -> Option<Result<ExtractSummary, String>> {
        self.stop.store(true, Ordering::Relaxed);
        #[cfg(test)]
        drop(self.hold.take());
        match self.result.recv_timeout(within) {
            Ok(outcome) => Some(outcome),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Err("The extraction stopped before it was done.".into())),
        }
    }

    /// An extraction that stays where it is, for the launcher's tests to draw.
    #[cfg(test)]
    pub fn pretend(image: PathBuf, dest: PathBuf, done: usize, total: usize) -> Job {
        let (send, result) = std::sync::mpsc::channel();
        Job {
            image: image.into(),
            dest,
            folder_before: None,
            done: Arc::new(AtomicUsize::new(done)),
            total: Arc::new(AtomicUsize::new(total)),
            stop: Arc::new(AtomicBool::new(false)),
            result,
            // Never sent on, and not closed until it is stopped: it never ends by itself.
            hold: Some(send),
        }
    }

    /// Ends a pretend job with `outcome`.
    #[cfg(test)]
    pub fn finish(&self, outcome: Result<ExtractSummary, String>) {
        if let Some(send) = &self.hold {
            let _ = send.send(outcome);
        }
    }

    /// Files written so far, and how many there are (0 until the disc's list is read).
    pub fn progress(&self) -> (usize, usize) {
        (self.done.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed))
    }

    /// What the extraction came to, once it has ended.
    pub fn finished(&self) -> Option<Result<ExtractSummary, String>> {
        match self.result.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("The extraction stopped before it was done.".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-launcher-extract-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_new_extraction_never_goes_into_a_folder_that_is_there() {
        let dir = scratch("names");
        assert_eq!(destination(&dir), dir.join("game-files"));
        std::fs::create_dir(dir.join("game-files")).unwrap();
        std::fs::create_dir(dir.join("game-files-2")).unwrap();
        assert_eq!(destination(&dir), dir.join("game-files-3"));
        assert_eq!(partial(&dir.join("game-files-3")), dir.join("game-files-3.partial"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_folder_that_came_meanwhile_is_only_replaced_where_it_may_be() {
        let dir = std::env::temp_dir().join(format!("sb4-extract-place-{}", std::process::id()));
        let (made, dest) = (dir.join("game.partial"), dir.join("game"));
        for folder in [&made, &dest] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("whose.txt"), folder.file_name().unwrap().to_str().unwrap()).unwrap();
        }
        let whose = || std::fs::read_to_string(dest.join("whose.txt")).unwrap();
        assert_eq!(put_in_place(&made, &dest, false).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert!(whose() == "game" && made.exists(), "the player's own folder stays");
        std::fs::create_dir(dest.join(OURS)).unwrap();
        std::fs::write(dest.join(OURS).join("hat.arc"), b"hat").unwrap();
        put_in_place(&made, &dest, true).unwrap();
        assert_eq!(whose(), "game.partial");
        assert!(dest.join(OURS).join("hat.arc").is_file(), "the characters are no part of the disc");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing is left beside it");

        // Ended between the two steps: the old one is back, and what the new one left goes.
        std::fs::rename(&dest, replaced(&dest)).unwrap();
        std::fs::create_dir(&made).unwrap();
        std::fs::write(made.join(MARKER), b"").unwrap();
        mend(&dest);
        assert_eq!(whose(), "game.partial");
        // Ended before the old one was gone.
        std::fs::create_dir(replaced(&dest)).unwrap();
        std::fs::create_dir(dir.join("game.partial.old-1")).unwrap();
        mend(&dest);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::fs::read_dir(&dir).unwrap().count() > 1 {
            assert!(std::time::Instant::now() < end, "what was left never went");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(whose(), "game.partial");
        // A folder of the `.partial` name that is someone's stays.
        std::fs::create_dir(&made).unwrap();
        std::fs::write(made.join("mine.txt"), b"").unwrap();
        mend(&dest);
        assert!(made.join("mine.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_extraction_leaves_nothing_and_says_why() {
        let dir = scratch("fails");
        // Not a disc image at all.
        let image = dir.join("notes.iso");
        std::fs::write(&image, vec![0u8; 0x1000]).unwrap();
        let dest = dir.join("game-files");
        let (at, into) = (Image::from(image.clone()), Dest::from(dest.clone()));
        let error = run(&at, None, &into, |_, _| true).unwrap_err();
        assert!(error.starts_with("The disc image can't be read"), "{error}");
        assert!(!dest.exists() && !partial(&dest).exists());
        // A folder of the `.partial` name that is not the launcher's is left alone.
        std::fs::create_dir(partial(&dest)).unwrap();
        std::fs::write(partial(&dest).join("mine.txt"), b"keep").unwrap();
        let mut wii = vec![0u8; 0x5_0000];
        wii[..6].copy_from_slice(b"SB4E01");
        wii[0x18..0x1C].copy_from_slice(&0x5D1C_9EA3u32.to_be_bytes());
        std::fs::write(&image, &wii).unwrap();
        assert_eq!(needs_key(&at), Ok(true), "an ISO keeps the game encrypted");
        let error = run(&at, None, &into, |_, _| true).unwrap_err();
        assert!(error.contains("choose its common key file"), "{error}");
        let key = dir.join("key.bin");
        std::fs::write(&key, [7u8; 16]).unwrap();
        let error = run(&at, Some(&key), &into, |_, _| true).unwrap_err();
        assert!(error.contains("is in the way"), "{error}");
        assert_eq!(std::fs::read(partial(&dest).join("mine.txt")).unwrap(), b"keep");
        // The launcher's own, left by an extraction cut off, is cleared and the error is the
        // image's own (this one has no partitions).
        std::fs::remove_file(partial(&dest).join("mine.txt")).unwrap();
        std::fs::write(partial(&dest).join(MARKER), b"").unwrap();
        let error = run(&at, Some(&key), &into, |_, _| true).unwrap_err();
        assert!(error.starts_with("The disc image can't be read"), "{error}");
        assert!(!dest.exists() && !partial(&dest).exists());
        // An empty one without the marker (cut off before the marker was written) is cleared too.
        std::fs::create_dir(partial(&dest)).unwrap();
        let error = run(&at, Some(&key), &into, |_, _| true).unwrap_err();
        assert!(error.starts_with("The disc image can't be read"), "{error}");
        assert!(!partial(&dest).exists());
        // A folder already at the destination is never extracted over.
        std::fs::create_dir(&dest).unwrap();
        assert!(run(&at, Some(&key), &into, |_, _| true).unwrap_err().contains("already there"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stopping_a_job_tells_its_thread_to_stop() {
        let job = Job::pretend(PathBuf::from("disc.rvz"), PathBuf::from("game-files"), 1, 2);
        let stop = job.stop.clone();
        assert!(job.finished().is_none(), "a pretend job does not end by itself");
        assert!(job.stop_and_wait(Duration::from_secs(1)).is_some());
        assert!(stop.load(Ordering::Relaxed));
    }

    /// With a real disc image (`SB4_TEST_IMAGE=<image>`, and `SB4_TEST_KEY=<key file>` for one
    /// that keeps the game encrypted): extracted as Extract Disc extracts it, on its thread, the
    /// folder is one the game can start from, with every file of its disc at its size.
    #[test]
    #[ignore]
    fn a_real_disc_image_becomes_a_whole_game_folder() {
        let Some(image) = std::env::var_os("SB4_TEST_IMAGE").map(PathBuf::from) else {
            eprintln!("skipped: SB4_TEST_IMAGE names no disc image");
            return;
        };
        let key = std::env::var_os("SB4_TEST_KEY").map(PathBuf::from);
        let dir = scratch("real");
        let dest = destination(&dir);
        // Stopped part of the way: nothing is left, and it says so.
        let job = Job::start(image.clone().into(), key.clone(), dest.clone().into());
        while job.progress().0 < 500 {
            assert!(job.finished().is_none(), "it ended before it was stopped");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let stopped = job.stop_and_wait(Duration::from_secs(60)).expect("it ends once stopped");
        assert_eq!(stopped.unwrap_err(), "The extraction was stopped.");
        assert!(!dest.exists() && !partial(&dest).exists());
        let job = Job::start(image.into(), key, dest.clone().into());
        let outcome = loop {
            if let Some(outcome) = job.finished() {
                break outcome;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let summary = outcome.unwrap();
        let (done, total) = job.progress();
        assert!(total > 3000 && done + 1 == total, "{done} of {total}");
        assert_eq!(summary.files, total);
        assert!(dest.is_dir() && !partial(&dest).exists());
        assert!(matches!(crate::gamefiles::check_extracted_dir(Some(&dest)), crate::gamefiles::Check::Good(_)));
        let game = crate::gamefiles::GameDir::locate(&dest).unwrap();
        assert_eq!(crate::gamefiles::missing_files(&game), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
