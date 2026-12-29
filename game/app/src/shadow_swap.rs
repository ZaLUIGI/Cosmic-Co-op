//! Path tracing: Mario's shadow while he is in the air. On the ground his shadow is the one the
//! light traced casts, from where the light is; as he leaves it, that fades out and the game's own
//! drop shadow fades in, the picture of him laid straight down under him along his gravity, which
//! shows where he will land; as he lands again, it goes back. (An idea of Infinity Nikki's, as Simon
//! Schreibt's article on its shadows has it: done quickly, the change is not seen, and the jump is
//! easier to judge.)
//!
//! The game says whether he stands on something (`MR::isOnGroundPlayer`, read once a frame, as the
//! frame is drawn). How far the change has gone rides in a mark on his draws and on the draw that
//! makes the picture of his shadow (BP register 0x6E, which Flipper does not have, as
//! `vr_pointer`'s marks do), so it is where the frame is, in recordings and replays too; the
//! renderer fades by it (see `PLAYER_MARK` in `renderer.rs`). With the light not traced nothing is
//! marked: the game draws its own shadows then, as ever.

use crate::warp::call;
use sb4_runtime::Cpu;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

unsafe extern "Rust" {
    /// `MR::isOnGroundPlayer()`: Mario stands on something (whatever carries him, where he rides).
    safe fn fn_8004efa0(c: &mut Cpu);
    /// `MR::isPlayerSwimming()`.
    safe fn fn_800503e0(c: &mut Cpu);
    /// `MR::isDemoActive()`: a scene the game plays out.
    safe fn fn_80020b80(c: &mut Cpu);
}

/// The BP register the marks are in, and what they say: one of Mario's own models, and the draw that
/// makes the picture of his shadow (the circle round its edge: see `widescreen::hle_shadow_edge`);
/// above them, from bit 2, how far his shadow has gone over to the game's (0 to [`FULL`]).
pub(crate) const PLAYER_MARK: u32 = 0x6E;
const MARIO: u32 = 1;
const SHADOW_PICTURE: u32 = 2;
const AIR_SHIFT: u32 = 2;
const FULL: u32 = 63;

/// The light is traced and the setting is on (`path_tracing_jump_shadow`), and the development aid
/// `SB4_PT_JUMP_SHADOW=0` does not keep this off.
static ON: AtomicBool = AtomicBool::new(false);
/// Whether this frame of the main loop has been seen drawing (and how far the change has gone,
/// worked out then), and the change's state.
static SEEN: AtomicBool = AtomicBool::new(false);
static AIR: AtomicU32 = AtomicU32::new(0);
static FADE: Mutex<AirFade> = Mutex::new(AirFade::new());

/// With the light traced and the setting on, or not.
pub(crate) fn set_on(on: bool) {
    static AID: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let allowed = *AID.get_or_init(|| std::env::var_os("SB4_PT_JUMP_SHADOW").is_none_or(|v| v != "0"));
    ON.store(on && allowed, Ordering::Relaxed);
}

/// Whether the light is traced (and Mario's draws are to be marked).
pub(crate) fn tracing() -> bool {
    ON.load(Ordering::Relaxed)
}

/// A frame of the main loop begins.
pub(crate) fn frame_starts() {
    SEEN.store(false, Ordering::Relaxed);
}

/// And ends: where nothing of Mario's was drawn in it, there is no shadow of his to change over,
/// and the next he has starts as the light traced casts it.
pub(crate) fn frame_ends() {
    if !SEEN.load(Ordering::Relaxed) {
        *FADE.lock().unwrap() = AirFade::new();
        AIR.store(0, Ordering::Relaxed);
    }
}

/// How far the change has gone in this frame (0 to [`FULL`]), worked out the first time it is
/// asked for as the frame is drawn. None with the light not traced.
fn air(c: &mut Cpu) -> Option<u32> {
    if !ON.load(Ordering::Relaxed) {
        return None;
    }
    if !SEEN.swap(true, Ordering::Relaxed) {
        let grounded = grounded(c);
        let k = FADE.lock().unwrap().step(grounded);
        AIR.store((k * FULL as f32).round() as u32, Ordering::Relaxed);
    }
    Some(AIR.load(Ordering::Relaxed))
}

/// Whether Mario stands on something; None where there is no Mario to change the shadow of, or
/// while a scene is played out, or in VR's full dive (where his body is the player's own).
/// Swimming, he is taken to stand: the game lays no picture of him on water.
fn grounded(c: &mut Cpu) -> Option<bool> {
    if sb4_input::vr_view() == sb4_input::VR_FULL_DIVE || !crate::warp::mario_is_there(c) || call(c, fn_80020b80, 0, 0) & 0xFF != 0 {
        return None;
    }
    if call(c, fn_800503e0, 0, 0) & 0xFF != 0 {
        return Some(true);
    }
    Some(call(c, fn_8004efa0, 0, 0) & 0xFF != 0)
}

