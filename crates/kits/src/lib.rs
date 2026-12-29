//! The upscaler kits the game can load (see `crates/render/src/upscale.rs`): their makers' own
//! programs, fetched when the game is built, checked against the exact files this code was
//! written for, and kept in `<checkout>/hd/kits/<kit>/`, never in the repository. A file that
//! does not match is never used. Each kit is optional: without it the game offers no such
//! upscaler and draws as ever.
//!
//! This is a crate of its own, used by `sb4` and by `sb4-hd-pack`, so that fetching the kits
//! costs no build of the HD pack builder (its neural network stack takes minutes to compile).
//! `sb4 build` fetches the kits the player chose ([`Kit::used`] says which the game has bindings
//! for); `sb4 kits --all` fetches every one, to write bindings against.
//!
//! NVIDIA DLSS comes through NVIDIA Streamline (MIT), whose release has NVIDIA's signed programs
//! in it: its super resolution, Ray Reconstruction (the path tracer's denoiser), and its frame
//! generation with the Reflex and PC latency plugins that needs. The kit is fetched on the
//! user's yes, and kept apart from the game: a separate, optional folder, never in the
//! repository or linked into the game. On Linux (x86-64) DLSS's kit is instead DLSS's own Linux
//! programs, from NVIDIA's DLSS SDK, which the NVIDIA driver's NGX runs ([`DLSS_LINUX`]).
//!
//! Frame generation comes with the kits: AMD's FSR 3 with FidelityFX (its program replaces the
//! game's swapchain while it is on), NVIDIA's with Streamline (its plugin hooks the swapchain's
//! functions); see `crates/render/src/framegen.rs`. Streamline's Reflex is used only with DLSS
//! frame generation, which needs it; otherwise Reflex is Vulkan's `VK_NV_low_latency2`, with no
//! kit.
//!
//! Beside the kits: [`mend`], which puts right the crates of a build that are damaged on the
//! player's drive, for `sb4` and the launcher.
//!
//! Not here, and why (see PLAN.md, "Upscalers"): Intel's frame generation and XeLL, which have
//! no Vulkan path.
#![forbid(unsafe_code)]

pub mod mend;
pub mod net;
pub mod tar;

