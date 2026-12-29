//! The libraries the programs load while they run, got from their makers' own releases with no
//! administrator rights, for a system that has none of its own.
//!
//! * Linux: SDL 3 (`libSDL3.so.0`). SDL's own releases hold no Linux binary, so it comes from
//!   Debian's package of it (the `libsdl3-0` of Debian 13, which is SDL 3.2.10: the game needs 3.2),
//!   unpacked here without `dpkg` (`archive.rs`): the one library file is taken out and kept in
//!   `sdl/`, and put beside the programs, where they look for it first. The package is checked
//!   against its SHA-256 from packages.debian.org. Ubuntu 24.04 and older have no SDL 3 package.
//! * macOS: MoltenVK from Khronos' release archive on GitHub, and SDL 3 from SDL's own `.dmg`
//!   there, each checked against the SHA-256 GitHub lists for it. Homebrew's are used where they
//!   are already installed. The game loads MoltenVK by itself when there is no Vulkan loader, so
//!   no loader is needed (`crates/render/src/gpu.rs`).
//!
//! The pins are in the tables below; the functions that read them are plain, and tested where
//! they can be, on every system.

#![cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]

use crate::archive;
use std::path::Path;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::PathBuf;

/// A file to download and what it must be.
#[derive(Debug)]
pub struct Download {
    pub url: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
}

/// Debian 13's `libsdl3-0`, as packages.debian.org lists its files and checksums.
pub fn sdl_deb() -> Option<Download> {
    Some(match std::env::consts::ARCH {
        "x86_64" => Download {
            url: "https://deb.debian.org/debian/pool/main/libs/libsdl3/libsdl3-0_3.2.10+ds-1_amd64.deb",
            sha256: "61a129998d64240b912b1cf0339e7033af1aa9fd4095a2430f2f7ce2fd3ab3e4",
            bytes: 916_080,
        },
        "aarch64" => Download {
            url: "https://deb.debian.org/debian/pool/main/libs/libsdl3/libsdl3-0_3.2.10+ds-1_arm64.deb",
            sha256: "f861e182cab490e2a6ff20de414458a834394e4131c48080d903304f785c0b71",
            bytes: 834_904,
        },
        _ => return None,
    })
}

/// Khronos' MoltenVK 1.4.2 for macOS, and SDL 3.4.22's disk image, as GitHub lists their checksums.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MOLTENVK: Download = Download {
    url: "https://github.com/KhronosGroup/MoltenVK/releases/download/v1.4.2/MoltenVK-macos.tar",
    sha256: "f95765a6229cb7b915990a2890ce12ebe36a730b021545d3d52ae69ce4c4024e",
    bytes: 59_563_008,
};
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const SDL_DMG: Download = Download {
    url: "https://github.com/libsdl-org/SDL/releases/download/release-3.4.22/SDL3-3.4.22.dmg",
    sha256: "9f5e89a9280b25ed82fc74f647d56fc75e5aac10da3e79851db43c9725365231",
    bytes: 28_602_568,
};

/// Downloads `pin` into `to` (through a `.part` file), checked against its SHA-256: a file that
/// does not match is never kept. A file already there that matches is not fetched again.
pub fn fetch(pin: &Download, to: &Path) -> Result<(), String> {
    if archive::sha256_file(to).is_ok_and(|sum| sum == pin.sha256) {
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| sb4_kits::net::file_error(dir, &e))?;
    }
    let part = to.with_extension("part");
    println!("Downloading {} ({:.0} MB) ...", pin.url, pin.bytes as f64 / 1e6);
    let _ = std::fs::remove_file(&part);
    sb4_kits::net::download_capped(pin.url, &part, pin.bytes * 2)?;
    let got = archive::sha256_file(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    if got != pin.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("the download of {} has SHA-256 {got}, and its maker lists {}: it was not used. Try again; if it happens again, the file may have changed, and Cosmic Co-op needs an update", pin.url, pin.sha256));
    }
    std::fs::rename(&part, to).map_err(|e| sb4_kits::net::file_error(to, &e))
}

