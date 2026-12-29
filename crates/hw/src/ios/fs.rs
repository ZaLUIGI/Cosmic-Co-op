//! Internal storage (`/dev/fs` and plain file paths), backed by a host folder.
//!
//! **Writes are whole or not at all.** The game writes its save in place: it opens the file,
//! writes all of it and closes it. Here a file opened for writing is a copy beside the real
//! one (`<name>.writing`); reads and writes through that handle go to the copy, and when the
//! game closes it the copy is flushed to the disk and renamed over the real file in one step.
//! A crash or a power cut at any point leaves the file either as it was or as the game wrote
//! it, never a mixture. A rename replaces its target the same way. Before the save is replaced,
//! the save as it was is handed to [`SaveBackups`]. A file open for writing cannot be deleted or
//! renamed, nor anything put in its place, until it is closed: its copy would otherwise put it
//! back where it was.
//!
//! **The game is told what it was told before there were copies.** Opening fails with "not
//! found" where opening the file itself did (it is marked read-only, the mode asks for
//! nothing, or it cannot be opened); a write that fails, a full disk's included, fails as it
//! did; closing a file is fine as it was, unless what was written could not be put in the
//! file's place at all, which is new. A file marked read-only is still replaced by a rename,
//! as it was. The new refusals are the ones above: a file open for writing is not deleted or
//! moved. A full disk is said in the log and kept for a crash report ([`crate::crash::note`]):
//! the file, the save included, stays as it was.

use super::{Buf, Device, Reply, err};
use crate::log_at;
use crate::saves::SaveBackups;
use sb4_runtime::Mem;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// Where the title's save folder (`/title/…/data`, in lower case) is kept instead, while a mod
/// that keeps a save of its own is on (Riivolution's `<savegame>`).
static SAVE_FOLDER: OnceLock<(String, PathBuf)> = OnceLock::new();

/// Keeps the storage's folder `title_data` (`/title/00010000/xxxxxxxx/data`) in `dir` from now
/// on; once, before the game starts.
pub fn keep_save_in(title_data: &str, dir: PathBuf) -> bool {
    SAVE_FOLDER.set((title_data.trim_end_matches('/').to_lowercase(), dir)).is_ok()
}

/// What the copy a file is written through is called: the file's own name and this.
pub const WRITING_SUFFIX: &str = ".writing";

/// A copy beside `host` that writes to it go through: one of its own for each time the file
/// is opened for writing (`<name>.<n>.writing`), so that two writers never share one.
fn writing_path(host: &Path) -> PathBuf {
    static OPENED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = host.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{n}{WRITING_SUFFIX}"));
    host.with_file_name(name)
}

/// The file `host` is: where a link leads, else itself.
fn link_target(host: &Path) -> PathBuf {
    let link = fs::symlink_metadata(host).is_ok_and(|meta| meta.file_type().is_symlink());
    link.then(|| fs::canonicalize(host).ok()).flatten().unwrap_or_else(|| host.to_path_buf())
}

/// Whether a host file name is one of those copies, which the game never sees.
fn is_writing_copy(name: &str) -> bool {
    name.ends_with(WRITING_SUFFIX)
}

/// Whether a host file name is one of those copies, of the file called `file`.
fn is_writing_copy_of(name: &str, file: &str) -> bool {
    let number = name.strip_suffix(WRITING_SUFFIX).and_then(|name| name.strip_prefix(file)?.strip_prefix('.'));
    number.is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

/// The files open for writing now (once for each time one is open), by host path.
static OPEN_FOR_WRITING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn open_for_writing() -> std::sync::MutexGuard<'static, Vec<PathBuf>> {
    OPEN_FOR_WRITING.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// When the storage was last changed.
static CHANGED: Mutex<Option<Instant>> = Mutex::new(None);

fn note_change() {
    *CHANGED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now());
}

/// Whether the game is in the middle of saving: it has a file open for writing, or has changed
/// the storage a moment ago (a save is several files, written one after another).
pub fn saving() -> bool {
    let changed = *CHANGED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    !open_for_writing().is_empty() || changed.is_some_and(|at| at.elapsed() < Duration::from_millis(250))
}

/// Whether `host`, or a file in it if it is a folder, is open for writing.
fn in_use(host: &Path) -> bool {
    open_for_writing().iter().any(|open| open.starts_with(host))
}

/// Copies the file `from` to `to`: by reading and writing it where the system's own way of copying
/// refuses, as some do on some drives, or when they are short of memory for it.
fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    match fs::copy(from, to) {
        Ok(_) => Ok(()),
        Err(e) if is_disk_full(&e) => Err(e),
        Err(_) => {
            fs::write(to, fs::read(from)?)?;
            // (What a copy has too; not worth failing for.)
            let _ = fs::metadata(from).and_then(|meta| fs::set_permissions(to, meta.permissions()));
            Ok(())
        }
    }
}

/// Puts the file `from` in the place of `to` in one step, whether or not `to` exists. Another
/// program reading `to` at that moment (a virus scanner, a backup tool) can make this fail for
/// an instant, so it is tried for a quarter of a second.
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    // A file never takes a folder's place, however long it is tried.
    if to.is_dir() && !from.is_dir() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "a folder is in the way"));
    }
    match replace_on_one_drive(from, to) {
        // A mod's own save folder can be on another drive than the storage, where the game makes
        // the save's picture file and moves it from: it is copied beside its place first.
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices && from.is_file() => {
            let copy = writing_path(to);
            let copied = copy_file(from, &copy).and_then(|()| OpenOptions::new().write(true).open(&copy)?.sync_all()).and_then(|()| replace_on_one_drive(&copy, to));
            if copied.is_err() {
                let _ = fs::remove_file(&copy);
                return copied;
            }
            // (The file is in its place, whether the one it was made from goes or not.)
            if let Err(e) = fs::remove_file(from) {
                log_at!(1, "[fs] {} was moved, but could not be taken away: {e}", from.display());
            }
            Ok(())
        }
        moved => moved,
    }
}

#[cfg(test)]
thread_local! {
    /// Tests have this folder be another drive, on their own thread.
    static OTHER_DRIVE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if OTHER_DRIVE.with_borrow(|other| other.as_ref().is_some_and(|other| from.starts_with(other) != to.starts_with(other))) {
        return Err(io::ErrorKind::CrossesDevices.into());
    }
    fs::rename(from, to)
}

