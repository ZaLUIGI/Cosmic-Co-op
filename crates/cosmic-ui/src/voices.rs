//! The characters' own voices: recordings in `voices/<character>/<what they do>/*.wav`, one of which is heard each
//! time Mario would say something of that kind. A character with any never speaks with Mario's voice.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use sb4_formats::jaudio::{self, WaveInfo};
use sb4_settings::Character;

/// Recordings are kept at this rate.
pub const RATE: u32 = 32_000;

/// What Mario does as he says something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[rustfmt::skip]
pub enum Saying {
    Jump, Jump2, Jump3, Spin, GroundPound, Land, Damage, Death, Effort, Sleep, Select, WallJump, TripleJump, Backflip,
    LongJump, Attack, GroundPoundLand, Entrance, Burn, Shock, Fall, Yawn, Snore, StarGet, Launch, Surprise, Relief,
}

use Saying::*;

/// Each with its folder, and what is heard instead where that is empty, best first.
const SAYINGS: [(Saying, &str, &[Saying]); 27] = [
    (Jump, "jump", &[]),
    (Jump2, "jump2", &[Jump]),
    (Jump3, "jump3", &[TripleJump, Jump2, Jump]),
    (Spin, "spin", &[Attack, Jump2, Jump]),
    (GroundPound, "groundpound", &[Attack, Spin, Jump]),
    (Land, "land", &[Effort, Jump]),
    (Damage, "damage", &[Burn, Shock]),
    (Death, "death", &[Fall, Damage]),
    (Effort, "effort", &[Jump]),
    (Sleep, "sleep", &[Yawn]),
    (Select, "select", &[Entrance, StarGet]),
    (WallJump, "walljump", &[Jump2, Jump]),
    (TripleJump, "triplejump", &[Jump3, StarGet, Jump2, Jump]),
    (Backflip, "backflip", &[Jump3, TripleJump, Jump2, Jump]),
    (LongJump, "longjump", &[Jump3, TripleJump, Jump2, Jump]),
    (Attack, "attack", &[Spin, Jump2, Jump]),
    (GroundPoundLand, "groundpound_land", &[GroundPound, Land, Effort]),
    (Entrance, "entrance", &[Land, Select, StarGet]),
    (Burn, "burn", &[Damage, Shock]),
    (Shock, "shock", &[Damage, Burn]),
    (Fall, "fall", &[Death, Damage]),
    (Yawn, "yawn", &[Sleep]),
    (Snore, "snore", &[Sleep]),
    (StarGet, "starget", &[TripleJump, Jump3, Jump2]),
    (Launch, "launch", &[TripleJump, Jump3, LongJump, Jump2]),
    (Surprise, "surprise", &[Effort, Jump2]),
    (Relief, "relief", &[Effort, Land]),
];

/// Mario's voice among the kinds of sound, which are in the third byte of a sound's number.
const VOICE: u32 = 1;

pub fn is_voice(sound: u32) -> bool {
    sound >> 16 & 0xFF == VOICE
}

