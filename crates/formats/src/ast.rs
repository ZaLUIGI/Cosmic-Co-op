//! AST music streams (`STRM`): the game's recorded music, stored in blocks with a loop point.
//! The launcher plays the game's title-screen music from one of these.

use super::be;

/// A decoded stream: interleaved stereo samples and where it loops.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub sample_rate: u32,
    /// Left and right samples in turn.
    pub samples: Vec<i16>,
    /// Frame the music jumps back to when it reaches `loop_end`.
    pub loop_start: usize,
    /// One past the last frame played before looping.
    pub loop_end: usize,
}

impl Stream {
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    pub fn seconds(&self) -> f32 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames() as f32 / self.sample_rate as f32
        }
    }
}

const FORMAT_ADPCM: u16 = 0;
const FORMAT_PCM16: u16 = 1;
const HEADER_LEN: usize = 0x40;
const BLOCK_HEADER_LEN: usize = 0x20;
/// Longest stream accepted: ten minutes at 48 kHz.
const MAX_FRAMES: usize = 48_000 * 600;

/// Prediction coefficients of the 4-bit ADPCM encoding, shared with the sampled sounds.
const COEFFICIENTS: [[i32; 2]; 16] = [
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

/// Decodes 9-byte ADPCM frames (16 samples each) onto `out`, carrying `history` between calls.
fn decode_adpcm(data: &[u8], history: &mut [i32; 2], out: &mut Vec<i16>) {
    for frame in data.chunks_exact(9) {
        let shift = (frame[0] >> 4) as u32;
        let [c1, c2] = COEFFICIENTS[(frame[0] & 0xF) as usize];
        for i in 0..16 {
            let byte = frame[1 + i / 2];
            let nibble = if i % 2 == 0 { byte >> 4 } else { byte & 0xF };
            let delta = ((nibble as i32) << 28) >> 28;
            let scaled = (delta as i64) << (11 + shift);
            let predicted = c1 as i64 * history[0] as i64 + c2 as i64 * history[1] as i64;
            let sample = ((scaled + predicted) >> 11).clamp(i16::MIN as i64, i16::MAX as i64);
            out.push(sample as i16);
            history[1] = history[0];
            history[0] = sample as i32;
        }
    }
}

/// Decodes a whole stream to stereo. A mono stream is played on both sides; of a stream with
/// more than two channels (the game layers some of its music) the first two are used.
pub fn decode(d: &[u8]) -> Option<Stream> {
    if d.get(..4)? != b"STRM" {
        return None;
    }
    let format = be::u16(d, 0x08)?;
    let channels = be::u16(d, 0x0C)? as usize;
    let looped = be::u16(d, 0x0E)? != 0;
    let sample_rate = be::u32(d, 0x10)?;
    let total = be::u32(d, 0x14)? as usize;
    let loop_start = be::u32(d, 0x18)? as usize;
    let loop_end = be::u32(d, 0x1C)? as usize;
    if !(1..=16).contains(&channels)
        || !(8_000..=96_000).contains(&sample_rate)
        || total == 0
        || total > MAX_FRAMES
        || !matches!(format, FORMAT_ADPCM | FORMAT_PCM16)
    {
        return None;
    }

    let used = channels.min(2);
    let mut decoded: Vec<Vec<i16>> = vec![Vec::with_capacity(total + 64); used];
    let mut history = [[0i32; 2]; 2];
    let mut at = HEADER_LEN;
    while decoded[0].len() < total {
        if d.get(at..at + 4) != Some(b"BLCK") {
            break;
        }
        let size = be::u32(d, at + 4)? as usize;
        if size == 0 {
            break;
        }
        let body = at + BLOCK_HEADER_LEN;
        for (channel, out) in decoded.iter_mut().enumerate() {
            let start = body.checked_add(size.checked_mul(channel)?)?;
            // A file cut short still plays as far as it goes.
            let end = (start + size).min(d.len());
            let Some(data) = d.get(start..end) else { break };
            match format {
                FORMAT_PCM16 => {
                    out.extend(
                        data.chunks_exact(2)
                            .map(|p| i16::from_be_bytes([p[0], p[1]])),
                    );
                }
                _ => decode_adpcm(data, &mut history[channel], out),
            }
        }
        at = body.checked_add(size.checked_mul(channels)?)?;
    }

    let frames = decoded.iter().map(Vec::len).min()?.min(total);
    if frames == 0 {
        return None;
    }
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        samples.push(decoded[0][i]);
        samples.push(decoded[used - 1][i]);
    }
    // Without a usable loop range the whole stream repeats.
    let loop_end = if looped && loop_end > 0 {
        loop_end.min(frames)
    } else {
        frames
    };
    let loop_start = if looped && loop_start < loop_end {
        loop_start
    } else {
        0
    };
    Some(Stream {
        sample_rate,
        samples,
        loop_start,
        loop_end,
    })
}

