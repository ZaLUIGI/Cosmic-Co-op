//! Repainting pictures in the console's CMPR format: blocks of four by four pixels, each two end
//! colours and which mix of them every pixel is.

use sb4_formats::gxtex;

fn from_565(v: u16) -> [u8; 4] {
    let [r, g, b] = [(v >> 11) & 31, (v >> 5) & 63, v & 31].map(u32::from);
    [((r << 3) | (r >> 2)) as u8, ((g << 2) | (g >> 4)) as u8, ((b << 3) | (b >> 2)) as u8, 255]
}

pub(crate) fn to_565(c: [u8; 4]) -> u16 {
    let [r, g, b] = [c[0], c[1], c[2]].map(u32::from);
    ((((r * 31 + 127) / 255) << 11) | (((g * 63 + 127) / 255) << 5) | ((b * 31 + 127) / 255)) as u16
}

fn distance(a: [u8; 4], b: [u8; 4]) -> i32 {
    (0..3).map(|i| (i32::from(a[i]) - i32::from(b[i])).pow(2)).sum()
}

/// Where the 4x4 block at block column `bx` and row `by` sits: 8x8 tiles in rows, four blocks in each.
fn block_offset(width: usize, bx: usize, by: usize) -> usize {
    let tiles_per_row = width.div_ceil(8);
    (((by / 2) * tiles_per_row + bx / 2) * 4 + (by % 2) * 2 + (bx % 2)) * 8
}

/// Makes two equal end colours differ by one step of blue, the first the larger.
fn separate(c0: &mut u16, c1: &mut u16) {
    if *c0 & 31 < 31 {
        *c0 += 1;
    } else {
        *c1 -= 1;
    }
}

fn encode_block(px: &[[u8; 4]; 16]) -> [u8; 8] {
    let transparent = px.iter().any(|p| p[3] < 128);
    let opaque: Vec<usize> = (0..16).filter(|&i| px[i][3] >= 128).collect();
    let mut farthest = (-1, 0, 0);
    for (n, &i) in opaque.iter().enumerate() {
        for &j in &opaque[n..] {
            let d = distance(px[i], px[j]);
            if d > farthest.0 {
                farthest = (d, i, j);
            }
        }
    }
    let (mut c0, mut c1) = if farthest.0 < 0 { (0, 0) } else { (to_565(px[farthest.1]), to_565(px[farthest.2])) };
    // Four colours need the first end larger; three and a clear one need it smaller.
    if transparent && c0 > c1 || !transparent && c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    if !transparent && c0 == c1 {
        separate(&mut c0, &mut c1);
    }
    let (a, b) = (from_565(c0), from_565(c1));
    let blend = |wa: u32, wb: u32, div: u32| {
        let [r, g, bl] = [0, 1, 2].map(|i| ((wa * u32::from(a[i]) + wb * u32::from(b[i])) / div) as u8);
        [r, g, bl, 255]
    };
    let palette = if transparent { [a, b, blend(1, 1, 2), [0; 4]] } else { [a, b, blend(2, 1, 3), blend(1, 2, 3)] };
    let mut bits = 0u32;
    for (k, p) in px.iter().enumerate() {
        let mut pick = 3u32;
        if !transparent || p[3] >= 128 {
            let choices = if transparent { 3 } else { 4 };
            pick = (0..choices).min_by_key(|&q| distance(*p, palette[q])).unwrap_or(0) as u32;
        }
        bits |= pick << (30 - 2 * k);
    }
    let mut out = [0u8; 8];
    out[..2].copy_from_slice(&c0.to_be_bytes());
    out[2..4].copy_from_slice(&c1.to_be_bytes());
    out[4..].copy_from_slice(&bits.to_be_bytes());
    out
}

/// Repaints a CMPR picture pixel by pixel with `paint(x, y, rgba)`. Blocks that come out the
/// same keep the game's bytes.
pub fn cmpr_repaint(data: &mut [u8], width: usize, height: usize, paint: impl Fn(u32, u32, [u8; 4]) -> [u8; 4]) {
    let Some(rgba) = gxtex::decode(gxtex::CMPR, width as u32, height as u32, data, None) else { return };
    for by in 0..height / 4 {
        for bx in 0..width / 4 {
            let mut block = [[0u8; 4]; 16];
            let mut same = true;
            for (k, out) in block.iter_mut().enumerate() {
                let (x, y) = (bx * 4 + k % 4, by * 4 + k / 4);
                let was: [u8; 4] = rgba[(y * width + x) * 4..][..4].try_into().unwrap();
                *out = paint(x as u32, y as u32, was);
                same &= *out == was;
            }
            if !same {
                let at = block_offset(width, bx, by);
                data[at..at + 8].copy_from_slice(&encode_block(&block));
            }
        }
    }
}

/// Repaints only the two end colours of each block, as seen at its middle: the game's own shading between them stays.
pub fn cmpr_repaint_ends(data: &mut [u8], width: usize, height: usize, paint: impl Fn(u32, u32, [u8; 4]) -> [u8; 4]) {
    for by in 0..height / 4 {
        for bx in 0..width / 4 {
            let at = block_offset(width, bx, by);
            let Some(block) = data.get_mut(at..at + 8) else { return };
            let ends = [0, 2].map(|i| u16::from_be_bytes([block[i], block[i + 1]]));
            let [mut c0, mut c1] = ends.map(|end| to_565(paint((bx * 4 + 2) as u32, (by * 4 + 2) as u32, from_565(end))));
            if [c0, c1] == ends {
                continue;
            }
            let four_colours = ends[0] > ends[1];
            if (four_colours && c0 < c1) || (!four_colours && c0 > c1) {
                std::mem::swap(&mut c0, &mut c1);
                let bits = u32::from_be_bytes([block[4], block[5], block[6], block[7]]);
                block[4..].copy_from_slice(&with_ends_traded(bits, four_colours).to_be_bytes());
            }
            if four_colours && c0 == c1 {
                separate(&mut c0, &mut c1);
            }
            block[..2].copy_from_slice(&c0.to_be_bytes());
            block[2..4].copy_from_slice(&c1.to_be_bytes());
        }
    }
}

/// A block's picks once its ends trade places. With three colours the middle one and the clear one stay.
fn with_ends_traded(bits: u32, four_colours: bool) -> u32 {
    (0..16).map(|k| 2 * k).fold(0, |out, shift| {
        let pick = bits >> shift & 3;
        out | (if four_colours || pick < 2 { pick ^ 1 } else { pick }) << shift
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(data: &[u8]) -> Vec<u8> {
        gxtex::decode(gxtex::CMPR, 8, 8, data, None).unwrap()
    }

    #[test]
    fn traded_ends_leave_each_pixel_its_own_colour() {
        let (dark, light) = (to_565([80, 80, 80, 255]), to_565([200, 200, 200, 255]));
        let mut data = [0u8; 32];
        for block in data.chunks_mut(8) {
            block[..2].copy_from_slice(&light.to_be_bytes());
            block[2..4].copy_from_slice(&dark.to_be_bytes());
            block[4..].copy_from_slice(&[0x1B; 4]);
        }
        let before = decode(&data);
        cmpr_repaint_ends(&mut data, 8, 8, |_, _, [r, g, b, a]| [255 - r, 255 - g, 255 - b, a]);
        for (was, is) in before.iter().zip(decode(&data)).enumerate().filter(|(i, _)| i % 4 != 3).map(|(_, pair)| pair) {
            assert!((255 - was).abs_diff(is) < 12, "{was} {is}");
        }
    }
}
