//! `sb4 setup`: from a copy of the game to a launcher ready to play, in one program.
//!
//! Built with a release's source inside it (`SB4_SETUP_SOURCE` when it is compiled: see
//! `build.rs`), `sb4` is that release's setup program, and started with nothing (a double-click)
//! it runs this. Every question comes first, so that nobody has to wait by it: where FaceShip goes,
//! which copy of the game (a disc image or an extracted folder of any of the four versions, found by
//! itself beside the program or in the usual folders, and chosen where there are several), the Wii's common key for an encrypted image (checked against the
//! disc), what building needs that is missing (Rust; on Windows Microsoft's C++ build tools; on
//! Linux and macOS the system's packages), the optional parts and the shortcuts. Then it works on
//! its own: it installs what was agreed to, unpacks the source, puts the game's files in
//! `extracted/` (a second version's in `extracted-<game ID>/`), builds everything as `sb4 build` does, adds shortcuts and starts the launcher.
//! Run again, or a newer one, it updates the same folder and keeps the game's files, the choices
//! and the HD pack. In a checkout, `sb4 setup` does the same with the checkout's own source.
//!
//! The setup programs of a release are built with the `gui` feature: then the questions are asked
//! in a small window (`gui.rs`), which runs this, with the answers as options and `--yes` for the
//! installs agreed to there, and shows how far it has got.

use crate::build::{OLDEST_RUST, RustVersion, command, oldest_rust_text};
use sb4_settings::product::FILES_DIR;
use crate::{AnyResult, Args, build, build_options, checkout_root, is_checkout, require_game};
use sb4_disc::{DiscHeader, PartitionInfo, PartitionKind, PartitionReader, load_key_file, open_image, read_partition_table};
use sb4_hd::choices::{Choices, Part};
use sb4_settings::{Region, Settings};
use std::collections::BTreeSet;
use std::io::{BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(setup_source)]
const SOURCE: Option<&[u8]> = Some(include_bytes!(concat!(env!("OUT_DIR"), "/source.zip")));
#[cfg(not(setup_source))]
const SOURCE: Option<&[u8]> = None;

/// Whether this program carries a release's source, and so is the setup program.
pub fn is_setup_program() -> bool {
    SOURCE.is_some()
}

/// What tells the source of one release from another's, for a build to be marked with (see
/// `recomplauncher.rs`): its size and a sum of its bytes.
pub(crate) fn source_id() -> Option<String> {
    let source = SOURCE?;
    // (FNV-1a, in 64 bits.)
    let sum = source.iter().fold(0xcbf2_9ce4_8422_2325u64, |sum, &byte| (sum ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3));
    Some(format!("{}-{sum:016x}", source.len()))
}

/// The file in FaceShip's folder that lists the source files setup wrote, so that the next one
/// removes those a newer release no longer has, and nothing else.
const MANIFEST: &str = ".setup-files";

/// The disc images `sb4_disc` reads, by their names' endings.
pub(crate) const IMAGE_EXTENSIONS: &[&str] = &["iso", "wbfs", "ciso", "wia", "rvz"];

/// What the extracted game takes on the drive (1.3 GB), with a margin.
pub(crate) const GAME_GB: f64 = 2.0;

/// What a first install of Rust takes (the minimal profile and the build's caches), with a margin.
pub(crate) const RUST_GB: f64 = 1.5;

/// Microsoft's licence for its C++ build tools, which installing them accepts. (Named on every
/// system: RecompLauncher's setup step says it where it is not accepted.)
pub(crate) const MICROSOFT_LICENCE: &str = "https://visualstudio.microsoft.com/license-terms/";

/// Where text is wrapped.
const WIDTH: usize = 96;

/// Files a file manager leaves in folders, which do not make a folder kept.
const LITTER: &[&str] = &[".DS_Store", "Thumbs.db", "desktop.ini"];

/// What setup's window keeps of what setup printed, in FaceShip's folder.
pub(crate) const LOG: &str = "setup-log.txt";

/// What setup puts in its folder before it unpacks anything (the log, the C toolchain and SDL 3 it
/// downloaded, cargo's settings pointing at them), which do not make a folder one with other things
/// in it: a run that stopped after them is run again in the same folder.
const LEFT_BY_SETUP: &[&str] = &[LOG, FILES_DIR, "toolchain", "sdl", ".cargo"];

/// Parts of the source no install is built from: the phone app's project, and what only those who
/// work on the code use.
const NOT_INSTALLED: &[&str] = &[
    ".gitattributes",
    ".github",
    ".gitignore",
    "CONTRIBUTING.md",
    "PLAN.md",
    "android",
    "recomplauncher.json",
    "tools/flicker.py",
    "tools/fsr-linux",
    "tools/linux-test",
    "tools/old_updater_zip.py",
    "tools/region-map.py",
    "tools/yoshi_suit.py",
];

/// Whether an install on this system needs the source file or folder `rel`.
fn is_installed_here(rel: &Path) -> bool {
    !NOT_INSTALLED.iter().any(|part| rel.starts_with(part)) && (cfg!(target_os = "linux") || rel != Path::new("sb4.sh"))
}

/// A person typing at this program, or nobody: then every question takes its default, and
/// nothing is installed, unless the installs were agreed to beforehand (`--yes`, which the setup
/// window gives once its Install button is pressed).
struct Ask {
    can: bool,
    agreed: bool,
    /// Whether what was agreed to beforehand includes what the system's administrator then has
    /// to allow (a password for the system's packages, Windows' question for Microsoft's tools,
    /// Apple's installer). Not in a run the launcher makes to update a copy (it sets
    /// `SB4_NO_ADMIN`): nobody may be there to answer, and nothing is to wait for them.
    admin: bool,
}

impl Ask {
    /// The answer to `question`, trimmed; `None` when nobody can answer.
    fn line(&self, question: &str) -> Option<String> {
        if !self.can {
            return None;
        }
        print!("{question} ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        match std::io::stdin().lock().read_line(&mut answer) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(answer.trim().to_string()),
        }
    }

    fn yes(&self, question: &str, default: bool) -> bool {
        let hint = if default { "[Y/n]" } else { "[y/N]" };
        loop {
            let Some(answer) = self.line(&format!("{question} {hint}")) else { return default };
            match answer.to_ascii_lowercase().as_str() {
                "" => return default,
                "y" | "yes" => return true,
                "n" | "no" => return false,
                _ => println!("Please answer y or n."),
            }
        }
    }

    /// A yes to install something on this PC: only from a person who answers (Enter is yes, as
    /// the question shows), never from nobody or the end of the input.
    fn install(&self, question: &str) -> bool {
        if self.agreed {
            println!("{question} Yes (agreed to beforehand).");
            return true;
        }
        loop {
            let Some(answer) = self.line(&format!("{question} [Y/n]")) else { return false };
            match answer.to_ascii_lowercase().as_str() {
                "" | "y" | "yes" => return true,
                "n" | "no" => return false,
                _ => println!("Please answer y or n."),
            }
        }
    }
}

impl Ask {
    /// [`Ask::install`], for what the system's administrator then has to allow.
    #[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
    fn install_as_admin(&self, question: &str) -> bool {
        if self.agreed && !self.admin {
            println!("{question} No: this run installs nothing that the system's administrator has to allow.");
            return false;
        }
        self.install(question)
    }
}

fn say(text: &str) {
    println!("{}", build::wrap(text, WIDTH));
}

fn heading(text: &str) {
    println!("\n== {text}");
}

/// A copy of the game: an extracted folder (the one with `sys` in it), or a disc image.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Game {
    Folder(PathBuf),
    Image(PathBuf),
}

/// Something to install before building, agreed to while the questions were asked.
#[derive(Debug)]
pub(crate) enum Install {
    /// Visual Studio Build Tools with the C++ workload, through winget, or by Microsoft's own
    /// installer where winget is not there or does not do it.
    #[cfg(windows)]
    BuildTools,
    /// The C++ tools added to the Visual Studio at this path, by its installer.
    #[cfg(windows)]
    CppIntoVisualStudio { path: String, workload: &'static str },
    /// The system's packages the game needs that nothing else gives (the Vulkan loader, and SDL 3
    /// where the system has a package of it), each with its own command, run with the password.
    #[cfg(target_os = "linux")]
    Packages { commands: Vec<(crate::linux::Want, Vec<String>)>, elevate: crate::linux::Elevate },
    /// FaceShip's own C toolchain (Zig), downloaded into its folder: no administrator rights.
    #[cfg(target_os = "linux")]
    Toolchain,
    /// SDL 3 from Debian's package, unpacked beside the programs, where the system has none.
    #[cfg(target_os = "linux")]
    Sdl,
    /// Apple's command line tools: macOS installs them in a window of its own.
    #[cfg(target_os = "macos")]
    AppleTools,
    /// MoltenVK and SDL 3 from their makers' releases, where Homebrew has none.
    #[cfg(target_os = "macos")]
    MacLibs { moltenvk: bool, sdl: bool },
    /// Rust, through rustup's installer.
    Rust,
    /// A newer Rust, through the rustup already there: `channel` is what it updates, `stable` or
    /// the toolchain builds use instead of the default (see `build::GnuRust`).
    RustUpdate { rustup: PathBuf, channel: String },
    /// The stable Rust, through a rustup that has no default Rust (Arch's package comes so).
    RustDefault { rustup: PathBuf },
    /// rustup's Rust for Microsoft's tools, beside a default Rust that builds for Windows' GNU
    /// tools (see `build::GnuRust`), through the rustup already there.
    RustMsvc { rustup: PathBuf, toolchain: String },
}

/// Everything, as the module says. `alone` is a start with no arguments (a double-click).
pub fn run(args: &Args, alone: bool) -> AnyResult<()> {
    let ask = Ask { can: build::on_a_terminal(), agreed: args.flags.contains_key("yes"), admin: std::env::var_os("SB4_NO_ADMIN").is_none_or(|set| set.is_empty()) };
    println!("Cosmic Co-op {} setup", env!("CARGO_PKG_VERSION"));
    println!();
    say(
        "This builds Cosmic Co-op on this PC from your own copy of the game: nothing of the game is downloaded, and \
         everything stays in one folder. Rust, the build's libraries and any optional parts you choose come from the \
         internet. The questions come first; then it works on its own, for about 15 minutes the first time (longer if \
         Rust or the build tools are installed first). The optional HD pack takes about 50 minutes on a fast GPU and can take hours on Steam Deck.",
    );
    if alone && !ask.can {
        say("Nobody can answer questions here, so every question takes its default, and nothing is installed.");
    }

    heading("Where Cosmic Co-op goes");
    let (root, unpack, remember) = place(args, &ask)?;
    println!("Folder: {}", root.display());

    heading("Your game");
    let chosen = find_game(args, &ask, &root)?;
    let game = &chosen.game;
    // (Files of this version that are in the folder already are used as they are: see `put_game`.)
    let there = games_in(&root).iter().any(|(region, _)| *region == chosen.region);
    let key = match game {
        Game::Image(image) if !there => key_for(image, args, &ask)?,
        _ => None,
    };
    let dest = folder_for(&root, chosen.region);
    say_version_change(&root, chosen.region, &dest);

    heading("What building needs");
    let installs = plan_installs(&ask)?.list;

    heading("Optional parts");
    let options = build_options(args)?;
    let had_choices = Choices::path(&root).is_file();
    let (mut choices, mut wanted, mut changed) =
        build::settle(&root, &options, ask.can, &mut std::io::stdin().lock(), &mut std::io::stdout(), &sb4_hd::choices::nvidia_card);
    if had_choices && !changed {
        // Chosen at an earlier setup: kept, unless the player wants to change them (to add the
        // HD texture pack, say).
        println!("As chosen before (kept in hd/choices.txt).");
        if ask.yes("Change which optional parts are built?", false) {
            let parts: Vec<Part> = Part::ALL.into_iter().filter(|part| build::offered_here(*part)).collect();
            for (part, on) in build::ask(&parts, &wanted, &mut std::io::stdin().lock(), &mut std::io::stdout()) {
                choices.set(part, on);
            }
            wanted = choices.wanted(&root, sb4_hd::choices::nvidia_card());
            changed = true;
        }
    } else if !changed {
        let parts: Vec<String> = Part::ALL
            .into_iter()
            .filter(|part| build::offered_here(*part))
            .map(|part| format!("{}: {}", part.title(), if wanted.get(part) { "yes" } else { "no" }))
            .collect();
        println!("Built as they come: {}.", parts.join("; "));
    }
    let shortcuts = cfg!(windows) && !args.flags.contains_key("no-shortcuts") && ask.yes("Put Cosmic Co-op on the desktop and in the Start menu?", true);
    let steam = !args.flags.contains_key("no-steam")
        && crate::steam::found()
        && ask.yes(
            &format!(
                "Steam is on this PC: add {} to it as a non-Steam game, for Big Picture and the Steam Deck's Game Mode? (Steam has to be closed when the setup ends.)",
                crate::steam::NAME
            ),
            true,
        );

    // Room for all of it, before any of it starts.
    let mut need = build::needed_gb(&root, &wanted);
    if !there && !matches!(game, Game::Folder(dir) if dir.starts_with(&dest)) {
        need += GAME_GB;
    }
    need += installs.iter().map(Install::gb).sum::<f64>();
    if installs.iter().any(Install::is_microsoft) {
        need += build_tools_gb(&root);
    }
    // (The HD pack is left as it is where only it does not fit, as `sb4 build` does, which says so.)
    let without_pack = need - build::needed_gb(&root, &wanted) + build::needed_gb(&root, &sb4_hd::choices::Wanted { hd: false, ..wanted });
    if let Some(free) = build::free_space_gb(&root)
        && free < without_pack
    {
        let need = without_pack;
        return Err(format!(
            "there is not enough room on the drive: {free:.1} GB free, and this needs about {need:.1} GB. Free some space, or choose a folder on another drive, and run setup again"
        )
        .into());
    }

    println!();
    say("That is all the questions. The rest works on its own.");
    std::fs::create_dir_all(&root)?;

    if !installs.is_empty() {
        heading("Installing what building needs");
        for install in &installs {
            install.run(&root)?;
        }
    }
    check_rust()?;

    if unpack {
        heading("Cosmic Co-op's source");
        unpack_source(&root)?;
        if remember {
            remember_folder(&root);
        }
    }
    if changed && let Err(e) = choices.write(&root) {
        println!("note: your choices could not be kept ({e}); the build asks again");
    }

    heading("The game's files");
    let folder = put_game(&root, &chosen, key.as_ref())?;
    crate::old_game::add_title_files(&folder)?;
    tell_launcher(&root, &folder);
    if unpack && chosen.region == Region::NorthAmerica {
        bring_old_saves(&root);
    }

    heading("Building");
    build::build(&root, &folder, &options)?;

    if shortcuts {
        add_shortcuts(&root);
    }
    if steam {
        match crate::steam::add_launcher(&root) {
            Ok(said) => println!("{said}"),
            Err(e) if e == crate::steam::RUNNING => {
                println!("note: {} was not added to Steam: {e}, then run this setup again (it keeps what it built)", crate::steam::NAME)
            }
            Err(e) => println!("note: {} was not added to Steam: {e}", crate::steam::NAME),
        }
    }
    heading("Done");
    let launcher = launcher_path(&root);
    let later = if cfg!(windows) && shortcuts {
        "the Cosmic Co-op shortcut on the desktop or in the Start menu, or "
    } else if cfg!(target_os = "linux") && !args.flags.contains_key("no-desktop") {
        "Cosmic Co-op Launcher in the desktop's app menu, or "
    } else {
        ""
    };
    println!("To play later, start {later}{}", player_path(&root).display());
    let starter = build::starter_path(&root);
    if cfg!(windows) && starter.is_file() {
        println!("To go straight into the game, start {}", starter.display());
    }
    say(
        "To update Cosmic Co-op, run a newer setup program and choose this folder: it keeps your game's files, your choices \
         and the HD pack. To add or leave out an optional part, run this one again and change them.",
    );
    if let Some(missing) = missing_to_play(&root) {
        say(&format!("The launcher is not started: {missing}"));
    } else if launcher.exists() && !args.flags.contains_key("no-start") {
        match start_launcher(&launcher, &root) {
            Ok(()) => say("The launcher is starting: choose your controls there and press Play."),
            Err(e) => println!("note: the launcher could not be started ({e}); start it from {}", launcher.display()),
        }
    }
    Ok(())
}

/// Copies the saves of an older Cosmic Co-op, which played the North American version only, into a
/// copy that has none yet.
fn bring_old_saves(root: &Path) {
    let Some(old) = Some(root).filter(|root| crate::old_game::takes_saves(root)).and_then(|_| old_game()) else { return };
    match crate::old_game::bring_saves(&old, root) {
        Ok(0) => {}
        Ok(count) => println!("Saves of the older Cosmic Co-op in {}: {count} copied.", old.display()),
        Err(e) => println!("note: the saves of the older Cosmic Co-op in {} could not be copied: {e}", old.display()),
    }
}

/// The program that plays: the launcher, or on macOS the app the build makes (the launcher and
/// the game in one).
pub(crate) fn launcher_path(root: &Path) -> PathBuf {
    let release = root.join("target").join("release");
    let app = release.join(sb4_settings::product::MAC_APP);
    if cfg!(target_os = "macos") && app.is_dir() {
        return app;
    }
    release.join(format!("sb4-launcher{}", std::env::consts::EXE_SUFFIX))
}

/// What a player is told to start: on macOS and Linux the link to it in the main folder.
pub(crate) fn player_path(root: &Path) -> PathBuf {
    Some(build::starter_path(root)).filter(|link| cfg!(unix) && link.exists()).unwrap_or_else(|| launcher_path(root))
}

/// Waits for Enter where a person started this program with nothing, so that the window it opened
/// does not close before what it says is read.
pub fn pause() {
    if build::on_a_terminal() {
        print!("\nPress Enter to finish.");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().lock().read_line(&mut String::new());
    }
}

// ---------------------------------------------------------------------------------------------
// Where FaceShip goes
// ---------------------------------------------------------------------------------------------

/// The folder FaceShip goes in, whether this program's source is to be unpacked there, and
/// whether the folder was chosen here (and so is remembered for the next setup).
fn place(args: &Args, ask: &Ask) -> AnyResult<(PathBuf, bool, bool)> {
    if SOURCE.is_none() {
        if args.flags.contains_key("out") {
            return Err("--out is for the setup program: a checkout is built where it is".into());
        }
        let root = checkout_root()?;
        println!("This checkout's own source is built.");
        return Ok((root, false, false));
    }
    let (chosen, remember) = match args.flags.get("out") {
        Some(dir) => (absolute(Path::new(dir)), false),
        None => {
            let suggested = suggested_folder();
            let typed = ask.line(&format!("Cosmic Co-op goes in {}.\nPress Enter for that, or type (or drag in) another folder:", suggested.display()));
            match typed {
                Some(typed) if !typed.is_empty() => (absolute(Path::new(&unquote(&typed))), true),
                _ => (suggested, ask.can),
            }
        }
    };
    let (root, unpack) = if args.flags.contains_key("out") { resolve_folder(&chosen)? } else { folder_for_files(&chosen)? };
    if !unpack {
        println!("That is a git checkout of Cosmic Co-op: its own source is built, and nothing is unpacked into it.");
        return Ok((root, false, false));
    }
    Ok((root, true, remember))
}

/// The name of the folder this goes in and of its shortcuts: never FaceShip's, which may be on the same PC.
const NAME: &str = sb4_settings::product::NAME;

/// Where FaceShip goes unless the player says otherwise: beside this program when it is in a
/// folder of ours already, else where the last setup put it, else its folder in the home folder.
pub(crate) fn suggested_folder() -> PathBuf {
    suggested_in(program_folder(), remembered_folder(), &home())
}

/// The folder a player sees this program in: its own, or, for the setup program of macOS, which
/// is an app (`<folder>/FaceShip Setup.app/Contents/MacOS/<program>`), the folder the app is in;
/// for Linux's, which is an AppImage, the AppImage's (see [`own_file`]).
pub(crate) fn program_folder() -> Option<PathBuf> {
    folder_of_program(&own_file()?)
}

/// This program's file as the player sees it. Linux's setup program is an AppImage: the program
/// runs from inside it, from a folder its runtime mounts, or unpacks, for as long as it runs
/// (`APPDIR`), and the AppImage itself is `APPIMAGE`. Elsewhere, and for a program started
/// from anywhere else with those set (one this program started), its own file.
pub(crate) fn own_file() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "linux") {
        let (image, appdir) = APPIMAGE_ENV.get().cloned().unwrap_or_else(|| (std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR")));
        if let Some(image) = appimage_of(&exe, image, appdir) {
            return Some(image);
        }
    }
    Some(exe)
}

/// `APPIMAGE` and `APPDIR` as the AppImage's runtime gave them to this program, kept by
/// [`take_appimage_env`].
static APPIMAGE_ENV: std::sync::OnceLock<(Option<std::ffi::OsString>, Option<std::ffi::OsString>)> = std::sync::OnceLock::new();

/// Run from Linux's AppImage, takes what its runtime set in the environment (`APPIMAGE`,
/// `APPDIR`, `ARGV0`, `OWD`) out of it, kept for [`own_file`]: the programs this one starts (the
/// build, the launcher at the end) are not the AppImage, and would take them for their own. To
/// be called first, before any other thread.
pub(crate) fn take_appimage_env() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let (image, appdir) = (std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"));
    let Ok(exe) = std::env::current_exe() else { return };
    if appimage_of(&exe, image.clone(), appdir.clone()).is_none() {
        // Not this program's AppImage (one that started it, a terminal say): left as it is.
        return;
    }
    let _ = APPIMAGE_ENV.set((image, appdir));
    for name in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        // SAFETY: called at the start of `main`, while no other thread reads the environment.
        unsafe { std::env::remove_var(name) };
    }
}

