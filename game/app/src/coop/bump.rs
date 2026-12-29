//! Players touching each other. A fall onto a teammate's head bounces off it as off a stomped enemy. With pushing on, a teammate
//! spinning or ground-pounding close by pushes this player away, and a ground pound onto this player's head knocks them harder.
//! What the others do on the ground (landing, running, spinning) raises dust at their feet.

use std::collections::{HashMap, VecDeque};
use std::ops::{Add, Mul, Neg, Sub};
use std::sync::Mutex;

use sb4_coop::{PlayerState, action, archives};
use sb4_runtime::{Cpu, Mem, Ps};
use sb4_settings::{Character, Portrait};

use crate::character;
use crate::yoshi::suit::YOSHI_HANDS;

use super::{dust, matrix};
use super::puppet::{call, is_ram, ram_word, read_string};

unsafe extern "Rust" {
    /// `MarioActor::trampleJump(actor)`, with the jump in f1 and what a held A adds in f2.
    safe fn fn_803d2320(c: &mut Cpu);
    /// Adds a velocity (`Mario`, `TVec3f*`) to what knocks Mario about.
    safe fn fn_803966c0(c: &mut Cpu);
}

/// `LiveActor`: where it stands, and its model manager with the animation player and its current animation's name.
const ACTOR_POSITION: u32 = 0x14;
const ACTOR_MODEL_MANAGER: u32 = 0x54;
const MANAGER_XANIME: u32 = 0x18;
const XANIME_ANIMATION_NAME: u32 = 0x58;
/// `MarioActor`: the part that moves him, the table of his constants, and which form he is in.
const MARIO_MOVER: u32 = 0x584;
const MARIO_CONSTANTS: u32 = 0x590;
const MARIO_PLAYER_MODE: u32 = 0x6F8;
const MODE_YOSHI: u16 = 10;
/// The mover's state word: standing on the ground, and spinning.
const MOVER_STATE: u32 = 0x0C;
const MOVER_ON_GROUND: u32 = 0x4000_0000;
const MOVER_SPINNING: u32 = 0x1_0000;
/// More of its state: he has spun in this jump.
const MOVER_MORE: u32 = 0x10;
const MOVER_HAS_SPUN: u32 = 0x10_0000;
/// The constants' table of tables: which table holds the stomp's jump, and where in it.
const CONSTANTS_WHICH: u32 = 12;
const CONSTANTS_TRAMPLE: u32 = 0x120;
/// What a stomp's jump is when the table cannot be read, and what it must lie between.
const JUMP: f32 = 19.0;
const JUMP_EXTRA: f32 = 4.0;
/// A bounce off a head is this much higher than a stomp's.
const HEAD_BOUNCE: f32 = 1.3;

/// How tall Mario stands, and on Yoshi, in game units.
const STANDING_HEIGHT: f32 = 150.0;
const YOSHI_HEIGHT: f32 = 200.0;

/// Frames to wait between bounces and between pushes.
const BOUNCE_WAIT: u32 = 10;
const PUSH_WAIT: u32 = 20;
/// Frames a ground pound over this player counts as aimed at them.
const POUND_OVER_FRAMES: u32 = 20;
/// Their states of the last half second (ticks) are looked at for a push.
const PUSH_WINDOW: u32 = 30;
const MOST_SEEN: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl V3 {
    pub const ZERO: V3 = V3 { x: 0.0, y: 0.0, z: 0.0 };
    pub const Y: V3 = V3 { x: 0.0, y: 1.0, z: 0.0 };

    pub fn cross(self, o: V3) -> V3 {
        V3 { x: self.y * o.z - self.z * o.y, y: self.z * o.x - self.x * o.z, z: self.x * o.y - self.y * o.x }
    }

    pub fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// The same way with length 1, or `fallback` for a vector too short to have one.
    pub fn norm_or(self, fallback: V3) -> V3 {
        let len = self.len();
        if len > 1e-4 { self * (1.0 / len) } else { fallback }
    }

    pub fn read(mem: Mem, at: u32) -> V3 {
        V3 { x: mem.rf32(at), y: mem.rf32(at + 4), z: mem.rf32(at + 8) }
    }

    pub fn write(self, mem: Mem, at: u32) {
        mem.wf32(at, self.x);
        mem.wf32(at + 4, self.y);
        mem.wf32(at + 8, self.z);
    }
}

impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        V3 { x: self.x + o.x, y: self.y + o.y, z: self.z + o.z }
    }
}

impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        V3 { x: self.x - o.x, y: self.y - o.y, z: self.z - o.z }
    }
}

impl Mul<f32> for V3 {
    type Output = V3;
    fn mul(self, k: f32) -> V3 {
        V3 { x: self.x * k, y: self.y * k, z: self.z * k }
    }
}

impl Neg for V3 {
    type Output = V3;
    fn neg(self) -> V3 {
        self * -1.0
    }
}

/// Where a player stands: their feet (their middle in a bubble), which way is up for them, and how big they are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stand {
    pub pos: V3,
    pub up: V3,
    pub scale: f32,
}

pub(super) fn stand_of(state: &PlayerState) -> Stand {
    let b = &state.base;
    let column = V3 { x: b[1], y: b[5], z: b[9] };
    let scale = column.len();
    Stand { pos: V3 { x: b[3], y: b[7], z: b[11] }, up: column.norm_or(V3::Y), scale: if scale > 0.0 { scale } else { 1.0 } }
}

/// The character a player chose.
pub(super) fn character_of(player: u8) -> Character {
    face_of(player).character
}

pub(super) fn face_of(player: u8) -> Portrait {
    let guard = super::COOP.lock().unwrap();
    guard.as_ref().and_then(|coop| coop.infos.get(&player)).map(super::place::face).unwrap_or_default()
}

/// One state of a player's as the others got it.
#[derive(Clone, Copy, Debug)]
struct Seen {
    tick: u32,
    at: Stand,
    /// How far they moved since the state before.
    vel: V3,
    actions: u8,
}

static SEEN: Mutex<Option<HashMap<u8, VecDeque<Seen>>>> = Mutex::new(None);

/// Keeps a state that arrived: the game takes in only the newest each frame, but a push looks back over all of the last half second.
pub(super) fn note(state: &PlayerState) {
    let mut guard = SEEN.lock().unwrap();
    let list = guard.get_or_insert_with(HashMap::new).entry(state.player).or_default();
    let at = stand_of(state);
    let vel = list.back().map_or(V3::ZERO, |last| at.pos - last.at.pos);
    list.push_back(Seen { tick: state.tick, at, vel, actions: state.actions });
    while list.len() > MOST_SEEN {
        list.pop_front();
    }
}

/// The states of a player's kept so far, oldest first; the newest alone when none was kept.
fn seen_of(player: u8, newest: &PlayerState) -> Vec<Seen> {
    let kept =
        SEEN.lock().unwrap().as_ref().and_then(|all| all.get(&player)).filter(|list| list.back().is_some_and(|s| s.tick == newest.tick)).cloned();
    match kept {
        Some(list) => list.into(),
        None => vec![Seen { tick: newest.tick, at: stand_of(newest), vel: V3::ZERO, actions: newest.actions }],
    }
}

/// What this player is doing, for the others ([`action`]).
pub(super) fn actions_of(mem: Mem, mario: u32) -> u8 {
    let mut actions = 0;
    if mem.r16(mario + MARIO_PLAYER_MODE) == MODE_YOSHI {
        actions |= action::RIDING_YOSHI;
    }
    let state = mover_state(mem, mario);
    if state.is_some_and(|s| s & MOVER_ON_GROUND == 0) {
        actions |= action::IN_AIR;
    }
    if state.is_some_and(|s| s & MOVER_SPINNING != 0) {
        actions |= action::SPINNING;
    }
    let name = ram_word(mem, mario + ACTOR_MODEL_MANAGER)
        .and_then(|manager| ram_word(mem, manager + MANAGER_XANIME))
        .and_then(|player| ram_word(mem, player + XANIME_ANIMATION_NAME))
        .map(|at| read_string(mem, at, 63))
        .unwrap_or_default();
    if name.contains("Spin") {
        actions |= action::SPINNING;
    }
    if name.starts_with("HipDrop") || crate::yoshi::pounds() {
        actions |= action::GROUND_POUND;
    }
    if crate::yoshi::motions::is_in_flight() {
        actions |= action::FLYING;
    }
    actions
}

