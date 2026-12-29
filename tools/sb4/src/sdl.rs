//! SDL 3 for the game: `SDL3.dll` on Windows, `libSDL3.dylib` on macOS. When the file lies beside
//! the game's program, the game reads PlayStation and Switch pads through SDL 3 with their motion
//! sensors, touchpad and vibration (`crates/input/src/sdl.rs`); without it they are read as before.
//!
//! On macOS `sb4 build` copies the `libSDL3.dylib` that Homebrew installs, or else the one from SDL's own release (`libs.rs`),
//! beside the game. On Linux it does the same with Debian's package, where the system has no SDL 3.
//!
//! On Windows `sb4 build` takes SDL's official Windows release from its GitHub page once, checks it against
//! the SHA-256 below, keeps the zip in `sdl/`, and puts the `SDL3.dll` from it beside the game. A
//! zip that does not match is never used. SDL is under the zlib licence, so the file can go with
//! the game as it is.

#[cfg(windows)]
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const VERSION: &str = "3.4.22";
#[cfg(windows)]
const FILE: &str = "SDL3-3.4.22-win32-x64.zip";
#[cfg(windows)]
const URL: &str = "https://github.com/libsdl-org/SDL/releases/download/release-3.4.22/SDL3-3.4.22-win32-x64.zip";
/// As SDL's release page lists it.
#[cfg(windows)]
const SHA256: &str = "274a51d063f1e66dc4a529af80e52e5f9de382be3f045b84f0560d76b277f417";
/// The largest file accepted from the network (the release is 1.1 MB).
#[cfg(windows)]
const MAX_DOWNLOAD: u64 = 16 << 20;
/// The largest file taken out of the zip.
#[cfg(windows)]
const MAX_UNPACKED: usize = 64 << 20;
/// The file the game asks for beside its program.
#[cfg(windows)]
const DLL: &str = "SDL3.dll";
#[cfg(target_os = "macos")]
const DLL: &str = "libSDL3.dylib";
/// On Linux the system's SDL 3 is used where it has one; else Debian's, kept in `sdl/` and put beside the programs.
#[cfg(not(any(windows, target_os = "macos")))]
#[cfg_attr(not(test), allow(dead_code))]
const DLL: &str = "libSDL3.so.0";

