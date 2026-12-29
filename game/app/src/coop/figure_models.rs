//! What this player shows now: the models Mario is drawn with (his body or suit, face and hands, the
//! Boo alone, Yoshi and his hands) and the ride carrying him, each with the archive it is sent under.
//! Their joints go out with every state, relative to his body's base matrix.

use std::sync::Mutex;

use sb4_coop::archives::{self, MODE_BOO, MODE_YOSHI};
use sb4_coop::{Joint, MAX_JOINTS, Part, WHOLE};
use sb4_runtime::{Cpu, Mem};

use super::matrix::{self, Mtx};
use crate::costume;
use super::poses;
use super::puppet::{MODEL_DATA, MTX_SIZE, call, is_ram, joints_of, model_of, own_model_of, ram_word};

unsafe extern "Rust" {
    /// `GameDataFunction::isLuigiPlayer()`.
    safe fn fn_804d3040(c: &mut Cpu);
    /// `Tamakoro::Tamakoro(this, name)` and `GliBird::GliBird(this, name)`.
    safe fn orig_fn_804442d0(c: &mut Cpu);
    safe fn orig_fn_8042ed40(c: &mut Cpu);
}

/// `MarioActor`: the player mode (u16), the Yoshi he rides (`YoshiHolder`, whose first word is Yoshi) and the holder of the Boo he is.
const MARIO_MODE: u32 = 0x6F8;
const MARIO_YOSHI_HOLDER: u32 = 0xEE4;
const MARIO_BOO_HOLDER: u32 = 0xE98;
/// `MarioActor`: whether a ride carries him (u8), the actor that does it and, in that, the ride.
const MARIO_RIDDEN: u32 = 0xE24;
const MARIO_RUSH: u32 = 0xE14;
const RUSH_RIDE: u32 = 0x24;
/// `MarioActor`: the holders of his face and hands, and which expression or pose each shows (u8).
const MARIO_FACE: u32 = 0xF38;
const MARIO_FACE_POSE: u32 = 0xF3C;
const MARIO_HAND_L: u32 = 0xF24;
const MARIO_HAND_R: u32 = 0xF28;
const MARIO_HAND_L_POSE: u32 = 0xF35;
const MARIO_HAND_R_POSE: u32 = 0xF36;
/// `Yoshi`: his hand set, in it the models of his hands and the controllers that pose them. A controller's pose (u8) is 0xFF when his own hand joint shows instead.
const YOSHI_HANDS: u32 = 0x100;
const HANDS_LEFT: u32 = 0x08;
const HANDS_RIGHT: u32 = 0x0C;
const HANDS_LEFT_CONTROL: u32 = 0x10;
const HANDS_RIGHT_CONTROL: u32 = 0x14;
const CONTROL_POSE: u32 = 0x0D;

/// A model this player shows, and which of its joints show when it is a face or a hand.
pub struct Local {
    pub model: u32,
    pub archive: &'static str,
    pub pose: u8,
    /// Its joints in the world, when they are not to be read from it.
    pub joints: Option<Vec<Mtx>>,
}

fn local(model: u32, archive: &'static str, pose: u8) -> Local {
    Local { model, archive, pose, joints: None }
}

