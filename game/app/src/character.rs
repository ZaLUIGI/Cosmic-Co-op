//! Who the player plays as. The game only knows Mario and Luigi: a character has one of them underneath.

use sb4_code::at;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use sb4_runtime::{Cpu, Mem};
use sb4_settings::{Character, Portrait, ToadColour, YoshiColour};

use crate::coop::read_string;

unsafe extern "Rust" {
    /// `GameSystemSceneController::exeChangeWaveBank(this)`: the player's voices are picked, before his model is.
    safe fn orig_fn_804bab80(c: &mut Cpu);
    /// `GameDataFunction::forceMarioPlayer()`.
    safe fn orig_fn_804d3010(c: &mut Cpu);
    /// `GameDataFunction::forceLuigiPlayer()`.
    safe fn fn_804d2fc0(c: &mut Cpu);
    /// `GameDataFunction::isLuigiPlayer()`.
    safe fn fn_804d3040(c: &mut Cpu);
    /// `GameSystemFunction::isCreatedGameDataHolder()`.
    safe fn fn_804b8550(c: &mut Cpu);
    /// `GameSequenceFunction::prepareStageResetLuigiIntrusivelyLuigi(position)`: the stage starts over with Luigi, the
    /// screen closing on `position`.
    safe fn fn_804d8000(c: &mut Cpu);
    /// The same with Mario.
    safe fn fn_804d8010(c: &mut Cpu);
}

/// `GameSystemSceneController`: its state, and the names of its scene and stage.
const SPINE: u32 = 0x118;
const SCENE_NAME: u32 = 0x8C;
const STAGE_NAME: u32 = 0xCC;
/// In a spine: how many steps its state has run.
const SPINE_STEP: u32 = 0xC;
const NAME_LENGTH: u32 = 32;
/// In an actor.
const POSITION: u32 = 0x14;

/// Where the game makes the player Mario again on the way to the World Map and the Starship, though nothing asked for it.
const WAYS_TO_THE_HUBS: [u32; 5] = [at(0x804d_5e0c), at(0x804d_6498), at(0x804d_66bc), at(0x804d_670c), at(0x804d_6740)];

static CHOSEN: AtomicU8 = AtomicU8::new(0);
static TOAD_COLOUR: AtomicU8 = AtomicU8::new(0);
static YOSHI_COLOUR: AtomicU8 = AtomicU8::new(0);
/// The game plays Luigi, as last seen in a stage.
static LUIGI_PLAYS: AtomicBool = AtomicBool::new(false);
/// Luigi was picked in the pause menu: he stays through the World Map and the Starship.
static LUIGI_STAYS: AtomicBool = AtomicBool::new(false);
/// The player's actor in this stage, or 0.
static PLAYER: AtomicU32 = AtomicU32::new(0);

pub fn choose(character: Character) {
    CHOSEN.store(character.number(), Ordering::Relaxed);
}

pub fn chosen() -> Character {
    Character::numbered(CHOSEN.load(Ordering::Relaxed))
}

pub fn choose_toad_colour(colour: ToadColour) {
    TOAD_COLOUR.store(colour.number(), Ordering::Relaxed);
}

pub fn toad_colour() -> ToadColour {
    ToadColour::numbered(TOAD_COLOUR.load(Ordering::Relaxed))
}

pub fn choose_yoshi_colour(colour: YoshiColour) {
    YOSHI_COLOUR.store(colour.number(), Ordering::Relaxed);
}

pub fn yoshi_colour() -> YoshiColour {
    YoshiColour::numbered(YOSHI_COLOUR.load(Ordering::Relaxed))
}

pub fn portrait() -> Portrait {
    Portrait { character: chosen(), toad: toad_colour(), yoshi: yoshi_colour() }
}

/// The character seen in this stage, whoever has been chosen since it began; between stages, the one the next has.
pub fn shown() -> Character {
    let next = chosen();
    if PLAYER.load(Ordering::Relaxed) == 0 && (next == Character::Yoshi || crate::costume::has(next)) {
        return next;
    }
    if crate::yoshi::is_played() || crate::yoshi::is_ship() {
        return Character::Yoshi;
    }
    let brother = if LUIGI_PLAYS.load(Ordering::Relaxed) { Character::Luigi } else { Character::Mario };
    crate::costume::character().unwrap_or(brother)
}

