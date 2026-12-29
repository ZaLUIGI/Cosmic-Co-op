//! The client side: talks to one host.

use crate::Event;
use crate::net::*;
use crate::pings::Pings;
use crate::state::PlayerState;
use crate::rules::Rules;
use crate::wire::{EVERYONE, Info, MAX_IDS, Message, clean_chat};
use rusty_enet::PeerID;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;

/// Value of the shared id cell while no id is known.
pub const NO_ID: u8 = u8::MAX;

/// Which program a client claims to be; tests change it to play a foreign client.
#[derive(Clone, Copy)]
pub struct Identity {
    pub magic: [u8; 4],
    pub protocol: u32,
}

pub struct Joining {
    events: Sender<Event>,
    name: String,
    identity: Identity,
    my_id: Arc<AtomicU8>,
    server: PeerID,
    welcomed: bool,
    done: bool,
    /// The newest info given before the host welcomed us.
    waiting_info: Option<Info>,
    pings: Arc<Pings>,
    last_ping: Instant,
    rules: Arc<Mutex<Option<Rules>>>,
}

impl Joining {
    pub fn new(
        events: Sender<Event>,
        name: &str,
        identity: Identity,
        my_id: Arc<AtomicU8>,
        server: PeerID,
        pings: Arc<Pings>,
        rules: Arc<Mutex<Option<Rules>>>,
    ) -> Self {
        Joining {
            events,
            name: name.to_owned(),
            identity,
            my_id,
            server,
            welcomed: false,
            done: false,
            waiting_info: None,
            pings,
            last_ping: Instant::now(),
            rules,
        }
    }

    fn finish(&mut self, event: Event) {
        let _ = self.events.send(event);
        self.done = true;
    }

    fn session_message(&mut self, host: &mut Enet, bytes: &[u8]) {
        let Some(message) = Message::decode(bytes) else {
            host.peer_mut(self.server).disconnect_now(0);
            return self.finish(Event::Closed("The host sent something unreadable".to_owned()));
        };
        let event = match message {
            Message::Welcome { id, rules, save } if !self.welcomed && (1..MAX_IDS).contains(&usize::from(id)) => {
                self.my_id.store(id, Ordering::Release);
                self.welcomed = true;
                if let Ok(mut known) = self.rules.lock() {
                    *known = Some(rules);
                }
                if let Some(info) = self.waiting_info.take() {
                    send_reliable(host, self.server, Message::Info { id, info }.encode());
                }
                Event::Welcome { rules, save }
            }
            Message::Options(options) if self.welcomed => Event::Options(options),
            Message::World { from, bytes, .. } if self.welcomed && self.is_other(from) => Event::World { from, bytes },
            Message::Joined { id, name } if self.welcomed && self.is_other(id) => Event::Joined { id, name },
            Message::Left { id } if self.welcomed => {
                self.pings.clear(id);
                Event::Left { id }
            }
            Message::Info { id, info } if self.welcomed && self.is_other(id) => Event::Info { id, info },
            Message::Chat { from, text } if self.welcomed && self.is_other(from) => {
                let text = clean_chat(&text);
                if text.is_empty() {
                    return;
                }
                Event::Chat { from, text }
            }
            Message::Pings(list) if self.welcomed => return self.take_pings(&list),
            _ => return,
        };
        let _ = self.events.send(event);
    }

    fn is_other(&self, id: u8) -> bool {
        usize::from(id) < MAX_IDS && id != self.my_id.load(Ordering::Acquire)
    }

    /// The host's word on everyone else's ping; our own is measured here.
    fn take_pings(&self, list: &[(u8, u16)]) {
        for &(id, ms) in list.iter().filter(|&&(id, _)| id != 0 && self.is_other(id)) {
            self.pings.set(id, ms);
        }
    }
}

fn mismatch_text(host: u32, you: u32) -> &'static str {
    if host > you {
        "Version mismatch: your friend has a newer version. Update from the main menu."
    } else if host < you {
        "Version mismatch: your friend has an older version. Ask them to update."
    } else {
        "Version mismatch"
    }
}