#[cfg(test)]
mod tests {
    use super::super::encode::ast_build;
    use super::*;

    fn ramp(frames: usize, step: i16) -> Vec<i16> {
        (0..frames).map(|i| (i as i16).wrapping_mul(step)).collect()
    }

    #[test]
    fn stereo_pcm_round_trips_with_its_loop() {
        let left = ramp(700, 3);
        let right = ramp(700, -5);
        // Blocks of 256 samples: two full blocks and a short one.
        let file = ast_build(
            &[left.clone(), right.clone()],
            32_000,
            Some((123, 650)),
            256,
        );
        let stream = decode(&file).unwrap();
        assert_eq!(stream.sample_rate, 32_000);
        assert_eq!(stream.frames(), 700);
        assert_eq!((stream.loop_start, stream.loop_end), (123, 650));
        for i in [0, 1, 255, 256, 257, 511, 512, 699] {
            assert_eq!(stream.samples[i * 2], left[i], "left frame {i}");
            assert_eq!(stream.samples[i * 2 + 1], right[i], "right frame {i}");
        }
        assert!((stream.seconds() - 700.0 / 32_000.0).abs() < 1e-6);
    }

    #[test]
    fn mono_plays_on_both_sides_and_extra_channels_are_dropped() {
        let mono = ramp(100, 7);
        let stream = decode(&ast_build(&[mono.clone()], 22_050, None, 64)).unwrap();
        assert_eq!(stream.frames(), 100);
        assert_eq!(stream.samples[10], stream.samples[11]);
        assert_eq!(stream.samples[10], mono[5]);
        // No loop marked: the whole stream repeats.
        assert_eq!((stream.loop_start, stream.loop_end), (0, 100));

        let four = [ramp(90, 1), ramp(90, 2), ramp(90, 3), ramp(90, 4)];
        let stream = decode(&ast_build(&four, 32_000, None, 32)).unwrap();
        assert_eq!(stream.frames(), 90);
        assert_eq!(stream.samples[20 * 2], four[0][20]);
        assert_eq!(stream.samples[20 * 2 + 1], four[1][20]);
    }

    #[test]
    fn adpcm_blocks_carry_their_history_across() {
        // Coefficient pair 1 makes each sample its delta plus the previous sample, so a stream
        // of +1 deltas counts upwards without a break between frames or blocks.
        let frame = [0x01u8, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11];
        let mut file = vec![0u8; HEADER_LEN];
        file[..4].copy_from_slice(b"STRM");
        file[0x08..0x0A].copy_from_slice(&FORMAT_ADPCM.to_be_bytes());
        file[0x0A..0x0C].copy_from_slice(&16u16.to_be_bytes());
        file[0x0C..0x0E].copy_from_slice(&1u16.to_be_bytes());
        file[0x10..0x14].copy_from_slice(&32_000u32.to_be_bytes());
        file[0x14..0x18].copy_from_slice(&64u32.to_be_bytes());
        for _ in 0..2 {
            file.extend_from_slice(b"BLCK");
            file.extend_from_slice(&18u32.to_be_bytes());
            file.extend_from_slice(&[0; 0x18]);
            file.extend_from_slice(&frame);
            file.extend_from_slice(&frame);
        }
        let stream = decode(&file).unwrap();
        assert_eq!(stream.frames(), 64);
        let left: Vec<i16> = stream.samples.iter().step_by(2).copied().collect();
        assert_eq!(left, (1..=64).collect::<Vec<i16>>());
    }

    #[test]
    fn odd_loops_fall_back_to_the_whole_stream() {
        let data = ramp(200, 1);
        // A loop that starts after it ends.
        let stream = decode(&ast_build(&[data.clone()], 32_000, Some((180, 90)), 64)).unwrap();
        assert_eq!((stream.loop_start, stream.loop_end), (0, 90));
        // A loop that runs past the end is cut to the stream.
        let stream = decode(&ast_build(&[data], 32_000, Some((50, 9000)), 64)).unwrap();
        assert_eq!((stream.loop_start, stream.loop_end), (50, 200));
    }

    #[test]
    fn damaged_streams_never_panic() {
        assert!(decode(b"STRM").is_none());
        assert!(decode(&[0; 128]).is_none());
        let file = ast_build(&[ramp(300, 2), ramp(300, 3)], 32_000, Some((10, 290)), 64);
        for cut in (0..file.len()).step_by(13) {
            let _ = decode(&file[..cut]);
        }
        for i in 0..0x60 {
            let mut bad = file.clone();
            bad[i] ^= 0xFF;
            let _ = decode(&bad);
        }
        // Cut inside the data: plays as far as it goes.
        let short = decode(&file[..file.len() - 100]).unwrap();
        assert!(short.frames() < 300 && short.frames() > 200);
    }
}
