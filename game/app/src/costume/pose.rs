//! Posing a costume from Mario's joints: each joint turns as his has turned from its rest, on bones
//! of its own length, and the pelvis carries his body's movement.

use super::rig::{Hair, Pelvis, Rig};
use super::shape;
use super::skeleton::Skeleton;
use super::turn;
use crate::coop::matrix::{self, Mtx};

/// How far a dress may lean from upright.
const DRESS_LEAN: f32 = 35.0 * std::f32::consts::PI / 180.0;
/// Past this Mario's pelvis is carried through the scene by an animation, which his build does not change.
const BODY_MOVE: f32 = 120.0;

/// The pull of the hair's end back to its place, what is kept of its speed, and how far it sags in a frame.
const HAIR_PULL: f32 = 0.22;
const HAIR_KEPT: f32 = 0.72;
const HAIR_SAG: f32 = 0.35;
/// Moved further than this at once, it starts again at rest.
const HAIR_JUMP: f32 = 150.0;
/// The furthest it turns from where the head holds it, in radians.
const HAIR_MOST: f32 = 1.0;

/// Mario in a frame.
pub struct Mario<'a> {
    pub skeleton: &'a Skeleton,
    /// His joints, relative to his model's base.
    pub joints: &'a [Mtx],
    /// Where his model stands.
    pub base: Mtx,
    /// The way things fall for him.
    pub gravity: [f32; 3],
    /// He runs, jumps or stands by himself: nothing carries him and he holds on to nothing.
    pub on_his_own: bool,
}

impl Mario<'_> {
    /// How a joint has turned from its rest.
    fn turned(&self, joint: usize) -> Mtx {
        turn::chain(&[&turn::of(&self.joints[joint]), &turn::back(&turn::of(&self.skeleton.rest[joint]))])
    }
}

impl Rig {
    /// The costume's joints in the world.
    pub fn pose(&mut self, mario: &Mario) -> Vec<Mtx> {
        let base_turn = turn::of(&mario.base);
        let upright = self.kept_upright(mario);
        let marios_turn = |joint: usize| turn::chain(&[&upright, &mario.turned(joint)]);
        let arms = self.arms_turned(mario, &marios_turn);
        let mut out: Vec<Mtx> = Vec::with_capacity(self.skeleton.len());
        let mut turns: Vec<Option<Mtx>> = Vec::with_capacity(self.skeleton.len());
        let mut carried = [0.0; 3];
        for joint in 0..self.skeleton.len() {
            let parent = self.skeleton.parents[joint];
            let mut pose = match parent {
                Some(parent) => matrix::mul(&out[parent], &self.skeleton.local[joint]),
                None => matrix::mul(&mario.base, &self.skeleton.rest[joint]),
            };
            let turned = self.follows[joint].map(|marios| {
                let whole = marios_turn(marios);
                let Some(above) = mario.skeleton.parents[marios].filter(|_| self.shares[joint] < 1.0) else { return whole };
                let above = marios_turn(above);
                let under = parent.and_then(|parent| turns[parent]).unwrap_or(above);
                turn::chain(&[&under, &turn::share(&turn::chain(&[&turn::back(&above), &whole]), self.shares[joint])])
            });
            if let Some(turned) = &turned {
                let arm = self.arm[joint].map_or(turn::NONE, |side| arms[side]);
                let turned = turn::chain(&[&base_turn, &arm, turned, &self.straighten[joint], &turn::of(&self.skeleton.rest[joint])]);
                pose = turn::at_place(&pose, &turned);
                if let Some(pelvis) = self.pelvis.as_ref().filter(|pelvis| pelvis.joint == joint) {
                    let (place, beyond) = pelvis_place(pelvis, &self.skeleton.rest[joint], mario);
                    carried = beyond;
                    let moved = turn::applied(&mario.base, place);
                    (0..3).for_each(|row| pose[row * 4 + 3] = mario.base[row * 4 + 3] + moved[row]);
                }
            } else if let Some(hair) = &mut self.hair[joint] {
                pose = hair.swing(&pose, mario.gravity);
            }
            turns.push(turned);
            out.push(pose);
        }
        self.grow(&mut out, &mario.base, carried);
        out
    }

