//! Room codes through Cosmic Co-op's room server: one UDP port for the codes and for the game traffic of every player.
//!
//! The host asks the server for a code and keeps the room alive; each guest's datagrams reach it wrapped as DATA with the
//! guest's id, and its answers go back the same way. A guest asks to join a code, then sends ENet's datagrams to the
//! server unchanged. The heartbeat also says what the server's public list shows of the room (see [`crate::public`]).

use crate::pace::Paces;
use crate::public::Listing;
use rusty_enet::{MTU_MAX, PacketReceived, Socket, SocketOptions};
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const MAGIC: &[u8; 4] = b"G2CR";
const REGISTER: u8 = 1;
const ROOM: u8 = 2;
const HEARTBEAT: u8 = 3;
const JOIN: u8 = 4;
const JOIN_OK: u8 = 5;
const JOIN_FAIL: u8 = 6;
const DATA: u8 = 12;
/// Says this host can keep the owner secret the server gives with the code.
const KEEPS_SECRET: u8 = 1;
pub(crate) const CODE_LEN: usize = 6;
const SECRET_LEN: usize = 8;
/// Magic, type and guest id before a relayed datagram.
const DATA_HEADER: usize = 7;
const NO_SUCH_ROOM: u8 = 1;

const ASK_EVERY: Duration = Duration::from_millis(500);
const HEARTBEAT_EVERY: Duration = Duration::from_secs(2);
const GIVE_UP_AFTER: Duration = Duration::from_secs(6);

/// The room servers, tried in order: the name first, so the server can move, then its address.
pub const SERVERS: &str = "cosmiccoop.duckdns.org:27026,51.170.134.149:27026";
/// The letters of a code: none that looks like another.
const LETTERS: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";

/// Whether a friend's text is a room code, in capitals or not.
pub fn is_code(text: &str) -> bool {
    text.len() == CODE_LEN && text.chars().all(|c| LETTERS.contains(c.to_ascii_uppercase()))
}

/// What the game shows of a room.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoomStatus {
    /// The code, once the server gave one.
    pub code: Option<String>,
    /// Why there is no room. A host goes on without one, and goes on asking.
    pub failed: Option<String>,
}

enum Role {
    Host { secret: Option<[u8; SECRET_LEN]>, most: u8, guests: HashMap<u16, SocketAddr> },
    Guest { code: String, nonce: u32, in_room: bool },
}

/// ENet's socket, which also speaks to the room server.
pub struct RoomSocket {
    socket: UdpSocket,
    server: Option<SocketAddr>,
    role: Role,
    status: Arc<Mutex<RoomStatus>>,
    listing: Arc<Mutex<Listing>>,
    started: Instant,
    next_send: Instant,
    /// How often poses go to each player.
    pub paces: Paces,
}

/// The first of `servers` (separated by commas) whose name gives an IPv4 address.
pub fn find_server(servers: &str) -> io::Result<SocketAddr> {
    servers
        .split(',')
        .filter_map(|name| name.trim().to_socket_addrs().ok())
        .flatten()
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "The room server can't be found. Check your internet and try again."))
}

/// Each relayed guest is told apart by an address of its own, as they all come from the server's.
fn guest_address(id: u16) -> SocketAddr {
    let [high, low] = id.to_be_bytes();
    SocketAddrV4::new(Ipv4Addr::new(10, 255, high, low), 1).into()
}

fn message(kind: u8) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(kind);
    bytes
}

impl RoomSocket {
    /// A socket for joining by address or hosting without a code.
    pub fn plain(socket: UdpSocket) -> RoomSocket {
        Self::new(socket, None, Role::Host { secret: None, most: 0, guests: HashMap::new() })
    }

    /// A host's socket that asks `server` for a code, for a room of up to `most` players.
    pub fn hosting(socket: UdpSocket, server: SocketAddr, most: u8) -> RoomSocket {
        Self::new(socket, Some(server), Role::Host { secret: None, most, guests: HashMap::new() })
    }

