//! A Yoshi who is played swims as the others do, and never runs out of air. The game's own floats back up and takes no shell.

use sb4_code::at;
use crate::region::span;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_runtime::Cpu;

use super::{NORMAL, PLAYER_MODE, is_played, is_ridden_by, ram_word};

unsafe extern "Rust" {
    /// `MarioModule::isPlayerModeYoshi(this)`.
    safe fn orig_fn_803ee840(c: &mut Cpu);
    /// `MR::isPlayerElementModeYoshi()`.
    safe fn orig_fn_80050180(c: &mut Cpu);
    /// `MarioSwim::start(this)` and `close(this)`.
    safe fn orig_fn_803f79f0(c: &mut Cpu);
    safe fn orig_fn_803fcaf0(c: &mut Cpu);
    /// `MarioSwim::decOxygen(this, amount)`.
    safe fn orig_fn_804002a0(c: &mut Cpu);
    /// `GameSceneLayoutHolder::changeLifeMeterModeWater(this)`.
    safe fn orig_fn_80471850(c: &mut Cpu);
    /// `MarioActor::isActionOk(this, name)`: his player mode's table says.
    safe fn orig_fn_803db2e0(c: &mut Cpu);
}

/// Where what he throws has asked which way: on Yoshi, as his tongue goes.
const THROWS: u32 = at(0x803B_5694);

/// The code of `MarioSwim`.
const SWIMMING: std::ops::Range<u32> = span(0x803F_7590..0x8040_36D0);
/// Where the game has asked whether Mario may grab a shell; in what it asks, the actor.
const ASKED_TO_GRAB: u32 = at(0x803C_D118);
const MODULE_ACTOR: u32 = 0x10;

/// Where the balloon Yoshi has asked for his bar.
const ASKED_BY_BALLOON: u32 = at(0x8041_4370);

/// Where Mario's jump has asked whether to stop at the second in a row, as on Yoshi.
const JUMPS_IN_A_ROW: u32 = at(0x8039_9F50);
/// Where it has asked whether to look for a ledge to take hold of.
const AT_LEDGE: u32 = at(0x8039_7AC0);

/// Where `MarioAnimator`, about to start, stop or mix an animation, has asked whether Yoshi takes it too. What it asks
/// to tell which one runs is left alone: on foot that is Mario's, who has some that Yoshi has not.
const ANIMATED: [u32; 20] = [
    at(0x803D_CCE8), at(0x803D_CDE0), at(0x803D_CEC4), at(0x803D_CF50), at(0x803D_CFD0),
    at(0x803D_D258), at(0x803D_D30C), at(0x803D_D420), at(0x803D_D480), at(0x803D_EA10),
    at(0x803D_EA5C), at(0x803D_EB00), at(0x803D_EB4C), at(0x803D_ECA8), at(0x803D_ED84),
    at(0x803D_F138), at(0x803D_F21C), at(0x803D_F31C), at(0x803D_F4E8), at(0x803D_F570),
];

static SWIMS: AtomicBool = AtomicBool::new(false);

pub fn swims() -> bool {
    SWIMS.load(Ordering::Relaxed)
}

pub fn forget() {
    SWIMS.store(false, Ordering::Relaxed);
}

/// Where the game, moving Mario, asks before it moves the tongue and while the tongue holds Yoshi still.
const TONGUE_ASKED: std::ops::Range<u32> = span(0x8038_8DB0..0x8038_8E14);

/// Where what can be eaten asks whether there is a Yoshi to do it; in `r31`, its target. What he only licks, pulls or
/// spits comes back at him, and in a suit the game has him on foot, where that hurts.
const ASKED_BY_FOOD: u32 = at(0x8042_1DD4);
/// The function tables of the fruit that changes Yoshi, which a suit has no room for: `BalloonFruit` and `DashFruit`.
const CHANGING_FRUIT: [u32; 2] = [at(0x8069_B810), at(0x8069_F180)];

#[unsafe(no_mangle)]
pub fn hle_yoshi_to_eat(c: &mut Cpu) {
    let fruit = |mem| ram_word(mem, c.r[31]).and_then(|actor| ram_word(mem, actor)).is_some_and(|table| CHANGING_FRUIT.contains(&table));
    if c.lr == ASKED_BY_FOOD && super::in_suit(c.mem) && !fruit(c.mem) {
        c.r[3] = 1;
    } else {
        orig_fn_80050180(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_mode_asked(c: &mut Cpu) {
    if is_played() && (SWIMMING.contains(&c.lr) || [JUMPS_IN_A_ROW, AT_LEDGE].contains(&c.lr) || c.lr == THROWS && swims()) {
        c.r[3] = 0;
    } else if ANIMATED.contains(&c.lr) && super::stands_in() || TONGUE_ASKED.contains(&c.lr) && super::in_suit(c.mem) {
        c.r[3] = 1;
    } else {
        orig_fn_803ee840(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_swim_start(c: &mut Cpu) {
    SWIMS.store(true, Ordering::Relaxed);
    super::powers::lose_cloud(c);
    orig_fn_803f79f0(c);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_swim_end(c: &mut Cpu) {
    SWIMS.store(false, Ordering::Relaxed);
    orig_fn_803fcaf0(c);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_air_spent(c: &mut Cpu) {
    if !is_played() {
        orig_fn_804002a0(c);
    }
}

/// The balloon Yoshi's bar is the same one, and stays.
#[unsafe(no_mangle)]
pub fn hle_yoshi_air_bar(c: &mut Cpu) {
    if !is_played() || c.lr == ASKED_BY_BALLOON {
        orig_fn_80471850(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_action_asked(c: &mut Cpu) {
    let mem = c.mem;
    let grabs = is_played() && swims() && c.lr == ASKED_TO_GRAB;
    let rider = Some(c.r[3]).filter(|_| grabs).and_then(|module| ram_word(mem, module + MODULE_ACTOR)).filter(|&actor| is_ridden_by(mem, actor));
    let was = rider.map(|actor| (actor + PLAYER_MODE, mem.r16(actor + PLAYER_MODE)));
    if let Some((at, _)) = was {
        mem.w16(at, NORMAL);
    }
    orig_fn_803db2e0(c);
    if let Some((at, mode)) = was {
        mem.w16(at, mode);
    }
}