    /// Around the feet, which stay on the ground.
    fn grow(&self, joints: &mut [Mtx], base: &Mtx, carried: [f32; 3]) {
        if self.size == 1.0 {
            return;
        }
        let carried = turn::applied(base, carried);
        let feet = std::array::from_fn(|i| base[i * 4 + 3] + carried[i]);
        joints.iter_mut().for_each(|joint| *joint = turn::grown(joint, self.size, feet));
    }

    /// The turn that keeps a dress from flying over its wearer's head in Mario's flips.
    fn kept_upright(&self, mario: &Mario) -> Mtx {
        let Some(pelvis) = &self.pelvis else { return turn::NONE };
        if self.marios_joints || !mario.on_his_own || !shape::wears_a_dress(self.character) {
            return turn::NONE;
        }
        let base_turn = turn::of(&mario.base);
        let up = turn::axis(&turn::chain(&[&base_turn, &mario.turned(pelvis.marios)]), 1);
        let sky = mario.gravity.map(|v| -v);
        let sizes = turn::length(up) * turn::length(sky);
        if sizes < 1e-6 {
            return turn::NONE;
        }
        let lean = (turn::dot(up, sky) / sizes).clamp(-1.0, 1.0).acos();
        if lean <= DRESS_LEAN {
            return turn::NONE;
        }
        turn::chain(&[&turn::back(&base_turn), &turn::towards(up, sky, lean - DRESS_LEAN), &base_turn])
    }

    /// The turn out from the body of each arm, the more the lower Mario's hangs.
    fn arms_turned(&self, mario: &Mario, marios_turn: &impl Fn(usize) -> Mtx) -> [Mtx; 2] {
        let out = shape::arms_out(self.character);
        let Some(chest) = self.marios_chest.filter(|_| out != 0.0) else { return [turn::NONE; 2] };
        let chest = marios_turn(chest);
        std::array::from_fn(|side| {
            let Some((upper, fore)) = self.marios_arms[side] else { return turn::NONE };
            let arm = turn::between(turn::place(&mario.joints[upper]), turn::place(&mario.joints[fore]));
            let length = turn::length(arm);
            if length < 1e-3 {
                return turn::NONE;
            }
            let hangs = (-turn::dot(turn::axis(&chest, 1), arm) / length).clamp(0.0, 1.0);
            let angle = out * hangs * if side == 0 { 1.0 } else { -1.0 };
            turn::chain(&[&chest, &turn::about([0.0, 0.0, 1.0], angle), &turn::back(&chest)])
        })
    }
}

/// Where the pelvis is in the model, and how much of that is an animation carrying the whole body.
fn pelvis_place(pelvis: &Pelvis, rest: &Mtx, mario: &Mario) -> ([f32; 3], [f32; 3]) {
    let moved = turn::between(turn::place(&mario.skeleton.rest[pelvis.marios]), turn::place(&mario.joints[pelvis.marios]));
    let far = turn::length(moved);
    let own = if far > BODY_MOVE { BODY_MOVE / far } else { 1.0 };
    let place = turn::place(rest);
    (std::array::from_fn(|i| place[i] + moved[i] * (1.0 + (pelvis.height - 1.0) * own)), moved.map(|v| v * (1.0 - own)))
}

