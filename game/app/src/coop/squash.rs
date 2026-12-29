//! Squashed flat. The game takes six health points for it and leaves the player flat until the stage starts again. With others in the
//! stage that is too much: a Whomp's squash costs one point, and he is up again once nothing is on him. A squash that ends in a bubble,
//! or comes in one, leaves nothing behind.

use sb4_code::at;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use sb4_runtime::{Cpu, Mem};

use super::bubble;
use super::bump::V3;
use super::puppet::{call, is_ram, ram_word};

unsafe extern "Rust" {
    safe fn orig_fn_803b95c0(c: &mut Cpu);
    /// `MR::endStarPointerMode(owner)`.
    safe fn fn_8005e4b0(c: &mut Cpu);
    /// `MR::getFirstPolyOnLineToMap(hit, triangle, start, line)`.
    safe fn fn_80037e30(c: &mut Cpu);
}

/// `MarioActor`: health, the nerve a death sets for later and its frames, the frames left flattened, what flattens him and whether
/// his animation stays as it is.
const LIFE: u32 = 0x6B0;
const LATER_NERVE: u32 = 0x54C;
const LATER_STEPS: u32 = 0x550;
const FLAT: u32 = 0x6BC;
const FLAT_BY: u32 = 0x6C8;
const KEEPS_ANIMATION: u32 = 0xFB8;
const POSITION: u32 = 0x14;
const GRAVITY: u32 = 0x5A0;
const ACTOR_MARIO: u32 = 0x584;
/// `Mario`: the part of him a death turns off, and the triangles he touches (ground, ceiling and walls).
const TURNED_OFF: u32 = 0x138;
const IS_OFF: u32 = 0x2C;
const TOUCHED: [u32; 4] = [0x460, 0x4C4, 0x4C8, 0x4CC];
const TRIANGLE_SENSOR: u32 = 0x08;
const SENSOR_HOST: u32 = 0x24;

/// The classes of a Whomp's solid parts, the King's or a small one's: those he squashes with, and the others.
const PRESSING_PART: u32 = at(0x8066_C700);
const SOLID_PART: u32 = at(0x8066_C690);
/// How far over the player a Whomp lying on him is looked for: more than the King is thick.
const THICKNESS: f32 = 600.0;
/// Something above him: he stays flat for as long as it is there.
const FROM_ABOVE: u32 = 0;
/// How long he stays flat once it is gone.
const FLAT_FRAMES: u32 = 45;

/// A Whomp's squash is under way: one point, and whether it was taken.
static ONE_POINT: AtomicBool = AtomicBool::new(false);
static TAKEN: AtomicBool = AtomicBool::new(false);
/// Flat from a Whomp's squash.
static HELD: AtomicBool = AtomicBool::new(false);

/// Whether a loss of health is one of those that a squash no longer takes.
pub(super) fn spares() -> bool {
    ONE_POINT.load(Relaxed) && TAKEN.swap(true, Relaxed)
}

fn is_by_whomp(mem: Mem, actor: u32) -> bool {
    let Some(mario) = ram_word(mem, actor + ACTOR_MARIO) else { return false };
    TOUCHED.iter().any(|&touched| {
        ram_word(mem, mario + touched).and_then(|triangle| class_of(mem, triangle)) == Some(PRESSING_PART)
    })
}

/// The class of the actor whose collision a triangle is.
fn class_of(mem: Mem, triangle: u32) -> Option<u32> {
    let sensor = ram_word(mem, triangle + TRIANGLE_SENSOR)?;
    ram_word(mem, sensor + SENSOR_HOST).map(|host| mem.r32(host))
}

/// Whether a Whomp lies on the player: the first thing met on the way down to him.
fn is_under_whomp(c: &mut Cpu, actor: u32) -> bool {
    const ROOM: u32 = 0x100;
    let mem = c.mem;
    let up = (-V3::read(mem, actor + GRAVITY)).norm_or(V3::Y);
    c.r[1] -= ROOM;
    let (hit, start, line, triangle) = (c.r[1] + 0x10, c.r[1] + 0x20, c.r[1] + 0x30, c.r[1] + 0x40);
    (V3::read(mem, actor + POSITION) + up * THICKNESS).write(mem, start);
    (up * -THICKNESS).write(mem, line);
    let met = call(c, fn_80037e30, &[hit, triangle, start, line]) & 0xFF != 0;
    let class = met.then(|| class_of(mem, triangle)).flatten();
    c.r[1] += ROOM;
    matches!(class, Some(PRESSING_PART | SOLID_PART))
}

/// Once a frame: flat for as long as the Whomp lies on him.
pub(super) fn frame(c: &mut Cpu, actor: u32) {
    if !HELD.load(Relaxed) {
        return;
    }
    if !is_ram(actor + FLAT, 4) || c.mem.r32(actor + FLAT) == 0 {
        HELD.store(false, Relaxed);
    } else if is_under_whomp(c, actor) {
        c.mem.w32(actor + FLAT, FLAT_FRAMES);
    }
}

/// `MarioActor::setPress(kind, frames)`.
#[unsafe(no_mangle)]
pub fn hle_coop_squashed(c: &mut Cpu) {
    let (mem, actor) = (c.mem, c.r[3]);
    if !super::active() || !is_ram(actor + KEEPS_ANIMATION, 4) {
        orig_fn_803b95c0(c);
        return;
    }
    if bubble::is_safe() {
        return;
    }
    let was_flat = mem.r32(actor + FLAT) != 0;
    let by_whomp = is_by_whomp(mem, actor);
    ONE_POINT.store(by_whomp, Relaxed);
    TAKEN.store(false, Relaxed);
    orig_fn_803b95c0(c);
    ONE_POINT.store(false, Relaxed);
    if was_flat || (mem.r32(actor + FLAT) == 0 && !bubble::is_safe()) {
        return;
    }
    if bubble::is_safe() {
        lives_on(c, actor, 0);
    } else if by_whomp && mem.r32(actor + LIFE) != 0 {
        lives_on(c, actor, FLAT_FRAMES);
        mem.w32(actor + FLAT_BY, FROM_ABOVE);
        HELD.store(true, Relaxed);
    }
}

/// Takes back what a squash readies for a death.
fn lives_on(c: &mut Cpu, actor: u32, flat: u32) {
    let mem = c.mem;
    mem.w32(actor + FLAT, flat);
    mem.w32(actor + LATER_NERVE, 0);
    mem.w16(actor + LATER_STEPS, 0);
    mem.w8(actor + KEEPS_ANIMATION, 0);
    if let Some(part) = ram_word(mem, actor + ACTOR_MARIO).and_then(|mario| ram_word(mem, mario + TURNED_OFF)) {
        mem.w8(part + IS_OFF, 0);
    }
    call(c, fn_8005e4b0, &[actor]);
}
