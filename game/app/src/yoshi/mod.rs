//! Playing as Yoshi: Mario rides the game's own Yoshi in every stage, unseen. Yoshi comes up under him as from an egg
//! as the scene starts, and he gets back on whenever something has taken him off. What only Mario on foot can do (the
//! Spin Drill, a slide, most power-ups) he does on foot, unseen too: Yoshi is shown in his place until it is over.

mod as_mario;
pub mod colour;
mod boos;
pub mod crest;
mod gaits;
mod hits;
mod holds;
mod landing;
pub mod motions;
mod moves;
pub mod powers;
mod size;
pub mod suit;
mod sway;
pub mod voice;
mod swim;

use crate::region::span;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use sb4_code::at;
use sb4_input::button;
use sb4_runtime::{Cpu, Mem};
use sb4_settings::Character;

use crate::coop::{call, is_ram, model_of, ram_word, sound_object};
use crate::warp::frame;

unsafe extern "Rust" {
    /// `MR::isOnGroundPlayer()`.
    safe fn orig_fn_8004efa0(c: &mut Cpu);
    /// `MR::isPlayerSwimming()`, `isPlayerInRush()` (something carries him), `isPlayerDead()`, `isDemoActive()`,
    /// `isNormalTalking()` and `isSystemTalking()`.
    safe fn fn_800503e0(c: &mut Cpu);
    safe fn fn_8004ff40(c: &mut Cpu);
    safe fn fn_8004f040(c: &mut Cpu);
    safe fn fn_80020b80(c: &mut Cpu);
    safe fn fn_800211e0(c: &mut Cpu);
    safe fn fn_80021190(c: &mut Cpu);
    /// `MR::isDead(actor)`.
    safe fn fn_800342a0(c: &mut Cpu);
    /// `MR::setPosition(actor, position)`.
    safe fn fn_80031170(c: &mut Cpu);
    /// `MR::showModel(actor)` and `hideModel(actor)`.
    safe fn fn_800342c0(c: &mut Cpu);
    safe fn fn_80034350(c: &mut Cpu);
    /// `MR::invalidateHitSensors(actor)`.
    safe fn fn_80015690(c: &mut Cpu);
    /// `MarioModule::isAnimationRun(this, name)` and `stopAnimation(this, name, next)`.
    safe fn fn_803eea60(c: &mut Cpu);
    safe fn fn_803eea30(c: &mut Cpu);
    /// `MR::isPadSwing(channel)`.
    safe fn fn_8002a930(c: &mut Cpu);
    /// `ItemDrill::isTakenByPlayer(this)`.
    safe fn fn_802b7320(c: &mut Cpu);
    /// `Yoshi`: whether he waits or walks about, and can be ridden.
    safe fn fn_8040fee0(c: &mut Cpu);
    /// `Yoshi`: Mario gets on him.
    safe fn orig_fn_8040cc40(c: &mut Cpu);
    /// `YoshiHolder`: Yoshi comes out at a matrix, from an egg or, with none, from nothing.
    safe fn orig_fn_8041ba20(c: &mut Cpu);
    /// `Mario`: he gets off Yoshi.
    safe fn orig_fn_803b0ef0(c: &mut Cpu);
    /// `StarPointerOnOffController`: the pointer as it is on foot, and as it is on Yoshi, in two ways.
    safe fn orig_fn_804cd6a0(c: &mut Cpu);
    safe fn orig_fn_804cd5a0(c: &mut Cpu);
    safe fn orig_fn_804cd620(c: &mut Cpu);
    /// `StarPointerUtil`: the pointer is to be as on Yoshi, for this frame.
    safe fn fn_8005e5b0(c: &mut Cpu);
    /// `operator new(size)`.
    safe fn fn_80501850(c: &mut Cpu);
    /// `LiveActor::makeActorDead(this)`.
    safe fn fn_80237570(c: &mut Cpu);
    /// The state of the World Map in which the player flies out of the ship into a galaxy.
    safe fn orig_fn_804f53b0(c: &mut Cpu);
    /// `MR::isStageWorldMap()`.
    safe fn fn_80056a30(c: &mut Cpu);
}

