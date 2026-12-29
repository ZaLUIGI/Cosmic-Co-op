//! VR's full dive (`sb4_settings::VrView::FullDive`): the game's camera at Mario's eyes.
//!
//! Each time the game sets its camera's view (`MR::setCameraViewMtx`), the view is put at Mario's
//! eyes (his eye joint, so the view goes with his animation), looking the way the player's
//! body faces, laid flat on the ground he stands on. That way starts as the game's own camera
//! looks, goes along with his ground as his gravity turns, and is turned by the headset's right
//! stick (`sb4_input::vr_turning`). The renderer turns the view further by the player's head
//! (VR's immersive drawing), and the Nunchuk's stick is turned the way the head faces before the
//! game reads it, so Mario moves where the player looks. His body is hidden meanwhile, all but
//! his gloves, which go where the player's hands are. While an event camera or a demo runs
//! (cutscenes, the start of a level), the game's own camera is left as it is, his body shown
//! again, and the way the body faces starts again from the game's camera afterwards.
//!
//! The camera context (`CameraContext`, scene object 24) keeps the view at +0x14 and its inverse
//! at +0x44, as 3×4 matrices by rows: `MR::getCameraViewMtx` and `MR::getCameraInvViewMtx` read
//! them for everything else (culling, effects, sound), so both are written. Function names and
//! addresses are the public decompilation's (Garigari, `config/SB4E01/symbols.txt`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use sb4_runtime::Cpu;

use crate::warp::{call, mario_is_there};

unsafe extern "Rust" {
    /// `MR::setCameraViewMtx(mtx, bool, bool, vec)`: puts the view into the camera context.
    safe fn orig_fn_8001ce60(c: &mut Cpu);
    /// `MR::getSceneObjHolder()` and `SceneObjHolder::getObj(this, id)`.
    safe fn fn_8045a970(c: &mut Cpu);
    safe fn fn_80459a00(c: &mut Cpu);
    /// `MR::getPlayerPos()`: where Mario stands (a pointer to three floats).
    safe fn fn_8004f0f0(c: &mut Cpu);
    /// `MR::getPlayerUpVec(out)`: his up, against his gravity.
    safe fn fn_8004f3d0(c: &mut Cpu);
    /// `CameraContext::updateProjectionMtx(this)`: the camera's projection, from its field of view.
    safe fn orig_fn_801118a0(c: &mut Cpu);
    /// `J3DModelX::directDraw(model)`: draws a model of Mario's (and a few others).
    safe fn orig_fn_80384c40(c: &mut Cpu);
    /// `MR::isEventCameraActive()` and `MR::isDemoActive()`.
    safe fn fn_8001d390(c: &mut Cpu);
    safe fn fn_80020b80(c: &mut Cpu);
    /// `MarioAccess::getPlayerActor()`: Mario's actor.
    safe fn fn_803b7310(c: &mut Cpu);
    /// `MR::getJointIndex(actor, name)` (-1 for none of that name) and `MR::getJointMtx(actor,
    /// name)` (the joint's matrix in the world, 3×4 by rows; past the joints for none).
    safe fn fn_8002d610(c: &mut Cpu);
    safe fn fn_8002d530(c: &mut Cpu);
    /// `MarioActor::updateFace()`: shows his face model and its expression; and `MR::hideModel(actor)`.
    safe fn orig_fn_803c8f30(c: &mut Cpu);
    safe fn fn_80034350(c: &mut Cpu);
    /// `MR::isPlayerElementModeYoshi()`: Mario rides Yoshi.
    safe fn fn_80050180(c: &mut Cpu);
    /// `MR::showJoint(model, name)` and `MR::hideJoint(model, name)`.
    safe fn fn_8002dad0(c: &mut Cpu);
    safe fn fn_8002d950(c: &mut Cpu);
    /// `MR::getJ3DModel(actor)`.
    safe fn fn_80042c70(c: &mut Cpu);
    /// `ScenarioSelectScene::update(this)` and `ScenarioSelectScene::isActive(this)`: the scene a
    /// galaxy's star is picked in.
    safe fn orig_fn_80456dc0(c: &mut Cpu);
    safe fn fn_804570a0(c: &mut Cpu);
    /// `ModelHolder::updateMtx(this, mtx)`: puts a model (Mario's gloves among them) where `mtx` says.
    safe fn orig_fn_804094f0(c: &mut Cpu);
}

/// The camera context among the scene's objects.
const CAMERA_CONTEXT: u32 = 24;
/// Where the camera context keeps its field of view (`CameraContext::setFovy`).
const CONTEXT_FOVY: u32 = 0xC0;
/// Where the camera context keeps the view and its inverse.
const VIEW: u32 = 0x14;
const INVERSE_VIEW: u32 = 0x44;
/// Where the eyes are: the joint between Mario's eyes; without it, this high over where he
/// stands, in the game's units (he is about 170 tall).
const EYE_JOINT: &[u8] = b"EyePosition\0";
const EYE_HEIGHT: f32 = 150.0;
/// From the eye joint (at his chin, where the neck meets the head) to his eyes: up along his up,
/// and ahead the way the body faces, in the game's units. `SB4_DIVE_EYE=<up>,<ahead>` puts them
/// elsewhere (a development aid, read once).
const EYE_RAISE: f32 = 18.0;
const EYE_AHEAD: f32 = 14.0;

/// On Yoshi: how much higher the eyes are, in the game's units. `SB4_DIVE_YOSHI=<up>` puts them
/// elsewhere (a development aid, read once).
const YOSHI_RAISE: f32 = 50.0;

fn yoshi_raise() -> f32 {
    static SET: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SET.get_or_init(|| std::env::var("SB4_DIVE_YOSHI").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(YOSHI_RAISE))
}