use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// How a fetched file is checked.
#[derive(Clone, Copy, Debug)]
pub enum Check {
    /// Its git blob id (SHA-1 of `blob <size>\0` and its bytes) in the maker's repository at
    /// the kit's tag: GitHub serves the file, and its tree names it so.
    GitBlob(&'static str),
    /// The SHA-256 of the whole file, as its maker's release page gives it.
    Sha256(&'static str),
}

/// A file fetched on its own, at `url`, kept as `name`.
pub struct File {
    pub name: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub check: Check,
}

/// Where a kit comes from.
pub enum Source {
    /// Files fetched one by one.
    Files(&'static [File]),
    /// A release archive, checked whole, and the files kept from it: each by its name, wherever
    /// in the archive it is (the names must be there once each).
    Archive { archive: File, take: &'static [&'static str] },
}

pub struct Kit {
    /// The name the settings and the game's kits folder use for it.
    pub id: &'static str,
    pub about: &'static str,
    pub source: Source,
    /// The game has bindings for it: `sb4 build` fetches it.
    pub used: bool,
}

/// A file of AMD's FidelityFX SDK at its tag v2.4.0, as GitHub serves it.
macro_rules! ffx {
    ($path:literal) => {
        concat!("https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX", $path)
    };
}

pub const KITS: &[Kit] = &[
    Kit {
        id: "fsr",
        // (These words are what a fetched kit's stamp says: changing them has every player who has the kit fetch it again.
        // The kit has FSR 4.1.2 too, which these words leave out for that reason; the game and `sb4 build` say it.)
        about: "AMD FidelityFX SDK 2.4.0 (FSR 3.1 upscaling and FSR 3 frame generation, Vulkan), AMD's signed programs under its MIT licence",
        source: Source::Files(&[
            File {
                name: "amd_fidelityfx_loader_vk.dll",
                url: ffx!("/signedbin/amd_fidelityfx_loader_vk.dll"),
                size: 39184,
                check: Check::GitBlob("fb9877780927cd41ee0a25d5cd9314da118ddd27"),
            },
            File {
                name: "amd_fidelityfx_upscaler_vk.dll",
                url: ffx!("/signedbin/amd_fidelityfx_upscaler_vk.dll"),
                size: 36135696,
                check: Check::GitBlob("9e2fade37c51fc2fd6323218bf3d736969e9dd2a"),
            },
            File {
                name: "amd_fidelityfx_framegeneration_vk.dll",
                url: ffx!("/signedbin/amd_fidelityfx_framegeneration_vk.dll"),
                size: 36806928,
                check: Check::GitBlob("ed7b4c7552821bed77b2839129a8c19514781835"),
            },
            File {
                name: "license.md",
                url: ffx!("/docs/license.md"),
                size: 65770,
                check: Check::GitBlob("aef7adddbcf121c1f7f1248fe97de0f7f7a3d719"),
            },
        ]),
        used: true,
    },
    Kit {
        id: "xess",
        about: "Intel XeSS SDK 3.0.2 (XeSS upscaling, Vulkan), Intel's program under the Intel Simplified Software License",
        source: Source::Archive {
            archive: File {
                name: "XeSS_SDK_3.0.2.zip",
                url: "https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip",
                size: 76839749,
                check: Check::Sha256("88b8a373f30e33f3558a77a93e634f11b8132fc3047ea1a8edeead32b8471990"),
            },
            // The upscaler (its Vulkan entry points are in the same program) and its licence.
            take: &["libxess.dll", "LICENSE.txt"],
        },
        used: true,
    },
    Kit {
        id: "dlss",
        about: "NVIDIA Streamline SDK 2.14.16 (DLSS super resolution, Ray Reconstruction, and frame generation with Reflex, Vulkan), NVIDIA's signed programs under their licences",
        source: Source::Archive {
            archive: File {
                name: "streamline-sdk-v2.14.16.zip",
                url: "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip",
                size: 276016170,
                check: Check::Sha256("32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b"),
            },
            // Streamline (its interposer and common plugin), its DLSS plugins (super resolution,
            // and Ray Reconstruction: `sl.dlss_d`), NVIDIA's programs for both, its frame
            // generation plugin and DLSS-G itself, the Reflex and PC latency plugins it needs, and
            // their licences (NGX's, as `nvngx_dlss.license.txt`, is for both of NVIDIA's DLSS
            // programs: the archive has no other): the release programs, not the development
            // ones beside them. (A kit fetched before Ray Reconstruction is put together again
            // from the archive kept in `downloads`: its stamp, and its files, are not this kit's.)
            take: &[
                "bin/x64/sl.interposer.dll",
                "bin/x64/sl.common.dll",
                "bin/x64/sl.dlss.dll",
                "bin/x64/sl.dlss_d.dll",
                "bin/x64/nvngx_dlss.dll",
                "bin/x64/nvngx_dlssd.dll",
                "bin/x64/nvngx_dlss.license.txt",
                "bin/x64/sl.dlss_g.dll",
                "bin/x64/nvngx_dlssg.dll",
                "bin/x64/sl.reflex.dll",
                "bin/x64/sl.pcl.dll",
                "bin/x64/reflex.license.txt",
                "license.txt",
                "3rd-party-licenses.md",
            ],
        },
        used: true,
    },
];

pub fn find(id: &str) -> Option<&'static Kit> {
    KITS.iter().find(|k| k.id == id)
}

/// The release of this project that has FSR's upscaler built for Linux, by
/// `.github/workflows/fsr-linux.yml` (`tools/fsr-linux/build.sh`).
pub const FSR_LINUX_RELEASE: &str = "fsr-linux-1";

/// The size and SHA-256 of the two libraries of [`FSR_LINUX_RELEASE`], as its workflow run prints
/// them: the API library the game loads, then the Vulkan backend beside it. None until that
/// release is made, and FSR is not offered on Linux till then.
pub const FSR_LINUX_PINS: Option<[(u64, &str); 2]> = None;

/// AMD FSR 3.1's upscaler for Linux: the two libraries of [`FSR_LINUX_RELEASE`], and the licence
/// of the port of AMD's SDK they are built from (AMD's MIT licence), at the commit built. None
/// while [`FSR_LINUX_PINS`] is.
pub fn fsr_linux() -> Option<&'static Kit> {
    static KIT: std::sync::OnceLock<Option<Kit>> = std::sync::OnceLock::new();
    KIT.get_or_init(|| fsr_linux_kit(FSR_LINUX_PINS?)).as_ref()
}