/// What Mario does as he says this, by the names in the game's sound table (`SE_PV_*`). `None` for Peach, who calls him
/// in the last battle, and for the numbers nothing uses.
pub fn saying_of(sound: u32) -> Option<Saying> {
    if !is_voice(sound) {
        return None;
    }
    Some(match sound & 0xFFFF {
        0x00 | 0x57 => Jump,
        // The jump off Yoshi, out of water and after a drill too.
        0x01 | 0x05 | 0x5A | 0x63 | 0x67 => Jump2,
        0x13 => WallJump,
        0x02 => TripleJump,
        0x03 => Backflip,
        0x04 => LongJump,
        0x4F => Jump3,
        0x33 | 0x35 | 0x66 => Spin,
        0x0A..=0x0C | 0x10 | 0x16 | 0x34 | 0x5B | 0x5C | 0x61 => Attack,
        0x07 => GroundPound,
        0x32 => GroundPoundLand,
        0x06 | 0x65 => Land,
        0x31 | 0x80..=0x82 => Entrance,
        0x17 | 0x1A | 0x28 => Burn,
        0x19 | 0x5F => Shock,
        0x08 | 0x09 | 0x26 | 0x27 | 0x3B | 0x3E | 0x4D | 0x52 | 0x6F | 0x7C => Damage,
        0x18 => Fall,
        0x0D | 0x0E | 0x3A | 0x3C | 0x3D | 0x51 => Death,
        // Lifting, straining, hanging on, stuck in the ground, crouching, sinking.
        0x0F | 0x11 | 0x12 | 0x15 | 0x41..=0x46 | 0x4E | 0x50 | 0x53 | 0x5D | 0x62 | 0x6C | 0x7A => Effort,
        0x1F | 0x38 => Yawn,
        0x20 | 0x21 => Snore,
        0x2E..=0x30 | 0x47..=0x4B | 0x56 | 0x7F => StarGet,
        // Launch Stars, pipes and Fluzzard.
        0x14 | 0x1C | 0x58 | 0x60 | 0x64 | 0x68 | 0x69 => Launch,
        // Notices and panics, most of them in scenes.
        0x23..=0x25 | 0x29..=0x2D | 0x54 | 0x59 | 0x6A | 0x6D | 0x70 | 0x71 | 0x74 | 0x76 | 0x78 | 0x83 => Surprise,
        // Well again after a burn, a shock or ice; tired; nods and sighs in scenes.
        0x1B | 0x22 | 0x36 | 0x37 | 0x39 | 0x3F | 0x40 | 0x4C | 0x5E | 0x6B | 0x6E | 0x72 | 0x75 | 0x77 | 0x79 | 0x7B | 0x7D | 0x7E => Relief,
        _ => return None,
    })
}

type Clip = Arc<[f32]>;

/// One character's recordings.
struct Voice {
    clips: HashMap<Saying, Vec<Clip>>,
}

#[derive(Default)]
pub struct Voices {
    voices: HashMap<Character, Voice>,
}

impl Voices {
    /// `folder` has a folder for each character that has a voice.
    pub fn read(folder: &Path) -> Voices {
        let read = |character: Character| {
            let voice = Voice::read(&folder.join(character.label().to_lowercase().replace(' ', "_")));
            (!voice.clips.is_empty()).then_some((character, voice))
        };
        Voices { voices: Character::ALL.into_iter().filter_map(read).collect() }
    }

    pub fn has(&self, character: Character) -> bool {
        self.voices.contains_key(&character)
    }

    /// What the character can say here, if anything.
    pub fn clips(&self, character: Character, saying: Saying) -> &[Clip] {
        self.voices.get(&character).map_or(&[], |voice| heard_for(&voice.clips, saying))
    }
}

impl Voice {
    fn read(folder: &Path) -> Voice {
        let mut clips: HashMap<Saying, Vec<Vec<f32>>> = HashMap::new();
        for (saying, name, _) in SAYINGS {
            let read = read_folder(&folder.join(name));
            if !read.is_empty() {
                clips.insert(saying, read);
            }
        }
        // The same change for all of them, so that the quiet and the loud ones keep their difference. Never louder than
        // recorded.
        let mut loud: Vec<f32> = match heard_for(&clips, Jump) {
            [] => clips.values().flatten().map(|clip| loudness(clip)).collect(),
            jumps => jumps.iter().map(|clip| loudness(clip)).collect(),
        };
        loud.sort_by(f32::total_cmp);
        let gain = loud.get(loud.len() / 2).map_or(1.0, |middle| 10f32.powf((MARIOS_JUMP - middle) / 20.0).min(1.0));
        let changed = |clip: Vec<f32>| -> Clip { clip.into_iter().map(|sample| sample * gain).collect() };
        Voice { clips: clips.into_iter().map(|(saying, clips)| (saying, clips.into_iter().map(changed).collect())).collect() }
    }
}

