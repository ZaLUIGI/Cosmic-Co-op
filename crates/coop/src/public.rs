//! The room server's public list: what a host says of its game there, and the games the others host.

use crate::room::{self, CODE_LEN, MAGIC};
use sb4_settings::product::NET_PROTOCOL;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LIST_REQUEST: u8 = 10;
const LIST: u8 = 11;
/// A shorter request gets a list cut short, so that a small lie about who asks can't flood anyone.
const REQUEST_LEN: usize = 256;
const PUBLIC: u8 = 1;
const FULL: u8 = 2;
/// The most bytes the server keeps of each text.
const NAME_MOST: usize = 23;
const STAGE_MOST: usize = 47;
const MODS_MOST: usize = 63;

const ASK_EVERY: Duration = Duration::from_secs(1);
const LISTEN: Duration = Duration::from_millis(250);
/// The list is out of date when the server has not answered for this long.
const SILENT_AFTER: Duration = Duration::from_secs(5);
/// The server is left alone when no one has looked at the list for this long.
const UNSEEN_AFTER: Duration = Duration::from_secs(3);

/// What a host says of its game, for the public list when `public`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub public: bool,
    pub players: u8,
    pub scenario: u8,
    pub name: String,
    pub stage: String,
    /// Names apart by `|`.
    pub mods: String,
}

impl Listing {
    /// The heartbeat's part before the owner's secret.
    pub(crate) fn write(&self, most: u8, bytes: &mut Vec<u8>) {
        let players = self.players.max(1);
        let flags = if self.public { PUBLIC } else { 0 } | if players >= most { FULL } else { 0 };
        bytes.extend_from_slice(&[flags, players, most, self.scenario]);
        write_text(&self.name, NAME_MOST, bytes);
        write_text(&self.stage, STAGE_MOST, bytes);
    }

    /// And the part after it. The version goes first in the mods, as the server has no place of its own for it.
    pub(crate) fn write_mods(&self, bytes: &mut Vec<u8>) {
        write_text(&format!("{NET_PROTOCOL}|{}", self.mods), MODS_MOST, bytes);
    }
}

/// The server and the Discord bot take plain ASCII.
fn write_text(text: &str, most: usize, bytes: &mut Vec<u8>) {
    let plain: Vec<u8> = text.chars().map(|c| if matches!(c, ' '..='~') { c as u8 } else { b'?' }).take(most).collect();
    bytes.push(plain.len() as u8);
    bytes.extend_from_slice(&plain);
}

/// A game on the list.
#[derive(Clone, Debug, PartialEq)]
pub struct PublicRoom {
    pub code: String,
    pub full: bool,
    pub players: u8,
    pub most: u8,
    pub scenario: u8,
    pub name: String,
    pub stage: String,
    pub mods: String,
    /// It runs a version that plays with this one.
    pub same_version: bool,
}

/// The list as it was last heard.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PublicRooms {
    #[default]
    Looking,
    Unreachable,
    Listed(Vec<PublicRoom>),
}

fn request(nonce: u32) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(LIST_REQUEST);
    bytes.extend_from_slice(&nonce.to_be_bytes());
    bytes.resize(REQUEST_LEN, 0);
    bytes
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    fn text(&mut self) -> Option<String> {
        let length = self.take(1)?[0];
        let text = self.take(length.into())?;
        Some(text.iter().map(|&b| if matches!(b, b' '..=b'~') { b as char } else { '?' }).collect())
    }
}

/// The rooms of an answer to `nonce`. The rooms come first, then the mods of each.
fn read_list(bytes: &[u8], nonce: u32) -> Option<Vec<PublicRoom>> {
    let mut reader = Reader(bytes);
    let head = reader.take(11)?;
    if head[..4] != *MAGIC || head[4] != LIST || head[5..9] != nonce.to_be_bytes() {
        return None;
    }
    let mut rooms = Vec::new();
    for _ in 0..head[10] {
        let code = String::from_utf8_lossy(reader.take(CODE_LEN)?).into_owned();
        let &[flags, players, most, scenario] = reader.take(4)? else { return None };
        let (name, stage) = (reader.text()?, reader.text()?);
        let full = flags & FULL != 0;
        rooms.push(PublicRoom { code, full, players, most, scenario, name, stage, mods: String::new(), same_version: false });
    }
    for room in &mut rooms {
        let Some(text) = reader.text() else { break };
        let (version, mods) = text.split_once('|').unwrap_or((&text, ""));
        room.same_version = version.parse() == Ok(NET_PROTOCOL);
        room.mods = mods.to_string();
    }
    rooms.retain(|room| room::is_code(&room.code));
    Some(rooms)
}

