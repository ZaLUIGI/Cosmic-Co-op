//! Byte-level reading and writing, and the session messages that travel on the reliable channel.

use crate::options::HostOptions;
use crate::rules::Rules;

pub const MAX_STAGE: usize = 63;
pub const MAX_ARCHIVE: usize = 31;
pub const MAX_NAME: usize = 31;
pub const MAX_MODS: usize = 255;
/// The longest chat line in bytes.
pub const CHAT_MAX: usize = 160;
/// The most players in one session, the host counted.
pub const MAX_IDS: usize = 16;
/// The size of a save file (the game's GameData.bin).
pub const SAVE_SIZE: usize = 12448;
/// The most bytes in one world message.
pub const WORLD_MAX: usize = 64 * 1024;
/// A world message's address meaning every other player.
pub const EVERYONE: u8 = u8::MAX;
const SHARES_STARS: u8 = 1;

/// What the game says about its own player: where they are, who they play and what they run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub stage: String,
    pub scenario: i32,
    pub character: u8,
    /// Toad's colour, for when they play him.
    pub toad_colour: u8,
    /// Their Yoshis' colour.
    pub yoshi_colour: u8,
    pub mods: String,
    /// The Power Stars this player got since the session began.
    pub stars: u16,
}

impl Info {
    fn write(&self, w: &mut Writer) {
        w.string(&self.stage, MAX_STAGE);
        w.u32(self.scenario as u32);
        w.u8(self.character);
        w.u8(self.toad_colour);
        w.u8(self.yoshi_colour);
        w.string(&self.mods, MAX_MODS);
        w.u16(self.stars);
    }

    fn read(r: &mut Reader) -> Option<Info> {
        Some(Info {
            stage: r.string(MAX_STAGE)?,
            scenario: r.u32()? as i32,
            character: r.u8()?,
            toad_colour: r.u8()?,
            yoshi_colour: r.u8()?,
            mods: r.text(MAX_MODS)?,
            stars: r.u16()?,
        })
    }
}

impl Rules {
    fn write(&self, w: &mut Writer) {
        w.u8(u8::from(self.shared_stars) * SHARES_STARS);
        w.u8(self.touching);
    }

    fn read(r: &mut Reader) -> Option<Rules> {
        let flags = r.u8()?;
        let touching = r.u8()?;
        if flags > SHARES_STARS || touching > Rules::MOST_TOUCHING {
            return None;
        }
        Some(Rules { shared_stars: flags & SHARES_STARS != 0, touching })
    }
}

/// A chat line without control characters, at most `CHAT_MAX` bytes; empty if nothing is left.
pub fn clean_chat(text: &str) -> String {
    let mut line: String = text.chars().filter(|c| !c.is_control()).collect();
    let mut end = line.trim_end().len().min(CHAT_MAX);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line.truncate(end);
    line.trim_start().to_owned()
}

/// Little-endian writer into a byte vector.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    pub fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub fn i16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    /// Length byte, then the text cut to `max` bytes at a character boundary.
    pub fn string(&mut self, s: &str, max: usize) {
        let mut end = s.len().min(max);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        self.u8(end as u8);
        self.0.extend_from_slice(&s.as_bytes()[..end]);
    }
}

