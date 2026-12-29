//! The other players' puppets. No second Mario: a puppet is parts models of the game's archives
//! (`MR::createPartsModelNpc`, as the game makes an NPC's extra models), hosted by this player's
//! Mario and made while he makes his own models, since models can only be made as a stage loads
//! (the game sizes its draw lists then). A few spares are made in every stage of a session: Mario,
//! with Yoshi and the stage's rides, and Luigi; they are given to the players who are in it. A
//! player who shows what none has (a suit, a ride) gets models made for them once the stage is
//! under way, see [`late_models`].
//!
//! Each puppet follows a matrix of its own (the base of its player's model), and right after J3D
//! has posed a model (`J3DModel::calcAnmMtx`) its joints are set from its player's, which are sent
//! relative to that base. A model that shows no one is hidden, as the game hides a model.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use sb4_coop::archives::{self, Candidate};
use sb4_coop::{Joint, Part, PlayerState, WHOLE};
use sb4_runtime::{Cpu, Mem};
use sb4_settings::ToadColour;

use super::figure_make::{self, BLOCK_NAME, BLOCK_SHADOW, BLOCK_TAG};
use super::matrix::{self, Mtx};
use super::{bubble, bump, dust_draw, figure_models, late_models, poses, shadow, sounds, squash, tags, visible, water_bubble};

unsafe extern "Rust" {
    /// `MarioActor::initHand(this)`.
    safe fn orig_fn_803c9a30(c: &mut Cpu);
    /// `MarioActor::updateBehavior(this)`.
    safe fn orig_fn_803c21b0(c: &mut Cpu);
    /// `J3DModel::calcAnmMtx(this)`.
    safe fn orig_fn_8052b1e0(c: &mut Cpu);
    /// `J3DModel::calcWeightEnvelopeMtx(this)`.
    safe fn fn_8052b250(c: &mut Cpu);
    /// `GameScene::GameScene(this)` and `GameScene::~GameScene(this, flags)`.
    safe fn orig_fn_80451390(c: &mut Cpu);
    safe fn orig_fn_80451400(c: &mut Cpu);
    /// `MR::getCurrentStageName()` and `MR::getCurrentScenarioNo()`.
    safe fn fn_80056550(c: &mut Cpu);
    safe fn fn_800564c0(c: &mut Cpu);
}

/// `LiveActor::mModelManager`; in it, the animation player (its model first) and the model.
const ACTOR_MODEL_MANAGER: u32 = 0x54;
const MANAGER_XANIME: u32 = 0x18;
const MANAGER_MODEL: u32 = 0x1C;
/// `J3DModel`: its data, base matrix and matrix buffer.
pub const MODEL_DATA: u32 = 0x04;
const MODEL_BASE_MTX: u32 = 0x24;
const MODEL_MTX_BUFFER: u32 = 0x84;
/// `J3DModelData`: the joint tree's joint count (u16).
const DATA_JOINT_COUNT: u32 = 0x10 + 0x1C;
/// `J3DMtxBuffer`: the joints' matrices, 0x30 bytes each.
const MTX_BUFFER_ANM: u32 = 0x0C;
pub(super) const MTX_SIZE: u32 = 0x30;

/// One model of a puppet.
pub(super) struct Model {
    /// The archive whose part of a state it shows, which is how players name it.
    pub archive: String,
    /// The file it is made from: a copy only puppets use, or the archive itself.
    pub file: String,
    pub model: u32,
    /// Its actor, which the game hides and shows.
    pub actor: u32,
    pub joints: usize,
    /// Whether the game draws it.
    pub drawn: bool,
    /// Joints that are never shown.
    pub hidden_joints: Vec<usize>,
    /// A face or hand with no body to take its material from: never drawn.
    pub undressed: bool,
    pub warned: bool,
    /// The colour it is in, for Toad.
    pub toad: Option<ToadColour>,
}

pub(super) struct Puppet {
    pub block: u32,
    pub models: Vec<Model>,
    /// The bubble its player floats in, at times.
    pub bubble: u32,
    pub voice: Option<sounds::Voice>,
    /// Made for whoever has no puppet of their own, rather than for a player.
    pub spare: bool,
    pub owner: Option<u8>,
    pub player: Option<u8>,
    /// Each model's pose from its player; empty while there is none.
    pub shown: Vec<Shown>,
}