fn fsr_linux_kit(pins: [(u64, &'static str); 2]) -> Option<Kit> {
    let release = |name: &'static str, (size, sum): (u64, &'static str)| File {
        name,
        url: format!("https://github.com/tangerineturtle1/Starship/releases/download/{FSR_LINUX_RELEASE}/{name}").leak(),
        size,
        check: Check::Sha256(sum),
    };
    let files = vec![
        release(sb4_hd::FSR_LINUX_LIBRARY, pins[0]),
        release("libffx_backend_vk_x64.so", pins[1]),
        File {
            name: "LICENSE.txt",
            url: "https://raw.githubusercontent.com/ychwch/FidelityFX-SDK-Linux/2c90b7f4b877b97e5779aa4d09d338c1e29cb75c/LICENSE.txt",
            size: 1115,
            check: Check::GitBlob("3712e34adea415aa00dab08625ce7224b27f1706"),
        },
    ];
    Some(Kit {
        id: "fsr",
        about: "AMD FSR 3.1 upscaling for Linux (Vulkan), built by this project from a port of AMD's FidelityFX SDK under AMD's MIT licence",
        source: Source::Files(files.leak()),
        used: true,
    })
}

/// A file of NVIDIA's DLSS SDK at its tag v310.9.16, as GitHub serves it.
macro_rules! dlss_sdk {
    ($path:literal) => {
        concat!("https://raw.githubusercontent.com/NVIDIA/DLSS/v310.9.16/", $path)
    };
}

/// NVIDIA DLSS on Linux (x86-64). Streamline has no Linux release, so the game runs DLSS through
/// NGX, which comes with NVIDIA's Linux driver (`libnvidia-ngx.so.1`) and loads these, DLSS's own
/// Linux programs from NVIDIA's DLSS SDK: super resolution and Ray Reconstruction. There is no
/// frame generation (NGX on Linux has it only for a program that presents its pictures itself).
/// The files are pinned by the SDK's git blobs, as GitHub serves them.
pub static DLSS_LINUX: Kit = Kit {
    id: "dlss",
    about: "NVIDIA DLSS SDK 310.9.16 for Linux (DLSS super resolution and Ray Reconstruction, run by the NVIDIA driver's NGX, Vulkan), NVIDIA's programs under the NVIDIA RTX SDKs licence",
    source: Source::Files(&[
        File {
            name: sb4_hd::DLSS_LINUX_LIBRARY,
            url: dlss_sdk!("lib/Linux_x86_64/rel/libnvidia-ngx-dlss.so.310.9.16"),
            size: 59481944,
            check: Check::GitBlob("c0d8c62499ba768b125243a975dd8bc861d46dee"),
        },
        File {
            name: "libnvidia-ngx-dlssd.so.310.9.16",
            url: dlss_sdk!("lib/Linux_x86_64/rel/libnvidia-ngx-dlssd.so.310.9.16"),
            size: 48238232,
            check: Check::GitBlob("67670efa30ef264066013468b8ebca73bc1c44e0"),
        },
        File {
            name: "LICENSE.txt",
            url: dlss_sdk!("LICENSE.txt"),
            size: 26620,
            check: Check::GitBlob("80756566d773cdac55179c5ae16c4495df7f73b5"),
        },
    ]),
    used: true,
};

/// The kit `id` as this system takes it: on Windows each kit's own programs; on Linux FSR's
/// upscaler built for it ([`fsr_linux`]) and on x86-64 DLSS's Linux programs ([`DLSS_LINUX`]),
/// and no other; elsewhere none.
pub fn for_this_system(id: &str) -> Option<&'static Kit> {
    if cfg!(windows) {
        find(id)
    } else if cfg!(target_os = "linux") {
        match id {
            "fsr" => fsr_linux(),
            "dlss" if cfg!(target_arch = "x86_64") => Some(&DLSS_LINUX),
            _ => None,
        }
    } else {
        None
    }
}

impl Kit {
    /// How many bytes a first fetch downloads.
    pub fn download_size(&self) -> u64 {
        match &self.source {
            Source::Files(files) => files.iter().map(|f| f.size).sum(),
            Source::Archive { archive, .. } => archive.size,
        }
    }

    /// The download in plain words, in megabytes.
    pub fn download_words(&self) -> String {
        format!("{} MB", (self.download_size() as f64 / 1e6).round() as u64)
    }
}

/// Largest file accepted from the network.
const MAX_DOWNLOAD: u64 = 1 << 30;

/// The written record of a fetched kit, in its folder, which the game reads: what it is and
/// where it came from. A kit folder without it is incomplete.
pub const STAMP: &str = sb4_hd::KIT_STAMP;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether the file at `path` is the one `check` names, `size` bytes long.
fn matches(path: &Path, size: u64, check: Check) -> std::io::Result<bool> {
    if std::fs::metadata(path)?.len() != size {
        return Ok(false);
    }
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut sha1 = Sha1::new();
    let mut sha256 = Sha256::new();
    if let Check::GitBlob(_) = check {
        sha1.update(format!("blob {size}\0").as_bytes());
    }
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        match check {
            Check::GitBlob(_) => sha1.update(&buf[..n]),
            Check::Sha256(_) => sha256.update(&buf[..n]),
        }
    }
    Ok(match check {
        Check::GitBlob(id) => hex(&sha1.finalize()) == id,
        Check::Sha256(sum) => hex(&sha256.finalize()) == sum,
    })
}

/// `file` in `dir`, downloading it first when it is missing or does not match.
fn ensure_file(file: &File, dir: &Path) -> Result<PathBuf, String> {
    if is_there(file, dir)? { Ok(dir.join(file.name)) } else { fetch_file(file, dir) }
}