#[cfg(windows)]
fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The release zip kept in `cache`, downloaded first when it is missing or does not match.
#[cfg(windows)]
fn release(cache: &Path) -> Result<Vec<u8>, String> {
    let path = cache.join(FILE);
    if let Ok(bytes) = std::fs::read(&path) {
        if sha256(&bytes) == SHA256 {
            return Ok(bytes);
        }
        println!("note: {} does not match its checksum; downloading it again", path.display());
    }
    println!("downloading {FILE} from {URL}");
    std::fs::create_dir_all(cache).map_err(|e| sb4_kits::net::file_error(cache, &e))?;
    // With the limits every download of the build has: a server that does not answer, or one that
    // stops sending, is given up on, and what went wrong is told with what to do about it.
    let part = cache.join(format!("{FILE}.part"));
    let fetched = sb4_kits::net::download_capped(URL, &part, MAX_DOWNLOAD).and_then(|()| {
        let bytes = std::fs::read(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let got = sha256(&bytes);
        if got != SHA256 {
            return Err(format!("the downloaded {FILE} has SHA-256 {got}, expected {SHA256}; it was not used"));
        }
        Ok(bytes)
    });
    let bytes = match fetched {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    if let Err(e) = std::fs::rename(&part, &path) {
        // The zip is checked and in hand: it is used all the same, and downloaded again next time.
        let _ = std::fs::remove_file(&part);
        println!("note: {}: {e}; it is not kept", path.display());
    }
    Ok(bytes)
}

/// Puts SDL's `SDL3.dll` in each of `dirs`, downloading the release into `cache` the first time.
#[cfg(windows)]
pub fn place(cache: &Path, dirs: &[PathBuf]) -> Result<(), String> {
    let dll = entry(&release(cache)?, DLL)?;
    put(DLL, &dll, dirs)
}

/// Puts Homebrew's `libSDL3.dylib` in each of `dirs`. SDL is optional, so a Mac without it gets a
/// note and the game goes without the pad features.
#[cfg(target_os = "macos")]
pub fn place(cache: &Path, dirs: &[PathBuf]) -> Result<(), String> {
    // Homebrew's where it is installed, else SDL's own release (`libs.rs`).
    let from = match homebrew_dylib() {
        Some(from) => from,
        None => crate::libs::mac_sdl(cache)?,
    };
    // The file in Homebrew's folder is a link into its Cellar: the game gets the library itself.
    let dll = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
    println!("copying {}", from.display());
    put(DLL, &dll, dirs)
}

/// Homebrew's `libSDL3.dylib`, with its links followed, when SDL 3 is installed.
#[cfg(target_os = "macos")]
fn homebrew_dylib() -> Option<PathBuf> {
    crate::bundle::homebrew_library("sdl3", DLL)
}

/// macOS: the programs run from `target/release` as well as from the app, and load MoltenVK
/// themselves where there is no Vulkan loader (`crates/render/src/gpu.rs`): so MoltenVK is put
/// beside them, Homebrew's where it has one, else the release downloaded into `cache`.
#[cfg(target_os = "macos")]
pub fn place_moltenvk(cache: &Path, dirs: &[PathBuf]) -> Result<(), String> {
    const NAME: &str = "libMoltenVK.dylib";
    let from = match crate::bundle::homebrew_library("molten-vk", NAME) {
        Some(from) => from,
        None => crate::libs::mac_moltenvk(cache)?,
    };
    let bytes = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
    put(NAME, &bytes, dirs)
}

/// Linux: nothing where the system has an SDL 3 the programs accept; else the one from Debian's
/// package (`libs.rs`), kept in `cache` and put in each of `dirs`, where the programs look first.
#[cfg(target_os = "linux")]
pub fn place(cache: &Path, dirs: &[PathBuf]) -> Result<(), String> {
    use crate::libs;
    if let Some(version) = libs::system_sdl_version().filter(|version| *version >= libs::SDL_OLDEST) {
        println!("SDL {} is installed on the system: it is used.", words(version));
        return Ok(());
    }
    let library = libs::linux_sdl(cache)?;
    let bytes = std::fs::read(&library).map_err(|e| format!("{}: {e}", library.display()))?;
    put(DLL, &bytes, dirs)
}

/// SDL's packed version as words: 3.2.20.
#[cfg(target_os = "linux")]
fn words(version: i32) -> String {
    format!("{}.{}.{}", version / 1_000_000, version / 1000 % 1000, version % 1000)
}

/// Writes `dll` as `name` in each folder that does not hold that same file already: beside it
/// first and then over it, so that a game that runs keeps the file it has, whole.
#[cfg_attr(not(any(windows, target_os = "macos", target_os = "linux", test)), allow(dead_code))]
fn put(name: &str, dll: &[u8], dirs: &[PathBuf]) -> Result<(), String> {
    for dir in dirs {
        let to = dir.join(name);
        if std::fs::read(&to).is_ok_and(|have| have == dll) {
            continue;
        }
        let part = dir.join(format!("{name}.part"));
        let written = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&part, dll)).and_then(|()| std::fs::rename(&part, &to));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&part);
            // A game left running holds its SDL library open.
            return Err(format!("{}: {e} (is the game running?)", to.display()));
        }
    }
    Ok(())
}

