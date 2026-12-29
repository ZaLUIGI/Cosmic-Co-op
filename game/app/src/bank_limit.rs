//! The Star Bit bank holds 65,535. The save keeps it in 16 bits and the game clamps it to 9,999 where
//! it reads and writes it; the three functions here skip the clamp. The bank screen's own four
//! comparisons are changed by `patch` lines in sb4.cfg.

use sb4_runtime::{Cpu, Mem};

unsafe extern "Rust" {
    safe fn orig_fn_804de9d0(c: &mut Cpu);
    safe fn orig_fn_804dea50(c: &mut Cpu);
    safe fn orig_fn_804de9f0(c: &mut Cpu);
}

const MOST: u32 = 0xffff;
/// Where the system save file points at its bank data.
const BANK_POINTER: u32 = 0x18;
/// The bank data: what the bank holds, then the most it has held.
const HELD: u32 = 0;
const HELD_MOST: u32 = 2;

/// The bank data of the save in r3, if it points at RAM.
fn bank_data(c: &Cpu) -> Option<u32> {
    let save = c.r[3];
    if !Mem::is_ram(save.wrapping_add(BANK_POINTER), 4) {
        return None;
    }
    let data = c.mem.r32(save + BANK_POINTER);
    Mem::is_ram(data, 4).then_some(data)
}

/// What the bank holds.
#[unsafe(no_mangle)]
pub fn hle_bank_held(c: &mut Cpu) {
    match bank_data(c) {
        Some(data) => c.r[3] = c.mem.r16(data + HELD) as u32,
        None => orig_fn_804de9d0(c),
    }
}

/// The most the bank has held.
#[unsafe(no_mangle)]
pub fn hle_bank_most(c: &mut Cpu) {
    match bank_data(c) {
        Some(data) => c.r[3] = c.mem.r16(data + HELD_MOST) as u32,
        None => orig_fn_804dea50(c),
    }
}

/// Sets what the bank holds (r4), and the most it has held if that is more.
#[unsafe(no_mangle)]
pub fn hle_bank_set(c: &mut Cpu) {
    let Some(data) = bank_data(c) else {
        return orig_fn_804de9f0(c);
    };
    let held = (c.r[4] as i32).clamp(0, MOST as i32) as u16;
    c.mem.w16(data + HELD, held);
    if c.mem.r16(data + HELD_MOST) < held {
        c.mem.w16(data + HELD_MOST, held);
    }
}
