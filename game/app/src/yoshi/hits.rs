//! What takes Mario off Yoshi in the game leaves him on a Yoshi who is played, and what the game never meant for a
//! ridden Yoshi works with him.

use sb4_code::at;
use crate::region::span;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_runtime::{Cpu, Mem};

use super::{ACTOR_MARIO, Aside, call, change, has_spun, is_played, is_ram, is_ridden_by, ram_word, rider, state};
use crate::coop::read_string;

unsafe extern "Rust" {
    /// `MarioActor`: takes him off Yoshi for a hit, a burn, a shock, and for damage from floors and walls.
    safe fn orig_fn_803be8d0(c: &mut Cpu);
    safe fn orig_fn_803be960(c: &mut Cpu);
    safe fn orig_fn_803be9e0(c: &mut Cpu);
    safe fn orig_fn_803be840(c: &mut Cpu);
    /// `MarioActor`: readies him, in one of a few ways, for something that is to carry him.
    safe fn orig_fn_803cb130(c: &mut Cpu);
    safe fn orig_fn_8041ba20(c: &mut Cpu);
    safe fn orig_fn_8040cc40(c: &mut Cpu);
    /// `ItemDrill::receiveMsgItemGet(this, sender, receiver)`.
    safe fn orig_fn_802b6200(c: &mut Cpu);
    /// `TubeSlider::receiveOtherMsg(this, message, sender, receiver)`.
    safe fn orig_fn_8044cc10(c: &mut Cpu);
    /// `Kameck::receiveOtherMsg(this, message, sender, receiver)`.
    safe fn orig_fn_801a5130(c: &mut Cpu);
    /// `MR::onSwitchDead(actor)`.
    safe fn fn_8001a960(c: &mut Cpu);
    /// `MR::isOnPlayer(actor)`.
    safe fn orig_fn_8000f1a0(c: &mut Cpu);
}

/// The one place that takes him off for damage from floors and walls where it is no hit.
const NO_HIT: std::ops::Range<u32> = span(0x8039_72D0..0x8039_7390);
/// The way of readying him that takes him off Yoshi.
const OFF_YOSHI: u32 = 2;
/// The messages with which a slide takes hold of him, and with which Yoshi swallows something or spits it out.
const SLIDE_BEGINS: u32 = 0x93;
const EATEN: [u32; 2] = [0xFA, 0xFC];
/// `LiveActor`: its stage switches; in those, the one for its death and whether it has it.
const SWITCHES: u32 = 0x84;
const DEATH_SWITCH: u32 = 0x0C;
const HAS_DEATH_SWITCH: u32 = 0x10;
/// The code of the panels that flip under Mario's feet.
const FLIP_PANEL: std::ops::Range<u32> = span(0x802A_3180..0x802A_3B20);
/// `Mario`: which grounds under him are of use, and the nearest one; in that, whose it is.
const GROUND_FLAGS: u32 = 0x20;
const HAS_GROUND: u32 = 0x1800;
const GROUND: u32 = 0x460;
const TRIANGLE_NUMBER: u32 = 0x04;
const TRIANGLE_SENSOR: u32 = 0x08;