fn replace_on_one_drive(from: &Path, to: &Path) -> io::Result<()> {
    // (Windows' words for a file another program has open, or has locked a part of, have no kind
    // of their own.)
    let held = |e: &io::Error| matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ResourceBusy) || (cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)));
    let mut tries = 0;
    loop {
        match rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if tries < 12 && held(&e) => {
                // A file marked read-only cannot be replaced on Windows: the mark comes off.
                // (It always could be: the old way deleted it first, mark or not.)
                if tries == 0
                    && let Ok(meta) = fs::metadata(to)
                    && meta.permissions().readonly()
                {
                    let mut permissions = meta.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    permissions.set_readonly(false);
                    let _ = fs::set_permissions(to, permissions);
                } else {
                    std::thread::sleep(Duration::from_millis(20));
                }
                tries += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Puts the file `from` in the place of `to`, which may be on another drive: no system moves a file there in one step, so it is
/// copied beside `to` first.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    match replace(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices && from.is_file() => {
            let copy = writing_path(to);
            let moved = fs::copy(from, &copy).and_then(|_| OpenOptions::new().write(true).open(&copy)?.sync_all()).and_then(|()| replace(&copy, to));
            // Whichever of the two is left over; the file is in its place, or as it was, either way.
            let _ = fs::remove_file(if moved.is_ok() { from } else { copy.as_path() });
            moved
        }
        moved => moved,
    }
}

/// The disk (or the player's quota on it) is full.
fn is_disk_full(e: &io::Error) -> bool {
    // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL, ERROR_DISK_QUOTA_EXCEEDED, in case they are not
    // given those kinds.
    matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) || (cfg!(windows) && matches!(e.raw_os_error(), Some(39 | 112 | 1295)))
}

#[cfg(test)]
thread_local! {
    /// Tests have the disk be full, on their own thread, while this is set.
    static DISK_FULL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A full disk, as the system gives it, when a test has asked for one.
fn full_disk_in_tests() -> io::Result<()> {
    #[cfg(test)]
    if DISK_FULL.with(std::cell::Cell::get) {
        return Err(if cfg!(windows) { io::Error::from_raw_os_error(112) } else { io::ErrorKind::StorageFull.into() });
    }
    Ok(())
}

/// Development aid, `SB4_DIE_IN_SAVE=<n>`: the program ends at once in the middle of the
/// game's nth save of the run, written and not yet put in the save's place, as a crash or a
/// power cut there would end it; to see that the save is then whole, as it was before.
fn die_in_save() {
    static SAVES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Some(nth) = std::env::var("SB4_DIE_IN_SAVE").ok().and_then(|n| n.parse::<u32>().ok()) else { return };
    if SAVES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 == nth {
        eprintln!("[fs] SB4_DIE_IN_SAVE: ending in the middle of save {nth}");
        std::process::exit(86);
    }
}

/// A copy this old was left by a crash: a write takes a moment, and a copy younger than this
/// may be one that another game running on the same storage is writing now.
const UNFINISHED_AFTER: Duration = Duration::from_secs(60);

/// Removes what a crash left of unfinished writes under `root`: the copies files are written
/// through, which were never put in their files' place.
pub fn remove_unfinished_writes(root: &Path) {
    remove_unfinished_writes_older_than(root, UNFINISHED_AFTER);
}

fn remove_unfinished_writes_older_than(root: &Path, age: Duration) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_unfinished_writes_older_than(&path, age);
        } else if is_writing_copy(&entry.file_name().to_string_lossy()) {
            remove_unfinished(&entry, age);
        } else if entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            // The copy of a file that is a link is made where the link leads, in a folder of the
            // player's own: only that file's copies are taken from there.
            let target = link_target(&path);
            let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else { continue };
            let Ok(beside) = fs::read_dir(folder) else { continue };
            for copy in beside.flatten().filter(|copy| target != path && is_writing_copy_of(&copy.file_name().to_string_lossy(), &name.to_string_lossy())) {
                remove_unfinished(&copy, age);
            }
        }
    }
}

/// Removes the unfinished copy `entry`, if it is as old as that.
fn remove_unfinished(entry: &fs::DirEntry, age: Duration) {
    let path = entry.path();
    let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|written| written.elapsed().is_ok_and(|since| since >= age));
    if old && fs::remove_file(&path).is_ok() {
        log_at!(1, "[fs] a write was never finished ({}); the file is as it was before", path.display());
    }
}

/// File-system error codes.
mod fs_err {
    pub const EINVAL: i32 = -101;
    pub const EEXIST: i32 = -105;
    pub const ENOENT: i32 = -106;
    /// The file is open (for writing, here).
    pub const EBUSY: i32 = -111;
}

mod ioctl {
    pub const GET_STATS: u32 = 2;
    pub const CREATE_DIR: u32 = 3;
    pub const READ_DIR: u32 = 4;
    pub const SET_ATTR: u32 = 5;
    pub const GET_ATTR: u32 = 6;
    pub const DELETE: u32 = 7;
    pub const RENAME: u32 = 8;
    pub const CREATE_FILE: u32 = 9;
    pub const GET_FILE_STATS: u32 = 11;
    pub const GET_USAGE: u32 = 12;
    pub const SHUTDOWN: u32 = 13;
}

/// The folder the game keeps its save in, when that is not the one in the storage.
struct Saves {
    /// Its path in the storage, and the real folder.
    path: String,
    folder: PathBuf,
    backups: Arc<SaveBackups>,
}

static SAVES: RwLock<Option<Saves>> = RwLock::new(None);

/// From now on the game finds `folder` at `path`.
pub(crate) fn keep_saves_in(path: String, folder: PathBuf, backups: Arc<SaveBackups>) {
    *SAVES.write().unwrap() = Some(Saves { path, folder, backups });
}

/// The backups of the save that is being played.
pub(crate) fn save_backups() -> Option<Arc<SaveBackups>> {
    SAVES.read().unwrap().as_ref().map(|saves| saves.backups.clone())
}

fn folder_within<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    path.strip_prefix(folder).filter(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Maps a storage path like `/title/00010000/…/data/save.bin` into the host folder. Returns
/// `None` for anything that would escape it.
pub fn host_path(root: &Path, path: &str) -> Option<PathBuf> {
    let saves = SAVES.read().unwrap();
    // The save the player picked comes before one a mod keeps.
    let picked = saves.as_ref().and_then(|saves| Some((&saves.folder, folder_within(path, &saves.path)?)));
    match picked {
        Some((folder, rest)) => host_path_in(folder, rest, None),
        None => host_path_in(root, path, SAVE_FOLDER.get()),
    }
}

/// [`host_path`], with the title's save folder kept elsewhere where `save` says.
fn host_path_in(root: &Path, path: &str, save: Option<&(String, PathBuf)>) -> Option<PathBuf> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.iter().any(|part| *part == "." || *part == ".." || part.contains(['\\', ':'])) {
        return None;
    }
    if let Some((folder, dir)) = save {
        let folder: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() >= folder.len() && parts.iter().zip(&folder).all(|(a, b)| a.eq_ignore_ascii_case(b)) {
            let mut out = dir.clone();
            out.extend(&parts[folder.len()..]);
            return Some(out);
        }
    }
    let mut out = root.to_path_buf();
    out.extend(&parts);
    Some(out)
}

