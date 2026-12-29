//! Flip panels (Fiery Flotilla's): one turned yellow by anyone is yellow for everyone. A panel is told by which side is up, read
//! from its nerve, not by anything it calls.

use sb4_code::at;
use sb4_runtime::Cpu;

use super::events::WorldEvent;
use super::placed::{Kind, SIDE_UNKNOWN};
use super::{World, send, with};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `MR::invalidateClipping(actor)`.
    safe fn fn_80031a10(c: &mut Cpu);
    /// `LiveActor::setNerve(this, nerve)`.
    safe fn fn_80237980(c: &mut Cpu);
}

/// `NrvFlipPanel`'s nerves: landing on the front and the back, resting on them.
const NERVE_FRONT_LAND: u32 = at(0x807D_3B08);
const NERVE_BACK_LAND: u32 = at(0x807D_3B0C);
const NERVE_FRONT: u32 = at(0x807D_3B10);
const NERVE_BACK: u32 = at(0x807D_3B14);

const SIDE_FRONT: u8 = 0;
const SIDE_YELLOW: u8 = 1;

/// `LiveActor`: its spine; in it the nerve it runs and the one it goes to next.
const ACTOR_SPINE: u32 = 0x58;
const SPINE_NERVE: u32 = 0x04;
const SPINE_NEXT: u32 = 0x08;
const ACTOR_DEAD: u32 = 0x70;
/// `FlipPanel`: set while a flip is held, so a player standing on it does not turn it again until they step off.
const PANEL_PRESSED: u32 = 0xD8;
/// Frames in which an applied flip's own nerve changes are not told.
const QUIET_FRAMES: u8 = 30;

fn side_of(nerve: u32) -> u8 {
    match nerve {
        NERVE_BACK_LAND | NERVE_BACK => SIDE_YELLOW,
        NERVE_FRONT_LAND | NERVE_FRONT => SIDE_FRONT,
        _ => SIDE_UNKNOWN,
    }
}

/// The nerve an actor goes to next, else the one it runs.
fn nerve_of(c: &Cpu, actor: u32) -> u32 {
    let spine = c.mem.r32(actor + ACTOR_SPINE);
    if !is_ram(spine, 12) {
        return 0;
    }
    match c.mem.r32(spine + SPINE_NEXT) {
        0 => c.mem.r32(spine + SPINE_NERVE),
        next => next,
    }
}

/// Looks at every panel, and tells the others of the ones that turned.
pub(super) fn watch(c: &Cpu) {
    let turned: Vec<(u32, u8)> = with(|w| {
        if w.stage == 0 {
            return Vec::new();
        }
        let mut turned = Vec::new();
        for (&actor, panel) in w.placed.actors.iter_mut().filter(|(_, t)| t.kind == Kind::Panel) {
            if panel.quiet > 0 {
                panel.quiet -= 1;
                continue;
            }
            let side = side_of(nerve_of(c, actor));
            if side == SIDE_UNKNOWN || side == panel.side {
                continue;
            }
            if panel.side != SIDE_UNKNOWN {
                turned.push((panel.id, side));
            }
            panel.side = side;
        }
        turned
    });
    for (id, side) in turned {
        send(WorldEvent::PanelFlip { id, side });
    }
}

/// The ids of the panels of this stage that are yellow.
pub(super) fn yellow_in(world: &World) -> Vec<u32> {
    world.placed.actors.values().filter(|t| t.kind == Kind::Panel && t.side == SIDE_YELLOW).map(|t| t.id).collect()
}

/// Turns a panel another player turned: its landing nerve does the turn, the sound and the group's count.
pub(super) fn apply(c: &mut Cpu, id: u32, side: u8) {
    let Some(actor) = with(|w| w.placed.actor(id)) else { return };
    if c.mem.r8(actor + ACTOR_DEAD) != 0 || side_of(nerve_of(c, actor)) == side {
        return;
    }
    let settled = with(|w| {
        let panel = w.placed.actors.get_mut(&actor)?;
        if panel.side == side {
            return None;
        }
        panel.side = side;
        panel.quiet = QUIET_FRAMES;
        Some(())
    });
    if settled.is_none() {
        return;
    }
    // A player standing on it here must not turn it back at once.
    c.mem.w8(actor + PANEL_PRESSED, 1);
    call(c, fn_80031a10, &[actor]);
    call(c, fn_80237980, &[actor, if side == SIDE_YELLOW { NERVE_BACK_LAND } else { NERVE_FRONT_LAND }]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_is_told_by_the_nerve_it_lands_or_rests_in() {
        assert_eq!(side_of(NERVE_BACK_LAND), SIDE_YELLOW);
        assert_eq!(side_of(NERVE_BACK), SIDE_YELLOW);
        assert_eq!(side_of(NERVE_FRONT_LAND), SIDE_FRONT);
        assert_eq!(side_of(NERVE_FRONT), SIDE_FRONT);
        assert_eq!(side_of(0x807D_3B18), SIDE_UNKNOWN);
    }
}
