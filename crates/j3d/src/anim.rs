//! Joint animations (`.bck`, section `ANK1`) and texture-coordinate animations (`.btk`, section
//! `TTK1`). Both store, per animated thing, nine tracks (scale, rotation and translation for
//! each of three axes) as Hermite keys in frames, 60 to the second. Colour animations (`.brk`,
//! section `TRK1`) store four tracks (red, green, blue, alpha) per TEV colour register,
//! material colour animations (`.bpk`, section `PAK1`) the same four per material,
//! texture pattern animations (`.btp`, section `TPT1`) a texture per texture map and frame, and
//! visibility animations (`.bva`, section `VAF1`) a shown-or-hidden flag per shape and frame.

use crate::math::{self, Mtx};
use crate::model::Model;
use sb4_assets::be;

/// What happens when an animation reaches its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loop {
    Once,
    OnceAndReset,
    Repeat,
    MirroredOnce,
    MirroredRepeat,
}

impl Loop {
    fn from_byte(b: u8) -> Loop {
        match b {
            0 => Loop::Once,
            1 => Loop::OnceAndReset,
            3 => Loop::MirroredOnce,
            4 => Loop::MirroredRepeat,
            _ => Loop::Repeat,
        }
    }

    /// The animation frame shown `frame` frames after it started.
    pub fn frame(self, frame: f64, duration: f32) -> f32 {
        let end = duration.max(1.0) as f64;
        let f = frame.max(0.0);
        (match self {
            Loop::Once => f.min(end),
            Loop::OnceAndReset => {
                if f >= end {
                    0.0
                } else {
                    f
                }
            }
            Loop::Repeat => f % end,
            Loop::MirroredOnce => {
                if f < end {
                    f
                } else {
                    (2.0 * end - f).max(0.0)
                }
            }
            Loop::MirroredRepeat => {
                let t = f % (2.0 * end);
                if t < end { t } else { 2.0 * end - t }
            }
        }) as f32
    }
}

/// One value over time: constant, or Hermite keys of (frame, value, tangent in, tangent out).
#[derive(Clone, Debug, PartialEq)]
pub enum Track {
    Constant(f32),
    Keys(Vec<[f32; 4]>),
}

impl Track {
    pub fn at(&self, frame: f32) -> f32 {
        let keys = match self {
            Track::Constant(v) => return *v,
            Track::Keys(k) => k,
        };
        let Some(first) = keys.first() else { return 0.0 };
        if frame <= first[0] {
            return first[1];
        }
        let Some(i) = keys.iter().position(|k| k[0] > frame) else {
            return keys[keys.len() - 1][1];
        };
        let (k0, k1) = (keys[i - 1], keys[i]);
        let length = k1[0] - k0[0];
        if length <= 0.0 {
            return k1[1];
        }
        let t = (frame - k0[0]) / length;
        let (t2, t3) = (t * t, t * t * t);
        let (s0, s1) = (k0[3] * length, k1[2] * length);
        (2.0 * t3 - 3.0 * t2 + 1.0) * k0[1] + (t3 - 2.0 * t2 + t) * s0 + (-2.0 * t3 + 3.0 * t2) * k1[1] + (t3 - t2) * s1
    }
}

