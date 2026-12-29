//! One player's state for a frame, and its packet form.

use crate::archives;
use crate::joint::Joint;
use crate::wire::{MAX_ARCHIVE, MAX_STAGE, Reader, Writer};

/// Most parts one state carries.
pub const MAX_PARTS: usize = 32;
/// Most joints one part carries.
pub const MAX_JOINTS: usize = 512;
/// Most sounds one state carries.
pub const MAX_SOUNDS: usize = 64;
/// A joint's rotation and place, packed. Its scale and a far place follow for the few that need them.
const JOINT_BYTES: usize = 10;
/// The largest three-of-four quaternion part, times 32767.
const PART_RANGE: f32 = 23170.0;
const PART_BITS: u32 = 13;
const PART_MOST: u16 = (1 << PART_BITS) - 1;
/// Half of what the packed bits hold. Places from here on, either way, do not fit.
const FAR: i16 = 1 << (PART_BITS - 1);
/// The scale of a joint that has none of its own, and how far off it rounding gets.
const PLAIN_SCALE: u16 = 4096;
const SCALE_SLACK: u16 = 2;
/// [`Part::pose`] of a part that is drawn whole.
pub const WHOLE: u8 = 0xFF;

/// The bits of [`PlayerState::actions`].
pub mod action {
    pub const SPINNING: u8 = 1;
    pub const RIDING_YOSHI: u8 = 2;
    pub const IN_AIR: u8 = 8;
    pub const GROUND_POUND: u8 = 32;
    /// In a co-op bubble: the model's base is the bubble's centre.
    pub const BUBBLE: u8 = 64;
    /// Yoshi in the flight of a Red Star.
    pub const FLYING: u8 = 128;
}

/// Where a player is and how the model is posed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerState {
    pub player: u8,
    pub tick: u32,
    pub stage: String,
    pub scenario: u8,
    /// The model's root matrix: 3x4, row-major.
    pub base: [f32; 12],
    pub parts: Vec<Part>,
    pub sounds: Vec<Sound>,
    /// What the player is doing, as [`action`] says.
    pub actions: u8,
    /// The game's player mode: which power-up they have.
    pub mode: u8,
}

/// A sound effect a player makes (its `JAISoundID`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    pub id: u32,
    pub kind: SoundKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundKind {
    /// Started this many ticks before the state's.
    Started { age: u8 },
    /// Kept up this frame.
    Held,
    /// Started a while ago and still playing.
    GoesOn,
}

const STARTED: u8 = 0;
const HELD: u8 = 1;
const GOES_ON: u8 = 2;

/// The joints of one model archive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub archive: String,
    /// Which of a face's expressions or a hand's poses shows, else [`WHOLE`].
    pub pose: u8,
    /// The model's shapes that are hidden now, one bit each in the order of its joints and their materials (Yoshi's eyes blink this way).
    pub hidden: u64,
    pub joints: Vec<Joint>,
}