fn mover_state(mem: Mem, mario: u32) -> Option<u32> {
    let mover = mem.r32(mario + MARIO_MOVER);
    is_ram(mover + MOVER_STATE, 4).then(|| mem.r32(mover + MOVER_STATE))
}

/// What is kept of each other player from frame to frame.
#[derive(Default)]
struct Per {
    last_actions: u8,
    last_tick: u32,
    dust_wait: u32,
    push_tick: u32,
    pound_over: u32,
}

#[derive(Default)]
struct Touch {
    last_pos: Option<V3>,
    bounce_wait: u32,
    push_wait: u32,
    per: HashMap<u8, Per>,
}

static TOUCH: Mutex<Option<Touch>> = Mutex::new(None);

/// Once a frame after the players' states were exchanged: bounces, pushes and dust for the others in this stage.
pub(super) fn frame(c: &mut Cpu, stage: &str, scenario: u8, mario: u32, players: &HashMap<u8, PlayerState>) {
    let mut touch = TOUCH.lock().unwrap().take().unwrap_or_default();
    step(c, &mut touch, stage, scenario, mario, players);
    *TOUCH.lock().unwrap() = Some(touch);
}

fn step(c: &mut Cpu, touch: &mut Touch, stage: &str, scenario: u8, mario: u32, players: &HashMap<u8, PlayerState>) {
    let mem = c.mem;
    if !super::place::in_stage(stage) || !is_ram(mario + MARIO_CONSTANTS, 4) {
        touch.last_pos = None;
        dust::clear();
        return;
    }
    dust::step();
    touch.bounce_wait = touch.bounce_wait.saturating_sub(1);
    touch.push_wait = touch.push_wait.saturating_sub(1);
    let me = V3::read(mem, mario + ACTOR_POSITION);
    let vel = touch.last_pos.map_or(V3::ZERO, |last| me - last);
    touch.last_pos = Some(me);
    let in_air = mover_state(mem, mario).is_some_and(|s| s & MOVER_ON_GROUND == 0);
    let touching = super::rules().touching;
    let mut ids: Vec<u8> = players.keys().copied().collect();
    ids.sort();
    for id in ids {
        let state = &players[&id];
        if state.stage != stage || state.scenario != scenario {
            continue;
        }
        let seen = seen_of(id, state);
        let newest = seen[seen.len() - 1];
        let character = character_of(id);
        let per = touch.per.entry(id).or_default();
        raise_dust(per, newest, STANDING_HEIGHT * character.height() * newest.at.scale);
        if newest.actions & action::FLYING != 0 {
            light_hands(state);
        }
        if touching == 0 || newest.actions & action::BUBBLE != 0 {
            continue;
        }
        let who = Who { mario, me, vel, in_air, mode: mem.r16(mario + MARIO_PLAYER_MODE) };
        if touch.bounce_wait == 0 && bounces(c, &who, &newest, character) {
            touch.bounce_wait = BOUNCE_WAIT;
        }
        if touching == 2 && push(c, touch, id, &who, &seen) {
            touch.push_wait = PUSH_WAIT;
        }
    }
}

/// This player, as the bounce and the push see them.
struct Who {
    mario: u32,
    me: V3,
    vel: V3,
    in_air: bool,
    mode: u16,
}

fn light_hands(state: &PlayerState) {
    let Some(yoshi) = state.parts.iter().find(|part| part.archive == archives::YOSHI) else { return };
    for hand in YOSHI_HANDS.iter().filter_map(|&hand| yoshi.joints.get(hand)) {
        let at = matrix::mul(&state.base, &hand.to_matrix());
        dust::glow(V3 { x: at[3], y: at[7], z: at[11] });
    }
}

