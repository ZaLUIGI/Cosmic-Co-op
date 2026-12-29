//! The game's sound bank (`.baa`): sound effect names, the short note sequences that play
//! them, the instruments those notes use, and the wave tables behind the instruments.
//!
//! With these the launcher can play the game's own menu sounds, such as its cursor, decide and
//! cancel sounds, the way the game builds them: each is a few notes of a sampled instrument,
//! not a single recording. [`SoundBank::render`] plays one into a buffer.
//!
//! Only what those short sequences need is understood. A sequence that uses anything else is
//! refused rather than guessed at.

use super::be;
use super::jaudio::{self, WaveGroup, WaveInfo};

/// One note of a sound effect.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    /// When it starts, in sequence ticks from the start of the sound.
    pub start: u32,
    /// How long it is held, in ticks.
    pub length: u32,
    pub key: u8,
    pub velocity: u8,
    pub bank: u8,
    pub program: u8,
    /// This note continues the previous note of its track at a new pitch instead of
    /// starting a new one.
    pub tied: bool,
    /// Which track of the sound it belongs to.
    pub track: usize,
}

/// What an instrument plays for one key and velocity.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    /// Number of the wave table and of the wave inside it.
    pub table_id: u16,
    pub wave_id: u16,
    pub volume: f32,
    pub pitch: f32,
    /// Seconds the note takes to fade once released.
    pub release: f32,
}

/// Ticks per second of a sound effect sequence (tempo 120, 48 ticks per beat).
pub const TICKS_PER_SECOND: f32 = 96.0;
/// Envelope time units per second.
const ENVELOPE_UNITS_PER_SECOND: f32 = 600.0;
/// Fade used when an instrument has no release envelope.
const DEFAULT_RELEASE: f32 = 0.08;

const MAX_NOTES: usize = 256;
const MAX_TRACKS: usize = 16;
const MAX_STEPS: usize = 4096;

pub struct SoundBank<'a> {
    data: &'a [u8],
    /// Start of the name table and of the sequence collection.
    names: usize,
    sequences: usize,
    /// Start of each instrument bank.
    banks: Vec<usize>,
    pub wave_groups: Vec<WaveGroup>,
}

