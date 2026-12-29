//! Upscaling one texture level: decode it as the console shows it, take out its dither, pad it
//! the way it repeats, run the networks over it (in tiles when it is large), and put colour and
//! alpha back together.
//!
//! Four networks share the work. One made for alpha channels draws transparency, and the letter
//! shapes of font sheets, keeping cut-out edges smooth. Colour is drawn by three: a faithful one,
//! which keeps painted art (faces, eyes, icons, lettering) clean; one for material surfaces,
//! which adds convincing detail to rock, soil and wood; and a second faithful one. Each invents
//! things of its own on some textures (cells on smooth stone, strokes on bark, specks in grass),
//! and no two the same, so a copy takes strong lines from the first and everything finer only
//! where all of them draw it (see [`Upscaler::make`] and [`crate::clean`]).

use crate::clean::{self, Treatment};
use crate::nets::Net;
use burn::tensor::Device;
use sb4_assets::textures::{GameTexture, Wrap};

/// 8-bit RGBA pixels, rows top to bottom.
#[derive(Clone)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Rgba {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y * self.width + x) as usize * 4;
        self.pixels[i..i + 4].try_into().unwrap()
    }
}

/// One stored level of a texture, decoded to RGBA as the console's GPU sees it.
pub fn decode_level(t: &GameTexture, level: u32) -> Rgba {
    let (w, h) = ((t.width >> level).max(1), (t.height >> level).max(1));
    let mut offset = 0usize;
    for l in 0..level {
        offset += sb4_gx::texture::level_size(t.format, (t.width >> l).max(1), (t.height >> l).max(1)) as usize;
    }
    let size = sb4_gx::texture::level_size(t.format, w, h) as usize;
    let src = t.data.get(offset..offset + size).unwrap_or(&[]);
    let (palette, tlut) = t.palette.as_ref().map(|p| (p.entries.as_slice(), p.format)).unwrap_or((&[], 0));
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
    sb4_gx::texture::decode_level(t.format, w, h, src, palette, tlut, &mut pixels);
    pixels.resize(w as usize * h as usize * 4, 0);
    Rgba { width: w, height: h, pixels }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    /// Every texel is fully opaque.
    Opaque,
    /// Only fully transparent and fully opaque texels: kept sharp.
    Binary,
    /// Any other alpha.
    Smooth,
}

/// What a texture's texels hold, which decides how its channels are upscaled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kind {
    /// Red, green and blue are always equal (the intensity formats).
    pub gray: bool,
    /// Alpha equals the intensity (I4, I8): one value per texel.
    pub intensity: bool,
    pub alpha: Alpha,
    /// CMPR, whose see-through texels keep a colour of their own (see [`filler`]).
    pub cmpr: bool,
    /// A font's glyph sheet in an intensity format: letter shapes the game draws as masks, some
    /// text styles turning their soft edges into outlines. Every channel goes through the
    /// transparency network.
    pub glyphs: bool,
    /// Drawn art by where it comes from: interface pictures, fonts and particle effects. Its
    /// colour goes through the faithful network.
    pub drawn: bool,
    /// By how much the format rounds red, green, blue and alpha (see [`rounding_of`]).
    pub rounding: [f32; 4],
}

/// How to upscale `t`, decoded as `img`. `uses` lists every place the game holds the same
/// texture (the scan keeps one copy of each); it counts as drawn art if any of them is.
pub fn kind_of(t: &GameTexture, uses: &[String], img: &Rgba) -> Kind {
    let format = t.format;
    let px = img.pixels.chunks_exact(4);
    let gray = px.clone().all(|p| p[0] == p[1] && p[1] == p[2]);
    let intensity = matches!(format, 0 | 1);
    let alpha = if intensity {
        Alpha::Smooth
    } else if px.clone().all(|p| p[3] == 255) {
        Alpha::Opaque
    } else if px.clone().all(|p| p[3] == 0 || p[3] == 255) {
        Alpha::Binary
    } else {
        Alpha::Smooth
    };
    // I4, I8, IA4 and IA8 sheets of a .brfnt; its colour formats hold pictures (button icons).
    let held_in = |text: &str| t.source.contains(text) || t.name.contains(text) || uses.iter().any(|u| u.contains(text));
    let font = held_in(".brfnt");
    let glyphs = format <= 3 && font;
    // The parts of Mii faces are drawn too: eyes, brows, mouths.
    let drawn = font || held_in("LayoutData/") || held_in("ParticleData/") || held_in("RFL_Res.dat");
    Kind { gray, intensity, alpha, cmpr: format == 14, glyphs, drawn, rounding: rounding_of(format) }
}

