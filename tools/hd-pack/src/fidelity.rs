//! Keeping each HD copy true to its original. The network can shift a colour a little, smooth
//! fine grain or dither away as if it were compression noise, or redraw a soft or noisy texture
//! as something else. Brought back to the original's size, a faithful copy matches the original:
//! this measures how far a copy strays there and puts back what it lost.
//!
//! The thresholds were set by looking at every copy near them in the PBRify V4 pack
//! (`sb4-hd-pack audit --sheets`, on a pack built before this pass existed). A pack records them
//! in its `build.txt` and starts over when they change; a change to how this works otherwise
//! needs [`crate::pack::RECIPE`] raised.

use crate::pack::down2;
use crate::upscale::{bilinear, filler, wrap_index, Alpha, Kind, Rgba};
use sb4_assets::textures::Wrap;

/// A copy that, at the original's size, differs from it by this much more than the original
/// simply magnified does (mean per channel, 0-255) was redrawn: the game keeps the original.
pub const REDRAWN: f32 = 5.75;

/// A copy keeping less than this share of the original's fine detail gets it back.
pub const GRAIN_LOST: f32 = 0.75;

/// A texture whose fine detail is at least this (0-255) and at least [`NOISE_SHARE`] of all its
/// variation is noise from texel to texel (noise and density maps, sparkle fields). A network can
/// only invent something else there, so the game keeps the original.
pub const NOISE_DETAIL: f32 = 25.0;
pub const NOISE_SHARE: f32 = 0.8;

/// Around a texel, a summed weight of seen texels below this scales its correction down in
/// proportion, to nothing with nothing seen. A fully seen texel next to it, even diagonally,
/// weighs more.
const SEEN: f32 = 0.05;

/// Fine differences up to this (0-255) are compression noise the network was right to remove;
/// from here to twice this they come back in proportion, and in full beyond.
const NOISE: f32 = 2.0;

/// How a copy compares with its original, at the original's size.
pub struct Measure {
    /// The original's fine detail (see [`fine_detail`]), 0-255.
    pub detail: f32,
    /// The copy's fine detail as a share of the original's simply magnified (which loses some
    /// of it the same way): 1 is as much, 0 none, more is sharper.
    pub kept: f32,
    /// Mean difference of every channel, 0-255.
    pub difference: f32,
    /// `difference` less that of the original simply magnified, which any enlargement has.
    pub excess: f32,
    /// The original's fine detail as a share of all its variation (see [`spread`]).
    pub noise: f32,
}

/// The thresholds, as a pack's `build.txt` records them.
pub fn settings() -> String {
    format!("redrawn {REDRAWN}, grain lost {GRAIN_LOST}, noise {NOISE_DETAIL} {NOISE_SHARE}, fine {NOISE}, seen {SEEN}")
}

/// Why the build keeps a texture's original instead of its copy, if it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The original is noise from texel to texel.
    Noise,
    /// The copy strays too far from the original.
    Redrawn,
    /// The copy is not four times the original's size (a network of another scale).
    Size,
}

impl Measure {
    pub fn refusal(&self) -> Option<Refusal> {
        if self.detail >= NOISE_DETAIL && self.noise >= NOISE_SHARE {
            Some(Refusal::Noise)
        } else if self.excess > REDRAWN {
            Some(Refusal::Redrawn)
        } else {
            None
        }
    }
}

/// A quarter the size, each texel the mean of 4x4 (colour weighted by alpha).
pub fn down4(img: &Rgba) -> Rgba {
    down2(&down2(img))
}

/// Mean absolute difference over every channel of two images of the same size.
pub fn mean_difference(a: &Rgba, b: &Rgba) -> f32 {
    if (a.width, a.height) != (b.width, b.height) {
        return f32::INFINITY;
    }
    let total: u64 = a.pixels.iter().zip(&b.pixels).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    total as f32 / a.pixels.len().max(1) as f32
}

