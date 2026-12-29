//! What the party shows: the state turned into what the player list and the picture draw, and the words of its notices.

use sb4_coop::party::{Event, MAPS, Phase, Role, State};
use sb4_render::coop_panel::{self, PartyChoices, PartyPhase, PartyPlayer, PartyRole, PartyView};

use super::{Coop, Shared, frame, left_ms, with};

pub(super) fn panel_role(role: Role) -> PartyRole {
    match role {
        Role::None => PartyRole::None,
        Role::Hider => PartyRole::Hider,
        Role::Seeker => PartyRole::Seeker,
    }
}

fn panel_phase(phase: Phase) -> PartyPhase {
    match phase {
        Phase::Off => PartyPhase::Off,
        Phase::Lobby => PartyPhase::Lobby,
        Phase::Loading => PartyPhase::Loading,
        Phase::Hide => PartyPhase::Hide,
        Phase::Seek => PartyPhase::Seek,
        Phase::End => PartyPhase::End,
    }
}

/// The party's two lines on Discord, and how long the phase still takes when that is worth counting down.
pub fn discord_lines() -> Option<(String, String, Option<u32>)> {
    let role = super::my_role();
    with(|s| {
        let state = &s.view;
        if state.phase == Phase::Off {
            return None;
        }
        let map = usize::from(state.map).checked_sub(1).and_then(|at| MAPS.get(at)).map(|(_, name)| *name);
        let details = map.map_or("Hide and Seek".to_owned(), |map| format!("Hide and Seek: {map}"));
        let round = format!("Round {}", state.round);
        let seeker = role == Role::Seeker;
        let text = match state.phase {
            Phase::Off | Phase::Lobby => "In the lobby".to_owned(),
            Phase::End => format!("{round} · The {} won", if state.winner == 1 { "seekers" } else { "hiders" }),
            _ if role == Role::None => format!("{round} · Watching, plays the next one"),
            Phase::Loading => format!("{round} is starting"),
            Phase::Hide => format!("{round} · {}", if seeker { "Seeker, about to seek" } else { "Hiding" }),
            Phase::Seek => format!("{round} · {}", if seeker { "Seeking" } else { "Hiding" }),
        };
        Some((details, text, state.phase.playing().then(|| left_ms(s))))
    })
}

/// A player's name for the notices; this player's own too.
fn who(coop: &Coop, me: u8, id: u8) -> String {
    if id == me { coop.name.clone() } else { coop.names.get(&id).cloned().unwrap_or_else(|| "?".to_owned()) }
}

pub(super) fn event_text(coop: &Coop, me: u8, event: Event) -> String {
    match event {
        Event::Caught { hider, seeker } => format!("{} was caught by {}!", who(coop, me, hider), who(coop, me, seeker)),
        Event::Out { id } => format!("{} is out: a seeker now!", who(coop, me, id)),
    }
}

/// Keeps each player's name with their role, for the name tags.
pub(super) fn roles(s: &mut Shared, coop: &Coop, me: u8) {
    s.roles = s.view.members.iter().map(|m| (who(coop, me, m.id), m.role)).collect();
}

/// Tells the list and the picture how the party stands.
pub(crate) fn publish(coop: &Coop, me: u8) {
    let view = with(|s| build(s, coop, me));
    coop_panel::set_party(view);
}

fn map_name(map: u8) -> String {
    MAPS.get(usize::from(map).wrapping_sub(1)).map_or_else(|| "Random".to_owned(), |m| m.1.to_owned())
}

