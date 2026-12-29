//! The power-up switcher: with the choice on, 1 and 2 (or a pick on the power-up bar) take Mario through the power-ups, each made as its
//! item makes it. Every form's resources are asked for as a stage starts, and the stage gets the boulder Rock Mario rolls in and the cloud
//! platforms of Cloud Mario if it has none of its own. Not in Hide and Seek, whose rounds a form would decide.

use sb4_code::at;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};

use sb4_coop::action;
use sb4_input::button;
use sb4_runtime::{Cpu, Mem};

use crate::coop::{bubble, party, spectate};
use crate::yoshi::powers;

unsafe extern "Rust" {
    safe fn orig_fn_803eded0(c: &mut Cpu);
    safe fn orig_fn_8043c5f0(c: &mut Cpu);
    safe fn orig_fn_803b7820(c: &mut Cpu);
    safe fn orig_fn_803b7bb0(c: &mut Cpu);
    safe fn orig_fn_8001b5f0(c: &mut Cpu);
    safe fn orig_fn_8001ac70(c: &mut Cpu);
    safe fn orig_fn_8001c210(c: &mut Cpu);
    safe fn orig_fn_803cbc50(c: &mut Cpu);
    /// `MarioAccess::changeItemStatus(item)`: 0 makes Mario normal.
    safe fn fn_803b6dc0(c: &mut Cpu);
    /// `MR::changePlayerModeFire()` and the others, one for each form.
    safe fn fn_80050280(c: &mut Cpu);
    safe fn fn_80050270(c: &mut Cpu);
    safe fn fn_80050240(c: &mut Cpu);
    safe fn fn_80050250(c: &mut Cpu);
    safe fn fn_80050260(c: &mut Cpu);
    safe fn fn_800502a0(c: &mut Cpu);
    safe fn fn_800502b0(c: &mut Cpu);
    safe fn fn_800502c0(c: &mut Cpu);
    safe fn fn_800502d0(c: &mut Cpu);
    /// `operator new(size)`.
    safe fn fn_80501850(c: &mut Cpu);
    /// `RollingRock::init(this, iter)`.
    safe fn fn_8043c690(c: &mut Cpu);
    /// `RollingRock::makeActorAppeared(this)`.
    safe fn fn_8043c800(c: &mut Cpu);
    /// `MR::createSpinCloudBlockGroup()`.
    safe fn fn_8030b1f0(c: &mut Cpu);
    /// Fills the stage's cloud group up to the three clouds Cloud Mario makes platforms of.
    safe fn fn_8030b200(c: &mut Cpu);
    /// `MR::setCurrentPlacementZoneId(zone)` and `MR::clearCurrentPlacementZoneId()`.
    safe fn fn_80058310(c: &mut Cpu);
    safe fn fn_80058350(c: &mut Cpu);
    safe fn fn_8004ff40(c: &mut Cpu);
    safe fn fn_8004f040(c: &mut Cpu);
    safe fn fn_80020b80(c: &mut Cpu);
    safe fn fn_800211e0(c: &mut Cpu);
    safe fn fn_80021190(c: &mut Cpu);
    /// `MR::startSystemSE(name, a, b)`.
    safe fn fn_8005ae40(c: &mut Cpu);
    /// `MR::getPlayerPos()`: a pointer to Mario's position.
    safe fn fn_8004f0f0(c: &mut Cpu);
    /// `MR::resetPosition(actor, pos)`.
    safe fn fn_80010710(c: &mut Cpu);
    /// `DVDConvertPathToEntrynum(path)`: -1 when the game's file table has no such file.
    safe fn fn_805d1370(c: &mut Cpu);
}

const MODE_NORMAL: u16 = 0;
const MODE_ICE: u16 = 3;
const MODE_CLOUD: u16 = 12;
const MODE_ROCK: u16 = 13;
const MODE_YOSHI: u16 = 10;
const MODE_FLYING: u16 = 7;

