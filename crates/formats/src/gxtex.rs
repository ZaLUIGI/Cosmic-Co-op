//! Decoding of GX texture formats to 8-bit RGBA.
//!
//! Textures are stored as a grid of small blocks; pixels run left to right, top to bottom inside
//! each block, and blocks run left to right, top to bottom across the picture. A picture whose
//! size is not a multiple of the block size still stores whole blocks.

pub const I4: u32 = 0;
pub const I8: u32 = 1;
pub const IA4: u32 = 2;
pub const IA8: u32 = 3;
pub const RGB565: u32 = 4;
pub const RGB5A3: u32 = 5;
pub const RGBA8: u32 = 6;
pub const CI4: u32 = 8;
pub const CI8: u32 = 9;
pub const CI14X2: u32 = 10;
pub const CMPR: u32 = 14;

/// Colour lookup table formats.
pub const TLUT_IA8: u32 = 0;
pub const TLUT_RGB565: u32 = 1;
pub const TLUT_RGB5A3: u32 = 2;

/// Largest side accepted, as a guard against corrupt headers.
pub const MAX_SIDE: u32 = 8192;

/// Block width, block height and bytes per block; `None` for an unknown format.
pub fn block_layout(format: u32) -> Option<(usize, usize, usize)> {
    Some(match format {
        I4 | CI4 => (8, 8, 32),
        I8 | IA4 | CI8 => (8, 4, 32),
        IA8 | RGB565 | RGB5A3 | CI14X2 => (4, 4, 32),
        RGBA8 => (4, 4, 64),
        CMPR => (8, 8, 32),
        _ => return None,
    })
}

/// Bytes one mip level of the given size occupies.
pub fn encoded_size(format: u32, width: u32, height: u32) -> Option<usize> {
    let (bw, bh, bytes) = block_layout(format)?;
    let blocks_x = (width as usize).div_ceil(bw);
    let blocks_y = (height as usize).div_ceil(bh);
    blocks_x.checked_mul(blocks_y)?.checked_mul(bytes)
}

pub fn is_indexed(format: u32) -> bool {
    matches!(format, CI4 | CI8 | CI14X2)
}

fn expand5(v: u16) -> u8 {
    ((v << 3) | (v >> 2)) as u8
}

fn expand6(v: u16) -> u8 {
    ((v << 2) | (v >> 4)) as u8
}

fn expand4(v: u16) -> u8 {
    (v * 17) as u8
}

fn expand3(v: u16) -> u8 {
    ((v << 5) | (v << 2) | (v >> 1)) as u8
}

pub fn rgb565(v: u16) -> [u8; 4] {
    [
        expand5(v >> 11),
        expand6((v >> 5) & 0x3F),
        expand5(v & 0x1F),
        255,
    ]
}

pub fn rgb5a3(v: u16) -> [u8; 4] {
    if v & 0x8000 != 0 {
        [
            expand5((v >> 10) & 0x1F),
            expand5((v >> 5) & 0x1F),
            expand5(v & 0x1F),
            255,
        ]
    } else {
        [
            expand4((v >> 8) & 0xF),
            expand4((v >> 4) & 0xF),
            expand4(v & 0xF),
            expand3((v >> 12) & 0x7),
        ]
    }
}

/// Decodes a colour lookup table of `count` 16-bit entries.
pub fn decode_palette(tlut_format: u32, data: &[u8], count: usize) -> Option<Vec<[u8; 4]>> {
    let bytes = data.get(..count.checked_mul(2)?)?;
    let mut out = Vec::with_capacity(count);
    for pair in bytes.chunks_exact(2) {
        let v = u16::from_be_bytes([pair[0], pair[1]]);
        out.push(match tlut_format {
            TLUT_IA8 => {
                let (a, i) = (pair[0], pair[1]);
                [i, i, i, a]
            }
            TLUT_RGB565 => rgb565(v),
            TLUT_RGB5A3 => rgb5a3(v),
            _ => return None,
        });
    }
    Some(out)
}