/// How far, on average, each texel's brightness and alpha stand out from the mean of the 3x3
/// texels around it (edges repeated). Brightness counts as much as the texel is opaque, so
/// colour under clear texels does not count.
pub fn fine_detail(img: &Rgba) -> f32 {
    let (w, h) = (img.width as i64, img.height as i64);
    if w < 3 || h < 3 {
        return 0.0;
    }
    let texel = |x: i64, y: i64| {
        let i = (y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize * 4;
        let p = &img.pixels[i..i + 4];
        let a = p[3] as f32 / 255.0;
        (a * (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32), p[3] as f32)
    };
    let mut total = 0.0f64;
    for y in 0..h {
        for x in 0..w {
            let (mut sum_l, mut sum_a) = (0.0f32, 0.0f32);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (l, a) = texel(x + dx, y + dy);
                    sum_l += l;
                    sum_a += a;
                }
            }
            let (l, a) = texel(x, y);
            total += ((l - sum_l / 9.0).abs() + (a - sum_a / 9.0).abs()) as f64;
        }
    }
    (total / (w * h) as f64) as f32
}

/// How far, on average, each texel's brightness and alpha (as in [`fine_detail`]) lie from
/// their means over the whole texture.
pub fn spread(img: &Rgba) -> f32 {
    let n = (img.pixels.len() / 4).max(1) as f64;
    let values: Vec<(f64, f64)> = img
        .pixels
        .chunks_exact(4)
        .map(|p| {
            let a = p[3] as f64 / 255.0;
            (a * (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64), p[3] as f64)
        })
        .collect();
    let (mean_l, mean_a) = values.iter().fold((0.0, 0.0), |(l, a), v| (l + v.0 / n, a + v.1 / n));
    values.iter().map(|(l, a)| (l - mean_l).abs() + (a - mean_a).abs()).sum::<f64>() as f32 / n as f32
}

/// Compares `copy`, four times `original`'s size, with `original`.
pub fn measure(original: &Rgba, copy: &Rgba, wrap: (Wrap, Wrap)) -> Measure {
    let small = down4(copy);
    let plain = down4(&bilinear(original, 4, wrap));
    let detail = fine_detail(original);
    let magnified = fine_detail(&plain);
    let kept = if magnified > 0.0 { fine_detail(&small) / magnified } else { 1.0 };
    let difference = mean_difference(original, &small);
    let spread = spread(original);
    Measure {
        detail,
        kept,
        difference,
        excess: difference - mean_difference(original, &plain),
        noise: if spread > 0.0 { detail / spread } else { 0.0 },
    }
}

/// `copy` made true to `original`: what it changed over areas (colour, brightness, alpha) is
/// put back everywhere, and where it smoothed away the original's fine detail, that comes back
/// too. Err when the copy is refused (see [`Measure::refusal`]): the game then keeps the original.
pub fn true_to(original: &Rgba, copy: Rgba, kind: Kind, wrap: (Wrap, Wrap)) -> Result<Rgba, Refusal> {
    let (w, h) = (original.width as usize, original.height as usize);
    if (copy.width as usize, copy.height as usize) != (w * 4, h * 4) {
        return Err(Refusal::Size);
    }
    let m = measure(original, &copy, wrap);
    if let Some(refusal) = m.refusal() {
        return Err(refusal);
    }
    Ok(put_back(original, copy, kind, wrap, m.kept < GRAIN_LOST))
}

