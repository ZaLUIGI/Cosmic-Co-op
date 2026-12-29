//! `sb4 android`: the game for an Android device, from the player's own game files. It recompiles
//! the game as `sb4 build` does, builds it as Android's library (`game/android`) with Android's
//! NDK, and packs that with the game's files, and the HD texture pack where it is asked for, into
//! the one zip the app imports (`android/`): `faceship-game-<game ID>-c<contract>.zip`.
//!
//! The NDK is downloaded once the player has accepted Google's licence (`ndk.rs`), and else this
//! says how it is got where it is missing; Rust's libraries for Android it adds by itself, through
//! rustup. The zip holds the game, so it is never
//! made inside the checkout.

use crate::{AnyResult, build, ndk};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

/// Rust's name for the system the library is for.
const TARGET: &str = "aarch64-linux-android";
/// The version of Android's own libraries it is linked with (Android 12's; the app itself asks for
/// Android 13).
const API: u32 = 31;
/// The library exports this name with a number after it: the app takes only a library with the
/// number of its own (see `game/app/src/android.rs`).
const CONTRACT: &[u8] = b"faceship_contract_v";
/// The folder the zip goes in, in the home folder.
const OUT: &str = "Cosmic Co-op phone file";
/// Where the app looks for a zip put on the device by hand.
const IMPORT_FOLDER: &str = "/sdcard/Android/data/io.github.zaluigi.cosmiccoopr/files/import/";

/// Builds the library and packs the zip into `out` (default: [`OUT`] in the home folder),
/// with the HD texture pack if `hd`. `accepted`: Google's licence for the NDK is.
pub fn make(root: &Path, game: &Path, hd: bool, out: Option<&str>, accepted: bool) -> AnyResult<()> {
    // All that can be missing is looked for before anything is made: the build takes minutes.
    let out = out_folder(root, out.map(Path::new))?;
    let game = &game_in(game)?;
    let pack = root.join("hd").join("pack");
    if hd && !pack.join("pack.toml").is_file() {
        let how = if crate::setup::is_setup_program() { "make it in the launcher (Check for Updates, HD Pack)" } else { "run `sb4 hd-pack`" };
        return Err(format!("the HD texture pack has not been made yet: {how}, then this again (or leave out --hd)").into());
    }
    let ndk = ndk_for(root, accepted)?;
    ensure_target(&root.join("game"))?;
    println!("Android's NDK: {}", ndk.folder.display());

    println!("\n==> [1/3] Recompiling the game's code (game/code)");
    build::recompile_for(root, game)?;
    println!("\n==> [2/3] Building the game for Android (game/target/{TARGET}/release)");
    let library = build::android_library(root, TARGET, &ndk.environment())?;
    println!("\n==> [3/3] Packing it with the game's files");
    let bundle = pack_bundle(&out, root, game, &library, hd.then_some(pack.as_path()))?;

    let size = std::fs::metadata(&bundle).map_or(0, |m| m.len());
    println!("\nMade: {} ({:.1} GB)", bundle.display(), size as f64 / 1e9);
    println!("It is made from your copy of the game: keep it on your own devices.");
    println!("Copy it to the device and choose it in the app (Game Files, Import Game Bundle), or, with the device connected and the app started once, put it in the app's folder and choose the same:");
    println!("  adb push \"{}\" {IMPORT_FOLDER}", bundle.display());
    Ok(())
}

/// The player's own NDK, or the one downloaded into `root`, which it is now if the player
/// `accepted` its licence.
fn ndk_for(root: &Path, accepted: bool) -> AnyResult<Ndk> {
    let own = find_ndk(&|name| std::env::var_os(name).filter(|v| !v.is_empty()), &default_sdk()).and_then(Ndk::new_enough);
    let missing = match own {
        Ok(ndk) => return Ok(ndk),
        Err(e) => e,
    };
    let folder = ndk::folder(root);
    if let Some(ndk) = Ndk::at(&folder) {
        return Ok(ndk);
    }
    if !accepted {
        return Err(format!("{missing}. Or give --accept-android-license, which accepts Google's licence ({}) and downloads it (about {} MB)", ndk::LICENCE, ndk::download_mb()).into());
    }
    println!("\n== Google's Android tools");
    ndk::fetch(root)?;
    Ndk::at(&folder).ok_or_else(|| "the Android tools that were downloaded have no compiler for this system".into())
}

