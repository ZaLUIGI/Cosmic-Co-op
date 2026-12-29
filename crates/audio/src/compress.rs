//! The game's sound while it is fast-forwarded.
//!
//! Run at several times its speed, the game makes several times the sound: as much as would
//! fill several seconds for every second that passes. Played faster it would be shrill, and
//! queued it would pile up. So a part of it is played, at its own pitch: of every stretch of
//! sound, the first forty milliseconds or so, each such grain faded into the next over a few
//! milliseconds so that no join clicks. The music and effects are heard skipping along at the
//! speed the game runs at, and exactly as much comes out as the time that passes takes.
//!
//! At the game's own speed the sound passes through untouched; going in and out of
//! fast-forward makes no click either (the first grain carries straight on from what was
//! playing, and what follows the last one is faded in over its end).


/// A grain's length and the length of the fade between two grains, in seconds.
const GRAIN_SECONDS: f64 = 0.040;
const FADE_SECONDS: f64 = 0.008;

/// Over frames of `N` channels (two by default).
#[derive(Default)]
pub(crate) struct Compress<const N: usize = 2> {
    /// How many times its own speed the game runs at: 1 (or 0) passes everything through.
    speed: u32,
    /// Where in the present stretch the next input frame is.
    at: usize,
    /// The end of the last grain, not played yet: it fades out under what is played next.
    tail: Vec<[f32; N]>,
    /// How much of `tail` has been played.
    faded: usize,
    /// The end of the grain being taken in.
    next_tail: Vec<[f32; N]>,
}

impl<const N: usize> Compress<N> {
    /// The grain and the fade, in frames at `rate`.
    fn lengths(rate: u32) -> (usize, usize) {
        let fade = ((rate as f64 * FADE_SECONDS) as usize).max(1);
        (((rate as f64 * GRAIN_SECONDS) as usize).max(2 * fade + 1), fade)
    }

    pub fn speed(&self) -> u32 {
        self.speed.max(1)
    }

    /// Fast-forwarded, what is played comes in bursts of this many frames (a grain less its
    /// fade), with as long again until the next.
    pub fn burst(rate: u32) -> usize {
        let (grain, fade) = Self::lengths(rate);
        grain - fade
    }

    /// Sets the speed the sound that follows was made at.
    pub fn set_speed(&mut self, speed: u32) {
        let speed = speed.max(1);
        if speed == self.speed.max(1) {
            return;
        }
        self.speed = speed;
        self.at = 0;
        // What was taken in of a grain's end fades out under what comes now.
        if self.faded >= self.tail.len() && !self.next_tail.is_empty() {
            self.tail = std::mem::take(&mut self.next_tail);
            self.faded = 0;
        }
        self.next_tail.clear();
    }

    /// Forgets what was being faded (the sound's rate changed, or it was dropped).
    pub fn reset(&mut self) {
        self.at = 0;
        self.tail.clear();
        self.faded = 0;
        self.next_tail.clear();
    }

    /// Takes `input`, at `rate` frames a second, and gives what of it is played to `out`.
    pub fn process(&mut self, input: impl Iterator<Item = [f32; N]>, rate: u32, out: &mut impl Extend<[f32; N]>) {
        if self.speed <= 1 && self.faded >= self.tail.len() {
            out.extend(input);
            return;
        }
        let (grain, fade) = Self::lengths(rate);
        let body = grain - fade;
        for frame in input {
            if self.speed <= 1 {
                out.extend([self.play(frame)]);
                continue;
            }
            let at = self.at;
            self.at = (at + 1) % (self.speed as usize * body);
            if at < body {
                // The grain's start (under which the last one's end fades out) and its middle.
                out.extend([self.play(frame)]);
            } else if at < grain {
                // Its end, kept to fade out under the next grain's start.
                self.next_tail.push(frame);
                if at + 1 == grain {
                    self.tail = std::mem::take(&mut self.next_tail);
                    self.faded = 0;
                }
            }
            // The rest of the stretch is not played.
        }
    }

