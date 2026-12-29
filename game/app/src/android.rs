//! The game on Android: `SDLActivity` loads the game as a library (`libmain.so`) and calls
//! `SDL_main` on a thread of its own. The arguments are the activity's; `--android-home <dir>`
//! names the app's own folder, where settings, saves and the log go. The library is a package of
//! its own (`game/android`), made from the same source as the program.
use std::ffi::{c_char, c_int};
use std::process::ExitCode;
use std::sync::OnceLock;

/// The HD texture pack, where `sb4` puts it in a checkout, relative to the app's folder.
const HD_PACK: &str = "hd/pack";
const HD_PACK_VAR: &str = "SB4_HD_PACK";
const LOG_FILE: &str = "game.log";

/// The app contract this library is built for: the SDL version the APK ships, the arguments and
/// environment above, and the JNI and hook libraries. Bump it here and as `FACESHIP_LIB_CONTRACT`
/// in the app's `GameLibrary.kt` together, whenever either side changes so an old library would
/// misbehave with the new app. (1 was the fork's this began as, whose game has no touch controls.)
macro_rules! faceship_lib_contract {
    () => {
        2
    };
}

/// The app refuses a library that doesn't export `faceship_contract_v<N>` for its own N; it reads
/// only the name, never the value.
#[unsafe(export_name = concat!("faceship_contract_v", faceship_lib_contract!()))]
pub static FACESHIP_LIB_CONTRACT: u32 = faceship_lib_contract!();

static ARGS: OnceLock<Vec<String>> = OnceLock::new();

/// The activity's arguments, without those above and the program's name.
pub fn arguments() -> Vec<String> {
    ARGS.get().cloned().unwrap_or_default()
}

/// # Safety
/// `argv` holds `argc` C strings, as SDL passes them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_main(argc: c_int, argv: *const *const c_char) -> c_int {
    // SAFETY: SDL's own arguments, and nothing of the game has started yet.
    let start = unsafe { sb4_sdl::android::start(argc, argv, LOG_FILE) };
    let pack = start.home.map(|home| home.join(HD_PACK)).filter(|pack| pack.is_dir());
    if let Some(pack) = pack.filter(|_| std::env::var_os(HD_PACK_VAR).is_none()) {
        // SAFETY: before the game starts any thread of its own.
        unsafe { std::env::set_var(HD_PACK_VAR, pack) };
    }
    let _ = ARGS.set(start.args);
    if super::main() == ExitCode::SUCCESS {
        return 0;
    }
    // Not returned to the activity, which ends itself without a word of it: the launcher reads how
    // the process ended.
    std::process::exit(1)
}
