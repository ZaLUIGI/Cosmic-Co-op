//! What the players say to each other about a party. These travel inside the session's world messages, led by [`MARK`], so a
//! party's news is for the whole session and not for one stage.

use super::{MAPS, Member, Next, Phase, Role, Settings};
use crate::wire::{MAX_IDS, Reader, Writer};

/// The first byte of a party message: no world event begins with it.
pub const MARK: u8 = 0xF0;

const STATE: u8 = 1;
const REQUEST: u8 = 2;
const EVENT: u8 = 3;

const LOADED: u8 = 1;
const CATCH: u8 = 2;
const OUT: u8 = 3;
const CAUGHT: u8 = 1;
const OUT_NOW: u8 = 2;

pub fn is_party(bytes: &[u8]) -> bool {
    bytes.first() == Some(&MARK)
}

/// Everything a guest shows of the round, as the host last said it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub phase: Phase,
    pub round: u16,
    /// Who won the round: 0 not decided, 1 the seekers, 2 the hiders.
    pub winner: u8,
    /// The map of the round, counted from 1; 0 before one is picked.
    pub map: u8,
    /// Milliseconds left in the phase.
    pub left_ms: u32,
    pub settings: Settings,
    pub members: Vec<Member>,
}

impl State {
    pub fn member(&self, id: u8) -> Option<&Member> {
        self.members.iter().find(|m| m.id == id)
    }

    pub fn role_of(&self, id: u8) -> Role {
        self.member(id).map_or(Role::None, |m| m.role)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(MARK);
        w.u8(STATE);
        w.u8(self.phase as u8);
        w.u16(self.round);
        w.u8(self.winner);
        w.u8(self.map);
        w.u32(self.left_ms);
        w.u8(self.settings.map);
        w.u16(self.settings.hide_secs);
        w.u16(self.settings.seek_secs);
        w.u8(self.settings.next as u8);
        w.u8(self.settings.seeker);
        w.u8(self.members.len().min(MAX_IDS) as u8);
        for m in self.members.iter().take(MAX_IDS) {
            w.u8(m.id);
            w.u8(m.role as u8);
            w.u16(m.score);
            w.u8(m.gain);
            w.u8(m.catches);
            w.u16(m.free_secs);
        }
        w.0
    }

    fn read(r: &mut Reader) -> Option<State> {
        let phase = Phase::from_byte(r.u8()?)?;
        let (round, winner, map, left_ms) = (r.u16()?, r.u8()?, r.u8()?, r.u32()?);
        if winner > 2 || usize::from(map) > MAPS.len() || (phase.in_round() && map == 0) {
            return None;
        }
        let settings = Settings { map: r.u8()?, hide_secs: r.u16()?, seek_secs: r.u16()?, next: Next::from_byte(r.u8()?)?, seeker: r.u8()? };
        let count = usize::from(r.u8()?);
        if count > MAX_IDS || usize::from(settings.map) > MAPS.len() {
            return None;
        }
        let mut members = Vec::with_capacity(count);
        for _ in 0..count {
            members.push(Member {
                id: r.u8()?,
                role: Role::from_byte(r.u8()?)?,
                score: r.u16()?,
                gain: r.u8()?,
                catches: r.u8()?,
                free_secs: r.u16()?,
            });
        }
        Some(State { phase, round, winner, map, left_ms, settings: settings.clamped(), members })
    }
}

/// What a guest asks of the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// This player's stage for the round is up.
    Loaded { round: u16 },
    /// `hider` was reached by `seeker`: either of them says so.
    Catch { hider: u8, seeker: u8 },
    /// This player, a hider, died: out of the round.
    Out { round: u16 },
}

/// What the host tells everyone happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Caught { hider: u8, seeker: u8 },
    Out { id: u8 },
}

