//! The crates a build uses, put right where they are damaged on the player's drive.
//!
//! A PC that goes off or crashes while Cargo unpacks a crate can be left with files of the right
//! length that hold nothing but zeros: the drive had made room for them, and what they hold was
//! not written yet. Cargo marks a crate it has unpacked and never looks at it again, nor at the
//! archive it was fetched as, so every build from then on fails on that crate, in words no
//! player can make sense of (`error: unknown start of token: \u{0}`, in a setup of 1.1.3).
//!
//! So a build that failed is asked about here ([`mend`]). The crates it named are compared with
//! what they should be: the archive with the checksum in `Cargo.lock`, and each file unpacked
//! from it with the archive. Where one is damaged, all the others the build uses are looked at
//! too (what was written in the same moment is damaged with it), and each damaged one is taken
//! out of Cargo's folder, which Cargo then unpacks or fetches again by itself. Nothing else in
//! Cargo's folder is touched, and a crate that is as it should be never is.

use crate::tar;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A crate `Cargo.lock` names, with the SHA-256 of its archive.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Locked {
    name: String,
    version: String,
    checksum: String,
}

/// What is damaged of a crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Damage {
    /// The files unpacked from its archive, which is whole: unpacked again, with no network.
    Unpacked,
    /// The archive itself: fetched again.
    Archive,
}

/// A damaged crate, in one of the folders Cargo keeps for each registry.
struct Found<'a> {
    of: &'a Locked,
    registry: OsString,
    damage: Damage,
}

/// Whether a name or a version is what those of crates are made of, so that a path made with it
/// stays in its folder.
fn plain(text: &str) -> bool {
    !text.is_empty() && !text.starts_with('.') && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
}

/// The crates of a `Cargo.lock` that come from a registry.
fn locked(lock: &str) -> Vec<Locked> {
    let mut crates = Vec::new();
    for package in lock.split("[[package]]").skip(1) {
        let field = |key: &str| {
            let value = package.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(" = "))?;
            Some(value.trim().trim_matches('"').to_string())
        };
        if let (Some(name), Some(version), Some(checksum)) = (field("name"), field("version"), field("checksum"))
            && plain(&name)
            && plain(&version)
        {
            crates.push(Locked { name, version, checksum });
        }
    }
    crates
}

impl Locked {
    /// The name of its folder and, with `.crate`, of its archive.
    fn folder(&self) -> String {
        format!("{}-{}", self.name, self.version)
    }

    /// Whether a build's output names it: by its folder, in a path to one of its files, or as
    /// Cargo writes a crate, between backquotes (`` `quote` ``, `` `quote v1.0.47` ``).
    fn named_in(&self, output: &str) -> bool {
        let folder = self.folder();
        let in_a_path = output.match_indices(&folder).any(|(at, _)| {
            let (before, after) = (output[..at].chars().next_back(), output[at + folder.len()..].chars().next());
            matches!(before, Some('/' | '\\' | '`')) && after.is_none_or(|c| matches!(c, '/' | '\\' | '`' | '.' | '\n' | '\r'))
        });
        in_a_path || output.contains(&format!("`{}`", self.name)) || output.contains(&format!("`{} v{}", self.name, self.version))
    }
}

/// What is damaged of `of` in Cargo's folder `registry` (one registry's name in it `name`);
/// `None` where nothing is, and where the crate is not there to look at.
fn damage(registry: &Path, name: &OsString, of: &Locked) -> Option<Damage> {
    let bytes = match std::fs::read(archive_of(registry, name, of)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => return Some(Damage::Archive),
    };
    let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if sum != of.checksum {
        return Some(Damage::Archive);
    }
    let unpacked = unpacked_of(registry, name, of);
    // (One without Cargo's mark is unpacked again by Cargo as it is.)
    if !unpacked.join(MARK).is_file() {
        return None;
    }
    let same = tar::walk(GzDecoder::new(&bytes[..]), |entry, data| {
        let Some(file) = tar::inside(&entry.path, 1).map_err(tar::invalid)?.filter(|_| entry.kind == tar::Kind::File) else { return Ok(()) };
        let mut should = Vec::new();
        data.read_to_end(&mut should)?;
        if std::fs::read(unpacked.join(file))? == should { Ok(()) } else { Err(tar::invalid("not as it was unpacked")) }
    });
    same.is_err().then_some(Damage::Unpacked)
}

