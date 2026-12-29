//! A guest's hit on a boss. A hit of a boss whose hits the leader decides goes to the leader, who plays it again with the guest's
//! place; the boss's reaction is sent back to the guest, who plays it where the hit was. A boss whose hits the guest's own game
//! decides (`hits=local` in the table) takes the hit there, and what that asked of the boss is told to the leader, who applies it if
//! its boss is still where the guest's was.

use sb4_code::at;
use crate::region::DATA_END;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use sb4_runtime::{Cpu, Mem};

use super::super::actor::{self, DEAD, VT_KILL};
use super::super::events::{MOST_DELTAS, MOST_REQUESTS, Request, WorldEvent};
use super::super::{applying, lead, send_to, while_applying, with};
use super::aim::AT_HIT;
use super::run::{Call, Frame, Plan};
use super::{BLOCK, Boss, Bosses, HIT_ACTORS, OBJECTS, scenes, state};
use crate::coop::puppet::{call, is_ram};
use crate::warp;

unsafe extern "Rust" {
    /// `LiveActor::receiveMessage(this, message, from, to)`.
    safe fn fn_80237830(c: &mut Cpu);
    /// The boss's reaction to a hit, `reactionPunch` of Mario and the spin's sound.
    safe fn orig_fn_80034630(c: &mut Cpu);
    safe fn fn_80034630(c: &mut Cpu);
    safe fn fn_803bacc0(c: &mut Cpu);
    safe fn fn_8005b870(c: &mut Cpu);
    /// Major Burrows' hit functions, and the two of his states that poll for one.
    safe fn orig_fn_800bc780(c: &mut Cpu);
    safe fn orig_fn_800bc6c0(c: &mut Cpu);
    safe fn orig_fn_800c1090(c: &mut Cpu);
    safe fn orig_fn_800c2ff0(c: &mut Cpu);
}

/// The messages that a boss's hurt is told by: a spin, a hit, a ground pound, a Star Bit shot and so on.
const HIT_MESSAGES: [u32; 6] = [1, 2, 3, 4, 0xF, 0x13];
/// The sensor of an actor, in a hit sensor's pair: its actor (`HitSensor::mActor`).
const SENSOR_ACTOR: u32 = 0x24;
/// The game's strings and tables: what a reaction can name that came from another player.
const STATIC_DATA: Range<u32> = at(0x8064_4BC0)..DATA_END;
/// Held back for the leader, and waiting to be played: no more than this many.
const MOST_WAITING: usize = 256;
const MOST_BACKS: usize = 16;
/// How many of a frame's hits the leader plays again, and how many of their reactions are played back.
const MOST_REPLAYED: usize = 20;
const MOST_LOCAL_PER_FRAME: usize = 8;
const MOST_REACTED: usize = 4;
/// A hit decided here a moment ago may land on a boss that has left the nerve it was decided on.
const LATE: u64 = super::run::LATE_FRAMES;
/// How deep a hit's messages go: a message sent while one is decided is part of it.
static DEPTH: AtomicU32 = AtomicU32::new(0);
/// The sensor the guest's last hit on a boss came from: the reaction is played from there.
static SENDER: AtomicU32 = AtomicU32::new(0);
/// The code of the boss whose hit is played again, so that its question about the player is answered with the hitter.
static REPLAYING: Mutex<Option<Range<u32>>> = Mutex::new(None);
/// The hit being played again, and the reactions it got that go back to the hitter.
static CURRENT: Mutex<Option<Replay>> = Mutex::new(None);
static BACKS: Mutex<Vec<Back>> = Mutex::new(Vec::new());

/// The frames between two times the leader's boss is asked to begin.
const ASK_AGAIN: u64 = 60;

/// Someone else's hit on a boss, to play again on this player's.
#[derive(Clone, Debug)]
pub(super) struct Hit {
    boss: u32,
    message: u32,
    sensor: String,
    position: [f32; 3],
    from: u8,
}

/// What a hit asked of the boss, decided by the hitter's own game.
struct LocalHit {
    boss: u32,
    requests: Vec<Request>,
    deltas: Vec<i32>,
    kills: u32,
}

/// The reaction of this player's own hit that the leader's boss took.
struct Taken {
    boss: u32,
    message: u32,
    reaction: u32,
    sensor: String,
}

