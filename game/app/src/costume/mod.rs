//! Costumes: characters with a model of their own. Mario's actor runs as ever but is not drawn; the
//! costume is a parts model he hosts (`MR::createPartsModelNpc`, as the game makes an NPC's extra
//! models), whose joints are set from his right after J3D has posed them.

mod boo;
mod borrowed;
pub mod clear_ice;
mod hair;
mod leftovers;
mod looks;
mod pose;
pub mod registers;
mod rig;
mod shape;
mod skeleton;
pub mod textures;
mod turn;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_runtime::{Cpu, Mem, Ps};
use sb4_settings::{Character, ToadColour};

use crate::coop::matrix::{self, Mtx};
use crate::coop::{call, first_existing, is_ram, joints_of, model_of, ram_word, write_string};
use boo::Boo;
use borrowed::Helmet;
use rig::Rig;
use shape::Colours;
use skeleton::Skeleton;

pub use borrowed::is_replaced;
pub use boo::{hold_out, start_solid};
pub use looks::{show, show_boo, show_helmet, start};
pub use shape::shadow;

unsafe extern "Rust" {
    /// `MarioActor::initDrawAndModel(this)`.
    safe fn orig_fn_803bfec0(c: &mut Cpu);
    /// `MarioActor::draw(this)`: his body, face and hands.
    safe fn orig_fn_803b7cd0(c: &mut Cpu);
    /// `MarioActor::drawIndirectModel(this)`: him as ice.
    safe fn orig_fn_803c06c0(c: &mut Cpu);
    /// `MarioActor`: draws his shape through what is before him.
    safe fn orig_fn_803c0e60(c: &mut Cpu);
    /// `MarioFpView::start(this)`, `close(this)` and `forceClose(this)`: the first person view.
    safe fn orig_fn_803ebdc0(c: &mut Cpu);
    safe fn orig_fn_803ebff0(c: &mut Cpu);
    safe fn orig_fn_803ec0c0(c: &mut Cpu);
    /// `operator new(size)`, from the current heap.
    safe fn fn_80501850(c: &mut Cpu);
    /// `MR::createPartsModelNpc(host, name, archive, matrix)`.
    safe fn fn_80036790(c: &mut Cpu);
    /// `MR::invalidateHitSensors(actor)`.
    safe fn fn_80015690(c: &mut Cpu);
    /// `MR::initLightCtrl(actor)`.
    safe fn fn_800329e0(c: &mut Cpu);
    /// `MR::initShadowVolumeOval(actor, size)`.
    safe fn fn_80018b00(c: &mut Cpu);
    /// `MR::startBrk(actor, name)` and `MR::setBrkFrameAndStop(actor, frame)`.
    safe fn fn_8000a010(c: &mut Cpu);
    safe fn fn_80009bb0(c: &mut Cpu);
    /// `MR::hideModel(actor)`.
    safe fn fn_80034350(c: &mut Cpu);
}

/// `LiveActor`: its effects and its sounds, and whether it is hidden (u8).
const ACTOR_EFFECTS: u32 = 0x68;
const ACTOR_SOUNDS: u32 = 0x6C;
const ACTOR_HIDDEN: u32 = 0x74;
/// `MarioActor`: his Mario, his form (u16), and what else keeps him from being drawn (u8 each; the last is in what it points to).
const MARIO_INNER: u32 = 0x584;
const MARIO_MODE: u32 = 0x6F8;
const MARIO_HIDDEN: [u32; 3] = [0x769, 0x76A, 0x76B];
const MARIO_HIDDEN_ON_FOOT: u32 = 0x56E;
const MARIO_HIDDEN_BY: u32 = 0xF40;
/// `MarioActor`: whether something carries him (u8), and the model that casts his shadow.
const MARIO_RIDDEN: u32 = 0xE24;
const MARIO_SHADOW: u32 = 0xF04;
/// `Mario`: the way things fall, and the holder of what he is busy with.
const INNER_GRAVITY: u32 = 0x1D8;
const INNER_STATE: u32 = 0x980;
const STATE_NOW: u32 = 0x0C;
/// `J3DModel`: its base matrix; its matrix buffer, and in that which joints are sized (u8 each).
const MODEL_BASE_MTX: u32 = 0x24;
const MODEL_MTX_BUFFER: u32 = 0x84;
const BUFFER_SIZED: u32 = 0x04;
const MTX_SIZE: u32 = 0x30;

const FIRE: u16 = 2;
const BOO: u16 = 6;
const ROCK: u16 = 13;
const RIDES_YOSHI: u16 = 10;