fn eye_offset() -> (f32, f32) {
    static SET: std::sync::OnceLock<(f32, f32)> = std::sync::OnceLock::new();
    *SET.get_or_init(|| {
        let asked = std::env::var("SB4_DIVE_EYE").ok().and_then(|v| {
            let (up, ahead) = v.split_once(',')?;
            Some((up.trim().parse().ok()?, ahead.trim().parse().ok()?))
        });
        asked.unwrap_or((EYE_RAISE, EYE_AHEAD))
    })
}
/// Mario's models (`MarioActor` +0xF00): the body's for each of his forms, where the table has
/// them (slot 6 is never filled; Cloud Mario's cap is an actor of its own, [`CLOUD_CAP`]). His
/// face and his gloves are models of their own (see [`hle_mario_face`] and [`hle_glove_mtx`]).
const MODELS: u32 = 0xF00;
const BODY_MODELS: [u32; 8] = [0x0C, 0x10, 0x14, 0x18, 0x1C, 0x20, 0x28, 0x2C];
/// A model's data (`J3DModel` +4), its joints and how many (`J3DModelData` +0x28, +0x2C), a
/// joint's first material (`J3DJoint` +0x58), a material's next and its shape (+4, +8), and the
/// shape's flags (+0xC), where bit 0 hides it (as `MR::hideJoint` does).
const MODEL_DATA: u32 = 4;
const JOINTS: u32 = 0x28;
const JOINT_COUNT: u32 = 0x2C;
const JOINT_MATERIAL: u32 = 0x58;
const MATERIAL_NEXT: u32 = 4;
const MATERIAL_SHAPE: u32 = 8;
const SHAPE_FLAGS: u32 = 0xC;
const SHAPE_HIDDEN: u32 = 1;
/// Cloud Mario's cap, an actor of its own (`MarioActor` +0xEF0).
const CLOUD_CAP: u32 = 0xEF0;
/// The matrices his left and right gloves are put by (`MarioActor` +0x328 and +0x358).
const GLOVE_MTX: [u32; 2] = [0x328, 0x358];

/// The game's frames a second: a turn's rate a second over this is its turn a frame.
const GAME_RATE: f32 = 60.0;

/// The way the player's body faces, in the world (`None`: from the game's camera, next time).
static FACING: Mutex<Option<Vec3>> = Mutex::new(None);
/// His body is hidden now.
static BODY_HIDDEN: AtomicBool = AtomicBool::new(false);
/// The shapes full dive hid (only those the game showed), to show again, each once.
static HIDDEN_SHAPES: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// A main loop frame with no Mario (a stage left, a life lost) has passed since those shapes were
/// noted: their models may have gone with the stage, and their memory be used for something else,
/// so the next look at his models keeps only the shapes that are still his (see [`body_shown`]).
static MARIO_GONE: AtomicBool = AtomicBool::new(false);
/// Mario's actor, his eyes and the way his body faces (forward, up) this frame, while the
/// player's hands hold his gloves.
static GLOVE_BODY: Mutex<Option<(u32, Vec3, Vec3, Vec3)>> = Mutex::new(None);
/// The field of view full dive gives the camera's projection, as wide as the headset sees
/// (`None`: the game's own).
static DIVE_FOVY: Mutex<Option<f32>> = Mutex::new(None);

type Vec3 = [f32; 3];

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, k: f32) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: Vec3) -> Option<Vec3> {
    let length = dot(a, a).sqrt();
    (length.is_finite() && length > 1e-4).then(|| scale(a, 1.0 / length))
}

/// The view from `eye`, looking along `forward` with `up` up (both of length 1, at right angles),
/// turned further by `head` (a quaternion x, y, z, w in that body's own space: x to the right, y
/// up, -z ahead): the view and its inverse, 3×4 by rows.
fn view_at(eye: Vec3, forward: Vec3, up: Vec3, head: Option<[f32; 4]>) -> ([f32; 12], [f32; 12]) {
    // (The camera's x is to the right, its y up, and it looks down its -z.)
    let body = [cross(forward, up), up, scale(forward, -1.0)];
    let [x, y, z] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|axis| {
        let a = head.map_or(axis, |q| rotate(q, axis));
        [0, 1, 2].map(|k| body[0][k] * a[0] + body[1][k] * a[1] + body[2][k] * a[2])
    });
    let view = [x[0], x[1], x[2], -dot(x, eye), y[0], y[1], y[2], -dot(y, eye), z[0], z[1], z[2], -dot(z, eye)];
    let inverse = [x[0], y[0], z[0], eye[0], x[1], y[1], z[1], eye[1], x[2], y[2], z[2], eye[2]];
    (view, inverse)
}

/// `v` turned by the quaternion `q` (x, y, z, w).
fn rotate(q: [f32; 4], v: Vec3) -> Vec3 {
    let u = [q[0], q[1], q[2]];
    let t = scale(cross(u, v), 2.0);
    let ut = cross(u, t);
    [v[0] + q[3] * t[0] + ut[0], v[1] + q[3] * t[1] + ut[1], v[2] + q[3] * t[2] + ut[2]]
}

/// The camera's field of view, up and down in degrees, that makes the game's 16:9 picture as wide
/// as the headset sees (`across`: the tangent of half its width).
fn fovy_for(across: f32) -> f32 {
    2.0 * (across * 9.0 / 16.0).atan().to_degrees()
}

/// Whether the game's camera is turned by the head now (see [`head_used`]).
static HEAD_TURNS: AtomicBool = AtomicBool::new(false);

/// The game's camera is turned by the head now (`head`), or not: kept with the frames the game
/// finishes, for the headset (see `sb4_gx::frame::set_vr_head`).
fn head_used(head: Option<[f32; 4]>) {
    HEAD_TURNS.store(head.is_some(), Ordering::Relaxed);
    sb4_hw::set_vr_head(head);
}

/// The game's camera turns with the player's head now (full dive, outside cutscenes): the game's
/// culling holds but at the edges.
pub fn head_turns_camera() -> bool {
    HEAD_TURNS.load(Ordering::Relaxed)
}

/// `CameraContext::updateProjectionMtx`: in full dive, the projection made with the field of view
/// as wide as the headset sees (the game's own is put back after: its camera sets one each
/// frame, after full dive's view, so asking it for a wider one did not last).
#[unsafe(no_mangle)]
pub fn hle_projection(c: &mut Cpu) {
    let context = c.r[3];
    let wide = *DIVE_FOVY.lock().unwrap();
    match wide.filter(|_| crate::warp::points(context, CONTEXT_FOVY + 4)) {
        Some(fovy) => {
            let own = c.mem.rf32(context + CONTEXT_FOVY);
            c.mem.wf32(context + CONTEXT_FOVY, fovy);
            orig_fn_801118a0(c);
            c.mem.wf32(context + CONTEXT_FOVY, own);
        }
        None => orig_fn_801118a0(c),
    }
}

