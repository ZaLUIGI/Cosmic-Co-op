//! The host side: accepts clients, hands out ids and relays states.

use crate::Event;
use crate::net::*;
use crate::pings::Pings;
use crate::state::PlayerState;
use crate::options::HostOptions;
use crate::rules::Rules;
use crate::wire::{EVERYONE, Info, MAX_IDS, Message, clean_chat};
use rusty_enet::PeerID;
use sb4_settings::product::{NET_MAGIC, NET_PROTOCOL};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// Players including the host.
pub const MAX_PLAYERS: usize = MAX_IDS;
const HELLO_DEADLINE: Duration = Duration::from_secs(5);
/// How often the host tells everyone each player's ping.
const PING_SHARE_EVERY: Duration = Duration::from_secs(1);

enum Member {
    /// Connected but has not said hello yet.
    Pending(Instant),
    Player { id: u8, name: String, info: Option<Info> },
}

pub struct Hosting {
    events: Sender<Event>,
    name: String,
    /// How many may play, the host counted.
    most: usize,
    members: HashMap<PeerID, Member>,
    info: Option<Info>,
    pings: Arc<Pings>,
    last_ping: Instant,
    last_share: Instant,
    rules: Rules,
    save: Option<Vec<u8>>,
    options: Option<HostOptions>,
}

impl Hosting {
    pub fn new(events: Sender<Event>, name: &str, most: usize, pings: Arc<Pings>, rules: Rules, save: Option<Vec<u8>>) -> Self {
        let now = Instant::now();
        Hosting {
            events,
            name: name.to_owned(),
            most: most.clamp(1, MAX_PLAYERS),
            members: HashMap::new(),
            info: None,
            pings,
            last_ping: now,
            last_share: now,
            rules,
            save,
            options: None,
        }
    }

    fn players(&self) -> impl Iterator<Item = (PeerID, u8, &str)> {
        self.members.iter().filter_map(|(&peer, member)| match member {
            Member::Player { id, name, .. } => Some((peer, *id, name.as_str())),
            Member::Pending(_) => None,
        })
    }

    fn free_id(&self) -> Option<u8> {
        (1..self.most as u8).find(|id| self.players().all(|(_, taken, _)| taken != *id))
    }

    fn refuse(&mut self, host: &mut Enet, peer: PeerID, reason: u32) {
        self.members.remove(&peer);
        host.peer_mut(peer).disconnect(refusal_data(reason, NET_PROTOCOL));
    }

    /// Everyone's info known so far, the host's first.
    fn known_infos(&self) -> Vec<(u8, Info)> {
        let own = self.info.clone().map(|info| (0, info));
        let others = self.members.values().filter_map(|m| match m {
            Member::Player { id, info: Some(info), .. } => Some((*id, info.clone())),
            _ => None,
        });
        own.into_iter().chain(others).collect()
    }

    fn broadcast(&self, host: &mut Enet, skip: Option<PeerID>, bytes: &[u8], send: fn(&mut Enet, PeerID, Vec<u8>)) {
        let targets: Vec<PeerID> = self.players().map(|(peer, _, _)| peer).filter(|&p| Some(p) != skip).collect();
        for peer in targets {
            send(host, peer, bytes.to_vec());
        }
    }

    fn hello(&mut self, host: &mut Enet, peer: PeerID, magic: [u8; 4], protocol: u32, name: String) {
        if magic != NET_MAGIC || protocol != NET_PROTOCOL {
            return self.refuse(host, peer, REASON_VERSION);
        }
        let Some(id) = self.free_id() else {
            return self.refuse(host, peer, REASON_FULL);
        };
        send_reliable(host, peer, Message::Welcome { id, rules: self.rules, save: self.save.clone() }.encode());
        if let Some(options) = self.options {
            send_reliable(host, peer, Message::Options(options).encode());
        }
        send_reliable(host, peer, Message::Joined { id: 0, name: self.name.clone() }.encode());
        for (_, other_id, other_name) in self.players() {
            let joined = Message::Joined { id: other_id, name: other_name.to_owned() };
            send_reliable(host, peer, joined.encode());
        }
        for (info_id, info) in self.known_infos() {
            send_reliable(host, peer, Message::Info { id: info_id, info }.encode());
        }
        let joined = Message::Joined { id, name: name.clone() }.encode();
        self.broadcast(host, Some(peer), &joined, send_reliable);
        self.members.insert(peer, Member::Player { id, name: name.clone(), info: None });
        let _ = self.events.send(Event::Joined { id, name });
    }

