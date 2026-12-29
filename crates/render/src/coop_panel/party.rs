//! What the game says of a Hide and Seek party: who plays what, the clock, the result, and the host's choices for the list.
//! The list shows the choices and takes them as [`PartyCommand`]s; the picture shows the clock, the blind seekers' screen, the
//! round's result and the board of points.

use std::time::Instant;

use sb4_settings::Portrait;

use super::state;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PartyPhase {
    #[default]
    Off,
    Lobby,
    Loading,
    Hide,
    Seek,
    End,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PartyRole {
    #[default]
    None,
    Hider,
    Seeker,
}

/// One player of the party.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartyPlayer {
    pub id: u8,
    pub name: String,
    pub role: PartyRole,
    pub score: u16,
    pub gain: u8,
    pub catches: u8,
    /// Seconds free in Seek: 0 for a seeker all round, 0xFFFF for a hider never caught.
    pub free_secs: u16,
    pub you: bool,
    pub face: Portrait,
}

/// The returns of this player in the round.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartyReturns {
    /// A hider's returns left.
    pub left: Option<u8>,
    /// Seconds a seeker waits before the next.
    pub wait_secs: u32,
    /// Checkpoints touched.
    pub flags: u8,
}

/// The host's choices, as the list shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartyChoices {
    pub hide_secs: u16,
    pub seek_secs: u16,
    /// The map picked: 0 for any, else a map's number counted from 1 with its name; and the names of all the maps.
    pub map: u8,
    pub map_name: String,
    pub map_names: Vec<String>,
    /// Who seeks next: a rule (0 to 2) or a player.
    pub next: u8,
    pub seeker: Option<u8>,
    pub seeker_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartyView {
    pub phase: PartyPhase,
    pub round: u16,
    /// 0 not decided, 1 the seekers won, 2 the hiders.
    pub winner: u8,
    /// The map of the round; empty before one is picked.
    pub round_map: String,
    pub left_ms: u32,
    pub host: bool,
    pub me: PartyRole,
    pub players: Vec<PartyPlayer>,
    pub choices: PartyChoices,
    pub returns: PartyReturns,
    /// The words of the round's result and whether this player's side won it.
    pub result: Option<(String, bool)>,
    /// The camera is on another player: this player is not in the round.
    pub watching: bool,
}

/// What a press on the list's party buttons asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartyCommand {
    Mode(bool),
    HideTime(u16),
    SeekTime(u16),
    /// A map's number counted from 1, or 0 for any.
    Map(u8),
    /// A rule for who seeks next.
    Next(u8),
    Seeker(Option<u8>),
    Start,
    /// To the round's start (0) or the n-th checkpoint.
    Return(u8),
}

/// The party as it is now, or none when the session is plain co-op.
pub fn set_party(view: Option<PartyView>) {
    let mut state = state();
    let now = Instant::now();
    let ending = view.as_ref().is_some_and(|v| v.phase == PartyPhase::End);
    let was_ending = state.party.as_ref().is_some_and(|(v, _, _)| v.phase == PartyPhase::End);
    let ended_at = if ending && !was_ending { Some(now) } else { state.party.as_ref().and_then(|p| p.2).filter(|_| ending) };
    state.party = view.map(|v| (v, now, ended_at));
}

/// What the board says a player's round was: who stayed free how long, and how many they caught. `free_secs` is the time they
/// stayed free in seconds plus one, 0 for a seeker, and `u16::MAX` for a hider never caught.
pub fn round_text(p: &PartyPlayer) -> String {
    let got = if p.catches == 1 { "1 catch".to_owned() } else { format!("{} catches", p.catches) };
    match p.free_secs {
        u16::MAX => "never caught!".to_owned(),
        0 if p.catches > 0 => got,
        0 => "no catches".to_owned(),
        free => {
            let caught = format!("caught at {}:{:02}", (free - 1) / 60, (free - 1) % 60);
            if p.catches > 0 { format!("{caught}, {got}") } else { caught }
        }
    }
}

/// The players by points, most first; those with as many keep their order.
pub fn ranked(players: &[PartyPlayer]) -> Vec<&PartyPlayer> {
    let mut rows: Vec<&PartyPlayer> = players.iter().collect();
    rows.sort_by(|a, b| b.score.cmp(&a.score));
    rows
}

/// What the list says after a player's name: the role in a round, and the points.
pub fn party_standing(role: PartyRole, score: u16, in_round: bool) -> String {
    let role = match (in_round, role) {
        (true, PartyRole::Seeker) => " [seeker]",
        (true, PartyRole::Hider) => " [hider]",
        _ => "",
    };
    format!("{role}  {score} pts")
}

/// The status line of the list.
pub fn status_line(view: &PartyView) -> String {
    const PHASES: [&str; 6] = ["", "lobby", "loading the stage", "hiding", "seeking", "round over"];
    let phase = view.phase as usize;
    let where_ = if phase >= PartyPhase::Loading as usize {
        view.round_map.clone()
    } else if view.host {
        format!("next map: {}", view.choices.map_name)
    } else {
        String::new()
    };
    let round = u32::from(view.round) + u32::from(view.phase == PartyPhase::Lobby);
    format!("Hide and Seek: round {round}, {}{}{where_}", PHASES[phase], if where_.is_empty() { "" } else { ", " })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(role: PartyRole, free_secs: u16, catches: u8) -> PartyPlayer {
        PartyPlayer { role, free_secs, catches, score: 7, ..PartyPlayer::default() }
    }

    #[test]
    fn the_board_words_a_round() {
        assert_eq!(round_text(&player(PartyRole::Hider, 0xFFFF, 0)), "never caught!");
        assert_eq!(round_text(&player(PartyRole::Seeker, 0, 0)), "no catches");
        assert_eq!(round_text(&player(PartyRole::Seeker, 0, 1)), "1 catch");
        assert_eq!(round_text(&player(PartyRole::Seeker, 0, 3)), "3 catches");
        assert_eq!(round_text(&player(PartyRole::Seeker, 66, 0)), "caught at 1:05");
        assert_eq!(round_text(&player(PartyRole::Seeker, 66, 2)), "caught at 1:05, 2 catches");
    }

    #[test]
    fn the_list_names_roles_only_in_a_round() {
        assert_eq!(party_standing(PartyRole::Seeker, 7, true), " [seeker]  7 pts");
        assert_eq!(party_standing(PartyRole::Seeker, 7, false), "  7 pts");
    }

    #[test]
    fn the_status_line_names_the_phase_and_the_map() {
        let mut view = PartyView { phase: PartyPhase::Lobby, host: true, round: 2, ..PartyView::default() };
        view.choices.map_name = "Random".into();
        assert_eq!(status_line(&view), "Hide and Seek: round 3, lobby, next map: Random");
        view.host = false;
        assert_eq!(status_line(&view), "Hide and Seek: round 3, lobby");
        view = PartyView { phase: PartyPhase::Seek, round: 3, round_map: "Fluffy Bluff".into(), ..PartyView::default() };
        assert_eq!(status_line(&view), "Hide and Seek: round 3, seeking, Fluffy Bluff");
    }
}