/// Decodes one mip level to RGBA. Intensity formats give `(i, i, i, i)`, as the hardware does, so
/// they work both as a grey picture and as an alpha mask. Indexed formats need `palette`.
pub fn decode(
    format: u32,
    width: u32,
    height: u32,
    data: &[u8],
    palette: Option<&[[u8; 4]]>,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let (bw, bh, _) = block_layout(format)?;
    let data = data.get(..encoded_size(format, width, height)?)?;
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; w * h * 4];
    let mut put = |x: usize, y: usize, px: [u8; 4]| {
        if x < w && y < h {
            out[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&px);
        }
    };
    let lookup = |index: usize| -> [u8; 4] {
        palette
            .and_then(|p| p.get(index))
            .copied()
            .unwrap_or([0, 0, 0, 0])
    };
    if is_indexed(format) && palette.is_none() {
        return None;
    }

    let mut src = 0usize;
    for by in (0..h).step_by(bh) {
        for bx in (0..w).step_by(bw) {
            match format {
                I4 | CI4 => {
                    for y in 0..8 {
                        for x in 0..8 {
                            let byte = data[src + y * 4 + x / 2];
                            let v = if x % 2 == 0 { byte >> 4 } else { byte & 0xF };
                            let px = if format == I4 {
                                let i = v * 17;
                                [i, i, i, i]
                            } else {
                                lookup(v as usize)
                            };
                            put(bx + x, by + y, px);
                        }
                    }
                    src += 32;
                }
                I8 | IA4 | CI8 => {
                    for y in 0..4 {
                        for x in 0..8 {
                            let v = data[src + y * 8 + x];
                            let px = match format {
                                I8 => [v, v, v, v],
                                IA4 => {
                                    let i = (v & 0xF) * 17;
                                    [i, i, i, (v >> 4) * 17]
                                }
                                _ => lookup(v as usize),
                            };
                            put(bx + x, by + y, px);
                        }
                    }
                    src += 32;
                }
                IA8 | RGB565 | RGB5A3 | CI14X2 => {
                    for y in 0..4 {
                        for x in 0..4 {
                            let o = src + (y * 4 + x) * 2;
                            let v = u16::from_be_bytes([data[o], data[o + 1]]);
                            let px = match format {
                                IA8 => [data[o + 1], data[o + 1], data[o + 1], data[o]],
                                RGB565 => rgb565(v),
                                RGB5A3 => rgb5a3(v),
                                _ => lookup((v & 0x3FFF) as usize),
                            };
                            put(bx + x, by + y, px);
                        }
                    }
                    src += 32;
                }
                RGBA8 => {
                    for y in 0..4 {
                        for x in 0..4 {
                            let i = y * 4 + x;
                            let a = data[src + i * 2];
                            let r = data[src + i * 2 + 1];
                            let g = data[src + 32 + i * 2];
                            let b = data[src + 32 + i * 2 + 1];
                            put(bx + x, by + y, [r, g, b, a]);
                        }
                    }
                    src += 64;
                }
                CMPR => {
                    for sub in 0..4 {
                        let sx = bx + (sub % 2) * 4;
                        let sy = by + (sub / 2) * 4;
                        let o = src + sub * 8;
                        let c0 = u16::from_be_bytes([data[o], data[o + 1]]);
                        let c1 = u16::from_be_bytes([data[o + 2], data[o + 3]]);
                        let a = rgb565(c0);
                        let b = rgb565(c1);
                        let mix = |p: u8, q: u8, wp: u32, wq: u32, shift: u32| {
                            ((p as u32 * wp + q as u32 * wq) >> shift) as u8
                        };
                        let (c2, c3) = if c0 > c1 {
                            (
                                [
                                    mix(a[0], b[0], 5, 3, 3),
                                    mix(a[1], b[1], 5, 3, 3),
                                    mix(a[2], b[2], 5, 3, 3),
                                    255,
                                ],
                                [
                                    mix(a[0], b[0], 3, 5, 3),
                                    mix(a[1], b[1], 3, 5, 3),
                                    mix(a[2], b[2], 3, 5, 3),
                                    255,
                                ],
                            )
                        } else {
                            let half = [
                                mix(a[0], b[0], 1, 1, 1),
                                mix(a[1], b[1], 1, 1, 1),
                                mix(a[2], b[2], 1, 1, 1),
                                255,
                            ];
                            (half, [half[0], half[1], half[2], 0])
                        };
                        let colours = [a, b, c2, c3];
                        for y in 0..4 {
                            let row = data[o + 4 + y];
                            for x in 0..4 {
                                let index = (row >> (6 - x * 2)) & 3;
                                put(sx + x, sy + y, colours[index as usize]);
                            }
                        }
                    }
                    src += 32;
                }
                _ => return None,
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::encode::gx_encode;
    use super::*;

    /// A picture with a different value in every pixel, sized so the last blocks are partial.
    fn pattern(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                out.extend_from_slice(&[
                    (x * 255 / (w - 1)) as u8,
                    (y * 255 / (h - 1)) as u8,
                    ((x + y) * 9 % 256) as u8,
                    ((x * 37 + y * 11) % 256) as u8,
                ]);
            }
        }
        out
    }

    #[test]
    fn sizes_round_up_to_whole_blocks() {
        assert_eq!(encoded_size(I4, 8, 8), Some(32));
        assert_eq!(encoded_size(I4, 9, 9), Some(4 * 32));
        assert_eq!(encoded_size(RGBA8, 4, 4), Some(64));
        assert_eq!(encoded_size(RGBA8, 5, 1), Some(128));
        assert_eq!(encoded_size(CMPR, 16, 8), Some(64));
        assert_eq!(encoded_size(99, 4, 4), None);
    }

    #[test]
    fn rgba8_round_trips_exactly() {
        let (w, h) = (13, 7);
        let src = pattern(w, h);
        let enc = gx_encode(RGBA8, w, h, &src);
        assert_eq!(enc.len(), encoded_size(RGBA8, w, h).unwrap());
        assert_eq!(decode(RGBA8, w, h, &enc, None).unwrap(), src);
    }

    #[test]
    fn lossy_formats_round_trip_within_their_precision() {
        let (w, h) = (19, 10);
        let src = pattern(w, h);
        for (format, tolerance) in [
            (RGB5A3, 36u8),
            (RGB565, 8),
            (IA8, 0),
            (IA4, 17),
            (I8, 0),
            (I4, 17),
        ] {
            let enc = gx_encode(format, w, h, &src);
            assert_eq!(
                enc.len(),
                encoded_size(format, w, h).unwrap(),
                "format {format}"
            );
            let dec = decode(format, w, h, &enc, None).unwrap();
            for (i, (d, s)) in dec.chunks_exact(4).zip(src.chunks_exact(4)).enumerate() {
                // What each format keeps of the source pixel.
                let expect: [u8; 4] = match format {
                    RGB5A3 => [s[0], s[1], s[2], s[3]],
                    RGB565 => [s[0], s[1], s[2], 255],
                    IA8 | IA4 => [s[0], s[0], s[0], s[3]],
                    _ => [s[0], s[0], s[0], s[0]],
                };
                for c in 0..4 {
                    assert!(
                        d[c].abs_diff(expect[c]) <= tolerance,
                        "format {format} pixel {i} channel {c}: {} vs {}",
                        d[c],
                        expect[c]
                    );
                }
            }
        }
    }

    #[test]
    fn rgb5a3_picks_the_right_layout_per_pixel() {
        assert_eq!(rgb5a3(0xFFFF), [255, 255, 255, 255]);
        assert_eq!(rgb5a3(0x8000), [0, 0, 0, 255]);
        assert_eq!(rgb5a3(0x7FFF), [255, 255, 255, 255]);
        assert_eq!(rgb5a3(0x0F00), [255, 0, 0, 0]);
        assert_eq!(rgb5a3(0x40F0), [0, 255, 0, 146]);
        assert_eq!(rgb565(0xF800), [255, 0, 0, 255]);
        assert_eq!(rgb565(0x07E0), [0, 255, 0, 255]);
        assert_eq!(rgb565(0x001F), [0, 0, 255, 255]);
    }

    #[test]
    fn indexed_formats_use_the_palette() {
        let palette_bytes = [0xF8, 0x00, 0x07, 0xE0, 0x00, 0x1F, 0xFF, 0xFF];
        let palette = decode_palette(TLUT_RGB565, &palette_bytes, 4).unwrap();
        assert_eq!(palette[0], [255, 0, 0, 255]);
        assert_eq!(palette[3], [255, 255, 255, 255]);

        // CI4, 8x8: first row is indices 0,1,2,3,0,1,2,3; the rest index 0.
        let mut ci4 = vec![0u8; 32];
        ci4[..4].copy_from_slice(&[0x01, 0x23, 0x01, 0x23]);
        let px = decode(CI4, 8, 8, &ci4, Some(&palette)).unwrap();
        assert_eq!(
            &px[..16],
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255
            ]
        );

        // CI8, 8x4: second pixel uses index 2.
        let mut ci8 = vec![0u8; 32];
        ci8[1] = 2;
        let px = decode(CI8, 8, 4, &ci8, Some(&palette)).unwrap();
        assert_eq!(&px[4..8], &[0, 0, 255, 255]);

        // CI14X2, 4x4: only the low 14 bits are the index.
        let mut ci14 = vec![0u8; 32];
        ci14[..2].copy_from_slice(&[0xC0, 0x01]);
        let px = decode(CI14X2, 4, 4, &ci14, Some(&palette)).unwrap();
        assert_eq!(&px[..4], &[0, 255, 0, 255]);

        assert!(
            decode(CI8, 8, 4, &ci8, None).is_none(),
            "indexed data needs a palette"
        );
        let ia = decode_palette(TLUT_IA8, &[0x80, 0x40], 1).unwrap();
        assert_eq!(ia[0], [0x40, 0x40, 0x40, 0x80]);
    }

    #[test]
    fn cmpr_decodes_both_block_modes() {
        // One 8x8 block: four sub-blocks.
        let mut data = Vec::new();
        // Sub-block 0: white > black, so four opaque colours. Row 0 uses indices 0,1,2,3.
        data.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00, 0b00_01_10_11, 0, 0, 0]);
        // Sub-block 1: c0 <= c1, so index 3 is transparent.
        data.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF, 0b11_10_01_00, 0, 0, 0]);
        data.extend_from_slice(&[0xF8, 0x00, 0xF8, 0x00, 0, 0, 0, 0]);
        data.extend_from_slice(&[0x00, 0x1F, 0x00, 0x1F, 0, 0, 0, 0]);
        let px = decode(CMPR, 8, 8, &data, None).unwrap();
        let at = |x: usize, y: usize| -> [u8; 4] { px[(y * 8 + x) * 4..][..4].try_into().unwrap() };
        assert_eq!(at(0, 0), [255, 255, 255, 255]);
        assert_eq!(at(1, 0), [0, 0, 0, 255]);
        assert_eq!(at(2, 0), [159, 159, 159, 255]);
        assert_eq!(at(3, 0), [95, 95, 95, 255]);
        assert_eq!(at(4, 0)[3], 0, "index 3 is transparent when c0 <= c1");
        assert_eq!(at(5, 0), [127, 127, 127, 255]);
        assert_eq!(at(6, 0), [255, 255, 255, 255]);
        assert_eq!(at(7, 0), [0, 0, 0, 255]);
        assert_eq!(at(0, 4), [255, 0, 0, 255]);
        assert_eq!(at(4, 4), [0, 0, 255, 255]);
    }

    #[test]
    fn short_or_silly_input_is_rejected() {
        assert!(decode(RGBA8, 4, 4, &[0; 63], None).is_none());
        assert!(decode(RGBA8, 0, 4, &[0; 64], None).is_none());
        assert!(decode(RGBA8, 100_000, 4, &[0; 64], None).is_none());
        assert!(decode(7, 4, 4, &[0; 64], None).is_none());
        assert!(decode_palette(TLUT_RGB565, &[0; 3], 2).is_none());
        assert!(decode_palette(9, &[0; 4], 2).is_none());
    }
}