/// What the costume's makers keep pointers to: its name, two files, an animation, and its shadow's size; and room to write a path.
const BLOCK_NAME: u32 = 0x00;
const BLOCK_FILES: [u32; 2] = [0x10, 0x30];
const BLOCK_ANIMATION: u32 = 0x50;
const BLOCK_SHADOW: u32 = 0x60;
const BLOCK_PATH: u32 = 0x70;
const BLOCK_SIZE: u32 = 0xB0;

struct Outfit {
    archive: &'static str,
    actor: u32,
    model: u32,
    /// Made once Mario's own joints are known.
    rig: Option<Rig>,
    /// Its joints when last worn, also where it is not drawn.
    joints: Vec<Mtx>,
}

/// The costume of this stage.
struct Worn {
    character: Character,
    size: f32,
    /// Toad's colour, where he is played.
    toad: ToadColour,
    /// The player's actor, his own model and its joints.
    mario: u32,
    marios_model: u32,
    marios_joints: Skeleton,
    /// The usual one, and the one worn with a Fire Flower.
    outfits: Vec<Outfit>,
    /// The model Mario's animations move now, his own or a form's, and where it stood when its joints were posed.
    posed_model: u32,
    posed_base: Option<Mtx>,
    shadow_hidden: bool,
    helmet: Helmet,
    boo: Option<Boo>,
}

static WORN: Mutex<Option<Worn>> = Mutex::new(None);
/// A costume is worn: J3D's every model asks.
static WEARING: AtomicBool = AtomicBool::new(false);
static FIRST_PERSON: AtomicBool = AtomicBool::new(false);

/// The scene is over, and its models with it.
pub fn forget(mem: Mem) {
    WEARING.store(false, Ordering::Release);
    FIRST_PERSON.store(false, Ordering::Relaxed);
    if let Some(mut boo) = WORN.lock().unwrap().take().and_then(|worn| worn.boo) {
        boo.untrim(mem);
    }
    borrowed::forget(mem);
    looks::forget(mem);
}

/// The character worn in this stage, if they have a costume.
pub fn character() -> Option<Character> {
    WEARING.load(Ordering::Acquire).then(|| WORN.lock().unwrap().as_ref().map(|worn| worn.character))?
}

/// Makes the chosen character's costume, while Mario makes his own models: none can be made later in a stage.
pub fn make(c: &mut Cpu, mario: u32) {
    forget(c.mem);
    let character = crate::character::chosen();
    let costumes = shape::costumes(character);
    let Some(marios_model) = model_of(c.mem, mario).filter(|_| !costumes.is_empty()) else { return };
    let block = call(c, fn_80501850, &[BLOCK_SIZE]);
    if block == 0 {
        return;
    }
    write_string(c.mem, block + BLOCK_NAME, "Costume");
    let found = costumes.iter().find(|costume| first_existing(c, block + BLOCK_PATH, &[costume.archive.to_string()]).is_some());
    let Some(costume) = found else {
        eprintln!("[costume] {} has no model in the game's files; Mario's is shown", character.label());
        return;
    };
    let mut outfits = Vec::new();
    for (archive, file) in [Some(costume.archive), costume.fire].into_iter().flatten().zip(BLOCK_FILES) {
        // The game's own people wear some of these archives too, and would be painted with ours.
        let Some(found) = first_existing(c, block + BLOCK_PATH, &[format!("Coop{archive}"), archive.to_string()]) else { continue };
        write_string(c.mem, block + file, &found);
        let actor = call(c, fn_80036790, &[mario, block + BLOCK_NAME, block + file, marios_model + MODEL_BASE_MTX]);
        let Some(model) = model_of(c.mem, actor) else { continue };
        prepare(c, actor);
        colour(c, actor, costume.colours, crate::character::toad_colour(), block + BLOCK_ANIMATION);
        outfits.push(Outfit { archive, actor, model, rig: None, joints: Vec::new() });
    }
    let Some(usual) = outfits.first().map(|outfit| outfit.actor) else { return };
    for (i, half) in shape::shadow(character).into_iter().enumerate() {
        c.mem.wf32(block + BLOCK_SHADOW + 4 * i as u32, half);
    }
    call(c, fn_80018b00, &[usual, block + BLOCK_SHADOW]);
    let boo = Boo::make(c, mario, character, block + BLOCK_NAME, marios_model + MODEL_BASE_MTX);
    *WORN.lock().unwrap() = Some(Worn {
        character,
        size: costume.size,
        toad: crate::character::toad_colour(),
        mario,
        marios_model,
        marios_joints: Skeleton::default(),
        outfits,
        posed_model: marios_model,
        posed_base: None,
        shadow_hidden: false,
        helmet: Helmet::default(),
        boo,
    });
}

