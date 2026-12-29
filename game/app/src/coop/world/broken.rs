//! Objects that break: launch star cages, crystals, crates, stakes, rocks and blocks. Each runs some nerves while it is whole and
//! others once it broke, and that is what tells. The switches it turns reach the others by themselves; what was in it is the breaker's.

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::actor::{self, SPINE};
use super::events::WorldEvent;
use super::placed::Kind;
use super::{World, deaths, send, with};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `MR::invalidateClipping(actor)`, `MR::invalidateCollisionParts(actor)` and `MR::invalidateHitSensors(actor)`.
    safe fn fn_80031a10(c: &mut Cpu);
    safe fn fn_80035520(c: &mut Cpu);
    safe fn fn_80015690(c: &mut Cpu);
    /// `LiveActor::setNerve(this, nerve)`.
    safe fn fn_80237980(c: &mut Cpu);
    /// `WoodBox::doHit(this, sensor, sensor)`, which does not look at the sensors.
    safe fn fn_8032ae00(c: &mut Cpu);
    /// `RockBreakCage::receiveMsgPlayerAttack(this, message, sensor, sensor)`, which does not look at the sensors.
    safe fn fn_802f5060(c: &mut Cpu);
}

/// What `Tracked::side` holds for one of these.
const WHOLE: u8 = 0;
const BROKEN: u8 = 1;

const CAGE_WAIT: u32 = at(0x807D_3870);
const CAGE_SCENE: u32 = at(0x807D_3874);
const CAGE_BREAK: u32 = at(0x807D_3878);
const CRYSTAL_WAIT: u32 = at(0x807D_3A08);
const CRYSTAL_BREAK: u32 = at(0x807D_3A0C);
const CRYSTAL_BROKEN: u32 = at(0x807D_3A10);
const BLOCK_WAIT: u32 = at(0x807D_3C18);
const BLOCK_STARTS_FALL: u32 = at(0x807D_3C1C);
const BLOCK_FALL: u32 = at(0x807D_3C20);
const BLOCK_BREAK: u32 = at(0x807D_3C24);
const ROCK_WAIT: u32 = at(0x807D_3C68);
const ROCK_BREAK: u32 = at(0x807D_3C6C);
const ROCK_WRECK: u32 = at(0x807D_3C70);
const ROCK_CAGE_WAIT: u32 = at(0x807D_4280);
const ROCK_CAGE_BROKEN: u32 = at(0x807D_4284);
const ROCK_CAGE_CRACKED: u32 = at(0x807D_4288);
const FINAL_ROCK_WAIT: u32 = at(0x807D_1F70);
const FINAL_ROCK_FLY: u32 = at(0x807D_1F74);
const FINAL_ROCK_BREAK: u32 = at(0x807D_1F78);
const STAKE_WAIT: u32 = at(0x807D_40B8);
const STAKE_HALF: u32 = at(0x807D_40BC);
const STAKE_DOWN: u32 = at(0x807D_40C0);
const CRATE_WAIT: u32 = at(0x807D_46A8);
const CRATE_HIT: u32 = at(0x807D_46AC);
const CRATE_KILLED: u32 = at(0x807D_46B0);

/// `BreakableCage`: the model of its pieces, the one that stands in it, and the camera of its scene.
const CAGE_PIECES: u32 = 0xC0;
const CAGE_CONTENT: u32 = 0xCC;
const CAGE_CAMERA: u32 = 0xD4;
/// `CrystalCageOpa`: which item comes out, 0 for none.
const CRYSTAL_ITEM: u32 = 0xA0;
/// `HipDropRock`: which item comes out, -1 for none.
const ROCK_ITEM: u32 = 0xC4;
const NO_ROCK_ITEM: u32 = u32::MAX;
/// `RockBreakCage`: the hits it still takes, and the message of a rolling Rock Mario's.
const ROCK_CAGE_HITS: u32 = 0x90;
const ROCK_ATTACK: u32 = 0x11;
/// `WoodBox`: whether a Power Star is in it, its coins, its Star Bits, the model of its pieces and its 1-Up Mushroom.
const CRATE_HAS_STAR: u32 = 0x98;
const CRATE_COINS: u32 = 0xCC;
const CRATE_STAR_BITS: u32 = 0xD0;
const CRATE_PIECES: u32 = 0xD4;
const CRATE_ONE_UP: u32 = 0xDC;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sort {
    Cage,
    Crystal,
    Block,
    Rock,
    RockCage,
    /// One of those the last battle with Bowser is fought on.
    FinalRock,
    Stake,
    Crate,
}

/// What runs this nerve, and whether it is broken.
fn sort_of(nerve: u32) -> Option<(Sort, bool)> {
    Some(match nerve {
        CAGE_WAIT => (Sort::Cage, false),
        CAGE_SCENE | CAGE_BREAK => (Sort::Cage, true),
        CRYSTAL_WAIT => (Sort::Crystal, false),
        CRYSTAL_BREAK | CRYSTAL_BROKEN => (Sort::Crystal, true),
        BLOCK_WAIT | BLOCK_STARTS_FALL | BLOCK_FALL => (Sort::Block, false),
        BLOCK_BREAK => (Sort::Block, true),
        ROCK_WAIT => (Sort::Rock, false),
        ROCK_BREAK | ROCK_WRECK => (Sort::Rock, true),
        ROCK_CAGE_WAIT | ROCK_CAGE_CRACKED => (Sort::RockCage, false),
        ROCK_CAGE_BROKEN => (Sort::RockCage, true),
        FINAL_ROCK_WAIT => (Sort::FinalRock, false),
        FINAL_ROCK_FLY | FINAL_ROCK_BREAK => (Sort::FinalRock, true),
        STAKE_WAIT | STAKE_HALF => (Sort::Stake, false),
        STAKE_DOWN => (Sort::Stake, true),
        CRATE_WAIT => (Sort::Crate, false),
        CRATE_HIT | CRATE_KILLED => (Sort::Crate, true),
        _ => return None,
    })
}