impl Hair {
    /// `held` is the joint where the head holds it.
    fn swing(&mut self, held: &Mtx, gravity: [f32; 3]) -> Mtx {
        let root = turn::place(held);
        let bone = turn::applied(held, self.end);
        let rest: [f32; 3] = std::array::from_fn(|i| root[i] + bone[i]);
        let near = |(end, _): &([f32; 3], [f32; 3])| turn::length(turn::between(*end, rest)) <= HAIR_JUMP;
        let (mut end, mut speed) = self.now.filter(near).unwrap_or((rest, [0.0; 3]));
        for i in 0..3 {
            speed[i] = (speed[i] + (rest[i] - end[i]) * HAIR_PULL + gravity[i] * HAIR_SAG) * HAIR_KEPT;
            end[i] += speed[i];
        }
        let (away, length) = (turn::between(root, end), turn::length(bone));
        let far = turn::length(away);
        if far > 1e-4 && length > 1e-4 {
            end = std::array::from_fn(|i| root[i] + away[i] / far * length);
        }
        self.now = Some((end, speed));
        let turned = turn::towards(bone, turn::between(root, end), HAIR_MOST);
        turn::at_place(held, &turn::chain(&[&turned, &turn::of(held)]))
    }
}

#[cfg(test)]
mod tests {
    use sb4_settings::Character;

    use super::*;

    const NAMES: [(&str, Option<usize>, [f32; 3]); 7] = [
        ("JointRoot", None, [0.0, 60.0, 0.0]),
        ("Spine1", Some(0), [0.0, 10.0, 0.0]),
        ("Spine2", Some(1), [0.0, 15.0, 0.0]),
        ("ArmL1", Some(2), [12.0, 5.0, 0.0]),
        ("ArmL2", Some(3), [0.0, -20.0, 0.0]),
        ("LegL1", Some(0), [8.0, -5.0, 0.0]),
        ("LegL2", Some(5), [0.0, -25.0, 0.0]),
    ];

    /// Mario's build at rest, or one `tall` times it.
    fn skeleton(tall: f32) -> Skeleton {
        let local = |place: [f32; 3]| turn::at_place(&[0.0, 0.0, 0.0, place[0] * tall, 0.0, 0.0, 0.0, place[1] * tall, 0.0, 0.0, 0.0, place[2] * tall], &turn::NONE);
        let mut skeleton = Skeleton {
            names: NAMES.iter().map(|joint| joint.0.to_string()).collect(),
            parents: NAMES.iter().map(|joint| joint.1).collect(),
            local: NAMES.iter().map(|joint| local(joint.2)).collect(),
            rest: Vec::new(),
        };
        skeleton.set_rest();
        skeleton
    }

    fn posed(tall: f32, spine: &Mtx) -> (Vec<Mtx>, Vec<Mtx>) {
        let mario = skeleton(1.0);
        let mut moved = skeleton(1.0);
        moved.local[1] = matrix::mul(&moved.local[1], spine);
        moved.set_rest();
        let base = turn::at_place(&[0.0, 0.0, 0.0, 100.0, 0.0, 0.0, 0.0, 50.0, 0.0, 0.0, 0.0, -30.0], &turn::about([0.0, 1.0, 0.0], 0.7));
        let marios = Mario { skeleton: &mario, joints: &moved.rest, base, gravity: [0.0, -1.0, 0.0], on_his_own: true };
        let costume = Rig::new(Character::Chimp, 1.0, skeleton(tall), &mario).pose(&marios);
        (costume, moved.rest.iter().map(|joint| matrix::mul(&base, joint)).collect())
    }

    #[test]
    fn a_costume_of_marios_build_moves_as_he_does() {
        let (costume, mario) = posed(1.0, &turn::about([1.0, 0.0, 0.0], 0.5));
        for (joint, (a, b)) in costume.iter().zip(&mario).enumerate() {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-2), "{}: {a:?}, not {b:?}", NAMES[joint].0);
        }
    }

    #[test]
    fn a_taller_costume_keeps_its_own_bones() {
        let (costume, mario) = posed(1.5, &turn::about([1.0, 0.0, 0.0], 0.5));
        let bone = |joints: &[Mtx]| turn::length(turn::between(turn::place(&joints[3]), turn::place(&joints[4])));
        assert!((bone(&costume) - 1.5 * bone(&mario)).abs() < 1e-2);
        assert!((costume[0][7] - 50.0 - 90.0).abs() < 1e-2);
    }
}
