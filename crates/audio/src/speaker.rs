//! The Wii Remote's speaker, played from the PC's speakers as a second steady input of the sound
//! output.
//!
//! The game sends its remote sounds as one stream of 16-bit mono samples at 6000 Hz, 40 samples
//! (6.7 ms) at a time, and nothing at all while the remote is quiet. This turns that into
//! frames at the device's rate, centred in both channels, to be added to the game's own mix:
//! nothing is played until a little is queued (so the packets' small differences in arrival
//! do not leave holes), and the queue is kept short so that what is heard is never far behind
//! what the game plays.
//!
//! Some of the sounds (the star bit shot, the coin) are tones close to the highest the rate can
//! carry (2.7 to 2.9 kHz of 3 kHz), which the cubic interpolation of the game's own output would
//! play at 60 % of their level and with much of the rest turned into noise. A windowed sinc
//! brings them through whole.

use crate::resample::Frame;
use std::collections::VecDeque;
use std::sync::OnceLock;

/// How loud the remote's samples are in the mix. The game mixes them for a small speaker, up to
/// 0.8 of a 16-bit sample's full scale in the loudest of those measured (and the speaker volume
/// takes 0.69 of that at its default), while the rest of its sound is far lower: in Starship Mario
/// hub about -29 dBFS on average and -14 dBFS at the loudest, in the menus -6 dBFS at the
/// loudest. Half of it puts the loudest remote sounds at about -11 dBFS, clearly heard over the
/// music and in line with the game's own effects.
const LEVEL: f32 = 0.5;
/// Sound to have queued before playing: 27 ms. The game's packets come every 6.7 ms but
/// sometimes up to 14 ms apart, and the device refills every 10 ms: with less, a sound is now and
/// then cut in two (measured in a run of the game; with this much, it was never).
const START_SECONDS: f64 = 0.027;
/// The most to keep queued before dropping the oldest, so that the sound is never more than
/// this late (a stall of the game sends a burst).
const LIMIT_SECONDS: f64 = 0.080;
/// Frames over which a sound fades in, so that one that begins on a high level makes no click.
const FADE: usize = 48;
/// Most the playback speed leans to follow the queue.
const MAX_LEAN: f64 = 0.005;
/// Most the gain moves in one frame towards a new volume (the whole way in about 10 ms).
const VOLUME_STEP: f32 = 1.0 / 512.0;

/// Where the sum of the game's sound and the remote's is bent so that it never reaches full
/// scale: below it nothing changes, above it the level approaches 1.0 smoothly.
const KNEE: f32 = 0.8;

fn limit(x: f32) -> f32 {
    let over = x.abs() - KNEE;
    if over <= 0.0 { x } else { (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh()).copysign(x) }
}

/// Input samples the interpolation reaches on either side of the point it computes.
const HALF: usize = 32;
/// Positions between two input samples that have their own set of weights; the weights of the
/// two nearest are blended.
const PHASES: usize = 256;
/// The window's shape: at 4, a tone of 2856 Hz at 6000 Hz comes out within 1 % of its level.
const KAISER_BETA: f64 = 4.0;

/// The sinc weights for each position between two samples: `PHASES + 1` rows of `2 * HALF`.
fn weights() -> &'static [f32] {
    static WEIGHTS: OnceLock<Vec<f32>> = OnceLock::new();
    WEIGHTS.get_or_init(|| {
        // Zeroth-order modified Bessel function, by its series.
        let bessel = |x: f64| {
            let (mut sum, mut term) = (1.0, 1.0);
            for k in 1..40 {
                term *= (x / (2.0 * k as f64)).powi(2);
                sum += term;
            }
            sum
        };
        let mut table = Vec::with_capacity((PHASES + 1) * 2 * HALF);
        for row in 0..=PHASES {
            let t = row as f64 / PHASES as f64;
            for j in 0..2 * HALF {
                let x = j as f64 - (HALF as f64 - 1.0) - t;
                let sinc = if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
                let window = bessel(KAISER_BETA * (1.0 - (x / HALF as f64).powi(2)).max(0.0).sqrt()) / bessel(KAISER_BETA);
                table.push((sinc * window) as f32);
            }
        }
        table
    })
}

pub(crate) struct Speaker {
    /// Samples waiting, at `rate`, already scaled by their own gain.
    queue: VecDeque<f32>,
    rate: u32,
    /// The input samples around the point being computed: the oldest first, the newest
    /// `HALF` samples ahead of it.
    window: [f32; 2 * HALF],
    /// Position of the next output past the sample `HALF` places behind the newest, in input
    /// samples; at 1 or more, the window takes in the next sample first.
    frac: f64,
    playing: bool,
    /// Device frames spent waiting for the queue to fill since it was last empty.
    waited: usize,
    /// Queue length, smoothed over about half a second of refills.
    average: f64,
    /// Samples of silence taken in since the queue last had one to give.
    dry: usize,
    /// Frames of fade-in done.
    faded_in: usize,
    volume: f32,
}

