//! What a co-op bubble looks like: the water cannon's bubble, in the colour of the character in it, around the player floating there.
//! Each figure of another player has one, and so has this player.

use std::sync::Mutex;

use sb4_runtime::{Cpu, Mem};
use sb4_settings::Character;

use crate::character;

use super::bubble;
use super::bump::V3;
use super::figure_make::first_existing;
use super::late_models;
use super::matrix::{self, Mtx};
use super::puppet::{self, call};

unsafe extern "Rust" {
    /// `operator new(size)`, from the current heap.
    safe fn fn_80501850(c: &mut Cpu);
    /// `MR::createPartsModelNpc(host, name, archive, matrix)` and `MR::initLightCtrl(actor)`.
    safe fn fn_80036790(c: &mut Cpu);
    safe fn fn_800329e0(c: &mut Cpu);
}

/// The guest memory a bubble keeps: its archive's name.
pub(super) const BLOCK_SIZE: u32 = 0x30;
/// This player's own: the matrix it follows comes first.
const OWN_NAME: u32 = 0x30;

/// The game's own bubble, for when the coloured copies could not be made.
const PLAIN: &str = "WaterBullet";

/// A bubble's model and actor, how big it is now (nothing while no one is in it) and whether the game draws it.
struct Bubble {
    model: u32,
    actor: u32,
    scale: Option<f32>,
    drawn: bool,
}

static MODELS: Mutex<Vec<Bubble>> = Mutex::new(Vec::new());
/// This player's: its matrix and its model.
static OWN: Mutex<Option<(u32, u32)>> = Mutex::new(None);

/// Makes the bubble of `character`, which follows the matrix at `follow`. `block` is its memory, and `name` the actor's name.
pub(super) fn make(c: &mut Cpu, host: u32, name: u32, block: u32, follow: u32, character: Character) -> u32 {
    let file = first_existing(c, block, &[coloured(character), PLAIN.into()]).unwrap_or_else(|| PLAIN.into());
    puppet::write_string(c.mem, block, &file);
    let parts = call(c, fn_80036790, &[host, name, block, follow]);
    let Some(model) = puppet::model_of(c.mem, parts) else { return 0 };
    call(c, fn_800329e0, &[parts]);
    late_models::note_made(parts);
    MODELS.lock().unwrap().push(Bubble { model, actor: parts, scale: None, drawn: true });
    model
}

/// The archive of the bubble in a character's colour, and the game's own for when it could not be made.
pub(super) fn coloured(character: Character) -> String {
    format!("CoopWaterBullet{}", character.number())
}

pub(super) fn files() -> impl Iterator<Item = String> {
    Character::ALL.into_iter().map(coloured).chain([PLAIN.into()])
}

/// Makes the one around this player.
pub(super) fn make_own(c: &mut Cpu, host: u32, name: u32) {
    let block = call(c, fn_80501850, &[OWN_NAME + BLOCK_SIZE]);
    if block == 0 {
        return;
    }
    matrix::write(c.mem, block, &[0.0; 12]);
    let model = make(c, host, name, block + OWN_NAME, block, character::chosen());
    *OWN.lock().unwrap() = Some((block, model));
}

/// The models go with the stage's memory.
pub(super) fn forget() {
    MODELS.lock().unwrap().clear();
    *OWN.lock().unwrap() = None;
}

/// Shows a bubble at this size, or not at all.
pub(super) fn show(model: u32, scale: Option<f32>) {
    if let Some(entry) = MODELS.lock().unwrap().iter_mut().find(|entry| entry.model == model) {
        entry.scale = scale;
    }
}

/// The bubbles the game draws that no one is in, and those it does not draw that someone is in, as (actor, show); they are now taken to be as asked.
pub(super) fn changes() -> Vec<(u32, bool)> {
    let mut changes = Vec::new();
    for entry in MODELS.lock().unwrap().iter_mut().filter(|e| e.drawn != e.scale.is_some()) {
        entry.drawn = entry.scale.is_some();
        changes.push((entry.actor, entry.drawn));
    }
    changes
}

/// The actors of the bubbles that are hidden.
pub(super) fn hidden_actors() -> Vec<u32> {
    MODELS.lock().unwrap().iter().filter(|e| !e.drawn).map(|e| e.actor).collect()
}

/// Puts this player's bubble around them, when they are in one.
pub(super) fn place_own(mem: Mem) {
    let Some((block, model)) = *OWN.lock().unwrap() else { return };
    let centre = bubble::centre();
    matrix::write(mem, block, &centre.map_or([0.0; 12], at));
    show(model, centre.map(|_| bubble::scale_of(character::shown())));
}

fn at(p: V3) -> Mtx {
    [1.0, 0.0, 0.0, p.x, 0.0, 1.0, 0.0, p.y, 0.0, 0.0, 1.0, p.z]
}

/// How every joint of `model` stands, when it is a bubble: at its middle, whatever the game's animation of it says.
pub(super) fn joint(model: u32, base: &Mtx) -> Option<Mtx> {
    let scale = MODELS.lock().unwrap().iter().find(|entry| entry.model == model)?.scale;
    Some(match scale {
        Some(k) => matrix::mul(base, &[k, 0.0, 0.0, 0.0, 0.0, k, 0.0, 0.0, 0.0, 0.0, k, 0.0]),
        None => matrix::collapsed(base),
    })
}
