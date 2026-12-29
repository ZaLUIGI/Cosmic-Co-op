//! Tilt for the two things the game steers by tilting the Wii Remote: the Star Ball (rolled
//! with the remote held upright) and Fluzzard (flown with it held flat, pointing at the
//! screen). The virtual remote has no motion sensor, so the stick that moves Mario stands in:
//! it says how far the remote is tilted, and this module turns that into the acceleration a
//! real remote held that way would report.
//!
//! The vector is the one the game's own accessor (`MR::getCorePadAcceleration`, 80029f20 in
//! SB4E01) returns, in g: KPAD's x negated, KPAD's z, KPAD's y negated. A remote lying flat
//! with its buttons up reads (0, 0, 1); one standing upright, pointing at the ceiling, reads
//! (0, -1, 0). The numbers below are the game's own, read from the code that uses the vector.

use std::f32::consts::PI;

/// What is being steered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ride {
    StarBall,
    Fluzzard,
}

const DEGREE: f32 = PI / 180.0;

/// The Star Ball's reader (804408c0) measures two angles of the upright remote: sideways, the
/// angle of (x, |y|) from straight up; forwards, the angle of (-y, z) from a rest position
/// leaning 10 degrees towards the screen. Under 5 degrees either is nothing, 25 is full.
const BALL_REST: f32 = 10.0 * DEGREE;
const BALL_DEAD: f32 = 5.0 * DEGREE;
const BALL_FULL: f32 = 25.0 * DEGREE;

/// Fluzzard's flight (80430808) takes the pitch from y: clamped to these two, with level
/// flight at the value between them (the remote's nose a little above the horizon).
const BIRD_CLIMB: f32 = -0.75;
const BIRD_LEVEL: f32 = -0.42;
const BIRD_DIVE: f32 = 0.6;
/// It takes the bank from x, the sine of how far the remote is rolled; a full push rolls it
/// about 64 degrees, more than which a wrist does not turn comfortably either.
const BIRD_BANK: f32 = 0.9;

/// The acceleration of a remote tilted as far as `stick` is pushed (x right, y away from the
/// player, each -1 to 1): for the Star Ball right and forwards, for Fluzzard a bank to the
/// right and the nose down.
pub fn acceleration(ride: Ride, stick: [f32; 2]) -> [f32; 3] {
    let stick = [finite(stick[0]).clamp(-1.0, 1.0), finite(stick[1]).clamp(-1.0, 1.0)];
    match ride {
        Ride::StarBall => {
            let angle = |v: f32| if v == 0.0 { 0.0 } else { v.signum() * (BALL_DEAD + v.abs() * (BALL_FULL - BALL_DEAD)) };
            let forwards = BALL_REST + angle(stick[1]);
            let (y, z) = (-forwards.cos(), forwards.sin());
            let x = angle(stick[0]).tan() * y.abs() * BALL_RIGHT;
            let length = (x * x + y * y + z * z).sqrt();
            [x / length, y / length, z / length]
        }
        Ride::Fluzzard => {
            let y = if stick[1] >= 0.0 { BIRD_LEVEL + stick[1] * (BIRD_DIVE - BIRD_LEVEL) } else { BIRD_LEVEL + stick[1] * (BIRD_LEVEL - BIRD_CLIMB) };
            // What y leaves of one g is shared by x and z; the bank never takes all of it.
            let room = (1.0 - y * y).max(0.0).sqrt();
            let x = (stick[0] * BIRD_BANK).clamp(-room, room) * BIRD_RIGHT;
            let z = (1.0 - y * y - x * x).max(0.0).sqrt();
            [x, y, z]
        }
    }
}

/// A pad leant this much less than full (radians) is not leant: its sensors' own unsteadiness.
const LEAN_STILL: f32 = 2.0 * DEGREE;

