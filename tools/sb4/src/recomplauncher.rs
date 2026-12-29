//! RecompLauncher's two steps (recomplauncher.com, which lists recompilations and installs their
//! releases): `sb4 prepare`, the setup step it runs once the player has picked their copy of the
//! game, and `sb4 play`, what its Play button starts. Both are the setup program's, which the
//! release's `FaceShip-<version>-<system>` archive holds as `FaceShip`, with `recomplauncher.json`
//! beside it: the file that says how they are run.
//!
//! The setup step runs with no window and nobody to answer: everything comes from its arguments
//! and RecompLauncher's variables, and FaceShip goes in the game's data folder it gives
//! (`RECOMPLAUNCHER_DATA`, the folder `recompdata` beside the program). It is setup itself, run
//! with every question answered: what setup would install first (Rust, and on Windows Microsoft's
//! C++ build tools) is installed only where its licence was accepted on RecompLauncher's setup
//! screen, and where one is missing and not accepted the step says which, last, in words the
//! player can act on. As it works it prints `progress <0-1> <what>`, the lines the launcher shows
//! as its bar, from what setup prints; a copy of the game or a key that will not do is told as
//! `wrong-input <input> <why>`, which takes the player back to that pick. Once the build is whole
//! it writes `faceship-built.txt` in the data folder (the step's `done`), and run again for the
//! same release and parts it says `progress 1 Already built` and builds nothing.

use crate::progress::Progress;
use crate::{Args, build, setup};
use sb4_hd::choices::Part;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitCode, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The file in the data folder that says a build is whole, and what it was built from.
const STAMP: &str = "faceship-built.txt";

/// The folder FaceShip is built in, in the data folder.
const FOLDER: &str = "FaceShip";

/// The variable RecompLauncher names the game's data folder (`{data}`) by, for its steps and the game.
const DATA: &str = sb4_settings::LAUNCHER_DATA;

/// The game's data folder RecompLauncher gives, when it started this program.
fn data_dir() -> Option<PathBuf> {
    std::env::var_os(DATA).filter(|v| !v.is_empty()).map(|data| setup::absolute(Path::new(&data)))
}

/// The game's program in FaceShip's folder, as the build makes it: on macOS the app's.
fn game_program(root: &Path) -> PathBuf {
    let app = root.join("target").join("release").join(sb4_settings::product::MAC_APP).join("Contents").join("MacOS").join("sb4-game");
    if cfg!(target_os = "macos") && app.is_file() {
        return app;
    }
    build::game_programs(root).program()
}

/// Prints a line RecompLauncher reads as its bar: how far, and what is being done.
fn progress(fraction: f32, what: &str) {
    println!("progress {} {what}", if fraction >= 1.0 { "1".to_string() } else { format!("{:.3}", fraction.clamp(0.0, 1.0)) });
}

/// A sentence for the player: a capital first, a full stop last.
fn sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Tells RecompLauncher that the input `id` will not do, and why: the reason first as a line of
/// its own (which the launcher shows where it does not know the input), then the line that takes
/// the player back to that pick. The step then ends, unsuccessfully.
fn wrong_input(id: &str, why: &str) -> ExitCode {
    let why = sentence(why);
    println!("error: {why}");
    println!("wrong-input {id} {why}");
    ExitCode::FAILURE
}

/// Each kit: the flag that accepts its maker's licence, and its name.
const KIT_LICENCES: [(Part, &str); 3] = [(Part::Dlss, "accept-nvidia-license"), (Part::Fsr, "accept-amd-license"), (Part::Xess, "accept-intel-license")];

/// The optional parts as the setup step builds them: the HD texture pack when asked for, and each
/// upscaler kit (where this system takes it) only when asked for with its maker's licence
/// accepted, as the ticks on RecompLauncher's setup screen give them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Parts([bool; 4]);

impl Parts {
    fn from(args: &Args) -> Parts {
        let on = |flag: &str| args.flags.contains_key(flag);
        Parts(Part::ALL.map(|part| match KIT_LICENCES.iter().find(|(kit, _)| *kit == part) {
            Some((_, licence)) => build::kit_here(part) && on(part.id()) && on(licence),
            None => on(part.id()),
        }))
    }

