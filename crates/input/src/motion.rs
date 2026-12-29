//! A gamepad's motion sensors and touchpad, turned into what the Wii Remote did with its own:
//! turning the pad moves the pointer as turning the remote did, a finger drawn across the
//! touchpad drags it, and a sharp shake is the remote's shake.
//!
//! Only some gamepads have them (PlayStation's and Switch's, read through SDL: `sdl.rs`).

/// What a gamepad's sensors and touchpad report at one read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    /// How fast the pad turns, in radians a second, about its own axes: x to its right (so
    /// x is the pitch), y up out of its face (the yaw), z towards the player holding it (the
    /// roll). Counter-clockwise, looking down the axis towards the pad, is positive.
    pub gyro: Option<[f32; 3]>,
    /// The push it feels, in g, along the same axes: lying still on its back it reads 1 up.
    /// (Read through SDL, the push furthest from the pad's weight since the last read, so that
    /// a shake between two reads is not missed.)
    pub accel: Option<[f32; 3]>,
    /// The first finger on the touchpad: x to the right, y down, 0 to 1 across it.
    pub touch: Option<[f32; 2]>,
    /// The touchpad is a trackpad under the thumb that points (a Steam Controller's): the pointer
    /// glides on after a flick, as Steam has it. On a touchpad between the hands (PlayStation's)
    /// it stops where the finger leaves it, which several short strokes need.
    pub trackball: bool,
}

/// How far the pad turns to take the pointer across the whole picture at speed 1: about as
/// far as a Wii Remote turns from one edge of a television to the other, seen from a sofa.
const ACROSS: f32 = 35.0 * std::f32::consts::PI / 180.0;
/// Turning slower than this (radians a second) moves the pointer less than in proportion, and
/// the slowest hardly at all: a held hand's tremble does not shake the pointer.
const TREMBLE: f32 = 0.035;
/// Turning slower than this, with the pad feeling nothing but its weight, is the pad lying
/// still (or held very still): what it reads then is its sensor's own error.
const STILL: f32 = 0.04;
/// How long the pad must lie still before its error is learnt from it, and how long the
/// learning takes to follow (seconds).
const SETTLE: f32 = 0.6;
const LEARN: f32 = 2.0;
/// A pad lying still also reads the same turning, to its sensor's own noise, and feels its
/// weight pull the same way: then what it reads is its error however large it is (up to
/// `MOST_ERROR`), not only within `STILL` of what was learnt before, which a pad whose error is
/// larger than that never was (issue 32). In radians a second and in g; for `LYING` seconds
/// before it is learnt from. A turn about the room's up does not move the weight, so a pad
/// turned that steadily for that long is taken to lie still: a hand turning it shakes it more
/// than that, or turns it unevenly, or not for so long.
const STEADY_TURN: f32 = 0.012;
const STEADY_UP: f32 = 0.01;
const LYING: f32 = 3.0;
/// The largest error learnt (radians a second, some 20 degrees): a steady turn faster than
/// that is the pad turned.
const MOST_ERROR: f32 = 0.35;
/// While the pad is held, the error of its pitch and roll is learnt from its weight: a turn
/// about an axis across which way is up moves up as the pad sees it, and the weight shows
/// whether it moved. What the gyro reads and the weight does not show is the gyro's own.
/// Followed over this long (seconds), so that a pad moved about (pushed, not only pulled by its
/// weight) teaches it little, and only while it turns slower than this (radians a second). The
/// yaw's error is left to the pad lying still: held from level to tipped well up, the pad's own
/// up is the axis nearest the room's, about which the weight tells nothing, so what the weight
/// shows is taken for the other two's. (Shared among all three as it comes, held tipped for a
/// while a pad would learn a yaw it does not have, and drift held level.) Then a pad with an
/// error in its roll, which a pad held tipped turns the pointer across with, stays put however
/// it is held (issue 32: the pointer drifted to the right when the pad was tipped up and to the
/// left when tipped down, and stayed put held level). Only while the pad's face is within 60
/// degrees of the room's up (as far as `FACE_UP` of up is the face's): stood further on end,
/// the weight says little of the roll, and an error of the yaw, which it does not show either,
/// would be taken for the roll's the more the further on end (at most twice as much, so).
const DRIFT_LEARN: f32 = 10.0;
const DRIFT_TURNS: f32 = 0.5;
const FACE_UP: f32 = 0.5;
/// The pad turns on purpose faster than this (radians a second, some 40 degrees): with the
/// automatic pointer, the pad takes the pointer from the mouse.
const TAKES_POINTER: f32 = 0.7;
/// A finger drawn across the whole touchpad drags the pointer this far (the picture is 2
/// pointer units across and down): the touchpad is the picture in small.
const TOUCH_SCALE: f32 = 2.0;
/// A finger moving this far (touchpad widths) between reads is drawn on purpose.
const TOUCH_MOVED: f32 = 0.004;
/// A trackball's momentum, as Steam gives a trackpad: a finger lifted while it moves faster than
/// `GLIDE_FROM` (touchpad widths a second, its speed followed over about `GLIDE_FOLLOWS`
/// seconds) leaves the pointer gliding on, slowing by `GLIDE_FRICTION` (its speed falls to
/// 1/e in a fifth of a second: at a third it felt slippery), until it is slower than
/// `GLIDE_TO` or the pad is touched again.
const GLIDE_FROM: f32 = 0.6;
const GLIDE_FOLLOWS: f32 = 0.04;
const GLIDE_FRICTION: f32 = 5.0;
const GLIDE_TO: f32 = 0.1;
/// A push this much beyond the pad's weight (in g, so 2.4 g in all) is a shake; the shake is
/// held this long (seconds), as a shake of the remote lasts some reads.
const SHAKE: f32 = 1.4;
const SHAKE_HOLD: f32 = 0.15;
/// How quickly the pad's sense of which way is up follows what it feels (seconds), from pushes
/// no further than this from its weight alone (in g): a swing or a shake is no news of up.
const UP_FOLLOWS: f32 = 0.25;
const UP_CALM: f32 = 0.3;