/// `v` turned about `up` by `angle` radians (left positive), both of length 1 and at right angles.
fn turned(v: Vec3, up: Vec3, angle: f32) -> Vec3 {
    let (s, c) = angle.sin_cos();
    let side = cross(up, v);
    [v[0] * c + side[0] * s, v[1] * c + side[1] * s, v[2] * c + side[2] * s]
}

/// Puts `name` on the stack at `at`, for a call.
fn put_name(c: &mut Cpu, at: u32, name: &[u8]) {
    for (i, &b) in name.iter().enumerate() {
        c.mem.w8(at + i as u32, b);
    }
}

/// Whether Mario's model has a joint of that name (at `at`). (`MR::getJointMtx` and
/// `MR::hideJoint` take one that is not there as the joint after the last.)
fn has_joint(c: &mut Cpu, mario: u32, at: u32) -> bool {
    call(c, fn_8002d610, mario, at) & 0xFFFF != 0xFFFF
}

/// Each main loop frame, while full dive has shapes to show again: notes a frame with no Mario
/// (see [`MARIO_GONE`]).
pub(crate) fn see_mario(c: &mut Cpu) {
    if MARIO_GONE.load(Ordering::Relaxed) || HIDDEN_SHAPES.lock().unwrap().is_empty() {
        return;
    }
    let saved = (c.r[1], c.r[3], c.r[4]);
    // The calls below put their frames under the caller's.
    c.r[1] -= 128;
    let there = mario_is_there(c);
    (c.r[1], c.r[3], c.r[4]) = saved;
    if !there {
        MARIO_GONE.store(true, Ordering::Relaxed);
    }
}

/// Shows Mario's body again (once, when it was hidden), or hides it (each frame: his model may
/// have changed, as it does with a power-up). Called only with Mario there.
fn body_shown(c: &mut Cpu, shown: bool) {
    // After a frame with no Mario the shapes noted before are kept only where they are still his:
    // none is written to in memory that his last stage's models left.
    let gone = MARIO_GONE.swap(false, Ordering::Relaxed);
    if shown {
        if BODY_HIDDEN.swap(false, Ordering::Relaxed) {
            let mut hidden = std::mem::take(&mut *HIDDEN_SHAPES.lock().unwrap());
            if gone {
                hidden = still_his(hidden, &body_shapes(c));
            }
            for shape in hidden {
                c.mem.w32(shape + SHAPE_FLAGS, c.mem.r32(shape + SHAPE_FLAGS) & !SHAPE_HIDDEN);
            }
        }
        return;
    }
    BODY_HIDDEN.store(true, Ordering::Relaxed);
    let shapes = body_shapes(c);
    let mut hidden = HIDDEN_SHAPES.lock().unwrap();
    if gone {
        *hidden = still_his(std::mem::take(&mut *hidden), &shapes);
    }
    for shape in shapes {
        let flags = c.mem.r32(shape + SHAPE_FLAGS);
        if flags & SHAPE_HIDDEN == 0 {
            c.mem.w32(shape + SHAPE_FLAGS, flags | SHAPE_HIDDEN);
            note_once(&mut hidden, shape);
        }
    }
}

/// Of the shapes `hidden` noted, those among `shapes` (his now).
fn still_his(hidden: Vec<u32>, shapes: &[u32]) -> Vec<u32> {
    hidden.into_iter().filter(|shape| shapes.contains(shape)).collect()
}

/// Notes `shape` in `hidden`, unless it is there already (the game may show a shape again, to be
/// hidden again the next frame).
fn note_once(hidden: &mut Vec<u32>, shape: u32) {
    if !hidden.contains(&shape) {
        hidden.push(shape);
    }
}

/// The shapes of Mario's body models (see [`BODY_MODELS`]) and of Cloud Mario's cap, each once.
fn body_shapes(c: &mut Cpu) -> Vec<u32> {
    let ram = crate::warp::points;
    let mut shapes = Vec::new();
    let mario = call(c, fn_803b7310, 0, 0);
    if !ram(mario, MODELS + 4) {
        return shapes;
    }
    let table = c.mem.r32(mario + MODELS);
    let mut models: Vec<u32> = if ram(table, 0x30) { BODY_MODELS.iter().map(|&slot| c.mem.r32(table + slot)).collect() } else { Vec::new() };
    let cap = c.mem.r32(mario + CLOUD_CAP);
    if ram(cap, 0x80) {
        models.push(call(c, fn_80042c70, cap, 0));
    }
    for model in models {
        shapes_of(c, model, &mut shapes);
    }
    shapes
}

/// Adds each shape of `model` (a `J3DModel`) to `shapes`, once.
fn shapes_of(c: &Cpu, model: u32, shapes: &mut Vec<u32>) {
    let ram = crate::warp::points;
    let data = if ram(model, 8) { c.mem.r32(model + MODEL_DATA) } else { 0 };
    if !ram(data, JOINT_COUNT + 2) {
        return;
    }
    let (joints, count) = (c.mem.r32(data + JOINTS), u32::from(c.mem.r16(data + JOINT_COUNT)));
    if count == 0 || count > 512 || !ram(joints, count * 4) {
        return;
    }
    for k in 0..count {
        let joint = c.mem.r32(joints + 4 * k);
        let mut material = if ram(joint, JOINT_MATERIAL + 4) { c.mem.r32(joint + JOINT_MATERIAL) } else { 0 };
        for _ in 0..256 {
            if !ram(material, MATERIAL_SHAPE + 4) {
                break;
            }
            let shape = c.mem.r32(material + MATERIAL_SHAPE);
            if ram(shape, SHAPE_FLAGS + 4) {
                note_once(shapes, shape);
            }
            material = c.mem.r32(material + MATERIAL_NEXT);
        }
    }
}

/// Mario's face model, an actor of its own with a joint for each expression.
const FACE_MODEL: u32 = 0xF38;

/// `MarioActor::updateFace`: the game's own, which shows his face model each frame, then the model
/// hidden again while his head is.
#[unsafe(no_mangle)]
pub fn hle_mario_face(c: &mut Cpu) {
    let mario = c.r[3];
    orig_fn_803c8f30(c);
    if BODY_HIDDEN.load(Ordering::Relaxed) {
        let face = c.mem.r32(mario + FACE_MODEL);
        if crate::warp::points(face, 0x80) {
            call(c, fn_80034350, face, 0);
        }
    }
}

