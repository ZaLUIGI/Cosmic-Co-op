//! The guest's clock: the one time everything the game reads as time is told by.
//!
//! It runs with the host's clock, stands still while the game is held (the settings menu is
//! open, or the window lost the focus and the player chose a pause for that), and runs several
//! times faster while the player fast-forwards. The time base, the decrementer, the display's
//! fields, the audio DMA and the hardware's own counters all read it and nothing else, so a
//! hold or a change of speed moves them together: when a hold ends, every deadline is exactly
//! as far away as it was when the hold began, and nothing has to catch up.
//!
//! Times are nanoseconds of guest time since the clock was first read.

use crate::cpu::TIMEBASE_HZ;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The clock's speed when nothing changes it, in thousandths of the host's.
pub const NORMAL_SPEED: u32 = 1000;
/// The fastest it is ever run: sixteen times.
pub const MAX_SPEED: u32 = 16_000;

/// How long the host waits for a guest time to come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// It has come.
    Now,
    /// It comes after this long, if the clock goes on as it does now.
    After(Duration),
    /// The clock stands still: it does not come until that changes.
    Held,
}

/// A clock that follows the host's at a speed, from a point where both are known.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    /// The guest time at `since`.
    at: u64,
    since: Instant,
    /// Thousandths of the host's speed while not held.
    speed: u32,
    held: bool,
}

impl Clock {
    pub fn new(now: Instant) -> Clock {
        Clock { at: 0, since: now, speed: NORMAL_SPEED, held: false }
    }

    /// The speed it runs at now: none while held.
    fn rate(&self) -> u32 {
        if self.held { 0 } else { self.speed }
    }

    /// The guest time at the host's `now` (a `now` from before the last change reads as that
    /// change's time: the clock never goes back).
    pub fn guest(&self, now: Instant) -> u64 {
        let host = now.saturating_duration_since(self.since).as_nanos();
        self.at.saturating_add((host * self.rate() as u128 / 1000) as u64)
    }

    /// Makes `now` the point the clock is known from, before its speed changes.
    fn rebase(&mut self, now: Instant) {
        self.at = self.guest(now);
        self.since = self.since.max(now);
    }

    /// Stops the clock, or lets it run again from where it stopped. Returns whether that
    /// changed anything.
    pub fn set_held(&mut self, held: bool, now: Instant) -> bool {
        if held == self.held {
            return false;
        }
        self.rebase(now);
        self.held = held;
        true
    }

    /// Sets the speed, in thousandths of the host's (kept from a tenth to [`MAX_SPEED`]).
    /// Returns whether that changed anything.
    pub fn set_speed(&mut self, speed: u32, now: Instant) -> bool {
        let speed = speed.clamp(100, MAX_SPEED);
        if speed == self.speed {
            return false;
        }
        self.rebase(now);
        self.speed = speed;
        true
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    pub fn speed(&self) -> u32 {
        self.speed
    }

    /// How long from the host's `now` until the guest time `deadline`.
    pub fn wait(&self, deadline: u64, now: Instant) -> Wait {
        let left = deadline.saturating_sub(self.guest(now));
        match (left, self.rate()) {
            (0, _) => Wait::Now,
            (_, 0) => Wait::Held,
            // Rounded up: waking a moment late is nothing, waking early is another wake-up.
            (left, rate) => Wait::After(Duration::from_nanos((left as u128 * 1000).div_ceil(rate as u128) as u64)),
        }
    }
}

static CLOCK: OnceLock<Mutex<Clock>> = OnceLock::new();
static ON_CHANGE: OnceLock<fn()> = OnceLock::new();

fn clock() -> &'static Mutex<Clock> {
    CLOCK.get_or_init(|| Mutex::new(Clock::new(Instant::now())))
}

/// Guest time now, in nanoseconds.
pub fn now() -> u64 {
    let clock = clock().lock().unwrap();
    clock.guest(Instant::now())
}

/// The 64-bit time base now.
pub fn time_base() -> u64 {
    ticks(now())
}

/// Guest nanoseconds as time base ticks.
pub fn ticks(nanos: u64) -> u64 {
    (nanos as u128 * TIMEBASE_HZ as u128 / 1_000_000_000) as u64
}

/// Time base ticks as guest nanoseconds, rounded up.
pub fn nanos(ticks: u64) -> u64 {
    (ticks as u128 * 1_000_000_000).div_ceil(TIMEBASE_HZ as u128) as u64
}

/// How long the host waits until the guest time `deadline`.
pub fn wait(deadline: u64) -> Wait {
    let clock = clock().lock().unwrap();
    clock.wait(deadline, Instant::now())
}

/// When, by the host's clock, the guest time `deadline` comes (now, if it has come), as the
/// clock runs at present. `None` while it stands still.
pub fn host_time(deadline: u64) -> Option<Instant> {
    let now = Instant::now();
    match clock().lock().unwrap().wait(deadline, now) {
        Wait::Now => Some(now),
        Wait::After(wait) => Some(now + wait),
        Wait::Held => None,
    }
}

/// Calls `hook` after every change of the clock's speed or hold, on the thread that made it:
/// for whoever sleeps until a guest time to work out its wait again.
pub fn on_change(hook: fn()) {
    if ON_CHANGE.set(hook).is_err() {
        panic!("clock hook installed twice");
    }
}

