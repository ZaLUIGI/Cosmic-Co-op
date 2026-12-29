//! Checkpoint flags: touching one sets the restart point, and everyone in the stage gets that restart point. The flag shows as
//! taken for them too.

use sb4_code::at;
use sb4_runtime::Cpu;

use super::events::WorldEvent;
use super::{notice, send, who, with, with_scratch};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `MR::setRestartMarioNo(id)`: the restart point, as a `JMapIdInfo` (id, then zone).
    safe fn orig_fn_800251e0(c: &mut Cpu);
    /// `MR::getStageDataHolder()`, the holder of a zone in it, and `StageDataHolder::makeMarioJMapInfoIter(this, id)`.
    safe fn fn_8045cc10(c: &mut Cpu);
    safe fn fn_8045c060(c: &mut Cpu);
    safe fn fn_8045c370(c: &mut Cpu);
    /// `RestartObj::changeTexture(this, taken)`.
    safe fn fn_802f1f20(c: &mut Cpu);
    /// `LiveActor::setNerve(this, nerve)`.
    safe fn fn_80237980(c: &mut Cpu);
}

const FLAG: &str = "RestartObj";
/// `RestartObj`: the `JMapIdInfo` it sets as the restart point.
const FLAG_ID: u32 = 0x90;
const ZONE: u32 = 4;
/// The nerve of a flag that was taken.
const NERVE_TAKEN: u32 = at(0x807D_4248);

#[unsafe(no_mangle)]
pub fn hle_world_checkpoint(c: &mut Cpu) {
    let id = c.r[3];
    if crate::coop::active() && is_ram(id, 8) {
        let (flag, zone) = (c.mem.r32(id), c.mem.r32(id + ZONE));
        if crate::coop::party::in_round() {
            // In a round a flag is a place to return to, and no one else's restart point.
            crate::coop::party::note_flag(c.mem, with(|w| w.mario), flag, zone);
        } else {
            send(WorldEvent::Checkpoint { id: flag, zone });
        }
    }
    orig_fn_800251e0(c);
}

/// Whether the stage has a start point for the `JMapIdInfo` at `id`: a player who came back to one it has not would be nowhere.
fn is_start(c: &mut Cpu, id: u32) -> bool {
    let stage = call(c, fn_8045cc10, &[]);
    if !is_ram(stage, 4) {
        return false;
    }
    let zone = c.mem.r32(id + ZONE);
    call(c, fn_8045c060, &[stage, zone]) != 0 && call(c, fn_8045c370, &[stage, id]) != 0
}

/// Another player's checkpoint is this player's too.
pub(super) fn apply(c: &mut Cpu, from: u8, id: u32, zone: u32) {
    if crate::coop::party::in_round() {
        return;
    }
    let set = with_scratch(c, |c, at| {
        c.mem.w32(at, id);
        c.mem.w32(at + ZONE, zone);
        let known = is_start(c, at);
        if known {
            call(c, orig_fn_800251e0, &[at]);
        }
        known
    });
    if !set {
        return;
    }
    let flags: Vec<u32> = with(|w| w.placed.actors.iter().filter(|(_, t)| t.name == FLAG).map(|(&actor, _)| actor).collect());
    for flag in flags {
        let info = c.mem.r32(flag + FLAG_ID);
        if is_ram(info, 8) && c.mem.r32(info) == id && c.mem.r32(info + ZONE) == zone {
            call(c, fn_802f1f20, &[flag, 1]);
            call(c, fn_80237980, &[flag, NERVE_TAKEN]);
        }
    }
    notice(&format!("{} reached a checkpoint", who(from)));
}
