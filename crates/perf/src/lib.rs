//! Measurements of how the game is running, for the on-screen performance overlay.
//!
//! Nothing here costs anything while the overlay is off: every measurement first checks one
//! atomic flag. The renderer reads the numbers on the window thread; they are written by the
//! guest thread (how long the game takes to make each frame), by a sampler thread twice a
//! second (processor, memory, graphics card) and by the renderer itself (frame times).
//!
//! The frame log (`--frame-log`) turns the guest thread's measuring on as well
//! ([`set_logging`]) and keeps every hand-over of a frame, and whatever was noted as taking
//! long ([`slow`], [`note`]): a disc read, a late timer, a wait for a pipeline.
#![deny(unsafe_op_in_unsafe_fn)]

/// `eprintln!`, but a log that cannot be written (the disk is full) ends nothing: std's own fails
/// the program there.
macro_rules! say {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

pub mod stats;
pub mod system;

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How much of the overlay is shown: nothing, the frame-rate counter, or the full panel.
pub const OFF: u8 = 0;
pub const FPS: u8 = 1;
pub const DEV: u8 = 2;

static MODE: AtomicU8 = AtomicU8::new(OFF);

/// Sets what the overlay shows (`OFF`, `FPS` or `DEV`).
pub fn set_mode(mode: u8) {
    MODE.store(mode, Ordering::Relaxed);
}

pub fn mode() -> u8 {
    MODE.load(Ordering::Relaxed)
}

/// Whether anything is being shown, so whether measuring is worth doing.
pub fn enabled() -> bool {
    mode() != OFF
}

/// `--frame-log` keeps what the game thread measures too, whatever the overlay shows.
static LOGGING: AtomicBool = AtomicBool::new(false);

/// Turns the keeping of the game thread's hand-overs and of long waits on or off (the frame
/// log's; see [`take_log`]).
pub fn set_logging(on: bool) {
    LOGGING.store(on, Ordering::Relaxed);
}

pub fn logging() -> bool {
    LOGGING.load(Ordering::Relaxed)
}

/// Whether what the game thread measures is used by anything: the full overlay (the frame
/// counter alone shows only the frames drawn) or the frame log.
pub fn measuring() -> bool {
    mode() == DEV || logging()
}

/// How long ago the process was created, as the system counts it: the time the program took to
/// load before its first line ran is in it. Where that cannot be asked, since the first call.
pub fn since_process_start() -> Duration {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let mut now = zero;
        // SAFETY: both calls only fill in the structures they are given.
        let ok = unsafe {
            GetSystemTimeAsFileTime(&mut now);
            GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user)
        };
        let ticks = |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        if ok != 0 && ticks(&now) >= ticks(&created) {
            // In steps of 100 nanoseconds.
            return Duration::from_nanos((ticks(&now) - ticks(&created)) * 100);
        }
    }
    // (Linux counts it in hundredths of a second.)
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(since) = system::since_process_start() {
        return since;
    }
    static FIRST: OnceLock<Instant> = OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed()
}

/// Says in the log how far the program's start has come: `what` is done, this long after the
/// process was created. The lines make a timeline of the start (the launcher's Play to the
/// first picture), where nothing else says when anything happened.
pub fn milestone(what: &str) {
    static FIRST: std::sync::Once = std::sync::Once::new();
    let since = since_process_start();
    // The first line also says when, by the clock on the wall, that is: a log of the game that
    // ended and one of the game that started in its place can then be put on one line of time.
    FIRST.call_once(|| say!("[start] the process was created at {} (unix ms)", unix_ms().saturating_sub(since.as_millis() as u64)));
    say!("[start] {what}: {} ms", since.as_millis());
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Says in the log how far the program's end has come: `what` is done, this long after the first
/// such line (the choice to end it). The lines show what the end waits for.
pub fn closing(what: &str) {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    if FIRST.get().is_none() {
        say!("[closing] the first of these lines came at {} (unix ms)", unix_ms());
    }
    say!("[closing] {what}: {} ms", FIRST.get_or_init(Instant::now).elapsed().as_millis());
}

/// One hand-over of a frame by the game thread, for the frame log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandoverRow {
    /// When the hand-over began and ended (it waits for room in the renderer's queue), in
    /// [`now_us`] time.
    pub begin_us: u64,
    pub end_us: u64,
    /// Time since the hand-over before that the game thread was at work, and that the guest
    /// had nothing to run.
    pub busy_us: u64,
    pub idle_us: u64,
    /// The frame shows a picture.
    pub shown: bool,
}