impl<'a> SoundBank<'a> {
    /// Reads the bank's table of contents. `None` if `data` is not a sound bank.
    pub fn parse(data: &'a [u8]) -> Option<SoundBank<'a>> {
        if data.get(..4)? != b"AA_<" {
            return None;
        }
        let mut names = None;
        let mut sequences = None;
        let mut banks = Vec::new();
        let mut wave_groups = Vec::new();
        let mut at = 4usize;
        for _ in 0..4096 {
            match data.get(at..at + 4)? {
                b">_AA" => break,
                b"bst " => at += 12,
                b"bstn" => {
                    names = Some(be::u32(data, at + 4)? as usize);
                    at += 12;
                }
                b"bsc " => {
                    sequences = Some(be::u32(data, at + 4)? as usize);
                    at += 12;
                }
                b"ws  " => {
                    let start = be::u32(data, at + 8)? as usize;
                    wave_groups
                        .extend(jaudio::read_wave_table(data.get(start..)?).unwrap_or_default());
                    at += 16;
                }
                b"bnk " => {
                    banks.push(be::u32(data, at + 8)? as usize);
                    at += 12;
                }
                b"bfca" => at += 8,
                _ => return None,
            }
        }
        Some(SoundBank {
            data,
            names: names?,
            sequences: sequences?,
            banks,
            wave_groups,
        })
    }

    fn name_at(&self, offset: usize) -> Option<String> {
        be::cstr(self.data, self.names + offset, 64)
    }

    /// The sound effect groups and their sounds' names, in table order.
    pub fn sound_names(&self) -> Vec<(String, Vec<String>)> {
        self.read_sound_names().unwrap_or_default()
    }

    fn read_sound_names(&self) -> Option<Vec<(String, Vec<String>)>> {
        let d = self.data;
        // The first section of the name table is the sound effects.
        let root = self.names + be::u32(d, self.names + 0x0C)? as usize;
        if be::u32(d, root)? == 0 {
            return None;
        }
        let section = self.names + be::u32(d, root + 4)? as usize;
        let group_count = (be::u32(d, section)? as usize).min(256);
        let mut out = Vec::with_capacity(group_count);
        for g in 0..group_count {
            let group = self.names + be::u32(d, section + 8 + g * 4)? as usize;
            let count = (be::u32(d, group)? as usize).min(65_536);
            let group_name = self.name_at(be::u32(d, group + 4)? as usize)?;
            let mut sounds = Vec::with_capacity(count);
            for i in 0..count {
                sounds.push(self.name_at(be::u32(d, group + 8 + i * 4)? as usize)?);
            }
            out.push((group_name, sounds));
        }
        Some(out)
    }

    /// Finds a sound effect by name: its group and its index in the group.
    pub fn find(&self, name: &str) -> Option<(usize, usize)> {
        self.sound_names()
            .iter()
            .enumerate()
            .find_map(|(g, (_, sounds))| sounds.iter().position(|s| s == name).map(|i| (g, i)))
    }

    /// Reads the notes of a sound effect by following its sequence. `None` if the sequence
    /// uses a command this reader does not know.
    pub fn notes(&self, group: usize, index: usize) -> Option<Vec<Note>> {
        let d = self.data;
        let base = self.sequences;
        if d.get(base..base + 2)? != b"SC" || group >= be::u16(d, base + 2)? as usize {
            return None;
        }
        let table = base + be::u32(d, base + 8 + group * 4)? as usize;
        if index >= be::u32(d, table)? as usize {
            return None;
        }
        let start = base + be::u32(d, table + 4 + index * 4)? as usize;

        struct Track {
            at: usize,
            tick: u32,
            bank: u8,
            program: u8,
        }
        let mut tracks = vec![Track {
            at: start,
            tick: 0,
            bank: 0,
            program: 0,
        }];
        let mut notes = Vec::new();
        let mut steps = 0;
        let mut t = 0;
        while t < tracks.len() {
            loop {
                steps += 1;
                if steps > MAX_STEPS || notes.len() > MAX_NOTES {
                    return None;
                }
                let at = tracks[t].at;
                let command = be::u8(d, at)?;
                match command {
                    // A note: key, flags, velocity, length. The track then waits for the length.
                    0x00..=0x7F => {
                        let flags = be::u8(d, at + 1)?;
                        let velocity = be::u8(d, at + 2)?;
                        let (length, used) = read_length(d, at + 3)?;
                        notes.push(Note {
                            start: tracks[t].tick,
                            length,
                            key: command,
                            velocity,
                            bank: tracks[t].bank,
                            program: tracks[t].program,
                            tied: flags & 0x80 != 0,
                            track: t,
                        });
                        tracks[t].tick = tracks[t].tick.checked_add(length)?;
                        tracks[t].at = at + 3 + used;
                    }
                    // Waits: one byte, two bytes, or a variable-length count.
                    0x80 => {
                        tracks[t].tick += be::u8(d, at + 1)? as u32;
                        tracks[t].at = at + 2;
                    }
                    0x88 => {
                        tracks[t].tick += be::u16(d, at + 1)? as u32;
                        tracks[t].at = at + 3;
                    }
                    0xF0 => {
                        let (ticks, used) = read_length(d, at + 1)?;
                        tracks[t].tick = tracks[t].tick.checked_add(ticks)?;
                        tracks[t].at = at + 1 + used;
                    }
                    // Start another track of the same sound at the given address.
                    0xC1 => {
                        if tracks.len() >= MAX_TRACKS {
                            return None;
                        }
                        let address = base + (be::u32(d, at + 1)? & 0x00FF_FFFF) as usize;
                        let (tick, bank, program) =
                            (tracks[t].tick, tracks[t].bank, tracks[t].program);
                        tracks.push(Track {
                            at: address,
                            tick,
                            bank,
                            program,
                        });
                        tracks[t].at = at + 5;
                    }
                    // A call into the bank's shared housekeeping routines (set-up, and waiting
                    // for the other tracks to finish). They play nothing, so they are skipped.
                    0xC3 => tracks[t].at = at + 4,
                    // Instrument choice: bank and program together, or one at a time.
                    0xE1 => {
                        tracks[t].bank = be::u8(d, at + 1)?;
                        tracks[t].program = be::u8(d, at + 2)?;
                        tracks[t].at = at + 3;
                    }
                    0xE2 => {
                        tracks[t].bank = be::u8(d, at + 1)?;
                        tracks[t].at = at + 2;
                    }
                    0xE3 => {
                        tracks[t].program = be::u8(d, at + 1)?;
                        tracks[t].at = at + 2;
                    }
                    // End of the track.
                    0xFF | 0xC5 => break,
                    _ => return None,
                }
            }
            t += 1;
        }
        (!notes.is_empty()).then_some(notes)
    }

    /// What the instrument `program` of `bank` plays for a key and velocity.
    pub fn region(&self, bank: u8, program: u8, key: u8, velocity: u8) -> Option<Region> {
        let d = self.data;
        let ibnk = *self.banks.iter().find(|&&at| {
            d.get(at..at + 4) == Some(b"IBNK") && be::u32(d, at + 8) == Some(bank as u32)
        })?;
        let chunk = |tag: &[u8; 4]| -> Option<usize> {
            let end = ibnk + be::u32(d, ibnk + 4)? as usize;
            let mut at = ibnk + 0x20;
            while at + 8 <= end {
                let size = be::u32(d, at + 4)? as usize;
                if d.get(at..at + 4)? == tag {
                    return Some(at);
                }
                at = (at + 8 + size + 3) & !3;
            }
            None
        };

        let list = chunk(b"LIST")?;
        if program as usize >= be::u32(d, list + 8)? as usize {
            return None;
        }
        let offset = be::u32(d, list + 12 + program as usize * 4)? as usize;
        let inst = ibnk + offset;
        if offset == 0 || d.get(inst..inst + 4)? != b"Inst" {
            return None;
        }
        let oscillator_count = be::u32(d, inst + 4)? as usize;
        if oscillator_count > 8 {
            return None;
        }
        let mut at = inst + 8 + oscillator_count * 4;
        // Instruments with extra effect entries are laid out differently; leave them alone.
        if be::u32(d, at)? != 0 {
            return None;
        }
        at += 4;
        let key_regions = be::u32(d, at)? as usize;
        at += 4;
        let mut found = None;
        for _ in 0..key_regions.min(128) {
            let top_key = be::u8(d, at)?;
            let velocity_regions = be::u32(d, at + 4)? as usize;
            at += 8;
            for _ in 0..velocity_regions.min(128) {
                let top_velocity = be::u8(d, at)?;
                if found.is_none() && key <= top_key && velocity <= top_velocity {
                    found = Some((
                        be::u16(d, at + 4)?,
                        be::u16(d, at + 6)?,
                        be::f32(d, at + 8)?,
                        be::f32(d, at + 12)?,
                    ));
                }
                at += 16;
            }
        }
        let (table_id, wave_id, volume, pitch) = found?;
        let instrument_volume = be::f32(d, at)?;
        let instrument_pitch = be::f32(d, at + 4)?;

        // The release time comes from the first oscillator's release envelope, when it has one.
        let release = (|| -> Option<f32> {
            let index = be::u32(d, inst + 8)? as usize;
            let oscillators = chunk(b"OSCT")?;
            if oscillator_count == 0 || index >= be::u32(d, oscillators + 8)? as usize {
                return None;
            }
            let oscillator = oscillators + 12 + index * 28;
            if d.get(oscillator..oscillator + 4)? != b"Osci" || be::u8(d, oscillator + 4)? != 0 {
                return None;
            }
            let envelopes = chunk(b"ENVT")? + 8;
            let table = envelopes + be::u32(d, oscillator + 16)? as usize;
            let time = be::u16(d, table + 2)?;
            Some(time as f32 / ENVELOPE_UNITS_PER_SECOND)
        })()
        .unwrap_or(DEFAULT_RELEASE);

        Some(Region {
            table_id,
            wave_id,
            volume: volume * instrument_volume,
            pitch: pitch * instrument_pitch,
            release: release.clamp(0.005, 3.0),
        })
    }

    /// The `.aw` file and description of a numbered wave.
    pub fn wave(&self, table_id: u16, wave_id: u16) -> Option<(&str, &WaveInfo)> {
        self.wave_groups
            .iter()
            .filter(|g| g.table_id == table_id as u32)
            .find_map(|g| {
                let index = g.wave_ids.iter().position(|id| *id == wave_id)?;
                Some((g.aw_name.as_str(), g.waves.get(index)?))
            })
    }

    /// Plays the named sound effect into a mono buffer at `rate` samples per second.
    /// `read_wave` fetches a wave's decoded samples given its `.aw` file name and description.
    /// `None` if the sound does not exist or cannot be played faithfully.
    pub fn render(
        &self,
        name: &str,
        rate: u32,
        mut read_wave: impl FnMut(&str, &WaveInfo) -> Option<Vec<i16>>,
    ) -> Option<Vec<f32>> {
        let (group, index) = self.find(name)?;
        let notes = self.notes(group, index)?;

        /// A stretch of one voice at a constant pitch.
        struct Segment {
            start: f32,
            step: f64,
        }
        struct Voice {
            samples: Vec<i16>,
            info: WaveInfo,
            segments: Vec<Segment>,
            held_until: f32,
            release: f32,
            gain: f32,
            track: usize,
        }
        let mut voices: Vec<Voice> = Vec::new();
        for note in &notes {
            let region = self.region(note.bank, note.program, note.key, note.velocity)?;
            let (aw_name, info) = self.wave(region.table_id, region.wave_id)?;
            let start = note.start as f32 / TICKS_PER_SECOND;
            let end = (note.start + note.length) as f32 / TICKS_PER_SECOND;
            let step = 2f64.powf((note.key as f64 - info.root_key as f64) / 12.0)
                * region.pitch as f64
                * info.sample_rate as f64
                / rate as f64;
            if !(step.is_finite() && step > 0.0) {
                return None;
            }
            // A tied note bends the track's sounding voice to a new pitch and holds it longer.
            if note.tied {
                if let Some(voice) = voices.iter_mut().rev().find(|v| v.track == note.track) {
                    voice.segments.push(Segment { start, step });
                    voice.held_until = end;
                    continue;
                }
            }
            let velocity = note.velocity as f32 / 127.0;
            voices.push(Voice {
                samples: read_wave(aw_name, info)?,
                info: info.clone(),
                segments: vec![Segment { start, step }],
                held_until: end,
                release: region.release,
                gain: velocity * velocity * region.volume,
                track: note.track,
            });
        }

        let length = voices
            .iter()
            .map(|v| v.held_until + v.release)
            .fold(0.0f32, f32::max)
            .min(8.0);
        let frames = (length * rate as f32) as usize + 1;
        let mut out = vec![0.0f32; frames];
        for voice in &voices {
            let first = (voice.segments[0].start * rate as f32) as usize;
            let loop_end = (voice.info.loop_end as usize).min(voice.samples.len());
            let loop_start = (voice.info.loop_start as usize).min(loop_end);
            let looped = voice.info.looped && loop_end > loop_start + 1;
            let mut position = 0.0f64;
            let mut segment = 0;
            for (frame, slot) in out.iter_mut().enumerate().skip(first) {
                let time = frame as f32 / rate as f32;
                while segment + 1 < voice.segments.len()
                    && time >= voice.segments[segment + 1].start
                {
                    segment += 1;
                }
                // Full level while held, then a fade that eases out.
                let level = if time <= voice.held_until {
                    1.0
                } else {
                    let x = (time - voice.held_until) / voice.release;
                    if x >= 1.0 {
                        break;
                    }
                    (1.0 - x) * (1.0 - x)
                };
                let i = position as usize;
                if i + 1 >= voice.samples.len() {
                    break;
                }
                let t = (position - i as f64) as f32;
                let a = voice.samples[i] as f32;
                let b = voice.samples[i + 1] as f32;
                *slot += (a + (b - a) * t) / 32768.0 * level * voice.gain;
                position += voice.segments[segment].step;
                if looped && position >= loop_end as f64 {
                    position -= (loop_end - loop_start) as f64;
                }
            }
        }

        // Trim trailing silence and bring the peak to a common level.
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        if peak <= 1e-5 {
            return None;
        }
        let last = out
            .iter()
            .rposition(|s| s.abs() > peak * 0.002)
            .unwrap_or(0);
        out.truncate(last + 1);
        let scale = 0.7 / peak;
        out.iter_mut().for_each(|s| *s *= scale);
        Some(out)
    }
}

/// A variable-length count: seven bits per byte, most significant first, with the top bit set on
/// every byte but the last. Returns the value and how many bytes it used.
fn read_length(d: &[u8], at: usize) -> Option<(u32, usize)> {
    let mut value = 0u32;
    for i in 0..4 {
        let byte = be::u8(d, at + i)?;
        value = (value << 7) | (byte & 0x7F) as u32;
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::encode::{BankSpec, InstrumentSpec, SoundSpec, WaveSpec, baa_build};
    use super::*;

    /// One table with a 440 Hz and an 880 Hz tone, two instruments, and four sounds.
    fn bank() -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
        let rate = 16_000.0;
        let tone = |hz: f32, n: usize| -> Vec<i16> {
            (0..n)
                .map(|i| ((std::f32::consts::TAU * hz * i as f32 / rate).sin() * 12_000.0) as i16)
                .collect()
        };
        baa_build(&BankSpec {
            table_id: 64,
            aw_name: "B64test_0.aw",
            waves: vec![
                WaveSpec {
                    samples: tone(440.0, 8000),
                    sample_rate: rate,
                    root_key: 69,
                },
                WaveSpec {
                    samples: tone(880.0, 8000),
                    sample_rate: rate,
                    root_key: 81,
                },
            ],
            bank_id: 64,
            instruments: vec![
                // Program 0: low keys use wave 0, the rest use wave 1 at a third of its pitch.
                InstrumentSpec {
                    regions: vec![(72, 0, 1.0, 1.0), (127, 1, 0.5, 0.5)],
                    release_units: 300,
                },
                InstrumentSpec {
                    regions: vec![(127, 1, 1.0, 1.0)],
                    release_units: 60,
                },
            ],
            sounds: vec![
                // One held note: program 0, key 69, 48 ticks.
                SoundSpec {
                    name: "SE_SY_ONE",
                    sequence: vec![
                        0xC1, 0x00, 0xFF, 0xFF, 0xFF, 0xC3, 0x00, 0x00, 0x57, 0xFF, 0xC3, 0x00,
                        0x00, 0x40, 0xE1, 64, 0, 69, 0x00, 100, 48, 0xFF,
                    ],
                    child_at: Some(10),
                },
                // Two notes in a row on a second track; the second note's length is two bytes.
                SoundSpec {
                    name: "SE_SY_TWO",
                    sequence: vec![
                        0xC1, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xE1, 64, 1, 81, 0x00, 127, 12, 93,
                        0x00, 64, 0x81, 0x10, 0xFF,
                    ],
                    child_at: Some(6),
                },
                // A glide: three tied notes.
                SoundSpec {
                    name: "SE_SY_GLIDE",
                    sequence: vec![
                        0xE1, 64, 1, 81, 0x40, 120, 4, 83, 0xC0, 120, 4, 85, 0x80, 120, 4, 0xFF,
                    ],
                    child_at: None,
                },
                // A command this reader does not know.
                SoundSpec {
                    name: "SE_SY_ODD",
                    sequence: vec![0xE1, 64, 0, 0xA7, 0x01, 69, 0, 100, 4, 0xFF],
                    child_at: None,
                },
            ],
        })
    }

    fn reader(files: &[(String, Vec<u8>)]) -> impl FnMut(&str, &WaveInfo) -> Option<Vec<i16>> + '_ {
        move |name, info| {
            let (_, bytes) = files.iter().find(|(n, _)| n == name)?;
            jaudio::decode_wave(info, bytes)
        }
    }