/// Where Mario's eyes are in the world: from his eye joint (see [`EYE_RAISE`]), or a head's
/// height over his feet.
fn eyes(c: &mut Cpu, name_at: u32, feet: Vec3, up: Vec3, forward: Vec3) -> Vec3 {
    let mario = call(c, fn_803b7310, 0, 0);
    put_name(c, name_at, EYE_JOINT);
    if mario != 0 && has_joint(c, mario, name_at) {
        let m = call(c, fn_8002d530, mario, name_at);
        if crate::warp::points(m, 48) {
            let at = [c.mem.rf32(m + 12), c.mem.rf32(m + 28), c.mem.rf32(m + 44)];
            if at.iter().all(|v| v.is_finite()) {
                let (mut raise, ahead) = eye_offset();
                // On Yoshi, Mario sits higher than his head bone stands: over Yoshi's head.
                if call(c, fn_80050180, 0, 0) & 0xFF != 0 {
                    raise += yoshi_raise();
                }
                return [0, 1, 2].map(|k| at[k] + up[k] * raise + forward[k] * ahead);
            }
        }
    }
    [feet[0] + up[0] * EYE_HEIGHT, feet[1] + up[1] * EYE_HEIGHT, feet[2] + up[2] * EYE_HEIGHT]
}

/// The scene's stage (`MR::getCurrentStageName` reads it so, with no check for none yet): the
/// scene's holder at r13 -25980, its stage at +0x24, the stage's name at +0x40.
const SCENE_HOLDER: u32 = 25980;
const SCENE_STAGE: u32 = 0x24;
const STAGE_NAME: u32 = 0x40;

/// The main loop's frames, and the last of them in which a galaxy's star was being picked (see
/// [`hle_scenario_select`]).
static LOOP_FRAMES: AtomicU64 = AtomicU64::new(0);
static PICKING_AT: AtomicU64 = AtomicU64::new(0);
/// The file select's stage, and Starship Mario's; and whether a galaxy's star picked counts now
/// (see [`see_world_map`]).
const FILE_SELECT: &[u8] = b"FileSelect\0";
const STARSHIP: &[u8] = b"MarioFaceShipGalaxy\0";
static PICKS_SEEN: AtomicBool = AtomicBool::new(false);
/// The star picked in a scene updated this many main loop frames ago still counts.
const PICKING_FRAMES: u64 = 2;

/// `ScenarioSelectScene::update`: the game's own, then whether a star is being picked in it,
/// noted for [`see_world_map`].
#[unsafe(no_mangle)]
pub fn hle_scenario_select(c: &mut Cpu) {
    let scene = c.r[3];
    orig_fn_80456dc0(c);
    if call(c, fn_804570a0, scene, 0) & 0xFF != 0 {
        PICKING_AT.store(LOOP_FRAMES.load(Ordering::Relaxed).max(1), Ordering::Relaxed);
    }
}

/// Tells VR whether the game is on a world map now (`WorldMap01Galaxy` to `WorldMap08Galaxy`, as
/// `MR::isStageWorldMap` asks) or picking a galaxy's star: immersive and full dive show those in
/// the theater, from Starship Mario's helm. Each main loop frame.
pub(crate) fn see_world_map(c: &Cpu) {
    let frame = LOOP_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    let at = PICKING_AT.load(Ordering::Relaxed);
    let picking = at != 0 && frame.saturating_sub(at) <= PICKING_FRAMES;
    let ram = crate::warp::points;
    let holder = c.mem.r32(c.r[13].wrapping_sub(SCENE_HOLDER));
    let stage = if ram(holder, SCENE_STAGE + 4) { c.mem.r32(holder + SCENE_STAGE) } else { 0 };
    let name: Vec<u8> = if ram(stage, STAGE_NAME + 16) { (0..16).map(|i| c.mem.r8(stage + STAGE_NAME + i)).collect() } else { Vec::new() };
    let on = name.len() == 16 && name.starts_with(b"WorldMap0") && (b'1'..=b'8').contains(&name[9]) && &name[10..16] == b"Galaxy";
    // (The scene is up for a moment as a file is loaded too: not counted from the file select
    // until Starship Mario or a world map, from which alone a galaxy's star is picked.)
    if name.starts_with(FILE_SELECT) {
        PICKS_SEEN.store(false, Ordering::Relaxed);
    } else if on || name.starts_with(STARSHIP) {
        PICKS_SEEN.store(true, Ordering::Relaxed);
    }
    let picking = picking && PICKS_SEEN.load(Ordering::Relaxed);
    sb4_input::set_vr_world_map(on || picking);
}

/// `MR::setCameraViewMtx`: the game's own, then the view put at Mario's eyes (see the module's
/// comment).
#[unsafe(no_mangle)]
pub fn hle_camera_view(c: &mut Cpu) {
    orig_fn_8001ce60(c);
    let mode = sb4_input::vr_view();
    let on = mode == sb4_input::VR_FULL_DIVE;
    let follow = (mode == sb4_input::VR_IMMERSIVE).then(sb4_input::immersive_follow).flatten();
    if follow.is_none() && WAS_FOLLOWING.load(Ordering::Relaxed) {
        WAS_FOLLOWING.store(false, Ordering::Relaxed);
        *BASE.lock().unwrap() = None;
    }
    // (A second player's window camera is let go of here too: a full dive left while the
    // headset had no head pose has no field of view of its own to come back from.)
    if !on && follow.is_none() && !BODY_HIDDEN.load(Ordering::Relaxed) && !BODY_MARKED.load(Ordering::Relaxed) && DIVE_FOVY.lock().unwrap().is_none() {
        *FACING.lock().unwrap() = None;
        head_used(None);
        return;
    }
    let saved = c.r[1];
    // Calls below put their arguments on the stack under the caller's frame.
    c.r[1] -= 128;
    let slot = c.r[1] + 16;
    let name_at = c.r[1] + 64;
    if on {
        dive(c, slot, name_at);
    } else {
        // Left for another view: the game's camera as it was, and his body shown again.
        head_used(None);
        second_player(c, None);
        *DIVE_FOVY.lock().unwrap() = None;
        *FACING.lock().unwrap() = None;
        *GLOVE_BODY.lock().unwrap() = None;
        if mario_is_there(c) {
            body_shown(c, true);
        }
        if let Some((amount, aim)) = follow {
            WAS_FOLLOWING.store(true, Ordering::Relaxed);
            if immersive(c, amount, aim).is_none() {
                *BASE.lock().unwrap() = None;
            }
        }
    }
    c.r[1] = saved;
}