/// The file with which Cargo marks a crate it has unpacked.
const MARK: &str = ".cargo-ok";

fn archive_of(registry: &Path, name: &OsString, of: &Locked) -> PathBuf {
    registry.join("cache").join(name).join(format!("{}.crate", of.folder()))
}

fn unpacked_of(registry: &Path, name: &OsString, of: &Locked) -> PathBuf {
    registry.join("src").join(name).join(of.folder())
}

/// The damaged ones of `crates`, looked at several at a time.
fn damaged<'a>(registry: &Path, crates: &[&'a Locked]) -> Vec<Found<'a>> {
    // (A file there is none, such as the `.DS_Store` a Mac leaves in a folder that was looked at.)
    let registries: Vec<OsString> = std::fs::read_dir(registry.join("cache")).into_iter().flatten().flatten().filter(|entry| entry.path().is_dir()).map(|entry| entry.file_name()).collect();
    let (next, found) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(crates.len()) {
            scope.spawn(|| {
                while let Some(of) = crates.get(next.fetch_add(1, Ordering::Relaxed)) {
                    for name in &registries {
                        if let Some(damage) = damage(registry, name, of) {
                            found.lock().unwrap().push(Found { of, registry: name.clone(), damage });
                        }
                    }
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap();
    found.sort_by_key(|f| f.of.folder());
    found
}

/// Takes a damaged crate out of Cargo's folder. Its mark goes first: without it Cargo unpacks the
/// crate again whatever is left of the folder.
fn remove(registry: &Path, found: &Found) -> io::Result<()> {
    let gone = |result: io::Result<()>| match result {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    let unpacked = unpacked_of(registry, &found.registry, found.of);
    gone(std::fs::remove_file(unpacked.join(MARK)))?;
    let _ = std::fs::remove_dir_all(&unpacked);
    if found.damage == Damage::Archive {
        gone(std::fs::remove_file(archive_of(registry, &found.registry, found.of)))?;
    }
    Ok(())
}

/// Cargo's own folder: `CARGO_HOME`, or `.cargo` in the player's.
pub fn cargo_home() -> Option<PathBuf> {
    std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?).join(".cargo")))
}

/// After a Cargo build that failed: `workspace` is the folder with its `Cargo.lock`, and `output`
/// the last of what it printed. Puts right the crates that are damaged (see above), telling it
/// with `say`, a line at a time. Returns whether there were any, and the build is worth another try.
/// No build may be running: it could be reading what is taken away.
pub fn mend(workspace: &Path, output: &str, say: &mut dyn FnMut(&str)) -> bool {
    cargo_home().is_some_and(|home| mend_in(&home.join("registry"), workspace, output, say))
}

fn mend_in(registry: &Path, workspace: &Path, output: &str, say: &mut dyn FnMut(&str)) -> bool {
    let Ok(lock) = std::fs::read_to_string(workspace.join("Cargo.lock")) else { return false };
    let crates = locked(&lock);
    let named: Vec<&Locked> = crates.iter().filter(|c| c.named_in(output)).collect();
    if damaged(registry, &named).is_empty() {
        return false;
    }
    say("note: a part of the build that Cargo fetched is damaged on this drive, as a PC that went off or crashed while it was written leaves it: looking at the others");
    let (mut again, mut stuck) = (Vec::new(), false);
    for found in damaged(registry, &crates.iter().collect::<Vec<_>>()) {
        let what = format!("{} {}", found.of.name, found.of.version);
        match remove(registry, &found) {
            Ok(()) => again.push(what),
            Err(e) => {
                stuck = true;
                say(&format!("note: {what} is damaged and could not be taken out of {} ({e})", registry.display()));
            }
        }
    }
    if !again.is_empty() {
        say(&format!("note: damaged, and fetched or unpacked again now: {}", again.join(", ")));
    }
    // (One that is stuck would fail the next build as it failed this one.)
    !again.is_empty() && !stuck
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const REGISTRY: &str = "index.crates.io-1949cf8c6b5b557f";

    /// A tar archive of `files`, packed as crates are.
    fn packed(files: &[(String, &[u8])]) -> Vec<u8> {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        for (name, data) in files {
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[100..108].copy_from_slice(b"0000644\0");
            header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
            header[156] = b'0';
            header[257..263].copy_from_slice(b"ustar\0");
            header[148..156].copy_from_slice(b"        ");
            let sum: u64 = header.iter().map(|b| u64::from(*b)).sum();
            header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            out.write_all(&header).unwrap();
            out.write_all(data).unwrap();
            out.write_all(&vec![0u8; tar::padding(data.len() as u64) as usize]).unwrap();
        }
        out.write_all(&[0u8; 1024]).unwrap();
        out.finish().unwrap()
    }

    /// A Cargo folder with `names` (version 1.2.3) fetched and unpacked, and a workspace whose
    /// lock file has them. Returns the registry's folder and the workspace.
    fn cargo(test: &str, names: &[&str]) -> (PathBuf, PathBuf) {
        let top = std::env::temp_dir().join(format!("sb4-mend-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let (registry, workspace) = (top.join("registry"), top.join("workspace"));
        std::fs::create_dir_all(registry.join("cache").join(REGISTRY)).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let mut lock = "version = 4\n\n[[package]]\nname = \"own\"\nversion = \"1.0.0\"\n".to_string();
        for name in names {
            let files: [(&str, &[u8]); 2] = [("Cargo.toml", b"[package]\n"), ("src/lib.rs", b"pub fn it() {}\n")];
            let bytes = packed(&files.map(|(file, data)| (format!("{name}-1.2.3/{file}"), data)));
            let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            std::fs::write(registry.join("cache").join(REGISTRY).join(format!("{name}-1.2.3.crate")), bytes).unwrap();
            let unpacked = registry.join("src").join(REGISTRY).join(format!("{name}-1.2.3"));
            std::fs::create_dir_all(unpacked.join("src")).unwrap();
            for (file, data) in files {
                std::fs::write(unpacked.join(file), data).unwrap();
            }
            std::fs::write(unpacked.join(MARK), "{\"v\":1}").unwrap();
            lock += &format!("\n[[package]]\nname = \"{name}\"\nversion = \"1.2.3\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{sum}\"\ndependencies = [\n \"libc\",\n]\n");
        }
        std::fs::write(workspace.join("Cargo.lock"), lock).unwrap();
        (registry, workspace)
    }

    fn unpacked(registry: &Path, name: &str) -> PathBuf {
        registry.join("src").join(REGISTRY).join(format!("{name}-1.2.3"))
    }

    fn archive(registry: &Path, name: &str) -> PathBuf {
        registry.join("cache").join(REGISTRY).join(format!("{name}-1.2.3.crate"))
    }

    fn mended(registry: &Path, workspace: &Path, output: &str) -> (bool, String) {
        let mut said = String::new();
        let again = mend_in(registry, workspace, output, &mut |line| said += &format!("{line}\n"));
        (again, said)
    }

    #[test]
    fn a_crate_of_zeros_is_taken_out_with_the_others_damaged_and_the_whole_ones_stay() {
        let (registry, workspace) = cargo("zeros", &["openxr-sys", "sys", "quote", "ash"]);
        // The player's: files as long as they should be, of zeros. Another of the same moment, which
        // the build had not come to yet.
        std::fs::write(unpacked(&registry, "openxr-sys").join("src").join("lib.rs"), [0u8; 15]).unwrap();
        std::fs::remove_file(unpacked(&registry, "ash").join("Cargo.toml")).unwrap();
        let output = "error: unknown start of token: \\u{0}\n --> C:\\Users\\a\\.cargo\\registry\\src\\index.crates.io-1949cf8c6b5b557f\\openxr-sys-1.2.3\\src\\lib.rs:1:1\nerror: could not compile `openxr-sys` (lib) due to 1 previous error";
        let (again, said) = mended(&registry, &workspace, output);
        assert!(again && said.contains("ash 1.2.3, openxr-sys 1.2.3"), "{said}");
        for (name, stays) in [("openxr-sys", false), ("ash", false), ("sys", true), ("quote", true)] {
            assert_eq!(unpacked(&registry, name).is_dir(), stays, "{name}");
            // (The archives are whole: nothing has to be fetched.)
            assert!(archive(&registry, name).is_file(), "{name}");
        }
        // Asked again, there is nothing to put right: a build is tried once more, not for ever.
        assert!(!mended(&registry, &workspace, output).0);
        let _ = std::fs::remove_dir_all(registry.parent().unwrap());
    }

    #[test]
    fn a_damaged_archive_goes_too_and_is_fetched_again() {
        let (registry, workspace) = cargo("archive", &["quote", "ash"]);
        // (What a file manager left in the folder of the registries is none.)
        std::fs::write(registry.join("cache").join(".DS_Store"), b"x").unwrap();
        assert_eq!(mended(&registry, &workspace, "`quote`"), (false, String::new()));
        let whole = std::fs::read(archive(&registry, "quote")).unwrap();
        std::fs::write(archive(&registry, "quote"), vec![0u8; whole.len()]).unwrap();
        let output = "error: failed to unpack package `quote v1.2.3`";
        assert!(mended(&registry, &workspace, output).0);
        assert!(!archive(&registry, "quote").exists() && !unpacked(&registry, "quote").exists());
        assert!(archive(&registry, "ash").exists() && unpacked(&registry, "ash").exists());
        let _ = std::fs::remove_dir_all(registry.parent().unwrap());
    }

    #[test]
    fn a_build_that_failed_for_another_reason_takes_nothing_out() {
        let (registry, workspace) = cargo("whole", &["quote", "ash"]);
        // Damaged, and nothing of the failure's: the reason is another, and is what is told.
        std::fs::write(unpacked(&registry, "ash").join("Cargo.toml"), b"").unwrap();
        for output in ["error: linker `cc` not found\nerror: could not compile `quote` (build script)", "error[E0308]: mismatched types\n --> game/app/src/main.rs:1:1", ""] {
            assert_eq!(mended(&registry, &workspace, output), (false, String::new()), "{output}");
        }
        assert!(unpacked(&registry, "ash").exists());
        // A workspace with no lock file, and a Cargo that has fetched nothing.
        assert!(!mended(&registry, &registry, "`ash`").0);
        assert!(!mended(&workspace, &workspace, "`ash`").0);
        let _ = std::fs::remove_dir_all(registry.parent().unwrap());
    }

    #[test]
    fn a_crate_is_named_whole_and_one_out_of_its_folder_is_not_taken() {
        let of = |name: &str| Locked { name: name.into(), version: "1.2.3".into(), checksum: String::new() };
        for output in ["/registry/src/x/sys-1.2.3/src/lib.rs", "\\sys-1.2.3\\build.rs", "`sys`", "`sys v1.2.3`", "`sys v1.2.3 (registry+https://x)`", "of /x/sys-1.2.3"] {
            assert!(of("sys").named_in(output), "{output}");
        }
        for output in ["/openxr-sys-1.2.3/src/lib.rs", "/sys-1.2.30/x", "   Compiling sys v1.2.3", "`openxr-sys`", "sys"] {
            assert!(!of("sys").named_in(output), "{output}");
        }
        assert!(locked("[[package]]\nname = \"../x\"\nversion = \"1.0.0\"\nchecksum = \"ab\"\n").is_empty());
        assert!(locked("[[package]]\nname = \"x\"\nversion = \"..\"\nchecksum = \"ab\"\n").is_empty());
    }
}
