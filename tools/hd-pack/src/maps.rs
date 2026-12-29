//! `maps`: what each surface is made of beside its colour, for the path tracer: which way its
//! small relief faces (a normal map), how rough and how much of a metal it is, how much its
//! hollows are shaded, and where it gives light of its own. Made from each texture's finished
//! copy in the pack and from what the game calls the texture, with no network and no download,
//! as files beside the copies and one list of every texture, which the game reads when it starts
//! (see `sb4_hd::materials` for both).
//!
//! The game's textures are colour alone: what is told here is a reading of them. The game's own
//! names say much (its artists called a rock `RockPattern12`, a reflection's picture `EnvMetal01`,
//! a glow `HiLight`, lava `Lava01`), and the picture says the rest: its darker lines stand for
//! hollows, as painted cracks and joints do. Where neither says anything safe, a texture gets no
//! maps and a plain surface's numbers, and the tracer draws it as it did before.
//!
//! The colour copies are not touched, nor the pack's own stamp ([`crate::pack::stamp`]): the maps
//! have a recipe of their own ([`RECIPE`]), kept in the list's first line.

use crate::clean;
use crate::scan::Found;
use crate::upscale::{self, Alpha, Kind, Rgba};
use sb4_assets::textures::Wrap;
use sb4_hd::materials::{self, Entry, Material, flag, material_file, normal_file};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The way the maps are made: another number makes all of them again.
pub const RECIPE: u32 = 2;

/// How many times the original's size the maps are, each way: half the colour copy's. Relief and
/// roughness change more slowly over a surface than its colour does.
pub const SCALE: u32 = 2;

/// What is told of a texture from where the game keeps it, what it calls it and how it stores it,
/// before its picture is looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Told {
    /// Roughness (0 a mirror, 1 chalk) and metallic (0 or 1, or between for rust) of the whole.
    pub roughness: f32,
    pub metallic: f32,
    /// How strong its relief is taken to be, 0 for none (a painted sheet, a face, a sign).
    pub relief: f32,
    /// Its name says it gives light: lava, a flame, a lamp.
    pub glows: bool,
    /// [`flag::REFLECTION`], [`flag::METAL_REFLECTION`], [`flag::HIGHLIGHT`], [`flag::NUMBERS`].
    pub role: u32,
    /// It may have maps at all.
    pub maps: bool,
}