static BASE: Mutex<Option<crate::comfort::Base>> = Mutex::new(None);
static WAS_FOLLOWING: AtomicBool = AtomicBool::new(false);

/// Keep the third-person camera origin. Turning the actual projection with
/// the head also turns the game’s picking plane. The renderer removes this
/// same rotation from both eyes and the controller ray once per frame.
fn immersive(c: &mut Cpu, amount: f32, aim: bool) -> Option<()> {
    let (q, across) = sb4_input::vr_head()?;
    if !q.iter().all(|v| v.is_finite()) || !across.is_finite() || across <= 0.0
        || !mario_is_there(c) || call(c, fn_8001d390, 0, 0) & 0xff != 0 || call(c, fn_80020b80, 0, 0) & 0xff != 0 {
        return None;
    }
    let holder = call(c, fn_8045a970, 0, 0);
    let context = call(c, fn_80459a00, holder, CAMERA_CONTEXT);
    if !crate::warp::points(context, INVERSE_VIEW + 48) {
        return None;
    }
    let original = std::array::from_fn(|i| c.mem.rf32(context + INVERSE_VIEW + i as u32 * 4));
    let mut last = BASE.lock().unwrap();
    let base = crate::comfort::Base::follow(original, *last, amount)?;
    *last = Some(base);
    drop(last);
    let (view, inverse) = view_at(base.eye, base.forward, base.up, aim.then_some(q));
    for k in 0..12 {
        c.mem.wf32(context + VIEW + k as u32 * 4, view[k]);
        c.mem.wf32(context + INVERSE_VIEW + k as u32 * 4, inverse[k]);
    }
    if aim {
        *DIVE_FOVY.lock().unwrap() = Some(fovy_for(across));
        head_used(Some(q));
    }
    Some(())
}

/// A frame whose camera is not put at Mario's eyes after all: the renderer is told no head turned
/// it, the game's own field of view stands, the window shows what the eyes do, the gloves are put
/// on no body, and Mario is drawn (where he is there). (Left as the frame before had them, the
/// eyes took off a head turn the camera did not have: a frame turned away, at a change of gravity,
/// say.)
fn not_dived(c: &mut Cpu) {
    head_used(None);
    *DIVE_FOVY.lock().unwrap() = None;
    second_player(c, None);
    *GLOVE_BODY.lock().unwrap() = None;
    if mario_is_there(c) {
        body_shown(c, true);
    }
}

fn dive(c: &mut Cpu, slot: u32, name_at: u32) {
    // (Taken every frame: a snap turn asked for while the game films, or with no Mario, is not
    // kept to be made later.)
    let snapped = sb4_input::vr_snapped();
    let filmed = !mario_is_there(c) || call(c, fn_8001d390, 0, 0) & 0xFF != 0 || call(c, fn_80020b80, 0, 0) & 0xFF != 0;
    if filmed {
        not_dived(c);
        *FACING.lock().unwrap() = None;
        return;
    }
    let holder = call(c, fn_8045a970, 0, 0);
    let context = call(c, fn_80459a00, holder, CAMERA_CONTEXT);
    if !crate::warp::points(context, INVERSE_VIEW + 48) {
        return not_dived(c);
    }
    let read3 = |c: &Cpu, at: u32| [c.mem.rf32(at), c.mem.rf32(at + 4), c.mem.rf32(at + 8)];
    let at = call(c, fn_8004f0f0, 0, 0);
    let feet = read3(c, at);
    call(c, fn_8004f3d0, slot, 0);
    let Some(up) = unit(read3(c, slot)) else { return not_dived(c) };
    // The way the body faces, laid flat on Mario's ground: first the way the game's camera looks
    // (its -z, from the inverse view's third column), then turned by the right stick.
    let inverse = context + INVERSE_VIEW;
    let looks = [-c.mem.rf32(inverse + 8), -c.mem.rf32(inverse + 24), -c.mem.rf32(inverse + 40)];
    let mut facing = FACING.lock().unwrap();
    let flat = |v: Vec3| unit(sub(v, scale(up, dot(v, up))));
    let Some(forward) = facing.and_then(flat).or_else(|| flat(looks)) else {
        drop(facing);
        return not_dived(c);
    };
    let forward = turned(forward, up, -(sb4_input::vr_turning() / GAME_RATE + snapped));
    *facing = Some(forward);
    drop(facing);
    let eye = eyes(c, name_at, feet, up, forward);
    // The game's own camera, before it is put at Mario's eyes: the window may show it.
    let own = crate::second_player::Camera {
        view: std::array::from_fn(|k| c.mem.rf32(context + VIEW + 4 * k as u32)),
        inverse: std::array::from_fn(|k| c.mem.rf32(context + INVERSE_VIEW + 4 * k as u32)),
        fovy: c.mem.rf32(context + CONTEXT_FOVY),
    };
    // The camera turned as the head is, and seeing as wide as the headset: the game's own culling
    // and the interface's panel then go with where the player looks.
    let head = sb4_input::vr_head();
    let (view, inverse_view) = view_at(eye, forward, up, head.map(|(q, _)| q));
    match head {
        Some((q, across)) => {
            *DIVE_FOVY.lock().unwrap() = Some(fovy_for(across));
            head_used(Some(q));
        }
        None => {
            *DIVE_FOVY.lock().unwrap() = None;
            head_used(None);
        }
    }
    for (k, (v, i)) in view.iter().zip(&inverse_view).enumerate() {
        c.mem.wf32(context + VIEW + 4 * k as u32, *v);
        c.mem.wf32(context + INVERSE_VIEW + 4 * k as u32, *i);
    }
    // The window in third person: Mario's body is drawn but for the eyes (see [`hle_mario_draw`]);
    // otherwise it is hidden.
    let third = sb4_input::vr_third_person();
    second_player(c, third.then_some((own, inverse_view)));
    body_shown(c, third);
    *GLOVE_BODY.lock().unwrap() = Some((call(c, fn_803b7310, 0, 0), eye, forward, up));
}

/// `a` after `b`, both 3×4 by rows (with the row 0 0 0 1 below each).
fn compose(a: &[f32; 12], b: &[f32; 12]) -> [f32; 12] {
    std::array::from_fn(|k| {
        let (r, col) = (k / 4, k % 4);
        let sum = (0..3).map(|i| a[r * 4 + i] * b[i * 4 + col]).sum::<f32>();
        sum + if col == 3 { a[r * 4 + 3] } else { 0.0 }
    })
}