/// `MarioActor`: his position, his `Mario`, his player mode, the holder whose first word is Yoshi, and his shadow's model.
const POSITION: u32 = 0x14;
const ACTOR_MARIO: u32 = 0x584;
const PLAYER_MODE: u32 = 0x6F8;
const YOSHI_HOLDER: u32 = 0xEE4;
const SHADOW: u32 = 0xF04;
/// `Yoshi`: what counts down while nobody rides him, and in it the frames left until he turns into an egg.
const ALONE: u32 = 0x110;
const ALONE_LEFT: u32 = 0x08;
const ALONE_LASTS: u32 = 600;
/// `MarioActor`: what holds the Boo he turns into.
const BOO_HOLDER: u32 = 0xE98;
const MODEL_BASE_MTX: u32 = 0x24;
/// `MarioHolder`: the scene is to load Yoshi's files.
const HOLDER_HAS_YOSHI: u32 = 0x20;
/// Frames after which B is held, not tapped.
const B_IS_HELD: u32 = 18;
/// `StarPointerOnOffController`: the mode it has set up, -1 for none.
const POINTER_MODE: u32 = 0xCC;
/// The scene of leaving the ship: the name of Mario's animation in it.
const SHIP_SCENE_ANIMATION: u32 = 0x24;
/// `HitSensor`: whose it is.
const SENSOR_HOST: u32 = 0x24;

const NORMAL: u16 = 0;
const RIDING: u16 = 10;

/// Yoshi's tongue while it waits for B.
const TONGUE_WAITS: std::ops::Range<u32> = span(0x8041_DFD0..0x8041_E120);

/// Frames free on the ground before Mario gets on, before Yoshi first comes out (a talk may start on landing), and
/// before he comes out anew because he cannot be ridden where he is.
const MOUNT_WAIT: u32 = 6;
const FIRST_WAIT: u32 = 30;
const ANEW_WAIT: u32 = 150;
/// The same after a power-up on foot: next to none.
const AFTER_FOOT: u32 = MOUNT_WAIT - 2;
/// Frames left alone after he got on.
const MOUNTED_REST: u32 = 30;
/// Frames Yoshi stays away for something Mario then does not take.
const GIVE_UP: u32 = 300;
/// Mario's animations as he lands where a stage starts, and as he stands, and how many frames Yoshi has for the first.
const ARRIVAL: u32 = at(0x806D_D6F8);
const STANDING: u32 = at(0x806D_D5D4);
const ARRIVAL_LASTS: u32 = 80;
/// A shake counts as a spin for this many frames.
const SPIN_LASTS: u64 = 12;

/// Mario has stepped off for something that takes him on foot only.
#[derive(Clone, Copy, Default)]
struct Aside {
    /// The Spin Drill it is for, or 0.
    drill: u32,
    /// It has taken him.
    taken: bool,
    /// Frames he has waited for it.
    waited: u32,
}

#[derive(Clone, Copy, Default)]
struct State {
    /// The `MarioActor` in control.
    actor: u32,
    /// Frames Mario could have been riding and was not, and frames to leave him alone.
    off: u32,
    rest: u32,
    /// B shoots Star Bits, not the tongue.
    shoots: bool,
    /// Frames B has been held.
    b_held: u32,
    pointer: u32,
    buttons: u32,
    /// When the remote was last shaken.
    shaken: Option<u64>,
    aside: Option<Aside>,
    /// He is to step off for this in the next frame.
    step_off: Option<Aside>,
    /// Mario has a power-up on foot.
    on_foot: bool,
    /// Mario is off Yoshi, who is seen in his place and whom nothing touches.
    stands_in: bool,
    /// Mario's shadow is hidden.
    shadow_hidden: bool,
    /// Mario has been on Yoshi in this scene.
    has_ridden: bool,
    /// Frames since he landed where the stage starts.
    arriving: u32,
}

static PLAYED: AtomicBool = AtomicBool::new(false);
/// Mario is being put on Yoshi, which is not to be heard.
static GETS_ON: AtomicBool = AtomicBool::new(false);
static IS_SHIP: AtomicBool = AtomicBool::new(false);
/// The last frame of the player leaving the ship.
static LEAVES_AT: AtomicU64 = AtomicU64::new(0);
static STATE: Mutex<State> = Mutex::new(State {
    actor: 0,
    off: 0,
    rest: 0,
    shoots: false,
    b_held: 0,
    pointer: 0,
    buttons: 0,
    shaken: None,
    aside: None,
    step_off: None,
    on_foot: false,
    stands_in: false,
    shadow_hidden: false,
    has_ridden: false,
    arriving: 0,
});
/// Room for a vector that the game is given to keep.
static UP: AtomicU32 = AtomicU32::new(0);

