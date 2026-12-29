//! Sounds played once over the game's own: the settings menu's interface sounds, which are the
//! game's own menu sounds decoded from its files. Each is a short mono recording at its own
//! rate; it is resampled to the stream's rate as it plays (4-point cubic Hermite, as the game's
//! stream is) and added to both sides.

use crate::resample::Frame;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// A sound to play once: mono samples from -1 to 1, `rate` of them a second, at `level`
/// (0 to 1) of the gain it is mixed with.
#[derive(Clone, Debug)]
pub struct OneShot {
    pub samples: Arc<[f32]>,
    pub rate: f32,
    pub level: f32,
    /// Changes the level as it plays.
    pub fader: Option<Fader>,
}

/// Turns a sound up and down while it plays, or stops it.
#[derive(Clone, Debug)]
pub struct Fader(Arc<AtomicU32>);

/// The level of a sound that has been stopped.
const STOPPED: f32 = -1.0;

impl Fader {
    pub fn new(level: f32) -> Fader {
        Fader(Arc::new(AtomicU32::new(level.to_bits())))
    }

    pub fn set(&self, level: f32) {
        self.0.store(level.max(0.0).to_bits(), Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.0.store(STOPPED.to_bits(), Ordering::Relaxed);
    }

    fn level(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// One being played, and where in it, in its own samples.
struct Voice {
    sound: OneShot,
    position: f64,
    /// The level now, on its way to the one asked for.
    level: f32,
}

impl Voice {
    /// The sample `back` places before `index + 2`; silence outside the recording.
    fn at(&self, index: usize, back: usize) -> f32 {
        (index + 2).checked_sub(back).and_then(|i| self.sound.samples.get(i)).copied().unwrap_or(0.0)
    }

    fn level_wanted(&self) -> f32 {
        self.sound.fader.as_ref().map_or(self.sound.level, Fader::level)
    }

    /// The sound where it is now.
    fn value(&self) -> f32 {
        let index = self.position as usize;
        let t = (self.position - index as f64) as f32;
        let (xm1, x0, x1, x2) = (self.at(index, 3), self.at(index, 2), self.at(index, 1), self.at(index, 0));
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * t + c2) * t + c1) * t + x0
    }
}

/// Most sounds playing at once; further ones are dropped (as in the launcher).
pub const MAX_VOICES: usize = 12;
/// Most the gain moves in one frame towards a new one: the whole way in about 10 ms, so a
/// volume slider moved while a sound plays makes no click.
const GAIN_STEP: f32 = 1.0 / 512.0;

/// The one-shot sounds playing in one stream.
pub struct OneShots {
    voices: Vec<Voice>,
    /// The gain now; it follows the one asked for with each [`OneShots::mix`]. None until the
    /// first is asked for.
    gain: Option<f32>,
}

impl Default for OneShots {
    fn default() -> Self {
        OneShots { voices: Vec::new(), gain: None }
    }
}

impl OneShots {
    /// Starts a sound from its beginning with the next frames mixed. One that cannot be played
    /// (no samples, no rate, no level) or that is one too many is left out.
    pub fn start(&mut self, sound: OneShot) {
        let heard = sound.level.is_finite() && (sound.level > 0.0 || sound.fader.is_some());
        let playable = !sound.samples.is_empty() && sound.rate.is_finite() && sound.rate >= 1.0 && heard;
        if playable && self.voices.len() < MAX_VOICES {
            self.voices.push(Voice { level: sound.level, sound, position: 0.0 });
        }
    }

    /// Nothing is playing.
    pub fn is_idle(&self) -> bool {
        self.voices.is_empty()
    }

    /// Adds what is playing to `out`, whose frames are `rate` a second, at `gain` (0 to 1)
    /// times each sound's own level. A new gain is reached smoothly while anything plays.
    pub fn mix(&mut self, out: &mut [Frame], rate: u32, gain: f32) {
        if self.voices.is_empty() || rate == 0 {
            // Nothing to hear a jump in.
            self.gain = Some(gain);
            return;
        }
        let mut now = self.gain.unwrap_or(gain);
        let wanted: Vec<f32> = self.voices.iter().map(Voice::level_wanted).collect();
        for frame in out.iter_mut() {
            if now != gain {
                now += (gain - now).clamp(-GAIN_STEP, GAIN_STEP);
            }
            let mut sum = 0.0;
            for (voice, wanted) in self.voices.iter_mut().zip(&wanted) {
                if voice.position < voice.sound.samples.len() as f64 {
                    voice.level += (wanted.max(0.0) - voice.level).clamp(-GAIN_STEP, GAIN_STEP);
                    sum += voice.value() * voice.level;
                    voice.position += voice.sound.rate as f64 / rate as f64;
                }
            }
            *frame = [frame[0] + sum * now, frame[1] + sum * now];
        }
        self.gain = Some(now);
        self.voices.retain(|voice| {
            let stopped = voice.level == 0.0 && voice.level_wanted() == STOPPED;
            !stopped && voice.position < voice.sound.samples.len() as f64
        });
    }

