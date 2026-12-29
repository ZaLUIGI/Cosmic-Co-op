//! Steam's desktop controls, kept out of the game: while Steam runs, a Steam Controller is also
//! a mouse and keyboard in Steam's desktop layout (its right trackpad moves the cursor, its
//! triggers click, its buttons press keys, X brings up Steam's keyboard). The game reads the
//! controller itself (`crate::sdl`), so those would count twice: the left trigger crouching and
//! spinning (the mouse's right button), the right one jumping and shooting, the pointer jumping
//! to the cursor.
//!
//! Two things keep them out:
//!
//! - Once a Steam Controller is open, Steam is told to use a game's layout for its controllers
//!   instead of its desktop one, with its link `steam://forceinputappid/<app>`, and told to go
//!   back (its desktop layout's number, 413080, then `0`) when the game ends. For an app Steam
//!   does not start, a game layout makes nothing of the controller at all: no mouse, no keys, no
//!   keyboard on the screen, and no virtual Xbox pad either (tried with Spacewar, Steam's own
//!   test app 480, Dec 2026). Only while Steam runs: the link would start it otherwise. Not
//!   undone before the end, whether the game is behind another window or the controller sleeps:
//!   following a link takes the foreground from the game for a moment, so doing so sent Steam
//!   back and forth (tried, Dec 2026). For the same reason no link is followed while the game has
//!   given the screen a display mode of its own: losing the foreground there minimises it.
//! - Until the layout has been changed for [`TAKES`], and for as long as it cannot be, injected
//!   mouse and keyboard input is swallowed while the game's window is in front, before any window
//!   sees it, by low-level hooks on a thread of their own: Windows marks every input a program
//!   injects (`LLMHF_INJECTED`, `LLKHF_INJECTED`), and a real mouse or keyboard's never is
//!   (Steam's desktop layout watched with such a hook, Dec 2026: the controller's every move and
//!   click injected, a mouse's none). No longer than that, as a remote desktop, a remapped key and
//!   a keyboard on the screen are injected input too.
//!
//! A layout Steam is told to use outlasts the game that said so, over the player's desktop and
//! every game Steam starts. So a note beside the settings says it has been told, for as long as it
//! has: a game that crashed or was killed leaves the note, and the launcher (when the game has
//! ended, and when it starts) or the next game puts Steam back (`put_back`).
//!
//! A game Steam itself started is left alone: the player's own layout for it is what they chose,
//! and Steam then hides the controller from SDL. With no Steam Controller, or once the game has
//! ended, Steam's controls work as ever.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock, mpsc};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, LPARAM, LRESULT, STILL_ACTIVE, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, SW_SHOWNOACTIVATE, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_LBUTTONUP, WM_MBUTTONUP, WM_QUIT, WM_RBUTTONUP,
    WM_XBUTTONUP,
};

/// The game's window is in front.
static FOCUSED: AtomicBool = AtomicBool::new(false);
/// A Steam Controller is open.
static STEAM_PAD: AtomicBool = AtomicBool::new(false);
/// A window of the game has been shown (it tells its focus): the launcher, which reads the pads
/// too but tells none, leaves Steam's layout alone.
static GAME: AtomicBool = AtomicBool::new(false);
/// The game has given the screen a display mode of its own.
static OWN_MODE: AtomicBool = AtomicBool::new(false);
/// The game is ending: Steam is told nothing more by the thread.
static ENDING: AtomicBool = AtomicBool::new(false);
/// Since when Steam has been told to use the game layout, until it is told to go back. Held while
/// it is told either, so that the two never cross.
static FORCED: Mutex<Option<Instant>> = Mutex::new(None);
/// Where the note is kept that Steam has been told.
static NOTE: OnceLock<PathBuf> = OnceLock::new();
static STARTED: Once = Once::new();