/// Dust on a change in what they do (each state once): landing, a spin's start, running.
fn raise_dust(per: &mut Per, now: Seen, height: f32) {
    if now.tick == per.last_tick {
        return;
    }
    let (was, is, at) = (per.last_actions, now.actions, now.at);
    let landed = was & action::IN_AIR != 0 && is & action::IN_AIR == 0;
    if landed && was & action::GROUND_POUND != 0 {
        dust::puffs(at.pos, at.up, 14, 4.5, 30.0);
        dust::sparkles(at.pos, at.up, 10, height * 0.4);
    } else if landed {
        dust::puffs(at.pos, at.up, 7, 2.5, 22.0);
    }
    if is & action::SPINNING != 0 && was & action::SPINNING == 0 {
        dust::sparkles(at.pos, at.up, 12, height);
    }
    per.dust_wait = per.dust_wait.saturating_sub(1);
    if is & action::IN_AIR == 0 && now.vel.len() > 10.0 && per.dust_wait == 0 {
        dust::puffs(at.pos, at.up, 2, 1.0, 14.0);
        per.dust_wait = 6;
    }
    per.last_actions = is;
    per.last_tick = now.tick;
}

/// Whether feet `h` over their feet (along their up), after falling `fall` this frame, are on their head. The fall counts, not only
/// where it ends: a ground pound drops about as far in a frame as the window is tall.
fn on_head(h: f32, fall: f32, height: f32) -> bool {
    let was = h + fall;
    h < height + 25.0 && (h > height * 0.55 || (was > height * 0.55 && h > -30.0 && fall < 200.0))
}

/// A fall onto the head of a player of this `character`: bounces off it. Whether it did.
fn bounces(c: &mut Cpu, who: &Who, them: &Seen, character: Character) -> bool {
    let rel = who.me - them.at.pos;
    let h = rel.dot(them.at.up);
    let side = (rel - them.at.up * h).len();
    let riding = them.actions & action::RIDING_YOSHI != 0;
    let height = (if riding { YOSHI_HEIGHT } else { STANDING_HEIGHT }) * character.height() * them.at.scale;
    // Not off one going up themselves: two players on one spot would bounce off each other for good.
    let they_rise = them.vel.dot(them.at.up) > 2.0;
    let fall = -who.vel.dot(them.at.up);
    if !who.in_air || they_rise || side >= 70.0 || fall <= 0.5 || !on_head(h, fall, height) {
        return false;
    }
    crate::yoshi::bounces_off(c, who.mario);
    // As off a stomped enemy, he may spin again.
    let mover = c.mem.r32(who.mario + MARIO_MOVER);
    if is_ram(mover + MOVER_MORE, 4) {
        c.mem.w32(mover + MOVER_MORE, c.mem.r32(mover + MOVER_MORE) & !MOVER_HAS_SPUN);
    }
    let (jump, extra) = stomp_jump(c.mem, who.mario);
    c.f[1] = Ps::s(f64::from(jump * HEAD_BOUNCE));
    c.f[2] = Ps::s(f64::from(extra));
    call(c, fn_803d2320, &[who.mario]);
    true
}

/// The jump of a stomp, and what a held A adds, from Mario's constants.
fn stomp_jump(mem: Mem, mario: u32) -> (f32, f32) {
    let table = mem.r32(mario + MARIO_CONSTANTS);
    let consts = is_ram(table + CONSTANTS_WHICH, 4)
        .then(|| table + mem.r32(table + CONSTANTS_WHICH) * 4)
        .filter(|&at| is_ram(at, 4))
        .map_or(0, |at| mem.r32(at));
    let (mut jump, mut extra) = (JUMP, JUMP_EXTRA);
    if is_ram(consts + CONSTANTS_TRAMPLE, 8) {
        (jump, extra) = (mem.rf32(consts + CONSTANTS_TRAMPLE), mem.rf32(consts + CONSTANTS_TRAMPLE + 4));
    }
    (if jump > 5.0 && jump < 80.0 { jump } else { JUMP }, if (0.0..40.0).contains(&extra) { extra } else { JUMP_EXTRA })
}