/// Whether the phone file can be made in `root` with nothing more from Google.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub(crate) fn has_ndk(root: &Path) -> bool {
    Ndk::at(&ndk::folder(root)).is_some() || find_ndk(&|name| std::env::var_os(name).filter(|v| !v.is_empty()), &default_sdk()).and_then(Ndk::new_enough).is_ok()
}

/// Where the copy of FaceShip in `root` is of another version than this program, has that copy's own
/// tools built and gives their program, which is to make the zip instead: the recompiler and the
/// crates its code is for change together. None where this program is of that version.
pub fn its_own_tools(root: &Path) -> AnyResult<Option<PathBuf>> {
    let toml = std::fs::read_to_string(root.join("Cargo.toml"))?;
    let theirs = version_in(&toml).ok_or(format!("{} does not say which version of Cosmic Co-op it is", root.join("Cargo.toml").display()))?;
    if theirs == env!("CARGO_PKG_VERSION") {
        return Ok(None);
    }
    if !root.join("game").join("android").join("Cargo.toml").is_file() {
        return Err(format!("the copy of Cosmic Co-op there is version {theirs}, which has nothing for Android yet: update it first (Check for Updates in its launcher, or start this setup program and choose that folder), then run this again").into());
    }
    if std::env::current_exe()?.starts_with(root) {
        return Err(format!("this sb4 is of version {}, and the source it is in is {theirs}: build it again (`cargo build --release -p sb4`), then run this again", env!("CARGO_PKG_VERSION")).into());
    }
    println!("That copy is version {theirs}, and this program {}: the copy's own tools make the zip.", env!("CARGO_PKG_VERSION"));
    build::own_tools(root).map(Some)
}

/// Whether the copy in `root` is of this program's version, which is the app's too.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub(crate) fn is_this_version(root: &Path) -> bool {
    std::fs::read_to_string(root.join("Cargo.toml")).is_ok_and(|toml| version_in(&toml) == Some(env!("CARGO_PKG_VERSION")))
}

/// The workspace's version, as its `Cargo.toml` has it.
fn version_in(toml: &str) -> Option<&str> {
    toml.lines().find_map(|line| line.trim_end().strip_prefix("version = \"")?.strip_suffix('"'))
}

/// The folder in `given` that the zip takes the game's files from: itself, or a Dolphin extraction's
/// `DATA` in it.
fn game_in(given: &Path) -> Result<PathBuf, String> {
    [given.to_path_buf(), given.join("DATA")]
        .into_iter()
        .find(|dir| ["boot.bin", "main.dol"].iter().all(|file| dir.join("sys").join(file).is_file()))
        .ok_or(format!("{} has no sys/boot.bin and sys/main.dol: give the folder the game was extracted to", given.display()))
}

/// The folder the zip goes to, made if need be; never one inside the checkout, which is public
/// but for what the player's game made in it.
fn out_folder(root: &Path, asked: Option<&Path>) -> Result<PathBuf, String> {
    let out = match asked {
        Some(out) => out.to_path_buf(),
        None => home().ok_or("there is no home folder to put the zip in: say where with --out <folder>")?.join(OUT),
    };
    let absolute = |path: &Path| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    // (Before it is made, so that nothing is left behind where it may not be.)
    let inside = |out: &Path, root: &Path| out.starts_with(root);
    if inside(&absolute(&out), &absolute(root)) {
        return Err(format!("{} is inside the game's own folder: the zip holds the game, so it goes elsewhere", out.display()));
    }
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| absolute(path));
    if inside(&real(&out), &real(root)) {
        return Err(format!("{} leads into the game's own folder: the zip holds the game, so it goes elsewhere", out.display()));
    }
    Ok(out)
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Where Android Studio puts the SDK, and the NDKs in it, if it is not told otherwise.
fn default_sdk() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join("Android").join("Sdk"));
    }
    let home = home()?;
    Some(if cfg!(target_os = "macos") { home.join("Library/Android/sdk") } else { home.join("Android/Sdk") })
}

