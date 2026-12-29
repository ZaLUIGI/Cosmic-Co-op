//! Power-ups for a Yoshi who is played. Fire and the Rainbow Star are his: he throws fireballs with a shake, or is
//! invincible and faster. The others are for Mario alone, who has them on foot.

use sb4_code::at;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use sb4_runtime::{Cpu, Mem};

use super::{NORMAL, PLAYER_MODE, RIDING, call, is_played, is_ram, is_ridden_by, mode, moves, ram_word, suit};

unsafe extern "Rust" {
    /// `MarioActor::setPlayerMode(this, mode, ..)`.
    safe fn orig_fn_803b93f0(c: &mut Cpu);
    /// `MR::startPlayFireMorphBGM()`, `startSubBGM(name, ..)` and `stopSubBGM(frames)`.
    safe fn fn_8001c210(c: &mut Cpu);
    safe fn fn_8001b5f0(c: &mut Cpu);
    safe fn fn_8001b640(c: &mut Cpu);
    /// `Mario::touchWater(this)`.
    safe fn orig_fn_8038cc70(c: &mut Cpu);
    /// `MarioActor::shootFireBall(this)`, called each frame.
    safe fn orig_fn_803cf570(c: &mut Cpu);
    /// `MarioActor::updateFairyStar(this)`.
    safe fn orig_fn_803cf6b0(c: &mut Cpu);
    /// `Mario`: whether nothing hurts him.
    safe fn orig_fn_8038bf40(c: &mut Cpu);
    /// `MR::isPlayerElementModeInvincible()`.
    safe fn orig_fn_80050060(c: &mut Cpu);
    /// `MarioActor`: hits what he touches, if he is invincible.
    safe fn orig_fn_803baab0(c: &mut Cpu);
    /// `MarioActor::receiveMsgEnemyAttack(this, message, sender, receiver)`.
    safe fn orig_fn_803c68b0(c: &mut Cpu);
    /// `MarioModule::getPlayerMode(this)`.
    safe fn orig_fn_803ee750(c: &mut Cpu);
    /// `MarioAnimator::changeTrackAnim(this, track, name)`.
    safe fn orig_fn_803ded50(c: &mut Cpu);
    /// `MarioModule::isPlayerModeCloud(this)` and `MR::isPlayerElementModeCloud()`.
    safe fn orig_fn_803ee860(c: &mut Cpu);
    safe fn orig_fn_800501b0(c: &mut Cpu);
    /// Takes away the clouds he has with him and those he made.
    safe fn fn_8030b230(c: &mut Cpu);
}

pub const STAR: u16 = 1;
pub const FIRE: u16 = 2;
pub const CLOUD: u16 = 12;
/// The powers that are his own: with the others he has a suit of Mario's on.
pub const HIS: [u16; 3] = [STAR, FIRE, CLOUD];
/// The Rainbow Star's music.
const STAR_MUSIC: u32 = at(0x806C_62C0);
const MUSIC_FADE: u32 = 30;
/// `MarioActor`: the fireballs, the frames until he throws the next (0: not yet asked for), and the tables of his values,
/// by number; the number of the one in use. In a table: how long the Star and Fire last (u16).
const FIRE_BALLS: u32 = 0xF80;
const NEXT_FIRE_BALL: u32 = 0xF94;
/// `MarioActor`: a swing of the remote or the Nunchuk that began this frame (u8), and the frames until one does something
/// again (u16).
const SWINGS: [u32; 2] = [0xFFC, 0x1008];
const NEXT_SWING: u32 = 0xE3E;
/// Mario's fire: the frames from the swing to the ball, and from one throw to the next, on the ground and in the air.
const THROW_TAKES: u32 = 7;
const THROWS_AGAIN: [u32; 2] = [25, 22];
/// Frames the Luma is out for (u16).
const LUMA_COMES_OUT: u32 = 0xE42;
const TABLES: u32 = 0x590;
const TABLE_IN_USE: u32 = 0x0C;
const STAR_LASTS: u32 = 0x78C;
const FIRE_LASTS: u32 = 0x78E;
const USUALLY_LASTS: u32 = 1200;
/// How many frames before its end a power starts to blink, and how long each blink is.
const BLINKS: u32 = 180;
const BLINK: u32 = 8;
/// An enemy's attacks, but for being crushed between walls.
const ATTACKS: std::ops::RangeInclusive<u32> = 0x5A..=0x6F;
const CRUSHED: u32 = 0x6C;
/// Where the game, setting how fast Mario runs, has asked for his mode, and where it gives him the Star's run.
const SPEED_ASKED: u32 = at(0x803A_EAC4);
/// Where it asks for it before he takes hold of a wall, which it lets no Yoshi do.
const TAKES_HOLD_ASKED: u32 = at(0x803A_F4EC);
const STAR_RUN_GIVEN: u32 = at(0x803A_EB48);