/// The AppImage `exe` runs from, where `appdir` (its runtime's `APPDIR`) holds it and `image`
/// (`APPIMAGE`) is a file.
fn appimage_of(exe: &Path, image: Option<std::ffi::OsString>, appdir: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let (image, appdir) = (PathBuf::from(image?), PathBuf::from(appdir?));
    if !(image.is_absolute() && appdir.is_absolute() && image.is_file()) {
        return None;
    }
    // (The program's own path is as the system resolved it, the runtime's folder as it was
    // given, which may go through a link: a temporary folder reached through one, say.)
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    (exe.starts_with(&appdir) || real(exe).starts_with(real(&appdir))).then_some(image)
}

fn folder_of_program(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let app = dir.parent().and_then(Path::parent).filter(|app| dir.ends_with("Contents/MacOS") && app.extension().is_some_and(|ext| ext == "app"));
    Some(app.and_then(Path::parent).unwrap_or(dir).to_path_buf())
}

/// [`suggested_folder`] with the places it looks at given: the folder of this program, the one
/// the last setup remembered, and the home folder.
fn suggested_in(here: Option<PathBuf>, remembered: Option<PathBuf>, home: &Path) -> PathBuf {
    here.and_then(|dir| installed(&dir))
        .or_else(|| remembered.and_then(|dir| installed(&dir)))
        .or_else(|| copy_in(home))
        .map_or_else(|| home.join(NAME), |root| main_folder(&root).to_path_buf())
}

/// The copy that `dir` holds in a folder of its own.
fn copy_in(dir: &Path) -> Option<PathBuf> {
    installed(&dir.join(NAME))
}

/// Where the files of the copy in `dir` are: in the folder kept for them, or in `dir` itself.
pub(crate) fn installed(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join(FILES_DIR)].into_iter().find(|root| is_install(root))
}

/// The folder the player opens, for a copy whose files are in `root`.
pub(crate) fn main_folder(root: &Path) -> &Path {
    root.parent().filter(|_| root.ends_with(FILES_DIR)).unwrap_or(root)
}

/// Where the files go for the folder a player chose, and whether the source is unpacked there: a
/// new copy keeps them in a folder of their own, so that the game is what the player finds first.
pub(crate) fn folder_for_files(chosen: &Path) -> Result<(PathBuf, bool), String> {
    if !is_install(chosen) && let Some(root) = installed(chosen) {
        return Ok((root, true));
    }
    let (root, unpack) = resolve_folder(chosen)?;
    if !unpack || is_install(&root) {
        return Ok((root, unpack));
    }
    Ok((root.join(FILES_DIR), true))
}

/// The folder FaceShip really goes in for a chosen one, and whether the source is unpacked there
/// (not into a git checkout of FaceShip, which is built as it is). A folder with other things in
/// it gets FaceShip in a folder of its own (the one already there, if it is there under an older
/// name).
pub(crate) fn resolve_folder(chosen: &Path) -> Result<(PathBuf, bool), String> {
    let mut root = chosen.to_path_buf();
    if root.join(".git").exists() && is_checkout(&root) {
        return Ok((root, false));
    }
    // Litter, and the log of a setup that stopped before it unpacked anything, leave a folder
    // empty.
    let full = |dir: &Path| {
        dir.is_dir()
            && !is_install(dir)
            && std::fs::read_dir(dir).is_ok_and(|entries| entries.flatten().any(|entry| {
                let name = entry.file_name();
                !LEFT_BY_SETUP.iter().any(|left| name == *left) && !LITTER.iter().any(|litter| name == *litter)
            }))
    };
    if full(&root) {
        root = copy_in(&root).unwrap_or_else(|| root.join(NAME));
        if full(&root) {
            return Err(format!("{} has other things in it: choose another folder", root.display()));
        }
    }
    if root.is_file() {
        return Err(format!("{} is a file, not a folder: choose a folder for Cosmic Co-op", root.display()));
    }
    Ok((root, true))
}

/// A folder FaceShip was put in before, by setup (even an unpacking that was stopped) or as a
/// checkout.
pub(crate) fn is_install(dir: &Path) -> bool {
    is_checkout(dir) || dir.join(MANIFEST).is_file()
}

fn home() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// The file where setup keeps the folder it put FaceShip in, beside the settings.
fn remembered_file() -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"))
    };
    Some(dir.join(sb4_settings::product::DIR_NAME).join("setup-folder.txt"))
}

/// The folder setup put FaceShip in last.
fn remembered_folder() -> Option<PathBuf> {
    let text = std::fs::read_to_string(remembered_file()?).ok()?;
    Some(PathBuf::from(text.trim())).filter(|p| p.is_absolute())
}

pub(crate) fn remember_folder(root: &Path) {
    if let Some(file) = remembered_file() {
        let _ = file.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(file, root.to_string_lossy().as_bytes());
    }
}

pub(crate) fn absolute(path: &Path) -> PathBuf {
    let path = match path.strip_prefix("~") {
        Ok(rest) if !cfg!(windows) => home().join(rest),
        _ => path.to_path_buf(),
    };
    std::path::absolute(&path).unwrap_or(path)
}

/// A path as a terminal pastes it when a file is dragged in: in quotes (Windows, and macOS for
/// some names), with `& ` before it (PowerShell), or with its spaces and signs escaped by
/// backslashes (macOS and Linux terminals).
fn unquote(typed: &str) -> String {
    let mut text = typed.trim();
    if let Some(rest) = text.strip_prefix("& ") {
        text = rest.trim();
    }
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            return text[1..text.len() - 1].to_string();
        }
    }
    if cfg!(windows) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The game
// ---------------------------------------------------------------------------------------------

/// A copy of the game found, with the version it is of.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub game: Game,
    pub region: Region,
}

impl Found {
    /// What it is, as setup says it: "SB4P01, Europe (RVZ image)".
    pub(crate) fn describe(&self) -> String {
        let kind = match &self.game {
            Game::Folder(_) => "extracted folder".to_string(),
            Game::Image(path) => {
                let ending = path.extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
                if ending.is_empty() { "disc image".to_string() } else { format!("{ending} image") }
            }
        };
        format!("{}, {} ({kind})", self.region.game_id(), self.region.name())
    }
}

/// The version's name in full, where it is chosen among others: "Super Mario Galaxy 2, Europe (SB4P01)".
pub(crate) fn version_name(region: Region) -> String {
    format!("Super Mario Galaxy 2, {} ({})", region.name(), region.game_id())
}

/// What `path` is, as a copy of this game, and of which version: an error that says why when it is not one.
pub(crate) fn inspect(path: &Path) -> Result<Found, String> {
    if path.is_dir() {
        let dir = [path.to_path_buf(), path.join("DATA")]
            .into_iter()
            .find(|dir| dir.join("sys").join("main.dol").is_file() && dir.join("sys").join("boot.bin").is_file())
            .ok_or_else(|| format!("{} is not an extracted game folder (it has no sys/main.dol)", path.display()))?;
        let mut id = [0u8; 6];
        std::fs::File::open(dir.join("sys").join("boot.bin"))
            .and_then(|mut f| f.read_exact(&mut id))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        let region = region_of_id(&String::from_utf8_lossy(&id), path)?;
        return Ok(Found { game: Game::Folder(dir), region });
    }
    if !path.is_file() {
        return Err(format!("{} was not found", path.display()));
    }
    if has_ending(path, &["7z"]) {
        return Err(format!("{} is a .7z archive, which is not read: unpack it first (with 7-Zip), then use the disc image or folder that comes out", path.display()));
    }
    let mut image = open_image(path).map_err(|e| format!("{} can't be read as a disc image: {e}", path.display()))?;
    let header = DiscHeader::read(image.as_mut()).map_err(|e| format!("{} can't be read as a disc image: {e}", path.display()))?;
    let region = region_of_id(&header.game_id, path)?;
    Ok(Found { game: Game::Image(path.to_path_buf()), region })
}

/// The version with this game ID, or the words that say why there is none.
fn region_of_id(id: &str, path: &Path) -> Result<Region, String> {
    require_game(id, &path.display().to_string()).map_err(|e| e.to_string())?;
    Ok(Region::from_game_id(id).expect("require_game accepts the versions known"))
}

/// Where the game's files of each version are kept in FaceShip's folder: the first version in
/// `extracted`, as it always was, each of the others in `extracted-<ID>`, so that a player who
/// changes version loses no files and extracts nothing twice.
fn folder_name(region: Region, first: bool) -> String {
    if first { "extracted".to_string() } else { format!("extracted-{}", region.game_id()) }
}

/// The game's files in `root`, each version's, in the order of the versions: the folder with
/// `sys` in it (Dolphin's `DATA` below a folder counts), and the folder setup keeps it in.
pub(crate) fn games_in(root: &Path) -> Vec<(Region, PathBuf)> {
    let mut found: Vec<(Region, PathBuf)> = Vec::new();
    for region in Region::ALL {
        for name in [folder_name(region, true), folder_name(region, false)] {
            let have = root.join(&name);
            if let Ok(Found { game: Game::Folder(dir), region: of }) = inspect(&have)
                && of == region
                && dir.starts_with(&have)
                && !found.iter().any(|(r, _)| *r == region)
            {
                found.push((region, dir));
            }
        }
    }
    found
}

/// The folder the game's files of `region` go in, in `root`: the one they are in, else `extracted`
/// when no other version has taken it, else `extracted-<ID>`.
pub(crate) fn folder_for(root: &Path, region: Region) -> PathBuf {
    let have = games_in(root);
    if let Some((_, dir)) = have.iter().find(|(r, _)| *r == region) {
        return top_of(root, dir);
    }
    let taken = have.iter().any(|(_, dir)| top_of(root, dir) == root.join("extracted"));
    root.join(folder_name(region, !taken))
}

/// The folder in `root` that a game folder is in (the game folder itself, or the one with `DATA`).
fn top_of(root: &Path, dir: &Path) -> PathBuf {
    match dir.strip_prefix(root).ok().and_then(|rel| rel.components().next()) {
        Some(first) => root.join(first.as_os_str()),
        None => dir.to_path_buf(),
    }
}

/// The places a player keeps a copy of the game: beside this program, in the folder it was
/// started from, and in Downloads, the desktop, Documents and the home folder (not below them).
fn usual_places() -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    places.extend(program_folder());
    places.extend(std::env::current_dir().ok());
    let home = home();
    places.extend(["Downloads", "Desktop", "Documents"].iter().map(|name| home.join(name)));
    places.push(home);
    if let Some(old) = crate::old_game::folder(&places) {
        places.push(old);
    }
    let mut seen = BTreeSet::new();
    places.retain(|place| seen.insert(place.clone()));
    places
}

/// The folder of an older Cosmic Co-op on this PC.
pub(crate) fn old_game() -> Option<PathBuf> {
    crate::old_game::folder(&usual_places())
}

/// Copies of the game of any version where a player keeps such things, in the order of the
/// versions (North America first), each with its version.
pub(crate) fn found_games() -> Vec<Found> {
    let mut found: Vec<(PathBuf, Found)> = Vec::new();
    for place in usual_places() {
        let Ok(entries) = std::fs::read_dir(&place) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let image = path.is_file() && has_ending(&path, IMAGE_EXTENSIONS);
            let folder = path.is_dir() && (path.join("sys").join("boot.bin").is_file() || path.join("DATA").join("sys").join("boot.bin").is_file());
            if (image || folder)
                && let Ok(copy) = inspect(&path)
                && !found.iter().any(|(seen, _)| *seen == path)
            {
                found.push((path, copy));
            }
        }
    }
    // Stable: the copies of one version stay in the order they were found in.
    found.sort_by_key(|(_, copy)| Region::ALL.iter().position(|r| *r == copy.region));
    found.into_iter().map(|(_, copy)| copy).collect()
}

/// Whether `path` ends in one of `endings`, in any case.
fn has_ending(path: &Path, endings: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| endings.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

/// 7-Zip archives that look like the game, in the places copies of it are looked for: setup does
/// not read them, and says to unpack one first when it is all there is.
pub(crate) fn found_archives() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for place in usual_places() {
        let Ok(entries) = std::fs::read_dir(&place) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if path.is_file() && has_ending(&path, &["7z"]) && (name.contains("galaxy") || name.contains("sb4")) && !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found
}

/// What to tell a player whose only copy of the game is a 7-Zip archive.
pub(crate) fn archive_words(archives: &[PathBuf]) -> String {
    let names: Vec<String> = archives.iter().map(|a| a.display().to_string()).collect();
    format!(
        "Found {}, but a .7z archive is not read: unpack it first (with 7-Zip), then run setup again with the disc image or folder that comes out.",
        names.join(" and ")
    )
}

/// The game's files in `root` that the copy plays from: the one of the version its program was
/// built for, else the first. None where there are none.
pub(crate) fn game_in_use(root: &Path) -> Option<(Region, PathBuf)> {
    let have = games_in(root);
    let built = sb4_settings::built::built_for(&build::game_programs(root).program());
    have.iter().find(|(region, _)| Some(*region) == built).or(have.first()).cloned()
}

/// The version of the game's files in `root` that the copy plays from.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub(crate) fn game_version_in_use(root: &Path) -> Option<Region> {
    game_in_use(root).map(|(region, _)| region)
}

/// What setup works from: the copy of the game, and the version it is of.
struct Chosen {
    game: Game,
    region: Region,
}

/// Asks which of `count` copies (numbered from 1) to use, through `ask`, which gives the answer
/// to a question, or `None` where nobody can answer. Enter and nobody take `default`; `None` is
/// 0, for another copy than those listed.
fn which_copy(ask: &mut dyn FnMut(&str) -> Option<String>, count: usize, default: usize, named: &dyn Fn(usize) -> String) -> Option<usize> {
    loop {
        let question = format!("Which one? Type its number (Enter for {}, or 0 for another):", default + 1);
        let Some(answer) = ask(&question) else {
            println!("Nobody can answer, so setup takes number {}: {}.", default + 1, named(default));
            return Some(default);
        };
        match answer.parse::<usize>() {
            _ if answer.is_empty() => return Some(default),
            Ok(0) => return None,
            Ok(n) if n <= count => return Some(n - 1),
            _ => println!("Please type a number from 0 to {count}."),
        }
    }
}

