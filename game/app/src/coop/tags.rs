//! Where the other players' name tags go on the screen.

use sb4_render::name_tags::{NameTag, TagRole};
use sb4_runtime::{Cpu, Mem};
use sb4_settings::Portrait;

use super::matrix::{self, Mtx};
use super::party;
use super::puppet::call;

unsafe extern "Rust" {
    /// `MR::calcScreenPosition(TVec2f*, const TVec3f&)`: whether the point is in front.
    safe fn fn_8001c600(c: &mut Cpu);
    /// `MR::getScreenWidth()` and `MR::getScreenHeight()`.
    safe fn fn_80058560(c: &mut Cpu);
    safe fn fn_8001c5f0(c: &mut Cpu);
    /// `MR::getCameraViewMtx()`.
    safe fn fn_8001cd10(c: &mut Cpu);
}

/// Guest memory for the point asked about and its place on the screen.
const BLOCK_POINT: u32 = 0x00;
const BLOCK_SCREEN: u32 = 0x0C;
pub const BLOCK_SIZE: u32 = 0x14;

/// How far over Mario's feet his tag points.
const HEIGHT: f32 = 150.0;
/// How far a bubble reaches from its middle, at Mario's size.
const BUBBLE: f32 = 110.0;
/// What of half the picture's height is seen at a distance of 1.
const VIEW: f32 = 0.4142;
/// How far off the picture a player behind the camera counts as.
const BEHIND: f32 = 10.0;

/// The matrix that takes the world to what the camera sees.
pub fn camera_view(c: &mut Cpu) -> Mtx {
    let at = call(c, fn_8001cd10, &[]);
    matrix::read(c.mem, at)
}

/// The tag of the player standing at `base`, or in the middle of a bubble this big, seen by the one at `from`.
pub fn tag(c: &mut Cpu, block: u32, name: String, face: Portrait, base: &Mtx, bubble: Option<f32>, from: [f32; 3]) -> Option<NameTag> {
    if party::hides_tag(&name) {
        return None;
    }
    let role = match party::tag_role(&name) {
        sb4_coop::party::Role::None => TagRole::None,
        sb4_coop::party::Role::Seeker => TagRole::Seeker,
        sb4_coop::party::Role::Hider => TagRole::Hider,
    };
    let mem: Mem = c.mem;
    let over = if bubble.is_some() { 0.0 } else { HEIGHT * face.character.height() };
    let head: [f32; 3] = std::array::from_fn(|row| base[row * 4 + 3] + base[row * 4 + 1] * over);
    for (i, v) in head.iter().enumerate() {
        mem.wf32(block + BLOCK_POINT + 4 * i as u32, *v);
    }
    let in_front = call(c, fn_8001c600, &[block + BLOCK_SCREEN, block + BLOCK_POINT]) & 0xFF != 0;
    let [width, height] = [call(c, fn_80058560, &[]) as f32, call(c, fn_8001c5f0, &[]) as f32];
    let view = camera_view(c);
    let along = |row: usize| (0..3).map(|i| view[row * 4 + i] * head[i]).sum::<f32>() + view[row * 4 + 3];
    let lift = bubble.map_or(0.0, |scale| (BUBBLE * scale / (-along(2)).max(60.0) / VIEW / 2.0).clamp(0.02, 0.45));
    let at = if in_front {
        [mem.rf32(block + BLOCK_SCREEN) / width * 2.0 - 1.0, mem.rf32(block + BLOCK_SCREEN + 4) / height * 2.0 - 1.0]
    } else {
        let way = [along(0) * height / width, -along(1)];
        let most = way[0].abs().max(way[1].abs());
        if most > 0.0 { way.map(|v| v / most * BEHIND) } else { [0.0, BEHIND] }
    };
    let distance = (0..3).map(|i| (base[i * 4 + 3] - from[i]).powi(2)).sum::<f32>().sqrt();
    at.iter().all(|v| v.is_finite()).then_some(NameTag { name, face, at, distance, lift, role })
}