/// A model as its player shows it: its joints relative to the base (none when it isn't there), which
/// expression or pose, and which shapes are hidden.
#[derive(Default)]
pub(super) struct Shown {
    rel: Vec<Mtx>,
    pose: u8,
    hidden: u64,
}

impl Shown {
    fn of(part: &Part) -> Shown {
        Shown { rel: part.joints.iter().map(Joint::to_matrix).collect(), pose: part.pose, hidden: part.hidden }
    }

    fn shows(&self) -> bool {
        !self.rel.is_empty()
    }

    /// Joint 0 is the root of a face or hand; each after it holds one expression or pose.
    fn hides(&self, joint: usize, posed: bool) -> bool {
        posed && joint != 0 && joint != usize::from(self.pose) + 1
    }

    /// Whether drawing the model shows anything.
    fn draws(&self, posed: bool) -> bool {
        self.shows() && !(posed && self.pose == WHOLE)
    }
}

#[derive(Default)]
struct Stage {
    built: bool,
    puppets: Vec<Puppet>,
}

static STAGE: Mutex<Stage> = Mutex::new(Stage { built: false, puppets: Vec::new() });
static TICK: AtomicU32 = AtomicU32::new(0);
/// Puppets exist: J3D's every model asks.
static POSING: AtomicBool = AtomicBool::new(false);

/// What a frame's placing leaves to do once the puppets are no longer locked: models to hide and show, and those hidden.
#[derive(Default)]
struct Placed {
    draws: Vec<(u32, bool)>,
    hidden: Vec<u32>,
}

#[unsafe(no_mangle)]
pub fn hle_coop_init_hand(c: &mut Cpu) {
    // Made before Mario's hands: making a model of an archive shows all its shapes, and his hands
    // hide all but their pose in the data they share.
    crate::costume::make(c, c.r[3]);
    crate::yoshi::suit::make(c, c.r[3]);
    make_puppets(c, c.r[3]);
    orig_fn_803c9a30(c);
}

fn make_puppets(c: &mut Cpu, mario: u32) {
    if !super::active() {
        return;
    }
    {
        let mut stage = STAGE.lock().unwrap();
        if stage.built {
            return;
        }
        stage.built = true;
    }
    let (name, _) = where_we_are(c);
    if !super::place::in_stage(&name) {
        return;
    }
    dust_draw::make(c);
    // Made without the lock: making a model may pose it.
    let puppets = figure_make::stage_puppets(c, mario, &name);
    if let Some(puppet) = puppets.first() {
        water_bubble::make_own(c, mario, puppet.block + BLOCK_NAME);
    }
    eprintln!("[coop] {} puppet(s) made in {name}", puppets.len());
    POSING.store(!puppets.is_empty(), Ordering::Release);
    STAGE.lock().unwrap().puppets = puppets;
}

#[unsafe(no_mangle)]
pub fn hle_coop_mario_update(c: &mut Cpu) {
    let mario = c.r[3];
    if super::active() {
        sounds::listen(mario);
    }
    orig_fn_803c21b0(c);
    crate::character::follow(c, mario);
    super::leaving::frame(c);
    if !super::active() {
        bubble::session_over(c, mario);
        return;
    }
    let (name, scenario) = where_we_are(c);
    super::leaving::note_stage(&name);
    let mem = c.mem;
    let tick = TICK.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let ours = capture(c, mario, &name, scenario, tick);
    let here = ours.as_ref().map(|s| standing(&s.base)).unwrap_or_default();
    let players = super::exchange(ours);
    let shown = super::glided(&players);
    let view = tags::camera_view(c);
    let (placed, mut voices, blocks) = {
        let mut stage = STAGE.lock().unwrap();
        let placed = place(mem, &mut stage, &shown, &name, &view, crate::warp::frame());
        let voices: Vec<_> = stage.puppets.iter_mut().map(|p| (p.player, p.voice.take())).collect();
        let blocks: Vec<_> = stage.puppets.iter().filter_map(|p| Some((p.player?, p.block))).collect();
        (placed, voices, blocks)
    };
    // The game is called without the lock: it runs meanwhile.
    visible::apply(c, &placed.draws);
    super::world::frame(c, &name, scenario, mario);
    bubble::frame(c, &name, scenario, mario, &players);
    squash::frame(c, mario);
    water_bubble::place_own(mem);
    visible::apply(c, &water_bubble::changes());
    let hidden: Vec<u32> = placed.hidden.into_iter().chain(water_bubble::hidden_actors()).collect();
    late_models::connect_made(c, &hidden);
    bump::frame(c, &name, scenario, mario, &players);
    super::warp_to::frame(c, &name, scenario, mario);
    super::spectate::frame(c, &name, scenario);
    super::map::frame(c, &name);
    play_sounds(c, &mut voices, &shown);
    colour_toads(c);
    show_names(c, &blocks, &shown, here);
    let made = late_models::run(c, mario);
    let mut stage = STAGE.lock().unwrap();
    for (puppet, (_, voice)) in stage.puppets.iter_mut().zip(voices) {
        puppet.voice = voice;
    }
    if !made.is_empty() {
        POSING.store(true, Ordering::Release);
        stage.puppets.extend(made);
    }
}