fn build(s: &Shared, coop: &Coop, me: u8) -> Option<PartyView> {
    let state = &s.view;
    if state.phase == Phase::Off && !coop.hosting {
        return None;
    }
    let present = |id: u8| id == me || coop.names.contains_key(&id);
    let players: Vec<PartyPlayer> = state
        .members
        .iter()
        .filter(|m| present(m.id))
        .map(|m| PartyPlayer {
            id: m.id,
            name: who(coop, me, m.id),
            role: panel_role(m.role),
            score: m.score,
            gain: m.gain,
            catches: m.catches,
            free_secs: m.free_secs,
            you: m.id == me,
            face: coop.infos.get(&m.id).map(crate::coop::place::face).unwrap_or_default(),
        })
        .collect();
    let choices = &state.settings;
    let seeker_name = if choices.seeker == sb4_coop::party::NO_SEEKER { choices.next.label().to_owned() } else { who(coop, me, choices.seeker) };
    let round_map = if state.phase.in_round() { map_name(state.map) } else { String::new() };
    Some(PartyView {
        phase: panel_phase(state.phase),
        round: state.round,
        winner: state.winner,
        round_map,
        left_ms: left_ms(s),
        host: coop.hosting,
        me: panel_role(state.role_of(me)),
        result: result(state, me, |id| who(coop, me, id)),
        choices: PartyChoices {
            hide_secs: choices.hide_secs,
            seek_secs: choices.seek_secs,
            map: choices.map,
            map_name: map_name(choices.map),
            map_names: MAPS.iter().map(|m| m.1.to_owned()).collect(),
            next: choices.next as u8,
            seeker: (choices.seeker != sb4_coop::party::NO_SEEKER).then_some(choices.seeker),
            seeker_name,
        },
        returns: frame::returns(state.role_of(me)),
        watching: frame::watching(),
        players,
    })
}

/// The words of a round's result and whether this player's side won it: a player who took no part counts as a winner.
fn result(state: &State, me: u8, name: impl Fn(u8) -> String) -> Option<(String, bool)> {
    if state.phase != Phase::End || state.winner == 0 {
        return None;
    }
    let free: Vec<u8> = state.members.iter().filter(|m| m.role == Role::Hider).map(|m| m.id).collect();
    let lone = state.winner == 2 && free.len() == 1;
    let side = match (state.winner, free.as_slice()) {
        (1, _) => "SEEKERS".to_owned(),
        (_, [only]) => name(*only).to_uppercase(),
        _ => "HIDERS".to_owned(),
    };
    let won = match state.member(me) {
        Some(m) if m.role != Role::None => {
            if state.winner == 1 {
                m.role == Role::Seeker && m.free_secs == 0
            } else {
                m.role == Role::Hider
            }
        }
        _ => true,
    };
    Some((format!("{side} WIN{}", if lone { "S!" } else { "!" }), won))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_coop::party::Member;

    fn member(id: u8, role: Role, free_secs: u16) -> Member {
        Member { id, role, free_secs, ..Member::default() }
    }

    fn ended(winner: u8, members: Vec<Member>) -> State {
        State { phase: Phase::End, winner, map: 1, members, ..State::default() }
    }

    #[test]
    fn the_result_names_the_side_or_the_last_hider() {
        let name = |id: u8| ["Ann", "Bob", "Cy"][usize::from(id)].to_owned();
        let seekers = ended(1, vec![member(0, Role::Seeker, 0), member(1, Role::Seeker, 9)]);
        assert_eq!(result(&seekers, 0, name).unwrap().0, "SEEKERS WIN!");
        let hiders = ended(2, vec![member(0, Role::Seeker, 0), member(1, Role::Hider, 0xFFFF), member(2, Role::Hider, 0xFFFF)]);
        assert_eq!(result(&hiders, 0, name).unwrap().0, "HIDERS WIN!");
        let lone = ended(2, vec![member(0, Role::Seeker, 0), member(1, Role::Hider, 0xFFFF)]);
        assert_eq!(result(&lone, 0, name).unwrap().0, "BOB WINS!");
    }

    #[test]
    fn a_player_wins_with_their_side_and_a_watcher_always_does() {
        let name = |_: u8| String::new();
        let seekers = ended(1, vec![member(0, Role::Seeker, 0), member(1, Role::Seeker, 9)]);
        assert!(result(&seekers, 0, name).unwrap().1, "a seeker all round");
        assert!(!result(&seekers, 1, name).unwrap().1, "a hider caught seeks, but was caught");
        assert!(result(&seekers, 7, name).unwrap().1, "no part in it");
        let hiders = ended(2, vec![member(0, Role::Seeker, 0), member(1, Role::Hider, 0xFFFF)]);
        assert!(!result(&hiders, 0, name).unwrap().1);
        assert!(result(&hiders, 1, name).unwrap().1);
        assert!(result(&State::default(), 0, name).is_none());
    }
}
