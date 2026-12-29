//! Keeping a network's copy clean: what it may add to a texture, and where.
//!
//! A network enlarging a texture sharpens what is at the limit of the original's resolution (an
//! edge one texel wide, grain, a letter's stroke), and that is what it is for. It also invents:
//! cells, weave and fibres on a smooth surface, a hard rim on a soft glow, a bright fringe beside
//! an edge. Nothing measured on the finished copy tells the two apart, but the original does:
//! where its texels follow each other smoothly (a glow, a gradient, an even surface) there is
//! nothing finer to bring out, and the right larger picture is the smooth one. So every copy
//! starts from the original enlarged smoothly ([`cubic`]), and the network's copy may differ
//! from that only as far as the original is rough around the texel ([`gate`]); and no texel of
//! the copy may leave the range of the original's texels around it by more than a little
//! ([`within_range`]), which is what a halo or an invented outline does.
//!
//! The networks are also run over the texture turned and flipped and the results averaged
//! ([`turned`], [`turned_back`]): what a network draws of the texture comes out the same each
//! way, what it invents (hatching and weave follow the texel grid) does not, and fades.

use crate::upscale::wrap_index;
use sb4_assets::textures::Wrap;

/// What a copy may add to the smooth enlargement of its original. Values are of 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Treatment {
    /// The network runs over this many turns and flips of the texture (1 to 8), averaged.
    pub turns: usize,
    /// The original has its dither and rounding taken out before anything is made of it: its
    /// ordered dither (see [`without_checker`]) by up to this many times the dither's strength
    /// over the whole plane (see [`checker`]), then what its format rounds to (see
    /// [`unrounded`]); 0 for neither.
    pub dither: f32,
    /// The copy may differ from the smooth enlargement by this many times the original's
    /// roughness around the texel (see [`roughness`]); infinite for no gate.
    pub gate: f32,
    /// ...counting this much roughness everywhere.
    pub gate_floor: f32,
    /// The copy may leave the range of the original's 3x3 texels around it by this share of
    /// that range; infinite for no limit.
    pub range: f32,
    /// ...and by this much everywhere.
    pub range_floor: f32,
}

impl Treatment {
    /// The network's copy as it comes: recipe 6 and before.
    pub const RAW: Treatment = Treatment { turns: 1, dither: 0.0, gate: f32::INFINITY, gate_floor: 0.0, range: f32::INFINITY, range_floor: 0.0 };
}

/// The eight ways to turn and flip a picture, in the order they are used: the first `n` of them
/// are as unlike each other as `n` allows (the second is the first transposed and turned half
/// round, so rows become columns and both run the other way).
pub const TURNS: [u8; 8] = [0, 7, 3, 4, 1, 2, 5, 6];

/// `planes` (`channels` of `h` rows of `w`) turned way `t` (bit 0: mirrored left to right, bit 1:
/// top to bottom, bit 2: then transposed), with its new width and height.
pub fn turned(planes: &[f32], channels: usize, w: usize, h: usize, t: u8) -> (Vec<f32>, usize, usize) {
    let (tw, th) = if t & 4 != 0 { (h, w) } else { (w, h) };
    let mut out = vec![0f32; planes.len()];
    for c in 0..channels {
        let (src, dst) = (&planes[c * w * h..(c + 1) * w * h], &mut out[c * w * h..(c + 1) * w * h]);
        for y in 0..th {
            for x in 0..tw {
                let (mut sx, mut sy) = if t & 4 != 0 { (y, x) } else { (x, y) };
                if t & 1 != 0 {
                    sx = w - 1 - sx;
                }
                if t & 2 != 0 {
                    sy = h - 1 - sy;
                }
                dst[y * tw + x] = src[sy * w + sx];
            }
        }
    }
    (out, tw, th)
}

/// Undoes [`turned`]: `planes` are `th` rows of `tw`, and the result has the size it had before.
pub fn turned_back(planes: &[f32], channels: usize, tw: usize, th: usize, t: u8) -> Vec<f32> {
    let (w, h) = if t & 4 != 0 { (th, tw) } else { (tw, th) };
    let mut out = vec![0f32; planes.len()];
    for c in 0..channels {
        let (src, dst) = (&planes[c * w * h..(c + 1) * w * h], &mut out[c * w * h..(c + 1) * w * h]);
        for y in 0..th {
            for x in 0..tw {
                let (mut sx, mut sy) = if t & 4 != 0 { (y, x) } else { (x, y) };
                if t & 1 != 0 {
                    sx = w - 1 - sx;
                }
                if t & 2 != 0 {
                    sy = h - 1 - sy;
                }
                dst[sy * w + sx] = src[y * tw + x];
            }
        }
    }
    out
}

