//! The blocks a ground pound moves (Puzzle Plank's): each slides between two ends in steps, and one moved by anyone moves the same way
//! for everyone.

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::actor::has_nerve;
use super::events::WorldEvent;
use super::placed::{Kind, SIDE_UNKNOWN};
use super::poses::local_player;
use super::{World, send, with};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `MR::invalidateClipping(actor)`.
    safe fn fn_80031a10(c: &mut Cpu);
    /// `LiveActor::setNerve(this, nerve)`.
    safe fn fn_80237980(c: &mut Cpu);
}

/// `HipDropMoveBlock`'s nerve in which it slides to its step.
const NERVE_MOVE: u32 = at(0x807D_3C50);
/// `HipDropMoveBlock`: its `MoveBlockFunction`; in it the last step, the one it goes to, and whether that is onwards or back.
const MOVER: u32 = 0x90;
const LAST_STEP: u32 = 0x6C;
const STEP: u32 = 0x70;
const ONWARDS: u32 = 0x74;
/// Frames in which a player with a higher id may have moved a block without knowing it was moved here.
const OWN_MOVE_FRAMES: u8 = 60;

fn mover(mem: Mem, actor: u32) -> Option<u32> {
    let mover = mem.r32(actor + MOVER);
    (has_nerve(mem, actor) && is_ram(mover, ONWARDS + 1)).then_some(mover)
}

/// Looks at every block, and tells the others of the ones that were moved.
pub(super) fn watch(c: &Cpu) {
    let moved: Vec<(u32, u8)> = with(|w| {
        if w.stage == 0 {
            return Vec::new();
        }
        let mut moved = Vec::new();
        for (&actor, block) in w.placed.actors.iter_mut().filter(|(_, t)| t.kind == Kind::Block) {
            block.quiet = block.quiet.saturating_sub(1);
            let Some(mover) = mover(c.mem, actor) else { continue };
            let step = c.mem.r32(mover + STEP) as u8;
            if block.side != SIDE_UNKNOWN && block.side != step {
                block.quiet = OWN_MOVE_FRAMES;
                moved.push((block.id, step));
            }
            block.side = step;
        }
        moved
    });
    for (id, step) in moved {
        send(WorldEvent::BlockStep { id, step });
    }
}

/// The blocks of this stage that are not at their first step.
pub(super) fn moved_in(world: &World) -> Vec<(u32, u8)> {
    let blocks = world.placed.actors.values().filter(|t| t.kind == Kind::Block);
    blocks.filter(|t| t.side != SIDE_UNKNOWN && t.side != 0).map(|t| (t.id, t.side)).collect()
}

/// Slides a block to the step another player moved it to.
pub(super) fn apply(c: &mut Cpu, from: u8, id: u32, step: u8) {
    let Some(actor) = with(|w| w.placed.actor(id)) else { return };
    let mem = c.mem;
    let Some(mover) = mover(mem, actor) else { return };
    let (now, last) = (mem.r32(mover + STEP), mem.r32(mover + LAST_STEP));
    let to = u32::from(step);
    if to == now || to > last {
        return;
    }
    let takes_it = with(|w| {
        let Some(block) = w.placed.actors.get_mut(&actor).filter(|t| t.kind == Kind::Block) else { return false };
        if keeps_own_move(block.quiet, local_player(), from, now.abs_diff(to)) {
            return false;
        }
        block.side = step;
        true
    });
    if !takes_it {
        return;
    }
    mem.w32(mover + STEP, to);
    mem.w8(mover + ONWARDS, u8::from(to > now));
    call(c, fn_80031a10, &[actor]);
    call(c, fn_80237980, &[actor, NERVE_MOVE]);
}

/// Of two moves made at once the lower id's stands. They started from the same step, so they do not end one step apart: a move that does
/// was made after this one.
fn keeps_own_move(quiet: u8, me: u8, from: u8, apart: u32) -> bool {
    quiet > 0 && me < from && apart != 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_two_moves_at_once_the_lower_ids_stands_for_both() {
        assert!(keeps_own_move(10, 0, 1, 2));
        assert!(!keeps_own_move(10, 1, 0, 2));
        assert!(!keeps_own_move(0, 0, 1, 2), "moved here long ago");
        assert!(!keeps_own_move(10, 0, 1, 1), "moved on from where this one left it");
    }
}