fn change(apply: impl FnOnce(&mut Clock, Instant) -> bool) {
    let changed = {
        let mut clock = clock().lock().unwrap();
        apply(&mut clock, Instant::now())
    };
    if changed && let Some(hook) = ON_CHANGE.get() {
        hook();
    }
}

/// Stops the guest's clock (the game holds still), or lets it run on from where it stopped.
pub fn set_held(held: bool) {
    change(|clock, now| clock.set_held(held, now));
}

/// Sets how fast the guest's clock runs while it is not held, in thousandths of the host's
/// speed: [`NORMAL_SPEED`], or more to fast-forward.
pub fn set_speed(speed: u32) {
    change(|clock, now| clock.set_speed(speed, now));
}

/// Whether the clock stands still.
pub fn is_held() -> bool {
    clock().lock().unwrap().is_held()
}

/// The speed the clock runs at while not held, in thousandths of the host's.
pub fn speed() -> u32 {
    clock().lock().unwrap().speed()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn it_runs_with_the_host() {
        let start = Instant::now();
        let clock = Clock::new(start);
        assert_eq!(clock.guest(start), 0);
        assert_eq!(clock.guest(after(start, 250)), 250 * MS);
        assert_eq!(clock.wait(300 * MS, after(start, 250)), Wait::After(Duration::from_millis(50)));
        assert_eq!(clock.wait(250 * MS, after(start, 250)), Wait::Now);
        assert_eq!(clock.wait(100 * MS, after(start, 250)), Wait::Now);
    }

    #[test]
    fn a_hold_stops_it_and_it_goes_on_from_there_without_a_jump() {
        let start = Instant::now();
        let mut clock = Clock::new(start);
        assert!(clock.set_held(true, after(start, 100)));
        assert!(!clock.set_held(true, after(start, 150)), "held already");
        // An hour later it is still a tenth of a second.
        let later = after(start, 3_600_000);
        assert_eq!(clock.guest(later), 100 * MS);
        // A deadline 16 ms away when the hold began does not come while it lasts,
        assert_eq!(clock.wait(116 * MS, later), Wait::Held);
        // (one that had come is still there to be taken)
        assert_eq!(clock.wait(100 * MS, later), Wait::Now);
        // and is 16 ms away again when it ends: nothing to catch up with.
        assert!(clock.set_held(false, later));
        assert_eq!(clock.guest(later), 100 * MS);
        assert_eq!(clock.wait(116 * MS, later), Wait::After(Duration::from_millis(16)));
        assert_eq!(clock.guest(later + Duration::from_millis(16)), 116 * MS);
    }

    #[test]
    fn fast_forward_runs_it_faster_from_where_it_was() {
        let start = Instant::now();
        let mut clock = Clock::new(start);
        assert!(clock.set_speed(4000, after(start, 1000)));
        assert!(!clock.set_speed(4000, after(start, 1500)));
        assert_eq!(clock.guest(after(start, 1000)), 1000 * MS);
        assert_eq!(clock.guest(after(start, 1250)), 2000 * MS);
        // A field 16 ms of guest time away comes in 4 ms.
        assert_eq!(clock.wait(2016 * MS, after(start, 1250)), Wait::After(Duration::from_millis(4)));
        // Back to normal speed: on from there, at the host's pace.
        assert!(clock.set_speed(NORMAL_SPEED, after(start, 1250)));
        assert_eq!(clock.guest(after(start, 1350)), 2100 * MS);
        // Held while fast: still, and fast again afterwards.
        clock.set_speed(2000, after(start, 1350));
        clock.set_held(true, after(start, 1350));
        assert_eq!(clock.guest(after(start, 9000)), 2100 * MS);
        clock.set_held(false, after(start, 9000));
        assert_eq!(clock.guest(after(start, 9100)), 2300 * MS);
    }

    #[test]
    fn it_never_goes_back_and_keeps_its_speed_within_bounds() {
        let start = Instant::now();
        let mut clock = Clock::new(after(start, 500));
        // A host time from before the clock's own start reads as the start.
        assert_eq!(clock.guest(start), 0);
        clock.set_held(true, after(start, 700));
        assert_eq!(clock.guest(after(start, 600)), 200 * MS);
        // A change stamped earlier than the last one does not move the clock back either.
        clock.set_held(false, after(start, 600));
        assert_eq!(clock.guest(after(start, 700)), 200 * MS);
        assert_eq!(clock.guest(after(start, 800)), 300 * MS);
        clock.set_speed(0, after(start, 800));
        assert_eq!(clock.speed(), 100);
        clock.set_speed(u32::MAX, after(start, 800));
        assert_eq!(clock.speed(), MAX_SPEED);
        // A wait is rounded up to a whole nanosecond of the host's.
        clock.set_speed(3000, after(start, 800));
        assert_eq!(clock.wait(clock.guest(after(start, 800)) + 10, after(start, 800)), Wait::After(Duration::from_nanos(4)));
    }

    #[test]
    fn ticks_and_nanoseconds_convert_both_ways() {
        assert_eq!(ticks(1_000_000_000), TIMEBASE_HZ);
        assert_eq!(nanos(TIMEBASE_HZ), 1_000_000_000);
        // Rounded up, so a timer set for some ticks never fires before they have passed.
        assert!(ticks(nanos(1)) >= 1);
        assert!(ticks(nanos(12_345)) >= 12_345);
    }
}
