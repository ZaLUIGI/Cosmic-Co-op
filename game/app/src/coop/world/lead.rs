//! Who leads the stage: the game of one player runs what cannot run in all of them (the bosses, the shots of launchers) and the
//! others follow it. It is the player whose arena switch started the bosses, else the one who was here first among those who still
//! are, else the lowest id here.

use std::sync::atomic::{AtomicU8, Ordering};

use super::super::MOST_PLAYERS;
use super::events::stage_key;

/// No one leads: the stage is empty of players or none is in a stage.
const NOBODY: u8 = u8::MAX;
/// Frames after this player came into a stage in which the others' words about where they are may still be on their way.
pub const SETTLE_FRAMES: u64 = 600;

/// Two players who took the lead within this many frames did so at once: the lower id keeps it.
const AT_ONCE_FRAMES: u64 = 60;

/// The lead as the hooks that run hundreds of times a frame ask about it.
static FOLLOWING: AtomicU8 = AtomicU8::new(0);

/// This player's id, as last told to [`Lead::update`].
static LOCAL: AtomicU8 = AtomicU8::new(NOBODY);

/// Whether the stage's lead is another player.
pub fn is_elsewhere() -> bool {
    FOLLOWING.load(Ordering::Acquire) != 0
}

/// This player's id, once it is known.
pub fn local() -> Option<u8> {
    let me = LOCAL.load(Ordering::Acquire);
    (me != NOBODY).then_some(me)
}

/// A player as the lead looks at them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Presence {
    pub id: u8,
    /// In this player's stage.
    pub here: bool,
    /// Said where they are, but not yet: someone between two stages is not gone.
    pub blank: bool,
}

#[derive(Debug)]
pub struct Lead {
    lead: u8,
    claim: u8,
    /// Who last took the lead from one whose game stood still, and when.
    taken: Option<(u8, u64)>,
}

impl Default for Lead {
    fn default() -> Self {
        Lead { lead: NOBODY, claim: NOBODY, taken: None }
    }
}

impl Lead {
    pub fn who(&self) -> Option<u8> {
        (self.lead != NOBODY).then_some(self.lead)
    }

    /// Whether a player's arena switch started the bosses here.
    pub fn has_claim(&self) -> bool {
        self.claim != NOBODY
    }

    /// A player's arena switch started the bosses here: they lead, or the lower id of two who did.
    pub fn claim(&mut self, player: u8) {
        if self.claim == NOBODY || player < self.claim {
            self.claim = player;
            self.lead = player;
        }
    }

    /// A player takes the lead from one whose game stands still.
    pub fn take(&mut self, player: u8, now: u64) {
        if self.taken.is_some_and(|(other, when)| other < player && now.saturating_sub(when) < AT_ONCE_FRAMES) {
            return;
        }
        self.taken = Some((player, now));
        self.claim = player;
        self.lead = player;
    }

    /// Looks again at who leads. `others` are the players but this one, `me`, who is in a stage; without one nobody leads.
    pub fn update(&mut self, me: u8, in_stage: bool, settled: bool, others: &[Presence]) {
        LOCAL.store(me, Ordering::Release);
        let find = |id: u8| others.iter().find(|p| p.id == id);
        let here = |id: u8| id == me || find(id).is_some_and(|p| p.here);
        let still_here = |id: u8| id == me || find(id).is_some_and(|p| p.here || p.blank);
        if self.claim != NOBODY && !still_here(self.claim) {
            self.claim = NOBODY;
        }
        if !in_stage {
            self.lead = NOBODY;
        } else if self.claim != NOBODY {
            self.lead = self.claim;
        } else if self.lead == NOBODY || !still_here(self.lead) || !settled {
            let old = self.lead;
            let mut lead = me;
            for id in 0..MOST_PLAYERS as u8 {
                if id < lead && (here(id) || (id == old && still_here(id))) {
                    lead = id;
                }
            }
            self.lead = lead;
        }
        FOLLOWING.store(u8::from(self.lead != NOBODY && self.lead != me), Ordering::Release);
    }