/// Marks what is drawn from now on as one of Mario's own models (`mario`), or as nothing.
/// Returns whether it marked anything (to be unmarked after).
pub(crate) fn mark_mario(c: &mut Cpu, mario: bool) -> bool {
    let saved = (c.r[3], c.r[4]);
    let air = air(c);
    (c.r[3], c.r[4]) = saved;
    match air {
        Some(air) if mario => {
            crate::vr_pointer::mark_in(c, PLAYER_MARK, MARIO | air << AIR_SHIFT);
            true
        }
        _ => false,
    }
}

/// Marks what is drawn from now on as the picture of Mario's shadow. Returns whether it marked
/// anything. (The registers the game's arguments were in are used.)
pub(crate) fn mark_shadow_picture(c: &mut Cpu) -> bool {
    match air(c) {
        Some(air) => {
            crate::vr_pointer::mark_in(c, PLAYER_MARK, SHADOW_PICTURE | air << AIR_SHIFT);
            true
        }
        None => false,
    }
}

/// The marks end.
pub(crate) fn unmark(c: &Cpu) {
    crate::vr_pointer::mark_in(c, PLAYER_MARK, 0);
}

/// Game frames off the ground before the change begins (a stair's step, a seam in a slope, Rock
/// Mario's bounces are less), and those it takes each way: over to the game's shadow quickly as
/// he leaves the ground, back a little slower as he lands, so that the two never both fall short
/// at once.
const TAKE_OFF: u8 = 2;
const OVER: f32 = 5.0;
const BACK: f32 = 8.0;

/// How far Mario's shadow has gone over from the light traced to the game's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AirFade {
    air: f32,
    off_ground: u8,
}

impl AirFade {
    pub(crate) const fn new() -> AirFade {
        AirFade { air: 0.0, off_ground: 0 }
    }

    /// One game frame on (`grounded`: see [`grounded`]): how far the change has gone, 0 to 1,
    /// eased in and out.
    pub(crate) fn step(&mut self, grounded: Option<bool>) -> f32 {
        match grounded {
            None => *self = AirFade::new(),
            Some(true) => {
                self.off_ground = 0;
                self.air = (self.air - 1.0 / BACK).max(0.0);
            }
            Some(false) => {
                self.off_ground = self.off_ground.saturating_add(1);
                if self.off_ground >= TAKE_OFF {
                    self.air = (self.air + 1.0 / OVER).min(1.0);
                }
            }
        }
        let s = self.air;
        s * s * (3.0 - 2.0 * s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(fade: &mut AirFade, frames: &[Option<bool>]) -> Vec<f32> {
        frames.iter().map(|&g| fade.step(g)).collect()
    }

    #[test]
    fn a_jump_goes_over_and_back() {
        let mut fade = AirFade::new();
        // (Standing: nothing.)
        assert!(run(&mut fade, &[Some(true); 10]).iter().all(|&k| k == 0.0));
        // The first frame off the ground changes nothing; the change is whole after five more.
        let up = run(&mut fade, &[Some(false); 8]);
        assert_eq!(up[0], 0.0);
        assert!(up[1] > 0.0 && up[1] < 0.2, "{up:?}");
        assert!(up[1..6].windows(2).all(|w| w[1] > w[0]), "{up:?}");
        assert_eq!(up[5], 1.0);
        assert_eq!(up[7], 1.0);
        // Landing turns back at once, over eight frames.
        let down = run(&mut fade, &[Some(true); 9]);
        assert!(down[0] < 1.0 && down[0] > 0.9, "{down:?}");
        assert!(down.windows(2).take(7).all(|w| w[1] < w[0]), "{down:?}");
        assert_eq!(down[7], 0.0);
    }

    #[test]
    fn a_frame_off_the_ground_changes_nothing() {
        let mut fade = AirFade::new();
        let ks = run(&mut fade, &[Some(true), Some(false), Some(true), Some(false), Some(true), Some(false), Some(true)]);
        assert!(ks.iter().all(|&k| k == 0.0), "{ks:?}");
    }

    #[test]
    fn no_mario_starts_over() {
        let mut fade = AirFade::new();
        run(&mut fade, &[Some(false); 10]);
        assert_eq!(fade.step(None), 0.0);
        assert_eq!(fade, AirFade::new());
    }

    #[test]
    fn it_stays_between_nothing_and_all() {
        let mut fade = AirFade::new();
        let pattern = [Some(false), Some(false), Some(false), Some(true), None, Some(false)];
        for i in 0..500 {
            let k = fade.step(pattern[i * 7 % pattern.len()]);
            assert!((0.0..=1.0).contains(&k));
        }
    }
}