    fn has(self, part: Part) -> bool {
        Part::ALL.iter().position(|p| *p == part).is_some_and(|at| self.0[at])
    }

    /// The parts as setup's options: each that this system offers, on or off, so that nothing
    /// chosen before is kept.
    fn flags(self) -> Vec<String> {
        Part::ALL.into_iter().filter(|part| build::offered_here(*part)).map(|part| format!("--{}{}", if self.has(part) { "" } else { "no-" }, part.id())).collect()
    }
}

/// What a whole build was made from: this release (its version and the source it carries), the
/// system, the version of the game (its ID), and the parts. A build stamped the same needs
/// nothing done.
fn stamp(source: &str, game: &str, parts: Parts) -> String {
    let mut text = format!("FaceShip {}\nsource {source}\nsystem {}-{}\ngame {game}\n", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    for part in Part::ALL {
        text.push_str(&format!("{} {}\n", part.id(), if parts.has(part) { "yes" } else { "no" }));
    }
    text
}

/// `sb4 prepare`, RecompLauncher's setup step: the exit code is 0 once FaceShip is built.
pub(crate) fn prepare(args: &Args) -> ExitCode {
    match prepare_in(args) {
        Ok(code) => code,
        Err(e) => {
            println!("error: {}", sentence(&e));
            ExitCode::FAILURE
        }
    }
}

fn prepare_in(args: &Args) -> Result<ExitCode, String> {
    if !setup::is_setup_program() {
        return Err("`sb4 prepare` is the release's setup program's (RecompLauncher's setup step): a checkout is built with `sb4 build`".into());
    }
    if !args.positional.is_empty() {
        return Err(format!("`sb4 prepare` takes the game as --game=<file>, not {}", args.positional.join(" ")));
    }
    let out = match (args.flags.get("out"), data_dir()) {
        (Some(out), _) => setup::absolute(Path::new(out)),
        (None, Some(data)) => data.join(FOLDER),
        (None, None) => return Err("say where FaceShip goes: --out=<folder> (RecompLauncher gives its game folder as RECOMPLAUNCHER_DATA)".into()),
    };
    let data = data_dir().or_else(|| out.parent().map(Path::to_path_buf)).ok_or("--out needs a folder that is in another one")?;
    progress(0.0, "Checking your copy of the game");

    // The copy of the game, and its key, before anything is done.
    let game = args.flags.get("game").map(|game| setup::absolute(Path::new(game)));
    let mut key = args.flags.get("common-key").map(|key| setup::absolute(Path::new(key)));
    // (Which version of the game the build is for: the copy picked, or the one in the folder.
    // Another version picked later is another build, never "Already built".)
    let version = match &game {
        Some(path) => setup::inspect(path).ok().map(|found| found.region),
        None => setup::game_in_use(&out).map(|(region, _)| region),
    };
    match &game {
        Some(path) => match setup::inspect(path).map(|found| found.game) {
            Err(e) => return Ok(wrong_input("game", &e)),
            Ok(setup::Game::Folder(_)) => key = None,
            Ok(setup::Game::Image(image)) => match setup::needs_key(&image) {
                Err(e) => return Ok(wrong_input("game", &format!("{} can't be read as a disc image: {e}", image.display()))),
                Ok(false) => key = None,
                Ok(true) => match &key {
                    Some(file) => {
                        if let Err(e) = setup::check_key_file(&image, file) {
                            return Ok(wrong_input("key", &e));
                        }
                    }
                    None => match setup::find_key_file(&image) {
                        Some(found) => key = Some(found),
                        None => {
                            return Ok(wrong_input(
                                "key",
                                "this disc image keeps the game encrypted, and reading it needs the Wii's common key: pick the key file \
                                 (16 bytes, or 32 hex digits in a text file). An RVZ or WIA image made with Dolphin needs none",
                            ));
                        }
                    },
                },
            },
        },
        // Set up again without the copy (RecompLauncher passes it only when it is picked): from
        // the game's files kept in FaceShip's folder.
        None => {
            key = None;
            if setup::games_in(&out).is_empty() {
                return Ok(wrong_input("game", "FaceShip's copy of the game's files is not in its folder any more: pick your copy of the game again"));
            }
        }
    }

    let parts = Parts::from(args);
    for (part, licence) in KIT_LICENCES {
        if build::kit_here(part) && args.flags.contains_key(part.id()) && !args.flags.contains_key(licence) {
            println!("note: {} is not fetched: its maker's licence was not accepted (--{licence})", part.title());
        }
    }
    let stamp_file = data.join(STAMP);
    let stamp = stamp(&setup::source_id().unwrap_or_default(), version.map_or("-", |region| region.game_id()), parts);
    let has_version = version.is_some_and(|region| setup::games_in(&out).iter().any(|(have, _)| *have == region));
    if std::fs::read_to_string(&stamp_file).is_ok_and(|text| text == stamp) && game_program(&out).is_file() && has_version {
        progress(1.0, "Already built");
        return Ok(ExitCode::SUCCESS);
    }

    // What setup would install first, each only with its licence accepted: nothing is installed
    // that the player did not tick on RecompLauncher's setup screen.
    let needs = setup::planned_installs().map_err(|e| e.to_string())?;
    let accepted = |flag: &str| args.flags.contains_key(flag);
    if needs.list.iter().any(setup::Install::is_rust) && !accepted("accept-rust-license") {
        return Err("FaceShip is built on this PC with Rust, which setup installs with Rust's own installer (about 1.5 GB, from rust-lang.org) once \
                    its licence is accepted: turn on \"Rust\" on the setup screen, then set up again (by hand: --accept-rust-license)"
            .into());
    }
    // (What else setup installs by itself goes ahead, and is said first: Linux's packages ask for
    // the password in the desktop's own window, macOS opens Apple's installer of its tools.)
    if needs.list.iter().any(|install| !install.is_rust() && !install.is_microsoft()) {
        println!("note: setup also installs what this system's build needs and lacks (it may ask for your password, or open the system's own installer)");
    }
    if needs.list.iter().any(setup::Install::is_microsoft) && !accepted("accept-microsoft-license") {
        return Err(format!(
            "building needs Microsoft's C++ build tools, which setup installs with Microsoft's own installer (about 5 GB; Windows asks to \
             allow it) once Microsoft's licence ({}) is accepted: turn on \"Microsoft's C++ build tools\" on the setup screen, then set up \
             again (by hand: --accept-microsoft-license)",
            setup::MICROSOFT_LICENCE
        ));
    }

    // A build that is cut short never looks whole: the stamp goes first, and comes back at the end.
    match std::fs::remove_file(&stamp_file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{} could not be removed: {e}", stamp_file.display())),
        _ => {}
    }
    std::fs::create_dir_all(&data).map_err(|e| format!("{} could not be made: {e}", data.display()))?;

    let exe = std::env::current_exe().map_err(|e| format!("this program's own file was not found: {e}"))?;
    let mut command = build::command(&exe);
    // (Setup with its questions answered: `--yes` agrees to the installs looked at above, which
    // the licences accepted cover. No shortcuts, no entry in Steam or the desktop's menu, and no
    // launcher started: RecompLauncher is how this copy is started.)
    command.args(["setup", "--yes", "--no-start", "--no-shortcuts", "--no-desktop", "--no-steam", "--out"]).arg(&out);
    command.args(parts.flags());
    if let Some(key) = &key {
        command.arg("--common-key").arg(key);
    }
    if let Some(game) = &game {
        command.arg(game);
    }
    command
        // The player's own Rust settings, for their own projects: not this build's.
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (status, said_why) = relay(command, parts.has(Part::Hd))?;
    if !status.success() {
        if !said_why {
            println!("error: setup stopped ({status}) without saying why: its full log is above");
        }
        return Ok(exit_with(status));
    }
    if !game_program(&out).is_file() {
        return Err(format!("setup ended, but the game's program is not in {}: set up again", out.display()));
    }
    std::fs::write(&stamp_file, stamp).map_err(|e| format!("{} could not be written: {e}", stamp_file.display()))?;
    progress(1.0, "Ready to play");
    Ok(ExitCode::SUCCESS)
}

/// What the setup step's work sends from its threads.
enum Said {
    Line(String),
    /// One of its two streams ended.
    End,
    Exit(std::io::Result<ExitStatus>),
}

/// Runs setup's work, printing what it prints (but its bare percentages) and the progress lines
/// made from it: one when the step changes, one when the bar moves (at most each second), and one
/// every ten seconds at least, so that a long quiet part (the HD pack) is never taken as stuck.
/// Gives how it ended, and whether it said why (an `error:` line).
fn relay(mut command: std::process::Command, hd: bool) -> Result<(ExitStatus, bool), String> {
    let mut child = command.spawn().map_err(|e| format!("setup could not start: {e}"))?;
    let (send, said) = mpsc::channel();
    let streams: Vec<Box<dyn Read + Send>> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut open = streams.len();
    for stream in streams {
        let send = send.clone();
        std::thread::spawn(move || read_lines(stream, &send));
    }
    {
        let send = send.clone();
        std::thread::spawn(move || {
            let _ = send.send(Said::Exit(child.wait()));
        });
    }
    drop(send);

    let mut work = Progress::new(hd);
    let mut told: Option<(String, String, Instant)> = None;
    let mut exit = None;
    let mut ended_at = None;
    loop {
        // What it printed last, before its end is told: a program it left running may hold the
        // output open, so that is not waited for long.
        if exit.is_some() && (open == 0 || ended_at.is_some_and(|at: Instant| at.elapsed() > Duration::from_secs(2))) {
            break;
        }
        match said.recv_timeout(Duration::from_millis(250)) {
            Ok(Said::Line(line)) => {
                if !is_percentage(&line) && !line.trim().is_empty() {
                    let line = line.trim_end();
                    // Never one of RecompLauncher's own lines by chance.
                    let theirs = line.starts_with("progress ") || line.starts_with("wrong-input ");
                    println!("{}{line}", if theirs { "  " } else { "" });
                }
                work.line(&line);
            }
            Ok(Said::End) => open -= 1,
            Ok(Said::Exit(status)) => {
                exit = Some(status);
                ended_at = Some(Instant::now());
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if exit.is_none() {
            tell(&work, &mut told);
        }
    }
    let _ = std::io::stdout().flush();
    let status = exit.unwrap_or_else(|| Err(std::io::Error::other("its end was not told"))).map_err(|e| format!("setup's work could not be followed: {e}"))?;
    Ok((status, work.error.is_some()))
}

/// Sends what `stream` prints, line by line (a line ends at a carriage return too: setup's
/// percentages), then that it has ended.
fn read_lines(mut stream: Box<dyn Read + Send>, send: &mpsc::Sender<Said>) {
    let mut pending = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let n = match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &byte in &buffer[..n] {
            if byte == b'\n' || byte == b'\r' {
                let _ = send.send(Said::Line(String::from_utf8_lossy(&pending).into_owned()));
                pending.clear();
            } else {
                pending.push(byte);
            }
        }
    }
    if !pending.is_empty() {
        let _ = send.send(Said::Line(String::from_utf8_lossy(&pending).into_owned()));
    }
    let _ = send.send(Said::End);
}

/// A line that is only a percentage (`  45%`), which setup prints as it copies the game's files:
/// it moves the bar, and is not a line for the log.
fn is_percentage(line: &str) -> bool {
    line.trim().strip_suffix('%').is_some_and(|n| n.trim().parse::<f32>().is_ok())
}

/// The step being done, as the bar's text: without the folders it is about.
fn step_text(stage: &str) -> String {
    let short = stage.split(" (").next().unwrap_or(stage).trim();
    match short {
        "" => "Starting".into(),
        // Not done until the step's own end.
        "Done" => "Finishing".into(),
        other => other.into(),
    }
}

/// Prints a progress line when one is due.
fn tell(work: &Progress, told: &mut Option<(String, String, Instant)>) {
    // The bar never says done before the work has ended.
    let value = format!("{:.3}", work.shown().min(0.99));
    let text = step_text(&work.stage);
    let due = match told {
        None => true,
        Some((was_value, was_text, at)) => *was_text != text || (*was_value != value && at.elapsed() >= Duration::from_secs(1)) || at.elapsed() >= Duration::from_secs(10),
    };
    if due {
        println!("progress {value} {text}");
        *told = Some((value, text, Instant::now()));
    }
}

/// The exit code of a program that ended unsuccessfully, as this program's: its own code (on
/// Linux and macOS a signal's as a shell gives it, 128 and the signal), never 0.
fn failure_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return if code == 0 { 1 } else { code };
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

/// Ends with setup's own code, its `error:` line being the last that was printed.
fn exit_with(status: ExitStatus) -> ExitCode {
    let code = failure_code(status);
    ExitCode::from(u8::try_from(code).ok().filter(|code| *code != 0).unwrap_or(1))
}

/// `play`'s own options (`--out=<folder>` first), and the rest: the player's launch options, for
/// the game as they are.
fn split_play_args(raw: &[String]) -> (Option<PathBuf>, &[String]) {
    let mut rest = raw;
    let mut out = None;
    loop {
        match rest {
            [first, more @ ..] if first.starts_with("--out=") && first.len() > "--out=".len() => {
                out = Some(PathBuf::from(&first["--out=".len()..]));
                rest = more;
            }
            [first, folder, more @ ..] if first == "--out" => {
                out = Some(PathBuf::from(folder));
                rest = more;
            }
            _ => return (out, rest),
        }
    }
}

/// `sb4 play`, RecompLauncher's start step: the game built by `sb4 prepare`, with its settings and
/// the game's saves (`nand`) in the data folder and what it prints in `logs/game.log` there (the
/// one before as `game.previous.log`), waited for; its exit code is this program's.
pub(crate) fn play(raw: &[String]) -> ExitCode {
    let (out, options) = split_play_args(raw);
    let Some(out) = out.map(|out| setup::absolute(&out)).or_else(|| data_dir().map(|data| data.join(FOLDER))) else {
        eprintln!("error: say where FaceShip is: --out=<folder> (RecompLauncher gives its game folder as RECOMPLAUNCHER_DATA)");
        return ExitCode::FAILURE;
    };
    let data = data_dir().or_else(|| out.parent().map(Path::to_path_buf)).unwrap_or_else(|| out.clone());
    let logs = data.join("logs");
    let log = logs.join("game.log");
    let opened = std::fs::create_dir_all(&logs).and_then(|()| {
        if log.is_file() {
            std::fs::rename(&log, logs.join("game.previous.log"))?;
        }
        std::fs::File::create(&log)
    });
    let mut file = match opened {
        Ok(file) => file,
        Err(e) => {
            eprintln!("error: {} could not be written: {e}", log.display());
            return ExitCode::FAILURE;
        }
    };
    // Why the game did not start, in its log (which goes with RecompLauncher's crash report) too.
    let fail = |file: &mut std::fs::File, why: String| {
        let why = sentence(&why);
        let _ = writeln!(file, "error: {why}");
        eprintln!("error: {why}");
        ExitCode::FAILURE
    };
    let program = game_program(&out);
    if !program.is_file() {
        return fail(&mut file, format!("FaceShip is not built in {}: set it up again (in RecompLauncher: Set Up Your Game Copy)", out.display()));
    }
    let (stdout, stderr) = match (file.try_clone(), file.try_clone()) {
        (Ok(stdout), Ok(stderr)) => (stdout, stderr),
        (Err(e), _) | (_, Err(e)) => return fail(&mut file, format!("{} could not be shared with the game: {e}", log.display())),
    };
    let mut command = build::command(&program);
    // The data folder is the game's settings folder (its settings, caches and crash reports), as
    // RECOMPLAUNCHER_DATA (also when this was started by hand, with --out): not --settings, which
    // wants the file to be there, and on the first start it is not yet.
    command.env(DATA, &data).arg("--nand").arg(data.join("nand"));
    if let Some((_, disc)) = setup::game_in_use(&out) {
        command.arg("--disc").arg(disc);
    }
    command.args(options).stdin(Stdio::null()).stdout(stdout).stderr(stderr);
    if let Some(dir) = program.parent() {
        command.current_dir(dir);
    }
    match command.status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        // The game's own code, all of it (on Windows a crash's is far past 255).
        Ok(status) => std::process::exit(failure_code(status)),
        Err(e) => fail(&mut file, format!("the game could not start ({}): {e}", program.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn args(flags: &[&str]) -> Args {
        Args { positional: Vec::new(), flags: flags.iter().map(|flag| (flag.to_string(), String::new())).collect::<HashMap<_, _>>() }
    }

    #[test]
    fn a_kit_comes_only_with_its_licence() {
        let parts = Parts::from(&args(&["hd", "dlss", "fsr", "accept-amd-license", "accept-intel-license"]));
        assert!(parts.has(Part::Hd));
        assert!(!parts.has(Part::Dlss), "NVIDIA's licence was not accepted");
        assert_eq!(parts.has(Part::Fsr), build::kit_here(Part::Fsr));
        assert!(!parts.has(Part::Xess), "XeSS was not asked for");
        let flags = parts.flags();
        assert_eq!(flags[0], "--hd");
        // (Each kit this system takes is switched on or off; one it does not take is not named.)
        for (part, on) in [(Part::Fsr, true), (Part::Xess, false), (Part::Dlss, false)] {
            let named = format!("--{}{}", if on && build::kit_here(part) { "" } else { "no-" }, part.id());
            assert_eq!(flags.contains(&named), build::offered_here(part), "{flags:?}");
        }
        assert_eq!(Parts::from(&args(&[])).flags()[0], "--no-hd");
    }

    #[test]
    fn a_build_is_known_by_its_release_and_parts() {
        let none = Parts([false; 4]);
        let hd = Parts([true, false, false, false]);
        assert_eq!(stamp("abc", "SB4E01", none), stamp("abc", "SB4E01", none));
        assert_ne!(stamp("abc", "SB4E01", none), stamp("abd", "SB4E01", none), "another release");
        assert_ne!(stamp("abc", "SB4E01", none), stamp("abc", "SB4E01", hd), "another part");
        assert_ne!(stamp("abc", "SB4E01", none), stamp("abc", "SB4P01", none), "another version of the game");
        assert!(stamp("abc", "SB4E01", hd).starts_with(&format!("FaceShip {}\n", env!("CARGO_PKG_VERSION"))));
        assert!(stamp("abc", "SB4E01", hd).contains("\nhd yes\n") && stamp("abc", "SB4E01", hd).contains("\ndlss no\n"));
    }

    #[test]
    fn the_bar_reads_what_setup_prints() {
        assert!(is_percentage("  45%") && is_percentage("100%"));
        assert!(!is_percentage("Building 45% of it") && !is_percentage("%") && !is_percentage(""));
        assert_eq!(step_text("Building the launcher and the game (target/release, game/target/release)"), "Building the launcher and the game");
        assert_eq!(step_text(""), "Starting");
        assert_eq!(step_text("Done"), "Finishing");
        assert_eq!(sentence("that key does not open this disc image"), "That key does not open this disc image.");
        assert_eq!(sentence("Already said. "), "Already said.");
    }

    #[test]
    fn play_passes_the_players_options_on_as_they_are() {
        let raw = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let given = raw(&["--out=/games/FaceShip/recompdata/FaceShip", "--mute", "--window", "800x600"]);
        let (out, rest) = split_play_args(&given);
        assert_eq!(out, Some(PathBuf::from("/games/FaceShip/recompdata/FaceShip")));
        assert_eq!(rest, raw(&["--mute", "--window", "800x600"]));
        let given = raw(&["--out", "/a", "--mute", "--out=/b"]);
        let (out, rest) = split_play_args(&given);
        assert_eq!(out, Some(PathBuf::from("/a")));
        assert_eq!(rest, raw(&["--mute", "--out=/b"]), "only play's own, first, are taken");
        let given = raw(&["--mute"]);
        assert_eq!(split_play_args(&given), (None, &given[..]));
        let given = raw(&["--out="]);
        assert_eq!(split_play_args(&given).0, None, "no folder");
    }

    #[test]
    fn a_failure_is_never_success() {
        #[cfg(windows)]
        let (failed, crashed) = {
            use std::os::windows::process::ExitStatusExt;
            (ExitStatus::from_raw(2), ExitStatus::from_raw(0xC000_0005))
        };
        #[cfg(unix)]
        let (failed, crashed) = {
            use std::os::unix::process::ExitStatusExt;
            (ExitStatus::from_raw(2 << 8), ExitStatus::from_raw(11))
        };
        assert_eq!(failure_code(failed), 2);
        #[cfg(windows)]
        assert_eq!(failure_code(crashed) as u32, 0xC000_0005);
        #[cfg(unix)]
        assert_eq!(failure_code(crashed), 128 + 11, "a segmentation fault");
        assert_eq!(exit_with(failed), ExitCode::from(2));
    }
}