/// Whether `file` is in `dir`, and the one it is pinned to.
fn is_there(file: &File, dir: &Path) -> Result<bool, String> {
    let path = dir.join(file.name);
    if !path.is_file() {
        return Ok(false);
    }
    let whole = matches(&path, file.size, file.check).map_err(|e| format!("{}: {e}", path.display()))?;
    if !whole {
        eprintln!("[kits] {} does not match its pin; downloading it again", path.display());
    }
    Ok(whole)
}

/// Downloads `file` into `dir`, over whatever is there by its name.
fn fetch_file(file: &File, dir: &Path) -> Result<PathBuf, String> {
    let path = dir.join(file.name);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    eprintln!("[kits] downloading {} ({:.0} MB) from {}", file.name, file.size as f64 / 1e6, file.url);
    let part = dir.join(format!("{}.part", file.name));
    let result = download(file.url, &part).and_then(|()| match matches(&part, file.size, file.check) {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!("the downloaded {} is not the file it was pinned to ({:?}, {} bytes); it was not used", file.name, file.check, file.size)),
        Err(e) => Err(e.to_string()),
    });
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Fetches `kit` into `<kits>/<id>/` unless it is there and whole. Downloads (an archive's
/// too) are kept in `<kits>/downloads/`, so a kit can be put together again without them.
pub fn ensure(kit: &Kit, kits: &Path) -> Result<PathBuf, String> {
    let dir = kits.join(kit.id);
    let stamp = dir.join(STAMP);
    let stamped = std::fs::read_to_string(&stamp).ok();
    // (The words are the ones kit folders were stamped with before this was a crate of its own:
    // a kit already fetched stays whole.)
    let text = format!("# {}, fetched by sb4-hd-pack kits.\nid = \"{}\"\nabout = \"{}\"\n", kit.id, kit.id, kit.about);
    // The stamp says the folder is whole, as this kit: it is taken away before the files of
    // another version are replaced one by one, and written last. (Left there, a fetch that
    // stopped half way, the network gone, left a folder of two versions' files that its old
    // stamp still vouched for.)
    let mut stamped_so = stamped.as_deref() == Some(text.as_str());
    if !stamped_so && stamped.is_some() {
        let _ = std::fs::remove_file(&stamp);
    }
    match &kit.source {
        Source::Files(files) => {
            for file in *files {
                if !is_there(file, &dir)? {
                    // Not whole from here, and not vouched for should the download fail: a file that
                    // does not match is never used.
                    if std::mem::take(&mut stamped_so) {
                        let _ = std::fs::remove_file(&stamp);
                    }
                    fetch_file(file, &dir)?;
                }
            }
        }
        Source::Archive { archive, take } => {
            // Whole only as this kit (its stamp says so): files of another version are replaced.
            let whole = stamped_so && take.iter().all(|name| dir.join(saved_as(name)).is_file());
            if !whole {
                if std::mem::take(&mut stamped_so) {
                    let _ = std::fs::remove_file(&stamp);
                }
                let zip = ensure_file(archive, &kits.join("downloads"))?;
                unpack(&zip, take, &dir)?;
            }
        }
    }
    if !stamped_so {
        std::fs::write(&stamp, text).map_err(|e| format!("{}: {e}", stamp.display()))?;
    }
    Ok(dir)
}

/// The name a file taken from an archive is kept under: its own, without the archive's folders.
fn saved_as(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// Which of the archive's `entries` are the one `name` takes (letter case aside): the entry at
/// that path; for a name without folders where none is at the top, every entry of that name
/// wherever it is.
fn entries_for<'a>(entries: impl Iterator<Item = (usize, &'a str)> + Clone, name: &str) -> Vec<usize> {
    let path = |entry: &str| entry.trim_start_matches(['/', '\\']).replace('\\', "/");
    let at: Vec<usize> = entries.clone().filter(|(_, e)| path(e).eq_ignore_ascii_case(name)).map(|(i, _)| i).collect();
    if !at.is_empty() || name.contains('/') {
        return at;
    }
    entries.filter(|(_, e)| saved_as(&path(e)).eq_ignore_ascii_case(name)).map(|(i, _)| i).collect()
}