/// A name's words, lowercase: `RockPattern12InWater` is rock, pattern, in, water; `Env_Glow00_64`
/// is env, glow.
pub fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut last_lower = false;
    for c in name.chars() {
        let starts = c.is_ascii_uppercase() && last_lower;
        if !c.is_ascii_alphabetic() || starts {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        }
        if c.is_ascii_alphabetic() {
            word.push(c.to_ascii_lowercase());
        }
        last_lower = c.is_ascii_lowercase();
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

const METALS: &[&str] = &["metal", "iron", "steel", "gold", "silver", "chrome", "copper", "brass", "tin", "bolt", "gear", "chain", "cannon"];

/// See [`Told`]. The rules, the first that fits: what is no model's texture, or is stored as one
/// value a texel, or is called a reflection, a highlight, a mask and the like, is no surface's
/// colour. A sky and what is seen through (water, cloud) has no relief to tell. Then by the
/// material the name says, each with a usual roughness; a surface whose texture repeats over it
/// has relief, a sheet painted for one model (a face, a sign) has none.
pub fn told(f: &Found, kind: &Kind) -> Told {
    let t = &f.texture;
    let w = words(&t.name);
    let lower = t.name.to_ascii_lowercase();
    let any = |list: &[&str]| w.iter().any(|word| list.contains(&word.as_str()));
    let says = |text: &str| lower.contains(text);
    let plain = Told { roughness: 0.7, metallic: 0.0, relief: 0.0, glows: false, role: 0, maps: false };
    let model = crate::stock::class_of(f) == "model";
    // What a surface drawn with it does, whatever it is itself.
    let highlight = says("hilight") || says("highlight") || says("reflight") || any(&["reflector", "spec"]);
    if any(&["env", "kankyo"]) || (says("ref") && any(&["ref"])) {
        let metal = any(METALS);
        return Told { role: flag::REFLECTION | if metal { flag::METAL_REFLECTION } else { 0 } | if highlight { flag::HIGHLIGHT } else { 0 }, ..plain };
    }
    if highlight {
        return Told { role: flag::HIGHLIGHT, ..plain };
    }
    if !model || kind.drawn || t.format <= 3 || any(&["ind", "mask", "noise", "shadow", "bump", "dummy", "grid", "line", "ramp", "toon", "fog", "halo", "flare"]) {
        return Told { role: flag::NUMBERS, ..plain };
    }
    let repeats = t.wrap_s != Wrap::Clamp || t.wrap_t != Wrap::Clamp;
    let glows = any(&["lava", "magma", "fire", "flame", "hot", "lamp", "glow", "neon", "ember", "light", "window", "burn"]);
    let (roughness, metallic, relief) = if any(&["rust"]) {
        (0.75, 0.6, 1.0)
    } else if any(METALS) {
        (0.35, 1.0, 0.5)
    } else if any(&["ice", "crystal", "glass", "gem", "jewel", "diamond", "mirror"]) {
        (0.12, 0.0, 0.3)
    } else if any(&["rock", "stone", "soil", "sand", "sandy", "ground", "brick", "wall", "bark", "wood", "cliff", "cave", "tile", "floor", "road", "dirt", "mud", "clay", "concrete", "magma", "lava", "grain", "break", "crack", "castle", "pillar"]) {
        (0.85, 0.0, 1.0)
    } else if any(&["grass", "lawn", "leaf", "plant", "flower", "moss", "tree", "hay", "straw", "fruit", "honey"]) {
        (if any(&["honey", "fruit"]) { 0.35 } else { 0.8 }, 0.0, 0.6)
    } else if any(&["carpet", "fur", "cloth", "wool", "fabric", "rope", "felt", "paper", "book"]) {
        (0.95, 0.0, 0.5)
    } else if any(&["snow"]) {
        (0.7, 0.0, 0.4)
    } else if any(&["eye", "face", "mouth", "body", "skin", "head", "hand", "hair", "cap", "shoe", "shell", "tooth", "tongue", "nose", "ear", "wing", "tail"]) {
        (0.55, 0.0, 0.0)
    } else if any(&["picture", "mark", "sign", "board", "map", "paint", "letter", "logo", "select", "file", "number", "arrow", "icon", "flag"]) {
        (0.6, 0.0, 0.0)
    } else if any(&["water", "wave", "sea", "bubble"]) {
        // (Smooth, as water is: for what it reflects. It moves: no relief to tell. Past the
        // materials above: rock that lies in water is rock.)
        return Told { roughness: 0.08, ..plain };
    } else if any(&["smoke", "steam", "cloud", "fog", "dust", "mist"]) {
        // (What reflects nothing as a mirror does, seen through or not.)
        return Told { roughness: 0.9, ..plain };
    } else if any(&["sky", "sun", "galaxy", "space", "universe", "comet", "aurora", "nebula", "moon"]) {
        return plain;
    } else {
        (0.65, 0.0, 0.5)
    };
    // (A sheet painted for one model is not a surface's grain: its lines are drawn shapes.)
    let relief = if repeats { relief } else { 0.0 };
    let relief = if kind.alpha == Alpha::Opaque { relief } else { relief * 0.5 };
    Told { roughness, metallic, relief, glows, role: 0, maps: true }
}

fn smoothstep(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much a texel of a texture that is called a light gives light of its own, by its colour
/// (0-1 a channel). What is hot: red to orange to yellow with next to no blue, the more the
/// redder it is (lava's dark crust hardly, its red and its yellow wholly). And what is bright,
/// whatever its colour: a lamp's glass, a lit window's panes, as far as they are near white.
pub fn glows_by_color(c: [f32; 3]) -> f32 {
    let blue = c[2] / c[0].max(1e-3);
    let hot = smoothstep(0.25, 0.6, c[0]) * (1.0 - smoothstep(0.1, 0.25, blue));
    let bright = smoothstep(0.75, 0.95, 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]);
    hot.max(bright)
}

/// `plane` blurred `times` times over (see [`clean::blur`]): once is half a texel wide, and the
/// width grows with the root of the count.
fn blurred(plane: &[f32], w: usize, h: usize, wrap: (Wrap, Wrap), times: usize) -> Vec<f32> {
    let mut out = plane.to_vec();
    for _ in 0..times {
        out = clean::blur(&out, w, h, wrap);
    }
    out
}

/// A texture's maps at one size: the normals' x and y (-1 to 1), and roughness, metallic, the
/// hollows' share of the light from around and the light of its own (0-1 each).
pub struct Level {
    pub width: usize,
    pub height: usize,
    /// The mean of the normals of the texels a texel stands for, not made unit length: how far
    /// short of 1 it falls says how much they differ (see [`smaller`]).
    pub normal: Vec<[f32; 3]>,
    pub roughness: Vec<f32>,
    pub metallic: Vec<f32>,
    pub hollows: Vec<f32>,
    pub light: Vec<f32>,
}

/// How steep the relief told from a picture may be (a slope of 1 is 45 degrees), and how much
/// slope a step in brightness of the whole range from one texel to the next stands for at
/// least, and at most.
const STEEPEST: f32 = 1.2;
const SLOPE: f32 = 9.0;
const MOST_SLOPE: f32 = 45.0;
/// The slope a surface's relief has on the whole (the root of its mean square), where the
/// picture's own contrast says less: a rock painted in soft greys is as rough to the touch as one
/// painted in hard ones.
const USUAL_SLOPE: f32 = 0.28;

/// The maps of `colour` (the texture at the maps' size), told as `told`.
///
/// The relief: a picture's darker lines are taken for hollows and its lighter grain for what
/// stands out, as far as that is fine detail. The picture's brightness has what changes slowly
/// over it taken out (a painted shadow, a gradient: light, not shape) by keeping only the
/// differences between it blurred a little and blurred more, three widths of them. Strong single
/// lines count for less ([`clean::lines`]: an outline, a letter's stroke): they are drawn, and
/// as deep grooves they looked engraved. The slope of that height, by Scharr's weights, is the
/// normal, held to [`STEEPEST`]. Everything is taken round the texture's edges as it repeats, so
/// that its tiles meet.
pub fn level0(colour: &Rgba, wrap: (Wrap, Wrap), told: &Told) -> Level {
    let (w, h) = (colour.width as usize, colour.height as usize);
    let plane = |c: usize| -> Vec<f32> { colour.pixels.chunks_exact(4).map(|p| p[c] as f32 / 255.0).collect() };
    let (r, g, b, a) = (plane(0), plane(1), plane(2), plane(3));
    // (What is cut out has no colour of its own: the mean of the rest stands in for it, so that
    // its edge is no cliff.)
    let seen: Vec<bool> = a.iter().map(|a| *a >= 0.5).collect();
    let mut lum: Vec<f32> = (0..w * h).map(|i| 0.299 * r[i] + 0.587 * g[i] + 0.114 * b[i]).collect();
    let count = seen.iter().filter(|s| **s).count().max(1);
    let mean = lum.iter().zip(&seen).filter(|(_, s)| **s).map(|(l, _)| *l).sum::<f32>() / count as f32;
    for (l, s) in lum.iter_mut().zip(&seen) {
        if !*s {
            *l = mean;
        }
    }
    let rough = clean::roughness(&[&r, &g, &b], w, h, wrap);
    let mut height = vec![0f32; w * h];
    if told.relief > 0.0 {
        let line = clean::lines(&[&r, &g, &b], &rough, w, h, wrap);
        let s1 = blurred(&lum, w, h, wrap, 2);
        let s2 = blurred(&s1, w, h, wrap, 6);
        let s3 = blurred(&s2, w, h, wrap, 24);
        for i in 0..w * h {
            height[i] = (0.6 * (lum[i] - s1[i]) + (s1[i] - s2[i]) + 0.6 * (s2[i] - s3[i])) * (1.0 - 0.75 * line[i]);
        }
    }
    let at = |x: i64, y: i64| height[upscale::wrap_index(y, h as i64, wrap.1) as usize * w + upscale::wrap_index(x, w as i64, wrap.0) as usize];
    let mut slopes = Vec::with_capacity(w * h);
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let gx = (3.0 * (at(x + 1, y - 1) - at(x - 1, y - 1)) + 10.0 * (at(x + 1, y) - at(x - 1, y)) + 3.0 * (at(x + 1, y + 1) - at(x - 1, y + 1))) / 32.0;
            let gy = (3.0 * (at(x - 1, y + 1) - at(x - 1, y - 1)) + 10.0 * (at(x, y + 1) - at(x, y - 1)) + 3.0 * (at(x + 1, y + 1) - at(x + 1, y - 1))) / 32.0;
            slopes.push((gx, gy));
        }
    }
    // How much slope the picture's steps stand for: enough that the relief is the usual one on
    // the whole, between the least and the most. (A picture next to even has next to none
    // either way: its faint grain is not made into rock.)
    let usual = (slopes.iter().map(|(gx, gy)| gx * gx + gy * gy).sum::<f32>() / (w * h).max(1) as f32).sqrt();
    let strength = told.relief * (USUAL_SLOPE / usual.max(1e-6)).clamp(SLOPE, MOST_SLOPE);
    let held = |slope: f32| STEEPEST * (slope / STEEPEST).tanh();
    let normal: Vec<[f32; 3]> = slopes
        .iter()
        .map(|(gx, gy)| {
            let (sx, sy) = (held(strength * gx), held(strength * gy));
            let length = (sx * sx + sy * sy + 1.0).sqrt();
            [-sx / length, -sy / length, 1.0 / length]
        })
        .collect();
    // Hollows: where the height lies under what is around it.
    let around = blurred(&height, w, h, wrap, 6);
    let deep = 6.0 * strength / SLOPE.max(1e-6);
    let hollows: Vec<f32> = (0..w * h).map(|i| (1.0 - deep * (around[i] - height[i]).max(0.0)).clamp(0.6, 1.0)).collect();
    // Roughness: the material's own, a little more where the picture is grainy and a little less
    // where it is even.
    let roughness: Vec<f32> = rough.iter().map(|r| (told.roughness + 0.1 * (2.0 * smoothstep(0.004, 0.03, *r) - 1.0)).clamp(0.06, 1.0)).collect();
    let light: Vec<f32> = (0..w * h).map(|i| if told.glows && seen[i] { glows_by_color([r[i], g[i], b[i]]) } else { 0.0 }).collect();
    Level { width: w, height: h, normal, roughness, metallic: vec![told.metallic; w * h], hollows, light }
}