/// An NDK, and the folder of the programs in it for this system.
#[derive(Debug, PartialEq)]
struct Ndk {
    folder: PathBuf,
    bin: PathBuf,
}

/// The oldest NDK that will do: from this one on, what it links runs on devices with 16 KB pages.
const OLDEST_NDK: u32 = 28;

impl Ndk {
    /// This one, unless it says it is too old. (Building for minutes, it would fail at the link.)
    fn new_enough(self) -> Result<Ndk, String> {
        let says = std::fs::read_to_string(self.folder.join("source.properties")).unwrap_or_default();
        let version = says.lines().find_map(|line| line.strip_prefix("Pkg.Revision")?.trim_start().strip_prefix('=').map(str::trim));
        match version.and_then(|version| version.split('.').next()?.parse::<u32>().ok()) {
            Some(major) if major < OLDEST_NDK => Err(format!(
                "the Android NDK in {} is version {}, and {OLDEST_NDK} or newer is needed: install a newer \"NDK (Side by side)\" in Android Studio's SDK Manager, or get it from https://developer.android.com/ndk/downloads and set ANDROID_NDK_HOME to its folder",
                self.folder.display(),
                version.unwrap_or_default()
            )),
            _ => Ok(self),
        }
    }

    /// The NDK in `folder`, if one is there.
    fn at(folder: &Path) -> Option<Ndk> {
        let hosts = std::fs::read_dir(folder.join("toolchains").join("llvm").join("prebuilt")).ok()?;
        let clang = format!("clang{}", std::env::consts::EXE_SUFFIX);
        let bin = hosts.flatten().map(|host| host.path().join("bin")).find(|bin| bin.join(&clang).is_file())?;
        Some(Ndk { folder: folder.to_path_buf(), bin })
    }

    /// What Cargo, and the crates that build C code, need to know to build for Android.
    fn environment(&self) -> Vec<(&'static str, String)> {
        let tool = |name: &str| self.bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)).display().to_string();
        let target = format!("--target={TARGET}{API}");
        vec![
            ("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", tool("clang")),
            // (Alone: flags the player has set for programs of this system are not Android's.)
            ("CARGO_ENCODED_RUSTFLAGS", format!("-Clink-arg={target}")),
            ("CC_aarch64_linux_android", tool("clang")),
            ("CXX_aarch64_linux_android", tool("clang++")),
            ("AR_aarch64_linux_android", tool("llvm-ar")),
            ("CFLAGS_aarch64_linux_android", target.clone()),
            ("CXXFLAGS_aarch64_linux_android", target),
        ]
    }
}

/// The NDK to build with: the one the environment names, else the newest in the SDK.
fn find_ndk(env: &dyn Fn(&str) -> Option<OsString>, sdk: &Option<PathBuf>) -> Result<Ndk, String> {
    for name in ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT"] {
        if let Some(folder) = env(name).map(PathBuf::from) {
            return Ndk::at(&folder).ok_or(format!("{name} is {}, which holds no Android NDK for this system", folder.display()));
        }
    }
    let sdks = ["ANDROID_HOME", "ANDROID_SDK_ROOT"].iter().filter_map(|name| env(name).map(PathBuf::from)).chain(sdk.clone());
    let mut looked = Vec::new();
    for sdk in sdks {
        let folder = sdk.join("ndk");
        let mut found: Vec<(Vec<u64>, Ndk)> = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                // (Its folder is its version: 28.2.13676358.)
                let version = entry.file_name().to_string_lossy().split('.').map(|part| part.parse().ok()).collect::<Option<Vec<u64>>>()?;
                Some((version, Ndk::at(&entry.path())?))
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some((_, ndk)) = found.pop() {
            return Ok(ndk);
        }
        looked.push(folder.display().to_string());
    }
    let looked = if looked.is_empty() { String::new() } else { format!(" (looked in {})", looked.join(" and ")) };
    Err(format!(
        "Android's NDK, which builds the game for a device, was not found{looked}. Install \"NDK (Side by side)\" in Android Studio's SDK Manager, or get it from https://developer.android.com/ndk/downloads and set ANDROID_NDK_HOME to its folder"
    ))
}

