//! A costume's wearer as a Boo. The game shows Mario's Boo, and the character's own things are put on it: a crown with
//! the princess's hair, Wario's and Waluigi's brows and moustache, Toad's cap or the Chimp's glasses. A princess is
//! the enemies' Boo, posed from Mario's.

use sb4_coop::archives;
use sb4_cosmic_ui::boo_looks::is_princess;
use sb4_runtime::{Cpu, Mem, Ps};
use sb4_settings::Character;

use super::hair::Hair;
use super::skeleton::Skeleton;
use super::{MTX_SIZE, fn_80009bb0, fn_80036790, fn_80501850, fn_8000a010, looks, prepare, turn};
use crate::coop::matrix::{self, Mtx};
use crate::coop::{MODEL_DATA, call, first_existing, joints_of, model_of, poses, ram_word, write_string};

/// `MarioActor`: the holder of the Boo he is.
const MARIO_BOO_HOLDER: u32 = 0xE98;
/// `LiveActor`: its model manager; in that, what plays its colour animation, and in that the frame.
const ACTOR_MODEL_MANAGER: u32 = 0x54;
const MANAGER_COLOURS: u32 = 0x04;
const COLOURS_FRAME: u32 = 0x1C;

/// The joints of Mario's and Luigi's Boo.
const CAP: usize = 7;
const MOUSTACHE: [usize; 4] = [11, 12, 13, 14];
const BROWS: [usize; 2] = [15, 16];
const NOSE: usize = 17;
const BOO_JOINTS: usize = 19;
const ROOT: &str = "SklRoot";

/// The colour animation that the enemies' Boo fades with; solid at its first frame, gone at its ninth.
const FADE: &str = "Erase";
const FADED: f32 = 9.0;
/// Crowns and caps have no fade of their own, and go halfway.
const HALF_FADED: f32 = 4.0;
const CROWN_SIZE: f32 = 1.7;
const CROWN_UP: f32 = 4.0;

/// The matrix the crown follows, then its file and that of the princess's Boo, an animation's name, and room to write a path.
const BLOCK_CROWN_FILE: u32 = 0x30;
const BLOCK_BOO_FILE: u32 = 0x50;
const BLOCK_ANIMATION: u32 = 0x70;
const BLOCK_PATH: u32 = 0x80;
const BLOCK_SIZE: u32 = 0xC0;

/// A piece of the costume that the Boo wears.
struct Accessory {
    joint: &'static str,
    materials: &'static [&'static str],
    size: f32,
    /// The point of the joint that goes to `place` on the Boo's cap.
    centre: [f32; 3],
    place: [f32; 3],
    /// How far another player's is held out of the Boo's face, which would hide it.
    held_out: f32,
}

const TOADS_CAP: Accessory =
    Accessory { joint: "head", materials: &["Clothes_v"], size: 2.0, centre: [0.0, 9.7, -8.3], place: [0.0, -22.0, 4.0], held_out: 0.0 };
const CHIMPS_GLASSES: Accessory = Accessory {
    joint: "Head",
    materials: &["ScoreAttackManFrame_v", "ScoreAttackManGlass_v"],
    size: 1.4,
    centre: [37.5, 0.0, 17.9],
    place: [0.0, -50.0, 68.0],
    held_out: 8.0,
};

fn accessory(character: Character) -> Option<&'static Accessory> {
    match character {
        Character::Toad => Some(&TOADS_CAP),
        Character::Chimp => Some(&CHIMPS_GLASSES),
        _ => None,
    }
}

/// The model with a crown and hair, or a face.
fn crown(character: Character) -> Option<&'static str> {
    Some(match character {
        Character::Peach => "PeachCrown",
        Character::Daisy => "DaisyCrown",
        Character::Rosalina => "RosettaCrown",
        Character::Wario => "WarioFace",
        Character::Waluigi => "WaluigiFace",
        _ => return None,
    })
}

struct Worn {
    archive: &'static str,
    actor: u32,
    model: u32,
}