impl Default for Speaker {
    fn default() -> Self {
        // Worked out now, not while the device waits for the first sound.
        weights();
        Speaker {
            queue: VecDeque::new(),
            rate: 0,
            window: [0.0; 2 * HALF],
            frac: 0.0,
            playing: false,
            waited: 0,
            average: 0.0,
            dry: 0,
            faded_in: FADE,
            volume: 1.0,
        }
    }
}

impl Speaker {
    fn start_at(&self) -> usize {
        (self.rate as f64 * START_SECONDS) as usize
    }

    /// Queues mono samples at `rate` samples a second, each times `gain`.
    pub fn push(&mut self, samples: &[i16], rate: u32, gain: f32) {
        if rate != self.rate {
            self.queue.clear();
            self.rate = rate;
        }
        let scale = gain * LEVEL / 32768.0;
        self.queue.extend(samples.iter().map(|&s| s as f32 * scale));
        let excess = self.queue.len().saturating_sub((rate as f64 * LIMIT_SECONDS) as usize);
        self.queue.drain(..excess);
    }

    /// How many samples are waiting.
    pub fn backlog(&self) -> usize {
        self.queue.len()
    }

    /// Drops what is waiting (the remote's speaker was switched off or muted); what has been
    /// taken in plays out, a few milliseconds of it, and ends there.
    pub fn clear(&mut self) {
        self.queue.clear();
    }

