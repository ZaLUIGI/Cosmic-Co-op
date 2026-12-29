//! The music volume and the effects volume inside the game.
//!
//! By the time the game's sound reaches the DSP it is voices of samples, and nothing there says
//! which voice is music. The game's own sound system (JAudio2) does know: it plays three kinds
//! of sound object, sound effects (the game's `SE_` sounds: everything Mario, the enemies, the
//! objects and the menus do, voices included), sequenced music (`BGM_`: tunes played from
//! instrument samples, the short jingles among them) and streamed music (`STM_`: the recorded
//! tracks read from the disc). Every frame it works out each playing sound's volume, from the
//! sound's own, its fades and its kind's, in one routine with one call for each kind. The game
//! program hooks that routine (`game/app/src/hooks.rs`) and multiplies the volume by
//! [`ClassVolumes::gain`] for the caller's kind, so the two volumes act exactly on what the
//! game itself calls music and effects, before anything is mixed.
//!
//! A new volume is reached a tenth of a second after it is set ([`RATE`]), in steps as the
//! game's frames go by; the DSP ramps each voice from one frame's volume to the next, so there
//! is no step in the sound. A volume set while nothing plays is simply the volume of the next
//! sound. At full volume the gain is exactly 1 and the game's sound is untouched.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

/// The two kinds of sound the settings tell apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Sequenced and streamed music, jingles included.
    Music = 0,
    /// Every other sound: effects, voices, the game's own menu sounds.
    Effects = 1,
}

/// How far a gain moves in a second on its way to a new volume: the whole range in 100 ms.
pub const RATE: f32 = 10.0;

struct Moving {
    now: [f32; 2],
    /// When the gains were last moved towards the volumes wanted; none while they are there.
    at: Option<Instant>,
}

impl Moving {
    /// Moves the gains towards `wanted` by the time gone by since they last moved.
    fn advance(&mut self, wanted: [f32; 2], now: Instant) {
        let Some(at) = self.at else { return };
        let step = now.saturating_duration_since(at).as_secs_f32() * RATE;
        for (gain, wanted) in self.now.iter_mut().zip(wanted) {
            // The last step lands on the volume itself, not a rounding away from it.
            let left = wanted - *gain;
            *gain = if left.abs() <= step { wanted } else { *gain + step.copysign(left) };
        }
        // Time only runs forwards here, whichever thread asked last.
        self.at = (self.now != wanted).then_some(at.max(now));
    }
}

/// The music and effects gains: set from the settings, read by the game's sound system.
pub struct ClassVolumes {
    /// The gains asked for, as `f32` bits.
    wanted: [AtomicU32; 2],
    /// Both gains are where they were asked to be.
    settled: AtomicBool,
    moving: Mutex<Moving>,
}

/// A volume as it is kept: 0 to 1, full for a value that is no number.
fn unit(volume: f32) -> f32 {
    if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 1.0 }
}

impl Default for ClassVolumes {
    fn default() -> Self {
        ClassVolumes::new()
    }
}

impl ClassVolumes {
    /// Both at full volume.
    pub const fn new() -> ClassVolumes {
        ClassVolumes {
            wanted: [AtomicU32::new(1f32.to_bits()), AtomicU32::new(1f32.to_bits())],
            settled: AtomicBool::new(true),
            moving: Mutex::new(Moving { now: [1.0; 2], at: None }),
        }
    }

    fn wanted(&self) -> [f32; 2] {
        [f32::from_bits(self.wanted[0].load(Ordering::Relaxed)), f32::from_bits(self.wanted[1].load(Ordering::Relaxed))]
    }

    /// The volumes to start with (0 to 1 each), in effect at once: for before the game's
    /// sound starts.
    pub fn start(&self, music: f32, effects: f32) {
        let mut moving = self.moving.lock().unwrap();
        let wanted = [unit(music), unit(effects)];
        self.settled.store(false, Ordering::SeqCst);
        self.wanted[0].store(wanted[0].to_bits(), Ordering::SeqCst);
        self.wanted[1].store(wanted[1].to_bits(), Ordering::SeqCst);
        *moving = Moving { now: wanted, at: None };
        self.settled.store(true, Ordering::SeqCst);
    }

    /// New volumes (0 to 1 each), set at `now` and reached smoothly from then on, as the
    /// game's sound system asks for its gains.
    pub fn set(&self, music: f32, effects: f32, now: Instant) {
        let mut moving = self.moving.lock().unwrap();
        // Not settled before the volumes change, so no gain is read from them half-way.
        self.settled.store(false, Ordering::SeqCst);
        // On the way somewhere else: from where the gains are by now.
        moving.advance(self.wanted(), now);
        let wanted = [unit(music), unit(effects)];
        self.wanted[0].store(wanted[0].to_bits(), Ordering::SeqCst);
        self.wanted[1].store(wanted[1].to_bits(), Ordering::SeqCst);
        moving.at = (moving.now != wanted).then_some(now);
        self.settled.store(moving.at.is_none(), Ordering::SeqCst);
    }

