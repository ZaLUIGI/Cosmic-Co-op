//! The handle the game holds: a network thread behind two channels.

use crate::hosting::{Hosting, MAX_PLAYERS};
use crate::options::HostOptions;
use crate::rules::Rules;
use crate::joining::{Identity, Joining, NO_ID};
use crate::pings::Pings;
use crate::public::Listing;
use crate::room::{self, RoomSocket, RoomStatus};
use crate::net::{self, CHANNEL_COUNT, Command, Enet, Node};
use crate::state::PlayerState;
use crate::wire::{Info, SAVE_SIZE, WORLD_MAX, clean_chat};
use rusty_enet::HostSettings;
use sb4_settings::product::{NET_MAGIC, NET_PROTOCOL};
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Milliseconds before an unresponsive host is given up on: soft limit, hard limit.
const GIVE_UP_AFTER: (u32, u32) = (3000, 10000);
/// The largest datagram ENet sends, as Cosmic Co-op keeps them.
const MTU: u16 = 1200;

/// Something that happened on the network.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Joined { id: u8, name: String },
    Left { id: u8 },
    State(PlayerState),
    /// A player said where they are, who they play and what they run.
    Info { id: u8, info: Info },
    /// A chat line from another player.
    Chat { from: u8, text: String },
    /// A guest, once, before any `Joined`: the host's rules and the save to play on.
    Welcome { rules: Rules, save: Option<Vec<u8>> },
    /// The host's gameplay options, when it says them and when they change.
    Options(HostOptions),
    /// What another player's world sent, reliably or not.
    World { from: u8, bytes: Vec<u8> },
    /// The host turned us away; the text says why.
    Refused(String),
    /// The connection ended or never started.
    Closed(String),
}

/// A running host or client. Dropping it disconnects and stops its thread.
pub struct Session {
    pub(crate) commands: Sender<Command>,
    events: Mutex<Receiver<Event>>,
    my_id: Arc<AtomicU8>,
    port: u16,
    pings: Arc<Pings>,
    rules: Arc<Mutex<Option<Rules>>>,
    room: Arc<Mutex<RoomStatus>>,
    listing: Arc<Mutex<Listing>>,
    /// A guest without its room has nothing to wait for: its end is still to be told.
    needs_room: AtomicBool,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// Hosts on UDP `port` (0 for any free port) as player 0, for up to `players` in all.
    /// The save, if there is one, goes to each player who joins.
    pub fn host(port: u16, name: &str, players: usize, rules: Rules, save: Option<Vec<u8>>) -> io::Result<Session> {
        Self::host_on(RoomSocket::plain(UdpSocket::bind(("0.0.0.0", port))?), name, players, rules, save)
    }

    /// The same with a room, whose code the server gives a moment later: see [`Session::room`].
    pub fn host_room(port: u16, servers: &str, name: &str, players: usize, rules: Rules, save: Option<Vec<u8>>) -> io::Result<Session> {
        let server = room::find_server(servers)?;
        let most = u8::try_from(players).unwrap_or(u8::MAX);
        Self::host_on(RoomSocket::hosting(UdpSocket::bind(("0.0.0.0", port))?, server, most), name, players, rules, save)
    }