fn find_game(args: &Args, ask: &Ask, root: &Path) -> AnyResult<Chosen> {
    // A copy given on the command line is the one meant, whatever is in the folder already.
    if let Some(given) = args.positional.first() {
        let found = inspect(&absolute(Path::new(given)))?;
        println!("Game found: {}", found.describe());
        return Ok(Chosen { game: found.game, region: found.region });
    }
    // What is in the folder (each version's files), and what is lying about in the usual places,
    // except copies of the versions the folder has already.
    let have = games_in(root);
    let in_use = game_in_use(root).map(|(region, _)| region);
    let mut options: Vec<(Region, Option<PathBuf>, Option<Found>)> = Vec::new();
    for (region, dir) in &have {
        options.push((*region, Some(dir.clone()), None));
    }
    // (Where nobody can answer, a folder that has the game keeps it whatever is found: an update
    // that runs by itself does not look through the player's folders, which macOS asks about.)
    for copy in if ask.can || have.is_empty() { found_games() } else { Vec::new() } {
        if !have.iter().any(|(region, _)| *region == copy.region) {
            options.push((copy.region, None, Some(copy)));
        }
    }
    options.sort_by_key(|(region, _, _)| Region::ALL.iter().position(|r| r == region));
    let chosen = |(region, dir, copy): &(Region, Option<PathBuf>, Option<Found>)| -> Chosen {
        match (dir, copy) {
            (Some(dir), _) => Chosen { game: Game::Folder(dir.clone()), region: *region },
            (None, Some(copy)) => Chosen { game: copy.game.clone(), region: *region },
            (None, None) => unreachable!("an option is a folder or a copy"),
        }
    };
    let label = |(region, dir, copy): &(Region, Option<PathBuf>, Option<Found>)| -> String {
        match (dir, copy) {
            (Some(dir), _) => format!("{}: in Cosmic Co-op's folder already ({})", version_name(*region), dir.display()),
            (None, Some(copy)) => match &copy.game {
                Game::Image(path) => format!("{}: {}", version_name(*region), path.display()),
                Game::Folder(path) => format!("{}: {}", version_name(*region), path.display()),
            },
            (None, None) => String::new(),
        }
    };
    // What Enter and "nobody can answer" take: the version in use, else the first.
    let default = options.iter().position(|(region, dir, _)| dir.is_some() && Some(*region) == in_use).unwrap_or(0);
    match options.len() {
        0 => {}
        1 => {
            if let (region, Some(dir), _) = &options[0] {
                println!("Your game's files ({}) are in {} already.", version_name(*region), dir.display());
                return Ok(chosen(&options[0]));
            }
            if ask.yes(&format!("Found your game: {}\nUse it?", label(&options[0])), true) {
                return Ok(chosen(&options[0]));
            }
        }
        _ => {
            println!("Found these copies of the game, one for each version:");
            for (i, option) in options.iter().enumerate() {
                println!("  {}. {}", i + 1, label(option));
            }
            let named = |n: usize| version_name(options[n].0);
            if let Some(n) = which_copy(&mut |question| ask.line(question), options.len(), default, &named) {
                return Ok(chosen(&options[n]));
            }
        }
    }
    if options.is_empty() {
        let archives = found_archives();
        if archives.is_empty() {
            say("No copy of the game was found beside this program or in your Downloads, Desktop or Documents.");
        } else {
            say(&archive_words(&archives));
        }
    }
    loop {
        let question = "Drag your disc image (ISO, WBFS, CISO, WIA or RVZ) or extracted game folder into this window, then press Enter:";
        let Some(typed) = ask.line(question) else {
            // By this program's own file name: a player of a release has no `sb4`.
            let program = own_file().and_then(|exe| exe.file_name().map(|name| name.to_string_lossy().into_owned())).unwrap_or_else(|| "sb4".into());
            let archives = found_archives();
            let hint = if archives.is_empty() { String::new() } else { format!(" {}", archive_words(&archives)) };
            return Err(format!("no copy of the game was found: put your disc image beside this program and run it again, or start it from a terminal as `{program} setup <disc image>`.{hint}").into());
        };
        if typed.is_empty() {
            return Err("setup stopped: no game was given".into());
        }
        let path = absolute(Path::new(&unquote(&typed)));
        match inspect(&path) {
            Ok(found) => {
                println!("Game found: {}", found.describe());
                return Ok(Chosen { game: found.game, region: found.region });
            }
            Err(e) => println!("{e}. Try again, or press Enter alone to stop."),
        }
    }
}

/// Whether `key` opens the image's game partition: opening it checks the decrypted data against
/// the partition's own header, so a wrong key is told at once, not half way through extracting.
fn key_opens(image: &Path, key: &[u8; 16]) -> bool {
    let check = || -> Result<(), sb4_disc::Error> {
        let mut disc = open_image(image)?;
        let header = DiscHeader::read(disc.as_mut())?;
        let entries = read_partition_table(disc.as_mut())?;
        let entry = entries
            .iter()
            .find(|entry| entry.kind == PartitionKind::Data)
            .ok_or_else(|| sb4_disc::Error::Format("no game data partition".into()))?;
        let info = PartitionInfo::read(disc.as_mut(), *entry)?;
        PartitionReader::open(disc.as_mut(), &header, &info, Some(key))?;
        Ok(())
    };
    check().is_ok()
}

/// What to do about an encrypted image with no key.
const NO_KEY: &str = "this disc image is encrypted and needs the Wii's common key, which Cosmic Co-op does not include. Put the key file \
    beside the image (with \"key\" in its name) and run setup again, or give it as --common-key <file>. Or make an RVZ \
    image of the game with Dolphin (right-click it, Convert File): an RVZ image needs no key";

/// Whether an image keeps the game encrypted (ISO, WBFS, CISO), and so needs the common key.
pub(crate) fn needs_key(image: &Path) -> AnyResult<bool> {
    let mut disc = open_image(image)?;
    let header = DiscHeader::read(disc.as_mut())?;
    Ok(!header.encryption_disabled && !disc.keeps_decrypted())
}

/// A key file beside the image or this program: a small file with "key" in its name that opens
/// the disc.
pub(crate) fn find_key_file(image: &Path) -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = image.parent().map(Path::to_path_buf).into_iter().collect();
    places.extend(program_folder());
    for place in places {
        let Ok(entries) = std::fs::read_dir(&place) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let small = entry.metadata().is_ok_and(|m| m.is_file() && m.len() <= 128);
            if small
                && name.contains("key")
                && let Ok(key) = load_key_file(&path)
                && key_opens(image, &key)
            {
                return Some(path);
            }
        }
    }
    None
}

/// Whether the key in `file` opens the image: an error that says why not.
pub(crate) fn check_key_file(image: &Path, file: &Path) -> Result<(), String> {
    match load_key_file(file) {
        Ok(key) if key_opens(image, &key) => Ok(()),
        Ok(_) => Err("that key does not open this disc image: it is not the Wii's common key".into()),
        Err(e) => Err(format!("that key file can't be used: {e}")),
    }
}

/// The Wii's common key, for an image that keeps the game encrypted (ISO, WBFS, CISO): given,
/// found beside the image or this program (a small file with "key" in its name that opens the
/// disc), or dragged in.
fn key_for(image: &Path, args: &Args, ask: &Ask) -> AnyResult<Option<[u8; 16]>> {
    if !needs_key(image)? {
        return Ok(None);
    }
    if let Some(file) = args.flags.get("common-key") {
        let key = load_key_file(Path::new(file))?;
        if !key_opens(image, &key) {
            return Err(format!("the key in {file} does not open this disc image: it is not the Wii's common key").into());
        }
        return Ok(Some(key));
    }
    if let Some(path) = find_key_file(image) {
        println!("The common key: {}", path.display());
        return Ok(Some(load_key_file(&path)?));
    }
    say(
        "This disc image keeps the game encrypted, so reading it needs the Wii's common key, which Cosmic Co-op does not \
         include. (An RVZ or WIA image made with Dolphin needs no key.)",
    );
    loop {
        let Some(typed) = ask.line("Drag the key file (16 bytes, or 32 hex digits in a text file) into this window, then press Enter:") else {
            return Err(NO_KEY.into());
        };
        if typed.is_empty() {
            return Err(NO_KEY.into());
        }
        let file = absolute(Path::new(&unquote(&typed)));
        match check_key_file(image, &file) {
            Ok(()) => return Ok(Some(load_key_file(&file)?)),
            Err(e) => println!("T{}. Try again, or press Enter alone to stop.", e.strip_prefix('t').unwrap_or(&e)),
        }
    }
}

/// Tells a player who builds over a copy made for another version that it is changed, and what
/// stays: the saves (each version has its own) and the other version's game files.
fn say_version_change(root: &Path, region: Region, dest: &Path) {
    let program = build::game_programs(root).program();
    let Some(built) = sb4_settings::built::built_for(&program) else { return };
    if built == region {
        return;
    }
    let mut words = format!(
        "This copy of Cosmic Co-op was built for {}. It is changed to {} now: the game is built again for it, which takes some minutes the first time for each version. \
         Your saves stay, since each version has its own.",
        built.name(),
        region.name()
    );
    if let Some((_, old)) = games_in(root).into_iter().find(|(r, _)| *r == built) {
        words.push_str(&format!(" {}'s game files stay in {}.", built.name(), top_of(root, &old).display()));
    }
    if !dest.exists() {
        words.push_str(&format!(" {}'s go in {}.", region.name(), dest.display()));
    }
    say(&words);
}

/// Points the launcher's settings at the game's files that were just put in place, when it has
/// none chosen and they are not in the folder it looks in by itself (`extracted`), or its choice
/// is one of this copy's folders of game files (another version's, then): a choice of the
/// player's own, elsewhere, is left as it is.
fn tell_launcher(root: &Path, folder: &Path) {
    match tell_launcher_in(&Settings::default_path(), root, folder) {
        Ok(true) => println!("The launcher is told where the game's files are ({}).", folder.display()),
        Ok(false) => {}
        Err(e) => println!("note: the launcher could not be told where the game's files are ({e}); choose {} on its Game Files screen", folder.display()),
    }
}

/// `tell_launcher` for the settings file `path`: whether it was changed.
fn tell_launcher_in(path: &Path, root: &Path, folder: &Path) -> Result<bool, String> {
    let mut settings = if path.is_file() { Settings::load_from(path).map_err(|e| format!("{}: {e}", path.display()))? } else { Settings::default() };
    let needs = match &settings.game.extracted_dir {
        Some(dir) if dir == folder => false,
        Some(dir) => dir.starts_with(root),
        None => folder != root.join("extracted"),
    };
    if !needs {
        return Ok(false);
    }
    settings.game.extracted_dir = Some(folder.to_path_buf());
    settings.save_to(path).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Puts the game's files in their folder of `root` (see `folder_for`), from the image or the
/// folder: built in a `.partial` folder first, which becomes the folder once whole.
fn put_game(root: &Path, chosen: &Chosen, key: Option<&[u8; 16]>) -> AnyResult<PathBuf> {
    let game = &chosen.game;
    let dest = folder_for(root, chosen.region);
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "extracted".into());
    if let Game::Folder(dir) = game
        && dir.starts_with(&dest)
    {
        println!("Already there.");
        return Ok(dest);
    }
    if let Some((_, have)) = games_in(root).into_iter().find(|(region, _)| *region == chosen.region) {
        // The same version's files are there: nothing to copy or extract again.
        println!("The game's files for {} are in {} already.", chosen.region.name(), top_of(root, &have).display());
        return Ok(top_of(root, &have));
    }
    if dest.exists() {
        // Something that is not a whole game folder: kept, under another name.
        let empty = std::fs::read_dir(&dest).is_ok_and(|mut d| d.next().is_none());
        if empty {
            std::fs::remove_dir(&dest)?;
        } else {
            let aside = (1..).map(|n| root.join(format!("{name}.old-{n}"))).find(|p| !p.exists()).expect("a free name");
            std::fs::rename(&dest, &aside)?;
            println!("{} was not a whole game folder: it is kept as {} (yours to delete).", dest.display(), aside.display());
        }
    }
    let partial = root.join(format!("{name}.partial"));
    let marker = partial.join(MARKER);
    if partial.exists() {
        let ours = marker.is_file() || std::fs::read_dir(&partial).is_ok_and(|mut d| d.next().is_none());
        if !ours {
            return Err(format!("{} is in the way: move or remove it, and run setup again", partial.display()).into());
        }
        std::fs::remove_dir_all(&partial)?;
    }
    std::fs::create_dir_all(&partial)?;
    std::fs::write(&marker, b"")?;
    let mut shown = usize::MAX;
    let mut progress = |done: usize, total: usize| {
        let percent = (done * 100).checked_div(total).unwrap_or(100);
        if percent / 5 != shown {
            shown = percent / 5;
            print!("\r  {percent}%");
            let _ = std::io::stdout().flush();
        }
    };
    match game {
        Game::Image(image) => {
            println!("Extracting {} ...", image.display());
            sb4_disc::extract_image(image, key, &partial, |done, total, _| {
                progress(done, total);
                Ok(())
            })?;
        }
        Game::Folder(dir) => {
            println!("Copying {} ...", dir.display());
            let mut files = Vec::new();
            list_files(dir, &mut files)?;
            for (i, file) in files.iter().enumerate() {
                let to = partial.join(file.strip_prefix(dir)?);
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(file, &to).map_err(|e| sb4_kits::net::file_error(&to, &e))?;
                progress(i + 1, files.len());
            }
        }
    }
    println!();
    // (With the marker still in it: a folder that could not be renamed is this program's to use
    // again. Left behind in the game's folder it says nothing.)
    rename_soon(&partial, &dest).map_err(|e| {
        format!(
            "the game's files are ready, but {} could not be renamed to {} ({e}): another program has a file in it open (a virus scanner, or a window showing the folder). Close it, then run setup again",
            partial.display(),
            dest.display()
        )
    })?;
    let _ = std::fs::remove_file(dest.join(MARKER));
    println!("The game's files are in {}.", dest.display());
    Ok(dest)
}

/// What a folder this program is still filling holds.
const MARKER: &str = ".sb4-setup-partial";

/// A folder renamed, tried for a few seconds where it is refused: on Windows (and in the first
/// WSL, whose folders are Windows') a virus scanner or the search index has a new file open for a
/// moment, and the folder cannot be renamed meanwhile.
fn rename_soon(from: &Path, to: &Path) -> std::io::Result<()> {
    let started = std::time::Instant::now();
    loop {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && started.elapsed().as_secs() < 5 => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            done => return done,
        }
    }
}