pub struct Boo {
    character: Character,
    mario: u32,
    crown: Option<Worn>,
    crowns_place: u32,
    princess: Option<Worn>,
    princess_rest: Skeleton,
    hair: Hair,
    /// Mario's Boo, once he has it, and its joints when last posed.
    body: Option<u32>,
    rest: Skeleton,
    joints: Vec<Mtx>,
    /// The shapes of the costume hidden while the Boo wears a piece of it.
    hidden: Vec<u32>,
}

/// How the Boo is seen in this frame.
#[derive(Clone, Copy)]
pub struct Seen {
    pub shown: bool,
    fade: f32,
}

impl Boo {
    /// Its models, made with the costume's. `base` is the matrix Mario's model follows.
    pub fn make(c: &mut Cpu, mario: u32, character: Character, name: u32, base: u32) -> Option<Boo> {
        let block = call(c, fn_80501850, &[BLOCK_SIZE]);
        if block == 0 {
            return None;
        }
        // Nothing is seen until a Boo places it.
        matrix::write(c.mem, block, &[0.0; 12]);
        let worn = |c: &mut Cpu, archive: &'static str, names: &[String], file: u32, follows: u32| {
            let found = first_existing(c, block + BLOCK_PATH, names)?;
            write_string(c.mem, file, &found);
            let actor = call(c, fn_80036790, &[mario, name, file, follows]);
            let model = model_of(c.mem, actor)?;
            prepare(c, actor);
            Some(Worn { archive, actor, model })
        };
        let crown = crown(character).and_then(|archive| worn(c, archive, &[archive.to_string()], block + BLOCK_CROWN_FILE, block));
        let boos = [format!("Coop{}", archives::ENEMY_BOO)];
        let princess = is_princess(character).then(|| worn(c, archives::ENEMY_BOO, &boos, block + BLOCK_BOO_FILE, base)).flatten();
        if let Some(princess) = &princess {
            start_solid(c, princess.actor, block + BLOCK_ANIMATION);
            looks::show_boo(c.mem, princess.model, character);
        }
        let princess_rest = princess.as_ref().and_then(|boo| Skeleton::read(c.mem, boo.model)).unwrap_or_default();
        Some(Boo {
            character,
            mario,
            crown,
            crowns_place: block,
            princess,
            princess_rest,
            hair: Hair::new(character),
            body: None,
            rest: Skeleton::default(),
            joints: Vec::new(),
            hidden: Vec::new(),
        })
    }

    pub fn seen(&self, mem: Mem, is_boo: bool, first_person: bool) -> Seen {
        let actor = || ram_word(mem, ram_word(mem, self.mario + MARIO_BOO_HOLDER)?);
        let frame = if is_boo { actor().and_then(|actor| fade_at(mem, actor)) } else { None };
        Seen { shown: is_boo && !first_person, fade: frame.map_or(0.0, |at| mem.rf32(at).clamp(0.0, FADED)) }
    }

    /// J3D has posed `model`. Whether it is one of the Boo's.
    pub fn posed(&mut self, mem: Mem, model: u32, seen: Seen) -> bool {
        if self.body.is_none() {
            self.find_body(mem);
        }
        match model {
            _ if Some(model) == self.body => self.dress(mem, model),
            _ if self.princess.as_ref().is_some_and(|boo| boo.model == model) => self.pose_princess(mem, model, seen),
            _ if self.crown.as_ref().is_some_and(|crown| crown.model == model) => self.pose_crown(mem, model, seen),
            _ => return false,
        }
        true
    }

    fn find_body(&mut self, mem: Mem) {
        let body = || model_of(mem, ram_word(mem, ram_word(mem, self.mario + MARIO_BOO_HOLDER)?)?);
        let found = body().and_then(|model| Some((model, Skeleton::read(mem, model)?)));
        if let Some((model, rest)) = found.filter(|(_, rest)| rest.len() == BOO_JOINTS) {
            looks::show_boo(mem, model, self.character);
            (self.body, self.rest) = (Some(model), rest);
        }
    }

    /// Mario's cap, moustache and brows make room for the character's own things.
    fn dress(&mut self, mem: Mem, model: u32) {
        let Some((at, BOO_JOINTS)) = joints_of(mem, model) else { return };
        let place = |joint: usize| at + MTX_SIZE * joint as u32;
        self.joints = (0..BOO_JOINTS).map(|joint| matrix::read(mem, place(joint))).collect();
        let cap = self.joints[CAP];
        let own_face = matches!(self.character, Character::Wario | Character::Waluigi);
        let gone: Vec<usize> = match () {
            _ if self.princess.is_some() => (0..BOO_JOINTS).collect(),
            _ if own_face => MOUSTACHE.into_iter().chain(BROWS).collect(),
            _ if is_princess(self.character) || accessory(self.character).is_some() => MOUSTACHE.into_iter().chain([CAP]).collect(),
            _ => Vec::new(),
        };
        for joint in gone {
            matrix::write(mem, place(joint), &matrix::collapsed(&self.joints[joint]));
        }
        // Along his nose, across it, and down.
        let nose = match self.character {
            Character::Wario => Some([1.25, 1.4, 1.4]),
            Character::Waluigi => Some([1.7, 0.6, 1.45]),
            _ => None,
        };
        if let Some(size) = nose {
            matrix::write(mem, place(NOSE), &sized(&self.joints[NOSE], size));
        }
        if self.crown.is_some() {
            // A face stays on when the cap is thrown off.
            let on = if own_face { self.cap_at_rest().unwrap_or(cap) } else { cap };
            let mut on_cap = sized(&on, [CROWN_SIZE; 3]);
            (0..3).for_each(|row| on_cap[4 * row + 3] += on[4 * row + 1] * CROWN_UP);
            matrix::write(mem, self.crowns_place, &on_cap);
        }
    }

    /// Where the cap would be if it sat on the head as it does at rest.
    fn cap_at_rest(&self) -> Option<Mtx> {
        let head = self.rest.parents[NOSE]?;
        let from_head = matrix::mul(&matrix::inverse(&self.rest.rest[head])?, &self.rest.rest[CAP]);
        Some(matrix::mul(&self.joints[head], &from_head))
    }

    /// Each of her joints turns as the one of that name on Mario's Boo does, the two bodies laid on each other.
    fn pose_princess(&self, mem: Mem, model: u32, seen: Seen) {
        if let Some(frame) = self.princess.as_ref().and_then(|boo| fade_at(mem, boo.actor)) {
            mem.wf32(frame, seen.fade);
        }
        let Some((at, count)) = joints_of(mem, model) else { return };
        let posed = || {
            let (root, hers) = (self.rest.joint(ROOT)?, self.princess_rest.joint(ROOT)?);
            let apart = turn::between(turn::place(&self.princess_rest.rest[hers]), turn::place(&self.rest.rest[root]));
            Some((matrix::collapsed(self.joints.get(root)?), moved(apart)))
        };
        let posed = posed().filter(|_| seen.shown && count == self.princess_rest.len());
        for joint in 0..count {
            let place = posed.map_or([0.0; 12], |(nowhere, apart)| self.princess_joint(joint, &apart).unwrap_or(nowhere));
            matrix::write(mem, at + MTX_SIZE * joint as u32, &place);
        }
    }

    fn princess_joint(&self, joint: usize, apart: &Mtx) -> Option<Mtx> {
        let marios = self.rest.joint(&self.princess_rest.names[joint])?;
        let turned = matrix::mul(&self.joints[marios], &matrix::inverse(&self.rest.rest[marios])?);
        Some(matrix::mul(&turned, &matrix::mul(apart, &self.princess_rest.rest[joint])))
    }

    fn pose_crown(&mut self, mem: Mem, model: u32, seen: Seen) {
        let Some((at, count)) = joints_of(mem, model) else { return };
        if !seen.shown || seen.fade > HALF_FADED {
            (0..count as u32).for_each(|i| matrix::write(mem, at + MTX_SIZE * i, &[0.0; 12]));
            self.hair.rest();
        } else if count > 1 {
            let hair = self.hair.swing(&matrix::read(mem, at), &matrix::read(mem, at + MTX_SIZE));
            matrix::write(mem, at + MTX_SIZE, &hair);
        }
    }

    /// The joints of the costume when the Boo wears a piece of it: all but that piece's are shrunk to nothing.
    pub fn accessory_joints(&self, seen: Seen, skeleton: &Skeleton) -> Option<Vec<Mtx>> {
        let accessory = accessory(self.character).filter(|_| seen.shown && seen.fade <= HALF_FADED)?;
        let (worn, cap) = (skeleton.joint(accessory.joint)?, self.joints.get(CAP)?);
        let placed = turn::chain(&[
            cap,
            &moved(accessory.place),
            &sized(&moved([0.0; 3]), [accessory.size; 3]),
            &turn::of(&skeleton.rest[worn]),
            &moved(accessory.centre.map(|c| -c)),
        ]);
        Some((0..skeleton.len()).map(|joint| if joint == worn { placed } else { matrix::collapsed(&placed) }).collect())
    }

    /// Whether the Boo wears a piece of the costume; the rest of it is hidden then, and shown again after.
    pub fn trim(&mut self, mem: Mem, costume: u32, is_boo: bool) -> bool {
        let accessory = accessory(self.character).filter(|_| is_boo);
        match accessory {
            Some(accessory) if self.hidden.is_empty() => {
                self.hidden = ram_word(mem, costume + MODEL_DATA).map(|data| poses::leave_only(mem, data, accessory.materials)).unwrap_or_default();
            }
            Some(_) => {}
            None => self.untrim(mem),
        }
        accessory.is_some()
    }

    pub fn untrim(&mut self, mem: Mem) {
        poses::unhide(mem, std::mem::take(&mut self.hidden));
    }

    /// What is seen besides Mario's Boo and the costume, for the other players.
    pub fn sent(&self) -> impl Iterator<Item = (u32, &'static str)> + '_ {
        [&self.crown, &self.princess].into_iter().flatten().map(|worn| (worn.model, worn.archive))
    }

    pub fn wears_costume(&self) -> bool {
        accessory(self.character).is_some()
    }
}

