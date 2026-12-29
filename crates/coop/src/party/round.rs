//! The host's side of a party: phases, who plays what, catches and points.

use super::pick::{Dice, pick_map, pick_seekers, seekers_of};
use super::{CATCH_POINTS, Event, FREE_ALL_ROUND, FREE_BONUS, FREE_SECS_PER_POINT, Member, Phase, Role, Settings, State};

/// How long a player has to get the stage up before the round starts without them.
const LOAD_MS: u64 = 30_000;
/// How long the result stays before the lobby.
const END_MS: u64 = 8_000;
/// Nobody is caught this soon after the seekers are let go.
const GRACE_MS: u64 = 2_000;
/// The most a player's free time counts as, one short of "never caught".
const MOST_FREE_SECS: u32 = 0xFFFE;

pub struct Party {
    state: State,
    /// When the phase began and how long it lasts.
    began: u64,
    phase_ms: u64,
    seek_began: u64,
    loaded: Vec<u8>,
    /// Seconds into Seek at which each caught player was caught.
    caught_at: Vec<(u8, u32)>,
    last_map: Option<u8>,
    last_seekers: Vec<u8>,
    dice: Dice,
}

impl Party {
    pub fn new(settings: Settings, seed: u64) -> Party {
        let state = State { phase: Phase::Lobby, settings: settings.clamped(), ..State::default() };
        Party {
            state,
            began: 0,
            phase_ms: 0,
            seek_began: 0,
            loaded: Vec::new(),
            caught_at: Vec::new(),
            last_map: None,
            last_seekers: Vec::new(),
            dice: Dice::new(seed),
        }
    }

    pub fn phase(&self) -> Phase {
        self.state.phase
    }

    pub fn round(&self) -> u16 {
        self.state.round
    }

    /// What everyone is told, with the time left as of `now` (milliseconds on any clock that only runs forward).
    pub fn state(&self, now: u64) -> State {
        let left_ms = if matches!(self.state.phase, Phase::Lobby | Phase::Off) { 0 } else { (self.began + self.phase_ms).saturating_sub(now) };
        State { left_ms: left_ms.min(u64::from(u32::MAX)) as u32, ..self.state.clone() }
    }

    /// The host changes what the rounds to come are played by.
    pub fn set_settings(&mut self, settings: Settings) {
        self.state.settings = settings.clamped();
    }

    /// Begins a round with everyone in `present`, if the party is in its lobby and there are two to play.
    pub fn start(&mut self, now: u64, present: &[u8]) -> bool {
        if self.state.phase != Phase::Lobby || present.len() < 2 {
            return false;
        }
        self.add_members(present);
        let seekers = pick_seekers(present, &self.state.settings, &self.state.members, &self.last_seekers, &mut self.dice);
        let map = pick_map(&self.state.settings, self.last_map, &mut self.dice);
        for m in &mut self.state.members {
            m.role = match (present.contains(&m.id), seekers.contains(&m.id)) {
                (false, _) => Role::None,
                (true, true) => Role::Seeker,
                (true, false) => Role::Hider,
            };
            (m.gain, m.catches, m.free_secs) = (0, 0, 0);
        }
        self.state.round = self.state.round.wrapping_add(1);
        self.state.map = map + 1;
        self.state.winner = 0;
        self.last_map = Some(map);
        self.last_seekers = seekers;
        self.loaded.clear();
        self.caught_at.clear();
        self.enter(Phase::Loading, now, LOAD_MS);
        true
    }

    /// A player's stage for this round is up.
    pub fn loaded(&mut self, id: u8, round: u16) {
        if self.state.phase == Phase::Loading && round == self.state.round && self.role(id) != Role::None && !self.loaded.contains(&id) {
            self.loaded.push(id);
        }
    }

    /// Moves the round on. True when what everyone is told changed.
    pub fn tick(&mut self, now: u64, present: &[u8]) -> bool {
        let before = self.state.clone();
        self.add_members(present);
        if self.state.phase.in_round() {
            self.drop_absent(present);
        }
        let over = now >= self.began + self.phase_ms;
        match self.state.phase {
            Phase::Loading if over || self.everyone_loaded() => self.begin_hide(now),
            Phase::Hide | Phase::Seek => self.play_on(now, over),
            Phase::End if over => self.back_to_lobby(),
            _ => {}
        }
        self.state != before
    }

