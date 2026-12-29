//! Unpacking a rar mod on Android with libarchive (BSD-2-Clause; built by
//! `android/build-libarchive.sh` with only its own rar readers), behind the checks [`sevenz`] makes:
//! no name may leave the folder, no entry may be a link, at most [`MAX_FILES`] entries and
//! [`MAX_BYTES`] unpacked, each file's size counted as it is written rather than trusted. An archive
//! behind a password, or one libarchive cannot read, fails with its reason. On any failure the
//! caller deletes the folder, so a half-unpacked archive leaves nothing behind.
//!
//! [`sevenz`]: crate::sevenz

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use sb4_launcher::mod_install::STOPPED;
use crate::sevenz::{MAX_BYTES, MAX_FILES, inside};

#[repr(C)]
struct Archive {
    _private: [u8; 0],
}

#[repr(C)]
struct Entry {
    _private: [u8; 0],
}

const ARCHIVE_OK: c_int = 0;
const ARCHIVE_EOF: c_int = 1;
const ARCHIVE_WARN: c_int = -20;
const AE_IFMT: u32 = 0o170_000;
const AE_IFREG: u32 = 0o100_000;
const AE_IFDIR: u32 = 0o040_000;
const BLOCK: usize = 64 * 1024;

unsafe extern "C" {
    fn archive_read_new() -> *mut Archive;
    fn archive_read_support_format_rar(a: *mut Archive) -> c_int;
    fn archive_read_support_format_rar5(a: *mut Archive) -> c_int;
    fn archive_read_open_filename(a: *mut Archive, path: *const c_char, block_size: usize) -> c_int;
    fn archive_read_next_header(a: *mut Archive, entry: *mut *mut Entry) -> c_int;
    fn archive_read_has_encrypted_entries(a: *mut Archive) -> c_int;
    fn archive_read_data(a: *mut Archive, buf: *mut c_void, size: usize) -> isize;
    fn archive_read_free(a: *mut Archive) -> c_int;
    fn archive_error_string(a: *mut Archive) -> *const c_char;
    fn archive_entry_filetype(e: *mut Entry) -> libc::mode_t;
    fn archive_entry_pathname(e: *mut Entry) -> *const c_char;
    fn archive_entry_pathname_utf8(e: *mut Entry) -> *const c_char;
    fn archive_entry_hardlink(e: *mut Entry) -> *const c_char;
    fn archive_entry_symlink(e: *mut Entry) -> *const c_char;
    fn archive_entry_is_encrypted(e: *mut Entry) -> c_int;
}

/// A libarchive reader for rar 4 and rar 5, freed when dropped.
struct Reader(*mut Archive);

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: made by archive_read_new and freed only here.
        unsafe { archive_read_free(self.0) };
    }
}

impl Reader {
    fn open(path: &Path) -> Result<Reader, String> {
        let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| "the path holds a NUL".to_string())?;
        // SAFETY: a fresh reader is checked for null before use; each call gets that reader.
        unsafe {
            let a = archive_read_new();
            if a.is_null() {
                return Err("out of memory".into());
            }
            let reader = Reader(a);
            archive_read_support_format_rar(a);
            archive_read_support_format_rar5(a);
            if archive_read_open_filename(a, c_path.as_ptr(), BLOCK) != ARCHIVE_OK {
                return Err(reader.why());
            }
            Ok(reader)
        }
    }

    fn why(&self) -> String {
        // SAFETY: the string is libarchive's, valid until the next call on this reader.
        let text = unsafe { archive_error_string(self.0) };
        if text.is_null() { "unknown error".into() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() }
    }

    fn locked(&self, why: &str) -> bool {
        // SAFETY: a query on a live reader.
        let flagged = unsafe { archive_read_has_encrypted_entries(self.0) > 0 };
        flagged || why.contains("ncrypt")
    }
}