/// Toads take the colours their players have chosen.
fn colour_toads(c: &mut Cpu) {
    let changed: Vec<(u32, ToadColour)> = {
        let mut stage = STAGE.lock().unwrap();
        let toads = stage.puppets.iter_mut().filter_map(|p| Some((p.player?, p.models.iter_mut().find(|m| m.toad.is_some())?)));
        toads
            .filter_map(|(player, model)| {
                let colour = bump::face_of(player).toad;
                (model.toad.replace(colour) != Some(colour)).then_some((model.actor, colour))
            })
            .collect()
    };
    for (actor, colour) in changed {
        crate::costume::show_toad_colour(c, actor, colour);
    }
}

fn standing(base: &Mtx) -> [f32; 3] {
    [base[3], base[7], base[11]]
}

/// The name tags over the puppets, each given by its player and block.
fn show_names(c: &mut Cpu, blocks: &[(u8, u32)], players: &HashMap<u8, PlayerState>, from: [f32; 3]) {
    let mut shown = Vec::new();
    let blocks = if crate::conveniences::choices().player_names { blocks } else { &[] };
    for (player, block) in blocks {
        let Some(state) = players.get(player) else { continue };
        shown.extend(tags::tag(c, block + BLOCK_TAG, super::name_of(*player), bump::face_of(*player), &state.base, bubble::around(state), from));
    }
    sb4_render::name_tags::show(shown);
}

fn play_sounds(c: &mut Cpu, voices: &mut [(Option<u8>, Option<sounds::Voice>)], players: &HashMap<u8, PlayerState>) {
    for (player, voice) in voices {
        let Some(voice) = voice else { continue };
        match player.and_then(|id| Some((id, players.get(&id)?))) {
            Some((id, state)) => voice.play(c, bump::character_of(id), state.tick, standing(&state.base), &state.sounds),
            None => voice.silence(c),
        }
    }
}

#[unsafe(no_mangle)]
pub fn hle_coop_calc_anm_mtx(c: &mut Cpu) {
    let model = c.r[3];
    orig_fn_8052b1e0(c);
    crate::costume::posed(c.mem, model);
    if let Some(moved) = crate::yoshi::suit::posed(c.mem, model) {
        c.r[3] = moved;
        fn_8052b250(c);
    }
    if !POSING.load(Ordering::Acquire) {
        return;
    }
    let mem = c.mem;
    let base = matrix::read(mem, model + MODEL_BASE_MTX);
    if let Some(joint) = water_bubble::joint(model, &base) {
        let Some((anm, count)) = joints_of(mem, model) else { return };
        (0..count as u32).for_each(|i| matrix::write(mem, anm + MTX_SIZE * i, &joint));
        return;
    }
    let stage = STAGE.lock().unwrap();
    let Some((puppet, index)) = stage.puppets.iter().find_map(|p| Some((p, p.models.iter().position(|m| m.model == model)?))) else {
        return;
    };
    let Some((anm, count)) = joints_of(mem, model) else { return };
    let (own, posed) = (&puppet.models[index], archives::is_posed(&puppet.models[index].archive));
    let shown = puppet.shown.get(index).filter(|s| s.rel.len() == count);
    for i in 0..count {
        let m = match shown {
            Some(s) => {
                let at = matrix::mul(&base, &s.rel[i]);
                if s.hides(i, posed) || own.hidden_joints.contains(&i) { matrix::collapsed(&at) } else { at }
            }
            None => matrix::collapsed(&base),
        };
        matrix::write(mem, anm + MTX_SIZE * i as u32, &m);
    }
}