/// Which source texel a position outside `0..n` reads, the way the texture repeats.
pub fn wrap_index(i: i64, n: i64, wrap: Wrap) -> i64 {
    match wrap {
        Wrap::Clamp => i.clamp(0, n - 1),
        Wrap::Repeat => i.rem_euclid(n),
        Wrap::Mirror => {
            let m = i.rem_euclid(2 * n);
            if m < n { m } else { 2 * n - 1 - m }
        }
    }
}

/// Whether a texel is filler: see-through and black. A CMPR block's see-through texel has the
/// colour half-way between the block's two (see `sb4_gx::texture`), and a surface that ignores
/// alpha shows it: many of the game's opaque textures have such texels, a one-texel border of
/// them most often, in the surface's own colour. Painted black they show as dark lines wherever
/// the texture repeats. Only a black one holds no colour of the picture's.
pub fn filler(texel: &[u8]) -> bool {
    texel[3] == 0 && texel[..3] == [0, 0, 0]
}

/// Fills the colour of filler texels (see [`filler`]) from their neighbours, so a network does
/// not draw dark fringes from colours nobody sees. See-through texels with a colour keep it.
fn bleed(img: &Rgba) -> Rgba {
    let (w, h) = (img.width as i64, img.height as i64);
    let mut out = img.clone();
    let mut filled: Vec<bool> = img.pixels.chunks_exact(4).map(|p| !filler(p)).collect();
    if !filled.iter().any(|&f| f) {
        return out;
    }
    loop {
        let mut next = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if filled[i] {
                    continue;
                }
                let (mut sum, mut n) = ([0u32; 3], 0u32);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx < 0 || ny < 0 || nx >= w || ny >= h {
                            continue;
                        }
                        let j = (ny * w + nx) as usize;
                        if filled[j] {
                            for c in 0..3 {
                                sum[c] += out.pixels[j * 4 + c] as u32;
                            }
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    next.push((i, [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]));
                }
            }
        }
        if next.is_empty() {
            return out;
        }
        for (i, c) in next {
            out.pixels[i * 4..i * 4 + 3].copy_from_slice(&c);
            filled[i] = true;
        }
    }
}

/// No texel is taken to have been dithered by more than this (0 to 1): a checkerboard stronger
/// than it gives is drawn, a mesh or a grille, and keeps what is over.
pub const MOST_DITHER: f32 = 24.0 / 255.0;

/// By how much storing a texture in `format` rounds each channel (red, green, blue, alpha; 0 to
/// 1): half a step of the levels it keeps. The formats with eight bits a channel round nothing
/// worth undoing; CMPR's are 5, 6 and 5 bits at best, and RGB5A3's 5 (4 and 3 when see-through).
/// The formats of 16 levels are left alone: what such a texture shows is often no more than a
/// level or two of difference, and evening those out takes the picture with them.
fn rounding_of(format: u32) -> [f32; 4] {
    use sb4_gx::texture::format as f;
    let half_step = |bits: u32| 0.5 / ((1u32 << bits) - 1) as f32;
    match format {
        f::RGB565 | f::CMPR => [half_step(5), half_step(6), half_step(5), 0.0],
        f::RGB5A3 => [half_step(5), half_step(5), half_step(5), 0.0],
        _ => [0.0; 4],
    }
}

/// The tile input sizes used: every tile is grown to the smallest that holds it.
const BUCKETS: [u32; 5] = [64, 96, 160, 288, 544];

