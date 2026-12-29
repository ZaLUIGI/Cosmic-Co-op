//! The game's sampled sounds: wave tables (`WSYS`) that describe the samples stored in `.aw`
//! files, and the sample encodings those files use.

use super::be;

pub const FORMAT_ADPCM4: u8 = 0;
pub const FORMAT_ADPCM2: u8 = 1;
pub const FORMAT_PCM8: u8 = 2;
pub const FORMAT_PCM16: u8 = 3;

/// One sample inside an `.aw` file.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveInfo {
    pub format: u8,
    /// MIDI key the sample plays at its recorded pitch.
    pub root_key: u8,
    pub sample_rate: f32,
    /// Byte offset and length inside the `.aw` file.
    pub offset: u32,
    pub length: u32,
    pub looped: bool,
    pub loop_start: u32,
    pub loop_end: u32,
    pub sample_count: u32,
}

impl WaveInfo {
    /// Samples the encoded data holds, from its byte length.
    pub fn decoded_samples(&self) -> usize {
        let bytes = self.length as usize;
        match self.format {
            FORMAT_ADPCM4 => bytes / 9 * 16,
            FORMAT_ADPCM2 => bytes / 5 * 16,
            FORMAT_PCM8 => bytes,
            FORMAT_PCM16 => bytes / 2,
            _ => 0,
        }
    }

    pub fn seconds(&self) -> f32 {
        if self.sample_rate > 0.0 {
            self.decoded_samples() as f32 / self.sample_rate
        } else {
            0.0
        }
    }
}

/// The samples of one `.aw` file.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveGroup {
    pub aw_name: String,
    pub waves: Vec<WaveInfo>,
    /// Number of the wave table this group belongs to; instruments refer to it.
    pub table_id: u32,
    /// The number instruments use for each wave, parallel to `waves`. Empty when the table
    /// does not list them.
    pub wave_ids: Vec<u16>,
}

const MAX_GROUPS: usize = 4096;
const MAX_WAVES: usize = 65_536;

/// Finds every wave table in `blob` (a sound-bank file such as a `.baa`, already decompressed)
/// and returns the groups they describe. Tables that do not parse are skipped.
pub fn find_wave_groups(blob: &[u8]) -> Vec<WaveGroup> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(pos) = find(blob, b"WSYS", from) {
        if let Some(groups) = read_wave_table(&blob[pos..]) {
            out.extend(groups);
        }
        from = pos + 4;
    }
    out
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// Reads one wave table (`WSYS`) that starts at the beginning of `d`. Offsets inside it are
/// relative to its own start.
pub fn read_wave_table(d: &[u8]) -> Option<Vec<WaveGroup>> {
    if d.get(..4)? != b"WSYS" {
        return None;
    }
    let winf = be::u32(d, 0x10)? as usize;
    if d.get(winf..winf.checked_add(4)?)? != b"WINF" {
        return None;
    }
    let group_count = be::u32(d, winf + 4)? as usize;
    if group_count > MAX_GROUPS {
        return None;
    }
    let table_id = be::u32(d, 0x08)?;
    let wbct = be::u32(d, 0x14)? as usize;
    let mut groups = Vec::with_capacity(group_count);
    for g in 0..group_count {
        let group = be::u32(d, winf + 8 + g * 4)? as usize;
        let aw_name = be::cstr(d, group, 0x70)?;
        let wave_count = be::u32(d, group + 0x70)? as usize;
        if wave_count > MAX_WAVES {
            return None;
        }
        let mut waves = Vec::with_capacity(wave_count);
        for w in 0..wave_count {
            let wave = be::u32(d, group + 0x74 + w * 4)? as usize;
            waves.push(WaveInfo {
                format: be::u8(d, wave + 0x01)?,
                root_key: be::u8(d, wave + 0x02)?,
                sample_rate: be::f32(d, wave + 0x04)?,
                offset: be::u32(d, wave + 0x08)?,
                length: be::u32(d, wave + 0x0C)?,
                looped: be::u32(d, wave + 0x10)? != 0,
                loop_start: be::u32(d, wave + 0x14)?,
                loop_end: be::u32(d, wave + 0x18)?,
                sample_count: be::u32(d, wave + 0x1C)?,
            });
        }
        let wave_ids = read_wave_ids(d, wbct, g, wave_count).unwrap_or_default();
        groups.push(WaveGroup {
            aw_name,
            waves,
            table_id,
            wave_ids,
        });
    }
    Some(groups)
}

