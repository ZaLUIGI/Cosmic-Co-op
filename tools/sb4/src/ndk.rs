//! Android's NDK, which builds the game for a device: the release that is downloaded from Google
//! once the player has accepted its licence, into the folder the C toolchain goes in.

use crate::archive::link_stays_inside;
use crate::{AnyResult, build};
use sha1::{Digest, Sha1};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Google's licence for Android's development tools, which the download accepts.
pub(crate) const LICENCE: &str = "https://developer.android.com/studio/terms";

/// The release, as its files are named.
const RELEASE: &str = "android-ndk-r28c";

/// Google's name for this system, with the size and the SHA-1 its own list of downloads
/// (`dl.google.com/android/repository/repository2-3.xml`) gives for the file.
const FILE: (&str, u64, &str) = if cfg!(windows) {
    ("windows", 748_118_221, "086bba43ff2f5eb0e387b15c8278bb4e0d89ba1d")
} else if cfg!(target_os = "macos") {
    ("darwin", 952_495_160, "fc20a6bf15a30fb3428c9b60a7308793a362dc6d")
} else {
    ("linux", 722_261_334, "a7b54a5de87fecd125a17d54f73c446199e72a64")
};

/// What it takes on the drive while it is unpacked, in gigabytes.
pub(crate) const DISK_GB: f64 = 3.0;

/// What the download is, in megabytes.
pub(crate) fn download_mb() -> u64 {
    FILE.1.div_ceil(1_000_000)
}

/// Where it is, or goes, in the folder of the copy in `root`.
pub(crate) fn folder(root: &Path) -> PathBuf {
    root.join("toolchain").join(RELEASE)
}

/// Downloads and unpacks it.
pub(crate) fn fetch(root: &Path) -> AnyResult<()> {
    let to = folder(root);
    let dir = to.parent().expect("it is in a folder");
    if let Some(free) = build::free_space_gb(dir).filter(|free| *free < DISK_GB) {
        return Err(format!("Google's Android tools need {DISK_GB:.0} GB on the drive, and {free:.1} GB is free: free some space, then try again").into());
    }
    std::fs::create_dir_all(dir).map_err(|e| sb4_kits::net::file_error(dir, &e))?;
    let name = format!("{RELEASE}-{}.zip", FILE.0);
    let zip = dir.join(&name);
    if sha1_of(&zip).ok().as_deref() != Some(FILE.2) {
        let url = format!("https://dl.google.com/android/repository/{name}");
        println!("Downloading {url} (about {} MB) ...", download_mb());
        sb4_kits::net::download_capped(&url, &zip, FILE.1)?;
        if sha1_of(&zip)? != FILE.2 {
            let _ = std::fs::remove_file(&zip);
            return Err("the download of Google's Android tools did not match the sum Google lists for it, so it was not used: try again".into());
        }
    }
    println!("Unpacking it ...");
    let part = dir.join(format!("{RELEASE}.part"));
    let _ = std::fs::remove_dir_all(&part);
    if let Err(e) = unpack(File::open(&zip)?, &part) {
        let _ = std::fs::remove_dir_all(&part);
        return Err(format!("Google's Android tools could not be unpacked: {e}").into());
    }
    let _ = std::fs::remove_dir_all(&to);
    std::fs::rename(&part, &to).map_err(|e| sb4_kits::net::file_error(&to, &e))?;
    let _ = std::fs::remove_file(&zip);
    Ok(())
}

fn sha1_of(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut sum = Sha1::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(sum.finalize().iter().map(|b| format!("{b:02x}")).collect());
        }
        sum.update(&buffer[..read]);
    }
}

/// Whether the game's build uses the file `path` of the NDK: the compiler with Android's
/// libraries, and what says the version and the licences.
fn is_used(path: &Path) -> bool {
    path.starts_with("toolchains/llvm") || path.components().count() == 1
}

/// Unpacks what the build uses of the zip into `to`, without the zip's own top folder.
fn unpack(zip: File, to: &Path) -> AnyResult<()> {
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(zip))?;
    for n in 0..zip.len() {
        let mut entry = zip.by_index(n)?;
        let Some(name) = entry.enclosed_name() else { return Err("a file in it leaves its folder".into()) };
        let rel: PathBuf = name.components().skip(1).collect();
        if entry.is_dir() || rel.as_os_str().is_empty() || !is_used(&rel) {
            continue;
        }
        let file = to.join(&rel);
        std::fs::create_dir_all(file.parent().expect("a file is in a folder"))?;
        if entry.is_symlink() {
            let mut target = String::new();
            entry.read_to_string(&mut target)?;
            if !link_stays_inside(&rel, &target) {
                return Err(format!("the link {} leaves its folder", rel.display()).into());
            }
            link(&target, &file)?;
            continue;
        }
        let mut out = std::io::BufWriter::new(File::create(&file)?);
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn link(target: &str, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

/// (Google's file for Windows has none.)
#[cfg(not(unix))]
fn link(target: &str, at: &Path) -> std::io::Result<()> {
    std::fs::write(at, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_build_uses_is_unpacked() {
        let dir = std::env::temp_dir().join(format!("sb4-ndk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ndk.zip");
        let mut zip = zip::ZipWriter::new(File::create(&file).unwrap());
        for name in ["source.properties", "toolchains/llvm/prebuilt/host/bin/clang", "simpleperf/report.py"] {
            zip.start_file(format!("{RELEASE}/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(name.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let to = dir.join("out");
        unpack(File::open(&file).unwrap(), &to).unwrap();
        assert!(to.join("source.properties").is_file() && !to.join("simpleperf").exists());
        assert_eq!(std::fs::read(to.join("toolchains/llvm/prebuilt/host/bin/clang")).unwrap(), b"toolchains/llvm/prebuilt/host/bin/clang");
        assert_eq!(sha1_of(&to.join("source.properties")).unwrap().len(), FILE.2.len());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