    /// The gain for a sound of `class` at `now`: the volume set for it, or a value on the way
    /// there.
    pub fn gain(&self, class: Class, now: Instant) -> f32 {
        if self.settled.load(Ordering::SeqCst) {
            // Settled before and after the volume was read: it is the gain. (A volume being
            // set just now is unsettled first, and is then moved to under the lock.)
            let gain = f32::from_bits(self.wanted[class as usize].load(Ordering::SeqCst));
            if self.settled.load(Ordering::SeqCst) {
                return gain;
            }
        }
        let mut moving = self.moving.lock().unwrap();
        moving.advance(self.wanted(), now);
        if moving.at.is_none() {
            self.settled.store(true, Ordering::SeqCst);
        }
        moving.now[class as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const FRAME: Duration = Duration::from_micros(16_667);

    #[test]
    fn full_volume_is_exactly_one_and_a_start_takes_effect_at_once() {
        let volumes = ClassVolumes::new();
        let now = Instant::now();
        assert_eq!(volumes.gain(Class::Music, now), 1.0);
        assert_eq!(volumes.gain(Class::Effects, now), 1.0);
        volumes.start(0.8, 0.25);
        assert_eq!(volumes.gain(Class::Music, now), 0.8);
        assert_eq!(volumes.gain(Class::Effects, now), 0.25);
        // Back to full: exactly one again, so the game's sound is as it was made.
        volumes.start(1.0, 1.0);
        assert_eq!(volumes.gain(Class::Music, now + FRAME), 1.0);
    }

    #[test]
    fn each_kind_follows_its_own_volume() {
        let volumes = ClassVolumes::new();
        let start = Instant::now();
        volumes.set(0.0, 1.0, start);
        let mut music = Vec::new();
        for frame in 0..12u32 {
            let now = start + FRAME * frame;
            // Several sounds of both kinds ask in a frame; all of a kind get the same gain.
            let gain = volumes.gain(Class::Music, now);
            assert_eq!(volumes.gain(Class::Music, now), gain);
            assert_eq!(volumes.gain(Class::Effects, now), 1.0, "the effects are left alone");
            music.push(gain);
        }
        // Down in even steps, a frame's worth each (a sixth of the range), none a jump.
        assert_eq!(music[0], 1.0, "the move starts when the volume is set");
        assert!(music.windows(2).all(|w| w[1] <= w[0] && w[0] - w[1] < 0.17), "{music:?}");
        assert!((music[1] - (1.0 - 1.0 / 6.0)).abs() < 1e-3, "{music:?}");
        assert!(music[5] > 0.0, "{music:?}");
        assert_eq!(music[7], 0.0, "there 100 ms after it was set: {music:?}");
        assert_eq!(music[11], 0.0);
        // And back up from every place on the way: it ends at exactly full volume.
        for frames in 1..7u32 {
            let volumes = ClassVolumes::new();
            volumes.set(0.0, 1.0, start);
            volumes.gain(Class::Music, start + FRAME * frames);
            volumes.set(1.0, 1.0, start + FRAME * frames);
            let up: Vec<f32> = (0..8).map(|k| volumes.gain(Class::Music, start + FRAME * (frames + k))).collect();
            assert!(up.windows(2).all(|w| w[1] >= w[0]), "{up:?}");
            assert_eq!(up[7], 1.0, "{up:?}");
        }
    }

    #[test]
    fn a_volume_changed_on_the_way_is_followed_from_where_the_gain_is() {
        let volumes = ClassVolumes::new();
        let start = Instant::now();
        volumes.set(1.0, 0.0, start);
        let part = volumes.gain(Class::Effects, start + FRAME * 3);
        assert!((part - 0.5).abs() < 1e-3, "{part}");
        // Turned back up half way down: up from there, not from the bottom or the top.
        volumes.set(1.0, 0.75, start + FRAME * 3);
        let next = volumes.gain(Class::Effects, start + FRAME * 4);
        assert!((next - (0.5 + 1.0 / 6.0)).abs() < 1e-3, "{next}");
        assert_eq!(volumes.gain(Class::Effects, start + FRAME * 5), 0.75);
        assert_eq!(volumes.gain(Class::Effects, start + FRAME * 50), 0.75);
        assert_eq!(volumes.gain(Class::Music, start + FRAME * 50), 1.0);
        // And changed again with no gain asked for in between: still from where it is by then.
        volumes.set(1.0, 0.0, start + FRAME * 60);
        volumes.set(1.0, 1.0, start + FRAME * 63);
        let from_a_quarter = volumes.gain(Class::Effects, start + FRAME * 64);
        assert!((from_a_quarter - (0.25 + 1.0 / 6.0)).abs() < 1e-3, "{from_a_quarter}");
    }

    #[test]
    fn a_volume_set_while_nothing_plays_is_the_next_sounds_volume() {
        let volumes = ClassVolumes::new();
        let start = Instant::now();
        // The effects are turned off in a quiet moment; two seconds later something happens.
        volumes.set(1.0, 0.0, start);
        assert_eq!(volumes.gain(Class::Effects, start + Duration::from_secs(2)), 0.0, "not a moment of the old volume");
        assert_eq!(volumes.gain(Class::Music, start + Duration::from_secs(2)), 1.0);
        // A minute later the slider moves again: a new move, timed from then.
        let later = start + Duration::from_secs(60);
        volumes.set(1.0, 1.0, later);
        assert_eq!(volumes.gain(Class::Effects, later), 0.0);
        assert!((volumes.gain(Class::Effects, later + FRAME) - 1.0 / 6.0).abs() < 1e-3);
        // A clock read a little earlier on another thread moves nothing back.
        assert!((volumes.gain(Class::Effects, later) - 1.0 / 6.0).abs() < 1e-3);
        assert_eq!(volumes.gain(Class::Effects, later + Duration::from_secs(1)), 1.0);
    }

    #[test]
    fn volumes_out_of_range_are_brought_into_it() {
        let volumes = ClassVolumes::new();
        volumes.start(4.0, -1.0);
        let now = Instant::now();
        assert_eq!(volumes.gain(Class::Music, now), 1.0);
        assert_eq!(volumes.gain(Class::Effects, now), 0.0);
        volumes.start(f32::NAN, 0.5);
        assert_eq!(volumes.gain(Class::Music, now), 1.0);
        // Setting what is already there leaves it settled.
        volumes.set(1.0, 0.5, now);
        assert_eq!(volumes.gain(Class::Effects, now), 0.5);
    }
}
