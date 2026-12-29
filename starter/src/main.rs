//! Starts the game. While its files or its program are missing it opens the launcher instead,
//! which takes the files out of the player's disc image.

#![windows_subsystem = "windows"]

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use sb4_settings::{GameSource, Settings, product};

const GAME: &str = "sb4-game";
const LAUNCHER: &str = "sb4-launcher";

fn main() {
    if let Err(problem) = run() {
        tell(&problem);
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let this = std::env::current_exe().map_err(|e| e.to_string())?;
    let here = this.parent().ok_or("this program is in no folder")?;
    // In the main folder, in its `target/release`, or beside the player's programs.
    let files = here.join(product::FILES_DIR);
    let above = here.parent().and_then(Path::parent);
    let checkout = [Some(here), Some(&*files), above].into_iter().flatten().find(|root| root.join("game").join("sb4.cfg").is_file());
    let program = |name: &str, built: &str| {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let places = [Some(here.join(&file)), checkout.map(|root| root.join(built).join(&file))];
        places.into_iter().flatten().find(|path| path.is_file())
    };

    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let given = args.iter().position(|arg| arg == "--settings").and_then(|at| args.get(at + 1));
    let settings = given.map_or_else(Settings::default_path, PathBuf::from);
    let Some(game) = program(GAME, "game/target/release").filter(|_| has_files(&settings, checkout)) else {
        let launcher = program(LAUNCHER, "target/release").ok_or("The game isn't set up yet, and its launcher is missing.")?;
        return Command::new(&launcher).env(sb4_settings::STARTER, &this).args(given.map(|path| ["--settings".into(), path.clone()]).into_iter().flatten()).spawn().map(drop).map_err(|e| format!("The launcher could not be started: {e}"));
    };

    let folder = settings.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    // Two games at once would write the same save.
    let lock = File::create(folder.join("running.lock")).map_err(|e| format!("{}: {e}", folder.display()))?;
    if let Err(TryLockError::WouldBlock) = lock.try_lock() {
        return Err("The game is already running.".into());
    }
    let log = folder.join("game.log");
    let ended = start(Command::new(&game).args(&args).env(sb4_settings::STARTER, &this), &game, &log).map_err(|e| format!("The game could not be started: {e}"))?;
    // It ends with 2 when it was told to stop after a time.
    match ended.code() {
        Some(0 | 2) => Ok(()),
        _ => Err(format!("The game stopped unexpectedly. What happened is in {}.", log.display())),
    }
}

/// The extracted game is where the settings say, or in the checkout.
fn has_files(settings: &Path, checkout: Option<&Path>) -> bool {
    let chosen = match Settings::load_from(settings).ok().and_then(|settings| settings.game.source()) {
        Some(GameSource::Extracted(folder)) => Some(folder),
        _ => None,
    };
    let places = [chosen, checkout.map(|root| root.join("extracted"))];
    places.into_iter().flatten().any(|folder| [folder.join("DATA"), folder].iter().any(|base| base.join("sys/main.dol").is_file()))
}

/// Runs the game without a console, its messages going to `log`.
fn start(command: &mut Command, game: &Path, log: &Path) -> std::io::Result<ExitStatus> {
    let log = File::create(log)?;
    command.stdout(log.try_clone()?).stderr(log);
    if let Some(folder) = game.parent() {
        command.current_dir(folder);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.status()
}

#[cfg(windows)]
fn tell(problem: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(window: *mut std::ffi::c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    const WARNING: u32 = 0x30;
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(problem), wide(product::NAME));
    // SAFETY: both texts end in a zero and outlive the call.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), WARNING) };
}

#[cfg(not(windows))]
fn tell(problem: &str) {
    eprintln!("{}: {problem}", product::NAME);
}