/// The level half the size of `level`: each texel the mean of four. The normals are not made
/// unit length on the way: where the four differ, their mean is shorter, and the surface a
/// smaller level's texel stands for is that much rougher (M. Toksvig, "Mipmapping Normal Maps"):
/// seen from afar, a bumpy surface's highlight is wide and dull, not a small sharp one that
/// flickers. [`roughness_of`] has the roughness with that in it.
pub fn smaller(level: &Level) -> Level {
    let (w, h) = ((level.width / 2).max(1), (level.height / 2).max(1));
    let four = |x: usize, y: usize| {
        let (x0, y0) = ((x * 2).min(level.width - 1), (y * 2).min(level.height - 1));
        let (x1, y1) = ((x * 2 + 1).min(level.width - 1), (y * 2 + 1).min(level.height - 1));
        [y0 * level.width + x0, y0 * level.width + x1, y1 * level.width + x0, y1 * level.width + x1]
    };
    let mean = |plane: &[f32]| -> Vec<f32> { (0..w * h).map(|i| four(i % w, i / w).iter().map(|k| plane[*k]).sum::<f32>() / 4.0).collect() };
    let normal = (0..w * h)
        .map(|i| {
            let mut sum = [0f32; 3];
            for k in four(i % w, i / w) {
                for c in 0..3 {
                    sum[c] += level.normal[k][c] / 4.0;
                }
            }
            sum
        })
        .collect();
    Level { width: w, height: h, normal, roughness: mean(&level.roughness), metallic: mean(&level.metallic), hollows: mean(&level.hollows), light: mean(&level.light) }
}

/// A texel's roughness with what its normals' spread adds (see [`smaller`]).
pub fn roughness_of(level: &Level, i: usize) -> f32 {
    let n = level.normal[i];
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().clamp(1e-3, 1.0);
    let spread = ((1.0 - length) / length).min(0.5);
    let alpha = level.roughness[i] * level.roughness[i];
    (alpha * alpha + 0.5 * spread).sqrt().sqrt().clamp(0.06, 1.0)
}

/// Every level from `first` down to one texel.
pub fn levels(first: Level) -> Vec<Level> {
    let mut all = vec![first];
    while all.last().is_some_and(|l| l.width > 1 || l.height > 1) {
        let next = smaller(all.last().unwrap());
        all.push(next);
    }
    all
}

