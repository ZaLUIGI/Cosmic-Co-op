//! The way into a boss's arena: the stones a player crosses are gone once the player stands in the arena, as nobody comes back from
//! there in the game. A bubble takes a player back out, so the way returns for them until they are in the arena again. The switch that
//! starts the boss stays on: some bosses are gone when it goes off.
//!
//! The Whomp King's is a shaft that turns gravity over and shuts behind the player. Coming back to it, a player would hang in it.

use sb4_code::at;
use sb4_runtime::{Cpu, Ps};

use super::switches::{read_switch, turn_here};
use super::{while_applying, with};
use crate::coop::bubble;
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `SwitchSynchronizer::movement(this)` and `SwitchArea::movement(this)`.
    safe fn orig_fn_8026aad0(c: &mut Cpu);
    safe fn orig_fn_80076a40(c: &mut Cpu);
    /// `StageSwitchCtrl::onSwitchA(this)`, `isOnSwitchA(this)` and `isOnSwitchB(this)`.
    safe fn fn_8026a390(c: &mut Cpu);
    safe fn fn_8026a3b0(c: &mut Cpu);
    safe fn fn_8026a3f0(c: &mut Cpu);
    /// `AreaObj::isInVolume(this, position)`.
    safe fn fn_80070ae0(c: &mut Cpu);
    /// `MR::startAllAnim(actor, name)`, `MR::setAllAnimFrameAndStop(actor, name, frame)` and
    /// `LiveActor::setNerve(this, nerve)`.
    safe fn fn_80008810(c: &mut Cpu);
    safe fn fn_800092a0(c: &mut Cpu);
    safe fn fn_80237980(c: &mut Cpu);
    /// `MR::getPlayerPos()`.
    safe fn orig_fn_8004f0f0(c: &mut Cpu);
}

/// `SwitchSynchronizer`: its switches, and whether it keeps the first on while the second is off.
const SYNCHRONIZER_SWITCHES: u32 = 0x14;
const REVERSE: u32 = 0x18;
/// `SwitchArea`: its switches.
const AREA_SWITCHES: u32 = 0x44;
/// `StageSwitchCtrl`: its second switch. The first is at its start.
const SWITCH_B: u32 = 4;
/// `OldFortressUnderCover`: its animation, and its nerve while open.
const COVER_MOVES: u32 = at(0x806A_7858);
const COVER_OPEN: u32 = at(0x807D_4068);
/// `LiveActor`: its place and its switches.
const POSITION: u32 = 0x14;
const ACTOR_SWITCHES: u32 = 0x84;
/// The shaft lies within this of its cover.
const SHAFT: f32 = 700.0;

#[unsafe(no_mangle)]
pub fn hle_world_synchronizer(c: &mut Cpu) {
    if !(super::is_shared() && keeps_way(c, c.r[3])) {
        orig_fn_8026aad0(c);
    }
}

/// Keeps the way that this synchronizer takes away, if the player has to cross it again.
fn keeps_way(c: &mut Cpu, synchronizer: u32) -> bool {
    let mem = c.mem;
    let switches = mem.r32(synchronizer + SYNCHRONIZER_SWITCHES);
    if mem.r8(synchronizer + REVERSE) == 0 || !is_ram(switches, 8) {
        return false;
    }
    let arena = mem.r32(switches + SWITCH_B);
    let Some(key) = read_switch(c, arena).filter(|_| with(|w| w.bosses.is_start_switch(mem, arena))) else { return false };
    if !is_true(c, fn_8026a3f0, &[switches]) {
        return false;
    }
    // Only a switch area tells when the player is back in the arena.
    if bubble::action() != 0 {
        with(|w| w.area_switches.contains(&key) && w.ways.insert(key));
    }
    if !with(|w| w.ways.contains(&key)) {
        return false;
    }
    if !is_true(c, fn_8026a3b0, &[switches]) {
        while_applying(|| {
            call(c, fn_8026a390, &[switches]);
        });
    }
    true
}

#[unsafe(no_mangle)]
pub fn hle_world_switch_area(c: &mut Cpu) {
    let (mem, area) = (c.mem, c.r[3]);
    orig_fn_80076a40(c);
    if bubble::action() != 0 || with(|w| w.ways.is_empty()) {
        return;
    }
    let switches = mem.r32(area + AREA_SWITCHES);
    let key = if is_ram(switches, 4) { read_switch(c, mem.r32(switches)) } else { None };
    let Some(key) = key.filter(|key| with(|w| w.ways.contains(key))) else { return };
    let player = call(c, orig_fn_8004f0f0, &[]);
    if is_true(c, fn_80070ae0, &[area, player]) {
        with(|w| w.ways.remove(&key));
    }
}

/// The cover shuts behind a player who is under it. One above it has come back: gravity turns the right way again and the shaft opens.
#[unsafe(no_mangle)]
pub fn hle_world_cover_closed(c: &mut Cpu) {
    let cover = c.mem.r32(c.r[4]);
    if !super::is_shared() || bubble::action() != 0 || !shut_by_player(c, cover) {
        return;
    }
    if !came_back(c, cover) {
        for key in with(|w| std::mem::take(&mut w.waiting_switches)) {
            turn_here(c, key, true);
        }
        return;
    }
    let (areas, timers) = with(|w| (std::mem::take(&mut w.area_switches), w.timer_switches.clone()));
    for &key in areas.iter().chain(&timers) {
        turn_here(c, key, false);
    }
    // A timer runs only once.
    with(|w| w.waiting_switches = timers);
    call(c, fn_80008810, &[cover, COVER_MOVES]);
    c.f[1] = Ps::s(0.0);
    call(c, fn_800092a0, &[cover, COVER_MOVES]);
    call(c, fn_80237980, &[cover, COVER_OPEN]);
}

/// Whether the player shut this cover by walking in. The one on the roof is shut from the start.
fn shut_by_player(c: &Cpu, cover: u32) -> bool {
    let mem = c.mem;
    let switches = if is_ram(cover, 4) { mem.r32(cover + ACTOR_SWITCHES) } else { 0 };
    let key = if is_ram(switches, 4) { read_switch(c, mem.r32(switches)) } else { None };
    key.is_some_and(|key| with(|w| w.area_switches.contains(&key)))
}

/// Whether the player is above the cover: on the ground, or falling in the shaft. One who falls off the arena goes up past it too.
fn came_back(c: &mut Cpu, cover: u32) -> bool {
    let mem = c.mem;
    let player = call(c, orig_fn_8004f0f0, &[]);
    let [x, y, z] = [0, 4, 8].map(|i| mem.rf32(player + i) - mem.rf32(cover + POSITION + i));
    y > 0.0 && (x.hypot(z) < SHAFT || bubble::stands(mem))
}

fn is_true(c: &mut Cpu, f: fn(&mut Cpu), args: &[u32]) -> bool {
    call(c, f, args) & 0xFF != 0
}