/// `MarioActor`: the player mode, and the frames a timed power-up has left.
const MARIO_PLAYER_MODE: u32 = 0x6F8;
const MARIO_POWER_TIMER: u32 = 0x700;
/// `RollingRock`: its state object, whose byte 8 is set while the boulder waits.
const ROCK_STATE: u32 = 0x98;
const ROCK_STATE_WAITING: u32 = 8;
const ROLLING_ROCK_SIZE: u32 = 0x128;
/// The boulder's name as the Rock Mushroom gives it (Shift-JIS), checked before the stage is given one of its own.
const ROLLING_ROCK_NAME: u32 = at(0x806A_6FC8);
const ROLLING_ROCK_NAME_BYTES: [u8; 9] = [0x8A, 0xE2, 0x83, 0x7D, 0x83, 0x8A, 0x83, 0x49, 0x00];
/// "SE_SY_POWER_UP".
const POWER_UP_SOUND: u32 = at(0x806C_641C);
/// `MarioHolder`: the byte that makes the scene load the ice floor's models.
const HOLDER_FREEZE_ICE: u32 = 0x25;

/// Frames before the next change is allowed, after one made and after one the game was too busy for.
const CHANGE_WAIT: u64 = 30;
const BUSY_WAIT: u64 = 10;
/// Frames before the boulder gives up waiting for Mario to turn into Rock, and between two tries to show it.
const ROCK_GIVE_UP: u64 = 60;
const ROCK_RETRY: u64 = 30;

/// Scratch kept under the stack pointer while a hook calls the game: arguments go at 8 and up.
const SCRATCH: u32 = 0x40;
const SCRATCH_AT: u32 = 8;

/// A power-up's player mode and the byte of `MarioHolder` that asks the scene for its resources (0: none).
struct Form {
    mode: u16,
    resource: u32,
}

const FORMS: [Form; 10] = [
    Form { mode: MODE_NORMAL, resource: 0 },
    Form { mode: 2, resource: 0x1A },
    Form { mode: MODE_ICE, resource: 0x1B },
    Form { mode: 4, resource: 0x18 },
    Form { mode: 5, resource: 0x19 },
    Form { mode: 6, resource: 0x1D },
    Form { mode: MODE_CLOUD, resource: 0x22 },
    Form { mode: MODE_ROCK, resource: 0x23 },
    Form { mode: MODE_FLYING, resource: 0 },
    Form { mode: 1, resource: 0x1C },
];

static HOLDER: AtomicU32 = AtomicU32::new(0);
static ROCK: AtomicU32 = AtomicU32::new(0);
/// The first two words of Mario's placement entry, which the boulder is made from.
static PLACEMENT: AtomicU64 = AtomicU64::new(0);
static SWITCHING: AtomicBool = AtomicBool::new(false);
/// The mode of the form the switcher made, while the game's own timer for it is being held up.
static HELD_FORM: AtomicU16 = AtomicU16::new(0);
static WANT_ROCK: AtomicBool = AtomicBool::new(false);
static WANT_CLOUDS: AtomicBool = AtomicBool::new(false);
static READY_AT: AtomicU64 = AtomicU64::new(0);
static ROCK_RETRY_AT: AtomicU64 = AtomicU64::new(0);
static LAST_BUTTONS: AtomicU32 = AtomicU32::new(0);
/// The stage has the resources of every form, and the player was told that it has not.
static HAS_FORMS: AtomicBool = AtomicBool::new(false);
static TOLD: AtomicBool = AtomicBool::new(false);
/// The form Yoshi gets once he is himself again: Fire and the Star are his only then.
static FORM_NEXT: AtomicU16 = AtomicU16::new(MODE_NORMAL);

/// The boulder a player rolls in, if the stage has one.
pub fn boulder() -> Option<u32> {
    Some(ROCK.load(Ordering::Relaxed)).filter(|&rock| rock != 0)
}

/// A new stage's scene is being made.
pub fn scene_made() {
    ROCK.store(0, Ordering::Relaxed);
    PLACEMENT.store(0, Ordering::Relaxed);
    WANT_ROCK.store(false, Ordering::Relaxed);
    WANT_CLOUDS.store(false, Ordering::Relaxed);
    ROCK_RETRY_AT.store(0, Ordering::Relaxed);
}

fn wanted() -> bool {
    crate::conveniences::choices().power_up_switcher && !party::on()
}

/// A bubble or another player's view leaves the player no Mario to change.
fn is_out_of_play() -> bool {
    spectate::watching() || bubble::action() & action::BUBBLE != 0
}