/// Reads one component entry (u16 count, u16 first index, u16 tangent mode) against its table.
fn track(d: &[u8], entry: usize, table: &dyn Fn(usize) -> Option<f32>) -> Option<Track> {
    let count = be::u16(d, entry)? as usize;
    let first = be::u16(d, entry + 2)? as usize;
    let mode = be::u16(d, entry + 4)?;
    if count <= 1 {
        return Some(Track::Constant(table(first)?));
    }
    let stride = if mode == 0 { 3 } else { 4 };
    let keys = (0..count.min(4096))
        .map(|k| {
            let at = first + k * stride;
            let (time, value, tin) = (table(at)?, table(at + 1)?, table(at + 2)?);
            let tout = if mode == 0 { tin } else { table(at + 3)? };
            Some([time, value, tin, tout])
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Track::Keys(keys))
}

/// The one section a `.bck` or `.btk` holds, after the 0x20-byte file header. Its size field
/// can claim a few bytes more than the file has, so it is not trusted.
fn section<'a>(d: &'a [u8], magic: &[u8; 8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    if d.get(0..8)? != magic || d.get(0x20..0x24)? != tag {
        return None;
    }
    d.get(0x20..)
}

/// Rotation tables hold s16 values: these are their scale to radians, with the file's shift.
fn rotation_scale(shift: i8) -> f32 {
    std::f32::consts::PI / 32768.0 * 2f32.powi(shift as i32)
}

/// A joint animation.
#[derive(Clone, Debug, PartialEq)]
pub struct JointAnim {
    pub looping: Loop,
    pub duration: f32,
    /// Per joint: scale, rotation and translation of X, then of Y, then of Z.
    pub joints: Vec<[Track; 9]>,
}

impl JointAnim {
    pub fn parse(d: &[u8]) -> Option<JointAnim> {
        let s = section(d, b"J3D1bck1", b"ANK1")?;
        let looping = Loop::from_byte(be::u8(s, 8)?);
        let rot = rotation_scale(be::u8(s, 9)? as i8);
        let duration = be::u16(s, 0x0A)? as f32;
        let count = be::u16(s, 0x0C)? as usize;
        let (entries, scales, rotations, translations) =
            (be::u32(s, 0x14)? as usize, be::u32(s, 0x18)? as usize, be::u32(s, 0x1C)? as usize, be::u32(s, 0x20)? as usize);
        let scale = |i: usize| be::f32(s, scales + i * 4);
        let rotation = |i: usize| be::u16(s, rotations + i * 2).map(|v| v as i16 as f32);
        let translation = |i: usize| be::f32(s, translations + i * 4);
        let mut joints = Vec::with_capacity(count);
        for j in 0..count {
            let e = entries + j * 0x36;
            let mut tracks: Vec<Track> = Vec::with_capacity(9);
            for axis in 0..3 {
                let at = e + axis * 18;
                tracks.push(track(s, at, &scale)?);
                // Rotation keys are stored raw; their times stay frames.
                let raw = track(s, at + 6, &rotation)?;
                tracks.push(match raw {
                    Track::Constant(v) => Track::Constant(v * rot),
                    Track::Keys(k) => Track::Keys(k.into_iter().map(|[t, v, a, b]| [t, v * rot, a * rot, b * rot]).collect()),
                });
                tracks.push(track(s, at + 12, &translation)?);
            }
            joints.push(tracks.try_into().ok()?);
        }
        Some(JointAnim { looping, duration, joints })
    }

    /// The joints' local matrices `frame` frames after the animation started. Joints the
    /// animation does not cover keep their rest pose.
    pub fn pose(&self, model: &Model, frame: f64) -> Vec<Mtx> {
        let f = self.looping.frame(frame, self.duration);
        let one = |(j, joint): (usize, &crate::model::Joint)| match self.joints.get(j) {
            Some(tracks) => {
                let v = |k: usize| tracks[k].at(f);
                math::from_srt([v(0), v(3), v(6)], [v(1), v(4), v(7)], [v(2), v(5), v(8)])
            }
            None => math::from_srt(joint.scale, joint.rotation, joint.translation),
        };
        model.joints.iter().enumerate().map(one).collect()
    }
}

/// A texture-coordinate animation: per (material, texture matrix), scale, rotation and
/// translation.
#[derive(Clone, Debug, PartialEq)]
pub struct TexAnim {
    pub looping: Loop,
    pub duration: f32,
    pub entries: Vec<TexAnimEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TexAnimEntry {
    pub material: String,
    /// Which of the material's texture matrices it drives.
    pub slot: u8,
    pub center: [f32; 3],
    /// Scale, rotation and translation of S, then of T, then of Q.
    pub tracks: [Track; 9],
}

/// A texture matrix's animated values at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TexSrt {
    pub center: [f32; 3],
    pub scale: [f32; 2],
    /// Radians.
    pub rotation: f32,
    pub translation: [f32; 2],
}

impl TexAnim {
    pub fn parse(d: &[u8]) -> Option<TexAnim> {
        let s = section(d, b"J3D1btk1", b"TTK1")?;
        let looping = Loop::from_byte(be::u8(s, 8)?);
        let rot = rotation_scale(be::u8(s, 9)? as i8);
        let duration = be::u16(s, 0x0A)? as f32;
        let count = be::u16(s, 0x0C)? as usize / 3;
        let field = |o: usize| be::u32(s, o).map(|v| v as usize);
        let (entries, name_table, slots, centers, scales, rotations, translations) =
            (field(0x14)?, field(0x1C)?, field(0x20)?, field(0x24)?, field(0x28)?, field(0x2C)?, field(0x30)?);
        let names = {
            let n = be::u16(s, name_table)? as usize;
            (0..n)
                .map(|i| be::cstr(s, name_table + be::u16(s, name_table + 4 + i * 4 + 2)? as usize, 256))
                .collect::<Option<Vec<_>>>()?
        };
        let scale = |i: usize| be::f32(s, scales + i * 4);
        let rotation = |i: usize| be::u16(s, rotations + i * 2).map(|v| v as i16 as f32);
        let translation = |i: usize| be::f32(s, translations + i * 4);
        let mut list = Vec::with_capacity(count);
        for i in 0..count {
            let e = entries + i * 0x36;
            let mut tracks: Vec<Track> = Vec::with_capacity(9);
            for axis in 0..3 {
                let at = e + axis * 18;
                tracks.push(track(s, at, &scale)?);
                let raw = track(s, at + 6, &rotation)?;
                tracks.push(match raw {
                    Track::Constant(v) => Track::Constant(v * rot),
                    Track::Keys(k) => Track::Keys(k.into_iter().map(|[t, v, a, b]| [t, v * rot, a * rot, b * rot]).collect()),
                });
                tracks.push(track(s, at + 12, &translation)?);
            }
            list.push(TexAnimEntry {
                material: names.get(i).cloned().unwrap_or_default(),
                slot: be::u8(s, slots + i)?,
                center: [be::f32(s, centers + i * 12)?, be::f32(s, centers + i * 12 + 4)?, be::f32(s, centers + i * 12 + 8)?],
                tracks: tracks.try_into().ok()?,
            });
        }
        Some(TexAnim { looping, duration, entries: list })
    }

    /// The animated values `frame` frames after the animation started, as (material name,
    /// slot, values).
    pub fn at(&self, frame: f64) -> impl Iterator<Item = (&str, u8, TexSrt)> + '_ {
        let f = self.looping.frame(frame, self.duration);
        self.entries.iter().map(move |e| {
            let v = |k: usize| e.tracks[k].at(f);
            (
                e.material.as_str(),
                e.slot,
                TexSrt {
                    center: e.center,
                    scale: [v(0), v(3)],
                    // The rotation about the third axis turns the coordinates in their plane.
                    rotation: v(7),
                    translation: [v(2), v(5)],
                },
            )
        })
    }
}

