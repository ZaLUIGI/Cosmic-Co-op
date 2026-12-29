//! What Yoshi wears with a power-up: a model of its own on his skeleton (`tools/yoshi_suit.py`), which has the pieces of
//! every form. Those of the form he has are shown, and its joints are set from his after J3D has posed him.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_coop::archives::YOSHI_SUIT;
use sb4_runtime::{Cpu, Mem};

use super::sway::Sway;
use super::{ACTOR_MARIO, NORMAL, RIDING, mode, powers};
use crate::coop::figure_models::yoshi_hands;
use crate::coop::matrix::{self, Mtx};
use crate::coop::{MODEL_DATA, call, first_existing, is_ram, joints_of, model_of, poses, ram_word, read_string, write_string};
use crate::costume::{self, clear_ice, registers};

unsafe extern "Rust" {
    /// `operator new(size)`, from the current heap.
    safe fn fn_80501850(c: &mut Cpu);
    /// `MR::createPartsModelNpc(host, name, archive, matrix)`.
    safe fn fn_80036790(c: &mut Cpu);
}

const MODEL_BASE_MTX: u32 = 0x24;
const MTX_SIZE: u32 = 0x30;
/// `LiveActor`: whether it is hidden (u8).
const ACTOR_HIDDEN: u32 = 0x74;
const ACTOR_DEAD: u32 = 0x70;
/// What the suit's maker keeps pointers to, and room to write a path.
const BLOCK_NAME: u32 = 0x00;
const BLOCK_FILE: u32 = 0x10;
const BLOCK_PATH: u32 = 0x20;
const BLOCK_SIZE: u32 = 0x60;

pub const ICE: u16 = 3;
pub const BEE: u16 = 4;
const SPRING: u16 = 5;
pub const BOO: u16 = 6;
pub const FLYING: u16 = 7;
pub const ROCK: u16 = 13;

/// The materials of each form's pieces.
const PIECES: [(u16, &[&str]); 8] = [
    (powers::FIRE, &["FireOuter_v", "FireInner_v"]),
    (ICE, &["IceSpike_v", "IceSnow_v"]),
    (BEE, &["BeeBrown_v", "BeeGold_v", "BeeFur_v", "BeeWing_v"]),
    (SPRING, &["SpringCoil_v", "SpringRing_v"]),
    (BOO, &["BooBody_v", "BooCheek_v"]),
    (FLYING, &["FlyingStar_v"]),
    (12, &["CloudPuff_v"]),
    (ROCK, &["RockSpike_v", "BoulderBall_v", "BoulderSpike_v"]),
];

/// Yoshi's joints: his hip, with his legs and his tail after it, and what the suit's wings hang from.
const HIP: usize = 4;
const BELOW_HIP: std::ops::Range<usize> = 5..13;
const SPINE: usize = 15;
/// The joint on the ground, which the lower end of the coil stands on.
const GROUND: usize = 2;
/// The suit's joints for its wings, which move nothing of his, and where they are on his back.
const WINGS: [(usize, [f32; 3]); 2] = [(13, [12.0, -30.0, 22.0]), (28, [12.0, -30.0, -22.0])];
/// How far the wings beat, and how far they turn in a frame, at rest and in the air.
const BEATS: [(f32, f32); 2] = [(0.18, 0.25), (0.65, 1.3)];

/// The suit's joint for the boulder, Yoshi's for his head, and where that is in the boulder: his face looks out of it.
const BOULDER: usize = WINGS[0].0;
const HEAD: std::ops::Range<usize> = 24..29;
const HEAD_IN_BOULDER: Mtx = [0.0, 0.0, 1.6, 0.0, 0.0, -1.6, 0.0, -36.5, 1.6, 0.0, 0.0, 46.0];

/// The joints of Mario's hands, which the lights of a flight are on, and Yoshi's for the same.
pub const YOSHI_HANDS: [usize; 2] = [18, 22];
const HANDS: [(&str, usize); 4] = [("HandL", YOSHI_HANDS[0]), ("HandL0", YOSHI_HANDS[0]), ("HandR", YOSHI_HANDS[1]), ("HandR0", YOSHI_HANDS[1])];