    /// The same over 16-bit samples, for a recording of the stream: the samples with what is
    /// playing added, or `None` while nothing plays (the samples stand as they are).
    pub fn mixed(&mut self, samples: &[[i16; 2]], rate: u32, gain: f32) -> Option<Vec<[i16; 2]>> {
        if self.is_idle() {
            self.gain = Some(gain);
            return None;
        }
        let mut frames: Vec<Frame> = samples.iter().map(|s| [s[0] as f32 / 32768.0, s[1] as f32 / 32768.0]).collect();
        self.mix(&mut frames, rate, gain);
        let whole = |value: f32| (value * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        Some(frames.iter().zip(samples).map(|(mixed, was)| {
            // A side nothing was added to keeps its sample exactly.
            let side = |i: usize| if mixed[i] == was[i] as f32 / 32768.0 { was[i] } else { whole(mixed[i]) };
            [side(0), side(1)]
        }).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(samples: Vec<f32>, rate: f32, level: f32) -> OneShot {
        OneShot { samples: samples.into(), rate, level, fader: None }
    }

    fn left(out: &[Frame]) -> Vec<f32> {
        out.iter().map(|f| f[0]).collect()
    }

    #[test]
    fn a_fader_turns_a_sound_down_and_stops_it() {
        let fader = Fader::new(1.0);
        let mut playing = OneShots::default();
        playing.start(OneShot { fader: Some(fader.clone()), ..sound(vec![1.0; 20_000], 48_000.0, 1.0) });
        let mut run = || {
            let mut out = vec![[0.0f32; 2]; 1024];
            playing.mix(&mut out, 48_000, 1.0);
            (out[1000][0], playing.is_idle())
        };
        assert_eq!(run(), (1.0, false));
        fader.set(0.5);
        assert_eq!(run(), (0.5, false));
        fader.stop();
        assert_eq!(run(), (0.0, true));
    }

    #[test]
    fn a_sound_plays_once_on_both_sides_at_its_level() {
        let mut playing = OneShots::default();
        assert!(playing.is_idle());
        playing.start(sound(vec![0.0, 0.5, 1.0, 0.5, 0.0], 48_000.0, 0.5));
        let mut out = vec![[0.25f32, -0.25]; 16];
        playing.mix(&mut out, 48_000, 1.0);
        // At its own rate each frame is one sample, at half level, on top of what was there.
        let heard: Vec<f32> = left(&out).iter().map(|s| s - 0.25).collect();
        assert_eq!(&heard[..5], &[0.0, 0.25, 0.5, 0.25, 0.0]);
        assert!(heard[5..].iter().all(|s| *s == 0.0), "once only: {heard:?}");
        assert!(out.iter().all(|f| (f[0] - 0.25) == (f[1] + 0.25)), "both sides carry it");
        assert!(playing.is_idle(), "a finished sound is let go");
    }

    #[test]
    fn a_sound_is_resampled_to_the_streams_rate() {
        // A 1 kHz tone recorded at 16 kHz, played into a 48 kHz stream: still 1 kHz, three
        // frames to a sample, and as long in time.
        let tone = |i: usize, rate: f64| (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / rate).sin() as f32;
        let recorded: Vec<f32> = (0..1600).map(|i| tone(i, 16_000.0)).collect();
        let mut playing = OneShots::default();
        playing.start(sound(recorded, 16_000.0, 1.0));
        let mut out = vec![[0.0f32; 2]; 4810];
        playing.mix(&mut out[..1000], 48_000, 1.0);
        assert!(!playing.is_idle(), "it carries on in the next buffer");
        playing.mix(&mut out[1000..], 48_000, 1.0);
        assert!(playing.is_idle());
        let worst = out[3..4790].iter().enumerate().map(|(i, f)| (f[0] - tone(i + 3, 48_000.0)).abs()).fold(0.0f32, f32::max);
        assert!(worst < 0.02, "worst error {worst}");
        assert!(out[4803..].iter().all(|f| *f == [0.0, 0.0]), "as long in time as it was recorded");
        // And down: 48 kHz into a 32 kHz stream takes two thirds as many frames.
        let recorded: Vec<f32> = (0..4800).map(|i| tone(i, 48_000.0)).collect();
        playing.start(sound(recorded, 48_000.0, 1.0));
        let mut out = vec![[0.0f32; 2]; 3300];
        playing.mix(&mut out, 32_000, 1.0);
        assert!(playing.is_idle());
        let worst = out[3..3190].iter().enumerate().map(|(i, f)| (f[0] - tone(i + 3, 32_000.0)).abs()).fold(0.0f32, f32::max);
        assert!(worst < 0.02, "worst error {worst}");
        assert!(out[3201..].iter().all(|f| *f == [0.0, 0.0]));
    }

    #[test]
    fn sounds_add_up_and_too_many_are_dropped() {
        let mut playing = OneShots::default();
        for _ in 0..40 {
            playing.start(sound(vec![0.01; 64], 32_000.0, 1.0));
        }
        let mut out = vec![[0.0f32; 2]; 32];
        playing.mix(&mut out, 32_000, 1.0);
        assert!((out[8][0] - 0.01 * MAX_VOICES as f32).abs() < 1e-6, "{:?}", out[8]);
    }

    #[test]
    fn unplayable_sounds_are_left_out() {
        let mut playing = OneShots::default();
        playing.start(sound(Vec::new(), 32_000.0, 1.0));
        playing.start(sound(vec![0.5; 8], 0.0, 1.0));
        playing.start(sound(vec![0.5; 8], f32::NAN, 1.0));
        playing.start(sound(vec![0.5; 8], 32_000.0, 0.0));
        assert!(playing.is_idle());
    }

    #[test]
    fn the_gain_scales_and_a_new_one_is_reached_without_a_step() {
        // The first gain asked for is the gain, even with a sound already waiting.
        let mut playing = OneShots::default();
        playing.start(sound(vec![0.8; 4000], 32_000.0, 0.5));
        let mut out = vec![[0.0f32; 2]; 1000];
        playing.mix(&mut out, 32_000, 0.5);
        assert!((out[500][0] - 0.2).abs() < 1e-6, "level times gain: {:?}", out[500]);
        let mut out = vec![[0.0f32; 2]; 1000];
        playing.mix(&mut out, 32_000, 0.0);
        assert!(out[0][0] > 0.19, "{:?}", out[0]);
        assert!(out.windows(2).all(|w| w[1][0] <= w[0][0] && w[0][0] - w[1][0] < 0.001), "no step");
        assert_eq!(out[300][0], 0.0, "silent within 256 frames");
        // With nothing playing the gain is simply the one asked for.
        let mut rest = vec![[0.0f32; 2]; 2000];
        playing.mix(&mut rest, 32_000, 0.0);
        assert!(playing.is_idle());
        playing.mix(&mut [], 32_000, 1.0);
        playing.start(sound(vec![0.8; 16], 32_000.0, 1.0));
        let mut out = vec![[0.0f32; 2]; 8];
        playing.mix(&mut out, 32_000, 1.0);
        assert!((out[4][0] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn a_recording_keeps_its_samples_until_a_sound_plays() {
        let mut playing = OneShots::default();
        let block = vec![[1234i16, -4321]; 64];
        assert!(playing.mixed(&block, 32_000, 1.0).is_none(), "nothing playing: the block as it is");
        playing.start(sound(vec![0.0, 0.25, 0.25, 0.0], 32_000.0, 1.0));
        let mixed = playing.mixed(&block, 32_000, 1.0).expect("a sound is playing");
        assert_eq!(mixed[0], [1234, -4321], "silence added changes nothing");
        assert_eq!(mixed[1], [1234 + 8192, -4321 + 8192]);
        assert_eq!(mixed[10], [1234, -4321]);
        // Loud sound on a loud block stops at full scale instead of wrapping round.
        playing.start(sound(vec![0.9; 8], 32_000.0, 1.0));
        let mixed = playing.mixed(&[[30000, -30000]; 4], 32_000, 1.0).unwrap();
        assert_eq!(mixed[2], [32767, -30000 + 29491]);
    }
}