/// Which of a material's TEV colours a colour animation drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorReg {
    /// The colour registers C0, C1, C2 and the previous-stage register, as J3D numbers them.
    Register(u8),
    /// The constant colours K0 to K3.
    Konst(u8),
}

/// A TEV colour animation: per (material, register), red, green, blue and alpha over time.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorAnim {
    pub looping: Loop,
    pub duration: f32,
    pub entries: Vec<ColorAnimEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColorAnimEntry {
    pub material: String,
    pub register: ColorReg,
    pub tracks: [Track; 4],
}

impl ColorAnim {
    pub fn parse(d: &[u8]) -> Option<ColorAnim> {
        let s = section(d, b"J3D1brk1", b"TRK1")?;
        let looping = Loop::from_byte(be::u8(s, 8)?);
        let duration = be::u16(s, 0x0A)? as f32;
        let field = |o: usize| be::u32(s, o).map(|v| v as usize);
        let mut entries = Vec::new();
        // The register colours, then the constant colours, each with its own tables.
        for (konst, count_at, table_at, names_at, values_at) in [(false, 0x0C, 0x20, 0x30, 0x38), (true, 0x0E, 0x24, 0x34, 0x48)] {
            let count = be::u16(s, count_at)? as usize;
            if count == 0 {
                continue;
            }
            let (table, name_table) = (field(table_at)?, field(names_at)?);
            let channels = [field(values_at)?, field(values_at + 4)?, field(values_at + 8)?, field(values_at + 12)?];
            let names = (0..be::u16(s, name_table)? as usize)
                .map(|i| be::cstr(s, name_table + be::u16(s, name_table + 4 + i * 4 + 2)? as usize, 256))
                .collect::<Option<Vec<_>>>()?;
            for i in 0..count.min(256) {
                let e = table + i * 0x1C;
                let mut tracks: Vec<Track> = Vec::with_capacity(4);
                for (c, &values) in channels.iter().enumerate() {
                    let value = |k: usize| be::u16(s, values + k * 2).map(|v| v as i16 as f32);
                    tracks.push(track(s, e + c * 6, &value)?);
                }
                let id = be::u8(s, e + 0x18)?;
                entries.push(ColorAnimEntry {
                    material: names.get(i).cloned().unwrap_or_default(),
                    register: if konst { ColorReg::Konst(id) } else { ColorReg::Register(id) },
                    tracks: tracks.try_into().ok()?,
                });
            }
        }
        Some(ColorAnim { looping, duration, entries })
    }