/// A hit played again: the call to make and who is told how the boss reacted.
#[derive(Clone)]
pub(super) struct Replay {
    boss: u32,
    id: u32,
    message: u32,
    by: u32,
    to: u32,
    position: [f32; 3],
    from: u8,
    sensor: String,
    code: Range<u32>,
}

/// The reaction the boss had, on its way to the player who hit.
struct Back {
    to: u8,
    id: u32,
    message: u32,
    reaction: u32,
    sensor: String,
}

/// A hit's reaction as the hitter plays it.
pub(super) struct Reaction {
    boss: u32,
    reaction: u32,
    sender: u32,
    to: u32,
    spin: bool,
    mario: u32,
}

/// A hit being decided here: the boss, what it asked for, and the boss as it was.
struct Deciding {
    boss: u32,
    requests: Vec<Request>,
    hp: Vec<i32>,
    parts: u32,
}

#[derive(Default)]
pub(super) struct Hits {
    /// The spines of the bosses followed here, and which boss each belongs to and its index there.
    pub spines: HashMap<u32, (u32, usize)>,
    /// The actors whose hits are decided here, by the boss they belong to.
    pub actors: HashMap<u32, u32>,
    deciding: Option<Deciding>,
    incoming: VecDeque<Hit>,
    local: VecDeque<LocalHit>,
    taken: VecDeque<Taken>,
}

/// A new scene: no hit goes on.
pub(super) fn forget() {
    DEPTH.store(0, Ordering::Release);
    *REPLAYING.lock().unwrap() = None;
    *CURRENT.lock().unwrap() = None;
    BACKS.lock().unwrap().clear();
}

/// What a hook on a boss's hit does: the game goes on, goes on and is to be told when it has ended, or does not run at all.
#[derive(PartialEq, Eq)]
pub(in crate::coop::world) enum Begin {
    Pass,
    Began,
    Refused,
}

/// A message to an actor. A guest decides some hits itself and tells what they asked; those of the rest go to the leader.
pub(in crate::coop::world) fn begin_message(c: &mut Cpu) -> Begin {
    if !lead::is_elsewhere() || applying() {
        return Begin::Pass;
    }
    if DEPTH.load(Ordering::Acquire) > 0 {
        DEPTH.fetch_add(1, Ordering::AcqRel);
        return Begin::Began;
    }
    let (boss, message) = (c.r[3], c.r[4]);
    if HIT_ACTORS.may_hold(boss) {
        if is_own_message(boss, message) {
            c.r[3] = 0;
            return Begin::Refused;
        }
        return begin_hit(c.mem, boss);
    }
    if !HIT_MESSAGES.contains(&message) || !OBJECTS.may_hold(boss) {
        return Begin::Pass;
    }
    if tell_leader(c) {
        c.r[3] = 0;
        return Begin::Refused;
    }
    Begin::Pass
}

/// Whether a followed boss was hit by a part of its own, which may be ahead of the leader's.
fn is_own_message(owner: u32, message: u32) -> bool {
    with(|w| {
        let boss = w.bosses.hits.actors.get(&owner).and_then(|boss| w.bosses.list.get(boss));
        boss.is_some_and(|boss| boss.config.own_messages.contains(&message))
    })
}

/// The message came back: when it was a hit being decided, the outermost's end tells the leader.
pub(in crate::coop::world) fn end_message(mem: Mem) {
    if DEPTH.load(Ordering::Acquire) == 0 || DEPTH.fetch_sub(1, Ordering::AcqRel) > 1 {
        return;
    }
    finish_hit(mem);
}

/// A function of the table's `calls=` list: a hit that is no message. It begins and ends a hit like a message.
fn begin_call(c: &mut Cpu) -> Begin {
    if !lead::is_elsewhere() || applying() {
        return Begin::Pass;
    }
    if DEPTH.load(Ordering::Acquire) > 0 {
        DEPTH.fetch_add(1, Ordering::AcqRel);
        return Begin::Began;
    }
    if HIT_ACTORS.may_hold(c.r[3]) { begin_hit(c.mem, c.r[3]) } else { Begin::Pass }
}