/// Has rustup add Rust's libraries for Android where the Rust that the workspace `dir` is built with
/// has none; where that fails, says what to do. (That Rust is found as the build finds it, which may
/// be another than the first on the path.)
fn ensure_target(dir: &Path) -> Result<(), String> {
    let env = build::child_env(dir, "cargo");
    let there = || -> Result<bool, String> {
        let asked = build::command("rustc").args(["--print", "target-libdir", "--target", TARGET]).current_dir(dir).envs(env.clone()).output().map_err(|e| format!("Rust could not be asked for its Android libraries: {e}"))?;
        Ok(asked.status.success() && Path::new(String::from_utf8_lossy(&asked.stdout).trim()).is_dir())
    };
    if there()? {
        return Ok(());
    }
    println!("Adding Rust's libraries for Android (rustup target add {TARGET})");
    let added = build::command("rustup").args(["target", "add", TARGET]).current_dir(dir).envs(env.clone()).status();
    if added.is_ok_and(|status| status.success()) && there()? {
        return Ok(());
    }
    let toolchain = env.iter().find(|(name, _)| name == "RUSTUP_TOOLCHAIN").map(|(_, name)| name.to_string_lossy().into_owned());
    let of = toolchain.map_or(String::new(), |name| format!("--toolchain {name} "));
    Err(format!("Rust has no libraries for Android, and they could not be added: run `rustup target add {of}{TARGET}` in a terminal, then this again (a Rust that did not come from https://rustup.rs has none to add)"))
}

/// The number of the app contract the library at `path` was built for.
fn contract_of(path: &Path) -> Result<u32, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Its name is among those the library exports, each with a zero before it and after.
    let mut found: Vec<u32> = bytes
        .windows(CONTRACT.len())
        .enumerate()
        .filter(|&(at, name)| name == CONTRACT && at > 0 && bytes[at - 1] == 0)
        .filter_map(|(at, _)| {
            let digits: Vec<u8> = bytes[at + CONTRACT.len()..].iter().copied().take_while(u8::is_ascii_digit).take(9).collect();
            let ends = bytes.get(at + CONTRACT.len() + digits.len()) == Some(&0);
            ends.then(|| String::from_utf8(digits).ok()?.parse().ok()).flatten()
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [contract] => Ok(contract),
        [] => Err(format!("{} does not say which app it is for: it is not the game's library", path.display())),
        _ => Err(format!("{} says it is for more than one app: {found:?}", path.display())),
    }
}

