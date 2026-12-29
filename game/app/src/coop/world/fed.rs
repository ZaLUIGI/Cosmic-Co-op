//! Gourmet Lumas: the Star Bits fed to one by any player count on one meter for everyone, and go into every player's save, wherever
//! they are: a Luma is only aboard the Starship of a player who steered it to one.

use sb4_code::at;
use std::collections::VecDeque;

use sb4_runtime::Cpu;

use super::events::{MOST_FED, MOST_FED_RECORDS, WorldEvent};
use super::placed::Kind;
use super::{send, while_applying, with};
use crate::coop::active;
use crate::coop::puppet::call;

unsafe extern "Rust" {
    /// `TicoFatStarPiece`'s feeding `(luma, count)`.
    safe fn orig_fn_8036a380(c: &mut Cpu);
    /// Adding to the save's record of a Gourmet Luma `(storage, index, bits)`, and where the feeding function calls it from.
    safe fn orig_fn_804de350(c: &mut Cpu);
    safe fn fn_804de350(c: &mut Cpu);
    /// `GameDataFunction::getCurrentGameDataTicoFatStorage()`.
    safe fn fn_804d24c0(c: &mut Cpu);
    /// How big the Luma is for what it was fed, and its being given that size.
    safe fn fn_8036aa20(c: &mut Cpu);
    safe fn fn_8036aa90(c: &mut Cpu);
    /// Its meter's count `(layout, fed)`.
    safe fn fn_8046ed50(c: &mut Cpu);
}

/// Where the feeding function calls the record's add: the return address.
const FROM_FEEDING: u32 = at(0x804D_3A10);
/// A Luma: its meter, all it asks for, what it still wants, and that it was talked to.
const METER: u32 = 0x164;
const ASKS: u32 = 0x16C;
const WANTS: u32 = 0x170;
const TALKED_TO: u32 = 0x180;
/// The most feedings waiting for a save that is not loaded yet.
const MOST_WAITING: usize = 64;

/// A Gourmet Luma fed by another player, to be added to this save once a stage runs.
pub type Waiting = VecDeque<(u32, u32)>;

/// Keeps a feeding another player told.
pub fn keep(waiting: &mut Waiting, index: u32, bits: u32) {
    if index < MOST_FED_RECORDS && (1..=MOST_FED).contains(&bits) && waiting.len() < MOST_WAITING {
        waiting.push_back((index, bits));
    }
}

/// Once a stage runs, what was fed meanwhile goes into this save.
pub(super) fn add_waiting(c: &mut Cpu) {
    let waiting = with(|w| if w.stage == 0 { Waiting::new() } else { std::mem::take(&mut w.fed_saves) });
    while_applying(|| {
        for (index, bits) in waiting {
            let storage = call(c, fn_804d24c0, &[]);
            call(c, fn_804de350, &[storage, index, bits]);
        }
    });
}

#[unsafe(no_mangle)]
pub fn hle_world_luma_fed(c: &mut Cpu) {
    let bits = c.r[4] as i32;
    if active() && bits > 0 && !super::applying() {
        let id = with(|w| w.placed.actors.get(&c.r[3]).filter(|t| t.kind == Kind::Fed).map(|t| t.id));
        if let Some(id) = id {
            send(WorldEvent::Fed { id, bits: bits as u32 });
        }
    }
    let luma = c.r[3];
    orig_fn_8036a380(c);
    // Bits on their way when another player gave the last ones: it changes at exactly none wanted.
    if active() && (c.mem.r32(luma + WANTS) as i32) < 0 {
        c.mem.w32(luma + WANTS, 0);
    }
}

/// The save's record of a Luma is added to: told, for the other players' saves, when it is the feeding that does it.
#[unsafe(no_mangle)]
pub fn hle_world_fed_record(c: &mut Cpu) {
    if c.lr == FROM_FEEDING && (c.r[5] as i32) > 0 {
        send(WorldEvent::FedSave { index: c.r[4], bits: c.r[5] });
    }
    orig_fn_804de350(c);
}

/// Gives a Luma the size it has for what it was fed.
fn grow(c: &mut Cpu) {
    let luma = c.r[3];
    fn_8036aa20(c);
    c.r[3] = luma;
    fn_8036aa90(c);
}

/// Feeds the Luma here as much as another player fed theirs, and has it change with theirs once it is full. Its feeding function is
/// not called: it brings up the meter, which is there only for who feeds it here.
pub(super) fn apply(c: &mut Cpu, id: u32, bits: u32) {
    let Some(luma) = with(|w| w.placed.actor(id)) else { return };
    let left = c.mem.r32(luma + WANTS) as i32;
    let fed = (bits as i32).min(left);
    if fed <= 0 {
        return;
    }
    c.mem.w32(luma + WANTS, (left - fed) as u32);
    call(c, grow, &[luma]);
    let (meter, eaten) = (c.mem.r32(luma + METER), c.mem.r32(luma + ASKS) as i32 - (left - fed));
    call(c, fn_8046ed50, &[meter, eaten as u32]);
    if fed == left {
        // It only changes for a player who has talked to it.
        c.mem.w8(luma + TALKED_TO, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feeding_waits_for_the_save() {
        let mut waiting = Waiting::new();
        keep(&mut waiting, 3, 50);
        assert_eq!(waiting, [(3, 50)]);
    }

    #[test]
    fn what_is_not_a_feeding_is_not_kept() {
        let mut waiting = Waiting::new();
        keep(&mut waiting, MOST_FED_RECORDS, 5);
        keep(&mut waiting, 1, 0);
        keep(&mut waiting, 1, MOST_FED + 1);
        assert!(waiting.is_empty());
    }

    #[test]
    fn no_more_than_the_most_wait() {
        let mut waiting = Waiting::new();
        for i in 0..200 {
            keep(&mut waiting, i % 10, 5);
        }
        assert_eq!(waiting.len(), MOST_WAITING);
    }
}
