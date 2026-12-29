//! Colours that a model's own colour animation sets and a power-up changes: the Rainbow Star's on the
//! costumes whose files have an animation for it, and Toad's spots and vest.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use sb4_cosmic_ui::power_looks::{self, star_hue};
use sb4_runtime::{Cpu, Mem};

use crate::coop::{is_ram, ram_word, read_string};

unsafe extern "Rust" {
    /// `J3DAnmTevRegKey::getTevColorReg(this, index, colour)`.
    safe fn orig_fn_8052ebc0(c: &mut Cpu);
}

/// `LiveActor`: its model manager; in that its colour animation's player, and in that the animation.
const ACTOR_MODEL_MANAGER: u32 = 0x54;
const MANAGER_COLOURS: u32 = 0x04;
const PLAYER_ANIMATION: u32 = 0x04;
/// `J3DAnmTevRegKey`: its colours' names (a `JUTNameTab`) and tables, and in a table which register it is for (u8).
const ANIMATION_NAMES: u32 = 0x24 + 0x04;
const ANIMATION_TABLES: u32 = 0x48;
const TABLE_SIZE: u32 = 0x1C;
const TABLE_REGISTER: u32 = 0x18;
const TOADS_MATERIAL: &str = "Clothes_v";
/// Frames the star takes through all its colours.
const STAR_ROUND: u32 = 36;

#[derive(Clone, Copy, PartialEq)]
pub enum Register {
    Star,
    Toad([i16; 3]),
}

static CHANGED: Mutex<Vec<(u32, Register)>> = Mutex::new(Vec::new());
/// Some animation's colours are changed: every one of the game's asks.
static ANY: AtomicBool = AtomicBool::new(false);
static FRAME: AtomicU32 = AtomicU32::new(0);

pub fn forget() {
    CHANGED.lock().unwrap().clear();
    ANY.store(false, Ordering::Release);
}

pub fn next_frame() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

pub fn frame() -> u32 {
    FRAME.load(Ordering::Relaxed)
}

/// What a player mode sets, for a model that has the star's animation or is Toad.
pub fn register_in(mode: u16, toad: bool) -> Option<Register> {
    if toad { power_looks::toads_register(mode).map(Register::Toad) } else { (mode == power_looks::STAR).then_some(Register::Star) }
}

/// Changes the colours of the animation an actor plays, or leaves them to it again.
pub fn set(mem: Mem, actor: u32, register: Option<Register>) {
    let animation = ram_word(mem, actor + ACTOR_MODEL_MANAGER).and_then(|manager| ram_word(mem, manager + MANAGER_COLOURS)).and_then(|player| ram_word(mem, player + PLAYER_ANIMATION));
    let Some(animation) = animation else { return };
    let mut changed = CHANGED.lock().unwrap();
    changed.retain(|&(known, _)| known != animation);
    changed.extend(register.map(|register| (animation, register)));
    ANY.store(!changed.is_empty(), Ordering::Release);
}

#[unsafe(no_mangle)]
pub fn hle_colour_register(c: &mut Cpu) {
    let (animation, index, colour) = (c.r[3], c.r[4] & 0xFFFF, c.r[5]);
    orig_fn_8052ebc0(c);
    crate::yoshi::colour::shift_form(c.mem, animation, index, colour);
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let Some(register) = CHANGED.lock().unwrap().iter().find(|(known, _)| *known == animation).map(|(_, register)| *register) else { return };
    let to = match register {
        Register::Star => star_hue(frame() as f32 / STAR_ROUND as f32).map(|part| ((part * 0.32 - 0.10) * 255.0).round() as i16),
        Register::Toad(to) => to,
    };
    if register == Register::Star || first_register_of(c.mem, animation, index).is_some_and(|material| material == TOADS_MATERIAL) {
        (0..3).zip(to).for_each(|(i, part)| c.mem.w16(colour + 2 * i, part as u16));
    }
}

/// The table of one of an animation's colours.
pub fn table_of(mem: Mem, animation: u32, index: u32) -> Option<u32> {
    let table = ram_word(mem, animation + ANIMATION_TABLES)? + TABLE_SIZE * index;
    is_ram(table, TABLE_SIZE).then_some(table)
}

/// The material that one of an animation's colours is the first register of, if it is that of any.
pub fn first_register_of(mem: Mem, animation: u32, index: u32) -> Option<String> {
    let table = table_of(mem, animation, index)?;
    let names = ram_word(mem, animation + ANIMATION_NAMES)?;
    let name = names + 4 + 4 * index;
    (mem.r8(table + TABLE_REGISTER) == 0 && is_ram(name, 4)).then(|| read_string(mem, names + u32::from(mem.r16(name + 2)), 31))
}
