//! VR's full dive with a second player at the window: the window shows the game's own camera
//! while the game's is at Mario's eyes (see `full_dive`), so what the game works out for the
//! second player's pointer (what it points at, where it throws star bits from and to) is worked
//! out with the window's camera in its place, put back right after. How far off the pointer
//! points is found with the game's own collision: the game reads it from the depth of its
//! picture, which is the first player's view. Function names and addresses are the public
//! decompilation's (Garigari, `config/SB4E01/symbols.txt`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_runtime::{Cpu, ps::Ps};

use crate::warp::call;

unsafe extern "Rust" {
    /// `StarPointerController::movement(this, projection, viewport)`.
    safe fn orig_fn_80499bb0(c: &mut Cpu);
    /// `isStarPointerPointingCore(info, actor, port, ...)`, under every test of an actor.
    safe fn orig_fn_8005bd60(c: &mut Cpu);
    /// `MR::isStarPointerPointing(place, radius, port, bool)`.
    safe fn orig_fn_8005d020(c: &mut Cpu);
    /// `StarPieceShooter::control(this)`.
    safe fn orig_fn_80316a40(c: &mut Cpu);
    /// `CameraContext::updateProjectionMtx(this)`: the game's own.
    safe fn orig_fn_801118a0(c: &mut Cpu);
    /// `StarPointerTransformHolder::movement(this)`: its scale, from its field of view.
    safe fn fn_8049a800(c: &mut Cpu);
    /// `StarPointerFunction::getStarPointerDirector()`.
    safe fn fn_8049af10(c: &mut Cpu);
    /// `MR::calcWorldPositionFromScreen(out, screen, f1)`: the place that far into the screen.
    safe fn fn_8001c8b0(c: &mut Cpu);
    /// `MR::getFirstPolyOnLineToMap(out, triangle, from, along)`.
    safe fn fn_80037e30(c: &mut Cpu);
}

/// The window's camera: its view and the inverse (3×4 by rows), and its field of view up and
/// down, in degrees.
#[derive(Clone, Copy)]
pub(crate) struct Camera {
    pub view: [f32; 12],
    pub inverse: [f32; 12],
    pub fovy: f32,
}

static WINDOW: Mutex<Option<Camera>> = Mutex::new(None);
/// The window's camera is in the game's place now.
static LENT: AtomicBool = AtomicBool::new(false);

/// The second player's port.
const SECOND: u32 = 1;
/// The camera context's view, its inverse, its projection (4×4) and its field of view.
const VIEW: u32 = 0x14;
const INVERSE_VIEW: u32 = 0x44;
const PROJECTION: u32 = 0x74;
const FOVY: u32 = 0xC0;
const CONTEXT_WORDS: u32 = (FOVY + 4 - VIEW) / 4;
/// The pointers' own copy of the camera (the director's +0xC): view, projection, field of view
/// and the scale worked out from it.
const DIRECTOR_CAMERA: u32 = 0xC;
const HOLDER_PROJECTION: u32 = 0x30;
const HOLDER_FOVY: u32 = 0x70;
const HOLDER_WORDS: u32 = 0x78 / 4;
/// A pointer's port, where it is on the screen, how far off what it points at is (kept twice),
/// and where that is in the world.
const PORT: u32 = 0x08;
const ON_SCREEN: u32 = 0x20;
const DISTANCES: [u32; 2] = [0x1C, 0x30];
const POINTED: u32 = 0x6C;
/// A star bit shooter's port.
const SHOOTER_PORT: u32 = 0xA4;
/// How far the world is looked for along the pointer's ray, in the game's units.
const REACH: f32 = 20_000.0;

/// The window's camera from now on (`None`: the window shows the game's camera as it is).
pub(crate) fn set_window_camera(camera: Option<Camera>) {
    *WINDOW.lock().unwrap() = camera;
}