fn list_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            list_files(&entry.path(), out)?;
        } else {
            out.push(entry.path());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// What building needs
// ---------------------------------------------------------------------------------------------

/// What building needs that is missing: the installs, and what the player is told besides.
pub(crate) struct Needs {
    pub list: Vec<Install>,
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub notes: Vec<String>,
}

/// What is missing for the build, each install asked about now and done once every question is
/// answered. A missing part that nobody agrees to install stops setup here, before anything is
/// done, where the build could not go without it.
fn plan_installs(ask: &Ask) -> AnyResult<Needs> {
    let mut needs = Needs { list: Vec::new(), notes: Vec::new() };
    #[cfg(windows)]
    needs.list.extend(plan_build_tools(ask)?);
    #[cfg(target_os = "linux")]
    plan_linux(ask, &mut needs)?;
    #[cfg(target_os = "macos")]
    plan_mac(ask, &mut needs)?;
    needs.list.extend(plan_rust(ask)?);
    Ok(needs)
}

/// What building needs that is missing, as setup's window shows it before Install is pressed
/// (which agrees to them), and as RecompLauncher's setup step looks for what its licences cover:
/// an error when something is missing that setup cannot install.
pub(crate) fn planned_installs() -> AnyResult<Needs> {
    plan_installs(&Ask { can: false, agreed: true, admin: true })
}

impl Needs {
    /// Each install as setup's window lists it: its words, whether it accepts Microsoft's licence,
    /// and the room it takes where FaceShip goes, in gigabytes.
    #[cfg(feature = "gui")]
    pub(crate) fn listed(&self) -> Vec<(String, bool, f64)> {
        // Linux, where the system's package for SDL 3 is asked for too: the download is then what
        // is done if that package does not give it, and is said so (not as a second SDL 3, with
        // no password, under one with a password).
        #[cfg(target_os = "linux")]
        let packaged_sdl = self.list.iter().any(|install| matches!(install, Install::Packages { commands, .. } if commands.iter().any(|(want, _)| *want == crate::linux::Want::Sdl)));
        self.list
            .iter()
            .map(|install| {
                let words = match install {
                    #[cfg(target_os = "linux")]
                    Install::Sdl if packaged_sdl => "Debian's SDL 3 where that package does not give it (under 1 MB, no password)".to_string(),
                    other => other.describe(),
                };
                (words, install.is_microsoft(), install.gb())
            })
            .collect()
    }
}

/// What Microsoft's C++ tools take, in gigabytes, as `Install::describe` says it.
#[cfg(windows)]
const BUILD_TOOLS_GB: f64 = 5.0;

/// What Microsoft's C++ tools take of the drive that holds `root`. They go where Visual Studio
/// does, on the system's drive, wherever FaceShip goes: they count where that is the same drive.
pub(crate) fn build_tools_gb(root: &Path) -> f64 {
    #[cfg(windows)]
    {
        let system = std::env::var_os("ProgramFiles(x86)").or_else(|| std::env::var_os("SystemDrive")).map(PathBuf::from);
        if let (Some(here), Some(there)) = (drive_of(root), system.as_deref().and_then(drive_of))
            && here == there
        {
            return BUILD_TOOLS_GB;
        }
    }
    let _ = root;
    0.0
}

/// The letter of the drive a path is on.
#[cfg(windows)]
fn drive_of(path: &Path) -> Option<u8> {
    use std::path::{Component, Prefix};
    match std::path::absolute(path).ok()?.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

impl Install {
    /// What this install is, in a few words, with its size.
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub(crate) fn describe(&self) -> String {
        match self {
            #[cfg(windows)]
            Install::BuildTools => "Microsoft's C++ build tools (about 5 GB)".into(),
            #[cfg(windows)]
            Install::CppIntoVisualStudio { .. } => "the C++ tools for your Visual Studio (or Microsoft's Build Tools, about 5 GB, where they cannot be added to it)".into(),
            #[cfg(target_os = "linux")]
            Install::Packages { commands, .. } => format!("the system's package for {} (with your password)", commands.iter().map(|(want, _)| want.name()).collect::<Vec<_>>().join(" and ")),
            #[cfg(target_os = "linux")]
            Install::Toolchain => format!("a C toolchain, Zig (about {} MB, no password)", crate::toolchain::download_mb()),
            #[cfg(target_os = "linux")]
            Install::Sdl => "SDL 3 (under 1 MB, no password)".into(),
            #[cfg(target_os = "macos")]
            Install::AppleTools => "Apple's command line tools (about 1 GB, macOS installs them)".into(),
            #[cfg(target_os = "macos")]
            Install::MacLibs { moltenvk, sdl } => {
                let parts: Vec<&str> = [(*moltenvk, "MoltenVK (about 60 MB)"), (*sdl, "SDL 3 (about 29 MB)")].iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
                parts.join(" and ")
            }
            Install::Rust => "Rust (about 1 GB)".into(),
            Install::RustUpdate { .. } => "a newer Rust".into(),
            Install::RustDefault { .. } => "Rust, through the rustup that is here (about 1 GB)".into(),
            Install::RustMsvc { .. } => "Rust for Microsoft's C++ tools, beside your Rust for the GNU ones (about 1 GB)".into(),
        }
    }

    /// What this takes on the drive FaceShip goes on, in gigabytes, with a margin. Microsoft's
    /// tools go on the system's drive, which may be another: see `build_tools_gb`.
    pub(crate) fn gb(&self) -> f64 {
        match self {
            Install::Rust | Install::RustMsvc { .. } | Install::RustDefault { .. } => RUST_GB,
            #[cfg(target_os = "linux")]
            Install::Toolchain => crate::toolchain::DISK_GB + 0.1,
            #[cfg(target_os = "macos")]
            Install::AppleTools => 1.5,
            #[cfg(target_os = "macos")]
            Install::MacLibs { .. } => 0.3,
            _ => 0.0,
        }
    }

    /// Whether this is Rust, new or made newer: what Rust's own licences cover.
    pub(crate) fn is_rust(&self) -> bool {
        matches!(self, Install::Rust | Install::RustUpdate { .. } | Install::RustMsvc { .. } | Install::RustDefault { .. })
    }

    /// Whether this is Microsoft's: installing it accepts Microsoft's licence, and it goes on
    /// the system's drive.
    pub(crate) fn is_microsoft(&self) -> bool {
        #[cfg(windows)]
        if matches!(self, Install::BuildTools | Install::CppIntoVisualStudio { .. }) {
            return true;
        }
        false
    }
}

impl Install {
    fn run(&self, root: &Path) -> AnyResult<()> {
        let _ = root;
        match self {
            #[cfg(windows)]
            Install::BuildTools => {
                if local_tools_dir().is_some() {
                    // The signed Microsoft bootstrapper accepts paths with spaces
                    // as individual arguments. Never interpolate them into a shell.
                    let restart = build_tools_by_installer(None)?;
                    if !cpp_tools_once_installed() {
                        return Err(format!("the local C++ tools were not installed{}. {}", restart_first(restart), cpp_by_hand()).into());
                    }
                    if restart {
                        println!("{RESTART_NOTE}");
                    }
                    return Ok(());
                }
                // Through winget where it is there and does it; where it is not (a Windows
                // without the Store's programs), or leaves the tools out, by Microsoft's own
                // installer, which is what winget runs.
                let status = command("winget")
                    .args(["install", "--id", "Microsoft.VisualStudio.2022.BuildTools", "--exact", "--source", "winget"])
                    .args(["--accept-package-agreements", "--accept-source-agreements", "--override", BUILD_TOOLS_WORKLOAD])
                    .status();
                // (Where winget could not even start, nothing of Microsoft's is at work for it:
                // no waiting for an installer then.)
                let (started, how) = match status {
                    Ok(status) if status.success() => (true, Ended::Done),
                    Ok(status) => {
                        println!("winget stopped ({status}).");
                        (true, winget_ended(status.code()))
                    }
                    Err(e) => {
                        println!("winget could not start ({e}).");
                        (false, Ended::Failed)
                    }
                };
                // A cancel, or another install in the way, where winget says which: said as it
                // is, with no second installer.
                if let Some(why) = stopped_by(how) {
                    return Err(why.into());
                }
                let mut restart = how == Ended::RestartFirst;
                if !(if started { cpp_tools_once_installed() } else { msvc_found() }) {
                    restart |= build_tools_by_installer(None)?;
                }
                if !cpp_tools_once_installed() {
                    return Err(format!("the C++ build tools were not installed{}. {}", restart_first(restart), cpp_by_hand()).into());
                }
                if restart {
                    println!("{RESTART_NOTE}");
                }
                println!("Microsoft C++ build tools: installed.");
            }
            #[cfg(windows)]
            Install::CppIntoVisualStudio { path, workload } => {
                let status = command(vs_installer_dir().join("setup.exe"))
                    .args(["modify", "--installPath", path, "--add", workload, "--includeRecommended", "--passive", "--norestart"])
                    .status();
                let started = status.is_ok();
                let how = match status {
                    Ok(status) => ended(status.code()),
                    Err(e) => {
                        println!("The Visual Studio Installer could not start ({e}).");
                        Ended::Failed
                    }
                };
                // Cancelled, or not started because its window is open: said as it is, with
                // no second installer and no waiting for one that is not at work.
                if let Some(why) = stopped_by(how) {
                    return Err(why.into());
                }
                let mut restart = how == Ended::RestartFirst;
                // (Its installer hands the work to a process with the administrator's rights
                // and may be back before that is done: asked at once, the tools were "not
                // added" while they were still coming.)
                if !(if started { cpp_tools_once_installed() } else { msvc_found() }) {
                    // It did not add them: Microsoft's installer of the Build Tools, which
                    // changes the Build Tools that are there, or puts them beside another
                    // Visual Studio.
                    println!("The Visual Studio Installer did not add the C++ tools: trying Microsoft's installer of the Build Tools.");
                    let its_own = (*workload == BUILD_TOOLS_CPP).then_some(path.as_str());
                    restart |= build_tools_by_installer(its_own)?;
                }
                if !cpp_tools_once_installed() {
                    return Err(format!("the C++ tools were not added to Visual Studio{}. {}", restart_first(restart), cpp_by_hand()).into());
                }
                if restart {
                    println!("{RESTART_NOTE}");
                }
                println!("Microsoft C++ build tools: added.");
            }
            #[cfg(target_os = "linux")]
            Install::Packages { commands, elevate } => {
                let failed = crate::linux::run_packages(commands, *elevate);
                if !failed.is_empty() {
                    say(&format!(
                        "{} could not be installed from the system's packages (a refused password, no network, or no such package here). The build goes on: what Cosmic Co-op can download itself it does, and what is still missing is said at the end.",
                        failed.join(" and ")
                    ));
                }
            }
            #[cfg(target_os = "linux")]
            Install::Toolchain => {
                crate::toolchain::install(root)?;
            }
            #[cfg(target_os = "linux")]
            Install::Sdl => {
                // A package may have given it by now; else Debian's, kept in sdl/ and put beside the
                // programs once they are built. It is for running, not for building: a download that
                // fails does not stop the build, and the end says what is missing.
                if !crate::libs::system_sdl_version().is_some_and(|version| version >= crate::libs::SDL_OLDEST) {
                    match crate::libs::linux_sdl(&root.join("sdl")) {
                        Ok(library) => {
                            if let Err(e) = crate::libs::sdl_loads(&library) {
                                say(&format!("SDL 3 was fetched but does not load on this system ({e}). {}. The build goes on.", crate::libs::sdl_load_hint(&e)));
                            }
                        }
                        Err(e) => say(&format!("SDL 3 could not be fetched ({e}). The build goes on, and the game does not start until SDL 3 is installed.")),
                    }
                }
            }
            #[cfg(target_os = "macos")]
            Install::AppleTools => install_apple_tools()?,
            #[cfg(target_os = "macos")]
            Install::MacLibs { moltenvk, sdl } => {
                // For running, not for building: a download that fails does not stop the build,
                // and the end says what is missing.
                let cache = root.join("sdl");
                if *moltenvk
                    && let Err(e) = crate::libs::mac_moltenvk(&cache)
                {
                    say(&format!("MoltenVK could not be fetched ({e}). The build goes on, and the game does not start until MoltenVK is installed (`brew install molten-vk`)."));
                }
                if *sdl
                    && let Err(e) = crate::libs::mac_sdl(&cache)
                {
                    say(&format!("SDL 3 could not be fetched ({e}). The build goes on without it."));
                }
            }
            Install::Rust => install_rust()?,
            Install::RustUpdate { rustup, channel } => {
                let ok = command(rustup).args(["update", channel]).status().is_ok_and(|s| s.success());
                if !ok {
                    return Err(format!("`rustup update {channel}` did not succeed: run it in a terminal, then run setup again").into());
                }
            }
            Install::RustDefault { rustup } => {
                let ok = command(rustup).args(["default", "stable"]).status().is_ok_and(|s| s.success());
                if !ok {
                    return Err("`rustup default stable` did not succeed: run it in a terminal, then run setup again".into());
                }
                println!("Rust: installed.");
            }
            Install::RustMsvc { rustup, toolchain } => {
                build::install_msvc_rust(rustup, toolchain)?;
                println!("Rust for Microsoft's tools: installed.");
            }
        }
        Ok(())
    }
}

/// The host's name for rustup's installer.
fn rustup_target() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        _ => return None,
    })
}

/// The checksum a `.sha256` file gives (its first word), when it is one.
fn sha256_in(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?.to_ascii_lowercase();
    (word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit())).then_some(word)
}

/// A program of Rust's: in rustup's own folder (`~/.cargo/bin`) first, which is the one builds
/// use (it is put first on their path), else on the path.
fn rust_program(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cargo"));
    build::find_on_path(name, Some(home.join("bin").as_os_str())).or_else(|| build::find_on_path(name, std::env::var_os("PATH").as_deref()))
}

/// The version of the Rust builds use: of `toolchain` where one is given (see `build::GnuRust`),
/// else the default.
fn installed_rust(toolchain: Option<&str>) -> Option<RustVersion> {
    let mut rustc = command(rust_program("rustc")?);
    rustc.arg("--version");
    if let Some(toolchain) = toolchain {
        rustc.env("RUSTUP_TOOLCHAIN", toolchain);
    }
    let out = rustc.output().ok()?;
    build::rust_version(&String::from_utf8_lossy(&out.stdout))
}

/// Whether the cargo found runs.
fn cargo_runs() -> bool {
    rust_program("cargo").is_some_and(|cargo| command(cargo).arg("--version").output().is_ok_and(|out| out.status.success()))
}

/// What to do about a Rust that is too old once setup has done what it can: `toolchain` is the
/// one builds use instead of the default, where there is one, and `by_rustup` whether the Rust is
/// rustup's. An update of stable does nothing for a default that is pinned to an older version.
fn too_old_advice(toolchain: Option<&str>, by_rustup: bool, chosen: Option<&str>) -> String {
    match (toolchain, chosen) {
        (Some(toolchain), _) => format!("run `rustup update {toolchain}`"),
        (None, Some(chosen)) => format!("the environment variable RUSTUP_TOOLCHAIN chooses it ({chosen}): take it away"),
        (None, None) if by_rustup => "it is still your default: run `rustup default stable`".into(),
        (None, None) => "install Rust from https://rustup.rs".into(),
    }
}

fn plan_rust(ask: &Ask) -> AnyResult<Option<Install>> {
    let oldest = oldest_rust_text();
    if build::cargo_found() {
        // Windows: a Rust that builds for the GNU tools builds nothing of FaceShip's (see
        // `build::GnuRust`). rustup's for Microsoft's goes beside it, and builds use that one.
        let gnu = build::gnu_rust(None);
        if let Some(gnu) = gnu.as_ref().filter(|gnu| !gnu.installed) {
            println!("Rust: found, but it builds for Windows' GNU tools ({}), and Cosmic Co-op builds with Microsoft's.", gnu.host);
            let Some(rustup) = &gnu.rustup else {
                say("This Rust did not come with rustup, and Cosmic Co-op does not touch it. rustup's own Rust is installed next to it, in your home folder (about 1 GB), and builds use that one.");
                if !ask.install("Install Rust through rustup now?") {
                    return Err("Rust for Microsoft's tools is needed: install it from https://rustup.rs, then run setup again".into());
                }
                rustup_target().ok_or("rustup has no installer for this system: install Rust from https://rustup.rs and run setup again")?;
                return Ok(Some(Install::Rust));
            };
            say(&format!("rustup adds its stable Rust for Microsoft's tools ({}) next to it (about 1 GB), and builds use that one. Your default Rust stays as it is.", gnu.twin));
            if !ask.install(&format!("Install it now (rustup toolchain install {})?", gnu.twin)) {
                return Err(format!("Rust for Microsoft's tools is needed: run `rustup toolchain install {}`, then run setup again", gnu.twin).into());
            }
            return Ok(Some(Install::RustMsvc { rustup: rustup.clone(), toolchain: gnu.twin.clone() }));
        }
        let toolchain = gnu.as_ref().map(|gnu| gnu.twin.as_str());
        let installed = installed_rust(toolchain);
        // A rustup with no Rust chosen has the programs' names on the path, and none of them runs.
        if installed.is_none()
            && !cargo_runs()
            && let Some(rustup) = rust_program("rustup")
        {
            say("rustup is here, but it has no Rust set as its default. Its stable Rust is installed and set so (about 1 GB, in your home folder).");
            if !ask.install("Install it now (rustup default stable)?") {
                return Err("Rust is needed to build the game: run `rustup default stable`, then run setup again".into());
            }
            return Ok(Some(Install::RustDefault { rustup }));
        }
        let Some(version) = installed.filter(|version| *version < OLDEST_RUST) else {
            match toolchain {
                Some(toolchain) => println!("Rust: found (builds use {toolchain}, as the default builds for Windows' GNU tools)."),
                None => println!("Rust: found."),
            }
            return Ok(None);
        };
        println!("Rust {} is here, and Cosmic Co-op needs {oldest} or newer.", build::rust_version_text(version));
        let Some(rustup) = rust_program("rustup") else {
            say(&format!(
                "This Rust is your system's own (from its packages), which Cosmic Co-op does not touch. rustup's own Rust {oldest} or newer is installed next to it, in your home folder (about 1 GB), and builds use that one."
            ));
            if !ask.install("Install Rust through rustup now?") {
                return Err(format!("Rust {oldest} or newer is needed: install it from https://rustup.rs, then run setup again").into());
            }
            rustup_target().ok_or("rustup has no installer for this system: install Rust from https://rustup.rs and run setup again")?;
            return Ok(Some(Install::Rust));
        };
        let channel = toolchain.unwrap_or("stable");
        if !ask.install(&format!("Update Rust now (rustup update {channel})?")) {
            return Err(format!("Rust {oldest} or newer is needed: run `rustup update {channel}`, then run setup again").into());
        }
        return Ok(Some(Install::RustUpdate { rustup, channel: channel.to_string() }));
    }
    say(
        "Rust, the language Cosmic Co-op is written in, is needed to build it. Its installer, rustup, comes from rust-lang.org: \
         it puts Rust in your home folder (about 1 GB) and sets your terminal up to find it.",
    );
    if !ask.install("Install Rust now?") {
        return Err("Rust is needed to build the game: install it from https://rustup.rs and run setup again".into());
    }
    rustup_target().ok_or("rustup has no installer for this system: install Rust from https://rustup.rs and run setup again")?;
    Ok(Some(Install::Rust))
}

