//! `libfaceship_front.so`: the launcher as the Android app's home screen. The app's `HomeActivity`
//! is SDL's activity, which loads this library and calls `SDL_main`; what the launcher then opens
//! is the launcher of the other systems, drawn from the player's own game files. What only Android
//! gives out is asked of the app's `LauncherHost` ([`java`]).
//!
//! 7z and rar mods are unpacked here too, by this library's own readers.
#![deny(unsafe_op_in_unsafe_fn)]

use sb4_launcher::mod_install::Format;
use std::path::Path;

#[cfg(target_os = "android")]
mod java;
mod rar;
mod sevenz;

/// What `mod_install` runs a program of the system's for elsewhere.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn unpack(archive: &Path, format: Format, to: &Path, stop: &dyn Fn() -> bool) -> Result<(), String> {
    match format {
        Format::Rar => rar::unpack(archive, to, stop),
        _ => sevenz::unpack(archive, to, stop),
    }
}

#[cfg(target_os = "android")]
mod start {
    use super::java;
    use sb4_launcher::app::{Options, run};
    use sb4_launcher::host::{Calls, Host};
    use std::ffi::{c_char, c_int};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;

    /// What the launcher says as it runs, beside the game's `game.log`.
    const LOG_FILE: &str = "launcher.log";

    /// # Safety
    /// `argv` holds `argc` C strings, as SDL passes them.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn SDL_main(argc: c_int, argv: *const *const c_char) -> c_int {
        // SAFETY: SDL's own arguments, and nothing of the launcher has started yet.
        let start = unsafe { sb4_sdl::android::start(argc, argv, LOG_FILE) };
        let ran = catch_unwind(AssertUnwindSafe(|| {
            let home = start.home.ok_or("the app did not say where its folder is")?;
            let app = Arc::new(java::App::here()?);
            Ok::<_, String>(launch(Host::new(home, app.clone()), app))
        }));
        match ran {
            Ok(Ok(code)) => code,
            Ok(Err(why)) => failed(&why),
            Err(_) => failed("the launcher failed before it began"),
        }
    }

    fn failed(why: &str) -> c_int {
        eprintln!("[launcher] {why}");
        sb4_sdl::android::system_log(&format!("the launcher could not start: {why}"));
        1
    }

    /// Runs the launcher until it is closed. What ends it otherwise is said in the system's own box:
    /// there may be nothing of the game's to draw it with.
    fn launch(host: Host, app: Arc<java::App>) -> c_int {
        // An import the app was closed during is finished, or cleared away, before anything reads
        // the game's files.
        if let Err(why) = app.call("recover", &[]) {
            eprintln!("[launcher] the last import could not be put right: {why}");
        }
        sb4_launcher::mod_install::unpack_with(super::unpack);
        let options = Options { host: Some(host.clone()), ..Options::default() };
        let why = match catch_unwind(AssertUnwindSafe(|| run(options))) {
            Ok(Ok(())) => return 0,
            Ok(Err(why)) => why,
            // (Its message is in the log, where the panic wrote it.)
            Err(panic) => panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default(),
        };
        eprintln!("[launcher] ended: {why}");
        host.ask("FaceShip", &why, &["OK"]);
        1
    }
}