    /// Adds the speaker's sound to `out`, which holds frames at `device_rate`, times `volume`
    /// (the effects volume times the master volume, 0 to 1).
    pub fn mix_into(&mut self, out: &mut [Frame], device_rate: u32, volume: f32) {
        if !self.playing {
            if self.queue.is_empty() {
                self.waited = 0;
            } else {
                self.waited += out.len();
                let waited_enough = self.waited as f64 >= device_rate as f64 * START_SECONDS;
                if self.queue.len() >= self.start_at() || waited_enough {
                    self.playing = true;
                    self.average = self.queue.len() as f64;
                    self.window = [0.0; 2 * HALF];
                    // The first output is the first sample, which takes the `HALF` after it in.
                    self.frac = HALF as f64 + 1.0;
                    self.dry = 0;
                    self.faded_in = 0;
                }
            }
        }
        if !self.playing {
            self.volume = volume;
            return;
        }
        let target = self.start_at() as f64;
        self.average += (self.queue.len() as f64 - self.average) * 0.02;
        let lean = ((self.average - target) / target).clamp(-1.0, 1.0) * MAX_LEAN;
        let step = self.rate as f64 / device_rate as f64 * (1.0 + lean);
        let table = weights();
        for frame in out.iter_mut() {
            while self.frac >= 1.0 {
                let next = match self.queue.pop_front() {
                    Some(sample) => {
                        self.dry = 0;
                        sample
                    }
                    None => {
                        self.dry += 1;
                        0.0
                    }
                };
                self.window.copy_within(1.., 0);
                self.window[2 * HALF - 1] = next;
                self.frac -= 1.0;
            }
            // Once every sample in the window is silence, so is everything after it.
            if self.dry >= 2 * HALF {
                self.playing = false;
                self.waited = 0;
                break;
            }
            let position = self.frac * PHASES as f64;
            let row = (position as usize).min(PHASES - 1);
            let blend = (position - row as f64) as f32;
            let (near, far) = (&table[row * 2 * HALF..][..2 * HALF], &table[(row + 1) * 2 * HALF..][..2 * HALF]);
            let (mut a, mut b) = (0.0f32, 0.0f32);
            for ((&sample, &n), &f) in self.window.iter().zip(near).zip(far) {
                a += sample * n;
                b += sample * f;
            }
            let sound = a + (b - a) * blend;
            self.volume += (volume - self.volume).clamp(-VOLUME_STEP, VOLUME_STEP);
            let gain = self.volume * (self.faded_in as f32 / FADE as f32);
            self.faded_in = (self.faded_in + 1).min(FADE);
            *frame = frame.map(|game| limit(game + sound * gain));
            self.frac += step;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 6000;
    const DEVICE: u32 = 48_000;
    /// Frames the device takes per wake-up (10 ms).
    const PERIOD: usize = 480;

    fn packet(value: i16) -> Vec<i16> {
        vec![value; 40]
    }

    fn fill(speaker: &mut Speaker) -> Vec<Frame> {
        let mut out = vec![[0.0f32; 2]; PERIOD];
        speaker.mix_into(&mut out, DEVICE, 1.0);
        out
    }

    /// A tone of `hz` as the game would send it: packets of 40 samples.
    fn tone(hz: f64, amplitude: f64, packets: usize) -> Vec<Vec<i16>> {
        (0..packets)
            .map(|p| {
                (0..40)
                    .map(|i| (amplitude * (2.0 * std::f64::consts::PI * hz * (p * 40 + i) as f64 / RATE as f64).sin()) as i16)
                    .collect()
            })
            .collect()
    }

    /// Plays packets arriving every 6.67 ms to a device asking every 10 ms, and returns what it
    /// asked for.
    fn play(packets: &[Vec<i16>], tail_seconds: f64) -> Vec<f32> {
        let mut speaker = Speaker::default();
        let mut heard = Vec::new();
        let (mut next_packet, mut next_fill, mut sent) = (0.0f64, 0.0f64, 0);
        let end = packets.len() as f64 * 40.0 / RATE as f64 + tail_seconds;
        while next_fill < end {
            if next_packet <= next_fill && sent < packets.len() {
                speaker.push(&packets[sent], RATE, 1.0);
                sent += 1;
                next_packet += 40.0 / RATE as f64;
            } else {
                heard.extend(fill(&mut speaker).iter().map(|f| f[0]));
                next_fill += PERIOD as f64 / DEVICE as f64;
            }
        }
        heard
    }

    #[test]
    fn nothing_is_added_while_nothing_is_sent() {
        let mut speaker = Speaker::default();
        let mut out = vec![[0.25f32, -0.25]; PERIOD];
        speaker.mix_into(&mut out, DEVICE, 1.0);
        assert!(out.iter().all(|f| *f == [0.25, -0.25]), "the game's own sound is left as it was");
    }

    #[test]
    fn sound_is_centred_added_to_the_mix_and_scaled() {
        let mut speaker = Speaker::default();
        for _ in 0..6 {
            speaker.push(&packet(16384), RATE, 0.5);
        }
        let mut out = vec![[0.1f32, 0.3]; PERIOD];
        speaker.mix_into(&mut out, DEVICE, 1.0);
        let level = 0.5 * 0.5 * LEVEL;
        let frame = out[300];
        assert!((frame[0] - (0.1 + level)).abs() < 1e-3 && (frame[1] - (0.3 + level)).abs() < 1e-3, "{frame:?}");
    }

    #[test]
    fn two_remotes_sounding_at_once_are_heard_together() {
        // The first player's remote and the second's, each with its own queue, mixed into the
        // same output: what is heard is the two added, neither cut short or put off.
        let (low, high) = (tone(500.0, 8000.0, 30), tone(1300.0, 6000.0, 30));
        let mut speakers = [Speaker::default(), Speaker::default()];
        let mut alone = [Speaker::default(), Speaker::default()];
        let (mut together, mut apart) = (Vec::new(), [Vec::new(), Vec::new()]);
        for k in 0..30 {
            for (speaker, packets) in speakers.iter_mut().zip([&low, &high]) {
                speaker.push(&packets[k], RATE, 1.0);
            }
            for (speaker, packets) in alone.iter_mut().zip([&low, &high]) {
                speaker.push(&packets[k], RATE, 1.0);
            }
            if k % 3 == 2 {
                let mut out = vec![[0.0f32; 2]; PERIOD / 2];
                speakers.iter_mut().for_each(|speaker| speaker.mix_into(&mut out, DEVICE, 1.0));
                together.extend(out.iter().map(|f| f[0]));
                for (heard, speaker) in apart.iter_mut().zip(&mut alone) {
                    let mut out = vec![[0.0f32; 2]; PERIOD / 2];
                    speaker.mix_into(&mut out, DEVICE, 1.0);
                    heard.extend(out.iter().map(|f| f[0]));
                }
            }
        }
        assert!(together.iter().any(|&s| s.abs() > 0.05), "something is heard");
        for (i, &s) in together.iter().enumerate() {
            assert!((s - (apart[0][i] + apart[1][i])).abs() < 1e-6, "frame {i}");
        }
    }

    #[test]
    fn it_waits_for_a_few_packets_but_a_short_sound_is_not_held_back_for_ever() {
        let mut speaker = Speaker::default();
        speaker.push(&packet(16384), RATE, 1.0);
        let out = fill(&mut speaker);
        assert!(out.iter().all(|f| f[0] == 0.0), "one packet waits for more");
        assert_eq!(speaker.backlog(), 40);
        // No more come: after 27 ms it plays what there is, all of it, and then stops.
        let heard: Vec<f32> = (0..6).flat_map(|_| fill(&mut speaker)).map(|f| f[0]).collect();
        assert_eq!(speaker.backlog(), 0);
        let loud = heard.iter().filter(|&&s| s > 0.2).count();
        assert!((loud as f64 - 40.0 * 8.0).abs() < 60.0, "{loud} frames at the level: the packet is 40 samples at 8 frames each");
        assert_eq!(heard[heard.len() - 1], 0.0);
        assert!(!speaker.playing);
    }

    #[test]
    fn a_tone_close_to_the_highest_the_rate_carries_keeps_its_level_and_pitch() {
        for (hz, packets) in [(600.0, 120), (2856.0, 120)] {
            let heard = play(&tone(hz, 20000.0, packets), 0.1);
            let body = &heard[DEVICE as usize / 4..DEVICE as usize / 4 + DEVICE as usize / 2];
            let crossings = body.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
            assert!((crossings as f64 - hz / 2.0).abs() <= 2.0, "{hz} Hz: {crossings} cycles in half a second");
            let peak = body.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            let expected = 20000.0 / 32768.0 * LEVEL;
            assert!((peak - expected).abs() < 0.03 * expected, "{hz} Hz: peak {peak}, expected {expected}");
        }
    }

    #[test]
    fn a_tone_is_neither_cut_nor_stretched() {
        let heard = play(&tone(1000.0, 16000.0, 150), 0.1);
        let first = heard.iter().position(|&s| s.abs() > 0.01).unwrap();
        let last = heard.iter().rposition(|&s| s.abs() > 0.01).unwrap();
        // 150 packets are 1 second of sound.
        let length = (last - first) as f64 / DEVICE as f64;
        assert!((length - 1.0).abs() < 0.003, "{length} s");
        assert!(heard.windows(2).all(|w| (w[1] - w[0]).abs() < 0.06), "no jumps");
    }

    #[test]
    fn a_sound_starts_within_a_few_tens_of_milliseconds() {
        let heard = play(&tone(1000.0, 16000.0, 60), 0.1);
        let first = heard.iter().position(|&s| s.abs() > 0.01).unwrap();
        let ms = first as f64 / DEVICE as f64 * 1000.0;
        assert!(ms < 40.0, "{ms} ms");
    }

    #[test]
    fn a_stall_that_sends_a_burst_does_not_make_it_late() {
        let mut speaker = Speaker::default();
        for _ in 0..30 {
            speaker.push(&packet(1000), RATE, 1.0);
        }
        assert_eq!(speaker.backlog(), (RATE as f64 * LIMIT_SECONDS) as usize);
    }

    #[test]
    fn clearing_ends_what_was_playing_within_a_few_milliseconds() {
        let mut speaker = Speaker::default();
        for _ in 0..8 {
            speaker.push(&packet(16384), RATE, 1.0);
        }
        fill(&mut speaker);
        speaker.push(&packet(16384), RATE, 1.0);
        speaker.clear();
        let out: Vec<f32> = (0..2).flat_map(|_| fill(&mut speaker)).map(|f| f[0]).collect();
        assert!(out[0] > 0.2, "continues from where it was: {:?}", out[0]);
        assert!(out.windows(2).all(|w| (w[1] - w[0]).abs() < 0.06), "with no step");
        assert!(out[PERIOD + 100..].iter().all(|&s| s == 0.0), "and is over within a period and a bit");
        assert!(!speaker.playing);
    }

    #[test]
    fn the_master_volume_applies_smoothly() {
        let mut speaker = Speaker::default();
        for _ in 0..12 {
            speaker.push(&packet(16384), RATE, 1.0);
        }
        speaker.mix_into(&mut vec![[0.0; 2]; 100], DEVICE, 1.0);
        let mut out = vec![[0.0f32; 2]; 600];
        speaker.mix_into(&mut out, DEVICE, 0.0);
        assert!(out[0][0] > 0.2, "{:?}", out[0]);
        assert!(out.windows(2).all(|w| w[1][0] <= w[0][0] + 0.003 && w[0][0] - w[1][0] < 0.01));
        assert!(out[599][0].abs() < 1e-3);
    }

    #[test]
    fn the_interpolation_passes_a_constant_through() {
        let table = weights();
        for row in [0, 37, 128, 255, 256] {
            let sum: f32 = table[row * 2 * HALF..][..2 * HALF].iter().sum();
            assert!((sum - 1.0).abs() < 0.01, "row {row} sums to {sum}");
        }
    }
}
