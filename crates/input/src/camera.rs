//! The free camera's share of the input: whether it takes turns now, what the mouse's middle
//! button has turned it by, and the D-Pad presses the right stick makes. The window and the game
//! meet here.

use crate::button;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// How far one pixel of the mouse turns the camera, in radians.
const RADIANS_PER_PIXEL: f32 = 0.0045;
/// A press that moved no more than this many pixels is a tap of the middle button's own binding.
const TAP_PIXELS: f32 = 4.0;
/// How far the right stick is pushed before it presses the D-Pad.
const STICK_PRESSES: f32 = 0.5;

static LIVE: AtomicBool = AtomicBool::new(false);
static HELD: AtomicBool = AtomicBool::new(false);
static TURN: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
static MOVED: AtomicU32 = AtomicU32::new(0);

fn add(slot: &AtomicU32, by: f32) {
    let _ = slot.try_update(Ordering::Relaxed, Ordering::Relaxed, |bits| Some((f32::from_bits(bits) + by).to_bits()));
}

/// The game says whether the free camera takes turns now. When it stops, a drag ends.
pub fn live(on: bool) {
    LIVE.store(on, Ordering::Relaxed);
    if !on {
        HELD.store(false, Ordering::Relaxed);
    }
}

pub fn is_live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// Whether the middle button is turning the camera.
pub fn dragging() -> bool {
    HELD.load(Ordering::Relaxed)
}

/// The middle button went down: the mouse turns the camera until [`end`].
pub(crate) fn begin() {
    MOVED.store(0, Ordering::Relaxed);
    HELD.store(true, Ordering::Relaxed);
}

/// The drag ends; true if it hardly moved, which makes it a tap.
pub(crate) fn end() -> bool {
    HELD.store(false, Ordering::Relaxed);
    f32::from_bits(MOVED.load(Ordering::Relaxed)) <= TAP_PIXELS
}

/// The mouse moved by `pixels` (x right, y down); counts while the middle button turns the camera.
pub fn drag(pixels: [f32; 2]) {
    if !dragging() {
        return;
    }
    add(&MOVED, pixels[0].abs() + pixels[1].abs());
    add(&TURN[0], pixels[0] * RADIANS_PER_PIXEL);
    // Moving the mouse up looks up.
    add(&TURN[1], -pixels[1] * RADIANS_PER_PIXEL);
}

/// What the mouse has turned the camera by since the last call, in radians (x looks right, y looks up).
pub fn take_drag() -> [f32; 2] {
    [0, 1].map(|i| f32::from_bits(TURN[i].swap(0, Ordering::Relaxed)))
}

/// The D-Pad presses a push of the right stick makes (x right, y up).
pub fn stick_buttons(stick: [f32; 2]) -> u32 {
    let past = |v: f32, bit: u32| if v >= STICK_PRESSES { bit } else { 0 };
    past(-stick[0], button::LEFT) | past(stick[0], button::RIGHT) | past(-stick[1], button::DOWN) | past(stick[1], button::UP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_right_stick_presses_the_d_pad_past_half_way() {
        assert_eq!(stick_buttons([0.4, -0.4]), 0);
        assert_eq!(stick_buttons([-0.6, 0.0]), button::LEFT);
        assert_eq!(stick_buttons([0.6, 0.6]), button::RIGHT | button::UP);
        assert_eq!(stick_buttons([0.0, -1.0]), button::DOWN);
    }
}
