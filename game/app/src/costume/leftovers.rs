//! Pieces of Mario that are models of their own, and would be seen in the air beside a costume or on Yoshi.

use std::sync::atomic::Ordering;

use sb4_runtime::{Cpu, Mem};

use super::{MODEL_BASE_MTX, WEARING, WORN};
use crate::coop::{model_of, ram_word};

unsafe extern "Rust" {
    /// `FurCtrl::drawFur(this)`.
    safe fn orig_fn_80027480(c: &mut Cpu);
    /// `CloudMarioHat::calcAndSetBaseMtx(this)`.
    safe fn orig_fn_803da180(c: &mut Cpu);
    /// `MarioHairAndHatModel::calcAndSetBaseMtx(this)`.
    safe fn orig_fn_803ec700(c: &mut Cpu);
}

const MARIO_END: u32 = 0x1100;

/// The Bee's collar would hang in the air where Mario's neck is.
#[unsafe(no_mangle)]
pub fn hle_fur_drawn(c: &mut Cpu) {
    if !is_marios_fur(c.mem, c.r[3]) {
        orig_fn_80027480(c);
    }
}

fn is_marios_fur(mem: Mem, fur: u32) -> bool {
    let worn_by = if WEARING.load(Ordering::Acquire) { WORN.lock().unwrap().as_ref().map(|worn| worn.mario) } else { None };
    let Some(mario) = crate::yoshi::stood_in_player().or(worn_by) else { return false };
    let Some(owner) = ram_word(mem, fur) else { return false };
    owner == mario || (0..MARIO_END / 4).any(|i| mem.r32(mario + 4 * i) == owner)
}

/// The Cloud Flower's cap.
#[unsafe(no_mangle)]
pub fn hle_cloud_cap_placed(c: &mut Cpu) {
    let cap = c.r[3];
    orig_fn_803da180(c);
    shrink(c.mem, cap);
}

/// The cap he waves with a Power Star in his hand, and his hair under it.
#[unsafe(no_mangle)]
pub fn hle_hair_and_cap_placed(c: &mut Cpu) {
    let hair = c.r[3];
    orig_fn_803ec700(c);
    shrink(c.mem, hair);
}

/// The game shows these again every frame, so they are made too small to see.
fn shrink(mem: Mem, actor: u32) {
    if !WEARING.load(Ordering::Acquire) && !crate::yoshi::stands_in() {
        return;
    }
    let Some(model) = model_of(mem, actor) else { return };
    for i in (0..12).filter(|i| i % 4 != 3) {
        mem.w32(model + MODEL_BASE_MTX + 4 * i, 0);
    }
}
