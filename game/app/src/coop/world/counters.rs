//! The stage's counters, one for everyone: coins, purple coins, lives, Star Bits and the Chimp's points. What a player's game
//! counts goes to the others, whose games count it too. The sums of coins, purple coins and Star Bits are what a player who comes
//! later is told, so everything counted here, applied or not, goes into them.

use std::sync::atomic::{AtomicI32, Ordering};

use sb4_runtime::Cpu;

use super::events::WorldEvent;
use super::{send, with};
use crate::coop::active;
use crate::coop::puppet::call;

unsafe extern "Rust" {
    /// `MR::incCoin(n, actor)`, `MR::decCoin(n)`, `MR::addPlayerLeft(n)` and `MR::addStarPiece(n)`.
    safe fn orig_fn_80023a70(c: &mut Cpu);
    safe fn orig_fn_80023b00(c: &mut Cpu);
    safe fn orig_fn_80023890(c: &mut Cpu);
    safe fn orig_fn_800239c0(c: &mut Cpu);
    /// `ScoreAttackCounter`'s add, under every `ScoreAttackFunction::score*`: `(counter, points)`.
    safe fn orig_fn_803769f0(c: &mut Cpu);
    /// The same and `MR::incPurpleCoin()`, as the game reaches them (through the hooks), and `ScoreAttackFunction::score10PointsMultiply(tens)`.
    safe fn fn_80023a70(c: &mut Cpu);
    safe fn fn_80023b00(c: &mut Cpu);
    safe fn fn_80023bd0(c: &mut Cpu);
    safe fn fn_80023890(c: &mut Cpu);
    safe fn fn_800239c0(c: &mut Cpu);
    safe fn fn_80376e60(c: &mut Cpu);
}

/// The most purple coins one message counts.
const MOST_PURPLE: u32 = 100;
/// Most coins, lives, Star Bits and points one event brings: more is nothing the game does.
const MOST_COINS: i32 = 100;
const MOST_LIVES: i32 = 99;
const MOST_STAR_BITS: i32 = 9999;
const MOST_POINTS: i32 = 1_000_000;
/// How many points make one step of the Chimp's score.
const POINTS_PER_TEN: i32 = 10;

/// What everyone counted in this stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub coins: i32,
    pub purple: u32,
    pub star_bits: i32,
}

impl Counts {
    fn add(&mut self, coins: i32, purple: u32, star_bits: i32) {
        self.coins = self.coins.saturating_add(coins);
        self.purple = self.purple.saturating_add(purple);
        self.star_bits = self.star_bits.saturating_add(star_bits);
    }

    /// Whether anything was counted: a player who comes later has news.
    pub fn any(&self) -> bool {
        *self != Counts::default()
    }
}

/// How deep this player's game is in a coin or Star Bit pickup: the points that come with it are told with it.
static IN_PICKUP: AtomicI32 = AtomicI32::new(0);

/// Counts what was counted in this stage, if in one.
fn count(coins: i32, purple: u32, star_bits: i32) {
    with(|w| {
        if w.stage != 0 {
            w.counts.add(coins, purple, star_bits);
        }
    });
}

fn counted(coins: i32, purple: u32, lives: i32) {
    if active() {
        count(coins, purple, 0);
        send(WorldEvent::Counter { coins, purple, lives });
    }
}

fn pickup(c: &mut Cpu, f: fn(&mut Cpu)) {
    IN_PICKUP.fetch_add(1, Ordering::AcqRel);
    f(c);
    IN_PICKUP.fetch_sub(1, Ordering::AcqRel);
}

#[unsafe(no_mangle)]
pub fn hle_world_inc_coin(c: &mut Cpu) {
    let n = c.r[3] as i32;
    if n > 0 {
        counted(n, 0, 0);
    }
    pickup(c, orig_fn_80023a70);
}

#[unsafe(no_mangle)]
pub fn hle_world_dec_coin(c: &mut Cpu) {
    let n = c.r[3] as i32;
    if n > 0 {
        counted(-n, 0, 0);
    }
    orig_fn_80023b00(c);
}

/// A purple coin that no id tells apart: only how many is told.
pub(super) fn purple_without_id() {
    counted(0, 1, 0);
}

#[unsafe(no_mangle)]
pub fn hle_world_add_lives(c: &mut Cpu) {
    let n = c.r[3] as i32;
    if n > 0 {
        counted(0, 0, n);
    }
    orig_fn_80023890(c);
}

/// Star Bits picked up, shot, fed to a Luma or dropped when hurt.
#[unsafe(no_mangle)]
pub fn hle_world_add_star_bits(c: &mut Cpu) {
    let n = c.r[3] as i32;
    if n != 0 && active() {
        count(0, 0, n);
        send(WorldEvent::StarBits { bits: n });
    }
    pickup(c, orig_fn_800239c0);
}

/// Points of the Chimp's score attacks, other than the ones a coin or a Star Bit comes with.
#[unsafe(no_mangle)]
pub fn hle_world_add_score(c: &mut Cpu) {
    let points = c.r[4] as i32;
    if points > 0 && IN_PICKUP.load(Ordering::Acquire) == 0 && active() {
        send(WorldEvent::Score { points });
    }
    orig_fn_803769f0(c);
}

/// The counters as they went up for the player who sent them: coins heal here too.
pub(super) fn apply_counter(c: &mut Cpu, coins: i32, purple: u32, lives: i32) {
    let mario = with(|w| w.mario);
    let coins = coins.clamp(-MOST_COINS, MOST_COINS);
    if coins > 0 {
        call(c, fn_80023a70, &[coins as u32, mario]);
    } else if coins < 0 {
        call(c, fn_80023b00, &[coins.unsigned_abs()]);
    }
    for _ in 0..purple.min(MOST_PURPLE) {
        call(c, fn_80023bd0, &[]);
    }
    if lives > 0 {
        call(c, fn_80023890, &[lives.min(MOST_LIVES) as u32]);
    }
}

/// Star Bits as they changed for the sender; the points that come with them come with them here too.
pub(super) fn apply_star_bits(c: &mut Cpu, bits: i32) {
    call(c, fn_800239c0, &[bits.clamp(-MOST_STAR_BITS, MOST_STAR_BITS) as u32]);
}

/// Points in tens: nothing outside a score attack counts them.
pub(super) fn apply_score(c: &mut Cpu, points: i32) {
    if points >= POINTS_PER_TEN {
        call(c, fn_80376e60, &[(points.min(MOST_POINTS) / POINTS_PER_TEN) as u32]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_everyone_counted_adds_up() {
        let mut counts = Counts::default();
        assert!(!counts.any());
        counts.add(5, 1, 0);
        counts.add(-2, 0, 30);
        counts.add(0, 2, -10);
        assert_eq!(counts, Counts { coins: 3, purple: 3, star_bits: 20 });
        assert!(counts.any());
    }

    #[test]
    fn a_count_never_wraps_round() {
        let mut counts = Counts { coins: i32::MAX, ..Counts::default() };
        counts.add(5, 0, 0);
        assert_eq!(counts.coins, i32::MAX);
    }
}
