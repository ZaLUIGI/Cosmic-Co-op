//! Sample-rate conversion of `N` channels (two by default) with 4-point cubic Hermite
//! interpolation, with a step that may change from call to call (so playback can lean slightly
//! faster or slower).

/// A stereo frame: left, right.
pub type Frame = [f32; 2];
/// A frame of the game's sound: front left and right, then back left and right (silent unless
/// the console's surround is played on rear speakers).
pub type GameFrame = [f32; 4];

pub struct Resampler<const N: usize = 2> {
    /// x[-1], x[0], x[1], x[2]: output is interpolated between x[0] and x[1].
    window: [[f32; N]; 4],
    /// Position past x[0], in input frames.
    frac: f64,
}

impl<const N: usize> Default for Resampler<N> {
    fn default() -> Self {
        Resampler { window: [[0.0; N]; 4], frac: 0.0 }
    }
}

fn hermite<const N: usize>(x: &[[f32; N]; 4], t: f32, ch: usize) -> f32 {
    let (xm1, x0, x1, x2) = (x[0][ch], x[1][ch], x[2][ch], x[3][ch]);
    let c1 = 0.5 * (x1 - xm1);
    let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
    let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
    ((c3 * t + c2) * t + c1) * t + x0
}

impl<const N: usize> Resampler<N> {
    /// Forgets the past input (after a gap), so the next sound starts from silence.
    pub fn reset(&mut self) {
        *self = Resampler::default();
    }

    /// Fills `out` with frames `step` input frames apart, pulling input from `input` as
    /// needed. Returns how many frames were written: fewer than `out.len()` if the input ran
    /// out.
    pub fn process(&mut self, step: f64, input: &mut impl FnMut() -> Option<[f32; N]>, out: &mut [[f32; N]]) -> usize {
        for (written, frame) in out.iter_mut().enumerate() {
            while self.frac >= 1.0 {
                let Some(next) = input() else { return written };
                self.window.copy_within(1.., 0);
                self.window[3] = next;
                self.frac -= 1.0;
            }
            let t = self.frac as f32;
            *frame = std::array::from_fn(|ch| hermite(&self.window, t, ch));
            self.frac += step;
        }
        out.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(samples: &[f32]) -> impl FnMut() -> Option<Frame> + '_ {
        let mut it = samples.iter();
        move || it.next().map(|&s| [s, -s])
    }

    #[test]
    fn a_step_of_one_passes_samples_through_with_a_short_delay() {
        let input: Vec<f32> = (1..=20).map(|i| i as f32).collect();
        let mut r = Resampler::default();
        let mut out = [[0.0; 2]; 16];
        let written = r.process(1.0, &mut feed(&input), &mut out);
        assert_eq!(written, 16);
        // The window starts empty and x[0] is two frames behind the newest input, so output i
        // is input i - 3 (the first input is 1).
        for i in 0..16 {
            let v = i.max(2) as f32 - 2.0;
            assert_eq!(out[i], [v, -v]);
        }
    }

    #[test]
    fn interpolation_is_exact_on_a_line() {
        let input: Vec<f32> = (0..64).map(|i| i as f32 * 3.0).collect();
        let mut r = Resampler::default();
        let mut out = [[0.0; 2]; 60];
        let written = r.process(0.5, &mut feed(&input), &mut out);
        assert_eq!(written, 60);
        // After the start-up frames, every output lies on the line, halfway points included.
        for w in out[8..].windows(2) {
            assert!((w[1][0] - w[0][0] - 1.5).abs() < 1e-4, "{:?}", w);
        }
    }

    #[test]
    fn a_sine_converted_from_32_to_48_khz_stays_a_sine() {
        let tone = 1000.0;
        let input: Vec<f32> = (0..3200).map(|i| (2.0 * std::f64::consts::PI * tone * i as f64 / 32000.0).sin() as f32).collect();
        let mut r = Resampler::default();
        let mut out = vec![[0.0; 2]; 4000];
        let written = r.process(32000.0 / 48000.0, &mut feed(&input), &mut out);
        assert_eq!(written, 4000);
        // Output frame n is at input time n * 2/3, three frames late.
        let mut worst = 0.0f64;
        for (n, frame) in out.iter().enumerate().skip(16) {
            let t = n as f64 * 32000.0 / 48000.0 - 3.0;
            let expected = (2.0 * std::f64::consts::PI * tone * t / 32000.0).sin();
            worst = worst.max((frame[0] as f64 - expected).abs());
        }
        assert!(worst < 3e-3, "worst error {worst}");
    }

    #[test]
    fn running_out_of_input_stops_and_resumes_in_place() {
        let input: Vec<f32> = (1..=10).map(|i| i as f32).collect();
        let mut r = Resampler::default();
        let mut out = [[0.0; 2]; 20];
        // Output i needs i inputs.
        let first = r.process(1.0, &mut feed(&input[..5]), &mut out);
        assert_eq!(first, 6);
        let second = r.process(1.0, &mut feed(&input[5..]), &mut out[first..]);
        assert_eq!(second, 5);
        let left: Vec<f32> = out[..11].iter().map(|f| f[0]).collect();
        assert_eq!(left, vec![0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
    }
}