fn bucket(side: u32) -> u32 {
    BUCKETS.into_iter().find(|&b| b >= side).unwrap_or(side.div_ceil(32) * 32)
}

pub struct Upscaler<'a> {
    /// The network for the colour of material surfaces.
    pub net: &'a Net,
    /// The faithful network for the colour of drawn art (see the module notes).
    pub drawn_net: &'a Net,
    /// The network for transparency and glyph sheets. All three upscale by the same amount.
    pub alpha_net: &'a Net,
    pub device: &'a Device,
    /// Texels of context around each tile, taken the way the texture repeats.
    pub pad: u32,
    /// Largest tile side, before padding.
    pub tile: u32,
    /// What a copy may add to the smooth enlargement of its original (see [`crate::clean`]).
    pub treatment: Treatment,
    /// More networks whose agreement a copy's finer detail needs (see [`Upscaler::make`]).
    pub agreeing: Vec<&'a Net>,
}

/// How a texture's copy is made (see [`Upscaler::make`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Make {
    /// By the networks, as far as the treatment lets them go.
    Network,
    /// By the networks, held [`GENTLE`] times closer to the smooth enlargement: sharper than
    /// the original drawn larger, but a soft thing stays soft.
    Gentle,
    /// The smooth enlargement alone.
    Smooth,
}

/// What the build lets a copy add (see [`crate::clean`]): the networks run once; ordered
/// dither goes by up to two and a half times its strength over the whole texture; a copy may
/// differ from the smooth enlargement by twice the roughness around the texel (a hard edge
/// drawn as sharp as it can be needs that) plus a 255th of roughness everywhere, and leave the
/// range of the texels around it by 15% of that range and 2/255. Set by looking at copies of
/// the textures earlier recipes' copies were found wrong on, beside ones found good.
pub const TREATMENT: Treatment = Treatment { turns: 1, dither: 2.5, gate: 2.0, gate_floor: 1.0 / 255.0, range: 0.15, range_floor: 2.0 / 255.0 };

/// How much of the treatment's gate a gentle copy has.
pub const GENTLE: f32 = 0.3;

impl<'a> Upscaler<'a> {
    /// Runs a network over three planes (`[3, h, w]` values 0..1) and returns `[3, h*s, w*s]`.
    fn run_planes(&self, net: &Net, planes: &[f32], w: u32, h: u32, wrap: (Wrap, Wrap)) -> Vec<f32> {
        let s = net.scale() as u32;
        let (ow, oh) = (w * s, h * s);
        let mut out = vec![0f32; 3 * (ow * oh) as usize];
        let p = self.pad as i64;
        let mut y0 = 0;
        while y0 < h {
            let ch = (h - y0).min(self.tile);
            let mut x0 = 0;
            while x0 < w {
                let cw = (w - x0).min(self.tile);
                // Tile input: the core plus padding, grown on the right and bottom to one of a few
                // sizes, so the networks see few distinct shapes (each new one is tuned once).
                let tw = bucket(cw + 2 * self.pad);
                let th = bucket(ch + 2 * self.pad);
                let mut input = vec![0f32; 3 * (tw * th) as usize];
                for ty in 0..th as i64 {
                    let sy = wrap_index(y0 as i64 + ty - p, h as i64, wrap.1) as usize;
                    for tx in 0..tw as i64 {
                        let sx = wrap_index(x0 as i64 + tx - p, w as i64, wrap.0) as usize;
                        for c in 0..3 {
                            input[c * (tw * th) as usize + (ty as usize) * tw as usize + tx as usize] =
                                planes[c * (w * h) as usize + sy * w as usize + sx];
                        }
                    }
                }
                let y = net.draw(&input, th as usize, tw as usize, self.device);
                let (yw, yh) = (tw * s, th * s);
                for oy in 0..ch * s {
                    for ox in 0..cw * s {
                        let src = ((oy + self.pad * s) * yw + ox + self.pad * s) as usize;
                        let dst = ((y0 * s + oy) * ow + x0 * s + ox) as usize;
                        for c in 0..3 {
                            out[c * (ow * oh) as usize + dst] = y[c * (yw * yh) as usize + src].clamp(0.0, 1.0);
                        }
                    }
                }
                x0 += cw;
            }
            y0 += ch;
        }
        out
    }

