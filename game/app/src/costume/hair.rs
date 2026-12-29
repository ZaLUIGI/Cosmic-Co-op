//! The long hair a princess's Boo wears with her crown. It trails behind and sways as the Boo speeds up, turns or stops.

use sb4_settings::Character;

use super::turn;
use crate::coop::matrix::{self, Mtx};

const PULL: f32 = 0.06;
const DAMPING: f32 = 0.18;
/// How much of the speed and of its change goes to the hair.
const TRAIL: f32 = 0.010;
const KICK: f32 = 0.05;
const FURTHEST: f32 = 0.6;
/// A longer way in one frame is a warp.
const FASTEST: f32 = 60.0;

const ACROSS: usize = 0;
const AHEAD: usize = 2;

pub struct Hair {
    /// How far this hair swings; long hair does 1.
    reach: f32,
    /// Its turn back and sideways, and how fast each changes.
    turned: [f32; 2],
    speed: [f32; 2],
    /// Where the crown was, and how fast it went.
    last: Option<([f32; 3], [f32; 3])>,
}

impl Hair {
    pub fn new(character: Character) -> Hair {
        // Daisy's would lift off the Boo's back.
        let reach = if character == Character::Daisy { 0.4 } else { 1.0 };
        Hair { reach, turned: [0.0; 2], speed: [0.0; 2], last: None }
    }

    /// Out of sight: it hangs still when it comes back.
    pub fn rest(&mut self) {
        (self.turned, self.speed, self.last) = ([0.0; 2], [0.0; 2], None);
    }

    /// The hair's joint a frame later, given the crown's and how the hair hangs from it.
    pub fn swing(&mut self, crown: &Mtx, hanging: &Mtx) -> Mtx {
        let at = turn::place(crown);
        let (velocity, change) = match self.last {
            Some((last, was)) => {
                let velocity = turn::between(last, at);
                (velocity, turn::between(was, velocity))
            }
            None => ([0.0; 3], [0.0; 3]),
        };
        self.last = Some((at, velocity));
        let along = |v: [f32; 3], i: usize| {
            let axis = turn::axis(crown, i);
            turn::dot(v, axis) / turn::length(axis).max(1e-6)
        };
        let push = |i: usize| if turn::length(velocity) > FASTEST { 0.0 } else { self.reach * (TRAIL * along(velocity, i) + KICK * along(change, i)) };
        let pushed = [push(AHEAD), -push(ACROSS)];
        for i in 0..2 {
            self.speed[i] += PULL * (pushed[i] - self.turned[i]) - DAMPING * self.speed[i];
            self.turned[i] = (self.turned[i] + self.speed[i]).clamp(-FURTHEST * self.reach, FURTHEST * self.reach);
        }
        let (back, sideways) = (turn::about([1.0, 0.0, 0.0], self.turned[0]), turn::about([0.0, 0.0, 1.0], self.turned[1]));
        matrix::mul(hanging, &matrix::mul(&back, &sideways))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(z: f32) -> Mtx {
        [1.7, 0.0, 0.0, 0.0, 0.0, 1.7, 0.0, 0.0, 0.0, 0.0, 1.7, z]
    }

    #[test]
    fn it_trails_behind_and_settles() {
        let mut hair = Hair::new(Character::Peach);
        for i in 0..200 {
            hair.swing(&at(10.0 * i as f32), &at(0.0));
        }
        assert!((hair.turned[0] - 0.1).abs() < 0.01 && hair.turned[1] == 0.0, "{:?}", hair.turned);
        for _ in 0..200 {
            hair.swing(&at(1990.0), &at(0.0));
        }
        assert!(hair.turned[0].abs() < 0.001);
    }

    #[test]
    fn a_warp_does_not_throw_it() {
        let mut hair = Hair::new(Character::Peach);
        hair.swing(&at(0.0), &at(0.0));
        hair.swing(&at(5000.0), &at(0.0));
        assert_eq!(hair.turned, [0.0; 2]);
    }
}
