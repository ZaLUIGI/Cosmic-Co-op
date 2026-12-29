//! Sending a folder to the system's bin: the Recycle Bin on Windows, the Trash elsewhere. What
//! goes there can be got back from there, so a mod uninstalled by mistake (and the save it may
//! keep in its folder) is not lost.

use std::io;
use std::path::{Path, PathBuf};

/// The bin's name as the system calls it, for what the launcher says.
pub fn bin_name() -> &'static str {
    if cfg!(windows) { "Recycle Bin" } else { "Trash" }
}

/// Whether the system has a bin. Android's holds pictures and films only: there a folder is
/// deleted, and the question says so.
pub const HAS_BIN: bool = cfg!(not(target_os = "android"));

/// Moves `path` (a file or a folder) to the system's bin.
pub fn to_bin(path: &Path) -> io::Result<()> {
    if !path.exists() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is not there", path.display())));
    }
    platform::to_bin(path)
}

#[cfg(windows)]
mod platform {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW};

    pub fn to_bin(path: &Path) -> io::Result<()> {
        // The shell wants a whole path, ended by two zeros (it takes a list of them), and none
        // of the `\\?\` form.
        let whole = std::path::absolute(path)?;
        let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let mut from: Vec<u16> = whole.as_os_str().encode_wide().collect();
        if from.starts_with(&wide(r"\\?\UNC\")) {
            // `\\?\UNC\server\share\...` is `\\server\share\...`.
            from.splice(..8, wide(r"\\"));
        } else if from.starts_with(&wide(r"\\?\")) {
            from.drain(..4);
        }
        from.extend([0, 0]);
        // Recycled, with no questions; where it cannot be (a drive with no Recycle Bin), Windows
        // asks before it deletes for good instead.
        let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING;
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: std::ptr::null(),
            fFlags: flags as u16,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        // SAFETY: `op` is a valid SHFILEOPSTRUCTW whose `pFrom` points at a double-zero-ended
        // wide string that outlives the call; the other pointers are null, as FO_DELETE allows.
        let code = unsafe { SHFileOperationW(&mut op) };
        if code != 0 {
            return Err(io::Error::other(format!("Windows could not move it to the Recycle Bin (code {code:#x})")));
        }
        if op.fAnyOperationsAborted != 0 || path.exists() {
            return Err(io::Error::other("it was not moved to the Recycle Bin"));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::io;
    use std::path::Path;

    /// Into the user's Trash folder, by a name of its own there: Finder shows it, and it can be
    /// dragged back out.
    pub fn to_bin(path: &Path) -> io::Result<()> {
        let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("no home folder"))?;
        let trash = std::path::PathBuf::from(home).join(".Trash");
        std::fs::create_dir_all(&trash)?;
        let to = super::free_name(&trash, path)?;
        match std::fs::rename(path, to) {
            // On another drive than the home folder: into that drive's own Trash, where Finder shows
            // it with the others.
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                use std::os::unix::fs::DirBuilderExt;
                let path = super::whole_path(path)?;
                // SAFETY: `getuid` has no preconditions and cannot fail.
                let uid = unsafe { libc::getuid() };
                let trash = super::drive_top(&path)?.join(".Trashes").join(uid.to_string());
                let cannot = |e: io::Error| io::Error::new(e.kind(), format!("it is on another drive, whose Trash can't be used ({e}): move {} to the Trash in Finder", path.display()));
                std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&trash).map_err(cannot)?;
                std::fs::rename(&path, super::free_name(&trash, &path)?).map_err(cannot)
            }
            done => done,
        }
    }
}

#[cfg(target_os = "android")]
mod platform {
    use std::io;
    use std::path::Path;