#[unsafe(no_mangle)]
pub fn hle_coop_scene_made(c: &mut Cpu) {
    forget_puppets();
    super::warp_to::scene_made();
    super::world::scene_made();
    crate::stars::scene_made();
    crate::power_ups::scene_made();
    orig_fn_80451390(c);
}

#[unsafe(no_mangle)]
pub fn hle_coop_scene_gone(c: &mut Cpu) {
    forget_puppets();
    super::place::scene_gone();
    crate::character::scene_gone(c.mem);
    orig_fn_80451400(c);
}

/// The stage's puppets go with its memory; a model made later at the same place is not one.
fn forget_puppets() {
    POSING.store(false, Ordering::Release);
    poses::forget();
    sounds::forget();
    sb4_render::name_tags::show(Vec::new());
    bubble::forget();
    water_bubble::forget();
    dust_draw::forget();
    figure_models::forget();
    figure_make::forget();
    late_models::forget();
    let mut stage = STAGE.lock().unwrap();
    stage.puppets.clear();
    stage.built = false;
}

/// Gives each player in this stage a puppet, and sets where it stands and how.
fn place(mem: Mem, stage: &mut Stage, players: &HashMap<u8, PlayerState>, here: &str, view: &Mtx, frame: u64) -> Placed {
    let present = |id: u8| players.get(&id).is_some_and(|s| s.stage == here);
    poses::clear_masks();
    for puppet in &mut stage.puppets {
        if !puppet.player.is_some_and(present) {
            puppet.player = None;
        }
    }
    let mut ids: Vec<u8> = players.keys().copied().filter(|&id| present(id)).collect();
    ids.sort();
    for id in ids {
        bind(&mut stage.puppets, id, &players[&id], &present, here);
    }
    let mut placed = Placed::default();
    for puppet in &mut stage.puppets {
        match puppet.player.and_then(|id| Some((id, players.get(&id)?))) {
            Some((id, state)) => show(mem, puppet, (id, state), view, frame, &mut placed.draws),
            None => hide(mem, puppet, &mut placed.draws),
        }
        placed.hidden.extend(puppet.models.iter().filter(|m| !m.drawn).map(|m| m.actor));
    }
    placed
}

/// Shows a player with the puppet that fits them best: the one that does already, unless a free one does better.
fn bind(puppets: &mut [Puppet], id: u8, state: &PlayerState, present: &dyn Fn(u8) -> bool, here: &str) {
    let current = puppets.iter().position(|p| p.player == Some(id));
    let picked = {
        let candidates: Vec<Candidate> = puppets
            .iter()
            .map(|p| Candidate {
                archives: archives_of(p),
                spare: p.spare,
                owner: p.owner,
                player: p.player,
            })
            .collect();
        archives::pick(&candidates, id, &state.parts, present)
    };
    if picked == current {
        return;
    }
    if let Some(old) = current {
        puppets[old].player = None;
    }
    if let Some(new) = picked {
        puppets[new].player = Some(id);
        puppets[new].models.iter_mut().for_each(|m| m.warned = false);
        eprintln!("[coop] player {id} shown in {here} by {}", if puppets[new].spare { "a spare" } else { "a puppet of their own" });
    }
}

fn archives_of(puppet: &Puppet) -> Vec<&str> {
    puppet.models.iter().map(|m| m.archive.as_str()).collect()
}