/// A message about a party, once decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    State(State),
    Request(Request),
    Event(Event),
}

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(MARK);
        w.u8(REQUEST);
        match *self {
            Request::Loaded { round } => {
                w.u8(LOADED);
                w.u16(round);
            }
            Request::Catch { hider, seeker } => {
                w.u8(CATCH);
                w.u8(hider);
                w.u8(seeker);
            }
            Request::Out { round } => {
                w.u8(OUT);
                w.u16(round);
            }
        }
        w.0
    }
}

impl Event {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(MARK);
        w.u8(EVENT);
        match *self {
            Event::Caught { hider, seeker } => {
                w.u8(CAUGHT);
                w.u8(hider);
                w.u8(seeker);
            }
            Event::Out { id } => {
                w.u8(OUT_NOW);
                w.u8(id);
            }
        }
        w.0
    }
}

impl Message {
    /// A party message, or `None` for anything else or anything that does not hold together.
    pub fn decode(bytes: &[u8]) -> Option<Message> {
        let mut r = Reader::new(bytes);
        if r.u8()? != MARK {
            return None;
        }
        let message = match r.u8()? {
            STATE => Message::State(State::read(&mut r)?),
            REQUEST => Message::Request(match r.u8()? {
                LOADED => Request::Loaded { round: r.u16()? },
                CATCH => Request::Catch { hider: r.u8()?, seeker: r.u8()? },
                OUT => Request::Out { round: r.u16()? },
                _ => return None,
            }),
            EVENT => Message::Event(match r.u8()? {
                CAUGHT => Event::Caught { hider: r.u8()?, seeker: r.u8()? },
                OUT_NOW => Event::Out { id: r.u8()? },
                _ => return None,
            }),
            _ => return None,
        };
        r.finish()?;
        Some(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            phase: Phase::Seek,
            round: 3,
            winner: 0,
            map: 7,
            left_ms: 61_000,
            settings: Settings { map: 0, hide_secs: 45, seek_secs: 300, next: Next::LastFound, seeker: 2 },
            members: vec![
                Member { id: 0, role: Role::Seeker, score: 9, gain: 3, catches: 1, free_secs: 0 },
                Member { id: 1, role: Role::Hider, score: 14, gain: 5, catches: 0, free_secs: 0xFFFF },
            ],
        }
    }

    #[test]
    fn every_message_comes_back_as_sent() {
        assert_eq!(Message::decode(&state().encode()), Some(Message::State(state())));
        for r in [Request::Loaded { round: 9 }, Request::Catch { hider: 1, seeker: 0 }, Request::Out { round: 2 }] {
            assert_eq!(Message::decode(&r.encode()), Some(Message::Request(r)));
        }
        for e in [Event::Caught { hider: 3, seeker: 1 }, Event::Out { id: 4 }] {
            assert_eq!(Message::decode(&e.encode()), Some(Message::Event(e)));
        }
    }

    #[test]
    fn a_state_that_does_not_hold_together_is_refused() {
        let mut bad_map = state();
        bad_map.map = 16;
        assert_eq!(Message::decode(&bad_map.encode()), None);
        let mut no_map = state();
        no_map.map = 0;
        assert_eq!(Message::decode(&no_map.encode()), None);
        let mut bytes = state().encode();
        bytes[2] = 9;
        assert_eq!(Message::decode(&bytes), None, "no such phase");
        let mut bytes = state().encode();
        bytes.pop();
        assert_eq!(Message::decode(&bytes), None);
        bytes = state().encode();
        bytes.push(0);
        assert_eq!(Message::decode(&bytes), None);
        assert!(!is_party(&[1, 2]) && is_party(&bytes));
    }

    #[test]
    fn times_are_put_inside_their_ranges() {
        let mut long = state();
        long.settings.hide_secs = 5000;
        long.settings.seek_secs = 1;
        let Some(Message::State(got)) = Message::decode(&long.encode()) else { panic!() };
        assert_eq!((got.settings.hide_secs, got.settings.seek_secs), (120, 60));
    }
}