    pub fn to_bin(path: &Path) -> io::Result<()> {
        if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod platform {
    use std::io;
    use std::path::{Path, PathBuf};

    /// Into the desktop's Trash (freedesktop.org's), where the file managers show it and can
    /// put it back. What is on another drive than the home folder (an SD card, a games drive)
    /// goes into that drive's own, at its top, as the spec has it: it cannot be moved across.
    pub fn to_bin(path: &Path) -> io::Result<()> {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .ok_or_else(|| io::Error::other("no home folder"))?;
        match super::to_free_desktop_trash(&data.join("Trash"), path, &deletion_date(), None) {
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                // SAFETY: `getuid` has no preconditions and cannot fail.
                let uid = unsafe { libc::getuid() };
                let path = &super::whole_path(path)?;
                let top = super::drive_top(path)?;
                let trash = top.join(format!(".Trash-{uid}"));
                {
                    use std::os::unix::fs::DirBuilderExt;
                    match std::fs::DirBuilder::new().mode(0o700).create(&trash) {
                        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                        _ => {}
                    }
                }
                super::to_free_desktop_trash(&trash, path, &deletion_date(), Some(&top))
            }
            other => other,
        }
    }

    /// Now, as the Trash's notes write it (local time, `YYYY-MM-DDThh:mm:ss`).
    fn deletion_date() -> String {
        // SAFETY: `time` with a null pointer and `localtime_r` with valid pointers to locals
        // have no other preconditions.
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&now, &mut tm).is_null() {
                return "1970-01-01T00:00:00".into();
            }
            format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
        }
    }
}

/// `path` with the links in the folders above it followed: a mods folder that is a link to another
/// drive is on that drive, and the folders above the link are not. (`path` itself may be a link,
/// which is what is moved then.)
#[cfg(unix)]
#[cfg_attr(target_os = "android", allow(dead_code))]
fn whole_path(path: &Path) -> io::Result<PathBuf> {
    let whole = std::path::absolute(path)?;
    match (whole.parent(), whole.file_name()) {
        (Some(folder), Some(name)) => Ok(std::fs::canonicalize(folder)?.join(name)),
        _ => Err(io::Error::other("no folder")),
    }
}

/// The top folder of the drive `path` (a [`whole_path`]) is on: the last folder up from it on the
/// same device.
#[cfg(unix)]
#[cfg_attr(target_os = "android", allow(dead_code))]
fn drive_top(path: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let mut top = path.parent().ok_or_else(|| io::Error::other("no folder"))?.to_path_buf();
    let device = std::fs::metadata(&top)?.dev();
    while let Some(up) = top.parent() {
        if std::fs::metadata(up)?.dev() != device {
            break;
        }
        top = up.to_path_buf();
    }
    Ok(top)
}

/// The names for `path` in a bin, first to last: its own, then with " 2", " 3"... after it.
fn names(path: &Path) -> io::Result<impl Iterator<Item = String>> {
    let name = path.file_name().ok_or_else(|| io::Error::other("no name"))?.to_string_lossy().into_owned();
    Ok((1..10_000).map(move |n| if n == 1 { name.clone() } else { format!("{name} {n}") }))
}

/// Whether something (a file, a folder, a link) is at `path`.
fn taken(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// A name in `folder` for `path` that nothing there has.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn free_name(folder: &Path, path: &Path) -> io::Result<PathBuf> {
    names(path)?.map(|n| folder.join(n)).find(|p| !taken(p)).ok_or_else(|| io::Error::other("the bin has too many of that name"))
}