/// The `/dev/fs` handle: directory and attribute operations.
pub struct FileSystem {
    pub root: PathBuf,
    /// Owner group reported for files: the title's two-character maker code.
    pub group_id: u16,
}

impl FileSystem {
    fn resolve(&self, mem: Mem, addr: u32) -> Result<(String, PathBuf), i32> {
        let path = mem.read_cstr(addr, 64);
        let host = host_path(&self.root, &path).ok_or(fs_err::EINVAL)?;
        Ok((path, host))
    }

    fn usage(dir: &Path) -> (u32, u32) {
        let (mut blocks, mut inodes) = (0u32, 1u32);
        if let Ok(read) = fs::read_dir(dir) {
            for entry in read.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let (b, i) = FileSystem::usage(&path);
                    blocks += b;
                    inodes += i;
                } else {
                    if is_writing_copy(&entry.file_name().to_string_lossy()) {
                        continue;
                    }
                    let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    blocks += len.div_ceil(0x4000) as u32;
                    inodes += 1;
                }
            }
        }
        (blocks, inodes)
    }

    /// Writes the attribute block: owner, group, path, permissions.
    fn write_attributes(&self, mem: Mem, out: Buf, path: &str) {
        let mut block = [0u8; 0x4C];
        block[0..4].copy_from_slice(&0x1000u32.to_be_bytes());
        block[4..6].copy_from_slice(&self.group_id.to_be_bytes());
        let name = path.as_bytes();
        block[6..6 + name.len().min(63)].copy_from_slice(&name[..name.len().min(63)]);
        block[0x46..0x49].copy_from_slice(&[3, 3, 3]); // read/write for owner, group, others
        mem.write_bytes(out.addr, &block[..(out.len as usize).min(0x4C)]);
    }
}

impl Device for FileSystem {
    fn ioctl(&mut self, mem: Mem, request: u32, input: Buf, output: Buf) -> Reply {
        let result = (|| -> Result<i32, i32> {
            match request {
                ioctl::GET_STATS => {
                    let stats: [u32; 7] = [0x4000, 0x5DEC, 0x1DD4, 0x10, 0x02F0, 0x146B, 0x0394];
                    for (i, value) in stats.iter().enumerate() {
                        mem.w32(output.addr + 4 * i as u32, *value);
                    }
                    Ok(err::OK)
                }
                ioctl::CREATE_DIR | ioctl::CREATE_FILE => {
                    let (path, host) = self.resolve(mem, input.addr + 6)?;
                    log_at!(2, "[fs] create {path}");
                    if host.exists() {
                        return Err(fs_err::EEXIST);
                    }
                    if host.parent().is_some_and(|p| !p.is_dir()) {
                        return Err(fs_err::ENOENT);
                    }
                    note_change();
                    let created =
                        if request == ioctl::CREATE_DIR { fs::create_dir(&host) } else { File::create(&host).map(drop) };
                    created.map(|_| err::OK).map_err(|e| {
                        // (Said, and kept for a crash report: the game only hears that it failed,
                        // and tells the player its save could not be made.)
                        let line = format!("[fs] {path} could not be made in {}: {e}", host.parent().unwrap_or(&host).display());
                        eprintln!("{line}");
                        crate::crash::note(line);
                        fs_err::EINVAL
                    })
                }
                ioctl::SET_ATTR => {
                    let (_, host) = self.resolve(mem, input.addr + 6)?;
                    if host.exists() { Ok(err::OK) } else { Err(fs_err::ENOENT) }
                }
                ioctl::GET_ATTR => {
                    let (path, host) = self.resolve(mem, input.addr)?;
                    if !host.exists() {
                        return Err(fs_err::ENOENT);
                    }
                    self.write_attributes(mem, output, &path);
                    Ok(err::OK)
                }
                ioctl::DELETE => {
                    let (path, host) = self.resolve(mem, input.addr)?;
                    log_at!(2, "[fs] delete {path}");
                    if in_use(&host) {
                        eprintln!("[fs] {path} is open for writing and is not deleted");
                        return Err(fs_err::EBUSY);
                    }
                    note_change();
                    let removed = if host.is_dir() { fs::remove_dir_all(&host) } else { fs::remove_file(&host) };
                    removed.map(|_| err::OK).map_err(|_| fs_err::ENOENT)
                }
                ioctl::RENAME => {
                    let (from, host_from) = self.resolve(mem, input.addr)?;
                    let (to, host_to) = self.resolve(mem, input.addr + 0x40)?;
                    log_at!(2, "[fs] rename {from} -> {to}");
                    if !host_from.exists() {
                        return Err(fs_err::ENOENT);
                    }
                    if in_use(&host_from) || in_use(&host_to) {
                        eprintln!("[fs] {from} or {to} is open for writing; nothing is moved");
                        return Err(fs_err::EBUSY);
                    }
                    note_change();
                    // A folder onto a file: the file goes first, as it always did (no one step
                    // does this).
                    if host_from.is_dir() && host_to.is_file() {
                        let _ = fs::remove_file(&host_to);
                    }
                    // In one step: the file there before is never gone without the new one
                    // in its place.
                    move_file(&host_from, &host_to).map(|_| err::OK).map_err(|e| {
                        eprintln!("[fs] {from} could not be moved to {to}: {e}");
                        fs_err::EINVAL
                    })
                }
                ioctl::SHUTDOWN => Ok(err::OK),
                _ => {
                    log_at!(1, "[fs] unhandled ioctl {request:#x}");
                    Err(fs_err::EINVAL)
                }
            }
        })();
        Reply::Now(result.unwrap_or_else(|e| e))
    }