fn local_tools_dir() -> Option<PathBuf> {
    std::env::var_os("SB4_LOCAL_TOOLS").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Rust, installed by rustup's installer from rust-lang.org, checked against the checksum
/// rust-lang.org gives for it. It is downloaded into a new folder of its own (made new, and on
/// Linux and macOS only for this user, so that nobody else can swap the file), and run from there.
fn install_rust() -> AnyResult<()> {
    let target = rustup_target().ok_or("rustup has no installer for this system")?;
    let file = format!("rustup-init{}", std::env::consts::EXE_SUFFIX);
    let url = format!("https://static.rust-lang.org/rustup/dist/{target}/{file}");
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let dir = crate::toolchain::temp_for_programs().join(format!("faceship-setup-{}-{nanos}", std::process::id()));
    #[allow(unused_mut)] // the folder is set to this user only where there are such modes
    let mut folder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        folder.mode(0o700);
    }
    folder.create(&dir).map_err(|e| format!("a folder for the Rust installer could not be made ({}): {e}", dir.display()))?;
    let result = (|| -> AnyResult<()> {
        let (init, sums) = (dir.join(&file), dir.join(format!("{file}.sha256")));
        println!("Downloading {url} ...");
        sb4_kits::net::download_capped(&format!("{url}.sha256"), &sums, 4096)?;
        sb4_kits::net::download_capped(&url, &init, 64 << 20)?;
        let want = std::fs::read_to_string(&sums).ok().and_then(|text| sha256_in(&text));
        let got = {
            use sha2::{Digest, Sha256};
            Sha256::digest(std::fs::read(&init)?).iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        if want.as_deref() != Some(got.as_str()) {
            return Err("the Rust installer did not match the checksum rust-lang.org gives for it, so it was not run: try again, or install Rust from https://rustup.rs".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&init, std::fs::Permissions::from_mode(0o700))?;
        }
        // (A Rust from the system's packages is no reason to refuse: rustup's goes beside it.)
        let mut setup = command(&init);
        setup.args(["-y", "--profile", "minimal", "--default-toolchain", "stable"]);
        if local_tools_dir().is_some() {
            setup.arg("--no-modify-path");
        }
        let status = setup.env("RUSTUP_INIT_SKIP_PATH_CHECK", "yes").status();
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("the Rust installer stopped ({status}): install Rust from https://rustup.rs and run setup again").into()),
            Err(e) => Err(format!("the Rust installer could not start: {e}").into()),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result?;
    println!("Rust: installed.");
    Ok(())
}

/// After the installs: cargo, a Rust for Microsoft's tools on Windows, and a new enough Rust,
/// are there.
fn check_rust() -> AnyResult<()> {
    if !build::cargo_found() {
        return Err("Rust's cargo was not found: install Rust from https://rustup.rs (or open a new window), then run setup again".into());
    }
    let gnu = build::gnu_rust(None);
    if let Some(gnu) = gnu.as_ref().filter(|gnu| !gnu.installed) {
        return Err(match gnu.rustup {
            Some(_) => format!("this Rust builds for Windows' GNU tools ({}), and Cosmic Co-op builds with Microsoft's: run `rustup toolchain install {}`, then run setup again", gnu.host, gnu.twin),
            None => format!("this Rust builds for Windows' GNU tools ({}), and Cosmic Co-op builds with Microsoft's: install Rust from https://rustup.rs, then run setup again", gnu.host),
        }
        .into());
    }
    let toolchain = gnu.as_ref().map(|gnu| gnu.twin.as_str());
    if let Some(version) = installed_rust(toolchain)
        && version < OLDEST_RUST
    {
        let chosen = std::env::var("RUSTUP_TOOLCHAIN").ok();
        let advice = too_old_advice(toolchain, rust_program("rustup").is_some(), chosen.as_deref());
        return Err(format!("Rust {} is here, and Cosmic Co-op needs {} or newer: {advice}, then run setup again", build::rust_version_text(version), oldest_rust_text()).into());
    }
    if installed_rust(toolchain).is_none() && !cargo_runs() {
        return Err("Rust's cargo is here, but it does not run: if it came with rustup, run `rustup default stable`, else install Rust from https://rustup.rs; then run setup again".into());
    }
    Ok(())
}

#[cfg(windows)]
fn vs_installer_dir() -> PathBuf {
    let programs = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    programs.join("Microsoft Visual Studio").join("Installer")
}

/// What vswhere says of the newest Visual Studio with `requires` (none: any), as asked.
#[cfg(windows)]
fn vswhere(requires: Option<&str>, property: &str) -> Option<String> {
    let mut vswhere = command(vs_installer_dir().join("vswhere.exe"));
    vswhere.args(["-latest", "-products", "*"]);
    if let Some(component) = requires {
        vswhere.args(["-requires", component]);
    }
    let out = vswhere.args(["-property", property]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Whether Microsoft's C++ build tools (the compiler, the linker and the Windows SDK, which
/// Rust needs on Windows) are installed, as the Visual Studio Installer's vswhere reports.
#[cfg(windows)]
fn msvc_found() -> bool {
    vswhere(Some("Microsoft.VisualStudio.Component.VC.Tools.x86.x64"), "installationPath").is_some()
        || prepared_msvc(&std::env::var_os("PATH").unwrap_or_default(), &std::env::var_os("LIB").unwrap_or_default(),
                         &std::env::var_os("INCLUDE").unwrap_or_default())
}

/// Accept an existing developer environment, including a portable installation.
/// Leave tool selection to the configured build environment. Never execute
/// programs as a probe or take relative search entries as proof of installation.
#[cfg(windows)]
fn prepared_msvc(path: &std::ffi::OsStr, lib: &std::ffi::OsStr, include: &std::ffi::OsStr) -> bool {
    let contains = |paths: &std::ffi::OsStr, file: &str| {
        std::env::split_paths(paths).any(|dir| dir.is_absolute() && dir.join(file).is_file())
    };
    std::env::split_paths(path).any(|dir| {
        dir.is_absolute() && ["cl.exe", "link.exe", "lib.exe"].iter().all(|file| dir.join(file).is_file())
    }) && ["kernel32.lib", "libcmt.lib", "ucrt.lib"].iter().all(|file| contains(lib, file))
       && ["windows.h", "stdio.h"].iter().all(|file| contains(include, file))
}

#[cfg(all(windows, test))]
#[test]
fn portable_tools_require_a_complete_compiler_and_sdk() {
    let dir = std::env::temp_dir().join(format!("sb4-msvc-env-{}", std::process::id()));
    let sdk = dir.join("Windows SDK");
    std::fs::create_dir_all(&sdk).unwrap();
    for file in ["cl.exe", "link.exe", "lib.exe", "libcmt.lib"] {
        std::fs::write(dir.join(file), []).unwrap();
    }
    let paths = std::env::join_paths([&dir, &sdk]).unwrap();
    assert!(!prepared_msvc(&paths, &paths, &paths));
    for file in ["kernel32.lib", "ucrt.lib", "stdio.h", "windows.h"] {
        std::fs::write(sdk.join(file), []).unwrap();
    }
    assert!(prepared_msvc(&paths, &paths, &paths));
    assert!(!prepared_msvc(std::ffi::OsStr::new("."), &paths, &paths));
    assert!(!prepared_msvc(&paths, sdk.as_os_str(), &paths));
    let _ = std::fs::remove_dir_all(dir);
}

/// What to do where setup could not install the C++ tools. (The page this named,
/// visualstudio.microsoft.com/visual-cpp-build-tools, is gone, 404 on 17 December 2026; the
/// installer itself is where it was.)
#[cfg(windows)]
fn cpp_by_hand() -> &'static str {
    "If the Visual Studio Installer is still at work, let it finish and run setup again. Else install Visual Studio Build \
     Tools with \"Desktop development with C++\": download and run Microsoft's installer, \
     https://aka.ms/vs/17/release/vs_BuildTools.exe (also on https://visualstudio.microsoft.com/downloads/ under \"Tools \
     for Visual Studio\"), tick \"Desktop development with C++\" there, then run setup again"
}

/// Microsoft's own installer of the Build Tools (a small program that fetches the rest), which
/// winget runs too.
#[cfg(windows)]
const BUILD_TOOLS_INSTALLER: &str = "https://aka.ms/vs/17/release/vs_BuildTools.exe";

/// What that installer is told: the C++ tools and what Microsoft recommends with them (the
/// Windows SDK), with a small window that shows how far it is, to stay until it is done, and
/// not to restart Windows by itself (which, with a window that asks nothing, it otherwise does
/// where a restart is needed: it ends with 3010 instead).
#[cfg(any(windows, test))]
const BUILD_TOOLS_WORKLOAD: &str = "--wait --passive --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended";

/// The C++ tools as the Build Tools name them (a whole Visual Studio names its own
/// `Microsoft.VisualStudio.Workload.NativeDesktop`).
#[cfg(any(windows, test))]
const BUILD_TOOLS_CPP: &str = "Microsoft.VisualStudio.Workload.VCTools";

/// What Microsoft's installer of the Build Tools is started with: to install them, or, where
/// Build Tools without the C++ tools are at `build_tools`, to add the tools to those.
#[cfg(any(windows, test))]
fn located_installer_args(existing: Option<&str>, local: Option<&Path>) -> Vec<String> {
    let mut args = installer_args(existing);
    if existing.is_none() && let Some(dir) = local {
        args.push("--installPath".to_string());
        args.push(dir.join("BuildTools").to_string_lossy().into_owned());
    }
    args
}

#[test]
fn local_toolset_does_not_relocate_an_existing_installation() {
    let dir = std::env::temp_dir().join("FaceShip Tools");
    let args = located_installer_args(None, Some(&dir));
    assert_eq!(args.last().unwrap(), &dir.join("BuildTools").to_string_lossy());
    assert_eq!(located_installer_args(Some("existing"), Some(&dir)), installer_args(Some("existing")));
    assert_eq!(located_installer_args(None, None), installer_args(None));
}

#[cfg(any(windows, test))]
fn installer_args(build_tools: Option<&str>) -> Vec<String> {
    match build_tools {
        None => BUILD_TOOLS_WORKLOAD.split_whitespace().map(String::from).collect(),
        Some(path) => ["modify", "--installPath", path, "--add", BUILD_TOOLS_CPP, "--includeRecommended", "--passive", "--norestart", "--wait"].map(String::from).to_vec(),
    }
}

/// How one of Microsoft's installers of Visual Studio ended, by the number it ended with, as
/// Microsoft lists them ("Use command-line parameters to install Visual Studio", error codes).
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// Done.
    Done,
    /// Done, and Windows is to be restarted before what was installed is whole (3010; 1641,
    /// where it restarts by itself).
    RestartFirst,
    /// Stopped by the player: Cancel, or its window closed.
    Cancelled,
    /// Not started: the Visual Studio Installer is open, Visual Studio is in use, or another
    /// install is running.
    Busy,
    /// Anything else: it failed.
    Failed,
}

#[cfg(any(windows, test))]
fn ended(code: Option<i32>) -> Ended {
    match code {
        Some(0) => Ended::Done,
        Some(3010 | 1641) => Ended::RestartFirst,
        Some(1602 | 5004 | -1073741510) => Ended::Cancelled,
        Some(1001 | 1003 | 1618 | 8006) => Ended::Busy,
        _ => Ended::Failed,
    }
}

/// The same for winget, by its own numbers (Microsoft's list of them, "winget error --output"):
/// it gives these where the package says what its installer's numbers mean, and else one
/// number for every failure, which is read as a failure that another way may mend.
#[cfg(any(windows, test))]
fn winget_ended(code: Option<i32>) -> Ended {
    match code.map(|code| code as u32) {
        Some(0) => Ended::Done,
        // Restart to finish; a restart begun.
        Some(0x8A15_0109 | 0x8A15_010B) => Ended::RestartFirst,
        Some(0x8A15_010C) => Ended::Cancelled,
        // The application runs; another install is in progress; a file is in use; in use by
        // another application.
        Some(0x8A15_0101 | 0x8A15_0102 | 0x8A15_0103 | 0x8A15_0111) => Ended::Busy,
        _ => Ended::Failed,
    }
}

/// What to say, and stop with, where an installer was cancelled or could not start for another
/// one: neither is mended by starting one more.
#[cfg(any(windows, test))]
fn stopped_by(how: Ended) -> Option<&'static str> {
    match how {
        Ended::Cancelled => Some("the install of Microsoft's C++ tools was cancelled: run setup again to install them"),
        Ended::Busy => Some("Visual Studio or its Installer is open, or another install is running: close them, or let it finish, then run setup again"),
        Ended::Done | Ended::RestartFirst | Ended::Failed => None,
    }
}

#[cfg(windows)]
fn restart_first(restart: bool) -> &'static str {
    if restart { " (Microsoft's installer asks for Windows to be restarted first: restart, then run setup again)" } else { "" }
}

/// Said where the tools are there and Microsoft's installer asked for a restart all the same.
#[cfg(windows)]
const RESTART_NOTE: &str = "Microsoft's installer asks for Windows to be restarted. The build goes on; if it does not find the compiler, restart Windows and run setup again.";

