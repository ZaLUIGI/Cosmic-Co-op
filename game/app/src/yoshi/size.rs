//! What the game keeps close to a player of Mario's size, moved out of a longer Yoshi's way.

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::moves::up_of;
use super::{call, give_vector, is_played, powers, state};

unsafe extern "Rust" {
    /// Where the player was, that far back along his way: `(distance, out)`.
    safe fn orig_fn_802deb90(c: &mut Cpu);
    /// `MR::calcScreenPosition(out, position)`.
    safe fn orig_fn_8001c600(c: &mut Cpu);
}

/// Where the little clouds ask for their places behind him, as they follow and as they come.
const CLOUDS_ASK: [u32; 2] = [at(0x8030_AECC), at(0x8030_B0CC)];
const CLOUDS_FURTHER: f32 = 90.0;
/// Where the meter of his flight asks for its place, and how far over his feet that is.
const METER_ASKS: u32 = at(0x804A_0F34);
const METER_UP: f32 = 140.0;

#[unsafe(no_mangle)]
pub fn hle_yoshi_trailed(c: &mut Cpu) {
    if CLOUDS_ASK.contains(&c.lr) && powers::is_cloud() {
        c.f[1].0 += f64::from(CLOUDS_FURTHER);
    }
    orig_fn_802deb90(c);
}

/// The meter has its place beside Mario's head, where Yoshi has his face.
#[unsafe(no_mangle)]
pub fn hle_yoshi_metered(c: &mut Cpu) {
    let (mem, at) = (c.mem, c.r[4]);
    if c.lr == METER_ASKS && is_played() && Mem::is_ram(at, 12) && let Some(up) = up_of(mem, state().actor) {
        let over = std::array::from_fn(|i| mem.rf32(at + 4 * i as u32) + METER_UP * up[i]);
        let (out, link) = (c.r[3], c.lr);
        let over = give_vector(c, over);
        c.r[1] -= 128;
        call(c, orig_fn_8001c600, &[out, over]);
        c.r[1] += 128;
        c.lr = link;
        return;
    }
    orig_fn_8001c600(c);
}
