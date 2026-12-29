//! Sample decoders: AFC ADPCM (the 4-bit and 2-bit forms) and 8/16-bit PCM, all stored
//! big-endian in guest memory.

/// Samples per AFC block.
pub const AFC_BLOCK: usize = 16;

/// Decodes `blocks` AFC blocks from `src` into `out` (16 samples per block). A block is a header
/// byte (scale exponent in the high nibble, coefficient pair in the low nibble) and 16 four-bit
/// samples (`bytes_per_block` 9) or 16 two-bit samples (`bytes_per_block` 5). `yn1`/`yn2` are
/// the last two decoded samples and carry over between calls. `coeffs` holds 16 pairs.
/// Missing input bytes decode as zero.
pub fn decode_afc(
    src: &[u8],
    blocks: usize,
    bytes_per_block: usize,
    coeffs: &[i16; 32],
    yn1: &mut i16,
    yn2: &mut i16,
    out: &mut [i16],
) {
    let byte = |i: usize| src.get(i).copied().unwrap_or(0);
    let mut at = 0;
    for b in 0..blocks {
        let header = byte(at);
        at += 1;
        // The scale is 1 << exponent held in a 16-bit register: an exponent of 15 gives -32768.
        let delta = (1i32 << ((header >> 4) & 0xF)) as i16 as i32;
        let idx = (header & 0xF) as usize;
        let mut nibbles = [0i32; AFC_BLOCK];
        if bytes_per_block == 9 {
            for i in (0..AFC_BLOCK).step_by(2) {
                let v = byte(at);
                at += 1;
                nibbles[i] = (((v >> 4) as i16) << 12 >> 1) as i32;
                nibbles[i + 1] = (((v & 0xF) as i16) << 12 >> 1) as i32;
            }
        } else {
            for i in (0..AFC_BLOCK).step_by(4) {
                let v = byte(at);
                at += 1;
                for (k, shift) in [6, 4, 2, 0].into_iter().enumerate() {
                    nibbles[i + k] = ((((v >> shift) & 3) as i16) << 14 >> 1) as i32;
                }
            }
        }
        let (c1, c2) = (coeffs[idx * 2] as i64, coeffs[idx * 2 + 1] as i64);
        let (mut y1, mut y2) = (*yn1 as i64, *yn2 as i64);
        for (i, &nibble) in nibbles.iter().enumerate() {
            let sample = (delta as i64 * nibble as i64 + y1 * c1 + y2 * c2) >> 11;
            let sample = sample.clamp(-0x8000, 0x7FFF);
            if let Some(slot) = out.get_mut(b * AFC_BLOCK + i) {
                *slot = sample as i16;
            }
            y2 = y1;
            y1 = sample;
        }
        *yn1 = y1 as i16;
        *yn2 = y2 as i16;
    }
}

/// Signed 8-bit PCM, scaled to 16 bits.
pub fn pcm8(src: &[u8], out: &mut [i16]) {
    for (o, &b) in out.iter_mut().zip(src) {
        *o = ((b as i8 as i16) << 8) as i16;
    }
}

/// Big-endian signed 16-bit PCM.
pub fn pcm16(src: &[u8], out: &mut [i16]) {
    for (o, pair) in out.iter_mut().zip(src.chunks_exact(2)) {
        *o = i16::from_be_bytes([pair[0], pair[1]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Coefficient pairs as the game passes them: pair 0 is (0, 0), pair 1 is (2048, 0) (one
    /// times the last sample, in 5.11), pair 2 is (4096, -2048).
    fn coeffs() -> [i16; 32] {
        let mut c = [0i16; 32];
        c[2] = 0x0800;
        c[4] = 0x1000;
        c[5] = -0x0800;
        c
    }

    #[test]
    fn afc_four_bit_scales_signed_nibbles() {
        // Exponent 0 (scale 1), pair 0 (no prediction): each nibble n gives n * 2048 >> 11 = n.
        let mut block = vec![0x00];
        block.extend([0x01, 0x7F, 0x8F, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let (mut yn1, mut yn2) = (0, 0);
        let mut out = [0i16; 16];
        decode_afc(&block, 1, 9, &coeffs(), &mut yn1, &mut yn2, &mut out);
        assert_eq!(&out[..6], &[0, 1, 7, -1, -8, -1]);
        assert_eq!((yn1, yn2), (0, 0));

        // Exponent 4 (scale 16): nibble 1 gives 16.
        let block = [0x40, 0x10, 0, 0, 0, 0, 0, 0, 0];
        decode_afc(&block, 1, 9, &coeffs(), &mut yn1, &mut yn2, &mut out);
        assert_eq!(out[0], 16);
    }

    #[test]
    fn afc_predicts_from_the_last_two_samples() {
        // Pair 1 repeats the last sample: a single step stays for the whole block.
        let block = [0x81, 0x10, 0, 0, 0, 0, 0, 0, 0];
        let (mut yn1, mut yn2) = (0, 0);
        let mut out = [0i16; 16];
        decode_afc(&block, 1, 9, &coeffs(), &mut yn1, &mut yn2, &mut out);
        assert!(out.iter().all(|&s| s == 256), "{out:?}");
        assert_eq!((yn1, yn2), (256, 256));

        // Pair 2 continues a line (2*y1 - y2): history 20, 10 gives 30, 40, 50...
        let block = [0x02, 0, 0, 0, 0, 0, 0, 0, 0];
        let (mut yn1, mut yn2) = (20, 10);
        decode_afc(&block, 1, 9, &coeffs(), &mut yn1, &mut yn2, &mut out);
        assert_eq!(&out[..4], &[30, 40, 50, 60]);
        // Saturates instead of wrapping.
        let (mut yn1, mut yn2) = (32000, 0);
        decode_afc(&block, 1, 9, &coeffs(), &mut yn1, &mut yn2, &mut out);
        assert_eq!(out[1], 0x7FFF);
    }

    #[test]
    fn afc_two_bit_blocks_are_five_bytes() {
        // Values 1, -1, -2, 0 in the first byte (01 11 10 00), exponent 0.
        let blocks = [0x00, 0b0111_1000, 0, 0, 0, 0x10, 0b0100_0000, 0, 0, 0];
        let (mut yn1, mut yn2) = (0, 0);
        let mut out = [0i16; 32];
        decode_afc(&blocks, 2, 5, &coeffs(), &mut yn1, &mut yn2, &mut out);
        // Two-bit value v gives v * 8192 >> 11 = 4v.
        assert_eq!(&out[..4], &[4, -4, -8, 0]);
        // Second block: exponent 1 doubles it.
        assert_eq!(out[16], 8);
    }

    #[test]
    fn exponent_fifteen_is_a_negative_scale() {
        let block = [0xF0, 0x10, 0, 0, 0, 0, 0, 0, 0];
        let (mut yn1, mut yn2) = (0, 0);
        let mut out = [0i16; 16];
        decode_afc(&block, 1, 9, &coeffs(), &mut yn1, &mut yn2, &mut out);
        // -32768 * 2048 >> 11 = -32768.
        assert_eq!(out[0], -0x8000);
    }

    #[test]
    fn pcm_formats() {
        let mut out = [0i16; 3];
        pcm8(&[0x7F, 0x80, 0x01], &mut out);
        assert_eq!(out, [0x7F00, -0x8000, 0x0100]);
        pcm16(&[0x12, 0x34, 0xFF, 0xFE, 0x80, 0x00], &mut out);
        assert_eq!(out, [0x1234, -2, -0x8000]);
    }
}