/// Whether this state of theirs is a ground pound over this player (`d`: this player's place from theirs).
fn pounds_over(d: V3, up: V3, pounding: bool) -> bool {
    let over = -d.dot(up);
    pounding && over > 0.0 && (d + up * over).len() < 100.0
}

/// How hard a state of theirs pushes this player: 3 a ground pound that lands on this player's head, 2 a ground pound close by,
/// 1 a spin close by, 0 not at all. `aimed`: a pound has been over this player lately.
fn push_kind(d: V3, them: &Seen, aimed: bool, my_height: f32) -> u8 {
    let over = -d.dot(them.at.up);
    let off = (d + them.at.up * over).len();
    let pounding = them.actions & action::GROUND_POUND != 0;
    let still = them.vel.dot(them.at.up).abs() < 3.0;
    // Their feet down at this player's head (they bounce up to 25 over it), coming down or just bounced off it.
    if aimed && over > -30.0 && over < my_height + 40.0 && off < 75.0 && !(pounding && still) {
        3
    } else if pounding && d.len() < 140.0 {
        2
    } else if them.actions & action::SPINNING != 0 && d.len() < 140.0 {
        1
    } else {
        0
    }
}

/// The velocity that pushes this player away from `from` along the ground, harder for a pound onto the head. The game takes a fifth off
/// it each frame, so it carries about five times as far.
fn push_velocity(me: V3, from: V3, from_up: V3, how: u8) -> V3 {
    let away = me - from;
    let away = away - from_up * away.dot(from_up);
    let len = away.len();
    // Right on top of them: any side.
    let away = if len > 1.0 { away * (1.0 / len) } else { V3 { x: from_up.y, y: from_up.z, z: from_up.x } };
    away * match how {
        3 => 40.0,
        2 => 10.0,
        _ => 7.0,
    }
}

/// Every state of theirs since the last frame is looked at, not only the newest: on their side the bounce ends the pound at once, so the
/// pound onto a head shows in a state or two at most. Whether this player was pushed.
fn push(c: &mut Cpu, touch: &mut Touch, id: u8, who: &Who, seen: &[Seen]) -> bool {
    let newest = seen[seen.len() - 1];
    let per = touch.per.entry(id).or_default();
    per.pound_over = per.pound_over.saturating_sub(1);
    // (A lower tick than the last one: they started over.)
    let since = if newest.tick < per.push_tick { 0 } else { per.push_tick };
    per.push_tick = newest.tick;
    let height = (if who.mode == MODE_YOSHI { YOSHI_HEIGHT } else { STANDING_HEIGHT }) * character::shown().height();
    let (mut how, mut from) = (0, newest.at);
    for q in seen.iter().filter(|q| q.tick > since && q.tick + PUSH_WINDOW >= newest.tick) {
        let d = who.me - q.at.pos;
        if pounds_over(d, q.at.up, q.actions & action::GROUND_POUND != 0) {
            per.pound_over = POUND_OVER_FRAMES;
        }
        let now = push_kind(d, q, per.pound_over > 0, height);
        if now > how {
            (how, from) = (now, q.at);
        }
    }
    if how == 0 || touch.push_wait > 0 {
        return false;
    }
    per.pound_over = 0;
    let velocity = push_velocity(who.me, from.pos, from.up, how);
    knock(c, who.mario, velocity);
    true
}