fn state() -> State {
    *STATE.lock().unwrap()
}

fn change(f: impl FnOnce(&mut State)) {
    f(&mut STATE.lock().unwrap());
}

/// Whether the player is Yoshi in this scene.
pub fn is_played() -> bool {
    PLAYED.load(Ordering::Relaxed)
}

/// On the World Map the player comes out of the ship to fly into a galaxy.
#[unsafe(no_mangle)]
pub fn hle_yoshi_leaves_ship(c: &mut Cpu) {
    let scene = c.r[3];
    orig_fn_804f53b0(c);
    if is_ship() && !is_played() {
        motions::leaves(c.mem, c.mem.r32(scene + SHIP_SCENE_ANIMATION));
        PLAYED.store(true, Ordering::Relaxed);
    }
    LEAVES_AT.store(frame(), Ordering::Relaxed);
}

/// Out of the ship for as long as that scene lasts: the player may come back to the map from the choice of the star.
fn leave_ship(c: &mut Cpu, actor: u32, yoshi: u32) {
    if frame() <= LEAVES_AT.load(Ordering::Relaxed) + 1 {
        stand_in(c, actor, yoshi);
        return motions::leave(c, yoshi);
    }
    motions::forget();
    call(c, fn_80237570, &[yoshi]);
    change(|state| state.stands_in = false);
    PLAYED.store(false, Ordering::Relaxed);
}

/// Whether Yoshi was chosen, but the player is the ship here.
pub fn is_ship() -> bool {
    IS_SHIP.load(Ordering::Relaxed)
}

/// A scene's `MarioHolder` is made: it is asked for Yoshi, as an egg in the stage asks.
pub fn scene_made(c: &mut Cpu, holder: u32) {
    // On the World Map the player is the ship, and the camera is for that.
    let is_yoshi = crate::character::chosen() == Character::Yoshi;
    let played = is_yoshi && !is_true(c, fn_80056a30, &[]);
    PLAYED.store(played, Ordering::Relaxed);
    IS_SHIP.store(is_yoshi && !played, Ordering::Relaxed);
    change(|state| *state = State { shoots: state.shoots, ..State::default() });
    moves::forget();
    powers::forget();
    colour::forget();
    suit::forget();
    swim::forget();
    if is_yoshi {
        c.mem.w8(holder + HOLDER_HAS_YOSHI, 1);
        UP.store(call(c, fn_80501850, &[12]), Ordering::Relaxed);
        motions::load(c);
        gaits::load(c);
        hits::give_deaths(c.mem);
    }
}

/// The player bounces off another's head: Yoshi's ground pound would push him down again.
pub fn bounces_off(c: &mut Cpu, actor: u32) {
    if let Some(mario) = ram_word(c.mem, actor + ACTOR_MARIO).filter(|_| is_played()) {
        landing::bounces(c, mario);
    }
}

/// Whether nothing is to be heard of this Yoshi: Mario gets on him, or he flies past the title, where Mario says nothing.
pub fn is_silent(c: &mut Cpu, sounds: u32) -> bool {
    is_played() && yoshi_of(c.mem, state().actor).and_then(|yoshi| sound_object(c.mem, yoshi)) == Some(sounds) && (GETS_ON.load(Ordering::Relaxed) || motions::is_at_title(c))
}

/// Whether the player is Yoshi and falls in a ground pound.
pub fn pounds() -> bool {
    is_played() && landing::is_falling()
}

fn mode(mem: Mem, actor: u32) -> u16 {
    if is_ram(actor + PLAYER_MODE, 2) { mem.r16(actor + PLAYER_MODE) } else { NORMAL }
}

/// Whether this `MarioActor` is the player's, who is Yoshi and has Mario on him.
fn is_ridden_by(mem: Mem, actor: u32) -> bool {
    is_played() && mode(mem, actor) == RIDING
}

/// The `MarioActor` on Yoshi now, while the player is Yoshi.
fn rider(mem: Mem) -> Option<u32> {
    Some(state().actor).filter(|&actor| actor != 0 && is_ridden_by(mem, actor))
}

/// The Yoshi of a `MarioActor`, out or not.
pub fn yoshi_of(mem: Mem, actor: u32) -> Option<u32> {
    ram_word(mem, ram_word(mem, actor + YOSHI_HOLDER)?)
}

