//! The console's surround folded into two channels as Dolby Pro Logic II, as the sound program
//! does at the end of each frame when the console is set to surround.
//!
//! How the program itself does it is not known (no disassembly of it here, and Dolphin's port
//! leaves the step out), so this is the encoder Dolby describes for Pro Logic II: the back
//! channels go into both outputs, out of phase with each other and a quarter turn (90°) from
//! the front, so that a decoder finds them in the difference of the two:
//!
//! ```text
//! Lt = L − j(0.8718 Ls + 0.4899 Rs)
//! Rt = R + j(0.4899 Ls + 0.8718 Rs)
//! ```
//!
//! The quarter turn is two chains of all-pass filters whose phases differ by 90° (within 0.7°)
//! over nearly the whole band, 20 Hz to 15.5 kHz at the program's 32 kHz: the front goes through
//! one, the back through the other (Olli Niemitalo's design). Neither changes a level, only
//! phase, so a front-only sound comes out as it went in, a quarter turn later.

/// The chains' second-order sections, `y[n] = c (x[n] + y[n-2]) - x[n-2]`, by `a` (`c = a²`).
/// The front chain has a sample's delay after it.
const FRONT: [f64; 4] = [0.6923878, 0.936_065_432_295_9, 0.988_229_522_686_0, 0.998_748_845_273_7];
const BACK: [f64; 4] = [0.402_192_116_242_6, 0.856_171_088_242_0, 0.972_290_954_565_1, 0.995_288_479_127_8];

/// How much of each back channel goes into the output on its own side, and on the other.
const NEAR: f64 = 0.8718;
const FAR: f64 = 0.4899;

/// One chain of four sections, with what each section saw and gave two samples back.
#[derive(Clone, Copy, Default)]
struct Chain {
    x: [[f64; 2]; 4],
    y: [[f64; 2]; 4],
    /// The front chain's last output, for its sample of delay.
    held: f64,
}

impl Chain {
    fn run(&mut self, coefficients: &[f64; 4], mut v: f64) -> f64 {
        for (i, a) in coefficients.iter().enumerate() {
            let c = a * a;
            let out = c * (v + self.y[i][1]) - self.x[i][1];
            self.x[i] = [v, self.x[i][0]];
            self.y[i] = [out, self.y[i][0]];
            v = out;
        }
        v
    }

    fn front(&mut self, v: f64) -> f64 {
        let out = self.held;
        self.held = self.run(&FRONT, v);
        out
    }

    fn back(&mut self, v: f64) -> f64 {
        self.run(&BACK, v)
    }
}

/// The encoder: the four chains (left and right front, and the two back mixes) and their state
/// from frame to frame.
#[derive(Clone, Copy, Default)]
pub struct Encoder {
    chains: [Chain; 4],
}