/// Every file under `folder`, with its path there as the zip has it, in order.
fn files_under(folder: &Path) -> std::io::Result<Vec<(String, PathBuf, u64)>> {
    fn add(folder: &Path, name: &str, files: &mut Vec<(String, PathBuf, u64)>) -> std::io::Result<()> {
        let mut inside: Vec<_> = std::fs::read_dir(folder)?.collect::<Result<_, _>>()?;
        inside.sort_by_key(|entry| entry.file_name());
        for entry in inside {
            let (path, file) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
            if file == ".DS_Store" {
                continue;
            }
            // (What a link leads to, not the link.)
            let meta = std::fs::metadata(&path)?;
            if meta.is_dir() {
                add(&path, &format!("{name}{file}/"), files)?;
            } else {
                files.push((format!("{name}{file}"), path, meta.len()));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    add(folder, "", &mut files)?;
    Ok(files)
}

/// Packs the zip: `manifest.json` first, then the library, the game's files and the HD pack, none
/// of them compressed (the game's files are already). The app reads the manifest's fields by name
/// (`GameBundleManifest`).
fn pack_bundle(out: &Path, root: &Path, game: &Path, library: &Path, pack: Option<&Path>) -> AnyResult<PathBuf> {
    let mut id = [0u8; 6];
    std::fs::File::open(game.join("sys").join("boot.bin")).and_then(|mut file| file.read_exact(&mut id))?;
    if !id.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return Err(format!("{} does not say which game it is", game.join("sys").join("boot.bin").display()).into());
    }
    let id = String::from_utf8_lossy(&id).into_owned();
    let contract = contract_of(library)?;
    let sum: String = Sha256::digest(std::fs::read(library)?).iter().map(|b| format!("{b:02x}")).collect();
    let mut files = vec![("lib/arm64-v8a/libmain.so".to_string(), library.to_path_buf(), std::fs::metadata(library)?.len())];
    for (folder, name) in [(Some(game), "extracted/"), (pack, "hd/pack/")] {
        if let Some(folder) = folder {
            let inside = files_under(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            files.extend(inside.into_iter().map(|(file, path, size)| (format!("{name}{file}"), path, size)));
        }
    }
    // What comes with the program goes in with the game's files, the one folder the app unpacks whole
    // (`shipped_folder` in game/app/src/main.rs looks there).
    for name in ["costumes", "loading"] {
        let folder = root.join(name);
        if folder.is_dir() {
            let inside = files_under(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            files.extend(inside.into_iter().map(|(file, path, size)| (format!("extracted/cosmic/{name}/{file}"), path, size)));
        }
    }
    let total: u64 = files.iter().map(|(_, _, size)| size).sum();
    if let Some(free) = build::free_space_gb(out)
        && free < total as f64 / 1e9 + 0.2
    {
        return Err(format!("{} has {free:.1} GB free, and the zip takes {:.1} GB", out.display(), total as f64 / 1e9).into());
    }
    let manifest = format!(
        "{{\"format\":1,\"game_id\":\"{id}\",\"contract\":{contract},\"library\":\"lib/arm64-v8a/libmain.so\",\"library_sha256\":\"{sum}\",\"extracted\":\"extracted/\",\"hd\":{},\"made_by\":\"sb4 android {}\"}}\n",
        if pack.is_some() { "\"hd/pack/\"" } else { "null" },
        env!("CARGO_PKG_VERSION"),
    );
    let bundle = out.join(format!("faceship-game-{id}-c{contract}.zip"));
    // Under another name until it is whole: one of before stays until then, and none is half made.
    // (One name for it, so that what a stopped run left is written over, not left for good.)
    let part = out.join(format!(".faceship-game-{id}.part"));
    println!("{} files, {:.1} GB", files.len() + 1, total as f64 / 1e9);
    let written = std::fs::File::create(&part).map_err(AnyError::from).and_then(|file| write_zip(file, &manifest, &files)).and_then(|()| Ok(std::fs::rename(&part, &bundle)?));
    match written {
        Ok(()) => Ok(bundle),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(format!("the zip could not be written: {e}").into())
        }
    }
}

type AnyError = Box<dyn std::error::Error>;

fn write_zip(file: impl Write + Seek, manifest: &str, files: &[(String, PathBuf, u64)]) -> AnyResult<()> {
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::with_capacity(1 << 20, file));
    zip.start_file("manifest.json", options)?;
    zip.write_all(manifest.as_bytes())?;
    let mut buffer = vec![0u8; 1 << 20];
    let (mut done, mut said) = (0u64, 0u64);
    for (name, path, size) in files {
        let failed = |e: std::io::Error| format!("{}: {e}", path.display());
        let mut from = std::fs::File::open(path).map_err(failed)?;
        // (A file of 4 GB or more needs its sizes written longer, and to be said before.)
        zip.start_file(name.as_str(), options.large_file(*size >= u64::from(u32::MAX)))?;
        loop {
            let read = from.read(&mut buffer).map_err(failed)?;
            if read == 0 {
                break;
            }
            zip.write_all(&buffer[..read])?;
            done += read as u64;
        }
        if done / 1_000_000_000 > said {
            said = done / 1_000_000_000;
            println!("  {said} GB");
        }
    }
    zip.finish()?.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-android-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(path: PathBuf, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn ndk(folder: &Path) {
        put(folder.join("toolchains/llvm/prebuilt/this-system/bin").join(format!("clang{}", std::env::consts::EXE_SUFFIX)), b"");
    }

    #[test]
    fn the_newest_ndk_is_taken_unless_one_is_named() {
        let dir = folder("ndk");
        for version in ["9.0.1", "28.2.13676358", "28.10.1", "27.9.9"] {
            ndk(&dir.join("ndk").join(version));
        }
        // Neither a version, nor one with nothing in it.
        ndk(&dir.join("ndk").join("newest"));
        std::fs::create_dir_all(dir.join("ndk").join("99.0.0")).unwrap();
        let none = |_: &str| None;
        let found = find_ndk(&none, &Some(dir.clone())).unwrap();
        assert_eq!(found.folder, dir.join("ndk").join("28.10.1"));
        let env = found.environment();
        let of = |name: &str| env.iter().find(|(n, _)| *n == name).unwrap().1.clone();
        assert!(of("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER").contains("this-system"));
        assert_eq!(of("CARGO_ENCODED_RUSTFLAGS"), "-Clink-arg=--target=aarch64-linux-android31");
        // The one named, whatever else there is; and named wrongly it is said, not passed over.
        let named = dir.join("ndk").join("9.0.1");
        let env = |name: &str| (name == "ANDROID_NDK_ROOT").then(|| named.clone().into_os_string());
        assert_eq!(find_ndk(&env, &Some(dir.clone())).unwrap().folder, named);
        let env = |name: &str| (name == "ANDROID_NDK_HOME").then(|| dir.clone().into_os_string());
        assert!(find_ndk(&env, &Some(dir.clone())).unwrap_err().starts_with("ANDROID_NDK_HOME is "));
        let error = find_ndk(&none, &Some(dir.join("nowhere"))).unwrap_err();
        assert!(error.contains("nowhere") && error.contains("ANDROID_NDK_HOME"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_games_files_are_found_in_a_dolphin_extraction_too() {
        let dir = folder("game");
        for (given, holds) in [("setup", "setup"), ("dolphin", "dolphin/DATA")] {
            for file in ["boot.bin", "main.dol"] {
                put(dir.join(holds).join("sys").join(file), b"x");
            }
            assert_eq!(game_in(&dir.join(given)).unwrap(), dir.join(given).join(Path::new(holds).strip_prefix(given).unwrap()).components().collect::<PathBuf>());
        }
        put(dir.join("half/sys/boot.bin"), b"x");
        assert!(game_in(&dir.join("half")).unwrap_err().contains("extracted to"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_ndk_that_is_too_old_is_said_before_anything_is_built() {
        let dir = folder("old-ndk");
        let ndk = || Ndk { folder: dir.clone(), bin: dir.join("bin") };
        assert_eq!(ndk().new_enough(), Ok(ndk()), "one that does not say is tried");
        for (says, good) in [("21.4.7075529", false), ("27.3.13750724", false), ("28.2.13676358", true), ("29.0.1", true)] {
            put(dir.join("source.properties"), format!("Pkg.Desc = Android NDK\r\nPkg.Revision = {says}\r\n").as_bytes());
            assert_eq!(ndk().new_enough().is_ok(), good, "{says}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_copy_of_another_version_is_told_from_this_one() {
        assert_eq!(version_in("[workspace.package]\r\nedition = \"2024\"\r\nversion = \"1.2.3\"\r\n[workspace.dependencies]\r\nx = { version = \"9\" }\r\n"), Some("1.2.3"));
        assert_eq!(version_in("[workspace]\n"), None);
        // (This source's own: this program's version.)
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        assert_eq!(its_own_tools(&root).unwrap(), None);
        // One from before there was anything for Android.
        let dir = folder("old-copy");
        put(dir.join("Cargo.toml"), b"[workspace.package]\nversion = \"1.1.3\"\n");
        let error = its_own_tools(&dir).unwrap_err().to_string();
        assert!(error.contains("1.1.3") && error.contains("update it first"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_zip_is_never_made_in_the_checkout() {
        let dir = folder("out");
        let root = dir.join("checkout");
        std::fs::create_dir_all(&root).unwrap();
        for inside in [root.clone(), root.join("bundles"), dir.join("elsewhere").join("..").join("checkout").join("x")] {
            assert!(out_folder(&root, Some(&inside)).is_err(), "{}", inside.display());
        }
        assert!(!root.join("bundles").exists(), "nothing is left of it");
        let beside = dir.join("checkout-bundles");
        assert_eq!(out_folder(&root, Some(&beside)).unwrap(), beside);
        assert!(beside.is_dir());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_library_says_which_app_it_is_for() {
        let dir = folder("contract");
        let library = dir.join("libmain.so");
        let of = |bytes: &[u8]| {
            std::fs::write(&library, bytes).unwrap();
            contract_of(&library)
        };
        assert_eq!(of(b"\x7fELF\0SDL_main\0faceship_contract_v12\0rest"), Ok(12));
        assert_eq!(of(b"\0faceship_contract_v3\0 again \0faceship_contract_v3\0"), Ok(3));
        assert!(of(b"\0faceship_contract_v3\0faceship_contract_v4\0").is_err());
        assert!(of(b"\0faceship_contract_v\0not_faceship_contract_v5\0").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_zip_holds_what_the_app_reads() {
        let dir = folder("zip");
        let (game, pack, out, library) = (dir.join("game"), dir.join("pack"), dir.join("out"), dir.join("libmain.so"));
        std::fs::create_dir_all(&out).unwrap();
        put(game.join("sys/boot.bin"), b"SB4E01 and the rest");
        put(game.join("sys/main.dol"), b"program");
        put(game.join("files/a b/c.arc"), b"");
        put(game.join("files/.DS_Store"), b"not the game's");
        put(pack.join("pack.toml"), b"recipe = 7");
        put(library.clone(), b"\0faceship_contract_v1\0");
        put(dir.join("costumes").join("ObjectData").join("Hat.arc"), b"hat");
        for with_pack in [false, true] {
            let made = pack_bundle(&out, &dir, &game, &library, with_pack.then_some(pack.as_path())).unwrap();
            assert_eq!(made, out.join("faceship-game-SB4E01-c1.zip"));
            let mut zip = zip::ZipArchive::new(std::fs::File::open(&made).unwrap()).unwrap();
            let names: Vec<String> = (0..zip.len()).map(|i| zip.by_index(i).unwrap().name().unwrap().into_owned()).collect();
            let mut expected = vec!["manifest.json", "lib/arm64-v8a/libmain.so", "extracted/files/a b/c.arc", "extracted/sys/boot.bin", "extracted/sys/main.dol"];
            expected.extend(with_pack.then_some("hd/pack/pack.toml"));
            expected.push("extracted/cosmic/costumes/ObjectData/Hat.arc");
            assert_eq!(names, expected);
            let mut text = String::new();
            zip.by_name("manifest.json").unwrap().read_to_string(&mut text).unwrap();
            let sum: String = Sha256::digest(b"\0faceship_contract_v1\0").iter().map(|b| format!("{b:02x}")).collect();
            let hd = if with_pack { "\"hd/pack/\"" } else { "null" };
            assert_eq!(text.trim_end(), format!("{{\"format\":1,\"game_id\":\"SB4E01\",\"contract\":1,\"library\":\"lib/arm64-v8a/libmain.so\",\"library_sha256\":\"{sum}\",\"extracted\":\"extracted/\",\"hd\":{hd},\"made_by\":\"sb4 android {}\"}}", env!("CARGO_PKG_VERSION")));
            let mut program = Vec::new();
            zip.by_name("extracted/sys/main.dol").unwrap().read_to_end(&mut program).unwrap();
            assert_eq!(program, b"program");
        }
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1, "nothing half made is left beside it");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
