//! Which player a boss goes for, and what its code is told of that player. A boss goes for the nearest player here who is not in a
//! bubble; its code asks the game for the player's place, which is this player's Mario, so the answer is the teammate's instead.
//! Only the boss's own code gets that answer, not what a hit or a message wants to know of the player who sent it.

use sb4_code::here;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_coop::action;
use sb4_runtime::Cpu;

use super::super::events::stage_key;
use super::super::{actor, with};
use super::{BLOCK, hits, present};
use crate::coop::puppet::is_ram;

unsafe extern "Rust" {
    /// `MR::getPlayerPos()`, `getPlayerCenterPos()`, `getPlayerGravity()`, `getPlayerBaseMtx()` and `isOnGroundPlayer()`.
    safe fn orig_fn_8004f0f0(c: &mut Cpu);
    safe fn orig_fn_8004f140(c: &mut Cpu);
    safe fn orig_fn_8004f320(c: &mut Cpu);
    safe fn orig_fn_800514a0(c: &mut Cpu);
    safe fn orig_fn_8004efa0(c: &mut Cpu);
}

/// Where in the block each answer is made, and its size: a place, the middle, a gravity, a base matrix, and where a hit came from.
const AT_POSITION: u32 = 0;
const AT_CENTER: u32 = 0x10;
const AT_GRAVITY: u32 = 0x20;
const AT_BASE_MATRIX: u32 = 0x30;
pub(super) const AT_HIT: u32 = 0x60;
pub(super) const BLOCK_SIZE: u32 = 0x70;
/// How far above a player's feet the middle is.
const MIDDLE_HEIGHT: f32 = 70.0;
/// A boss moves on to a player this much nearer than the one it goes for, and no sooner than this many frames after the last change.
const NEARER: f32 = 0.75;
const CHANGE_FRAMES: u32 = 120;
/// How many frames up the stack the question is followed.
const MOST_DEPTH: usize = 10;

/// Whether some boss goes for a teammate: the hooks that ask for the player are cheap until then.
static AIMING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Aim {
    /// This player.
    Me,
    Player(u8),
}

/// A teammate in this stage: where they are and how they stand.
#[derive(Clone, Debug)]
pub(super) struct Mate {
    pub id: u8,
    /// The model's base matrix, 3x4 row-major.
    pub base: [f32; 12],
    pub in_air: bool,
}

impl Mate {
    pub fn position(&self) -> [f32; 3] {
        [self.base[3], self.base[7], self.base[11]]
    }

    fn up(&self) -> [f32; 3] {
        [self.base[1], self.base[5], self.base[9]]
    }
}

/// The teammates in this stage who are not in a bubble, by id.
pub(super) fn mates(stage: u32) -> Vec<Mate> {
    let guard = crate::coop::COOP.lock().unwrap();
    let Some(coop) = guard.as_ref() else { return Vec::new() };
    let mut mates: Vec<Mate> = coop
        .players
        .values()
        .filter(|state| stage_key(&state.stage, state.scenario) == stage && state.actions & action::BUBBLE == 0)
        .map(|state| Mate { id: state.player, base: state.base, in_air: state.actions & action::IN_AIR != 0 })
        .collect();
    mates.sort_by_key(|mate| mate.id);
    mates
}

/// This player is in a bubble.
pub(super) fn in_bubble() -> bool {
    crate::coop::bubble::action() & action::BUBBLE != 0
}

/// Who the boss goes for now, when that is not who it goes for. It moves on only to one a quarter nearer than the one it has, and
/// not within two seconds of the last change, so it does not dither.
pub(super) fn choose(now: Aim, since: u32, tick: u32, boss: [f32; 3], me: Option<[f32; 3]>, mates: &[Mate]) -> Option<Aim> {
    let mut best: Option<(Aim, f32)> = me.map(|position| (Aim::Me, actor::distance(position, boss)));
    let mut current = (now == Aim::Me).then(|| best.map(|(_, d)| d)).flatten();
    for mate in mates {
        let distance = actor::distance(mate.position(), boss);
        if best.is_none_or(|(_, d)| distance < d) {
            best = Some((Aim::Player(mate.id), distance));
        }
        if now == Aim::Player(mate.id) {
            current = Some(distance);
        }
    }
    let (best, nearest) = best?;
    let moves_on = current.is_none_or(|d| nearest < d * NEARER && tick.wrapping_sub(since) > CHANGE_FRAMES);
    (best != now && moves_on).then_some(best)
}