/// Adds `velocity` to what knocks Mario about, with no damage.
fn knock(c: &mut Cpu, mario: u32, velocity: V3) {
    let mover = c.mem.r32(mario + MARIO_MOVER);
    c.r[1] -= 32;
    let at = c.r[1] + 8;
    velocity.write(c.mem, at);
    call(c, fn_803966c0, &[mover, at]);
    c.r[1] += 32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn them(actions: u8, vel: V3) -> Seen {
        Seen { tick: 10, at: Stand { pos: V3::ZERO, up: V3::Y, scale: 1.0 }, vel, actions }
    }

    fn at(x: f32, y: f32, z: f32) -> V3 {
        V3 { x, y, z }
    }

    #[test]
    fn a_fall_onto_the_head_is_a_bounce_and_one_beside_it_is_not() {
        assert!(on_head(150.0, 5.0, 150.0), "feet at the head");
        assert!(on_head(170.0, 5.0, 150.0), "a little over it");
        assert!(!on_head(200.0, 5.0, 150.0), "well over it");
        assert!(!on_head(40.0, 5.0, 150.0), "down by their middle");
    }

    #[test]
    fn a_fast_fall_that_went_through_the_head_in_one_frame_still_counts() {
        assert!(!on_head(20.0, 5.0, 150.0));
        assert!(on_head(20.0, 120.0, 150.0), "was over the head a frame ago");
        assert!(!on_head(20.0, 250.0, 150.0), "too fast to have landed on it");
        assert!(!on_head(-40.0, 120.0, 150.0), "already under their feet");
    }

    #[test]
    fn a_pound_over_this_player_is_aimed_only_when_close_to_the_side() {
        let d = at(30.0, -120.0, 0.0);
        assert!(pounds_over(d, V3::Y, true));
        assert!(!pounds_over(d, V3::Y, false));
        assert!(!pounds_over(at(150.0, -120.0, 0.0), V3::Y, true), "too far to the side");
        assert!(!pounds_over(at(0.0, 20.0, 0.0), V3::Y, true), "under them");
    }

    #[test]
    fn a_spin_or_a_pound_close_by_pushes_and_one_far_away_does_not() {
        let spin = them(action::SPINNING, V3::ZERO);
        let pound = them(action::GROUND_POUND, at(0.0, -20.0, 0.0));
        assert_eq!(push_kind(at(100.0, 0.0, 0.0), &spin, false, 150.0), 1);
        assert_eq!(push_kind(at(100.0, 0.0, 0.0), &pound, false, 150.0), 2);
        assert_eq!(push_kind(at(200.0, 0.0, 0.0), &spin, false, 150.0), 0);
        assert_eq!(push_kind(at(100.0, 0.0, 0.0), &them(0, V3::ZERO), false, 150.0), 0);
    }

    #[test]
    fn a_pound_onto_the_head_pushes_hardest_unless_it_hangs_still_in_the_air() {
        let falling = them(action::GROUND_POUND, at(0.0, -40.0, 0.0));
        let hanging = them(action::GROUND_POUND, V3::ZERO);
        let d = at(10.0, -120.0, 0.0);
        assert_eq!(push_kind(d, &falling, true, 150.0), 3);
        assert_eq!(push_kind(d, &falling, false, 150.0), 2);
        assert_eq!(push_kind(d, &hanging, true, 150.0), 2, "the drop has not begun");
    }

    #[test]
    fn the_push_goes_along_the_ground_away_from_them_and_harder_for_the_head() {
        let from = at(0.0, 0.0, 0.0);
        let along = push_velocity(at(100.0, 80.0, 0.0), from, V3::Y, 1);
        assert_eq!(along, at(7.0, 0.0, 0.0));
        assert_eq!(push_velocity(at(0.0, 0.0, -50.0), from, V3::Y, 2), at(0.0, 0.0, -10.0));
        assert_eq!(push_velocity(at(-9.0, 0.0, 0.0), from, V3::Y, 3), at(-40.0, 0.0, 0.0));
        let on_top = push_velocity(from, from, V3::Y, 1);
        assert!(on_top.len() > 6.9 && on_top.dot(V3::Y).abs() < 1e-3, "{on_top:?}");
    }

    #[test]
    fn a_state_tells_where_they_stand_and_how_big() {
        let mut state = PlayerState::default();
        state.base = [2.0, 0.0, 0.0, 10.0, 0.0, 2.0, 0.0, 20.0, 0.0, 0.0, 2.0, 30.0];
        let stand = stand_of(&state);
        assert_eq!((stand.pos, stand.up, stand.scale), (at(10.0, 20.0, 30.0), V3::Y, 2.0));
        assert_eq!(stand_of(&PlayerState::default()).scale, 1.0);
    }
}