    /// [`Self::run_planes`] over the texture turned and flipped the treatment's number of ways,
    /// each result turned back, and their mean.
    fn run_turned(&self, net: &Net, planes: &[f32], w: u32, h: u32, wrap: (Wrap, Wrap)) -> Vec<f32> {
        let turns = self.treatment.turns.clamp(1, clean::TURNS.len());
        if turns == 1 {
            return self.run_planes(net, planes, w, h, wrap);
        }
        let s = net.scale();
        let mut sum = vec![0f32; planes.len() * s * s];
        for &t in &clean::TURNS[..turns] {
            let (there, tw, th) = clean::turned(planes, 3, w as usize, h as usize, t);
            let out = self.run_planes(net, &there, tw as u32, th as u32, clean::turned_wrap(wrap, t));
            for (sum, v) in sum.iter_mut().zip(clean::turned_back(&out, 3, tw * s, th * s, t)) {
                *sum += v;
            }
        }
        sum.iter_mut().for_each(|v| *v /= turns as f32);
        sum
    }

    /// One channel upscaled through a three-channel network (fed as gray, averaged back).
    fn run_gray(&self, net: &Net, plane: &[f32], w: u32, h: u32, wrap: (Wrap, Wrap)) -> Vec<f32> {
        let mut planes = Vec::with_capacity(plane.len() * 3);
        for _ in 0..3 {
            planes.extend_from_slice(plane);
        }
        let out = self.run_turned(net, &planes, w, h, wrap);
        let n = out.len() / 3;
        (0..n).map(|i| (out[i] + out[n + i] + out[2 * n + i]) / 3.0).collect()
    }

    /// The planes of a picture as one network draws them, `scale` times larger: the three of a
    /// colour picture together, or one alone (fed as gray).
    fn raw(&self, net: &Net, originals: &[Vec<f32>], w: u32, h: u32, wrap: (Wrap, Wrap)) -> Vec<f32> {
        match originals {
            [one] => self.run_gray(net, one, w, h, wrap),
            planes => self.run_turned(net, &planes.concat(), w, h, wrap),
        }
    }

    /// [`Self::raw`], drawn once: later asks for the same network's drawing of the colour or the
    /// alpha get the one kept in `raws`.
    fn raw_kept(&self, raws: &mut Vec<(usize, bool, Vec<f32>)>, net: &Net, alpha: bool, originals: &[Vec<f32>], w: u32, h: u32, wrap: (Wrap, Wrap)) -> Vec<f32> {
        let id = net as *const Net as usize;
        if let Some((_, _, kept)) = raws.iter().find(|(n, a, _)| *n == id && *a == alpha) {
            return kept.clone();
        }
        let drawn = self.raw(net, originals, w, h, wrap);
        raws.push((id, alpha, drawn.clone()));
        drawn
    }