/// A second player at the window, which shows the game's own camera (with the inverse of the view
/// at Mario's eyes) for the frames finished from now on: the second player's pointer goes by it,
/// and Mario is seen whole there (`None`: the window shows what the headset does).
fn second_player(c: &mut Cpu, own: Option<(crate::second_player::Camera, [f32; 12])>) {
    sb4_hw::set_vr_third_person(own.map(|(own, eyes)| (compose(&own.view, &eyes), own.fovy)));
    crate::second_player::set_window_camera(own.map(|(own, _)| own));
    BODY_MARKED.store(own.is_some(), Ordering::Relaxed);
    own_hands_shown(c, own.is_some());
}

/// Mario's body, head and face are marked for the window alone, and his gloves for the eyes (a
/// second player at the window).
static BODY_MARKED: AtomicBool = AtomicBool::new(false);

/// The hands that are part of Mario's body's models are shown now.
static OWN_HANDS: AtomicBool = AtomicBool::new(false);

/// The joints of those hands, and the models that have them: `MarioActor::initHand` hides them
/// in these, his gloves being drawn in their place.
const OWN_HAND_JOINTS: [&[u8]; 2] = [b"HandR0\0", b"HandL0\0"];
const OWN_HAND_MODELS: [u32; 7] = [0x0C, 0x10, 0x14, 0x18, 0x1C, 0x28, 0x2C];

/// Shows the hands of Mario's body's models (each frame, for a level's new ones), or hides them
/// as the game has them.
fn own_hands_shown(c: &mut Cpu, shown: bool) {
    let ram = crate::warp::points;
    if !OWN_HANDS.swap(shown, Ordering::Relaxed) && !shown || !mario_is_there(c) {
        return;
    }
    let mario = call(c, fn_803b7310, 0, 0);
    let table = if ram(mario, MODELS + 4) { c.mem.r32(mario + MODELS) } else { 0 };
    if !ram(table, 0x30) {
        return;
    }
    let stack = c.r[1];
    c.r[1] -= 64;
    let name_at = c.r[1] + 32;
    for slot in OWN_HAND_MODELS {
        let model = c.mem.r32(table + slot);
        if !ram(model, 8) {
            continue;
        }
        for name in OWN_HAND_JOINTS {
            put_name(c, name_at, name);
            call(c, if shown { fn_8002dad0 } else { fn_8002d950 }, model, name_at);
        }
    }
    c.r[1] = stack;
}

/// `J3DModelX::directDraw(model)`: how Mario's models are drawn; with a second player at the
/// window in full dive, his body's and face's draws are marked for the window alone, and his
/// gloves', on the player's hands, for the eyes alone (see `vr_pointer`); and with the light
/// traced, as his (see `shadow_swap`).
#[unsafe(no_mangle)]
pub fn hle_mario_draw(c: &mut Cpu) {
    let model = c.r[3];
    if crate::costume::is_replaced(c.mem, model) {
        return;
    }
    let seen = if BODY_MARKED.load(Ordering::Relaxed) { mario_seen_in(c, model) } else { None };
    if seen.is_some() {
        crate::vr_pointer::mark_for(c, seen);
    }
    // (With the light traced, his models are marked: see `shadow_swap`.)
    let mario = crate::shadow_swap::tracing() && mario_seen_in(c, model).is_some();
    let marked = crate::shadow_swap::mark_mario(c, mario);
    orig_fn_80384c40(c);
    if marked {
        crate::shadow_swap::unmark(c);
    }
    if seen.is_some() {
        crate::vr_pointer::mark_for(c, None);
    }
}

/// Mario's gloves (left and right: ice, his own, invincible), actors of their own.
const GLOVE_MODELS: [u32; 6] = [0xF1C, 0xF20, 0xF24, 0xF28, 0xF2C, 0xF30];

/// Where `model` is seen with a second player at the window: Mario's body (each form's) and his
/// face there, his gloves in the eyes, anything else in both.
fn mario_seen_in(c: &mut Cpu, model: u32) -> Option<crate::vr_pointer::SeenIn> {
    use crate::vr_pointer::SeenIn;
    let ram = crate::warp::points;
    let saved = (c.r[3], c.r[4]);
    let mario = call(c, fn_803b7310, 0, 0);
    let mut seen = None;
    if ram(mario, FACE_MODEL + 4) && model != 0 {
        let table = c.mem.r32(mario + MODELS);
        let mut is_model_of = |at: u32| {
            let actor = c.mem.r32(mario + at);
            ram(actor, 0x80) && call(c, fn_80042c70, actor, 0) == model
        };
        if is_model_of(FACE_MODEL) {
            seen = Some(SeenIn::Window);
        } else if GLOVE_MODELS.into_iter().any(is_model_of) {
            seen = Some(SeenIn::Eyes);
        } else if ram(table, 0x30) && BODY_MODELS.iter().any(|&slot| c.mem.r32(table + slot) == model) {
            seen = Some(SeenIn::Window);
        }
    }
    (c.r[3], c.r[4]) = saved;
    seen
}

/// A glove's turn from the hand's grip, about x, then y, then z, in degrees (the same for both
/// hands), as fitted in a headset: the glove lies in the hand as the hand holds the controller.
const GLOVE_TURN: [f32; 3] = [135.0, -90.0, -45.0];

fn glove_turn() -> [f32; 4] {
    let [x, y, z] = GLOVE_TURN;
    euler(x, y, z)
}

/// The turn by `x`, then `y`, then `z` degrees about those axes, as a quaternion.
fn euler(x: f32, y: f32, z: f32) -> [f32; 4] {
    let about = |axis: usize, deg: f32| {
        let (s, c) = (deg.to_radians() / 2.0).sin_cos();
        let mut q = [0.0, 0.0, 0.0, c];
        q[axis] = s;
        q
    };
    quat_mul(about(2, z), quat_mul(about(1, y), about(0, x)))
}

/// `a` then `b` (the quaternions x, y, z, w multiplied: `a b`).
fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// A glove's length, wrist to fingertip, in the game's units (its model's bounds), and the length
/// full dive gives it on the player's hand, in metres: a VR controller's.
const GLOVE_LENGTH: f32 = 30.0;
const CONTROLLER_LENGTH: f32 = 0.15;