/// How far off the ground a form that has no legs holds him.
const HELD_UP: [(u16, f32); 2] = [(SPRING, 22.0), (BOO, 26.0)];
/// `MarioActor`: its end. `NameObj`: its name; and that of Mario's own bee wings.
const PLAYER_END: u32 = 0x1100;
const OBJECT_NAME: u32 = 0x04;
const MARIOS_WINGS: &str = "B-WING";
/// `Mario`: the frames for which a Boo is not there for gratings (u16).
const VANISHED: u32 = 0x414;
/// `Yoshi`: his tongue, an actor of its own.
const TONGUE: u32 = 0xF4;

struct Suit {
    player: u32,
    model: u32,
    /// Yoshi's joints as he was last posed, relative to his base matrix.
    joints: Vec<Mtx>,
    form: u16,
    /// The shapes of the other forms' pieces.
    hidden: Vec<u32>,
    marios_wings: Option<u32>,
    /// Where the game's boulder is, in whose place the suit's is seen.
    boulder: Option<Mtx>,
    sway: Sway,
}

static SUIT: Mutex<Option<Suit>> = Mutex::new(None);
static MADE: AtomicBool = AtomicBool::new(false);

pub fn forget() {
    MADE.store(false, Ordering::Release);
    *SUIT.lock().unwrap() = None;
}

/// Made with Mario's own models: none can be made later in a stage.
pub fn make(c: &mut Cpu, player: u32) {
    forget();
    let Some(his) = model_of(c.mem, player).filter(|_| super::is_played()) else { return };
    let block = call(c, fn_80501850, &[BLOCK_SIZE]);
    if block == 0 || first_existing(c, block + BLOCK_PATH, &[YOSHI_SUIT.to_string()]).is_none() {
        return;
    }
    write_string(c.mem, block + BLOCK_NAME, YOSHI_SUIT);
    write_string(c.mem, block + BLOCK_FILE, YOSHI_SUIT);
    let actor = call(c, fn_80036790, &[player, block + BLOCK_NAME, block + BLOCK_FILE, his + MODEL_BASE_MTX]);
    let Some(model) = model_of(c.mem, actor) else { return };
    costume::prepare(c, actor);
    *SUIT.lock().unwrap() = Some(Suit { player, model, joints: Vec::new(), form: NORMAL, hidden: Vec::new(), marios_wings: None, boulder: None, sway: Sway::default() });
    MADE.store(true, Ordering::Release);
}

/// The form Yoshi is seen in: near the end of a power his own look comes through.
pub fn form(mem: Mem) -> u16 {
    let player = super::state().actor;
    if player == 0 || !super::hides(mem, player) {
        return NORMAL;
    }
    match mode(mem, player) {
        RIDING if powers::has_power() => powers::seen().unwrap_or(NORMAL),
        // He is himself for a moment between a suit and a power of his own.
        RIDING | NORMAL => powers::awaited().unwrap_or(NORMAL),
        mode => mode,
    }
}

pub fn has_vanished(mem: Mem, player: u32) -> bool {
    ram_word(mem, player + ACTOR_MARIO).is_some_and(|mario| mem.r16(mario + VANISHED) > 0)
}

/// A Boo's shake lets him through gratings for a while, in which he is seen through.
pub fn see_through(mem: Mem, player: u32, yoshi: u32) {
    let vanished = super::is_boo(mem) && has_vanished(mem, player);
    let suit = SUIT.lock().unwrap().as_ref().map(|suit| suit.model);
    let pieces = [yoshi].into_iter().chain(ram_word(mem, yoshi + TONGUE)).chain(yoshi_hands(mem, yoshi));
    for model in pieces.filter_map(|piece| model_of(mem, piece)).chain(suit) {
        clear_ice::set(mem, model, vanished.then_some(clear_ice::Clear::Ghost));
    }
}

/// The suit's model and the form it shows, for the other players.
pub fn sent(mem: Mem) -> Option<(u32, u16)> {
    let form = form(mem);
    let suit = SUIT.lock().unwrap();
    suit.as_ref().filter(|_| form != NORMAL).map(|suit| (suit.model, form))
}