    #[test]
    fn contents_are_listed() {
        let (data, _) = bank();
        let bank = SoundBank::parse(&data).unwrap();
        let names = bank.sound_names();
        assert_eq!(names.len(), 1);
        assert_eq!(names[0].0, "SYSTEM");
        assert_eq!(
            names[0].1,
            vec!["SE_SY_ONE", "SE_SY_TWO", "SE_SY_GLIDE", "SE_SY_ODD"]
        );
        assert_eq!(bank.find("SE_SY_GLIDE"), Some((0, 2)));
        assert_eq!(bank.find("SE_SY_MISSING"), None);
        assert_eq!(bank.wave_groups.len(), 1);
        assert_eq!(bank.wave_groups[0].table_id, 64);
        let (aw, info) = bank.wave(64, 1).unwrap();
        assert_eq!((aw, info.root_key), ("B64test_0.aw", 81));
        assert!(bank.wave(64, 9).is_none());
        assert!(bank.wave(3, 0).is_none());
        assert!(SoundBank::parse(b"RARC").is_none());
    }

    #[test]
    fn sequences_become_notes() {
        let (data, _) = bank();
        let bank = SoundBank::parse(&data).unwrap();

        let one = bank.notes(0, 0).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(
            one[0],
            Note {
                start: 0,
                length: 48,
                key: 69,
                velocity: 100,
                bank: 64,
                program: 0,
                tied: false,
                track: 1
            }
        );

        let two = bank.notes(0, 1).unwrap();
        assert_eq!(two.len(), 2);
        assert_eq!((two[0].key, two[0].start, two[0].length), (81, 0, 12));
        // The second note starts when the first ends; its length uses the two-byte form.
        assert_eq!((two[1].key, two[1].start, two[1].length), (93, 12, 144));
        assert_eq!((two[1].bank, two[1].program), (64, 1));

        let glide = bank.notes(0, 2).unwrap();
        assert_eq!(
            glide.iter().map(|n| n.tied).collect::<Vec<_>>(),
            vec![false, true, true]
        );
        assert_eq!(
            glide.iter().map(|n| n.start).collect::<Vec<_>>(),
            vec![0, 4, 8]
        );

        assert!(
            bank.notes(0, 3).is_none(),
            "an unknown command refuses the sound"
        );
        assert!(bank.notes(0, 4).is_none());
        assert!(bank.notes(1, 0).is_none());
    }