impl Encoder {
    /// Folds a frame's back channels into its front ones, in place: `left` and `right` become
    /// Lt and Rt.
    pub fn encode(&mut self, left: &mut [i16], right: &mut [i16], back_left: &[i16], back_right: &[i16]) {
        for i in 0..left.len() {
            let (bl, br) = (back_left[i] as f64, back_right[i] as f64);
            let l = self.chains[0].front(left[i] as f64) - self.chains[2].back(NEAR * bl + FAR * br);
            let r = self.chains[1].front(right[i] as f64) + self.chains[3].back(FAR * bl + NEAR * br);
            left[i] = l.round().clamp(-32768.0, 32767.0) as i16;
            right[i] = r.round().clamp(-32768.0, 32767.0) as i16;
        }
        // With nothing coming in, what the chains hold dies away for ever, into numbers so small
        // that some processors take a hundred times as long over each. Nobody hears them.
        for chain in &mut self.chains {
            for held in chain.x.iter_mut().chain(&mut chain.y).flatten().chain([&mut chain.held]) {
                if held.abs() < 1e-20 {
                    *held = 0.0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 32_000.0;

    fn tone(hz: f64, n: usize, level: f64) -> Vec<i16> {
        (0..n).map(|i| (level * (2.0 * std::f64::consts::PI * hz * i as f64 / RATE).sin()).round() as i16).collect()
    }

    /// Runs `n` samples of the four inputs through a fresh encoder, a frame at a time.
    fn encode(l: &[i16], r: &[i16], bl: &[i16], br: &[i16]) -> (Vec<i16>, Vec<i16>) {
        let mut encoder = Encoder::default();
        let (mut lt, mut rt) = (l.to_vec(), r.to_vec());
        for start in (0..l.len()).step_by(0x50) {
            let end = (start + 0x50).min(l.len());
            encoder.encode(&mut lt[start..end], &mut rt[start..end], &bl[start..end], &br[start..end]);
        }
        (lt, rt)
    }

    fn rms(v: &[i16]) -> f64 {
        (v.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
    }

    /// The correlation of two signals: 1 in phase, -1 opposite, 0 a quarter turn apart.
    fn correlation(a: &[i16], b: &[i16]) -> f64 {
        let dot: f64 = a.iter().zip(b).map(|(&x, &y)| x as f64 * y as f64).sum();
        dot / (rms(a) * rms(b) * a.len() as f64)
    }

    #[test]
    fn the_two_chains_are_a_quarter_turn_apart_over_the_band() {
        for hz in [40.0, 100.0, 440.0, 1000.0, 4000.0, 10_000.0, 14_000.0] {
            let input = tone(hz, 32_000, 10_000.0);
            let (mut front, mut back) = (Chain::default(), Chain::default());
            let a: Vec<i16> = input.iter().map(|&s| front.front(s as f64) as i16).collect();
            let b: Vec<i16> = input.iter().map(|&s| back.back(s as f64) as i16).collect();
            // Past the chains' settling, a quarter turn apart: no correlation, the same level.
            let (a, b) = (&a[4000..], &b[4000..]);
            assert!(correlation(a, b).abs() < 0.03, "{hz} Hz: {}", correlation(a, b));
            assert!((rms(a) / rms(b) - 1.0).abs() < 0.01, "{hz} Hz");
        }
    }

    #[test]
    fn after_a_while_of_silence_nothing_is_left_in_the_chains() {
        let mut encoder = Encoder::default();
        let sound = tone(700.0, 0x50, 9000.0);
        encoder.encode(&mut sound.clone(), &mut sound.clone(), &sound, &sound);
        for _ in 0..32_000 * 40 / 0x50 {
            encoder.encode(&mut [0; 0x50], &mut [0; 0x50], &[0; 0x50], &[0; 0x50]);
        }
        assert!(encoder.chains.iter().all(|chain| chain.x.iter().chain(&chain.y).flatten().chain([&chain.held]).all(|held| *held == 0.0)));
    }

    #[test]
    fn the_front_keeps_its_level_and_side() {
        let silent = vec![0; 16_000];
        let left = tone(1000.0, 16_000, 8000.0);
        let (lt, rt) = encode(&left, &silent, &silent, &silent);
        assert!((rms(&lt[2000..]) / rms(&left[2000..]) - 1.0).abs() < 0.01);
        assert_eq!(rms(&rt), 0.0);
    }

    #[test]
    fn the_back_goes_into_both_outputs_out_of_phase() {
        let silent = vec![0; 16_000];
        let back = tone(500.0, 16_000, 8000.0);
        // Straight behind: as much in each, opposite, which a decoder sends to the back.
        let (lt, rt) = encode(&silent, &silent, &back, &back);
        let (lt, rt) = (&lt[2000..], &rt[2000..]);
        assert!(correlation(lt, rt) < -0.99, "{}", correlation(lt, rt));
        assert!((rms(lt) / rms(rt) - 1.0).abs() < 0.01);
        // Behind on the left: more on the left, still opposite.
        let (lt, rt) = encode(&silent, &silent, &back, &silent);
        let (lt, rt) = (&lt[2000..], &rt[2000..]);
        assert!(correlation(lt, rt) < -0.99);
        assert!((rms(lt) / rms(rt) - NEAR / FAR).abs() < 0.05);
    }

    #[test]
    fn loud_sums_are_held_at_the_ends_of_the_range() {
        // A steady level comes through both chains as it is: the left at full, and the back
        // at full the other way, would sum past the top. It stays at the top, not wrapped.
        let n = 0x50 * 200;
        let (l, r) = (vec![32767; n], vec![0; n]);
        let back = vec![-32768; n];
        let (lt, _) = encode(&l, &r, &back, &back);
        assert!(lt[n / 2..].iter().all(|&s| s == 32767), "{:?}", &lt[n - 4..]);
    }
}
