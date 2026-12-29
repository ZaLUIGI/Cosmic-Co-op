//! A player who comes into a stage that others have played in is told what has happened in it, by the player who was there first
//! (the one with the lowest id).

use sb4_runtime::Cpu;

use super::events::{Held, Snapshot, SwitchKey, WorldEvent};
use super::lead::SETTLE_FRAMES;
use super::{World, blocks, broken, comet_time, panels, send, send_to, whereabouts, with};

/// What a snapshot asks for, as events to apply one at a time.
pub(super) fn events(snapshot: Snapshot) -> impl Iterator<Item = WorldEvent> {
    let switches = snapshot.switches.into_iter().filter_map(|held| match held.key {
        SwitchKey::Stage { zone, id, global } => Some(WorldEvent::Switch { zone, id, global, on: held.on }),
        SwitchKey::Bit(bit) => held.on.then_some(WorldEvent::GlobalSwitch { bit }),
    });
    let dead = snapshot.dead.into_iter().map(|id| WorldEvent::ActorDead { id });
    let counter = (snapshot.coins != 0 || snapshot.purple_coins != 0)
        .then_some(WorldEvent::Counter { coins: snapshot.coins, purple: snapshot.purple_coins, lives: 0 });
    let stars = snapshot.stars.into_iter().map(|id| WorldEvent::StarAppears { id });
    let rescued = snapshot.rescued.into_iter().map(|id| WorldEvent::Stray { id });
    switches.chain(dead).chain(counter).chain(stars).chain(rescued)
}

impl World {
    /// Something has happened in this stage that a newcomer must be told.
    fn has_news(&self) -> bool {
        !(self.switches.is_empty() && self.dead_ids.is_empty() && self.stars_appeared.is_empty() && self.rescued.is_empty())
            || self.counts.any()
            || self.opened.any()
            || !panels::yellow_in(self).is_empty()
            || !blocks::moved_in(self).is_empty()
            || !broken::broken_in(self).is_empty()
            || !self.coins_taken.is_empty()
            || !self.childless.is_empty()
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            switches: self.switches.iter().map(|(&key, &on)| Held { key, on }).collect(),
            dead: self.dead_ids.iter().copied().collect(),
            coins: self.counts.coins,
            purple_coins: self.counts.purple,
            stars: self.stars_appeared.iter().copied().collect(),
            rescued: self.rescued.iter().copied().collect(),
            ..Snapshot::default()
        }
    }

    /// The players who came into this stage since last looked, if this player is the one to tell them.
    fn arrivals(&mut self, me: u8, others: &[(u8, u32)]) -> Vec<u8> {
        let before = std::mem::take(&mut self.remote_stage);
        let mut to_tell = Vec::new();
        for &(player, at) in others {
            self.remote_stage.insert(player, at);
            if before.get(&player).copied().unwrap_or(0) == at || at == 0 || at != self.stage {
                continue;
            }
            self.bosses.tell_again();
            self.newcomer = true;
            let someone_first = others.iter().any(|&(other, _)| other < me && other != player && before.get(&other) == Some(&self.stage));
            if !someone_first {
                to_tell.push(player);
            }
        }
        to_tell
    }

    /// Whether this player, `me`, leads and a newcomer must be told so: they would take the lowest id for the leader. In the first
    /// seconds here the lowest id does lead, unless a boss was started.
    fn vouches(&mut self, me: u8, now: u64) -> bool {
        let settled = now > self.stage_since + SETTLE_FRAMES;
        let newcomer = std::mem::take(&mut self.newcomer);
        let leads = newcomer && self.lead.who() == Some(me) && (settled || self.lead.has_claim());
        if leads {
            self.lead.take(me, now);
        }
        leads
    }
}

/// What follows a snapshot, one message each: the cages broken, the Star Bits, the chests opened, the Lumas done, the panels turned,
/// the blocks moved, the objects broken and the coins taken.
fn after_snapshot(w: &World) -> Vec<WorldEvent> {
    let cages = w.opened.cages().map(|id| WorldEvent::CageBroken { id });
    let bits = (w.counts.star_bits != 0).then_some(WorldEvent::StarBits { bits: w.counts.star_bits });
    let chests = w.opened.chests().map(|id| WorldEvent::ChestOpened { id });
    let lumas = w.opened.lumas().map(|id| WorldEvent::LumaDone { id });
    let panels = panels::yellow_in(w).into_iter().map(|id| WorldEvent::PanelFlip { id, side: 1 });
    let blocks = blocks::moved_in(w).into_iter().map(|(id, step)| WorldEvent::BlockStep { id, step });
    let broken = broken::broken_in(w).into_iter().map(|id| WorldEvent::ObjectBroken { id });
    let coins = w.coins_taken.iter().map(|&id| WorldEvent::CoinTaken { id });
    let mandibugs = w.childless.iter().map(|&id| WorldEvent::ChildDown { id });
    cages.chain(bits).chain(chests).chain(lumas).chain(panels).chain(blocks).chain(broken).chain(coins).chain(mandibugs).collect()
}