/// The wave numbers of group `g`, from the table's scene list: each scene holds one entry per
/// wave, in the same order as the wave descriptions.
fn read_wave_ids(d: &[u8], wbct: usize, g: usize, wave_count: usize) -> Option<Vec<u16>> {
    if d.get(wbct..wbct.checked_add(4)?)? != b"WBCT" || g >= be::u32(d, wbct + 8)? as usize {
        return None;
    }
    let scene = be::u32(d, wbct + 12 + g * 4)? as usize;
    if d.get(scene..scene.checked_add(4)?)? != b"SCNE" {
        return None;
    }
    let list = be::u32(d, scene + 12)? as usize;
    if d.get(list..list.checked_add(4)?)? != b"C-DF" || be::u32(d, list + 4)? as usize != wave_count
    {
        return None;
    }
    let mut ids = Vec::with_capacity(wave_count);
    for i in 0..wave_count {
        let entry = be::u32(d, list + 8 + i * 4)? as usize;
        ids.push(be::u16(d, entry + 2)?);
    }
    Some(ids)
}

/// Prediction coefficients for the ADPCM encodings, as pairs for the last two samples.
const ADPCM_COEFFICIENTS: [[i32; 2]; 16] = [
    [0, 0],
    [0x0800, 0],
    [0, 0x0800],
    [0x0400, 0x0400],
    [0x1000, -0x0800],
    [0x0E00, -0x0600],
    [0x0C00, -0x0400],
    [0x1200, -0x0A00],
    [0x1068, -0x08C8],
    [0x12C0, -0x08FC],
    [0x1400, -0x0C00],
    [0x0800, -0x0800],
    [0x0400, -0x0400],
    [-0x0400, 0x0400],
    [-0x0400, 0],
    [-0x0800, 0],
];

/// Decodes one wave to 16-bit mono samples. `aw` is the whole `.aw` file.
pub fn decode_wave(info: &WaveInfo, aw: &[u8]) -> Option<Vec<i16>> {
    let start = info.offset as usize;
    let data = aw.get(start..start.checked_add(info.length as usize)?)?;
    let mut out = match info.format {
        FORMAT_ADPCM4 => decode_adpcm(data, 9, 4),
        FORMAT_ADPCM2 => decode_adpcm(data, 5, 2),
        FORMAT_PCM8 => data.iter().map(|b| (*b as i8 as i16) << 8).collect(),
        FORMAT_PCM16 => data
            .chunks_exact(2)
            .map(|p| i16::from_be_bytes([p[0], p[1]]))
            .collect(),
        _ => return None,
    };
    // The table's own sample count is authoritative when it is shorter than the padded data.
    let count = info.sample_count as usize;
    if count > 0 && count < out.len() {
        out.truncate(count);
    }
    Some(out)
}

