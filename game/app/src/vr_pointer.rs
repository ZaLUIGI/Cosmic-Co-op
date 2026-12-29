//! VR's views all round: pointing at the world. While the game's pointer aims at the world (its
//! pointer mode is play's own, or one of aiming at it: pull stars, star bits, launch stars), the
//! headset's right hand points in 3D, through the game's camera (see `sb4_render::vr`), and the
//! first player's cursor is drawn where it points in the world rather than on the interface's
//! panel, as are Yoshi's lock-on marks over what he will lick up; in menus the pointer works on
//! the panel as before. The renderer finds their draws by a mark: an unused BP register
//! ([`MARK_REGISTER`]) set around them in the game's graphics commands, to [`MARK_CURSOR`] or
//! [`MARK_IN_WORLD`], with how far ahead of the camera each is to be seen: the cursor where the
//! hand's ray meets the world (found with the game's own collision, [`see_aim`]), a lock-on mark
//! where its target is. Function names and addresses are the public decompilation's (Garigari,
//! `config/SB4E01/symbols.txt`).

use sb4_runtime::Cpu;

use crate::warp::call;

unsafe extern "Rust" {
    /// `StarPointerLayout::draw(this)`: one player's cursor; and `StarPointerFunction::getStarPointerDirector()`.
    safe fn orig_fn_8049de80(c: &mut Cpu);
    safe fn fn_8049af10(c: &mut Cpu);
    /// `LayoutActor::draw(this)`: any layout actor's, Yoshi's lock-on marks among them.
    safe fn orig_fn_8047a370(c: &mut Cpu);
    /// `MR::getSceneObjHolder()` and `SceneObjHolder::getObj(this, id)`.
    safe fn fn_8045a970(c: &mut Cpu);
    safe fn fn_80459a00(c: &mut Cpu);
    /// `MR::getFirstPolyOnLineToMap(out, triangle, from, along)`: where the line meets the map.
    safe fn fn_80037e30(c: &mut Cpu);
}

/// The camera context among the scene's objects, and where it keeps the view and its inverse
/// (3×4 by rows).
const CAMERA_CONTEXT: u32 = 24;
const VIEW: u32 = 0x14;
const INVERSE_VIEW: u32 = 0x44;
/// Where a lock-on mark keeps the place in the world it is over (`YoshiTargetMark::control`
/// puts it on the screen from there).
const MARK_PLACE: u32 = 0x2C;
/// How far along the hand's ray the map is looked for, in metres (as far as VR's own pointer
/// reaches when it finds nothing; in the game's units, as many as VR has to the metre now).
const AIM_REACH: f32 = 30.0;
/// How far ahead of the camera the hand's ray meets the world now, in the game's units (0: it
/// meets nothing).
static CURSOR_DEPTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The function table of Yoshi's lock-on mark (`YoshiTargetMark`).
const YOSHI_TARGET_MARK: u32 = sb4_code::at(0x806F_A128);

/// The scene's holder (r13 -25980) and from it the pointer's on/off controller (+0xC, +0xC), as
/// `MR::isStarPointerModeHomeButton` finds it; its modes each have a requester (+0x4C, a word
/// each) or a flag (+0xB0, a byte each). The lowest mode asked for rules.
const SCENE_HOLDER: u32 = 25980;
const MODE_REQUESTERS: u32 = 0x4C;
const MODE_FLAGS: u32 = 0xB0;
const MODES: u32 = 25;
/// The modes that aim at the world: the sphere selector's reaction, the launch star, pull stars
/// (ready and pulling), star bits' targets, Yoshi's (21 and 22, asked for by his tongue and
/// by Mario riding him; 14 and 20 are asked for by nothing), and play.
const AIMING_MODES: [u32; 10] = [14, 15, 16, 17, 18, 19, 20, 21, 22, 24];

/// The director's cursors (+8), one for each player, this far apart.
const DIRECTOR_LAYOUTS: u32 = 8;
const DIRECTOR_LAYOUT_SIZE: u32 = 120;