/// How the texture repeats once turned way `t`.
pub fn turned_wrap(wrap: (Wrap, Wrap), t: u8) -> (Wrap, Wrap) {
    if t & 4 != 0 { (wrap.1, wrap.0) } else { wrap }
}

/// The Mitchell-Netravali cubic (B = C = 1/3): smooth through every texel, next to no ringing.
fn mitchell(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        (7.0 * x * x * x - 12.0 * x * x + 16.0 / 3.0) / 6.0
    } else if x < 2.0 {
        (-7.0 / 3.0 * x * x * x + 12.0 * x * x - 20.0 * x + 32.0 / 3.0) / 6.0
    } else {
        0.0
    }
}

/// One plane `s` times larger, smoothly (a cubic through the texels, edges as the texture
/// repeats): what a larger picture of a texture with nothing finer in it looks like. Unlike
/// the GPU's own magnification, it leaves no creases along the texel grid.
pub fn cubic(plane: &[f32], w: usize, h: usize, s: usize, wrap: (Wrap, Wrap)) -> Vec<f32> {
    // The four taps of each of the `s` positions inside a texel.
    let taps: Vec<(i64, [f32; 4])> = (0..s)
        .map(|i| {
            let f = (i as f32 + 0.5) / s as f32 - 0.5;
            let first = f.floor() as i64 - 1;
            let mut weights = [0f32; 4];
            for (k, weight) in weights.iter_mut().enumerate() {
                *weight = mitchell(f - (first + k as i64) as f32);
            }
            let sum: f32 = weights.iter().sum();
            (first, weights.map(|v| v / sum))
        })
        .collect();
    // Across, then down.
    let mut wide = vec![0f32; w * s * h];
    for y in 0..h {
        for x in 0..w {
            for (i, (first, weights)) in taps.iter().enumerate() {
                let mut v = 0.0;
                for (k, weight) in weights.iter().enumerate() {
                    v += weight * plane[y * w + wrap_index(x as i64 + first + k as i64, w as i64, wrap.0) as usize];
                }
                wide[y * w * s + x * s + i] = v;
            }
        }
    }
    let ow = w * s;
    let mut out = vec![0f32; ow * h * s];
    for y in 0..h {
        for (i, (first, weights)) in taps.iter().enumerate() {
            let rows: [usize; 4] = std::array::from_fn(|k| wrap_index(y as i64 + first + k as i64, h as i64, wrap.1) as usize);
            let row = &mut out[(y * s + i) * ow..(y * s + i + 1) * ow];
            for (x, v) in row.iter_mut().enumerate() {
                *v = (0..4).map(|k| weights[k] * wide[rows[k] * ow + x]).sum();
            }
        }
    }
    out
}

/// A 3x3 binomial blur of one plane, edges as the texture repeats.
pub(crate) fn blur(plane: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap)) -> Vec<f32> {
    let mut across = vec![0f32; plane.len()];
    for y in 0..h {
        for x in 0..w {
            let at = |dx: i64| plane[y * w + wrap_index(x as i64 + dx, w as i64, wrap.0) as usize];
            across[y * w + x] = 0.25 * at(-1) + 0.5 * at(0) + 0.25 * at(1);
        }
    }
    let mut out = vec![0f32; plane.len()];
    for y in 0..h {
        let (above, below) = (wrap_index(y as i64 - 1, h as i64, wrap.1) as usize, wrap_index(y as i64 + 1, h as i64, wrap.1) as usize);
        for x in 0..w {
            out[y * w + x] = 0.25 * across[above * w + x] + 0.5 * across[y * w + x] + 0.25 * across[below * w + x];
        }
    }
    out
}

/// The largest (or, with `smallest`, the smallest) of each texel's 3x3 neighbourhood.
fn spread(plane: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap), smallest: bool) -> Vec<f32> {
    let pick = |a: f32, b: f32| if smallest { a.min(b) } else { a.max(b) };
    let mut across = vec![0f32; plane.len()];
    for y in 0..h {
        for x in 0..w {
            let at = |dx: i64| plane[y * w + wrap_index(x as i64 + dx, w as i64, wrap.0) as usize];
            across[y * w + x] = pick(pick(at(-1), at(0)), at(1));
        }
    }
    let mut out = vec![0f32; plane.len()];
    for y in 0..h {
        let (above, below) = (wrap_index(y as i64 - 1, h as i64, wrap.1) as usize, wrap_index(y as i64 + 1, h as i64, wrap.1) as usize);
        for x in 0..w {
            out[y * w + x] = pick(pick(across[above * w + x], across[y * w + x]), across[below * w + x]);
        }
    }
    out
}