/// The library file inside a Debian package's data: the real file `libSDL3.so.0.x.y` (the name
/// `libSDL3.so.0` is a link to it there).
pub fn sdl_from_deb(deb: &[u8]) -> Result<Vec<u8>, String> {
    let (name, data) = archive::ar_member(deb, &|name| name.starts_with("data.tar")).map_err(|e| e.to_string())?.ok_or("the Debian package has no data part")?;
    let mut found = None;
    archive::walk(archive::decompress(&name, data)?, |entry, data| {
        let base = entry.path.rsplit('/').next().unwrap_or("");
        if entry.kind == archive::Kind::File && base.starts_with("libSDL3.so.0.") && found.is_none() {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(data, &mut bytes)?;
            found = Some(bytes);
        }
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    found.ok_or_else(|| "the Debian package holds no libSDL3.so.0".to_string())
}

/// Whether the dynamic library `name` can be loaded by this system, and so is installed.
#[cfg(target_os = "linux")]
pub fn system_has(name: &str) -> bool {
    // SAFETY: loading a library runs its initialisers, as the programs do when they start; the
    // libraries asked for here (Vulkan's loader, SDL) are ones they load anyway.
    unsafe { libloading::Library::new(name) }.is_ok()
}

/// SDL 3's version as `SDL_GetVersion` packs it, from the system's library; none without one.
#[cfg(target_os = "linux")]
pub fn system_sdl_version() -> Option<i32> {
    // SAFETY: as above; the function is declared as SDL's header does.
    unsafe {
        let library = libloading::Library::new("libSDL3.so.0").ok()?;
        let version = library.get::<unsafe extern "C" fn() -> std::ffi::c_int>(b"SDL_GetVersion\0").ok()?;
        Some(version())
    }
}

/// The oldest SDL 3 the programs load.
#[cfg(target_os = "linux")]
pub const SDL_OLDEST: i32 = 3_002_000;

/// Linux: the SDL 3 library in `cache`, fetched from Debian's package if it is not there yet.
#[cfg(target_os = "linux")]
pub fn linux_sdl(cache: &Path) -> Result<PathBuf, String> {
    let library = cache.join("libSDL3.so.0");
    if library.is_file() {
        return Ok(library);
    }
    let pin = sdl_deb().ok_or_else(|| format!("Cosmic Co-op has no SDL 3 download for this processor ({}): install your system's SDL 3 package", std::env::consts::ARCH))?;
    let deb = cache.join("libsdl3-0.deb");
    fetch(&pin, &deb)?;
    let bytes = std::fs::read(&deb).map_err(|e| format!("{}: {e}", deb.display()))?;
    let data = sdl_from_deb(&bytes)?;
    let part = cache.join("libSDL3.so.0.part");
    std::fs::write(&part, data).map_err(|e| sb4_kits::net::file_error(&part, &e))?;
    std::fs::rename(&part, &library).map_err(|e| sb4_kits::net::file_error(&library, &e))?;
    let _ = std::fs::remove_file(&deb);
    println!("SDL 3 (Debian's libsdl3-0, 3.2.10): {}", library.display());
    Ok(library)
}

/// What a failed load of the downloaded SDL library means, from the loader's own words: Debian
/// 13 built it, against its C library (2.38 or newer) and the libraries it loads at start.
pub fn sdl_load_hint(error: &str) -> String {
    if error.contains("GLIBC_2.") {
        "This system's C library is older than the one Debian 13's build of SDL needs (glibc 2.38: Ubuntu 24.04 and Debian 13 have it, Ubuntu 22.04 does not). Install SDL 3.2 or newer from your system's packages or build it from libsdl.org, then run setup again".to_string()
    } else if error.contains("cannot open shared object file") {
        let library = error.split(':').next().unwrap_or("a library").trim().rsplit('/').next().unwrap_or("a library");
        format!("It needs {library}, which this system does not have: install it with your system's packages, then run setup again")
    } else {
        "Install SDL 3.2 or newer from your system's packages, then run setup again".to_string()
    }
}

/// Whether the SDL library at `path` loads on this system (Debian's build needs the C library and
/// a few more that Debian has): the loader's words if not.
#[cfg(target_os = "linux")]
pub fn sdl_loads(path: &Path) -> Result<(), String> {
    // SAFETY: loading runs the library's initialisers, as the programs do when they start.
    unsafe { libloading::Library::new(path) }.map(drop).map_err(|e| e.to_string())
}

/// macOS: `libMoltenVK.dylib` in `cache`, taken out of Khronos' release archive.
#[cfg(target_os = "macos")]
pub fn mac_moltenvk(cache: &Path) -> Result<PathBuf, String> {
    let library = cache.join("libMoltenVK.dylib");
    if library.is_file() {
        return Ok(library);
    }
    let tar = cache.join("MoltenVK-macos.tar");
    fetch(&MOLTENVK, &tar)?;
    let file = std::fs::File::open(&tar).map_err(|e| format!("{}: {e}", tar.display()))?;
    let mut found = false;
    let part = cache.join("libMoltenVK.dylib.part");
    archive::walk(std::io::BufReader::new(file), |entry, data| {
        if !found && entry.kind == archive::Kind::File && entry.path.ends_with("dylib/macOS/libMoltenVK.dylib") {
            let mut out = std::fs::File::create(&part)?;
            std::io::copy(data, &mut out)?;
            found = true;
        }
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    if !found {
        return Err("Khronos' MoltenVK archive holds no libMoltenVK.dylib where it was looked for: Cosmic Co-op needs an update".into());
    }
    std::fs::rename(&part, &library).map_err(|e| sb4_kits::net::file_error(&library, &e))?;
    let _ = std::fs::remove_file(&tar);
    println!("MoltenVK 1.4.2 (Khronos' release): {}", library.display());
    Ok(library)
}

/// macOS: `libSDL3.dylib` in `cache`, taken out of SDL's disk image, which is opened for the
/// copy and closed again.
#[cfg(target_os = "macos")]
pub fn mac_sdl(cache: &Path) -> Result<PathBuf, String> {
    use crate::build::command;
    let library = cache.join("libSDL3.dylib");
    if library.is_file() {
        return Ok(library);
    }
    let dmg = cache.join("SDL3.dmg");
    fetch(&SDL_DMG, &dmg)?;
    let mount = cache.join("SDL3-mount");
    let _ = std::fs::remove_dir_all(&mount);
    std::fs::create_dir_all(&mount).map_err(|e| sb4_kits::net::file_error(&mount, &e))?;
    // (`Y` answers a licence the image would show; SDL's shows none.)
    let attached = command("sh")
        .args(["-c", "echo Y | hdiutil attach -nobrowse -readonly -noverify -mountpoint \"$1\" \"$2\""])
        .arg("sh")
        .arg(&mount)
        .arg(&dmg)
        .output()
        .map_err(|e| format!("hdiutil could not start: {e}"))?;
    if !attached.status.success() {
        return Err(format!("SDL's disk image could not be opened: {}", String::from_utf8_lossy(&attached.stderr).trim()));
    }
    let result = (|| {
        let binary = find_file(&mount, "Versions/A/SDL3", 0).ok_or("SDL's disk image holds no SDL3 library where it was looked for: Cosmic Co-op needs an update")?;
        let part = cache.join("libSDL3.dylib.part");
        std::fs::copy(&binary, &part).map_err(|e| sb4_kits::net::file_error(&part, &e))?;
        std::fs::rename(&part, &library).map_err(|e| sb4_kits::net::file_error(&library, &e))
    })();
    let _ = command("hdiutil").args(["detach", "-quiet"]).arg(&mount).status();
    let _ = std::fs::remove_dir_all(&mount);
    result?;
    let _ = std::fs::remove_file(&dmg);
    println!("SDL 3.4.22 (SDL's release): {}", library.display());
    Ok(library)
}

/// The file whose path ends with `suffix` in `dir`, searched a few folders deep.
#[cfg(target_os = "macos")]
fn find_file(dir: &Path, suffix: &str, depth: usize) -> Option<PathBuf> {
    if depth > 6 {
        return None;
    }
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, suffix, depth + 1) {
                return Some(found);
            }
        } else if path.to_string_lossy().ends_with(suffix) {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::{archive, entry};
    use std::io::Write;

    fn deb_with(data_tar: &[u8], name: &str) -> Vec<u8> {
        let member = |name: &str, data: &[u8]| {
            let mut out = format!("{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", name, 0, 0, 0, "100644", data.len()).into_bytes();
            out.extend_from_slice(data);
            if data.len() % 2 == 1 {
                out.push(b'\n');
            }
            out
        };
        let mut deb = b"!<arch>\n".to_vec();
        deb.extend(member("debian-binary", b"2.0\n"));
        deb.extend(member(name, data_tar));
        deb
    }

    #[test]
    fn the_library_is_the_real_file_not_the_link_to_it() {
        let tar = archive(&[
            entry("./usr/lib/x86_64-linux-gnu/", b'5', b"", "", 0o755),
            entry("./usr/lib/x86_64-linux-gnu/libSDL3.so.0", b'2', b"", "libSDL3.so.0.2.10", 0o777),
            entry("./usr/lib/x86_64-linux-gnu/libSDL3.so.0.2.10", b'0', b"ELF-library", "", 0o644),
        ]);
        let mut packed = Vec::new();
        let mut encoder = liblzma::write::XzEncoder::new(&mut packed, 1);
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap();
        assert_eq!(sdl_from_deb(&deb_with(&packed, "data.tar.xz")).unwrap(), b"ELF-library");
        let without = archive(&[entry("./usr/share/doc/x", b'0', b"x", "", 0o644)]);
        assert!(sdl_from_deb(&deb_with(&without, "data.tar")).unwrap_err().contains("no libSDL3"));
        assert!(sdl_from_deb(b"nonsense").is_err());
    }


    #[test]
    fn a_library_that_does_not_load_is_told_in_words_of_what_to_do() {
        assert!(sdl_load_hint("/x/libSDL3.so.0: version `GLIBC_2.38' not found (required by /x/libSDL3.so.0)").contains("glibc 2.38"));
        assert!(sdl_load_hint("libdecor-0.so.0: cannot open shared object file: No such file or directory").contains("libdecor-0.so.0"));
        assert!(sdl_load_hint("whatever").contains("SDL 3.2"));
    }
    #[test]
    fn the_pins_are_whole_checksums_of_the_makers_files() {
        for pin in [&MOLTENVK, &SDL_DMG] {
            assert_eq!(pin.sha256.len(), 64);
            assert!(pin.url.starts_with("https://"));
        }
        if let Some(deb) = sdl_deb() {
            assert!(deb.url.contains("libsdl3-0_3.2.10") && deb.sha256.len() == 64);
        }
    }

    #[test]
    fn a_download_that_is_already_there_and_whole_is_not_fetched_again() {
        let dir = std::env::temp_dir().join(format!("sb4-libs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("thing.bin");
        std::fs::write(&file, b"hello").unwrap();
        let sum = archive::sha256_file(&file).unwrap();
        // The address is one nobody answers: it would fail if it were asked.
        let pin = Download { url: "http://127.0.0.1:9/never", sha256: Box::leak(sum.into_boxed_str()), bytes: 5 };
        fetch(&pin, &file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