/// A level's normals as the file has them: x and y, 0-255, in red and green (and z in blue, for
/// looking at; the file keeps two channels).
pub fn normal_pixels(level: &Level) -> Rgba {
    let mut pixels = Vec::with_capacity(level.normal.len() * 4);
    for n in &level.normal {
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
        let byte = |v: f32| ((v / length * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
        pixels.extend([byte(n[0]), byte(n[1]), byte(n[2]), 255]);
    }
    Rgba { width: level.width as u32, height: level.height as u32, pixels }
}

/// A level's material as the file has it: roughness, metallic, hollows, and in alpha what is
/// left of whole once the light of its own is taken away.
pub fn material_pixels(level: &Level) -> Rgba {
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let mut pixels = Vec::with_capacity(level.normal.len() * 4);
    for i in 0..level.normal.len() {
        pixels.extend([byte(roughness_of(level, i)), byte(level.metallic[i]), byte(level.hollows[i]), 255 - byte(level.light[i])]);
    }
    Rgba { width: level.width as u32, height: level.height as u32, pixels }
}

/// What the maps made of a texture say on the whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Whole {
    /// The normals lean at all (else the map is flat, and no file is kept).
    pub relief: bool,
    /// The material changes from texel to texel, or has hollows or light (else its two numbers
    /// in the list say all of it).
    pub varies: bool,
    pub glows: bool,
    pub roughness: f32,
    pub metallic: f32,
}

pub fn whole(level: &Level) -> Whole {
    let n = level.normal.len().max(1) as f32;
    let leaning = level.normal.iter().filter(|v| v[2] < 0.995).count() as f32 / n;
    let roughness = level.roughness.iter().sum::<f32>() / n;
    let off = level.roughness.iter().map(|r| (r - roughness).abs()).sum::<f32>() / n;
    let hollow = level.hollows.iter().filter(|v| **v < 0.97).count() as f32 / n;
    let glowing = level.light.iter().filter(|v| **v > 0.25).count() as f32 / n;
    Whole { relief: leaning > 0.02, varies: off > 0.02 || hollow > 0.02 || glowing > 0.01, glows: glowing > 0.01, roughness, metallic: level.metallic.iter().sum::<f32>() / n }
}

/// One level's pixels padded to whole blocks, the last row and column repeated.
fn padded(img: &Rgba, channels: usize) -> (Vec<u8>, u32, u32) {
    let (pw, ph) = (img.width.div_ceil(4) * 4, img.height.div_ceil(4) * 4);
    let mut data = Vec::with_capacity((pw * ph) as usize * channels);
    for y in 0..ph {
        let sy = y.min(img.height - 1);
        for x in 0..pw {
            let sx = x.min(img.width - 1);
            data.extend_from_slice(&img.pixels[((sy * img.width + sx) * 4) as usize..][..channels]);
        }
    }
    (data, pw, ph)
}

fn bc5(img: &Rgba) -> Vec<u8> {
    let (data, width, height) = padded(img, 2);
    intel_tex_2::bc5::compress_blocks(&intel_tex_2::RgSurface { data: &data, width, height, stride: width * 2 })
}

fn bc7(img: &Rgba) -> Vec<u8> {
    let (data, width, height) = padded(img, 4);
    let opaque = img.pixels.chunks_exact(4).all(|p| p[3] == 255);
    // (Numbers, not a picture: the quick settings lose nothing the tracer could show.)
    let settings = if opaque { intel_tex_2::bc7::opaque_basic_settings() } else { intel_tex_2::bc7::alpha_basic_settings() };
    intel_tex_2::bc7::compress_blocks(&settings, &intel_tex_2::RgbaSurface { data: &data, width, height, stride: width * 4 })
}

/// The files of a texture's maps, as far as they say anything: the normal map's and the
/// material map's bytes.
pub fn files(all: &[Level], whole: &Whole) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let (width, height) = (all[0].width as u32, all[0].height as u32);
    let normal = whole.relief.then(|| {
        let levels = all.iter().map(|l| bc5(&normal_pixels(l))).collect();
        sb4_hd::dds::write(&sb4_hd::dds::Texture { format: sb4_hd::dds::Format::Bc5, width, height, levels })
    });
    // (With relief, the smaller levels' roughness holds what the normals' spread adds: kept.)
    let material = (whole.varies || whole.relief).then(|| {
        let levels = all.iter().map(|l| bc7(&material_pixels(l))).collect();
        sb4_hd::dds::write(&sb4_hd::dds::Texture { format: sb4_hd::dds::Format::Bc7, width, height, levels })
    });
    (normal, material)
}