/// How strong a plane's ordered dither is: the size of the checkerboard that runs through the
/// whole of it in step (0 to 1). A texture whose colours were cut down for the console with
/// ordered dither has one, of a few 255ths; a picture without has none, since nothing drawn
/// keeps to one checkerboard from corner to corner.
pub fn checker(plane: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap)) -> f32 {
    if w < 4 || h < 4 {
        return 0.0;
    }
    let smooth = blur(plane, w, h, wrap);
    let sum: f64 = (0..w * h).map(|i| ((plane[i] - smooth[i]) * if (i % w + i / w) % 2 == 0 { 1.0 } else { -1.0 }) as f64).sum();
    (sum / (w * h) as f64).abs() as f32
}

/// The plane without its ordered dither: the checkerboard is taken out where it runs (its
/// strength around each texel, from the texels around), by no more than `most` at any texel.
/// Nothing else of the picture is at that pitch but the finest diagonal detail, which loses as
/// much; edges along the grid lose nothing.
pub fn without_checker(plane: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap), most: f32) -> Vec<f32> {
    if most <= 0.0 || w < 4 || h < 4 {
        return plane.to_vec();
    }
    let sign = |i: usize| if (i % w + i / w) % 2 == 0 { 1.0f32 } else { -1.0 };
    let turned: Vec<f32> = plane.iter().enumerate().map(|(i, v)| v * sign(i)).collect();
    let strength = blur(&turned, w, h, wrap);
    plane.iter().enumerate().map(|(i, v)| v - sign(i) * strength[i].clamp(-most, most)).collect()
}

/// The smoothest plane that is within `most` of the stored one at every texel: what the
/// texture was before its values were rounded to the console's few levels, with or without
/// dither (the rounding moved each value by no more than that; which way is lost). Texels are
/// evened out with their neighbours, less with ones across an edge (a difference of several
/// times `most` is drawn, not rounding), and never moved further than `most` from where they
/// were: flat dither and banding go, edges and anything stronger stay.
pub fn unrounded(plane: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap), most: f32) -> Vec<f32> {
    let mut out = plane.to_vec();
    if most <= 0.0 || w < 2 || h < 2 {
        return out;
    }
    let reach = 1.0 / (2.0 * (2.0 * most) * (2.0 * most));
    for _ in 0..12 {
        let from = out.clone();
        for y in 0..h {
            let rows = [wrap_index(y as i64 - 1, h as i64, wrap.1) as usize, y, wrap_index(y as i64 + 1, h as i64, wrap.1) as usize];
            for x in 0..w {
                let columns = [wrap_index(x as i64 - 1, w as i64, wrap.0) as usize, x, wrap_index(x as i64 + 1, w as i64, wrap.0) as usize];
                let here = from[y * w + x];
                let (mut sum, mut total) = (0.0f32, 0.0f32);
                for (j, &sy) in rows.iter().enumerate() {
                    for (i, &sx) in columns.iter().enumerate() {
                        let v = from[sy * w + sx];
                        let weight = [1.0, 2.0, 1.0][i] * [1.0, 2.0, 1.0][j] * (-(v - here) * (v - here) * reach).exp();
                        sum += weight * v;
                        total += weight;
                    }
                }
                let stored = plane[y * w + x];
                out[y * w + x] = (sum / total).clamp(stored - most, stored + most);
            }
        }
    }
    out
}

/// A plane this much of whose texels are lone peaks and pits (see [`lone`]) is noise: a mask
/// of random dots, a dithered fade, a sparkle field. Chance alone makes two texels in nine
/// such; a picture, however busy, has few (grass about one in sixteen, bark one in a hundred),
/// since what is drawn runs over several texels.
pub const NOISE: f32 = 0.09;

/// The share of a plane's texels that stand alone: brighter than all eight around them, or
/// darker than all eight, by more than 6/255. Where it reaches [`NOISE`] there is nothing for a
/// network to bring out, only something for it to invent (it draws worms and speckle of
/// noise), and the smooth enlargement is the copy.
pub fn lone(plane: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap)) -> f32 {
    if w < 3 || h < 3 {
        return 0.0;
    }
    let (most, least) = (around(plane, w, h, wrap, false), around(plane, w, h, wrap, true));
    let margin = 6.0 / 255.0;
    let alone = (0..w * h).filter(|&i| plane[i] > most[i] + margin || plane[i] < least[i] - margin).count();
    alone as f32 / (w * h) as f32
}