impl PlayerState {
    /// Packet bytes. Text and lists over their limits are cut.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(self.player);
        w.u32(self.tick);
        w.string(&self.stage, MAX_STAGE);
        w.u8(self.scenario);
        self.base.iter().for_each(|&v| w.f32(v));
        let parts = &self.parts[..self.parts.len().min(MAX_PARTS)];
        w.u8(parts.len() as u8);
        for part in parts {
            w.string(&part.archive, MAX_ARCHIVE);
            w.u8(part.pose);
            w.u64(part.hidden);
            let joints = &part.joints[..part.joints.len().min(MAX_JOINTS)];
            w.u16(joints.len() as u16);
            write_joints(&mut w, joints);
        }
        let sounds = &self.sounds[..self.sounds.len().min(MAX_SOUNDS)];
        w.u8(sounds.len() as u8);
        sounds.iter().for_each(|s| write_sound(&mut w, s));
        w.u8(self.actions);
        w.u8(self.mode);
        w.0
    }

    /// Reads a packet; `None` for anything truncated, oversized, nowhere or with bytes left over. Parts of models no player shows are left out.
    pub fn decode(bytes: &[u8]) -> Option<PlayerState> {
        let mut r = Reader::new(bytes);
        let player = r.u8()?;
        let tick = r.u32()?;
        let stage = r.string(MAX_STAGE)?;
        let scenario = r.u8()?;
        let mut base = [0.0; 12];
        for v in &mut base {
            *v = r.f32().filter(|v| v.is_finite())?;
        }
        let part_count = usize::from(r.u8()?);
        if part_count > MAX_PARTS {
            return None;
        }
        let mut parts = Vec::with_capacity(part_count);
        for _ in 0..part_count {
            let archive = r.string(MAX_ARCHIVE)?;
            let pose = r.u8()?;
            let hidden = r.u64()?;
            let joint_count = usize::from(r.u16()?);
            if joint_count > MAX_JOINTS || joint_count * JOINT_BYTES > r.remaining() {
                return None;
            }
            let joints = read_joints(&mut r, joint_count)?;
            if archives::is_shown(&archive) {
                parts.push(Part { archive, pose, hidden, joints });
            }
        }
        let sound_count = usize::from(r.u8()?);
        if sound_count > MAX_SOUNDS {
            return None;
        }
        let sounds = (0..sound_count).map(|_| read_sound(&mut r)).collect::<Option<Vec<_>>>()?;
        let actions = r.u8()?;
        let mode = r.u8()?;
        r.finish()?;
        Some(PlayerState { player, tick, stage, scenario, base, parts, sounds, actions, mode })
    }
}

fn write_sound(w: &mut Writer, s: &Sound) {
    w.u32(s.id);
    match s.kind {
        SoundKind::Started { age } => {
            w.u8(STARTED);
            w.u8(age);
        }
        SoundKind::Held => w.u8(HELD),
        SoundKind::GoesOn => w.u8(GOES_ON),
    }
}

fn read_sound(r: &mut Reader) -> Option<Sound> {
    let id = r.u32()?;
    let kind = match r.u8()? {
        STARTED => SoundKind::Started { age: r.u8()? },
        HELD => SoundKind::Held,
        GOES_ON => SoundKind::GoesOn,
        _ => return None,
    };
    Some(Sound { id, kind })
}

fn is_scaled(j: &Joint) -> bool {
    j.s.iter().any(|s| s.abs_diff(PLAIN_SCALE) > SCALE_SLACK)
}

fn is_far(j: &Joint) -> bool {
    j.t.iter().any(|t| !(-FAR..FAR).contains(t))
}

/// Which joints are so: a zero when none is, else a one and a bit for each.
fn write_marks(w: &mut Writer, joints: &[Joint], is_so: fn(&Joint) -> bool) {
    let any = joints.iter().any(is_so);
    w.u8(any.into());
    if any {
        joints.chunks(8).for_each(|eight| w.u8(eight.iter().enumerate().map(|(i, j)| u8::from(is_so(j)) << i).sum()));
    }
}

fn read_marks(r: &mut Reader, count: usize) -> Option<Vec<bool>> {
    if r.u8()? == 0 {
        return Some(vec![false; count]);
    }
    let bytes = (0..count.div_ceil(8)).map(|_| r.u8()).collect::<Option<Vec<_>>>()?;
    Some((0..count).map(|i| bytes[i / 8] >> (i % 8) & 1 != 0).collect())
}

fn write_joints(w: &mut Writer, joints: &[Joint]) {
    write_marks(w, joints, is_scaled);
    write_marks(w, joints, is_far);
    for j in joints {
        let far = is_far(j);
        let (largest, q) = pack_rotation(j.q);
        let t = j.t.map(|t| if far { 0 } else { (t + FAR) as u16 });
        let bits = q.iter().chain(&t).fold(u128::from(largest), |bits, &part| bits << PART_BITS | u128::from(part));
        w.u64(bits as u64);
        w.u16((bits >> 64) as u16);
        if is_scaled(j) {
            j.s.iter().for_each(|&v| w.u16(v));
        }
        if far {
            j.t.iter().for_each(|&v| w.i16(v));
        }
    }
}