/// J3D has posed `model`. Yoshi's joints are kept for the suit, his legs go where a form has none, and so do the
/// models of Mario's own suits. The model that has other joints now than it was posed with.
pub fn posed(mem: Mem, model: u32) -> Option<u32> {
    if !MADE.load(Ordering::Acquire) {
        return None;
    }
    let mut suit = SUIT.lock().unwrap();
    let suit = suit.as_mut()?;
    let yoshi = super::yoshi_of(mem, suit.player)?;
    let yoshis = model_of(mem, yoshi);
    if yoshis == Some(model) {
        let form = form(mem);
        super::crest::fit(mem, model, form);
        suit.boulder = suit.boulder.filter(|_| form == ROCK && is_seen(mem, crate::power_ups::boulder()));
        if let Some(at) = suit.boulder {
            look_out(mem, model, &at);
            suit.keep_joints(mem, model);
        } else if let Some(&(_, height)) = HELD_UP.iter().find(|(of, _)| *of == form) {
            let base = matrix::read(mem, model + MODEL_BASE_MTX);
            suit.sway.step(registers::frame(), &base);
            let sway = if form == SPRING { suit.sway } else { Sway::default() };
            carry(mem, model, &base, &sway.matrix(height));
            suit.keep_joints(mem, model);
            fold_away(mem, model, form);
        } else {
            suit.keep_joints(mem, model);
        }
        // The suit is posed before him, so where he was a frame ago.
        if form != NORMAL {
            suit.place(mem, Suit::base(mem, yoshi, model));
            return Some(suit.model);
        }
    } else if suit.model == model {
        let form = form(mem);
        if suit.dress(mem, form) {
            // The game may stand still from now on, for a text about the form.
            super::colour::follow(mem);
        }
        let base = yoshis.filter(|_| form != NORMAL).and_then(|model| Suit::base(mem, yoshi, model));
        suit.place(mem, base);
    } else if suit.form == FLYING && model_of(mem, suit.player) == Some(model) {
        let base = yoshis.and_then(|model| Suit::base(mem, yoshi, model))?;
        lend_hands(mem, model, &base, &suit.joints);
    } else if super::stands_in() {
        let is_boulder = crate::power_ups::boulder().and_then(|actor| model_of(mem, actor)) == Some(model);
        let is_marios = is_boulder || suit.marios_wings == Some(model) || super::marios_boo(mem, suit.player) == Some(model);
        let (at, count) = joints_of(mem, model).filter(|_| is_marios)?;
        if is_boulder {
            suit.boulder = Some(matrix::read(mem, at));
        }
        // All to one point, or what hangs between two joints would be seen; and where he is, for the glow around the Boo.
        let point = matrix::collapsed(&matrix::read(mem, at));
        (0..count as u32).for_each(|i| matrix::write(mem, at + MTX_SIZE * i, &point));
    }
    None
}

impl Suit {
    fn keep_joints(&mut self, mem: Mem, yoshis: u32) {
        let Some((at, count)) = joints_of(mem, yoshis) else { return };
        let Some(back) = matrix::inverse(&matrix::read(mem, yoshis + MODEL_BASE_MTX)) else { return };
        self.joints = (0..count).map(|i| matrix::mul(&back, &matrix::read(mem, at + MTX_SIZE * i as u32))).collect();
    }

    /// Where Yoshi is, if he is seen.
    fn base(mem: Mem, yoshi: u32, yoshis: u32) -> Option<Mtx> {
        (mem.r8(yoshi + ACTOR_HIDDEN) == 0).then(|| matrix::read(mem, yoshis + MODEL_BASE_MTX))
    }

    /// Whether the form is another than before.
    fn dress(&mut self, mem: Mem, form: u16) -> bool {
        if std::mem::replace(&mut self.form, form) == form {
            return false;
        }
        poses::unhide(mem, self.hidden.drain(..));
        if form == BEE {
            self.marios_wings = marios_wings(mem, self.player);
        }
        let pieces = PIECES.iter().find(|(of, _)| *of == form).map(|(_, pieces)| *pieces);
        if let Some((pieces, data)) = pieces.zip(ram_word(mem, self.model + MODEL_DATA)) {
            self.hidden = poses::leave_only(mem, data, pieces);
        }
        true
    }

    fn place(&self, mem: Mem, base: Option<Mtx>) {
        let Some((at, count)) = joints_of(mem, self.model) else { return };
        let is_worn = PIECES.iter().any(|(form, _)| *form == self.form) && self.joints.len() == count;
        let base = base.filter(|_| is_worn);
        for i in 0..count {
            let joint = base.map_or([0.0; 12], |base| matrix::mul(&base, &self.joints[i]));
            matrix::write(mem, at + MTX_SIZE * i as u32, &joint);
        }
        if self.form == ROCK {
            matrix::write(mem, at + MTX_SIZE * BOULDER as u32, &self.boulder.filter(|_| base.is_some()).unwrap_or([0.0; 12]));
        }
        if let Some(base) = base.filter(|_| self.form == BEE) {
            let back = matrix::mul(&base, &self.joints[SPINE]);
            let in_air = super::moves::is_in_the_air(mem, self.player);
            for (wing, root) in WINGS {
                matrix::write(mem, at + MTX_SIZE * wing as u32, &matrix::mul(&back, &beating(root, in_air)));
            }
        }
        costume::unsize(mem, self.model, count);
    }
}