    fn player_message(&mut self, host: &mut Enet, peer: PeerID, id: u8, message: Message) {
        match message {
            Message::Info { info, .. } => {
                if let Some(Member::Player { info: stored, .. }) = self.members.get_mut(&peer) {
                    *stored = Some(info.clone());
                }
                let bytes = Message::Info { id, info: info.clone() }.encode();
                self.broadcast(host, Some(peer), &bytes, send_reliable);
                let _ = self.events.send(Event::Info { id, info });
            }
            Message::Chat { text, .. } => {
                let text = clean_chat(&text);
                if text.is_empty() {
                    return;
                }
                self.broadcast(host, Some(peer), &Message::Chat { from: id, text: text.clone() }.encode(), send_reliable);
                let _ = self.events.send(Event::Chat { from: id, text });
            }
            Message::World { to, bytes, .. } => self.world_from(host, peer, id, to, bytes, send_reliable),
            _ => {}
        }
    }

    /// Passes a world message on to the player it is for, or to everyone but `skip`.
    fn forward_world(&self, host: &mut Enet, skip: Option<PeerID>, from: u8, to: u8, bytes: &[u8], send: fn(&mut Enet, PeerID, Vec<u8>)) {
        let packet = Message::World { from, to, bytes: bytes.to_vec() }.encode();
        if to == EVERYONE {
            self.broadcast(host, skip, &packet, send);
        } else if let Some((peer, ..)) = self.players().find(|&(_, id, _)| id == to) {
            send(host, peer, packet);
        }
    }

    /// What a player sent: on to whom it is for, and to the host's game if that includes it.
    fn world_from(&mut self, host: &mut Enet, peer: PeerID, from: u8, to: u8, bytes: Vec<u8>, send: fn(&mut Enet, PeerID, Vec<u8>)) {
        if to != 0 {
            self.forward_world(host, Some(peer), from, to, &bytes, send);
        }
        if to == 0 || to == EVERYONE {
            let _ = self.events.send(Event::World { from, bytes });
        }
    }

    fn refresh_pings(&mut self, host: &mut Enet) {
        if self.last_ping.elapsed() < PING_EVERY {
            return;
        }
        self.last_ping = Instant::now();
        let measured: Vec<(PeerID, u8)> = self.players().map(|(peer, id, _)| (peer, id)).collect();
        for (peer, id) in measured {
            self.pings.set_duration(id, host.peer(peer).round_trip_time());
        }
        if self.last_share.elapsed() >= PING_SHARE_EVERY {
            self.last_share = Instant::now();
            let list = Message::Pings(self.pings.list(None)).encode();
            self.broadcast(host, None, &list, send_reliable);
        }
    }

    fn fast_world_from(&mut self, host: &mut Enet, peer: PeerID, bytes: &[u8]) {
        let Some(Member::Player { id, .. }) = self.members.get(&peer) else { return };
        let id = *id;
        match Message::decode(bytes) {
            Some(Message::World { bytes, .. }) => self.world_from(host, peer, id, EVERYONE, bytes, send_fast_bytes),
            _ => host.peer_mut(peer).disconnect(refusal_data(REASON_BAD_MESSAGE, NET_PROTOCOL)),
        }
    }

    fn state_from(&mut self, host: &mut Enet, peer: PeerID, bytes: &[u8]) {
        let Some(Member::Player { id, .. }) = self.members.get(&peer) else { return };
        let Some(mut state) = PlayerState::decode(bytes) else { return };
        state.player = *id;
        self.broadcast(host, Some(peer), &state.encode(), send_state_bytes);
        let _ = self.events.send(Event::State(state));
    }
}