    /// The animated colours `frame` frames after the animation started, as (material name,
    /// register, red, green, blue, alpha).
    pub fn at(&self, frame: f64) -> impl Iterator<Item = (&str, ColorReg, [i16; 4])> + '_ {
        let f = self.looping.frame(frame, self.duration);
        self.entries.iter().map(move |e| {
            let v = |k: usize| e.tracks[k].at(f).round().clamp(-1024.0, 1023.0) as i16;
            (e.material.as_str(), e.register, [v(0), v(1), v(2), v(3)])
        })
    }
}

/// A material colour animation: per material, the red, green, blue and alpha of its first
/// colour channel's material colour over time. The game mostly uses these as a list of looks
/// and stops on one frame (a star bit's six colours are the frames of `StarPieceCC`).
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialColorAnim {
    pub looping: Loop,
    pub duration: f32,
    pub entries: Vec<MaterialColorEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MaterialColorEntry {
    pub material: String,
    pub tracks: [Track; 4],
}

impl MaterialColorAnim {
    pub fn parse(d: &[u8]) -> Option<MaterialColorAnim> {
        let s = section(d, b"J3D1bpk1", b"PAK1")?;
        let looping = Loop::from_byte(be::u8(s, 8)?);
        let duration = be::u16(s, 0x0C)? as f32;
        let count = be::u16(s, 0x0E)? as usize;
        let field = |o: usize| be::u32(s, o).map(|v| v as usize);
        let (table, name_table) = (field(0x18)?, field(0x20)?);
        let channels = [field(0x24)?, field(0x28)?, field(0x2C)?, field(0x30)?];
        let names = (0..be::u16(s, name_table)? as usize)
            .map(|i| be::cstr(s, name_table + be::u16(s, name_table + 4 + i * 4 + 2)? as usize, 256))
            .collect::<Option<Vec<_>>>()?;
        let mut entries = Vec::with_capacity(count.min(256));
        for i in 0..count.min(256) {
            let e = table + i * 0x18;
            let mut tracks: Vec<Track> = Vec::with_capacity(4);
            for (c, &values) in channels.iter().enumerate() {
                let value = |k: usize| be::u16(s, values + k * 2).map(|v| v as i16 as f32);
                tracks.push(track(s, e + c * 6, &value)?);
            }
            entries.push(MaterialColorEntry { material: names.get(i).cloned().unwrap_or_default(), tracks: tracks.try_into().ok()? });
        }
        Some(MaterialColorAnim { looping, duration, entries })
    }

    /// The colours `frame` frames after the animation started, as (material name, red, green,
    /// blue, alpha).
    pub fn at(&self, frame: f64) -> impl Iterator<Item = (&str, [u8; 4])> + '_ {
        let f = self.looping.frame(frame, self.duration);
        self.entries.iter().map(move |e| {
            let v = |k: usize| e.tracks[k].at(f).round().clamp(0.0, 255.0) as u8;
            (e.material.as_str(), [v(0), v(1), v(2), v(3)])
        })
    }
}