/// Poses a puppet as its player is, and makes models for what it lacks.
fn show(mem: Mem, puppet: &mut Puppet, (id, state): (u8, &PlayerState), view: &Mtx, frame: u64, draws: &mut Vec<(u32, bool)>) {
    let mut waiting = puppet.spare && late_models::waiting(id, frame);
    if let Some(reason) = archives::lacks(&archives_of(puppet), puppet.spare, &state.parts) {
        if late_models::admit(mem, id, &reason, figure_make::archives_for(&state.parts)) && puppet.spare {
            late_models::hold(id, frame);
            waiting = true;
        }
    }
    puppet.shown = puppet.models.iter_mut().map(|m| if waiting { Shown::default() } else { shown_of(m, &state.parts) }).collect();
    let is_boo = u16::from(state.mode) == archives::MODE_BOO;
    if is_boo {
        puppet.models.iter().zip(&mut puppet.shown).for_each(|(model, shown)| crate::costume::hold_out(mem, model.model, &model.archive, &mut shown.rel));
    }
    let any = puppet.shown.iter().any(Shown::shows);
    if any {
        matrix::write(mem, puppet.block, &state.base);
        let on_yoshi = state.parts.iter().any(|part| part.archive == archives::YOSHI);
        shadow::place(mem, puppet.block + BLOCK_SHADOW, &state.base, bump::character_of(id), on_yoshi);
    } else {
        matrix::write(mem, puppet.block, &[0.0; 12]);
        shadow::hide(mem, puppet.block + BLOCK_SHADOW);
    }
    water_bubble::show(puppet.bubble, if waiting { None } else { bubble::around(state) });
    for (model, shown) in puppet.models.iter().zip(&puppet.shown).filter(|(m, s)| m.file != m.archive && s.shows()) {
        if let Some(data) = ram_word(mem, model.model + MODEL_DATA) {
            poses::mask(data, shown.hidden);
        }
    }
    let costumed = state.parts.iter().any(|part| archives::COSTUMES.contains(&part.archive.as_str()));
    let suit = state.parts.iter().find(|part| part.archive == archives::YOSHI_SUIT);
    // The files only puppets use take their players' colours.
    for (model, _) in puppet.models.iter().zip(&puppet.shown).filter(|(m, s)| m.file != m.archive && s.shows()) {
        // What a Boo wears of a costume keeps its own colours.
        crate::costume::show(mem, model.model, model.actor, &model.archive, if is_boo { 0 } else { state.mode.into() });
        // All spares share one Yoshi, so with two riders the last one's colour shows.
        if archives::YOSHI_SET.contains(&model.archive.as_str()) {
            let form = suit.map_or(0, |suit| suit.pose.into());
            crate::yoshi::colour::show_other(mem, model.model, bump::face_of(id).yoshi, form);
            if model.archive == archives::YOSHI {
                crate::yoshi::crest::fit(mem, model.model, form);
            }
        }
        if archives::is_boo(&model.archive) {
            crate::costume::show_boo(mem, model.model, bump::character_of(id));
        }
        if archives::ROCK_BODIES.contains(&model.archive.as_str()) {
            crate::costume::show_helmet(mem, model.model, costumed);
        }
    }
    set_drawn(puppet, any && visible::in_front(view, &state.base), draws);
}

/// A puppet with no player: out of sight, and its models hidden.
fn hide(mem: Mem, puppet: &mut Puppet, draws: &mut Vec<(u32, bool)>) {
    matrix::write(mem, puppet.block, &[0.0; 12]);
    shadow::hide(mem, puppet.block + BLOCK_SHADOW);
    water_bubble::show(puppet.bubble, None);
    puppet.shown.clear();
    set_drawn(puppet, false, draws);
}

/// What a state shows in a model: its part, when the model has as many joints as it.
fn shown_of(model: &mut Model, parts: &[Part]) -> Shown {
    let Some(part) = archives::part_for(&model.archive, parts) else { return Shown::default() };
    if part.joints.len() != model.joints {
        if !model.warned {
            eprintln!("[coop] {}: {} joints sent, {} here: not shown", model.archive, part.joints.len(), model.joints);
        }
        model.warned = true;
        return Shown::default();
    }
    Shown::of(part)
}

/// Hides the models that show nothing, and shows those that do again; `seen` is whether the puppet is in front of the camera at all.
fn set_drawn(puppet: &mut Puppet, seen: bool, draws: &mut Vec<(u32, bool)>) {
    for (i, model) in puppet.models.iter_mut().enumerate() {
        let wanted = seen && !model.undressed && puppet.shown.get(i).is_some_and(|s| s.draws(archives::is_posed(&model.archive)));
        if wanted != model.drawn {
            model.drawn = wanted;
            draws.push((model.actor, wanted));
        }
    }
}

/// This player's pose: each of his models' joints, relative to his body's base matrix.
fn capture(c: &mut Cpu, mario: u32, stage: &str, scenario: u8, tick: u32) -> Option<PlayerState> {
    let mem = c.mem;
    let body = model_of(mem, mario)?;
    let base = bubble::seat(matrix::read(mem, body + MODEL_BASE_MTX));
    let parts = figure_models::capture(c, mario, &matrix::inverse(&base)?);
    let actions = bump::actions_of(mem, mario) | bubble::action();
    Some(PlayerState { player: 0, tick, stage: stage.into(), scenario, base, parts, sounds: sounds::outgoing(mem, tick), actions, mode: figure_models::mode_of(mem, mario) as u8 })
}