/// How much bigger than the game has it a glove is drawn, to be a controller's length with
/// `units_per_metre` of the game's units to the metre.
fn glove_fit(units_per_metre: f32) -> f32 {
    CONTROLLER_LENGTH * units_per_metre / GLOVE_LENGTH
}

/// Per glove (left, right): the matrix last put on the player's hand and the game's own size it
/// was put at. A glove's matrix goes through `ModelHolder::updateMtx` once for each of its holders
/// (its ice and star ones too, while there are), and the game need not put it again in between:
/// found as it was left, it keeps the size noted, rather than being made smaller again.
static GLOVE_PUT: Mutex<[Option<([f32; 12], f32)>; 2]> = Mutex::new([None, None]);

/// The game's own size for a glove whose matrix (3×4 by rows) is `now`: the one noted with the
/// matrix last put there (`put`) while it is still that one, else `now`'s own.
fn glove_size(now: &[f32; 12], put: Option<([f32; 12], f32)>) -> f32 {
    if let Some((m, size)) = put
        && m == *now
    {
        return size;
    }
    let size = [0, 4, 8].map(|k| now[k]).iter().map(|v| v * v).sum::<f32>().sqrt();
    if size.is_finite() && size > 1e-3 { size } else { 1.0 }
}

/// The matrix to put on a glove whose matrix is `now`: `make`'s, at the game's own size (see
/// [`glove_size`]), noted in `put` (the glove's [`GLOVE_PUT`]) with that size.
fn glove_put(now: &[f32; 12], put: &mut Option<([f32; 12], f32)>, make: impl FnOnce(f32) -> [f32; 12]) -> [f32; 12] {
    let size = glove_size(now, *put);
    let m = make(size);
    *put = Some((m, size));
    m
}

/// The matrix (3×4 by rows) that puts a glove on a hand (`at` from the head and its grip's turn
/// `grip`, in the seat's space, in metres; `units_per_metre` of the game's units to the metre)
/// for Mario's eyes and body, at the size `size`.
fn glove_matrix(hand: HandAt, eye: Vec3, forward: Vec3, up: Vec3, size: f32, units_per_metre: f32) -> [f32; 12] {
    let (at, grip) = hand;
    let right = cross(forward, up);
    let body = |v: Vec3| [0, 1, 2].map(|k| right[k] * v[0] + up[k] * v[1] - forward[k] * v[2]);
    let place = body(at);
    let origin = [0, 1, 2].map(|k| eye[k] + place[k] * units_per_metre);
    let glove = quat_mul(grip, glove_turn());
    let [x, y, z] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|a| scale(body(rotate(glove, a)), size));
    [x[0], y[0], z[0], origin[0], x[1], y[1], z[1], origin[1], x[2], y[2], z[2], origin[2]]
}

type HandAt = sb4_input::VrHand;