fn begin_hit(mem: Mem, owner: u32) -> Begin {
    let began = with(|w| {
        let boss = w.bosses.hits.actors.get(&owner).copied()?;
        let config = w.bosses.list.get(&boss)?.config;
        let hp = config.hp.iter().map(|f| field_value(mem, boss, f)).collect();
        w.bosses.hits.deciding = Some(Deciding { boss, requests: Vec::new(), hp, parts: state::parts_down(mem, boss, config) });
        Some(())
    });
    if began.is_some() {
        DEPTH.store(1, Ordering::Release);
        Begin::Began
    } else {
        Begin::Pass
    }
}

fn field_value(mem: Mem, boss: u32, f: &super::table::Field) -> i32 {
    let at = state::field(mem, boss, f);
    if at == 0 { 0 } else { state::read_number(mem, at, f.bytes) }
}

/// What the hit decided here asked of the boss goes to the leader, and the boss is as it was: the leader's counters are the ones that
/// count, they come back with its moves.
fn finish_hit(mem: Mem) {
    let told = with(|w| {
        let deciding = w.bosses.hits.deciding.take()?;
        let (boss, id) = (deciding.boss, w.bosses.list.get(&deciding.boss).map(|b| b.id)?);
        let config = w.bosses.list.get(&boss)?.config;
        let lead = w.lead.who().filter(|_| w.stage != 0)?;
        let mut any = !deciding.requests.is_empty();
        let mut deltas = Vec::new();
        for (f, &before) in config.hp.iter().zip(&deciding.hp).take(MOST_DELTAS) {
            let now = field_value(mem, boss, f);
            // A one-byte counter is a flag: it goes as its value, with 0x100 set when it changed.
            deltas.push(if f.bytes == 1 { if now != before { 0x100 | (now & 0xFF) } else { 0 } } else { now.wrapping_sub(before) });
            any |= now != before;
        }
        let kills = state::parts_down(mem, boss, config) & !deciding.parts;
        any |= kills != 0;
        for (f, &before) in config.hp.iter().zip(&deciding.hp) {
            let at = state::field(mem, boss, f);
            if at != 0 {
                state::write_number(mem, at, f.bytes, before);
            }
        }
        let requests = deciding.requests.into_iter().take(MOST_REQUESTS).collect();
        any.then_some((lead, WorldEvent::BossLocal { boss: id, requests, deltas, kills }))
    });
    if let Some((lead, event)) = told {
        send_to(lead, event);
    }
}

/// The guest's hit on a boss whose hits the leader decides: it goes there, and does not happen here.
fn tell_leader(c: &Cpu) -> bool {
    let (mem, boss, message, sensor) = (c.mem, c.r[3], c.r[4], c.r[6]);
    let told = with(|w| {
        let found = w.bosses.list.get(&boss).filter(|b| !b.config.local)?;
        let lead = w.lead.who()?;
        let position = if w.mario != 0 { actor::position(mem, w.mario) } else { [0.0; 3] };
        let event =
            WorldEvent::BossHit { boss: found.id, message, sensor: state::sensor_name(mem, boss, sensor), position: position.map(f32::to_bits) };
        Some((lead, event))
    });
    let Some((lead, event)) = told else { return false };
    SENDER.store(c.r[5], Ordering::Release);
    send_to(lead, event);
    true
}

/// Whether a spine's change of nerve is held back. A followed boss changes nerve as the leader's does. A hit decided here asks for its
/// own, which go to the leader, and a scene is each player's own.
pub(in crate::coop::world) fn refuses_nerve(mem: Mem, spine: u32, nerve: u32) -> bool {
    let (refused, asks) = with(|w| {
        let lead = w.lead.who();
        let Some(&(obj, index)) = w.bosses.hits.spines.get(&spine) else { return (false, None) };
        let Some(boss) = w.bosses.list.get_mut(&obj) else { return (false, None) };
        if boss.after_scene > 0 || boss.in_scene(mem, obj) {
            return (false, None);
        }
        let scene = boss.config.demos.contains(&nerve) && !scenes::is_quiet(boss.config, nerve, boss.near);
        let deciding = w.bosses.hits.deciding.as_mut().filter(|d| d.boss == obj && DEPTH.load(Ordering::Acquire) > 0);
        // The nerve it is in, set again, only starts over: a state counts its frames from there each time it runs.
        let Some(deciding) = deciding else {
            let from = actor::spine_nerve(mem, spine);
            return (!scene && from != nerve, lead.zip(boss.asks_to_begin(index, from, nerve)));
        };
        // Every change a hit asks for is the leader's to make, a scene too: a hit the leader finds stale must not end this boss alone.
        match deciding.requests.iter_mut().find(|r| r.spine == index as u32) {
            Some(request) => request.to = nerve,
            None => deciding.requests.push(Request { spine: index as u32, from: actor::spine_nerve(mem, spine), to: nerve }),
        }
        if scene && !boss.learned.contains(&nerve) {
            boss.learned.push(nerve);
        }
        (true, None)
    });
    if let Some((lead, event)) = asks {
        send_to(lead, event);
    }
    refused
}