/// It touches nothing (an NPC's sensors would push Mario) and has no effects or sounds, which follow
/// animations it never plays; the light areas light it as they do an NPC.
pub fn prepare(c: &mut Cpu, actor: u32) {
    call(c, fn_80015690, &[actor]);
    c.mem.w32(actor + ACTOR_EFFECTS, 0);
    c.mem.w32(actor + ACTOR_SOUNDS, 0);
    call(c, fn_800329e0, &[actor]);
}

/// Starts the colour animation of a costume's archive. Its name is written at `name`, where the actor keeps it.
pub fn start_colours(c: &mut Cpu, actor: u32, archive: &str, toad: ToadColour, name: u32) {
    colour(c, actor, shape::worn_as(archive).and_then(|worn| worn.colours), toad, name);
}

fn colour(c: &mut Cpu, actor: u32, colours: Option<Colours>, toad: ToadColour, name: u32) {
    let Some(colours) = colours else { return };
    let animation = match colours {
        Colours::Playing(animation) => animation,
        Colours::Toads => shape::TOAD_COLOURS,
    };
    write_string(c.mem, name, animation);
    call(c, fn_8000a010, &[actor, name]);
    if let Colours::Toads = colours {
        show_toad_colour(c, actor, toad);
    }
}

/// Whether a character has a model of their own.
pub fn has(character: Character) -> bool {
    !shape::costumes(character).is_empty()
}

/// The archives of a character's costume: the usual one and the one for a Fire Flower. None for the brothers.
pub fn archives(character: Character) -> Vec<String> {
    let first = shape::costumes(character).first().copied();
    first.into_iter().flat_map(|costume| [Some(costume.archive), costume.fire]).flatten().map(String::from).collect()
}

/// `actor` is of the game's Toad, whose colour animation runs.
pub fn show_toad_colour(c: &mut Cpu, actor: u32, colour: ToadColour) {
    c.f[1] = Ps::s(f64::from(shape::toad_frame(colour)));
    call(c, fn_80009bb0, &[actor]);
}

#[unsafe(no_mangle)]
pub fn hle_mario_models(c: &mut Cpu) {
    orig_fn_803bfec0(c);
    let mut worn = WORN.lock().unwrap();
    if let Some(costume) = worn.as_mut() {
        if costume.fit(c.mem).is_some() {
            WEARING.store(true, Ordering::Release);
        } else {
            eprintln!("[costume] the joints could not be read; Mario's own look");
            *worn = None;
        }
    }
}

impl Worn {
    fn fit(&mut self, mem: Mem) -> Option<()> {
        self.marios_joints = Skeleton::read(mem, self.marios_model)?;
        for outfit in &mut self.outfits {
            let rig = Rig::new(self.character, self.size, Skeleton::read(mem, outfit.model)?, &self.marios_joints);
            let following = rig.follows.iter().flatten().count();
            eprintln!("[costume] {}: {following} of {} joints follow Mario's", self.character.label(), rig.skeleton.len());
            outfit.rig = Some(rig);
        }
        Some(())
    }

    fn mode(&self, mem: Mem) -> u16 {
        mem.r16(self.mario + MARIO_MODE)
    }

    /// The outfit worn now; none as a Boo, nor as Rock Luigi.
    fn outfit(&self, mem: Mem) -> Option<usize> {
        match self.mode(mem) {
            BOO => None,
            ROCK if self.character == Character::PrincessLuigi => None,
            FIRE if self.outfits.len() > 1 => Some(1),
            _ => Some(0),
        }
    }

    /// Whether the game draws Mario at all now.
    fn is_shown(&self, mem: Mem) -> bool {
        let set = |at: u32| mem.r8(self.mario + at) != 0;
        if FIRST_PERSON.load(Ordering::Relaxed) || set(ACTOR_HIDDEN) || MARIO_HIDDEN.into_iter().any(set) {
            return false;
        }
        let hidden_by = ram_word(mem, self.mario + MARIO_HIDDEN_BY).is_some_and(|by| mem.r8(by) != 0);
        self.mode(mem) == RIDES_YOSHI || !(hidden_by || set(MARIO_HIDDEN_ON_FOOT))
    }

    /// The model Mario's animations move: his own, or a form's with the same joints.
    fn moved_model(&self, mem: Mem) -> u32 {
        let joints = |model: u32| joints_of(mem, model).map(|(_, count)| count);
        model_of(mem, self.mario).filter(|&model| joints(model) == Some(self.marios_joints.len())).unwrap_or(self.marios_model)
    }