    /// One copy of the planes from what each network drew of them (`copies`, see [`Self::raw`]):
    /// what they agree on when there are several, the smooth enlargement alone when there is
    /// none, held to what the treatment lets a copy add to the original (see [`crate::clean`]).
    ///
    /// With `edges`, the first of several copies is the faithful network's, and strong edges
    /// are its own (see [`clean::edges_from`]).
    fn settled(&self, copies: Vec<Vec<f32>>, originals: &[Vec<f32>], w: u32, h: u32, wrap: (Wrap, Wrap), edges: bool) -> Vec<f32> {
        let treatment = &self.treatment;
        let (w, h, s) = (w as usize, h as usize, self.net.scale());
        let on = w * s * h * s;
        let limited = treatment.gate.is_finite() || treatment.range.is_finite();
        let base: Vec<f32> = if copies.len() == 1 && !treatment.gate.is_finite() {
            Vec::new()
        } else {
            originals.iter().flat_map(|original| clean::cubic(original, w, h, s, wrap)).collect()
        };
        let planes: Vec<&[f32]> = originals.iter().map(Vec::as_slice).collect();
        let rough = clean::roughness(&planes, w, h, wrap);
        let mut out = match copies.len() {
            0 => return base.iter().map(|v| v.clamp(0.0, 1.0)).collect(),
            1 => copies.into_iter().next().unwrap(),
            _ => {
                let mut agreed = clean::agreed(&copies, &base);
                if edges {
                    let lines = clean::lines(&planes, &rough, w, h, wrap);
                    for c in 0..originals.len() {
                        clean::edges_from(&copies[0][c * on..(c + 1) * on], &mut agreed[c * on..(c + 1) * on], &lines, w, h, s, wrap);
                    }
                }
                agreed
            }
        };
        if limited {
            for (c, original) in originals.iter().enumerate() {
                let copy = &mut out[c * on..(c + 1) * on];
                if treatment.gate.is_finite() {
                    clean::gate(copy, &base[c * on..(c + 1) * on], &rough, w, h, s, wrap, treatment);
                }
                clean::within_range(copy, original, w, h, s, wrap, treatment);
            }
        }
        out
    }

    /// The texture `scale` times larger on each side, made the way `how` says.
    ///
    /// A network's copy has the faithful network's own drawing at strong edges, and elsewhere
    /// only what every network draws alike: the faithful one, the one for surfaces, any in
    /// `agreeing`, and for a texture of one value per texel (a mask, a glow, a shade map) the
    /// transparency network too. Transparency is made the same way with the transparency
    /// network drawing the strong lines, and glyph sheets are that network's alone.
    /// Everything is made from the texture with its rounding and dither taken out, and held to
    /// the treatment (see [`crate::clean`]). Colour or transparency that is noise from texel to
    /// texel is enlarged smoothly and no more.
    pub fn make(&self, img: &Rgba, kind: Kind, wrap: (Wrap, Wrap), how: Make) -> Rgba {
        self.make_with(img, kind, wrap, how, &mut Drawn::default())
    }

    /// [`Self::make`], keeping in `drawn` what the networks drew of this texture: a copy made
    /// again gentler is the same drawings held closer to the original, so they are not drawn
    /// again.
    pub fn make_with(&self, img: &Rgba, kind: Kind, wrap: (Wrap, Wrap), how: Make, drawn: &mut Drawn) -> Rgba {
        let Drawn { source, raws } = drawn;
        let source = &*source.get_or_insert_with(|| self.source(img, kind, wrap));
        let (w, h) = (img.width, img.height);
        let gate = match how {
            Make::Network => self.treatment.gate,
            Make::Gentle => self.treatment.gate * GENTLE,
            Make::Smooth => 0.0,
        };
        let held = Upscaler { treatment: Treatment { gate, ..self.treatment }, agreeing: Vec::new(), ..*self };
        // The networks whose agreement a plane's finer detail needs, the one that draws its
        // strong lines first. (The same network given twice is one.)
        let nets_after = |first: &'a Net, surface: bool| -> Vec<&'a Net> {
            let mut nets = vec![first];
            for net in [self.drawn_net].into_iter().chain(surface.then_some(self.net)).chain(self.agreeing.iter().copied()) {
                if !nets.iter().any(|have| std::ptr::eq(*have, net)) {
                    nets.push(net);
                }
            }
            nets
        };
        // Planes that are noise get nothing from a network (see `clean::lone`).
        let noise = |planes: &[Vec<f32>]| planes.iter().any(|plane| clean::lone(plane, w as usize, h as usize, wrap) >= clean::NOISE);
        let rgb = if how == Make::Smooth || noise(&source.colours) {
            held.settled(Vec::new(), &source.colours, w, h, wrap, false)
        } else if kind.glyphs {
            held.settled(vec![self.raw_kept(raws, self.alpha_net, false, &source.colours, w, h, wrap)], &source.colours, w, h, wrap, false)
        } else {
            let mut nets = nets_after(self.drawn_net, true);
            if kind.intensity && !nets.iter().any(|have| std::ptr::eq(*have, self.alpha_net)) {
                nets.push(self.alpha_net);
            }
            let copies = nets.iter().map(|net| self.raw_kept(raws, net, false, &source.colours, w, h, wrap)).collect();
            held.settled(copies, &source.colours, w, h, wrap, true)
        };
        // Transparency the same way, its strong lines (a cut-out's edge) the transparency
        // network's: alone, that network draws worms of an alpha that is noise or dither. The
        // network for surfaces has no say in it: transparency is nothing it was made for, and
        // it is the slowest by far.
        let alpha = source.alpha.as_ref().map(|a| {
            let plane = std::slice::from_ref(a);
            let copies = if how == Make::Smooth || noise(plane) { Vec::new() } else { nets_after(self.alpha_net, false).iter().map(|net| self.raw_kept(raws, net, true, plane, w, h, wrap)).collect() };
            held.settled(copies, plane, w, h, wrap, true)
        });
        self.put_together(img, kind, &rgb, alpha.as_deref())
    }