impl Boss {
    /// A boss that begins when a player is near sees only this player here: the leader's is asked to begin too.
    fn asks_to_begin(&mut self, index: usize, from: u32, to: u32) -> Option<WorldEvent> {
        let now = warp::frame();
        let begins = self.first_nerves.get(index) == Some(&from) && from != to && scenes::is_entrance(self.config, to);
        if !begins || now < self.asked_at + ASK_AGAIN {
            return None;
        }
        self.asked_at = now;
        let request = Request { spine: index as u32, from, to };
        Some(WorldEvent::BossLocal { boss: self.id, requests: vec![request], deltas: vec![0; self.config.hp.len()], kills: 0 })
    }
}

impl Hits {
    pub fn take_hit(&mut self, by_id: &HashMap<u32, u32>, boss: u32, message: u32, sensor: String, position: [u32; 3], from: u8) {
        let Some(&boss) = by_id.get(&boss) else { return };
        self.incoming.push_back(Hit { boss, message, sensor, position: position.map(f32::from_bits), from });
        trim(&mut self.incoming);
    }

    pub fn take_local(&mut self, by_id: &HashMap<u32, u32>, boss: u32, requests: Vec<Request>, deltas: Vec<i32>, kills: u32) {
        let Some(&boss) = by_id.get(&boss) else { return };
        self.local.push_back(LocalHit { boss, requests, deltas, kills });
        trim(&mut self.local);
    }

    pub fn take_back(&mut self, by_id: &HashMap<u32, u32>, boss: u32, message: u32, reaction: u32, sensor: String) {
        let Some(&boss) = by_id.get(&boss) else { return };
        // The reaction's name is a string of the game's, at the same address in every copy: any other address from a peer is refused.
        if STATIC_DATA.contains(&reaction) && self.taken.len() < MOST_BACKS {
            self.taken.push_back(Taken { boss, message, reaction, sensor });
        }
    }
}

fn trim<T>(queue: &mut VecDeque<T>) {
    while queue.len() > MOST_WAITING {
        queue.pop_front();
    }
}

impl Bosses {
    /// The leader: the guests' hits that their own games decided, applied when this boss is where theirs was: each nerve asked for from
    /// the one it was in there.
    pub(super) fn apply_local_hits(&mut self, f: &Frame, plan: &mut Plan) {
        let mut hit_now = Vec::new();
        let mut later = VecDeque::new();
        for _ in 0..MOST_LOCAL_PER_FRAME {
            let Some(hit) = self.hits.local.pop_front() else { break };
            if !self.list.contains_key(&hit.boss) {
                continue;
            }
            // The next waits for the nerves this one asked for.
            if hit_now.contains(&hit.boss) {
                later.push_back(hit);
                continue;
            }
            hit_now.push(hit.boss);
            if self.hit_fits(f, &hit) {
                self.apply_local_hit(f, &hit, plan);
            }
        }
        later.into_iter().rev().for_each(|hit| self.hits.local.push_front(hit));
    }

    /// Whether the boss is where the guest's was: not defeated, and in each nerve the hit was decided in, or in one it left less than a
    /// second ago (the guest's game is behind by the lag) that is not the one asked for already.
    fn hit_fits(&self, f: &Frame, hit: &LocalHit) -> bool {
        let boss = &self.list[&hit.boss];
        let (mem, config) = (f.mem, boss.config);
        let mut fits = !actor::is_dead(mem, hit.boss);
        for r in &hit.requests {
            let spine = r.spine as usize;
            if spine >= state::spine_count(config) {
                fits = false;
                continue;
            }
            let now = actor::spine_nerve(mem, state::spine(mem, hit.boss, config, spine));
            if now == r.from {
                continue;
            }
            // A state inside a state is each copy's own, run as its scene plays: its nerve is not asked for here.
            if !config.live_scenes.is_empty() && state::is_state(config, spine) && config.states[spine - 1].len() > 2 {
                continue;
            }
            let past = boss.past.get(spine).filter(|past| past.now == now);
            let recent = past.is_some_and(|past| past.left.iter().any(|&(was, at)| was == r.from && f.now < at + LATE));
            if recent && now != r.to && !boss.in_scene(mem, hit.boss) {
                continue;
            }
            fits = false;
        }
        fits
    }