/// Whether Yoshi is seen and Mario is not: he is on his back, or Yoshi stands in for him.
pub fn hides(mem: Mem, actor: u32) -> bool {
    is_ridden_by(mem, actor) || stands_in() && state().actor == actor
}

/// Whether Yoshi is seen in the place of the Mario of this game, who is off him.
pub fn stands_in() -> bool {
    is_played() && state().stands_in
}

/// Whether he has a suit of Mario's on.
fn in_suit(mem: Mem) -> bool {
    stands_in() && ![NORMAL, RIDING].contains(&mode(mem, state().actor))
}

/// Whether Mario has a power-up for himself alone, from the moment he takes it.
fn is_on_foot() -> bool {
    is_played() && state().on_foot
}

/// Whether he is a Boo.
fn is_boo(mem: Mem) -> bool {
    stands_in() && mode(mem, state().actor) == suit::BOO
}

/// Whether he has a Spin Drill over his head.
fn holds_drill() -> bool {
    is_played() && state().aside.is_some_and(|aside| aside.drill != 0 && aside.taken)
}

/// The `MarioActor` whom Yoshi stands in for.
pub fn stood_in_player() -> Option<u32> {
    stands_in().then(|| state().actor)
}

/// The Boo that Mario is as one.
fn marios_boo(mem: Mem, actor: u32) -> Option<u32> {
    model_of(mem, ram_word(mem, ram_word(mem, actor + BOO_HOLDER)?)?)
}

/// The Yoshi who is played, if he is seen.
fn played(mem: Mem) -> Option<u32> {
    let actor = Some(state().actor).filter(|&actor| is_played() && is_ram(actor + PLAYER_MODE, 2))?;
    yoshi_of(mem, actor).filter(|_| hides(mem, actor))
}

/// The `MarioActor` this Yoshi stands in for.
fn stood_in_for(mem: Mem, yoshi: u32) -> Option<u32> {
    let state = state();
    Some(state.actor).filter(|&actor| state.stands_in && mode(mem, actor) != RIDING && yoshi_of(mem, actor) == Some(yoshi))
}

/// The remote was shaken a moment ago.
fn has_spun() -> bool {
    state().shaken.is_some_and(|at| frame() <= at + SPIN_LASTS)
}

/// Where a call that begins now can be given something to read: under this stack frame, over the call's own.
fn given(c: &Cpu) -> u32 {
    c.r[1] - 96
}

fn give_vector(c: &Cpu, v: [f32; 3]) -> u32 {
    let at = given(c);
    (0..3).for_each(|i| c.mem.wf32(at + 4 * i as u32, v[i]));
    at
}

fn is_true(c: &mut Cpu, f: fn(&mut Cpu), args: &[u32]) -> bool {
    call(c, f, args) & 0xFF != 0
}

/// Each frame, before the game's own control of Mario.
pub fn control(c: &mut Cpu, actor: u32) {
    if !is_played() || !is_ram(actor + PLAYER_MODE, 2) {
        return;
    }
    let shaken = is_true(c, fn_8002a930, &[0]);
    change(|state| {
        state.actor = actor;
        if shaken {
            state.shaken = Some(frame());
        }
    });
    let Some(yoshi) = yoshi_of(c.mem, actor) else { return };
    if is_ship() {
        return leave_ship(c, actor, yoshi);
    }
    let buttons = crate::remote::buttons();
    let pressed = buttons & !state().buttons;
    change(|state| state.buttons = buttons);
    if pressed & button::TWO != 0 && (mode(c.mem, actor) == RIDING || in_suit(c.mem)) {
        swap_b(c.mem);
    }
    hold_b(c.mem, buttons & button::B != 0);
    voice::control(c, yoshi);
    cast_one_shadow(c, actor);
    moves::control(c, actor, yoshi, pressed, shaken);
    suit::see_through(c.mem, actor, yoshi);
    gaits::control(c, actor, yoshi);
    motions::mix_throw(c, yoshi, moves::speed(c.mem, actor));
    as_mario::lean(c, actor, yoshi);
    if in_suit(c.mem) {
        // The tongue asks for its pointer only while it waits, and in a suit the one below is Mario's.
        call(c, fn_8005e5b0, &[actor]);
    }
    powers::control(c, actor);
    if step_aside(c, actor, yoshi) || stay_on_foot(c, actor, yoshi) {
        return;
    }
    if mode(c.mem, actor) != RIDING && state().has_ridden {
        stand_in(c, actor, yoshi);
    }
    match mode(c.mem, actor) {
        RIDING => {
            change(|state| (state.off, state.stands_in) = (0, false));
            end_arrival(c, actor);
        }
        _ if state().rest > 0 => change(|state| state.rest -= 1),
        NORMAL => get_on(c, actor, yoshi),
        _ => change(|state| state.off = 0),
    }
}

