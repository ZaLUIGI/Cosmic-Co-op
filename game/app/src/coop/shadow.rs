//! A puppet's shadow: the oval one its player's own game casts for their character, dropped from a little above the
//! player's feet towards the planet.

use sb4_code::at;
use sb4_runtime::{Cpu, Mem, Ps};
use sb4_settings::Character;

use super::matrix::Mtx;
use super::puppet::{call, ram_word};

unsafe extern "Rust" {
    /// `MR::initShadowVolumeOval(actor, size)`.
    safe fn fn_80018b00(c: &mut Cpu);
    /// `ActorShadow::getShadowVolumeDrawer(actor, name)`.
    safe fn fn_800175c0(c: &mut Cpu);
    /// `MR::setShadowDropPositionPtr(actor, name, position)`.
    safe fn fn_80018c20(c: &mut Cpu);
    /// `MR::setShadowDropDirectionPtr(actor, name, direction)`.
    safe fn fn_80018d10(c: &mut Cpu);
    /// `MR::setShadowDropLength(actor, name, length)`.
    safe fn fn_80018e90(c: &mut Cpu);
    /// `MR::onCalcShadow(actor, name)`.
    safe fn fn_80019110(c: &mut Cpu);
}

/// The name `initShadowVolumeOval` gives its shadow.
const OVAL_NAME: u32 = at(0x8065_D238);
/// `ShadowVolumeOval`: half its size.
const OVAL_SIZE: u32 = 0x28;
/// The round one of the game's Yoshi.
const YOSHIS: [f32; 3] = [50.0; 3];
const LENGTH: f64 = 2000.0;
/// How far above the feet it is dropped from.
const LIFT: f32 = 60.0;
/// Where it is dropped from while there is no player to cast it: far below every stage.
const NOWHERE: [f32; 3] = [0.0, -1.0e6, 0.0];

/// A puppet's guest memory here: where the shadow is dropped from, which way, its first size, and what draws it.
const BLOCK_FROM: u32 = 0x00;
const BLOCK_WAY: u32 = 0x0C;
const BLOCK_FIRST_SIZE: u32 = 0x18;
const BLOCK_DRAWER: u32 = 0x24;
pub const BLOCK_SIZE: u32 = 0x28;

pub fn make(c: &mut Cpu, actor: u32, block: u32) {
    hide(c.mem, block);
    write_v3(c.mem, block + BLOCK_FIRST_SIZE, YOSHIS);
    call(c, fn_80018b00, &[actor, block + BLOCK_FIRST_SIZE]);
    call(c, fn_80018c20, &[actor, OVAL_NAME, block + BLOCK_FROM]);
    call(c, fn_80018d10, &[actor, OVAL_NAME, block + BLOCK_WAY]);
    c.f[1] = Ps::s(LENGTH);
    call(c, fn_80018e90, &[actor, OVAL_NAME]);
    call(c, fn_80019110, &[actor, OVAL_NAME]);
    let drawer = call(c, fn_800175c0, &[actor, OVAL_NAME]);
    c.mem.w32(block + BLOCK_DRAWER, drawer);
}

/// Casts it for a player standing at `base`, who is `character` or on a Yoshi.
pub fn place(mem: Mem, block: u32, base: &Mtx, character: Character, on_yoshi: bool) {
    if let Some(drawer) = ram_word(mem, block + BLOCK_DRAWER) {
        write_v3(mem, drawer + OVAL_SIZE, if on_yoshi { YOSHIS } else { crate::costume::shadow(character) });
    }
    let up = [base[1], base[5], base[9]];
    let length = up.iter().map(|v| v * v).sum::<f32>().sqrt();
    let up = if length > 1e-6 { up.map(|v| v / length) } else { [0.0, 1.0, 0.0] };
    let from = std::array::from_fn(|i| base[i * 4 + 3] + up[i] * LIFT);
    write(mem, block, from, up.map(|v| -v));
}

pub fn hide(mem: Mem, block: u32) {
    write(mem, block, NOWHERE, [0.0, -1.0, 0.0]);
}

fn write(mem: Mem, block: u32, from: [f32; 3], way: [f32; 3]) {
    write_v3(mem, block + BLOCK_FROM, from);
    write_v3(mem, block + BLOCK_WAY, way);
}

fn write_v3(mem: Mem, at: u32, v: [f32; 3]) {
    v.into_iter().zip((at..).step_by(4)).for_each(|(v, at)| mem.wf32(at, v));
}
