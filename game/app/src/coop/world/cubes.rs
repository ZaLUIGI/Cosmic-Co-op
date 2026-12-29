//! The great cubes that roll along a rail and crush who is under them (`Onimasu`). Nothing a player does changes their way, so each game
//! rolls its own and tells where one landed. The game of a player with a higher id waits at a corner, or leaves it early, until its cube
//! lands with theirs.

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::actor::{SPINE, SPINE_NERVE, has_nerve, is_clipped, is_dead};
use super::events::WorldEvent;
use super::placed::{Kind, SIDE_UNKNOWN};
use super::poses::local_player;
use super::{send, with};
use crate::coop::puppet::call;

unsafe extern "Rust" {
    /// `MR::isGalaxyQuickCometAppearInCurrentStage()`.
    safe fn fn_80024ee0(c: &mut Cpu);
}

/// `Onimasu`'s nerves: waiting at a corner, and waiting at one to drop on it once more.
const NERVE_WAIT: u32 = at(0x807D_2D3C);
const NERVE_WAIT_TO_STAMP: u32 = at(0x807D_2D40);
/// Its frames at a corner, those in a Double-Time comet, and the rail point it goes to or stands on.
const WAIT_FRAMES: u32 = 0x94;
const WAIT_FRAMES_QUICK: u32 = 0x9C;
const NEXT_POINT: u32 = 0x11C;
/// The frames a nerve has run.
const SPINE_STEP: u32 = 0x0C;
/// About how long word of a landing is on its way, and how long it holds: a cube out of its player's sight stands still.
const ON_THE_WAY: u64 = 3;
const HOLDS_FOR: u64 = 240;

/// Where another player's cube landed last.
#[derive(Clone, Copy)]
pub struct Landing {
    from: u8,
    corner: u8,
    at: u64,
}

/// The corner a cube stands on, one more once it dropped there a second time: it only grows along the rail.
fn corner(mem: Mem, cube: u32) -> Option<u8> {
    let after_stamp = match mem.r32(mem.r32(cube + SPINE) + SPINE_NERVE) {
        NERVE_WAIT => 1,
        NERVE_WAIT_TO_STAMP => 0,
        _ => return None,
    };
    u8::try_from(mem.r32(cube + NEXT_POINT)).ok()?.checked_mul(2)?.checked_add(after_stamp)
}

/// The frames a cube that stands at `corner` has stood there, set so that it leaves with the other's.
fn stood(step: u32, wait: u32, corner: u8, landing: Landing, now: u64) -> u32 {
    let last = wait.saturating_sub(1);
    if landing.corner == corner {
        let since = u32::try_from(now.saturating_sub(landing.at) + ON_THE_WAY).unwrap_or(last);
        return if step.abs_diff(since) > 1 { since.min(last) } else { step };
    }
    // The next corner is the next number, or the one after it where the cube does not drop twice.
    if matches!(landing.corner.checked_sub(corner), Some(1 | 2)) { step.max(last) } else { step.min(wait / 2) }
}

/// Tells the others where the cubes landed, and keeps those of this player's game in step.
pub(super) fn watch(c: &mut Cpu) {
    if !with(|w| w.stage != 0 && w.placed.actors.values().any(|t| t.kind == Kind::Cube)) {
        return;
    }
    let frames_at = if call(c, fn_80024ee0, &[]) != 0 { WAIT_FRAMES_QUICK } else { WAIT_FRAMES };
    let (mem, now) = (c.mem, crate::warp::frame());
    let landed: Vec<(u32, u8)> = with(|w| {
        let mut landed = Vec::new();
        for (&cube, t) in w.placed.actors.iter_mut().filter(|(_, t)| t.kind == Kind::Cube) {
            if !has_nerve(mem, cube) || is_dead(mem, cube) || is_clipped(mem, cube) {
                continue;
            }
            let Some(corner) = corner(mem, cube) else {
                t.side = SIDE_UNKNOWN;
                continue;
            };
            if t.side != corner {
                t.side = corner;
                landed.push((t.id, corner));
            }
            if let Some(landing) = t.landing.filter(|l| now.saturating_sub(l.at) < HOLDS_FOR) {
                let step_at = mem.r32(cube + SPINE) + SPINE_STEP;
                mem.w32(step_at, stood(mem.r32(step_at), mem.r32(cube + frames_at), corner, landing, now));
            }
        }
        landed
    });
    for (id, corner) in landed {
        send(WorldEvent::CubeLanded { id, corner });
    }
}

/// Another player's cube landed: the one with the lowest id is the one to be in step with.
pub(super) fn apply(from: u8, id: u32, corner: u8) {
    if from >= local_player() {
        return;
    }
    let now = crate::warp::frame();
    with(|w| {
        let Some(cube) = w.placed.actors.values_mut().find(|t| t.id == id && t.kind == Kind::Cube) else { return };
        if cube.landing.is_none_or(|l| from <= l.from || now.saturating_sub(l.at) >= HOLDS_FOR) {
            cube.landing = Some(Landing { from, corner, at: now });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const THERE: Landing = Landing { from: 0, corner: 5, at: 1000 };

    #[test]
    fn at_the_same_corner_it_leaves_with_the_others() {
        assert_eq!(stood(0, 90, 5, THERE, 1030), 33);
        assert_eq!(stood(40, 90, 5, THERE, 1010), 13);
        assert_eq!(stood(33, 90, 5, THERE, 1030), 33);
        assert_eq!(stood(0, 90, 5, THERE, 1200), 89, "the game asks for the very frame it leaves in");
    }

    #[test]
    fn one_corner_behind_it_leaves_at_once_and_elsewhere_it_waits() {
        assert_eq!(stood(10, 90, 3, THERE, 1010), 89);
        assert_eq!(stood(10, 90, 4, THERE, 1010), 89);
        assert_eq!(stood(10, 90, 7, THERE, 1010), 10);
        assert_eq!(stood(50, 90, 7, THERE, 1010), 45);
        assert_eq!(stood(8, 10, 7, THERE, 1010), 5, "some stand only a moment");
    }
}
