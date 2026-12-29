//! The host's side of a party in the game: it runs the rounds, judges the catches and tells everyone.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sb4_coop::party::{self, Claims, Event, Message, Party, Request, Settings, State, within_catch};

use super::seeing::{distance, middle};
use super::{Coop, Intent, Shared, clock_ms, set_view, view};

/// How often the state is told when nothing changed, so that a message lost on the way is made up for.
const TELL_EVERY_MS: u64 = 5_000;
/// How old this player's own middle may be to count in judging a catch.
const MIDDLE_FRESH_MS: u128 = 500;

pub(super) struct Hosted {
    party: Party,
    claims: Claims,
    told_at: Option<u64>,
    /// Who was there when the state was last told.
    told_to: Vec<u8>,
    dirty: bool,
}

impl Hosted {
    fn new(settings: Settings) -> Hosted {
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |t| t.as_nanos() as u64);
        Hosted { party: Party::new(settings, seed), claims: Claims::default(), told_at: None, told_to: Vec::new(), dirty: true }
    }
}

pub(super) fn step(s: &mut Shared, coop: &Coop, me: u8, present: &[u8]) {
    let now = clock_ms();
    for intent in std::mem::take(&mut s.intents) {
        apply_intent(s, coop, me, present, intent, now);
    }
    if s.start_when_two && present.len() >= 2 {
        s.start_when_two = false;
        apply_intent(s, coop, me, present, Intent::Start, now);
    }
    let inbox = std::mem::take(&mut s.inbox);
    let middle = s.middle.as_ref().filter(|m| m.at.elapsed().as_millis() < MIDDLE_FRESH_MS).map(|m| (m.stage.clone(), m.scenario, m.point));
    let Some(host) = s.host.as_mut() else { return };
    for (from, message) in inbox {
        if let (Message::Request(request), true) = (message, present.contains(&from)) {
            answer(host, coop, me, present, &middle, from, request, now);
        }
    }
    host.dirty |= host.party.tick(now, present);
    let state = host.party.state(now);
    let due = host.told_at.is_none_or(|at| now >= at + TELL_EVERY_MS) || host.told_to != present;
    if host.dirty || due {
        coop.session.send_world(None, &state.encode());
        host.told_at = Some(now);
        host.told_to = present.to_vec();
        host.dirty = false;
    }
    set_view(s, state, me);
}

fn apply_intent(s: &mut Shared, coop: &Coop, me: u8, present: &[u8], intent: Intent, now: u64) {
    match intent {
        Intent::Mode(true) if s.host.is_none() => s.host = Some(Hosted::new(s.chosen)),
        Intent::Mode(false) if s.host.is_some() => {
            s.host = None;
            coop.session.send_world(None, &State::default().encode());
            set_view(s, State::default(), me);
        }
        Intent::Mode(_) => {}
        Intent::Start => {
            if let Some(host) = s.host.as_mut() {
                host.dirty |= host.party.start(now, present);
            }
        }
        _ => {
            s.chosen = chosen(s.chosen, intent);
            if let Some(host) = s.host.as_mut() {
                host.party.set_settings(s.chosen);
                host.dirty = true;
            }
        }
    }
}

/// The choices after the host's change.
fn chosen(settings: Settings, intent: Intent) -> Settings {
    match intent {
        Intent::Hide(secs) => Settings { hide_secs: secs, ..settings },
        Intent::Seek(secs) => Settings { seek_secs: secs, ..settings },
        Intent::Map(map) => Settings { map, ..settings },
        Intent::Next(rule) => Settings { next: party::Next::from_byte(rule).unwrap_or(settings.next), seeker: party::NO_SEEKER, ..settings },
        Intent::Seeker(player) => Settings { seeker: player.unwrap_or(party::NO_SEEKER), ..settings },
        _ => settings,
    }
    .clamped()
}

fn answer(host: &mut Hosted, coop: &Coop, me: u8, present: &[u8], mine: &Option<(String, u8, [f32; 3])>, from: u8, request: Request, now: u64) {
    match request {
        Request::Loaded { round } => host.party.loaded(from, round),
        Request::Catch { hider, seeker } => {
            let known = present.contains(&hider) && present.contains(&seeker);
            if known && host.claims.accept(now, from, hider, seeker) {
                let near = near(coop, me, mine, hider, seeker);
                let caught = host.party.catch(now, hider, seeker, near);
                tell(host, coop, me, caught);
            }
        }
        Request::Out { round } => {
            let out = host.party.out(now, from, round);
            tell(host, coop, me, out);
        }
    }
}

fn tell(host: &mut Hosted, coop: &Coop, me: u8, event: Option<Event>) {
    let Some(event) = event else { return };
    host.dirty = true;
    coop.session.send_world(None, &event.encode());
    sb4_render::coop_panel::notice(&view::event_text(coop, me, event));
}

/// Whether two players stand in one stage with their middles close enough for a catch.
fn near(coop: &Coop, me: u8, mine: &Option<(String, u8, [f32; 3])>, hider: u8, seeker: u8) -> bool {
    let find = |id: u8| -> Option<(String, u8, [f32; 3])> {
        if id == me {
            return mine.clone();
        }
        coop.players.get(&id).map(|state| (state.stage.clone(), state.scenario, middle(&state.base)))
    };
    match (find(hider), find(seeker)) {
        (Some(a), Some(b)) => a.0 == b.0 && a.1 == b.1 && within_catch(distance(a.2, b.2)),
        _ => false,
    }
}

/// This player's own middle, from the game's frame.
pub(super) fn note_middle(s: &mut Shared, stage: &str, scenario: u8, point: [f32; 3]) {
    s.middle = Some(super::Middle { at: Instant::now(), stage: stage.to_owned(), scenario, point });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hosts_changes_stay_inside_what_the_page_allows() {
        let start = Settings::default();
        assert_eq!(chosen(start, Intent::Hide(5000)).hide_secs, 120);
        assert_eq!(chosen(start, Intent::Seek(3)).seek_secs, 60);
        assert_eq!(chosen(start, Intent::Map(99)).map, 15);
        let named = chosen(start, Intent::Seeker(Some(2)));
        assert_eq!(named.seeker, 2);
        assert_eq!(chosen(named, Intent::Next(1)).seeker, party::NO_SEEKER, "a rule takes the choice of a player back");
    }
}