/// Once a frame: tells the players who just came into this stage who leads it and what has happened in it.
pub(super) fn offer(c: &mut Cpu) {
    let Some((me, others)) = whereabouts() else { return };
    let (to_tell, leads) = with(|w| (w.arrivals(me, &others), w.vouches(me, crate::warp::frame())));
    if leads {
        send(WorldEvent::BossTake);
    }
    if to_tell.is_empty() {
        return;
    }
    if let Some(time) = comet_time::news(c) {
        to_tell.iter().for_each(|&player| send_to(player, time.clone()));
    }
    let Some((snapshot, after)) = with(|w| w.has_news().then(|| (w.snapshot(), after_snapshot(w)))) else {
        return;
    };
    for player in to_tell {
        send_to(player, WorldEvent::Snapshot(snapshot.clone()));
        for event in &after {
            send_to(player, event.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_in(stage: u32) -> World {
        World { stage, ..World::default() }
    }

    #[test]
    fn a_snapshot_is_applied_as_the_switches_the_dead_and_the_stars() {
        let snapshot = Snapshot {
            switches: vec![
                Held { key: SwitchKey::Stage { zone: 1, id: 2, global: false }, on: true },
                Held { key: SwitchKey::Bit(7), on: false },
                Held { key: SwitchKey::Bit(8), on: true },
            ],
            dead: vec![11],
            stars: vec![0],
            ..Snapshot::default()
        };
        let events: Vec<_> = events(snapshot).collect();
        assert_eq!(
            events,
            [
                WorldEvent::Switch { zone: 1, id: 2, global: false, on: true },
                WorldEvent::GlobalSwitch { bit: 8 },
                WorldEvent::ActorDead { id: 11 },
                WorldEvent::StarAppears { id: 0 },
            ]
        );
    }

    #[test]
    fn a_snapshot_gives_the_counters_after_the_dead_and_the_rescued_last() {
        let snapshot = Snapshot { dead: vec![11], coins: 4, purple_coins: 0, stars: vec![0], rescued: vec![9], ..Snapshot::default() };
        let events: Vec<_> = events(snapshot).collect();
        assert_eq!(
            events,
            [
                WorldEvent::ActorDead { id: 11 },
                WorldEvent::Counter { coins: 4, purple: 0, lives: 0 },
                WorldEvent::StarAppears { id: 0 },
                WorldEvent::Stray { id: 9 },
            ]
        );
        assert!(events_of_nothing());
    }

    fn events_of_nothing() -> bool {
        events(Snapshot::default()).next().is_none()
    }

    #[test]
    fn what_follows_a_snapshot_comes_in_order() {
        let mut world = world_in(5);
        world.opened.chests.insert(1);
        world.counts.star_bits = 30;
        assert!(world.has_news());
        let after = after_snapshot(&world);
        assert_eq!(after, [WorldEvent::StarBits { bits: 30 }, WorldEvent::ChestOpened { id: 1 }]);
    }

    #[test]
    fn the_player_who_was_here_first_tells_the_newcomer() {
        let mut host = world_in(5);
        host.remote_stage.insert(1, 0);
        assert_eq!(host.arrivals(0, &[(1, 5)]), [1]);
        assert!(host.arrivals(0, &[(1, 5)]).is_empty(), "told once");
    }

    #[test]
    fn a_leader_with_a_higher_id_tells_a_newcomer_once() {
        let mut leader = world_in(5);
        leader.remote_stage.insert(0, 5);
        leader.lead.claim(1);
        assert!(!leader.vouches(1, 10), "no one came");
        leader.arrivals(1, &[(0, 5), (2, 5)]);
        assert!(leader.vouches(1, 11));
        assert!(!leader.vouches(1, 12), "told once");
    }

    #[test]
    fn only_a_settled_leader_tells_a_newcomer() {
        let mut follower = world_in(5);
        follower.lead.claim(1);
        follower.arrivals(0, &[(1, 5), (2, 5)]);
        assert!(!follower.vouches(0, SETTLE_FRAMES + 1), "another leads");
        let mut early = world_in(5);
        early.lead.update(1, true, false, &[]);
        early.arrivals(1, &[(0, 5)]);
        assert!(!early.vouches(1, SETTLE_FRAMES), "in the first seconds the lowest id leads");
        early.arrivals(1, &[(0, 0)]);
        early.arrivals(1, &[(0, 5)]);
        assert!(early.vouches(1, SETTLE_FRAMES + 1));
    }

    #[test]
    fn a_player_with_someone_lower_here_does_not_tell() {
        let mut guest = world_in(5);
        guest.remote_stage.insert(0, 5);
        guest.remote_stage.insert(2, 0);
        assert!(guest.arrivals(1, &[(0, 5), (2, 5)]).is_empty());
    }

    #[test]
    fn those_in_other_stages_or_none_are_not_told() {
        let mut host = world_in(5);
        assert!(host.arrivals(0, &[(1, 6), (2, 0)]).is_empty());
    }

    #[test]
    fn a_stage_nothing_happened_in_has_no_news() {
        let mut world = world_in(5);
        assert!(!world.has_news());
        world.stars_appeared.insert(0);
        assert!(world.has_news());
    }
}