fn call(c: &mut Cpu, f: fn(&mut Cpu), args: &[u32]) -> u32 {
    for (i, arg) in args.iter().enumerate() {
        c.r[3 + i] = *arg;
    }
    f(c);
    c.r[3]
}

/// Whether the game's file table has `ObjectData/<name>.arc`, which holds for the disc's own files and those a mod replaces.
fn has_object(c: &mut Cpu, name: &str) -> bool {
    let (sp, link) = (c.r[1], c.lr);
    c.r[1] -= SCRATCH;
    let path = c.r[1] + SCRATCH_AT;
    let text = format!("/ObjectData/{name}.arc\0");
    for (i, byte) in text.bytes().enumerate() {
        c.mem.w8(path + i as u32, byte);
    }
    let found = call(c, fn_805d1370, &[path]) as i32 != -1;
    c.r[1] = sp;
    c.lr = link;
    found
}

/// Ice Mario's archives: a scene that asks for Ice without them cannot load.
fn ice_ready(c: &mut Cpu) -> bool {
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| ["IceMario", "IceLuigi", "IceMarioHandL", "IceMarioHandR", "IceStep"].iter().all(|name| has_object(c, name)))
}

fn is_form_available(c: &mut Cpu, form: &Form) -> bool {
    if form.mode == MODE_ICE && !ice_ready(c) {
        return false;
    }
    let holder = HOLDER.load(Ordering::Relaxed);
    form.resource == 0 || (holder != 0 && c.mem.r8(holder + form.resource) != 0)
}

#[unsafe(no_mangle)]
pub fn hle_mario_holder_made(c: &mut Cpu) {
    let link = c.lr;
    crate::character_icons::scene_begins(c.mem);
    orig_fn_803eded0(c);
    let holder = c.r[3];
    HOLDER.store(holder, Ordering::Relaxed);
    READY_AT.store(0, Ordering::Relaxed);
    SWITCHING.store(false, Ordering::Relaxed);
    HELD_FORM.store(0, Ordering::Relaxed);
    FORM_NEXT.store(MODE_NORMAL, Ordering::Relaxed);
    HAS_FORMS.store(wanted(), Ordering::Relaxed);
    if wanted() {
        ask_for_resources(c, holder);
    }
    crate::yoshi::scene_made(c, holder);
    c.r[3] = holder;
    c.lr = link;
}

fn ask_for_resources(c: &mut Cpu, holder: u32) {
    for form in FORMS.iter().filter(|form| form.resource != 0) {
        if form.mode != MODE_ICE || ice_ready(c) {
            c.mem.w8(holder + form.resource, 1);
        }
    }
    if ice_ready(c) && has_object(c, "MarioFreezeIce") {
        c.mem.w8(holder + HOLDER_FREEZE_ICE, 1);
    }
}

#[unsafe(no_mangle)]
pub fn hle_boulder_made(c: &mut Cpu) {
    let (rock, link) = (c.r[3], c.lr);
    orig_fn_8043c5f0(c);
    ROCK.store(rock, Ordering::Relaxed);
    c.r[3] = rock;
    c.lr = link;
}

#[unsafe(no_mangle)]
pub fn hle_mario_set_up(c: &mut Cpu) {
    let entry = c.r[4];
    if Mem::is_ram(entry, 8) {
        PLACEMENT.store(u64::from(c.mem.r32(entry)) << 32 | u64::from(c.mem.r32(entry + 4)), Ordering::Relaxed);
    }
    orig_fn_803b7820(c);
}

#[unsafe(no_mangle)]
pub fn hle_mario_placed(c: &mut Cpu) {
    let (mario, link) = (c.r[3], c.lr);
    if wanted() {
        add_boulder_and_clouds(c);
    }
    c.r[3] = mario;
    c.lr = link;
    orig_fn_803b7bb0(c);
}

fn has_rock_name(c: &Cpu) -> bool {
    Mem::is_ram(ROLLING_ROCK_NAME, ROLLING_ROCK_NAME_BYTES.len() as u32)
        && ROLLING_ROCK_NAME_BYTES.iter().enumerate().all(|(i, byte)| c.mem.r8(ROLLING_ROCK_NAME + i as u32) == *byte)
}

