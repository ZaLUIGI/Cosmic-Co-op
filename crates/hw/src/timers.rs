//! Guest-time event scheduling: one thread that sleeps until the earliest deadline and then tells
//! the machine which event fired.
//!
//! Deadlines are times of the guest's clock (`sb4_runtime::clock`, nanoseconds), not the host's:
//! while that clock stands still nothing comes due, and when it runs on, every deadline is as
//! far away as it was. While it runs fast, they come sooner.

use sb4_runtime::clock::{self, Wait};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Decrementer,
    VideoField,
    AudioFrame,
}

const EVENTS: [Event; 3] = [Event::Decrementer, Event::VideoField, Event::AudioFrame];

/// While the clock stands still the thread looks again this often, in case a wake-up was lost.
const HELD_LOOK: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct Timers {
    deadlines: Mutex<[Option<u64>; 3]>,
    changed: Condvar,
}

impl Timers {
    fn slot(event: Event) -> usize {
        EVENTS.iter().position(|&e| e == event).unwrap()
    }

    /// Schedules (or reschedules) an event for the guest time `at`.
    pub fn schedule(&self, event: Event, at: u64) {
        self.deadlines.lock().unwrap()[Timers::slot(event)] = Some(at);
        self.changed.notify_all();
    }

    pub fn cancel(&self, event: Event) {
        self.deadlines.lock().unwrap()[Timers::slot(event)] = None;
    }

    /// The guest's clock was stopped, started or changed speed: the wait is worked out again.
    pub fn clock_changed(&self) {
        // Taken and let go, so that a thread between working out its wait and starting it has
        // started it by the time it is woken.
        drop(self.deadlines.lock().unwrap());
        self.changed.notify_all();
    }

    /// Runs forever on the timer thread, calling `fire` for each event as it comes due, with
    /// the guest time it was due at.
    pub fn run(&self, fire: impl Fn(Event, u64)) -> ! {
        let mut deadlines = self.deadlines.lock().unwrap();
        loop {
            let next = deadlines
                .iter()
                .enumerate()
                .filter_map(|(i, d)| d.map(|at| (at, i)))
                .min();
            match next {
                None => deadlines = self.changed.wait(deadlines).unwrap(),
                Some((at, i)) => match clock::wait(at) {
                    Wait::Now => {
                        deadlines[i] = None;
                        drop(deadlines);
                        // For the frame log: an event that comes late, or takes long. Late by the
                        // guest's clock, as long by the host's at the speed the clock runs.
                        if sb4_perf::logging() {
                            let speed = u64::from(clock::speed().max(1));
                            let late = Duration::from_nanos(clock::now().saturating_sub(at).saturating_mul(u64::from(clock::NORMAL_SPEED)) / speed);
                            if late >= sb4_perf::SLOW {
                                sb4_perf::note(["decrementer late", "video field late", "audio frame late"][i], late);
                            }
                        }
                        let firing = sb4_perf::timing();
                        fire(EVENTS[i], at);
                        sb4_perf::slow(["decrementer took", "video field took", "audio frame took"][i], firing);
                        deadlines = self.deadlines.lock().unwrap();
                    }
                    Wait::After(wait) => deadlines = self.changed.wait_timeout(deadlines, wait).unwrap().0,
                    Wait::Held => deadlines = self.changed.wait_timeout(deadlines, HELD_LOOK).unwrap().0,
                },
            }
        }
    }
}
