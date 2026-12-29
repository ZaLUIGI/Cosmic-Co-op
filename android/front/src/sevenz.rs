//! Unpacking a 7z mod on Android, which has none of the programs `mod_install` runs for one
//! (7-Zip, bsdtar): sevenz-rust2 here, with the checks `mod_install` makes of a zip. Every name
//! is checked before anything is written (none may leave the folder, none may be a link), the
//! archive may hold at most [`MAX_FILES`] and unpack to at most [`MAX_BYTES`], and each file's
//! size is checked as it is written, not trusted.

use std::io::Read;
use std::path::{Path, PathBuf};

use sevenz_rust2::{ArchiveEntry, ArchiveReader, EntryDecision, Password};

use sb4_launcher::mod_install::STOPPED;

/// As `mod_install`'s: the game's largest level packs on GameBanana are a few hundred MB.
pub(crate) const MAX_BYTES: u64 = 4 << 30;
pub(crate) const MAX_FILES: usize = 50_000;
/// For each decoder's dictionary: 7-Zip's strongest preset takes 64 MiB, and one far past that
/// would only run the app out of memory.
const MEMORY_LIMIT_KB: usize = 512 * 1024;

/// Windows attribute bits 7-Zip sets: a link on Windows, and Unix mode bits in the high half.
const REPARSE_POINT: u32 = 0x400;
const UNIX_EXTENSION: u32 = 0x8000;
const UNIX_TYPE: u32 = 0o170_000;
const UNIX_LINK: u32 = 0o120_000;

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// Where an entry named `name` goes under the folder: `None` when the name leaves it (absolute,
/// `..`, a drive) or names nothing.
pub(crate) fn inside(name: &str) -> Option<PathBuf> {
    if name.starts_with(['/', '\\']) {
        return None;
    }
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            part if part.contains(':') => return None,
            part => path.push(part),
        }
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

fn is_link(entry: &ArchiveEntry) -> bool {
    let a = entry.windows_attributes;
    entry.has_windows_attributes && (a & REPARSE_POINT != 0 || (a & UNIX_EXTENSION != 0 && (a >> 16) & UNIX_TYPE == UNIX_LINK))
}

/// Unpacks the 7z `archive` into the empty folder `to`, stopped as soon as `stop` says so.
pub fn unpack(archive: &Path, to: &Path, stop: &dyn Fn() -> bool) -> Result<(), String> {
    let name = file_name(archive);
    let file = std::fs::File::open(archive).map_err(|e| format!("{name}: {e}"))?;
    let mut reader = ArchiveReader::new_with_memory_limit(file, Password::empty(), MEMORY_LIMIT_KB)
        .map_err(|e| format!("{name} could not be read as a 7z archive: {e}"))?;
    let entries = &reader.archive().files;
    if entries.len() > MAX_FILES {
        return Err(format!("{name} holds {} files, more than a mod has", entries.len()));
    }
    for entry in entries.iter().filter(|e| !e.is_anti_item) {
        if inside(&entry.name).is_none() {
            return Err(format!("{name} holds a name that leaves its folder ({})", entry.name));
        }
        if is_link(entry) {
            return Err(format!("{name} holds a link ({}): not a mod", entry.name));
        }
    }
    let mut total = 0u64;
    let mut failed = None;
    let read = reader.for_each_entries_with_decision(|entry, data| {
        match write_entry(&name, entry, data, to, &mut total, stop) {
            Ok(()) => Ok(EntryDecision::Continue),
            Err(why) => {
                failed = Some(why);
                Ok(EntryDecision::Stop)
            }
        }
    });
    if let Some(why) = failed {
        return Err(why);
    }
    read.map_err(|e| format!("{name} could not be unpacked: {e}"))
}

