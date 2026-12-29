//! Power Stars: when the host's rules share stars, one appearing appears for everyone and one taken is everyone's (otherwise it is only
//! told), and one kept without a stage clear (Odyssey mode, non-stop Green Stars) goes in everyone's save.

use sb4_runtime::Cpu;

use super::events::WorldEvent;
use super::{notice, send, who, with};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `PowerStarHolder::requestAppearPowerStar(this, id, position, ..)` and `appearPowerStarWithoutDemo(this, id)`.
    safe fn orig_fn_802e1b60(c: &mut Cpu);
    safe fn orig_fn_802e1c00(c: &mut Cpu);
    /// `GameSequenceFunction::setClearedPowerStarNum(id)`: the star just got.
    safe fn orig_fn_804d6aa0(c: &mut Cpu);
    /// `MR::isPowerStarGreen(stage, id)`, `MR::isPowerStarBronze(stage, id)` and `GameDataConst::isGrandStar(stage, id)`.
    safe fn orig_fn_80024c80(c: &mut Cpu);
    safe fn orig_fn_80024d10(c: &mut Cpu);
    safe fn orig_fn_804d2300(c: &mut Cpu);
    /// `EventFunction::getPowerStarHolder()`.
    safe fn fn_80372c70(c: &mut Cpu);
    /// `PowerStarHolder::findPowerStarRequestInfo(this, id)`.
    safe fn fn_802e1ca0(c: &mut Cpu);
    /// `MR::requestPowerStarGetDemo()`: the scene of getting a star.
    safe fn fn_8005a460(c: &mut Cpu);
    /// `MR::getCurrentStageName()`.
    safe fn fn_80056550(c: &mut Cpu);
    /// `GameDataFunction::makeSomeGalaxyStorage(stage)`: the save's record of a galaxy.
    safe fn fn_804d2480(c: &mut Cpu);
    /// `GameDataFunction::setPowerStar(stage, id)`.
    safe fn fn_804d2520(c: &mut Cpu);
}

/// A galaxy's record: how many stars it holds.
const RECORD_STARS: u32 = 0x0C;

/// Tells the others a star was kept without a stage clear.
pub fn star_kept(id: u32) {
    count_star(id);
    send(WorldEvent::StarKept { id: id as i32 });
}

/// The race scoreboard counts a star this player got, not one applied for another player.
fn count_star(id: u32) {
    if super::tells_others() {
        crate::coop::add_star(id);
    }
}

/// A star of this stage is out; told once however many players make it appear.
fn note_appearing(id: i32) {
    if super::is_shared() && with(|w| w.stage != 0 && w.stars_appeared.insert(id)) {
        send(WorldEvent::StarAppears { id });
    }
}

#[unsafe(no_mangle)]
pub fn hle_world_star_requested(c: &mut Cpu) {
    note_appearing(c.r[4] as i32);
    orig_fn_802e1b60(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_star_appears(c: &mut Cpu) {
    note_appearing(c.r[4] as i32);
    orig_fn_802e1c00(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_star_cleared(c: &mut Cpu) {
    if crate::coop::active() {
        count_star(c.r[3]);
        send(WorldEvent::StarGot { id: c.r[3] as i32 });
    }
    orig_fn_804d6aa0(c);
}

/// Another player's star appears here too.
pub(super) fn appears(c: &mut Cpu, id: i32) {
    if !with(|w| w.stars_appeared.insert(id)) {
        return;
    }
    let holder = call(c, fn_80372c70, &[]);
    // The game does not check that this mission has the star.
    if call(c, fn_802e1ca0, &[holder, id as u32]) != 0 {
        call(c, orig_fn_802e1c00, &[holder, id as u32]);
    }
}

/// Whether this stage's record has the star: the game writes to the place of any number it is given.
fn is_recorded(c: &mut Cpu, id: i32) -> bool {
    let stage = call(c, fn_80056550, &[]);
    let record = call(c, fn_804d2480, &[stage]);
    is_ram(record + RECORD_STARS, 4) && (1..=c.mem.r32(record + RECORD_STARS) as i32).contains(&id)
}

/// Another player got a star: it is this player's too, with its scene, when stars are shared.
pub(super) fn got(c: &mut Cpu, from: u8, id: i32) {
    if !is_recorded(c, id) {
        return;
    }
    let who = who(from);
    if crate::coop::rules().shared_stars {
        call(c, orig_fn_804d6aa0, &[id as u32]);
        call(c, fn_8005a460, &[]);
        notice(&format!("{who} got the star!"));
    } else {
        notice(&format!("{who} got a star"));
    }
}

/// Another player kept a star: it goes into this save only, with no stage end and no scene.
pub(super) fn kept(c: &mut Cpu, from: u8, id: i32) {
    if !is_recorded(c, id) {
        return;
    }
    if crate::coop::rules().shared_stars {
        let stage = call(c, fn_80056550, &[]);
        call(c, fn_804d2520, &[stage, id as u32]);
    }
    notice(&format!("{} got a star", who(from)));
}

/// Whether a question about a star of a stage has something to ask about: a star wiped from the record while its scene still
/// flies (a star applied from another player) would otherwise read a galaxy that is not there.
fn names_a_star(c: &Cpu) -> bool {
    c.r[4] as i32 >= 1 && is_ram(c.r[3], 1) && c.mem.r8(c.r[3]) != 0
}

#[unsafe(no_mangle)]
pub fn hle_world_green_star(c: &mut Cpu) {
    if !crate::coop::active() || names_a_star(c) {
        orig_fn_80024c80(c);
    } else {
        c.r[3] = 0;
    }
}

#[unsafe(no_mangle)]
pub fn hle_world_bronze_star(c: &mut Cpu) {
    if !crate::coop::active() || names_a_star(c) {
        orig_fn_80024d10(c);
    } else {
        c.r[3] = 0;
    }
}

#[unsafe(no_mangle)]
pub fn hle_world_grand_star(c: &mut Cpu) {
    if !crate::coop::active() || names_a_star(c) {
        orig_fn_804d2300(c);
    } else {
        c.r[3] = 0;
    }
}