    fn apply_local_hit(&self, f: &Frame, hit: &LocalHit, plan: &mut Plan) {
        let (mem, boss) = (f.mem, hit.boss);
        let config = self.list[&boss].config;
        for r in &hit.requests {
            let spine = r.spine as usize;
            let holder = state::spine_object(mem, boss, config, spine);
            if holder == 0 || !is_ram(r.to, 4) {
                continue;
            }
            let own_state = !config.live_scenes.is_empty() && state::is_state(config, spine) && config.states[spine - 1].len() > 2;
            if own_state && actor::spine_nerve(mem, state::spine(mem, boss, config, spine)) != r.from {
                continue;
            }
            plan.calls.push(Call::SetNerve { holder, nerve: r.to, state: state::is_state(config, spine) });
        }
        for (field, &delta) in config.hp.iter().zip(&hit.deltas) {
            let at = state::field(mem, boss, field);
            if at == 0 || delta == 0 {
                continue;
            }
            // A one-byte counter is a flag: it is the value.
            let value = if field.bytes == 1 { delta & 0xFF } else { state::read_number(mem, at, field.bytes).wrapping_add(delta) };
            state::write_number(mem, at, field.bytes, value);
        }
        for (i, path) in config.parts.iter().enumerate().take(state::MOST_PARTS) {
            let part = state::object(mem, boss, path);
            if hit.kills >> i & 1 != 0 && part != 0 && is_ram(part + DEAD, 1) && !actor::is_dead(mem, part) {
                plan.calls.push(Call::Virtual { actor: part, slot: VT_KILL });
            }
        }
    }

    /// The leader: the guests' hits that it decides, played again with the guest's place.
    pub(super) fn take_replayed_hits(&mut self, f: &Frame, plan: &mut Plan) {
        let by = state::sensor_named(f.mem, f.mario, "");
        while plan.replays.len() < MOST_REPLAYED {
            let Some(hit) = self.hits.incoming.pop_front() else { break };
            let Some(boss) = self.list.get(&hit.boss) else { continue };
            let to = state::sensor_named(f.mem, hit.boss, &hit.sensor);
            if to == 0 || by == 0 {
                continue;
            }
            let code = boss.config.code.clone();
            plan.replays.push(Replay {
                boss: hit.boss,
                id: boss.id,
                message: hit.message,
                by,
                to,
                position: hit.position,
                from: hit.from,
                sensor: hit.sensor,
                code,
            });
        }
    }

    /// The hitter: its hits that the leader's boss took, felt here as in a game alone: the reaction between this player's sensor and the
    /// boss's, and a spin's own (the hit sound, the mark, the short stop and hop).
    pub(super) fn reactions(&mut self, f: &Frame, plan: &mut Plan) {
        let sender = SENDER.load(Ordering::Acquire);
        while plan.reactions.len() < MOST_REACTED {
            let Some(taken) = self.hits.taken.pop_front() else { break };
            let to = if self.list.contains_key(&taken.boss) { state::sensor_named(f.mem, taken.boss, &taken.sensor) } else { 0 };
            if to == 0 || sender == 0 || !is_ram(sender + SENSOR_ACTOR, 4) {
                continue;
            }
            let spin = taken.message == 1 && f.mario != 0 && f.mem.r32(sender + SENSOR_ACTOR) == f.mario;
            plan.reactions.push(Reaction { boss: taken.boss, reaction: taken.reaction, sender, to, spin, mario: f.mario });
        }
    }
}