/// The Build Tools by Microsoft's installer itself: downloaded from Microsoft into a new folder
/// of its own, run only if Windows finds Microsoft's signature on it whole, and waited for.
/// With `build_tools`, the Build Tools at that path get the C++ tools added instead. Says
/// whether it asked for Windows to be restarted.
#[cfg(windows)]
fn build_tools_by_installer(build_tools: Option<&str>) -> AnyResult<bool> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("faceship-setup-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&dir).map_err(|e| format!("a folder for Microsoft's installer could not be made ({}): {e}", dir.display()))?;
    let result = (|| -> AnyResult<bool> {
        let file = dir.join("vs_BuildTools.exe");
        println!("Downloading {BUILD_TOOLS_INSTALLER} ...");
        sb4_kits::net::download_capped(BUILD_TOOLS_INSTALLER, &file, 64 << 20)?;
        if !signed_by_microsoft(&file) {
            return Err(format!("Windows did not confirm Microsoft's signature on what {BUILD_TOOLS_INSTALLER} gave, so it was not run. {}", cpp_by_hand()).into());
        }
        println!("Starting Microsoft's installer: Windows asks to let it make changes.");
        let args = located_installer_args(build_tools, local_tools_dir().as_deref());
        let status = match command(&file).args(&args).status() {
            // (Windows starts no program that asks for the administrator's rights in its own
            // file this way, error 740: through the shell, then, which asks for them.)
            Err(e) if e.raw_os_error() == Some(740) => start_as_administrator(&file, &args),
            other => other,
        };
        match status {
            Ok(status) => match ended(status.code()) {
                Ended::Done => Ok(false),
                Ended::RestartFirst => Ok(true),
                how => match stopped_by(how) {
                    Some(why) => Err(why.into()),
                    None => Err(format!("Microsoft's installer stopped ({status}). {}", cpp_by_hand()).into()),
                },
            },
            Err(e) => Err(format!("Microsoft's installer could not start: {e}. {}", cpp_by_hand()).into()),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Whether Windows finds a whole signature of Microsoft's on a program (Authenticode, asked of
/// PowerShell, which every Windows has).
#[cfg(windows)]
fn signed_by_microsoft(file: &Path) -> bool {
    let ask = "$s = Get-AuthenticodeSignature -LiteralPath $env:FACESHIP_SIGNED; \
               if ($s.Status -eq 'Valid' -and $s.SignerCertificate.Subject -match '(^|, )O=Microsoft Corporation(,|$)') { exit 0 }; exit 1";
    command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ask])
        .env("FACESHIP_SIGNED", file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// A program started with the administrator's rights, which Windows asks for, and waited for.
#[cfg(windows)]
fn start_as_administrator(file: &Path, args: &[String]) -> std::io::Result<std::process::ExitStatus> {
    // (No argument of ours has a quote in it; a path may have spaces.)
    let line = args.iter().map(|arg| if arg.contains(' ') { format!("\"{arg}\"") } else { arg.clone() }).collect::<Vec<_>>().join(" ");
    let start = "$p = Start-Process -FilePath $env:FACESHIP_START -ArgumentList $env:FACESHIP_ARGS -Verb RunAs -Wait -PassThru; if ($p) { exit $p.ExitCode }; exit 1";
    command("powershell").args(["-NoProfile", "-NonInteractive", "-Command", start]).env("FACESHIP_START", file).env("FACESHIP_ARGS", line).status()
}

/// The programs of Microsoft's installers of Visual Studio, by their names in small letters.
#[cfg(any(windows, test))]
const INSTALLER_PROGRAMS: [&str; 6] = ["vs_installer.exe", "vs_installershell.exe", "vs_installerservice.exe", "vs_setup_bootstrapper.exe", "vs_buildtools.exe", "setup.exe"];

/// Whether `tasks` (what `tasklist /FO CSV /NH` prints) has one of Microsoft's installers of
/// Visual Studio in it. `own` is this program's own name, which is not one of them whatever it
/// is called (a setup program renamed `setup.exe` would wait for itself).
#[cfg(any(windows, test))]
fn installer_among(tasks: &str, own: Option<&str>) -> bool {
    let own = own.map(str::to_ascii_lowercase);
    tasks.lines().filter_map(|line| line.split('"').nth(1)).map(str::to_ascii_lowercase).any(|name| INSTALLER_PROGRAMS.contains(&name.as_str()) && Some(&name) != own.as_ref())
}

/// Whether one of Microsoft's installers of Visual Studio is running.
#[cfg(windows)]
fn installer_at_work() -> bool {
    let Ok(out) = command("tasklist").args(["/FO", "CSV", "/NH"]).output() else { return false };
    let own = std::env::current_exe().ok().and_then(|exe| exe.file_name().map(|name| name.to_string_lossy().into_owned()));
    installer_among(&String::from_utf8_lossy(&out.stdout), own.as_deref())
}

/// Whether the C++ tools are there once Microsoft's installer is done: looked for now, and
/// while an installer is still at work, for two hours at most.
#[cfg(windows)]
fn cpp_tools_once_installed() -> bool {
    if msvc_found() {
        return true;
    }
    if installer_at_work() {
        println!("Microsoft's installer is still at work: waiting for it to finish.");
    } else {
        // (The half minute that is given to an installer between its parts: said, so that
        // nobody takes it for a standstill.)
        println!("The C++ tools are not there yet: looking again for half a minute, in case Microsoft's installer is still starting.");
    }
    // Said again every minute, with what to do where it is only a window left open: nothing
    // else tells an installer at work from one that is waiting to be closed.
    let mut said = 0;
    found_once_done(&msvc_found, &installer_at_work, std::time::Duration::from_secs(5), std::time::Duration::from_secs(2 * 3600), &mut |waited| {
        let minutes = waited.as_secs() / 60;
        if minutes > said {
            said = minutes;
            println!("Still waiting for Microsoft's installer ({minutes} min). If the Visual Studio Installer's window is only open and installs nothing, close it.");
        }
    })
}

/// `found`, asked every `pause` for as long as an installer is `at_work` (and six times more
/// after it was last seen: it starts its parts one after another), `most` at the longest.
/// `waiting` is told how long it has been, each time an installer is seen at work.
/// (Found while an installer is still at work, the tools are not taken as there at once:
/// Visual Studio lists them some seconds before its installer is quite done, 3 s in the runs
/// of 17 December. It is given six looks more to end, and no longer, since a window of it left
/// open would otherwise hold setup up for nothing.)
#[cfg(any(windows, test))]
fn found_once_done(found: &dyn Fn() -> bool, at_work: &dyn Fn() -> bool, pause: std::time::Duration, most: std::time::Duration, waiting: &mut dyn FnMut(std::time::Duration)) -> bool {
    let began = std::time::Instant::now();
    let mut idle = 0;
    let mut closing = 0;
    loop {
        if found() {
            if closing >= 6 || !at_work() {
                return true;
            }
            closing += 1;
            std::thread::sleep(pause);
            continue;
        }
        if at_work() {
            idle = 0;
            waiting(began.elapsed());
        } else {
            idle += 1;
        }
        if idle > 6 || began.elapsed() >= most {
            return false;
        }
        std::thread::sleep(pause);
    }
}

#[cfg(windows)]
fn plan_build_tools(ask: &Ask) -> AnyResult<Option<Install>> {
    if msvc_found() {
        println!("Microsoft C++ build tools: found.");
        return Ok(None);
    }
    if let Some(folder) = local_tools_dir() {
        say(&format!("New Build Tools will be requested under {}. Microsoft may still install shared components and the SDK on the system drive.", folder.display()));
    }
    let licence = format!("Saying yes accepts Microsoft's licence for them ({MICROSOFT_LICENCE}).");
    // A Visual Studio without its C++ tools: they are added to it, by its own installer.
    if let Some(path) = vswhere(None, "installationPath").filter(|_| local_tools_dir().is_none()) {
        let build_tools = vswhere(None, "productId").is_some_and(|id| id.ends_with("BuildTools"));
        let workload = if build_tools { "Microsoft.VisualStudio.Workload.VCTools" } else { "Microsoft.VisualStudio.Workload.NativeDesktop" };
        say(&format!(
            "Visual Studio is installed ({path}) without its C++ tools, which the game is compiled with. Its installer can add \
             them (\"Desktop development with C++\", a few GB). If it does not, Microsoft's installer of the Build Tools is \
             downloaded and adds them. Windows asks to let it make changes. {licence}"
        ));
        if !ask.install_as_admin("Add them now?") {
            return Err(cpp_by_hand().into());
        }
        return Ok(Some(Install::CppIntoVisualStudio { path, workload }));
    }
    say(&format!(
        "The game is compiled with Microsoft's C++ build tools (Visual Studio Build Tools: the compiler, the linker and the \
         Windows SDK, about 5 GB), free and installed by Windows' own winget, or by Microsoft's installer where winget is \
         not there; Windows asks to let the installer make changes. {licence}"
    ));
    if !ask.install_as_admin("Install them now?") {
        return Err(cpp_by_hand().into());
    }
    Ok(Some(Install::BuildTools))
}

#[cfg(target_os = "linux")]
fn on_path(name: &str) -> Option<PathBuf> {
    build::find_on_path(name, std::env::var_os("PATH").as_deref())
}

/// Linux: what building and playing need, decided from what is found (`linux.rs`) and said
/// before anything is installed. The C toolchain and SDL 3 are downloaded into FaceShip's own
/// folder (no password); the system's packages are offered only for what cannot be had otherwise.
#[cfg(target_os = "linux")]
fn plan_linux(ask: &Ask, needs: &mut Needs) -> AnyResult<()> {
    let facts = crate::linux::gather();
    let mut plan = crate::linux::plan(&facts);
    if plan.notes.is_empty() {
        println!("System: a C compiler, the Vulkan loader and SDL 3 are here.");
    }
    for note in &plan.notes {
        say(note);
    }
    needs.notes = plan.notes.clone();
    if plan.toolchain && !facts.supported_processor {
        return Err("there is no C compiler that works here, and Cosmic Co-op has no toolchain of its own for this processor: install one with your system's packages (docs/BUILDING.md, \"Building on Linux\"), then run setup again".into());
    }
    if plan.toolchain || plan.sdl {
        let what: Vec<String> = [(plan.toolchain, format!("the C toolchain (about {} MB)", crate::toolchain::download_mb())), (plan.sdl, "SDL 3 (under 1 MB)".to_string())]
            .into_iter()
            .filter_map(|(on, text)| on.then_some(text))
            .collect();
        let agreed = ask.install(&format!("Download {} now? No password is asked.", what.join(" and ")));
        if !agreed {
            if plan.toolchain {
                return Err("a C compiler is needed to build: run setup again and agree to download Cosmic Co-op's own, or install one with your system's packages (docs/BUILDING.md, \"Building on Linux\")".into());
            }
            say("The build goes on without SDL 3, and the game does not start until it is installed.");
            plan.sdl = false;
        }
    }
    if let Some(elevate) = plan.elevate.filter(|_| !plan.packages.is_empty()) {
        println!("The system's packages for what is missing come with:");
        for (_, args) in &plan.packages {
            println!("  {}{}", if elevate == crate::linux::Elevate::Root { "" } else { "sudo " }, crate::linux::shell_line(args));
        }
        if ask.install_as_admin("Run those now? (your password is asked for when the work starts)") {
            needs.list.push(Install::Packages { commands: plan.packages.clone(), elevate });
        } else {
            say("The build goes on without them, and the game does not start until they are installed.");
        }
    }
    if plan.toolchain {
        needs.list.push(Install::Toolchain);
    }
    if plan.sdl {
        needs.list.push(Install::Sdl);
    }
    Ok(())
}

/// Whether Apple's command line tools are installed and their compiler works. (`cc` is not
/// asked before `xcode-select -p` says they are there: without them it opens the installer.)
#[cfg(target_os = "macos")]
fn apple_tools_ready() -> bool {
    command("xcode-select").arg("-p").output().is_ok_and(|out| out.status.success()) && crate::toolchain::system_cc_works().is_ok()
}

/// Apple's command line tools: their installer is started (macOS shows it in a window of its
/// own), and this waits for it to finish, then goes on by itself.
#[cfg(target_os = "macos")]
fn install_apple_tools() -> AnyResult<()> {
    say(
        "macOS is opening a window to install Apple's command line tools. In it, press Install, agree to the licence, and wait: it takes a few minutes. \
         Setup goes on by itself once it is done; you do not need to run it again.",
    );
    let _ = command("xcode-select").arg("--install").status();
    let started = std::time::Instant::now();
    let mut told = 0;
    while !apple_tools_ready() {
        // Tools that are there but whose licence nobody agreed to (a full Xcode) do not become
        // ready by waiting: Apple's compiler says so, and only a password can agree to it.
        if command("xcode-select").arg("-p").output().is_ok_and(|out| out.status.success())
            && let Err(why) = crate::toolchain::system_cc_works()
            && why.to_ascii_lowercase().contains("license")
        {
            return Err("Xcode's licence has not been agreed to: run `sudo xcodebuild -license` in Terminal, then run setup again".into());
        }
        let minutes = started.elapsed().as_secs() / 60;
        if minutes >= 90 {
            return Err("Apple's command line tools were not installed within 90 minutes: run `xcode-select --install` in Terminal, finish it, then run setup again".into());
        }
        if minutes >= told + 2 {
            told = minutes;
            println!("Still waiting for Apple's installer ({minutes} minutes): press Install in its window, then Agree. If you closed it, run `xcode-select --install` in Terminal.");
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
    println!("Apple's command line tools: installed.");
    Ok(())
}

/// macOS: Apple's command line tools, and MoltenVK and SDL 3 where Homebrew has none (their
/// makers' releases, into FaceShip's folder: Homebrew is not needed). The Vulkan loader is not:
/// the game loads MoltenVK itself.
#[cfg(target_os = "macos")]
fn plan_mac(ask: &Ask, needs: &mut Needs) -> AnyResult<()> {
    if apple_tools_ready() {
        println!("Apple's command line tools: found.");
    } else {
        say("Apple's command line tools (the compiler and the linker) are needed. Setup starts their installer, which macOS shows in a window of its own: press Install there, agree to the licence, and wait. Setup goes on by itself when it is done.");
        if !ask.install_as_admin("Install them now?") {
            return Err("Apple's command line tools are needed: run `xcode-select --install` in Terminal, then run setup again".into());
        }
        needs.list.push(Install::AppleTools);
    }
    let moltenvk = crate::bundle::homebrew_library("molten-vk", "libMoltenVK.dylib").is_none();
    let sdl = crate::bundle::homebrew_library("sdl3", "libSDL3.dylib").is_none();
    if moltenvk || sdl {
        let what: Vec<&str> = [(moltenvk, "MoltenVK (about 60 MB, from Khronos)"), (sdl, "SDL 3 (about 29 MB, from SDL)")].iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
        say(&format!("{} come from their makers' own releases into Cosmic Co-op's folder: Homebrew is not needed.", what.join(" and ")));
        if !ask.install("Download them now?") {
            if moltenvk {
                return Err("MoltenVK is needed to play: run setup again and agree to download it, or run `brew install molten-vk`".into());
            }
            say("The build goes on without SDL 3: PlayStation and Switch pads then lack their motion, touchpad and vibration.");
        } else {
            needs.list.push(Install::MacLibs { moltenvk, sdl });
        }
    } else {
        println!("MoltenVK and SDL 3: found (Homebrew's).");
    }
    Ok(())
}

/// What the game cannot start without that is still missing, said as what to do; `None` when
/// nothing is.
pub(crate) fn missing_to_play(root: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let beside = root.join("game").join("target").join("release").join("libSDL3.so.0");
        if !crate::libs::system_sdl_version().is_some_and(|version| version >= crate::libs::SDL_OLDEST) && !beside.exists() {
            return Some("the game needs SDL 3.2 or newer, which this system does not have and which could not be downloaded. Run setup again with a network connection, or install your system's SDL 3 package (docs/BUILDING.md, \"Building on Linux\"), then start the launcher.".into());
        }
        if !crate::libs::system_has("libvulkan.so.1") {
            return Some("the Vulkan loader (libvulkan.so.1) is not installed. Install it with your system's packages (Ubuntu: libvulkan1; Fedora: vulkan-loader; Arch: vulkan-icd-loader), then start the launcher.".into());
        }
    }
    #[cfg(target_os = "macos")]
    if crate::bundle::homebrew_library("molten-vk", "libMoltenVK.dylib").is_none() && !root.join("sdl").join("libMoltenVK.dylib").is_file() {
        return Some("MoltenVK was not found: run setup again with a network connection, or `brew install molten-vk`, then start the app.".into());
    }
    let _ = root;
    None
}

// ---------------------------------------------------------------------------------------------
// The source
// ---------------------------------------------------------------------------------------------

/// Whether `rel` stays inside the folder it is joined to.
fn inside(rel: &Path) -> bool {
    rel.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Whether a folder on the way from `root` to `path` is a link (a symlink or a junction), which a
/// removal would follow out of FaceShip's folder.
fn through_link(root: &Path, path: &Path) -> bool {
    path.ancestors().skip(1).take_while(|dir| *dir != root).any(|dir| std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()))
        || std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// The key a name is compared by where the drive tells no capitals apart (Windows, macOS): a file
/// renamed only in its capitals is the same file there, not one to remove.
fn same_name(name: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) { name.to_lowercase() } else { name.to_string() }
}

/// Removes `dir` if nothing but a file manager's litter is left in it.
fn remove_if_empty(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    let names: Vec<_> = entries.flatten().map(|entry| entry.file_name()).collect();
    if !names.iter().all(|name| LITTER.iter().any(|litter| name.as_os_str() == *litter)) {
        return false;
    }
    for name in &names {
        let _ = std::fs::remove_file(dir.join(name));
    }
    std::fs::remove_dir(dir).is_ok()
}

/// Writes the source this program carries into `root`: files that are the same already are left
/// as they are (so that cargo does not build them again), and the files the last setup wrote that
/// this release no longer has are removed, with folders that are left empty. The list of what it
/// writes goes first (with the old one's), so that an unpacking stopped half way leaves a folder
/// the next setup knows as its own.
fn unpack_source(root: &Path) -> AnyResult<()> {
    let Some(source) = SOURCE else { return Ok(()) };
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(source))?;
    std::fs::create_dir_all(root)?;
    let manifest = root.join(MANIFEST);
    let old: BTreeSet<String> = std::fs::read_to_string(&manifest).map(|text| text.lines().map(str::to_string).collect()).unwrap_or_default();
    let mut new = BTreeSet::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        if let Some(rel) = entry.enclosed_name().filter(|rel| !entry.is_dir() && is_installed_here(rel)) {
            new.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    let write_list = |names: &BTreeSet<String>| -> std::io::Result<()> {
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        std::fs::write(&manifest, list.join("\n") + "\n")
    };
    write_list(&old.union(&new).cloned().collect())?;
    let (mut written, mut same) = (0, 0);
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel) = entry.enclosed_name().filter(|rel| is_installed_here(rel)) else { continue };
        let path = root.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut data)?;
        if std::fs::read(&path).is_ok_and(|have| have == data) {
            same += 1;
        } else {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, &data).map_err(|e| sb4_kits::net::file_error(&path, &e))?;
            written += 1;
        }
    }
    let kept: BTreeSet<String> = new.iter().map(|name| same_name(name)).collect();
    let mut removed = 0;
    for gone in old.difference(&new) {
        let rel = Path::new(gone);
        if !inside(rel) || kept.contains(&same_name(gone)) {
            continue;
        }
        let path = root.join(rel);
        if through_link(root, &path) {
            continue;
        }
        if path.is_file() && std::fs::remove_file(&path).is_ok() {
            removed += 1;
            // Folders left empty: an empty crate folder would stop the workspace from loading.
            for dir in path.ancestors().skip(1).take_while(|dir| *dir != root) {
                if !remove_if_empty(dir) {
                    break;
                }
            }
        }
    }
    write_list(&new)?;
    println!("Written: {written} files ({same} were the same already{}).", if removed > 0 { format!(", {removed} old ones removed") } else { String::new() });
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// At the end
// ---------------------------------------------------------------------------------------------

/// The script that makes the shortcuts, over the folders `SHORTCUT_FOLDERS` names.
#[cfg(windows)]
const SHORTCUT_SCRIPT: &str = "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; \
    $shell = New-Object -ComObject WScript.Shell; \
    $gone = { param($t) if (-not $t -or (Split-Path -Leaf $t) -ne 'sb4-launcher.exe') { return $false }; \
    try { $r = [System.IO.Path]::GetPathRoot($t) } catch { return $false }; \
    [bool]$r -and (Test-Path -LiteralPath $r) -and -not (Test-Path -LiteralPath $t) }; \
    foreach ($dir in @([Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop'))) { \
    $path = Join-Path $dir ($env:SB4_NAME + '.lnk'); \
    if (Test-Path -LiteralPath $path) { $t = $shell.CreateShortcut($path).TargetPath; \
    if (($t -ne $env:SB4_LAUNCHER) -and -not (& $gone $t)) { Write-Output \"kept $path\"; continue } \
    Remove-Item -LiteralPath $path -Force } \
    $link = $shell.CreateShortcut($path); \
    $link.TargetPath = $env:SB4_LAUNCHER; $link.WorkingDirectory = $env:SB4_ROOT; \
    $link.IconLocation = $env:SB4_LAUNCHER + ',0'; $link.Description = 'Cosmic Co-op Launcher'; $link.Save(); \
    Write-Output \"made $path\" }";
/// The part of the script a test swaps for folders of its own, so that no desktop is touched.
#[cfg(all(windows, test))]
const SHORTCUT_FOLDERS: &str = "@([Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop'))";

/// `path` with each folder's long name, as Windows gives a shortcut's target back: a path with
/// a short name in it (`C:\Users\RUNNER~1\...`, as a temporary folder can be) never matched the
/// target of a shortcut made to it, and the old shortcut was never let go of. As it is where it
/// cannot be read.
#[cfg(windows)]
fn long_path(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(full) => {
            let text = full.to_string_lossy();
            match (text.strip_prefix(r"\\?\UNC\"), text.strip_prefix(r"\\?\")) {
                (Some(unc), _) => PathBuf::from(format!(r"\\{unc}")),
                (None, Some(local)) => PathBuf::from(local),
                (None, None) => full,
            }
        }
        Err(_) => path.to_path_buf(),
    }
}

/// FaceShip's launcher on the desktop and in the Start menu, as shortcuts made by Windows' own
/// scripting (the paths go in as variables, so that no name needs quoting).
#[cfg(windows)]
fn add_shortcuts(root: &Path) {
    let launcher = root.join("target").join("release").join("sb4-launcher.exe");
    if !launcher.is_file() {
        return;
    }
    let launcher = long_path(&launcher);
    // A shortcut of this name that starts another copy (one put there by hand, say) is left as it
    // is. One to a launcher that is gone (on a drive that is there: one on a drive unplugged stays)
    // gives way, and this copy's own is made anew, so that its file has the name's own capitals.
    // The desktop is then told of each (see `tell_the_shell`).
    let output = command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SHORTCUT_SCRIPT])
        .env("SB4_LAUNCHER", &launcher)
        .env("SB4_ROOT", root)
        .env("SB4_NAME", NAME)
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let mut changed = Vec::new();
            // (Written in UTF-8, which the script asks for: a folder's name can have any letters.)
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let line = line.trim_start_matches('\u{feff}');
                if let Some(path) = line.strip_prefix("made ") {
                    println!("Shortcut: {path}");
                    changed.push((true, PathBuf::from(path)));
                } else if let Some(path) = line.strip_prefix("removed ") {
                    println!("Old shortcut removed: {path}");
                    changed.push((false, PathBuf::from(path)));
                } else if let Some(path) = line.strip_prefix("kept ") {
                    println!("note: {path} starts another copy of Cosmic Co-op, so it was left as it is");
                }
            }
            tell_the_shell(&changed);
        }
        _ => println!("note: the shortcuts could not be made; start the launcher from {}", launcher.display()),
    }
}

/// Tells Windows' shell of the shortcuts made (true) and removed (false), and of their folders:
/// the desktop did not always see a file deleted by another program, and kept showing the old
/// shortcut beside the new one; that icon, its file gone, could not be deleted ("Item Not
/// Found", issue of 1.1.2's setup run over a copy of 1.0.0).
#[cfg(windows)]
fn tell_the_shell(changed: &[(bool, PathBuf)]) {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHChangeNotify(event: i32, flags: u32, item1: *const std::ffi::c_void, item2: *const std::ffi::c_void);
    }
    const CREATE: i32 = 0x2;
    const DELETE: i32 = 0x4;
    const UPDATE_DIR: i32 = 0x1000;
    const PATH: u32 = 0x5;
    const FLUSH: u32 = 0x1000;
    let wide = |path: &Path| path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let mut folders: Vec<&Path> = Vec::new();
    for (made, path) in changed {
        let name = wide(path);
        // SAFETY: a path, ended by a nul, that lives through the call.
        unsafe { SHChangeNotify(if *made { CREATE } else { DELETE }, PATH, name.as_ptr().cast(), std::ptr::null()) };
        if let Some(folder) = path.parent().filter(|f| !folders.contains(f)) {
            folders.push(folder);
        }
    }
    for folder in folders {
        let name = wide(folder);
        // SAFETY: as above; FLUSH waits until the shell has had it.
        unsafe { SHChangeNotify(UPDATE_DIR, PATH | FLUSH, name.as_ptr().cast(), std::ptr::null()) };
    }
}

#[cfg(not(windows))]
fn add_shortcuts(_root: &Path) {}