/// The pointer units the picture is across for each unit down (see the pointer in `lib.rs`).
const ASPECT: f32 = 16.0 / 9.0;

/// What one read of the sensors and touchpad does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Felt {
    /// How far the pad's turning moves the pointer, in pointer units (x right, y down), at
    /// speed 1.
    pub turn: [f32; 2],
    /// How far the finger drags it, or the pointer glides on after the finger was lifted.
    pub drag: [f32; 2],
    /// How far (touchpad widths) the finger went, or the glide went on: what the pad's
    /// trackpad ticks under the thumb for.
    pub travel: f32,
    /// The pad is turned on purpose, and the finger drawn: with the automatic pointer, either
    /// takes the pointer for the gamepad.
    pub turned: bool,
    pub drew: bool,
    /// A shake.
    pub shake: bool,
    /// Which way is up, from the pad's point of view (a unit vector), once known: how it is
    /// leant ([`lean`]).
    pub up: Option<[f32; 3]>,
}

/// How far a pad is leant, from which way is `up` for it: rolled to the right (its right side
/// down) and tipped forwards (its far edge down), in radians. A pad lying flat is (0, 0); one
/// held tipped up towards the player is tipped back (below 0) however it is rolled.
pub fn lean(up: [f32; 3]) -> [f32; 2] {
    [(-up[0]).clamp(-1.0, 1.0).asin(), up[2].atan2(up[1])]
}

/// What one gamepad's sensors have shown so far.
#[derive(Clone, Debug, Default)]
pub struct Feel {
    /// The gyro's own error, learnt while the pad lies still, and for how long it has.
    error: [f32; 3],
    still_for: f32,
    /// What the gyro read and which way the weight pulled (a unit vector) when they began to
    /// stay the same (see `STEADY_TURN`).
    steady_from: Option<([f32; 3], [f32; 3])>,
    /// Which way is up, from the pad's point of view (a unit vector), once known.
    up: Option<[f32; 3]>,
    /// Where the finger was at the last read.
    touch: Option<[f32; 2]>,
    /// How fast the finger has moved lately (touchpad widths a second), and, once it was lifted
    /// moving, how fast the pointer glides on.
    velocity: [f32; 2],
    glide: Option<[f32; 2]>,
    /// How much longer the shake is held.
    shaking: f32,
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn minus(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] - b[i])
}

impl Feel {
    /// Forgets the finger: a read missed (the window in the background, a menu open) is no
    /// drag from where it was to where it is now, nor a lift that leaves the pointer gliding.
    pub fn forget(&mut self) {
        self.touch = None;
        self.velocity = [0.0, 0.0];
        self.glide = None;
    }