    pub fn forget(&mut self) {
        *self = Lead::default();
        FOLLOWING.store(0, Ordering::Release);
    }
}

/// This player's id, and the others' as they said where they are.
pub fn presences(stage: u32) -> Option<(u8, Vec<Presence>)> {
    let guard = super::super::COOP.lock().unwrap();
    let coop = guard.as_ref()?;
    let me = coop.session.my_id()?;
    let others = coop
        .infos
        .iter()
        .filter(|&(&id, _)| id != me)
        .map(|(&id, info)| Presence { id, here: !info.stage.is_empty() && stage_key(&info.stage, info.scenario as u8) == stage, blank: info.stage.is_empty() })
        .collect();
    Some((me, others))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: u8) -> Presence {
        Presence { id, here: true, blank: false }
    }

    #[test]
    fn the_lowest_id_here_leads() {
        let mut lead = Lead::default();
        lead.update(2, true, false, &[at(1), at(3)]);
        assert_eq!(lead.who(), Some(1));
        lead.update(0, true, false, &[at(1)]);
        assert_eq!(lead.who(), Some(0));
    }

    #[test]
    fn those_in_other_stages_do_not_lead() {
        let mut lead = Lead::default();
        lead.update(2, true, false, &[Presence { id: 0, here: false, blank: false }, at(1)]);
        assert_eq!(lead.who(), Some(1));
    }

    #[test]
    fn once_settled_the_one_leading_stays_when_a_lower_id_arrives() {
        let mut lead = Lead::default();
        lead.update(1, true, true, &[]);
        assert_eq!(lead.who(), Some(1));
        lead.update(1, true, true, &[at(0)]);
        assert_eq!(lead.who(), Some(1));
        lead.update(1, true, false, &[at(0)]);
        assert_eq!(lead.who(), Some(0), "in the first seconds the lowest id still takes it");
    }

    #[test]
    fn a_lead_who_left_is_replaced_but_one_between_stages_is_waited_for() {
        let mut lead = Lead::default();
        lead.update(1, true, true, &[at(0)]);
        assert_eq!(lead.who(), Some(0));
        lead.update(1, true, true, &[Presence { id: 0, here: false, blank: true }]);
        assert_eq!(lead.who(), Some(0));
        lead.update(1, true, true, &[]);
        assert_eq!(lead.who(), Some(1));
    }

    #[test]
    fn a_claim_leads_until_the_claimant_leaves() {
        let mut lead = Lead::default();
        lead.claim(3);
        lead.update(0, true, true, &[at(3)]);
        assert_eq!(lead.who(), Some(3));
        lead.claim(2);
        lead.update(0, true, true, &[at(2), at(3)]);
        assert_eq!(lead.who(), Some(2));
        lead.update(0, true, true, &[at(3)]);
        assert_eq!(lead.who(), Some(0));
    }

    #[test]
    fn the_lead_is_taken_from_a_claimant_and_kept() {
        let mut lead = Lead::default();
        lead.claim(0);
        lead.take(1, 1000);
        lead.update(0, true, true, &[at(1)]);
        assert_eq!(lead.who(), Some(1));
        lead.take(0, 5000);
        lead.update(1, true, true, &[at(0)]);
        assert_eq!(lead.who(), Some(0));
    }

    #[test]
    fn of_two_who_take_it_at_once_the_lower_id_leads_in_every_game() {
        for order in [[1, 2], [2, 1]] {
            let mut lead = Lead::default();
            lead.claim(0);
            order.into_iter().for_each(|id| lead.take(id, 1000));
            assert_eq!(lead.who(), Some(1), "{order:?}");
        }
    }

    #[test]
    fn nobody_leads_outside_a_stage() {
        let mut lead = Lead::default();
        lead.update(0, false, true, &[at(1)]);
        assert_eq!(lead.who(), None);
    }
}
