//! The Mandibug with a small one on its back: knocking the small one off starts a scene, and only the scene's end makes the big one
//! angry. Each player near it plays that scene in their own game; for one far away it is angry at once.

use std::collections::BTreeSet;

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::events::WorldEvent;
use super::placed::Placed;
use super::{actor, send, with};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `LiveActor::setNerve(this, nerve)`.
    safe fn fn_80237980(c: &mut Cpu);
    /// `MR::startBva(actor, name)` and `MR::startBrk(actor, name)`.
    safe fn fn_8000a040(c: &mut Cpu);
    safe fn fn_8000a010(c: &mut Cpu);
    /// `MR::invalidateCollisionParts(actor)` and `MR::validateCollisionParts(parts)`.
    safe fn fn_80035520(c: &mut Cpu);
    safe fn fn_800354d0(c: &mut Cpu);
}

const NAME: &str = "StinkBugParent";
/// `StinkBugParent`'s nerves of the scene: waiting for it to start, the small one's fall, and the big one's anger.
const NERVE_PREPARE: u32 = at(0x807D_3150);
const NERVE_CHILD_DOWN: u32 = at(0x807D_3154);
const NERVE_ANGER: u32 = at(0x807D_3158);
/// `StinkBugParent`: what it is stood on once it is alone, and whether the small one is still on it.
const LONE_COLLISION: u32 = 0xC8;
const HAS_CHILD: u32 = 0xCC;
/// The names of its animations "ChildDeath" and "Anger".
const ANIM_CHILD_DEATH: u32 = at(0x8069_13E4);
const ANIM_ANGER: u32 = at(0x8069_128C);
/// A player this near to it is on its planet.
const NEAR: f32 = 4000.0;

/// Whether an actor is in the scene: its game must play it out, whatever another's does.
pub(super) fn is_in_scene(mem: Mem, actor: u32) -> bool {
    matches!(actor::spine_nerve(mem, mem.r32(actor + actor::SPINE)), NERVE_PREPARE | NERVE_CHILD_DOWN | NERVE_ANGER)
}

fn is_alone(mem: Mem, actor: u32) -> bool {
    mem.r8(actor + HAS_CHILD) == 0
}

/// The ids of those in the scene here: killed in it, they would never end it.
pub(super) fn in_scene(mem: Mem, placed: &Placed) -> BTreeSet<u32> {
    placed.actors.iter().filter(|(a, t)| t.name == NAME && is_in_scene(mem, **a)).map(|(_, t)| t.id).collect()
}

/// Tells the others when the small one was knocked off here.
pub(super) fn watch(c: &Cpu) {
    let alone: Vec<u32> = with(|w| {
        if w.stage == 0 {
            return Vec::new();
        }
        let mandibugs = w.placed.actors.iter().filter(|(_, t)| t.name == NAME);
        mandibugs.filter(|(a, _)| is_alone(c.mem, **a)).map(|(_, t)| t.id).filter(|&id| w.childless.insert(id)).collect()
    });
    for id in alone {
        send(WorldEvent::ChildDown { id });
    }
}

/// The small one was knocked off in another player's game.
pub(super) fn apply(c: &mut Cpu, id: u32) {
    let Some((mandibug, mario)) = with(|w| {
        w.childless.insert(id);
        let actor = w.placed.actor(id).filter(|a| w.placed.actors[a].name == NAME)?;
        Some((actor, w.mario))
    }) else {
        return;
    };
    let mem = c.mem;
    if is_alone(mem, mandibug) || is_in_scene(mem, mandibug) {
        return;
    }
    let near = actor::distance(actor::position(mem, mandibug), actor::position(mem, mario)) < NEAR;
    if near && !actor::is_dead(mem, mandibug) && crate::coop::bubble::action() == 0 {
        call(c, fn_80237980, &[mandibug, NERVE_PREPARE]);
    } else {
        anger(c, mandibug);
    }
}

/// What the scene leaves behind.
fn anger(c: &mut Cpu, mandibug: u32) {
    c.mem.w8(mandibug + HAS_CHILD, 0);
    call(c, fn_8000a040, &[mandibug, ANIM_CHILD_DEATH]);
    call(c, fn_8000a010, &[mandibug, ANIM_ANGER]);
    call(c, fn_80035520, &[mandibug]);
    let lone = c.mem.r32(mandibug + LONE_COLLISION);
    if is_ram(lone, 4) {
        call(c, fn_800354d0, &[lone]);
    }
}