    /// `frame` as it is played: with the last grain's end fading out under it, while there is some.
    fn play(&mut self, frame: [f32; N]) -> [f32; N] {
        let Some(&old) = self.tail.get(self.faded) else { return frame };
        self.faded += 1;
        let w = self.faded as f32 / (self.tail.len() + 1) as f32;
        if self.faded == self.tail.len() {
            self.tail.clear();
            self.faded = 0;
        }
        std::array::from_fn(|ch| old[ch] * (1.0 - w) + frame[ch] * w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resample::Frame;

    const RATE: u32 = 32_000;

    fn run(compress: &mut Compress, input: &[Frame]) -> Vec<Frame> {
        let mut out = Vec::new();
        // In blocks, as the game hands its sound over.
        for block in input.chunks(560) {
            compress.process(block.iter().copied(), RATE, &mut out);
        }
        out
    }

    fn tone(frames: usize, hz: f64) -> Vec<Frame> {
        (0..frames).map(|i| (i as f64 * hz * std::f64::consts::TAU / RATE as f64).sin() as f32 * 0.5).map(|s| [s, -s]).collect()
    }

    fn biggest_step(frames: &[Frame]) -> f32 {
        frames.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn at_the_games_own_speed_the_sound_is_untouched() {
        let input = tone(5000, 440.0);
        let mut compress = Compress::default();
        assert_eq!(run(&mut compress, &input), input);
        compress.set_speed(1);
        assert_eq!(run(&mut compress, &input), input);
    }

    #[test]
    fn fast_forwarded_as_much_comes_out_as_the_time_that_passes() {
        let (grain, fade) = <Compress>::lengths(RATE);
        assert_eq!((grain, fade), (1280, 256));
        for speed in [2u32, 3, 4, 8] {
            let mut compress = Compress::default();
            compress.set_speed(speed);
            // A hundred whole stretches: the hundredth grain's end is still to be played.
            let stretch = speed as usize * (grain - fade);
            let out = run(&mut compress, &tone(100 * stretch, 300.0));
            assert_eq!(out.len(), 100 * (grain - fade), "speed {speed}");
            // Ten seconds of the game's sound a second, for a second: a second's worth, near enough.
            let mut compress = Compress::default();
            compress.set_speed(speed);
            let out = run(&mut compress, &tone(speed as usize * RATE as usize, 300.0));
            let off = out.len() as i64 - RATE as i64;
            assert!(off.abs() <= grain as i64, "speed {speed}: {} frames for a second", out.len());
        }
    }

    #[test]
    fn a_steady_level_stays_steady_across_the_joins() {
        let mut compress = Compress::default();
        compress.set_speed(4);
        let out = run(&mut compress, &vec![[0.25f32, -0.5]; 40_000]);
        assert!(out.len() > 9000);
        assert!(out.iter().all(|f| (f[0] - 0.25).abs() < 1e-6 && (f[1] + 0.5).abs() < 1e-6), "the two fades add up to the whole");
    }

    #[test]
    fn grains_are_joined_without_a_click() {
        // A low tone moves little from one frame to the next; cut and butted together, its
        // grains would meet with steps of up to the tone's whole swing.
        let input = tone(64_000, 110.0);
        let smooth = biggest_step(&input);
        for speed in [2u32, 3, 4, 8] {
            let mut compress = Compress::default();
            compress.set_speed(speed);
            let out = run(&mut compress, &input);
            // A fade between two parts of the tone can move as fast as both together.
            assert!(biggest_step(&out) < smooth * 2.5, "speed {speed}: step {} against {smooth}", biggest_step(&out));
        }
    }

    #[test]
    fn going_in_and_out_of_fast_forward_makes_no_click() {
        let input = tone(40_000, 110.0);
        let smooth = biggest_step(&input);
        // In at several points, out at several points of a stretch (in a grain's start, its
        // middle, its end, and the part not played).
        for out_after in [100usize, 700, 1100, 1281, 3000, 4096, 5000] {
            let mut compress = Compress::default();
            let mut out = run(&mut compress, &input[..3000]);
            assert_eq!(out, input[..3000]);
            compress.set_speed(4);
            out.extend(run(&mut compress, &input[3000..3000 + out_after]));
            compress.set_speed(1);
            out.extend(run(&mut compress, &input[3000 + out_after..20_000]));
            assert!(biggest_step(&out) < smooth * 2.5, "out after {out_after}: step {} against {smooth}", biggest_step(&out));
            // Once the last grain has faded out the sound is the game's own again.
            assert_eq!(out[out.len() - 5000..], input[15_000..20_000], "out after {out_after}");
        }
    }

    #[test]
    fn a_reset_forgets_what_was_fading() {
        let mut compress = Compress::default();
        compress.set_speed(4);
        run(&mut compress, &tone(1280, 110.0));
        compress.reset();
        compress.set_speed(1);
        let input = tone(600, 440.0);
        assert_eq!(run(&mut compress, &input), input);
    }
}
