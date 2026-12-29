//! What a costume wears of Mario's own suits: the coil of Spring Mario and the helmet of Rock Mario.
//! The rest of the suit is hidden, and the game draws what is left where it draws Mario.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use sb4_runtime::{Cpu, Mem};

use super::{MTX_SIZE, ROCK, WEARING, WORN, Worn, looks, shape};
use crate::coop::matrix::{self, Mtx};
use crate::coop::{MODEL_DATA, joints_of, model_of, poses, ram_word};

unsafe extern "Rust" {
    /// `MarioActor::calcViewAndEntry(this)`: his models are given to the renderer.
    safe fn orig_fn_803c8b20(c: &mut Cpu);
}

const SPRING: u16 = 5;
/// `MarioActor`: what holds his spring and rock suits, his face, and his two hands.
const MARIO_SPRING_SUIT: u32 = 0xEDC;
const MARIO_ROCK_SUIT: u32 = 0xEF4;
const MARIO_FACE: u32 = 0xF38;
const MARIO_HANDS: [u32; 2] = [0xF24, 0xF28];
const COIL: &str = "Snake_v";
const HELMET: &str = "Cap_v";
const CAP_JOINT: &str = "Cap0";

/// The shapes hidden here. The game may keep the suits' files for the next stage, where Mario may wear them.
static HIDDEN: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

/// How the helmet sits on the costume.
#[derive(Default)]
pub struct Helmet {
    /// Its joint, and where Mario's animation has it.
    marios: Option<(usize, Mtx)>,
    /// From there to the costume's head.
    moved: Option<Mtx>,
}

impl Helmet {
    pub fn marios_joint(&self, joint: usize) -> Option<Mtx> {
        self.marios.filter(|(cap, _)| *cap == joint).map(|(_, place)| place)
    }
}

/// The scene is over: the suits are whole again.
pub fn forget(mem: Mem) {
    poses::unhide(mem, HIDDEN.lock().unwrap().take().unwrap_or_default());
}

impl Worn {
    /// The suit something is worn of now, and the material of that. While he changes the game shows his
    /// last suit in turns with the new one.
    fn suit(&self, mem: Mem) -> Option<(u32, &'static str)> {
        let (holder, material) = match self.mode(mem) {
            SPRING => (MARIO_SPRING_SUIT, COIL),
            ROCK if shape::helmet(self.character).is_some() => (MARIO_ROCK_SUIT, HELMET),
            _ => return None,
        };
        let suit = model_of(mem, ram_word(mem, self.mario + holder)?)?;
        (suit == self.moved_model(mem)).then_some((suit, material))
    }

    pub fn borrows(&self, mem: Mem) -> Option<u32> {
        self.suit(mem).map(|(model, _)| model)
    }

    /// The suit has been posed: its helmet moves to the costume's head, where that was last.
    pub fn place_helmet(&mut self, mem: Mem) {
        let place = || {
            let cap = self.marios_joints.joint(CAP_JOINT)?;
            self.suit(mem).filter(|&(model, material)| model == self.posed_model && material == HELMET)?;
            Some((cap, joints_of(mem, self.posed_model)?.0 + MTX_SIZE * cap as u32))
        };
        let Some((cap, at)) = place() else { return self.helmet = Helmet::default() };
        let marios = matrix::read(mem, at);
        self.helmet.marios = Some((cap, marios));
        if let Some(moved) = &self.helmet.moved {
            matrix::write(mem, at, &matrix::mul(&marios, moved));
        }
    }

    /// The costume has been posed.
    pub fn fit_helmet(&mut self, outfit: usize, joints: &[Mtx]) {
        let fitted = || {
            let (size, [x, y, z]) = shape::helmet(self.character)?;
            let cap = self.outfits[outfit].rig.as_ref()?.skeleton.joint(CAP_JOINT)?;
            let on_head = matrix::mul(joints.get(cap)?, &[size, 0.0, 0.0, x, 0.0, size, 0.0, y, 0.0, 0.0, size, z]);
            Some(matrix::mul(&matrix::inverse(&self.helmet.marios?.1)?, &on_head))
        };
        self.helmet.moved = fitted();
    }
}

/// The game shows some parts of the suits again each frame.
#[unsafe(no_mangle)]
pub fn hle_mario_entered(c: &mut Cpu) {
    if WEARING.load(Ordering::Acquire) {
        let suit = WORN.lock().unwrap().as_ref().filter(|worn| worn.mario == c.r[3]).and_then(|worn| worn.suit(c.mem));
        if let Some((model, material)) = suit {
            trim(c.mem, model, material);
        }
    }
    orig_fn_803c8b20(c);
}

fn trim(mem: Mem, model: u32, material: &str) {
    let Some(data) = ram_word(mem, model + MODEL_DATA) else { return };
    HIDDEN.lock().unwrap().get_or_insert_default().extend(poses::leave_only(mem, data, &[material]));
    if material == HELMET {
        looks::show_helmet(mem, model, true);
    }
}

/// Whether a model the game draws with Mario's suit is a piece of him that the costume has itself.
pub fn is_replaced(mem: Mem, model: u32) -> bool {
    if !WEARING.load(Ordering::Acquire) {
        return false;
    }
    let worn = WORN.lock().unwrap();
    let Some((worn, (_, material))) = worn.as_ref().and_then(|worn| Some((worn, worn.suit(mem)?))) else { return false };
    let is_piece = |holder: u32| ram_word(mem, worn.mario + holder).and_then(|actor| model_of(mem, actor)) == Some(model);
    is_piece(MARIO_FACE) || (material == HELMET && MARIO_HANDS.into_iter().any(is_piece))
}