struct Look {
    rooms: PublicRooms,
    looked_at: Instant,
    running: bool,
}

/// Asks the server for the list for as long as someone looks at it.
pub struct Browser(Arc<Mutex<Look>>);

impl Default for Browser {
    fn default() -> Browser {
        Browser(Arc::new(Mutex::new(Look { rooms: PublicRooms::Looking, looked_at: Instant::now(), running: false })))
    }
}

impl Browser {
    /// The list on the first of `servers` found, as it is known now. Never blocks.
    pub fn rooms(&self, servers: &str) -> PublicRooms {
        let mut look = self.0.lock().unwrap();
        look.looked_at = Instant::now();
        if !look.running {
            look.running = true;
            look.rooms = PublicRooms::Looking;
            let (shared, servers) = (Arc::clone(&self.0), servers.to_string());
            std::thread::spawn(move || {
                if ask(&shared, &servers).is_err() {
                    shared.lock().unwrap().rooms = PublicRooms::Unreachable;
                    std::thread::sleep(UNSEEN_AFTER);
                }
                shared.lock().unwrap().running = false;
            });
        }
        look.rooms.clone()
    }
}

fn ask(shared: &Mutex<Look>, servers: &str) -> io::Result<()> {
    let server: SocketAddr = room::find_server(servers)?;
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(LISTEN))?;
    let mut nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().subsec_nanos();
    let mut asked: Option<Instant> = None;
    let mut heard = Instant::now();
    let mut buffer = [0; 4096];
    while shared.lock().unwrap().looked_at.elapsed() < UNSEEN_AFTER {
        if asked.is_none_or(|at| at.elapsed() >= ASK_EVERY) {
            nonce = nonce.wrapping_add(1);
            let _ = socket.send_to(&request(nonce), server);
            asked = Some(Instant::now());
        }
        if let Ok((length, from)) = socket.recv_from(&mut buffer)
            && from == server
            && let Some(rooms) = read_list(&buffer[..length], nonce)
        {
            heard = Instant::now();
            shared.lock().unwrap().rooms = PublicRooms::Listed(rooms);
        }
        if heard.elapsed() > SILENT_AFTER {
            shared.lock().unwrap().rooms = PublicRooms::Unreachable;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(nonce: u32, rooms: &[(&str, u8, Listing)]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.push(LIST);
        bytes.extend_from_slice(&nonce.to_be_bytes());
        bytes.extend_from_slice(&[rooms.len() as u8; 2]);
        for (code, most, listing) in rooms {
            bytes.extend_from_slice(code.as_bytes());
            listing.write(*most, &mut bytes);
        }
        for (_, _, listing) in rooms {
            listing.write_mods(&mut bytes);
        }
        bytes
    }

    fn game(name: &str, mods: &str) -> Listing {
        Listing { public: true, players: 2, scenario: 3, name: name.into(), stage: "CloudGardenGalaxy".into(), mods: mods.into() }
    }

    #[test]
    fn what_a_host_says_is_read_back_from_the_list() {
        let bytes = answer(7, &[("ABCDEF", 4, game("Ann", "HD|Moon")), ("GHJKMN", 2, game("Zoé", ""))]);
        let rooms = read_list(&bytes, 7).unwrap();
        assert_eq!((rooms[0].name.as_str(), rooms[0].mods.as_str(), rooms[0].full, rooms[0].same_version), ("Ann", "HD|Moon", false, true));
        assert_eq!((rooms[0].stage.as_str(), rooms[0].scenario, rooms[0].players, rooms[0].most), ("CloudGardenGalaxy", 3, 2, 4));
        assert_eq!((rooms[1].name.as_str(), rooms[1].full), ("Zo?", true));
        assert!(read_list(&bytes, 8).is_none(), "an answer to another question");
    }

    #[test]
    fn a_list_cut_anywhere_is_no_trouble() {
        let bytes = answer(7, &[("ABCDEF", 4, game("Ann", "HD"))]);
        for length in 0..bytes.len() {
            if let Some(rooms) = read_list(&bytes[..length], 7) {
                assert!(!rooms[0].same_version, "the version was not there");
            }
        }
    }

    #[test]
    fn long_texts_are_cut_to_what_the_server_keeps() {
        let mut bytes = Vec::new();
        game(&"n".repeat(99), &"m".repeat(99)).write_mods(&mut bytes);
        assert_eq!((usize::from(bytes[0]), bytes.len()), (MODS_MOST, MODS_MOST + 1));
    }
}