/// Runs `f` with the window's camera as the game's, if the window has one of its own.
fn with_window_camera(c: &mut Cpu, f: impl FnOnce(&mut Cpu)) {
    let camera = *WINDOW.lock().unwrap();
    let Some(camera) = camera.filter(|_| !LENT.load(Ordering::Relaxed)) else { return f(c) };
    let args: [u32; 8] = std::array::from_fn(|k| c.r[3 + k]);
    let radius = c.f[1];
    let context = crate::vr_pointer::camera_context(c);
    let director = call(c, fn_8049af10, 0, 0);
    let holder = if crate::warp::points(director, DIRECTOR_CAMERA + 4) { c.mem.r32(director + DIRECTOR_CAMERA) } else { 0 };
    let Some(context) = context.filter(|_| crate::warp::points(holder, 4 * HOLDER_WORDS)) else {
        c.r[3..11].copy_from_slice(&args);
        c.f[1] = radius;
        return f(c);
    };
    let read = |c: &Cpu, at: u32, words: u32| -> Vec<u32> { (0..words).map(|k| c.mem.r32(at + 4 * k)).collect() };
    let write = |c: &Cpu, at: u32, words: &[u32]| words.iter().zip(0u32..).for_each(|(w, k)| c.mem.w32(at + 4 * k, *w));
    let kept = (read(c, context + VIEW, CONTEXT_WORDS), read(c, holder, HOLDER_WORDS));
    for k in 0..12u32 {
        c.mem.wf32(context + VIEW + 4 * k, camera.view[k as usize]);
        c.mem.wf32(context + INVERSE_VIEW + 4 * k, camera.inverse[k as usize]);
        c.mem.wf32(holder + 4 * k, camera.view[k as usize]);
    }
    c.mem.wf32(context + FOVY, camera.fovy);
    call(c, orig_fn_801118a0, context, 0);
    let projection = read(c, context + PROJECTION, 16);
    write(c, holder + HOLDER_PROJECTION, &projection);
    c.mem.wf32(holder + HOLDER_FOVY, camera.fovy);
    call(c, fn_8049a800, holder, 0);
    c.r[3..11].copy_from_slice(&args);
    c.f[1] = radius;
    LENT.store(true, Ordering::Relaxed);
    f(c);
    LENT.store(false, Ordering::Relaxed);
    write(c, context + VIEW, &kept.0);
    write(c, holder, &kept.1);
}

/// `StarPointerController::movement`: the second player's with the window's camera, and what it
/// points at found along its ray.
#[unsafe(no_mangle)]
pub fn hle_pointer_movement(c: &mut Cpu) {
    let pointer = c.r[3];
    if c.mem.r32(pointer + PORT) != SECOND || WINDOW.lock().unwrap().is_none() {
        return orig_fn_80499bb0(c);
    }
    with_window_camera(c, |c| {
        orig_fn_80499bb0(c);
        point(c, pointer);
    });
}

/// Puts where `pointer` points in the world, and how far off, from the camera in place now.
fn point(c: &mut Cpu, pointer: u32) {
    let Some(Camera { view, inverse, .. }) = *WINDOW.lock().unwrap() else { return };
    if !crate::warp::mario_is_there(c) {
        return;
    }
    let from = [inverse[3], inverse[7], inverse[11]];
    let stack = c.r[1];
    c.r[1] -= 128;
    let (out, at, along) = (c.r[1] + 32, c.r[1] + 48, c.r[1] + 64);
    let read3 = |c: &Cpu, p: u32| [0u32, 4, 8].map(|k| c.mem.rf32(p + k));
    c.f[1] = Ps::s(1000.0);
    call(c, fn_8001c8b0, out, pointer + ON_SCREEN);
    let ahead = read3(c, out);
    let way = [0, 1, 2].map(|k| ahead[k] - from[k]);
    let length = way.iter().map(|v| v * v).sum::<f32>().sqrt();
    if length.is_finite() && length > 1e-3 {
        let way = way.map(|v| v / length * REACH);
        for k in 0..3u32 {
            c.mem.wf32(at + 4 * k, from[k as usize]);
            c.mem.wf32(along + 4 * k, way[k as usize]);
        }
        (c.r[5], c.r[6]) = (at, along);
        // (No triangle asked for, as the star bit shooter does.)
        let hit = call(c, fn_80037e30, out, 0) & 0xFF != 0;
        let place = if hit { read3(c, out) } else { [0, 1, 2].map(|k| from[k] + way[k]) };
        for k in 0..3u32 {
            c.mem.wf32(pointer + POINTED + 4 * k, place[k as usize]);
        }
        let off = (view[8] * place[0] + view[9] * place[1] + view[10] * place[2] + view[11]).abs();
        for distance in DISTANCES {
            c.mem.wf32(pointer + distance, off);
        }
    }
    c.r[1] = stack;
}