/// The largest (or, with `smallest`, the smallest) of the eight texels around each texel.
fn around(plane: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap), smallest: bool) -> Vec<f32> {
    let pick = |a: f32, b: f32| if smallest { a.min(b) } else { a.max(b) };
    let mut out = vec![if smallest { f32::INFINITY } else { f32::NEG_INFINITY }; plane.len()];
    for y in 0..h {
        for x in 0..w {
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    if (dx, dy) != (0, 0) {
                        let (sx, sy) = (wrap_index(x as i64 + dx, w as i64, wrap.0) as usize, wrap_index(y as i64 + dy, h as i64, wrap.1) as usize);
                        out[y * w + x] = pick(out[y * w + x], plane[sy * w + sx]);
                    }
                }
            }
        }
    }
    out
}

/// What several networks' copies agree on: of each texel's differences from the smooth
/// enlargement `base`, the smallest when all go the same way, and nothing when they do not. A
/// sharper edge or a brought-out grain is drawn by every network alike; the cells, fibres and
/// streaks one invents are its own, and go.
pub fn agreed(copies: &[Vec<f32>], base: &[f32]) -> Vec<f32> {
    let mut out = base.to_vec();
    for (i, v) in out.iter_mut().enumerate() {
        let first = copies[0][i] - base[i];
        let mut least = first.abs();
        for copy in &copies[1..] {
            let d = copy[i] - base[i];
            if d * first <= 0.0 {
                least = 0.0;
                break;
            }
            least = least.min(d.abs());
        }
        *v += least * first.signum();
    }
    out
}

/// Roughness (see [`roughness`], 0 to 1) from which a place counts as a strong edge, and from
/// which it is wholly one: steps of about 50 and 130 of 255 between neighbouring texels.
pub const EDGE: (f32, f32) = (12.0 / 255.0, 32.0 / 255.0);

/// How much of one direction the texels around a place must be to count as a line, and to be
/// wholly one (see [`lines`]).
pub const LINE: (f32, f32) = (0.45, 0.8);

fn step_between(v: f32, (from, to): (f32, f32)) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Where the original has a strong line: an outline, a letter's stroke, the rim of an eye. 1
/// on one, 0 away from any, per texel. A line is rough (see [`roughness`], `rough`) and runs
/// one way: the texels around it change across it and not along it. Grass, gravel or foliage
/// is as rough and changes every way at once, and is not one.
pub fn lines(planes: &[&[f32]], rough: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap)) -> Vec<f32> {
    // How the planes change across and down at each texel, as the sums a direction is found
    // from: across squared, down squared, and their product.
    let (mut xx, mut yy, mut xy) = (vec![0f32; w * h], vec![0f32; w * h], vec![0f32; w * h]);
    for plane in planes {
        for y in 0..h {
            let (above, below) = (wrap_index(y as i64 - 1, h as i64, wrap.1) as usize, wrap_index(y as i64 + 1, h as i64, wrap.1) as usize);
            for x in 0..w {
                let (left, right) = (wrap_index(x as i64 - 1, w as i64, wrap.0) as usize, wrap_index(x as i64 + 1, w as i64, wrap.0) as usize);
                let (dx, dy) = (plane[y * w + right] - plane[y * w + left], plane[below * w + x] - plane[above * w + x]);
                xx[y * w + x] += dx * dx;
                yy[y * w + x] += dy * dy;
                xy[y * w + x] += dx * dy;
            }
        }
    }
    let (xx, yy, xy) = (blur(&xx, w, h, wrap), blur(&yy, w, h, wrap), blur(&xy, w, h, wrap));
    (0..w * h)
        .map(|i| {
            let (sum, difference) = (xx[i] + yy[i], ((xx[i] - yy[i]).powi(2) + 4.0 * xy[i] * xy[i]).sqrt());
            let one_way = if sum > 1e-9 { difference / sum } else { 0.0 };
            step_between(rough[i], EDGE) * step_between(one_way, LINE)
        })
        .collect()
}