/// A stage with no Rock Mushroom gets a boulder of its own, left hidden until Mario turns into Rock, and every stage gets the group of
/// cloud platforms: made after the stage has loaded they would never join its update lists.
fn add_boulder_and_clouds(c: &mut Cpu) {
    let sp = c.r[1];
    c.r[1] -= SCRATCH;
    let scratch = c.r[1] + SCRATCH_AT;
    let placement = PLACEMENT.load(Ordering::Relaxed);
    let rock = if ROCK.load(Ordering::Relaxed) == 0 && placement != 0 && has_rock_name(c) { call(c, fn_80501850, &[ROLLING_ROCK_SIZE]) } else { 0 };
    call(c, fn_80058310, &[0]);
    call(c, fn_8030b1f0, &[]);
    call(c, fn_80058350, &[]);
    if rock != 0 {
        c.mem.w32(scratch, (placement >> 32) as u32);
        c.mem.w32(scratch + 4, placement as u32);
        call(c, fn_80058310, &[0]);
        call(c, orig_fn_8043c5f0, &[rock, ROLLING_ROCK_NAME]);
        ROCK.store(rock, Ordering::Relaxed);
        call(c, fn_8043c690, &[rock, scratch]);
        call(c, fn_80058350, &[]);
    }
    c.r[1] = sp;
}

