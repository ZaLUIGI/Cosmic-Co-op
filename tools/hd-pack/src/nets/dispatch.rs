//! Keeps one dispatch of the card short. Programs that draw on the same card (the launcher's
//! window, the desktop, a game) get their turn between dispatches and not in them: a
//! convolution over a whole tile of the larger networks is a single dispatch of 20 to 50
//! milliseconds, and a window that wants a frame in that time waits for all of it. Cutting
//! the layers into pieces that each take a few milliseconds leaves the card's work and its
//! numbers as they were (each output texel and each token is its own sum, and the pieces
//! take the very rows the whole would: drawn on a test picture, all three networks give the
//! same values to the bit, in full and in half precision; PLAN.md, "HD texture pack") and
//! makes the networks a little quicker besides, as the card's large dispatches ran below its
//! speed.

use std::ops::Range;
use std::sync::OnceLock;

/// The multiply-adds one dispatch may hold: about 5 milliseconds in the slowest layers of the
/// networks on a Radeon RX 7900 XT (a few hundred billion a second there), and a half of that
/// where the card is quicker.
pub const DISPATCH_MACS: usize = 1_700_000_000;

/// `SB4_HD_DISPATCH_MACS` sets another limit (0 leaves the layers whole), for trying cards out.
fn limit() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| std::env::var("SB4_HD_DISPATCH_MACS").ok().and_then(|v| v.parse().ok()).unwrap_or(DISPATCH_MACS))
}

/// The pieces a layer of `macs` multiply-adds over `len` rows is cut into: ranges of rows that
/// cover `0..len`, each of about [`DISPATCH_MACS`], and one where it need not be cut.
pub fn rows(macs: usize, len: usize) -> impl ExactSizeIterator<Item = Range<usize>> {
    spans(macs, len, limit())
}

// Bound rows per dispatch, rather than rounding the number of pieces and
// then rounding up the size of each one. The latter can exceed the budget
// by almost a row. A single indivisible row is the only exception.
fn spans(macs: usize, len: usize, limit: usize) -> impl ExactSizeIterator<Item = Range<usize>> {
    let step = if limit == 0 || macs <= limit || len <= 1 {
        len.max(1)
    } else {
        (limit / macs.div_ceil(len)).max(1)
    };
    (0..len.max(1)).step_by(step).map(move |from| from..from.saturating_add(step).min(len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_layers_stay_whole_and_large_ones_are_cut_into_even_pieces_that_cover_every_row() {
        assert!(spans(1_000, 160, 1_700).eq(std::iter::once(0..160)));
        assert_eq!(spans(7_460_000_000, 160, DISPATCH_MACS).len(), 5);
        for (macs, len) in [(7_460_000_000usize, 160usize), (47_000_000_000, 321), (1_700_000_001, 7), (10_000_000_000, 3)] {
            let pieces: Vec<_> = spans(macs, len, DISPATCH_MACS).collect();
            assert_eq!(pieces.first().map(|p| p.start), Some(0));
            assert_eq!(pieces.last().map(|p| p.end), Some(len));
            assert!(pieces.windows(2).all(|w| w[0].end == w[1].start), "{pieces:?}");
            assert!(pieces.iter().all(|p| !p.is_empty()), "{pieces:?}");
        }
        // Never more pieces than rows, and none cut where the limit is 0.
        assert_eq!(spans(10_000_000_000, 3, DISPATCH_MACS).len(), 3);
        assert!(spans(10_000_000_000, 160, 0).eq(std::iter::once(0..160)));
    }

    #[test]
    fn odd_heights_never_round_the_dispatch_above_its_budget() {
        // Five 40-MAC rows did not fit in two 100-MAC dispatches.
        assert!(spans(200, 5, 100).eq([0..2, 2..4, 4..5]));
        for len in 1..=128 {
            for per in [1, 7, 20, 33, 50, 101] {
                let mut end = 0;
                for block in spans(len * per, len, 100) {
                    assert_eq!(block.start, end);
                    assert!(block.len() == 1 || block.len() * per <= 100);
                    end = block.end;
                }
                assert_eq!(end, len);
            }
        }
    }
}