/// `copy` with what it changed of `original` over areas put back, and with `grain` the
/// original's fine detail too (see [`true_to`]). `copy` is four times `original`'s size.
pub fn put_back(original: &Rgba, copy: Rgba, kind: Kind, wrap: (Wrap, Wrap), grain: bool) -> Rgba {
    let (w, h) = (original.width as usize, original.height as usize);
    // Alpha that is only clear or opaque stays as sharp as the network drew it.
    let fix_alpha = kind.alpha == Alpha::Smooth;
    let small = down4(&copy);
    // What the copy misses, per texel and channel, and how much each difference counts: a colour
    // counts as much as it is seen in both (where either is clear, the colour is anyone's).
    let mut missing = vec![0.0f32; w * h * 4];
    let mut weight = vec![0.0f32; w * h * 4];
    for (i, (m, wt)) in missing.chunks_exact_mut(4).zip(weight.chunks_exact_mut(4)).enumerate() {
        let (o, s) = (&original.pixels[i * 4..i * 4 + 4], &small.pixels[i * 4..i * 4 + 4]);
        let alpha = o[3] as f32 - s[3] as f32;
        if kind.intensity {
            // One value per texel, shown as colour and alpha alike (always smooth alpha).
            m.fill(alpha);
            wt.fill(1.0);
            continue;
        }
        let seen = o[3].min(s[3]) as f32 / 255.0;
        for c in 0..3 {
            m[c] = o[c] as f32 - s[c] as f32;
            wt[c] = seen;
        }
        if fix_alpha {
            m[3] = alpha;
            wt[3] = 1.0;
        }
    }
    // Over areas: the weighted mean of the differences around each texel, fading out where
    // little around it is seen (a lone, nearly clear texel does not set a colour on its own).
    // An area is where the original is flat: beside an edge the copy differs from it because
    // it draws the edge sharp where the original's texels blend across it, and putting that
    // back would lay the blend down again as a grey fringe along the sharp edge. So the texels
    // at an edge count for little, and what is put back there is what the flat texels around
    // them miss: the mean is taken a little wider (three texels each way) to reach them.
    let flat = flatness(original, kind, wrap);
    let area: Vec<f32> = weight.iter().zip(&flat).map(|(w, f)| w * f).collect();
    let weighted: Vec<f32> = missing.iter().zip(&area).map(|(m, w)| m * w).collect();
    let wide = |v: &[f32]| smooth(&smooth(&smooth(v, w, h, wrap), w, h, wrap), w, h, wrap);
    let (sum, total, seen) = (wide(&weighted), wide(&area), smooth(&weight, w, h, wrap));
    let mut add: Vec<f32> =
        sum.iter().zip(&total).zip(&seen).map(|((s, t), seen)| if *t > 1e-6 { s / t * (seen / SEEN).min(1.0) } else { 0.0 }).collect();
    if grain {
        // The fine part too, beyond compression noise.
        for ((a, &all), &wt) in add.iter_mut().zip(&missing).zip(&weight) {
            let fine = all - *a;
            *a += wt * fine * ((fine.abs() - NOISE) / NOISE).clamp(0.0, 1.0);
        }
    }
    let add = magnify(&add, w, h, wrap);
    let mut out = copy;
    for (i, (p, d)) in out.pixels.chunks_exact_mut(4).zip(add.chunks_exact(4)).enumerate() {
        if p[3] == 0 && !fix_alpha {
            continue;
        }
        for c in 0..4 {
            p[c] = (p[c] as f32 + d[c]).round().clamp(0.0, 255.0) as u8;
        }
        // A texel made see-through over the original's filler is black, as the game has it.
        let under = ((i / (w * 4)) / 4 * w + (i % (w * 4)) / 4) * 4;
        if kind.cmpr && p[3] == 0 && filler(&original.pixels[under..under + 4]) {
            p[..3].fill(0);
        }
    }
    out
}

/// Roughness (0-255, see [`flatness`]) up to which a texel counts as flat, and from which it
/// counts as an edge.
const FLAT: (f32, f32) = (4.0, 16.0);

/// What a texel at an edge counts for beside a flat one when differences are put back over
/// areas. Not nothing: a texture that is rough all over (grass, gravel) has only such texels,
/// and its colour is put back from them.
const AT_EDGE: f32 = 0.03;

/// The two settings above, for the test that ties them to the pack's recipe: a pack's
/// `build.txt` does not name them, so a change to them needs [`crate::pack::RECIPE`] raised.
#[cfg(test)]
pub fn flat_settings() -> ((f32, f32), f32) {
    (FLAT, AT_EDGE)
}