/// A mark of a file's bytes that changes when they do (FNV-1a), never 0: of the colour copy a
/// texture's maps were made from, so that a copy made again has its maps made again.
pub fn mark_of(bytes: &[u8]) -> u64 {
    let mut mark = 0xCBF2_9CE4_8422_2325u64;
    // (Eight bytes at a time: a pack's copies are a gigabyte.)
    for chunk in bytes.chunks(8) {
        let mut word = [0u8; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        mark = (mark ^ u64::from_le_bytes(word)).wrapping_mul(0x100_0000_01B3);
    }
    mark.max(1)
}

/// The list as it stands in `pack`, if it was made by this recipe.
fn read_index(pack: &Path) -> Option<Vec<Entry>> {
    materials::read(pack).filter(|(recipe, _)| *recipe == RECIPE).map(|(_, entries)| entries)
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("dds.tmp");
    std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// The texture's colour at the maps' size, and the mark of the copy it was taken from: half its
/// copy in the pack or, where it has none (a texture the build left as it is), the original
/// drawn larger.
/// The mark of a texture's colour copy (its file's bytes) as [`colour_of`] takes it: none where
/// the copy has no level of the maps' size, as the maps are then made from the original.
fn copy_mark(f: &Found, bytes: &[u8]) -> Option<u64> {
    let texture = sb4_hd::dds::read(bytes)?;
    let wanted = (f.texture.width * SCALE, f.texture.height * SCALE);
    (0..texture.levels.len()).any(|l| texture.level_dims(l) == wanted).then(|| mark_of(bytes))
}

fn colour_of(pack: &Path, f: &Found) -> (Rgba, u64) {
    let original = upscale::decode_level(&f.texture, 0);
    let wrap = (f.texture.wrap_s, f.texture.wrap_t);
    let wanted = (original.width * SCALE, original.height * SCALE);
    let copy = std::fs::read(crate::pack::file_for(pack, f.key)).ok().and_then(|bytes| {
        let texture = sb4_hd::dds::read(&bytes)?;
        // (The level of the maps' size, where the copy has one: its second, of a copy four times
        // the original.)
        let level = (0..texture.levels.len()).find(|l| texture.level_dims(*l) == wanted)?;
        Some((Rgba { width: wanted.0, height: wanted.1, pixels: sb4_hd::dds::level_rgba(&texture, level)? }, mark_of(&bytes)))
    });
    copy.unwrap_or_else(|| (upscale::bilinear(&original, SCALE, wrap), 0))
}

/// What a build of the maps did.
#[derive(Default, Debug)]
pub struct Summary {
    pub textures: usize,
    pub normals: usize,
    pub materials: usize,
    pub kept: usize,
    pub plain: usize,
    pub reflections: usize,
    pub glowing: usize,
}

/// One texture's entry and files, made now.
/// What is decided of a texture before its picture is looked at: what its name says ([`told`]),
/// then the hand list's word for it (see [`crate::pbr`]). With its first level, as the game has it.
fn decided(f: &Found) -> (Told, Rgba) {
    let original = upscale::decode_level(&f.texture, 0);
    let kind = upscale::kind_of(&f.texture, &f.uses, &original);
    let mut told = told(f, &kind);
    match crate::pbr::word(f.key) {
        Some(crate::pbr::Word::Plain) => told.maps = false,
        Some(crate::pbr::Word::Flat) => told.relief = 0.0,
        Some(crate::pbr::Word::Metal) => (told.metallic, told.roughness) = (1.0, told.roughness.min(0.4)),
        Some(crate::pbr::Word::Glows) => told.glows = true,
        Some(crate::pbr::Word::Dull) => (told.glows, told.metallic) = (false, 0.0),
        None => {}
    }
    (told, original)
}

/// A mark of that decision: what was made of a texture stands while it is the same (a list
/// entry's mark is this, with its colour copy's where it has maps: see [`build`]). A change to
/// the names' rules or to the hand list makes again the textures it changes, and no others.
fn decision_mark(told: &Told) -> u64 {
    let words = [told.roughness.to_bits(), told.metallic.to_bits(), told.relief.to_bits(), u32::from(told.glows), told.role, u32::from(told.maps)];
    mark_of(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>())
}

fn make_one(pack: &Path, f: &Found) -> Result<Entry, String> {
    let (told, original) = decided(f);
    let decision = decision_mark(&told);
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let plain = Entry { key: f.key, material: Material { flags: told.role, roughness: byte(told.roughness), metallic: byte(told.metallic) }, copy: decision };
    // (Maps it had when it was taken for something else are not left behind.)
    let without = |path: std::path::PathBuf| {
        if path.is_file() {
            let _ = std::fs::remove_file(path);
        }
    };
    if !has_maps(f, &told, &original) {
        without(normal_file(pack, f.key));
        without(material_file(pack, f.key));
        return Ok(plain);
    }
    let (colour, copy) = colour_of(pack, f);
    let first = level0(&colour, (f.texture.wrap_s, f.texture.wrap_t), &told);
    let whole = whole(&first);
    let all = levels(first);
    let (normal, material) = files(&all, &whole);
    let mut flags = told.role;
    match &normal {
        Some(bytes) => {
            write_file(&normal_file(pack, f.key), bytes)?;
            flags |= flag::NORMAL;
        }
        None => without(normal_file(pack, f.key)),
    }
    match &material {
        Some(bytes) => {
            write_file(&material_file(pack, f.key), bytes)?;
            flags |= flag::MATERIAL;
        }
        None => without(material_file(pack, f.key)),
    }
    // (Which texels give light is in the material map.)
    if whole.glows && material.is_some() {
        flags |= flag::GLOWS;
    }
    // (The mark is the copy's with the decision's, whether or not the picture came out with
    // maps: its numbers are the picture's either way.)
    Ok(Entry { key: f.key, material: Material { flags, roughness: byte(whole.roughness), metallic: byte(whole.metallic) }, copy: copy ^ decision })
}

/// Whether a texture's picture is looked at for maps at all: one that may have them by what is
/// decided of it, not of one colour, of painted levels, or too small to hold a shape.
fn has_maps(f: &Found, told: &Told, original: &Rgba) -> bool {
    let small = f.texture.width.min(f.texture.height) < 32;
    told.maps && !small && crate::pack::worth_upscaling(&f.texture, original) && !crate::pack::painted_levels(&f.texture)
}

/// Removes every map file and the list from `pack` (maps of another recipe).
fn clear(pack: &Path) -> Result<usize, String> {
    let mut removed = 0;
    for entry in std::fs::read_dir(pack).map_err(|e| format!("{}: {e}", pack.display()))?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".n.dds") || name.ends_with(".m.dds") || name == materials::INDEX {
            std::fs::remove_file(entry.path()).map_err(|e| format!("{name}: {e}"))?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Makes the maps of `found` in `pack`, on every core: those not there yet, and those whose
/// colour copy has been made again since. The list is written as the last thing, with every
/// texture of `found` in it and what it had of the others.
pub fn build(found: &[Found], pack: &Path) -> Result<Summary, String> {
    std::fs::create_dir_all(pack).map_err(|e| format!("{}: {e}", pack.display()))?;
    let before = match read_index(pack) {
        Some(entries) => entries,
        None => {
            let removed = clear(pack)?;
            if removed > 0 {
                eprintln!("[hd-pack] the maps were made another way; removed {removed} files");
            }
            Vec::new()
        }
    };
    let had: std::collections::HashMap<u64, Entry> = before.iter().map(|e| (e.key, *e)).collect();
    // What is still as the list says: its files there, its colour copy the one they were made
    // from, and what is decided of it (by its name, by the hand list) as it was then.
    let stands = |f: &Found| -> Option<Entry> {
        let e = *had.get(&f.key)?;
        let flags = e.material.flags;
        let there = (flags & flag::NORMAL == 0 || normal_file(pack, f.key).is_file()) && (flags & flag::MATERIAL == 0 || material_file(pack, f.key).is_file());
        if !there {
            return None;
        }
        let (told, original) = decided(f);
        let decision = decision_mark(&told);
        // (An entry whose picture was not looked at was made from no copy: it stands whatever
        // the copy is.)
        let mark = if has_maps(f, &told, &original) {
            std::fs::read(crate::pack::file_for(pack, f.key)).ok().and_then(|bytes| copy_mark(f, &bytes)).unwrap_or(0) ^ decision
        } else {
            decision
        };
        (e.copy == mark).then_some(e)
    };
    let started = std::time::Instant::now();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(32);
    let results: Vec<(usize, Result<(Entry, bool), String>)> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(f) = found.get(index) else { break };
                        let made = match stands(f) {
                            Some(e) => Ok((e, true)),
                            None => make_one(pack, f).map(|e| (e, false)),
                        };
                        mine.push((index, made));
                        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                        if n % 500 == 0 {
                            eprintln!("[hd-pack] maps: {n} of {} textures, {:.0} s", found.len(), started.elapsed().as_secs_f64());
                        }
                    }
                    mine
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_else(|_| vec![(usize::MAX, Err("a thread making the maps stopped".to_string()))])).collect()
    });
    let mut summary = Summary { textures: found.len(), ..Summary::default() };
    let mut entries: std::collections::BTreeMap<u64, Entry> = before.iter().map(|e| (e.key, *e)).collect();
    for (_, made) in results {
        let (e, kept) = made?;
        summary.kept += usize::from(kept);
        let flags = e.material.flags;
        summary.normals += usize::from(flags & flag::NORMAL != 0);
        summary.materials += usize::from(flags & flag::MATERIAL != 0);
        summary.plain += usize::from(flags & (flag::NORMAL | flag::MATERIAL) == 0);
        summary.reflections += usize::from(flags & (flag::REFLECTION | flag::HIGHLIGHT) != 0);
        summary.glowing += usize::from(flags & flag::GLOWS != 0);
        entries.insert(e.key, e);
    }
    materials::write(pack, RECIPE, &entries.into_values().collect::<Vec<_>>()).map_err(|e| format!("{}: {e}", pack.join(materials::INDEX).display()))?;
    Ok(summary)
}

