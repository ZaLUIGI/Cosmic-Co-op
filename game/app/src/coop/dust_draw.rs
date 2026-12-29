//! Draws the co-op dust in the game's 3D scene, through the game's own drawing library, so that
//! what stands before it hides it.

use sb4_code::at;
use std::sync::atomic::{AtomicU32, Ordering};

use sb4_runtime::{Cpu, Mem};

use super::dust::{self, Kind, Sprite};
use super::matrix;
use super::puppet::call;

unsafe extern "Rust" {
    /// `SceneFunction::executeDrawAfterIndirect()`.
    safe fn orig_fn_804586d0(c: &mut Cpu);
    /// `operator new[](size, alignment)`, from the current heap.
    safe fn fn_80501880(c: &mut Cpu);
    /// `MR::reinitGX()`.
    safe fn fn_800212e0(c: &mut Cpu);
    /// `GXClearVtxDesc()`, `GXSetVtxDesc(attribute, type)` and `GXSetVtxAttrFmt(format, attribute, count, type, fraction)`.
    safe fn fn_805cb330(c: &mut Cpu);
    safe fn fn_805caee0(c: &mut Cpu);
    safe fn fn_805cb370(c: &mut Cpu);
    /// `GXSetTexCoordGen2(coord, function, source, matrix, normalize, after)` and `GXSetNumTexGens(count)`.
    safe fn fn_805cb7b0(c: &mut Cpu);
    safe fn fn_805cba00(c: &mut Cpu);
    /// `GXBegin(primitive, format, vertices)`.
    safe fn fn_805cc730(c: &mut Cpu);
    /// `GXSetCullMode(mode)`.
    safe fn fn_805cca20(c: &mut Cpu);
    /// `GXSetNumChans(count)` and `GXSetChanCtrl(channel, lit, ambient, material, lights, diffuse, attenuation)`.
    safe fn fn_805cdc20(c: &mut Cpu);
    safe fn fn_805cdc50(c: &mut Cpu);
    /// `GXInitTexObj(object, data, width, height, format, wrap s, wrap t, mipmap)` and `GXLoadTexObj(object, map)`.
    safe fn fn_805cdef0(c: &mut Cpu);
    safe fn fn_805ce5f0(c: &mut Cpu);
    /// `GXSetNumIndStages(count)`, `GXSetTevDirect(stage)`, `GXSetTevOp(stage, mode)`.
    safe fn fn_805cf2b0(c: &mut Cpu);
    safe fn fn_805cf2d0(c: &mut Cpu);
    safe fn fn_805cf3f0(c: &mut Cpu);
    /// `GXSetAlphaCompare(comparison, reference, operation, comparison, reference)`.
    safe fn fn_805cf860(c: &mut Cpu);
    /// `GXSetTevOrder(stage, coord, map, channel)` and `GXSetNumTevStages(count)`.
    safe fn fn_805cf930(c: &mut Cpu);
    safe fn fn_805cfa90(c: &mut Cpu);
    /// `GXSetFog(type, start, end, near, far, colour)`.
    safe fn fn_805cfac0(c: &mut Cpu);
    /// `GXSetBlendMode(mode, source, destination, logic)` and `GXSetZMode(compared, comparison, written)`.
    safe fn fn_805cfe00(c: &mut Cpu);
    safe fn fn_805cfeb0(c: &mut Cpu);
    /// `GXLoadPosMtxImm(matrix, index)` and `GXSetCurrentMtx(index)`.
    safe fn fn_805d05b0(c: &mut Cpu);
    safe fn fn_805d0660(c: &mut Cpu);
}

/// `j3dSys`: the camera's view matrix first.
const VIEW: u32 = at(0x8072_C240);
/// Where the graphics processor takes its commands.
const PIPE: u32 = 0xCC00_8000;

const DIRECT: u32 = 1;
const POSITION: u32 = 9;
const COLOUR: u32 = 11;
const TEXTURE: u32 = 13;
const QUADS: u32 = 0x80;
const COLOUR_CHANNEL: u32 = 4;

/// The two pictures: a side in pixels, and what each takes (an intensity and an alpha byte a pixel).
const SIDE: usize = 32;
const PICTURE: u32 = (SIDE * SIDE * 2) as u32;
const INTENSITY_ALPHA: u32 = 3;
const PICTURES_ALIGNMENT: u32 = 32;

/// Room on the stack: a texture object, and a colour.
const ROOM: u32 = 0x50;
const COLOUR_AT: u32 = 0x20;

/// Closer to the camera than this is not drawn.
const NEAREST: f32 = 10.0;

/// The stage's copy of the pictures, the puff first.
static PICTURES: AtomicU32 = AtomicU32::new(0);

/// Puts the pictures into the stage's memory.
pub(super) fn make(c: &mut Cpu) {
    let at = call(c, fn_80501880, &[2 * PICTURE, PICTURES_ALIGNMENT]);
    if at != 0 {
        write_picture(c.mem, at, puff);
        write_picture(c.mem, at + PICTURE, sparkle);
    }
    PICTURES.store(at, Ordering::Relaxed);
}

/// The pictures go with the stage's memory.
pub(super) fn forget() {
    PICTURES.store(0, Ordering::Relaxed);
}

#[unsafe(no_mangle)]
pub fn hle_coop_draw_dust(c: &mut Cpu) {
    let pictures = PICTURES.load(Ordering::Relaxed);
    if pictures != 0 && dust::any() {
        let link = c.lr;
        draw(c, pictures);
        c.lr = link;
    }
    orig_fn_804586d0(c);
}