    /// `seeker` reached `hider`, and stands near enough as the host sees it.
    pub fn catch(&mut self, now: u64, hider: u8, seeker: u8, near: bool) -> Option<Event> {
        let waited = now >= self.seek_began + GRACE_MS;
        if self.state.phase != Phase::Seek || !waited || !near || self.role(hider) != Role::Hider || self.role(seeker) != Role::Seeker {
            return None;
        }
        if let Some(m) = self.member_mut(seeker) {
            m.score = m.score.saturating_add(CATCH_POINTS);
            m.gain = m.gain.saturating_add(CATCH_POINTS as u8);
            m.catches = m.catches.saturating_add(1);
        }
        self.make_seeker(now, hider);
        Some(Event::Caught { hider, seeker })
    }

    /// A hider died: they seek now.
    pub fn out(&mut self, now: u64, id: u8, round: u16) -> Option<Event> {
        if self.state.phase != Phase::Seek || round != self.state.round || self.role(id) != Role::Hider {
            return None;
        }
        self.make_seeker(now, id);
        Some(Event::Out { id })
    }

    fn role(&self, id: u8) -> Role {
        self.state.role_of(id)
    }

    fn member_mut(&mut self, id: u8) -> Option<&mut Member> {
        self.state.members.iter_mut().find(|m| m.id == id)
    }

    fn enter(&mut self, phase: Phase, now: u64, ms: u64) {
        self.state.phase = phase;
        self.began = now;
        self.phase_ms = ms;
    }

    fn add_members(&mut self, present: &[u8]) {
        for &id in present {
            if self.state.member(id).is_none() {
                self.state.members.push(Member { id, ..Member::default() });
            }
        }
    }

    fn drop_absent(&mut self, present: &[u8]) {
        for m in self.state.members.iter_mut().filter(|m| !present.contains(&m.id)) {
            m.role = Role::None;
        }
    }

    fn everyone_loaded(&self) -> bool {
        self.state.members.iter().filter(|m| m.role != Role::None).all(|m| self.loaded.contains(&m.id))
    }

    /// A hider whose stage did not come up seeks instead, unless they are the last hider.
    fn begin_hide(&mut self, now: u64) {
        let late: Vec<u8> = self.state.members.iter().filter(|m| m.role == Role::Hider && !self.loaded.contains(&m.id)).map(|m| m.id).collect();
        for id in late {
            if self.count(Role::Hider) > 1 {
                if let Some(m) = self.member_mut(id) {
                    m.role = Role::Seeker;
                }
            }
        }
        self.enter(Phase::Hide, now, u64::from(self.state.settings.hide_secs) * 1000);
    }

    fn count(&self, role: Role) -> usize {
        self.state.members.iter().filter(|m| m.role == role).count()
    }

    fn seconds_into_seek(&self, now: u64) -> u32 {
        if self.state.phase == Phase::Seek { (now.saturating_sub(self.seek_began) / 1000) as u32 } else { 0 }
    }

    fn make_seeker(&mut self, now: u64, id: u8) {
        let secs = self.seconds_into_seek(now);
        if let Some(m) = self.member_mut(id) {
            m.role = Role::Seeker;
        }
        self.caught_at.push((id, secs));
    }

    fn play_on(&mut self, now: u64, over: bool) {
        if self.state.phase == Phase::Hide {
            if over {
                self.seek_began = now;
                self.enter(Phase::Seek, now, u64::from(self.state.settings.seek_secs) * 1000);
            }
            return;
        }
        let (hiders, seekers) = (self.count(Role::Hider), self.count(Role::Seeker));
        if hiders == 0 {
            self.end_round(now, 1);
        } else if seekers == 0 && hiders < 2 {
            self.end_round(now, 2);
        } else if seekers == 0 {
            let first = self.state.members.iter().find(|m| m.role == Role::Hider).map(|m| m.id);
            if let Some(id) = first {
                self.make_seeker(now, id);
            }
        } else if over {
            self.end_round(now, 2);
        }
    }