    fn ioctlv(&mut self, mem: Mem, request: u32, inputs: &[Buf], outputs: &[Buf]) -> Reply {
        let result = (|| -> Result<i32, i32> {
            match request {
                ioctl::READ_DIR => {
                    let (path, host) = self.resolve(mem, inputs.first().ok_or(fs_err::EINVAL)?.addr)?;
                    let read = fs::read_dir(&host).map_err(|_| fs_err::ENOENT)?;
                    let mut names: Vec<String> = read
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .filter(|name| !is_writing_copy(name))
                        .collect();
                    names.sort();
                    log_at!(2, "[fs] read dir {path}: {} entries", names.len());
                    if let (Some(max), [list, count]) = (inputs.get(1), outputs) {
                        // With a buffer: names back to back, each NUL-terminated.
                        let max = mem.r32(max.addr) as usize;
                        let mut bytes = Vec::new();
                        let mut written = 0u32;
                        for name in names.iter().take(max) {
                            if bytes.len() + name.len() + 1 > list.len as usize {
                                break;
                            }
                            bytes.extend_from_slice(name.as_bytes());
                            bytes.push(0);
                            written += 1;
                        }
                        mem.write_bytes(list.addr, &bytes);
                        mem.w32(count.addr, written);
                    } else if let Some(count) = outputs.first() {
                        mem.w32(count.addr, names.len() as u32);
                    }
                    Ok(err::OK)
                }
                ioctl::GET_USAGE => {
                    let (_, host) = self.resolve(mem, inputs.first().ok_or(fs_err::EINVAL)?.addr)?;
                    if !host.is_dir() {
                        return Err(fs_err::ENOENT);
                    }
                    let (blocks, inodes) = FileSystem::usage(&host);
                    if let [b, i] = outputs {
                        mem.w32(b.addr, blocks);
                        mem.w32(i.addr, inodes);
                    }
                    Ok(err::OK)
                }
                _ => {
                    log_at!(1, "[fs] unhandled ioctlv {request:#x}");
                    Err(fs_err::EINVAL)
                }
            }
        })();
        Reply::Now(result.unwrap_or_else(|e| e))
    }
}

/// An open file in internal storage.
pub struct StorageFile {
    /// The file itself when only read; the copy beside it when opened for writing.
    file: Option<File>,
    /// Opened for reading too: a handle opened only for writing reads nothing, as it never did.
    readable: bool,
    /// Opened for writing: what closing it does.
    writing: Option<Writing>,
}

/// A file being written through a copy; it counts as open for writing until it is dropped.
struct Writing {
    /// The file as the game names it, the real file, and the copy.
    path: String,
    host: PathBuf,
    copy: PathBuf,
    /// The file that is replaced: `host`, or what it leads to where the player made it a link (to
    /// a synced folder, say), which stays one.
    target: PathBuf,
    /// Something was written.
    changed: bool,
    /// A write failed (or the copy could not be made): every write after it fails too, and
    /// closing the file leaves it as it was.
    failed: bool,
    /// The save's backups, when this file is the save.
    backups: Option<Arc<SaveBackups>>,
}

impl Writing {
    fn new(path: &str, host: PathBuf, copy: PathBuf, backups: Option<Arc<SaveBackups>>) -> Writing {
        open_for_writing().push(host.clone());
        let target = link_target(&host);
        Writing { path: path.to_string(), host, copy, target, changed: false, failed: false, backups }
    }

    /// What was written cannot be kept (`e`): says so, once, in the log, and for a full disk in
    /// a crash report too. `kept`: the file is still as it was before it was opened.
    fn fail(&mut self, e: &io::Error, kept: bool) {
        if std::mem::replace(&mut self.failed, true) {
            return;
        }
        let what = if self.backups.is_some() { "the save".to_string() } else { self.path.clone() };
        let after = if kept { " It is kept as it was." } else { "" };
        let line = if is_disk_full(e) { format!("{what} could not be written: the disk is full.{after}") } else { format!("{what} could not be written ({e}).{after}") };
        eprintln!("[fs] {line}");
        if is_disk_full(e) {
            crate::crash::note(line);
        }
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        note_change();
        let mut open = open_for_writing();
        if let Some(at) = open.iter().position(|path| *path == self.host) {
            open.swap_remove(at);
        }
    }
}

impl StorageFile {
    /// Opens `path` for reading (1), writing (2) or both (3). Returns the storage error code if
    /// it cannot be opened. `backups`: where the save as it was is kept before the game
    /// replaces it.
    pub fn open(root: &Path, path: &str, mode: u32, backups: Option<&Arc<SaveBackups>>) -> Result<StorageFile, i32> {
        let host = host_path(root, path).ok_or(fs_err::EINVAL)?;
        // Opened for neither reading nor writing, or not there: not found, as it always was.
        if mode & 3 == 0 || !host.is_file() || is_writing_copy(path) {
            return Err(fs_err::ENOENT);
        }
        if mode & 2 == 0 {
            let file = OpenOptions::new().read(true).open(&host).map_err(|_| fs_err::ENOENT)?;
            return Ok(StorageFile { file: Some(file), readable: true, writing: None });
        }
        // A file marked read-only is not opened for writing, as it never was.
        if fs::metadata(&host).is_ok_and(|meta| meta.permissions().readonly()) {
            eprintln!("[fs] {path} is marked read-only, so it is not written");
            return Err(fs_err::ENOENT);
        }
        // Written through a copy, which starts as the file is (the game may write only part).
        let backups = backups.filter(|b| b.covers(path)).cloned();
        let copy = writing_path(&link_target(&host));
        let opened = full_disk_in_tests().and_then(|()| copy_file(&host, &copy)).and_then(|()| OpenOptions::new().read(true).write(true).open(&copy));
        let readable = mode & 1 != 0;
        match opened {
            Ok(file) => Ok(StorageFile { file: Some(file), readable, writing: Some(Writing::new(path, host, copy, backups)) }),
            Err(e) => {
                let _ = fs::remove_file(&copy);
                StorageFile::without_copy(path, host, copy, backups, readable, &e)
            }
        }
    }

    /// The copy to write through could not be made (`e`). On a full disk the file opens as it
    /// did before there were copies, and every write to it fails as it did then, so the game
    /// hears what it heard then and the file stays as it was; anything else fails to open, as
    /// opening the file itself failed then.
    fn without_copy(path: &str, host: PathBuf, copy: PathBuf, backups: Option<Arc<SaveBackups>>, readable: bool, e: &io::Error) -> Result<StorageFile, i32> {
        if !is_disk_full(e) {
            eprintln!("[fs] {path} could not be opened for writing: {e}");
            return Err(fs_err::ENOENT);
        }
        let file = OpenOptions::new().read(true).open(&host).map_err(|_| fs_err::ENOENT)?;
        let mut writing = Writing::new(path, host, copy, backups);
        writing.fail(e, true);
        Ok(StorageFile { file: Some(file), readable, writing: Some(writing) })
    }

