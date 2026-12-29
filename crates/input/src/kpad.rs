//! Wii Remote library (KPAD) status records built from the player's input.
//!
//! The game reads its controller through KPAD, which turns raw remote reports (200 a second)
//! into 240-byte status records: buttons with press/release edges and auto-repeat, the
//! accelerometers in g, the pointer, and the Nunchuk. [`Synth`] produces the same records from
//! a [`Remote`], so the game's own input code runs unchanged on top of them. The layout and
//! value conventions are this game's SDK version (KPAD build of December 2009).

use crate::wiimote::Moment;
use crate::wiimote::protocol::{MOST_NUNCHUK_PULLS, MOST_PULLS, at_most};
use crate::{Remote, button};

/// Size of one status record.
pub const STATUS_SIZE: usize = 0xF0;
/// Remote reports per second, the rate KPAD samples at.
pub const SAMPLE_RATE: f64 = 200.0;
/// Most records produced for one read (a long stall does not replay seconds of samples).
const MAX_PER_READ: usize = 16;

/// Button bits in `hold`, `trig` and `release`. The D-pad is named as seen holding the remote
/// pointed at the screen.
pub mod bits {
    pub const LEFT: u32 = 0x0001;
    pub const RIGHT: u32 = 0x0002;
    pub const DOWN: u32 = 0x0004;
    pub const UP: u32 = 0x0008;
    pub const PLUS: u32 = 0x0010;
    pub const TWO: u32 = 0x0100;
    pub const ONE: u32 = 0x0200;
    pub const B: u32 = 0x0400;
    pub const A: u32 = 0x0800;
    pub const MINUS: u32 = 0x1000;
    /// Nunchuk.
    pub const Z: u32 = 0x2000;
    pub const C: u32 = 0x4000;
    /// Set in `hold` on frames where held buttons auto-repeat.
    pub const REPEAT: u32 = 0x8000_0000;
}

/// Device types (`dev_type`).
/// A remote with nothing plugged in.
pub const DEV_CORE: u8 = 0;
pub const DEV_NUNCHUK: u8 = 1;
pub const DEV_NONE: u8 = 253;
/// Data format of a remote with a Nunchuk reporting buttons, acceleration and pointer.
pub const FORMAT_NUNCHUK_ACC_POINTER: u8 = 5;
/// The format of a remote alone: buttons, acceleration and pointer.
pub const FORMAT_CORE_ACC_POINTER: u8 = 2;

/// The remote at rest, held level and pointed at the screen: gravity along -y, in g.
const REST: [f32; 3] = [0.0, -1.0, 0.0];
/// Shake pose: 1.5 g from rest along x only, so the game's swing test (at least 1 g between
/// samples 20 apart) fires and its twist test (on the z axis) does not.
const SHAKE: [f32; 3] = [1.5, -1.0, 0.0];
/// The Nunchuk's swing test needs 2 g; KPAD clamps Nunchuk acceleration to ±2.1 g.
const NUNCHUK_SHAKE: [f32; 3] = [2.1, 0.0, 0.0];
/// Samples a shake pose is held. Exactly this long: a shorter pulse makes the game see a
/// second swing when the pulse leaves its 20-sample comparison window.
const SHAKE_SAMPLES: u32 = 20;
/// Samples from one shake's start to the next (the swing window plus the spin's cooldown).
const SHAKE_PERIOD: u32 = 70;
/// Distance to the sensor bar reported with the pointer, in metres.
const POINTER_DISTANCE: f32 = 1.5;
/// Samples over which the step fades out between the made-up remote's acceleration and a real
/// remote's, when one takes over from the other (half a second). A real remote is rarely held
/// as the made-up one lies, and the game's swing test compares samples 20 apart: spread over
/// this many, the largest step there can be (a remote held upside down, 2 g) is 0.4 g to that
/// test, and a remote picked up or put down is never taken for a swing.
const CARRY_SAMPLES: u32 = 100;

/// KPAD's auto-repeat state for one channel, in samples: the four u16 fields that
/// `KPADSetBtnRepeat` sets and every read updates. Turning auto-repeat off sets a delay of
/// [`Repeat::NEVER`], which the count never reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repeat {
    /// Samples the buttons have been held unchanged (kept below `NEVER`).
    pub count: u16,
    /// Count at which the next repeat fires.
    pub threshold: u16,
    /// Samples from a press to the first repeat.
    pub delay: u16,
    /// Samples between later repeats.
    pub pulse: u16,
}