/// Puts the faithful network's own drawing back on strong lines: `agreed` (what several
/// networks agree on, one plane `s` times the original's size) becomes `faithful` where
/// `lines` (see [`lines`]) has one, and stays as it is on everything else. A line is there in
/// the original for certain, and one network draws its whole length one way; where networks
/// must agree it comes out sharp in some places and smooth in others, which reads as ragged.
/// What a network invents is not a line of the original's: cells on stone, strokes on bark,
/// specks in grass.
pub fn edges_from(faithful: &[f32], agreed: &mut [f32], lines: &[f32], w: usize, h: usize, s: usize, wrap: (Wrap, Wrap)) {
    let strength = linear(lines, w, h, s, wrap);
    for ((a, f), t) in agreed.iter_mut().zip(faithful).zip(&strength) {
        *a += (f - *a) * t;
    }
}

/// One plane `s` times larger by straight lines between texels, edges as the texture repeats.
fn linear(plane: &[f32], w: usize, h: usize, s: usize, wrap: (Wrap, Wrap)) -> Vec<f32> {
    let mut out = Vec::with_capacity(plane.len() * s * s);
    for oy in 0..h * s {
        let fy = (oy as f32 + 0.5) / s as f32 - 0.5;
        let ty = fy - fy.floor();
        let ya = wrap_index(fy.floor() as i64, h as i64, wrap.1) as usize;
        let yb = wrap_index(fy.floor() as i64 + 1, h as i64, wrap.1) as usize;
        for ox in 0..w * s {
            let fx = (ox as f32 + 0.5) / s as f32 - 0.5;
            let tx = fx - fx.floor();
            let xa = wrap_index(fx.floor() as i64, w as i64, wrap.0) as usize;
            let xb = wrap_index(fx.floor() as i64 + 1, w as i64, wrap.0) as usize;
            let top = plane[ya * w + xa] * (1.0 - tx) + plane[ya * w + xb] * tx;
            let bottom = plane[yb * w + xa] * (1.0 - tx) + plane[yb * w + xb] * tx;
            out.push(top * (1.0 - ty) + bottom * ty);
        }
    }
    out
}

/// How rough the original is around each texel: how far a texel of any of `planes` stands out
/// from the blurred picture, the most of it within one texel around, evened out. Nothing on a
/// flat colour or an even gradient, a quarter of the step beside a hard edge, the grain's own
/// size on a grainy surface.
pub fn roughness(planes: &[&[f32]], w: usize, h: usize, wrap: (Wrap, Wrap)) -> Vec<f32> {
    let mut rough = vec![0f32; w * h];
    for plane in planes {
        let smooth = blur(plane, w, h, wrap);
        for ((r, v), b) in rough.iter_mut().zip(plane.iter()).zip(&smooth) {
            *r = r.max((v - b).abs());
        }
    }
    blur(&spread(&rough, w, h, wrap, false), w, h, wrap)
}

/// Holds the network's copy `net` to the smooth enlargement `base` where the original is
/// smooth: it may differ by `treatment.gate` times the roughness around the texel (and
/// `treatment.gate_floor`), no more. `rough` is [`roughness`] of the original, `net` and `base`
/// one plane `s` times its size.
pub fn gate(net: &mut [f32], base: &[f32], rough: &[f32], w: usize, h: usize, s: usize, wrap: (Wrap, Wrap), treatment: &Treatment) {
    if !treatment.gate.is_finite() {
        return;
    }
    let allowed = linear(rough, w, h, s, wrap);
    for ((n, b), a) in net.iter_mut().zip(base).zip(&allowed) {
        let most = treatment.gate * (a + treatment.gate_floor);
        *n = b + (*n - b).clamp(-most, most);
    }
}

