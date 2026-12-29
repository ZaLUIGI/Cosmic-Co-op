//! A model as clear ice, or as faint as a ghost: its materials let what is behind them through, and the game draws it
//! with the see-through things.

use std::collections::HashMap;
use std::sync::Mutex;

use sb4_runtime::{Cpu, Mem};

use crate::coop::{MODEL_DATA, is_ram, ram_word};

unsafe extern "Rust" {
    /// `DrawBuffer::DrawBuffer(this, model)`: what draws every model made from one file.
    safe fn orig_fn_804af450(c: &mut Cpu);
}

/// `J3DModelData`: its materials' count (u16) and table.
const DATA_MATERIAL_COUNT: u32 = 0x5C;
const DATA_MATERIALS: u32 = 0x60;
/// `J3DMaterial`: its display list. That one's two copies of its commands, and their size.
const MATERIAL_DISPLAY_LIST: u32 = 0x48;
const LIST_COPIES: [u32; 2] = [0x00, 0x04];
const LIST_SIZE: u32 = 0x08;
const LONGEST_LIST: u32 = 0x4000;
const MOST_MATERIALS: u32 = 64;
/// `DrawBuffer`: how many of its materials are drawn with the solid things.
const BUFFER_SOLID: u32 = 0x20;

/// The graphics chip's register for blending, and those that choose each stage's constant colours.
const BLEND: u8 = 0x41;
const CONSTANTS: std::ops::RangeInclusive<u8> = 0xF6..=0xFD;
/// Every other one of these is how a stage makes its alpha; and what alpha is drawn at all.
const STAGES: std::ops::RangeInclusive<u8> = 0xC0..=0xDF;
const ALPHA_TEST: u8 = 0xF3;
/// The constants for three quarters and for a quarter.
const THREE_QUARTERS: u32 = 2;
const QUARTER: u32 = 6;

/// How a model is seen through.
#[derive(Clone, Copy, PartialEq)]
pub enum Clear {
    /// As its materials have it, with three quarters where they ask for a constant.
    Ice,
    /// All of it alike, and only just.
    Ghost,
}

struct Changed {
    /// What each changed byte was.
    bytes: Vec<(u32, u8)>,
    buffer: u32,
    solid: u32,
}

/// What draws each model file, by its data, and the files that are ice now.
static BUFFERS: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);
static ICE: Mutex<Option<HashMap<u32, Changed>>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub fn hle_draw_buffer_made(c: &mut Cpu) {
    let (buffer, model) = (c.r[3], c.r[4]);
    orig_fn_804af450(c);
    if let Some(data) = ram_word(c.mem, model + MODEL_DATA) {
        BUFFERS.lock().unwrap().get_or_insert_default().insert(data, buffer);
    }
}

/// The files may outlive their models, and are put back as they were.
pub fn end(mem: Mem) {
    for (_, changed) in ICE.lock().unwrap().take().unwrap_or_default() {
        put_back(mem, &changed);
    }
}

/// The scene is over, and all that drew its models with it.
pub fn scene_gone() {
    *BUFFERS.lock().unwrap() = None;
}

pub fn set(mem: Mem, model: u32, clear: Option<Clear>) {
    let Some(data) = ram_word(mem, model + MODEL_DATA) else { return };
    let mut ice = ICE.lock().unwrap();
    let ice = ice.get_or_insert_default();
    let Some(how) = clear else {
        if let Some(changed) = ice.remove(&data) {
            put_back(mem, &changed);
        }
        return;
    };
    if !ice.contains_key(&data) {
        let buffer = BUFFERS.lock().unwrap().as_ref().and_then(|buffers| buffers.get(&data).copied());
        ice.extend(buffer.and_then(|buffer| Some((data, change(mem, data, buffer, how)?))));
    }
}

fn put_back(mem: Mem, changed: &Changed) {
    changed.bytes.iter().rev().for_each(|&(at, byte)| mem.w8(at, byte));
    mem.w32(changed.buffer + BUFFER_SOLID, changed.solid);
}

fn change(mem: Mem, data: u32, buffer: u32, how: Clear) -> Option<Changed> {
    let materials = ram_word(mem, data + DATA_MATERIALS)?;
    let count = u32::from(mem.r16(data + DATA_MATERIAL_COUNT)).min(MOST_MATERIALS);
    let lists = (0..count).filter_map(|i| ram_word(mem, ram_word(mem, materials + 4 * i)? + MATERIAL_DISPLAY_LIST));
    let mut bytes = Vec::new();
    for list in lists {
        let size = mem.r32(list + LIST_SIZE);
        let copies = LIST_COPIES.into_iter().filter_map(|copy| ram_word(mem, list + copy));
        for commands in copies.filter(|&commands| size <= LONGEST_LIST && is_ram(commands, size)) {
            clear_list(mem, commands, commands + size, how, &mut bytes);
        }
    }
    let solid = mem.r32(buffer + BUFFER_SOLID);
    mem.w32(buffer + BUFFER_SOLID, 0);
    Some(Changed { bytes, buffer, solid })
}

/// Changes a material's commands: blended over what is behind, with another constant alpha for each stage.
fn clear_list(mem: Mem, mut at: u32, end: u32, how: Clear, bytes: &mut Vec<(u32, u8)>) {
    let ghost = how == Clear::Ghost;
    let constant = if ghost { QUARTER } else { THREE_QUARTERS };
    while at + 5 <= end {
        let command = mem.r8(at);
        if command == 0x61 {
            let was = mem.r32(at + 1);
            let value = match (was >> 24) as u8 {
                BLEND => (was & 0xFF00_001C) | 1 | 5 << 5 | 4 << 8,
                register if CONSTANTS.contains(&register) => (was & !(0x1F << 9 | 0x1F << 19)) | constant << 9 | constant << 19,
                // Nothing but the constant.
                register if ghost && STAGES.contains(&register) && register % 2 == 1 => (was & 0xFFC0_000F) | 1 << 19 | 0xFFE0,
                ALPHA_TEST if ghost => (was & 0xFF00_0000) | 7 << 16 | 7 << 19,
                _ => was,
            };
            if value != was {
                bytes.extend((1..=4).map(|i| (at + i, mem.r8(at + i))));
                mem.w32(at + 1, value);
            }
        }
        at += match command {
            0x00 => 1,
            0x08 => 6,
            0x10 => 9 + 4 * u32::from(mem.r16(at + 1)),
            0x61 | 0x20 | 0x28 | 0x30 | 0x38 => 5,
            _ => return,
        };
    }
}