/// The player's actor updated.
pub fn follow(c: &mut Cpu, player: u32) {
    PLAYER.store(player, Ordering::Relaxed);
    luigi_plays(c);
    crate::costume::follow(c, player);
    crate::yoshi::colour::follow(c.mem);
}

pub fn is_player(actor: u32) -> bool {
    actor != 0 && actor == PLAYER.load(Ordering::Relaxed)
}

/// Where the player stands, in a stage.
pub fn position(mem: Mem) -> Option<[f32; 3]> {
    let player = PLAYER.load(Ordering::Relaxed);
    (player != 0).then(|| std::array::from_fn(|i| mem.rf32(player + POSITION + 4 * i as u32)))
}

/// The scene is over, and its actors with it.
pub fn scene_gone(mem: Mem) {
    crate::costume::forget(mem);
    crate::costume::clear_ice::scene_gone();
    PLAYER.store(0, Ordering::Relaxed);
}

pub fn luigi_plays(c: &mut Cpu) -> bool {
    let saved = c.save_registers();
    fn_804d3040(c);
    let luigi = c.r[3] & 0xFF != 0;
    c.restore_registers(&saved);
    LUIGI_PLAYS.store(luigi, Ordering::Relaxed);
    luigi
}

/// Picked in the pause menu: the game keeps to `character`, and so do the settings.
fn pick(character: Character) {
    choose(character);
    sb4_render::character_page::switched(character);
    crate::voices::greet(character);
    LUIGI_STAYS.store(character.is_luigi_underneath(), Ordering::Relaxed);
}

/// Has the stage start over as `character`. False when the brother underneath stays the same: a plain retry will do.
pub fn restart_as(c: &mut Cpu, character: Character) -> bool {
    pick(character);
    let luigi = character.is_luigi_underneath();
    if luigi == luigi_plays(c) {
        return false;
    }
    let sp = c.r[1];
    let player = PLAYER.load(Ordering::Relaxed);
    c.r[1] = sp - 32;
    c.r[3] = if player != 0 { player + POSITION } else { sp - 16 };
    if player == 0 {
        (0..3).for_each(|i| c.mem.wf32(sp - 16 + 4 * i, 0.0));
    }
    if luigi { fn_804d8000(c) } else { fn_804d8010(c) }
    c.r[1] = sp;
    true
}

/// Changes the brother underneath for the World Map or the Starship, which is loaded anew after it.
pub fn change_in_hub(c: &mut Cpu, character: Character) {
    pick(character);
    if character.is_luigi_underneath() { fn_804d2fc0(c) } else { orig_fn_804d3010(c) }
}

/// A save starts as Mario: with a character who has Luigi underneath, each stage makes the game Luigi before it picks a
/// voice and a model. Not at the file select, which leaves the Starship too little memory.
#[unsafe(no_mangle)]
pub fn hle_wave_bank_change(c: &mut Cpu) {
    let (link, controller) = (c.lr, c.r[3]);
    if chosen().is_luigi_underneath() && stage_begins(c.mem, controller) {
        fn_804b8550(c);
        if c.r[3] & 0xFF != 0 && !luigi_plays(c) {
            eprintln!("[character] this stage is played as Luigi");
            fn_804d2fc0(c);
        }
    }
    (c.lr, c.r[3]) = (link, controller);
    orig_fn_804bab80(c);
}

fn stage_begins(mem: Mem, controller: u32) -> bool {
    let first_step = mem.r32(mem.r32(controller + SPINE) + SPINE_STEP) == 0;
    let [scene, stage] = [SCENE_NAME, STAGE_NAME].map(|name| read_string(mem, controller + name, NAME_LENGTH));
    first_step && scene == "Game" && !stage.is_empty() && stage != "FileSelect"
}

#[unsafe(no_mangle)]
pub fn hle_mario_forced(c: &mut Cpu) {
    if WAYS_TO_THE_HUBS.contains(&c.lr) {
        if LUIGI_STAYS.load(Ordering::Relaxed) {
            return;
        }
    } else {
        LUIGI_STAYS.store(false, Ordering::Relaxed);
    }
    orig_fn_804d3010(c);
}