/// Something that took long, for the frame log: what, when it ended and how long it took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slow {
    pub what: &'static str,
    pub end_us: u64,
    pub took_us: u64,
}

#[derive(Default)]
struct Log {
    handovers: Vec<HandoverRow>,
    slow: Vec<Slow>,
}

static LOG: Mutex<Log> = Mutex::new(Log { handovers: Vec::new(), slow: Vec::new() });

/// Waits shorter than this are not worth a line.
pub const SLOW: Duration = Duration::from_millis(8);

/// Call before something that may take long, with the frame log on; hand the result to [`slow`].
pub fn timing() -> Option<Instant> {
    logging().then(Instant::now)
}

/// Notes in the frame log that `what`, begun at `began`, took long, if it took [`SLOW`] or more.
pub fn slow(what: &'static str, began: Option<Instant>) {
    slow_over(what, began, SLOW);
}

/// As [`slow`], for what is long from `least` on.
pub fn slow_over(what: &'static str, began: Option<Instant>, least: Duration) {
    let Some(began) = began else { return };
    let took = began.elapsed();
    if took >= least {
        note(what, took);
    }
}

/// Notes in the frame log that `what` took (or was late by) `took`, ending now.
pub fn note(what: &'static str, took: Duration) {
    if logging() {
        let row = Slow { what, end_us: now_us(), took_us: took.as_micros() as u64 };
        LOG.lock().unwrap_or_else(|e| e.into_inner()).slow.push(row);
    }
}

/// The hand-overs and long waits kept since the last call.
pub fn take_log() -> (Vec<HandoverRow>, Vec<Slow>) {
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    (std::mem::take(&mut log.handovers), std::mem::take(&mut log.slow))
}

/// Microseconds since the first call: the time base the frame records are stamped with.
pub fn now_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// Total time the guest spent with nothing to run (waiting for the video retrace or another
/// interrupt), and the total time its frames spent waiting for room in the renderer's queue.
static IDLE_NS: AtomicU64 = AtomicU64::new(0);
static BLOCKED_NS: AtomicU64 = AtomicU64::new(0);

/// Call when the guest has nothing to run; returns what to hand to [`idle_end`].
pub fn idle_begin() -> Option<Instant> {
    measuring().then(Instant::now)
}

