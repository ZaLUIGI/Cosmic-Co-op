//! Where the things a played Yoshi holds are: the shell he swims with, its light and the Spin Drill. The game puts them
//! at Mario's hands, and Mario is unseen on his back or in his place, in a pose of his own.

use std::sync::atomic::{AtomicU64, Ordering};

use sb4_runtime::{Cpu, Mem};

use super::{is_played, model_of, played, ram_word, state, swim};
use crate::coop::joints_of;
use crate::coop::matrix::{self, Mtx};
use crate::warp::frame;

unsafe extern "Rust" {
    /// `FixedPosition::calc(this)`: a place that goes along with another.
    safe fn orig_fn_80066020(c: &mut Cpu);
    /// `ItemDrill::exeTaken(this)` and `calcAndSetBaseMtx(this)`.
    safe fn orig_fn_802b7610(c: &mut Cpu);
    safe fn orig_fn_802b5c40(c: &mut Cpu);
}

/// `MarioActor`: where what he holds is, and where the light and what he throws come from. In each, its matrix.
const HELD_AT: u32 = 0x77C;
const AIMS_FROM: u32 = 0x78C;
const PLACE_MTX: u32 = 0x1C;

const MODEL_BASE_MTX: u32 = 0x24;
const MTX_SIZE: u32 = 0x30;
/// Yoshi's joint that his arms and his neck are on.
const SPINE: u32 = 15;

/// The shell, as Mario has it while he swims, whose head is up his `y` axis.
const SHELL: Mtx = [-0.36, 0.92, -0.15, -30.0, -0.71, -0.16, 0.68, 23.0, 0.61, 0.35, 0.71, -3.0];
/// The light: out of the shell, straight ahead.
const LIGHT: Mtx = [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 20.0, 1.0, 0.0, 0.0, 33.0];
/// The Spin Drill lies across his shoulders, between his hands.
const DRILL: Mtx = [
    0.018, 0.4274, 0.9039, 11.1049, -0.0206, -0.9037, 0.4277, -26.9308, 0.9996, -0.0263, -0.0075, -0.674,
];

/// When the drill was last in his hands. Digging, it is where the ground has it.
static CARRIED: AtomicU64 = AtomicU64::new(0);

fn base_of(mem: Mem, actor: u32) -> Option<Mtx> {
    model_of(mem, actor).map(|model| matrix::read(mem, model + MODEL_BASE_MTX))
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_holds(c: &mut Cpu) {
    let (mem, place) = (c.mem, c.r[3]);
    orig_fn_80066020(c);
    if !is_played() || !swim::swims() {
        return;
    }
    let actor = state().actor;
    let held = [(HELD_AT, SHELL), (AIMS_FROM, LIGHT)].into_iter().find(|&(at, _)| ram_word(mem, actor + at) == Some(place));
    if let Some((base, (_, held))) = base_of(mem, actor).zip(held) {
        matrix::write(mem, place + PLACE_MTX, &matrix::mul(&base, &held));
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_carries_drill(c: &mut Cpu) {
    CARRIED.store(frame(), Ordering::Relaxed);
    orig_fn_802b7610(c);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_drill_placed(c: &mut Cpu) {
    let (mem, drill) = (c.mem, c.r[3]);
    orig_fn_802b5c40(c);
    if !super::holds_drill() || state().aside.is_none_or(|aside| aside.drill != drill) || CARRIED.load(Ordering::Relaxed) != frame() {
        return;
    }
    let spine = played(mem).and_then(|yoshi| joints_of(mem, model_of(mem, yoshi)?)).filter(|&(_, count)| count > SPINE as usize);
    if let (Some((joints, _)), Some(model)) = (spine, model_of(mem, drill)) {
        matrix::write(mem, model + MODEL_BASE_MTX, &matrix::mul(&matrix::read(mem, joints + SPINE * MTX_SIZE), &DRILL));
    }
}