/// A wing on his back, about the way up of it.
fn beating(root: [f32; 3], in_air: bool) -> Mtx {
    let (far, fast) = BEATS[usize::from(in_air)];
    let turn = far * (registers::frame() as f32 * fast).sin() * root[2].signum();
    let (sin, cos) = turn.sin_cos();
    [1.0, 0.0, 0.0, root[0], 0.0, cos, -sin, root[1], 0.0, sin, cos, root[2]]
}

fn is_seen(mem: Mem, actor: Option<u32>) -> bool {
    actor.is_some_and(|actor| mem.r8(actor + ACTOR_DEAD) == 0 && mem.r8(actor + ACTOR_HIDDEN) == 0)
}

/// Yoshi in the boulder at `at`: his head out of the front of it, and the rest of him in the middle, too small to see.
fn look_out(mem: Mem, model: u32, at: &Mtx) {
    let Some((joints, count)) = joints_of(mem, model).filter(|&(_, count)| count >= HEAD.end) else { return };
    let joint = |i: usize| joints + MTX_SIZE * i as u32;
    let Some(back) = matrix::inverse(&matrix::read(mem, joint(HEAD.start))) else { return };
    let moved = matrix::mul(&matrix::mul(at, &HEAD_IN_BOULDER), &back);
    let middle = matrix::collapsed(at);
    for i in 0..count {
        let to = if HEAD.contains(&i) { matrix::mul(&moved, &matrix::read(mem, joint(i))) } else { middle };
        matrix::write(mem, joint(i), &to);
    }
}

/// Puts Mario's hands, unseen, where Yoshi has his.
fn lend_hands(mem: Mem, marios: u32, base: &Mtx, joints: &[Mtx]) {
    let Some(((at, _), data)) = joints_of(mem, marios).zip(ram_word(mem, marios + MODEL_DATA)) else { return };
    for (name, his) in HANDS {
        if let Some((hand, his)) = poses::joint_named(mem, data, name).zip(joints.get(his)) {
            matrix::write(mem, at + MTX_SIZE * hand, &matrix::mul(base, his));
        }
    }
}

/// The model of the wings Mario has as a bee.
fn marios_wings(mem: Mem, player: u32) -> Option<u32> {
    let actors = (0..PLAYER_END / 4).filter_map(|i| ram_word(mem, player + 4 * i)).filter(|&actor| is_ram(actor, 0x100));
    let is_it = |actor: &u32| ram_word(mem, actor + OBJECT_NAME).is_some_and(|name| read_string(mem, name, 15) == MARIOS_WINGS);
    actors.into_iter().find(is_it).and_then(|wings| model_of(mem, wings))
}

/// Moves all of him by `by`, as seen from `base`, but the joint that stands on the ground.
fn carry(mem: Mem, model: u32, base: &Mtx, by: &Mtx) {
    let (Some((at, count)), Some(back)) = (joints_of(mem, model), matrix::inverse(base)) else { return };
    let moved = matrix::mul(&matrix::mul(base, by), &back);
    for joint in (GROUND + 1..count).map(|i| at + MTX_SIZE * i as u32) {
        matrix::write(mem, joint, &matrix::mul(&moved, &matrix::read(mem, joint)));
    }
}

/// Draws his legs and tail in to his hip, and that too where a spring takes its place.
fn fold_away(mem: Mem, model: u32, form: u16) {
    let Some((at, _)) = joints_of(mem, model).filter(|&(_, count)| count >= BELOW_HIP.end) else { return };
    let hip = matrix::collapsed(&matrix::read(mem, at + MTX_SIZE * HIP as u32));
    let first = if form == SPRING { HIP } else { BELOW_HIP.start };
    (first..BELOW_HIP.end).for_each(|i| matrix::write(mem, at + MTX_SIZE * i as u32, &hip));
}