    /// The pad's error as learnt so far (for the tests).
    #[cfg(test)]
    fn error(&self) -> [f32; 3] {
        self.error
    }

    /// Takes in one read, `dt` seconds after the last.
    pub fn read(&mut self, motion: Option<&Motion>, dt: f32) -> Felt {
        let mut felt = Felt::default();
        let Some(motion) = motion else {
            *self = Feel { error: self.error, ..Feel::default() };
            return felt;
        };

        let weight = motion.accel.map(length);
        // Turned meanwhile: up, which stays where it is in the room, turns the other way as
        // seen from the pad (so a quick lean is followed at once, not a quarter second late).
        let mut foreseen = None;
        if let (Some(raw), Some(up)) = (motion.gyro, self.up) {
            let w = minus(raw, self.error);
            let turned = minus(up, cross(w, up).map(|v| v * dt));
            let l = length(turned);
            if l > 0.0 {
                foreseen = Some(turned.map(|v| v / l));
                self.up = foreseen;
            }
        }
        // Held (see `DRIFT_LEARN`): where the gyro says up has gone and where the weight pulls
        // differ by its error across up, as far as it was turned by it in the quarter second
        // up follows the weight over.
        if let (Some(raw), Some(up), Some(accel), Some(w)) = (motion.gyro, foreseen, motion.accel, weight)
            && (w - 1.0).abs() < 0.05
            && length(minus(raw, self.error)) < DRIFT_TURNS
            && up[1].abs() >= FACE_UP
        {
            let apart = cross(up, accel.map(|v| v / w));
            let k = (dt / (UP_FOLLOWS * DRIFT_LEARN)).min(0.1);
            for i in [0, 2] {
                self.error[i] = (self.error[i] + apart[i] * k).clamp(-MOST_ERROR, MOST_ERROR);
            }
        }
        if let Some(accel) = motion.accel.filter(|_| weight.is_some_and(|w| (w - 1.0).abs() < UP_CALM)) {
            let w = weight.unwrap_or(1.0);
            let now = accel.map(|v| v / w);
            let up = match self.up {
                Some(up) => {
                    let k = (dt / UP_FOLLOWS).min(1.0);
                    let mixed = [0, 1, 2].map(|i| up[i] + (now[i] - up[i]) * k);
                    let l = length(mixed);
                    if l > 0.0 { mixed.map(|v| v / l) } else { now }
                }
                None => now,
            };
            self.up = Some(up);
        }
        self.shaking = (self.shaking - dt).max(0.0);
        if weight.is_some_and(|w| w - 1.0 > SHAKE) {
            self.shaking = SHAKE_HOLD;
        }
        felt.shake = self.shaking > 0.0;

        if let Some(raw) = motion.gyro {
            // Lying still: what the gyro reads then is its error, learnt slowly. Still is
            // turning slower than `STILL`, as far as the error learnt so far tells, or reading
            // the same turning with the weight pulling the same way (see `STEADY_TURN`).
            let turning = minus(raw, self.error);
            let calm = weight.is_none_or(|w| (w - 1.0).abs() < 0.05);
            let steady = match (motion.accel, weight) {
                (Some(accel), Some(w)) if w > 0.0 => {
                    let pull = accel.map(|v| v / w);
                    let same = self.steady_from.is_some_and(|(read, pulled)| {
                        length(minus(raw, read)) < STEADY_TURN && length(minus(pull, pulled)) < STEADY_UP
                    });
                    if !same {
                        self.steady_from = Some((raw, pull));
                    }
                    same
                }
                _ => {
                    self.steady_from = None;
                    false
                }
            };
            let slow = length(turning) < STILL;
            let still = slow || steady && length(raw) < MOST_ERROR;
            if still && calm {
                self.still_for += dt;
                if self.still_for >= if slow { SETTLE } else { LYING } {
                    let k = (dt / LEARN).min(1.0);
                    self.error = [0, 1, 2].map(|i| self.error[i] + (raw[i] - self.error[i]) * k);
                }
            } else {
                self.still_for = 0.0;
            }
            let [pitch, yaw, roll] = [0, 1, 2].map(|i| raw[i] - self.error[i]);
            // Turned about the up of the room, not the pad's own: a pad held tipped up towards
            // the player, or stood on end, still moves the pointer across when turned to the
            // side (the roll counts as far as the pad stands on end). The pitch stays the pad's
            // own up and down, as a player holding a pad (not a remote) means it: a pad rolled
            // right onto its side is not followed across (the turn about its own x is pitch).
            let across = match self.up {
                Some(up) => {
                    let about_up = up[1] * yaw + up[2] * roll;
                    // Leaning on what the pad itself turns about as well keeps a pad held
                    // straight up from losing the turn altogether.
                    let own = (yaw * yaw + roll * roll).sqrt();
                    about_up.signum() * (about_up.abs() * 1.41).min(own)
                }
                None => yaw,
            };
            let soft = |v: f32| v * (v.abs() / TREMBLE).min(1.0);
            let (across, down) = (soft(across), soft(pitch));
            // Turned to the right (clockwise from above) the pointer goes right; tipped up,
            // it goes up the picture.
            let per_radian = 2.0 / ACROSS;
            felt.turn = [-across * per_radian * dt, -down * per_radian * ASPECT * dt];
            felt.turned = (across * across + down * down).sqrt() > TAKES_POINTER;
        }

        let speed = |v: [f32; 2]| (v[0] * v[0] + v[1] * v[1]).sqrt();
        match (motion.touch, self.touch) {
            (Some(now), Some(before)) => {
                let moved = [now[0] - before[0], now[1] - before[1]];
                felt.drag = moved.map(|v| v * TOUCH_SCALE);
                felt.drew = moved[0].abs().max(moved[1].abs()) > TOUCH_MOVED;
                felt.travel = speed(moved);
                if dt > 0.0 {
                    let k = (dt / GLIDE_FOLLOWS).min(1.0);
                    self.velocity = [0, 1].map(|i| self.velocity[i] + (moved[i] / dt - self.velocity[i]) * k);
                }
            }
            // Put down: no glide goes on under the finger.
            (Some(_), None) => {
                self.velocity = [0.0, 0.0];
                self.glide = None;
            }
            // Lifted: moving fast enough, the pointer glides on, on a pad where it does.
            (None, Some(_)) => {
                self.glide = (motion.trackball && speed(self.velocity) > GLIDE_FROM).then_some(self.velocity);
                self.velocity = [0.0, 0.0];
            }
            (None, None) => {}
        }
        if motion.touch.is_none()
            && let Some(glide) = self.glide
        {
            let moved = glide.map(|v| v * dt);
            felt.drag = moved.map(|v| v * TOUCH_SCALE);
            felt.drew = true;
            felt.travel = speed(moved);
            let slowed = glide.map(|v| v * (-GLIDE_FRICTION * dt).exp());
            self.glide = (speed(slowed) > GLIDE_TO).then_some(slowed);
        }
        self.touch = motion.touch;
        felt.up = self.up;
        felt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;
    const FLAT: [f32; 3] = [0.0, 1.0, 0.0];

    fn turning(gyro: [f32; 3]) -> Motion {
        Motion { gyro: Some(gyro), accel: Some(FLAT), touch: None, trackball: false }
    }

    /// How far one second of reads moves the pointer.
    fn a_second_of(feel: &mut Feel, motion: Motion) -> [f32; 2] {
        let mut moved = [0.0, 0.0];
        for _ in 0..60 {
            let felt = feel.read(Some(&motion), DT);
            moved = [moved[0] + felt.turn[0], moved[1] + felt.turn[1]];
        }
        moved
    }

    /// A pad in a hand: turned as it is told (about its own axes), with `tremble` (radians a
    /// second, at most) of the hand's shaking added to each turn. Its gyro reads that `scale`
    /// times and its own `error` besides; its accelerometer feels the weight pulling the way up
    /// is (which turns the other way as the pad sees it), `jostle` (g, at most) of the hand's
    /// pushes, and `shove`, a push the test gives it.
    struct Held {
        up: [f32; 3],
        error: [f32; 3],
        scale: f32,
        tremble: f32,
        jostle: f32,
        shove: [f32; 3],
        seed: u32,
    }

    impl Held {
        fn new(error: [f32; 3], tremble: f32, jostle: f32) -> Held {
            Held { up: FLAT, error, scale: 1.0, tremble, jostle, shove: [0.0; 3], seed: 1 }
        }

        /// From -1 to 1, the same each run.
        fn wobble(&mut self) -> f32 {
            self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0
        }

        fn read(&mut self, turn: [f32; 3]) -> Motion {
            let turn = turn.map(|v| v + self.tremble * self.wobble());
            let turned = minus(self.up, cross(turn, self.up).map(|v| v * DT));
            self.up = turned.map(|v| v / length(turned));
            let push = [0, 1, 2].map(|i| self.up[i] + self.shove[i] + self.jostle * self.wobble());
            let gyro = [0, 1, 2].map(|i| turn[i] * self.scale + self.error[i]);
            Motion { gyro: Some(gyro), accel: Some(push), touch: None, trackball: false }
        }
    }

    /// How far `seconds` of reads of `held`, turned at `turn`, move the pointer.
    fn moved(feel: &mut Feel, held: &mut Held, turn: [f32; 3], seconds: f32) -> [f32; 2] {
        let mut moved = [0.0, 0.0];
        for _ in 0..(seconds / DT).round() as usize {
            let felt = feel.read(Some(&held.read(turn)), DT);
            moved = [moved[0] + felt.turn[0], moved[1] + felt.turn[1]];
        }
        moved
    }

    /// Tipped up (its far edge raised) this far, in radians: 30 degrees.
    const TIPPED: f32 = std::f32::consts::PI / 6.0;

    #[test]
    fn turning_the_pad_right_and_up_moves_the_pointer_right_and_up() {
        let mut feel = Feel::default();
        let mut held = Held::new([0.0; 3], 0.0, 0.0);
        // Clockwise seen from above is negative about the pad's up.
        let [x, y] = moved(&mut feel, &mut held, [0.0, -ACROSS, 0.0], 1.0);
        assert!((x - 2.0).abs() < 0.01 && y.abs() < 1e-6, "{x} {y}");
        // Tipped up: its far edge rises, positive about its right.
        let [x, y] = moved(&mut feel, &mut held, [ACROSS / ASPECT, 0.0, 0.0], 1.0);
        assert!(x.abs() < 1e-6 && (y + 2.0).abs() < 0.01, "{x} {y}");
    }

    #[test]
    fn an_error_larger_than_a_held_hands_tremble_is_learnt_lying_still() {
        // Some 7 degrees a second in all, more than a still pad was taken to turn before.
        let error = [0.03, -0.02, 0.12];
        let mut feel = Feel::default();
        let mut held = Held::new(error, 0.0, 0.0);
        moved(&mut feel, &mut held, [0.0; 3], 12.0);
        let learnt = feel.error();
        assert!(length(minus(learnt, error)) < 0.003, "{learnt:?}");
        // Then picked up, tipped up and held still: the pointer stays put.
        moved(&mut feel, &mut held, [TIPPED, 0.0, 0.0], 1.0);
        let [x, y] = moved(&mut feel, &mut held, [0.0; 3], 2.0);
        assert!(x.abs() < 0.01 && y.abs() < 0.01, "{x} {y}");
        // A pad with a gyro and no accelerometer learns only an error under `STILL`, as before.
        let mut feel = Feel::default();
        for _ in 0..720 {
            feel.read(Some(&Motion { gyro: Some(error), accel: None, touch: None, trackball: false }), DT);
        }
        assert_eq!(feel.error(), [0.0; 3]);
    }

    #[test]
    fn a_pad_held_tipped_learns_its_rolls_error_and_stays_put_tipped_or_level() {
        // An error in the roll only, some 6 degrees a second, in a trembling hand that never
        // puts the pad down (issue 32).
        let error = [0.0, 0.0, 0.1];
        // As the report saw it: held level the pointer stays put, tipped up it drifts right.
        let mut feel = Feel::default();
        let mut held = Held::new(error, 0.03, 0.01);
        let [x, _] = moved(&mut feel, &mut held, [0.0; 3], 1.0);
        assert!(x.abs() < 0.02, "{x}");
        moved(&mut feel, &mut held, [TIPPED, 0.0, 0.0], 1.0);
        let [x, _] = moved(&mut feel, &mut held, [0.0; 3], 1.0);
        assert!(x > 0.1, "{x}");
        // Held tipped up a while, never level, it learns it: then it stays put tipped up, and
        // brought level and tipped down after that too.
        let mut feel = Feel::default();
        let mut held = Held::new(error, 0.03, 0.01);
        moved(&mut feel, &mut held, [TIPPED, 0.0, 0.0], 1.0);
        moved(&mut feel, &mut held, [0.0; 3], 40.0);
        for (tip, way) in [(0.0, "up"), (-TIPPED, "level"), (-TIPPED, "down")] {
            moved(&mut feel, &mut held, [tip, 0.0, 0.0], 1.0);
            let [x, _] = moved(&mut feel, &mut held, [0.0; 3], 5.0);
            assert!(x.abs() < 0.05, "tipped {way}: {x}");
        }
        assert!((feel.error()[2] - 0.1).abs() < 0.01 && feel.error()[1].abs() < 0.005, "{:?}", feel.error());
    }

    #[test]
    fn a_slow_steady_turn_in_the_hand_is_a_turn_not_an_error() {
        let mut feel = Feel::default();
        let mut held = Held::new([0.0; 3], 0.03, 0.01);
        // Some 9 degrees a second to the right, for four seconds.
        let [x, _] = moved(&mut feel, &mut held, [0.0, -0.15, 0.0], 4.0);
        assert!(length(feel.error()) < 0.005, "{:?}", feel.error());
        assert!((x - 0.15 * 4.0 * 2.0 / ACROSS).abs() < 0.1, "{x}");
        // Even turned without a tremble, as no hand turns it, for a while short of `LYING`.
        // (Turned that smoothly for longer, it would be taken for the gyro's error.)
        let mut feel = Feel::default();
        let mut held = Held::new([0.0; 3], 0.0, 0.0);
        moved(&mut feel, &mut held, [0.0, -0.15, 0.0], 2.5);
        assert!(length(feel.error()) < 0.005, "{:?}", feel.error());
    }

    #[test]
    fn a_pad_swept_up_and_down_and_across_its_gyro_reading_fast_learns_no_error() {
        let mut feel = Feel::default();
        let mut held = Held::new([0.0; 3], 0.03, 0.01);
        held.scale = 1.03;
        moved(&mut feel, &mut held, [TIPPED, 0.0, 0.0], 1.0);
        // Ten sweeps, each up and down at up to 0.4 radians a second, and across about the
        // room's up at up to 0.6.
        let mut went = [0.0, 0.0];
        for i in 0..(24.0 / DT) as usize {
            let phase = i as f32 * DT * std::f32::consts::TAU / 2.4;
            let (up, across) = (0.4 * phase.sin(), 0.6 * phase.cos());
            let turn = [0, 1, 2].map(|k| held.up[k] * across + if k == 0 { up } else { 0.0 });
            let felt = feel.read(Some(&held.read(turn)), DT);
            went = [went[0] + felt.turn[0], went[1] + felt.turn[1]];
        }
        assert!(length(feel.error()) < 0.01, "{:?}", feel.error());
        // Whole sweeps there and back: the pointer is back about where it was.
        assert!(went[0].abs() < 0.1 && went[1].abs() < 0.1, "{went:?}");
    }

    #[test]
    fn an_error_of_the_yaw_is_not_wound_into_the_roll() {
        // Some 6 degrees a second about the pad's own up, which the weight never shows.
        let error = [0.0, 0.1, 0.0];
        // Held tipped up a while, the roll takes on only as much of it as the tip makes it
        // look like (the yaw's error times the tangent of the tip).
        let mut feel = Feel::default();
        let mut held = Held::new(error, 0.03, 0.01);
        moved(&mut feel, &mut held, [TIPPED, 0.0, 0.0], 1.0);
        moved(&mut feel, &mut held, [0.0; 3], 40.0);
        let learnt = feel.error();
        assert!(learnt[0].abs() < 0.01 && learnt[2].abs() < 0.1 * TIPPED.tan() + 0.01, "{learnt:?}");
        // Stood nearly on end, its face 85 degrees from up, it takes on nothing.
        let mut feel = Feel::default();
        let mut held = Held::new(error, 0.03, 0.01);
        moved(&mut feel, &mut held, [85f32.to_radians(), 0.0, 0.0], 1.0);
        moved(&mut feel, &mut held, [0.0; 3], 60.0);
        assert!(length(feel.error()) < 0.005, "{:?}", feel.error());
    }

    #[test]
    fn a_pad_pushed_aside_and_stopped_learns_little() {
        let mut feel = Feel::default();
        let mut held = Held::new([0.0; 3], 0.0, 0.0);
        moved(&mut feel, &mut held, [0.0; 3], 1.0);
        // A third of a g to the side for a fifth of a second, and as much back to stop it.
        for shove in [[0.3, 0.0, 0.0], [-0.3, 0.0, 0.0], [0.0; 3]] {
            held.shove = shove;
            moved(&mut feel, &mut held, [0.0; 3], 0.2);
        }
        moved(&mut feel, &mut held, [0.0; 3], 2.0);
        assert!(length(feel.error()) < 0.005, "{:?}", feel.error());
    }

    #[test]
    fn a_pad_stood_on_end_still_points_across_when_turned_to_the_side() {
        let mut feel = Feel::default();
        // Stood on its far edge, its face to the screen, the pad's near edge is up: turning it
        // to the side is a roll about its own z.
        let side = |gyro| Motion { gyro: Some(gyro), accel: Some([0.0, 0.0, 1.0]), touch: None, trackball: false };
        let [x, _] = a_second_of(&mut feel, side([0.0, 0.0, -ACROSS]));
        assert!((x - 2.0).abs() < 0.01, "{x}");
    }

    #[test]
    fn a_shake_is_no_news_of_which_way_is_up() {
        let mut feel = Feel::default();
        feel.read(Some(&turning([0.0; 3])), DT);
        // Shaken hard to the side while turning right: up stays up, so the turn is all across.
        let shaken = Motion { gyro: Some([0.0, -ACROSS, 0.0]), accel: Some([3.0, 1.0, 0.0]), touch: None, trackball: false };
        let felt = feel.read(Some(&shaken), 1.0);
        assert!((felt.turn[0] - 2.0).abs() < 1e-4 && felt.turn[1].abs() < 1e-6 && felt.shake, "{felt:?}");
        // A push short of the weight (a pad dropped, falling) is no shake.
        let mut feel = Feel::default();
        assert!(!feel.read(Some(&Motion { accel: Some([0.0, 0.0, 0.0]), ..Motion::default() }), DT).shake);
    }

    #[test]
    fn a_quick_roll_is_followed_by_the_gyro_at_once_and_then_by_the_weight() {
        let mut feel = Feel::default();
        assert_eq!(feel.read(Some(&turning([0.0; 3])), DT).up, Some(FLAT));
        // Rolled left (anticlockwise, seen from the player) at a radian a second for a tenth of
        // a second, the weight not read meanwhile: up is a tenth of a radian over already.
        let rolling = Motion { gyro: Some([0.0, 0.0, 1.0]), accel: None, touch: None, trackball: false };
        let up = feel.read(Some(&rolling), 0.1).up.unwrap();
        let [roll, tip] = lean(up);
        assert!((roll + 0.1).abs() < 0.005 && tip.abs() < 1e-4, "{roll} {tip}");
        // Held still there, the weight agrees and up stays.
        let held = Motion { gyro: Some([0.0; 3]), accel: Some(up), touch: None, trackball: false };
        assert!((lean(feel.read(Some(&held), DT).up.unwrap())[0] + 0.1).abs() < 0.005);
    }

    #[test]
    fn a_trembling_hand_hardly_moves_the_pointer() {
        let mut feel = Feel::default();
        let felt = feel.read(Some(&turning([0.0, -TREMBLE / 4.0, 0.0])), 1.0);
        let full = TREMBLE / 4.0 * 2.0 / ACROSS;
        assert!(felt.turn[0] > 0.0 && felt.turn[0] <= full / 4.0 + 1e-6, "{felt:?}");
        assert!(!felt.turned);
        assert!(feel.read(Some(&turning([0.0, -1.0, 0.0])), DT).turned);
    }

    #[test]
    fn a_pad_lying_still_learns_its_own_error_and_the_pointer_stays_put() {
        let mut feel = Feel::default();
        let drifting = turning([0.01, -0.02, 0.005]);
        for _ in 0..600 {
            feel.read(Some(&drifting), DT);
        }
        let error = feel.error();
        assert!((error[1] + 0.02).abs() < 0.001, "{error:?}");
        let [x, y] = a_second_of(&mut feel, drifting);
        assert!(x.abs() < 0.001 && y.abs() < 0.001, "{x} {y}");
        // Turned on purpose, it is a turn, not an error.
        let mut moving = Feel::default();
        for _ in 0..600 {
            moving.read(Some(&turning([0.0, -0.5, 0.0])), DT);
        }
        assert_eq!(moving.error(), [0.0; 3]);
    }

    #[test]
    fn a_finger_drawn_across_the_touchpad_drags_the_pointer() {
        let mut feel = Feel::default();
        let touch = |x, y| Motion { touch: Some([x, y]), ..Motion::default() };
        assert_eq!(feel.read(Some(&touch(0.2, 0.5)), DT).drag, [0.0, 0.0], "a finger put down drags nothing");
        let felt = feel.read(Some(&touch(0.45, 0.4)), DT);
        assert!((felt.drag[0] - 0.5).abs() < 1e-5 && (felt.drag[1] + 0.2).abs() < 1e-5, "{felt:?}");
        assert!(felt.drew && !felt.turned);
        // Lifted and put down elsewhere: no jump.
        feel.read(Some(&Motion::default()), DT);
        assert_eq!(feel.read(Some(&touch(0.9, 0.9)), DT).drag, [0.0, 0.0]);
        feel.forget();
        assert_eq!(feel.read(Some(&touch(0.1, 0.1)), DT).drag, [0.0, 0.0], "nor after a missed read");
    }

    #[test]
    fn a_finger_lifted_while_it_moves_leaves_the_pointer_gliding_until_it_slows_or_is_touched() {
        let touch = |x: f32| Motion { touch: Some([x, 0.5]), trackball: true, ..Motion::default() };
        let lifted = Motion { trackball: true, ..Motion::default() };
        // Drawn across at a touchpad's width a second, then lifted.
        let mut feel = Feel::default();
        for i in 0..20 {
            feel.read(Some(&touch(0.2 + i as f32 * DT)), DT);
        }
        let first = feel.read(Some(&lifted), DT);
        assert!(first.drag[0] > 0.0 && first.drew && first.travel > 0.0, "it glides on: {first:?}");
        let later = (0..20).map(|_| feel.read(Some(&lifted), DT)).last().unwrap();
        assert!(later.drag[0] > 0.0 && later.drag[0] < first.drag[0], "slowing: {later:?}");
        // Touched again: it stops at once, and the finger put down drags nothing.
        assert_eq!(feel.read(Some(&touch(0.9)), DT).drag, [0.0, 0.0]);
        assert_eq!(feel.read(Some(&lifted), DT).drag, [0.0, 0.0], "a finger lifted resting does not glide");
        // On a touchpad that is no trackball the pointer stops where the finger left it.
        let mut feel = Feel::default();
        for i in 0..20 {
            feel.read(Some(&Motion { trackball: false, ..touch(0.2 + i as f32 * DT) }), DT);
        }
        assert_eq!(feel.read(Some(&Motion::default()), DT).drag, [0.0, 0.0]);
        // In time it stops by itself.
        let mut feel = Feel::default();
        for i in 0..20 {
            feel.read(Some(&touch(0.2 + i as f32 * DT)), DT);
        }
        for _ in 0..120 {
            feel.read(Some(&lifted), DT);
        }
        assert_eq!(feel.read(Some(&lifted), DT).drag, [0.0, 0.0]);
        // A finger that stopped before it was lifted leaves nothing gliding.
        let mut feel = Feel::default();
        for i in 0..20 {
            feel.read(Some(&touch(0.2 + i as f32 * DT)), DT);
        }
        for _ in 0..10 {
            feel.read(Some(&touch(0.2 + 20.0 * DT)), DT);
        }
        assert_eq!(feel.read(Some(&lifted), DT).drag, [0.0, 0.0]);
    }

    #[test]
    fn a_sharp_shake_is_a_shake_for_a_moment() {
        let mut feel = Feel::default();
        let push = |g: f32| Motion { accel: Some([g, 1.0, 0.0]), ..Motion::default() };
        assert!(!feel.read(Some(&push(0.3)), DT).shake);
        assert!(feel.read(Some(&push(2.8)), DT).shake);
        assert!(feel.read(Some(&push(0.0)), DT).shake, "held a moment");
        for _ in 0..12 {
            feel.read(Some(&push(0.0)), DT);
        }
        assert!(!feel.read(Some(&push(0.0)), DT).shake);
    }
}