/// What the player reads when the host turns them away; `None` for a reason that is no refusal.
fn refusal_text(data: u32, own_protocol: u32) -> Option<String> {
    let (reason, host_protocol) = split_refusal(data);
    match reason {
        REASON_VERSION => Some(mismatch_text(host_protocol, own_protocol).to_owned()),
        REASON_FULL => Some("The host refused: the session is full".to_owned()),
        REASON_BAD_HELLO | REASON_BAD_MESSAGE => Some("The host refused: the join request was not understood".to_owned()),
        _ => None,
    }
}

impl Node for Joining {
    fn connected(&mut self, host: &mut Enet, _peer: PeerID, _data: u32) {
        let hello = Message::Hello {
            magic: self.identity.magic,
            protocol: self.identity.protocol,
            name: self.name.clone(),
        };
        send_reliable(host, self.server, hello.encode());
    }

    fn disconnected(&mut self, _host: &mut Enet, _peer: PeerID, data: u32) {
        let event = match refusal_text(data, self.identity.protocol) {
            Some(text) if !self.welcomed => Event::Refused(text),
            _ if self.welcomed => Event::Closed("The host closed the session".to_owned()),
            _ => Event::Closed("Couldn't connect to your friend's game. Try again in a moment.".to_owned()),
        };
        self.finish(event);
    }

    fn received(&mut self, host: &mut Enet, peer: PeerID, channel: u8, bytes: &[u8]) {
        if peer != self.server {
            return;
        }
        match channel {
            SESSION_CHANNEL => self.session_message(host, bytes),
            STATE_CHANNEL if self.welcomed => {
                if let Some(state) = PlayerState::decode(bytes) {
                    if self.is_other(state.player) {
                        let _ = self.events.send(Event::State(state));
                    }
                }
            }
            WORLD_FAST_CHANNEL if self.welcomed => {
                if let Some(Message::World { from, bytes, .. }) = Message::decode(bytes)
                    && self.is_other(from)
                {
                    let _ = self.events.send(Event::World { from, bytes });
                }
            }
            _ => {}
        }
    }

    fn send_state(&mut self, host: &mut Enet, state: &PlayerState) {
        if self.welcomed {
            let own = PlayerState { player: self.my_id.load(Ordering::Acquire), ..state.clone() };
            send_state_bytes(host, self.server, own.encode());
        }
    }

    fn send_info(&mut self, host: &mut Enet, info: &Info) {
        if self.welcomed {
            let id = self.my_id.load(Ordering::Acquire);
            send_reliable(host, self.server, Message::Info { id, info: info.clone() }.encode());
        } else {
            self.waiting_info = Some(info.clone());
        }
    }

    fn send_chat(&mut self, host: &mut Enet, text: &str) {
        let text = clean_chat(text);
        if self.welcomed && !text.is_empty() {
            let from = self.my_id.load(Ordering::Acquire);
            send_reliable(host, self.server, Message::Chat { from, text }.encode());
        }
    }

    fn send_world(&mut self, host: &mut Enet, to: Option<u8>, bytes: &[u8]) {
        if self.welcomed {
            let from = self.my_id.load(Ordering::Acquire);
            send_reliable(host, self.server, Message::World { from, to: to.unwrap_or(EVERYONE), bytes: bytes.to_vec() }.encode());
        }
    }

    fn send_world_fast(&mut self, host: &mut Enet, bytes: &[u8]) {
        if self.welcomed {
            let from = self.my_id.load(Ordering::Acquire);
            send_fast_bytes(host, self.server, Message::World { from, to: EVERYONE, bytes: bytes.to_vec() }.encode());
        }
    }

    fn idle(&mut self, host: &mut Enet) {
        if self.welcomed && self.last_ping.elapsed() >= PING_EVERY {
            self.last_ping = Instant::now();
            self.pings.set_duration(0, host.peer(self.server).round_trip_time());
        }
    }

    fn finished(&self) -> bool {
        self.done
    }

    fn close(&mut self, host: &mut Enet) {
        host.peer_mut(self.server).disconnect_now(0);
        host.flush();
    }
}
