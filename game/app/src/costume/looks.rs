//! A costume in its wearer's power-up, this player's and the others' alike.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use sb4_cosmic_ui::boo_looks;
use sb4_cosmic_ui::power_looks::{self, FIRE, FLYING, ICE, Look, Stone};
use sb4_coop::archives;
use sb4_runtime::Mem;
use sb4_settings::Character;

use super::registers::{self, Register};
use super::clear_ice::{self, Clear};
use super::{shape, textures};

/// Mario's and Luigi's archives, and the textures of theirs that a Fire Flower and a Red Star change. Each is in the
/// file once for each suit, the plain one first.
const BROTHERS: [(&str, Character); 2] = [(archives::MARIO, Character::Mario), (archives::LUIGI, Character::Luigi)];
const SUITED: [&str; 2] = ["MarioBody", "MarioCap"];

static STONE: OnceLock<Stone> = OnceLock::new();
/// How each model looks now, and what its colour animation is made to show.
static SHOWN: Mutex<Option<HashMap<u32, (Look, Option<Register>)>>> = Mutex::new(None);

/// `files` is the game's `files` folder.
pub fn start(files: &Path) {
    let _ = STONE.set(Stone::read(files));
}

/// The helmets of Rock Mario seen without his M, by model.
static HELMETS: Mutex<Option<HashMap<u32, bool>>> = Mutex::new(None);

/// Whose each Boo is, by model.
static BOOS: Mutex<Option<HashMap<u32, Character>>> = Mutex::new(None);

/// The scene is over, and its models with it.
pub fn forget(mem: Mem) {
    clear_ice::end(mem);
    let helmets = HELMETS.lock().unwrap().take().unwrap_or_default();
    let boos = BOOS.lock().unwrap().take().unwrap_or_default();
    let painted = helmets.into_iter().filter(|(_, plain)| *plain).map(|(model, _)| model).chain(boos.into_keys());
    painted.for_each(|model| textures::repaint(mem, model, |_, _| {}));
    *SHOWN.lock().unwrap() = None;
    registers::forget();
}

/// A player's model, the actor that has it and its archive, shown in a player mode.
pub fn show(mem: Mem, model: u32, actor: u32, archive: &str, mode: u16) {
    if let Some(&(_, brother)) = BROTHERS.iter().find(|(name, _)| *name == archive) {
        return show_brother(mem, model, brother, mode);
    }
    let Some(worn) = shape::worn_as(archive) else { return };
    clear_ice::set(mem, model, (mode == ICE).then_some(Clear::Ice));
    // The stars' steps are ten frames long.
    let look = power_looks::look_in(mode, worn.for_fire, worn.has_star_colours(), registers::frame() / 10);
    let register = registers::register_in(mode, worn.is_toad()).filter(|_| worn.is_toad() || worn.has_star_colours());
    let mut shown = SHOWN.lock().unwrap();
    let was = shown.get_or_insert_default().insert(model, (look, register));
    if was.map(|was| was.1) != Some(register) {
        registers::set(mem, actor, register);
    }
    // A model new to us may be from a file painted in the last stage.
    if was.map(|was| was.0) != Some(look) {
        let stone = STONE.get_or_init(Stone::default);
        textures::repaint(mem, model, |texture, data| power_looks::paint(worn.character, look, &texture.name, texture.size, data, stone));
    }
}

/// Rock Mario's helmet, `plain` when a costume wears it: his M is stone then.
pub fn show_helmet(mem: Mem, model: u32, plain: bool) {
    if HELMETS.lock().unwrap().get_or_insert_default().insert(model, plain) == Some(plain) {
        return;
    }
    let stone = STONE.get_or_init(Stone::default);
    textures::repaint(mem, model, |texture, data| if plain && texture.name.contains("Cap") { stone.cover_emblem(texture.size, data) });
}

/// A Boo's model as `character`'s.
pub fn show_boo(mem: Mem, model: u32, character: Character) {
    if BOOS.lock().unwrap().get_or_insert_default().insert(model, character) != Some(character) {
        textures::repaint(mem, model, |texture, data| boo_looks::paint(character, &texture.name, texture.size, data));
    }
}

/// Mario or Luigi as a puppet, whose model has only his own look.
fn show_brother(mem: Mem, model: u32, brother: Character, mode: u16) {
    clear_ice::set(mem, model, (mode == ICE).then_some(Clear::Ice));
    let look = if [FIRE, ICE, FLYING].contains(&mode) { Look::Form(mode) } else { Look::Own };
    let was = SHOWN.lock().unwrap().get_or_insert_default().insert(model, (look, None));
    if was.map(|was| was.0) == Some(look) {
        return;
    }
    let stone = STONE.get_or_init(Stone::default);
    textures::repaint(mem, model, |texture, data| if mode == ICE { power_looks::paint(brother, look, &texture.name, texture.size, data, stone) });
    if mode == FIRE || mode == FLYING {
        let suit = if mode == FIRE { 2 } else { 1 };
        let all = textures::textures_of(mem, model);
        let suits = SUITED.map(|name| (format!("{name}.0"), all.iter().find(|t| t.name == format!("{name}.{suit}")).map(|t| t.read(mem))));
        textures::repaint(mem, model, |texture, data| {
            let found = suits.iter().find(|(name, _)| *name == texture.name).and_then(|(_, suit)| suit.as_ref());
            if let Some(suit) = found.filter(|suit| suit.len() == data.len()) {
                data.copy_from_slice(suit);
            }
        });
    }
}
