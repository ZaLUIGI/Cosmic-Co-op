//! Which of Mario's joints each joint of a costume follows, and how.

use sb4_settings::Character;

use super::shape::{self, Link};
use super::skeleton::Skeleton;
use super::turn;
use crate::coop::matrix::Mtx;

/// Mario's hands roll freely on his wrists, being models of their own: a costume's would twist its forearm.
const HAND_SHARE: f32 = 0.35;

/// The joint both the legs and the spine hang from, which carries the body's movement.
#[derive(Debug, PartialEq)]
pub struct Pelvis {
    pub joint: usize,
    pub marios: usize,
    /// How high it is, Mario's 1.
    pub height: f32,
}

/// A joint of the hair, which swings behind the head.
#[derive(Clone, Debug, Default)]
pub struct Hair {
    /// Where its end is from it.
    pub end: [f32; 3],
    /// Its end's place and speed in the world, once it has been drawn.
    pub now: Option<([f32; 3], [f32; 3])>,
}

#[derive(Debug)]
pub struct Rig {
    pub character: Character,
    pub size: f32,
    pub skeleton: Skeleton,
    /// By joint: Mario's that it follows, and the share it takes of that joint's own turn.
    pub follows: Vec<Option<usize>>,
    pub shares: Vec<f32>,
    /// By joint: the turn that points its bone at rest the way Mario's points.
    pub straighten: Vec<Mtx>,
    pub hair: Vec<Option<Hair>>,
    pub pelvis: Option<Pelvis>,
    /// By joint: the side of the arm it is on, 0 for the one on +x.
    pub arm: Vec<Option<usize>>,
    /// Mario's upper arm and forearm on each side, and his chest.
    pub marios_arms: [Option<(usize, usize)>; 2],
    pub marios_chest: Option<usize>,
    pub marios_joints: bool,
}

impl Rig {
    pub fn new(character: Character, size: f32, skeleton: Skeleton, mario: &Skeleton) -> Rig {
        let marios_joints = mario.names.iter().all(|name| skeleton.joint(name).is_some());
        let links = shape::links(character, marios_joints);
        let (mut follows, shares): (Vec<_>, Vec<_>) = skeleton.names.iter().map(|name| followed(name, &links, mario)).unzip();
        let pelvis = pelvis(&skeleton, mario, &follows);
        if let Some(pelvis) = &pelvis {
            follows[pelvis.joint] = Some(pelvis.marios);
        }
        let marios_arms = arms(mario);
        let arm_of = |marios: usize| (0..2).find(|&side| marios_arms[side].is_some_and(|(upper, _)| mario.is_under(marios, upper)));
        Rig {
            character,
            size,
            straighten: straighten(&skeleton, mario, &follows, pelvis.as_ref()),
            hair: hair(&skeleton, mario),
            arm: follows.iter().map(|marios| marios.and_then(arm_of)).collect(),
            marios_chest: mario.joint("Spine2"),
            skeleton,
            follows,
            shares,
            pelvis,
            marios_arms,
            marios_joints,
        }
    }
}

fn followed(name: &str, links: &[Link], mario: &Skeleton) -> (Option<usize>, f32) {
    if let Some(link) = links.iter().find(|link| link.joint == name) {
        return (mario.joint(link.marios), link.share);
    }
    let share = if matches!(name, "HandL" | "HandR") { HAND_SHARE } else { 1.0 };
    (mario.joint(name), share)
}

fn pelvis(skeleton: &Skeleton, mario: &Skeleton, follows: &[Option<usize>]) -> Option<Pelvis> {
    let (leg, spine) = (mario.joint("LegL1")?, mario.joint("Spine1")?);
    let first_under = |top: usize| follows.iter().position(|marios| marios.is_some_and(|marios| mario.is_under(marios, top)));
    let joint = skeleton.above_both(first_under(leg)?, first_under(spine)?)?;
    let marios = mario.above_both(leg, spine)?;
    let [height, marios_height] = [skeleton.rest[joint][7], mario.rest[marios][7]];
    (height > 1.0 && marios_height > 1.0).then(|| Pelvis { joint, marios, height: height / marios_height })
}

/// Mario's upper arm and forearm on each side, the one on +x first.
fn arms(mario: &Skeleton) -> [Option<(usize, usize)>; 2] {
    let mut arms = [None; 2];
    for (upper, fore) in [("ArmL1", "ArmL2"), ("ArmR1", "ArmR2")] {
        if let (Some(upper), Some(fore)) = (mario.joint(upper), mario.joint(fore)) {
            arms[usize::from(mario.rest[upper][3] < 0.0)] = Some((upper, fore));
        }
    }
    arms
}

fn hair(skeleton: &Skeleton, mario: &Skeleton) -> Vec<Option<Hair>> {
    let swings = |joint: usize| {
        let name = &skeleton.names[joint];
        if !name.contains("Hair") || mario.joint(name).is_some() {
            return None;
        }
        // The last of a strand is as long as the one above it.
        let next = skeleton.parents.iter().position(|parent| *parent == Some(joint)).unwrap_or(joint);
        Some(Hair { end: turn::place(&skeleton.local[next]), now: None })
    };
    (0..skeleton.len()).map(swings).collect()
}

/// A model may be made with its arms held out where Mario's hang. A joint with nothing below it to
/// point at goes on as its parent does.
fn straighten(skeleton: &Skeleton, mario: &Skeleton, follows: &[Option<usize>], pelvis: Option<&Pelvis>) -> Vec<Mtx> {
    let mut turns: Vec<Mtx> = Vec::new();
    for (joint, marios) in follows.iter().enumerate() {
        let parents = skeleton.parents[joint].map_or(turn::NONE, |parent| turns[parent]);
        let Some(marios) = *marios else {
            turns.push(parents);
            continue;
        };
        // Where Mario's body branches, pointing at one of the branches would tilt the whole of it.
        let branches = mario.parents.iter().filter(|parent| **parent == Some(marios)).count() >= 2;
        if branches || pelvis.is_some_and(|pelvis| pelvis.joint == joint) {
            turns.push(turn::NONE);
            continue;
        }
        let below = (joint + 1..skeleton.len())
            .filter(|&lower| skeleton.is_under(lower, joint))
            .find_map(|lower| Some((lower, follows[lower].filter(|&f| f != marios && mario.is_under(f, marios))?)));
        turns.push(below.map_or(parents, |(lower, marios_lower)| {
            let bone = turn::between(turn::place(&skeleton.rest[joint]), turn::place(&skeleton.rest[lower]));
            let marios_bone = turn::between(turn::place(&mario.rest[marios]), turn::place(&mario.rest[marios_lower]));
            turn::towards(bone, marios_bone, std::f32::consts::PI)
        }));
    }
    turns
}
