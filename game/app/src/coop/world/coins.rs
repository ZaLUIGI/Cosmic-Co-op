//! Coins known by an id: the purple ones, and those of a circle, a rail or a slide. One that a player takes is gone for everyone, and
//! a purple one counts once, however many took it at the same time or told of it.

use std::sync::atomic::{AtomicU8, Ordering};

use sb4_runtime::Cpu;

use super::events::WorldEvent;
use super::placed::Kind;
use super::{World, actor, comet_time, deaths, is_shared, send, with};
use crate::coop::puppet::call;

unsafe extern "Rust" {
    /// `Coin::noticeGetCoin(coin)`: a player took it, and it is counted.
    safe fn orig_fn_8028d580(c: &mut Cpu);
    /// `MR::incPurpleCoin()`.
    safe fn orig_fn_80023bd0(c: &mut Cpu);
    /// `MR::startGalaxyCometEvent()`: the level's intro is over, and a comet's timer starts.
    safe fn orig_fn_80024f20(c: &mut Cpu);
    /// What the game ends that event with at the hundredth purple coin.
    safe fn fn_80372d40(c: &mut Cpu);
    /// `MR::getPurpleCoinNum()`.
    safe fn fn_80023c30(c: &mut Cpu);
}

/// `Coin`: whether it is a purple one.
const PURPLE: u32 = 0xD4;

/// How many purple coins end a comet's event.
const ENOUGH: u32 = 100;

/// What the coin being taken now is: one with no id, one taken for the first time, or one another player took too.
const NO_ID: u8 = 0;
const FIRST: u8 = 1;
const AGAIN: u8 = 2;
static BEING_TAKEN: AtomicU8 = AtomicU8::new(NO_ID);

impl World {
    /// Notes that the coin with this id was taken, and says whether it is news.
    fn note_coin(&mut self, id: u32) -> bool {
        self.coins_taken.insert(id)
    }
}

#[unsafe(no_mangle)]
pub fn hle_world_coin_taken(c: &mut Cpu) {
    let coin = c.r[3];
    let purple = c.mem.r8(coin + PURPLE) != 0;
    let known = is_shared()
        .then(|| {
            with(|w| {
                let id = w.placed.actors.get(&coin).filter(|t| purple || t.kind == Kind::Coin)?.id;
                Some((id, w.note_coin(id)))
            })
        })
        .flatten();
    if let Some((id, first)) = known {
        send(WorldEvent::CoinTaken { id });
        BEING_TAKEN.store(if first { FIRST } else { AGAIN }, Ordering::Release);
    }
    orig_fn_8028d580(c);
    BEING_TAKEN.store(NO_ID, Ordering::Release);
}

#[unsafe(no_mangle)]
pub fn hle_world_inc_purple_coin(c: &mut Cpu) {
    match BEING_TAKEN.load(Ordering::Acquire) {
        NO_ID => super::counters::purple_without_id(),
        FIRST => {}
        _ => return,
    }
    orig_fn_80023bd0(c);
}

/// A late joiner has the others' coins before the intro is over: with enough of them the event is done, as it is for the others.
#[unsafe(no_mangle)]
pub fn hle_world_comet_starts(c: &mut Cpu) {
    if is_shared() {
        comet_time::starts(c);
    }
    orig_fn_80024f20(c);
    if is_shared() && call(c, fn_80023c30, &[]) >= ENOUGH {
        call(c, fn_80372d40, &[]);
    }
}

/// Takes away the coin that another player took, and counts a purple one if nobody told of it yet.
pub(super) fn apply(c: &mut Cpu, id: u32) {
    let mem = c.mem;
    let (coin, first) = with(|w| {
        let coin = w.placed.actor(id);
        // Its end needs no telling.
        if coin.and_then(|coin| w.placed.actors.get(&coin)).is_some_and(|t| t.kind == Kind::Item) {
            w.dead_ids.insert(id);
        }
        (coin, w.note_coin(id))
    });
    let Some(coin) = coin else { return };
    if !actor::is_dead(mem, coin) {
        deaths::kill(c, coin);
    }
    if first && mem.r8(coin + PURPLE) != 0 {
        call(c, orig_fn_80023bd0, &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coin_two_players_took_is_news_once() {
        let mut world = World::default();
        assert!(world.note_coin(7));
        assert!(!world.note_coin(7), "the other player's word of it");
        assert!(world.note_coin(9));
    }

    #[test]
    fn a_new_stage_forgets_the_coins_taken() {
        let mut world = World::default();
        world.note_coin(7);
        world.new_stage();
        assert!(world.note_coin(7));
    }
}