/// The one file called `name` (in any folder) from a zip archive held in memory, stored or
/// deflated, as zip tools write them. Damage is an error, never a panic.
#[cfg(windows)]
fn entry(zip: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let broken = || "the zip is damaged".to_string();
    let u16_at = |at: usize| zip.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or_else(broken);
    let u32_at = |at: usize| zip.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or_else(broken);
    let signed = |at: usize, kind: u8| zip.get(at..at + 4) == Some(&[b'P', b'K', kind, kind + 1][..]);

    // The end record: 22 bytes, after which only its comment (up to 64 KB) may follow; the
    // comment's length must reach the end exactly, so a copy of the signature in it is passed over.
    let ends_the_file = |at: usize| matches!((u16_at(at + 20), zip.len().checked_sub(at + 22)), (Ok(comment), Some(rest)) if comment == rest);
    let end = (0..=zip.len().saturating_sub(22)).rev().take(65536).find(|&at| signed(at, 5) && ends_the_file(at)).ok_or("not a zip file")?;
    let (count, mut at) = (u16_at(end + 10)?, u32_at(end + 16)?);
    if count == 0xffff || at == 0xffff_ffff {
        return Err("the zip is in the 64-bit form, which this tool does not read".into());
    }
    let mut found = None;
    for _ in 0..count {
        if !signed(at, 1) {
            return Err(broken());
        }
        let (flags, method, packed, size) = (u16_at(at + 8)?, u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?);
        let (name_len, extra, comment, local) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?, u32_at(at + 42)?);
        let path = zip.get(at + 46..at + 46 + name_len).ok_or_else(broken)?;
        if path.rsplit(|&b| b == b'/').next() == Some(name.as_bytes()) {
            if found.is_some() {
                return Err(format!("the zip holds more than one {name}"));
            }
            found = Some((flags, method, packed, size, local));
        }
        at += 46 + name_len + extra + comment;
    }
    let (flags, method, packed, size, local) = found.ok_or_else(|| format!("the zip holds no {name}"))?;
    if flags & 1 != 0 {
        return Err(format!("{name} is encrypted in the zip"));
    }
    if size > MAX_UNPACKED {
        return Err(format!("{name} in the zip is {size} bytes, far larger than it should be"));
    }
    if !signed(local, 3) {
        return Err(broken());
    }
    let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
    let data = zip.get(start..start + packed).ok_or_else(broken)?;
    let unpacked = match method {
        0 => data.to_vec(),
        8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, size).map_err(|e| format!("{name} in the zip is damaged: {e}"))?,
        other => return Err(format!("{name} is packed in a way this tool does not read (method {other})")),
    };
    if unpacked.len() != size {
        return Err(format!("{name} in the zip is damaged: {} bytes, not {size}", unpacked.len()));
    }
    Ok(unpacked)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip archive of `files`, each `(path, contents, deflated)`, laid out as zip tools write
    /// them (without checksums, which `entry` leaves to the SHA-256 of the whole file).
    #[cfg(windows)]
    fn zip_of(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for &(path, contents, deflated) in files {
            let packed = if deflated { miniz_oxide::deflate::compress_to_vec(contents, 6) } else { contents.to_vec() };
            let method: u16 = if deflated { 8 } else { 0 };
            let local = out.len() as u32;
            let sizes = [(packed.len() as u32).to_le_bytes(), (contents.len() as u32).to_le_bytes()].concat();
            out.extend(b"PK\x03\x04");
            out.extend([20u16, 0, method, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
            out.extend(0u32.to_le_bytes());
            out.extend(&sizes);
            out.extend([path.len() as u16, 0].iter().flat_map(|v| v.to_le_bytes()));
            out.extend(path.as_bytes());
            out.extend(&packed);
            central.extend(b"PK\x01\x02");
            central.extend([20u16, 20, 0, method, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
            central.extend(0u32.to_le_bytes());
            central.extend(&sizes);
            central.extend([path.len() as u16, 0, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
            central.extend(0u32.to_le_bytes());
            central.extend(local.to_le_bytes());
            central.extend(path.as_bytes());
        }
        let (at, len, count) = (out.len() as u32, central.len() as u32, files.len() as u16);
        out.extend(central);
        out.extend(b"PK\x05\x06");
        out.extend([0u16, 0, count, count].iter().flat_map(|v| v.to_le_bytes()));
        out.extend(len.to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    fn dll() -> Vec<u8> {
        (0..50_000u32).map(|i| (i % 251) as u8 ^ (i / 997) as u8).collect()
    }

    #[test]
    #[cfg(windows)]
    fn the_dll_comes_out_of_the_zip_as_it_went_in_stored_or_deflated() {
        for deflated in [false, true] {
            let zip = zip_of(&[("README-SDL.txt", b"Please distribute this file with the SDL runtime environment.", true), ("SDL3.dll", &dll(), deflated)]);
            assert_eq!(entry(&zip, "SDL3.dll").unwrap(), dll());
        }
    }

    #[test]
    #[cfg(windows)]
    fn the_dll_is_found_in_a_folder_of_the_zip_but_not_by_a_longer_name() {
        let zip = zip_of(&[("SDL3-3.4.22/lib/SDL3.dll", &dll(), true), ("SDL3.dll.sig", b"x", false)]);
        assert_eq!(entry(&zip, "SDL3.dll").unwrap(), dll());
    }

    #[test]
    #[cfg(windows)]
    fn a_zip_without_the_dll_or_with_two_is_refused() {
        let none = zip_of(&[("README-SDL.txt", b"readme", false)]);
        assert!(entry(&none, "SDL3.dll").unwrap_err().contains("holds no"));
        let two = zip_of(&[("x86/SDL3.dll", b"one", false), ("x64/SDL3.dll", b"two", false)]);
        assert!(entry(&two, "SDL3.dll").unwrap_err().contains("more than one"));
    }

    #[test]
    #[cfg(windows)]
    fn a_zip_cut_short_is_an_error_and_a_scrambled_byte_anywhere_is_never_a_panic() {
        let zip = zip_of(&[("README-SDL.txt", b"readme", false), ("SDL3.dll", &dll(), true)]);
        for len in 0..zip.len() {
            assert!(entry(&zip[..len], "SDL3.dll").is_err(), "cut at {len}");
        }
        for at in 0..zip.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut scrambled = zip.clone();
                scrambled[at] ^= flip;
                // Some bytes (dates, unused fields) change nothing; the rest are refused, or
                // give the wrong bytes, which the release's SHA-256 rules out in real use.
                let _ = entry(&scrambled, "SDL3.dll");
            }
        }
    }

    #[cfg(windows)]
    /// `zip` with the central directory record of its last file changed at `offset` (a
    /// little-endian u16).
    fn with_last_record(mut zip: Vec<u8>, offset: usize, value: u16) -> Vec<u8> {
        let at = zip.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        zip[at + offset..at + offset + 2].copy_from_slice(&value.to_le_bytes());
        zip
    }

    #[test]
    #[cfg(windows)]
    fn an_encrypted_dll_or_one_packed_in_another_way_is_refused() {
        let zip = zip_of(&[("SDL3.dll", &dll(), true)]);
        assert!(entry(&with_last_record(zip.clone(), 8, 1), "SDL3.dll").unwrap_err().contains("encrypted"));
        assert!(entry(&with_last_record(zip, 10, 14), "SDL3.dll").unwrap_err().contains("method 14"));
    }

    #[test]
    #[cfg(windows)]
    fn a_dll_claiming_to_be_huge_is_refused_before_it_is_unpacked() {
        let mut zip = zip_of(&[("SDL3.dll", &dll(), true)]);
        let at = zip.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        zip[at + 24..at + 28].copy_from_slice(&(1u32 << 30).to_le_bytes());
        assert!(entry(&zip, "SDL3.dll").unwrap_err().contains("far larger"));
    }

    #[test]
    #[cfg(windows)]
    fn a_comment_at_the_end_of_the_zip_is_passed_over_even_one_holding_the_end_signature() {
        for comment in [&b"made by hand"[..], b"PK\x05\x06 in a comment is not the end record, though it is met first"] {
            let mut zip = zip_of(&[("SDL3.dll", &dll(), true)]);
            let len = zip.len();
            zip[len - 2..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
            zip.extend(comment);
            assert_eq!(entry(&zip, "SDL3.dll").unwrap(), dll());
        }
    }

    #[test]
    #[cfg(windows)]
    fn a_folder_entry_is_not_taken_for_the_dll() {
        let zip = zip_of(&[("SDL3.dll/", b"", false), ("bin/SDL3.dll", &dll(), true)]);
        assert_eq!(entry(&zip, "SDL3.dll").unwrap(), dll());
    }

    #[test]
    fn the_dll_is_written_where_it_is_missing_or_different_and_left_where_it_is_the_same() {
        let root = std::env::temp_dir().join(format!("sb4-sdl-put-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (missing, different, same) = (root.join("missing"), root.join("different"), root.join("same"));
        std::fs::create_dir_all(&different).unwrap();
        std::fs::create_dir_all(&same).unwrap();
        std::fs::write(different.join(DLL), b"an older SDL").unwrap();
        std::fs::write(same.join(DLL), dll()).unwrap();
        let before = std::fs::metadata(same.join(DLL)).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));

        put(DLL, &dll(), &[missing.clone(), different.clone(), same.clone()]).unwrap();
        for dir in [&missing, &different, &same] {
            assert_eq!(std::fs::read(dir.join(DLL)).unwrap(), dll());
            assert!(!dir.join(format!("{DLL}.part")).exists());
        }
        assert_eq!(std::fs::metadata(same.join(DLL)).unwrap().modified().unwrap(), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_dll_that_cannot_be_put_in_place_is_an_error_and_leaves_no_part_file() {
        let dir = std::env::temp_dir().join(format!("sb4-sdl-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A folder of that name stands for a file that cannot be written over.
        std::fs::create_dir_all(dir.join(DLL)).unwrap();
        let e = put(DLL, &dll(), std::slice::from_ref(&dir)).unwrap_err();
        assert!(e.contains(DLL) && e.contains("is the game running?"), "{e}");
        assert!(!dir.join(format!("{DLL}.part")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn the_pinned_release_is_the_one_its_version_names() {
        assert_eq!(FILE, format!("SDL3-{VERSION}-win32-x64.zip"));
        assert_eq!(URL, format!("https://github.com/libsdl-org/SDL/releases/download/release-{VERSION}/{FILE}"));
        assert!(SHA256.len() == 64 && SHA256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }
}