/// Keeps every texel of `copy` (one plane, `s` times the original's size) within the range of
/// the original's 3x3 texels around it, widened by `treatment.range` of that range and
/// `treatment.range_floor`: no brighter fringe beside an edge than anything near it was, no
/// outline darker than what it outlines.
pub fn within_range(copy: &mut [f32], original: &[f32], w: usize, h: usize, s: usize, wrap: (Wrap, Wrap), treatment: &Treatment) {
    if !treatment.range.is_finite() {
        return;
    }
    let (low, high) = (spread(original, w, h, wrap, true), spread(original, w, h, wrap, false));
    for oy in 0..h * s {
        for ox in 0..w * s {
            let i = (oy / s) * w + ox / s;
            let margin = treatment.range * (high[i] - low[i]) + treatment.range_floor;
            let v = &mut copy[oy * w * s + ox];
            *v = v.clamp(low[i] - margin, high[i] + margin);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAMP: (Wrap, Wrap) = (Wrap::Clamp, Wrap::Clamp);
    const REPEAT: (Wrap, Wrap) = (Wrap::Repeat, Wrap::Repeat);

    #[test]
    fn every_turn_comes_back() {
        // Two channels of 3 rows of 5, every value its own.
        let planes: Vec<f32> = (0..30).map(|i| i as f32).collect();
        let mut seen = std::collections::HashSet::new();
        for t in TURNS {
            let (there, tw, th) = turned(&planes, 2, 5, 3, t);
            assert_eq!((tw, th), if t & 4 != 0 { (3, 5) } else { (5, 3) });
            assert_eq!(turned_back(&there, 2, tw, th, t), planes, "turn {t}");
            assert!(seen.insert(there.iter().map(|v| *v as u32).collect::<Vec<_>>()), "turn {t} is another's");
        }
        // A larger picture of the turned one comes back the same way.
        let (there, tw, th) = turned(&planes, 2, 5, 3, 5);
        let larger = cubic(&there[..15], tw, th, 2, CLAMP);
        assert_eq!(turned_back(&larger, 1, tw * 2, th * 2, 5).len(), 60);
        assert_eq!(turned_wrap((Wrap::Clamp, Wrap::Repeat), 4), (Wrap::Repeat, Wrap::Clamp));
        assert_eq!(turned_wrap((Wrap::Clamp, Wrap::Repeat), 3), (Wrap::Clamp, Wrap::Repeat));
    }

    #[test]
    fn the_smooth_enlargement_keeps_flat_colours_and_gradients() {
        let flat = vec![0.4f32; 6 * 5];
        assert!(cubic(&flat, 6, 5, 4, REPEAT).iter().all(|v| (v - 0.4).abs() < 1e-5));
        // A ramp across stays a straight ramp away from the edges.
        let ramp: Vec<f32> = (0..8 * 4).map(|i| (i % 8) as f32 / 10.0).collect();
        let big = cubic(&ramp, 8, 4, 4, CLAMP);
        for x in 8..24 {
            let expected = ((x as f32 + 0.5) / 4.0 - 0.5) / 10.0;
            assert!((big[32 + x] - expected).abs() < 1e-4, "{x}: {} for {expected}", big[32 + x]);
        }
        // A repeating texture's enlargement repeats: its left edge continues from its right.
        let wave: Vec<f32> = (0..8).map(|i| if i < 4 { 0.2 } else { 0.8 }).collect();
        let big = cubic(&wave, 8, 1, 4, REPEAT);
        assert!((big[0] - 0.5).abs() < 0.12 && (big[31] - 0.5).abs() < 0.12, "{} {}", big[0], big[31]);
        let clamped = cubic(&wave, 8, 1, 4, CLAMP);
        assert!((clamped[0] - 0.2).abs() < 0.02 && (clamped[31] - 0.8).abs() < 0.02);
    }

    #[test]
    fn roughness_is_nothing_on_gradients_and_much_at_edges() {
        let (w, h) = (16, 16);
        let ramp: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / 16.0).collect();
        let rough = roughness(&[&ramp], w, h, CLAMP);
        assert!(rough[8 * w + 8] < 1e-5, "{}", rough[8 * w + 8]);
        let step: Vec<f32> = (0..w * h).map(|i| if i % w < 8 { 0.0 } else { 1.0 }).collect();
        let rough = roughness(&[&step], w, h, CLAMP);
        assert!(rough[8 * w + 7] > 0.2 && rough[8 * w + 8] > 0.2, "{}", rough[8 * w + 7]);
        assert!(rough[8 * w + 2] < 1e-5 && rough[8 * w + 13] < 1e-5, "far from the edge");
        // The roughest of the planes counts.
        assert!(roughness(&[&ramp, &step], w, h, CLAMP)[8 * w + 8] > 0.2);
    }

    #[test]
    fn the_gate_holds_a_copy_to_the_smooth_one_where_the_original_is_smooth() {
        let (w, h, s) = (16usize, 16usize, 4usize);
        let treatment = Treatment { turns: 1, dither: 0.0, gate: 2.0, gate_floor: 0.01, range: f32::INFINITY, range_floor: 0.0 };
        // A soft ramp whose copy the network drew as a hard step: it stays a ramp.
        let ramp: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / 16.0).collect();
        let base = cubic(&ramp, w, h, s, CLAMP);
        let mut net: Vec<f32> = (0..w * s * h * s).map(|i| if i % (w * s) < 32 { 0.0 } else { 1.0 }).collect();
        gate(&mut net, &base, &roughness(&[&ramp], w, h, CLAMP), w, h, s, CLAMP, &treatment);
        for (i, (n, b)) in net.iter().zip(&base).enumerate() {
            let x = i % (w * s);
            // (Away from the sides, where a clamped ramp bends.)
            if (16..48).contains(&x) {
                assert!((n - b).abs() <= 0.0201, "{n} for {b} at {x}");
            }
        }
        // A hard edge whose copy the network drew sharper: it stays as sharp as drawn.
        let step: Vec<f32> = (0..w * h).map(|i| if i % w < 8 { 0.0 } else { 1.0 }).collect();
        let base = cubic(&step, w, h, s, CLAMP);
        let sharp: Vec<f32> = (0..w * s * h * s).map(|i| if i % (w * s) < 32 { 0.0 } else { 1.0 }).collect();
        let mut net = sharp.clone();
        gate(&mut net, &base, &roughness(&[&step], w, h, CLAMP), w, h, s, CLAMP, &treatment);
        let row = 8 * s * w * s;
        assert!((28..36).all(|x| (net[row + x] - sharp[row + x]).abs() < 0.02), "{:?}", &net[row + 28..row + 36]);
        // No gate: nothing changes.
        let mut raw = sharp.clone();
        gate(&mut raw, &base, &roughness(&[&ramp], w, h, CLAMP), w, h, s, CLAMP, &Treatment::RAW);
        assert_eq!(raw, sharp);
    }

    #[test]
    fn rounding_and_dither_go_and_edges_stay() {
        let (w, h) = (16usize, 16usize);
        // A checkerboard of two close shades on the left, flat and brighter on the right.
        let plane: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x < 8 { 0.4 + if (x + y) % 2 == 0 { 0.03 } else { -0.03 } } else { 0.9 }
            })
            .collect();
        // Half of it is dithered, by 0.03: the whole has a checkerboard of half that.
        let strength = checker(&plane, w, h, REPEAT);
        assert!((strength - 0.015).abs() < 0.003, "{strength}");
        // The checkerboard alone goes, and the hard edge along the grid is untouched.
        let plain = without_checker(&plane, w, h, REPEAT, 0.04);
        for y in 0..h {
            for x in 1..7 {
                assert!((plain[y * w + x] - 0.4).abs() < 1e-5, "{} at {x},{y}", plain[y * w + x]);
            }
            for x in 9..w - 1 {
                assert!((plain[y * w + x] - 0.9).abs() < 1e-5, "{} at {x},{y}", plain[y * w + x]);
            }
        }
        assert_eq!(without_checker(&plane, w, h, REPEAT, 0.0), plane);
        let out = unrounded(&plane, w, h, REPEAT, 0.04);
        for y in 0..h {
            for x in 1..7 {
                assert!((out[y * w + x] - 0.4).abs() < 0.004, "{} at {x},{y}", out[y * w + x]);
            }
            // The edge is as hard as it was, to within what rounding could have done.
            assert!(out[y * w + 8] > 0.89 && out[y * w + 7] < 0.44, "{} {}", out[y * w + 7], out[y * w + 8]);
        }
        assert!(out.iter().zip(&plane).all(|(a, b)| (a - b).abs() <= 0.04 + 1e-6));
        // A picture has no checkerboard through it, and nothing is unrounded by nothing.
        let ramp: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / 16.0).collect();
        assert!(checker(&ramp, w, h, CLAMP) < 0.002);
        assert_eq!(unrounded(&plane, w, h, REPEAT, 0.0), plane);
        // A step of several times the rounding stays a step.
        let stairs: Vec<f32> = (0..w * h).map(|i| if i % w < 8 { 0.2 } else { 0.5 }).collect();
        let kept = unrounded(&stairs, w, h, CLAMP, 0.03);
        assert!(kept[8 * w + 7] < 0.215 && kept[8 * w + 8] > 0.485, "{} {}", kept[8 * w + 7], kept[8 * w + 8]);
    }

    #[test]
    fn noise_is_told_from_a_picture_by_its_lone_texels() {
        let (w, h) = (32usize, 32usize);
        let scrambled = |i: usize| {
            let mut z = (i as u32 + 1).wrapping_mul(2_654_435_761);
            z = (z ^ z >> 15).wrapping_mul(2_246_822_519);
            ((z ^ z >> 13) % 1000) as f32 / 1000.0
        };
        let noise: Vec<f32> = (0..w * h).map(scrambled).collect();
        let share = lone(&noise, w, h, REPEAT);
        assert!(share > 0.15 && share < 0.3, "{share}");
        // Stripes three texels wide, a ramp, and a flat colour have none.
        let stripes: Vec<f32> = (0..w * h).map(|i| if i % w / 3 % 2 == 0 { 0.2 } else { 0.8 }).collect();
        let ramp: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / 32.0).collect();
        for picture in [stripes, ramp, vec![0.5; w * h]] {
            assert_eq!(lone(&picture, w, h, CLAMP), 0.0);
        }
        // Faint noise, under the margin, does not count.
        let faint: Vec<f32> = noise.iter().map(|v| 0.5 + v * 0.02).collect();
        assert_eq!(lone(&faint, w, h, REPEAT), 0.0);
    }

    #[test]
    fn only_what_every_network_draws_is_kept() {
        let base = vec![0.5f32; 4];
        let a = vec![0.7, 0.6, 0.4, 0.5];
        let b = vec![0.6, 0.3, 0.2, 0.9];
        // Both brighter: the lesser; opposite ways: nothing; both darker: the lesser; one only: nothing.
        let out = agreed(&[a.clone(), b], &base);
        for (v, expected) in out.iter().zip([0.6, 0.5, 0.4, 0.5]) {
            assert!((v - expected).abs() < 1e-6, "{out:?}");
        }
        assert_eq!(agreed(&[a.clone()], &base), a);
    }

    #[test]
    fn strong_lines_are_the_faithful_networks_own() {
        let (w, h, s) = (16usize, 16usize, 4usize);
        // A hard edge down the middle and a faint one (a step of 0.04) a quarter in.
        let original: Vec<f32> = (0..w * h).map(|i| if i % w < 4 { 0.26 } else if i % w < 8 { 0.3 } else { 0.9 }).collect();
        let rough = roughness(&[&original], w, h, CLAMP);
        let found = lines(&[&original], &rough, w, h, CLAMP);
        let faithful = vec![1.0f32; w * s * h * s];
        let mut agreed = vec![0.0f32; w * s * h * s];
        edges_from(&faithful, &mut agreed, &found, w, h, s, CLAMP);
        let row = &agreed[8 * s * w * s..][..w * s];
        assert!(row[30] > 0.99 && row[33] > 0.99, "at the hard edge: {} {}", row[30], row[33]);
        assert!(row[15] < 0.01 && row[17] < 0.01, "at the faint edge: {} {}", row[15], row[17]);
        assert!(row[54] < 0.01, "on the flat: {}", row[54]);
        // Something as rough that changes every way at once (a checkerboard of 2x2 texels) is
        // no line.
        let busy: Vec<f32> = (0..w * h).map(|i| if (i % w / 2 + i / w / 2) % 2 == 0 { 0.1 } else { 0.9 }).collect();
        let rough = roughness(&[&busy], w, h, REPEAT);
        assert!(rough.iter().all(|r| *r > EDGE.1), "as rough as an edge");
        let most = lines(&[&busy], &rough, w, h, REPEAT).into_iter().fold(0.0f32, f32::max);
        assert!(most < 0.05, "{most}");
    }

    #[test]
    fn a_copy_stays_within_the_range_around_each_texel() {
        let (w, h, s) = (8usize, 8usize, 4usize);
        let treatment = Treatment { turns: 1, dither: 0.0, gate: f32::INFINITY, gate_floor: 0.0, range: 0.1, range_floor: 0.01 };
        // Dark on the left, mid grey on the right; the copy has a white fringe along the edge
        // and a black line inside the grey.
        let original: Vec<f32> = (0..w * h).map(|i| if i % w < 4 { 0.1 } else { 0.5 }).collect();
        let mut copy: Vec<f32> = (0..w * s * h * s)
            .map(|i| match i % (w * s) {
                x if x < 16 => 0.1,
                16 | 17 => 1.0,
                28 => 0.0,
                _ => 0.5,
            })
            .collect();
        within_range(&mut copy, &original, w, h, s, CLAMP, &treatment);
        let row = &copy[..w * s];
        // Beside the edge the range is 0.1 to 0.5, widened by a tenth of it and the floor.
        assert!((row[16] - 0.55).abs() < 1e-5 && (row[17] - 0.55).abs() < 1e-5, "{} {}", row[16], row[17]);
        // Inside the grey nothing near is darker than it: the line all but goes.
        assert!((row[28] - 0.49).abs() < 1e-5, "{}", row[28]);
        assert!((row[2] - 0.1).abs() < 1e-6 && (row[30] - 0.5).abs() < 1e-6);
        // No limit: nothing changes.
        let mut raw = vec![2.0f32; w * s * h * s];
        within_range(&mut raw, &original, w, h, s, CLAMP, &Treatment::RAW);
        assert!(raw.iter().all(|v| *v == 2.0));
    }
}