/// What a gamepad leant `lean` (rolled right, tipped forwards: [`crate::motion::lean`]) from
/// how it was held at `rest` tilts the remote by, as a push of the stick: a lean as far as the
/// Star Ball's full tilt (25 degrees) is a full push. A pad tipped back towards the player at
/// rest, as pads are held, is level there.
pub fn stick_of_lean(lean: [f32; 2], rest: [f32; 2]) -> [f32; 2] {
    let push = |by: f32| {
        let by = finite(by);
        (by.signum() * (by.abs() - LEAN_STILL).max(0.0) / (BALL_FULL - LEAN_STILL)).clamp(-1.0, 1.0)
    };
    // The stick's y is away from the player: a pad tipped forwards.
    [push(lean[0] - rest[0]), push(lean[1] - rest[1])]
}

/// The sign of x for a tilt to the right.
const BALL_RIGHT: f32 = 1.0;
const BIRD_RIGHT: f32 = 1.0;

fn finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// How fast the tilt follows the stick, in full pushes a second: a key goes from nothing to
/// everything at once, and a hand does not turn a remote that fast. A stick moved by a thumb
/// is hardly held back by it.
const FOLLOW: f32 = 6.0;

/// The tilt on its way to where the stick is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lever {
    at: [f32; 2],
}

impl Lever {
    pub const fn new() -> Lever {
        Lever { at: [0.0; 2] }
    }