/// Call when the guest wakes again.
pub fn idle_end(begin: Option<Instant>) {
    if let Some(begin) = begin {
        IDLE_NS.fetch_add(begin.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

/// Game frames kept: about 17 seconds at 60 a second.
pub const GAME_RING: usize = 1024;

/// What each of the last game frames cost the game thread, newest last. One writer (the guest
/// thread that hands frames over), any number of readers; a reader may see a frame half
/// written, which only shifts a number a little.
struct GameRing {
    head: AtomicU64,
    stamp_us: [AtomicU64; GAME_RING],
    busy_us: [AtomicU32; GAME_RING],
    blocked_us: [AtomicU32; GAME_RING],
}

static GAME: GameRing = GameRing {
    head: AtomicU64::new(0),
    stamp_us: [const { AtomicU64::new(0) }; GAME_RING],
    busy_us: [const { AtomicU32::new(0) }; GAME_RING],
    blocked_us: [const { AtomicU32::new(0) }; GAME_RING],
};

/// One finished game frame as the game thread saw it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GameFrame {
    /// When it was handed over, in [`now_us`] time.
    pub at_us: u64,
    /// Time the game thread spent making it, in microseconds: from the end of the last
    /// hand-over to this one, less the time spent waiting for the retrace or for an interrupt.
    pub busy_us: u32,
    /// Time the hand-over waited for room in the renderer's queue.
    pub blocked_us: u32,
}

/// The game frames handed over since `since_us`, oldest first.
pub fn game_frames(since_us: u64) -> Vec<GameFrame> {
    let head = GAME.head.load(Ordering::Acquire);
    let first = head.saturating_sub(GAME_RING as u64);
    let mut out: Vec<GameFrame> = (first..head)
        .map(|n| {
            let i = n as usize % GAME_RING;
            GameFrame {
                at_us: GAME.stamp_us[i].load(Ordering::Relaxed),
                busy_us: GAME.busy_us[i].load(Ordering::Relaxed),
                blocked_us: GAME.blocked_us[i].load(Ordering::Relaxed),
            }
        })
        .filter(|f| f.at_us >= since_us)
        .collect();
    out.sort_by_key(|f| f.at_us);
    out
}

/// Times the game thread's hand-overs of frames. Kept by the frame sink.
#[derive(Debug)]
pub struct Handover {
    last_end: Instant,
    idle_at_last_end: u64,
    /// Time making frames that were not shown, carried into the next one that is.
    carried_us: u64,
    began: Option<Instant>,
}

impl Default for Handover {
    fn default() -> Self {
        Handover { last_end: Instant::now(), idle_at_last_end: 0, carried_us: 0, began: None }
    }
}

impl Handover {
    /// Call as a frame is handed to the renderer, before it may have to wait for room.
    pub fn begin(&mut self) {
        // (The time base the log is stamped with started by then: a hand-over the base began
        // inside of would be stamped as beginning with it.)
        self.began = measuring().then(|| {
            now_us();
            Instant::now()
        });
    }

    /// Call once the renderer has the frame. `shown`: the frame shows a picture (some game
    /// frames are cut in two, and only the second part does).
    pub fn end(&mut self, shown: bool) {
        let end = Instant::now();
        let idle = IDLE_NS.load(Ordering::Relaxed);
        if let Some(begin) = self.began.take() {
            let made = begin.saturating_duration_since(self.last_end).as_micros() as u64;
            let idle_us = idle.saturating_sub(self.idle_at_last_end) / 1000;
            let blocked = end.saturating_duration_since(begin).as_micros() as u64;
            if logging() {
                let end_us = now_us();
                let row = HandoverRow { begin_us: end_us.saturating_sub(blocked), end_us, busy_us: made.saturating_sub(idle_us), idle_us, shown };
                LOG.lock().unwrap_or_else(|e| e.into_inner()).handovers.push(row);
            }
            let busy = made.saturating_sub(idle_us) + std::mem::take(&mut self.carried_us);
            BLOCKED_NS.fetch_add(blocked * 1000, Ordering::Relaxed);
            if shown {
                let n = GAME.head.load(Ordering::Relaxed);
                let i = n as usize % GAME_RING;
                GAME.stamp_us[i].store(now_us(), Ordering::Relaxed);
                GAME.busy_us[i].store(busy.min(u32::MAX as u64) as u32, Ordering::Relaxed);
                GAME.blocked_us[i].store(blocked.min(u32::MAX as u64) as u32, Ordering::Relaxed);
                GAME.head.store(n + 1, Ordering::Release);
            } else {
                self.carried_us = busy;
            }
        }
        self.last_end = end;
        self.idle_at_last_end = idle;
    }
}

/// Total nanoseconds the guest has spent idle and its frames have spent waiting for the renderer.
pub fn totals() -> (u64, u64) {
    (IDLE_NS.load(Ordering::Relaxed), BLOCKED_NS.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The measurements are global, so the tests that set them take turns.
    static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn handover_records_shown_frames_only() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        set_mode(DEV);
        let mut h = Handover::default();
        let before = GAME.head.load(Ordering::Relaxed);
        for shown in [false, true, true] {
            h.begin();
            std::thread::sleep(std::time::Duration::from_millis(3));
            h.end(shown);
        }
        let frames = game_frames(0);
        assert_eq!(GAME.head.load(Ordering::Relaxed) - before, 2);
        let last = frames.last().unwrap();
        assert!(last.at_us > 0);
        set_mode(OFF);
    }

    #[test]
    fn the_frame_log_keeps_hand_overs_and_long_waits_with_the_overlay_off() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        set_mode(OFF);
        // Off: nothing is timed or kept.
        let _ = take_log();
        let mut h = Handover::default();
        h.begin();
        h.end(true);
        assert!(timing().is_none());
        note("never", Duration::from_secs(1));
        assert_eq!(take_log(), (Vec::new(), Vec::new()));
        // Off again when the test ends, however it ends: the other tests count on it.
        struct Logging;
        impl Drop for Logging {
            fn drop(&mut self) {
                set_logging(false);
            }
        }
        let _logging = Logging;
        set_logging(true);
        assert!(measuring() && !enabled());
        for shown in [false, true] {
            h.begin();
            std::thread::sleep(Duration::from_millis(2));
            h.end(shown);
        }
        slow("short", timing());
        slow_over("long", timing(), Duration::ZERO);
        note("late", Duration::from_millis(30));
        set_logging(false);
        let (handovers, slow) = take_log();
        assert_eq!(handovers.iter().map(|r| r.shown).collect::<Vec<_>>(), [false, true]);
        assert!(handovers.iter().all(|r| r.end_us >= r.begin_us + 2000));
        assert!(handovers[1].begin_us >= handovers[0].end_us);
        assert_eq!(slow.iter().map(|s| s.what).collect::<Vec<_>>(), ["long", "late"]);
        assert_eq!(slow[1].took_us, 30_000);
        assert_eq!(take_log(), (Vec::new(), Vec::new()));
    }

    #[test]
    fn idle_time_is_not_counted_as_game_time() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        set_mode(DEV);
        let mut h = Handover::default();
        h.begin();
        h.end(true);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let t = idle_begin();
        std::thread::sleep(std::time::Duration::from_millis(20));
        idle_end(t);
        h.begin();
        h.end(true);
        let busy = game_frames(0).last().unwrap().busy_us;
        // Of the 40 ms between the hand-overs, 20 were spent idle.
        assert!((15_000..35_000).contains(&busy), "busy {busy} us");
        set_mode(OFF);
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn the_process_began_a_moment_ago_and_not_at_the_first_question() {
        let since = since_process_start();
        // As the file's own time has it (a process's folder in `/proc` is as old as it is only to
        // who first looks, so the parent's clock is asked: a child that sleeps is timed here).
        let began = Instant::now();
        let mut child = std::process::Command::new("sleep").arg("0.3").spawn().unwrap();
        let of_child = system::since_start_of(&child.id().to_string()).unwrap();
        assert!(of_child <= began.elapsed() + Duration::from_millis(20), "{of_child:?}");
        std::thread::sleep(Duration::from_millis(150));
        let later = system::since_start_of(&child.id().to_string()).unwrap();
        assert!((Duration::from_millis(120)..Duration::from_secs(5)).contains(&later), "{later:?}");
        child.wait().unwrap();
        assert!(since < Duration::from_secs(3600) && since_process_start() >= since);
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux", target_os = "android"))]
    #[test]
    fn the_sampler_sees_a_busy_thread_and_the_memory() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        set_mode(DEV);
        // 4 MiB of the program's own, written so that it is resident: a test program alone holds
        // less than the 1 MiB looked for below on Linux (about 300 KiB of RssAnon), where Windows
        // counts more of it as private.
        let held = std::hint::black_box(vec![1u8; 4 << 20]);
        system::start_sampler();
        let burner = std::thread::Builder::new()
            .name("burner".into())
            .spawn(|| {
                let end = Instant::now() + std::time::Duration::from_millis(2200);
                // Memory of the program's own, written to so that it is really there: the test
                // program alone has less than a megabyte on Linux.
                let held = std::hint::black_box(vec![1u8; 4 << 20]);
                let mut n = u64::from(held[held.len() / 2]);
                while Instant::now() < end {
                    n = n.wrapping_mul(31).wrapping_add(1);
                    std::hint::black_box(n);
                }
                drop(held);
            })
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1900));
        let s = system::latest();
        burner.join().unwrap();
        set_mode(OFF);
        eprintln!("{s:?}");
        assert!(s.process_cpu.unwrap() > 0.2, "{s:?}");
        let (share, name) = s.busiest_thread.clone().unwrap();
        assert!(share > 60.0 && name == "burner", "{s:?}");
        // (Linux: a kernel that keeps no count of the program's own memory, WSL 1's, says none.)
        let counted = !cfg!(any(target_os = "linux", target_os = "android")) || std::fs::read_to_string("/proc/self/status").is_ok_and(|s| s.contains("RssAnon:"));
        assert!(s.process_private.map_or(!counted, |p| p > 1 << 20) && s.process_working_set.unwrap() > 1 << 20, "{s:?}");
        assert!(s.system_total.unwrap() >= s.system_used.unwrap());
        drop(held);
    }
}
