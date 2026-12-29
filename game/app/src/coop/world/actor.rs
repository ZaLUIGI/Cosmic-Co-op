//! What the shared world reads of a `LiveActor` in game memory.

use sb4_code::at;
use crate::region::DATA_END;
use sb4_runtime::Mem;

use crate::coop::puppet::is_ram;

pub const POSITION: u32 = 0x14;
pub const VELOCITY: u32 = 0x38;
/// The actor's `ModelManager`, and in its model the base matrix (3 by 4 floats).
pub const MODEL_MANAGER: u32 = 0x54;
pub const MODEL_BASE_MATRIX: u32 = 0x24;
pub const MATRIX_SIZE: u32 = 0x30;
/// The actor's spine; in it the nerve it runs and the one it goes to next.
pub const SPINE: u32 = 0x58;
pub const SPINE_NERVE: u32 = 0x04;
pub const SPINE_NEXT: u32 = 0x08;
pub const DEAD: u32 = 0x70;
/// Set while the actor's model is hidden (`MR::hideModel`).
pub const NO_DRAW: u32 = 0x74;
pub const CLIPPED: u32 = 0x77;
/// The actor's sensor keeper.
pub const HIT_SENSORS: u32 = 0x5C;
/// The slots of `appear` and `kill` in an actor's virtual table.
pub const VT_APPEAR: u32 = 0x2C;
pub const VT_KILL: u32 = 0x34;

pub fn is_dead(mem: Mem, actor: u32) -> bool {
    mem.r8(actor + DEAD) != 0
}

pub fn is_clipped(mem: Mem, actor: u32) -> bool {
    mem.r8(actor + CLIPPED) != 0
}

pub fn position(mem: Mem, actor: u32) -> [f32; 3] {
    [0, 4, 8].map(|i| mem.rf32(actor + POSITION + i))
}

pub fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt()
}

/// The nerve a spine goes to next, else the one it runs.
pub fn spine_nerve(mem: Mem, spine: u32) -> u32 {
    if !is_ram(spine, 12) {
        return 0;
    }
    match mem.r32(spine + SPINE_NEXT) {
        0 => mem.r32(spine + SPINE_NERVE),
        next => next,
    }
}

/// The nerve an actor runs now, not the one it is about to go to.
pub fn running_nerve(mem: Mem, actor: u32) -> u32 {
    let spine = mem.r32(actor + SPINE);
    if is_ram(spine, 12) { mem.r32(spine + SPINE_NERVE) } else { 0 }
}

/// An actor with a nerve of its own, a moving enemy or a shot and not a model part: its nerve is an object with a vtable.
pub fn has_nerve(mem: Mem, actor: u32) -> bool {
    let nerve = running_nerve(mem, actor);
    nerve != 0 && is_ram(nerve, 4) && is_ram(mem.r32(nerve), 4)
}

/// Where in the DOL the nerves and their virtual tables are: its data and bss.
const NERVE_MEMORY: std::ops::Range<u32> = at(0x8065_C780)..DATA_END;

/// Whether an address another player sent is a nerve the game can run: an object in the DOL's data, with a vtable there whose first
/// virtual function is a function of the game. Anything else, such as memory the sender wrote to, is refused.
pub fn is_nerve(mem: Mem, addr: u32) -> bool {
    let in_data = |a: u32| a % 4 == 0 && NERVE_MEMORY.contains(&a) && is_ram(a, 4);
    if !in_data(addr) {
        return false;
    }
    let table = mem.r32(addr);
    in_data(table) && is_ram(table, 12) && sb4_runtime::lookup_function(mem.r32(table + 8)).is_some()
}
