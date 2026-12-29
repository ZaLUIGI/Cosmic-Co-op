//! The start of a library SDL's Android activity runs: `SDLActivity` loads it and calls its
//! `SDL_main` on a thread of its own with the activity's arguments. An app can set neither
//! environment variables nor a working folder, and what is written to stderr goes nowhere: the
//! arguments say those, and they are put right here before anything else of the program runs. The
//! game (`game/app/src/android.rs`) and the launcher (`android/front`) both start so.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// `--android-home <dir>`: the app's own folder, where settings, saves and the log go.
const HOME_FLAG: &str = "--android-home";
/// `--android-env KEY=VALUE`: an environment variable, such as `LANG` or one of the game's
/// `SB4_*` switches.
const ENV_FLAG: &str = "--android-env";

/// What the activity started the library with.
pub struct Start {
    /// The app's own folder.
    pub home: Option<PathBuf>,
    /// The other arguments, without the program's name.
    pub args: Vec<String>,
}

unsafe extern "C" {
    fn dup2(from: c_int, to: c_int) -> c_int;
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// Reads `SDL_main`'s arguments and does what they say of the program's surroundings; what it
/// prints goes to `log` in the app's folder from here on.
///
/// # Safety
/// `argv` holds `argc` C strings, as SDL passes them, and nothing of the program has started a
/// thread yet.
pub unsafe fn start(argc: c_int, argv: *const *const c_char, log: &str) -> Start {
    let mut args: Vec<String> = (0..usize::try_from(argc).unwrap_or(0))
        .map(|i| unsafe { *argv.add(i) })
        .filter(|p| !p.is_null())
        .map(|p| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        .skip(1)
        .collect();
    let mut taken = |flag: &str| {
        let at = args.iter().position(|a| a == flag)?;
        let value = args.get(at + 1).cloned();
        args.drain(at..(at + 2).min(args.len()));
        Some(value)
    };
    let home = taken(HOME_FLAG).flatten().map(PathBuf::from);
    if let Some(home) = &home {
        set_home(home, log);
    }
    while let Some(pair) = taken(ENV_FLAG) {
        if let Some((key, value)) = pair.as_deref().and_then(|p| p.split_once('=')) {
            // SAFETY: no other thread of the program's yet, as the caller says.
            unsafe { std::env::set_var(key, value) };
        }
    }
    Start { home, args }
}

/// Settings follow `XDG_CONFIG_HOME`, and Android drops stderr: both go to the app's folder.
fn set_home(home: &Path, log: &str) {
    let _ = std::fs::create_dir_all(home.join("tmp"));
    // SAFETY: as in `start`.
    unsafe {
        std::env::set_var("HOME", home);
        std::env::set_var("XDG_CONFIG_HOME", home);
        std::env::set_var("TMPDIR", home.join("tmp"));
    }
    let _ = std::env::set_current_dir(home);
    match open_log(&home.join(log)) {
        Ok((file, made_anew)) => {
            // SAFETY: both descriptors are open; the file stays open as stdout and stderr.
            unsafe {
                dup2(file.as_raw_fd(), 1);
                dup2(file.as_raw_fd(), 2);
            }
            if let Some(e) = made_anew {
                say!("[log] {log} could not be written ({e}), so it was made anew: copied in by another user?");
            }
        }
        // Nothing the program says reaches a file, so the system log hears why.
        Err(e) => system_log(&format!("{log} could not be opened in {}: {e}; what is said there is lost", home.display())),
    }
}

/// Opens the log afresh. One the app cannot write (copied in over USB or adb, owned by another
/// user) is deleted and made again, which its folder allows; `Some` says why it was.
fn open_log(path: &Path) -> io::Result<(File, Option<io::Error>)> {
    match File::create(path) {
        Ok(file) => Ok((file, None)),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            std::fs::remove_file(path)?;
            File::create(path).map(|file| (file, Some(e)))
        }
        Err(e) => Err(e),
    }
}

/// A warning in the system log (logcat), for when there is no log of the app's to say it in.
pub fn system_log(text: &str) {
    const ANDROID_LOG_WARN: c_int = 5;
    let Ok(text) = std::ffi::CString::new(text) else { return };
    // SAFETY: both are NUL-terminated strings that outlive the call.
    unsafe { __android_log_write(ANDROID_LOG_WARN, c"FaceShip".as_ptr(), text.as_ptr()) };
}

/// This thread's `JNIEnv`, as SDL attached it to Java.
pub fn java_env() -> Result<*mut c_void, String> {
    // SAFETY: declared as SDL's headers declare it.
    let env = unsafe { crate::function::<unsafe extern "C" fn() -> *mut c_void>(b"SDL_GetAndroidJNIEnv\0")?() };
    if env.is_null() { Err(format!("this thread is not one of Java's: {}", crate::error())) } else { Ok(env) }
}
