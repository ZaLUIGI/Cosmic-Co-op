//! What the game's own code reads of the picture while it is being drawn (`GXPeekARGB` and
//! `GXPeekZ`: the framebuffer, read as if it were memory).
//!
//! Three things in the game read it, each from a callback the console runs when the graphics
//! processor has drawn as far as a token the game put among the commands: how much of the sun
//! (or another bright thing) is hidden behind what stands in front of it, by the alpha of 17
//! points on it; and how far away what lies under the star pointer is, by the depth there.
//!
//! The picture here is drawn by the renderer, a game frame or so later, so the game cannot have
//! the answer when it asks without waiting. What it asks goes along with the frame ([`Peek`]),
//! with its place among the commands; the renderer reads those pixels as it draws the frame the
//! first time, and hands them back ([`Answers`]) once the graphics card has drawn it. The game is
//! given what was last handed back for the same question: two or three frames old.

use std::sync::Mutex;

/// One pixel of the framebuffer asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peek {
    /// How many of the frame's commands come before it.
    pub at: u32,
    /// Framebuffer pixel (640 by 528 at most).
    pub x: u16,
    pub y: u16,
    /// The depth, rather than the colour.
    pub depth: bool,
    /// The framebuffer keeps alpha (pixel format RGBA6_Z24); without it alpha reads as 255.
    pub alpha: bool,
}

/// Depth where nothing is known to be: the far plane.
pub const FAR: u32 = 0x00FF_FFFF;
/// Colour where nothing is known to be: black, opaque.
pub const BLACK: u32 = 0xFF00_0000;

/// Answers older than this many frames are no answers: what was asked then is something else.
const STALE_FRAMES: u64 = 30;

/// The pixels handed back by the renderer: colours as `0xAARRGGBB`, depths in 24 bits.
#[derive(Debug, Default)]
pub struct Answers {
    /// The last of each kind (colour, depth) and the frame they were asked in.
    last: Mutex<[(u64, Vec<(Peek, u32)>); 2]>,
}

impl Answers {
    /// What frame `frame` asked for, answered. Frames may come out of order: an older one than
    /// was answered last is passed over.
    pub fn give(&self, frame: u64, answers: &[(Peek, u32)]) {
        let mut last = self.last.lock().unwrap();
        for depth in [false, true] {
            let (number, kept) = &mut last[usize::from(depth)];
            if *number > frame || !answers.iter().any(|(peek, _)| peek.depth == depth) {
                continue;
            }
            *number = frame;
            kept.clear();
            kept.extend(answers.iter().filter(|(peek, _)| peek.depth == depth));
        }
    }

    /// The answer to `peek`, the `nth` of its kind in frame `frame`, as it last was: that of the
    /// `nth` then. Where fewer were asked then, that of the nearest pixel.
    pub fn find(&self, frame: u64, nth: usize, peek: &Peek) -> u32 {
        let last = self.last.lock().unwrap();
        let (number, kept) = &last[usize::from(peek.depth)];
        let nothing = if peek.depth { FAR } else { BLACK };
        if frame.saturating_sub(*number) > STALE_FRAMES {
            return nothing;
        }
        let away = |p: &Peek| {
            let (dx, dy) = (i64::from(p.x) - i64::from(peek.x), i64::from(p.y) - i64::from(peek.y));
            dx * dx + dy * dy
        };
        kept.get(nth).or_else(|| kept.iter().min_by_key(|(p, _)| away(p))).map_or(nothing, |&(_, value)| value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: u16, depth: bool) -> Peek {
        Peek { at: 0, x, y: 10, depth, alpha: true }
    }

    #[test]
    fn an_answer_is_that_of_the_same_question_a_little_while_ago() {
        let answers = Answers::default();
        assert_eq!(answers.find(1, 0, &at(5, true)), FAR);
        assert_eq!(answers.find(1, 0, &at(5, false)), BLACK);
        answers.give(3, &[(at(5, false), 1), (at(9, false), 2), (at(5, true), 3)]);
        // The thing has moved on a little: still the first and the second of its points.
        assert_eq!(answers.find(5, 0, &at(8, false)), 1);
        assert_eq!(answers.find(5, 1, &at(12, false)), 2);
        assert_eq!(answers.find(5, 0, &at(50, true)), 3);
        // More are asked for than then: the nearest.
        assert_eq!(answers.find(5, 2, &at(6, false)), 1);
        // A frame that asked for no colour leaves the colours; an older one changes nothing.
        answers.give(6, &[(at(5, true), 4)]);
        answers.give(2, &[(at(5, true), 9), (at(5, false), 9)]);
        assert_eq!(answers.find(7, 0, &at(5, false)), 1);
        assert_eq!(answers.find(7, 0, &at(5, true)), 4);
        // Long after, what was seen then says nothing.
        assert_eq!(answers.find(3 + STALE_FRAMES + 1, 0, &at(5, false)), BLACK);
    }
}