    /// Points for the time each player stayed free, and the result.
    fn end_round(&mut self, now: u64, winner: u8) {
        let secs = self.seconds_into_seek(now).min(u32::from(self.state.settings.seek_secs));
        let caught = std::mem::take(&mut self.caught_at);
        for m in self.state.members.iter_mut().filter(|m| m.role != Role::None) {
            let since = caught.iter().find(|c| c.0 == m.id).map(|c| c.1);
            let (points, free) = match (m.role, since) {
                (Role::Hider, _) => (secs / FREE_SECS_PER_POINT + FREE_BONUS, FREE_ALL_ROUND),
                (_, Some(s)) => (s / FREE_SECS_PER_POINT, (s + 1).min(MOST_FREE_SECS) as u16),
                _ => (0, 0),
            };
            m.score = m.score.saturating_add(points as u16);
            m.gain = u32::from(m.gain).saturating_add(points).min(255) as u8;
            m.free_secs = free;
        }
        self.state.winner = winner;
        self.enter(Phase::End, now, END_MS);
    }

    fn back_to_lobby(&mut self) {
        self.last_seekers = seekers_of(&self.state.members);
        for m in &mut self.state.members {
            m.role = Role::None;
        }
        self.state.phase = Phase::Lobby;
        self.state.map = 0;
        self.state.winner = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIDE: u64 = 45_000;

    fn started(present: &[u8]) -> Party {
        let mut party = Party::new(Settings::default(), 11);
        assert!(party.start(0, present));
        party
    }

    /// A party with everyone loaded and the seekers let go at 45 s.
    fn seeking(present: &[u8]) -> Party {
        let mut party = started(present);
        for &id in present {
            party.loaded(id, 1);
        }
        assert!(party.tick(10, present));
        assert_eq!(party.phase(), Phase::Hide);
        assert!(party.tick(10 + HIDE, present));
        assert_eq!(party.phase(), Phase::Seek);
        party
    }

    fn seeker_and_hider(party: &Party) -> (u8, u8) {
        let s = party.state(0);
        let find = |role| s.members.iter().find(|m| m.role == role).unwrap().id;
        (find(Role::Seeker), find(Role::Hider))
    }

    #[test]
    fn a_round_needs_two_players() {
        let mut party = Party::new(Settings::default(), 1);
        assert!(!party.start(0, &[0]));
        assert!(party.start(0, &[0, 1]));
        assert_eq!(party.phase(), Phase::Loading);
        assert_eq!(party.state(0).members.iter().filter(|m| m.role == Role::Seeker).count(), 1);
    }

    #[test]
    fn loading_ends_when_everyone_is_in_or_the_time_is_up() {
        let mut party = started(&[0, 1, 2]);
        assert!(!party.tick(1000, &[0, 1, 2]));
        party.loaded(0, 1);
        party.loaded(1, 1);
        party.loaded(2, 7);
        assert_eq!(party.phase(), Phase::Loading, "a wrong round does not count");
        party.tick(31_000, &[0, 1, 2]);
        assert_eq!(party.phase(), Phase::Hide);
    }

    #[test]
    fn a_hider_who_did_not_load_seeks_unless_the_last() {
        let mut party = started(&[0, 1, 2]);
        let seekers = party.state(0).members.iter().filter(|m| m.role == Role::Seeker).map(|m| m.id).collect::<Vec<_>>();
        let hiders: Vec<u8> = (0..3).filter(|id| !seekers.contains(id)).collect();
        party.loaded(seekers[0], 1);
        party.loaded(hiders[0], 1);
        party.tick(31_000, &[0, 1, 2]);
        assert_eq!(party.state(31_000).role_of(hiders[1]), Role::Seeker);
        assert_eq!(party.state(31_000).role_of(hiders[0]), Role::Hider);
        let mut alone = started(&[0, 1]);
        alone.tick(31_000, &[0, 1]);
        assert_eq!(alone.count(Role::Hider), 1, "the last hider stays");
    }

    #[test]
    fn a_catch_needs_the_wait_the_roles_and_the_reach() {
        let mut party = seeking(&[0, 1, 2]);
        let start = 10 + HIDE;
        let (seeker, hider) = seeker_and_hider(&party);
        assert_eq!(party.catch(start + 1000, hider, seeker, true), None, "too soon");
        assert_eq!(party.catch(start + 3000, hider, seeker, false), None, "too far");
        assert_eq!(party.catch(start + 3000, seeker, hider, true), None, "wrong way round");
        assert_eq!(party.catch(start + 3000, hider, seeker, true), Some(Event::Caught { hider, seeker }));
        let s = party.state(0);
        assert_eq!(s.role_of(hider), Role::Seeker);
        let m = s.member(seeker).unwrap();
        assert_eq!((m.score, m.gain, m.catches), (3, 3, 1));
    }

    #[test]
    fn the_last_hider_caught_gives_the_seekers_the_round() {
        let mut party = seeking(&[0, 1]);
        let (seeker, hider) = seeker_and_hider(&party);
        let at = 10 + HIDE + 65_000;
        party.catch(at, hider, seeker, true);
        party.tick(at, &[0, 1]);
        let s = party.state(at);
        assert_eq!((s.phase, s.winner), (Phase::End, 1));
        let caught = s.member(hider).unwrap();
        assert_eq!((caught.score, caught.free_secs), (2, 66), "65 s free is two 30 s, caught at the 66th second");
        assert_eq!(s.member(seeker).unwrap().free_secs, 0);
    }

    #[test]
    fn time_out_gives_free_hiders_the_bonus() {
        let mut party = seeking(&[0, 1, 2]);
        let end = 10 + HIDE + 300_000;
        party.tick(end, &[0, 1, 2]);
        let s = party.state(end);
        assert_eq!((s.phase, s.winner), (Phase::End, 2));
        for m in s.members.iter().filter(|m| m.free_secs == FREE_ALL_ROUND) {
            assert_eq!((m.score, m.gain), (15, 15), "300 s is ten points and 5 for never being caught");
        }
    }

    #[test]
    fn a_death_in_seek_makes_a_seeker_and_only_once() {
        let mut party = seeking(&[0, 1, 2]);
        let (_, hider) = seeker_and_hider(&party);
        assert_eq!(party.out(20_000, hider, 5), None, "another round");
        assert_eq!(party.out(60_000, hider, 1), Some(Event::Out { id: hider }));
        assert_eq!(party.out(61_000, hider, 1), None);
    }

    #[test]
    fn a_seeker_who_leaves_hands_over_or_ends_it() {
        let mut party = seeking(&[0, 1, 2]);
        let (seeker, _) = seeker_and_hider(&party);
        let others: Vec<u8> = (0..3).filter(|&id| id != seeker).collect();
        party.tick(60_000, &others);
        assert_eq!(party.count(Role::Seeker), 1, "a hider takes over");
        let mut pair = seeking(&[0, 1]);
        pair.tick(60_000, &[if seeker_and_hider(&pair).0 == 0 { 1 } else { 0 }]);
        assert_eq!((pair.phase(), pair.state(0).winner), (Phase::End, 2));
    }

    #[test]
    fn the_result_stays_then_the_lobby_returns_and_next_round_picks_fresh() {
        let mut party = seeking(&[0, 1, 2]);
        let end = 10 + HIDE + 300_000;
        party.tick(end, &[0, 1, 2]);
        assert!(!party.tick(end + 7_000, &[0, 1, 2]));
        assert!(party.tick(end + 8_000, &[0, 1, 2]));
        let s = party.state(end + 9_000);
        assert_eq!((s.phase, s.left_ms), (Phase::Lobby, 0));
        assert!(s.members.iter().all(|m| m.role == Role::None));
        assert!(party.start(end + 9_000, &[0, 1, 2]));
        assert_eq!(party.round(), 2);
    }

    #[test]
    fn time_left_counts_down() {
        let party = started(&[0, 1]);
        assert_eq!(party.state(5_000).left_ms, 25_000);
        assert_eq!(party.state(99_000).left_ms, 0);
    }
}