    /// Puts what was written in the file's place: flushed to the disk first, then in one step.
    fn finish(&mut self) -> io::Result<()> {
        let Some(mut writing) = self.writing.take() else { return Ok(()) };
        let file = self.file.take();
        // Nothing to put in its place: nothing written, or what was cannot be kept (said when
        // the write failed). Closing it is fine, as it was before.
        if !writing.changed || writing.failed {
            drop(file);
            let _ = fs::remove_file(&writing.copy);
            return Ok(());
        }
        // Whether the file itself has been written into (the last way out, below).
        let mut touched = false;
        let result = (|| {
            if let Some(file) = &file {
                file.sync_all()?;
            }
            drop(file);
            if let Some(backups) = &writing.backups {
                // Never in the save's way: what cannot be read is not backed up.
                if let (Ok(old), Ok(new)) = (fs::read(&writing.target), fs::read(&writing.copy)) {
                    backups.before_overwrite(&old, &new);
                }
                die_in_save();
            }
            match replace(&writing.copy, &writing.target) {
                Ok(()) => Ok(()),
                // The file cannot be replaced (something holds it open and will not let go):
                // written into it as it is, as before, rather than losing what was saved.
                Err(e) => {
                    eprintln!("[fs] {} could not be replaced in one step ({e}); writing into it", writing.path);
                    // Over what is there, then cut to length: emptying it first would leave
                    // nothing if the writing then failed.
                    let bytes = fs::read(&writing.copy)?;
                    let mut into = OpenOptions::new().write(true).open(&writing.target)?;
                    touched = true;
                    into.write_all(&bytes)?;
                    into.set_len(bytes.len() as u64)?;
                    into.sync_all()
                }
            }
        })();
        if let Err(e) = &result {
            writing.fail(e, !touched);
        }
        let _ = fs::remove_file(&writing.copy);
        result
    }
}

impl Drop for StorageFile {
    /// Let go without being closed (the game ended): what was being written is not put in the
    /// file's place, which stays as it was.
    fn drop(&mut self) {
        if let Some(writing) = self.writing.take() {
            self.file = None;
            let _ = fs::remove_file(&writing.copy);
        }
    }
}