    fn pose(&mut self, mem: Mem, outfit: usize) -> Option<Vec<Mtx>> {
        let model = self.moved_model(mem);
        if model != self.posed_model {
            (self.posed_model, self.posed_base, self.helmet) = (model, None, Helmet::default());
        }
        let (at, count) = joints_of(mem, model)?;
        let base = matrix::read(mem, model + MODEL_BASE_MTX);
        // A costume can come before Mario in a frame: his joints are then still where his model last stood.
        let back = matrix::inverse(&self.posed_base.unwrap_or(base))?;
        let joints: Vec<Mtx> = (0..count).map(|i| matrix::mul(&back, &self.helmet.marios_joint(i).unwrap_or_else(|| matrix::read(mem, at + MTX_SIZE * i as u32)))).collect();
        let inner = ram_word(mem, self.mario + MARIO_INNER).filter(|&inner| is_ram(inner, INNER_STATE + 4))?;
        let busy = ram_word(mem, inner + INNER_STATE).is_some_and(|state| mem.r32(state + STATE_NOW) != 0);
        let mario = pose::Mario {
            skeleton: &self.marios_joints,
            joints: &joints,
            base,
            gravity: std::array::from_fn(|i| mem.rf32(inner + INNER_GRAVITY + 4 * i as u32)),
            on_his_own: !busy && mem.r8(self.mario + MARIO_RIDDEN) == 0,
        };
        Some(self.outfits[outfit].rig.as_mut()?.pose(&mario))
    }
}

impl Worn {
    fn seen_boo(&self, mem: Mem) -> Option<(&Boo, boo::Seen)> {
        let boo = self.boo.as_ref()?;
        Some((boo, boo.seen(mem, self.mode(mem) == BOO, FIRST_PERSON.load(Ordering::Relaxed))))
    }

    fn pose_boo(&mut self, mem: Mem, model: u32) -> bool {
        let Some((_, seen)) = self.seen_boo(mem) else { return false };
        self.boo.as_mut().is_some_and(|boo| boo.posed(mem, model, seen))
    }

    fn boo_wears(&mut self, mem: Mem, costume: u32) -> bool {
        let is_boo = self.mode(mem) == BOO;
        self.boo.as_mut().is_some_and(|boo| boo.trim(mem, costume, is_boo))
    }

    fn accessory_joints(&self, mem: Mem) -> Option<Vec<Mtx>> {
        let (boo, seen) = self.seen_boo(mem)?;
        boo.accessory_joints(seen, &self.outfits[0].rig.as_ref()?.skeleton)
    }

    /// An outfit's joints where it is seen. They are kept for the other players where it is worn and not seen.
    fn pose_outfit(&mut self, mem: Mem, outfit: usize) -> Option<Vec<Mtx>> {
        let joints = if self.outfit(mem) == Some(outfit) { self.pose(mem, outfit)? } else { return None };
        self.outfits[outfit].joints.clone_from(&joints);
        self.fit_helmet(outfit, &joints);
        let worn = &self.outfits[outfit];
        show(mem, worn.model, worn.actor, worn.archive, self.mode(mem));
        self.is_shown(mem).then_some(joints)
    }
}

/// J3D has posed `model`: a costume's joints are set from Mario's, or shrunk to nothing where it is not shown,
/// and it takes the colours of his power-up.
pub fn posed(mem: Mem, model: u32) {
    if !WEARING.load(Ordering::Acquire) {
        return;
    }
    let mut worn = WORN.lock().unwrap();
    let Some(worn) = worn.as_mut() else { return };
    if worn.pose_boo(mem, model) {
        return;
    }
    if model == worn.posed_model {
        worn.posed_base = Some(matrix::read(mem, model + MODEL_BASE_MTX));
        worn.place_helmet(mem);
        return;
    }
    let Some(outfit) = worn.outfits.iter().position(|outfit| outfit.model == model) else { return };
    let joints = if outfit == 0 && worn.boo_wears(mem, model) {
        show(mem, model, worn.outfits[0].actor, worn.outfits[0].archive, 0);
        worn.accessory_joints(mem)
    } else {
        worn.pose_outfit(mem, outfit)
    };
    let Some((at, count)) = joints_of(mem, model) else { return };
    for i in 0..count {
        matrix::write(mem, at + MTX_SIZE * i as u32, &joints.as_ref().map_or([0.0; 12], |joints| joints[i]));
    }
    unsize(mem, model, count);
}

/// J3D takes none of a model's joints for sized.
pub fn unsize(mem: Mem, model: u32, count: usize) {
    let sized = ram_word(mem, model + MODEL_MTX_BUFFER).and_then(|buffer| ram_word(mem, buffer + BUFFER_SIZED));
    if let Some(sized) = sized.filter(|&sized| is_ram(sized, count as u32)) {
        (0..count as u32).for_each(|i| mem.w8(sized + i, 0));
    }
}