/// Looking at the maps: for each of `found`, a row of its colour, its normals, its roughness,
/// metallic and hollows (as red, green and blue), and its light, written to `out` as PNG.
pub fn sheets(found: &[Found], pack: &Path, out: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut written = 0;
    for f in found {
        let (told, original) = decided(f);
        if !has_maps(f, &told, &original) {
            continue;
        }
        let (colour, _) = colour_of(pack, f);
        let level = level0(&colour, (f.texture.wrap_s, f.texture.wrap_t), &told);
        let (normal, material) = (normal_pixels(&level), material_pixels(&level));
        let (w, h) = (colour.width, colour.height);
        let mut sheet = Rgba { width: w * 4, height: h, pixels: vec![255; (w * 4 * h * 4) as usize] };
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let m = &material.pixels[i..i + 4];
                let light = 255 - m[3];
                let panels = [[colour.pixels[i], colour.pixels[i + 1], colour.pixels[i + 2]], [normal.pixels[i], normal.pixels[i + 1], normal.pixels[i + 2]], [m[0], m[1], m[2]], [light, light, light]];
                for (p, rgb) in panels.iter().enumerate() {
                    let o = ((y * w * 4 + p as u32 * w + x) * 4) as usize;
                    sheet.pixels[o..o + 3].copy_from_slice(rgb);
                }
            }
        }
        let name: String = f.texture.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        crate::sheet::write_png(&out.join(format!("{:016x}-{name}.png", f.key)), &sheet)?;
        written += 1;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_assets::textures::GameTexture;

    fn found(name: &str, format: u32, wrap: Wrap) -> Found {
        let texture = GameTexture { source: "ObjectData/A.arc:A.bdl".into(), name: name.into(), format, width: 64, height: 64, levels: 1, wrap_s: wrap, wrap_t: wrap, data: Vec::new(), palette: None };
        Found { key: 1, texture, uses: vec!["ObjectData/A.arc:A.bdl (x)".into()], others: Vec::new() }
    }

    fn opaque() -> Kind {
        Kind { gray: false, intensity: false, alpha: Alpha::Opaque, cmpr: true, glyphs: false, drawn: false, rounding: [0.0; 4] }
    }

    #[test]
    fn a_name_is_read_word_by_word() {
        assert_eq!(words("RockPattern12InWater"), ["rock", "pattern", "in", "water"]);
        assert_eq!(words("Env_Glow00_64"), ["env", "glow"]);
        assert_eq!(words("KoopaPlanetmetalamimip"), ["koopa", "planetmetalamimip"]);
        assert_eq!(words("EnvMetal01_32"), ["env", "metal"]);
        assert!(words("12_3").is_empty());
    }

    #[test]
    fn what_a_texture_is_called_says_what_it_is_made_of() {
        let of = |name: &str| told(&found(name, 14, Wrap::Repeat), &opaque());
        let rock = of("RockPattern12");
        assert!(rock.maps && rock.relief > 0.9 && rock.roughness > 0.8 && rock.metallic == 0.0 && !rock.glows && rock.role == 0);
        let metal = of("MetalGold01");
        assert!(metal.maps && metal.metallic == 1.0 && metal.roughness < 0.5);
        assert!(of("RustBase").metallic > 0.0 && of("RustBase").roughness > 0.7);
        assert!(of("Lava01").glows && of("ConstructionLamp").glows && !of("Wood05").glows);
        // A reflection's picture and a highlight's are no surface's colour, and say what the
        // surfaces drawn with them are.
        assert_eq!((of("EnvMetal01_32").role, of("EnvMetal01_32").maps), (flag::REFLECTION | flag::METAL_REFLECTION, false));
        assert_eq!(of("Env_WaterA04_64").role, flag::REFLECTION);
        assert_eq!(of("GroundStarHiLight2").role, flag::HIGHLIGHT);
        // What is read as numbers, by its name or by how it is stored, says nothing.
        assert_eq!(of("IndBendLava").role, flag::NUMBERS);
        assert_eq!(of("KoopaShellMask").role, flag::NUMBERS);
        assert_eq!(told(&found("Rock01", 1, Wrap::Repeat), &opaque()).role, flag::NUMBERS);
        assert!(!of("BlueSky").maps && of("BlueSky").role == 0);
        // A sheet painted for one model has no relief told from it: a face's lines are drawn.
        assert_eq!(told(&found("Rock01", 14, Wrap::Clamp), &opaque()).relief, 0.0);
        assert_eq!(of("MarioFace").relief, 0.0);
        // A layout's or a particle's picture is no model's.
        let mut layout = found("Rock01", 14, Wrap::Repeat);
        layout.texture.source = "LayoutData/A.arc:a.tpl".into();
        assert_eq!(told(&layout, &opaque()).role, flag::NUMBERS);
    }

    /// A picture `w` by `h` whose texels are `at(x, y)`.
    fn picture(w: u32, h: u32, at: impl Fn(u32, u32) -> [u8; 4]) -> Rgba {
        Rgba { width: w, height: h, pixels: (0..w * h).flat_map(|i| at(i % w, i / w)).collect() }
    }

    const ROCK: Told = Told { roughness: 0.85, metallic: 0.0, relief: 1.0, glows: false, role: 0, maps: true };

    #[test]
    fn an_even_colour_and_a_slow_gradient_have_no_relief() {
        let wrap = (Wrap::Clamp, Wrap::Clamp);
        let flat = level0(&picture(32, 32, |_, _| [90, 120, 60, 255]), wrap, &ROCK);
        assert!(flat.normal.iter().all(|n| n[2] > 0.9999), "an even colour leans");
        assert!(!whole(&flat).relief && !whole(&flat).varies);
        // A painted shadow across the whole of it is light, not shape.
        let shaded = level0(
            &picture(64, 64, |x, _| {
                let v = (60 + x * 2) as u8;
                [v, v, v, 255]
            }),
            wrap,
            &ROCK,
        );
        let leaning = shaded.normal.iter().enumerate().filter(|(i, n)| (8..56).contains(&(i % 64)) && n[2] < 0.98).count();
        assert_eq!(leaning, 0, "a gradient leans away from its edges");
    }

    #[test]
    fn a_dark_groove_leans_towards_its_middle_from_both_sides() {
        // A dark band three texels wide down the middle of a light surface.
        let img = picture(32, 32, |x, _| if (15..18).contains(&x) { [40, 40, 40, 255] } else { [200, 200, 200, 255] });
        let level = level0(&img, (Wrap::Repeat, Wrap::Repeat), &ROCK);
        // Left of the band the height falls to the right: the normal leans right (+x), into the
        // hollow; right of it, left. Nothing leans up or down.
        let n = |x: usize| level.normal[16 * 32 + x];
        assert!(n(14)[0] > 0.1 && n(18)[0] < -0.1, "{:?} {:?}", n(14), n(18));
        assert!(level.normal.iter().all(|v| v[1].abs() < 1e-3));
        assert!(level.normal.iter().all(|v| ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() - 1.0).abs() < 1e-4 && v[2] > 0.5));
        // And the hollow keeps less of the light from around than the flat beside it.
        assert!(level.hollows[16 * 32 + 16] < level.hollows[16 * 32 + 4]);
        assert!(whole(&level).relief);
    }

    #[test]
    fn a_texture_that_repeats_has_maps_that_meet_at_its_edges() {
        // A groove on the left edge: with the texture repeating, the right edge leans into it.
        let img = picture(32, 32, |x, _| if x < 2 { [40, 40, 40, 255] } else { [200, 200, 200, 255] });
        let repeated = level0(&img, (Wrap::Repeat, Wrap::Repeat), &ROCK);
        let clamped = level0(&img, (Wrap::Clamp, Wrap::Clamp), &ROCK);
        assert!(repeated.normal[16 * 32 + 31][0] > 0.1, "{:?}", repeated.normal[16 * 32 + 31]);
        assert!(clamped.normal[16 * 32 + 31][0].abs() < 0.02);
    }

    #[test]
    fn smaller_levels_are_rougher_where_the_normals_differ() {
        // Stripes: every other column leans the other way. (Of something smooth: what is as rough
        // as rock has little left to gain.)
        let smooth = Told { roughness: 0.3, ..ROCK };
        let img = picture(32, 32, |x, _| if x % 4 < 2 { [60, 60, 60, 255] } else { [190, 190, 190, 255] });
        let all = levels(level0(&img, (Wrap::Repeat, Wrap::Repeat), &smooth));
        assert_eq!(all.len(), 6);
        assert_eq!((all[5].width, all[5].height), (1, 1));
        let mean = |l: &Level| (0..l.normal.len()).map(|i| roughness_of(l, i)).sum::<f32>() / l.normal.len() as f32;
        assert!(mean(&all[3]) > mean(&all[0]) + 0.05, "{} {}", mean(&all[3]), mean(&all[0]));
        // An even surface's are as rough at every size.
        let even = levels(level0(&picture(32, 32, |_, _| [128, 128, 128, 255]), (Wrap::Repeat, Wrap::Repeat), &smooth));
        assert!((mean(&even[4]) - mean(&even[0])).abs() < 1e-3);
        // The smallest level's normal faces out: the leanings of the whole cancel.
        let last = normal_pixels(&all[5]);
        assert!(last.pixels[0].abs_diff(128) <= 2 && last.pixels[1].abs_diff(128) <= 2);
    }

    #[test]
    fn only_what_is_called_a_light_glows_and_only_where_its_colour_says() {
        let img = picture(32, 32, |x, _| if x < 16 { [250, 120, 5, 255] } else { [60, 60, 70, 255] });
        let lava = level0(&img, (Wrap::Repeat, Wrap::Repeat), &Told { glows: true, ..ROCK });
        assert!(lava.light[4] > 0.9 && lava.light[28] < 0.05);
        // Its dark crust hardly glows, its red wholly; a lamp's white glass does, a grey wall not.
        assert!(glows_by_color([0.2, 0.02, 0.0]) < 0.1 && glows_by_color([0.7, 0.05, 0.0]) > 0.9);
        assert!(glows_by_color([0.95, 0.95, 0.9]) > 0.9 && glows_by_color([0.5, 0.5, 0.5]) == 0.0);
        assert!(whole(&lava).glows);
        let orange_paint = level0(&img, (Wrap::Repeat, Wrap::Repeat), &ROCK);
        assert!(orange_paint.light.iter().all(|l| *l == 0.0) && !whole(&orange_paint).glows);
        // In the file a texel that gives no light has its alpha whole.
        assert_eq!((material_pixels(&lava).pixels[4 * 28 + 3], material_pixels(&lava).pixels[4 * 4 + 3] < 30), (255, true));
    }

    #[test]
    fn the_files_are_read_back_as_they_were_written() {
        // Soft bumps: slopes that change evenly, as a surface's do.
        let img = picture(40, 24, |x, y| {
            let v = (128.0 + 90.0 * (x as f32 * std::f32::consts::TAU / 20.0).sin() * (y as f32 * std::f32::consts::TAU / 12.0).cos()) as u8;
            [v, v, v, 255]
        });
        let first = level0(&img, (Wrap::Repeat, Wrap::Repeat), &ROCK);
        let whole = whole(&first);
        let all = levels(first);
        let (normal, material) = files(&all, &whole);
        let normal = sb4_hd::dds::read(&normal.expect("relief")).expect("a normal map");
        assert_eq!((normal.format, normal.width, normal.height, normal.levels.len()), (sb4_hd::dds::Format::Bc5, 40, 24, 6));
        let back = sb4_hd::dds::level_rgba(&normal, 0).unwrap();
        let wanted = normal_pixels(&all[0]);
        // (Two channels of eight values a block each: an even run of slopes comes back all but as
        // it was. A block with a flat between two opposite slopes has no value for the flat, and
        // it comes back a twentieth off: a surface's relief has few such.)
        let off: Vec<u32> = back.chunks_exact(4).zip(wanted.pixels.chunks_exact(4)).map(|(a, b)| a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])) as u32).collect();
        let (most, mean) = (*off.iter().max().unwrap(), off.iter().sum::<u32>() as f32 / off.len() as f32);
        assert!(most <= 14 && mean < 4.0, "the normals come back {most} of 255 off at most, {mean} on average");
        let material = sb4_hd::dds::read(&material.expect("a material")).expect("a material map");
        assert_eq!((material.format, material.levels.len()), (sb4_hd::dds::Format::Bc7, 6));
        // A flat, even surface has no file of either: its two numbers say all of it.
        let flat = level0(&picture(32, 32, |_, _| [128, 128, 128, 255]), (Wrap::Repeat, Wrap::Repeat), &ROCK);
        let w = super::whole(&flat);
        assert_eq!(files(&levels(flat), &w), (None, None));
    }

    #[test]
    fn another_recipes_list_is_not_this_ones_and_its_maps_are_cleared() {
        let dir = std::env::temp_dir().join(format!("sb4-maps-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let entries = vec![Entry { key: 0xAB, material: Material { flags: flag::NORMAL | flag::MATERIAL, roughness: 200, metallic: 0 }, copy: 0x1234 }];
        materials::write(&dir, RECIPE, &entries).unwrap();
        assert_eq!(read_index(&dir), Some(entries.clone()));
        materials::write(&dir, RECIPE + 1, &entries).unwrap();
        assert_eq!(read_index(&dir), None);
        std::fs::write(dir.join("00000000000000ab.n.dds"), b"x").unwrap();
        std::fs::write(dir.join("00000000000000ab.dds"), b"colour").unwrap();
        assert_eq!(clear(&dir).unwrap(), 2);
        assert!(dir.join("00000000000000ab.dds").is_file(), "a colour copy is not a map");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_files_mark_changes_with_any_of_its_bytes() {
        let a = mark_of(b"0123456789abcdef-");
        assert_ne!(a, mark_of(b"0123456789abcdef+"));
        assert_ne!(a, mark_of(b"1123456789abcdef-"));
        assert_ne!(mark_of(b""), 0);
    }
}
