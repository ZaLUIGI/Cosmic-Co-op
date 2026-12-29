//! The back channels for the samples the audio interface plays.
//!
//! The program writes only its two front outputs to memory; the game's code takes them from
//! there into the buffers the audio interface plays, at its own pace, and may leave one out when
//! it falls behind. So the back channels handed out beside them ([`Surround::Rear`]) are matched
//! to what is played by the front samples themselves: each buffer the interface starts is looked
//! for among the samples rendered and not yet played, and the back channels rendered with it are
//! the ones played with it. Samples rendered before it and never played are let go. A buffer
//! found nowhere (one the game made itself, as the silence before the program runs, or one it
//! changed on the way) is played with silence behind, and nothing is let go for it. A buffer
//! that is one sample throughout (silence in front) says nothing of where it belongs: it is
//! taken as the next rendered only where that is the same, and never looked for further on,
//! where it would take the back channels of a later buffer (a sound straight behind, nothing in
//! front) and leave that one without them.
//!
//! [`Surround::Rear`]: super::Surround::Rear

use super::renderer::RearSample;
use std::collections::VecDeque;

/// The most rendered samples kept waiting to be played: a second at the program's rate.
const KEPT: usize = 32_000;

#[derive(Default)]
pub struct RearMatch {
    rendered: VecDeque<RearSample>,
    /// Buffers played with their back channels, and without (found nowhere).
    pub found: u64,
    pub missed: u64,
    /// Samples rendered and never played.
    pub skipped: u64,
}

impl RearMatch {
    /// Samples the program rendered, oldest first.
    pub fn add(&mut self, samples: impl IntoIterator<Item = RearSample>) {
        self.rendered.extend(samples);
        let excess = self.rendered.len().saturating_sub(KEPT);
        self.rendered.drain(..excess);
        self.skipped += excess as u64;
    }

    /// The back channels (left, right) to play with `played`, a buffer of front samples (left,
    /// right) the audio interface starts.
    pub fn take(&mut self, played: &[[i16; 2]]) -> Vec<[i16; 2]> {
        let n = played.len();
        let Some(at) = self.find(played) else {
            self.missed += 1;
            return vec![[0; 2]; n];
        };
        self.found += 1;
        self.skipped += at as u64;
        self.rendered.drain(..at);
        self.rendered.drain(..n).map(|s| [s[2], s[3]]).collect()
    }

    /// Where `played` starts among the rendered samples: the earliest place they all match, or
    /// for a buffer that is one sample throughout, only the first.
    fn find(&self, played: &[[i16; 2]]) -> Option<usize> {
        let n = played.len();
        if n == 0 || self.rendered.len() < n {
            return None;
        }
        let last = if played.iter().all(|&s| s == played[0]) { 0 } else { self.rendered.len() - n };
        let front = |i: usize| -> [i16; 2] {
            let s = self.rendered[i];
            [s[0], s[1]]
        };
        // A few samples across the buffer first, then all of them.
        let probes = [0, n / 3, n / 2, 2 * n / 3, n - 1];
        (0..=last)
            .find(|&at| probes.iter().all(|&k| front(at + k) == played[k]) && (0..n).all(|k| front(at + k) == played[k]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rendered samples numbered from `from`: front `[i, -i]`, back `[i + 1000, i + 2000]`.
    fn rendered(from: i16, n: i16) -> Vec<RearSample> {
        (from..from + n).map(|i| [i, -i, i + 1000, i + 2000]).collect()
    }

    fn played(from: i16, n: i16) -> Vec<[i16; 2]> {
        (from..from + n).map(|i| [i, -i]).collect()
    }

    fn back(from: i16, n: i16) -> Vec<[i16; 2]> {
        (from..from + n).map(|i| [i + 1000, i + 2000]).collect()
    }

    #[test]
    fn each_buffer_gets_the_back_channels_rendered_with_it() {
        let mut rear = RearMatch::default();
        rear.add(rendered(0, 300));
        assert_eq!(rear.take(&played(0, 100)), back(0, 100));
        assert_eq!(rear.take(&played(100, 100)), back(100, 100));
        rear.add(rendered(300, 100));
        assert_eq!(rear.take(&played(200, 150)), back(200, 150));
        assert_eq!((rear.found, rear.missed, rear.skipped), (3, 0, 0));
    }

    #[test]
    fn a_buffer_left_out_is_let_go() {
        let mut rear = RearMatch::default();
        rear.add(rendered(0, 300));
        // The game played the second buffer and never the first.
        assert_eq!(rear.take(&played(100, 100)), back(100, 100));
        assert_eq!(rear.skipped, 100);
        assert_eq!(rear.take(&played(200, 100)), back(200, 100));
    }

    #[test]
    fn a_buffer_found_nowhere_is_silent_behind_and_takes_nothing() {
        let mut rear = RearMatch::default();
        rear.add(rendered(1, 200));
        // Silence the game made itself, before the program's first buffer.
        assert_eq!(rear.take(&vec![[0; 2]; 100]), vec![[0; 2]; 100]);
        assert_eq!(rear.take(&played(1, 100)), back(1, 100));
        // A buffer changed on the way.
        let mut changed = played(101, 100);
        changed[50][0] += 1;
        assert_eq!(rear.take(&changed), vec![[0; 2]; 100]);
        assert_eq!((rear.found, rear.missed, rear.skipped), (1, 2, 0));
    }

    #[test]
    fn silence_in_front_still_carries_what_is_behind() {
        // A sound straight behind: nothing in front, the back channels busy.
        let mut rear = RearMatch::default();
        let behind: Vec<RearSample> = (0..200).map(|i| [0, 0, i, -i]).collect();
        rear.add(behind.clone());
        let got = rear.take(&vec![[0; 2]; 100]);
        assert_eq!(got, behind[..100].iter().map(|s| [s[2], s[3]]).collect::<Vec<_>>());
        let got = rear.take(&vec![[0; 2]; 100]);
        assert_eq!(got, behind[100..].iter().map(|s| [s[2], s[3]]).collect::<Vec<_>>());
    }

    #[test]
    fn silence_the_game_made_takes_nothing_from_a_sound_behind_further_on() {
        // Rendered: a buffer with something in front, then a sound straight behind.
        let mut rear = RearMatch::default();
        rear.add(rendered(1, 100));
        let behind: Vec<RearSample> = (0..100).map(|i| [0, 0, i, -i]).collect();
        rear.add(behind.clone());
        // The game plays silence of its own first: found nowhere, nothing taken.
        assert_eq!(rear.take(&vec![[0; 2]; 100]), vec![[0; 2]; 100]);
        assert_eq!(rear.rendered.len(), 200);
        // Then the two rendered buffers, each with its own back channels.
        assert_eq!(rear.take(&played(1, 100)), back(1, 100));
        assert_eq!(rear.take(&vec![[0; 2]; 100]), behind.iter().map(|s| [s[2], s[3]]).collect::<Vec<_>>());
        assert_eq!((rear.found, rear.missed, rear.skipped), (2, 1, 0));
    }

    #[test]
    fn at_most_a_second_waits() {
        let mut rear = RearMatch::default();
        for i in 0..40 {
            rear.add((0..1000).map(|k| [i, k as i16, 0, 0]));
        }
        assert_eq!(rear.rendered.len(), KEPT);
        assert_eq!(rear.skipped, 8000);
    }
}