/// The note's name, beside the settings.
const NOTE_NAME: &str = "steam-layout";
/// The app whose layout Steam is told to use: Spacewar, Steam's own test app, which every Steam
/// knows and which has no layout of its own.
const LAYOUT_APP: u32 = 480;
/// Steam's own number for its desktop layout.
const DESKTOP_APP: u32 = 413080;
/// How often the thread looks, while there is something to do and once there is not.
const LOOK: Duration = Duration::from_millis(100);
const REST: Duration = Duration::from_millis(500);
/// How long the wish must hold before Steam is told (a controller that comes and goes at once is
/// not worth a link).
const SETTLE: Duration = Duration::from_millis(300);
/// The layout is Steam's this long after the link was followed: the hooks go then.
const TAKES: Duration = Duration::from_secs(2);
/// A link Windows would not follow is followed again after this long, so many times in all.
const TRY_AGAIN: Duration = Duration::from_secs(5);
const TRIES: u32 = 3;
/// Whether Steam runs is looked at this often.
const STEAM_LOOK: Duration = Duration::from_secs(2);
/// A game whose window has just appeared has this long to open its Steam Controller and take over
/// what a game before it left (Restart Game's does), before Steam is put back.
const ADOPT: Duration = Duration::from_secs(5);
/// A game that is just ending has this long to be gone before what it left is no longer waited for.
const GOES: Duration = Duration::from_secs(3);
/// The game's end waits this long at most for Steam's links to be followed.
const LAST_WAIT: Duration = Duration::from_secs(3);

/// The game's window came to the front or went behind another.
pub(crate) fn set_focused(focused: bool) {
    FOCUSED.store(focused, Ordering::Relaxed);
    if !GAME.swap(true, Ordering::Relaxed) {
        put_back(ADOPT);
    }
    start_if_needed();
}

/// A Steam Controller is open, or none is.
pub(crate) fn set_steam_pad(open: bool) {
    STEAM_PAD.store(open, Ordering::Relaxed);
    start_if_needed();
}

/// The game gave the screen a display mode of its own, or the desktop's back.
pub(crate) fn set_own_mode(own: bool) {
    OWN_MODE.store(own, Ordering::Relaxed);
}

/// The game is ending: Steam goes back to its desktop layout. (It takes a third of a second:
/// called when all else is done.)
pub(crate) fn leaving() {
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    // On a thread of its own: following a link may hand the window its messages, which is past
    // answering them; and a link that is never done does not keep the game from ending.
    let (tell, told) = mpsc::channel();
    let _ = std::thread::Builder::new().name("sb4-steam-back".into()).spawn(move || {
        // (Also what a game before this one left, where this one had a display mode of its own,
        // or ended before it had come to it.)
        if forced().take().is_some() || NOTE.get().is_some_and(|note| left_over(note)) {
            if steam_running() {
                back_to_desktop();
            }
            forget_note();
        }
        let _ = tell.send(());
    });
    let _ = told.recv_timeout(LAST_WAIT);
}

/// The game is ending and Steam is told nothing: Windows is shutting down, or the game starts
/// again at once and goes on where this one left off (it finds the note).
pub(crate) fn leave_alone() {
    ENDING.store(true, Ordering::SeqCst);
}

/// Keeps the note in `folder`. The launcher has no use for the game layout, and puts Steam back
/// at once if a game left it on; the game does [`ADOPT`] after its window is there.
pub(crate) fn keep_note_in(folder: &Path, game: bool) {
    NOTE.get_or_init(|| folder.join(NOTE_NAME));
    if !game {
        put_back(Duration::ZERO);
    }
}

/// Puts Steam back, in `after`, if a game that crashed or was killed left it changed.
fn put_back(after: Duration) {
    // (As good as always there is no note.)
    let Some(note) = NOTE.get().filter(|note| note.exists()) else { return };
    let _ = std::thread::Builder::new().name("sb4-steam-back".into()).spawn(move || {
        std::thread::sleep(after);
        let until = Instant::now() + GOES;
        loop {
            {
                let forced = forced();
                // (This game's own is not left over; and where a link would minimise the game, it
                // is left to the game's end or the launcher.)
                if forced.is_some() || OWN_MODE.load(Ordering::Relaxed) || ENDING.load(Ordering::SeqCst) {
                    return;
                }
                if left_over(note) {
                    if steam_running() {
                        back_to_desktop();
                        let _ = writeln!(std::io::stderr(), "[input] Steam's desktop layout put back: a game that did not end as it should had left it changed");
                    }
                    forget_note();
                    return;
                }
            }
            // Nor is another's that still runs. (One that said it ends may be a moment from it.)
            if !note.exists() || Instant::now() >= until {
                return;
            }
            std::thread::sleep(LOOK);
        }
    });
}

/// Whether there is a `note`, and the game it is of has ended.
fn left_over(note: &Path) -> bool {
    std::fs::read_to_string(note).is_ok_and(|text| whose(&text).is_none_or(|(id, born)| process_born(id) != Some(born)))
}

fn forced() -> MutexGuard<'static, Option<Instant>> {
    FORCED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The thread starts the first time it is needed, and stays: only in the game, with a Steam