/// Moves `path` into the freedesktop.org Trash at `trash` (`files` and `info` in it), with the
/// note of where it was and when (`date`) that puts it back. `top`: the top folder of the drive
/// whose own Trash it is, which the note says where it was from (the spec has file managers
/// read a whole path only in the home folder's).
#[cfg_attr(any(not(unix), target_os = "macos", target_os = "android"), allow(dead_code))]
fn to_free_desktop_trash(trash: &Path, path: &Path, date: &str, top: Option<&Path>) -> io::Result<()> {
    let (files, info) = (trash.join("files"), trash.join("info"));
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let mut whole = std::path::absolute(path)?;
    if let Some(from_top) = top.and_then(|top| whole.strip_prefix(top).ok()) {
        whole = from_top.to_path_buf();
    }
    // A name free in both `files` and `info` (a note left of something gone keeps its name);
    // the note first, made so that no other one has its name (as the spec asks); the folder
    // follows it.
    let mut found = None;
    for name in names(path)? {
        let (to, note) = (files.join(&name), info.join(format!("{name}.trashinfo")));
        if taken(&to) || taken(&note) {
            continue;
        }
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&note) {
            Ok(mut file) => {
                use std::io::Write;
                if let Err(e) = write!(file, "[Trash Info]\nPath={}\nDeletionDate={date}\n", escaped(&whole.to_string_lossy())) {
                    drop(file);
                    let _ = std::fs::remove_file(&note);
                    return Err(e);
                }
                found = Some((to, note));
                break;
            }
            // Made by another in the meantime: the next name.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    let (to, note) = found.ok_or_else(|| io::Error::other("the Trash has too many of that name"))?;
    if let Err(e) = std::fs::rename(path, &to) {
        let _ = std::fs::remove_file(&note);
        return Err(e);
    }
    Ok(())
}

/// `path` as a Trash note writes it: percent-escaped, as in a URL, except for `/`.
#[cfg_attr(any(not(unix), target_os = "macos", target_os = "android"), allow(dead_code))]
fn escaped(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_goes_to_a_free_desktop_trash_with_its_note_and_a_name_of_its_own() {
        let dir = std::env::temp_dir().join(format!("sb4-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let trash = dir.join("Trash");
        for round in 1..=2 {
            let one = dir.join("mods").join("My Mod");
            std::fs::create_dir_all(one.join("riivolution")).unwrap();
            std::fs::write(one.join("riivolution/mod.xml"), format!("{round}")).unwrap();
            to_free_desktop_trash(&trash, &one, "2026-12-18T20:00:00", None).unwrap();
            assert!(!one.exists());
            // The second gets a name of its own beside the first.
            let name = if round == 1 { "My Mod".to_string() } else { "My Mod 2".to_string() };
            assert_eq!(std::fs::read_to_string(trash.join("files").join(&name).join("riivolution/mod.xml")).unwrap(), format!("{round}"));
            let note = std::fs::read_to_string(trash.join("info").join(format!("{name}.trashinfo"))).unwrap();
            assert!(note.starts_with("[Trash Info]\nPath=") && note.contains("My%20Mod") && note.ends_with("DeletionDate=2026-12-18T20:00:00\n"), "{note}");
        }
        // A note left of something no longer there keeps its name: the next is taken.
        std::fs::write(trash.join("info/Old Mod.trashinfo"), "[Trash Info]\n").unwrap();
        let old = dir.join("mods").join("Old Mod");
        std::fs::create_dir_all(&old).unwrap();
        to_free_desktop_trash(&trash, &old, "2026-12-18T20:00:00", None).unwrap();
        assert!(trash.join("files/Old Mod 2").is_dir() && trash.join("info/Old Mod 2.trashinfo").is_file());
        assert!(!trash.join("files/Old Mod").exists());
        // In a drive's own Trash, where it was from the drive's top.
        let drive = dir.join(".Trash-1000");
        let third = dir.join("mods").join("Third");
        std::fs::create_dir_all(&third).unwrap();
        to_free_desktop_trash(&drive, &third, "2026-12-18T20:00:00", Some(&dir)).unwrap();
        let note = std::fs::read_to_string(drive.join("info/Third.trashinfo")).unwrap();
        let from_top = escaped(&Path::new("mods").join("Third").to_string_lossy());
        assert!(note.starts_with(&format!("[Trash Info]\nPath={from_top}\n")), "{note}");
        assert!(to_bin(&dir.join("mods/none")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