/// Takes the files `take` names out of the zip archive at `zip` into `dir`, each kept by its own
/// name: a name with folders is the file at that path in the archive, one without is the one
/// file of that name wherever in the archive it is.
fn unpack(zip: &Path, take: &[&str], dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("{}: {e}", zip.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let names: Vec<(usize, String)> =
        (0..archive.len()).filter_map(|i| archive.name_for_index(i).and_then(Result::ok).map(|n| (i, n.to_string()))).collect();
    for name in take {
        let found = entries_for(names.iter().map(|(i, n)| (*i, n.as_str())), name);
        let [index] = found[..] else {
            return Err(format!("{} has {} files at {name}, not one: the pins need looking at", zip.display(), found.len()));
        };
        let mut entry = archive.by_index(index).map_err(|e| format!("{}: {e}", zip.display()))?;
        let name = saved_as(name);
        let to = dir.join(name);
        let part = dir.join(format!("{name}.part"));
        let mut out = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        std::io::copy(&mut (&mut entry).take(MAX_DOWNLOAD), &mut out).map_err(|e| net::file_error(&part, &e))?;
        out.sync_all().map_err(|e| e.to_string())?;
        drop(out);
        std::fs::rename(&part, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(())
}

/// A server that does not answer, or a download that stops moving, is given up on.
fn download(url: &str, to: &Path) -> Result<(), String> {
    // (The tests serve from this machine, over plain `http`.)
    #[cfg(test)]
    return net::download_plain(url, to);
    #[cfg(not(test))]
    net::download(url, to)
}

/// What `sb4 kits` and `sb4-hd-pack kits` take.
pub const COMMAND_USAGE: &str = "  kits [--dir <dir>] [--all | <kit>...] [--list]
        Fetch the upscaler kits the game has bindings for on this system (default folder:
        hd/kits), or with --all every kit this system takes, or those named; each file is
        checked against its pin and kept only if it matches. --list lists the kits and what
        each downloads";

/// The `kits` command: fetches upscaler kits into `--dir` (default `hd/kits`), those the game
/// uses on this system, every one this system takes with `--all` (as [`for_this_system`] gives
/// them: on Linux DLSS's is its Linux programs, never Windows' kit of the same name), or those
/// named; `--list` lists them.
pub fn command(args: &[String]) -> Result<(), String> {
    let mut dir = PathBuf::from("hd").join("kits");
    let (mut all, mut list, mut named) = (false, false, Vec::new());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--dir" => dir = PathBuf::from(rest.next().ok_or("--dir needs a folder")?),
            "--all" => all = true,
            "--list" => list = true,
            // (A kit as this system takes it where it has its own, as DLSS's on Linux.)
            id if !id.starts_with("--") => named.push(for_this_system(id).or(find(id)).ok_or_else(|| format!("no kit named {id}"))?),
            other => return Err(format!("unknown argument {other}\n\n{COMMAND_USAGE}")),
        }
    }
    let here = this_systems_kits();
    if list {
        for kit in &here {
            let used = if kit.used { "" } else { " (the game has no bindings for it yet)" };
            println!("{:<6} {}, {} to download{used}", kit.id, kit.about, kit.download_words());
        }
        for kit in KITS.iter().filter(|k| !here.iter().any(|h| h.id == k.id)) {
            println!("{:<6} {}, {} to download (not for this system: fetched only when named)", kit.id, kit.about, kit.download_words());
        }
        return Ok(());
    }
    let wanted: Vec<&Kit> = if !named.is_empty() { named } else { here.iter().copied().filter(|k| all || k.used).collect() };
    for kit in KITS.iter().filter(|k| !wanted.iter().any(|w| w.id == k.id)) {
        let why = match here.iter().find(|h| h.id == kit.id) {
            None => ": not for this system",
            Some(h) if !h.used => ": the game has no bindings for it yet",
            Some(_) => "",
        };
        eprintln!("[kits] {} not fetched{why}", kit.id);
    }
    fetch(&wanted, &dir)
}

/// The kits this system takes, one for each of [`KITS`]' that it has ([`for_this_system`]).
fn this_systems_kits() -> Vec<&'static Kit> {
    KITS.iter().filter_map(|k| for_this_system(k.id)).collect()
}