/// Controller, and not in a game Steam started.
fn start_if_needed() {
    if !(GAME.load(Ordering::Relaxed) && STEAM_PAD.load(Ordering::Relaxed)) {
        return;
    }
    STARTED.call_once(|| {
        if started_by_steam(|name| std::env::var(name).ok()) {
            let _ = writeln!(std::io::stderr(), "[input] started by Steam: its layout for the Steam Controller is left as it is");
            return;
        }
        let _ = std::thread::Builder::new().name("sb4-steam-layout".into()).spawn(layout);
    });
}

/// Steam started the program (or the launcher that started it): it names the game it runs, one
/// the player added to it included.
fn started_by_steam(variable: impl Fn(&str) -> Option<String>) -> bool {
    ["SteamGameId", "SteamOverlayGameId"].iter().any(|name| variable(name).is_some_and(|id| !matches!(id.trim(), "" | "0")))
}

/// What is to be done about Steam's layout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Turn {
    Nothing,
    /// Steam is to be told to use the game layout.
    Force,
    /// Steam has ended, and what it had been told with it.
    Forget,
}

fn turn(pad: bool, steam: bool, own_mode: bool, forced: bool) -> Turn {
    match (forced, steam) {
        (true, false) => Turn::Forget,
        (false, true) if pad && !own_mode => Turn::Force,
        _ => Turn::Nothing,
    }
}

/// Whether injected input is held back: with the window in front and the controller there, until
/// the layout has been Steam's for a while.
fn hold_back(front: bool, pad: bool, steam: bool, forced_for: Option<Duration>) -> bool {
    front && pad && steam && forced_for.is_none_or(|since| since < TAKES)
}

/// Tells Steam which layout to use, and holds its input back until it does.
fn layout() {
    let mut hooks: Option<Hooks> = None;
    let mut refused = false;
    let mut steam = (steam_running(), Instant::now());
    let mut wanted: Option<Instant> = None;
    let mut tries = 0;
    while !ENDING.load(Ordering::SeqCst) {
        if steam.1.elapsed() >= STEAM_LOOK {
            steam = (steam_running(), Instant::now());
        }
        let pad = STEAM_PAD.load(Ordering::Relaxed);
        let forced_for = {
            let mut forced = forced();
            // (Looked at again with the lock held: from then on what Steam is told is `leaving`'s.)
            if ENDING.load(Ordering::SeqCst) {
                break;
            }
            match turn(pad, steam.0, OWN_MODE.load(Ordering::Relaxed), forced.is_some()) {
                Turn::Nothing => wanted = None,
                Turn::Forget => {
                    *forced = None;
                    tries = 0;
                    forget_note();
                }
                Turn::Force => {
                    let since = *wanted.get_or_insert_with(Instant::now);
                    let due = if tries == 0 { SETTLE } else { TRY_AGAIN };
                    if tries < TRIES && since.elapsed() >= due {
                        wanted = None;
                        tries += 1;
                        // (The note first: a game that ends here has left it.)
                        write_note();
                        if open_link(LAYOUT_APP) {
                            *forced = Some(Instant::now());
                            let _ = writeln!(std::io::stderr(), "[input] Steam's game layout for the Steam Controller, until the game ends");
                        } else {
                            forget_note();
                            let _ = writeln!(std::io::stderr(), "[input] Steam's layout for the Steam Controller could not be changed");
                        }
                    }
                }
            }
            forced.map(|at| at.elapsed())
        };
        let hold = hold_back(FOCUSED.load(Ordering::Relaxed), pad, steam.0, forced_for);
        if !hold {
            hooks = None;
        } else if hooks.is_none() && !refused {
            hooks = Hooks::start();
            refused = hooks.is_none();
            if refused {
                let _ = writeln!(std::io::stderr(), "[input] Steam's injected mouse and keys cannot be held back: the hooks were refused");
            }
        }
        std::thread::sleep(if forced_for.is_some_and(|since| since >= TAKES) { REST } else { LOOK });
    }
}

/// The hooks that swallow injected input, while there are any: every one of the desktop's mouse
/// moves and keys waits for them, so they go as soon as they are not needed.
struct Hooks {
    thread: Option<std::thread::JoinHandle<()>>,
    id: u32,
}

