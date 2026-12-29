//! Choosing who seeks next and which map is played.

use super::{FREE_ALL_ROUND, MAPS, Member, NO_SEEKER, Next, Role, Settings};

/// A small deterministic source of chances.
#[derive(Clone, Debug)]
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice(seed | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number from 0 up to but not including `n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn one_of<T: Copy>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.below(from.len())])
    }
}

/// Players from this many seek two at a time.
const TWO_SEEKERS_FROM: usize = 6;

/// The map's index in [`MAPS`]: the one chosen, or a random one other than the last played.
pub fn pick_map(settings: &Settings, last: Option<u8>, dice: &mut Dice) -> u8 {
    if settings.map > 0 {
        return settings.map - 1;
    }
    let others: Vec<u8> = (0..MAPS.len() as u8).filter(|&m| Some(m) != last).collect();
    dice.one_of(&others).unwrap_or(0)
}

/// Who seeks this round. `last` is how last round ended, for the rules that look at it.
pub fn pick_seekers(present: &[u8], settings: &Settings, last: &[Member], last_seekers: &[u8], dice: &mut Dice) -> Vec<u8> {
    let count = if present.len() >= TWO_SEEKERS_FROM { 2 } else { 1 };
    let mut chosen: Vec<u8> = Vec::new();
    if settings.seeker != NO_SEEKER && present.contains(&settings.seeker) {
        chosen.push(settings.seeker);
    }
    while chosen.len() < count && chosen.len() < present.len() {
        let free: Vec<u8> = present.iter().copied().filter(|id| !chosen.contains(id)).collect();
        let by_rule = by_rule(settings.next, &free, last, dice);
        let fresh: Vec<u8> = free.iter().copied().filter(|id| !last_seekers.contains(id)).collect();
        let pool = if fresh.is_empty() { &free } else { &fresh };
        match by_rule.or_else(|| dice.one_of(pool)) {
            Some(id) => chosen.push(id),
            None => break,
        }
    }
    chosen
}

/// The player the rule names among `free`, ties settled by chance.
fn by_rule(rule: Next, free: &[u8], last: &[Member], dice: &mut Dice) -> Option<u8> {
    let seen = |id: &u8| last.iter().find(|m| m.id == *id).map(|m| m.free_secs);
    let (first, key): (bool, fn(u16) -> Option<u32>) = match rule {
        Next::Random => return None,
        Next::FirstCaught => (true, |s| (s != 0 && s != FREE_ALL_ROUND).then_some(u32::from(s))),
        Next::LastFound => (false, |s| (s != 0).then_some(u32::from(s))),
    };
    let keyed: Vec<(u8, u32)> = free.iter().filter_map(|id| Some((*id, key(seen(id)?)?))).collect();
    let best = if first { keyed.iter().map(|k| k.1).min() } else { keyed.iter().map(|k| k.1).max() }?;
    let tied: Vec<u8> = keyed.iter().filter(|k| k.1 == best).map(|k| k.0).collect();
    dice.one_of(&tied)
}

pub(super) fn seekers_of(members: &[Member]) -> Vec<u8> {
    members.iter().filter(|m| m.role == Role::Seeker).map(|m| m.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: u8, free_secs: u16) -> Member {
        Member { id, free_secs, ..Member::default() }
    }

    #[test]
    fn random_map_never_repeats_the_last() {
        let mut dice = Dice::new(7);
        for _ in 0..200 {
            assert_ne!(pick_map(&Settings::default(), Some(4), &mut dice), 4);
        }
        assert_eq!(pick_map(&Settings { map: 3, ..Settings::default() }, Some(2), &mut dice), 2);
    }

    #[test]
    fn two_players_one_seeker_six_players_two() {
        let mut dice = Dice::new(1);
        let s = Settings::default();
        assert_eq!(pick_seekers(&[0, 1], &s, &[], &[], &mut dice).len(), 1);
        let six: Vec<u8> = (0..6).collect();
        let chosen = pick_seekers(&six, &s, &[], &[], &mut dice);
        assert_eq!(chosen.len(), 2);
        assert_ne!(chosen[0], chosen[1]);
    }

    #[test]
    fn the_hosts_choice_seeks_first() {
        let mut dice = Dice::new(1);
        let s = Settings { seeker: 2, ..Settings::default() };
        assert_eq!(pick_seekers(&[0, 1, 2], &s, &[], &[], &mut dice), vec![2]);
        let gone = Settings { seeker: 9, ..Settings::default() };
        assert_eq!(pick_seekers(&[0, 1, 2], &gone, &[], &[], &mut dice).len(), 1);
    }

    #[test]
    fn rules_read_how_last_round_went() {
        let mut dice = Dice::new(3);
        let last = [member(0, 0), member(1, 40), member(2, 12), member(3, FREE_ALL_ROUND)];
        let first = Settings { next: Next::FirstCaught, ..Settings::default() };
        assert_eq!(pick_seekers(&[0, 1, 2, 3], &first, &last, &[0], &mut dice), vec![2]);
        let found = Settings { next: Next::LastFound, ..Settings::default() };
        assert_eq!(pick_seekers(&[0, 1, 2, 3], &found, &last, &[0], &mut dice), vec![3]);
    }

    #[test]
    fn random_avoids_last_rounds_seekers() {
        let mut dice = Dice::new(5);
        for _ in 0..100 {
            assert_ne!(pick_seekers(&[0, 1, 2], &Settings::default(), &[], &[1], &mut dice), vec![1]);
        }
        assert_eq!(pick_seekers(&[4], &Settings::default(), &[], &[4], &mut dice), vec![4]);
    }
}