/// How flat `original` is around each texel, per channel: 1 where it is, down to [`AT_EDGE`]
/// at an edge. A texel is at an edge when it stands out from the texels around it by more
/// than [`FLAT`]: in colour (among the texels that are seen: what is stored
/// under clear ones is no edge of the picture's) for the colour channels, in alpha for alpha.
fn flatness(original: &Rgba, kind: Kind, wrap: (Wrap, Wrap)) -> Vec<f32> {
    let (w, h) = (original.width as usize, original.height as usize);
    // Colour times cover and the cover itself, blurred: their quotient is the colour around
    // a texel among what is seen.
    let mut covered = vec![0.0f32; w * h * 4];
    for (c, p) in covered.chunks_exact_mut(4).zip(original.pixels.chunks_exact(4)) {
        let cover = if kind.intensity { 1.0 } else { p[3] as f32 / 255.0 };
        for k in 0..3 {
            c[k] = p[k] as f32 * cover;
        }
        c[3] = cover;
    }
    let around = smooth(&covered, w, h, wrap);
    let alphas: Vec<f32> = original.pixels.chunks_exact(4).flat_map(|p| [p[3] as f32; 4]).collect();
    let alpha_around = smooth(&alphas, w, h, wrap);
    // Per texel: how far its colour and its alpha stand out.
    let mut rough = vec![0.0f32; w * h * 4];
    for i in 0..w * h {
        let (p, a) = (&original.pixels[i * 4..i * 4 + 4], &around[i * 4..i * 4 + 4]);
        let colour = if p[3] == 0 && !kind.intensity || a[3] <= 1e-6 {
            0.0
        } else {
            (0..3).map(|k| (p[k] as f32 - a[k] / a[3]).abs()).fold(0.0, f32::max)
        };
        let alpha = (p[3] as f32 - alpha_around[i * 4]).abs();
        rough[i * 4..i * 4 + 3].fill(if kind.intensity { alpha } else { colour });
        rough[i * 4 + 3] = alpha;
    }
    rough
        .into_iter()
        .map(|r| {
            let t = ((r - FLAT.0) / (FLAT.1 - FLAT.0)).clamp(0.0, 1.0);
            (1.0 - t * t * (3.0 - 2.0 * t)).max(AT_EDGE)
        })
        .collect()
}

/// A 3x3 binomial blur of four-channel values, edges as the texture repeats.
fn smooth(v: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap)) -> Vec<f32> {
    let pass = |v: &[f32], horizontal: bool| {
        let mut out = vec![0.0f32; v.len()];
        for y in 0..h {
            for x in 0..w {
                for (offset, weight) in [(-1i64, 0.25f32), (0, 0.5), (1, 0.25)] {
                    let (sx, sy) = if horizontal {
                        (wrap_index(x as i64 + offset, w as i64, wrap.0) as usize, y)
                    } else {
                        (x, wrap_index(y as i64 + offset, h as i64, wrap.1) as usize)
                    };
                    for c in 0..4 {
                        out[(y * w + x) * 4 + c] += weight * v[(sy * w + sx) * 4 + c];
                    }
                }
            }
        }
        out
    };
    pass(&pass(v, true), false)
}