fn look(mem: Mem, actor: u32) -> Option<(Sort, bool)> {
    sort_of(actor::spine_nerve(mem, mem.r32(actor + SPINE)))
}

/// Whether one last seen as `side` broke since. One that was broken when first looked at did not.
fn just_broke(side: &mut u8, broken: bool) -> bool {
    std::mem::replace(side, if broken { BROKEN } else { WHOLE }) == WHOLE && broken
}

/// Once a frame: tells the others of those that broke here since the last.
pub(super) fn watch(c: &Cpu) {
    let broke: Vec<u32> = with(|w| {
        if w.stage == 0 {
            return Vec::new();
        }
        let objects = w.placed.actors.iter_mut().filter(|(_, t)| t.kind == Kind::Breakable);
        objects.filter_map(|(&actor, t)| look(c.mem, actor).is_some_and(|(_, broken)| just_broke(&mut t.side, broken)).then_some(t.id)).collect()
    });
    for id in broke {
        send(WorldEvent::ObjectBroken { id });
    }
}

/// Those of this stage that are broken.
pub(super) fn broken_in(world: &World) -> Vec<u32> {
    world.placed.actors.values().filter(|t| t.kind == Kind::Breakable && t.side == BROKEN).map(|t| t.id).collect()
}

/// Breaks, with nothing in it, one that another player broke.
pub(super) fn apply(c: &mut Cpu, id: u32) {
    let mem = c.mem;
    let breakable = with(|w| {
        let actor = w.placed.actor(id)?;
        let t = w.placed.actors.get_mut(&actor).filter(|t| t.kind == Kind::Breakable)?;
        let (sort, _) = look(mem, actor).filter(|&(_, broken)| !broken && !actor::is_dead(mem, actor))?;
        t.side = BROKEN;
        Some((actor, sort))
    });
    let Some((actor, sort)) = breakable else { return };
    unclip(c, actor);
    let nerve = match sort {
        Sort::Cage => {
            unclip(c, mem.r32(actor + CAGE_PIECES));
            deaths::kill(c, mem.r32(actor + CAGE_CONTENT));
            mem.w32(actor + CAGE_CONTENT, 0);
            mem.w32(actor + CAGE_CAMERA, 0);
            CAGE_BREAK
        }
        Sort::Crystal => {
            mem.w32(actor + CRYSTAL_ITEM, 0);
            call(c, fn_80035520, &[actor]);
            call(c, fn_80015690, &[actor]);
            CRYSTAL_BREAK
        }
        Sort::Block => BLOCK_BREAK,
        Sort::Rock => {
            mem.w32(actor + ROCK_ITEM, NO_ROCK_ITEM);
            ROCK_BREAK
        }
        Sort::RockCage => {
            mem.w32(actor + ROCK_CAGE_HITS, 1);
            call(c, fn_80237980, &[actor, ROCK_CAGE_WAIT]);
            call(c, fn_802f5060, &[actor, ROCK_ATTACK, 0, 0]);
            return;
        }
        Sort::FinalRock => FINAL_ROCK_BREAK,
        Sort::Stake => STAKE_DOWN,
        Sort::Crate => {
            unclip(c, mem.r32(actor + CRATE_PIECES));
            mem.w8(actor + CRATE_HAS_STAR, 0);
            for content in [CRATE_COINS, CRATE_STAR_BITS, CRATE_ONE_UP] {
                mem.w32(actor + content, 0);
            }
            call(c, fn_8032ae00, &[actor, 0, 0]);
            return;
        }
    };
    call(c, fn_80237980, &[actor, nerve]);
}

/// Out of view an actor stands still, and would only break once this player comes near.
fn unclip(c: &mut Cpu, actor: u32) {
    if is_ram(actor, 4) {
        call(c, fn_80031a10, &[actor]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::placed::SIDE_UNKNOWN;

    #[test]
    fn one_that_breaks_is_told_once_and_again_after_it_came_back() {
        let mut side = SIDE_UNKNOWN;
        let told: Vec<bool> = [false, true, true, false, true].map(|broken| just_broke(&mut side, broken)).to_vec();
        assert_eq!(told, [false, true, false, false, true]);
    }

    #[test]
    fn one_already_broken_when_first_seen_is_not_told() {
        let mut side = SIDE_UNKNOWN;
        assert!(!just_broke(&mut side, true) && side == BROKEN);
    }

    #[test]
    fn a_falling_block_a_cracked_cage_and_a_half_driven_stake_are_whole() {
        assert_eq!(sort_of(BLOCK_FALL), Some((Sort::Block, false)));
        assert_eq!(sort_of(ROCK_CAGE_CRACKED), Some((Sort::RockCage, false)));
        assert_eq!(sort_of(STAKE_HALF), Some((Sort::Stake, false)));
        assert_eq!(sort_of(CAGE_SCENE), Some((Sort::Cage, true)));
        assert_eq!(sort_of(FINAL_ROCK_FLY), Some((Sort::FinalRock, true)), "pounded away by a player");
        assert_eq!(sort_of(0), None);
    }
}