fn where_we_are(c: &mut Cpu) -> (String, u8) {
    let name = call(c, fn_80056550, &[]);
    let scenario = call(c, fn_800564c0, &[]);
    (read_string(c.mem, name, 63), scenario as u8)
}

/// An actor's own model, which animations of a suit leave for another.
pub(super) fn own_model_of(mem: Mem, actor: u32) -> Option<u32> {
    ram_word(mem, ram_word(mem, actor + ACTOR_MODEL_MANAGER)? + MANAGER_MODEL)
}

/// The `XanimePlayer` of an actor.
pub fn player_of(mem: Mem, actor: u32) -> Option<u32> {
    ram_word(mem, ram_word(mem, actor + ACTOR_MODEL_MANAGER)? + MANAGER_XANIME)
}

/// An actor's model as it is drawn: its animation player's, else its own.
pub fn model_of(mem: Mem, actor: u32) -> Option<u32> {
    let manager = ram_word(mem, actor + ACTOR_MODEL_MANAGER)?;
    let model = match ram_word(mem, manager + MANAGER_XANIME) {
        Some(player) => ram_word(mem, player)?,
        None => ram_word(mem, manager + MANAGER_MODEL)?,
    };
    is_ram(model + MODEL_MTX_BUFFER, 4).then_some(model)
}

/// A model's joint matrices and how many there are.
pub fn joints_of(mem: Mem, model: u32) -> Option<(u32, usize)> {
    let data = ram_word(mem, model + MODEL_DATA)?;
    if !is_ram(data + DATA_JOINT_COUNT, 2) {
        return None;
    }
    let count = mem.r16(data + DATA_JOINT_COUNT) as u32;
    let anm = ram_word(mem, ram_word(mem, model + MODEL_MTX_BUFFER)? + MTX_BUFFER_ANM)?;
    is_ram(anm, count * MTX_SIZE).then_some((anm, count as usize))
}

pub fn is_ram(addr: u32, len: u32) -> bool {
    addr >= 0x8000_0000 && Mem::is_ram(addr, len)
}

/// The pointer at `at`, when both it and what it points to are in RAM.
pub fn ram_word(mem: Mem, at: u32) -> Option<u32> {
    if !is_ram(at, 4) {
        return None;
    }
    let p = mem.r32(at);
    is_ram(p, 4).then_some(p)
}

/// Calls a game function with up to eight arguments and gives back its result, every register as
/// it was. Its frame goes below the hooked function's caller's.
pub fn call(c: &mut Cpu, f: fn(&mut Cpu), args: &[u32]) -> u32 {
    let saved = c.save_registers();
    c.r[1] -= 128;
    for (i, a) in args.iter().enumerate() {
        c.r[3 + i] = *a;
    }
    f(c);
    let out = c.r[3];
    c.restore_registers(&saved);
    out
}

pub fn read_string(mem: Mem, at: u32, max: u32) -> String {
    if !is_ram(at, 1) {
        return String::new();
    }
    let bytes: Vec<u8> = (0..max).map(|i| mem.r8(at + i)).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn write_string(mem: Mem, at: u32, text: &str) {
    mem.write_bytes(at, text.as_bytes());
    mem.w8(at + text.len() as u32, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(pose: u8) -> Shown {
        Shown { rel: vec![[0.0; 12]; 4], pose, hidden: 0 }
    }

    #[test]
    fn a_face_shows_the_root_and_the_joint_of_its_expression() {
        let face = shown(1);
        let hidden: Vec<usize> = (0..4).filter(|&i| face.hides(i, true)).collect();
        assert_eq!(hidden, [1, 3]);
    }

    #[test]
    fn a_hand_with_no_pose_shows_nothing() {
        let hand = shown(WHOLE);
        assert!(!hand.draws(true));
        assert!((1..4).all(|i| hand.hides(i, true)));
    }

    #[test]
    fn a_body_hides_no_joint() {
        assert!((0..4).all(|i| !shown(WHOLE).hides(i, false)));
        assert!(shown(WHOLE).draws(false));
    }

    #[test]
    fn a_model_the_player_does_not_show_draws_nothing() {
        assert!(!Shown::default().draws(false));
    }
}