impl Device for StorageFile {
    fn read(&mut self, mem: Mem, buf: Buf) -> Reply {
        let Some(file) = self.file.as_mut() else { return Reply::Now(fs_err::EINVAL) };
        if !self.readable {
            return Reply::Now(0);
        }
        let mut data = vec![0u8; buf.len as usize];
        let mut total = 0;
        while total < data.len() {
            match file.read(&mut data[total..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => total += n,
            }
        }
        mem.write_bytes(buf.addr, &data[..total]);
        Reply::Now(total as i32)
    }

    fn write(&mut self, mem: Mem, buf: Buf) -> Reply {
        let (Some(file), Some(writing)) = (self.file.as_mut(), self.writing.as_mut()) else { return Reply::Now(fs_err::EINVAL) };
        if writing.failed {
            return Reply::Now(fs_err::EINVAL);
        }
        let data = mem.read_bytes(buf.addr, buf.len);
        writing.changed = true;
        match full_disk_in_tests().and_then(|_| file.write_all(&data)) {
            Ok(()) => Reply::Now(buf.len as i32),
            Err(e) => {
                writing.fail(&e, true);
                Reply::Now(fs_err::EINVAL)
            }
        }
    }

    fn close(&mut self) -> i32 {
        // A failure is said where it happens.
        if self.finish().is_ok() { err::OK } else { fs_err::EINVAL }
    }

    fn seek(&mut self, offset: u32, whence: u32) -> Reply {
        let target = match whence {
            0 => SeekFrom::Start(offset as u64),
            1 => SeekFrom::Current(offset as i32 as i64),
            2 => SeekFrom::End(offset as i32 as i64),
            _ => return Reply::Now(fs_err::EINVAL),
        };
        let Some(file) = self.file.as_mut() else { return Reply::Now(fs_err::EINVAL) };
        match file.seek(target) {
            Ok(position) => Reply::Now(position as i32),
            Err(_) => Reply::Now(fs_err::EINVAL),
        }
    }

    fn ioctl(&mut self, mem: Mem, request: u32, _input: Buf, output: Buf) -> Reply {
        if request != ioctl::GET_FILE_STATS {
            return Reply::Now(fs_err::EINVAL);
        }
        let Some(file) = self.file.as_mut() else { return Reply::Now(fs_err::EINVAL) };
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let position = file.stream_position().unwrap_or(0);
        mem.w32(output.addr, size as u32);
        mem.w32(output.addr + 4, position as u32);
        Reply::Now(err::OK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A storage folder of its own for a test, with a `data` folder in it.
    fn storage(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("sb4-hw-fs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("data")).unwrap();
        fs::create_dir_all(root.join("tmp")).unwrap();
        root
    }

    /// The copies files are being written through in `dir`.
    fn copies(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| is_writing_copy(&p.to_string_lossy())).collect()
    }

    /// Guest memory the tests put their buffers in.
    const AT: u32 = 0x8010_0000;

    fn write(file: &mut StorageFile, mem: Mem, bytes: &[u8]) {
        mem.write_bytes(AT, bytes);
        assert!(matches!(file.write(mem, Buf { addr: AT, len: bytes.len() as u32 }), Reply::Now(n) if n == bytes.len() as i32));
    }

    #[test]
    fn the_game_is_saving_while_a_file_is_open_for_writing_and_a_moment_after() {
        let root = storage("saving");
        fs::write(root.join("data").join("a"), b"x").unwrap();
        drop(StorageFile::open(&root, "/data/a", 1, None).unwrap());
        assert!(!in_use(&root), "reading is not saving");
        let file = StorageFile::open(&root, "/data/a", 2, None).unwrap();
        assert!(in_use(&root) && saving());
        drop(file);
        assert!(!in_use(&root) && saving(), "another file of the save may follow");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_write_is_in_the_files_place_only_once_it_is_closed() {
        let (root, mem) = (storage("whole"), Mem::new());
        let save = root.join("data").join("save.bin");
        fs::write(&save, b"the old save, whole").unwrap();
        let mut file = StorageFile::open(&root, "/data/save.bin", 2, None).unwrap();
        write(&mut file, mem, b"THE NEW");
        // Half way (the game has written, not closed): the file is as it was.
        assert_eq!(fs::read(&save).unwrap(), b"the old save, whole");
        assert_eq!(copies(&root.join("data")).len(), 1);
        assert_eq!(file.close(), err::OK);
        // The game wrote the first seven bytes of the file it opened: the rest is kept.
        assert_eq!(fs::read(&save).unwrap(), b"THE NEW save, whole");
        assert!(copies(&root.join("data")).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_game_that_ends_in_the_middle_of_a_write_leaves_the_file_as_it_was() {
        let (root, mem) = (storage("ended"), Mem::new());
        let save = root.join("data").join("save.bin");
        fs::write(&save, b"the old save").unwrap();
        let mut file = StorageFile::open(&root, "/data/save.bin", 3, None).unwrap();
        write(&mut file, mem, b"half of the n");
        // Not closed: let go as the process ending lets go of it.
        drop(file);
        assert_eq!(fs::read(&save).unwrap(), b"the old save");
        assert!(copies(&root.join("data")).is_empty());
        // Killed outright, the copy stays behind; a later start clears it away, but not one
        // so fresh that another game on the same storage may be writing it now.
        fs::write(writing_path(&save), b"half of the n").unwrap();
        remove_unfinished_writes(&root);
        assert_eq!(copies(&root.join("data")).len(), 1);
        remove_unfinished_writes_older_than(&root, Duration::ZERO);
        assert!(copies(&root.join("data")).is_empty());
        assert_eq!(fs::read(&save).unwrap(), b"the old save");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_is_written_reads_back_through_the_same_handle_and_seeks_work() {
        let (root, mem) = (storage("readback"), Mem::new());
        let save = root.join("data").join("save.bin");
        fs::write(&save, b"0123456789").unwrap();
        let mut file = StorageFile::open(&root, "/data/save.bin", 3, None).unwrap();
        assert!(matches!(file.seek(4, 0), Reply::Now(4)));
        write(&mut file, mem, b"ab");
        assert!(matches!(file.seek(0, 0), Reply::Now(0)));
        assert!(matches!(file.read(mem, Buf { addr: AT + 0x100, len: 10 }), Reply::Now(10)));
        assert_eq!(mem.read_bytes(AT + 0x100, 10), b"0123ab6789");
        assert!(matches!(file.ioctl(mem, ioctl::GET_FILE_STATS, Buf { addr: 0, len: 0 }, Buf { addr: AT + 0x200, len: 8 }), Reply::Now(0)));
        assert_eq!((mem.r32(AT + 0x200), mem.r32(AT + 0x204)), (10, 10), "size and position");
        assert_eq!(file.close(), err::OK);
        assert_eq!(fs::read(&save).unwrap(), b"0123ab6789");
        // Opened for writing and closed with nothing written: untouched, and no copy left.
        let before = fs::metadata(&save).unwrap().modified().unwrap();
        let mut file = StorageFile::open(&root, "/data/save.bin", 2, None).unwrap();
        assert_eq!(file.close(), err::OK);
        assert_eq!(fs::metadata(&save).unwrap().modified().unwrap(), before);
        assert!(copies(&root.join("data")).is_empty());
        // A file only read is read where it is, and cannot be written.
        let mut file = StorageFile::open(&root, "/data/save.bin", 1, None).unwrap();
        mem.write_bytes(AT, b"zz");
        assert!(matches!(file.write(mem, Buf { addr: AT, len: 2 }), Reply::Now(code) if code < 0));
        assert!(copies(&root.join("data")).is_empty());
        assert_eq!(file.close(), err::OK);
        assert!(StorageFile::open(&root, "/data/none.bin", 2, None).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_save_as_it_was_is_backed_up_before_it_is_replaced() {
        let (root, mem) = (storage("backup"), Mem::new());
        let save = root.join("data").join("GameData.bin");
        fs::write(&save, b"before this play session").unwrap();
        fs::write(root.join("data").join("banner.bin"), b"picture").unwrap();
        let backups = Arc::new(SaveBackups::new(root.join("saves"), "/data/GameData.bin"));
        // Another file of the game's is not backed up.
        let mut banner = StorageFile::open(&root, "/data/banner.bin", 2, Some(&backups)).unwrap();
        write(&mut banner, mem, b"PICTURE");
        assert_eq!(banner.close(), err::OK);
        assert!(!root.join("saves").exists());
        let mut file = StorageFile::open(&root, "/data/GameData.bin", 2, Some(&backups)).unwrap();
        write(&mut file, mem, b"after  this play session");
        assert_eq!(file.close(), err::OK);
        assert_eq!(fs::read(&save).unwrap(), b"after  this play session");
        let kept: Vec<PathBuf> = fs::read_dir(root.join("saves")).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(kept[0].file_name().unwrap().to_string_lossy().starts_with(crate::saves::PREFIX));
        assert_eq!(fs::read(&kept[0]).unwrap(), b"before this play session");
        let _ = fs::remove_dir_all(&root);
    }

    /// Puts two paths where the rename request has them and makes it.
    fn rename(fs_device: &mut FileSystem, mem: Mem, from: &str, to: &str) -> i32 {
        mem.write_bytes(AT, &[0u8; 0x80]);
        mem.write_bytes(AT, from.as_bytes());
        mem.write_bytes(AT + 0x40, to.as_bytes());
        match fs_device.ioctl(mem, ioctl::RENAME, Buf { addr: AT, len: 0x80 }, Buf { addr: 0, len: 0 }) {
            Reply::Now(code) => code,
            Reply::Never => panic!("a rename answers"),
        }
    }

    #[test]
    fn a_rename_puts_the_file_in_the_place_of_the_one_there() {
        let (root, mem) = (storage("rename"), Mem::new());
        let mut device = FileSystem { root: root.clone(), group_id: 0x3031 };
        fs::write(root.join("tmp").join("banner.bin"), b"the new picture").unwrap();
        fs::write(root.join("data").join("banner.bin"), b"the old picture").unwrap();
        assert_eq!(rename(&mut device, mem, "/tmp/banner.bin", "/data/banner.bin"), err::OK);
        assert_eq!(fs::read(root.join("data").join("banner.bin")).unwrap(), b"the new picture");
        assert!(!root.join("tmp").join("banner.bin").exists());
        // Onto nothing, and from nothing.
        fs::write(root.join("tmp").join("a.bin"), b"a").unwrap();
        assert_eq!(rename(&mut device, mem, "/tmp/a.bin", "/data/a.bin"), err::OK);
        assert_eq!(fs::read(root.join("data").join("a.bin")).unwrap(), b"a");
        assert_eq!(rename(&mut device, mem, "/tmp/a.bin", "/data/b.bin"), fs_err::ENOENT);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_moved_to_a_mods_folder_on_another_drive_arrives_whole() {
        let root = storage("drives");
        let other = root.join("other");
        fs::create_dir_all(&other).unwrap();
        let (from, to) = (root.join("banner.bin"), other.join("banner.bin"));
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();
        OTHER_DRIVE.set(Some(other.clone()));
        let moved = replace(&from, &to);
        // A folder does not go from one drive to another in one step, and is left as it is.
        let folder = root.join("folder");
        fs::create_dir_all(&folder).unwrap();
        let refused = replace(&folder, &other.join("folder"));
        OTHER_DRIVE.set(None);
        moved.unwrap();
        assert_eq!((fs::read(&to).unwrap().as_slice(), from.exists()), (&b"new"[..], false));
        assert_eq!(copies(&other), Vec::<PathBuf>::new(), "and its copy is gone");
        assert!(refused.is_err() && folder.is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_another_program_has_open_for_a_moment_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = storage("held");
        let (from, to) = (root.join("a.bin"), root.join("b.bin"));
        fs::write(&from, b"new").unwrap();
        // Open to read, and to nobody who would move it: Windows' sharing violation.
        let held = OpenOptions::new().read(true).share_mode(1).open(&from).unwrap();
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(held);
        });
        replace(&from, &to).unwrap();
        letting_go.join().unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_save_that_is_a_link_stays_one_and_what_it_leads_to_is_written() {
        let root = storage("link");
        let elsewhere = root.with_file_name(format!("{}-synced", root.file_name().unwrap().to_string_lossy()));
        let _ = fs::remove_dir_all(&elsewhere);
        fs::create_dir_all(&elsewhere).unwrap();
        let synced = elsewhere.join("synced.bin");
        fs::write(&synced, b"old").unwrap();
        let link = root.join("save.bin");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&synced, &link).unwrap();
        // (Windows lets not every account make one.)
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(&synced, &link).is_err() {
            return;
        }
        #[cfg(any(unix, windows))]
        {
            let mut file = StorageFile::open(&root, "/save.bin", 2, None).unwrap();
            assert!(in_use(&link), "by the name the game knows it");
            write(&mut file, Mem::new(), b"new");
            assert_eq!(file.close(), err::OK);
            assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            assert_eq!(fs::read(&synced).unwrap(), b"new");
            // What a crash leaves beside the file is found there, and nothing else is touched.
            let left = elsewhere.join(format!("synced.bin.12{WRITING_SUFFIX}"));
            let theirs = [elsewhere.join(format!("other.bin.12{WRITING_SUFFIX}")), elsewhere.join(format!("synced.bin.mine{WRITING_SUFFIX}"))];
            for file in theirs.iter().chain([&left]) {
                fs::write(file, b"half").unwrap();
            }
            remove_unfinished_writes(&root);
            assert!(left.is_file(), "too new to be a crash's");
            remove_unfinished_writes_older_than(&root, Duration::ZERO);
            assert!(!left.exists() && theirs.iter().all(|file| file.is_file()));
            assert_eq!(fs::read(&synced).unwrap(), b"new");
        }
        let _ = fs::remove_dir_all(&elsewhere);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_copies_files_are_written_through_are_not_the_games_to_see() {
        let (root, mem) = (storage("hidden"), Mem::new());
        let mut device = FileSystem { root: root.clone(), group_id: 0x3031 };
        fs::write(root.join("data").join("save.bin"), b"save").unwrap();
        let _open = StorageFile::open(&root, "/data/save.bin", 2, None).unwrap();
        let copy = copies(&root.join("data")).pop().expect("a copy while it is open");
        // The folder's list: one file.
        mem.write_bytes(AT, b"/data\0");
        let (inputs, outputs) = ([Buf { addr: AT, len: 6 }], [Buf { addr: AT + 0x40, len: 4 }]);
        assert!(matches!(device.ioctlv(mem, ioctl::READ_DIR, &inputs, &outputs), Reply::Now(0)));
        assert_eq!(mem.r32(AT + 0x40), 1);
        assert_eq!(FileSystem::usage(&root.join("data")), (1, 2), "one block, the folder and the file");
        let guest_name = format!("/data/{}", copy.file_name().unwrap().to_string_lossy());
        assert!(StorageFile::open(&root, &guest_name, 1, None).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn two_writers_of_one_file_each_have_their_own_copy_and_the_last_to_close_wins() {
        let (root, mem) = (storage("two"), Mem::new());
        let save = root.join("data").join("save.bin");
        fs::write(&save, b"0000").unwrap();
        let mut first = StorageFile::open(&root, "/data/save.bin", 2, None).unwrap();
        write(&mut first, mem, b"11");
        let mut second = StorageFile::open(&root, "/data/save.bin", 2, None).unwrap();
        write(&mut second, mem, b"2");
        assert_eq!(copies(&root.join("data")).len(), 2);
        assert_eq!(first.close(), err::OK);
        assert_eq!(fs::read(&save).unwrap(), b"1100");
        assert_eq!(second.close(), err::OK);
        assert_eq!(fs::read(&save).unwrap(), b"2000", "the second saw the file as it was when it opened it");
        assert!(copies(&root.join("data")).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_read_only_file_is_still_replaced_and_a_folder_never_is() {
        let (root, mem) = (storage("readonly"), Mem::new());
        let mut device = FileSystem { root: root.clone(), group_id: 0x3031 };
        let target = root.join("data").join("banner.bin");
        fs::write(&target, b"old").unwrap();
        let mut permissions = fs::metadata(&target).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&target, permissions).unwrap();
        fs::write(root.join("tmp").join("banner.bin"), b"new").unwrap();
        assert_eq!(rename(&mut device, mem, "/tmp/banner.bin", "/data/banner.bin"), err::OK);
        assert_eq!(fs::read(&target).unwrap(), b"new");
        // Onto a folder: refused at once, and the file stays where it was.
        fs::write(root.join("tmp").join("a.bin"), b"a").unwrap();
        let started = std::time::Instant::now();
        assert_eq!(rename(&mut device, mem, "/tmp/a.bin", "/data"), fs_err::EINVAL);
        assert!(started.elapsed() < Duration::from_millis(100));
        assert!(root.join("tmp").join("a.bin").is_file() && root.join("data").is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    /// Puts a path where the delete request has it and makes it.
    fn delete(fs_device: &mut FileSystem, mem: Mem, path: &str) -> i32 {
        mem.write_bytes(AT, &[0u8; 0x40]);
        mem.write_bytes(AT, path.as_bytes());
        match fs_device.ioctl(mem, ioctl::DELETE, Buf { addr: AT, len: 0x40 }, Buf { addr: 0, len: 0 }) {
            Reply::Now(code) => code,
            Reply::Never => panic!("a delete answers"),
        }
    }

    #[test]
    fn a_file_open_for_writing_is_neither_deleted_nor_moved_nor_replaced_until_closed() {
        let (root, mem) = (storage("in-use"), Mem::new());
        let mut device = FileSystem { root: root.clone(), group_id: 0x3031 };
        let save = root.join("data").join("save.bin");
        fs::write(&save, b"old").unwrap();
        fs::write(root.join("tmp").join("other.bin"), b"other").unwrap();
        let mut file = StorageFile::open(&root, "/data/save.bin", 2, None).unwrap();
        write(&mut file, mem, b"new");
        // Refused: deleting it or its folder, moving it away, moving another file onto it.
        assert_eq!(delete(&mut device, mem, "/data/save.bin"), fs_err::EBUSY);
        assert_eq!(delete(&mut device, mem, "/data"), fs_err::EBUSY);
        assert_eq!(rename(&mut device, mem, "/data/save.bin", "/data/moved.bin"), fs_err::EBUSY);
        assert_eq!(rename(&mut device, mem, "/tmp/other.bin", "/data/save.bin"), fs_err::EBUSY);
        assert_eq!(fs::read(&save).unwrap(), b"old");
        assert!(root.join("tmp").join("other.bin").is_file());
        // Closed, what was written is in its place, and the file is the game's to delete.
        assert_eq!(file.close(), err::OK);
        assert_eq!(fs::read(&save).unwrap(), b"new");
        assert_eq!(delete(&mut device, mem, "/data/save.bin"), err::OK);
        assert!(!save.exists());
        // A handle let go of without being closed no longer counts either.
        fs::write(&save, b"old").unwrap();
        drop(StorageFile::open(&root, "/data/save.bin", 2, None).unwrap());
        assert_eq!(rename(&mut device, mem, "/data/save.bin", "/data/moved.bin"), err::OK);
        // A file only read is no hindrance.
        let read = StorageFile::open(&root, "/data/moved.bin", 1, None).unwrap();
        assert_eq!(rename(&mut device, mem, "/data/moved.bin", "/data/save.bin"), err::OK);
        drop(read);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn opening_fails_with_the_codes_it_always_had() {
        let (root, mem) = (storage("codes"), Mem::new());
        let save = root.join("data").join("save.bin");
        fs::write(&save, b"save").unwrap();
        assert_eq!(StorageFile::open(&root, "/data/none.bin", 2, None).err(), Some(fs_err::ENOENT));
        assert_eq!(StorageFile::open(&root, "/data", 2, None).err(), Some(fs_err::ENOENT), "a folder");
        assert_eq!(StorageFile::open(&root, "/../save.bin", 2, None).err(), Some(fs_err::EINVAL));
        assert_eq!(StorageFile::open(&root, "/data/save.bin", 0, None).err(), Some(fs_err::ENOENT), "asked for nothing");
        // Marked read-only: read, not written, and no copy made.
        let mut permissions = fs::metadata(&save).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&save, permissions.clone()).unwrap();
        for mode in [2, 3] {
            assert_eq!(StorageFile::open(&root, "/data/save.bin", mode, None).err(), Some(fs_err::ENOENT));
        }
        assert!(copies(&root.join("data")).is_empty());
        let mut read = StorageFile::open(&root, "/data/save.bin", 1, None).unwrap();
        assert!(matches!(read.read(mem, Buf { addr: AT, len: 4 }), Reply::Now(4)));
        drop(read);
        // A folder moved onto a file takes its place, as it did.
        let mut device = FileSystem { root: root.clone(), group_id: 0x3031 };
        fs::create_dir_all(root.join("tmp").join("dir")).unwrap();
        fs::write(root.join("data").join("plain.bin"), b"plain").unwrap();
        assert_eq!(rename(&mut device, mem, "/tmp/dir", "/data/plain.bin"), err::OK);
        assert!(root.join("data").join("plain.bin").is_dir());
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&save, permissions).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_handle_opened_only_for_writing_reads_nothing_as_before() {
        let (root, mem) = (storage("write-only"), Mem::new());
        fs::write(root.join("data").join("save.bin"), b"save").unwrap();
        let mut file = StorageFile::open(&root, "/data/save.bin", 2, None).unwrap();
        assert!(matches!(file.read(mem, Buf { addr: AT, len: 4 }), Reply::Now(0)));
        write(&mut file, mem, b"SA");
        assert_eq!(file.close(), err::OK);
        assert_eq!(fs::read(root.join("data").join("save.bin")).unwrap(), b"SAve");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn on_a_full_disk_the_save_stays_as_it_was_and_the_log_and_a_crash_report_say_why() {
        let (root, mem) = (storage("full"), Mem::new());
        let save = root.join("data").join("GameData.bin");
        fs::write(&save, b"before this play session").unwrap();
        let backups = Arc::new(SaveBackups::new(root.join("saves"), "/data/GameData.bin"));
        let full = |on: bool| DISK_FULL.with(|full| full.set(on));
        // No room for the copy: it opens, as it did, and every write fails, as it did.
        full(true);
        let mut file = StorageFile::open(&root, "/data/GameData.bin", 3, Some(&backups)).unwrap();
        full(false);
        mem.write_bytes(AT, b"after");
        assert!(matches!(file.write(mem, Buf { addr: AT, len: 5 }), Reply::Now(fs_err::EINVAL)));
        assert!(matches!(file.read(mem, Buf { addr: AT, len: 6 }), Reply::Now(6)), "still read");
        assert_eq!(file.close(), err::OK, "closing is fine, as it was");
        assert_eq!(fs::read(&save).unwrap(), b"before this play session");
        assert!(copies(&root.join("data")).is_empty());
        assert!(!root.join("saves").exists(), "nothing replaced, nothing backed up");
        let said = "the save could not be written: the disk is full. It is kept as it was.";
        assert!(crate::crash::notes().iter().any(|note| note == said), "{:?}", crate::crash::notes());
        // Room for the copy, none for what is written into it: the same, from that write on.
        let mut file = StorageFile::open(&root, "/data/GameData.bin", 2, Some(&backups)).unwrap();
        write(&mut file, mem, b"AFTER");
        full(true);
        assert!(matches!(file.write(mem, Buf { addr: AT, len: 5 }), Reply::Now(fs_err::EINVAL)));
        full(false);
        assert!(matches!(file.write(mem, Buf { addr: AT, len: 5 }), Reply::Now(fs_err::EINVAL)), "nothing after it either");
        assert_eq!(file.close(), err::OK);
        assert_eq!(fs::read(&save).unwrap(), b"before this play session");
        assert!(copies(&root.join("data")).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn host_paths_stay_inside_the_root() {
        let root = Path::new("nand");
        assert_eq!(host_path(root, "/title/0001/data"), Some(root.join("title").join("0001").join("data")));
        assert_eq!(host_path(root, "/../secret"), None);
        assert_eq!(host_path(root, "/a/c:evil"), None);
    }

    #[test]
    fn a_mods_own_save_folder_is_used_for_the_titles_and_nothing_else() {
        let root = Path::new("nand");
        let save = ("/title/00010000/53423445/data".to_string(), PathBuf::from("mod").join("save"));
        let at = |path: &str| host_path_in(root, path, Some(&save));
        assert_eq!(at("/title/00010000/53423445/data/GameData.bin"), Some(PathBuf::from("mod").join("save").join("GameData.bin")));
        assert_eq!(at("/title/00010000/53423445/DATA"), Some(PathBuf::from("mod").join("save")));
        assert_eq!(at("/title/00010000/53423445/content/title.tmd"), Some(root.join("title").join("00010000").join("53423445").join("content").join("title.tmd")));
        assert_eq!(at("/title/00010000/53423445/data2"), Some(root.join("title").join("00010000").join("53423445").join("data2")));
        assert_eq!(at("/shared2/sys/SYSCONF"), Some(root.join("shared2").join("sys").join("SYSCONF")));
        assert_eq!(at("/title/00010000/53423445/data/../../x"), None);
    }
}