/// `isStarPointerPointingCore`: the second player's with the window's camera.
#[unsafe(no_mangle)]
pub fn hle_pointing_core(c: &mut Cpu) {
    if c.r[5] == SECOND { with_window_camera(c, orig_fn_8005bd60) } else { orig_fn_8005bd60(c) }
}

/// `MR::isStarPointerPointing`: the second player's with the window's camera.
#[unsafe(no_mangle)]
pub fn hle_pointing_place(c: &mut Cpu) {
    if c.r[4] == SECOND { with_window_camera(c, orig_fn_8005d020) } else { orig_fn_8005d020(c) }
}

/// `StarPieceShooter::control`: the second player's star bits thrown with the window's camera.
#[unsafe(no_mangle)]
pub fn hle_shooter(c: &mut Cpu) {
    if c.mem.r32(c.r[3] + SHOOTER_PORT) == SECOND { with_window_camera(c, orig_fn_80316a40) } else { orig_fn_80316a40(c) }
}

/// The lights that go with the camera: the game gives a light's place in the camera's space, so
/// in the window, seen from another camera than the game's, these are worked out from that one
/// (the renderer's `EYE_OWN`): its light at the camera itself above all, the glow round what it
/// lights, which from inside Mario's head lit all of him. Each is marked in the first word of
/// its registers, which the console does not use and the game leaves 0.
mod lights {
    use super::*;

    unsafe extern "Rust" {
        /// `loadLightInfoDiffuse(info, id)`: one of a character's two lights.
        safe fn orig_fn_8025b190(c: &mut Cpu);
        /// `LightFunction::loadActorLightInfo(info)`: both, and the one at the camera.
        safe fn orig_fn_8025b230(c: &mut Cpu);
    }

    /// Whether a light goes with the camera (`LightInfo` +0x10).
    const FOLLOWS: u32 = 0x10;
    /// The light at the camera, as `GXLightID` has it.
    const AT_CAMERA: u32 = 4;
    /// The GX command that loads XF registers, the pipe it is written to, and the first light's
    /// registers, 16 to a light.
    const LOAD_XF: u8 = 0x10;
    const PIPE: u32 = 0xCC00_8000;
    const LIGHTS: u32 = 0x600;

    fn mark(c: &Cpu, id: u32) {
        if sb4_input::vr_third_person() && id.is_power_of_two() && id < 0x100 {
            c.mem.w8(PIPE, LOAD_XF);
            c.mem.w32(PIPE, LIGHTS + 16 * id.trailing_zeros());
            c.mem.w32(PIPE, 1);
        }
    }

    #[unsafe(no_mangle)]
    pub fn hle_character_light(c: &mut Cpu) {
        let (follows, id) = (c.mem.r8(c.r[3] + FOLLOWS) != 0, c.r[4]);
        orig_fn_8025b190(c);
        if follows {
            mark(c, id);
        }
    }

    #[unsafe(no_mangle)]
    pub fn hle_character_lights(c: &mut Cpu) {
        orig_fn_8025b230(c);
        mark(c, AT_CAMERA);
    }
}