impl Default for Repeat {
    /// Auto-repeat off, as KPAD starts.
    fn default() -> Self {
        Self::new(Self::NEVER, 0)
    }
}

impl Repeat {
    /// The count wraps here, so a delay this large never fires.
    pub const NEVER: u16 = 40000;
    /// How far count and threshold are lowered together once the count passes it.
    const REBASE: u16 = 20000;

    /// As `KPADSetBtnRepeat` leaves it.
    pub const fn new(delay: u16, pulse: u16) -> Self {
        Self { count: 0, threshold: delay, delay, pulse }
    }

    /// Advances over one read of `samples` samples with these buttons; true when the read
    /// carries the repeat flag. KPAD sets it on a press when repeat is on, and while buttons
    /// stay held each time the count reaches the threshold, which then moves on by `pulse`.
    fn step(&mut self, hold: u32, trig: u32, release: u32, samples: usize) -> bool {
        if trig | release != 0 {
            self.count = 0;
            self.threshold = self.delay;
            return trig != 0 && self.pulse != 0;
        }
        if hold == 0 {
            return false;
        }
        // KPAD stores these as u16, so sums wrap the same way.
        self.count = self.count.wrapping_add(samples as u16);
        if self.count >= Self::NEVER {
            self.count -= Self::NEVER;
        }
        if self.count < self.threshold {
            return false;
        }
        self.threshold = self.threshold.wrapping_add(self.pulse);
        if self.count >= Self::REBASE {
            self.count -= Self::REBASE;
            self.threshold = self.threshold.wrapping_sub(Self::REBASE);
        }
        true
    }
}

/// One status record.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub hold: u32,
    pub trig: u32,
    pub release: u32,
    pub acc: [f32; 3],
    pub acc_value: f32,
    pub acc_speed: f32,
    pub pos: [f32; 2],
    pub vec: [f32; 2],
    pub speed: f32,
    pub horizon: [f32; 2],
    pub hori_vec: [f32; 2],
    pub hori_speed: f32,
    pub dist: f32,
    pub dist_vec: f32,
    pub dist_speed: f32,
    pub acc_vertical: [f32; 2],
    pub dev_type: u8,
    pub wpad_err: i8,
    pub dpd_valid_fg: i8,
    pub data_format: u8,
    /// Nunchuk stick, x right and y up.
    pub stick: [f32; 2],
    pub nunchuk_acc: [f32; 3],
    pub nunchuk_acc_value: f32,
    pub nunchuk_acc_speed: f32,
}

impl Status {
    /// The record as the console stores it (big-endian). Bytes not listed (the MotionPlus
    /// block this game never enables, padding) are zero.
    pub fn to_bytes(&self) -> [u8; STATUS_SIZE] {
        let mut b = [0u8; STATUS_SIZE];
        let mut put = |at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_be_bytes());
        put(0x00, self.hold);
        put(0x04, self.trig);
        put(0x08, self.release);
        let floats: [(usize, &[f32]); 17] = [
            (0x0C, &self.acc),
            (0x18, &[self.acc_value]),
            (0x1C, &[self.acc_speed]),
            (0x20, &self.pos),
            (0x28, &self.vec),
            (0x30, &[self.speed]),
            (0x34, &self.horizon),
            (0x3C, &self.hori_vec),
            (0x44, &[self.hori_speed]),
            (0x48, &[self.dist]),
            (0x4C, &[self.dist_vec]),
            (0x50, &[self.dist_speed]),
            (0x54, &self.acc_vertical),
            (0x60, &self.stick),
            (0x68, &self.nunchuk_acc),
            (0x74, &[self.nunchuk_acc_value]),
            (0x78, &[self.nunchuk_acc_speed]),
        ];
        for (at, values) in floats {
            for (i, v) in values.iter().enumerate() {
                put(at + 4 * i, v.to_bits());
            }
        }
        b[0x5C] = self.dev_type;
        b[0x5D] = self.wpad_err as u8;
        b[0x5E] = self.dpd_valid_fg as u8;
        b[0x5F] = self.data_format;
        b
    }
}