    fn host_on(socket: RoomSocket, name: &str, players: usize, rules: Rules, save: Option<Vec<u8>>) -> io::Result<Session> {
        if save.as_ref().is_some_and(|save| save.len() != SAVE_SIZE) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the save is not a save file's size"));
        }
        let rules = Rules { touching: rules.touching.min(Rules::MOST_TOUCHING), ..rules };
        let enet = enet_host(socket, MAX_PLAYERS * 2)?;
        let (events_out, events_in) = mpsc::channel();
        let pings = Arc::new(Pings::default());
        let node = Hosting::new(events_out, name, players, Arc::clone(&pings), rules, save);
        Ok(Self::start(enet, node, events_in, Arc::new(AtomicU8::new(0)), pings, Arc::new(Mutex::new(Some(rules)))))
    }

    /// Joins the host at `addr`.
    pub fn join(addr: SocketAddr, name: &str) -> io::Result<Session> {
        Self::join_as(addr, name, Identity { magic: NET_MAGIC, protocol: NET_PROTOCOL })
    }

    /// Joins the room `code` on the first of `servers` found.
    pub fn join_room(servers: &str, code: &str, name: &str) -> io::Result<Session> {
        let server = room::find_server(servers)?;
        let socket = RoomSocket::joining(UdpSocket::bind("0.0.0.0:0")?, server, code);
        Self::join_on(socket, server, name, Identity { magic: NET_MAGIC, protocol: NET_PROTOCOL })
    }

    pub(crate) fn join_as(addr: SocketAddr, name: &str, identity: Identity) -> io::Result<Session> {
        let local = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        Self::join_on(RoomSocket::plain(UdpSocket::bind(local)?), addr, name, identity)
    }

    fn join_on(socket: RoomSocket, addr: SocketAddr, name: &str, identity: Identity) -> io::Result<Session> {
        let mut enet = enet_host(socket, 1)?;
        let peer = enet
            .connect(addr, CHANNEL_COUNT, identity.protocol)
            .map_err(|e| io::Error::other(e.to_string()))?;
        peer.set_timeout(0, GIVE_UP_AFTER.0, GIVE_UP_AFTER.1);
        let server = peer.id();
        let (events_out, events_in) = mpsc::channel();
        let my_id = Arc::new(AtomicU8::new(NO_ID));
        let pings = Arc::new(Pings::default());
        let rules = Arc::new(Mutex::new(None));
        let node = Joining::new(events_out, name, identity, Arc::clone(&my_id), server, Arc::clone(&pings), Arc::clone(&rules));
        Ok(Self::start(enet, node, events_in, my_id, pings, rules))
    }

    fn start(
        enet: Enet,
        node: impl Node + Send + 'static,
        events: Receiver<Event>,
        my_id: Arc<AtomicU8>,
        pings: Arc<Pings>,
        rules: Arc<Mutex<Option<Rules>>>,
    ) -> Session {
        let port = enet.socket().local_addr().map_or(0, |a| a.port());
        let (room, needs_room) = (enet.socket().status(), enet.socket().is_guest());
        let listing = enet.socket().listing();
        let (commands, commands_in) = mpsc::channel();
        let thread = std::thread::spawn(move || net::run(enet, node, commands_in));
        Session {
            commands,
            events: Mutex::new(events),
            my_id,
            port,
            pings,
            rules,
            room,
            listing,
            needs_room: AtomicBool::new(needs_room),
            thread: Some(thread),
        }
    }

    /// The local UDP port.
    pub fn local_port(&self) -> u16 {
        self.port
    }

    /// This player's id once known: the host has 0 at once, a client gets one when welcomed.
    pub fn my_id(&self) -> Option<u8> {
        Some(self.my_id.load(Ordering::Acquire)).filter(|&id| id != NO_ID)
    }

    /// Queues this frame's state. Never blocks.
    pub fn send_state(&self, state: &PlayerState) {
        let _ = self.commands.send(Command::State(state.clone()));
    }

    /// Tells everyone where this player is. Reliable; the host passes it on and gives a newcomer everyone's.
    pub fn send_info(&self, info: &Info) {
        let _ = self.commands.send(Command::Info(info.clone()));
    }

    /// Sends a chat line to everyone, cleaned and cut to `CHAT_MAX` bytes.
    pub fn send_chat(&self, text: &str) {
        let _ = self.commands.send(Command::Chat(clean_chat(text)));
    }

    /// The session's rules: the host's own, or a guest's once welcomed.
    pub fn rules(&self) -> Option<Rules> {
        self.rules.lock().ok().and_then(|rules| *rules)
    }

    /// The host's save after each in-game save: what players who join from now on get. Ignored unless a save file's size.
    pub fn set_save(&self, save: Vec<u8>) {
        if save.len() == SAVE_SIZE {
            let _ = self.commands.send(Command::Save(save));
        }
    }

    /// The host's gameplay options for the session: told to everyone now and to each player who joins. Ignored by a guest.
    pub fn set_options(&self, options: HostOptions) {
        let _ = self.commands.send(Command::Options(options));
    }

    /// What the room server's public list is told of a host's room.
    pub fn set_listing(&self, listing: Listing) {
        *self.listing.lock().unwrap() = listing;
    }

    /// Sends the world's news to one player or, with `None`, everyone else. Reliable and in order,
    /// through the host. More than `WORLD_MAX` bytes are not sent.
    pub fn send_world(&self, to: Option<u8>, bytes: &[u8]) {
        if bytes.len() <= WORLD_MAX {
            let _ = self.commands.send(Command::World { to, bytes: bytes.to_vec() });
        }
    }

    /// Sends the world's news to everyone else, unreliably: for what the next one replaces, such as where the enemies are.
    pub fn send_world_fast(&self, bytes: &[u8]) {
        if bytes.len() <= WORLD_MAX {
            let _ = self.commands.send(Command::WorldFast(bytes.to_vec()));
        }
    }

    /// Every other player's ping in milliseconds, by id. Never blocks.
    pub fn pings(&self) -> Vec<(u8, u16)> {
        self.pings.list(self.my_id())
    }

    /// Everything that arrived since the last call. Never blocks.
    pub fn poll(&self) -> Vec<Event> {
        let mut events: Vec<Event> = self.events.lock().map_or_else(|_| Vec::new(), |events| events.try_iter().collect());
        let failed = self.room.lock().unwrap().failed.clone();
        if let Some(why) = failed.filter(|_| self.needs_room.swap(false, Ordering::Relaxed)) {
            events.push(Event::Closed(why));
        }
        events
    }

    /// The room code and what went wrong getting it; empty for a session without a room.
    pub fn room(&self) -> RoomStatus {
        self.room.lock().unwrap().clone()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn enet_host(socket: RoomSocket, peer_limit: usize) -> io::Result<Enet> {
    let settings = HostSettings { peer_limit, channel_limit: CHANNEL_COUNT, ..HostSettings::default() };
    let mut enet = Enet::new(socket, settings).map_err(|e| io::Error::other(format!("{e:?}")))?;
    // Room server traffic adds a header, and a datagram this size never splits on the way.
    enet.set_mtu(MTU).map_err(|e| io::Error::other(format!("{e:?}")))?;
    Ok(enet)
}
