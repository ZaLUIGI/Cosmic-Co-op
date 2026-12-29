//! A real Wii Remote, with its Nunchuk, played as on the console: its buttons, its pointer by
//! the sensor bar's lights, its own movement for shakes and tilts, its motor and its lights.
//!
//! The remote is a Bluetooth HID device once it is paired with the computer. It is talked to
//! in its own reports ([`protocol`]) on a thread of its own ([`link`]): on Windows with the
//! system's own calls (`own.rs`), and through SDL 3's HID functions (`crate::sdl::Hid`) where
//! that does not get it read; on macOS with the system's own Bluetooth calls (`darwin.rs`), and
//! through SDL's for a remote the system has connected as a HID device itself; elsewhere
//! through SDL's. What is said to it and what its answers
//! mean is one remote's [`session`], which knows nothing of threads or devices and is tested
//! without either. The
//! game is given what the remote does the same way it is given a keyboard's or a gamepad's:
//! in the records its controller library would have made (`crate::kpad`), which here carry the
//! remote's own acceleration instead of a made-up one.
//!
//! Up to two remotes are read: the first found is the first player's, and the second is the
//! second player's while the settings give that player a Wii Remote.

#[cfg(target_os = "macos")]
mod darwin;
mod link;
#[cfg(windows)]
mod own;
pub mod protocol;
pub mod session;
pub(crate) mod speaker;

#[cfg(not(test))]
pub use link::Remotes;
pub use protocol::Bar;
pub use session::Config;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How many remotes are read.
pub const REMOTES: usize = 2;

/// How many reports' movement is kept between two reads of a remote: more than come between
/// two frames of a game that runs slowly. Older ones are dropped.
pub const MOST: usize = 8;

/// What a remote felt at one report: its own acceleration and its Nunchuk's, each as the
/// game's library has it, in multiples of the Earth's pull.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub acc: [f32; 3],
    pub nunchuk_acc: [f32; 3],
}

impl Moment {
    /// Lying flat and still.
    pub const REST: Moment = Moment { acc: [0.0, -1.0, 0.0], nunchuk_acc: [0.0, -1.0, 0.0] };

    /// Part of the way from this one to `other`.
    pub fn towards(&self, other: &Moment, part: f32) -> Moment {
        let mix = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * part);
        Moment { acc: mix(self.acc, other.acc), nunchuk_acc: mix(self.nunchuk_acc, other.nunchuk_acc) }
    }
}

impl Default for Moment {
    fn default() -> Self {
        Moment::REST
    }
}

/// How a real remote moved since it was last read, for the records the game is given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Real {
    /// What it felt at each report since then, oldest first: the first `count` count.
    pub moments: [Moment; MOST],
    pub count: usize,
    /// What it felt last, whenever that was.
    pub last: Moment,
    /// How it sees the sensor bar lie and how far away, while it sees it.
    pub horizon: Option<([f32; 2], f32)>,
}

impl Real {
    /// A remote that felt `moments` since the last read (the newest `MOST` of them).
    pub fn of(moments: &[Moment], last: Moment) -> Real {
        let newest = &moments[moments.len().saturating_sub(MOST)..];
        let mut kept = [Moment::REST; MOST];
        kept[..newest.len()].copy_from_slice(newest);
        Real { moments: kept, count: newest.len(), last: newest.last().copied().unwrap_or(last), horizon: None }
    }

    /// What it felt `part` of the way (0 to 1) from `before`, the last read's end, to its
    /// newest report: the reports come less often than the game's library makes records, so
    /// the records between two reports lie between them.
    pub fn at(&self, before: &Moment, part: f32) -> Moment {
        let count = self.count.min(MOST);
        if count == 0 {
            return self.last;
        }
        let along = part.clamp(0.0, 1.0) * count as f32;
        let index = (along.floor() as usize).min(count - 1);
        let from = if index == 0 { before } else { &self.moments[index - 1] };
        from.towards(&self.moments[index], along - index as f32)
    }
}

/// One remote as the input host reads it: what it holds and points at now, and what it did
/// since the last read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// Every button of the remote and its Nunchuk held now or since the last read
    /// ([`crate::button`]), so that a press shorter than a frame still counts.
    pub buttons: u32,
    /// The Nunchuk's stick, while one is plugged in.
    pub stick: Option<[f32; 2]>,
    /// Where it points, while it sees the sensor bar.
    pub pointer: Option<[f32; 2]>,
    pub real: Real,
    /// How long ago it was last moved or a button of it used.
    pub idle: Duration,
}

/// What the settings page says of a remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// Its battery, 0 (empty) to 4 (full), as the game's library counts it, and whether the
    /// remote itself says it is low.
    pub battery: u8,
    pub battery_low: bool,
    pub nunchuk: bool,
    /// It sees the sensor bar now.
    pub sees_bar: bool,
}

/// True while remotes are being read: the gamepad readers then leave a Wii Remote alone, which
/// some systems show as a gamepad too.
static READING: AtomicBool = AtomicBool::new(false);

pub fn reading() -> bool {
    READING.load(Ordering::Relaxed)
}

#[cfg_attr(test, allow(dead_code))]
pub(crate) fn set_reading(on: bool) {
    READING.store(on, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_records_between_two_reports_lie_between_them() {
        let at = |x: f32| Moment { acc: [x, -1.0, 0.0], nunchuk_acc: [0.0, -1.0, x] };
        let real = Real::of(&[at(1.0), at(3.0)], Moment::REST);
        let before = at(0.0);
        // Two reports for four records: half way to the first, the first, half way on, the second.
        let read: Vec<f32> = (1..=4).map(|i| real.at(&before, i as f32 / 4.0).acc[0]).collect();
        assert_eq!(read, [0.5, 1.0, 2.0, 3.0]);
        assert_eq!(real.at(&before, 1.0).nunchuk_acc, [0.0, -1.0, 3.0]);
        assert_eq!(real.last, at(3.0));
        // Nothing new: as it was last.
        let still = Real::of(&[], at(2.0));
        assert_eq!((still.count, still.at(&before, 0.5)), (0, at(2.0)));
        // More than are kept: the newest stay.
        let many: Vec<Moment> = (0..12).map(|i| at(i as f32)).collect();
        let real = Real::of(&many, Moment::REST);
        assert_eq!((real.count, real.moments[0], real.last), (MOST, at(4.0), at(11.0)));
        assert_eq!(real.at(&before, 1.0), at(11.0));
    }
}