    #[test]
    fn instruments_pick_a_wave_by_key() {
        let (data, _) = bank();
        let bank = SoundBank::parse(&data).unwrap();
        let low = bank.region(64, 0, 60, 100).unwrap();
        assert_eq!(
            (low.table_id, low.wave_id, low.volume, low.pitch),
            (64, 0, 1.0, 1.0)
        );
        assert_eq!(low.release, 0.5);
        let high = bank.region(64, 0, 90, 100).unwrap();
        assert_eq!((high.wave_id, high.volume, high.pitch), (1, 0.5, 0.5));
        assert_eq!(bank.region(64, 1, 10, 10).unwrap().release, 0.1);
        assert!(bank.region(64, 2, 60, 100).is_none());
        assert!(bank.region(65, 0, 60, 100).is_none());
    }

    /// The strongest frequency in `samples`, by counting zero crossings.
    fn pitch(samples: &[f32], rate: f32) -> f32 {
        let crossings = samples
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count();
        crossings as f32 * rate / samples.len() as f32
    }

    #[test]
    fn a_held_note_plays_at_its_pitch_then_fades() {
        let (data, files) = bank();
        let bank = SoundBank::parse(&data).unwrap();
        let rate = 32_000;
        let out = bank.render("SE_SY_ONE", rate, reader(&files)).unwrap();
        // Held for 48 ticks (0.5 s) and released over 300 units (0.5 s); the wave itself is
        // only half a second long, so the sound ends there.
        let seconds = out.len() as f32 / rate as f32;
        assert!((0.45..=0.55).contains(&seconds), "length {seconds}");
        let hz = pitch(&out[..8000], rate as f32);
        assert!((hz - 440.0).abs() < 8.0, "pitch {hz}");
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.7).abs() < 1e-3);
    }

    #[test]
    fn notes_in_a_row_play_one_after_the_other_at_their_own_pitch() {
        let (data, files) = bank();
        let bank = SoundBank::parse(&data).unwrap();
        let rate = 32_000;
        let out = bank.render("SE_SY_TWO", rate, reader(&files)).unwrap();
        // First note: key 81 on the 880 Hz wave for 12 ticks (0.125 s).
        let first = pitch(&out[400..3600], rate as f32);
        assert!((first - 880.0).abs() < 25.0, "first pitch {first}");
        // Second note: an octave up, starting at 0.125 s; the first has faded 0.1 s later.
        let second = pitch(&out[8000..11_500], rate as f32);
        assert!((second - 1760.0).abs() < 40.0, "second pitch {second}");
        // Quieter too: velocity 64 against 127.
        let level = |s: &[f32]| s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(level(&out[8000..11_500]) < level(&out[400..3600]) * 0.4);
    }

    #[test]
    fn tied_notes_bend_one_voice() {
        let (data, files) = bank();
        let bank = SoundBank::parse(&data).unwrap();
        let rate = 32_000;
        let out = bank.render("SE_SY_GLIDE", rate, reader(&files)).unwrap();
        // 4 ticks each: 880 Hz, then two semitones up, then four.
        let step = (4.0 / TICKS_PER_SECOND * rate as f32) as usize;
        let a = pitch(&out[..step], rate as f32);
        let c = pitch(&out[step * 2..step * 3], rate as f32);
        assert!((a - 880.0).abs() < 60.0, "start pitch {a}");
        assert!(
            (c - 880.0 * 2f32.powf(4.0 / 12.0)).abs() < 80.0,
            "end pitch {c}"
        );
        // One voice throughout: no restart, so the level never drops between the notes.
        let dip = out[step - 40..step + 40]
            .iter()
            .fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(dip > 0.3);
    }

    #[test]
    fn unplayable_sounds_are_refused() {
        let (data, files) = bank();
        let bank = SoundBank::parse(&data).unwrap();
        assert!(bank.render("SE_SY_ODD", 32_000, reader(&files)).is_none());
        assert!(
            bank.render("SE_SY_MISSING", 32_000, reader(&files))
                .is_none()
        );
        // A wave that cannot be read refuses the sound too.
        assert!(bank.render("SE_SY_ONE", 32_000, |_, _| None).is_none());
    }

    #[test]
    fn lengths_use_seven_bits_per_byte() {
        assert_eq!(read_length(&[0x06], 0), Some((6, 1)));
        assert_eq!(read_length(&[0x81, 0x2F], 0), Some((175, 2)));
        assert_eq!(read_length(&[0x81, 0x80, 0x00], 0), Some((16384, 3)));
        assert_eq!(read_length(&[0x81], 0), None);
        assert_eq!(read_length(&[0xFF, 0xFF, 0xFF, 0xFF, 0x00], 0), None);
    }

    #[test]
    fn damaged_banks_never_panic() {
        let (data, files) = bank();
        for cut in (0..data.len()).step_by(11) {
            if let Some(bank) = SoundBank::parse(&data[..cut]) {
                let _ = bank.sound_names();
                let _ = bank.render("SE_SY_ONE", 16_000, reader(&files));
            }
        }
        for i in (0..data.len()).step_by(3) {
            let mut bad = data.clone();
            bad[i] ^= 0xFF;
            if let Some(bank) = SoundBank::parse(&bad) {
                let _ = bank.sound_names();
                for name in ["SE_SY_ONE", "SE_SY_TWO", "SE_SY_GLIDE"] {
                    let _ = bank.render(name, 16_000, reader(&files));
                }
            }
        }
    }
}