/// Remembers whether any boss goes for a teammate.
pub(super) fn note_aims(aims: impl Iterator<Item = Aim>) {
    AIMING.store(aims.into_iter().any(|aim| aim != Aim::Me), Ordering::Release);
}

/// What a function that asks the game for the player is to a boss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Frame {
    Other,
    /// One of MR's helpers about the player: the question goes on for the boss's code.
    Helper,
    /// A message or a hit: the player there is the one who hit.
    Message,
    Code,
}

/// The functions of the game that take messages or are about the player's own hits (`m`), and MR's helpers about the player (`h`).
fn kinds() -> &'static [(u32, u32, Frame)] {
    static KINDS: OnceLock<Vec<(u32, u32, Frame)>> = OnceLock::new();
    KINDS.get_or_init(|| {
        let mut kinds: Vec<_> = include_str!("frames.txt")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                let (start, size) = (u32::from_str_radix(words.next()?, 16).ok()?, u32::from_str_radix(words.next()?, 16).ok()?);
                let kind = if words.next()? == "m" { Frame::Message } else { Frame::Helper };
                let start = here(start)?;
                Some((start, start.wrapping_add(size), kind))
            })
            .collect();
        kinds.sort_by_key(|&(start, ..)| start);
        kinds
    })
}

fn frame_of(address: u32) -> Frame {
    let kinds = kinds();
    let at = kinds.partition_point(|&(start, ..)| start <= address);
    let found = at.checked_sub(1).map(|i| kinds[i]).filter(|&(_, end, _)| address < end);
    if let Some((.., kind)) = found.filter(|&(.., kind)| kind == Frame::Message) {
        return kind;
    }
    if super::table::all().iter().any(|config| config.asks_from(address)) {
        return Frame::Code;
    }
    found.map_or(Frame::Other, |(.., kind)| kind)
}

/// Where the function that runs now returns to, then the one that called it, and so on.
pub(super) fn callers(c: &Cpu) -> impl Iterator<Item = u32> + use<> {
    let mem = c.mem;
    std::iter::successors(Some((c.lr, c.r[1])), move |&(_, sp)| {
        let above = if is_ram(sp, 4) { mem.r32(sp) } else { 0 };
        (above != 0 && is_ram(above + 4, 4)).then(|| (mem.r32(above + 4), above))
    })
    .map(|(ret, _)| ret)
}

/// The boss whose code asked, when it asked for itself: up the stack, MR's helpers, then the boss's code, and no message above it.
fn asking_boss(c: &Cpu) -> Option<u32> {
    let mut code = None;
    for ret in callers(c).take(MOST_DEPTH) {
        let frame = frame_of(ret);
        if frame == Frame::Message || (code.is_none() && frame == Frame::Other) {
            return None;
        }
        if code.is_none() && frame == Frame::Code {
            code = Some(ret);
        }
    }
    code
}

/// What the answer to a question about the player is, for the boss whose code asked.
enum Question {
    Position,
    Center,
    Gravity,
    BaseMatrix,
    OnGround,
}