/// Starts the launcher on its own, so that it stays when this program's window closes.
pub(crate) fn start_launcher(launcher: &Path, root: &Path) -> std::io::Result<()> {
    // An app is started as the Finder starts one.
    let mut command = if launcher.extension().is_some_and(|e| e == "app") {
        let mut open = Command::new("open");
        open.arg(launcher);
        open
    } else {
        Command::new(launcher)
    };
    command.current_dir(root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        command.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    command.spawn().map(drop)
}

/// macOS, where the app was started with no terminal (a double-click) and its window could not
/// open: opens the program again in Terminal, so that it can ask its questions there. The copy
/// it opens has a terminal, so it never opens another.
#[cfg(target_os = "macos")]
pub fn reopen_in_terminal() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    Command::new("open").args(["-a", "Terminal"]).arg(&exe).status().is_ok_and(|status| status.success())
}

/// Where a Linux desktop started this program with no terminal (a double-click in a file
/// manager): opens it again in one, so that it can ask its questions. False when none is found.
/// The copy it opens has a terminal, so it never opens another. (The AppImage, where this runs
/// from one: what is inside it goes when this program ends, as it does once the terminal is open.)
#[cfg(target_os = "linux")]
pub fn reopen_in_terminal() -> bool {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return false;
    }
    let Some(exe) = own_file() else { return false };
    let terminals: [(&str, &[&str]); 9] = [
        ("x-terminal-emulator", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("kgx", &["--"]),
        ("konsole", &["-e"]),
        ("xfce4-terminal", &["-x"]),
        ("alacritty", &["-e"]),
        ("kitty", &[]),
        ("foot", &[]),
        ("xterm", &["-e"]),
    ];
    terminals.iter().any(|(terminal, args)| on_path(terminal).is_some() && Command::new(terminal).args(*args).arg(&exe).spawn().is_ok())
}

#[cfg(test)]
mod tests {
    /// A run that was agreed to beforehand installs what it can by itself; what the system's
    /// administrator has to allow it leaves, where the launcher that started it said so.
    #[test]
    fn an_update_the_launcher_runs_installs_nothing_the_administrator_has_to_allow() {
        let by_the_window = super::Ask { can: false, agreed: true, admin: true };
        assert!(by_the_window.install("Update Rust now?") && by_the_window.install_as_admin("Run those now?"));
        let by_the_launcher = super::Ask { can: false, agreed: true, admin: false };
        assert!(by_the_launcher.install("Update Rust now?") && !by_the_launcher.install_as_admin("Run those now?"));
        // Nobody there and nothing agreed to: nothing is installed either way.
        let nobody = super::Ask { can: false, agreed: false, admin: true };
        assert!(!nobody.install("Update Rust now?") && !nobody.install_as_admin("Run those now?"));
    }