/// Yoshi's power.
#[derive(Clone, Copy, PartialEq)]
struct Power {
    mode: u16,
    /// Frames it has left. They are counted as Mario is controlled, so not in the pause menu.
    left: u32,
    /// From the power-up switcher, whose forms last, or a Cloud, which lasts until he is hurt or wet.
    stays: bool,
}

static POWER: Mutex<Option<Power>> = Mutex::new(None);
/// Frames until a swing throws again.
static NEXT_THROW: AtomicU32 = AtomicU32::new(0);
/// One of his own, taken in a suit: he gets it once he is himself again.
static NEXT: Mutex<Option<u16>> = Mutex::new(None);

pub fn has_power() -> bool {
    power().is_some()
}

fn power() -> Option<Power> {
    if is_played() { *POWER.lock().unwrap() } else { None }
}

/// The power he is seen in: near its end his own colours come through.
pub fn seen() -> Option<u16> {
    power().filter(|power| power.left >= BLINKS || power.left / BLINK % 2 == 0).map(|power| power.mode)
}

/// The power that waits for him to be himself again.
pub fn awaited() -> Option<u16> {
    let taken = *NEXT.lock().unwrap();
    taken.or_else(crate::power_ups::form_awaited)
}

/// The form of the player who is Yoshi, with Mario on his back.
pub fn form(mem: Mem, actor: u32) -> Option<u16> {
    is_ridden_by(mem, actor).then(|| power().map_or(NORMAL, |power| power.mode))
}

/// The power-up switcher gave him what he has now.
pub fn stays() {
    if let Some(power) = POWER.lock().unwrap().as_mut() {
        power.stays = true;
    }
}

fn is_star() -> bool {
    power().is_some_and(|power| power.mode == STAR)
}

pub fn is_fire() -> bool {
    power().is_some_and(|power| power.mode == FIRE)
}

pub fn is_cloud() -> bool {
    power().is_some_and(|power| power.mode == CLOUD)
}

pub fn forget() {
    *NEXT.lock().unwrap() = None;
    *POWER.lock().unwrap() = None;
}

/// Each frame, before the game's own control.
pub fn control(c: &mut Cpu, actor: u32) {
    if is_ridden_by(c.mem, actor) {
        let next = NEXT.lock().unwrap().take();
        next.into_iter().for_each(|next| give(c, actor, next));
    }
    let Some(now) = power() else { return };
    if mode(c.mem, actor) != RIDING || now.left <= 1 {
        return lose(c);
    }
    *POWER.lock().unwrap() = Some(Power { left: if now.stays { now.left } else { now.left - 1 }, ..now });
    let wait = NEXT_THROW.load(Ordering::Relaxed);
    NEXT_THROW.store(wait.saturating_sub(1), Ordering::Relaxed);
    if now.mode == FIRE {
        // His throwing motion starts with the game's swing, which waits for a whole spin.
        let next = u32::from(c.mem.r16(actor + NEXT_SWING)).min(wait);
        c.mem.w16(actor + NEXT_SWING, next as u16);
    }
}

pub fn lose(c: &mut Cpu) {
    let Some(power) = power() else { return };
    forget();
    if power.mode == CLOUD { call(c, fn_8030b230, &[]) } else { call(c, fn_8001b640, &[MUSIC_FADE]) };
}

/// Shallow water: he does not swim in it.
#[unsafe(no_mangle)]
pub fn hle_yoshi_touches_water(c: &mut Cpu) {
    lose_cloud(c);
    orig_fn_8038cc70(c);
}

/// A hit or water ends a Cloud, as it does Mario's.
pub fn lose_cloud(c: &mut Cpu) {
    if is_cloud() {
        lose(c);
    }
}