/// The game's button bits for a [`Remote`]'s buttons.
pub fn buttons(held: u32) -> u32 {
    const MAP: [(u32, u32); 12] = [
        (button::A, bits::A),
        (button::B, bits::B),
        (button::ONE, bits::ONE),
        (button::TWO, bits::TWO),
        (button::PLUS, bits::PLUS),
        (button::MINUS, bits::MINUS),
        (button::UP, bits::UP),
        (button::DOWN, bits::DOWN),
        (button::LEFT, bits::LEFT),
        (button::RIGHT, bits::RIGHT),
        (button::Z, bits::Z),
        (button::C, bits::C),
    ];
    MAP.iter().filter(|(from, _)| held & from != 0).fold(0, |acc, (_, to)| acc | to)
}

fn length(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

fn distance(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt()
}

/// KPAD's tilt summary of an acceleration: (horizontal part, -z) over the length.
fn vertical(acc: [f32; 3]) -> [f32; 2] {
    let len = length(&acc);
    if len == 0.0 {
        return [1.0, 0.0];
    }
    [(acc[0] * acc[0] + acc[1] * acc[1]).sqrt() / len, -acc[2] / len]
}

/// Builds status records from the player's input, keeping what KPAD keeps between reads:
/// the previous buttons, the pointer, motion, and samples owed. (The auto-repeat state lives
/// in the game's KPAD block, where `KPADSetBtnRepeat` resets it, and is passed to each read.)
#[derive(Clone, Debug)]
pub struct Synth {
    prev_hold: u32,
    /// Samples owed for elapsed time (can dip below zero after a read that had to return one
    /// sample early).
    owed: f64,
    /// Last pointer position (kept while the pointer is off screen, as KPAD does).
    pos: Option<[f32; 2]>,
    /// The pointer was on screen at the last read.
    pointing: bool,
    acc: [f32; 3],
    nunchuk_acc: [f32; 3],
    /// Samples left in the current shake pose.
    shake_left: u32,
    /// Samples since the last shake started.
    since_shake: u32,
    /// A Nunchuk is plugged in (the first player's remote); the second player's has none.
    nunchuk: bool,
    /// The last record was a real remote's, and what that remote felt at the end of the last
    /// read (see [`crate::wiimote::Real::at`]).
    was_real: bool,
    real_before: Moment,
    /// What is left of the step between the made-up acceleration and a real remote's since one
    /// took over from the other, and for how many samples more (see [`CARRY_SAMPLES`]).
    carry: Moment,
    carry_left: u32,
}

impl Default for Synth {
    fn default() -> Self {
        Self::new()
    }
}

impl Synth {
    pub fn new() -> Self {
        Self {
            prev_hold: 0,
            owed: 0.0,
            pos: None,
            pointing: false,
            acc: REST,
            nunchuk_acc: REST,
            shake_left: 0,
            since_shake: SHAKE_PERIOD,
            nunchuk: true,
            was_real: false,
            real_before: Moment::REST,
            carry: Moment { acc: [0.0; 3], nunchuk_acc: [0.0; 3] },
            carry_left: 0,
        }
    }

    /// A remote with no Nunchuk: its records say so, and carry no stick.
    pub fn core() -> Self {
        Self { nunchuk: false, ..Self::new() }
    }

    /// Records for one read, newest first: as many as `elapsed` seconds of 200 Hz sampling
    /// owe, at least one (the game treats a read without records as a stalled remote) and at
    /// most `max`. Advances the channel's auto-repeat state by the samples returned.
    pub fn read(&mut self, remote: &Remote, elapsed: f64, max: usize, repeat: &mut Repeat) -> Vec<Status> {
        if max == 0 {
            return Vec::new();
        }
        self.owed += elapsed.max(0.0) * SAMPLE_RATE;
        let n = (self.owed.floor().max(1.0) as usize).min(max).min(MAX_PER_READ);
        self.owed = (self.owed - n as f64).clamp(-1.0, 1.0);

        // Buttons: one set per read, as KPAD computes them from the newest report.
        let hold = buttons(remote.buttons);
        let trig = hold & !self.prev_hold;
        let release = self.prev_hold & !hold;
        self.prev_hold = hold;
        let hold = if repeat.step(hold, trig, release, n) { hold | bits::REPEAT } else { hold };

        // Glide from the last position only while pointing continues; a pointer coming back on
        // screen appears where it is.
        let start = match (self.pos, remote.pointer) {
            (Some(p), Some(_)) if self.pointing => p,
            (_, Some(target)) => target,
            (p, None) => p.unwrap_or([0.0, 0.0]),
        };
        let mut prev_pos = start;
        let mut out = Vec::with_capacity(n);
        let add = |a: [f32; 3], b: [f32; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
        let less = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        // A real remote that was not read until now starts from where it is, not from where it
        // was when it was last read.
        if let Some(real) = remote.real.filter(|_| !self.was_real) {
            self.real_before = if real.count > 0 { real.moments[0] } else { real.last };
        }
        for i in 0..n {
            // Motion: start a shake when asked and allowed.
            self.since_shake = self.since_shake.saturating_add(1);
            if remote.shake && self.shake_left == 0 && self.since_shake >= SHAKE_PERIOD {
                self.shake_left = SHAKE_SAMPLES;
                self.since_shake = 0;
            }
            let (acc, nunchuk_acc) = if self.shake_left > 0 {
                self.shake_left -= 1;
                (SHAKE, NUNCHUK_SHAKE)
            } else {
                (REST, REST)
            };
            // A real remote's own acceleration, with a shake asked for by a key or a gamepad
            // button added to it.
            // (No axis says more than the console's library lets it: see `wiimote::protocol`.)
            let (mut acc, mut nunchuk_acc) = match &remote.real {
                Some(real) => {
                    let felt = real.at(&self.real_before, (i + 1) as f32 / n as f32);
                    (at_most(add(felt.acc, less(acc, REST)), MOST_PULLS), at_most(add(felt.nunchuk_acc, less(nunchuk_acc, REST)), MOST_NUNCHUK_PULLS))
                }
                None => (acc, nunchuk_acc),
            };
            if remote.real.is_some() != self.was_real {
                self.was_real = remote.real.is_some();
                self.carry = Moment { acc: less(self.acc, acc), nunchuk_acc: less(self.nunchuk_acc, nunchuk_acc) };
                self.carry_left = CARRY_SAMPLES;
            }
            if self.carry_left > 0 {
                self.carry_left -= 1;
                let part = self.carry_left as f32 / CARRY_SAMPLES as f32;
                acc = add(acc, self.carry.acc.map(|g| g * part));
                nunchuk_acc = add(nunchuk_acc, self.carry.nunchuk_acc.map(|g| g * part));
            }
            let acc_speed = distance(&acc, &self.acc);
            let nunchuk_acc_speed = distance(&nunchuk_acc, &self.nunchuk_acc);
            self.acc = acc;
            self.nunchuk_acc = nunchuk_acc;

            // Pointer: move evenly across this read's samples.
            let (pos, valid) = match remote.pointer {
                Some(target) => {
                    let t = (i + 1) as f32 / n as f32;
                    ([start[0] + (target[0] - start[0]) * t, start[1] + (target[1] - start[1]) * t], 2)
                }
                None => (start, 0),
            };
            let vec = if valid != 0 { [pos[0] - prev_pos[0], pos[1] - prev_pos[1]] } else { [0.0, 0.0] };
            prev_pos = pos;
            // How a real remote sees the sensor bar lie, and how far off; the made-up one is held
            // level at a usual distance.
            let (horizon, dist) = remote.real.and_then(|real| real.horizon).unwrap_or(([1.0, 0.0], POINTER_DISTANCE));

            out.push(Status {
                hold,
                trig,
                release,
                acc,
                acc_value: length(&acc),
                acc_speed,
                pos,
                vec,
                speed: length(&vec),
                horizon,
                hori_vec: [0.0, 0.0],
                hori_speed: 0.0,
                dist,
                dist_vec: 0.0,
                dist_speed: 0.0,
                acc_vertical: vertical(acc),
                dev_type: if self.nunchuk { DEV_NUNCHUK } else { DEV_CORE },
                wpad_err: 0,
                dpd_valid_fg: valid,
                data_format: if self.nunchuk { FORMAT_NUNCHUK_ACC_POINTER } else { FORMAT_CORE_ACC_POINTER },
                stick: if self.nunchuk { remote.stick } else { [0.0; 2] },
                nunchuk_acc: if self.nunchuk { nunchuk_acc } else { [0.0; 3] },
                nunchuk_acc_value: if self.nunchuk { length(&nunchuk_acc) } else { 0.0 },
                nunchuk_acc_speed: if self.nunchuk { nunchuk_acc_speed } else { 0.0 },
            });
        }
        self.pos = remote.pointer.map(|_| prev_pos).or(self.pos);
        self.pointing = remote.pointer.is_some();
        if let Some(real) = &remote.real {
            self.real_before = real.last;
        }
        out.reverse();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f64 = 1.0 / 60.0;
    /// The game's setting: about 0.42 s to the first repeat, then every 0.085 s.
    fn game_repeat() -> Repeat {
        Repeat::new(83, 17)
    }

    fn press(buttons: u32) -> Remote {
        Remote { buttons, ..Remote::default() }
    }

    #[test]
    fn a_remote_alone_says_so_and_carries_no_stick() {
        let remote = Remote { buttons: button::A, stick: [0.5, 0.5], pointer: Some([0.1, 0.2]), shake: false, lean: None, real: None };
        let mut repeat = game_repeat();
        let alone = Synth::core().read(&remote, FRAME, 16, &mut repeat);
        let r = alone[0];
        assert_eq!((r.dev_type, r.wpad_err, r.data_format), (DEV_CORE, 0, FORMAT_CORE_ACC_POINTER));
        assert_eq!((r.hold & !bits::REPEAT, r.pos, r.dpd_valid_fg), (bits::A, [0.1, 0.2], 2));
        assert_eq!((r.stick, r.nunchuk_acc, r.nunchuk_acc_value), ([0.0; 2], [0.0; 3], 0.0));
        // The first player's still has its Nunchuk.
        let with = Synth::new().read(&remote, FRAME, 16, &mut game_repeat());
        assert_eq!((with[0].dev_type, with[0].stick), (DEV_NUNCHUK, [0.5, 0.5]));
    }

    #[test]
    fn layout_matches_the_sdk() {
        let s = Status {
            hold: 0x800,
            acc: REST,
            pos: [0.5, -0.25],
            dist: 1.5,
            dev_type: DEV_NUNCHUK,
            wpad_err: -1,
            dpd_valid_fg: 2,
            data_format: 5,
            stick: [0.0, 1.0],
            nunchuk_acc: REST,
            ..Status::default()
        };
        let b = s.to_bytes();
        assert_eq!(&b[0..4], &[0, 0, 8, 0]);
        assert_eq!(f32::from_be_bytes(b[0x10..0x14].try_into().unwrap()), -1.0);
        assert_eq!(f32::from_be_bytes(b[0x20..0x24].try_into().unwrap()), 0.5);
        assert_eq!(f32::from_be_bytes(b[0x24..0x28].try_into().unwrap()), -0.25);
        assert_eq!(f32::from_be_bytes(b[0x48..0x4C].try_into().unwrap()), 1.5);
        assert_eq!(&b[0x5C..0x60], &[1, 0xFF, 2, 5]);
        assert_eq!(f32::from_be_bytes(b[0x64..0x68].try_into().unwrap()), 1.0);
        assert_eq!(f32::from_be_bytes(b[0x6C..0x70].try_into().unwrap()), -1.0);
        assert!(b[0x7C..].iter().all(|&x| x == 0));
    }

    #[test]
    fn about_200_samples_a_second() {
        let mut s = Synth::new();
        let total: usize = (0..60).map(|_| s.read(&Remote::default(), FRAME, 120, &mut game_repeat()).len()).sum();
        assert!((198..=202).contains(&total), "{total}");
        // Never zero, never more than asked for.
        assert_eq!(s.read(&Remote::default(), 0.0, 120, &mut game_repeat()).len(), 1);
        assert_eq!(s.read(&Remote::default(), 1.0, 2, &mut game_repeat()).len(), 2);
    }

    #[test]
    fn button_edges_and_repeat() {
        let mut s = Synth::new();
        let mut repeat = game_repeat();
        let a = press(button::A);
        let first = s.read(&a, FRAME, 120, &mut repeat);
        assert!(first.iter().all(|r| r.hold == bits::A | bits::REPEAT && r.trig == bits::A && r.release == 0));
        let mut repeats = 0;
        for _ in 0..60 {
            let r = s.read(&a, FRAME, 120, &mut repeat)[0];
            assert_eq!(r.trig, 0);
            assert_eq!(r.hold & bits::A, bits::A);
            if r.hold & bits::REPEAT != 0 {
                repeats += 1;
            }
        }
        // Held for one second: first repeat after ~0.42 s, then every ~0.085 s.
        assert!((6..=8).contains(&repeats), "{repeats}");
        // A release restarts the count and carries no repeat flag.
        let up = s.read(&Remote::default(), FRAME, 120, &mut repeat)[0];
        assert_eq!((up.hold, up.trig, up.release), (0, 0, bits::A));
        assert_eq!((repeat.count, repeat.threshold), (0, 83));
        // Repeat off.
        let mut s = Synth::new();
        let r = s.read(&a, FRAME, 120, &mut Repeat::default())[0];
        assert_eq!(r.hold, bits::A);
    }

    /// The auto-repeat state, step by step as KPAD's code runs it.
    #[test]
    fn repeat_follows_kpad() {
        const A: u32 = bits::A;
        let fires = |r: &mut Repeat, reads: usize, samples: usize| {
            let mut at = Vec::new();
            for _ in 0..reads {
                if r.step(A, 0, 0, samples) {
                    at.push(r.count);
                }
            }
            at
        };

        // A press repeats at once when a pulse is set; then the delay, then every pulse, also
        // when the delay is shorter than the pulse.
        let mut r = Repeat::new(5, 17);
        assert!(r.step(A, A, 0, 3));
        assert_eq!((r.count, r.threshold), (0, 5));
        assert_eq!(fires(&mut r, 60, 1), [5, 22, 39, 56]);
        // A release never repeats, and restarts the count.
        assert!(!r.step(0, 0, A, 1));
        assert_eq!((r.count, r.threshold), (0, 5));
        // A delay of 0 does not repeat on every read.
        let mut r = Repeat::new(0, 17);
        r.step(A, A, 0, 1);
        assert_eq!(fires(&mut r, 40, 1), [1, 17, 34]);

        // No pulse: no repeat on the press, then every read once the delay is reached.
        let mut r = Repeat::new(4, 0);
        assert!(!r.step(A, A, 0, 1));
        assert_eq!(fires(&mut r, 6, 1), [4, 5, 6]);

        // Off: never, however long the buttons are held (the count wraps before it).
        let mut r = Repeat::default();
        assert!(!r.step(A, A, 0, 1));
        assert!(fires(&mut r, 1000, 120).is_empty());

        // Long holds: count and threshold drop by 20000 together and keep the rhythm.
        let mut r = Repeat::new(10, 7);
        r.step(A, A, 0, 1);
        let mut last = None;
        for sample in 1..=30000u32 {
            if r.step(A, 0, 0, 1) {
                let gap = last.map_or(sample, |l| sample - l);
                assert_eq!(gap, if last.is_none() { 10 } else { 7 }, "at {sample}");
                last = Some(sample);
            }
        }
        assert!(r.count < Repeat::REBASE);
    }

    #[test]
    fn nunchuk_buttons_and_stick() {
        let mut s = Synth::new();
        let r = Remote { buttons: button::Z | button::C, stick: [0.0, 1.0], ..Remote::default() };
        let r = s.read(&r, FRAME, 120, &mut Repeat::default())[0];
        assert_eq!(r.hold, bits::Z | bits::C);
        assert_eq!(r.stick, [0.0, 1.0]);
        assert_eq!((r.dev_type, r.wpad_err, r.data_format), (DEV_NUNCHUK, 0, FORMAT_NUNCHUK_ACC_POINTER));
        assert_eq!(r.acc, REST);
        assert_eq!(r.acc_vertical, [1.0, 0.0]);
    }

    /// The game's swing test, run over the samples oldest first: true when the acceleration
    /// differs by `threshold` g from the sample 20 earlier. Returns how many times it turns on.
    fn swings(history: &[[f32; 3]], threshold: f32) -> usize {
        let mut count = 0;
        let mut was = false;
        for i in 20..history.len() {
            let on = distance(&history[i], &history[i - 20]) >= threshold;
            if on && !was {
                count += 1;
            }
            was = on;
        }
        count
    }

    #[test]
    fn one_press_of_shake_is_one_swing_of_each() {
        let mut s = Synth::new();
        let (mut core, mut nunchuk) = (Vec::new(), Vec::new());
        for frame in 0..90 {
            let remote = Remote { shake: frame == 10, ..Remote::default() };
            let mut read = s.read(&remote, FRAME, 120, &mut game_repeat());
            read.reverse(); // oldest first
            for r in read {
                core.push(r.acc);
                nunchuk.push(r.nunchuk_acc);
                // The twist test (z) never sees motion.
                assert_eq!(r.acc[2], 0.0);
            }
        }
        assert_eq!(swings(&core, 1.0), 1);
        assert_eq!(swings(&nunchuk, 2.0), 1);
        // The pose is held for exactly 20 samples.
        assert_eq!(core.iter().filter(|a| **a == SHAKE).count(), 20);
    }

    /// A real remote that felt these accelerations since the last read (the last of them, or
    /// `last`, being what it feels now), its Nunchuk lying still.
    fn real(felt: &[[f32; 3]], last: [f32; 3]) -> Remote {
        let moment = |acc: [f32; 3]| Moment { acc, nunchuk_acc: REST };
        let moments: Vec<Moment> = felt.iter().map(|acc| moment(*acc)).collect();
        Remote { real: Some(crate::wiimote::Real::of(&moments, moment(last))), ..Remote::default() }
    }

    /// Reads one frame and adds its accelerations to `history`, oldest first.
    fn frame(s: &mut Synth, remote: &Remote, history: &mut Vec<[f32; 3]>) {
        let mut read = s.read(remote, FRAME, 120, &mut game_repeat());
        read.reverse();
        history.extend(read.iter().map(|r| r.acc));
    }

    #[test]
    fn a_real_remotes_own_movement_is_what_the_records_say() {
        let mut s = Synth::new();
        let four = 4.0 / SAMPLE_RATE + 1e-9;
        // Held still and tipped: once the hand-over has faded, the records say what it feels.
        let tipped = [0.0, -0.8, 0.6];
        for _ in 0..60 {
            s.read(&real(&[tipped, tipped], tipped), FRAME, 120, &mut game_repeat());
        }
        let r = s.read(&real(&[tipped, tipped], tipped), four, 120, &mut game_repeat());
        assert_eq!(r.len(), 4);
        assert!(r.iter().all(|r| r.acc == tipped && r.acc_speed == 0.0 && (r.acc_value - 1.0).abs() < 1e-6), "{:?}", r[0].acc);
        assert_eq!((r[0].nunchuk_acc, r[0].horizon, r[0].dist), (REST, [1.0, 0.0], POINTER_DISTANCE));
        // Two reports in a read of four records: the records between lie between them, the
        // newest first, and the speed is the step from one record to the next.
        let r = s.read(&real(&[[0.2, -0.8, 0.6], [0.6, -0.8, 0.6]], tipped), four, 120, &mut game_repeat());
        let x: Vec<f32> = r.iter().rev().map(|r| r.acc[0]).collect();
        let near = |a: f32, b: f32| (a - b).abs() < 1e-5;
        assert!(near(x[0], 0.1) && near(x[1], 0.2) && near(x[2], 0.4) && near(x[3], 0.6), "{x:?}");
        assert!(near(r[0].acc_speed, 0.2) && near(r[3].acc_speed, 0.1));
        // No report since the last read: as it was.
        let now = [0.6, -0.8, 0.6];
        let r = s.read(&real(&[], now), four, 120, &mut game_repeat());
        assert!(r.iter().all(|r| r.acc == now && r.acc_speed == 0.0));
        // A shake asked for by a key is added to what the remote feels.
        let shaken = Remote { shake: true, ..real(&[now], now) };
        let r = s.read(&shaken, four, 120, &mut game_repeat());
        assert!(near(r[0].acc[0], 0.6 + 1.5) && near(r[0].acc[1], -0.8) && near(r[0].nunchuk_acc[0], 2.1));
        // How it sees the sensor bar lie and how far off are the records' too.
        let mut seeing = real(&[now], now);
        seeing.real.as_mut().unwrap().horizon = Some(([0.0, -1.0], 2.25));
        seeing.pointer = Some([0.1, 0.1]);
        let r = s.read(&seeing, four, 120, &mut game_repeat());
        assert_eq!((r[0].horizon, r[0].dist, r[0].dpd_valid_fg), ([0.0, -1.0], 2.25, 2));
    }

    #[test]
    fn a_remote_picked_up_or_put_down_is_not_a_swing() {
        let mut s = Synth::new();
        let mut history = Vec::new();
        for _ in 0..30 {
            frame(&mut s, &Remote::default(), &mut history);
        }
        // A real remote takes over, held upside down: as far from the made-up one's rest as a
        // remote can be held. Later it is put down, and the made-up one is back.
        let upside_down = [0.0, 1.0, 0.0];
        for _ in 0..60 {
            frame(&mut s, &real(&[upside_down, upside_down], upside_down), &mut history);
        }
        assert_eq!(*history.last().unwrap(), upside_down);
        for _ in 0..60 {
            frame(&mut s, &Remote::default(), &mut history);
        }
        assert_eq!(*history.last().unwrap(), REST);
        assert_eq!(swings(&history, 1.0), 0);
        // No two neighbours are further apart than the fade's step.
        let step = history.windows(2).map(|pair| distance(&pair[0], &pair[1])).fold(0.0f32, f32::max);
        assert!(step < 0.03, "{step}");
        // One that was read before, left, and is back held another way starts from where it is.
        let on_its_side = [-1.0, 0.0, 0.0];
        let before = history.len();
        for _ in 0..60 {
            frame(&mut s, &real(&[on_its_side, on_its_side], on_its_side), &mut history);
        }
        assert_eq!(*history.last().unwrap(), on_its_side);
        assert_eq!(swings(&history[before - 20..], 1.0), 0);
    }

    #[test]
    fn a_real_shake_is_a_swing_though_the_remote_was_only_just_picked_up() {
        let mut s = Synth::new();
        let mut history = Vec::new();
        for _ in 0..30 {
            frame(&mut s, &Remote::default(), &mut history);
        }
        // Picked up with a shake: it stirs, then is thrown to the side and back.
        let still = [0.0, -1.0, 0.0];
        frame(&mut s, &real(&[[0.15, -1.0, 0.0]], still), &mut history);
        let before = history.len();
        for _ in 0..6 {
            frame(&mut s, &real(&[[2.5, -1.0, 0.0], [2.5, -1.0, 0.0]], still), &mut history);
        }
        for _ in 0..30 {
            frame(&mut s, &real(&[still, still], still), &mut history);
        }
        assert!(swings(&history, 1.0) >= 1);
        // The fade takes nothing off it worth the name.
        let most = history[before..].iter().map(|acc| acc[0]).fold(0.0f32, f32::max);
        assert!(most > 2.3, "{most}");
    }

    #[test]
    fn holding_shake_repeats_with_gaps() {
        let mut s = Synth::new();
        let mut core = Vec::new();
        for _ in 0..120 {
            let mut read = s.read(&Remote { shake: true, ..Remote::default() }, FRAME, 120, &mut game_repeat());
            read.reverse();
            core.extend(read.iter().map(|r| r.acc));
        }
        let n = swings(&core, 1.0);
        // Two seconds of 400 samples at one shake per 70.
        assert!((5..=6).contains(&n), "{n}");
    }

    #[test]
    fn pointer_moves_evenly_and_goes_off_screen() {
        let mut s = Synth::new();
        let at = |p| Remote { pointer: Some(p), ..Remote::default() };
        let r = s.read(&at([0.0, 0.0]), FRAME, 120, &mut game_repeat());
        assert!(r.iter().all(|r| r.dpd_valid_fg == 2 && r.pos == [0.0, 0.0] && r.speed == 0.0));
        let r = s.read(&at([0.3, 0.0]), 3.0 / SAMPLE_RATE + 1e-9, 120, &mut game_repeat());
        assert_eq!(r.len(), 3);
        // Newest first: 0.3, 0.2, 0.1.
        for (rec, x) in r.iter().zip([0.3, 0.2, 0.1]) {
            assert!((rec.pos[0] - x).abs() < 1e-6 && (rec.vec[0] - 0.1).abs() < 1e-6, "{rec:?}");
        }
        let off = s.read(&Remote::default(), FRAME, 120, &mut game_repeat());
        assert!(off.iter().all(|r| r.dpd_valid_fg == 0 && r.speed == 0.0 && (r.pos[0] - 0.3).abs() < 1e-6));
        // Back on screen elsewhere: no sweep from the old spot.
        let back = s.read(&at([-0.5, 0.5]), FRAME, 120, &mut game_repeat());
        assert!(back.iter().all(|r| r.pos == [-0.5, 0.5]));
    }
}