    /// Linux's setup program is an AppImage: the program runs from the folder its runtime made
    /// (`APPDIR`), and the player sees the AppImage (`APPIMAGE`).
    #[test]
    fn an_appimage_is_seen_as_the_program() {
        use std::path::Path;
        let dir = std::env::temp_dir().join(format!("sb4-appimage-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("Cosmic-Co-op-Setup-v1.1.3-linux-x86_64.AppImage");
        std::fs::write(&image, b"").unwrap();
        // (Where the runtime mounts it, as /tmp/.mount_FaceShAbCdEf: the folder need not be there.)
        let mounted = &dir.join(".mount_FaceShAbCdEf");
        let inside = mounted.join("usr").join("bin").join("faceship-setup");
        let of = |exe: &Path, image: Option<&Path>, appdir: Option<&Path>| super::appimage_of(exe, image.map(|p| p.as_os_str().to_owned()), appdir.map(|p| p.as_os_str().to_owned()));
        assert_eq!(of(&inside, Some(&image), Some(mounted)), Some(image.clone()));
        // Not for a program elsewhere that was started with them set, nor when either is missing,
        // nor when the AppImage named is not a file, nor for paths not whole.
        assert_eq!(of(&dir.join("FaceShip").join("sb4-launcher"), Some(&image), Some(mounted)), None);
        assert_eq!(of(&inside, None, Some(mounted)), None);
        assert_eq!(of(&inside, Some(&image), None), None);
        assert_eq!(of(&inside, Some(&dir.join("gone.AppImage")), Some(mounted)), None);
        assert_eq!(of(&inside, Some(Path::new("relative.AppImage")), Some(mounted)), None);
        assert_eq!(of(Path::new("usr/bin/faceship-setup"), Some(&image), Some(Path::new("usr"))), None);
        // The runtime's folder given through a link, the program's path resolved.
        #[cfg(unix)]
        {
            let real = dir.join("real");
            let bin = real.join(".mount_FaceShAbCdEf").join("usr").join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("faceship-setup"), b"").unwrap();
            let link = dir.join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let exe = std::fs::canonicalize(bin.join("faceship-setup")).unwrap();
            assert_eq!(of(&exe, Some(&image), Some(&link.join(".mount_FaceShAbCdEf"))), Some(image.clone()));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The setup program of macOS is an app: "beside the program" is beside the app, where a
    /// player would put their disc image, not inside it.
    #[test]
    fn beside_the_program_is_beside_the_app_it_is_in() {
        use std::path::{Path, PathBuf};
        let folder = |exe: &str| super::folder_of_program(Path::new(exe));
        assert_eq!(folder("/Users/a/Downloads/Cosmic Co-op Setup.app/Contents/MacOS/faceship-setup"), Some(PathBuf::from("/Users/a/Downloads")));
        assert_eq!(folder("/home/a/Downloads/Cosmic-Co-op-Setup-v1.0.1-linux-x86_64"), Some(PathBuf::from("/home/a/Downloads")));
        // A folder that only looks like an app's, and a program one level too deep or too high.
        assert_eq!(folder("/Users/a/Contents/MacOS/sb4"), Some(PathBuf::from("/Users/a/Contents/MacOS")));
        assert_eq!(folder("/Users/a/X.app/Contents/MacOS/bin/sb4"), Some(PathBuf::from("/Users/a/X.app/Contents/MacOS/bin")));
        assert_eq!(folder("/Users/a/X.app/Contents/sb4"), Some(PathBuf::from("/Users/a/X.app/Contents")));
        // An app at the top of a drive has no folder above it to look in but the top itself.
        assert_eq!(folder("/X.app/Contents/MacOS/sb4"), Some(PathBuf::from("/")));
    }

    /// Microsoft's installer is waited for: the tools are looked for while it is at work, and a
    /// little longer, and no longer than the most.
    #[test]
    fn the_cpp_tools_are_looked_for_until_microsofts_installer_is_done() {
        use std::cell::Cell;
        use std::time::Duration;
        let none = Duration::ZERO;
        let long = Duration::from_secs(3600);
        // There already: not asked twice.
        let asked = Cell::new(0);
        let quiet = &mut |_: Duration| {};
        assert!(super::found_once_done(&|| { asked.set(asked.get() + 1); true }, &|| false, none, long, quiet));
        assert_eq!(asked.get(), 1);
        // The installer works for twenty looks, and the tools are there after it: found.
        let looks = Cell::new(0);
        let mut told = 0;
        assert!(super::found_once_done(&|| looks.get() > 20, &|| { looks.set(looks.get() + 1); looks.get() <= 20 }, none, long, &mut |_| told += 1));
        assert_eq!(told, 20, "told of the wait each time the installer was seen at work");
        // It came back at once and went on under another name for three looks: still found.
        let looks = Cell::new(0);
        assert!(super::found_once_done(&|| { looks.set(looks.get() + 1); looks.get() > 3 }, &|| false, none, long, quiet));
        // Nothing at work and nothing there: given up after a few looks, not waited out.
        let looks = Cell::new(0);
        assert!(!super::found_once_done(&|| { looks.set(looks.get() + 1); false }, &|| false, none, long, quiet));
        assert_eq!(looks.get(), 7);
        // An installer that never ends: no longer than the most.
        assert!(!super::found_once_done(&|| false, &|| true, Duration::from_millis(1), Duration::from_millis(20), quiet));
        // The tools are listed while the installer is still closing: it is let end first (three
        // looks here), and one that does not end is given six looks and no more.
        let looks = Cell::new(0);
        assert!(super::found_once_done(&|| true, &|| { looks.set(looks.get() + 1); looks.get() <= 3 }, none, long, quiet));
        assert_eq!(looks.get(), 4);
        let looks = Cell::new(0);
        assert!(super::found_once_done(&|| true, &|| { looks.set(looks.get() + 1); true }, none, long, quiet));
        assert_eq!(looks.get(), 6);
    }

    /// Microsoft's installer is told to install the Build Tools with the C++ tools, or to add
    /// them to Build Tools that are there, and to stay until it is done either way.
    #[test]
    fn microsofts_installer_installs_the_cpp_tools_or_adds_them_to_the_build_tools_there() {
        let install = super::installer_args(None);
        assert_eq!(install, ["--wait", "--passive", "--norestart", "--add", "Microsoft.VisualStudio.Workload.VCTools", "--includeRecommended"]);
        let path = r"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools";
        let add = super::installer_args(Some(path));
        assert_eq!(add[..3], ["modify", "--installPath", path]);
        assert!(add.windows(2).any(|pair| pair == ["--add", super::BUILD_TOOLS_CPP]));
        assert!(add.iter().any(|arg| arg == "--wait") && add.iter().any(|arg| arg == "--passive"));
        assert!(super::BUILD_TOOLS_WORKLOAD.contains(super::BUILD_TOOLS_CPP));
        // With a window that asks nothing, the installer restarts Windows by itself unless told not to.
        assert!(install.iter().any(|arg| arg == "--norestart") && add.iter().any(|arg| arg == "--norestart"));
    }

    /// How Microsoft's installer ended decides what comes next: a restart is said, a cancel and
    /// an installer that is open already stop setup with those words, anything else is a failure
    /// that another way may mend.
    #[test]
    fn what_microsofts_installer_ended_with_is_read_as_microsoft_lists_it() {
        use super::{Ended, ended, stopped_by};
        assert_eq!(ended(Some(0)), Ended::Done);
        assert_eq!((ended(Some(3010)), ended(Some(1641))), (Ended::RestartFirst, Ended::RestartFirst));
        for cancelled in [1602, 5004, -1073741510] {
            assert_eq!(ended(Some(cancelled)), Ended::Cancelled);
        }
        for busy in [1001, 1003, 1618, 8006] {
            assert_eq!(ended(Some(busy)), Ended::Busy);
        }
        assert_eq!((ended(Some(1)), ended(Some(5003)), ended(None)), (Ended::Failed, Ended::Failed, Ended::Failed));
        assert!(stopped_by(Ended::Cancelled).unwrap().contains("cancelled"));
        assert!(stopped_by(Ended::Busy).unwrap().contains("Visual Studio or its Installer is open"));
        assert!(stopped_by(Ended::Done).is_none() && stopped_by(Ended::RestartFirst).is_none() && stopped_by(Ended::Failed).is_none());
        // winget's own numbers, as a process gives them (signed): a cancel, another install in
        // progress, a restart to finish; its one number for every other failure is a failure.
        use super::winget_ended;
        assert_eq!(winget_ended(Some(0)), Ended::Done);
        assert_eq!(winget_ended(Some(-1978334964)), Ended::Cancelled);
        assert_eq!((winget_ended(Some(-1978334974)), winget_ended(Some(-1978334975))), (Ended::Busy, Ended::Busy));
        assert_eq!((winget_ended(Some(-1978334967)), winget_ended(Some(-1978334965))), (Ended::RestartFirst, Ended::RestartFirst));
        assert_eq!((winget_ended(Some(-1978335226)), winget_ended(Some(1)), winget_ended(None)), (Ended::Failed, Ended::Failed, Ended::Failed));
    }

    /// Microsoft's installers are known by their names in the list of running programs, and
    /// this program is not one of them even when it was renamed to one of those names.
    #[test]
    fn microsofts_installers_are_found_among_the_running_programs_and_this_one_is_not_one() {
        let idle = "\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\r\n\"explorer.exe\",\"4120\",\"Console\",\"1\",\"180,112 K\"\r\n";
        assert!(!super::installer_among(idle, None));
        assert!(!super::installer_among("", None));
        let working = format!("{idle}\"setup.exe\",\"9912\",\"Console\",\"1\",\"95,004 K\"\r\n");
        assert!(super::installer_among(&working, None));
        assert!(super::installer_among(&working, Some("Cosmic-Co-op-Setup-v1.0.1-windows-x64.exe")));
        // Renamed to setup.exe, this program is what was seen: not an installer of Microsoft's.
        assert!(!super::installer_among(&working, Some("Setup.exe")));
        // The one that fetches the rest, as it is named when it is downloaded.
        assert!(super::installer_among(&format!("{idle}\"vs_BuildTools.exe\",\"77\",\"Console\",\"1\",\"9 K\"\r\n"), Some("setup.exe")));
        // A name that only holds one of them is another program.
        assert!(!super::installer_among("\"mysetup.exe\",\"5\",\"Console\",\"1\",\"9 K\"\r\n", None));
    }

    /// The page setup used to send people to is gone: what it says now is where the installer is.
    #[cfg(windows)]
    #[test]
    fn what_to_do_by_hand_names_an_address_that_is_there() {
        let text = super::cpp_by_hand();
        assert!(!text.contains("visual-cpp-build-tools"));
        assert!(text.contains(super::BUILD_TOOLS_INSTALLER) && super::BUILD_TOOLS_INSTALLER.starts_with("https://"));
        assert!(super::BUILD_TOOLS_WORKLOAD.split_whitespace().any(|word| word == "Microsoft.VisualStudio.Workload.VCTools"));
        assert!(super::BUILD_TOOLS_WORKLOAD.split_whitespace().any(|word| word == "--wait"));
    }

    use super::*;

    #[test]
    fn the_question_of_which_copy_takes_a_number_enter_nobody_and_zero() {
        let named = |n: usize| format!("copy {n}");
        let asked = |answers: &[&str], count: usize, default: usize| {
            let mut left = answers.iter().map(|a| a.to_string());
            let mut questions = 0;
            let chosen = which_copy(&mut |_| { questions += 1; left.next() }, count, default, &named);
            (chosen, questions)
        };
        assert_eq!(asked(&["2"], 4, 0), (Some(1), 1));
        assert_eq!(asked(&["4"], 4, 0), (Some(3), 1));
        assert_eq!(asked(&[""], 4, 2), (Some(2), 1), "Enter takes the one offered");
        assert_eq!(asked(&["0"], 4, 0), (None, 1), "0 is for another copy");
        assert_eq!(asked(&[], 4, 1), (Some(1), 1), "the end of the input takes the one offered");
        assert_eq!(asked(&["rubbish", "5", "-1", "1.5", "3"], 4, 0), (Some(2), 5), "what is not a number from 0 to 4 asks again");
        assert_eq!(asked(&["x"], 3, 2), (Some(2), 2), "the end of the input after rubbish takes the one offered");
    }

    #[test]
    fn dragged_paths_lose_their_quotes_and_escapes() {
        assert_eq!(unquote("  \"C:\\Games\\My Disc.wbfs\" "), "C:\\Games\\My Disc.wbfs");
        assert_eq!(unquote("& 'C:\\Games\\My Disc.rvz'"), "C:\\Games\\My Disc.rvz");
        assert_eq!(unquote("'/home/a/My Disc.iso'"), "/home/a/My Disc.iso");
        if cfg!(windows) {
            assert_eq!(unquote("C:\\Games\\disc.iso"), "C:\\Games\\disc.iso");
        } else {
            assert_eq!(unquote("/Users/a/My\\ Disc\\ \\(USA\\).rvz "), "/Users/a/My Disc (USA).rvz");
        }
    }

    #[test]
    fn a_sha256_file_gives_its_first_word() {
        let hash = "a".repeat(64);
        assert_eq!(sha256_in(&format!("{hash} *rustup-init.exe\n")), Some(hash.clone()));
        assert_eq!(sha256_in(&format!("{}  ./rustup-init", hash.to_ascii_uppercase())), Some(hash));
        assert_eq!(sha256_in("<html>Not Found</html>"), None);
        assert_eq!(sha256_in(""), None);
    }

    #[test]
    fn every_system_built_for_has_a_rust_installer() {
        assert!(rustup_target().is_some());
    }

    #[test]
    fn removed_files_stay_inside_the_folder() {
        assert!(inside(Path::new("crates/old/src/lib.rs")));
        assert!(!inside(Path::new("../outside.txt")));
        assert!(!inside(Path::new("/etc/passwd")));
        assert!(!inside(Path::new("crates/../../x")));
    }

    #[test]
    fn a_folder_with_litter_only_is_removed() {
        let dir = std::env::temp_dir().join(format!("sb4-setup-litter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".DS_Store"), b"x").unwrap();
        std::fs::write(dir.join("Thumbs.db"), b"x").unwrap();
        assert!(remove_if_empty(&dir) && !dir.exists());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), b"mine").unwrap();
        assert!(!remove_if_empty(&dir) && dir.join("notes.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_setup_stopped_in_after_its_downloads_is_used_again_where_it_is() {
        let parent = std::env::temp_dir().join(format!("sb4-setup-rerun-{}", std::process::id()));
        let dir = parent.join("Cosmic Co-op [SD 1] (copy)");
        for left in ["toolchain", "sdl", ".cargo"] {
            std::fs::create_dir_all(dir.join(left)).unwrap();
        }
        std::fs::write(dir.join(LOG), b"the last run").unwrap();
        assert_eq!(resolve_folder(&dir).unwrap(), (dir.clone(), true), "the downloads are not other things");
        // A folder with something of the player's in it still gets a folder of its own.
        std::fs::write(dir.join("notes.txt"), b"mine").unwrap();
        assert_eq!(resolve_folder(&dir).unwrap().0, dir.join(NAME));
        assert_ne!(NAME, "FaceShip");
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn a_new_copy_keeps_its_files_in_a_folder_of_their_own() {
        let home = std::env::temp_dir().join(format!("sb4-setup-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let chosen = home.join(NAME);
        let files = chosen.join(FILES_DIR);
        assert_eq!(folder_for_files(&chosen).unwrap(), (files.clone(), true));
        // The window hands the folder it settled on to the setup it starts, which takes it as it is.
        assert_eq!(resolve_folder(&files).unwrap(), (files.clone(), true));
        // Stopped before it unpacked anything, and once it is there with the game beside it.
        std::fs::create_dir_all(files.join("toolchain")).unwrap();
        assert_eq!(folder_for_files(&chosen).unwrap(), (files.clone(), true));
        std::fs::write(files.join(MANIFEST), "Cargo.toml\n").unwrap();
        std::fs::write(chosen.join("the game"), b"").unwrap();
        std::fs::write(home.join("notes.txt"), b"mine").unwrap();
        for dir in [&home, &chosen, &files] {
            assert_eq!(folder_for_files(dir).unwrap(), (files.clone(), true), "{}", dir.display());
        }
        assert_eq!(suggested_in(None, Some(files.clone()), &home), chosen);
        assert_eq!(suggested_in(Some(chosen.clone()), None, &home), chosen);
        assert_eq!(main_folder(&files), chosen);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_copy_made_before_keeps_its_files_where_they_are() {
        let (home, install) = old_install("kept");
        assert_eq!(folder_for_files(&install).unwrap(), (install.clone(), true));
        assert_eq!(main_folder(&install), install);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn an_install_leaves_out_what_only_other_systems_and_developers_use() {
        for left in ["android/app/build.gradle.kts", ".github/workflows/ci.yml", "tools/linux-test/check.sh", "PLAN.md"] {
            assert!(!is_installed_here(Path::new(left)), "{left}");
        }
        for kept in ["game/android/Cargo.toml", "tools/hd-pack/Cargo.toml", "tools/sb4/Cargo.toml", "Cargo.toml", "LICENSE"] {
            assert!(is_installed_here(Path::new(kept)), "{kept}");
        }
        assert_eq!(is_installed_here(Path::new("sb4.sh")), cfg!(target_os = "linux"));
    }

    /// A copy made before, in a home folder of its own.
    fn old_install(name: &str) -> (PathBuf, PathBuf) {
        let home = std::env::temp_dir().join(format!("sb4-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let install = home.join(NAME);
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join(MANIFEST), "Cargo.toml\ncrates/old/src/lib.rs\n").unwrap();
        (home, install)
    }

    #[test]
    fn a_copy_made_before_is_the_folder_offered_for_the_update_and_faceships_is_not() {
        let (home, install) = old_install("offered");
        // Where it is remembered, and where it is not (the home folder's), and with
        // another remembered folder that is no copy of FaceShip at all.
        assert_eq!(suggested_in(None, Some(install.clone()), &home), install);
        assert_eq!(suggested_in(None, None, &home), install);
        assert_eq!(suggested_in(None, Some(home.join("gone")), &home), install);
        // Run from inside it: that one.
        assert_eq!(suggested_in(Some(install.clone()), None, &home), install);
        // FaceShip's own folder is left alone.
        let elsewhere = home.join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("FaceShip")).unwrap();
        std::fs::write(elsewhere.join("FaceShip").join(MANIFEST), "Cargo.toml\n").unwrap();
        assert_eq!(suggested_in(None, None, &elsewhere), elsewhere.join(NAME));
        // A folder the player points at that holds the old copy among other things gives the old copy.
        std::fs::write(home.join("notes.txt"), b"mine").unwrap();
        assert_eq!(resolve_folder(&home).unwrap(), (install.clone(), true));
        // And the old copy itself is taken as it is.
        assert_eq!(resolve_folder(&install).unwrap(), (install, true));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn this_copys_shortcut_is_made_anew_and_another_copys_is_not() {
        let (home, install) = old_install("shortcuts");
        let (start, desktop) = (home.join("start"), home.join("desktop"));
        std::fs::create_dir_all(&start).unwrap();
        std::fs::create_dir_all(&desktop).unwrap();
        let launcher = install.join("target").join("release").join("sb4-launcher.exe");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::write(&launcher, b"MZ").unwrap();
        // (As `add_shortcuts` names it: the temporary folder may have short names in its path.)
        let launcher = long_path(&launcher);
        let other = home.join("other.exe");
        std::fs::write(&other, b"MZ").unwrap();
        let shortcut = |path: &Path, target: &Path| {
            let script = "$l = (New-Object -ComObject WScript.Shell).CreateShortcut($env:T_LINK); $l.TargetPath = $env:T_TARGET; $l.Save()";
            let status = command("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script]).env("T_LINK", path).env("T_TARGET", target).status().unwrap();
            assert!(status.success());
        };
        // The Start menu has a shortcut to this copy in other capitals; the desktop has one to another copy.
        shortcut(&start.join("cosmic co-op.lnk"), &launcher);
        shortcut(&desktop.join("Cosmic Co-op.lnk"), &other);
        // A third folder has one to a copy deleted since. (Its name has letters past ASCII, which
        // the paths said back keep.)
        let deleted = home.join("deleted").join("target").join("release").join("sb4-launcher.exe");
        let third = home.join("third J\u{fc}rgen");
        std::fs::create_dir_all(&third).unwrap();
        shortcut(&third.join("Cosmic Co-op.lnk"), &deleted);
        // A fourth has one to a copy on a drive that is not there (unplugged): it stays.
        let missing = (b'D'..=b'Z').rev().map(char::from).find(|d| !Path::new(&format!("{d}:\\")).exists()).expect("a drive letter not in use");
        let unplugged = PathBuf::from(format!("{missing}:\\Cosmic Co-op\\target\\release\\sb4-launcher.exe"));
        let away = home.join("away");
        std::fs::create_dir_all(&away).unwrap();
        shortcut(&away.join("Cosmic Co-op.lnk"), &unplugged);
        let script = SHORTCUT_SCRIPT.replace(SHORTCUT_FOLDERS, "@($env:T_START, $env:T_DESKTOP, $env:T_THIRD, $env:T_AWAY)");
        let out = command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env("SB4_LAUNCHER", &launcher)
            .env("SB4_ROOT", &install)
            .env("SB4_NAME", NAME)
            .env("T_START", &start)
            .env("T_DESKTOP", &desktop)
            .env("T_THIRD", &third)
            .env("T_AWAY", &away)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
        assert!(start.join("Cosmic Co-op.lnk").exists() && said.contains("made"), "{said}");
        // This copy's shortcut has the name as it is written today, letter for letter, and is the only one there.
        let names: Vec<String> = std::fs::read_dir(&start).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["Cosmic Co-op.lnk"], "{said}");
        assert!(said.contains("kept") && desktop.join("Cosmic Co-op.lnk").exists(), "the one to another copy stays: {said}");
        assert!(said.contains(&format!("made {}", third.join("Cosmic Co-op.lnk").display())), "one to a deleted copy gives way: {said}");
        assert!(said.contains(&format!("kept {}", away.join("Cosmic Co-op.lnk").display())), "a copy on a drive unplugged is not gone: {said}");
        assert!(!said.starts_with('\u{feff}'), "{said}");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn microsofts_tools_count_where_faceship_goes_on_the_systems_drive() {
        let system = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from).and_then(|dir| drive_of(&dir)).expect("Windows has a Program Files folder on a drive");
        let on_it = PathBuf::from(format!("{}:\\Users\\Someone\\Cosmic Co-op", system as char));
        assert_eq!(build_tools_gb(&on_it), BUILD_TOOLS_GB);
        assert_eq!(build_tools_gb(Path::new(&format!("{}:\\", (system as char).to_ascii_lowercase()))), BUILD_TOOLS_GB);
        // Another drive: the tools take none of its room.
        let other = if system == b'Q' { 'R' } else { 'Q' };
        assert_eq!(build_tools_gb(Path::new(&format!("{other}:\\Games\\Cosmic Co-op"))), 0.0);
        assert_eq!(drive_of(Path::new(r"\\server\share\Cosmic Co-op")), None);
        assert!(Install::BuildTools.is_microsoft() && !Install::Rust.is_microsoft());
        assert!(Install::BuildTools.describe().contains(&format!("about {BUILD_TOOLS_GB:.0} GB")));
    }

    #[test]
    fn the_wine_notice_names_the_linux_program_and_where_to_get_it() {
        let notice = wine_notice("9.0");
        assert!(notice.contains("Wine or Proton (9.0)") && notice.contains("linux-x86_64") && notice.contains("github.com/ZaLUIGI/Cosmic-Co-op"));
        // The file's name as the release has it, with the v of its tag.
        assert!(notice.contains(&format!("Cosmic-Co-op-Setup-v{}-linux-x86_64.AppImage", env!("CARGO_PKG_VERSION"))));
    }

    fn game_folder(dir: &Path, id: &str) {
        let sys = dir.join("sys");
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::write(sys.join("main.dol"), b"").unwrap();
        std::fs::write(sys.join("boot.bin"), id.as_bytes()).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_version_is_named_and_the_others_are_told_apart_in_words() {
        let dir = scratch("versions");
        for region in Region::ALL {
            game_folder(&dir.join(region.game_id()), region.game_id());
            let found = inspect(&dir.join(region.game_id())).unwrap();
            assert_eq!(found.region, region);
            assert!(found.describe().starts_with(&format!("{}, {} (extracted folder)", region.game_id(), region.name())));
        }
        assert_eq!(version_name(Region::Europe), "Super Mario Galaxy 2, Europe (SB4P01)");
        game_folder(&dir.join("korea"), "SB4K01");
        let korea = inspect(&dir.join("korea")).unwrap_err();
        assert!(korea.contains("Korean version") && korea.contains("not supported yet"), "{korea}");
        game_folder(&dir.join("other"), "RMGE01");
        assert!(inspect(&dir.join("other")).unwrap_err().contains("another game (RMGE01)"));
        std::fs::write(dir.join("Super Mario Galaxy 2.7z"), b"7z").unwrap();
        let archive = inspect(&dir.join("Super Mario Galaxy 2.7z")).unwrap_err();
        assert!(archive.contains("unpack it first"), "{archive}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_first_version_takes_extracted_and_each_other_has_a_folder_of_its_own() {
        let root = scratch("layout");
        assert_eq!(folder_for(&root, Region::Europe), root.join("extracted"));
        game_folder(&root.join("extracted"), "SB4P01");
        assert_eq!(folder_for(&root, Region::Europe), root.join("extracted"), "the one it is in");
        assert_eq!(folder_for(&root, Region::NorthAmerica), root.join("extracted-SB4E01"));
        assert_eq!(folder_for(&root, Region::Asia), root.join("extracted-SB4W01"));
        game_folder(&root.join("extracted-SB4E01"), "SB4E01");
        // Dolphin's layout, `DATA` below the folder, counts as that version's.
        game_folder(&root.join("extracted-SB4J01").join("DATA"), "SB4J01");
        assert_eq!(folder_for(&root, Region::NorthAmerica), root.join("extracted-SB4E01"));
        assert_eq!(folder_for(&root, Region::Japan), root.join("extracted-SB4J01"));
        let have = games_in(&root);
        assert_eq!(have.iter().map(|(region, _)| *region).collect::<Vec<_>>(), [Region::NorthAmerica, Region::Europe, Region::Japan], "in the order of the versions");
        assert_eq!(top_of(&root, &have[2].1), root.join("extracted-SB4J01"));
        // A folder that holds another version's files than its name says is not taken for them.
        game_folder(&root.join("extracted-SB4W01"), "SB4E01");
        assert_eq!(games_in(&root).len(), 3);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_second_version_is_put_beside_the_first_and_the_first_stays() {
        let root = scratch("put");
        let first = scratch("put-first");
        game_folder(&first, "SB4E01");
        std::fs::create_dir_all(first.join("files")).unwrap();
        std::fs::write(first.join("files").join("a.bin"), b"america").unwrap();
        let second = scratch("put-second");
        game_folder(&second, "SB4P01");
        std::fs::write(second.join("sys").join("extra.bin"), b"europe").unwrap();
        let america = Chosen { game: Game::Folder(first.clone()), region: Region::NorthAmerica };
        let europe = Chosen { game: Game::Folder(second.clone()), region: Region::Europe };
        // (A folder that was being filled when setup was stopped, or that could not be renamed, is
        // this program's own, and is filled again.)
        let begun = root.join("extracted.partial");
        std::fs::create_dir_all(&begun).unwrap();
        std::fs::write(begun.join(MARKER), b"").unwrap();
        std::fs::write(begun.join("half.bin"), b"x").unwrap();
        assert_eq!(put_game(&root, &america, None).unwrap(), root.join("extracted"));
        assert!(!root.join("extracted").join("half.bin").exists() && !root.join("extracted").join(MARKER).exists());
        assert_eq!(put_game(&root, &europe, None).unwrap(), root.join("extracted-SB4P01"));
        assert_eq!(std::fs::read(root.join("extracted").join("files").join("a.bin")).unwrap(), b"america", "America's files were left where they were");
        assert!(root.join("extracted-SB4P01").join("sys").join("extra.bin").is_file());
        // Again, the same version: nothing is copied or moved aside.
        assert_eq!(put_game(&root, &europe, None).unwrap(), root.join("extracted-SB4P01"));
        assert!(std::fs::read_dir(&root).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("old") && !e.file_name().to_string_lossy().contains("partial")));
        for dir in [&root, &first, &second] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn the_launcher_is_pointed_at_the_folder_unless_it_is_the_players_own_choice() {
        let root = scratch("tell");
        let settings = root.join("settings").join("settings.toml");
        let chosen = |dir: Option<&str>| {
            let mut s = Settings::default();
            s.game.extracted_dir = dir.map(PathBuf::from);
            s.save_to(&settings).unwrap();
        };
        let read = || Settings::load_from(&settings).unwrap().game.extracted_dir;
        let default = root.join("extracted");
        let other = root.join("extracted-SB4P01");
        // The folder the launcher looks in by itself, and no settings yet: nothing is written.
        assert_eq!(tell_launcher_in(&settings, &root, &default), Ok(false));
        assert!(!settings.exists());
        assert_eq!(tell_launcher_in(&settings, &root, &other), Ok(true));
        assert_eq!(read(), Some(other.clone()));
        // Back to the first version's folder: the choice that was one of this copy's is changed.
        assert_eq!(tell_launcher_in(&settings, &root, &default), Ok(true));
        assert_eq!(read(), Some(default.clone()));
        // A folder the player chose elsewhere stays theirs.
        let theirs = std::env::temp_dir().join("their-own-game-files");
        chosen(Some(theirs.to_str().unwrap()));
        assert_eq!(tell_launcher_in(&settings, &root, &other), Ok(false));
        assert_eq!(read(), Some(theirs));
        // Settings that cannot be read are not written over.
        std::fs::write(&settings, "not [ toml").unwrap();
        assert!(tell_launcher_in(&settings, &root, &other).is_err());
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "not [ toml");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_rust_that_stays_too_old_is_told_what_changes_it() {
        // `rustup update stable` was run, and the default is pinned to an older one.
        assert!(too_old_advice(None, true, None).contains("rustup default stable"));
        assert!(too_old_advice(None, true, Some("1.90.0")).contains("RUSTUP_TOOLCHAIN"));
        assert_eq!(too_old_advice(Some("stable-x86_64-pc-windows-msvc"), true, None), "run `rustup update stable-x86_64-pc-windows-msvc`");
        assert!(too_old_advice(None, false, None).contains("rustup.rs"));
        let rustup = PathBuf::from("rustup");
        let default = Install::RustDefault { rustup };
        assert!(default.is_rust() && default.gb() > 0.5 && !default.is_microsoft());
    }

    #[test]
    fn a_folder_that_is_not_the_game_is_told_apart() {
        let dir = std::env::temp_dir().join(format!("sb4-setup-test-{}", std::process::id()));
        let sys = dir.join("game").join("sys");
        std::fs::create_dir_all(&sys).unwrap();
        assert!(inspect(&dir.join("game")).unwrap_err().contains("no sys/main.dol"));
        std::fs::write(sys.join("main.dol"), b"").unwrap();
        std::fs::write(sys.join("boot.bin"), b"RMGE01").unwrap();
        assert!(inspect(&dir.join("game")).unwrap_err().contains("SB4E01"));
        std::fs::write(sys.join("boot.bin"), b"SB4E01").unwrap();
        assert_eq!(inspect(&dir.join("game")).map(|found| found.game), Ok(Game::Folder(dir.join("game"))));
        assert!(inspect(&dir.join("missing.iso")).unwrap_err().contains("not found"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

// ---------------------------------------------------------------------------------------------
// Wine and Proton
// ---------------------------------------------------------------------------------------------

/// What a player is told who started the Windows setup program on Linux through Wine or Proton
/// (a Steam Deck player tried it): it would build a Windows game that Linux cannot run well, so
/// it stops at once, and says where the Linux program is.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn wine_notice(wine: &str) -> String {
    format!(
        "This is Cosmic Co-op's Windows setup program, and it is running under Wine or Proton ({wine}). It cannot build for this system: Cosmic Co-op has a Linux setup program of its own, which builds the Linux game, and needs no Wine.\n\n\
         Download Cosmic-Co-op-Setup-v{}-linux-x86_64.AppImage from the Releases page of https://github.com/ZaLUIGI/Cosmic-Co-op, allow it to run as a program (chmod +x, or the file manager's Properties), and start it. On a Steam Deck, do this in Desktop Mode.",
        env!("CARGO_PKG_VERSION")
    )
}

/// The version of Wine this program runs under, when it does: Wine's own `ntdll.dll` has a function
/// no Windows has, which asks it.
#[cfg(windows)]
pub(crate) fn wine_version() -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    // SAFETY: a null-terminated name of a library every Windows program has loaded.
    let module = unsafe { GetModuleHandleW(name.as_ptr()) };
    if module.is_null() {
        return None;
    }
    // SAFETY: a null-terminated function name.
    let function = unsafe { GetProcAddress(module, c"wine_get_version".as_ptr().cast()) }?;
    // SAFETY: Wine's function takes nothing and returns its version as a C string.
    let version = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn() -> *const std::ffi::c_char>(function)() };
    // SAFETY: the string is Wine's own, ended by a zero.
    (!version.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(version) }.to_string_lossy().into_owned())
}

/// Says the notice where a windowed program can: in a message box, and on the terminal it was
/// started from.
#[cfg(windows)]
pub(crate) fn tell_wine(notice: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    eprintln!("{notice}");
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() };
    // SAFETY: two null-terminated strings, and no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(notice).as_ptr(), wide("Cosmic Co-op setup").as_ptr(), MB_OK | MB_ICONINFORMATION) };
}