fn read_joints(r: &mut Reader, count: usize) -> Option<Vec<Joint>> {
    let scaled = read_marks(r, count)?;
    let far = read_marks(r, count)?;
    let read = |i: usize| {
        let bits = u128::from(r.u64()?) | u128::from(r.u16()?) << 64;
        let part = |nth: u32| (bits >> (PART_BITS * nth)) as u16 & PART_MOST;
        let q = unpack_rotation((bits >> (PART_BITS * 6)) as usize & 3, [part(5), part(4), part(3)]);
        let mut joint = Joint { q, t: [part(2), part(1), part(0)].map(|t| t as i16 - FAR), s: [PLAIN_SCALE; 3] };
        if scaled[i] {
            joint.s = [r.u16()?, r.u16()?, r.u16()?];
        }
        if far[i] {
            joint.t = [r.i16()?, r.i16()?, r.i16()?];
        }
        Some(joint)
    };
    (0..count).map(read).collect()
}

/// A unit quaternion without its largest part, which the others give back: which one that is, and the others.
fn pack_rotation(q: [i16; 4]) -> (u8, [u16; 3]) {
    let largest = (0..4).max_by_key(|&i| q[i].unsigned_abs()).unwrap_or(3);
    let sign = if q[largest] < 0 { -1.0 } else { 1.0 };
    let mut others = (0..4).filter(|&i| i != largest).map(|i| {
        let most = f32::from(FAR - 1);
        ((f32::from(q[i]) * sign / PART_RANGE * most).round().clamp(-most, most) as i16 + FAR) as u16
    });
    (largest as u8, std::array::from_fn(|_| others.next().unwrap_or(0)))
}