fn takes_it(c: &mut Cpu, knock_off: fn(&mut Cpu)) {
    if is_ridden_by(c.mem, c.r[3]) {
        super::powers::lose_cloud(c);
    } else {
        knock_off(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_hit(c: &mut Cpu) {
    takes_it(c, orig_fn_803be8d0);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_burnt(c: &mut Cpu) {
    takes_it(c, orig_fn_803be960);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_shocked(c: &mut Cpu) {
    takes_it(c, orig_fn_803be9e0);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_hurt_by_floor(c: &mut Cpu) {
    if NO_HIT.contains(&c.lr) { orig_fn_803be840(c) } else { takes_it(c, orig_fn_803be840) }
}

/// A flower or a vine asks for this at a touch, long before it takes him. Only a spin means it.
#[unsafe(no_mangle)]
pub fn hle_yoshi_held(c: &mut Cpu) {
    if c.r[4] == OFF_YOSHI && is_ridden_by(c.mem, c.r[3]) {
        if !has_spun() {
            return;
        }
        change(|state| state.aside = Some(Aside::default()));
    }
    orig_fn_803cb130(c);
}

/// The game has one Yoshi: another egg would take him, and his rider, to where it breaks.
#[unsafe(no_mangle)]
pub fn hle_yoshi_hatches(c: &mut Cpu) {
    if rider(c.mem).is_none() {
        orig_fn_8041ba20(c);
    }
}

/// Mario comes down on the Yoshi seen in his place. Getting on would lose what he has on foot: a power-up, a drill.
#[unsafe(no_mangle)]
pub fn hle_yoshi_mounted(c: &mut Cpu) {
    let state = state();
    if !(is_played() && (state.on_foot || state.aside.is_some())) {
        orig_fn_8040cc40(c);
    }
}

fn may_step_off(mem: Mem) -> bool {
    let state = state();
    state.aside.is_none() && !state.on_foot && rider(mem).is_some()
}

/// The Spin Drill does not take a Mario on Yoshi: he gets off, and it takes him at the next touch.
#[unsafe(no_mangle)]
pub fn hle_yoshi_at_drill(c: &mut Cpu) {
    let drill = c.r[3];
    if may_step_off(c.mem) {
        change(|state| state.step_off = Some(Aside { drill, ..Aside::default() }));
    }
    orig_fn_802b6200(c);
}

/// A slide would hold them still.
#[unsafe(no_mangle)]
pub fn hle_yoshi_at_slide(c: &mut Cpu) {
    if c.r[4] == SLIDE_BEGINS && may_step_off(c.mem) {
        change(|state| state.step_off = Some(Aside::default()));
        c.r[3] = 0;
        return;
    }
    orig_fn_8044cc10(c);
}

/// A Magikoopa that Yoshi eats does not turn on the switch it turns on when it is beaten. In the game Yoshi never meets
/// one that has such a switch, but one keeps the dome over an egg shut.
#[unsafe(no_mangle)]
pub fn hle_yoshi_eats_kameck(c: &mut Cpu) {
    let (mem, kameck, message) = (c.mem, c.r[3], c.r[4]);
    orig_fn_801a5130(c);
    let has_switch = |at: u32| is_ram(at + HAS_DEATH_SWITCH, 1) && mem.r32(at + DEATH_SWITCH) != 0 && mem.r8(at + HAS_DEATH_SWITCH) != 0;
    if EATEN.contains(&message) && c.r[3] == 1 && ram_word(mem, kameck + SWITCHES).is_some_and(has_switch) {
        call(c, fn_8001a960, &[kameck]);
    }
}

/// On Yoshi the game goes by the floor he came from for a few frames, and a quick hop left a panel as it was.
#[unsafe(no_mangle)]
pub fn hle_yoshi_on_panel(c: &mut Cpu) {
    let (mem, panel) = (c.mem, c.r[3]);
    let stands = FLIP_PANEL.contains(&c.lr) && rider(mem).and_then(|actor| ground_owner(mem, actor)) == Some(panel);
    if stands {
        c.r[3] = 1;
    } else {
        orig_fn_8000f1a0(c);
    }
}

fn ground_owner(mem: Mem, actor: u32) -> Option<u32> {
    let mario = ram_word(mem, actor + ACTOR_MARIO)?;
    let ground = ram_word(mem, mario + GROUND).filter(|_| mem.r32(mario + GROUND_FLAGS) & HAS_GROUND != 0)?;
    let sensor = ram_word(mem, ground + TRIANGLE_SENSOR).filter(|_| mem.r32(ground + TRIANGLE_NUMBER) != u32::MAX)?;
    ram_word(mem, sensor + super::SENSOR_HOST)
}

/// The tables of Yoshi's animations: a name and its file, among others, for each.
const ANIMATIONS: [u32; 2] = [at(0x806D_45D0), at(0x806E_2490)];
const ANIMATION_COUNT: u32 = 337;
const ANIMATION_SIZE: u32 = 16;
const ANIMATION_FILE: u32 = 0x04;

/// The game takes Mario off Yoshi before he can die on him, so its tables name files for that which are not there.
/// They get others: a fall flat, or a shocked one.
pub fn give_deaths(mem: Mem) {
    static GIVEN: AtomicBool = AtomicBool::new(false);
    if GIVEN.swap(true, Ordering::Relaxed) {
        return;
    }
    for table in ANIMATIONS {
        let entries = (0..ANIMATION_COUNT).map(|i| table + ANIMATION_SIZE * i + ANIMATION_FILE);
        let files: Vec<(u32, u32, String)> = entries.filter_map(|at| ram_word(mem, at).map(|file| (at, file, read_string(mem, file, 48)))).collect();
        for (at, _, name) in &files {
            let instead = death_for(name);
            if let Some((_, file, _)) = files.iter().find(|(_, _, name)| Some(name.as_str()) == instead) {
                mem.w32(*at, *file);
            }
        }
    }
}

fn death_for(file: &str) -> Option<&'static str> {
    match file {
        "YoshiDieEvent" => None,
        "YoshiDieElectric" => Some("YoshiDamageElectricDisappear"),
        "YoshiDieSwimEvent" => Some("YoshiDieEvent"),
        _ => file.starts_with("YoshiDie").then_some("YoshiDamageFireDisappear"),
    }
}