/// The forms start no music of their own: the Flying form's stage music was never undone.
#[unsafe(no_mangle)]
pub fn hle_sub_music_start(c: &mut Cpu) {
    if !SWITCHING.load(Ordering::Relaxed) {
        orig_fn_8001b5f0(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_stage_music_start(c: &mut Cpu) {
    if !SWITCHING.load(Ordering::Relaxed) {
        orig_fn_8001ac70(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_fire_music_start(c: &mut Cpu) {
    if !SWITCHING.load(Ordering::Relaxed) {
        orig_fn_8001c210(c);
    }
}

/// The game counts a timed power-up down and makes Mario normal at 0; the switcher's form keeps its time up.
#[unsafe(no_mangle)]
pub fn hle_power_up_timer(c: &mut Cpu) {
    let held = HELD_FORM.load(Ordering::Relaxed);
    let mario = c.r[3];
    if held != 0 && Mem::is_ram(mario + MARIO_PLAYER_MODE, 2) && Mem::is_ram(mario + MARIO_POWER_TIMER, 2) {
        if c.mem.r16(mario + MARIO_PLAYER_MODE) != held {
            HELD_FORM.store(0, Ordering::Relaxed);
        } else {
            let left = c.mem.r16(mario + MARIO_POWER_TIMER);
            if left != 0 && left < 0xFFFF {
                c.mem.w16(mario + MARIO_POWER_TIMER, left + 1);
            }
        }
    }
    orig_fn_803cbc50(c);
}

/// Once a frame, before the game's own control of Mario.
pub fn control(c: &mut Cpu, mario: u32) {
    let working = wanted();
    let busy_with_form = WANT_ROCK.load(Ordering::Relaxed) || WANT_CLOUDS.load(Ordering::Relaxed) || HELD_FORM.load(Ordering::Relaxed) != 0;
    if !working && !busy_with_form {
        sb4_render::power_up_bar::offer(0, 0);
        return;
    }
    if !Mem::is_ram(mario + MARIO_PLAYER_MODE, 2) {
        return;
    }
    let is_late = working && !HAS_FORMS.load(Ordering::Relaxed);
    if is_late && !TOLD.load(Ordering::Relaxed) {
        sb4_render::coop_panel::notice("Power-up switcher: ready from the next stage on");
    }
    TOLD.store(is_late, Ordering::Relaxed);
    let (sp, link) = (c.r[1], c.lr);
    c.r[1] -= SCRATCH;
    show_boulder(c, mario);
    give_clouds(c, mario);
    switch(c, mario, working);
    c.r[1] = sp;
    c.lr = link;
    c.r[3] = mario;
}

fn player_mode(c: &Cpu, mario: u32) -> u16 {
    c.mem.r16(mario + MARIO_PLAYER_MODE)
}

/// Rock Mario's boulder is shown, as the Rock Mushroom shows its when taken: it follows him and starts rolling when he spins. It stops
/// for good the first frame it sees him not Rock, so it is shown once he is, and again if it stopped. Moved onto him first: far from
/// the camera it would be clipped before it ever ran.
fn show_boulder(c: &mut Cpu, mario: u32) {
    if !WANT_ROCK.load(Ordering::Relaxed) {
        return;
    }
    let now = crate::warp::frame();
    if player_mode(c, mario) != MODE_ROCK {
        if now >= READY_AT.load(Ordering::Relaxed) {
            WANT_ROCK.store(false, Ordering::Relaxed);
        }
        return;
    }
    let rock = ROCK.load(Ordering::Relaxed);
    let state = if rock != 0 && Mem::is_ram(rock + ROCK_STATE, 4) { c.mem.r32(rock + ROCK_STATE) } else { 0 };
    if state != 0
        && Mem::is_ram(state + ROCK_STATE_WAITING, 1)
        && c.mem.r8(state + ROCK_STATE_WAITING) != 0
        && now >= ROCK_RETRY_AT.load(Ordering::Relaxed)
    {
        ROCK_RETRY_AT.store(now + ROCK_RETRY, Ordering::Relaxed);
        let pos = call(c, fn_8004f0f0, &[]);
        call(c, fn_80010710, &[rock, pos]);
        call(c, fn_8043c800, &[rock]);
    }
}

/// Cloud Mario's three clouds are given the frame after he changes, as the Cloud Flower gives them: only once he is Cloud do they come.
fn give_clouds(c: &mut Cpu, mario: u32) {
    if !WANT_CLOUDS.load(Ordering::Relaxed) {
        return;
    }
    if player_mode(c, mario) != MODE_CLOUD && !powers::is_cloud() {
        if crate::warp::frame() >= READY_AT.load(Ordering::Relaxed) {
            WANT_CLOUDS.store(false, Ordering::Relaxed);
        }
        return;
    }
    WANT_CLOUDS.store(false, Ordering::Relaxed);
    call(c, fn_8030b200, &[]);
}

/// 2 goes a form forward and 1 a form back through `FORMS`, or the bar picks one. Yoshi has another use for 2: 1 takes him forward.
/// The game is asked first whether Mario may change now.
fn switch(c: &mut Cpu, mario: u32, working: bool) {
    let buttons = crate::remote::buttons();
    let pressed = buttons & !LAST_BUTTONS.swap(buttons, Ordering::Relaxed);
    // Yoshi has Mario on his back all the time.
    let mode = powers::form(c.mem, mario).unwrap_or_else(|| player_mode(c, mario));
    let usable = working && mode != MODE_YOSHI && !is_out_of_play();
    let mut available = [false; FORMS.len()];
    let mut modes = 0u32;
    if usable {
        for (i, form) in FORMS.iter().enumerate() {
            available[i] = is_form_available(c, form);
            if available[i] {
                modes |= 1 << form.mode;
            }
        }
    }
    sb4_render::power_up_bar::offer(modes, if usable { mode } else { 0 });
    if !usable {
        return;
    }
    let pick = sb4_render::power_up_bar::take_pick().or_else(|| form_next(c, mario)).filter(|pick| *pick != mode);
    let forward = if crate::yoshi::is_played() { button::ONE } else { button::TWO };
    let step = pressed & if crate::yoshi::is_played() { button::ONE } else { button::ONE | button::TWO };
    let picked = pick.and_then(|pick| FORMS.iter().enumerate().position(|(i, form)| form.mode == pick && available[i]));
    let stepped = step != 0 && step != (button::ONE | button::TWO);
    if (!stepped && picked.is_none()) || crate::warp::frame() < READY_AT.load(Ordering::Relaxed) {
        return;
    }
    let at = FORMS.iter().position(|form| form.mode == mode);
    // A form the switcher does not have goes back to normal first.
    let to = picked.unwrap_or_else(|| at.map_or(0, |at| next_form(&available, at, step == forward)));
    change_to(c, mario, mode, to);
}

pub fn form_awaited() -> Option<u16> {
    Some(FORM_NEXT.load(Ordering::Relaxed)).filter(|&form| form != MODE_NORMAL)
}

fn form_next(c: &Cpu, mario: u32) -> Option<u16> {
    let next = FORM_NEXT.load(Ordering::Relaxed);
    (next != MODE_NORMAL && powers::form(c.mem, mario).is_some() && crate::warp::frame() >= READY_AT.load(Ordering::Relaxed)).then_some(next)
}

/// The next form that is there, forward or back from `at`.
fn next_form(available: &[bool], at: usize, forward: bool) -> usize {
    let n = available.len();
    let mut to = at;
    loop {
        to = (to + if forward { 1 } else { n - 1 }) % n;
        if available[to] || to == at {
            return to;
        }
    }
}

fn is_player_busy(c: &mut Cpu) -> bool {
    [fn_8004ff40, fn_8004f040, fn_80020b80, fn_800211e0, fn_80021190].into_iter().fold(false, |busy, check| (call(c, check, &[]) & 0xFF != 0) || busy)
}

fn change_to(c: &mut Cpu, mario: u32, from: u16, to: usize) {
    let now = crate::warp::frame();
    if is_player_busy(c) {
        READY_AT.store(now + BUSY_WAIT, Ordering::Relaxed);
        return;
    }
    let is_yoshi = powers::form(c.mem, mario).is_some();
    let is_his = powers::HIS.contains(&FORMS[to].mode);
    let waits = is_his && crate::yoshi::is_played() && !is_yoshi;
    FORM_NEXT.store(if waits { FORMS[to].mode } else { MODE_NORMAL }, Ordering::Relaxed);
    let mode = if waits { MODE_NORMAL } else { FORMS[to].mode };
    READY_AT.store(now + CHANGE_WAIT, Ordering::Relaxed);
    SWITCHING.store(true, Ordering::Relaxed);
    // Leaving Cloud clears the stage's cloud platforms, so their group must be there, in the main zone as its placement would make it.
    if from == MODE_CLOUD || mode == MODE_CLOUD {
        make_cloud_group(c);
    }
    if is_yoshi && mode == MODE_NORMAL {
        powers::lose(c);
    } else {
        call(c, form_change(mode), &[0]);
    }
    if is_yoshi {
        powers::stays();
    }
    if mode != MODE_CLOUD {
        call(c, fn_8005ae40, &[POWER_UP_SOUND, u32::MAX, u32::MAX]);
    }
    SWITCHING.store(false, Ordering::Relaxed);
    WANT_CLOUDS.store(mode == MODE_CLOUD, Ordering::Relaxed);
    WANT_ROCK.store(mode == MODE_ROCK, Ordering::Relaxed);
    ROCK_RETRY_AT.store(now + ROCK_GIVE_UP, Ordering::Relaxed);
    HELD_FORM.store(mode, Ordering::Relaxed);
    c.r[3] = mario;
}

fn make_cloud_group(c: &mut Cpu) {
    call(c, fn_80058310, &[0]);
    call(c, fn_8030b1f0, &[]);
    call(c, fn_80058350, &[]);
}

/// Makes sure of the stage's cloud platforms, if it has what they are made of.
pub fn has_cloud_group(c: &mut Cpu) -> bool {
    let holder = HOLDER.load(Ordering::Relaxed);
    let cloud = FORMS.iter().find(|form| form.mode == MODE_CLOUD);
    let ready = holder != 0 && cloud.is_some_and(|cloud| c.mem.r8(holder + cloud.resource) != 0);
    if ready {
        make_cloud_group(c);
    }
    ready
}

/// The game's own change for a form: what its item calls.
fn form_change(mode: u16) -> fn(&mut Cpu) {
    match mode {
        1 => fn_800502d0,
        2 => fn_80050280,
        MODE_ICE => fn_80050270,
        4 => fn_80050240,
        5 => fn_80050250,
        6 => fn_80050260,
        MODE_CLOUD => fn_800502a0,
        MODE_ROCK => fn_800502b0,
        MODE_FLYING => fn_800502c0,
        _ => fn_803b6dc0,
    }
}

/// Ice and Flying count as used before: the game's table of event flags may not have theirs, and reading one that is missing faults.
#[unsafe(no_mangle)]
pub fn hle_first_power_up_seen(c: &mut Cpu) {
    c.r[3] = 1;
}

#[unsafe(no_mangle)]
pub fn hle_first_power_up_noted(_: &mut Cpu) {}