    /// The texture as the copies are made from it and measured against: with its rounding and
    /// dither taken out of every channel (see [`clean::unrounded`]), and nothing else changed.
    pub fn cleaned(&self, img: &Rgba, kind: Kind, wrap: (Wrap, Wrap)) -> Rgba {
        let mut out = img.clone();
        if self.treatment.dither <= 0.0 {
            return out;
        }
        for c in 0..4 {
            let plane: Vec<f32> = img.pixels.chunks_exact(4).map(|p| p[c] as f32 / 255.0).collect();
            for (p, v) in out.pixels.chunks_exact_mut(4).zip(self.unrounded(&plane, kind, c, img.width as usize, img.height as usize, wrap)) {
                p[c] = (v * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        if kind.intensity {
            // One value per texel: alpha is the brightness.
            out.pixels.chunks_exact_mut(4).for_each(|p| p[3] = p[0]);
        }
        out
    }

    /// A channel with its ordered dither and its format's rounding taken out.
    fn unrounded(&self, plane: &[f32], kind: Kind, c: usize, w: usize, h: usize, wrap: (Wrap, Wrap)) -> Vec<f32> {
        if self.treatment.dither <= 0.0 {
            return plane.to_vec();
        }
        // Dither of under a 255th is none: a picture's own texels fall that much in step.
        let dither = clean::checker(plane, w, h, wrap);
        let plain = if dither < 1.0 / 255.0 {
            plane.to_vec()
        } else {
            clean::without_checker(plane, w, h, wrap, (self.treatment.dither * dither).min(MOST_DITHER))
        };
        clean::unrounded(&plain, w, h, wrap, kind.rounding[c])
    }

    /// The texture `scale` times larger on each side, its colour what the networks `colour` agree
    /// on and its transparency what the networks `alpha` do (see [`clean::agreed`]); with none,
    /// the smooth enlargement.
    pub fn upscale_with(&self, img: &Rgba, kind: Kind, wrap: (Wrap, Wrap), colour: &[&Net], alpha: &[&Net]) -> Rgba {
        let source = self.source(img, kind, wrap);
        let (w, h) = (img.width, img.height);
        let drawn = |nets: &[&Net], planes: &[Vec<f32>]| self.settled(nets.iter().map(|net| self.raw(net, planes, w, h, wrap)).collect(), planes, w, h, wrap, false);
        let rgb = drawn(colour, &source.colours);
        let a = source.alpha.as_ref().map(|a| drawn(alpha, std::slice::from_ref(a)));
        self.put_together(img, kind, &rgb, a.as_deref())
    }

    /// What the networks are given of a texture: its colour planes (one for gray textures) and
    /// its alpha when that is a channel of its own, values 0 to 1, with colours spread under
    /// filler and ordered dither taken out.
    fn source(&self, img: &Rgba, kind: Kind, wrap: (Wrap, Wrap)) -> Source {
        let (w, h) = (img.width as usize, img.height as usize);
        let src = if kind.cmpr && kind.alpha != Alpha::Opaque { bleed(img) } else { img.clone() };
        let channel = |c: usize| -> Vec<f32> {
            let plane: Vec<f32> = src.pixels.chunks_exact(4).map(|p| p[c] as f32 / 255.0).collect();
            self.unrounded(&plane, kind, c, w, h, wrap)
        };
        Source {
            colours: if kind.gray { vec![channel(0)] } else { (0..3).map(channel).collect() },
            alpha: (kind.alpha != Alpha::Opaque && !kind.intensity).then(|| channel(3)),
        }
    }

    /// The copy's texels from its planes, each `scale` times the size of `img`.
    fn put_together(&self, img: &Rgba, kind: Kind, rgb: &[f32], alpha: Option<&[f32]>) -> Rgba {
        let s = self.net.scale() as u32;
        let (ow, oh) = ((img.width * s) as usize, (img.height * s) as usize);
        let (on, mut out) = (ow * oh, vec![0u8; ow * oh * 4]);
        let to8 = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        if kind.gray {
            for i in 0..on {
                out[i * 4..i * 4 + 3].fill(to8(rgb[i]));
                out[i * 4 + 3] = if kind.intensity { to8(rgb[i]) } else { 255 };
            }
        } else {
            for i in 0..on {
                for c in 0..3 {
                    out[i * 4 + c] = to8(rgb[c * on + i]);
                }
                out[i * 4 + 3] = 255;
            }
        }
        if let Some(a) = alpha {
            for i in 0..on {
                let alpha = match kind.alpha {
                    Alpha::Binary => if a[i] >= 0.5 { 255 } else { 0 },
                    _ => to8(a[i]),
                };
                out[i * 4 + 3] = alpha;
                // Filler stays black, as the game has it; a see-through texel with a colour
                // keeps the colour drawn for it.
                if kind.cmpr && alpha == 0 && filler(&img.at((i % ow) as u32 / s, (i / ow) as u32 / s)) {
                    out[i * 4..i * 4 + 3].fill(0);
                }
            }
        }
        Rgba { width: img.width * s, height: img.height * s, pixels: out }
    }
}

/// What was made of one texture so far: its planes and what each network drew of them (see
/// [`Upscaler::make_with`]).
#[derive(Default)]
pub struct Drawn {
    source: Option<Source>,
    /// By network (its address) and whether it drew the alpha plane or the colour ones.
    raws: Vec<(usize, bool, Vec<f32>)>,
}

/// A texture's planes as the networks are given them (see [`Upscaler::source`]).
struct Source {
    colours: Vec<Vec<f32>>,
    alpha: Option<Vec<f32>>,
}

/// Bilinear magnification, wrap-aware, as the console's GPU would draw the texture larger.
pub fn bilinear(img: &Rgba, s: u32, wrap: (Wrap, Wrap)) -> Rgba {
    let (w, h) = (img.width, img.height);
    let mut out = Vec::with_capacity((w * s * h * s * 4) as usize);
    for oy in 0..h * s {
        let fy = (oy as f32 + 0.5) / s as f32 - 0.5;
        let y0 = fy.floor();
        let ty = fy - y0;
        for ox in 0..w * s {
            let fx = (ox as f32 + 0.5) / s as f32 - 0.5;
            let x0 = fx.floor();
            let tx = fx - x0;
            let fetch = |dx: i64, dy: i64| {
                let x = wrap_index(x0 as i64 + dx, w as i64, wrap.0) as u32;
                let y = wrap_index(y0 as i64 + dy, h as i64, wrap.1) as u32;
                img.at(x, y)
            };
            let (a, b, c, d) = (fetch(0, 0), fetch(1, 0), fetch(0, 1), fetch(1, 1));
            for k in 0..4 {
                let top = a[k] as f32 * (1.0 - tx) + b[k] as f32 * tx;
                let bot = c[k] as f32 * (1.0 - tx) + d[k] as f32 * tx;
                out.push((top * (1.0 - ty) + bot * ty).round() as u8);
            }
        }
    }
    Rgba { width: w * s, height: h * s, pixels: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(source: &str, name: &str, format: u32) -> GameTexture {
        GameTexture {
            source: source.into(),
            name: name.into(),
            format,
            width: 4,
            height: 4,
            levels: 1,
            wrap_s: Wrap::Clamp,
            wrap_t: Wrap::Clamp,
            data: Vec::new(),
            palette: None,
        }
    }

    #[test]
    fn drawn_art_and_glyph_sheets_are_told_apart() {
        let img = Rgba { width: 2, height: 1, pixels: vec![10, 20, 30, 255, 40, 50, 60, 255] };
        let font = "LocalizeData/UsEnglish/LayoutData/Font.arc:MessageFont26.brfnt";
        let k = kind_of(&texture(font, "MessageFont26.brfnt#0", 0), &[], &img);
        assert!(k.glyphs && k.drawn);
        // A font's colour sheets (button icons) are drawn art, not glyph masks.
        let k = kind_of(&texture(font, "PictureFont.brfnt#0", 5), &[], &img);
        assert!(!k.glyphs && k.drawn);
        let k = kind_of(&texture("LayoutData/FileSelect.arc:timg/My2PIcon.tpl", "My2PIcon.tpl", 5), &[], &img);
        assert!(!k.glyphs && k.drawn);
        let k = kind_of(&texture("ParticleData/Effect.arc:Particles.jpc", "mr_glow04_ia", 2), &[], &img);
        assert!(k.drawn);
        let model = texture("ObjectData/Mario.arc:Mario.bdl", "MarioEyeBall", 5);
        let k = kind_of(&model, &["ObjectData/Mario.arc:Mario.bdl (MarioEyeBall)".to_string()], &img);
        assert!(!k.glyphs && !k.drawn);
        // The same texture also held by a layout is drawn art, whichever copy the scan kept.
        let shared = ["ObjectData/Mario.arc:Mario.bdl (MarioEyeBall)".to_string(), "LayoutData/Face.arc:timg/Eye.tpl (Eye.tpl)".to_string()];
        assert!(kind_of(&model, &shared, &img).drawn);
    }

    #[test]
    fn only_black_see_through_texels_are_filler() {
        assert!(filler(&[0, 0, 0, 0]));
        assert!(!filler(&[74, 170, 24, 0]), "a see-through texel with the surface's colour");
        assert!(!filler(&[0, 0, 0, 255]), "opaque black");
        assert!(!filler(&[0, 0, 0, 1]));
    }

    #[test]
    fn bleeding_fills_filler_and_keeps_see_through_colours() {
        // A row: opaque red, a see-through green (a colour of the picture's), three of filler.
        let img = Rgba { width: 5, height: 1, pixels: vec![200, 0, 0, 255, 0, 180, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] };
        let out = bleed(&img);
        assert_eq!(out.pixels[..8], img.pixels[..8], "what has a colour keeps it");
        // The filler takes the colour beside it, texel by texel, and stays see-through.
        for x in 2..5 {
            assert_eq!(out.pixels[x * 4..x * 4 + 4], [0, 180, 0, 0], "texel {x}");
        }
        // Nothing but filler: nothing to spread.
        let blank = Rgba { width: 2, height: 2, pixels: vec![0; 16] };
        assert_eq!(bleed(&blank).pixels, blank.pixels);
    }

    #[test]
    fn only_the_formats_of_five_and_six_bits_are_unrounded() {
        use sb4_gx::texture::format as f;
        assert_eq!(rounding_of(f::I4), [0.0; 4]);
        assert_eq!(rounding_of(f::RGBA8), [0.0; 4]);
        let cmpr = rounding_of(f::CMPR);
        assert!((cmpr[0] - 0.5 / 31.0).abs() < 1e-6 && (cmpr[1] - 0.5 / 63.0).abs() < 1e-6 && cmpr[3] == 0.0);
        assert_eq!(rounding_of(f::RGB5A3)[2], 0.5 / 31.0);
    }
}