/// The game takes no input while Mario lands where the stage starts, and on Yoshi that may never end by itself.
fn end_arrival(c: &mut Cpu, actor: u32) {
    let mario = c.mem.r32(actor + ACTOR_MARIO);
    let arriving = if is_true(c, fn_803eea60, &[mario, ARRIVAL]) { state().arriving + 1 } else { 0 };
    change(|state| state.arriving = arriving);
    if arriving > ARRIVAL_LASTS {
        call(c, fn_803eea30, &[mario, ARRIVAL, STANDING]);
    }
}

/// Yoshi has a shadow; unseen, Mario has none.
fn cast_one_shadow(c: &mut Cpu, actor: u32) {
    let hide = hides(c.mem, actor);
    let Some(shadow) = ram_word(c.mem, actor + SHADOW).filter(|_| hide != state().shadow_hidden) else { return };
    call(c, if hide { fn_80034350 } else { fn_800342c0 }, &[shadow]);
    change(|state| state.shadow_hidden = hide);
}

/// Mario gets on Yoshi as soon as he can: where Yoshi is, who is brought to him, or on a new one.
fn get_on(c: &mut Cpu, actor: u32, yoshi: u32) {
    // From the first frame, so that it is Yoshi who arrives.
    if !state().has_ridden && !is_true(c, fn_8004f040, &[]) {
        // A scene waits for the ends of Mario's own animations, which he does not play on Yoshi.
        if is_true(c, fn_80020b80, &[]) {
            stand_in(c, actor, yoshi);
            let seen = state().stands_in;
            change(|state| state.has_ridden = seen);
        } else if come_out(c, actor) {
            mount(c, yoshi);
        } else {
            return;
        }
        motions::start(c, yoshi, motions::FLIGHT);
        return;
    }
    let busy = [fn_800503e0, fn_8004ff40, fn_8004f040, fn_80020b80, fn_800211e0, fn_80021190];
    let free = is_true(c, orig_fn_8004efa0, &[]) && !busy.into_iter().any(|is_busy| is_true(c, is_busy, &[]));
    let off = if free { state().off + 1 } else { 0 };
    change(|state| state.off = off);
    if !free {
        return;
    }
    let is_out = !is_true(c, fn_800342a0, &[yoshi]);
    if is_out && off >= MOUNT_WAIT && is_true(c, fn_8040fee0, &[yoshi]) {
        call(c, fn_80031170, &[yoshi, actor + POSITION]);
    } else if off >= if is_out { ANEW_WAIT } else { FIRST_WAIT } {
        if !come_out(c, actor) {
            return;
        }
    } else {
        return;
    }
    // At once, so that a new Yoshi is not seen hatching.
    mount(c, yoshi);
}

fn mount(c: &mut Cpu, yoshi: u32) {
    GETS_ON.store(true, Ordering::Relaxed);
    call(c, orig_fn_8040cc40, &[yoshi]);
    GETS_ON.store(false, Ordering::Relaxed);
    change(|state| (state.off, state.rest, state.has_ridden) = (0, MOUNTED_REST, true));
}

fn come_out(c: &mut Cpu, actor: u32) -> bool {
    let mem = c.mem;
    let (Some(model), Some(holder)) = (model_of(mem, actor), ram_word(mem, actor + YOSHI_HOLDER)) else { return false };
    let at = given(c);
    (0..12).for_each(|i| mem.w32(at + 4 * i, mem.r32(model + MODEL_BASE_MTX + 4 * i)));
    (0..3).for_each(|i| mem.w32(at + 0x0C + 0x10 * i, mem.r32(actor + POSITION + 4 * i)));
    call(c, orig_fn_8041ba20, &[holder, at, 0]);
    true
}

