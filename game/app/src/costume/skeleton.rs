//! A model's joints as they are at rest, read from the game's memory.

use sb4_runtime::Mem;

use crate::coop::matrix::{self, Mtx};
use crate::coop::{is_ram, ram_word, read_string};

/// `J3DModel`: its data.
const MODEL_DATA: u32 = 0x04;
/// `J3DModelData`: its joints, their count (u16) and their names.
const DATA_JOINTS: u32 = 0x28;
const DATA_JOINT_COUNT: u32 = 0x2C;
const DATA_JOINT_NAMES: u32 = 0x54;
/// `JUTNameTab`: the table from the file; in it, 4 bytes a name after the first 4: a hash, then where its text is.
const NAME_TABLE: u32 = 0x04;
/// `J3DJoint`: its first child, the next child of its parent, its number (u16), and its size, turn (s16) and place.
const JOINT_CHILD: u32 = 0x0C;
const JOINT_NEXT: u32 = 0x10;
const JOINT_NUMBER: u32 = 0x14;
const JOINT_SIZE: u32 = 0x18;
const JOINT_TURN: u32 = 0x24;
const JOINT_PLACE: u32 = 0x2C;
const JOINT_END: u32 = 0x38;
const MOST_JOINTS: usize = 256;

#[derive(Debug, Default)]
pub struct Skeleton {
    pub names: Vec<String>,
    /// A parent comes before its children.
    pub parents: Vec<Option<usize>>,
    /// Each joint relative to its parent.
    pub local: Vec<Mtx>,
    /// Each joint relative to the model.
    pub rest: Vec<Mtx>,
}

impl Skeleton {
    pub fn read(mem: Mem, model: u32) -> Option<Skeleton> {
        let data = ram_word(mem, model + MODEL_DATA)?;
        let joints = ram_word(mem, data + DATA_JOINTS)?;
        let names = ram_word(mem, ram_word(mem, data + DATA_JOINT_NAMES)? + NAME_TABLE)?;
        let count = usize::from(mem.r16(data + DATA_JOINT_COUNT)).min(MOST_JOINTS);
        let mut skeleton = Skeleton { parents: vec![None; count], ..Skeleton::default() };
        for i in 0..count {
            let joint = ram_word(mem, joints + 4 * i as u32).filter(|&joint| is_ram(joint, JOINT_END))?;
            let children = std::iter::successors(ram_word(mem, joint + JOINT_CHILD), |&child| ram_word(mem, child + JOINT_NEXT));
            for child in children.take(count).map(|child| usize::from(mem.r16(child + JOINT_NUMBER))) {
                if child > i && child < count {
                    skeleton.parents[child] = Some(i);
                }
            }
            let text = names + u32::from(mem.r16(names + 4 + 4 * i as u32 + 2));
            skeleton.names.push(read_string(mem, text, 31));
            skeleton.local.push(at_rest(
                std::array::from_fn(|k| mem.rf32(joint + JOINT_SIZE + 4 * k as u32)),
                std::array::from_fn(|k| mem.r16(joint + JOINT_TURN + 2 * k as u32) as i16),
                std::array::from_fn(|k| mem.rf32(joint + JOINT_PLACE + 4 * k as u32)),
            ));
        }
        skeleton.set_rest();
        Some(skeleton)
    }

    pub fn set_rest(&mut self) {
        self.rest.clear();
        for (local, parent) in self.local.iter().zip(&self.parents) {
            let rest = parent.map_or(*local, |parent| matrix::mul(&self.rest[parent], local));
            self.rest.push(rest);
        }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn joint(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }

    /// The joint and those above it, nearest first.
    pub fn upwards(&self, joint: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(joint), |&joint| self.parents[joint])
    }

    /// Whether `joint` is `top` or hangs from it.
    pub fn is_under(&self, joint: usize, top: usize) -> bool {
        self.upwards(joint).any(|above| above == top)
    }

    /// The lowest joint that both hang from.
    pub fn above_both(&self, a: usize, b: usize) -> Option<usize> {
        self.upwards(a).find(|&above| self.is_under(b, above))
    }
}

/// J3D sizes a joint, turns it about x, then y, then z, and moves it.
fn at_rest(size: [f32; 3], turn: [i16; 3], place: [f32; 3]) -> Mtx {
    let [(sx, cx), (sy, cy), (sz, cz)] = turn.map(|angle| (f32::from(angle) * std::f32::consts::PI / 32768.0).sin_cos());
    let turned = [
        [cy * cz, sx * sy * cz - cx * sz, cx * sy * cz + sx * sz],
        [cy * sz, sx * sy * sz + cx * cz, cx * sy * sz - sx * cz],
        [-sy, sx * cy, cx * cy],
    ];
    std::array::from_fn(|i| if i % 4 == 3 { place[i / 4] } else { turned[i / 4][i % 4] * size[i % 4] })
}
