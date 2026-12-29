//! The network thread's loop, shared by hosting and joining.

use crate::state::PlayerState;
use crate::options::HostOptions;
use crate::wire::Info;
use rusty_enet::{EventNoRef, Packet, PeerID};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub type Enet = rusty_enet::Host<crate::room::RoomSocket>;

/// Reliable session messages.
pub const SESSION_CHANNEL: u8 = 0;
/// Unreliable player states.
pub const STATE_CHANNEL: u8 = 1;
/// Unreliable world messages (poses of enemies and bosses).
pub const WORLD_FAST_CHANNEL: u8 = 2;
pub const CHANNEL_COUNT: usize = 3;

/// Disconnect reason codes sent in the disconnect data.
pub const REASON_VERSION: u32 = 1;
pub const REASON_FULL: u32 = 2;
pub const REASON_BAD_HELLO: u32 = 3;
pub const REASON_BAD_MESSAGE: u32 = 4;

/// A refusal's disconnect data: the reason in the low byte, the host's protocol above it.
pub fn refusal_data(reason: u32, protocol: u32) -> u32 {
    reason | protocol << 8
}

/// The reason and the host's protocol out of a refusal's disconnect data.
pub fn split_refusal(data: u32) -> (u32, u32) {
    (data & 0xff, data >> 8)
}

/// How often ping figures are refreshed.
pub const PING_EVERY: Duration = Duration::from_millis(250);

pub enum Command {
    State(PlayerState),
    Info(Info),
    Chat(String),
    World { to: Option<u8>, bytes: Vec<u8> },
    WorldFast(Vec<u8>),
    Save(Vec<u8>),
    Options(HostOptions),
    Stop,
}

/// What differs between the host and a client.
pub trait Node {
    fn connected(&mut self, host: &mut Enet, peer: PeerID, data: u32);
    fn disconnected(&mut self, host: &mut Enet, peer: PeerID, data: u32);
    fn received(&mut self, host: &mut Enet, peer: PeerID, channel: u8, bytes: &[u8]);
    fn send_state(&mut self, host: &mut Enet, state: &PlayerState);
    fn send_info(&mut self, host: &mut Enet, info: &Info);
    fn send_chat(&mut self, host: &mut Enet, text: &str);
    /// Reliable and in order; `to` is one player, or everyone else.
    fn send_world(&mut self, host: &mut Enet, to: Option<u8>, bytes: &[u8]);
    fn send_world_fast(&mut self, host: &mut Enet, bytes: &[u8]);
    /// The host's save for players who join from now on.
    fn set_save(&mut self, _save: Vec<u8>) {}
    /// The host's gameplay options, for everyone now and for players who join from now on.
    fn set_options(&mut self, _host: &mut Enet, _options: HostOptions) {}
    /// Called every loop for time-based housekeeping.
    fn idle(&mut self, _host: &mut Enet) {}
    /// True when the thread has nothing left to do.
    fn finished(&self) -> bool {
        false
    }
    /// Tells every peer we are leaving.
    fn close(&mut self, host: &mut Enet);
}

pub fn send(host: &mut Enet, peer: PeerID, channel: u8, packet: Packet) {
    // A peer that is already gone makes this fail, which is fine.
    let _ = host.peer_mut(peer).send(channel, &packet);
}

pub fn send_reliable(host: &mut Enet, peer: PeerID, bytes: Vec<u8>) {
    send(host, peer, SESSION_CHANNEL, Packet::reliable(bytes));
}

/// Fragments of an unreliable packet that is over the MTU stay unreliable. A state starts with its player's id.
pub fn send_state_bytes(host: &mut Enet, peer: PeerID, bytes: Vec<u8>) {
    let Some(address) = host.peer(peer).address() else { return };
    if !host.socket_mut().paces.lets(address, bytes[0], Instant::now()) {
        return;
    }
    send(host, peer, STATE_CHANNEL, Packet::always_unreliable(bytes));
}

pub fn send_fast_bytes(host: &mut Enet, peer: PeerID, bytes: Vec<u8>) {
    let Some(address) = host.peer(peer).address() else { return };
    if host.socket().paces.is_full(address, Instant::now()) {
        return;
    }
    send(host, peer, WORLD_FAST_CHANNEL, Packet::always_unreliable(bytes));
}

pub fn run(mut host: Enet, mut node: impl Node, commands: Receiver<Command>) {
    loop {
        let mut newest = None;
        loop {
            match commands.try_recv() {
                Ok(Command::State(state)) => newest = Some(state),
                Ok(Command::Info(info)) => node.send_info(&mut host, &info),
                Ok(Command::Chat(text)) => node.send_chat(&mut host, &text),
                Ok(Command::World { to, bytes }) => node.send_world(&mut host, to, &bytes),
                Ok(Command::WorldFast(bytes)) => node.send_world_fast(&mut host, &bytes),
                Ok(Command::Save(save)) => node.set_save(save),
                Ok(Command::Options(options)) => node.set_options(&mut host, options),
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => {
                    node.close(&mut host);
                    return;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if let Some(state) = newest {
            node.send_state(&mut host, &state);
        }
        pump(&mut host, &mut node);
        node.idle(&mut host);
        if node.finished() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn pump(host: &mut Enet, node: &mut impl Node) {
    // A socket error (for example a reset from a vanished peer) ends this round only.
    while let Ok(Some(event)) = host.service() {
        match event.no_ref() {
            EventNoRef::Connect { peer, data } => node.connected(host, peer, data),
            EventNoRef::Disconnect { peer, data } => node.disconnected(host, peer, data),
            EventNoRef::Receive { peer, channel_id, packet } => {
                node.received(host, peer, channel_id, packet.data());
            }
        }
    }
}