/// Plays the guests' hits again on this player's boss. Its code, asked where the player is, is answered with the hitter's place.
pub(super) fn replay(c: &mut Cpu, replays: Vec<Replay>) {
    let block = BLOCK.load(Ordering::Acquire);
    for hit in replays {
        if block != 0 {
            hit.position.iter().enumerate().for_each(|(i, &v)| c.mem.wf32(block + AT_HIT + i as u32 * 4, v));
        }
        *REPLAYING.lock().unwrap() = Some(hit.code.clone());
        *CURRENT.lock().unwrap() = Some(hit.clone());
        while_applying(|| {
            call(c, fn_80237830, &[hit.boss, hit.message, hit.by, hit.to]);
        });
        *REPLAYING.lock().unwrap() = None;
        *CURRENT.lock().unwrap() = None;
    }
    let backs: Vec<Back> = std::mem::take(&mut *BACKS.lock().unwrap());
    for back in backs {
        let event = WorldEvent::BossHitBack { boss: back.id, message: back.message, reaction: back.reaction, sensor: back.sensor };
        send_to(back.to, event);
    }
}

/// Plays the reactions of the hits that this player made.
pub(super) fn react(c: &mut Cpu, reactions: Vec<Reaction>) {
    while_applying(|| {
        for r in reactions {
            call(c, fn_80034630, &[r.boss, r.reaction, r.sender, r.to]);
            if r.spin {
                call(c, fn_803bacc0, &[r.mario, r.to]);
                call(c, fn_8005b870, &[r.mario]);
            }
        }
    });
}

/// Where the hit that is played again came from, when a boss's code asks where the player is.
pub(super) fn replayed_position(lr: u32) -> Option<u32> {
    let block = BLOCK.load(Ordering::Acquire);
    let inside = REPLAYING.lock().unwrap().as_ref().is_some_and(|code| code.contains(&lr));
    (applying() && block != 0 && inside).then_some(block + AT_HIT)
}

/// A boss takes a hit that was played again: its reaction belongs to the player who hit. Played here it would show at the leader's own
/// character, so it goes back to the hitter, whose game plays it at theirs.
#[unsafe(no_mangle)]
pub fn hle_world_boss_hit_reaction(c: &mut Cpu) {
    if applying() && replaying_code(c.lr) && hand_back(c.r[3], c.r[4], c.r[6]) {
        return;
    }
    orig_fn_80034630(c);
}

fn replaying_code(lr: u32) -> bool {
    REPLAYING.lock().unwrap().as_ref().is_some_and(|code| code.contains(&lr))
}

fn hand_back(boss: u32, reaction: u32, to: u32) -> bool {
    let mut current = CURRENT.lock().unwrap();
    let Some(hit) = current.take_if(|hit| hit.boss == boss && hit.to == to) else { return false };
    BACKS.lock().unwrap().push(Back { to: hit.from, id: hit.id, message: hit.message, reaction, sensor: hit.sensor });
    true
}

/// Major Burrows' two states that poll for a ground pound: it is a hit like a message.
#[unsafe(no_mangle)]
pub fn hle_world_dodoryu_catch_lv1(c: &mut Cpu) {
    let began = begin_call(c) == Begin::Began;
    orig_fn_800c1090(c);
    if began {
        end_message(c.mem);
    }
}

#[unsafe(no_mangle)]
pub fn hle_world_dodoryu_catch_lv2(c: &mut Cpu) {
    let began = begin_call(c) == Begin::Began;
    orig_fn_800c2ff0(c);
    if began {
        end_message(c.mem);
    }
}

/// Major Burrows' hits go to his running state, (+0xD4)[*(+0xD0)]; once the last one ends he moves on to the count (+0x114) and dies.
/// On a guest whose copy followed the leader's defeat, a hit still on its way read past the states: it is refused, as the game's own
/// dead actor would never get it.
fn is_past_states(mem: Mem, boss: u32) -> bool {
    const STATE_INDEX: u32 = 0xD0;
    const STATE_COUNT: u32 = 0x114;
    is_ram(boss + STATE_COUNT, 4) && mem.r32(boss + STATE_INDEX) >= mem.r32(boss + STATE_COUNT)
}

#[unsafe(no_mangle)]
pub fn hle_world_dodoryu_message(c: &mut Cpu) {
    if is_past_states(c.mem, c.r[3]) {
        c.r[3] = 0;
        return;
    }
    orig_fn_800bc780(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_dodoryu_attack(c: &mut Cpu) {
    if is_past_states(c.mem, c.r[3]) {
        return;
    }
    orig_fn_800bc6c0(c);
}