/// Where the frame of an actor's colour animation is.
fn fade_at(mem: Mem, actor: u32) -> Option<u32> {
    Some(ram_word(mem, ram_word(mem, actor + ACTOR_MODEL_MANAGER)? + MANAGER_COLOURS)? + COLOURS_FRAME)
}

/// The enemies' Boo cannot be seen until its fade is at the start. The animation's name is written at `name`, where the actor keeps it.
pub fn start_solid(c: &mut Cpu, actor: u32, name: u32) {
    write_string(c.mem, name, FADE);
    call(c, fn_8000a010, &[actor, name]);
    c.f[1] = Ps::s(0.0);
    call(c, fn_80009bb0, &[actor]);
}

/// Holds another player's Boo accessory out of the Boo's face. `joints` are those of the costume `archive` of `model`.
pub fn hold_out(mem: Mem, model: u32, archive: &str, joints: &mut [Mtx]) {
    let accessory = super::shape::worn_as(archive).and_then(|worn| accessory(worn.character)).filter(|worn| worn.held_out > 0.0);
    let Some(accessory) = accessory else { return };
    let joint = ram_word(mem, model + MODEL_DATA).and_then(|data| poses::joint_named(mem, data, accessory.joint));
    if let Some(joint) = joint.and_then(|joint| joints.get_mut(joint as usize)) {
        *joint = matrix::mul(joint, &moved([0.0, 0.0, accessory.held_out]));
    }
}

fn moved([x, y, z]: [f32; 3]) -> Mtx {
    [1.0, 0.0, 0.0, x, 0.0, 1.0, 0.0, y, 0.0, 0.0, 1.0, z]
}

fn sized(m: &Mtx, size: [f32; 3]) -> Mtx {
    std::array::from_fn(|i| if i % 4 == 3 { m[i] } else { m[i] * size[i % 4] })
}