/// The model worn now, its archive and its joints in the world, for the other players.
pub fn sent(mem: Mem) -> Option<(u32, &'static str, Vec<Mtx>)> {
    if !WEARING.load(Ordering::Acquire) {
        return None;
    }
    let worn = WORN.lock().unwrap();
    let worn = worn.as_ref()?;
    let outfit = &worn.outfits[worn.outfit(mem)?];
    (!outfit.joints.is_empty()).then(|| (outfit.model, outfit.archive, outfit.joints.clone()))
}

/// What a Boo wears, and the princess who is one: each model and its archive, for the other players.
pub fn sent_with_boo(mem: Mem) -> Vec<(u32, &'static str)> {
    if !WEARING.load(Ordering::Acquire) {
        return Vec::new();
    }
    let worn = WORN.lock().unwrap();
    let Some((worn, boo)) = worn.as_ref().and_then(|worn| Some((worn, worn.boo.as_ref()?))) else { return Vec::new() };
    let piece = worn.outfits.first().filter(|_| boo.wears_costume() && worn.mode(mem) == BOO).map(|outfit| (outfit.model, outfit.archive));
    boo.sent().chain(piece).collect()
}

/// The suit of Mario's that the costume wears a piece of now.
pub fn borrowed(mem: Mem) -> Option<u32> {
    if !WEARING.load(Ordering::Acquire) {
        return None;
    }
    WORN.lock().unwrap().as_ref()?.borrows(mem)
}

/// Mario has updated: his own shadow gives way to the costume's.
pub fn follow(c: &mut Cpu, mario: u32) {
    registers::next_frame();
    if !WEARING.load(Ordering::Acquire) {
        return;
    }
    let first = WORN.lock().unwrap().as_mut().is_some_and(|worn| worn.mario == mario && !std::mem::replace(&mut worn.shadow_hidden, true));
    if let Some(shadow) = ram_word(c.mem, mario + MARIO_SHADOW).filter(|_| first) {
        call(c, fn_80034350, &[shadow]);
    }
    follow_toad_colour(c);
}

fn follow_toad_colour(c: &mut Cpu) {
    let toad = crate::character::toad_colour();
    let actors: Vec<u32> = match WORN.lock().unwrap().as_mut() {
        Some(worn) if worn.character == Character::Toad && worn.toad != toad => {
            worn.toad = toad;
            worn.outfits.iter().map(|outfit| outfit.actor).collect()
        }
        _ => return,
    };
    for actor in actors {
        show_toad_colour(c, actor, toad);
    }
}

/// Whether a costume is drawn in Mario's place, or a Boo is.
fn worn_by(mem: Mem, mario: u32) -> bool {
    let hidden = |worn: &Worn| worn.mario == mario && (worn.outfit(mem).is_some() || worn.mode(mem) == BOO);
    WEARING.load(Ordering::Acquire) && WORN.lock().unwrap().as_ref().is_some_and(hidden)
}

#[unsafe(no_mangle)]
pub fn hle_mario_drawn(c: &mut Cpu) {
    if crate::yoshi::hides(c.mem, c.r[3]) {
        return;
    }
    if !worn_by(c.mem, c.r[3]) || borrowed(c.mem).is_some() {
        orig_fn_803b7cd0(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_mario_ice_drawn(c: &mut Cpu) {
    if !worn_by(c.mem, c.r[3]) && !crate::yoshi::hides(c.mem, c.r[3]) {
        orig_fn_803c06c0(c);
    }
}

/// Yoshi has a shape of his own.
#[unsafe(no_mangle)]
pub fn hle_mario_outline_drawn(c: &mut Cpu) {
    if !crate::yoshi::hides(c.mem, c.r[3]) {
        orig_fn_803c0e60(c);
    }
}

/// The camera is in Mario's head then, which a costume would fill.
#[unsafe(no_mangle)]
pub fn hle_first_person_start(c: &mut Cpu) {
    FIRST_PERSON.store(true, Ordering::Relaxed);
    orig_fn_803ebdc0(c);
}

#[unsafe(no_mangle)]
pub fn hle_first_person_close(c: &mut Cpu) {
    FIRST_PERSON.store(false, Ordering::Relaxed);
    orig_fn_803ebff0(c);
}

#[unsafe(no_mangle)]
pub fn hle_first_person_force_close(c: &mut Cpu) {
    FIRST_PERSON.store(false, Ordering::Relaxed);
    orig_fn_803ec0c0(c);
}