    /// Moves towards `stick` for `seconds` and returns where the tilt is then.
    pub fn follow(&mut self, stick: [f32; 2], seconds: f32) -> [f32; 2] {
        let step = FOLLOW * finite(seconds).clamp(0.0, 0.25);
        for (at, to) in self.at.iter_mut().zip(stick) {
            let to = finite(to).clamp(-1.0, 1.0);
            *at += (to - *at).clamp(-step, step);
        }
        self.at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two angles as the Star Ball's reader measures them, each as a share of full tilt.
    fn ball_reads(a: [f32; 3]) -> [f32; 2] {
        let share = |angle: f32| if angle.abs() < BALL_DEAD { 0.0 } else { (angle - angle.signum() * BALL_DEAD) / (BALL_FULL - BALL_DEAD) };
        let sideways = (a[0] / (a[0] * a[0] + a[1] * a[1]).sqrt()).asin();
        let forwards = a[2].atan2(-a[1]) - BALL_REST;
        [share(sideways), share(forwards)]
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn a_resting_stick_is_the_rest_position_of_each_ride() {
        let ball = acceleration(Ride::StarBall, [0.0, 0.0]);
        assert!(close(ball[0], 0.0) && close(ball[1], -BALL_REST.cos()) && close(ball[2], BALL_REST.sin()), "{ball:?}");
        assert_eq!(ball_reads(ball), [0.0, 0.0]);
        let bird = acceleration(Ride::Fluzzard, [0.0, 0.0]);
        assert!(close(bird[0], 0.0) && close(bird[1], BIRD_LEVEL), "{bird:?}");
    }

    #[test]
    fn the_star_ball_reads_back_what_the_stick_says() {
        for stick in [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0], [0.3, -0.6], [std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2], [-0.05, 0.02]] {
            let read = ball_reads(acceleration(Ride::StarBall, stick));
            assert!(close(read[0], stick[0] * BALL_RIGHT) && close(read[1], stick[1]), "{stick:?} read as {read:?}");
        }
    }

    #[test]
    fn every_vector_is_one_g_and_fluzzard_stays_within_the_games_limits() {
        for x in [-1.0f32, -0.5, 0.0, 0.5, 1.0] {
            for y in [-1.0f32, -0.5, 0.0, 0.5, 1.0] {
                for ride in [Ride::StarBall, Ride::Fluzzard] {
                    let a = acceleration(ride, [x, y]);
                    let length = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
                    assert!((length - 1.0).abs() < 1e-3, "{ride:?} {x} {y}: {a:?} is {length} g");
                }
                let bird = acceleration(Ride::Fluzzard, [x, y]);
                assert!(bird[1] >= BIRD_CLIMB - 1e-6 && bird[1] <= BIRD_DIVE + 1e-6, "{bird:?}");
                // The flat side stays up: the game adds to the bank otherwise.
                assert!(bird[2] >= 0.0);
            }
        }
        assert!(close(acceleration(Ride::Fluzzard, [0.0, 1.0])[1], BIRD_DIVE));
        assert!(close(acceleration(Ride::Fluzzard, [0.0, -1.0])[1], BIRD_CLIMB));
        assert!(close(acceleration(Ride::Fluzzard, [1.0, 0.0])[0], BIRD_BANK * BIRD_RIGHT));
        // In a full dive the nose takes 0.6 of the one g, which leaves the bank 0.8.
        let diving = acceleration(Ride::Fluzzard, [1.0, 1.0]);
        assert!(close(diving[0], 0.8 * BIRD_RIGHT) && close(diving[1], BIRD_DIVE) && close(diving[2], 0.0), "{diving:?}");
    }

    #[test]
    fn a_pad_leant_from_how_it_was_held_pushes_the_stick_that_way() {
        let held = [0.0, -40.0 * DEGREE];
        assert_eq!(stick_of_lean(held, held), [0.0, 0.0]);
        // A wobble is nothing; 25 degrees is a full push, and more is no more.
        assert_eq!(stick_of_lean([1.5 * DEGREE, -41.0 * DEGREE], held), [0.0, 0.0]);
        let right = stick_of_lean([25.0 * DEGREE, -40.0 * DEGREE], held);
        assert!(close(right[0], 1.0) && right[1] == 0.0, "{right:?}");
        assert_eq!(stick_of_lean([60.0 * DEGREE, -40.0 * DEGREE], held)[0], 1.0);
        let forwards = stick_of_lean([0.0, -27.0 * DEGREE], held);
        assert!(forwards[1] > 0.4 && forwards[1] < 0.6, "{forwards:?}");
        assert!(stick_of_lean([-10.0 * DEGREE, -40.0 * DEGREE], held)[0] < 0.0);
        assert_eq!(stick_of_lean([f32::NAN, f32::INFINITY], held), [0.0, 0.0]);
        // From the pad's own sense of up: lying flat is level; its right side down is a roll
        // to the right; its far edge down, a tip forwards.
        use crate::motion::lean;
        assert_eq!(lean([0.0, 1.0, 0.0]), [0.0, 0.0]);
        let s = (20.0 * DEGREE).sin();
        let c = (20.0 * DEGREE).cos();
        assert!(close(lean([-s, c, 0.0])[0], 20.0 * DEGREE));
        assert!(close(lean([0.0, c, s])[1], 20.0 * DEGREE));
    }

    #[test]
    fn numbers_that_are_not_numbers_tilt_nothing() {
        assert_eq!(acceleration(Ride::Fluzzard, [f32::NAN, f32::INFINITY]), acceleration(Ride::Fluzzard, [0.0, 0.0]));
        let mut lever = Lever::new();
        assert_eq!(lever.follow([f32::NAN, 0.0], f32::NAN), [0.0, 0.0]);
    }

    #[test]
    fn the_tilt_follows_a_key_over_a_sixth_of_a_second() {
        let mut lever = Lever::new();
        let after_a_frame = lever.follow([1.0, 0.0], 1.0 / 60.0);
        assert!(close(after_a_frame[0], 0.1), "{after_a_frame:?}");
        for _ in 0..9 {
            lever.follow([1.0, 0.0], 1.0 / 60.0);
        }
        assert!(close(lever.follow([1.0, 0.0], 0.0)[0], 1.0));
        // A long gap (the game stood still) is not one big step past the target.
        assert_eq!(lever.follow([-1.0, 0.5], 5.0), [-0.5, 0.5]);
    }
}
