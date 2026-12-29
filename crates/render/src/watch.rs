//! Says in the log when the game stood still, and over what: the drawing thread names what it
//! is about to do ([`at`]), and whatever it did for longer than [`LONG`] is written down with
//! how long it took. A heartbeat on a thread of its own tells a wait of the drawing thread alone
//! from a stop of the whole program (the heartbeat was late too), which has other causes.

use std::cell::Cell;
use std::sync::Once;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// What the drawing thread does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Waiting for the game's next frame, or for the time to draw one between two.
    Waiting,
    /// Waiting for the graphics card to finish an earlier frame.
    Card,
    /// Compiling a pipeline a draw cannot do without.
    Pipeline,
    /// Waiting for the background threads to compile one.
    PipelineWait,
    /// Making textures and filling their staging memory.
    Textures,
    /// Recording everything else of a frame.
    Recording,
    /// Making the swapchain anew.
    Swapchain,
    /// Waiting for an image of the swapchain.
    Image,
    /// Handing the frame's commands to the driver.
    Submitting,
    /// Handing the picture to the screen.
    Presenting,
}

impl Stage {
    const ALL: [Stage; 10] = [
        Stage::Waiting,
        Stage::Card,
        Stage::Pipeline,
        Stage::PipelineWait,
        Stage::Textures,
        Stage::Recording,
        Stage::Swapchain,
        Stage::Image,
        Stage::Submitting,
        Stage::Presenting,
    ];

    fn words(self) -> &'static str {
        match self {
            Stage::Waiting => "waiting for a frame from the game",
            Stage::Card => "waiting for the graphics card",
            Stage::Pipeline => "compiling a pipeline",
            Stage::PipelineWait => "waiting for a pipeline being compiled",
            Stage::Textures => "making textures",
            Stage::Recording => "recording a frame",
            Stage::Swapchain => "making the swapchain",
            Stage::Image => "waiting for a swapchain image",
            Stage::Submitting => "submitting a frame",
            Stage::Presenting => "presenting a frame",
        }
    }
}

/// What takes longer than this is written down: well past any hitch, so that the log stays empty
/// in a game that runs as it should.
const LONG: Duration = Duration::from_millis(400);

/// [`LONG`], or what `SB4_WATCH_MS` sets instead (for looking into shorter waits).
fn long() -> Duration {
    static SET: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *SET.get_or_init(|| {
        std::env::var("SB4_WATCH_MS").ok().and_then(|ms| ms.trim().parse::<u64>().ok()).map_or(LONG, Duration::from_millis)
    })
}
/// How often the heartbeat beats, and how late it must be for the whole program to have stopped.
const BEAT: Duration = Duration::from_millis(50);
const LATE: Duration = Duration::from_millis(300);

/// The longest the heartbeat has been late since this was last read, in milliseconds.
static LATEST: AtomicU64 = AtomicU64::new(0);

/// What the drawing thread is doing (its place in [`Stage::ALL`], or none yet) and since when (in
/// milliseconds from [`start`]), for [`drawing_now`].
static STAGE: AtomicU8 = AtomicU8::new(u8::MAX);
static SINCE: AtomicU64 = AtomicU64::new(0);

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// What the drawing thread is doing and for how long it has, in words: for a log that says the
/// game stopped (a stage it never leaves is never written down by [`at`]).
pub fn drawing_now() -> String {
    let Some(&stage) = Stage::ALL.get(usize::from(STAGE.load(Ordering::Relaxed))) else {
        return "the drawing thread has not begun".into();
    };
    let since = Duration::from_millis(SINCE.load(Ordering::Relaxed));
    let took = start().elapsed().saturating_sub(since).as_secs_f64();
    // The game's frames handed over and not yet taken: with the drawing thread waiting, they say
    // whether it waits for the game or the game for it.
    let queued = match crate::window::waiting() {
        0 => String::new(),
        1 => ", with 1 of the game's frames in its queue".to_string(),
        n => format!(", with {n} of the game's frames in its queue"),
    };
    format!("the drawing thread has been {} for {took:.2} s{queued}", stage.words())
}

thread_local! {
    /// What this thread is doing, and since when.
    static NOW: Cell<Option<(Stage, Instant)>> = const { Cell::new(None) };
}

fn heartbeat() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        // Without it the log only says less.
        let _ = std::thread::Builder::new().name("heartbeat".into()).spawn(|| {
            loop {
                let before = Instant::now();
                std::thread::sleep(BEAT);
                let late = before.elapsed().saturating_sub(BEAT);
                if late >= LATE {
                    LATEST.fetch_max(late.as_millis() as u64, Ordering::Relaxed);
                }
            }
        });
    });
}

/// The drawing thread turns to `stage`. `compiling` says how many pipelines the background
/// threads have still to make, if that is asked for the log.
pub fn at(stage: Stage, compiling: impl FnOnce() -> usize) {
    let now = Instant::now();
    if let Some(n) = Stage::ALL.iter().position(|&s| s == stage) {
        SINCE.store(now.saturating_duration_since(start()).as_millis() as u64, Ordering::Relaxed);
        STAGE.store(n as u8, Ordering::Relaxed);
    }
    let before = NOW.replace(Some((stage, now)));
    let Some((was, since)) = before else {
        heartbeat();
        return;
    };
    let took = now.duration_since(since);
    if took < long() {
        // (A stop the heartbeat saw meanwhile was not a long one: it is not blamed on a later
        // stage that is.)
        if LATEST.load(Ordering::Relaxed) != 0 {
            LATEST.store(0, Ordering::Relaxed);
        }
        return;
    }
    // The heartbeat may only be waking up from the same stop: give it a moment to say so.
    std::thread::sleep(Duration::from_millis(1));
    let late = LATEST.swap(0, Ordering::Relaxed);
    eprintln!("[render] {}", report(was, took, late, compiling()));
}

fn report(stage: Stage, took: Duration, late: u64, compiling: usize) -> String {
    let rest = if late > 0 {
        format!("the whole program stood still with it for {:.2} s", late as f64 / 1000.0)
    } else {
        "the rest of the program ran on".to_string()
    };
    let compiling = match compiling {
        0 => "no pipelines were being compiled".to_string(),
        n => format!("{n} pipelines were still to be compiled"),
    };
    format!("{:.2} s {}; {rest}; {compiling}", took.as_secs_f64(), stage.words())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_wait_is_put_in_words() {
        assert_eq!(
            report(Stage::Presenting, Duration::from_millis(930), 0, 3),
            "0.93 s presenting a frame; the rest of the program ran on; 3 pipelines were still to be compiled"
        );
        assert_eq!(
            report(Stage::Card, Duration::from_millis(1200), 1100, 0),
            "1.20 s waiting for the graphics card; the whole program stood still with it for 1.10 s; no pipelines were being compiled"
        );
    }
}