fn read_folder(folder: &Path) -> Vec<Vec<f32>> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let is_wav = |path: &std::path::PathBuf| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    let mut files: Vec<_> = entries.flatten().map(|entry| entry.path()).filter(is_wav).collect();
    files.sort();
    files.iter().filter_map(|file| wav(&std::fs::read(file).ok()?)).filter(|clip| !clip.is_empty()).collect()
}

/// The recordings heard for a saying: its own, or those of the first stand-in that has some.
fn heard_for<T>(clips: &HashMap<Saying, Vec<T>>, saying: Saying) -> &[T] {
    let instead = SAYINGS[saying as usize].2.iter().copied();
    std::iter::once(saying).chain(instead).find_map(|saying| clips.get(&saying)).map_or(&[], Vec::as_slice)
}

/// How loud the game plays Mario's own jump, as [`loudness`] has it.
const MARIOS_JUMP: f32 = -22.7;

/// How loud a recording sounds: its loudest 400 ms after the K weighting of ITU-R BS.1770, in LUFS. (Peaks are no guide:
/// those of recordings are all alike.)
fn loudness(clip: &[f32]) -> f32 {
    const SHELF: [f64; 5] = [1.5028021695, -2.3856392977, 0.9904613167, -1.4854053482, 0.5930295367];
    const HIGH_PASS: [f64; 5] = [0.9925587474, -1.9851174948, 0.9925587474, -1.9850896690, 0.9851453207];
    const WINDOW: usize = 12_800;
    let mut weighted: Vec<f64> = clip.iter().map(|&sample| sample.into()).collect();
    for f in [SHELF, HIGH_PASS] {
        let (mut x, mut y) = ([0.0; 2], [0.0; 2]);
        for sample in &mut weighted {
            let out = f[0] * *sample + f[1] * x[0] + f[2] * x[1] - f[3] * y[0] - f[4] * y[1];
            (x, y) = ([*sample, x[0]], [out, y[0]]);
            *sample = out;
        }
    }
    let (mut sum, mut most) = (0.0, 0.0f64);
    for (i, sample) in weighted.iter().enumerate() {
        sum += sample * sample - i.checked_sub(WINDOW).map_or(0.0, |gone| weighted[gone] * weighted[gone]);
        most = most.max(sum);
    }
    (-0.691 + 10.0 * (most / WINDOW as f64).max(1e-12).log10()) as f32
}

/// A WAV file as one channel at [`RATE`]: whole numbers of 8 to 32 bits, or floats.
fn wav(d: &[u8]) -> Option<Vec<f32>> {
    const WHOLE: u16 = 1;
    const FLOAT: u16 = 3;
    /// The true kind follows further on.
    const EXTENSIBLE: u16 = 0xFFFE;
    let half = |at: usize| Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().unwrap()));
    let word = |at: usize| Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().unwrap()));
    if d.get(..4)? != b"RIFF" || d.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut format) = (12, None);
    let (data, (kind, channels, rate, bits)) = loop {
        let size = word(at + 4)? as usize;
        match &d[at..at + 4] {
            b"fmt " => {
                let kind = half(at + 8)?;
                let kind = if kind == EXTENSIBLE { half(at + 32)? } else { kind };
                format = Some((kind, usize::from(half(at + 10)?), word(at + 12)?, half(at + 22)?));
            }
            b"data" => break (&d[at + 8..d.len().min(at + 8 + size)], format?),
            _ => {}
        }
        at += 8 + size + size % 2;
    };
    if channels == 0 || rate == 0 || !matches!((kind, bits), (FLOAT, 32) | (WHOLE, 8 | 16 | 24 | 32)) {
        return None;
    }
    let sample = |s: &[u8]| match (kind, bits) {
        (FLOAT, _) => f32::from_le_bytes(s.try_into().unwrap()),
        (_, 8) => (f32::from(s[0]) - 128.0) / 128.0,
        _ => {
            let value = s.iter().rev().fold(0i32, |sum, &byte| sum << 8 | i32::from(byte));
            (value << (32 - bits)) as f32 / 2f32.powi(31)
        }
    };
    let size = usize::from(bits / 8);
    let mono = data.chunks_exact(size * channels).map(|frame| frame.chunks_exact(size).map(sample).sum::<f32>() / channels as f32);
    Some(at_rate(mono.collect(), rate as f32))
}

