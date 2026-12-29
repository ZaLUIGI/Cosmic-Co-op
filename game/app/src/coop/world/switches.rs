//! Stage switches: every switch the game turns on or off (doors, bridges, launch stars, the Flip-Swap panels' spin areas) is turned
//! for everyone in the stage, and so is each of the galaxy's global bits.
//!
//! Some switches stay each player's own: those a switch area turns on while someone stands in it (shared, two players in different
//! places would turn it back and forth), those the music, a timer or other switches set in step on every copy, and the one a star
//! bit crystal sets when it breaks. A boss arena's switch is a switch area's too, or a timer's that one set off, so it stays each
//! player's own.

use crate::region::span;
use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering};

use sb4_runtime::Cpu;

use super::events::{SwitchKey, WorldEvent};
use super::placed::Entry;
use super::{send, with, with_scratch};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `StageSwitchFunction::onSwitchBySwitchIdInfo(info)` and `offSwitchBySwitchIdInfo(info)`.
    safe fn orig_fn_8026a630(c: &mut Cpu);
    safe fn orig_fn_8026a6a0(c: &mut Cpu);
    /// `StageSwitchFunction::onGlobalSwitchById(bit)`.
    safe fn orig_fn_8026a770(c: &mut Cpu);
    /// `MR::getSceneObjHolder()`, `SceneObjHolder::getObj(this, id)` and `StageSwitchContainer::getZoneSwitch(this, info)`.
    safe fn fn_8045a970(c: &mut Cpu);
    safe fn fn_80459a00(c: &mut Cpu);
    safe fn fn_8026a260(c: &mut Cpu);
    /// `StarPieceCluster::exeBreak(this)`.
    safe fn orig_fn_80314f40(c: &mut Cpu);
    /// `InfernoMarioGenerator::init(this, iter)`: the Cosmic Clone generator.
    safe fn orig_fn_80382160(c: &mut Cpu);
}

/// The code of the switch area, whose switches follow where each player stands.
const SWITCH_AREA: Range<u32> = span(0x8007_69A0..0x8007_6CDC);
/// The code of the switch that a timer turns on once.
const TIMER_SWITCH: Range<u32> = span(0x8026_B1A0..0x8026_B380);
/// The code of what sets switches in step on every copy: the music's, the timers', the cumulative timer area's, the synchronizer's,
/// and the blocks that switch on a timer.
const IN_STEP: [Range<u32>; 5] =
    [span(0x8026_9770..0x8026_9C78), span(0x8026_6AE0..0x8026_6D68), span(0x8007_3DF0..0x8007_3F5C), span(0x8026_AA30..0x8026_AC08), span(0x802F_0E80..0x802F_14DC)];

/// A `SwitchIdInfo`: the `JMapIdInfo` it points to (id, then zone), and whether the switch is global.
const INFO_GLOBAL: u32 = 4;
const ID_ZONE: u32 = 4;
/// The scene object that holds the switches, how many a zone and the galaxy have, and the id the galaxy's begin at.
const SWITCH_CONTAINER: u32 = 10;
const SWITCHES: Range<i32> = 0..128;
const FIRST_GLOBAL: i32 = 1000;
/// The scratch space's own `SwitchIdInfo` and the `JMapIdInfo` it points to.
const SCRATCH_INFO: u32 = 8;
const SCRATCH_GLOBAL: u32 = 12;