impl Hooks {
    /// Both hooks, or neither (`None`) if either is refused.
    fn start() -> Option<Hooks> {
        let (tell, told) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("sb4-injected-input".into())
            .spawn(move || {
                // SAFETY: plain old data, for which zeroes are a value.
                let mut message: MSG = unsafe { std::mem::zeroed() };
                // SAFETY: `message` outlives the calls, and the hooks are functions of this
                // program with the signature Windows asks for. (The first call gives the thread
                // the message queue `drop` posts to, before its id is told.)
                let (mouse, keyboard) = unsafe {
                    PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                    // (The whole desktop's input waits for this thread, however busy the game is.)
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                    let module = GetModuleHandleW(std::ptr::null());
                    (SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0), SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0))
                };
                let both = !mouse.is_null() && !keyboard.is_null();
                // SAFETY: it asks nothing.
                let _ = tell.send(both.then(|| unsafe { GetCurrentThreadId() }));
                // The hooks are called through this thread's messages.
                // SAFETY: `message` outlives the call.
                while both && unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {}
                for hook in [mouse, keyboard].into_iter().filter(|hook| !hook.is_null()) {
                    // SAFETY: made above, and undone once.
                    unsafe { UnhookWindowsHookEx(hook) };
                }
            })
            .ok()?;
        match told.recv() {
            Ok(Some(id)) => Some(Hooks { thread: Some(thread), id }),
            _ => None,
        }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        // SAFETY: the thread runs until it has this message, so the id is still its own.
        unsafe { PostThreadMessageW(self.id, WM_QUIT, 0, 0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Puts Steam back on its desktop layout, then lets it choose again by itself. Clearing the
/// forced app alone (`0`) leaves the game layout on until another window comes to the front,
/// and the desktop layout alone would stay forced, over the layouts of the games Steam starts
/// next (both tried by hand, Dec 2026).
fn back_to_desktop() {
    open_link(DESKTOP_APP);
    // (Each link reaches Steam through a program of its own: the second must not overtake.)
    std::thread::sleep(Duration::from_millis(300));
    open_link(0);
}

/// Follows `steam://forceinputappid/<app>`, without bringing a window forward. False if Windows
/// would not.
fn open_link(app: u32) -> bool {
    let (verb, link) = (wide("open"), wide(&format!("steam://forceinputappid/{app}")));
    // SAFETY: both texts end in a zero and outlive the call.
    let done = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), link.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNOACTIVATE) };
    // (Not a handle, whatever its type says: above 32 is Windows' way of saying it went well.)
    done as usize > 32
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Notes that this game has told Steam: its process's number and when it began, as the number
/// alone is another program's sooner or later.
fn write_note() {
    let id = std::process::id();
    if let (Some(note), Some(born)) = (NOTE.get(), process_born(id)) {
        let _ = std::fs::write(note, format!("{id} {born}\n"));
    }
}

fn forget_note() {
    if let Some(note) = NOTE.get() {
        let _ = std::fs::remove_file(note);
    }
}

/// The process a note is of, and when it began.
fn whose(note: &str) -> Option<(u32, u64)> {
    let (id, born) = note.trim().split_once(' ')?;
    Some((id.parse().ok()?, born.parse().ok()?))
}

/// Calls `ask` with a handle of the process `id`, if it is still running.
fn with_process<T>(id: u32, ask: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    // SAFETY: it hands out a handle or null.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process.is_null() {
        return None;
    }
    let mut code = 0u32;
    // SAFETY: the handle is open, and `code` outlives the call.
    let alive = unsafe { GetExitCodeProcess(process, &mut code) } != 0 && code == STILL_ACTIVE as u32;
    let answer = if alive { ask(process) } else { None };
    // SAFETY: opened above, and closed once.
    unsafe { CloseHandle(process) };
    answer
}

/// When the process `id` began (in Windows' own count), if it is still running.
fn process_born(id: u32) -> Option<u64> {
    with_process(id, |process| {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut born, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the handle is open, and the four times outlive the call.
        let told = unsafe { GetProcessTimes(process, &mut born, &mut ended, &mut kernel, &mut user) } != 0;
        told.then_some((born.dwHighDateTime as u64) << 32 | born.dwLowDateTime as u64)
    })
}

/// Steam is running: the process it writes into the registry while it runs is alive, and Steam's
/// (after a crash the number stays, and may be another program's by now: a link would start Steam).
fn steam_running() -> bool {
    let (key, name) = (wide("Software\\Valve\\Steam\\ActiveProcess"), wide("pid"));
    let (mut id, mut size) = (0u32, 4u32);
    // SAFETY: both texts end in a zero, `id` has room for the four bytes `size` says, and all
    // outlive the call.
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut id).cast(), &mut size) };
    if read != 0 || id == 0 {
        return false;
    }
    let program = with_process(id, |process| {
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        // SAFETY: the handle is open, and `path` has room for the characters `length` says.
        let told = unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) } != 0;
        told.then(|| String::from_utf16_lossy(&path[..length as usize]))
    });
    program.is_some_and(|program| Path::new(&program).file_name().is_some_and(|name| name.eq_ignore_ascii_case("steam.exe")))
}