fn at_rate(samples: Vec<f32>, rate: f32) -> Vec<f32> {
    if rate == RATE as f32 {
        return samples;
    }
    let step = f64::from(rate) / f64::from(RATE);
    let at = |i: usize| {
        let place = i as f64 * step;
        let (whole, part) = (place as usize, place.fract() as f32);
        let (from, to) = (samples[whole], samples.get(whole + 1).copied().unwrap_or(0.0));
        from + (to - from) * part
    };
    (0..(samples.len() as f64 / step) as usize).map(at).collect()
}

/// A recording in one of the game's own `.aw` files, as loud as the game plays its voices.
pub fn from_disc(info: &WaveInfo, file: &[u8]) -> Option<Clip> {
    const LEVEL: f32 = 0.26;
    let samples = jaudio::decode_wave(info, file)?.into_iter().map(|sample| f32::from(sample) / 32768.0 * LEVEL).collect();
    (info.sample_rate >= 1000.0).then(|| at_rate(samples, info.sample_rate).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut d = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        d.extend(rate.to_le_bytes());
        d.extend([0; 6]);
        d.extend(bits.to_le_bytes());
        d.extend(b"data");
        d.extend((data.len() as u32).to_le_bytes());
        d.extend(data);
        d
    }

    #[test]
    fn sayings_are_listed_in_order() {
        assert!(SAYINGS.iter().enumerate().all(|(i, (saying, _, _))| *saying as usize == i));
    }

    #[test]
    fn only_marios_voice_says_something() {
        assert_eq!(saying_of(0x1_0004), Some(LongJump));
        assert_eq!(saying_of(0x4), None);
        let silent: Vec<u32> = (0..0x84).filter(|i| saying_of(0x1_0000 + i).is_none()).collect();
        assert_eq!(silent, [0x1D, 0x1E, 0x55, 0x73]);
    }

    #[test]
    fn wavs_of_each_size_are_read() {
        assert_eq!(wav(&file(RATE, 16, &[0, 0x40, 0, 0xC0])), Some(vec![0.5, -0.5]));
        assert_eq!(wav(&file(RATE, 8, &[192, 64])), Some(vec![0.5, -0.5]));
        assert_eq!(wav(&file(RATE, 24, &[0, 0, 0x40])), Some(vec![0.5]));
        assert_eq!(wav(&file(RATE / 2, 8, &[192, 192])).unwrap().len(), 4);
        assert_eq!(wav(b"RIFF"), None);
    }

    #[test]
    fn everyone_with_a_voice_can_jump() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../costumes/voices");
        // The voices are left out of the public source.
        if !folder.is_dir() {
            return;
        }
        let voices = Voices::read(&folder);
        for who in [Character::Wario, Character::Waluigi, Character::Toad, Character::Peach, Character::Daisy, Character::Rosalina, Character::Chimp] {
            let jumps = voices.clips(who, Jump);
            assert!(!jumps.is_empty(), "{who:?}");
            let mut loud: Vec<f32> = jumps.iter().map(|clip| loudness(clip)).collect();
            loud.sort_by(f32::total_cmp);
            assert!(loud[loud.len() / 2] < MARIOS_JUMP + 0.1, "{who:?}");
        }
        assert!(!voices.has(Character::Mario) && voices.clips(Character::Mario, Jump).is_empty());
    }
}