fn write_entry(name: &str, entry: &ArchiveEntry, data: &mut dyn Read, to: &Path, total: &mut u64, stop: &dyn Fn() -> bool) -> Result<(), String> {
    if stop() {
        return Err(STOPPED.into());
    }
    if entry.is_anti_item {
        return Ok(());
    }
    let out = to.join(inside(&entry.name).ok_or_else(|| format!("{name} holds a name that leaves its folder ({})", entry.name))?);
    if entry.is_directory {
        return std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()));
    }
    let said = entry.size;
    *total += said;
    if *total > MAX_BYTES {
        return Err(format!("{name} unpacks to more than {} GiB: not a mod", MAX_BYTES >> 30));
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut writer = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let copied = std::io::copy(&mut data.take(MAX_BYTES - *total + said + 1), &mut writer).map_err(|e| format!("{}: {e}", out.display()))?;
    if copied > said {
        return Err(format!("{name} says less than it holds ({}): not a mod", entry.name));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use sevenz_rust2::ArchiveWriter;

    use super::*;

    /// A 7z archive at `path` holding `files` (a name ending in `/` is a folder).
    pub(crate) fn sevenz_with(path: &Path, files: &[(&str, &[u8])]) {
        let mut writer = ArchiveWriter::create(path).unwrap();
        for (name, bytes) in files {
            if let Some(dir) = name.strip_suffix('/') {
                writer.push_archive_entry::<&[u8]>(ArchiveEntry::new_directory(dir), None).unwrap();
            } else {
                writer.push_archive_entry(ArchiveEntry::new_file(name), Some(*bytes)).unwrap();
            }
        }
        writer.finish().unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("faceship-front-7z-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("out")).unwrap();
        dir
    }

    #[test]
    fn names_are_kept_inside_the_folder() {
        assert_eq!(inside("Mod/riivolution/a.xml"), Some(PathBuf::from("Mod/riivolution/a.xml")));
        assert_eq!(inside("Mod\\files\\./b.arc"), Some(PathBuf::from("Mod/files/b.arc")));
        for bad in ["../evil", "Mod/../../evil", "/etc/passwd", "\\evil", "C:evil", "", "./"] {
            assert_eq!(inside(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_7z_unpacks_with_its_folders() {
        let dir = scratch("good");
        let archive = dir.join("m.7z");
        sevenz_with(&archive, &[("Mod/", b""), ("Mod/riivolution/m.xml", b"<wiidisc/>"), ("Mod/files/a.arc", b"data")]);
        unpack(&archive, &dir.join("out"), &|| false).unwrap();
        assert_eq!(std::fs::read(dir.join("out/Mod/riivolution/m.xml")).unwrap(), b"<wiidisc/>");
        assert_eq!(std::fs::read(dir.join("out/Mod/files/a.arc")).unwrap(), b"data");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_that_leaves_the_folder_is_refused_before_anything_is_written() {
        let dir = scratch("slip");
        let archive = dir.join("m.7z");
        sevenz_with(&archive, &[("Mod/ok.txt", b"ok"), ("../evil.txt", b"evil")]);
        assert!(unpack(&archive, &dir.join("out"), &|| false).unwrap_err().contains("leaves its folder"));
        assert!(!dir.join("evil.txt").exists());
        assert_eq!(std::fs::read_dir(dir.join("out")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_is_refused() {
        let dir = scratch("link");
        let archive = dir.join("m.7z");
        let mut writer = ArchiveWriter::create(&archive).unwrap();
        let mut link = ArchiveEntry::new_file("Mod/riivolution");
        link.has_windows_attributes = true;
        link.windows_attributes = UNIX_EXTENSION | ((UNIX_LINK | 0o777) << 16);
        writer.push_archive_entry(link, Some(&b"/sdcard"[..])).unwrap();
        writer.finish().unwrap();
        assert!(unpack(&archive, &dir.join("out"), &|| false).unwrap_err().contains("link"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stopped_unpack_says_so_and_a_non_7z_is_refused() {
        let dir = scratch("stop");
        let archive = dir.join("m.7z");
        sevenz_with(&archive, &[("Mod/a.txt", b"a")]);
        assert_eq!(unpack(&archive, &dir.join("out"), &|| true), Err(STOPPED.to_string()));
        let text = dir.join("t.7z");
        std::fs::write(&text, "hello").unwrap();
        assert!(unpack(&text, &dir.join("out"), &|| false).unwrap_err().contains("could not be read as a 7z archive"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
