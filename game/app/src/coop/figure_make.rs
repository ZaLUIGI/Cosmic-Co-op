//! Making the models of a puppet: parts models of the copies the launcher made of the game's
//! archives (or the archives themselves, where there is no copy), the first of them with the shadow
//! and the sounds, and the faces and hands dressed in the materials of the body.

use std::sync::Mutex;

use sb4_coop::Part;
use sb4_coop::archives::{self, SLOTS};
use sb4_runtime::{Cpu, Mem};
use sb4_settings::{Character, ToadColour};

use super::matrix;
use super::puppet::{MODEL_DATA, Model, Puppet, call, joints_of, model_of, ram_word, write_string};
use super::{dress, late_models, poses, shadow, sounds, tags, water_bubble};

unsafe extern "Rust" {
    /// `operator new(size)`, from the current heap.
    safe fn fn_80501850(c: &mut Cpu);
    /// `MR::createPartsModelNpc(host, name, archive, matrix)` and `MR::initLightCtrl(actor)`.
    safe fn fn_80036790(c: &mut Cpu);
    safe fn fn_800329e0(c: &mut Cpu);
    /// `MR::isFileExist(path, false)`.
    safe fn fn_80025520(c: &mut Cpu);
    /// `MR::startBva(actor, name)`.
    safe fn fn_8000a040(c: &mut Cpu);
}

/// Each puppet's guest block: the matrix its models follow, then the strings they keep pointers to (its name, an animation, and each
/// model's file), then what its sounds, name, shadow and bubble need.
pub(super) const BLOCK_NAME: u32 = 0x30;
const BLOCK_ANIMATION: u32 = 0x40;
const BLOCK_PATH: u32 = 0x50;
const PATH_ROOM: u32 = 0x40;
const BLOCK_FILES: u32 = BLOCK_PATH + PATH_ROOM;
const FILE_ROOM: u32 = 0x20;
pub(super) const MOST_MODELS: usize = 12;
const BLOCK_COLOURS: u32 = BLOCK_FILES + FILE_ROOM * MOST_MODELS as u32;
const BLOCK_SOUNDS: u32 = BLOCK_COLOURS + 0x10;
pub(super) const BLOCK_TAG: u32 = BLOCK_SOUNDS + sounds::BLOCK_SIZE;
pub(super) const BLOCK_SHADOW: u32 = BLOCK_TAG + tags::BLOCK_SIZE;
pub(super) const BLOCK_BUBBLE: u32 = BLOCK_SHADOW + shadow::BLOCK_SIZE;
const BLOCK_SIZE: u32 = BLOCK_BUBBLE + water_bubble::BLOCK_SIZE;

/// Mario spares made in each stage, and the animation that opens Yoshi's eyes.
const SPARES: usize = 3;
const BLINK: &str = "Blink";

/// A model to make: the archive it shows a part of, and the files to make it from, best first.
pub(super) struct Plan {
    archive: String,
    sources: Vec<String>,
}

/// The rides this stage places.
static RIDES: Mutex<&'static [&'static str]> = Mutex::new(&[]);

pub(super) fn forget() {
    *RIDES.lock().unwrap() = &[];
}

/// The first of the files that the game has under `ObjectData`, asked with its path written at `scratch`.
pub fn first_existing(c: &mut Cpu, scratch: u32, names: &[String]) -> Option<String> {
    names
        .iter()
        .find(|name| {
            write_string(c.mem, scratch, &format!("/ObjectData/{name}.arc"));
            call(c, fn_80025520, &[scratch, 0]) & 0xFF != 0
        })
        .cloned()
}

fn plans(archives: impl IntoIterator<Item = impl AsRef<str>>, slot: Option<usize>) -> Vec<Plan> {
    archives.into_iter().map(|a| Plan { archive: a.as_ref().to_string(), sources: archives::sources(a.as_ref(), slot) }).collect()
}

/// The models that show what a state shows, and the stage's rides.
pub(super) fn archives_for(shown: &[Part]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let suit = shown.iter().any(|part| part.archive == archives::YOSHI).then_some(archives::YOSHI_SUIT);
    for archive in shown.iter().map(|p| p.archive.as_str()).chain(suit).chain(RIDES.lock().unwrap().iter().copied()) {
        if !names.iter().any(|n| n == archive) {
            names.push(archive.to_string());
        }
    }
    names
}

/// The puppets for a stage: one for each player in a costume or as Yoshi, spares of Mario, with Yoshi and the stage's rides, and one of Luigi.
pub(super) fn stage_puppets(c: &mut Cpu, host: u32, stage: &str) -> Vec<Puppet> {
    let rides = archives::stage_rides(stage);
    *RIDES.lock().unwrap() = rides;
    late_models::stage_loaded(c);
    let mario = plans(archives::MARIO_SET.iter().chain(&archives::YOSHI_SET).chain(rides), None);
    let mut puppets: Vec<Puppet> = Vec::new();
    for (player, character) in super::characters() {
        let costume = crate::costume::archives(character);
        if !costume.is_empty() || character == Character::Yoshi {
            let archives: Vec<String> = costume.into_iter().chain(archives::PLAYED_YOSHI_SET.iter().chain(rides).map(|a| a.to_string())).collect();
            puppets.extend(player_puppet(c, host, &archives, player));
        }
    }
    puppets.extend((0..SPARES).filter_map(|_| make_puppet(c, host, &mario, Character::Mario, true, None)));
    puppets.extend(make_puppet(c, host, &plans(archives::LUIGI_SET, None), Character::Luigi, true, None));
    // Dressed once all are made: models of one archive share their data, and a model is made from its own textures.
    puppets.iter_mut().for_each(|puppet| dress_models(c.mem, puppet));
    puppets
}