impl Node for Hosting {
    fn connected(&mut self, host: &mut Enet, peer: PeerID, data: u32) {
        if data == NET_PROTOCOL {
            self.members.insert(peer, Member::Pending(Instant::now()));
        } else {
            host.peer_mut(peer).disconnect(refusal_data(REASON_VERSION, NET_PROTOCOL));
        }
    }

    fn disconnected(&mut self, host: &mut Enet, peer: PeerID, _data: u32) {
        if let Some(Member::Player { id, .. }) = self.members.remove(&peer) {
            self.pings.clear(id);
            self.broadcast(host, Some(peer), &Message::Left { id }.encode(), send_reliable);
            let _ = self.events.send(Event::Left { id });
        }
    }

    fn received(&mut self, host: &mut Enet, peer: PeerID, channel: u8, bytes: &[u8]) {
        match channel {
            SESSION_CHANNEL => {
                let pending = matches!(self.members.get(&peer), Some(Member::Pending(_)));
                let player = match self.members.get(&peer) {
                    Some(Member::Player { id, .. }) => Some(*id),
                    _ => None,
                };
                match (Message::decode(bytes), player) {
                    (Some(Message::Hello { magic, protocol, name }), None) if pending => {
                        self.hello(host, peer, magic, protocol, name);
                    }
                    (None, None) if pending => self.refuse(host, peer, REASON_BAD_HELLO),
                    (None, Some(_)) => host.peer_mut(peer).disconnect(refusal_data(REASON_BAD_MESSAGE, NET_PROTOCOL)),
                    (Some(message), Some(id)) => self.player_message(host, peer, id, message),
                    _ => {}
                }
            }
            STATE_CHANNEL => self.state_from(host, peer, bytes),
            WORLD_FAST_CHANNEL => self.fast_world_from(host, peer, bytes),
            _ => {}
        }
    }

    fn send_state(&mut self, host: &mut Enet, state: &PlayerState) {
        let own = PlayerState { player: 0, ..state.clone() };
        self.broadcast(host, None, &own.encode(), send_state_bytes);
    }

    fn send_info(&mut self, host: &mut Enet, info: &Info) {
        self.info = Some(info.clone());
        self.broadcast(host, None, &Message::Info { id: 0, info: info.clone() }.encode(), send_reliable);
    }

    fn send_chat(&mut self, host: &mut Enet, text: &str) {
        let text = clean_chat(text);
        if !text.is_empty() {
            self.broadcast(host, None, &Message::Chat { from: 0, text }.encode(), send_reliable);
        }
    }

    fn send_world(&mut self, host: &mut Enet, to: Option<u8>, bytes: &[u8]) {
        if to != Some(0) {
            self.forward_world(host, None, 0, to.unwrap_or(EVERYONE), bytes, send_reliable);
        }
    }

    fn send_world_fast(&mut self, host: &mut Enet, bytes: &[u8]) {
        self.forward_world(host, None, 0, EVERYONE, bytes, send_fast_bytes);
    }

    fn set_save(&mut self, save: Vec<u8>) {
        self.save = Some(save);
    }

    fn set_options(&mut self, host: &mut Enet, options: HostOptions) {
        if self.options != Some(options) {
            self.options = Some(options);
            self.broadcast(host, None, &Message::Options(options).encode(), send_reliable);
        }
    }

    fn idle(&mut self, host: &mut Enet) {
        self.refresh_pings(host);
        let silent: Vec<PeerID> = self
            .members
            .iter()
            .filter(|(_, m)| matches!(m, Member::Pending(since) if since.elapsed() > HELLO_DEADLINE))
            .map(|(&peer, _)| peer)
            .collect();
        for peer in silent {
            self.refuse(host, peer, REASON_BAD_HELLO);
        }
    }

    fn close(&mut self, host: &mut Enet) {
        let peers: Vec<PeerID> = self.members.keys().copied().collect();
        for peer in peers {
            host.peer_mut(peer).disconnect_now(0);
        }
        host.flush();
    }
}