fn unpack_rotation(largest: usize, others: [u16; 3]) -> [i16; 4] {
    let others = others.map(|part| f32::from(part as i16 - FAR) / f32::from(FAR - 1) * PART_RANGE);
    let rest = f32::from(i16::MAX).powi(2) - others.iter().map(|part| part * part).sum::<f32>();
    let mut others = others.iter();
    std::array::from_fn(|i| if i == largest { rest.max(0.0).sqrt() } else { others.next().copied().unwrap_or(0.0) }.round() as i16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(joints: usize) -> PlayerState {
        let joint = Joint { q: [0, 0, 0, 32767], t: [-5, 6, 7], s: [4096; 3] };
        PlayerState {
            player: 2,
            tick: 123_456,
            stage: "HoneyBeeKingdom".into(),
            scenario: 3,
            base: [1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 20.0, 0.0, 0.0, 1.0, -30.5],
            parts: vec![
                Part { archive: "Mario".into(), pose: WHOLE, hidden: 0, joints: vec![joint; joints] },
                Part { archive: "MarioFace".into(), pose: 4, hidden: 0b101, joints: vec![] },
            ],
            sounds: vec![
                Sound { id: 0x0001_0002, kind: SoundKind::Started { age: 2 } },
                Sound { id: 7, kind: SoundKind::Held },
                Sound { id: 8, kind: SoundKind::GoesOn },
            ],
            actions: action::SPINNING | action::BUBBLE,
            mode: 13,
        }
    }

    #[test]
    fn state_round_trips() {
        for joints in [0, 1, 80] {
            let state = sample(joints);
            assert_eq!(PlayerState::decode(&state.encode()), Some(state));
        }
    }

    fn sent(joints: Vec<Joint>) -> Vec<Joint> {
        let mut state = sample(0);
        state.parts[0].joints = joints;
        PlayerState::decode(&state.encode()).unwrap().parts.remove(0).joints
    }

    #[test]
    fn rotations_come_back_close() {
        let turned = |i: i32| {
            let q = [(i * 37 % 200 - 100) as f32, (i * 53 % 200 - 100) as f32, (i * 71 % 200 - 100) as f32, (i * 89 % 200 - 100) as f32 + 0.5];
            let length = q.iter().map(|c| c * c).sum::<f32>().sqrt();
            Joint { q: q.map(|c| (c / length * 32767.0).round() as i16), t: [0; 3], s: [4096; 3] }
        };
        let joints: Vec<_> = (0..200).map(turned).collect();
        for (a, b) in joints.iter().zip(sent(joints.clone())) {
            let (a, b) = (a.to_matrix(), b.to_matrix());
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.001), "{a:?} {b:?}");
        }
    }

    #[test]
    fn far_and_scaled_joints_keep_their_place_and_size() {
        let plain = Joint { q: [0, 0, 0, 32767], t: [FAR - 1, -FAR, 0], s: [4096; 3] };
        let joints = vec![plain, Joint { t: [FAR, 3, -32768], ..plain }, Joint { s: [0, 65535, 100], ..plain }, plain];
        assert_eq!(sent(joints.clone()), joints);
    }

    #[test]
    fn a_state_that_is_nowhere_is_rejected() {
        for bad in [f32::NAN, f32::INFINITY] {
            let mut state = sample(1);
            state.base[3] = bad;
            assert_eq!(PlayerState::decode(&state.encode()), None);
        }
    }

    #[test]
    fn a_model_no_player_shows_is_left_out() {
        let mut state = sample(1);
        state.parts[0].archive = "../Mario".into();
        let read = PlayerState::decode(&state.encode()).unwrap();
        assert_eq!(read.parts, state.parts[1..]);
    }

    #[test]
    fn truncated_state_is_rejected() {
        let bytes = sample(3).encode();
        for len in 0..bytes.len() {
            assert_eq!(PlayerState::decode(&bytes[..len]), None, "cut to {len}");
        }
    }

    #[test]
    fn oversized_counts_are_rejected() {
        let mut bytes = sample(0).encode();
        let parts_at = 1 + 4 + 1 + "HoneyBeeKingdom".len() + 1 + 48;
        bytes[parts_at] = (MAX_PARTS + 1) as u8;
        assert_eq!(PlayerState::decode(&bytes), None);

        let mut bytes = sample(1).encode();
        let joints_at = parts_at + 1 + 1 + "Mario".len() + 1 + 8;
        bytes[joints_at..joints_at + 2].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(PlayerState::decode(&bytes), None);
    }

    #[test]
    fn eighty_joint_state_size() {
        assert_eq!(sample(80).encode().len(), 1 + 4 + 16 + 1 + 48 + 1 + 7 + 8 + 2 + 2 + 800 + 11 + 8 + 2 + 2 + 1 + 6 + 5 + 5 + 1 + 1);
    }

    fn part(archive: &str, joints: usize) -> Part {
        Part { archive: archive.into(), pose: WHOLE, hidden: 0, joints: vec![Joint { q: [0, 0, 0, 32767], t: [0; 3], s: [4096; 3] }; joints] }
    }

    /// A player riding Yoshi: Mario, his face and hands, Yoshi and his hands, with the joints the game's models have.
    #[test]
    fn a_player_on_yoshi_fits_in_a_state() {
        let mut state = sample(0);
        state.parts = vec![
            part("Mario", 30),
            part("MarioFace", 9),
            part("MarioHandL", 9),
            part("MarioHandR", 9),
            part("Yoshi", 29),
            part("YoshiHandL", 4),
            part("YoshiHandR", 4),
        ];
        assert!(state.parts.len() <= MAX_PARTS && state.parts.iter().all(|p| p.joints.len() <= MAX_JOINTS));
        let bytes = state.encode();
        assert_eq!(PlayerState::decode(&bytes), Some(state));
        assert!(bytes.len() < 1_300, "{} bytes", bytes.len());
    }
}