/// `ModelHolder::updateMtx`: Mario's gloves, while full dive hides his body, go where the player's
/// hands are, turned as they are and as long as a controller; everything else as the game has it.
#[unsafe(no_mangle)]
pub fn hle_glove_mtx(c: &mut Cpu) {
    let mtx = c.r[4];
    if let Some((mario, eye, forward, up)) = *GLOVE_BODY.lock().unwrap()
        && let Some(side) = GLOVE_MTX.iter().position(|&at| mario.wrapping_add(at) == mtx)
        && let Some(hand) = sb4_input::vr_hands()[side]
        && crate::warp::points(mtx, 48)
    {
        let now: [f32; 12] = std::array::from_fn(|k| c.mem.rf32(mtx + 4 * k as u32));
        let k = sb4_input::vr_units_per_metre();
        let m = glove_put(&now, &mut GLOVE_PUT.lock().unwrap()[side], |size| glove_matrix(hand, eye, forward, up, size * glove_fit(k), k));
        for (k, v) in m.iter().enumerate() {
            c.mem.wf32(mtx + 4 * k as u32, *v);
        }
    }
    orig_fn_804094f0(c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_slot_is_no_pointer() {
        assert!(!crate::warp::points(0, 8));
        assert!(!crate::warp::points(0x3031_0000, 8));
        assert!(crate::warp::points(0x8000_4000, 8));
    }

    #[test]
    fn the_windows_camera_is_reached_through_the_eyes() {
        // From the eyes' space out to the world and into the game's own camera's.
        let (eyes, back) = view_at([10.0, 20.0, 30.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], None);
        let (own, _) = view_at([-5.0, 60.0, 8.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0], None);
        let apply = |m: &[f32; 12], p: [f32; 3]| [0, 1, 2].map(|r| m[4 * r] * p[0] + m[4 * r + 1] * p[1] + m[4 * r + 2] * p[2] + m[4 * r + 3]);
        let place = [42.0, -7.0, 3.0];
        let (through, straight) = (apply(&compose(&own, &back), apply(&eyes, place)), apply(&own, place));
        assert!((0..3).all(|k| (through[k] - straight[k]).abs() < 1e-3), "{through:?} {straight:?}");
    }

    #[test]
    fn shapes_are_noted_once_and_kept_only_while_they_are_his() {
        let mut hidden = Vec::new();
        for shape in [0x8100_0000, 0x8100_0040, 0x8100_0000] {
            note_once(&mut hidden, shape);
        }
        assert_eq!(hidden, [0x8100_0000, 0x8100_0040]);
        // A stage later his shapes are elsewhere, but for one: only that one is his still.
        assert_eq!(still_his(hidden.clone(), &[0x8100_0040, 0x8200_0000]), [0x8100_0040]);
        assert!(still_his(hidden, &[]).is_empty());
    }

    #[test]
    fn a_turn_left_is_anticlockwise_seen_from_above() {
        let left = turned([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], std::f32::consts::FRAC_PI_2);
        assert!((left[0] + 1.0).abs() < 1e-5 && left[2].abs() < 1e-5, "{left:?}");
    }

    #[test]
    fn the_view_and_its_inverse_undo_each_other() {
        let (eye, forward, up) = ([100.0, 50.0, -20.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]);
        let (v, i) = view_at(eye, forward, up, None);
        let apply = |m: &[f32; 12], p: Vec3| [0, 1, 2].map(|r| m[r * 4] * p[0] + m[r * 4 + 1] * p[1] + m[r * 4 + 2] * p[2] + m[r * 4 + 3]);
        // The eye is at the view's origin; what is ahead of it is down its -z.
        let at_eye = apply(&v, eye);
        assert!(at_eye.iter().all(|a| a.abs() < 1e-4), "{at_eye:?}");
        let ahead = apply(&v, [100.0, 50.0, -320.0]);
        assert!((ahead[2] + 300.0).abs() < 1e-3 && ahead[0].abs() < 1e-3, "{ahead:?}");
        // Mario's up, sideways gravity and all: the view's y.
        let (v, i2) = view_at([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], None);
        let above = apply(&v, [5.0, 0.0, 0.0]);
        assert!((above[1] - 5.0).abs() < 1e-4, "{above:?}");
        for p in [[1.0, 2.0, 3.0], [-40.0, 7.0, 12.0]] {
            for (m, n) in [(&v, &i2), (&view_at(eye, forward, up, None).0, &i)] {
                let back = apply(n, apply(m, p));
                assert!(back.iter().zip(p).all(|(a, b)| (a - b).abs() < 1e-3), "{back:?}");
            }
        }
    }

    #[test]
    fn the_head_turns_the_camera_from_the_body() {
        let (eye, forward, up) = ([0.0; 3], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]);
        let apply = |m: &[f32; 12], p: Vec3| [0, 1, 2].map(|r| m[r * 4] * p[0] + m[r * 4 + 1] * p[1] + m[r * 4 + 2] * p[2] + m[r * 4 + 3]);
        let half = std::f32::consts::FRAC_PI_4;
        // Turned 90° left about the head's up: what is to the body's left is straight ahead.
        let left = [0.0, half.sin(), 0.0, half.cos()];
        let (v, _) = view_at(eye, forward, up, Some(left));
        let seen = apply(&v, [-10.0, 0.0, 0.0]);
        assert!((seen[2] + 10.0).abs() < 1e-4 && seen[0].abs() < 1e-4, "{seen:?}");
        // Looking 90° up: what is above is straight ahead.
        let raised = [half.sin(), 0.0, 0.0, half.cos()];
        let (v, _) = view_at(eye, forward, up, Some(raised));
        let seen = apply(&v, [0.0, 10.0, 0.0]);
        assert!((seen[2] + 10.0).abs() < 1e-4 && seen[1].abs() < 1e-4, "{seen:?}");
        assert!((fovy_for(1.0) - 2.0 * (9.0f32 / 16.0).atan().to_degrees()).abs() < 1e-4);
    }

    #[test]
    fn a_glove_is_as_long_as_a_controller_whatever_the_worlds_size() {
        for k in [100.0, 200.0, 400.0] {
            let metres = GLOVE_LENGTH * glove_fit(k) / k;
            assert!((metres - CONTROLLER_LENGTH).abs() < 1e-5, "{k}: {metres}");
        }
        // At life size, half the game's own (its gloves are big for Mario's size).
        assert!((glove_fit(100.0) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn a_glove_put_by_several_holders_for_many_frames_stays_a_controller_s_size() {
        let (forward, up, eye) = ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [0.0, 150.0, 0.0]);
        let length = |m: &[f32; 12]| [0, 4, 8].map(|k| m[k]).iter().map(|v| v * v).sum::<f32>().sqrt();
        for k in [100.0, 200.0, 400.0] {
            // The game puts its own matrix (size 1) once; then three holders a frame, for ten
            // frames, with the hand moving, and the game not putting it again.
            let mut memory = glove_matrix(([0.0, -0.3, -0.4], [0.0, 0.0, 0.0, 1.0]), eye, forward, up, 1.0, 100.0);
            let mut put = None;
            for frame in 0..10 {
                for _holder in 0..3 {
                    let hand = ([0.01 * frame as f32, -0.3, -0.4], [0.0, 0.0, 0.0, 1.0]);
                    memory = glove_put(&memory, &mut put, |size| glove_matrix(hand, eye, forward, up, size * glove_fit(k), k));
                    assert!((length(&memory) - glove_fit(k)).abs() < 1e-4, "{k}, frame {frame}: {}", length(&memory));
                }
            }
            // Then the game puts it again, at twice its size: twice the controller's size.
            memory = glove_matrix(([0.0, -0.3, -0.4], [0.0, 0.0, 0.0, 1.0]), eye, forward, up, 2.0, 100.0);
            memory = glove_put(&memory, &mut put, |size| glove_matrix(([0.0, -0.3, -0.4], [0.0, 0.0, 0.0, 1.0]), eye, forward, up, size * glove_fit(k), k));
            assert!((length(&memory) - 2.0 * glove_fit(k)).abs() < 1e-4, "{k}");
        }
    }

    #[test]
    fn a_glove_put_again_before_the_game_puts_it_keeps_the_game_s_size() {
        let (forward, up, eye) = ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [0.0, 150.0, 0.0]);
        let hand = ([0.1, -0.3, -0.4], [0.0, 0.0, 0.0, 1.0]);
        let game = glove_matrix(hand, eye, forward, up, 2.0, 100.0);
        assert!((glove_size(&game, None) - 2.0).abs() < 1e-5);
        let ours = glove_matrix(hand, eye, forward, up, 2.0 * glove_fit(100.0), 100.0);
        // Found as it was left (a second holder the same frame, or no new one from the game).
        assert!((glove_size(&ours, Some((ours, 2.0))) - 2.0).abs() < 1e-5);
        // Put again by the game since: its own size.
        assert!((glove_size(&game, Some((ours, 2.0))) - 2.0).abs() < 1e-5);
        let bigger = glove_matrix(hand, eye, forward, up, 3.0, 100.0);
        assert!((glove_size(&bigger, Some((ours, 2.0))) - 3.0).abs() < 1e-5);
        assert_eq!(glove_size(&[f32::NAN; 12], None), 1.0);
    }

    #[test]
    fn a_glove_is_put_where_the_hand_is_at_the_game_s_size() {
        let (forward, up) = ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0]);
        let eye = [10.0, 150.0, 20.0];
        let m = glove_matrix(([0.25, -0.5, -0.5], [0.0, 0.0, 0.0, 1.0]), eye, forward, up, 2.0, 100.0);
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(m[3], 35.0) && near(m[7], 100.0) && near(m[11], -30.0), "{m:?}");
        for column in 0..3 {
            let length = [0, 4, 8].map(|row| m[row + column]).iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!(near(length, 2.0), "{m:?}");
        }
    }
}