/// Little-endian reader that returns `None` instead of panicking when the input runs out.
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    pub fn remaining(&self) -> usize {
        self.data.len()
    }

    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.data.len() < n {
            return None;
        }
        let (head, tail) = self.data.split_at(n);
        self.data = tail;
        Some(head)
    }

    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    pub fn i16(&mut self) -> Option<i16> {
        Some(i16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    pub fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    pub fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    /// A string written by [`Writer::string`]; longer than `max` or not UTF-8 is rejected.
    pub fn string(&mut self, max: usize) -> Option<String> {
        let len = usize::from(self.u8()?);
        if len > max {
            return None;
        }
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    /// A string that is shown to the player: without what is no character on the screen.
    fn text(&mut self, max: usize) -> Option<String> {
        self.string(max).map(|text| text.chars().filter(|c| !c.is_control()).collect())
    }

    /// Fails if bytes are left over.
    pub fn finish(self) -> Option<()> {
        self.data.is_empty().then_some(())
    }
}

/// A message on the reliable session channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// First message of a client: who it is and which program it speaks.
    Hello { magic: [u8; 4], protocol: u32, name: String },
    /// The host accepted the client and gave it this id, the session's rules and the host's save.
    Welcome { id: u8, rules: Rules, save: Option<Vec<u8>> },
    Joined { id: u8, name: String },
    Left { id: u8 },
    /// A player's info; a client's own carries any id and the host puts the right one.
    Info { id: u8, info: Info },
    /// A chat line; from a client the sender is filled in by the host.
    Chat { from: u8, text: String },
    /// Host to everyone: each player's ping to the host in milliseconds.
    Pings(Vec<(u8, u16)>),
    /// What the game's world shares. From a client `from` is any and the host puts the right one;
    /// `to` is a player's id or `EVERYONE`.
    World { from: u8, to: u8, bytes: Vec<u8> },
    /// Host to everyone: the gameplay options it decides for the session.
    Options(HostOptions),
}

const HELLO: u8 = 1;
const WELCOME: u8 = 2;
const JOINED: u8 = 3;
const LEFT: u8 = 4;
const INFO: u8 = 5;
const CHAT: u8 = 6;
const PINGS: u8 = 7;
const WORLD: u8 = 8;
const OPTIONS: u8 = 9;

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        match self {
            Message::Hello { magic, protocol, name } => {
                w.u8(HELLO);
                w.0.extend_from_slice(magic);
                w.u32(*protocol);
                w.string(name, MAX_NAME);
            }
            Message::Welcome { id, rules, save } => {
                w.u8(WELCOME);
                w.u8(*id);
                rules.write(&mut w);
                w.u8(u8::from(save.is_some()));
                w.0.extend_from_slice(save.as_deref().unwrap_or_default());
            }
            Message::Joined { id, name } => {
                w.u8(JOINED);
                w.u8(*id);
                w.string(name, MAX_NAME);
            }
            Message::Left { id } => {
                w.u8(LEFT);
                w.u8(*id);
            }
            Message::Info { id, info } => {
                w.u8(INFO);
                w.u8(*id);
                info.write(&mut w);
            }
            Message::Chat { from, text } => {
                w.u8(CHAT);
                w.u8(*from);
                w.string(text, CHAT_MAX);
            }
            Message::Pings(list) => {
                w.u8(PINGS);
                w.u8(list.len().min(MAX_IDS) as u8);
                for &(id, ms) in list.iter().take(MAX_IDS) {
                    w.u8(id);
                    w.u16(ms);
                }
            }
            Message::World { from, to, bytes } => {
                w.u8(WORLD);
                w.u8(*from);
                w.u8(*to);
                w.0.extend_from_slice(bytes);
            }
            Message::Options(options) => {
                w.u8(OPTIONS);
                options.write(&mut w);
            }
        }
        w.0
    }

    pub fn decode(bytes: &[u8]) -> Option<Message> {
        let mut r = Reader::new(bytes);
        let message = match r.u8()? {
            HELLO => Message::Hello {
                magic: r.take(4)?.try_into().ok()?,
                protocol: r.u32()?,
                name: r.text(MAX_NAME)?,
            },
            WELCOME => {
                let id = r.u8()?;
                let rules = Rules::read(&mut r)?;
                let save = match r.u8()? {
                    0 => None,
                    1 => Some(r.take(SAVE_SIZE)?.to_vec()),
                    _ => return None,
                };
                Message::Welcome { id, rules, save }
            }
            JOINED => Message::Joined { id: r.u8()?, name: r.text(MAX_NAME)? },
            LEFT => Message::Left { id: r.u8()? },
            INFO => Message::Info { id: r.u8()?, info: Info::read(&mut r)? },
            CHAT => Message::Chat { from: r.u8()?, text: r.string(CHAT_MAX)? },
            PINGS => {
                let count = usize::from(r.u8()?);
                if count > MAX_IDS {
                    return None;
                }
                Message::Pings((0..count).map(|_| Some((r.u8()?, r.u16()?))).collect::<Option<_>>()?)
            }
            WORLD => {
                let (from, to) = (r.u8()?, r.u8()?);
                if r.remaining() > WORLD_MAX {
                    return None;
                }
                Message::World { from, to, bytes: r.take(r.remaining())?.to_vec() }
            }
            OPTIONS => Message::Options(HostOptions::read(&mut r)?),
            _ => return None,
        };
        r.finish()?;
        Some(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Message> {
        vec![
            Message::Hello { magic: *b"CCR\x01", protocol: 1, name: "Luigi".into() },
            Message::Hello { magic: *b"ABCD", protocol: 9, name: String::new() },
            Message::Welcome { id: 3, rules: Rules { shared_stars: true, touching: 2 }, save: None },
            Message::Welcome { id: 4, rules: Rules::default(), save: Some(vec![7; SAVE_SIZE]) },
            Message::Joined { id: 15, name: "Rosalina".into() },
            Message::Left { id: 7 },
            Message::Info { id: 2, info: Info { stage: "PeachCastle".into(), scenario: -1, character: 3, toad_colour: 2, yoshi_colour: 5, mods: "a;b".into(), stars: 61 } },
            Message::Chat { from: 4, text: "hello there".into() },
            Message::Pings(vec![(0, 12), (3, 400)]),
            Message::World { from: 2, to: EVERYONE, bytes: vec![1, 2, 3] },
            Message::World { from: 0, to: 5, bytes: vec![] },
            Message::Options(HostOptions::from(&sb4_settings::Gameplay::AS_THE_GAME)),
        ]
    }

    #[test]
    fn messages_round_trip() {
        for m in samples() {
            assert_eq!(Message::decode(&m.encode()), Some(m));
        }
    }

    #[test]
    fn a_name_comes_without_control_characters() {
        let hello = Message::Hello { magic: *b"ABCD", protocol: 9, name: "Lu\u{1b}[2J\nigi".into() };
        assert!(matches!(Message::decode(&hello.encode()), Some(Message::Hello { name, .. }) if name == "Lu[2Jigi"));
    }

    #[test]
    fn truncated_messages_are_rejected() {
        for m in samples() {
            let bytes = m.encode();
            // What follows a world message's two address bytes is the message, whatever its length.
            let shortest_whole = if matches!(m, Message::World { .. }) { 3 } else { bytes.len() };
            for len in 0..shortest_whole {
                assert_eq!(Message::decode(&bytes[..len]), None, "{m:?} cut to {len}");
            }
        }
    }

    #[test]
    fn extra_bytes_and_unknown_tags_are_rejected() {
        let mut bytes = Message::Left { id: 1 }.encode();
        bytes.push(0);
        assert_eq!(Message::decode(&bytes), None);
        assert_eq!(Message::decode(&[200, 1, 2]), None);
    }

    #[test]
    fn long_names_are_cut_on_a_character_boundary() {
        let name = "é".repeat(40);
        let Some(Message::Joined { name: back, .. }) =
            Message::decode(&Message::Joined { id: 1, name }.encode())
        else {
            panic!("did not decode");
        };
        assert_eq!(back, "é".repeat(15));
    }

    #[test]
    fn chat_is_cleaned_and_cut() {
        assert_eq!(clean_chat("  hi\u{7}\n there  "), "hi there");
        assert_eq!(clean_chat("\n\t"), "");
        assert_eq!(clean_chat(&"é".repeat(200)).len(), CHAT_MAX);
    }

    #[test]
    fn a_welcome_with_a_wrong_save_or_rules_is_rejected() {
        let good = Message::Welcome { id: 1, rules: Rules::default(), save: Some(vec![0; SAVE_SIZE]) }.encode();
        assert!(Message::decode(&good).is_some());
        let mut short = good.clone();
        short.pop();
        assert_eq!(Message::decode(&short), None);
        let mut long = good.clone();
        long.push(0);
        assert_eq!(Message::decode(&long), None);
        let mut odd_touching = good.clone();
        odd_touching[3] = 3;
        assert_eq!(Message::decode(&odd_touching), None);
        let mut odd_flags = good;
        odd_flags[2] = 4;
        assert_eq!(Message::decode(&odd_flags), None);
        let no_save_with_bytes = [&[WELCOME, 1, 3, 1, 0][..], &[0; 5]].concat();
        assert_eq!(Message::decode(&no_save_with_bytes), None);
    }

    #[test]
    fn a_world_message_over_the_limit_is_rejected() {
        let world = |len| Message::World { from: 1, to: EVERYONE, bytes: vec![0; len] }.encode();
        assert!(Message::decode(&world(WORLD_MAX)).is_some());
        assert_eq!(Message::decode(&world(WORLD_MAX + 1)), None);
    }

    #[test]
    fn too_many_pings_are_rejected() {
        let mut bytes = vec![PINGS, 17];
        bytes.extend(std::iter::repeat_n(0, 17 * 3));
        assert_eq!(Message::decode(&bytes), None);
    }

    #[test]
    fn oversized_string_length_is_rejected() {
        let mut bytes = vec![JOINED, 1, 200];
        bytes.extend(std::iter::repeat_n(b'a', 200));
        assert_eq!(Message::decode(&bytes), None);
    }
}