/// Each frame is a header byte (scale shift in the high nibble, coefficient pair in the low
/// nibble) followed by 16 samples of `bits` bits each.
fn decode_adpcm(data: &[u8], frame_len: usize, bits: u32) -> Vec<i16> {
    let mut out = Vec::with_capacity(data.len() / frame_len * 16);
    let (mut hist1, mut hist2) = (0i32, 0i32);
    // 4-bit samples are scaled by 2^11 and 2-bit samples by 2^13 before the shift below.
    let base_shift = if bits == 4 { 11 } else { 13 };
    for frame in data.chunks_exact(frame_len) {
        let shift = (frame[0] >> 4) as u32;
        let [c1, c2] = ADPCM_COEFFICIENTS[(frame[0] & 0xF) as usize];
        for i in 0..16usize {
            let raw = if bits == 4 {
                let byte = frame[1 + i / 2];
                if i % 2 == 0 { byte >> 4 } else { byte & 0xF }
            } else {
                (frame[1 + i / 4] >> (6 - 2 * (i % 4))) & 0x3
            };
            // Sign-extend the 4-bit or 2-bit value.
            let delta = ((raw as i32) << (32 - bits)) >> (32 - bits);
            let scaled = (delta as i64) << (base_shift + shift);
            let predicted = c1 as i64 * hist1 as i64 + c2 as i64 * hist2 as i64;
            let sample = ((scaled + predicted) >> 11).clamp(i16::MIN as i64, i16::MAX as i64);
            out.push(sample as i16);
            hist2 = hist1;
            hist1 = sample as i32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::encode::{WaveSpec, wsys_build};
    use super::*;

    fn tone(samples: usize, period: usize) -> Vec<i16> {
        (0..samples)
            .map(|i| ((i % period) as i32 * 20_000 / period as i32 - 10_000) as i16)
            .collect()
    }

    #[test]
    fn wave_table_lists_every_sample() {
        let a = tone(400, 40);
        let b = tone(123, 9);
        let c = tone(64, 16);
        let (wsys, files) = wsys_build(&[
            (
                "Sys_0.aw",
                vec![
                    WaveSpec {
                        samples: a.clone(),
                        sample_rate: 32000.0,
                        root_key: 60,
                    },
                    WaveSpec {
                        samples: b.clone(),
                        sample_rate: 22050.0,
                        root_key: 72,
                    },
                ],
            ),
            (
                "Voice_0.aw",
                vec![WaveSpec {
                    samples: c.clone(),
                    sample_rate: 16000.0,
                    root_key: 48,
                }],
            ),
        ]);
        // The table sits somewhere inside a bigger bank file.
        let mut bank = b"AA_<junk before".to_vec();
        bank.extend_from_slice(&wsys);
        bank.extend_from_slice(b">_AA");

        let groups = find_wave_groups(&bank);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].aw_name, "Sys_0.aw");
        assert_eq!(groups[0].waves.len(), 2);
        assert_eq!(groups[1].aw_name, "Voice_0.aw");
        // Wave numbers run on across the groups of one table.
        assert_eq!(groups[0].table_id, 1);
        assert_eq!(groups[0].wave_ids, vec![0, 1]);
        assert_eq!(groups[1].wave_ids, vec![2]);
        let info = &groups[0].waves[1];
        assert_eq!(info.format, FORMAT_PCM16);
        assert_eq!(info.root_key, 72);
        assert_eq!(info.sample_rate, 22050.0);
        assert_eq!(info.decoded_samples(), 123);
        assert!((info.seconds() - 123.0 / 22050.0).abs() < 1e-6);
        assert!(!info.looped);

        assert_eq!(decode_wave(&groups[0].waves[0], &files[0].1).unwrap(), a);
        assert_eq!(decode_wave(info, &files[0].1).unwrap(), b);
        assert_eq!(decode_wave(&groups[1].waves[0], &files[1].1).unwrap(), c);
        // A wave that runs past the end of its file is refused.
        assert!(decode_wave(&groups[0].waves[0], &files[1].1).is_none());
    }

    #[test]
    fn adpcm4_without_prediction_is_scaled_nibbles() {
        // Coefficient pair 0 predicts nothing, so each sample is its nibble shifted by the scale.
        let frame = [0x30, 0x12, 0x7F, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00];
        let out = decode_adpcm(&frame, 9, 4);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[..6], &[8, 16, 56, -8, -64, 0]);
    }

    #[test]
    fn adpcm4_prediction_follows_the_last_samples() {
        // Pair 1 is (0x800, 0): each sample is its delta plus the previous sample. A frame of
        // +1 deltas with no scaling therefore counts up from the history.
        let frame = [0x01, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11];
        let out = decode_adpcm(&frame, 9, 4);
        assert_eq!(out, (1..=16).collect::<Vec<i16>>());
        // History carries over into the next frame.
        let two = [frame, frame].concat();
        let out = decode_adpcm(&two, 9, 4);
        assert_eq!(out[16..], (17..=32).collect::<Vec<i16>>()[..]);
    }

    #[test]
    fn adpcm_clamps_to_sixteen_bits() {
        // A large scale pushes both the most negative and the most positive nibble out of range.
        let frame = [0xD0, 0x87, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        let out = decode_adpcm(&frame, 9, 4);
        assert_eq!(out[0], i16::MIN);
        assert_eq!(out[1], i16::MAX);
    }

    #[test]
    fn adpcm2_uses_two_bit_samples() {
        // Scale shift 0: the values 0, 1, -2, -1 times 4.
        let frame = [0x00, 0b00_01_10_11, 0, 0, 0];
        let out = decode_adpcm(&frame, 5, 2);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[..4], &[0, 4, -8, -4]);
    }

    #[test]
    fn pcm8_and_sample_count_trim() {
        let aw = [0x7F, 0x80, 0x01, 0x00];
        let info = WaveInfo {
            format: FORMAT_PCM8,
            root_key: 60,
            sample_rate: 8000.0,
            offset: 0,
            length: 4,
            looped: false,
            loop_start: 0,
            loop_end: 0,
            sample_count: 3,
        };
        assert_eq!(
            decode_wave(&info, &aw).unwrap(),
            vec![0x7F00, i16::MIN, 0x0100]
        );
        let unknown = WaveInfo { format: 9, ..info };
        assert!(decode_wave(&unknown, &aw).is_none());
    }

    #[test]
    fn damaged_tables_never_panic() {
        assert!(find_wave_groups(b"WSYS").is_empty());
        assert!(find_wave_groups(&[0; 64]).is_empty());
        let (wsys, _) = wsys_build(&[(
            "A.aw",
            vec![WaveSpec {
                samples: tone(32, 8),
                sample_rate: 8000.0,
                root_key: 60,
            }],
        )]);
        for cut in 0..wsys.len() {
            let _ = find_wave_groups(&wsys[..cut]);
        }
        for i in 0..wsys.len() {
            let mut bad = wsys.clone();
            bad[i] ^= 0xFF;
            let _ = find_wave_groups(&bad);
        }
    }
}