/// Whether a hook swallows an event: an injected one, but never a release. (A button's or key's
/// press may have been let through before, by a remote desktop bringing the game to the front,
/// say, and its release swallowed would leave Windows holding it down.)
fn swallowed(injected: bool, release: bool) -> bool {
    injected && !release
}

unsafe extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for this code Windows gives the event's details with the call.
        let event = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let release = matches!(wparam as u32, WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP);
        if swallowed(event.flags & LLMHF_INJECTED != 0, release) {
            return 1;
        }
    }
    // SAFETY: what Windows gave, handed on as it asks.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: as for the mouse.
        let event = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if swallowed(event.flags & LLKHF_INJECTED != 0, event.flags & LLKHF_UP != 0) {
            return 1;
        }
    }
    // SAFETY: as for the mouse.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_is_told_once_and_not_from_a_display_mode_of_the_games_own() {
        assert_eq!(turn(true, true, false, false), Turn::Force);
        assert_eq!(turn(true, true, false, true), Turn::Nothing, "told already");
        assert_eq!(turn(false, true, false, true), Turn::Nothing, "a controller gone to sleep changes nothing");
        assert_eq!(turn(false, true, false, false), Turn::Nothing);
        assert_eq!(turn(true, false, false, false), Turn::Nothing, "a link would start Steam");
        assert_eq!(turn(true, true, true, false), Turn::Nothing, "a link would minimise the game");
        assert_eq!(turn(true, false, false, true), Turn::Forget);
    }

    #[test]
    fn a_note_is_left_over_once_its_game_has_ended() {
        let note = std::env::temp_dir().join(format!("sb4-steam-note-{}", std::process::id()));
        let _ = std::fs::remove_file(&note);
        assert!(!left_over(&note), "there is none");
        let id = std::process::id();
        let born = process_born(id).unwrap();
        for (text, over) in [(format!("{id} {born}\n"), false), (format!("{id} {}\n", born - 1), true), ("half".to_string(), true)] {
            std::fs::write(&note, &text).unwrap();
            assert_eq!(left_over(&note), over, "{text}");
        }
        let _ = std::fs::remove_file(&note);
    }

    #[test]
    fn injected_input_is_held_back_no_longer_than_steam_needs() {
        let just_now = Some(Duration::from_millis(100));
        assert!(hold_back(true, true, true, None), "until Steam is told, and where it cannot be");
        assert!(hold_back(true, true, true, just_now));
        assert!(!hold_back(true, true, true, Some(TAKES)), "the layout is in effect: a remote desktop's mouse works");
        assert!(!hold_back(false, true, true, None), "another window's input");
        assert!(!hold_back(true, false, true, None));
        assert!(!hold_back(true, true, false, None), "without Steam there is nothing to hold back");
        assert!(swallowed(true, false) && !swallowed(true, true) && !swallowed(false, false));
    }

    #[test]
    fn a_game_steam_started_is_known_by_the_number_it_gives() {
        let with = |set: &'static [(&str, &str)]| started_by_steam(move |name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()));
        assert!(!with(&[]));
        assert!(!with(&[("SteamGameId", "0"), ("SteamOverlayGameId", "")]));
        assert!(with(&[("SteamGameId", "15537237213921083392")]), "one the player added");
        assert!(with(&[("SteamOverlayGameId", "480")]));
    }

    #[test]
    fn a_note_is_of_one_run_of_one_process() {
        let id = std::process::id();
        let born = process_born(id).expect("this process runs");
        assert_eq!(whose(&format!("{id} {born}\n")), Some((id, born)));
        assert_eq!(process_born(id), Some(born), "the same whenever it is asked");
        assert_eq!((whose(""), whose("12"), whose("a b")), (None, None, None));
        // A process that has ended is not running, whoever still holds it.
        let mut child = std::process::Command::new("cmd").args(["/c", "exit 0"]).spawn().unwrap();
        let _ = child.wait();
        assert_eq!(process_born(child.id()), None);
    }

    #[test]
    fn the_hooks_come_and_go() {
        // (Only for a moment: what is injected meanwhile is swallowed on this whole desktop.)
        let hooks = Hooks::start();
        drop(hooks);
    }
}