/// A texture pattern animation: which of the model's textures a material's texture map shows,
/// frame by frame (a face's eyes open, half shut and shut as it blinks).
#[derive(Clone, Debug, PartialEq)]
pub struct TexPattern {
    pub looping: Loop,
    pub duration: f32,
    pub entries: Vec<TexPatternEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TexPatternEntry {
    pub material: String,
    /// Which of the material's texture maps it changes.
    pub map: u8,
    /// The texture (an index into the model's textures) in each frame; the last holds after.
    pub textures: Vec<u16>,
}

impl TexPattern {
    pub fn parse(d: &[u8]) -> Option<TexPattern> {
        let s = section(d, b"J3D1btp1", b"TPT1")?;
        let looping = Loop::from_byte(be::u8(s, 8)?);
        let duration = be::u16(s, 0x0A)? as f32;
        let count = be::u16(s, 0x0C)? as usize;
        let field = |o: usize| be::u32(s, o).map(|v| v as usize);
        let (table, values, name_table) = (field(0x10)?, field(0x14)?, field(0x1C)?);
        let names = (0..be::u16(s, name_table)? as usize)
            .map(|i| be::cstr(s, name_table + be::u16(s, name_table + 4 + i * 4 + 2)? as usize, 256))
            .collect::<Option<Vec<_>>>()?;
        let entries = (0..count.min(256))
            .map(|i| {
                let e = table + i * 8;
                let (frames, first) = (be::u16(s, e)? as usize, be::u16(s, e + 2)? as usize);
                Some(TexPatternEntry {
                    material: names.get(i).cloned().unwrap_or_default(),
                    map: be::u8(s, e + 4)?,
                    textures: (0..frames.min(4096)).map(|f| be::u16(s, values + (first + f) * 2)).collect::<Option<Vec<_>>>()?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(TexPattern { looping, duration, entries })
    }

    /// The textures shown `frame` frames after the animation started, as (material name,
    /// texture map, texture).
    pub fn at(&self, frame: f64) -> impl Iterator<Item = (&str, u8, u16)> + '_ {
        let f = self.looping.frame(frame, self.duration) as usize;
        self.entries.iter().filter_map(move |e| Some((e.material.as_str(), e.map, *e.textures.get(f).or(e.textures.last())?)))
    }
}

/// A shape visibility animation: which of a model's shapes are shown, frame by frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeVisibility {
    pub looping: Loop,
    pub duration: f32,
    /// Per shape, shown (true) or not in each frame; the last frame holds after the end.
    pub shapes: Vec<Vec<bool>>,
}

impl ShapeVisibility {
    pub fn parse(d: &[u8]) -> Option<ShapeVisibility> {
        let s = section(d, b"J3D1bva1", b"VAF1")?;
        let looping = Loop::from_byte(be::u8(s, 8)?);
        let duration = be::u16(s, 0x0A)? as f32;
        let count = be::u16(s, 0x0C)? as usize;
        let (table, values) = (be::u32(s, 0x10)? as usize, be::u32(s, 0x14)? as usize);
        let shapes = (0..count.min(4096))
            .map(|i| {
                let frames = be::u16(s, table + i * 4)? as usize;
                let first = be::u16(s, table + i * 4 + 2)? as usize;
                (0..frames.min(4096)).map(|f| be::u8(s, values + first + f).map(|v| v != 0)).collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()?;
        Some(ShapeVisibility { looping, duration, shapes })
    }

    /// The shapes hidden `frame` frames after the animation started.
    pub fn hidden(&self, frame: f64) -> impl Iterator<Item = u16> + '_ {
        let f = self.looping.frame(frame, self.duration) as usize;
        self.shapes
            .iter()
            .enumerate()
            .filter(move |(_, frames)| frames.get(f).or(frames.last()).is_some_and(|shown| !shown))
            .map(|(i, _)| i as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hermite_keys_with_matching_tangents_are_straight() {
        // The game's scrolls: from 0 to 1 over 4000 frames with both tangents the slope.
        let slope = 1.0 / 4000.0;
        let t = Track::Keys(vec![[0.0, 0.0, 0.0, slope], [4000.0, 1.0, slope, 0.0]]);
        for f in [0.0f32, 1000.0, 2000.0, 3999.0] {
            assert!((t.at(f) - f / 4000.0).abs() < 1e-5, "{f}: {}", t.at(f));
        }
        assert_eq!(t.at(-5.0), 0.0);
        assert_eq!(t.at(5000.0), 1.0);
    }

    #[test]
    fn material_colour_animations_give_one_colour_a_frame() {
        // One material, two frames: red 10 then 200 (keys of time, value and one tangent),
        // green 7 and blue 9 throughout, alpha 255.
        let mut s = vec![0u8; 0x80];
        s[..4].copy_from_slice(b"PAK1");
        s[8] = 2; // repeats
        let put16 = |s: &mut Vec<u8>, at: usize, v: u16| s[at..at + 2].copy_from_slice(&v.to_be_bytes());
        let put32 = |s: &mut Vec<u8>, at: usize, v: u32| s[at..at + 4].copy_from_slice(&v.to_be_bytes());
        put16(&mut s, 0x0C, 1);
        put16(&mut s, 0x0E, 1);
        for (at, v) in [(0x18, 0x40u32), (0x1C, 0x58), (0x20, 0x5C), (0x24, 0x68), (0x28, 0x74), (0x2C, 0x76), (0x30, 0x78)] {
            put32(&mut s, at, v);
        }
        // The entry: red has two keys from value 0 on, the others one value each.
        for (k, v) in [2u16, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0].into_iter().enumerate() {
            put16(&mut s, 0x40 + k * 2, v);
        }
        // The name table: one name.
        put16(&mut s, 0x5C, 1);
        put16(&mut s, 0x5C + 6, 8);
        s[0x64..0x67].copy_from_slice(b"Bit");
        for (k, v) in [0u16, 10, 0, 1, 200, 0].into_iter().enumerate() {
            put16(&mut s, 0x68 + k * 2, v);
        }
        put16(&mut s, 0x74, 7);
        put16(&mut s, 0x76, 9);
        put16(&mut s, 0x78, 255);
        let mut file = vec![0u8; 0x20];
        file[..8].copy_from_slice(b"J3D1bpk1");
        file.extend_from_slice(&s);
        let anim = MaterialColorAnim::parse(&file).expect("a material colour animation");
        assert_eq!((anim.looping, anim.duration, anim.entries.len()), (Loop::Repeat, 1.0, 1));
        assert_eq!(anim.at(0.0).collect::<Vec<_>>(), [("Bit", [10, 7, 9, 255])]);
        assert_eq!(anim.at(1.0).next().unwrap().1[0], 10, "frame 1 of a one-frame loop is frame 0 again");
        assert!(MaterialColorAnim::parse(b"J3D1brk1").is_none());
    }

    #[test]
    fn texture_patterns_give_one_texture_a_frame() {
        // One material's second texture map: textures 4, 4, 6 over three frames, repeating.
        let mut s = vec![0u8; 0x60];
        s[..4].copy_from_slice(b"TPT1");
        s[8] = 2;
        let put16 = |s: &mut Vec<u8>, at: usize, v: u16| s[at..at + 2].copy_from_slice(&v.to_be_bytes());
        let put32 = |s: &mut Vec<u8>, at: usize, v: u32| s[at..at + 4].copy_from_slice(&v.to_be_bytes());
        put16(&mut s, 0x0A, 3);
        put16(&mut s, 0x0C, 1);
        for (at, v) in [(0x10, 0x20u32), (0x14, 0x28), (0x18, 0x30), (0x1C, 0x34)] {
            put32(&mut s, at, v);
        }
        put16(&mut s, 0x20, 3);
        put16(&mut s, 0x22, 0);
        s[0x24] = 1;
        for (k, v) in [4u16, 4, 6].into_iter().enumerate() {
            put16(&mut s, 0x28 + k * 2, v);
        }
        put16(&mut s, 0x34, 1);
        put16(&mut s, 0x34 + 6, 8);
        s[0x3C..0x3F].copy_from_slice(b"Eye");
        let mut file = vec![0u8; 0x20];
        file[..8].copy_from_slice(b"J3D1btp1");
        file.extend_from_slice(&s);
        let anim = TexPattern::parse(&file).expect("a texture pattern");
        assert_eq!((anim.looping, anim.duration), (Loop::Repeat, 3.0));
        assert_eq!(anim.at(0.0).collect::<Vec<_>>(), [("Eye", 1, 4)]);
        assert_eq!(anim.at(2.5).next().unwrap().2, 6);
        assert_eq!(anim.at(3.0).next().unwrap().2, 4, "it repeats");
    }

    #[test]
    fn loops() {
        assert_eq!(Loop::Repeat.frame(130.0, 60.0), 10.0);
        assert_eq!(Loop::Once.frame(130.0, 60.0), 60.0);
        assert_eq!(Loop::OnceAndReset.frame(130.0, 60.0), 0.0);
        assert_eq!(Loop::MirroredRepeat.frame(70.0, 60.0), 50.0);
        assert_eq!(Loop::MirroredRepeat.frame(130.0, 60.0), 10.0);
    }
}