/// The guest address of the answer, or what a question about the ground is answered, when the boss goes for a teammate. 0 when the
/// question is the game's own.
fn answer(c: &Cpu, question: Question) -> Option<u32> {
    let block = BLOCK.load(Ordering::Acquire);
    if !AIMING.load(Ordering::Acquire) || block == 0 || !present() {
        return None;
    }
    let code = asking_boss(c)?;
    let mem = c.mem;
    let mate = with(|w| {
        let boss = w.bosses.list.iter().find(|(_, boss)| boss.config.asks_from(code))?;
        let (&obj, boss) = boss;
        let Aim::Player(id) = boss.aim else { return None };
        if boss.in_scene(mem, obj) {
            return None;
        }
        w.bosses.mates.iter().find(|mate| mate.id == id).cloned()
    })?;
    let up = mate.up();
    let write = |at: u32, values: &[f32]| values.iter().enumerate().for_each(|(i, &v)| mem.wf32(block + at + i as u32 * 4, v));
    let position = mate.position();
    match question {
        Question::OnGround => return Some(1 + u32::from(!mate.in_air)),
        Question::Position => write(AT_POSITION, &position),
        Question::Center => write(AT_CENTER, &std::array::from_fn::<f32, 3, _>(|i| position[i] + up[i] * MIDDLE_HEIGHT)),
        Question::Gravity => write(AT_GRAVITY, &up.map(|v| -v)),
        Question::BaseMatrix => write(AT_BASE_MATRIX, &mate.base),
    }
    Some(
        block
            + match question {
                Question::Position | Question::OnGround => AT_POSITION,
                Question::Center => AT_CENTER,
                Question::Gravity => AT_GRAVITY,
                Question::BaseMatrix => AT_BASE_MATRIX,
            },
    )
}

#[unsafe(no_mangle)]
pub fn hle_world_player_pos(c: &mut Cpu) {
    if let Some(at) = hits::replayed_position(c.lr).or_else(|| answer(c, Question::Position)) {
        c.r[3] = at;
        return;
    }
    orig_fn_8004f0f0(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_player_center(c: &mut Cpu) {
    if let Some(at) = answer(c, Question::Center) {
        c.r[3] = at;
        return;
    }
    orig_fn_8004f140(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_player_gravity(c: &mut Cpu) {
    if let Some(at) = answer(c, Question::Gravity) {
        c.r[3] = at;
        return;
    }
    orig_fn_8004f320(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_player_base_mtx(c: &mut Cpu) {
    if let Some(at) = answer(c, Question::BaseMatrix) {
        c.r[3] = at;
        return;
    }
    orig_fn_800514a0(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_player_on_ground(c: &mut Cpu) {
    if let Some(answer) = answer(c, Question::OnGround) {
        c.r[3] = answer - 1;
        return;
    }
    if crate::coop::world::clouds::asks_ground(c.lr) {
        c.r[3] = 1;
        return;
    }
    orig_fn_8004efa0(c);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mate(id: u8, x: f32) -> Mate {
        let mut base = [0.0; 12];
        base[3] = x;
        Mate { id, base, in_air: false }
    }

    #[test]
    fn the_nearest_player_is_gone_for_when_none_is() {
        let goes_for = choose(Aim::Me, 0, 1, [0.0; 3], None, &[mate(1, 100.0), mate(2, 300.0)]);
        assert_eq!(goes_for, Some(Aim::Player(1)));
        assert_eq!(choose(Aim::Me, 0, 1, [0.0; 3], None, &[]), None);
    }

    #[test]
    fn a_boss_keeps_its_aim_unless_another_is_a_quarter_nearer_and_a_while_has_passed() {
        let mates = [mate(1, 100.0), mate(2, 90.0)];
        assert_eq!(choose(Aim::Player(1), 0, 500, [0.0; 3], None, &mates), None);
        let mates = [mate(1, 100.0), mate(2, 50.0)];
        assert_eq!(choose(Aim::Player(1), 0, 50, [0.0; 3], None, &mates), None);
        assert_eq!(choose(Aim::Player(1), 0, 500, [0.0; 3], None, &mates), Some(Aim::Player(2)));
    }

    #[test]
    fn a_boss_whose_aim_left_goes_for_the_nearest_at_once() {
        assert_eq!(choose(Aim::Player(5), 0, 1, [0.0; 3], None, &[mate(1, 100.0)]), Some(Aim::Player(1)));
    }

    #[test]
    fn every_function_the_table_names_is_a_message_function() {
        for config in super::super::table::all() {
            for &function in config.calls.iter().chain(&config.own) {
                assert_eq!(frame_of(function), Frame::Message, "{} {function:08X}", config.name);
            }
        }
    }
}