/// Fetches each of `kits` into `dir`, whichever failed before it; fails with the names of those
/// that could not be had, each already told of with its reason.
pub fn fetch(kits: &[&Kit], dir: &Path) -> Result<(), String> {
    let mut failed = Vec::new();
    for kit in kits {
        match ensure(kit, dir) {
            Ok(at) => eprintln!("[kits] {} is in {}", kit.id, at.display()),
            Err(e) => {
                eprintln!("[kits] {}: {e}", kit.id);
                failed.push(kit.id);
            }
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(format!("could not fetch {}", failed.join(", "))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file's git blob id, as git computes it, is what the check takes.
    #[test]
    fn a_git_blob_id_is_checked_as_git_makes_it() {
        let dir = std::env::temp_dir().join(format!("sb4-kits-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hello.txt");
        std::fs::write(&path, b"hello\n").unwrap();
        // `git hash-object` of "hello\n".
        assert!(matches(&path, 6, Check::GitBlob("ce013625030ba8dba906f756967f9e9ca394464a")).unwrap());
        assert!(!matches(&path, 6, Check::GitBlob("0000000000000000000000000000000000000000")).unwrap());
        assert!(!matches(&path, 7, Check::GitBlob("ce013625030ba8dba906f756967f9e9ca394464a")).unwrap());
        // SHA-256 of "hello\n".
        assert!(matches(&path, 6, Check::Sha256("5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03")).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A name with folders takes the file at that path only; one without, that name anywhere.
    #[test]
    fn an_archive_file_is_taken_by_its_path_or_its_name() {
        let entries = [
            "bin/x64/sl.dlss.dll",
            "bin/x64/development/sl.dlss.dll",
            "license.txt",
            "external/ngx-sdk/license.txt",
            "Bin/x64/NVNGX_DLSS.dll",
            "sdk/libxess.dll",
        ];
        let find = |name| entries_for(entries.iter().copied().enumerate(), name);
        assert_eq!(find("bin/x64/sl.dlss.dll"), [0]);
        assert_eq!(find("license.txt"), [2], "the one at the top, not the one in a folder");
        assert_eq!(find("development/sl.dlss.dll"), Vec::<usize>::new());
        assert_eq!(find("bin/x64/nvngx_dlss.dll"), [4]);
        assert_eq!(find("sl.dlss.dll"), [0, 1], "a name in two folders: refused by unpack");
        assert_eq!(find("libxess.dll"), [5]);
        assert_eq!(find("bin/x64/libxess.dll"), Vec::<usize>::new());
        assert_eq!(saved_as("bin/x64/sl.dlss.dll"), "sl.dlss.dll");
        assert_eq!(saved_as("license.txt"), "license.txt");
    }

    /// The frame generation programs the game looks for are the ones its kits fetch.
    #[test]
    fn the_kits_fetch_the_frame_generation_the_game_looks_for() {
        let Some(Kit { source: Source::Files(files), .. }) = find("fsr") else { panic!("FSR's kit is fetched file by file") };
        let program = sb4_hd::frame_generation_program("fsr").unwrap();
        assert!(files.iter().any(|f| f.name == program), "{program}");
        let Some(Kit { source: Source::Archive { take, .. }, .. }) = find("dlss") else { panic!("DLSS's kit is taken from an archive") };
        let program = sb4_hd::frame_generation_program("dlss").unwrap();
        // DLSS-G's plugin, and what it loads: DLSS-G itself, Reflex and PCL.
        for name in [program, "nvngx_dlssg.dll", "sl.reflex.dll", "sl.pcl.dll"] {
            assert!(take.iter().any(|t| *t == format!("bin/x64/{name}")), "{name}");
        }
    }

    /// What the launcher says of the DLSS kit's size is what the table downloads.
    #[test]
    fn the_size_the_launcher_names_is_the_kits() {
        assert_eq!(for_this_system("dlss").or(find("dlss")).unwrap().download_words(), sb4_hd::choices::DLSS_DOWNLOAD);
        assert_eq!(find("xess").unwrap().download_words(), "77 MB");
        assert_eq!(find("fsr").unwrap().download_words(), "73 MB");
    }

    #[test]
    fn fsr_for_linux_is_its_releases_two_libraries_and_the_ports_licence() {
        assert!(FSR_LINUX_PINS.is_none() || fsr_linux().is_some());
        let kit = fsr_linux_kit([(10, "aa"), (20, "bb")]).unwrap();
        let Source::Files(files) = kit.source else { panic!("files") };
        let names: Vec<&str> = files.iter().map(|f| f.name).collect();
        assert_eq!(names, [sb4_hd::FSR_LINUX_LIBRARY, "libffx_backend_vk_x64.so", "LICENSE.txt"]);
        assert_eq!(files[0].url, format!("https://github.com/tangerineturtle1/Starship/releases/download/{FSR_LINUX_RELEASE}/libamd_fidelityfx_vk.so"));
        assert!(matches!(files[1].check, Check::Sha256("bb")) && files[1].size == 20);
        assert!(files.iter().all(|f| f.url.starts_with("https://")));
        assert_eq!(kit.id, "fsr");
        if !cfg!(windows) {
            assert!(for_this_system("xess").is_none());
            // DLSS's own Linux programs, on x86-64 Linux alone.
            let linux = cfg!(all(target_os = "linux", target_arch = "x86_64"));
            assert_eq!(for_this_system("dlss").is_some_and(|k| std::ptr::eq(k, &DLSS_LINUX)), linux);
        }
    }

    /// DLSS on Linux: its two programs, the first the one the game looks for, and NVIDIA's licence,
    /// from the SDK's tag.
    #[test]
    fn dlss_for_linux_is_the_sdks_two_programs_and_its_licence() {
        let Source::Files(files) = DLSS_LINUX.source else { panic!("files") };
        let names: Vec<&str> = files.iter().map(|f| f.name).collect();
        assert_eq!(names, [sb4_hd::DLSS_LINUX_LIBRARY, "libnvidia-ngx-dlssd.so.310.9.16", "LICENSE.txt"]);
        assert!(files.iter().all(|f| f.url.starts_with("https://raw.githubusercontent.com/NVIDIA/DLSS/v310.9.16/") && f.url.ends_with(f.name)));
        assert!(files.iter().all(|f| matches!(f.check, Check::GitBlob(_))));
        assert_eq!(DLSS_LINUX.download_words(), "108 MB");
    }

    #[test]
    fn every_kit_is_pinned_and_fetched_over_https() {
        for kit in KITS.iter().chain([&DLSS_LINUX]) {
            let files: Vec<&File> = match &kit.source {
                Source::Files(files) => files.iter().collect(),
                Source::Archive { archive, .. } => vec![archive],
            };
            for file in files {
                assert!(file.url.starts_with("https://"), "{}", file.url);
                assert!(file.url.ends_with(file.name), "{}", file.url);
                match file.check {
                    Check::GitBlob(id) => assert_eq!(id.len(), 40),
                    Check::Sha256(sum) => assert_eq!(sum.len(), 64),
                }
            }
        }
    }

    /// A server on this machine that answers each request with the file of that path from
    /// `files`, and counts them: the kit fetching is tried against it, never against a maker's.
    fn serve(files: Vec<(&'static str, Vec<u8>)>) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut request = [0u8; 2048];
                let n = stream.read(&mut request).unwrap_or(0);
                let first = String::from_utf8_lossy(&request[..n]).lines().next().unwrap_or("").to_string();
                let path = first.split(' ').nth(1).unwrap_or("/").to_string();
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                match files.iter().find(|(name, _)| path == format!("/{name}")) {
                    Some((_, body)) => {
                        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                        let _ = stream.write_all(body);
                    }
                    None => {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
        });
        (base, count)
    }

    /// A SHA-256 that no file has.
    const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-kits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// A zip archive with these files in it, as the makers' releases are (deflated).
    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut out = std::io::Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(&mut out);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
        out.into_inner()
    }

    fn kit_of(id: &'static str, source: Source) -> Kit {
        Kit { id, about: "a kit made for the tests", source, used: true }
    }

    fn leak<T>(items: Vec<T>) -> &'static [T] {
        Box::leak(items.into_boxed_slice())
    }

    #[test]
    fn a_kit_is_fetched_once_checked_stamped_and_not_fetched_again() {
        let body = b"a program of a maker".to_vec();
        // The git blob id of the body, as `git hash-object` makes it.
        let pin = {
            let mut sha1 = Sha1::new();
            sha1.update(format!("blob {}\0", body.len()).as_bytes());
            sha1.update(&body);
            hex(&sha1.finalize())
        };
        let (base, count) = serve(vec![("program.dll", body.clone())]);
        let url: &'static str = Box::leak(format!("{base}/program.dll").into_boxed_str());
        let pin: &'static str = Box::leak(pin.into_boxed_str());
        let kit = kit_of("test-files", Source::Files(leak(vec![File { name: "program.dll", url, size: body.len() as u64, check: Check::GitBlob(pin) }])));
        let kits = folder("files");
        let dir = ensure(&kit, &kits).unwrap();
        assert_eq!(std::fs::read(dir.join("program.dll")).unwrap(), body);
        assert!(sb4_hd::kit_fetched(&kits, "test-files"), "the stamp is there, written last");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Whole already: nothing is asked of the server.
        ensure(&kit, &kits).unwrap();
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        // A file that was changed is fetched again.
        std::fs::write(dir.join("program.dll"), b"damaged").unwrap();
        ensure(&kit, &kits).unwrap();
        assert_eq!((std::fs::read(dir.join("program.dll")).unwrap(), count.load(std::sync::atomic::Ordering::SeqCst)), (body, 2));
        let _ = std::fs::remove_dir_all(&kits);
    }

    #[test]
    fn a_file_that_is_not_the_pinned_one_is_never_kept() {
        let (base, _) = serve(vec![("program.dll", b"not what was pinned".to_vec())]);
        let url: &'static str = Box::leak(format!("{base}/program.dll").into_boxed_str());
        let kit = kit_of("test-bad", Source::Files(leak(vec![File { name: "program.dll", url, size: 19, check: Check::Sha256(ZEROS) }])));
        let kits = folder("bad");
        let error = ensure(&kit, &kits).unwrap_err();
        assert!(error.contains("is not the file it was pinned to"), "{error}");
        let dir = kits.join("test-bad");
        assert!(!dir.join("program.dll").exists() && !dir.join("program.dll.part").exists() && !sb4_hd::kit_fetched(&kits, "test-bad"));
        // A server that does not have it says so.
        let missing = kit_of("test-missing", Source::Files(leak(vec![File { name: "gone.dll", url: Box::leak(format!("{base}/gone.dll").into_boxed_str()), size: 1, check: Check::Sha256(ZEROS) }])));
        assert!(ensure(&missing, &kits).is_err());
        assert!(!sb4_hd::kit_fetched(&kits, "test-missing"));
        let _ = std::fs::remove_dir_all(&kits);
    }

    #[test]
    fn a_kit_from_an_archive_takes_its_files_and_puts_itself_together_again_from_the_kept_archive() {
        let archive = zip_of(&[("bin/x64/one.dll", b"program one"), ("bin/x64/development/one.dll", b"a development copy"), ("license.txt", b"terms"), ("other/file.bin", b"not taken")]);
        let sum = hex(&Sha256::digest(&archive));
        let (base, count) = serve(vec![("kit.zip", archive.clone())]);
        let url: &'static str = Box::leak(format!("{base}/kit.zip").into_boxed_str());
        let sum: &'static str = Box::leak(sum.into_boxed_str());
        let kit = kit_of(
            "test-archive",
            Source::Archive { archive: File { name: "kit.zip", url, size: archive.len() as u64, check: Check::Sha256(sum) }, take: &["bin/x64/one.dll", "license.txt"] },
        );
        let kits = folder("archive");
        let dir = ensure(&kit, &kits).unwrap();
        // The release program, not the development one beside it, and only what is named.
        assert_eq!(std::fs::read(dir.join("one.dll")).unwrap(), b"program one");
        assert_eq!(std::fs::read(dir.join("license.txt")).unwrap(), b"terms");
        assert!(!dir.join("file.bin").exists() && kits.join("downloads").join("kit.zip").is_file());
        assert!(sb4_hd::kit_fetched(&kits, "test-archive"));
        // A file gone from the kit comes back from the archive kept, with no download.
        std::fs::remove_file(dir.join("license.txt")).unwrap();
        ensure(&kit, &kits).unwrap();
        assert_eq!((std::fs::read(dir.join("license.txt")).unwrap(), count.load(std::sync::atomic::Ordering::SeqCst)), (b"terms".to_vec(), 1));
        // A name the archive does not have is a pin that needs looking at, not a half kit.
        let wrong = kit_of(
            "test-wrong",
            Source::Archive { archive: File { name: "kit.zip", url, size: archive.len() as u64, check: Check::Sha256(sum) }, take: &["bin/x64/two.dll"] },
        );
        let error = ensure(&wrong, &kits).unwrap_err();
        assert!(error.contains("has 0 files at bin/x64/two.dll"), "{error}");
        assert!(!sb4_hd::kit_fetched(&kits, "test-wrong"));
        let _ = std::fs::remove_dir_all(&kits);
    }

    #[test]
    fn a_kit_that_cannot_be_fetched_does_not_stop_the_others() {
        let body = b"ok".to_vec();
        let (base, _) = serve(vec![("good.dll", body.clone())]);
        let pin: &'static str = Box::leak(hex(&Sha256::digest(&body)).into_boxed_str());
        let good = kit_of("test-good", Source::Files(leak(vec![File { name: "good.dll", url: Box::leak(format!("{base}/good.dll").into_boxed_str()), size: 2, check: Check::Sha256(pin) }])));
        let bad = kit_of("test-gone", Source::Files(leak(vec![File { name: "gone.dll", url: Box::leak(format!("{base}/gone.dll").into_boxed_str()), size: 2, check: Check::Sha256(pin) }])));
        let kits = folder("several");
        let error = fetch(&[&bad, &good], &kits).unwrap_err();
        assert_eq!(error, "could not fetch test-gone");
        assert!(sb4_hd::kit_fetched(&kits, "test-good") && !sb4_hd::kit_fetched(&kits, "test-gone"));
        let _ = std::fs::remove_dir_all(&kits);
    }

    /// What `sb4 kits` fetches by itself and lists first is this system's: on Linux never
    /// Windows' DLSS kit, which has the same name as DLSS's Linux programs.
    #[test]
    fn the_kits_command_takes_this_systems_kits() {
        let here = this_systems_kits();
        assert!(here.iter().all(|k| for_this_system(k.id).is_some_and(|own| std::ptr::eq(own, *k))));
        let dlss = here.iter().find(|k| k.id == "dlss");
        if cfg!(windows) {
            assert_eq!(here.len(), KITS.len());
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert!(dlss.is_some_and(|k| std::ptr::eq(*k, &DLSS_LINUX)));
            assert!(!here.iter().any(|k| k.id == "xess"));
        } else {
            assert!(dlss.is_none());
        }
    }

    #[test]
    fn the_kits_command_refuses_what_it_does_not_know() {
        assert!(command(&["--list".to_string()]).is_ok());
        assert!(command(&["nonsense".to_string()]).unwrap_err().contains("no kit named nonsense"));
        assert!(command(&["--wrong".to_string()]).unwrap_err().contains("unknown argument --wrong"));
        assert!(command(&["--dir".to_string()]).unwrap_err().contains("--dir needs a folder"));
    }
}
