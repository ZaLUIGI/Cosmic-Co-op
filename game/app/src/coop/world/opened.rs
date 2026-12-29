//! Things that stay where they are when opened or broken, so the dead flag cannot carry them: treasure chests, crystal cages, and the
//! coin Lumas that ate their fill. Each is told once and is done for everyone.

use std::collections::BTreeSet;

use sb4_runtime::Cpu;

use super::actor;
use super::events::WorldEvent;
use super::placed::Kind;
use super::{send, with};
use crate::coop::active;
use crate::coop::puppet::call;

unsafe extern "Rust" {
    /// `TreasureBoxCracked::makeOpen`, `CrystalCage::exeBreak` and `TicoFatCoin`'s saving of what it ate.
    safe fn orig_fn_803256a0(c: &mut Cpu);
    safe fn orig_fn_80292a00(c: &mut Cpu);
    safe fn orig_fn_803691e0(c: &mut Cpu);
    safe fn fn_803256a0(c: &mut Cpu);
    /// `CrystalCage::forceBreak`.
    safe fn fn_80292120(c: &mut Cpu);
    /// `GameDataFunction::onTicoCoinFeed(stage)` and `TicoFatCoin::initAfterPlacement`.
    safe fn fn_804d3a30(c: &mut Cpu);
    safe fn fn_80369020(c: &mut Cpu);
    /// `MR::getCurrentStageName`.
    safe fn fn_80056550(c: &mut Cpu);
}

/// A chest's content, which is the opener's: the lives travel on their own.
const CHEST_CONTENT: u32 = 0xD0;

#[derive(Default)]
pub struct Opened {
    pub(super) chests: BTreeSet<u32>,
    pub(super) cages: BTreeSet<u32>,
    pub(super) lumas: BTreeSet<u32>,
}

impl Opened {
    pub fn any(&self) -> bool {
        !(self.chests.is_empty() && self.cages.is_empty() && self.lumas.is_empty())
    }

    pub fn chests(&self) -> impl Iterator<Item = u32> + '_ {
        self.chests.iter().copied()
    }

    pub fn cages(&self) -> impl Iterator<Item = u32> + '_ {
        self.cages.iter().copied()
    }

    pub fn lumas(&self) -> impl Iterator<Item = u32> + '_ {
        self.lumas.iter().copied()
    }
}

/// Which of the three, for the code they share.
#[derive(Clone, Copy)]
enum Sort {
    Chest,
    Cage,
    Luma,
}

impl Sort {
    fn set(self, opened: &mut Opened) -> &mut BTreeSet<u32> {
        match self {
            Sort::Chest => &mut opened.chests,
            Sort::Cage => &mut opened.cages,
            Sort::Luma => &mut opened.lumas,
        }
    }

    fn event(self, id: u32) -> WorldEvent {
        match self {
            Sort::Chest => WorldEvent::ChestOpened { id },
            Sort::Cage => WorldEvent::CageBroken { id },
            Sort::Luma => WorldEvent::LumaDone { id },
        }
    }
}

/// Tells the others this player opened or broke the actor, once, when it is one of those shared.
fn told(actor: u32, sort: Sort, kind: Option<Kind>) {
    if !active() || super::applying() {
        return;
    }
    let id = with(|w| {
        let t = w.placed.actors.get(&actor).filter(|t| kind.is_none_or(|k| t.kind == k))?;
        let id = t.id;
        sort.set(&mut w.opened).insert(id).then_some(id)
    });
    if let Some(id) = id {
        send(sort.event(id));
    }
}

#[unsafe(no_mangle)]
pub fn hle_world_chest_opened(c: &mut Cpu) {
    told(c.r[3], Sort::Chest, None);
    orig_fn_803256a0(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_cage_breaks(c: &mut Cpu) {
    told(c.r[3], Sort::Cage, None);
    orig_fn_80292a00(c);
}

/// A coin Luma that has eaten its fill: the game saves it as fed and makes its planet appear.
#[unsafe(no_mangle)]
pub fn hle_world_luma_done(c: &mut Cpu) {
    if c.r[4] != 0 {
        told(c.r[3], Sort::Luma, Some(Kind::Luma));
    }
    orig_fn_803691e0(c);
}

/// What is not yet known of an actor with this id: its address, when it is there to be done here and was not done before.
fn to_do(sort: Sort, id: u32) -> Option<u32> {
    with(|w| {
        let actor = w.placed.actor(id)?;
        sort.set(&mut w.opened).insert(id).then_some(actor)
    })
}

pub(super) fn apply_chest(c: &mut Cpu, id: u32) {
    if let Some(chest) = to_do(Sort::Chest, id) {
        c.mem.w32(chest + CHEST_CONTENT, 0);
        call(c, fn_803256a0, &[chest]);
    }
}

pub(super) fn apply_cage(c: &mut Cpu, id: u32) {
    if let Some(cage) = to_do(Sort::Cage, id).filter(|&cage| !actor::is_dead(c.mem, cage)) {
        call(c, fn_80292120, &[cage]);
    }
}

/// The Luma is done here too: the stage's feed saved, then its own already-done start (its planet made, its switch on, the Luma
/// gone), with no scene.
pub(super) fn apply_luma(c: &mut Cpu, id: u32) {
    if let Some(luma) = to_do(Sort::Luma, id).filter(|&luma| !actor::is_dead(c.mem, luma)) {
        let stage = call(c, fn_80056550, &[]);
        call(c, fn_804d3a30, &[stage]);
        call(c, fn_80369020, &[luma]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_sort_keeps_its_own_ids() {
        let mut opened = Opened::default();
        assert!(!opened.any());
        assert!(Sort::Chest.set(&mut opened).insert(1));
        assert!(!Sort::Chest.set(&mut opened).insert(1));
        assert!(Sort::Cage.set(&mut opened).insert(1));
        assert_eq!(opened.chests().collect::<Vec<_>>(), [1]);
        assert!(opened.any());
    }

    #[test]
    fn each_sort_tells_its_own_event() {
        assert_eq!(Sort::Chest.event(3), WorldEvent::ChestOpened { id: 3 });
        assert_eq!(Sort::Cage.event(3), WorldEvent::CageBroken { id: 3 });
        assert_eq!(Sort::Luma.event(3), WorldEvent::LumaDone { id: 3 });
    }
}