/// The GX command that loads a BP register, the graphics pipe the game writes its commands to,
/// and the BP register the cursor's draws are marked by (no Flipper register is there).
const LOAD_BP: u8 = 0x61;
const PIPE: u32 = 0xCC00_8000;
pub const MARK_REGISTER: u32 = 0x6F;
/// The marks: the first player's cursor (drawn where it points, and not in the window), and what
/// is drawn where the world is in the eyes but in the window as the game draws it.
const MARK_NONE: u32 = 0;
const MARK_CURSOR: u32 = 1;
const MARK_IN_WORLD: u32 = 2;
/// And what is drawn in the window alone, never in the eyes: the second player's cursor, and
/// Mario's body while the window shows the game's own camera in full dive.
const MARK_NOT_IN_EYES: u32 = 3;
/// And the other way round (the same kind, its depth 1): the gloves on the player's hands, while
/// the window shows Mario's own.
const MARK_EYES_ONLY: u32 = 3 | 1 << 2;
/// The depth above the mark's kind: game units, within what the register's 24 bits hold.
const MARK_DEPTH_MAX: u32 = (1 << 22) - 1;

fn mark_with_depth(kind: u32, depth: f32) -> u32 {
    let depth = if depth.is_finite() && depth > 0.0 { (depth as u32).min(MARK_DEPTH_MAX) } else { 0 };
    kind | depth << 2
}

/// The camera context, if the scene has one.
pub(crate) fn camera_context(c: &mut Cpu) -> Option<u32> {
    let holder = call(c, fn_8045a970, 0, 0);
    if !crate::warp::points(holder, 4) {
        return None;
    }
    let context = call(c, fn_80459a00, holder, CAMERA_CONTEXT);
    crate::warp::points(context, INVERSE_VIEW + 48).then_some(context)
}

/// A 3×4 matrix (by rows) at `at` applied to `p`, with or without its move.
fn apply(c: &Cpu, at: u32, p: [f32; 3], moved: bool) -> [f32; 3] {
    [0u32, 1, 2].map(|r| {
        let row = |k: u32| c.mem.rf32(at + 16 * r + 4 * k);
        row(0) * p[0] + row(1) * p[1] + row(2) * p[2] + if moved { row(3) } else { 0.0 }
    })
}

/// While VR aims at the world: where the right hand's ray (`sb4_input::vr_aim`, in the camera's
/// space) meets the map, with the game's own collision; how far along it that is, for the
/// pointer, and how far ahead of the camera, for the cursor. Each main loop frame, in a stage.
fn see_aim(c: &mut Cpu) {
    let found = (|| {
        let (from, along) = sb4_input::vr_aim().filter(|_| sb4_input::vr_aiming() && crate::warp::mario_is_there(c))?;
        let context = camera_context(c)?;
        let start = apply(c, context + INVERSE_VIEW, from, true);
        let way = apply(c, context + INVERSE_VIEW, along, false).map(|v| v * AIM_REACH * sb4_input::vr_units_per_metre());
        let saved = (c.r[1], c.r[3], c.r[4], c.r[5], c.r[6]);
        c.r[1] -= 256;
        let (out, triangle, at, line) = (c.r[1] + 16, c.r[1] + 32, c.r[1] + 160, c.r[1] + 176);
        for (k, (a, b)) in start.iter().zip(&way).enumerate() {
            c.mem.wf32(at + 4 * k as u32, *a);
            c.mem.wf32(line + 4 * k as u32, *b);
        }
        (c.r[5], c.r[6]) = (at, line);
        let hit = call(c, fn_80037e30, out, triangle) & 0xFF != 0;
        let point = [0u32, 1, 2].map(|k| c.mem.rf32(out + 4 * k));
        (c.r[1], c.r[3], c.r[4], c.r[5], c.r[6]) = saved;
        hit.then_some(())?;
        let reach = (0..3).map(|k| (point[k] - start[k]).powi(2)).sum::<f32>().sqrt();
        let ahead = -apply(c, context + VIEW, point, true)[2];
        Some((reach / sb4_input::vr_units_per_metre(), ahead))
    })();
    sb4_input::set_vr_aim_reach(found.map(|(reach, _)| reach));
    CURSOR_DEPTH.store(found.map_or(0, |(_, ahead)| mark_with_depth(0, ahead) >> 2), std::sync::atomic::Ordering::Relaxed);
}