    /// A guest's socket for the room `code` on `server`.
    pub fn joining(socket: UdpSocket, server: SocketAddr, code: &str) -> RoomSocket {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let nonce = since.subsec_nanos() ^ std::process::id().rotate_left(16);
        Self::new(socket, Some(server), Role::Guest { code: code.to_ascii_uppercase(), nonce, in_room: false })
    }

    fn new(socket: UdpSocket, server: Option<SocketAddr>, role: Role) -> RoomSocket {
        let now = Instant::now();
        RoomSocket { socket, server, role, status: Arc::default(), listing: Arc::default(), started: now, next_send: now, paces: Paces::new(now) }
    }

    pub fn is_guest(&self) -> bool {
        matches!(self.role, Role::Guest { .. })
    }

    pub fn status(&self) -> Arc<Mutex<RoomStatus>> {
        Arc::clone(&self.status)
    }

    /// What the public list is told of a host's room.
    pub fn listing(&self) -> Arc<Mutex<Listing>> {
        Arc::clone(&self.listing)
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    fn fail(&self, why: &str) {
        let mut status = self.status.lock().unwrap();
        if status.failed.is_none() {
            status.failed = Some(why.to_string());
        }
    }

    /// The register, heartbeat or join that is due.
    fn speak(&mut self) {
        let Some(server) = self.server else { return };
        let now = Instant::now();
        if now < self.next_send {
            return;
        }
        let code = self.status.lock().unwrap().code.clone();
        let late = now - self.started > GIVE_UP_AFTER;
        let (bytes, wait) = match (&self.role, code) {
            (Role::Host { .. }, None) => {
                if late {
                    self.fail("Couldn't get a room code. Check your internet.");
                }
                let mut bytes = message(REGISTER);
                bytes.push(KEEPS_SECRET);
                (bytes, if late { HEARTBEAT_EVERY } else { ASK_EVERY })
            }
            (Role::Host { secret, most, .. }, Some(code)) => {
                let mut bytes = message(HEARTBEAT);
                bytes.extend_from_slice(code.as_bytes());
                let listing = self.listing.lock().unwrap().clone();
                listing.write(*most, &mut bytes);
                if let Some(secret) = secret {
                    bytes.extend_from_slice(secret);
                }
                listing.write_mods(&mut bytes);
                (bytes, HEARTBEAT_EVERY)
            }
            (Role::Guest { in_room: true, .. }, _) => return,
            (Role::Guest { code, nonce, .. }, _) => {
                if late {
                    self.fail("The room server didn't answer. Check your internet and try again.");
                    return;
                }
                let mut bytes = message(JOIN);
                bytes.extend_from_slice(code.as_bytes());
                bytes.extend_from_slice(&nonce.to_be_bytes());
                (bytes, ASK_EVERY)
            }
        };
        let _ = self.socket.send_to(&bytes, server);
        self.next_send = now + wait;
    }

    /// A message from the server. Returns the guest's datagram a DATA carried, moved to the buffer's start.
    fn heard(&mut self, buffer: &mut [u8; MTU_MAX], length: usize) -> Option<(SocketAddr, usize)> {
        let kind = buffer[4];
        let body = &buffer[5..length];
        match (&mut self.role, kind) {
            (Role::Host { guests, .. }, DATA) if length > DATA_HEADER => {
                let id = u16::from_be_bytes([buffer[5], buffer[6]]);
                let address = guest_address(id);
                guests.insert(id, address);
                buffer.copy_within(DATA_HEADER..length, 0);
                return Some((address, length - DATA_HEADER));
            }
            (Role::Host { secret, .. }, ROOM) if body.len() >= CODE_LEN => {
                let code = String::from_utf8_lossy(&body[..CODE_LEN]).into_owned();
                *secret = body.get(CODE_LEN..CODE_LEN + SECRET_LEN).map(|s| s.try_into().unwrap());
                *self.status.lock().unwrap() = RoomStatus { code: Some(code), failed: None };
                self.next_send = Instant::now();
            }
            (Role::Guest { nonce, in_room, .. }, JOIN_OK) if body.len() >= 4 && body[..4] == nonce.to_be_bytes() => *in_room = true,
            (Role::Guest { nonce, .. }, JOIN_FAIL) if body.len() >= 5 && body[..4] == nonce.to_be_bytes() => {
                self.fail(if body[4] == NO_SUCH_ROOM {
                    "Room code not found: check the code with your friend."
                } else {
                    "The room server is full. Try again later."
                });
            }
            _ => {}
        }
        None
    }
}

impl Socket for RoomSocket {
    type Address = SocketAddr;
    type Error = io::Error;