fn give(c: &mut Cpu, actor: u32, power: u16) {
    if is_cloud() != (power == CLOUD) {
        lose(c);
    }
    *POWER.lock().unwrap() = Some(Power { mode: power, left: lasts(c.mem, actor, power), stays: power == CLOUD });
    match power {
        FIRE => _ = call(c, fn_8001c210, &[]),
        STAR => _ = call(c, fn_8001b5f0, &[STAR_MUSIC, 0]),
        _ => {}
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_power_up(c: &mut Cpu) {
    let (mem, actor, new) = (c.mem, c.r[3], c.r[4] as u16);
    let is_his = is_played() && HIS.contains(&new);
    if is_his && is_ridden_by(mem, actor) {
        return give(c, actor, new);
    }
    if is_his {
        *NEXT.lock().unwrap() = Some(new);
        c.r[4] = NORMAL.into();
    } else if is_played() && new != RIDING {
        lose(c);
        if new != NORMAL {
            super::change(|state| state.on_foot = true);
        }
    }
    // The Bee's materials have no room for what Flying does to them.
    if new == suit::FLYING && mode(mem, actor) == suit::BEE {
        let (visible, silent) = (c.r[5], c.r[6]);
        call(c, orig_fn_803b93f0, &[actor, NORMAL.into(), visible, silent]);
    }
    orig_fn_803b93f0(c);
}

fn table(mem: Mem, actor: u32) -> Option<u32> {
    ram_word(mem, actor + TABLES).and_then(|tables| ram_word(mem, tables + 4 * mem.r32(tables + TABLE_IN_USE)))
}

fn lasts(mem: Mem, actor: u32, power: u16) -> u32 {
    let frames = table(mem, actor).map(|table| mem.r16(table + if power == FIRE { FIRE_LASTS } else { STAR_LASTS }));
    frames.filter(|&frames| frames > 0).map_or(USUALLY_LASTS, u32::from)
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_fire_ball(c: &mut Cpu) {
    let (mem, actor) = (c.mem, c.r[3]);
    let swung = is_fire() && SWINGS.iter().any(|swing| mem.r8(actor + swing) != 0);
    if swung && NEXT_THROW.load(Ordering::Relaxed) == 0 && mem.r32(actor + FIRE_BALLS) != 0 && mem.r32(actor + NEXT_FIRE_BALL) == 0 {
        mem.w32(actor + NEXT_FIRE_BALL, THROW_TAKES);
        NEXT_THROW.store(THROWS_AGAIN[usize::from(moves::is_in_the_air(mem, actor))], Ordering::Relaxed);
    }
    orig_fn_803cf570(c);
}

/// The Luma comes out of Mario's cap once he can spin again. Yoshi has none.
#[unsafe(no_mangle)]
pub fn hle_yoshi_luma(c: &mut Cpu) {
    let (mem, comes_out) = (c.mem, c.r[3] + LUMA_COMES_OUT);
    let was = Some(comes_out).filter(|&at| is_played() && is_ram(at, 2)).map(|at| mem.r16(at));
    if was.is_some() {
        mem.w16(comes_out, 0);
    }
    orig_fn_803cf6b0(c);
    if let Some(was) = was {
        mem.w16(comes_out, was);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_unhurt(c: &mut Cpu) {
    if is_star() { c.r[3] = 1 } else { orig_fn_8038bf40(c) }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_invincible(c: &mut Cpu) {
    if is_star() { c.r[3] = 1 } else { orig_fn_80050060(c) }
}

/// Mario has the Star's mode for as long as this takes.
#[unsafe(no_mangle)]
pub fn hle_yoshi_touches(c: &mut Cpu) {
    let (mem, actor) = (c.mem, c.r[3]);
    let as_star = is_star() && is_ridden_by(mem, actor);
    if as_star {
        mem.w16(actor + PLAYER_MODE, STAR);
    }
    orig_fn_803baab0(c);
    if as_star && mode(mem, actor) == STAR {
        mem.w16(actor + PLAYER_MODE, RIDING);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_attacked(c: &mut Cpu) {
    if is_star() && ATTACKS.contains(&c.r[4]) && c.r[4] != CRUSHED {
        c.r[3] = 0;
    } else {
        orig_fn_803c68b0(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_speed_asked(c: &mut Cpu) {
    let asked = c.lr;
    if asked == SPEED_ASKED && is_star() {
        c.r[3] = STAR.into();
        return;
    }
    orig_fn_803ee750(c);
    // In a suit he does as Mario: a Boo holds no wall.
    if asked == TAKES_HOLD_ASKED && is_played() && c.r[3] as u16 == RIDING {
        c.r[3] = NORMAL.into();
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_cloud_asked(c: &mut Cpu) {
    if is_cloud() { c.r[3] = 1 } else { orig_fn_803ee860(c) }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_is_cloud(c: &mut Cpu) {
    if is_cloud() { c.r[3] = 1 } else { orig_fn_800501b0(c) }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_run_given(c: &mut Cpu) {
    if !(c.lr == STAR_RUN_GIVEN && is_star()) {
        orig_fn_803ded50(c);
    }
}