fn text(ptr: *const c_char) -> Option<String> {
    // SAFETY: libarchive's NUL-terminated strings, read before the next call on the reader.
    (!ptr.is_null()).then(|| unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
}

fn locked_message(name: &str) -> String {
    format!("{name} is locked with a password, which is not supported: use an unlocked copy of the mod")
}

/// Unpacks the rar `archive` (rar 4 or 5) into the empty folder `to`, stopped as soon as `stop`
/// says so.
pub fn unpack(archive: &Path, to: &Path, stop: &dyn Fn() -> bool) -> Result<(), String> {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| archive.display().to_string());
    let reader = Reader::open(archive).map_err(|why| format!("{name} could not be read as a rar archive: {why}"))?;
    let mut buf = vec![0u8; BLOCK];
    let mut total = 0u64;
    let mut count = 0usize;
    loop {
        if stop() {
            return Err(STOPPED.into());
        }
        let mut entry: *mut Entry = std::ptr::null_mut();
        // SAFETY: a live reader; `entry` is libarchive's until the next header.
        let read = unsafe { archive_read_next_header(reader.0, &mut entry) };
        if read == ARCHIVE_EOF {
            return Ok(());
        }
        if read != ARCHIVE_OK && read != ARCHIVE_WARN || entry.is_null() {
            let why = reader.why();
            return Err(if reader.locked(&why) { locked_message(&name) } else { format!("{name} could not be unpacked: {why}") });
        }
        count += 1;
        if count > MAX_FILES {
            return Err(format!("{name} holds more than {MAX_FILES} files, more than a mod has"));
        }
        // SAFETY: `entry` was just handed over by archive_read_next_header.
        let (path, kind, link, encrypted) = unsafe {
            let path = text(archive_entry_pathname_utf8(entry)).or_else(|| text(archive_entry_pathname(entry)));
            let link = !archive_entry_hardlink(entry).is_null() || !archive_entry_symlink(entry).is_null();
            (path, u32::from(archive_entry_filetype(entry)) & AE_IFMT, link, archive_entry_is_encrypted(entry) != 0)
        };
        let path = path.ok_or_else(|| format!("{name} holds a name that cannot be read"))?;
        if encrypted {
            return Err(locked_message(&name));
        }
        let Some(relative) = inside(&path) else {
            return Err(format!("{name} holds a name that leaves its folder ({path})"));
        };
        if link || (kind != AE_IFREG && kind != AE_IFDIR) {
            return Err(format!("{name} holds a link ({path}): not a mod"));
        }
        let out = to.join(relative);
        if kind == AE_IFDIR {
            std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let mut file = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        loop {
            if stop() {
                return Err(STOPPED.into());
            }
            // SAFETY: `buf` is ours and BLOCK bytes long.
            let got = unsafe { archive_read_data(reader.0, buf.as_mut_ptr().cast(), buf.len()) };
            if got == 0 {
                break;
            }
            let Ok(got) = usize::try_from(got) else {
                let why = reader.why();
                return Err(if reader.locked(&why) { locked_message(&name) } else { format!("{name} could not be unpacked ({path}): {why}") });
            };
            total += got as u64;
            if total > MAX_BYTES {
                return Err(format!("{name} unpacks to more than {} GiB: not a mod", MAX_BYTES >> 30));
            }
            file.write_all(&buf[..got]).map_err(|e| format!("{}: {e}", out.display()))?;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::*;

    /// libarchive's own test archives (BSD-2-Clause; see testdata/rar/NOTICE).
    macro_rules! sample {
        ($file:literal) => {
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/rar/", $file)).as_slice()
        };
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    /// A header with its CRC (the low half of the CRC-32 of everything after it).
    fn block(body: &[u8]) -> Vec<u8> {
        let mut out = (crc32(body) as u16).to_le_bytes().to_vec();
        out.extend_from_slice(body);
        out
    }

    /// What goes in a rar 4 archive written by [`rar4_with`].
    pub(crate) enum Item<'a> {
        File(&'a str, &'a [u8]),
        Dir(&'a str),
        Symlink(&'a str, &'a str),
    }

    /// A rar 4 archive holding `items`, stored (not compressed), from a Unix host: what the tests
    /// need that no sample has (names that leave the folder, many entries), since nothing here
    /// writes rar.
    pub(crate) fn rar4_with(items: &[Item]) -> Vec<u8> {
        let mut out = b"Rar!\x1a\x07\x00".to_vec();
        out.extend(block(&[0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0]));
        for item in items {
            let (name, data, flags, attr): (&str, &[u8], u16, u32) = match item {
                Item::File(name, data) => (name, data, 0x8000, 0o100_644),
                Item::Dir(name) => (name, b"", 0x80E0, 0o040_755),
                Item::Symlink(name, target) => (name, target.as_bytes(), 0x8000, 0o120_777),
            };
            let mut body = vec![0x74];
            body.extend(flags.to_le_bytes());
            body.extend(((32 + name.len()) as u16).to_le_bytes());
            body.extend((data.len() as u32).to_le_bytes());
            body.extend((data.len() as u32).to_le_bytes());
            body.push(3);
            body.extend(crc32(data).to_le_bytes());
            body.extend(0x3014_5A21u32.to_le_bytes());
            body.extend([20, 0x30]);
            body.extend((name.len() as u16).to_le_bytes());
            body.extend(attr.to_le_bytes());
            body.extend(name.as_bytes());
            out.extend(block(&body));
            out.extend_from_slice(data);
        }
        out.extend(block(&[0x7B, 0x00, 0x40, 7, 0]));
        out
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("faceship-front-rar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("out")).unwrap();
        dir
    }

    fn unpack_bytes(dir: &Path, bytes: &[u8]) -> Result<(), String> {
        let archive = dir.join("m.rar");
        std::fs::write(&archive, bytes).unwrap();
        unpack(&archive, &dir.join("out"), &|| false)
    }

    #[test]
    fn a_crafted_rar4_unpacks_with_its_folders() {
        let dir = scratch("crafted");
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let rar = rar4_with(&[Item::Dir("Mod"), Item::File("Mod/riivolution/m.xml", b"<wiidisc/>"), Item::File("Mod\\files\\a.arc", &big)]);
        unpack_bytes(&dir, &rar).unwrap();
        assert_eq!(std::fs::read(dir.join("out/Mod/riivolution/m.xml")).unwrap(), b"<wiidisc/>");
        assert_eq!(std::fs::read(dir.join("out/Mod/files/a.arc")).unwrap(), big);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_compressed_rar4_unpacks() {
        let dir = scratch("rar4");
        unpack_bytes(&dir, sample!("rar4_windows.rar")).unwrap();
        assert_eq!(std::fs::read(dir.join("out/test.txt")).unwrap(), b"test text file\r\n");
        assert!(dir.join("out/testdir/test.txt").is_file() && dir.join("out/testemptydir").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rar5_stored_and_solid_unpack() {
        let dir = scratch("rar5");
        unpack_bytes(&dir, sample!("rar5_stored.rar")).unwrap();
        assert_eq!(std::fs::read(dir.join("out/helloworld.txt")).unwrap(), b"hello libarchive test suite!\n");
        let dir = scratch("rar5-solid");
        unpack_bytes(&dir, sample!("rar5_solid.rar")).unwrap();
        for (file, size) in [("test.bin", 1200), ("test1.bin", 4096), ("test2.bin", 4096), ("test3.bin", 4096), ("test4.bin", 4096)] {
            assert_eq!(std::fs::metadata(dir.join("out").join(file)).unwrap().len(), size, "{file}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_that_leave_the_folder_are_refused() {
        for bad in ["../evil.txt", "Mod/../../evil.txt", "/tmp/faceship-evil.txt", "..\\evil.txt", "C:evil.txt"] {
            let dir = scratch("slip");
            let err = unpack_bytes(&dir, &rar4_with(&[Item::File(bad, b"evil")])).unwrap_err();
            assert!(err.contains("leaves its folder"), "{bad}: {err}");
            assert!(!dir.join("evil.txt").exists() && !Path::new("/tmp/faceship-evil.txt").exists());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn links_are_refused() {
        let dir = scratch("links");
        let crafted = rar4_with(&[Item::Symlink("Mod/riivolution", "/sdcard")]);
        for (what, bytes) in
            [("crafted", crafted.as_slice()), ("rar4", sample!("rar4_symlink.rar")), ("rar5 symlink", sample!("rar5_symlink.rar")), ("rar5 hardlink", sample!("rar5_hardlink.rar"))]
        {
            let err = unpack_bytes(&dir, bytes).unwrap_err();
            assert!(err.contains("holds a link"), "{what}: {err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_password_is_refused_with_its_reason() {
        let dir = scratch("locked");
        for file in [
            sample!("rar4_encrypted.rar"),
            sample!("rar4_encrypted_headers.rar"),
            sample!("rar5_encrypted.rar"),
            sample!("rar5_encrypted_headers.rar"),
        ] {
            let err = unpack_bytes(&dir, file).unwrap_err();
            assert!(err.contains("locked with a password"), "{err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn too_many_entries_a_stop_and_a_non_rar_are_refused() {
        let dir = scratch("limits");
        let names: Vec<String> = (0..=MAX_FILES).map(|i| format!("d{i}")).collect();
        let many: Vec<Item> = names.iter().map(|n| Item::Dir(n)).collect();
        assert!(unpack_bytes(&dir, &rar4_with(&many)).unwrap_err().contains("more than a mod has"));
        let archive = dir.join("s.rar");
        std::fs::write(&archive, rar4_with(&[Item::File("a.txt", b"a")])).unwrap();
        assert_eq!(unpack(&archive, &dir.join("out"), &|| true), Err(STOPPED.to_string()));
        assert!(unpack_bytes(&dir, b"hello").unwrap_err().contains("could not be read as a rar archive"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