    fn init(&mut self, options: SocketOptions) -> io::Result<()> {
        self.socket.init(options)
    }

    fn send(&mut self, address: SocketAddr, buffer: &[u8]) -> io::Result<usize> {
        let relayed = match (&self.role, self.server) {
            (Role::Host { guests, .. }, Some(server)) => guests.iter().find(|(_, a)| **a == address).map(|(id, _)| (*id, server)),
            _ => None,
        };
        let Some((id, server)) = relayed else { return Socket::send(&mut self.socket, address, buffer) };
        let mut bytes = message(DATA);
        bytes.extend_from_slice(&id.to_be_bytes());
        bytes.extend_from_slice(buffer);
        Socket::send(&mut self.socket, server, &bytes).map(|_| buffer.len())
    }

    fn receive(&mut self, buffer: &mut [u8; MTU_MAX]) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
        self.speak();
        for (address, probe) in self.paces.due(Instant::now()) {
            let _ = Socket::send(self, address, &probe);
        }
        loop {
            let (from, length) = match self.socket.recv_from(buffer) {
                Ok(got) => (got.1, got.0),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                // Windows reports an earlier send that found no one; it says nothing of this receive.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
                Err(e) => return Err(e),
            };
            let from_server = Some(from) == self.server;
            let (from, length) = if from_server && length >= 5 && buffer[..4] == *MAGIC {
                let Some(relayed) = self.heard(buffer, length) else { continue };
                relayed
            } else {
                (from, length)
            };
            let (was_probe, answer) = self.paces.heard(from, &buffer[..length], Instant::now());
            if let Some(answer) = answer {
                let _ = Socket::send(self, from, &answer);
            }
            if !was_probe {
                return Ok(Some((from, PacketReceived::Complete(length))));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_told_from_an_address() {
        assert!(is_code("ZJT6KF") && is_code("zjt6kf"));
        assert!(!is_code("ZJT6K") && !is_code("ZJT6K0") && !is_code("1.2.3.4") && !is_code("ZJT6KFF"));
    }

    #[test]
    fn a_relayed_guests_datagrams_go_both_ways() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let address = server.local_addr().unwrap();
        let mut host = RoomSocket::hosting(UdpSocket::bind("127.0.0.1:0").unwrap(), address, 4);
        host.init(SocketOptions { receive_buffer: 0, send_buffer: 0 }).unwrap();
        let mut buffer = [0; MTU_MAX];
        assert!(host.receive(&mut buffer).unwrap().is_none());
        let mut heard = [0; 64];
        let (length, from) = server.recv_from(&mut heard).unwrap();
        assert_eq!(heard[..length], *b"G2CR\x01\x01");

        server.send_to(b"G2CR\x02ABCDEF12345678", from).unwrap();
        server.send_to(b"G2CR\x0c\x01\x02hello", from).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let guest = loop {
            if let Some((guest, PacketReceived::Complete(length))) = host.receive(&mut buffer).unwrap() {
                assert_eq!(buffer[..length], *b"hello");
                break guest;
            }
            assert!(Instant::now() < end, "nothing came");
        };
        assert_eq!(host.status().lock().unwrap().code.as_deref(), Some("ABCDEF"));

        Socket::send(&mut host, guest, b"back").unwrap();
        let (length, _) = server.recv_from(&mut heard).unwrap();
        assert_eq!(heard[..length], *b"G2CR\x0c\x01\x02back");
    }
}