/// Mario is off Yoshi for something that takes him on foot only. Whether he still is.
fn step_aside(c: &mut Cpu, actor: u32, yoshi: u32) -> bool {
    let step_off = STATE.lock().unwrap().step_off.take();
    if let Some(aside) = step_off.filter(|_| mode(c.mem, actor) == RIDING) {
        change(|state| state.aside = Some(aside));
        call(c, orig_fn_803b0ef0, &[c.mem.r32(actor + ACTOR_MARIO)]);
    }
    let Some(mut aside) = state().aside else { return false };
    if mode(c.mem, actor) == RIDING {
        change(|state| state.aside = None);
        return false;
    }
    stand_in(c, actor, yoshi);
    let has_him = if aside.drill != 0 { is_true(c, fn_802b7320, &[aside.drill]) } else { is_true(c, fn_8004ff40, &[]) };
    let on_ground = is_true(c, orig_fn_8004efa0, &[]);
    if has_him {
        (aside.taken, aside.waited) = (true, 0);
    } else if on_ground {
        aside.waited += 1;
    }
    let over = !has_him && on_ground && (aside.taken || aside.waited > GIVE_UP);
    change(|state| {
        state.aside = (!over).then_some(aside);
        (state.off, state.rest) = (if over { AFTER_FOOT } else { 0 }, 0);
    });
    !over
}

/// Mario has a power-up that is for him alone. Whether he still has.
fn stay_on_foot(c: &mut Cpu, actor: u32, yoshi: u32) -> bool {
    if !state().on_foot {
        return false;
    }
    match mode(c.mem, actor) {
        RIDING => change(|state| state.on_foot = false),
        NORMAL => change(|state| (state.on_foot, state.off, state.rest) = (false, AFTER_FOOT, 0)),
        mode => {
            stand_in(c, actor, yoshi);
            change(|state| state.off = 0);
            if mode == suit::BOO {
                motions::drift(c, yoshi, moves::speed(c.mem, actor), suit::has_vanished(c.mem, actor));
            }
            return true;
        }
    }
    false
}

/// Yoshi's own control lets things touch him again, so this is done each frame.
fn stand_in(c: &mut Cpu, actor: u32, yoshi: u32) {
    if is_true(c, fn_800342a0, &[yoshi]) && (!is_ship() && is_true(c, fn_8004f040, &[]) || !come_out(c, actor)) {
        return;
    }
    call(c, fn_80015690, &[yoshi]);
    call(c, fn_80031170, &[yoshi, actor + POSITION]);
    if let Some(alone) = ram_word(c.mem, yoshi + ALONE) {
        c.mem.w32(alone + ALONE_LEFT, ALONE_LASTS);
    }
    change(|state| state.stands_in = true);
}

/// B held for a moment goes from the tongue to Star Bits, or back.
fn hold_b(mem: Mem, held: bool) {
    change(|state| state.b_held = if held { state.b_held + 1 } else { 0 });
    if state().b_held == B_IS_HELD {
        swap_b(mem);
    }
}

fn swap_b(mem: Mem) {
    change(|state| state.shoots = !state.shoots);
    // It is set up again only when its mode changes.
    if let Some(pointer) = Some(state().pointer).filter(|&pointer| is_ram(pointer + POINTER_MODE, 4)) {
        mem.w32(pointer + POINTER_MODE, u32::MAX);
    }
}

/// The game's `StarPointerOnOffController`, seen each frame.
pub fn pointer_is(controller: u32) {
    if is_played() {
        change(|state| state.pointer = controller);
    }
}

fn shoots() -> bool {
    is_played() && state().shoots
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_pointer(c: &mut Cpu) {
    if shoots() { orig_fn_804cd6a0(c) } else { orig_fn_804cd5a0(c) }
}

/// In a suit the game has him on foot. It asks for no other pointer while he swallows.
#[unsafe(no_mangle)]
pub fn hle_yoshi_pointer_on_foot(c: &mut Cpu) {
    if in_suit(c.mem) && !shoots() { orig_fn_804cd5a0(c) } else { orig_fn_804cd6a0(c) }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_pointer_locked(c: &mut Cpu) {
    if shoots() { orig_fn_804cd6a0(c) } else { orig_fn_804cd620(c) }
}

/// Whether the one who asks about B, and is answered at `caller`, is to be told that it is not pressed: the tongue,
/// while B shoots Star Bits.
pub fn keeps_b_from(caller: u32) -> bool {
    TONGUE_WAITS.contains(&caller) && shoots()
}