/// The puppet for a player who shows what `archives` are: made for them, in the copies of their slot.
pub(super) fn player_puppet(c: &mut Cpu, host: u32, archives: &[String], player: u8) -> Option<Puppet> {
    let face = super::bump::face_of(player);
    let plans = plans(archives, Some(usize::from(player) % SLOTS));
    let mut puppet = make_puppet(c, host, &plans, face.character, false, Some(player))?;
    dress_models(c.mem, &mut puppet);
    Some(puppet)
}

/// `character` is who its bubble is the colour of.
fn make_puppet(c: &mut Cpu, host: u32, plans: &[Plan], character: Character, spare: bool, owner: Option<u8>) -> Option<Puppet> {
    let block = call(c, fn_80501850, &[BLOCK_SIZE]);
    if block == 0 {
        return None;
    }
    let mem = c.mem;
    (0..BLOCK_SIZE / 4).for_each(|i| mem.w32(block + 4 * i, 0));
    // Out of sight until its player is placed.
    matrix::write(mem, block, &[0.0; 12]);
    write_string(mem, block + BLOCK_NAME, "CoopPlayer");
    write_string(mem, block + BLOCK_ANIMATION, BLINK);
    let mut models = Vec::new();
    let mut voice = None;
    for plan in plans.iter().take(MOST_MODELS) {
        let Some(file) = first_existing(c, block + BLOCK_PATH, &plan.sources) else {
            eprintln!("[coop] {} is not in the game's files", plan.archive);
            continue;
        };
        let name = block + BLOCK_FILES + FILE_ROOM * models.len() as u32;
        write_string(mem, name, &file);
        let actor = call(c, fn_80036790, &[host, block + BLOCK_NAME, name, block]);
        let Some(model) = model_of(mem, actor) else { continue };
        call(c, fn_800329e0, &[actor]);
        late_models::note_made(actor);
        let copy = file != plan.archive;
        if copy && plan.archive == archives::YOSHI {
            call(c, fn_8000a040, &[actor, block + BLOCK_ANIMATION]);
        }
        let toad = (plan.archive == archives::TOAD).then_some(ToadColour::Red);
        crate::costume::start_colours(c, actor, &plan.archive, ToadColour::Red, block + BLOCK_COLOURS);
        if plan.archive == archives::ENEMY_BOO {
            crate::costume::start_solid(c, actor, block + BLOCK_COLOURS);
        }
        if models.is_empty() {
            shadow::make(c, actor, block + BLOCK_SHADOW);
            voice = sounds::Voice::new(c, actor, block + BLOCK_SOUNDS);
        } else {
            sounds::mute(mem, actor);
        }
        let data = ram_word(mem, model + MODEL_DATA);
        if let (true, Some(data)) = (archives::is_posed(&plan.archive), data) {
            poses::add(data);
        }
        let hidden_joints = data.map_or(Vec::new(), |data| own_hand_joints(mem, data, &plan.archive));
        let joints = joints_of(mem, model).map_or(0, |(_, count)| count);
        eprintln!("[coop] {} ({file}) made, {joints} joints", plan.archive);
        models.push(Model { archive: plan.archive.clone(), file, model, actor, joints, drawn: true, hidden_joints, undressed: false, warned: false, toad });
    }
    if models.is_empty() {
        return None;
    }
    let bubble = water_bubble::make(c, host, block + BLOCK_NAME, block + BLOCK_BUBBLE, block, character);
    Some(Puppet { block, models, bubble, voice, spare, owner, player: None, shown: Vec::new() })
}

/// The joints of a body that are its own hands, which a puppet never shows.
fn own_hand_joints(mem: Mem, data: u32, archive: &str) -> Vec<usize> {
    archives::own_hand_joints(archive).iter().filter_map(|name| dress::joint_named(mem, data, name)).map(|i| i as usize).collect()
}

/// A puppet's faces and hands in the materials of its body. Ones with no body to take them from are never drawn.
pub(super) fn dress_models(mem: Mem, puppet: &mut Puppet) {
    for i in 0..puppet.models.len() {
        let Some(from) = archives::dressed_from(&puppet.models[i].archive) else { continue };
        let body = puppet.models.iter().find(|m| archives::dresses(&m.archive, &puppet.models[i].archive)).map(|m| m.model);
        let model = &mut puppet.models[i];
        match body {
            Some(body) if dress::dress(mem, body, model.model, from).is_none() => eprintln!("[coop] {} keeps its own material", model.archive),
            Some(_) => {}
            None => model.undressed = true,
        }
    }
}
