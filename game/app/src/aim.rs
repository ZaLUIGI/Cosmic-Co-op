//! Pointer aim assist, from the game's side: the targets the pointer can be on grow, and where each one is on screen
//! goes to the gamepad's pointer, which drifts toward the nearest.

use sb4_code::at;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use sb4_input::aim;
use sb4_runtime::{Cpu, ps::rs};
use sb4_settings::AimAssist;

unsafe extern "Rust" {
    safe fn orig_fn_8049f3d0(c: &mut Cpu);
    safe fn orig_fn_8049f780(c: &mut Cpu);
    /// `MR::getScreenWidth()`.
    safe fn fn_80058560(c: &mut Cpu);
    /// `MR::getScreenHeight()`.
    safe fn fn_8001c5f0(c: &mut Cpu);
}

/// Where `StarPointerTarget::isPointing` asks for a target's place on screen.
const IS_POINTING_ASKS: u32 = at(0x8049_f3d0) + 0xac;
/// How much a target's reach, in screen pixels, grows.
const LIGHT_GROWTH: f32 = 20.0;
const STRONG_GROWTH: f32 = 40.0;
/// More than this many targets in a frame are not for the pointer to find.
const MOST_TARGETS: usize = 256;

/// The frame whose targets are being gathered.
static GATHERING: AtomicU64 = AtomicU64::new(0);
static GATHERED: Mutex<Vec<[f32; 2]>> = Mutex::new(Vec::new());
/// The frame the screen's size was last asked, and what it was.
static SIZE_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
static SCREEN_WIDTH: AtomicU32 = AtomicU32::new(608);
static SCREEN_HEIGHT: AtomicU32 = AtomicU32::new(456);

/// On the first call of a frame: hands over what was gathered in the one before, even when that is nothing.
fn start_frame() {
    let frame = crate::warp::frame();
    if GATHERING.swap(frame, Ordering::Relaxed) == frame {
        return;
    }
    aim::level(crate::conveniences::choices().aim_assist);
    let done = std::mem::take(&mut *GATHERED.lock().unwrap());
    aim::targets(done);
}

/// The pointer reaches a bit further for a target it is near.
#[unsafe(no_mangle)]
pub fn hle_is_pointed_at(c: &mut Cpu) {
    start_frame();
    if aim::armed() {
        let growth = if crate::conveniences::choices().aim_assist == AimAssist::Strong { STRONG_GROWTH } else { LIGHT_GROWTH };
        c.f[2].0 = rs(f64::from(c.f[2].0 as f32 + growth));
    }
    orig_fn_8049f3d0(c);
}

/// A target's place on screen, when it is asked for to know if the pointer is on it, goes into this frame's list.
#[unsafe(no_mangle)]
pub fn hle_target_on_screen(c: &mut Cpu) {
    start_frame();
    let (link, place) = (c.lr, c.r[4]);
    let gathering = link == IS_POINTING_ASKS && aim::armed();
    orig_fn_8049f780(c);
    if gathering && c.r[3] & 0xff != 0 {
        let answer = c.r[3];
        refresh_screen_size(c);
        let (x, y) = (c.mem.rf32(place), c.mem.rf32(place + 4));
        let (half_width, half_height) = (SCREEN_WIDTH.load(Ordering::Relaxed) as f32 / 2.0, SCREEN_HEIGHT.load(Ordering::Relaxed) as f32 / 2.0);
        let mut list = GATHERED.lock().unwrap();
        if list.len() < MOST_TARGETS {
            list.push([x / half_width - 1.0, y / half_height - 1.0]);
        }
        c.r[3] = answer;
    }
    c.lr = link;
}

/// Asks the game how large the screen is, once a frame.
fn refresh_screen_size(c: &mut Cpu) {
    let frame = crate::warp::frame();
    if SIZE_FRAME.swap(frame, Ordering::Relaxed) == frame {
        return;
    }
    fn_80058560(c);
    let width = c.r[3];
    fn_8001c5f0(c);
    let height = c.r[3];
    if (1..4096).contains(&width) && (1..4096).contains(&height) {
        SCREEN_WIDTH.store(width, Ordering::Relaxed);
        SCREEN_HEIGHT.store(height, Ordering::Relaxed);
    }
}