/// Four-channel values four times larger, bilinearly, edges as the texture repeats.
fn magnify(v: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap)) -> Vec<f32> {
    let mut out = Vec::with_capacity(v.len() * 16);
    for oy in 0..h * 4 {
        let fy = (oy as f32 + 0.5) / 4.0 - 0.5;
        let y0 = fy.floor();
        let ty = fy - y0;
        let ya = wrap_index(y0 as i64, h as i64, wrap.1) as usize;
        let yb = wrap_index(y0 as i64 + 1, h as i64, wrap.1) as usize;
        for ox in 0..w * 4 {
            let fx = (ox as f32 + 0.5) / 4.0 - 0.5;
            let x0 = fx.floor();
            let tx = fx - x0;
            let xa = wrap_index(x0 as i64, w as i64, wrap.0) as usize;
            let xb = wrap_index(x0 as i64 + 1, w as i64, wrap.0) as usize;
            for c in 0..4 {
                let at = |x: usize, y: usize| v[(y * w + x) * 4 + c];
                let top = at(xa, ya) * (1.0 - tx) + at(xb, ya) * tx;
                let bottom = at(xa, yb) * (1.0 - tx) + at(xb, yb) * tx;
                out.push(top * (1.0 - ty) + bottom * ty);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPEAT: (Wrap, Wrap) = (Wrap::Repeat, Wrap::Repeat);
    const OPAQUE: Kind = Kind { gray: false, intensity: false, alpha: Alpha::Opaque, cmpr: false, glyphs: false, drawn: false, rounding: [0.0; 4] };

    /// A 16x16 opaque texture: a mid colour with a fine checker of +-`grain`.
    fn grainy(grain: i32) -> Rgba {
        let mut pixels = Vec::new();
        for y in 0..16 {
            for x in 0..16 {
                let v = (128 + if (x + y) % 2 == 0 { grain } else { -grain }) as u8;
                pixels.extend_from_slice(&[v, v / 2, 64, 255]);
            }
        }
        Rgba { width: 16, height: 16, pixels }
    }

    fn flat(width: u32, height: u32, p: [u8; 4]) -> Rgba {
        Rgba { width, height, pixels: p.repeat((width * height) as usize) }
    }

    #[test]
    fn a_faithful_copy_is_left_alone() {
        let original = flat(8, 8, [10, 200, 30, 255]);
        let copy = flat(32, 32, [10, 200, 30, 255]);
        let out = true_to(&original, copy.clone(), OPAQUE, REPEAT).unwrap();
        assert_eq!(out.pixels, copy.pixels);
    }

    #[test]
    fn noise_keeps_the_original() {
        // Texel-to-texel noise, and a smooth copy of it.
        let mut original = flat(16, 16, [0, 0, 0, 255]);
        for (i, p) in original.pixels.chunks_exact_mut(4).enumerate() {
            let v = ((i * 7919 + 13) % 251) as u8;
            p[..3].fill(v);
        }
        let copy = flat(64, 64, [125, 125, 125, 255]);
        assert_eq!(true_to(&original, copy, OPAQUE, REPEAT).err(), Some(Refusal::Noise));
    }

    #[test]
    fn a_shifted_colour_is_put_back() {
        let original = flat(8, 8, [100, 100, 100, 255]);
        let copy = flat(32, 32, [104, 97, 100, 255]);
        let out = true_to(&original, copy, OPAQUE, REPEAT).unwrap();
        assert!(out.pixels.chunks_exact(4).all(|p| p == [100, 100, 100, 255]));
    }

    #[test]
    fn smoothed_grain_comes_back() {
        let original = grainy(12);
        // The network's copy: the grain's mean colour, flat.
        let copy = flat(64, 64, [128, 64, 64, 255]);
        assert!(measure(&original, &copy, REPEAT).kept < GRAIN_LOST);
        let out = true_to(&original, copy, OPAQUE, REPEAT).unwrap();
        // As much grain as the original simply magnified.
        let kept = measure(&original, &out, REPEAT).kept;
        assert!((0.9..1.1).contains(&kept), "{kept}");
    }

    #[test]
    fn faint_noise_stays_removed() {
        let original = grainy(1);
        let copy = flat(64, 64, [128, 64, 64, 255]);
        let out = true_to(&original, copy.clone(), OPAQUE, REPEAT).unwrap();
        assert_eq!(out.pixels, copy.pixels);
    }

    #[test]
    fn a_redrawn_texture_is_refused() {
        // A dim texture with a faint band, drawn bright and flat.
        let mut original = flat(16, 16, [40, 40, 40, 255]);
        for p in original.pixels.chunks_exact_mut(4).skip(5 * 16).take(6 * 16) {
            p[..3].copy_from_slice(&[60, 60, 60]);
        }
        let copy = flat(64, 64, [250, 250, 250, 255]);
        assert_eq!(true_to(&original, copy, OPAQUE, REPEAT).err(), Some(Refusal::Redrawn));
    }

    #[test]
    fn a_dropped_line_does_not_tint_its_neighbours() {
        // Clear texels, a short opaque red line in column 9 and an opaque blue block from
        // column 10. The network's cut-out alpha dropped the line.
        let red = [200, 50, 50, 255];
        let blue = [50, 50, 200, 255];
        let mut original = flat(16, 16, [0, 0, 0, 0]);
        for y in 0..16 {
            for x in 0..16 {
                let p = &mut original.pixels[(y * 16 + x) * 4..][..4];
                if x == 9 && (6..10).contains(&y) {
                    p.copy_from_slice(&red);
                } else if x >= 10 {
                    p.copy_from_slice(&blue);
                }
            }
        }
        let mut copy = flat(64, 64, [0, 0, 0, 0]);
        for y in 0..64 {
            for x in 40..64 {
                copy.pixels[(y * 64 + x) * 4..][..4].copy_from_slice(&blue);
            }
        }
        let kind = Kind { alpha: Alpha::Binary, cmpr: true, ..OPAQUE };
        let out = true_to(&original, copy.clone(), kind, REPEAT).unwrap();
        for y in 0..64 {
            for x in 40..64 {
                let i = (y * 64 + x) * 4;
                assert_eq!(out.pixels[i..i + 4], copy.pixels[i..i + 4], "at {x},{y}");
            }
        }
    }

    #[test]
    fn only_filler_is_black_under_a_texel_made_see_through() {
        // Smooth alpha over CMPR, all of it see-through: the left half green (a colour of the
        // picture's), the right half filler. The copy has a colour on both halves.
        let mut original = flat(8, 8, [0, 0, 0, 0]);
        let mut copy = flat(32, 32, [6, 6, 6, 0]);
        for y in 0..8 {
            for x in 0..4 {
                original.pixels[(y * 8 + x) * 4..][..4].copy_from_slice(&[74, 170, 24, 0]);
            }
        }
        for y in 0..32 {
            for x in 0..16 {
                copy.pixels[(y * 32 + x) * 4..][..4].copy_from_slice(&[70, 165, 28, 0]);
            }
        }
        let kind = Kind { alpha: Alpha::Smooth, cmpr: true, ..OPAQUE };
        let out = true_to(&original, copy, kind, REPEAT).unwrap();
        for (i, p) in out.pixels.chunks_exact(4).enumerate() {
            let (x, y) = (i % 32, i / 32);
            assert_eq!(p[3], 0);
            if x < 16 {
                assert_eq!(p[..3], [70, 165, 28], "the colour under a see-through texel changed at {x},{y}");
            } else {
                assert_eq!(p[..3], [0, 0, 0], "filler kept a colour at {x},{y}");
            }
        }
    }

    #[test]
    fn a_nearly_clear_texel_alone_changes_little() {
        // Clear everywhere but one texel at alpha 2, whose colour the copy has wrong.
        let mut original = flat(16, 16, [0, 0, 0, 0]);
        original.pixels[(8 * 16 + 8) * 4..][..4].copy_from_slice(&[250, 250, 250, 2]);
        let mut copy = flat(64, 64, [0, 0, 0, 0]);
        for y in 32..36 {
            for x in 32..36 {
                copy.pixels[(y * 64 + x) * 4..][..4].copy_from_slice(&[10, 10, 10, 2]);
            }
        }
        let kind = Kind { alpha: Alpha::Smooth, ..OPAQUE };
        let out = true_to(&original, copy, kind, REPEAT).unwrap();
        let shift = out.pixels.chunks_exact(4).map(|p| p[0]).max().unwrap();
        assert!(shift < 25, "{shift}");
    }

    #[test]
    fn a_small_cut_out_gets_its_whole_correction() {
        // A 2x2 opaque island in clear texels; the copy has its colour 30 too red.
        let mut original = flat(16, 16, [0, 0, 0, 0]);
        let mut copy = flat(64, 64, [0, 0, 0, 0]);
        for y in 7..9 {
            for x in 7..9 {
                original.pixels[(y * 16 + x) * 4..][..4].copy_from_slice(&[100, 100, 100, 255]);
            }
        }
        for y in 28..36 {
            for x in 28..36 {
                copy.pixels[(y * 64 + x) * 4..][..4].copy_from_slice(&[130, 100, 100, 255]);
            }
        }
        let kind = Kind { alpha: Alpha::Binary, ..OPAQUE };
        let out = true_to(&original, copy, kind, REPEAT).unwrap();
        for y in 28..36 {
            for x in 28..36 {
                let red = out.pixels[(y * 64 + x) * 4];
                assert!(red.abs_diff(100) <= 1, "{red} at {x},{y}");
            }
        }
    }

    #[test]
    fn an_edge_drawn_sharp_gets_no_fringe() {
        // White on the right from column 8, the column before it a blend (a third white), as an
        // edge a third of a texel into it stores. The copy draws the edge hard at column 8,
        // so it misses the blend's brightness in column 7.
        let mut original = flat(16, 16, [0, 0, 0, 255]);
        let mut copy = flat(64, 64, [0, 0, 0, 255]);
        for y in 0..16 {
            original.pixels[(y * 16 + 7) * 4..][..3].fill(85);
            for x in 8..16 {
                original.pixels[(y * 16 + x) * 4..][..3].fill(255);
            }
        }
        for y in 0..64 {
            for x in 32..64 {
                copy.pixels[(y * 64 + x) * 4..][..3].fill(255);
            }
        }
        let out = put_back(&original, copy, OPAQUE, (Wrap::Clamp, Wrap::Clamp), false);
        // The dark side stays dark right up to the edge, and the bright side bright.
        let row = &out.pixels[32 * 64 * 4..][..64 * 4];
        let most_dark = (0..32).map(|x| row[x * 4]).max().unwrap();
        let least_bright = (32..64).map(|x| row[x * 4]).min().unwrap();
        assert!(most_dark <= 6 && least_bright >= 249, "{most_dark} {least_bright}");
        // A texture rough all over still gets its colour back: the grainy one, drawn 10 too dark.
        let original = grainy(12);
        let mut copy = bilinear(&original, 4, REPEAT);
        copy.pixels.chunks_exact_mut(4).for_each(|p| p[0] -= 10);
        let out = put_back(&original, copy, OPAQUE, REPEAT, false);
        let (red, red_original): (u64, u64) = (down4(&out).pixels.chunks_exact(4).map(|p| p[0] as u64).sum(), original.pixels.chunks_exact(4).map(|p| p[0] as u64).sum());
        assert!(red.abs_diff(red_original) <= 2 * 256, "{red} for {red_original}");
    }

    #[test]
    fn a_copy_of_another_scale_is_refused() {
        let original = flat(8, 8, [10, 200, 30, 255]);
        let copy = flat(16, 16, [10, 200, 30, 255]);
        assert_eq!(true_to(&original, copy, OPAQUE, REPEAT).err(), Some(Refusal::Size));
    }

    #[test]
    fn sharp_alpha_stays_sharp() {
        let mut original = flat(8, 8, [200, 0, 0, 255]);
        original.pixels[3] = 0;
        let mut copy = flat(32, 32, [200, 0, 0, 255]);
        copy.pixels[3] = 0;
        let kind = Kind { alpha: Alpha::Binary, ..OPAQUE };
        let out = true_to(&original, copy, kind, REPEAT).unwrap();
        assert!(out.pixels.chunks_exact(4).all(|p| p[3] == 0 || p[3] == 255));
    }
}