fn draw(c: &mut Cpu, pictures: u32) {
    let view = matrix::read(c.mem, VIEW);
    let mut sprites = dust::sprites(&view);
    sprites.retain(|s| s.depth > NEAREST);
    sprites.sort_by(|a, b| b.depth.total_cmp(&a.depth));
    if sprites.is_empty() {
        return;
    }
    call(c, fn_800212e0, &[]);
    c.r[1] -= ROOM;
    let room = c.r[1] + 8;
    set_up(c, room);
    for (kind, picture) in [(Kind::Puff, pictures), (Kind::Sparkle, pictures + PICTURE), (Kind::Glow, pictures)] {
        let some: Vec<&Sprite> = sprites.iter().filter(|s| s.kind == kind).collect();
        if some.is_empty() {
            continue;
        }
        call(c, fn_805cdef0, &[room, picture, SIDE as u32, SIDE as u32, INTENSITY_ALPHA, 0, 0, 0]);
        call(c, fn_805ce5f0, &[room, 0]);
        // Puffs cover what is behind them; lights add to it.
        call(c, fn_805cfe00, &[1, 4, if kind == Kind::Puff { 5 } else { 1 }, 0]);
        call(c, fn_805cc730, &[QUADS, 0, 4 * some.len() as u32]);
        for sprite in some {
            quad(c.mem, sprite);
        }
    }
    c.r[1] += ROOM;
    call(c, fn_800212e0, &[]);
}

/// One texture times the quad's colour, in the world's space, tested against the scene's depth.
fn set_up(c: &mut Cpu, room: u32) {
    call(c, fn_805d05b0, &[VIEW, 0]);
    call(c, fn_805d0660, &[0]);
    call(c, fn_805cb330, &[]);
    for (attribute, count, kind) in [(POSITION, 1, 4), (COLOUR, 1, 5), (TEXTURE, 1, 4)] {
        call(c, fn_805caee0, &[attribute, DIRECT]);
        call(c, fn_805cb370, &[0, attribute, count, kind, 0]);
    }
    call(c, fn_805cca20, &[0]);
    call(c, fn_805cdc20, &[1]);
    call(c, fn_805cdc50, &[COLOUR_CHANNEL, 0, 0, 1, 0, 0, 2]);
    call(c, fn_805cba00, &[1]);
    call(c, fn_805cb7b0, &[0, 1, 4, 60, 0, 125]);
    call(c, fn_805cfa90, &[1]);
    call(c, fn_805cf2b0, &[0]);
    call(c, fn_805cf2d0, &[0]);
    call(c, fn_805cf930, &[0, 0, 0, COLOUR_CHANNEL]);
    call(c, fn_805cf3f0, &[0, 0]);
    call(c, fn_805cf860, &[7, 0, 0, 7, 0]);
    call(c, fn_805cfeb0, &[1, 3, 0]);
    c.mem.w32(room + COLOUR_AT, 0);
    for (i, distance) in [0.0, 1.0, 0.1, 1.0].into_iter().enumerate() {
        c.f[1 + i] = sb4_runtime::Ps::s32(distance);
    }
    call(c, fn_805cfac0, &[0, room + COLOUR_AT]);
}

fn quad(mem: Mem, sprite: &Sprite) {
    for (corner, [s, t]) in sprite.corners.iter().zip([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]) {
        for v in [corner.x, corner.y, corner.z] {
            mem.wf32(PIPE, v);
        }
        mem.w32(PIPE, u32::from_be_bytes(sprite.rgba));
        mem.wf32(PIPE, s);
        mem.wf32(PIPE, t);
    }
}

/// Writes the white picture whose alpha `shape` gives, from -1 to 1 each way, in the hardware's 4x4 tiles.
fn write_picture(mem: Mem, at: u32, shape: fn(f32, f32) -> f32) {
    let middle = |i: usize| (i as f32 + 0.5) / (SIDE / 2) as f32 - 1.0;
    let mut to = at;
    for tile in 0..(SIDE / 4) * (SIDE / 4) {
        let (left, top) = (tile % (SIDE / 4) * 4, tile / (SIDE / 4) * 4);
        for pixel in 0..16 {
            let alpha = shape(middle(left + pixel % 4), middle(top + pixel / 4));
            mem.w8(to, (alpha * 255.0 + 0.5) as u8);
            mem.w8(to + 1, 255);
            to += 2;
        }
    }
}

/// Soft and round.
fn puff(x: f32, y: f32) -> f32 {
    let a = (1.0 - x.hypot(y)).clamp(0.0, 1.0);
    a * a * (3.0 - 2.0 * a)
}

/// Four rays from a bright middle.
fn sparkle(x: f32, y: f32) -> f32 {
    let ray = |along: f32, across: f32| (1.0 - across.abs() * 7.0).clamp(0.0, 1.0) * (1.0 - along.abs());
    let middle = (1.0 - x.hypot(y) * 2.5).clamp(0.0, 1.0);
    ray(x, y).max(ray(y, x)).max(middle).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shapes_fade_to_nothing_at_their_edges() {
        for shape in [puff, sparkle] {
            assert!(shape(0.0, 0.0) > 0.99);
            assert_eq!((shape(1.0, 0.0), shape(0.0, -1.0), shape(1.0, 1.0)), (0.0, 0.0, 0.0));
        }
        assert!(sparkle(0.6, 0.0) > 0.3 && sparkle(0.6, 0.6) == 0.0);
    }
}