/// The rides placed in this stage, by actor: a Star Ball or a Fluzzard.
static RIDES: Mutex<Vec<(u32, &'static str)>> = Mutex::new(Vec::new());

pub fn forget() {
    RIDES.lock().unwrap().clear();
}

fn note_ride(actor: u32, archive: &'static str) {
    RIDES.lock().unwrap().push((actor, archive));
}

#[unsafe(no_mangle)]
pub fn hle_coop_star_ball_made(c: &mut Cpu) {
    note_ride(c.r[3], archives::STAR_BALL);
    orig_fn_804442d0(c);
}

#[unsafe(no_mangle)]
pub fn hle_coop_fluzzard_made(c: &mut Cpu) {
    note_ride(c.r[3], archives::FLUZZARD);
    orig_fn_8042ed40(c);
}

/// His player mode: his power-up, or that he rides Yoshi.
pub fn mode_of(mem: Mem, mario: u32) -> u16 {
    if is_ram(mario + MARIO_MODE, 2) { mem.r16(mario + MARIO_MODE) } else { 0 }
}

/// The models this player shows now, the body first.
pub fn local_parts(c: &mut Cpu, mario: u32) -> Vec<Local> {
    let luigi = call(c, fn_804d3040, &[]) & 0xFF != 0;
    let mem = c.mem;
    let mode = mode_of(mem, mario);
    let mut parts = Vec::new();
    match costume::sent(mem) {
        _ if crate::yoshi::hides(mem, mario) => {}
        Some((model, archive, joints)) => {
            parts.push(Local { joints: Some(joints), ..local(model, archive, WHOLE) });
            let suit = costume::borrowed(mem).zip(archives::power_body(mode, luigi));
            parts.extend(suit.map(|(model, archive)| local(model, archive, WHOLE)));
        }
        None => body_parts(mem, mario, mode, luigi, &mut parts),
    }
    if mode == MODE_YOSHI || crate::yoshi::hides(mem, mario) {
        yoshi_parts(mem, mario, &mut parts);
    }
    parts.extend(ride_part(mem, mario));
    parts
}

/// His body, or the suit that is the whole of him, or the Boo alone; and, unless a suit, his face and hands.
fn body_parts(mem: Mem, mario: u32, mode: u16, luigi: bool, parts: &mut Vec<Local>) {
    let power = archives::power_body(mode, luigi);
    if let (MODE_BOO, Some(archive), Some(boo)) = (mode, power, boo_model(mem, mario)) {
        parts.push(local(boo, archive, WHOLE));
        return parts.extend(costume::sent_with_boo(mem).into_iter().map(|(model, archive)| local(model, archive, WHOLE)));
    }
    let Some(body) = model_of(mem, mario) else { return };
    // A suit is posed by animations on a model other than his own.
    let suit = power.filter(|_| mode != MODE_BOO && Some(body) != own_model_of(mem, mario));
    parts.push(local(body, suit.unwrap_or(if luigi { archives::LUIGI } else { archives::MARIO }), WHOLE));
    if suit.is_some() {
        return;
    }
    let face = if luigi { archives::LUIGI_FACE } else { archives::MARIO_FACE };
    let pieces = [
        (MARIO_FACE, MARIO_FACE_POSE, face),
        (MARIO_HAND_L, MARIO_HAND_L_POSE, archives::HAND_L),
        (MARIO_HAND_R, MARIO_HAND_R_POSE, archives::HAND_R),
    ];
    for (holder, pose, archive) in pieces {
        let model = ram_word(mem, mario + holder).and_then(|actor| model_of(mem, actor));
        parts.extend(model.map(|model| local(model, archive, mem.r8(mario + pose))));
    }
}

fn boo_model(mem: Mem, mario: u32) -> Option<u32> {
    let holder = ram_word(mem, mario + MARIO_BOO_HOLDER)?;
    model_of(mem, ram_word(mem, holder)?)
}

/// Yoshi, and his hands once he has them.
fn yoshi_parts(mem: Mem, mario: u32, parts: &mut Vec<Local>) {
    let Some(yoshi) = ram_word(mem, mario + MARIO_YOSHI_HOLDER).and_then(|holder| ram_word(mem, holder)) else { return };
    let Some(model) = model_of(mem, yoshi) else { return };
    parts.push(local(model, archives::YOSHI, WHOLE));
    let Some(hands) = ram_word(mem, yoshi + YOSHI_HANDS).filter(|&set| is_ram(set + HANDS_RIGHT_CONTROL, 4)) else { return };
    for (model_at, control_at, archive) in
        [(HANDS_LEFT, HANDS_LEFT_CONTROL, archives::YOSHI_HAND_L), (HANDS_RIGHT, HANDS_RIGHT_CONTROL, archives::YOSHI_HAND_R)]
    {
        let Some(model) = ram_word(mem, hands + model_at).and_then(|actor| model_of(mem, actor)) else { continue };
        let pose = ram_word(mem, hands + control_at).filter(|&control| is_ram(control + CONTROL_POSE, 1)).map_or(WHOLE, |c| mem.r8(c + CONTROL_POSE));
        parts.push(local(model, archive, pose));
    }
    parts.extend(crate::yoshi::suit::sent(mem).map(|(model, form)| local(model, archives::YOSHI_SUIT, form as u8)));
}

/// The actors of his hands' own models.
pub fn yoshi_hands(mem: Mem, yoshi: u32) -> impl Iterator<Item = u32> {
    let hands = ram_word(mem, yoshi + YOSHI_HANDS).filter(|&set| is_ram(set + HANDS_RIGHT_CONTROL, 4));
    hands.into_iter().flat_map(move |hands| [HANDS_LEFT, HANDS_RIGHT].into_iter().filter_map(move |hand| ram_word(mem, hands + hand)))
}

/// The ride that carries him: its model, posed where it is.
fn ride_part(mem: Mem, mario: u32) -> Option<Local> {
    if !is_ram(mario + MARIO_RIDDEN, 1) || mem.r8(mario + MARIO_RIDDEN) == 0 {
        return None;
    }
    let ride = ram_word(mem, ram_word(mem, mario + MARIO_RUSH)? + RUSH_RIDE)?;
    let archive = RIDES.lock().unwrap().iter().find(|r| r.0 == ride)?.1;
    Some(local(model_of(mem, ride)?, archive, WHOLE))
}

/// What this player shows, as it goes out: each model's joints relative to his body's base, and its pose and hidden shapes.
pub fn capture(c: &mut Cpu, mario: u32, inverse: &Mtx) -> Vec<Part> {
    let mem = c.mem;
    local_parts(c, mario).iter().filter_map(|shown| part_of(mem, shown, inverse)).collect()
}

fn part_of(mem: Mem, shown: &Local, inverse: &Mtx) -> Option<Part> {
    let (anm, count) = joints_of(mem, shown.model).filter(|&(_, count)| count > 0 && count <= MAX_JOINTS)?;
    let at = |i: usize| match &shown.joints {
        Some(joints) => joints[i],
        None => matrix::read(mem, anm + MTX_SIZE * i as u32),
    };
    let joints = (0..count).map(|i| Joint::from_matrix(&matrix::mul(inverse, &at(i)))).collect();
    let hidden = poses::hidden_mask(mem, ram_word(mem, shown.model + MODEL_DATA)?);
    Some(Part { archive: shown.archive.into(), pose: shown.pose, hidden, joints })
}
