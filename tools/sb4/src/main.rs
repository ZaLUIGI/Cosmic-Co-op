//! `sb4`: command-line front end for the recompilation tools.
//!
//! Built with the `gui` feature (the release's setup programs), it is a windowed program on
//! Windows: started with nothing it opens setup's window, and given a command it writes to the
//! terminal it was started from.
#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

use sb4_disc::{
    BootInfo, DiscHeader, Fst, PartitionInfo, PartitionKind, PartitionReader,
    load_key_file, open_image, read_partition_table,
};
use sb4_dol::Dol;
use sb4_ppc::{Ins, Op};
use sb4_settings::Region;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod android;
mod archive;
mod build;
mod desktop;
#[cfg(target_os = "macos")]
mod bundle;
#[cfg(feature = "gui")]
mod gui;
mod libs;
mod linux;
mod ndk;
mod old_game;
mod progress;
mod recomplauncher;
mod sdl;
mod setup;
mod gecko;
mod steam;
mod toolchain;
mod watch;

type AnyResult<T> = Result<T, Box<dyn Error>>;

const USAGE: &str = "\
sb4 — recompilation tools

USAGE:
  sb4 info <disc-image> [--common-key <file>]     Show disc header and partitions
  sb4 extract <disc-image> [--common-key <file>] [--out <dir>]
                                                  Decrypt and extract the game partition (the key
                                                  is not needed for WIA and RVZ images)
  sb4 dol <main.dol | extracted-dir>              Show executable sections
  sb4 disasm <main.dol | extracted-dir> <address> [count]
                                                  Disassemble from an address (hex)
  sb4 analyze <main.dol | extracted-dir>          Decode all code and report statistics
  sb4 functions <main.dol | extracted-dir> [--list indirect]
                                                  Discover functions and switch tables
  sb4 grep <main.dol | extracted-dir> <text> [limit]
                                                  List instructions whose disassembly contains <text>
  sb4 recompile <main.dol | extracted-dir> [--out <dir>] [--parts <n>] [--config <file>]
                                                  Generate Rust for every function (default out: game/code)
  sb4 build [extracted-dir] [--model <name>] [--hd | --no-hd] [--dlss | --no-dlss]
            [--fsr | --no-fsr] [--xess | --no-xess] [--no-kits] [--sequential] [--dry-run]
            [--no-desktop] [--game-only]
                                                  Build everything, from the checkout: recompile the
                                                  game, make the HD texture pack, fetch the upscaler
                                                  kits, build the launcher and the game, each with its
                                                  icon from the game's files (default folder:
                                                  extracted), and put SDL's library (SDL3.dll, or
                                                  libSDL3.dylib on macOS) beside the game; on macOS
                                                  last the app, target/release/CosmicCoop.app. The kits
                                                  are for Windows; macOS has no icons in its programs
                                                  (the app has one); on Linux the icons are PNG files
                                                  beside the programs, the game uses the system's
                                                  SDL 3 where it is 3.2 or newer (else Debian's,
                                                  downloaded and put beside the game), and the
                                                  launcher is put in the desktop's app menu (not
                                                  with --no-desktop).
                                                  The HD pack (about 50 min on a fast GPU, hours on Deck)
                                                  and each kit (NVIDIA DLSS with Ray Reconstruction,
                                                  276 MB; AMD FSR; Intel XeSS) are the player's choice:
                                                  give it as above, or answer once when asked on a
                                                  terminal; it is kept in hd/choices.txt for the next
                                                  build and the launcher's updates. Turning one off
                                                  leaves what is built or fetched in use. --no-kits
                                                  fetches no kit this time only; --sequential builds
                                                  one program at a time; --dry-run says what would be
                                                  built and builds nothing. --game-only builds the
                                                  game's program alone, for game files of another
                                                  version of the game than the one it was built for
                                                  (the launcher, the HD pack and the kits serve all);
                                                  one built before from the same sources is put back
  sb4 android [extracted-dir] [--hd] [--out <dir>] [--accept-android-license]
                                                  The game for an Android device: recompile it, build
                                                  it as Android's library, and pack that with the
                                                  game's files (and, with --hd, the HD pack made by
                                                  `sb4 hd-pack`) into the one zip that the app
                                                  imports, faceship-game-<game ID>-c<n>.zip in --out
                                                  (default: Cosmic Co-op phone file in the home
                                                  folder). It needs Android's NDK: with
                                                  --accept-android-license (Google's licence) it
                                                  downloads that where it is missing, and else says
                                                  how to get it; Rust's Android libraries it adds itself.
                                                  The release's setup program does it too, with the
                                                  copy of FaceShip it made
  sb4 setup [disc-image | extracted-dir] [--out <dir>] [--common-key <file>] [--no-shortcuts]
            [--no-steam] [--no-start] [--yes] [build's options]
                                                  Everything at once, asking first: get Rust and the
                                                  system's build tools where they are missing, put
                                                  the game's files in extracted/ (from a disc image,
                                                  or a folder, of any of the four versions, found by
                                                  itself beside this program or in Downloads, Desktop
                                                  or Documents; a second version goes in its own
                                                  folder, extracted-<game ID>/), build as
                                                  `sb4 build` does, add shortcuts (Windows) and
                                                  the Steam entry (where Steam is found) and start
                                                  the launcher. The release's setup program (sb4 with
                                                  the release's source in it) does this when started
                                                  with nothing, first unpacking FaceShip into a folder
                                                  (default: FaceShip in the home folder; --out).
                                                  --yes agrees beforehand to the installs it would
                                                  ask about
  sb4 prepare [--game=<disc-image | extracted-dir>] [--common-key=<file>] [--out=<dir>]
              [--accept-rust-license] [--accept-microsoft-license] [--hd]
              [--dlss --accept-nvidia-license] [--fsr --accept-amd-license]
              [--xess --accept-intel-license]
                                                  RecompLauncher's setup step (the setup program
                                                  only): setup with no window and no questions, in
                                                  RecompLauncher's game folder (default --out:
                                                  $RECOMPLAUNCHER_DATA/FaceShip). Rust, and on Windows
                                                  Microsoft's C++ build tools, are installed where
                                                  missing only with their licence accepted; a kit is
                                                  fetched only with its maker's accepted; the HD pack
                                                  only with --hd. It prints `progress <0-1> <step>` as
                                                  it goes, and `wrong-input <game|key> <why>` for a
                                                  copy or a key that will not do. Run again with the
                                                  same release and choices, it says
                                                  `progress 1 Already built`
  sb4 play [--out=<dir>] [game's options]         RecompLauncher's start step: starts the game set up by
                                                  `sb4 prepare`, with its settings, saves and log
                                                  (logs/game.log) in $RECOMPLAUNCHER_DATA (default: the
                                                  folder above --out), and ends with the game's code
  sb4 app [extracted-dir]                         Make the macOS app alone, target/release/CosmicCoop.app,
                                                  from the launcher and the game as built: both
                                                  programs, MoltenVK, SDL where there is one
                                                  (Homebrew's, or what setup downloaded into sdl/),
                                                  the Vulkan loader where Homebrew has it, and the
                                                  ship from the game's files as the icon (default
                                                  folder: extracted); signed ad hoc
  sb4 watch [--log <file>] [--match <text>]... -- <game program> [its options]
                                                  Run the game with all it prints in the log
                                                  (default: watch.log) and say only the log's failure
                                                  lines and each --match text, STALLED when no new
                                                  frame has come for 60 s outside a pause (with every
                                                  thread's stack, by gdb, on Linux), BLACK when the
                                                  picture has been black for 2 minutes, and how the
                                                  game ended
  sb4 kits [--dir <dir>] [--all | <kit>...] [--list]
                                                  Fetch the upscaler kits alone (default folder:
                                                  hd/kits); --list lists them and their sizes
  sb4 hd-pack [extracted-dir] [--model <name>] [--limit <n>]
                                                  Make or update the HD texture pack (hd/pack) alone:
                                                  every texture upscaled 4x per side on the GPU
  sb4 gecko <ID> <codes.txt> <new mod folder>      Convert direct Gecko data writes to a Riivolution mod.
  sb4 local-tools <absolute-dir> <command> ...    Keep Cargo and rustup data in this folder.
                                                  On Windows also request this location for a new
                                                  C++ toolset. Shared SDK components may use C:.
  sb4 steam [--native]                            Add the launcher to Steam as a non-Steam game, for
                                                  every Steam user on this PC (Big Picture, the Steam
                                                  Deck's Game Mode); an entry for it is replaced, not
                                                  doubled. Steam shows it after a restart
  sb4 sdl                                         Put SDL's library beside the game alone, for
                                                  PlayStation and Switch pads' motion, touchpad and
                                                  vibration. Windows: SDL3.dll from the official SDL
                                                  release, downloaded once into sdl/. macOS:
                                                  Homebrew's libSDL3.dylib (brew install sdl3), or
                                                  else SDL's own, downloaded. Linux: nothing where
                                                  the system has SDL 3.2 or newer, else Debian's
                                                  libSDL3.so.0, downloaded
  sb4 toolchain                                   Linux: make sure of a C compiler alone, as a build
                                                  does first: the system's where it works, else
                                                  FaceShip's own (Zig, from ziglang.org, checked
                                                  against its SHA-256) fetched into toolchain/

Disc images may be ISO, WBFS, CISO, WIA or RVZ. The common key file holds the 16-byte Wii
common key (raw bytes or 32 hex digits). It is not included with these tools; WIA and RVZ
images keep the game's data decrypted and need none. Alternatively, extract the disc with Dolphin and point the dol,
disasm and analyze commands at that folder.";

struct Args {
    positional: Vec<String>,
    flags: HashMap<String, String>,
}

/// Flags that take no value.
const SWITCHES: &[&str] = &[
    "hd",
    "no-hd",
    "dlss",
    "no-dlss",
    "fsr",
    "no-fsr",
    "xess",
    "no-xess",
    "no-kits",
    "sequential",
    "dry-run",
    "no-desktop",
    "game-only",
    "no-shortcuts",
    "no-steam",
    "native",
    "no-start",
    "yes",
    // (RecompLauncher's setup step, `sb4 prepare`: the licences ticked on its setup screen.)
    "accept-rust-license",
    "accept-microsoft-license",
    "accept-nvidia-license",
    "accept-amd-license",
    "accept-intel-license",
    // (Android's NDK, for `sb4 android`.)
    "accept-android-license",
];

/// Flags that take a value, as the next argument or after `=` (`--out=<dir>`).
const VALUED: &[&str] = &["common-key", "out", "parts", "config", "from", "to", "list", "model", "limit", "game"];

/// The flag that `name` most likely meant, when it is one letter or so away from one.
fn nearest_flag(name: &str) -> Option<&'static str> {
    let distance = |a: &str, b: &str| {
        // The edit distance of two short words, one row at a time.
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.iter().enumerate() {
            let mut diagonal = row[0];
            row[0] = i + 1;
            for (j, cb) in b.iter().enumerate() {
                let above = row[j + 1];
                row[j + 1] = (diagonal + usize::from(ca != cb)).min(row[j] + 1).min(above + 1);
                diagonal = above;
            }
        }
        row[b.len()]
    };
    SWITCHES.iter().chain(VALUED).copied().min_by_key(|known| distance(name, known)).filter(|known| distance(name, known) <= 2)
}

fn parse_args(raw: &[String]) -> AnyResult<Args> {
    let mut args = Args { positional: Vec::new(), flags: HashMap::new() };
    let mut it = raw.iter();
    while let Some(a) = it.next() {
        if let Some(flag) = a.strip_prefix("--") {
            // `--name=value`, as RecompLauncher passes a flag and a path: in one argument, so
            // that a file the player did not pick leaves out both.
            if let Some((name, value)) = flag.split_once('=') {
                if !VALUED.contains(&name) {
                    return Err(if SWITCHES.contains(&name) {
                        format!("--{name} takes no value")
                    } else {
                        match nearest_flag(name) {
                            Some(known) => format!("unknown option --{name}; did you mean --{known}?"),
                            None => format!("unknown option --{name}; `sb4` with no command lists the options"),
                        }
                    }
                    .into());
                }
                if value.is_empty() {
                    return Err(format!("--{name} needs a value").into());
                }
                args.flags.insert(name.to_string(), value.to_string());
                continue;
            }
            let name = flag;
            if SWITCHES.contains(&name) {
                args.flags.insert(name.to_string(), String::new());
                continue;
            }
            // A flag that is not known would take the next argument for its value and be ignored,
            // so that `--no-dlls --dry-run` built for real: it is refused instead.
            if !VALUED.contains(&name) {
                return Err(match nearest_flag(name) {
                    Some(known) => format!("unknown option --{name}; did you mean --{known}?"),
                    None => format!("unknown option --{name}; `sb4` with no command lists the options"),
                }
                .into());
            }
            let value = it.next().ok_or_else(|| format!("--{name} needs a value"))?;
            if value.starts_with("--") {
                return Err(format!("--{name} needs a value, not the option {value}").into());
            }
            args.flags.insert(name.to_string(), value.clone());
        } else {
            args.positional.push(a.clone());
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    // (Finder gave the programs it started a process serial number, `-psn_0_12345`, on older
    // macOS: it is no command, and with it the setup program would not open its window.)
    let raw: Vec<String> = std::env::args().skip(1).filter(|arg| !arg.starts_with("-psn_")).collect();
    // The C toolchain's scripts run this program as a compiler and linker (`toolchain.rs`): at
    // once, before anything of the setup or the build is looked at.
    if raw.first().map(String::as_str) == Some("zig-wrap") {
        return ExitCode::from(toolchain::wrap(&raw[1..]).clamp(0, 255) as u8);
    }
    setup::take_appimage_env();
    #[cfg(all(windows, feature = "gui"))]
    if !raw.is_empty() {
        use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType};
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
        // A windowed program has no console: what a command says goes to the terminal it was
        // started from, if any (its programs' output too: they share it). Not where all of it
        // goes somewhere already: through pipes to the program that started it (RecompLauncher,
        // or setup's window), or to files. (Output alone sent to a file leaves the errors, on
        // stderr, for the terminal.)
        // SAFETY: takes constants; reads handles' kinds (any handle may be asked, null too), and
        // only attaches.
        unsafe {
            let elsewhere = |handle| matches!(GetFileType(GetStdHandle(handle)), FILE_TYPE_PIPE | FILE_TYPE_DISK);
            if !(elsewhere(STD_OUTPUT_HANDLE) && elsewhere(STD_ERROR_HANDLE)) {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
    // The Windows setup program started through Wine or Proton: told at once where the Linux one is.
    #[cfg(windows)]
    if setup::is_setup_program()
        && let Some(wine) = setup::wine_version()
    {
        setup::tell_wine(&setup::wine_notice(&wine));
        return ExitCode::FAILURE;
    }
    if raw.is_empty() && setup::is_setup_program() {
        if let Some(game) = setup::own_file().and_then(|exe| old_game::game_in_its_place(&exe, setup::installed(&setup::suggested_folder())))
            && std::process::Command::new(game).spawn().is_ok()
        {
            return ExitCode::SUCCESS;
        }
        // The setup program, started with nothing: by a double-click, most often. Its window,
        // where it can open one; else the questions in a terminal.
        #[cfg(feature = "gui")]
        if gui::run() {
            return ExitCode::SUCCESS;
        }
        #[cfg(all(windows, feature = "gui"))]
        // SAFETY: takes nothing; a console of its own, for the questions.
        unsafe {
            windows_sys::Win32::System::Console::AllocConsole();
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if !build::on_a_terminal() && setup::reopen_in_terminal() {
            return ExitCode::SUCCESS;
        }
        let result = setup::run(&Args { positional: Vec::new(), flags: HashMap::new() }, true);
        if let Err(e) = &result {
            print_error(&e.to_string(), "\nerror");
        }
        setup::pause();
        return if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    // RecompLauncher's two steps, which end with a code of their own: the build's, and the game's.
    match raw.first().map(String::as_str) {
        Some("play") => return recomplauncher::play(&raw[1..]),
        Some("prepare") => {
            return match parse_args(&raw[1..]) {
                Ok(args) => recomplauncher::prepare(&args),
                Err(e) => {
                    println!("error: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        _ => {}
    }
    match run(&raw) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            print_error(&e.to_string(), "error");
            ExitCode::FAILURE
        }
    }
}

/// Prints an error: its first line after `label: `, and the lines that follow (what the compiler
/// said, say) indented, which setup's window reads as parts of the same error.
fn print_error(message: &str, label: &str) {
    let mut lines = message.lines();
    eprintln!("{label}: {}", lines.next().unwrap_or(""));
    for line in lines {
        eprintln!("  {line}");
    }
}

fn run(raw: &[String]) -> AnyResult<()> {
    let Some(command) = raw.first() else {
        println!("{USAGE}");
        return Ok(());
    };
    if command == "local-tools" {
        let [_, directory, rest @ ..] = raw else { return Err("specify an absolute tools directory and a command".into()) };
        let dir = Path::new(directory);
        if !dir.is_absolute() || rest.is_empty() || rest[0] == "local-tools" {
            return Err("usage: sb4 local-tools <absolute tools directory> <command> [arguments]".into());
        }
        let home = dir.join("cargo");
        let bin = home.join("bin");
        let path = std::env::var_os("PATH").unwrap_or_default();
        let search = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path)))?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(rest)
            .env("SB4_LOCAL_TOOLS", dir)
            .env("CARGO_HOME", &home)
            .env("RUSTUP_HOME", dir.join("rustup"))
            .env("PATH", search)
            .status()?;
        if !status.success() {
            return Err(format!("the local toolchain command ended with {status}").into());
        }
        return Ok(());
    }
    if command == "gecko" {
        return gecko::command(&raw[1..]);
    }
    if command == "kits" {
        return Ok(sb4_kits::command(&raw[1..])?);
    }
    if command == "watch" {
        return Ok(watch::command(&raw[1..])?);
    }
    let args = parse_args(&raw[1..])?;
    let pos = |i: usize, what: &str| -> AnyResult<&str> {
        args.positional.get(i).map(String::as_str).ok_or_else(|| format!("missing {what}\n\n{USAGE}").into())
    };
    match command.as_str() {
        "info" => info(Path::new(pos(0, "disc image")?), args.flags.get("common-key").map(Path::new)),
        "extract" => {
            let key = args.flags.get("common-key").map(Path::new);
            let out = args.flags.get("out").map(String::as_str).unwrap_or("extracted");
            extract(Path::new(pos(0, "disc image")?), key, Path::new(out))
        }
        "dol" => dol_info(&load_dol(Path::new(pos(0, "main.dol path")?))?),
        "disasm" => {
            let dol = load_dol(Path::new(pos(0, "main.dol path")?))?;
            let addr = parse_hex(pos(1, "address")?)?;
            let count = args.positional.get(2).map(|s| s.parse::<u32>()).transpose()?.unwrap_or(32);
            disasm(&dol, addr, count)
        }
        "analyze" => analyze(&load_dol(Path::new(pos(0, "main.dol path")?))?),
        "grep" => {
            let dol = load_dol(Path::new(pos(0, "main.dol path")?))?;
            let limit = args.positional.get(2).map(|s| s.parse::<usize>()).transpose()?.unwrap_or(40);
            grep(&dol, pos(1, "text to search for")?, limit)
        }
        "recompile" => {
            check_game_folder(Path::new(pos(0, "main.dol path")?))?;
            let dol = load_dol(Path::new(pos(0, "main.dol path")?))?;
            let out = args.flags.get("out").map(String::as_str).unwrap_or("game/code");
            let parts = args.flags.get("parts").map(|s| s.parse::<usize>()).transpose()?.unwrap_or(96);
            let config = args.flags.get("config").map(String::as_str).unwrap_or("game/sb4.cfg");
            let region = region_map(Path::new(pos(0, "main.dol path")?), Path::new(config))?;
            // (A build's note of what the code was made from is not this code's.)
            build::forget_stamp(Path::new(out));
            recompile(&dol, Path::new(out), parts, Path::new(config), region)
        }
        "functions" if args.flags.contains_key("from") => {
            let dol = load_dol(Path::new(pos(0, "main.dol path")?))?;
            let from = parse_hex(&args.flags["from"])?;
            let to = args.flags.get("to").map(|s| parse_hex(s)).transpose()?.unwrap_or(from + 0x400);
            functions_in(&dol, from, to)
        }
        "functions" => functions(&load_dol(Path::new(pos(0, "main.dol path")?))?, args.flags.get("list").is_some_and(|v| v == "indirect")),
        "build" | "hd-pack" => {
            let root = checkout_root()?;
            let game = root.join(args.positional.first().map(String::as_str).unwrap_or("extracted"));
            let model = args.flags.get("model").map(String::as_str);
            if command == "hd-pack" {
                check_game_folder(&game)?;
                build::hd_pack(&root, &game, model, args.flags.get("limit").map(String::as_str))
            } else {
                build::build(&root, &game, &build_options(&args)?)
            }
        }
        "android" => {
            // (Started from anywhere else, as the release's setup program is: the copy setup finds.)
            let root = match checkout_root() {
                Ok(root) => root,
                Err(_) => setup::installed(&setup::suggested_folder())
                    .filter(|dir| is_checkout(dir))
                    .ok_or("FaceShip's folder was not found: go to it first (cd <folder>) and run this again from there, or set FaceShip up with its setup program")?,
            };
            println!("Folder: {}", root.display());
            if let Some(tools) = android::its_own_tools(&root)? {
                let status = build::command(tools).args(raw).status()?;
                return if status.success() { Ok(()) } else { Err("the copy's own tools did not make the zip: what they said is above".into()) };
            }
            // The version that is played, unless another folder is named: one here, or in FaceShip's.
            let game = match args.positional.first() {
                Some(given) if Path::new(given).is_dir() => PathBuf::from(given),
                Some(given) => root.join(given),
                None => setup::game_in_use(&root).map_or_else(|| root.join("extracted"), |(_, dir)| dir),
            };
            check_game_folder(&game)?;
            println!("The game's files: {}", game.display());
            for (region, dir) in setup::games_in(&root).iter().filter(|(_, dir)| args.positional.is_empty() && *dir != game) {
                println!("(There too: {}. For that one: android {})", region.name(), dir.file_name().unwrap_or_default().to_string_lossy());
            }
            android::make(&root, &game, args.flags.contains_key("hd"), args.flags.get("out").map(String::as_str), args.flags.contains_key("accept-android-license"))
        }
        "setup" => setup::run(&args, false),
        "app" => {
            #[cfg(target_os = "macos")]
            {
                let root = checkout_root()?;
                let game = root.join(args.positional.first().map(String::as_str).unwrap_or("extracted"));
                Ok(bundle::make(&root, &game)?)
            }
            #[cfg(not(target_os = "macos"))]
            Err("the app is made on macOS only".into())
        }
        "sdl" => {
            if !build::SDL_BESIDE_GAME && !build::DESKTOP {
                return Err("SDL is placed beside the programs on Windows, macOS and Linux only".into());
            }
            let root = checkout_root()?;
            Ok(sdl::place(&root.join("sdl"), &sdl_dirs(&root))?)
        }
        "steam" => {
            match steam::add_launcher_mode(&checkout_root()?, args.flags.contains_key("native")) {
                Ok(said) => println!("{said}"),
                Err(e) if e == steam::RUNNING => return Err(format!("{e}, then run `sb4 steam` again").into()),
                Err(e) => return Err(e.into()),
            }
            Ok(())
        }
        "toolchain" => {
            // What a build does first on Linux, alone: nothing where the system's compiler
            // works, else FaceShip's own, fetched or its scripts written again.
            #[cfg(target_os = "linux")]
            {
                let root = checkout_root()?;
                toolchain::allows_programs(&root)?;
                Ok(toolchain::ensure(&root)?)
            }
            #[cfg(not(target_os = "linux"))]
            Err("FaceShip's own C toolchain is for Linux: Windows builds with Microsoft's tools, macOS with Apple's".into())
        }
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}").into()),
    }
}

/// The checkout these tools belong to: the working folder when it is one, else the one this
/// program was built in (`<checkout>/target/<profile>/sb4`).
fn checkout_root() -> AnyResult<PathBuf> {
    let cwd = std::env::current_dir()?;
    if is_checkout(&cwd) {
        return Ok(cwd);
    }
    let exe = std::env::current_exe()?;
    exe.ancestors()
        .find(|dir| is_checkout(dir))
        .map(Path::to_path_buf)
        .ok_or_else(|| "run this from the checkout (the folder with game/ and tools/)".into())
}

/// Whether `dir` is a FaceShip checkout (or a folder setup unpacked FaceShip into).
fn is_checkout(dir: &Path) -> bool {
    dir.join("game").join("Cargo.toml").is_file() && dir.join("tools").join("hd-pack").join("Cargo.toml").is_file()
}

/// Fails with a plain sentence when `found`, a game ID, is not a version of the game these tools
/// build from.
fn require_game(found: &str, what: &str) -> AnyResult<()> {
    if Region::from_game_id(found).is_some() {
        return Ok(());
    }
    let known: Vec<String> = Region::ALL.iter().map(|region| format!("{}, {}", region.game_id(), region.name())).collect();
    let known = known.join("; ");
    Err(match sb4_settings::unknown_version(found) {
        Some("Korea") => format!("{what} is the Korean version of the game ({found}): the Korean version is not supported yet. Use a copy of {known}"),
        Some(_) => format!("{what} is a version of the game ({found}) that is not supported. Use a copy of {known}"),
        None => format!("{what} is another game ({found}), not Super Mario Galaxy 2. Use a copy of {known}"),
    }
    .into())
}

/// Checks the game's ID in `sys/boot.bin` of an extracted folder (or beside a `main.dol` given
/// by itself), when that file is there: another region's folder would fail only after a long
/// analysis, with an error that does not say why.
fn check_game_folder(path: &Path) -> AnyResult<()> {
    // Wherever it is beside the folder or file given: the folder with `sys` in it, a Dolphin
    // extraction's, the `files` folder itself, or the one that holds `main.dol`.
    let beside = path.parent().unwrap_or(path);
    let places = [path.join("sys"), path.join("DATA").join("sys"), beside.join("sys"), path.to_path_buf(), beside.to_path_buf()];
    let is_files = path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("files"));
    let places = places.iter().enumerate().filter(|(i, _)| match i {
        2 => is_files,
        4 => !path.is_dir(),
        _ => true,
    });
    let Some(boot) = places.map(|(_, dir)| dir.join("boot.bin")).find(|boot| boot.is_file()) else { return Ok(()) };
    let mut id = [0u8; 6];
    let read = std::fs::File::open(boot).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut id));
    if read.is_ok() {
        require_game(&String::from_utf8_lossy(&id), &format!("{}", path.display()))?;
    }
    Ok(())
}

/// What the command line asks of a build: the model, and each part chosen or left out.
fn build_options(args: &Args) -> AnyResult<build::Options> {
    use sb4_hd::choices::Part;
    let mut options = build::Options { model: args.flags.get("model").cloned(), ..Default::default() };
    for part in Part::ALL {
        let (yes, no) = (args.flags.contains_key(part.id()), args.flags.contains_key(&format!("no-{}", part.id())));
        if yes && no {
            return Err(format!("--{id} and --no-{id} together: choose one", id = part.id()).into());
        }
        if yes || no {
            options.given.set(part, yes);
        }
    }
    options.no_kits = args.flags.contains_key("no-kits");
    options.sequential = args.flags.contains_key("sequential");
    options.dry_run = args.flags.contains_key("dry-run");
    options.no_desktop = args.flags.contains_key("no-desktop");
    options.game_only = args.flags.contains_key("game-only");
    Ok(options)
}

/// Where SDL's library goes beside the programs: the game's in each (the debug folder only
/// when there is one).
pub(crate) fn sdl_dirs(root: &Path) -> Vec<PathBuf> {
    let target = root.join("game").join("target");
    let mut dirs = vec![target.join("release")];
    if target.join("debug").is_dir() {
        dirs.push(target.join("debug"));
    }
    // The launcher reads the screens and plays its sound through SDL 3 on Linux, and looks beside
    // its own program first, as the game does.
    #[cfg(target_os = "linux")]
    dirs.push(root.join("target").join("release"));
    dirs
}

fn parse_hex(s: &str) -> AnyResult<u32> {
    let digits = s.trim_start_matches("0x").trim_start_matches("0X");
    Ok(u32::from_str_radix(digits, 16).map_err(|_| format!("`{s}` is not a hex address"))?)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn info(image_path: &Path, key_path: Option<&Path>) -> AnyResult<()> {
    let mut image = open_image(image_path)?;
    let header = DiscHeader::read(image.as_mut())?;
    println!("Container:   {}", image.kind());
    println!("Game ID:     {}", header.game_id);
    println!("Title:       {}", header.title);
    println!("Disc / rev:  {} / {}", header.disc_number, header.revision);
    println!(
        "Encryption:  {}",
        if header.encryption_disabled {
            "disabled (plain image)"
        } else if image.keeps_decrypted() {
            "kept decrypted by the image (no key needed)"
        } else {
            "encrypted (common key needed)"
        }
    );
    println!();
    println!("Partitions:");
    let entries = read_partition_table(image.as_mut())?;
    let mut data = None;
    for entry in &entries {
        let p = PartitionInfo::read(image.as_mut(), *entry)?;
        println!(
            "  {:<8} at {:#011x}  title {}  key index {}  data at {:#011x}, {:.1} MiB",
            format!("{:?}", p.kind),
            p.offset,
            hex(&p.title_id),
            p.common_key_index,
            p.data_offset,
            p.data_size as f64 / (1 << 20) as f64
        );
        if p.kind == PartitionKind::Data {
            data = Some(p);
        }
    }
    let Some(data) = data else {
        return Err("no game data partition found".into());
    };
    if key_path.is_none() && !header.encryption_disabled && !image.keeps_decrypted() {
        println!("\nPass --common-key <file> to also read the file system.");
        return Ok(());
    }
    let key = key_path.map(load_key_file).transpose()?;
    let mut part = PartitionReader::open(image.as_mut(), &header, &data, key.as_ref())?;
    let boot = BootInfo::read(&mut part)?;
    let fst = Fst::read(&mut part, &boot)?;
    let total: u64 = fst.files.iter().map(|f| f.size as u64).sum();
    println!();
    println!("Key OK: game partition decrypts.");
    println!("main.dol at {:#x}, FST at {:#x} ({} bytes)", boot.dol_offset, boot.fst_offset, boot.fst_size);
    println!(
        "{} files in {} folders, {:.1} MiB",
        fst.files.len(),
        fst.dirs.len(),
        total as f64 / (1 << 20) as f64
    );
    Ok(())
}

fn extract(image_path: &Path, key_path: Option<&Path>, out: &Path) -> AnyResult<()> {
    let mut image = open_image(image_path)?;
    let header = DiscHeader::read(image.as_mut())?;
    require_game(&header.game_id, &format!("{}", image_path.display()))?;
    if key_path.is_none() && !header.encryption_disabled && !image.keeps_decrypted() {
        return Err(format!("this {} image is encrypted: extract needs --common-key <file>", image.kind()).into());
    }
    let key = key_path.map(load_key_file).transpose()?;
    drop(image);
    println!("Extracting {} ({}) to {}", header.game_id, header.title, out.display());
    let summary = sb4_disc::extract_image(image_path, key.as_ref(), out, |done, total, path| {
        if done % 200 == 0 {
            println!("  [{done}/{total}] {path}");
        }
        Ok(())
    })?;
    println!(
        "Done: {} files, {:.1} MiB. Executable: {}",
        summary.files,
        summary.bytes as f64 / (1 << 20) as f64,
        out.join("sys").join("main.dol").display()
    );
    Ok(())
}

/// The `main.dol` a path names: the file itself, or the one in an extracted-disc folder.
fn dol_file(path: &Path) -> AnyResult<PathBuf> {
    if path.is_dir() {
        ["sys/main.dol", "DATA/sys/main.dol", "main.dol"]
            .iter()
            .map(|rel| path.join(rel))
            .find(|p| p.is_file())
            .ok_or_else(|| format!("no sys/main.dol under {}", path.display()).into())
    } else {
        Ok(path.to_path_buf())
    }
}

/// Accepts a path to `main.dol`, or an extracted-disc folder containing `sys/main.dol`.
fn load_dol(path: &Path) -> AnyResult<Dol> {
    let file = dol_file(path)?;
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(Dol::parse(bytes)?)
}

fn dol_info(dol: &Dol) -> AnyResult<()> {
    println!("Entry point: {:#010x}", dol.entry);
    println!("BSS:         {:#010x}..{:#010x} ({} bytes)", dol.bss_address, dol.bss_address + dol.bss_size, dol.bss_size);
    println!();
    println!("{:<8} {:>12} {:>12} {:>10}", "section", "address", "end", "size");
    for s in &dol.sections {
        println!("{:<8} {:>#12x} {:>#12x} {:>10}", s.name(), s.address, s.end(), s.size);
    }
    let code: u32 = dol.text_sections().map(|s| s.size).sum();
    println!("\nCode: {} bytes ({} instructions)", code, code / 4);
    Ok(())
}

fn disasm(dol: &Dol, start: u32, count: u32) -> AnyResult<()> {
    for i in 0..count {
        let addr = start.wrapping_add(i * 4);
        let Some(code) = dol.read_u32(addr) else {
            return Err(format!("{addr:#010x} is not inside the executable").into());
        };
        println!("{addr:08x}  {code:08x}  {}", Ins::new(code, addr));
    }
    Ok(())
}

fn analyze(dol: &Dol) -> AnyResult<()> {
    let mut histogram: BTreeMap<Op, u64> = BTreeMap::new();
    let mut call_targets: BTreeSet<u32> = BTreeSet::new();
    let mut bad_calls = 0u64;
    let mut illegal: Vec<(u32, u32)> = Vec::new();
    let (mut total, mut zero, mut returns, mut indirect_jumps, mut indirect_calls, mut paired) =
        (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);

    println!("{:<8} {:>12} {:>10} {:>10} {:>10}", "section", "address", "words", "zero", "undecoded");
    for section in dol.text_sections() {
        let (mut s_zero, mut s_illegal) = (0u64, 0u64);
        for (addr, code) in dol.words(section) {
            total += 1;
            if code == 0 {
                s_zero += 1;
                continue;
            }
            let ins = Ins::new(code, addr);
            *histogram.entry(ins.op).or_default() += 1;
            match ins.op {
                Op::Illegal => {
                    s_illegal += 1;
                    illegal.push((addr, code));
                }
                Op::B if ins.lk() => {
                    let target = ins.branch_target().unwrap();
                    if dol.is_code(target) {
                        call_targets.insert(target);
                    } else {
                        bad_calls += 1;
                    }
                }
                Op::Bclr if ins.is_blr() => returns += 1,
                Op::Bcctr if ins.lk() => indirect_calls += 1,
                Op::Bcctr => indirect_jumps += 1,
                _ => {}
            }
            if ins.op.is_paired_single() {
                paired += 1;
            }
        }
        zero += s_zero;
        println!(
            "{:<8} {:>#12x} {:>10} {:>10} {:>10}",
            section.name(),
            section.address,
            section.size / 4,
            s_zero,
            s_illegal
        );
    }

    // Code addresses stored in data: vtables, function-pointer tables, jump tables.
    let mut data_pointers: BTreeSet<u32> = BTreeSet::new();
    for section in dol.data_sections() {
        for (_, word) in dol.words(section) {
            if dol.is_code(word) {
                data_pointers.insert(word);
            }
        }
    }
    let pointer_only = data_pointers.difference(&call_targets).count();

    println!();
    println!("Instructions:            {total}");
    println!("  zero padding:          {zero}");
    println!("  undecoded (non-zero):  {}", illegal.len());
    println!("  paired-single:         {paired}");
    println!("Direct call targets:     {}", call_targets.len());
    println!("  calls leaving code:    {bad_calls}");
    println!("Returns (blr):           {returns}");
    println!("Indirect calls (bctrl):  {indirect_calls}");
    println!("Indirect jumps (bctr):   {indirect_jumps}");
    println!("Code pointers in data:   {} ({} not also direct call targets)", data_pointers.len(), pointer_only);
    println!("Entry point:             {:#010x}", dol.entry);

    if !illegal.is_empty() {
        println!("\nFirst undecoded words:");
        for (addr, code) in illegal.iter().take(12) {
            println!("  {addr:08x}  {code:08x}");
        }
    }

    let mut top: Vec<_> = histogram.into_iter().filter(|(op, _)| *op != Op::Illegal).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1));
    println!("\nDistinct instructions used: {} of {}", top.len(), Op::ALL.len() - 1);
    println!("Most common:");
    for (op, n) in top.iter().take(20) {
        println!("  {:<10} {n}", op.mnemonic());
    }
    Ok(())
}

/// Lists the functions whose entry lies in `[from, to)`, with how they were found and their size.
fn functions_in(dol: &Dol, from: u32, to: u32) -> AnyResult<()> {
    let analysis = sb4_recomp::Analysis::run(dol);
    for f in analysis.functions.iter().filter(|f| f.entry >= from && f.entry < to) {
        let end = f.blocks.iter().map(|b| b.end).max().unwrap_or(f.entry);
        println!("{:08x}  {:<8} {:>5} instructions, {:>3} blocks, ends {:08x}", f.entry, format!("{:?}", f.kind), f.instruction_count(), f.blocks.len(), end);
    }
    Ok(())
}

fn functions(dol: &Dol, list_indirect: bool) -> AnyResult<()> {
    let started = std::time::Instant::now();
    let analysis = sb4_recomp::Analysis::run(dol);
    let s = &analysis.stats;
    println!("Functions:               {}", analysis.functions.len());
    println!("  from calls:            {}", s.call_entries);
    println!("  after another function:{}", s.gap_entries);
    println!("  from pointers only:    {}", s.pointer_entries);
    println!("Blocks:                  {}", s.blocks);
    println!("Instructions reached:    {}", s.covered_instructions);
    println!("Instructions emitted:    {} (shared tails repeat)", s.emitted_instructions);
    println!("Largest function:        {:#010x} ({} instructions)", s.largest_function.0, s.largest_function.1);
    println!("Switch tables recovered: {} ({} case targets)", s.jump_tables, s.jump_table_targets);
    println!("Indirect jumps (bctr):   {} left as indirect tail calls", s.indirect_jumps.len());
    println!("Analysis time:           {:.2}s", started.elapsed().as_secs_f64());
    if list_indirect {
        for addr in &s.indirect_jumps {
            println!("  {addr:08x}");
        }
    }
    Ok(())
}

/// Where the things that `config_path` speaks of are in the executable that `path` names: the map
/// in `regions`, beside the configuration, of its very file, else of its game ID (an executable
/// that was changed).
fn region_map(path: &Path, config_path: &Path) -> AnyResult<sb4_recomp::RegionMap> {
    use sha2::{Digest, Sha256};
    let file = dol_file(path)?;
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let sum = hex(&Sha256::digest(&bytes));
    let dir = config_path.with_file_name("regions");
    let mut maps = Vec::new();
    for region in Region::ALL {
        let path = dir.join(format!("{}.map", region.game_id()));
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        maps.push(sb4_recomp::RegionMap::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    if let Some(map) = maps.iter().find(|map| map.sha256 == sum) {
        return Ok(map.clone());
    }
    let id = std::fs::read(file.with_file_name("boot.bin")).ok().and_then(|boot| Some(String::from_utf8_lossy(boot.get(..6)?).into_owned()));
    let Some(map) = id.and_then(|id| maps.into_iter().find(|map| map.game == id)) else {
        return Err(format!("{} is not the program of a version of the game that is known (its SHA-256 is {sum}), and there is no boot.bin beside it to say which it is", file.display()).into());
    };
    println!("note: this main.dol is not the one {} was sold with (its SHA-256 is {sum}); it is taken for a changed one of that version", map.game);
    Ok(map)
}

/// The version of the game that the extracted folder `game` holds, for the checkout `root`.
fn region_of(root: &Path, game: &Path) -> AnyResult<Region> {
    let map = region_map(game, &root.join("game").join("sb4.cfg"))?;
    Ok(Region::from_game_id(&map.game).ok_or_else(|| format!("{} is not a version of the game that is known", map.game))?)
}

fn recompile(dol: &Dol, out: &Path, parts: usize, config_path: &Path, region: sb4_recomp::RegionMap) -> AnyResult<()> {
    let started = std::time::Instant::now();
    println!("Version:        {}", region.game);
    let config = if config_path.is_file() {
        let text = std::fs::read_to_string(config_path)?;
        let config = sb4_recomp::Config::parse(&text).map_err(|e| format!("{}: {e}", config_path.display()))?;
        config.moved(&region).map_err(|e| format!("{}: {e}", config_path.display()))?
    } else {
        println!("note: no config at {}; generating a plain translation", config_path.display());
        sb4_recomp::Config::default()
    };
    let entries: Vec<u32> = config.entries.iter().copied().collect();
    let hooked: Vec<u32> = config.hooks.keys().copied().collect();
    let analysis = sb4_recomp::Analysis::run_patched(dol, &entries, &hooked, &config.patches)?;
    for addr in config.hooks.keys().chain(&config.noreturn) {
        if !analysis.entries.contains_key(addr) {
            return Err(format!("{}: {addr:#010x} is not a function entry", config_path.display()).into());
        }
    }
    let options = sb4_recomp::Options { parts, config, region, ..Default::default() };
    let stats = sb4_recomp::generate(&analysis, dol.entry, out, &options)?;
    println!("Functions:      {}", stats.functions);
    println!("Instructions:   {}", stats.instructions);
    println!("Code crates:    {} (+ table crate) in {}", stats.parts, out.display());
    println!("Rust source:    {:.1} MiB", stats.source_bytes as f64 / (1 << 20) as f64);
    println!("Files written:  {} ({} unchanged)", stats.files_written, stats.files_unchanged);
    println!("Unknown direct targets: {}", stats.unknown_targets);
    println!("Hooked functions: {}", stats.hooked);
    if stats.unimplemented.is_empty() {
        println!("Unimplemented instructions: none");
    } else {
        println!("Unimplemented instructions (trap at run time):");
        for (why, n) in &stats.unimplemented {
            println!("  {n:>6}  {why}");
        }
    }
    println!("Time:           {:.2}s", started.elapsed().as_secs_f64());
    Ok(())
}

fn grep(dol: &Dol, needle: &str, limit: usize) -> AnyResult<()> {
    let mut shown = 0;
    let mut total = 0;
    for section in dol.text_sections() {
        for (addr, code) in dol.words(section) {
            if code == 0 {
                continue;
            }
            let text = Ins::new(code, addr).to_string();
            if text.contains(needle) {
                total += 1;
                if shown < limit {
                    println!("{addr:08x}  {text}");
                    shown += 1;
                }
            }
        }
    }
    println!("{total} matches");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_games_folder_is_refused_at_once() {
        let dir = std::env::temp_dir().join(format!("sb4-game-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sys")).unwrap();
        assert!(check_game_folder(&dir).is_ok(), "no boot.bin: nothing to check");
        std::fs::write(dir.join("sys").join("boot.bin"), b"SB4E01 more").unwrap();
        assert!(check_game_folder(&dir).is_ok());
        std::fs::write(dir.join("sys").join("boot.bin"), b"SB4P01 more").unwrap();
        assert!(check_game_folder(&dir).is_ok(), "Europe's");
        std::fs::write(dir.join("sys").join("boot.bin"), b"SB4K01 more").unwrap();
        let said = check_game_folder(&dir).unwrap_err().to_string();
        assert!(said.contains("SB4K01") && said.contains("Korea") && said.contains("SB4E01") && said.contains("SB4P01"), "{said}");
        assert!(check_game_folder(&dir.join("sys").join("main.dol")).is_err(), "a main.dol given by itself");
        std::fs::create_dir_all(dir.join("files")).unwrap();
        assert!(check_game_folder(&dir.join("files")).is_err(), "the files folder");
        assert!(check_game_folder(&dir.join("sys")).is_err(), "the folder main.dol is in");
        assert!(require_game("SB4E01", "x").is_ok() && require_game("RMGE01", "this disc").unwrap_err().to_string().contains("RMGE01"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_pack_step_says_how_to_try_again() {
        let note = build::hd_note(&*Box::<dyn Error>::from("the HD texture pack failed (exit code: 1)"));
        assert!(note.starts_with("note: the HD texture pack failed") && note.contains("`sb4 hd-pack`"), "{note}");
    }

    #[test]
    fn switches_take_no_value() {
        let raw: Vec<String> = ["extracted", "--no-hd", "--model", "hdcube3"].iter().map(|s| s.to_string()).collect();
        let args = parse_args(&raw).unwrap();
        assert_eq!(args.positional, ["extracted"]);
        assert!(args.flags.contains_key("no-hd"));
        assert_eq!(args.flags["model"], "hdcube3");
        assert!(parse_args(&["--no-hd".to_string()]).is_ok(), "last on the line");
        assert!(parse_args(&["--model".to_string()]).is_err(), "a flag with no value");
    }

    #[test]
    fn a_value_may_follow_an_equals_sign() {
        let say = |args: &[&str]| parse_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let args = say(&["--game=C:\\Games\\a=b.rvz", "--out=/x/FaceShip", "--accept-rust-license"]).unwrap();
        assert_eq!(args.flags["game"], "C:\\Games\\a=b.rvz", "only the first = splits");
        assert_eq!(args.flags["out"], "/x/FaceShip");
        assert!(args.flags.contains_key("accept-rust-license") && args.positional.is_empty());
        let refused = |list: &[&str]| say(list).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(refused(&["--out="]).contains("needs a value"));
        assert!(refused(&["--hd=yes"]).contains("takes no value"));
        assert!(refused(&["--gmae=x"]).contains("did you mean --game"));
    }

    #[test]
    fn a_mistyped_option_is_refused_instead_of_swallowing_the_next_one() {
        let say = |args: &[&str]| parse_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>()).err().map(|e| e.to_string());
        let error = say(&["--no-dlls", "--dry-run"]).unwrap();
        assert!(error.contains("--no-dlls") && error.contains("did you mean --no-dlss"), "{error}");
        assert!(say(&["--dry-run", "--no-dlls"]).unwrap().contains("--no-dlss"));
        assert!(say(&["--frobnicate"]).unwrap().contains("unknown option --frobnicate"));
        assert!(say(&["--model", "--dry-run"]).unwrap().contains("needs a value"), "a value that is an option");
        assert!(say(&["--model", "hdcube3", "--limit", "5", "--dry-run", "--no-dlss"]).is_none());
        assert_eq!(nearest_flag("dls"), Some("dlss"));
    }

    /// The programs of the project (the launcher, the build tools, the game and the pack builder
    /// in their own workspaces) all say the one version of the workspace, and the lock files of
    /// the other workspaces say the same of them.
    #[test]
    fn the_programs_have_one_version() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let version_of = |text: &str, section: &str| -> String {
            let after = &text[text.find(section).unwrap_or_else(|| panic!("no {section}"))..];
            let line = after.lines().find(|l| l.trim_start().starts_with("version")).unwrap();
            line.split('"').nth(1).unwrap().to_string()
        };
        let workspace = version_of(&read("Cargo.toml"), "[workspace.package]");
        assert_eq!(version_of(&read("game/app/Cargo.toml"), "[package]"), workspace, "game/app/Cargo.toml");
        assert_eq!(version_of(&read("game/android/Cargo.toml"), "[package]"), workspace, "game/android/Cargo.toml");
        assert_eq!(version_of(&read("tools/hd-pack/Cargo.toml"), "[package]"), workspace, "tools/hd-pack/Cargo.toml");
        // (A lock file's entry for a program is `name = ...` and then its version.)
        let locked = |lock: &str, name: &str| version_of(&read(lock), &format!("name = \"{name}\""));
        assert_eq!(locked("game/Cargo.lock", "sb4-game"), workspace, "game/Cargo.lock");
        assert_eq!(locked("game/Cargo.lock", "sb4-game-android"), workspace, "game/Cargo.lock");
        // The library is the program: it needs what the program needs.
        let needs = |rel: &str| read(rel).replace("\r\n", "\n").split_once("[dependencies]").unwrap().1.to_string();
        assert_eq!(needs("game/android/Cargo.toml"), needs("game/app/Cargo.toml"));
        assert_eq!(locked("tools/hd-pack/Cargo.lock", "sb4-hd-pack"), workspace, "tools/hd-pack/Cargo.lock");
        assert_eq!(locked("Cargo.lock", "sb4-launcher"), workspace, "Cargo.lock");
        assert_eq!(env!("CARGO_PKG_VERSION"), workspace);
    }

    fn options(line: &[&str]) -> AnyResult<build::Options> {
        let raw: Vec<String> = line.iter().map(|s| s.to_string()).collect();
        build_options(&parse_args(&raw)?)
    }

    #[test]
    fn each_part_is_chosen_on_the_command_line_by_name() {
        use sb4_hd::choices::{Choices, Part};
        let none = options(&["extracted"]).unwrap();
        assert_eq!(none.given, Choices::default());
        assert!(!none.no_kits && !none.sequential && !none.dry_run);
        let some = options(&["--no-hd", "--dlss", "--no-fsr", "--model", "hdcube3", "--sequential", "--dry-run", "--no-kits"]).unwrap();
        assert_eq!(some.given, Choices { hd: Some(false), fsr: Some(false), xess: None, dlss: Some(true) });
        assert_eq!(some.model.as_deref(), Some("hdcube3"));
        assert!(some.no_kits && some.sequential && some.dry_run);
        assert_eq!(options(&["--hd", "--xess"]).unwrap().given, Choices { hd: Some(true), xess: Some(true), ..Choices::default() });
        let both = options(&["--dlss", "--no-dlss"]).unwrap_err().to_string();
        assert!(both.contains("--dlss and --no-dlss together"), "{both}");
        assert!(Part::ALL.iter().all(|p| USAGE.contains(&format!("--no-{}", p.id()))), "each part is in the usage");
    }

    #[test]
    fn the_kits_command_lists_what_it_would_fetch_without_fetching() {
        // `--list` prints the kits and their sizes; a name that is no kit is refused at once.
        assert!(run(&["kits".to_string(), "--list".to_string()]).is_ok());
        let refused = run(&["kits".to_string(), "nonsense".to_string()]).unwrap_err().to_string();
        assert!(refused.contains("no kit named nonsense"), "{refused}");
    }
}