/// How deep in a star bit crystal's break this is: the switches it sets are the breaker's alone.
static BREAKING: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
pub fn hle_world_switch_on(c: &mut Cpu) {
    // In a round no boss starts: its fight would show where a hider is, and its star would end the stage for all.
    if crate::coop::party::skipping() && super::is_shared() && !super::applying() && with(|w| w.bosses.is_start_switch(c.mem, c.r[3])) {
        return;
    }
    turned(c, true);
    orig_fn_8026a630(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_switch_off(c: &mut Cpu) {
    turned(c, false);
    orig_fn_8026a6a0(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_global_switch(c: &mut Cpu) {
    if super::is_shared() && !super::applying() {
        let bit = c.r[3] as i32;
        if with(|w| w.switches.insert(SwitchKey::Bit(bit), true)) != Some(true) {
            send(WorldEvent::GlobalSwitch { bit });
        }
    }
    orig_fn_8026a770(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_cluster_break(c: &mut Cpu) {
    BREAKING.fetch_add(1, Ordering::Relaxed);
    orig_fn_80314f40(c);
    BREAKING.fetch_sub(1, Ordering::Relaxed);
}

/// A clone generator's switch is the one its placement names; a switch area turning it on is shared.
#[unsafe(no_mangle)]
pub fn hle_world_clone_generator(c: &mut Cpu) {
    if super::is_shared() {
        let switch = Entry::of(c.mem, c.r[4]).and_then(|entry| entry.int(c.mem, "SW_APPEAR")).filter(|&id| id >= 0);
        if let Some(id) = switch {
            with(|w| w.clone_switches.insert(id));
        }
    }
    orig_fn_80382160(c);
}

/// The game turned the switch `c.r[3]` points to on or off: told to the others when it is a shared one and changes.
fn turned(c: &Cpu, on: bool) {
    if !super::is_shared() || super::applying() {
        return;
    }
    let by_area = SWITCH_AREA.contains(&c.lr);
    let by_timer = TIMER_SWITCH.contains(&c.lr) && with(|w| w.bosses.is_start_switch(c.mem, c.r[3]));
    if on && (by_area || by_timer) {
        super::bosses::arena_entered(c, c.r[3]);
    }
    let Some((zone, id, global)) = read_switch(c, c.r[3]) else { return };
    if on && by_area {
        with(|w| w.area_switches.insert((zone, id, global)));
    } else if on && by_timer {
        with(|w| w.timer_switches.insert((zone, id, global)));
    }
    if by_timer || !is_shared(c.lr, on, id) {
        return;
    }
    if with(|w| w.switches.insert(SwitchKey::Stage { zone, id, global }, on)) != Some(on) {
        send(WorldEvent::Switch { zone, id, global, on });
    }
}

pub(super) fn read_switch(c: &Cpu, info: u32) -> Option<(i32, i32, bool)> {
    if !is_ram(info, 8) {
        return None;
    }
    let ids = c.mem.r32(info);
    if !is_ram(ids, 8) {
        return None;
    }
    Some((c.mem.r32(ids + ID_ZONE) as i32, c.mem.r32(ids) as i32, c.mem.r8(info + INFO_GLOBAL) != 0))
}

/// Whether a switch turned from the code at `caller` is every player's.
fn is_shared(caller: u32, on: bool, id: i32) -> bool {
    if SWITCH_AREA.contains(&caller) {
        return on && with(|w| w.clone_switches.contains(&id));
    }
    !runs_in_step(caller) && BREAKING.load(Ordering::Relaxed) == 0
}

fn runs_in_step(caller: u32) -> bool {
    IN_STEP.iter().any(|code| code.contains(&caller))
}

/// Turns a switch in this player's game only, if this stage has it.
pub(super) fn turn_here(c: &mut Cpu, (zone, id, global): (i32, i32, bool), on: bool) {
    with_scratch(c, |c, at| {
        c.mem.w32(at, id as u32);
        c.mem.w32(at + ID_ZONE, zone as u32);
        c.mem.w32(at + SCRATCH_INFO, at);
        c.mem.w32(at + SCRATCH_GLOBAL, u32::from(global) << 24);
        let number = if global { id.wrapping_sub(FIRST_GLOBAL) } else { id };
        let objects = call(c, fn_8045a970, &[]);
        let container = call(c, fn_80459a00, &[objects, SWITCH_CONTAINER]);
        let zone = call(c, fn_8026a260, &[container, at + SCRATCH_INFO]);
        if !SWITCHES.contains(&number) || !is_ram(zone, 16) {
            return;
        }
        call(c, if on { orig_fn_8026a630 } else { orig_fn_8026a6a0 }, &[at + SCRATCH_INFO]);
    });
}

/// Turns a switch another player turned.
pub(super) fn apply(c: &mut Cpu, key: SwitchKey, on: bool) {
    match key {
        SwitchKey::Stage { zone, id, global } => {
            with(|w| w.switches.insert(key, on));
            turn_here(c, (zone, id, global), on);
        }
        SwitchKey::Bit(bit) if SWITCHES.contains(&bit) => {
            with(|w| w.switches.insert(key, true));
            call(c, orig_fn_8026a770, &[bit as u32]);
        }
        SwitchKey::Bit(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_follows_where_a_player_stands_is_not_shared() {
        let area = SWITCH_AREA.start + 0x40;
        assert!(!is_shared(area, true, 5));
        assert!(!is_shared(area, false, 5));
    }

    #[test]
    fn what_the_music_or_a_timer_sets_is_not_shared() {
        for code in IN_STEP {
            assert!(runs_in_step(code.start));
            assert!(runs_in_step(code.end - 4));
            assert!(!runs_in_step(code.end));
        }
    }

    #[test]
    fn what_any_other_code_sets_is_shared() {
        assert!(is_shared(0x8030_0000, true, 5));
        assert!(is_shared(0x8030_0000, false, 5));
    }
}