/// Tells VR whether the game's pointer aims at the world now (see the module's notes). Each
/// main loop frame.
pub(crate) fn see_mode(c: &mut Cpu) {
    let ram = crate::warp::points;
    let mut at = c.mem.r32(c.r[13].wrapping_sub(SCENE_HOLDER));
    for offset in [0xC, 0xC] {
        at = if ram(at, offset + 4) { c.mem.r32(at + offset) } else { 0 };
    }
    let aiming = ram(at, MODE_FLAGS + MODES)
        && (0..MODES)
            .find(|&mode| c.mem.r32(at + MODE_REQUESTERS + 4 * mode) != 0 || c.mem.r8(at + MODE_FLAGS + mode) != 0)
            .is_some_and(|mode| AIMING_MODES.contains(&mode));
    sb4_input::set_vr_aiming(aiming);
    see_aim(c);
}

/// Marks what is drawn from now on as for the window alone or the eyes alone, or as neither.
pub(crate) fn mark_for(c: &Cpu, seen: Option<SeenIn>) {
    mark(c, match seen {
        Some(SeenIn::Window) => MARK_NOT_IN_EYES,
        Some(SeenIn::Eyes) => MARK_EYES_ONLY,
        None => MARK_NONE,
    });
}

/// Where what is drawn is seen, when not in both.
#[derive(Clone, Copy)]
pub(crate) enum SeenIn {
    Window,
    Eyes,
}

fn mark(c: &Cpu, mark: u32) {
    mark_in(c, MARK_REGISTER, mark);
}

/// Marks what is drawn from now on by `mark` in BP register `register` (one Flipper does not have).
pub(crate) fn mark_in(c: &Cpu, register: u32, mark: u32) {
    c.mem.w8(PIPE, LOAD_BP);
    c.mem.w32(PIPE, register << 24 | mark);
}

/// `StarPointerLayout::draw`: the game's own, the first player's marked in VR's views all round, and
/// not drawn where our pause buttons have the hand over them.
#[unsafe(no_mangle)]
pub fn hle_pointer_draw(c: &mut Cpu) {
    let layout = c.r[3];
    let ours = sb4_render::pause_button::draws_hand();
    let theater = sb4_input::vr_view() == sb4_input::VR_THEATER;
    if theater && !ours {
        return orig_fn_8049de80(c);
    }
    let saved = (c.r[3], c.r[4]);
    let director = call(c, fn_8049af10, 0, 0);
    (c.r[3], c.r[4]) = saved;
    let layouts = if crate::warp::points(director, DIRECTOR_LAYOUTS + 4) { c.mem.r32(director + DIRECTOR_LAYOUTS) } else { 0 };
    if ours && layouts != 0 && layout == layouts {
        return;
    }
    if theater {
        return orig_fn_8049de80(c);
    }
    // (The second player's cursor is in the window alone: in the eyes it would be on the
    // interface's panel, not where they point.)
    let kind = match layout {
        _ if layouts == 0 => None,
        _ if layout == layouts => Some(MARK_CURSOR | CURSOR_DEPTH.load(std::sync::atomic::Ordering::Relaxed) << 2),
        _ if layout == layouts + DIRECTOR_LAYOUT_SIZE => Some(MARK_NOT_IN_EYES),
        _ => None,
    };
    if let Some(kind) = kind {
        mark(c, kind);
    }
    orig_fn_8049de80(c);
    if kind.is_some() {
        mark(c, MARK_NONE);
    }
}

/// `LayoutActor::draw`: the game's own, Yoshi's lock-on marks marked in VR's views all round.
#[unsafe(no_mangle)]
pub fn hle_layout_draw(c: &mut Cpu) {
    let this = c.r[3];
    let yoshi = sb4_input::vr_view() != sb4_input::VR_THEATER && crate::warp::points(this, MARK_PLACE + 12) && c.mem.r32(this) == YOSHI_TARGET_MARK;
    if yoshi {
        // Seen as far ahead of the camera as its target is.
        let saved = (c.r[3], c.r[4]);
        let place = [0u32, 1, 2].map(|k| c.mem.rf32(this + MARK_PLACE + 4 * k));
        let ahead = camera_context(c).map_or(0.0, |context| -apply(c, context + VIEW, place, true)[2]);
        (c.r[3], c.r[4]) = saved;
        mark(c, mark_with_depth(MARK_IN_WORLD, ahead));
    }
    orig_fn_8047a370(c);
    if yoshi {
        mark(c, MARK_NONE);
    }
}
