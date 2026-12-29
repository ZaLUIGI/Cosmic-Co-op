//! How Yoshi's body sways on the coil of a Spring: it has a weight of its own, so it stays behind, swings and settles.
//! The coil's upper end goes with it and its lower end stands still, which bends it.

use crate::coop::matrix::Mtx;

/// How far his body leans on the coil: the length it leans over, and the most it does (radians).
const LENGTH: f32 = 82.0;
const MOST_LEAN: f32 = 0.55;
/// The most he is pressed down or pulled up.
const MOST_PRESSED: f32 = 16.0;
/// What pulls him back over the coil, and what of his swing is lost each frame.
const PULL: f32 = 0.12;
const LOSS: f32 = 0.14;
/// How far he stays behind at a speed, sideways only, and how much of a change of speed he feels each way.
const BEHIND: f32 = 0.8;
const FELT: [f32; 3] = [1.0, 0.3, 1.0];
/// A change of speed that is a warp.
const WARP: f32 = 120.0;

#[derive(Clone, Copy, Default)]
pub struct Sway {
    frame: Option<u32>,
    place: [f32; 3],
    speed: [f32; 3],
    /// How far his body is from where it rests, in his own directions, and how fast it moves there.
    off: [f32; 3],
    moves: [f32; 3],
}

impl Sway {
    /// Takes him on to `frame`, with his feet at `base`.
    pub fn step(&mut self, frame: u32, base: &Mtx) {
        if self.frame == Some(frame) {
            return;
        }
        let place = [base[3], base[7], base[11]];
        let goes_on = self.frame.is_some_and(|last| frame.wrapping_sub(last) <= 2);
        let speed = if goes_on { std::array::from_fn(|i| place[i] - self.place[i]) } else { [0.0; 3] };
        let change: [f32; 3] = std::array::from_fn(|i| speed[i] - self.speed[i]);
        if !goes_on || change.iter().map(|c| c * c).sum::<f32>() > WARP * WARP {
            *self = Self { frame: Some(frame), place, ..Self::default() };
            return;
        }
        let (his_speed, felt) = (in_his_directions(base, speed), in_his_directions(base, change));
        for i in 0..3 {
            let rest = if i == 1 { 0.0 } else { -BEHIND * his_speed[i] };
            self.moves[i] += (rest - self.off[i]) * PULL - self.moves[i] * LOSS - felt[i] * FELT[i];
            self.off[i] += self.moves[i];
        }
        self.hold_back();
        (self.frame, self.place, self.speed) = (Some(frame), place, speed);
    }

    fn hold_back(&mut self) {
        let (most, out) = (LENGTH * MOST_LEAN.tan(), self.off[0].hypot(self.off[2]));
        if out > most {
            for i in [0, 2] {
                self.off[i] *= most / out;
                self.moves[i] *= 0.5;
            }
        }
        if self.off[1].abs() > MOST_PRESSED {
            self.off[1] = self.off[1].clamp(-MOST_PRESSED, MOST_PRESSED);
            self.moves[1] = 0.0;
        }
    }

    /// Where his body goes, from where it is posed: `height` up, and leaning about the point he stands on.
    pub fn matrix(&self, height: f32) -> Mtx {
        let [x, y, z] = self.off;
        let long = (x * x + z * z + LENGTH * LENGTH).sqrt();
        let (x, up, z) = (x / long, LENGTH / long, z / long);
        let (k, h) = (1.0 / (1.0 + up), height + y);
        [1.0 - k * x * x, x, -k * x * z, x * h, -x, up, -z, up * h, -k * x * z, z, 1.0 - k * z * z, z * h]
    }
}

fn in_his_directions(base: &Mtx, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|col| {
        let axis = [base[col], base[4 + col], base[8 + col]];
        let long = axis.iter().map(|a| a * a).sum::<f32>().sqrt().max(1e-6);
        axis.iter().zip(v).map(|(a, v)| a * v).sum::<f32>() / long
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(z: f32) -> Mtx {
        [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, z]
    }

    #[test]
    fn he_stands_straight_when_nothing_moves() {
        let mut sway = Sway::default();
        (0..50).for_each(|frame| sway.step(frame, &at(5.0)));
        assert_eq!(sway.matrix(22.0), [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 22.0, 0.0, 0.0, 1.0, 0.0]);
    }

    #[test]
    fn he_stays_behind_swings_past_and_settles() {
        let (mut sway, mut z) = (Sway::default(), 0.0);
        for frame in 0..60 {
            z += 12.0 * (frame as f32 / 10.0).min(1.0);
            sway.step(frame, &at(z));
        }
        assert!(sway.off[2] < -5.0, "{:?}", sway.off);
        let after: Vec<f32> = (60..180).map(|frame| { sway.step(frame, &at(z)); sway.off[2] }).collect();
        assert!(after.iter().any(|&off| off > 5.0) && after[119].abs() < 0.1, "{after:?}");
    }

    #[test]
    fn a_warp_does_not_throw_him() {
        let mut sway = Sway::default();
        (0..5).for_each(|frame| sway.step(frame, &at(0.0)));
        sway.step(5, &at(9000.0));
        assert_eq!(sway.off, [0.0; 3]);
    }

    #[test]
    fn he_never_leans_or_shrinks_too_far() {
        let mut sway = Sway::default();
        for frame in 0..200 {
            let far = if frame / 10 % 2 == 0 { 100.0 } else { 0.0 };
            sway.step(frame, &[1.0, 0.0, 0.0, far, 0.0, 1.0, 0.0, far, 0.0, 0.0, 1.0, 0.0]);
            let m = sway.matrix(0.0);
            assert!(m[5] >= MOST_LEAN.cos() - 0.001 && sway.off[1].abs() <= MOST_PRESSED);
        }
    }
}
