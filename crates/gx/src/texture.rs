//! Texture formats: the tiled layouts the GPU reads, decoded to RGBA8, and a cache that only
//! decodes a texture again when its bytes change.

use crate::frame::{HdCopy, TextureUpload};
use crate::hash::FastMap;
use sb4_hd::community::Pack;
use sb4_hd::dolphin::TextureName;
use sb4_hd::dump::Dumper;
use std::collections::HashSet;
use std::sync::Arc;

pub mod format {
    pub const I4: u32 = 0x0;
    pub const I8: u32 = 0x1;
    pub const IA4: u32 = 0x2;
    pub const IA8: u32 = 0x3;
    pub const RGB565: u32 = 0x4;
    pub const RGB5A3: u32 = 0x5;
    pub const RGBA8: u32 = 0x6;
    pub const C4: u32 = 0x8;
    pub const C8: u32 = 0x9;
    pub const C14X2: u32 = 0xA;
    pub const CMPR: u32 = 0xE;
}

/// The texture format a framebuffer copy in `copy_format` (see [`crate::frame::copy_format`])
/// is stored in, which is the format it is meant to be read back as.
pub fn copy_texture_format(copy_format: u32) -> Option<u32> {
    use crate::frame::copy_format as c;
    Some(match copy_format {
        c::R4 => format::I4,
        c::R8 | c::A8 | c::R8_ONLY | c::G8 | c::B8 => format::I8,
        c::RA4 => format::IA4,
        c::RA8 | c::RG8 | c::GB8 => format::IA8,
        c::RGB565 => format::RGB565,
        c::RGB5A3 => format::RGB5A3,
        c::RGBA8 => format::RGBA8,
        _ => return None,
    })
}

/// Block width, block height and bytes per block for a texture format.
pub fn block(fmt: u32) -> (u32, u32, u32) {
    match fmt {
        format::I4 | format::C4 | format::CMPR => (8, 8, 32),
        format::I8 | format::IA4 | format::C8 => (8, 4, 32),
        format::RGBA8 => (4, 4, 64),
        _ => (4, 4, 32),
    }
}

/// Bytes one mip level of `width`×`height` takes in memory.
pub fn level_size(fmt: u32, width: u32, height: u32) -> u32 {
    let (bw, bh, bytes) = block(fmt);
    width.div_ceil(bw) * height.div_ceil(bh) * bytes
}

pub fn is_paletted(fmt: u32) -> bool {
    matches!(fmt, format::C4 | format::C8 | format::C14X2)
}

fn rgb565(v: u16) -> [u8; 4] {
    let r = (v >> 11) as u8;
    let g = (v >> 5 & 0x3F) as u8;
    let b = (v & 0x1F) as u8;
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255]
}

fn rgb5a3(v: u16) -> [u8; 4] {
    if v & 0x8000 != 0 {
        let c = |s: u16| {
            let x = (v >> s & 0x1F) as u8;
            x << 3 | x >> 2
        };
        [c(10), c(5), c(0), 255]
    } else {
        let c = |s: u16| (v >> s & 0xF) as u8 * 0x11;
        let a = (v >> 12 & 7) as u8;
        [c(8), c(4), c(0), a << 5 | a << 2 | a >> 1]
    }
}

fn ia8(v: u16) -> [u8; 4] {
    let (a, i) = ((v >> 8) as u8, v as u8);
    [i, i, i, a]
}

/// Palette entry decoder for a TLUT format (0 IA8, 1 RGB565, 2 RGB5A3).
fn palette_color(tlut_format: u32, v: u16) -> [u8; 4] {
    match tlut_format {
        0 => ia8(v),
        1 => rgb565(v),
        _ => rgb5a3(v),
    }
}

/// Writes a 4×4 block of 16-bit texels, converted with `convert`, into `dst` (RGBA8, `w` texels
/// wide) at (`x0`, `y0`). The block must lie inside it.
#[inline(always)]
fn block16(dst: &mut [u8], w: usize, x0: usize, y0: usize, blk: &[u8], convert: impl Fn(u16) -> [u8; 4]) {
    for (row, texels) in blk.chunks_exact(8).enumerate() {
        let at = ((y0 + row) * w + x0) * 4;
        for (out, pair) in dst[at..at + 16].chunks_exact_mut(4).zip(texels.chunks_exact(2)) {
            out.copy_from_slice(&convert(u16::from_be_bytes([pair[0], pair[1]])));
        }
    }
}

/// Decodes one mip level into `out` (RGBA8, row-major). `palette` holds big-endian entries.
pub fn decode_level(fmt: u32, width: u32, height: u32, src: &[u8], palette: &[u8], tlut_format: u32, out: &mut Vec<u8>) {
    decode_level_with(fmt, width, height, src, palette, tlut_format, out, false);
}

/// [`decode_level`]; `texelwise`, every block a texel at a time (as the blocks at a picture's
/// edges are), which the tests hold the whole blocks' rows to.
#[allow(clippy::too_many_arguments)]
fn decode_level_with(fmt: u32, width: u32, height: u32, src: &[u8], palette: &[u8], tlut_format: u32, out: &mut Vec<u8>, texelwise: bool) {
    let (w, h) = (width as usize, height as usize);
    let start = out.len();
    out.resize(start + w * h * 4, 0);
    let dst = &mut out[start..];
    let (bw, bh, bytes) = block(fmt);
    let (bw, bh, bytes) = (bw as usize, bh as usize, bytes as usize);
    let blocks_x = w.div_ceil(bw);
    let pal = |index: usize| -> [u8; 4] {
        let i = index * 2;
        if i + 1 < palette.len() {
            palette_color(tlut_format, u16::from_be_bytes([palette[i], palette[i + 1]]))
        } else {
            [0, 0, 0, 0]
        }
    };
    macro_rules! put {
        ($x:expr, $y:expr, $c:expr) => {{
            let (x, y) = ($x, $y);
            if x < w && y < h {
                let i = (y * w + x) * 4;
                dst[i..i + 4].copy_from_slice(&$c);
            }
        }};
    }
    // The palette's colours, looked up once for the level's whole blocks: where it has any, and
    // (C8) as many texels as the palette has entries, or looking each texel up is less work.
    let has_whole = !texelwise && w >= bw && h >= bh;
    let table4: [[u8; 4]; 16] = if fmt == format::C4 && has_whole { std::array::from_fn(pal) } else { [[0; 4]; 16] };
    let table8: Vec<[u8; 4]> = if fmt == format::C8 && has_whole && w * h >= 256 { (0..256).map(pal).collect() } else { Vec::new() };

    for (n, blk) in src.chunks_exact(bytes).take(blocks_x * h.div_ceil(bh)).enumerate() {
        let (x0, y0) = ((n % blocks_x) * bw, (n / blocks_x) * bh);
        // Blocks wholly inside the picture, the usual case, are written a row at a time.
        let whole = !texelwise && x0 + bw <= w && y0 + bh <= h;
        // A row of a whole block, `texels` texels from (x0, y0 + row).
        let row_of = |row: usize, x: usize, texels: usize| -> std::ops::Range<usize> {
            let at = ((y0 + row) * w + x) * 4;
            at..at + 4 * texels
        };
        match fmt {
            format::RGB565 if whole => block16(dst, w, x0, y0, blk, rgb565),
            format::RGB5A3 if whole => block16(dst, w, x0, y0, blk, rgb5a3),
            format::IA8 if whole => block16(dst, w, x0, y0, blk, ia8),
            // 8×8 texels, four bytes (eight texels) a row.
            format::I4 | format::C4 if whole => {
                let color = |nib: u8| if fmt == format::I4 { [nib * 0x11; 4] } else { table4[nib as usize] };
                for (row, bytes) in blk.chunks_exact(4).enumerate() {
                    let range = row_of(row, x0, 8);
                    for (texels, &byte) in dst[range].chunks_exact_mut(8).zip(bytes) {
                        texels[..4].copy_from_slice(&color(byte >> 4));
                        texels[4..].copy_from_slice(&color(byte & 0xF));
                    }
                }
            }
            // 8×4 texels, a byte each.
            format::I8 | format::C8 | format::IA4 if whole => {
                for (row, bytes) in blk.chunks_exact(8).enumerate() {
                    let range = row_of(row, x0, 8);
                    for (texel, &v) in dst[range].chunks_exact_mut(4).zip(bytes) {
                        let c = match fmt {
                            format::I8 => [v; 4],
                            format::C8 => table8.get(v as usize).copied().unwrap_or_else(|| pal(v as usize)),
                            _ => {
                                let (a, l) = ((v >> 4) * 0x11, (v & 0xF) * 0x11);
                                [l, l, l, a]
                            }
                        };
                        texel.copy_from_slice(&c);
                    }
                }
            }
            format::RGBA8 if whole => {
                for row in 0..4 {
                    let range = row_of(row, x0, 4);
                    for (col, texel) in dst[range].chunks_exact_mut(4).enumerate() {
                        let i = row * 4 + col;
                        texel.copy_from_slice(&[blk[2 * i + 1], blk[32 + 2 * i], blk[32 + 2 * i + 1], blk[2 * i]]);
                    }
                }
            }
            format::I4 | format::C4 => {
                for (i, &byte) in blk.iter().enumerate() {
                    let (x, y) = (x0 + (i % 4) * 2, y0 + i / 4);
                    for (k, nib) in [byte >> 4, byte & 0xF].into_iter().enumerate() {
                        let c = if fmt == format::I4 {
                            let v = nib * 0x11;
                            [v, v, v, v]
                        } else {
                            pal(nib as usize)
                        };
                        put!(x + k, y, c);
                    }
                }
            }
            format::I8 | format::C8 => {
                for (i, &v) in blk.iter().enumerate() {
                    let c = if fmt == format::I8 { [v, v, v, v] } else { pal(v as usize) };
                    put!(x0 + i % 8, y0 + i / 8, c);
                }
            }
            format::IA4 => {
                for (i, &v) in blk.iter().enumerate() {
                    let (a, l) = ((v >> 4) * 0x11, (v & 0xF) * 0x11);
                    put!(x0 + i % 8, y0 + i / 8, [l, l, l, a]);
                }
            }
            format::RGBA8 => {
                for i in 0..16 {
                    let (a, r) = (blk[2 * i], blk[2 * i + 1]);
                    let (g, b) = (blk[32 + 2 * i], blk[32 + 2 * i + 1]);
                    put!(x0 + i % 4, y0 + i / 4, [r, g, b, a]);
                }
            }
            format::CMPR => {
                for (s, sub) in blk.chunks_exact(8).enumerate() {
                    let c0 = u16::from_be_bytes([sub[0], sub[1]]);
                    let c1 = u16::from_be_bytes([sub[2], sub[3]]);
                    let (a, b) = (rgb565(c0), rgb565(c1));
                    // The console blends in eighths (5/8 and 3/8), not thirds. Its see-through
                    // texel keeps the half-way colour rather than black: surfaces that ignore
                    // alpha show it, and filtering at a cut-out's edge mixes it in.
                    let mix = |p: u32, q: u32| -> [u8; 4] { std::array::from_fn(|k| ((a[k] as u32 * p + b[k] as u32 * q) >> 3) as u8) };
                    let colors = if c0 > c1 {
                        [a, b, mix(5, 3), mix(3, 5)]
                    } else {
                        let half = mix(4, 4);
                        [a, b, half, [half[0], half[1], half[2], 0]]
                    };
                    let (sx, sy) = (x0 + (s % 2) * 4, y0 + (s / 2) * 4);
                    for row in 0..4 {
                        let bits = sub[4 + row];
                        if whole {
                            let range = row_of((s / 2) * 4 + row, sx, 4);
                            for (col, texel) in dst[range].chunks_exact_mut(4).enumerate() {
                                texel.copy_from_slice(&colors[(bits >> (6 - 2 * col) & 3) as usize]);
                            }
                            continue;
                        }
                        for col in 0..4 {
                            let index = (bits >> (6 - 2 * col)) & 3;
                            put!(sx + col, sy + row, colors[index as usize]);
                        }
                    }
                }
            }
            _ => {
                // 4×4 blocks of 16-bit texels.
                for i in 0..16 {
                    let v = u16::from_be_bytes([blk[2 * i], blk[2 * i + 1]]);
                    let c = match fmt {
                        format::IA8 => ia8(v),
                        format::RGB565 => rgb565(v),
                        format::RGB5A3 => rgb5a3(v),
                        format::C14X2 => pal((v & 0x3FFF) as usize),
                        _ => [255, 0, 255, 255],
                    };
                    put!(x0 + i % 4, y0 + i / 4, c);
                }
            }
        }
    }
}

/// Encodes RGBA8 texels (row-major) as one level of a texture in `fmt`, in the tiled layout
/// [`decode_level`] reads: the bytes a framebuffer copy leaves in memory, from what reading
/// the copy back gives. For the formats copies are stored in (I4, I8, IA4, IA8, RGB565, RGB5A3
/// and RGBA8); `None` for any other. Each channel goes to the nearest value its bits can hold,
/// so texels [`decode_level`] made come back as the bytes they were made from. Intensity is the
/// red channel. An RGB5A3 texel is opaque with five bits a channel when its alpha is nearest
/// full, and has four bits a channel and three of alpha otherwise.
pub fn encode_level(fmt: u32, width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    if !matches!(fmt, format::I4 | format::I8 | format::IA4 | format::IA8 | format::RGB565 | format::RGB5A3 | format::RGBA8) {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    if rgba.len() < w * h * 4 {
        return None;
    }
    let (bw, bh, bytes) = block(fmt);
    let (bw, bh, bytes) = (bw as usize, bh as usize, bytes as usize);
    let blocks_x = w.div_ceil(bw);
    let mut out = vec![0u8; blocks_x * h.div_ceil(bh) * bytes];
    // `v` (0–255) in `bits` bits, to the nearest.
    let to = |v: u8, bits: u32| -> u16 { ((u32::from(v) * ((1 << bits) - 1) + 127) / 255) as u16 };
    for (n, blk) in out.chunks_exact_mut(bytes).enumerate() {
        let (x0, y0) = ((n % blocks_x) * bw, (n / blocks_x) * bh);
        for i in 0..bw * bh {
            let (x, y) = (x0 + i % bw, y0 + i / bw);
            if x >= w || y >= h {
                continue;
            }
            let [r, g, b, a]: [u8; 4] = rgba[(y * w + x) * 4..][..4].try_into().unwrap();
            match fmt {
                format::I4 => blk[i / 2] |= (to(r, 4) as u8) << if i % 2 == 0 { 4 } else { 0 },
                format::I8 => blk[i] = r,
                format::IA4 => blk[i] = (to(a, 4) as u8) << 4 | to(r, 4) as u8,
                format::IA8 => blk[2 * i..2 * i + 2].copy_from_slice(&[a, r]),
                format::RGB565 => blk[2 * i..2 * i + 2].copy_from_slice(&(to(r, 5) << 11 | to(g, 6) << 5 | to(b, 5)).to_be_bytes()),
                format::RGB5A3 => {
                    let v = match to(a, 3) {
                        7 => 0x8000 | to(r, 5) << 10 | to(g, 5) << 5 | to(b, 5),
                        alpha => alpha << 12 | to(r, 4) << 8 | to(g, 4) << 4 | to(b, 4),
                    };
                    blk[2 * i..2 * i + 2].copy_from_slice(&v.to_be_bytes());
                }
                _ => {
                    blk[2 * i..2 * i + 2].copy_from_slice(&[a, r]);
                    blk[32 + 2 * i..32 + 2 * i + 2].copy_from_slice(&[g, b]);
                }
            }
        }
    }
    Some(out)
}

/// How far a mip level's average colour or alpha (0–255) may be from the largest level's and the
/// level still count as a smaller copy of it. Shrinking keeps the average, whatever the filter: of
/// the game's textures, plain ones stay within 8 and painted ones go past 12.
const PLAIN_MIP_DRIFT: f32 = 12.0;

/// Which channels of a texture are painted to change with distance: its mip levels are not smaller
/// copies of each other there. The game uses it for clouds that thin out into haze (colour), and
/// for the cracks, stones and blades of a ground that fade out over another layer (alpha).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaintedMips {
    pub color: bool,
    pub alpha: bool,
}

impl PaintedMips {
    /// Whether any channel is painted.
    pub fn any(self) -> bool {
        self.color || self.alpha
    }

    /// Finds out from a texture's decoded levels, back to back in `rgba`.
    pub fn of(rgba: &[u8], width: u32, height: u32, levels: u32) -> PaintedMips {
        // One level has nothing to differ from (its mean is compared with itself): not summed.
        if levels <= 1 {
            return PaintedMips::default();
        }
        let mut first = [0.0f32; 4];
        let mut painted = PaintedMips::default();
        let mut at = 0;
        for level in 0..levels.max(1) {
            let texels = ((width >> level).max(1) * (height >> level).max(1)) as usize;
            let Some(data) = rgba.get(at..at + 4 * texels) else { break };
            at += 4 * texels;
            let mut sums = [0u64; 4];
            for texel in data.chunks_exact(4) {
                for (sum, &v) in sums.iter_mut().zip(texel) {
                    *sum += u64::from(v);
                }
            }
            let mean = sums.map(|sum| sum as f32 / texels as f32);
            if level == 0 {
                first = mean;
            }
            let drifted = |c: usize| (mean[c] - first[c]).abs() > PLAIN_MIP_DRIFT;
            painted.color |= (0..3).any(drifted);
            painted.alpha |= drifted(3);
        }
        painted
    }
}

/// What identifies a texture apart from its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureKey {
    pub address: u32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub levels: u32,
    /// The game samples it with a mipmap filter, whether or not that leaves it more than one
    /// level: texture packs in Dolphin's format name a texture by this too.
    pub mipmapped: bool,
    /// TMEM palette offset and format, for paletted textures.
    pub tlut: u32,
}

/// Pictures made at run time that stand in for some of the game's textures: the button prompts
/// of the controller in use, which change as the player changes controller or bindings. A
/// texture is known by the key the HD texture pack knows it by (`sb4_hd::texture_key`).
pub trait Replacements: Send + Sync {
    /// A number that changes whenever [`Self::repaint`] would paint something else, or
    /// [`Self::replaces`] would answer otherwise.
    fn generation(&self) -> u64;
    /// Whether the texture stored under `key` is one that is repainted.
    fn replaces(&self, key: u64) -> bool;
    /// Repaints the texture: `rgba` holds its `levels` mip levels back to back, the first
    /// `width` by `height`. It may be the game's own or the HD pack's larger copy of it.
    fn repaint(&self, key: u64, width: u32, height: u32, levels: u32, rgba: &mut [u8]);
}

struct Entry {
    hash: u64,
    /// The renderer's ids for the texture as the game made it, for its HD copy, and for the
    /// player's picture with no built copy to fall back on (see [`Copies::pick`]), each made
    /// the first time it is asked for.
    ids: [Option<u64>; 3],
    /// The larger copy of these bytes, when the player's pack or the built one has one.
    hd: Option<HdCopy>,
    /// The key the HD pack and the replacements know these bytes by.
    content: Option<u64>,
    /// The texture was repainted (see [`Replacements`]), and the generation of the replacements
    /// it was last painted in or looked up in.
    repainted: bool,
    generation: Option<u64>,
    /// Frame the contents were last checked in.
    checked: u64,
    /// Frame the texture was last bound in.
    used: u64,
}

/// A fast non-cryptographic hash, good enough to notice that texture bytes changed.
pub fn hash_bytes(data: &[u8], seed: u64) -> u64 {
    crate::hash::hash_block(data, seed)
}

/// The pictures of the packs that may stand in for a texture where a draw reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copies {
    /// None: the draw reads the texture's texels as numbers.
    None,
    /// The player's own pack's, but no copy of the built HD pack. For a texture read without
    /// smoothing, whose texels are meant one by one (a wall of lights has one for the colour of
    /// each light): a copy four times the size has others in between.
    Players,
    All,
}

impl Copies {
    /// Which of a texture's ids (see `Entry::ids`) a draw takes where these may stand in, and the
    /// copy that id shows, for a texture whose copy is `copy`.
    fn pick(self, copy: Option<HdCopy>) -> (usize, Option<HdCopy>) {
        match (self, copy) {
            (Copies::None, _) | (_, None) | (Copies::Players, Some(HdCopy::Built(_))) => (0, None),
            (Copies::All, copy) => (1, copy),
            // With no built copy behind the picture: where the picture is refused, the texture
            // keeps its own texels.
            (Copies::Players, Some(HdCopy::Community { file, content, .. })) => (2, Some(HdCopy::Community { file, content, fall_back: false })),
        }
    }
}

/// Textures already sent to the renderer.
#[derive(Default)]
pub struct TextureCache {
    entries: FastMap<TextureKey, Entry>,
    next_id: u64,
    /// The keys of the textures the HD pack has, when it is used.
    hd_pack: Option<Arc<HashSet<u64>>>,
    /// Each texture's key is worked out for the renderer, pack or no pack (see
    /// [`TextureCache::set_material_keys`]).
    material_keys: bool,
    /// The player's own texture pack, when one is used: its copies come before the HD pack's.
    community: Option<Arc<Pack>>,
    /// A pack to use from the next frame on (`Some(None)`: none), and, once it is in use, the
    /// change for the frame to tell the renderer (see [`TextureCache::take_pack_change`]).
    community_next: Option<Option<Arc<Pack>>>,
    community_changed: Option<Option<Arc<Pack>>>,
    /// The HD pack's keys to use from the next frame on (`Some(None)`: none), switched while
    /// the game runs.
    hd_next: Option<Option<Arc<HashSet<u64>>>>,
    /// Let go of every texture at the start of the next frame, to decode each anew as it is
    /// used (dumping was started: the textures in use are written too).
    forget_next: bool,
    /// Ids let go of all at once (a new pack, or dumping started), with the frame they were let
    /// go of in. The renderer is told at the next frame: a draw may still hold one in this
    /// frame, given just before the frame began while the draw's maps were being bound.
    retiring: Vec<(u64, Vec<u64>)>,
    /// Where every texture is written once as a picture, when textures are dumped.
    dump: Option<Arc<Dumper>>,
    /// Pictures that stand in for some textures, when there are any.
    replacements: Option<Arc<dyn Replacements>>,
    /// The frame being made and the replacements' generation as its first texture found it.
    /// They change from another thread at any moment (a controller picked up, a binding
    /// changed); a frame takes them as they were when it began, so a texture that earlier draws
    /// of the frame already use is never let go under them: the renderer lets a frame's
    /// evictions go before it draws any of the frame.
    seen: Option<(u64, Option<u64>)>,
}

/// Decodes every level of a texture, back to back, and finds which channels are painted.
fn decode_levels(key: &TextureKey, data: &[u8], palette: &[u8]) -> (Vec<u8>, PaintedMips) {
    let texels: usize = (0..key.levels).map(|l| (key.width >> l).max(1) as usize * (key.height >> l).max(1) as usize).sum();
    let mut rgba = Vec::with_capacity(4 * texels);
    let mut offset = 0usize;
    for level in 0..key.levels {
        let (w, h) = ((key.width >> level).max(1), (key.height >> level).max(1));
        let size = level_size(key.format, w, h) as usize;
        let src = data.get(offset..offset + size).unwrap_or(&[]);
        decode_level(key.format, w, h, src, palette, key.tlut >> 16, &mut rgba);
        offset += size;
    }
    let painted_mips = PaintedMips::of(&rgba, key.width, key.height, key.levels);
    (rgba, painted_mips)
}

/// Decodes every level of a texture for the renderer, repainted if it is one of `repaint`'s.
fn decode_upload(
    id: u64,
    key: &TextureKey,
    data: &[u8],
    palette: &[u8],
    hd: Option<HdCopy>,
    content: Option<u64>,
    repaint: Option<(&dyn Replacements, u64)>,
) -> TextureUpload {
    let (mut rgba, painted_mips) = decode_levels(key, data, palette);
    if let Some((replacements, content)) = repaint {
        replacements.repaint(content, key.width, key.height, key.levels, &mut rgba);
    }
    TextureUpload { id, width: key.width, height: key.height, levels: key.levels, painted_mips, rgba, hd, content }
}

type TextureLog = Option<std::sync::Mutex<(std::fs::File, HashSet<(u64, u32, bool)>)>>;

/// The file `SB4_TEX_LOG` names, opened the first time it is asked for.
fn texture_log() -> &'static TextureLog {
    static LOG: std::sync::OnceLock<TextureLog> = std::sync::OnceLock::new();
    LOG.get_or_init(|| {
        let path = std::env::var_os("SB4_TEX_LOG").filter(|path| !path.is_empty())?;
        Some(std::sync::Mutex::new((std::fs::File::create(path).ok()?, HashSet::new())))
    })
}

/// With `SB4_TEX_LOG=<file>`, every texture the game binds is written there once per way it is
/// read: the key the HD pack knows it by (or `-`), its format, size and levels, and `hd` when a
/// draw shows it as a picture or `exact` when one reads it as data (an indirect map, a depth
/// texture). For checking the pack builder's list of textures against the game's. With
/// `SB4_TEX_LOG_BYTES=<folder>` as well, the bytes of each one's largest level are written there
/// as the console stores them (`<key>.bin`), for finding where a texture the builder does not
/// list comes from (`sb4-hd-pack find`). Both are development aids for the pack builder. The
/// texture dump for people who make texture packs is another thing: the Dump textures setting,
/// which writes each texture as a picture under its Dolphin name (see [`Dumper`]).
fn log_texture(key: &TextureKey, content: Option<u64>, hd: bool, data: &[u8]) {
    use std::io::Write;
    let Some(log) = texture_log() else { return };
    let mut log = log.lock().unwrap();
    let named = content.unwrap_or(u64::from(key.address));
    if log.1.insert((named, key.format << 24 | key.width << 12 | key.height, hd)) {
        // (A paletted texture has no pack key: its dump is named by where it is in memory.)
        let (name, file) = match content {
            Some(k) => (format!("{k:016x}"), format!("{k:016x}.bin")),
            None => ("-".to_string(), format!("at-{:08x}-{}x{}.bin", key.address, key.width, key.height)),
        };
        let _ = writeln!(log.0, "{name} {} {} {} {} {}", key.format, key.width, key.height, key.levels, if hd { "hd" } else { "exact" });
        if let Some(folder) = std::env::var_os("SB4_TEX_LOG_BYTES").filter(|folder| !folder.is_empty()) {
            let base = data.get(..level_size(key.format, key.width, key.height) as usize).unwrap_or(data);
            let _ = std::fs::write(std::path::Path::new(&folder).join(file), base);
        }
    }
}

/// Whether textures with painted mip levels take the HD pack's copies made for them (see
/// `sb4_hd::painted_key`): unless `SB4_PAINTED_HD=0`.
fn painted_copies() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(sb4_hd::painted_switch)
}

/// Frames a texture may go unused before the renderer is told to drop it.
const KEEP_FRAMES: u64 = 600;

impl TextureCache {
    /// Uses the HD texture pack holding these keys, or none.
    pub fn set_hd_pack(&mut self, keys: Option<Arc<HashSet<u64>>>) {
        self.hd_pack = keys;
    }

    /// Works out the key the HD pack knows each texture by, whether or not its copies are shown:
    /// the renderer tells what a texture's surface is made of by it (see `sb4_hd::materials`).
    /// For the textures decoded from now on.
    pub fn set_material_keys(&mut self, wanted: bool) {
        self.material_keys = wanted;
    }

    /// The HD pack switched on (its keys) or off (`None`) while the game runs, from the next
    /// frame on: as for another texture pack, every texture is let go of at the start of the
    /// next frame and decided afresh as it is used, so a frame's textures are all with the
    /// pack or all without it.
    pub fn switch_hd_pack(&mut self, keys: Option<Arc<HashSet<u64>>>) {
        self.hd_next = Some(keys);
    }

    /// Uses the player's own texture pack (in Dolphin's format), or none, from the next frame
    /// on. A texture it has a file for shows that in place of the HD pack's copy; the others are
    /// as without it. Given while the game runs (another pack chosen, or the same read again),
    /// every texture is let go of at the start of the next frame and decided afresh as it is
    /// used: the frame's textures all come from one pack.
    pub fn set_community_pack(&mut self, pack: Option<Arc<Pack>>) {
        self.community_next = Some(pack);
    }

    /// The pack the textures of the frame being made were decided with, if it is another than
    /// the frame before's (`Some(None)`: none now). Taken once, for the frame to carry.
    pub fn take_pack_change(&mut self) -> Option<Option<Arc<Pack>>> {
        self.community_changed.take()
    }

    /// Writes every texture shown from now on to `dump`, once each, or stops doing so. Started
    /// while the game runs, the textures in use are decoded again from the next frame on, and
    /// so written too.
    pub fn set_texture_dump(&mut self, dump: Option<Arc<Dumper>>) {
        self.forget_next |= dump.is_some() && self.dump.is_none() && !self.entries.is_empty();
        self.dump = dump;
    }

    /// The name texture packs in Dolphin's format know a texture by, when a pack is used or
    /// textures are dumped. `palette` is palette memory from where the texture's own starts.
    fn dolphin_name(&self, key: &TextureKey, data: &[u8], palette: &[u8]) -> Option<TextureName> {
        if self.community.is_none() && self.dump.is_none() {
            return None;
        }
        let base = data.get(..level_size(key.format, key.width, key.height) as usize)?;
        sb4_hd::dolphin::texture_name(key.format, key.width, key.height, key.mipmapped, base, palette)
    }

    /// Repaints the textures `replacements` names, or none.
    pub fn set_replacements(&mut self, replacements: Option<Arc<dyn Replacements>>) {
        self.replacements = replacements;
    }

    /// The key the HD pack and the replacements know a texture by, when either is in use, or
    /// the materials are told by it (see [`TextureCache::set_material_keys`]).
    fn content_key(&self, key: &TextureKey, data: &[u8]) -> Option<u64> {
        // (The texture log names textures by it too, pack or no pack.)
        if self.hd_pack.is_none() && self.replacements.is_none() && !self.material_keys && texture_log().is_none() {
            return None;
        }
        // The pack keys paletted textures by the palette stored with them, which TMEM does not
        // keep apart; and the game has none.
        if is_paletted(key.format) {
            return None;
        }
        let base = data.get(..level_size(key.format, key.width, key.height) as usize)?;
        Some(sb4_hd::texture_key(key.format, key.width, key.height, base, None))
    }

    /// The renderer's id for this texture, decoding it into `uploads` if it is new or changed.
    /// `data` holds every mip level; `palette` the TLUT bytes for paletted formats. Where a pack
    /// has a picture for the texture that `copies` lets stand in, the id is that picture's.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve(
        &mut self,
        key: TextureKey,
        data: &[u8],
        palette: &[u8],
        copies: Copies,
        frame: u64,
        uploads: &mut Vec<TextureUpload>,
        evictions: &mut Vec<u64>,
    ) -> u64 {
        let replacements = self.replacements.clone();
        let generation = match self.seen {
            Some((seen, generation)) if seen == frame => generation,
            _ => {
                let generation = replacements.as_ref().map(|r| r.generation());
                self.seen = Some((frame, generation));
                self.retiring.retain(|(let_go, ids)| {
                    let keep = *let_go == frame;
                    if !keep {
                        evictions.extend(ids);
                    }
                    keep
                });
                // A new pack, from this frame's first texture on: every texture is decided
                // anew, and the ids of the ones before are let go of at the next frame.
                let mut forget = std::mem::take(&mut self.forget_next);
                if let Some(pack) = self.community_next.take() {
                    let same = match (&self.community, &pack) {
                        (Some(now), Some(next)) => Arc::ptr_eq(now, next),
                        (now, next) => now.is_none() && next.is_none(),
                    };
                    if !same {
                        self.community = pack.clone();
                        self.community_changed = Some(pack);
                        forget = true;
                    }
                }
                if let Some(keys) = self.hd_next.take() {
                    let same = match (&self.hd_pack, &keys) {
                        (Some(now), Some(next)) => Arc::ptr_eq(now, next),
                        (now, next) => now.is_none() && next.is_none(),
                    };
                    if !same {
                        self.hd_pack = keys;
                        forget = true;
                    }
                }
                if forget {
                    let ids: Vec<u64> = self.entries.drain().flat_map(|(_, e)| e.ids.into_iter().flatten()).collect();
                    if !ids.is_empty() {
                        self.retiring.push((frame, ids));
                    }
                }
                generation
            }
        };
        if let Some(e) = self.entries.get_mut(&key) {
            e.used = frame;
            log_texture(&key, e.content, copies != Copies::None, data);
            // A repainted texture is made again when what it should show has changed, and any
            // texture when the replacements have come to name it.
            let stale = e.generation != generation && {
                e.generation = generation;
                e.repainted || e.content.zip(replacements.as_deref()).is_some_and(|(k, r)| r.replaces(k))
            };
            let changed = stale
                || e.checked != frame && {
                    e.checked = frame;
                    hash_bytes(data, hash_bytes(palette, 0)) != e.hash
                };
            if !changed {
                let (variant, hd) = copies.pick(e.hd);
                if let Some(id) = e.ids[variant] {
                    return id;
                }
                self.next_id += 1;
                let id = self.next_id;
                e.ids[variant] = Some(id);
                let repaint = replacements.as_deref().zip(e.content.filter(|_| e.repainted));
                uploads.push(decode_upload(id, &key, data, palette, hd, e.content, repaint));
                return id;
            }
            evictions.extend(e.ids.iter().flatten());
            self.entries.remove(&key);
        }

        self.next_id += 1;
        let id = self.next_id;
        let hash = hash_bytes(data, hash_bytes(palette, 0));
        let (mut rgba, painted_mips) = decode_levels(&key, data, palette);
        let content = self.content_key(&key, data);
        log_texture(&key, content, copies != Copies::None, data);
        // Mip levels painted to change with distance are picked as the console picks them; a
        // larger copy has plain smaller copies there, so such textures keep their own, unless
        // the copy has a copy of each of their levels, which the renderer samples level for
        // level. A picture of the player's pack has one when its maker painted every level of
        // the texture (Dolphin's `_arb`, its levels in the file or its `_mip<n>` files; Dolphin
        // names a texture by its largest level, so one picture stands for every texture stored
        // with that level, whatever their smaller ones). The built pack holds one too, known by
        // every level the game uses (see `sb4_hd::painted_key`), unless `SB4_PAINTED_HD=0`.
        let name = self.dolphin_name(&key, data, palette);
        let in_community = self.community.as_ref().zip(name.as_ref()).and_then(|(pack, name)| pack.find(name));
        let each_level = |file: &u32| {
            let made = self.community.as_ref().and_then(|pack| pack.file(*file)).map_or(0, |f| if f.arbitrary_mips { f.made_levels } else { 0 });
            made >= u32::from(key.levels).max(1)
        };
        let community = in_community.filter(|file| !painted_mips.any() || each_level(file));
        // A dump is of the game's textures: one the player's pack already has a picture for is
        // left out (as Dolphin leaves it out), and a repainted one is written as the game has it.
        if let (Some(dump), Some(name), None) = (&self.dump, &name, in_community) {
            dump.texture(name, key.width, key.height, key.levels, painted_mips.any(), &rgba);
        }
        let in_pack = |k: &u64| self.hd_pack.as_ref().is_some_and(|pack| pack.contains(k));
        let built = if !painted_mips.any() {
            content.filter(in_pack)
        } else if painted_copies() {
            content.map(|k| sb4_hd::painted_key(k, data)).filter(in_pack)
        } else {
            None
        };
        // The player's pack comes first; what it lacks keeps the built pack's copy. (For a
        // texture with painted levels, the one the built pack knows it by is its painted copy's.)
        let known_as = if painted_mips.any() { built } else { content };
        let hd_copy = community.map(|file| HdCopy::Community { file, content: known_as, fall_back: true }).or(built.map(HdCopy::Built));
        let repainted = content.zip(replacements.as_deref()).filter(|(k, r)| r.replaces(*k)).is_some_and(|(k, r)| {
            r.repaint(k, key.width, key.height, key.levels, &mut rgba);
            true
        });
        let (variant, hd) = copies.pick(hd_copy);
        let mut ids = [None; 3];
        ids[variant] = Some(id);
        uploads.push(TextureUpload { id, width: key.width, height: key.height, levels: key.levels, painted_mips, rgba, hd, content });
        self.entries.insert(key, Entry { hash, ids, hd: hd_copy, content, repainted, generation, checked: frame, used: frame });
        id
    }

    /// Forgets textures not used for a while, listing their ids in `evictions`.
    pub fn sweep(&mut self, frame: u64, evictions: &mut Vec<u64>) {
        self.entries.retain(|_, e| {
            let keep = frame.saturating_sub(e.used) < KEEP_FRAMES;
            if !keep {
                evictions.extend(e.ids.iter().flatten());
            }
            keep
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb5a3_has_two_encodings() {
        assert_eq!(rgb5a3(0xFFFF), [255, 255, 255, 255]);
        assert_eq!(rgb5a3(0x7F00), [255, 0, 0, 255]);
        assert_eq!(rgb5a3(0x0000), [0, 0, 0, 0]);
    }

    #[test]
    fn sixteen_bit_blocks_are_decoded_whole_or_texel_by_texel_alike() {
        // 8×8 is two blocks across and down, all whole; 6×5 has partial blocks at its edges.
        for (fmt, convert) in [(format::RGB565, rgb565 as fn(u16) -> [u8; 4]), (format::RGB5A3, rgb5a3), (format::IA8, ia8)] {
            for (w, h) in [(8usize, 8usize), (6, 5)] {
                let blocks = w.div_ceil(4) * h.div_ceil(4);
                let src: Vec<u8> = (0..blocks * 32).map(|i| (i as u32).wrapping_mul(2654435761).to_le_bytes()[2]).collect();
                let mut out = Vec::new();
                decode_level(fmt, w as u32, h as u32, &src, &[], 0, &mut out);
                for y in 0..h {
                    for x in 0..w {
                        let at = ((y / 4) * w.div_ceil(4) + x / 4) * 32 + ((y % 4) * 4 + x % 4) * 2;
                        let expected = convert(u16::from_be_bytes([src[at], src[at + 1]]));
                        assert_eq!(out[(y * w + x) * 4..(y * w + x) * 4 + 4], expected, "format {fmt} {w}x{h} at {x},{y}");
                    }
                }
            }
        }
    }

    /// Every format's whole blocks, written a row at a time, give what decoding each texel
    /// apart gives: at sizes of whole blocks and of part blocks, with a full palette and with
    /// one too short for some indices (those are see-through black).
    #[test]
    fn whole_blocks_are_decoded_as_texel_by_texel() {
        let formats = [
            format::I4,
            format::I8,
            format::IA4,
            format::IA8,
            format::RGB565,
            format::RGB5A3,
            format::RGBA8,
            format::C4,
            format::C8,
            format::C14X2,
            format::CMPR,
        ];
        let bytes = |n: usize, salt: u32| -> Vec<u8> { (0..n as u32).map(|i| (i ^ salt).wrapping_mul(2654435761).to_le_bytes()[3]).collect() };
        for fmt in formats {
            for (w, h) in [(16u32, 16u32), (8, 8), (24, 8), (13, 6), (5, 3), (32, 4), (64, 8)] {
                let src = bytes(level_size(fmt, w, h) as usize, fmt);
                for palette in [bytes(2 * 16384, 7), bytes(40, 9)] {
                    for tlut_format in 0..3 {
                        let (mut fast, mut slow) = (Vec::new(), Vec::new());
                        decode_level(fmt, w, h, &src, &palette, tlut_format, &mut fast);
                        decode_level_with(fmt, w, h, &src, &palette, tlut_format, &mut slow, true);
                        assert!(fast == slow, "format {fmt} {w}x{h}, palette of {}, TLUT format {tlut_format}", palette.len());
                    }
                }
            }
        }
    }

    #[test]
    fn i8_blocks_are_tiled() {
        // A 16×4 I8 texture is two 8×4 blocks side by side.
        let mut src = vec![0u8; 64];
        src[0] = 10; // block 0, (0,0)
        src[32 + 9] = 20; // block 1, (1,1) → texel (9,1)
        let mut out = Vec::new();
        decode_level(format::I8, 16, 4, &src, &[], 0, &mut out);
        assert_eq!(out[0], 10);
        assert_eq!(out[(16 + 9) * 4], 20);
    }

    #[test]
    fn copies_written_to_memory_read_back_as_they_were() {
        use crate::frame::copy_format as c;
        // An odd size, so that the last blocks of every layout are part empty.
        let (w, h) = (13u32, 6u32);
        for copy in [c::R4, c::R8, c::RA4, c::RA8, c::RGB565, c::RGB5A3, c::RGBA8, c::A8, c::G8, c::RG8, c::GB8] {
            let fmt = copy_texture_format(copy).unwrap();
            // Bytes of every kind, as some texture in memory has them...
            let size = level_size(fmt, w, h) as usize;
            let mut stored: Vec<u8> = (0..size).map(|i| (i * 37 + 11) as u8).collect();
            if fmt == format::RGB5A3 {
                // But for RGB5A3 with three bits of alpha all set, which reads as opaque: a copy
                // stores an opaque pixel in the form that has five bits a channel.
                stored.chunks_exact_mut(2).filter(|texel| texel[0] & 0xF0 == 0x70).for_each(|texel| texel[0] |= 0x80);
            }
            // ...read as a texture, and that written back: the same texels again.
            let mut texels = Vec::new();
            decode_level(fmt, w, h, &stored, &[], 0, &mut texels);
            let written = encode_level(fmt, w, h, &texels).unwrap();
            assert_eq!(written.len(), size, "format {fmt:x}");
            let mut again = Vec::new();
            decode_level(fmt, w, h, &written, &[], 0, &mut again);
            assert_eq!(again, texels, "format {fmt:x}");
        }
        // Where every byte is a texel, the bytes themselves come back.
        let stored: Vec<u8> = (0..64).map(|i| i * 4 + 1).collect();
        let mut texels = Vec::new();
        decode_level(format::IA8, 8, 4, &stored, &[], 0, &mut texels);
        assert_eq!(encode_level(format::IA8, 8, 4, &texels).unwrap(), stored);
        // A value between two a format can hold goes to the nearer: 0x7F is nearer 0x77 than 0x88.
        assert_eq!(encode_level(format::I4, 2, 1, &[0x7F, 0, 0, 0, 0x80, 0, 0, 0]).unwrap()[0], 0x78);
        // RGB5A3 keeps full alpha in its opaque form, with five bits a channel.
        assert_eq!(encode_level(format::RGB5A3, 1, 1, &[255, 0, 132, 250]).unwrap()[..2], [0xFC, 0x10]);
        assert_eq!(encode_level(format::RGB5A3, 1, 1, &[255, 0, 136, 109]).unwrap()[..2], [0x3F, 0x08]);
        // Not what a copy is stored in.
        assert!(encode_level(format::CMPR, 8, 8, &[0; 256]).is_none());
        assert!(encode_level(format::I8, 8, 8, &[0; 16]).is_none());
    }

    #[test]
    fn rgba8_splits_ar_and_gb() {
        let mut src = vec![0u8; 64];
        src[0] = 0x11; // A
        src[1] = 0x22; // R
        src[32] = 0x33; // G
        src[33] = 0x44; // B
        let mut out = Vec::new();
        decode_level(format::RGBA8, 4, 4, &src, &[], 0, &mut out);
        assert_eq!(&out[..4], &[0x22, 0x33, 0x44, 0x11]);
    }

    #[test]
    fn cmpr_uses_the_dxt1_palette() {
        // One 8×8 block; first sub-block all white (index 0), others black.
        let mut src = vec![0u8; 32];
        src[0..2].copy_from_slice(&0xFFFFu16.to_be_bytes());
        let mut out = Vec::new();
        decode_level(format::CMPR, 8, 8, &src, &[], 0, &mut out);
        assert_eq!(&out[..4], &[255, 255, 255, 255]);
        // Texel (4,0) is in sub-block 1: c0 == c1 == 0, index 0 → black, opaque.
        assert_eq!(&out[16..20], &[0, 0, 0, 255]);
        // Red and blue, red first: indices 0–3 along the first row, blended in eighths.
        src[0..2].copy_from_slice(&0xF800u16.to_be_bytes());
        src[2..4].copy_from_slice(&0x001Fu16.to_be_bytes());
        src[4] = 0b00_01_10_11;
        out.clear();
        decode_level(format::CMPR, 8, 8, &src, &[], 0, &mut out);
        assert_eq!(&out[..16], &[255, 0, 0, 255, 0, 0, 255, 255, 159, 0, 95, 255, 95, 0, 159, 255]);
        // Blue first: the third is half-way, and the see-through one keeps that colour.
        src.copy_within(0..2, 8);
        src.copy_within(2..4, 0);
        src.copy_within(8..10, 2);
        src[8..10].fill(0);
        out.clear();
        decode_level(format::CMPR, 8, 8, &src, &[], 0, &mut out);
        assert_eq!(&out[8..16], &[127, 0, 127, 255, 127, 0, 127, 0]);
    }

    #[test]
    fn mips_painted_to_fade_are_told_from_smaller_copies() {
        // 4×4, 2×2 and 1×1 levels, each one colour.
        let levels = |colors: [[u8; 4]; 3]| [vec![colors[0]; 16], vec![colors[1]; 4], vec![colors[2]; 1]].concat().concat();
        let of = |colors| PaintedMips::of(&levels(colors), 4, 4, 3);
        assert_eq!(of([[90, 80, 70, 255], [92, 79, 70, 255], [88, 84, 66, 250]]), PaintedMips::default());
        // A fade that only the smallest level shows.
        assert_eq!(of([[90, 80, 70, 255], [90, 80, 70, 250], [91, 80, 70, 140]]), PaintedMips { color: false, alpha: true });
        assert_eq!(of([[40; 4], [60; 4], [200; 4]]), PaintedMips { color: true, alpha: true });
        // No smaller levels: nothing to paint.
        assert_eq!(PaintedMips::of(&[10; 64], 4, 4, 1), PaintedMips::default());
    }

    #[test]
    fn paletted_textures_use_the_tlut() {
        let src = vec![0x10u8; 32]; // C4: every texel index 1 or 0
        let mut palette = vec![0u8; 32];
        palette[2..4].copy_from_slice(&0xF800u16.to_be_bytes()); // entry 1: red (RGB565)
        let mut out = Vec::new();
        decode_level(format::C4, 8, 8, &src, &palette, 1, &mut out);
        assert_eq!(&out[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn cache_reuses_unchanged_textures() {
        let mut cache = TextureCache::default();
        let key = TextureKey { address: 0x1000, width: 4, height: 4, format: format::I8, levels: 1, mipmapped: false, tlut: 0 };
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        let data = vec![1u8; 32];
        let a = cache.resolve(key, &data, &[], Copies::None, 1, &mut up, &mut ev);
        let b = cache.resolve(key, &data, &[], Copies::None, 2, &mut up, &mut ev);
        assert_eq!((a, up.len()), (b, 1));
        let changed = vec![2u8; 32];
        let c = cache.resolve(key, &changed, &[], Copies::None, 3, &mut up, &mut ev);
        assert_ne!(a, c);
        assert_eq!(ev, vec![a]);
    }

    /// Paints every texel of the textures it is given the key of with its generation. Until
    /// its generation is 7 it names no texture (it is still reading its pictures).
    struct Painter {
        key: u64,
        generation: std::sync::atomic::AtomicU64,
    }

    impl Replacements for Painter {
        fn generation(&self) -> u64 {
            self.generation.load(std::sync::atomic::Ordering::Relaxed)
        }

        fn replaces(&self, key: u64) -> bool {
            key == self.key && self.generation() >= 7
        }

        fn repaint(&self, _key: u64, _width: u32, _height: u32, _levels: u32, rgba: &mut [u8]) {
            rgba.fill(self.generation() as u8);
        }
    }

    #[test]
    fn a_replaced_texture_is_repainted_and_made_again_when_its_picture_changes() {
        let key = TextureKey { address: 0x1000, width: 4, height: 4, format: format::I8, levels: 1, mipmapped: false, tlut: 0 };
        let other = TextureKey { address: 0x2000, ..key };
        let (data, plain) = (vec![1u8; 32], vec![9u8; 32]);
        let content = sb4_hd::texture_key(format::I8, 4, 4, &data, None);
        let painter = Arc::new(Painter { key: content, generation: 0.into() });
        let mut cache = TextureCache::default();
        cache.set_replacements(Some(painter.clone()));
        // The HD pack has a copy too: both the original and the copy's stand-in are repainted.
        cache.set_hd_pack(Some(Arc::new(HashSet::from([content]))));
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        // Uploaded before the replacements were ready, the texture is the game's own; once they
        // are, it is made again, from the next frame: the frame that already draws with it
        // keeps it.
        let early = cache.resolve(key, &data, &[], Copies::None, 1, &mut up, &mut ev);
        assert!(up[0].rgba.iter().all(|&b| b == 1));
        painter.generation.store(7, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(cache.resolve(key, &data, &[], Copies::None, 1, &mut up, &mut ev), early);
        assert_eq!((up.len(), ev.len()), (1, 0), "nothing a draw of this frame uses is let go");
        let exact = cache.resolve(key, &data, &[], Copies::None, 2, &mut up, &mut ev);
        assert_ne!(exact, early);
        assert_eq!(std::mem::take(&mut ev), vec![early]);
        up.remove(0);
        let hd = cache.resolve(key, &data, &[], Copies::All, 2, &mut up, &mut ev);
        let untouched = cache.resolve(other, &plain, &[], Copies::None, 2, &mut up, &mut ev);
        assert_eq!(up.len(), 3);
        assert!(up[0].rgba.iter().all(|&b| b == 7) && up[1].rgba.iter().all(|&b| b == 7));
        assert_eq!((up[0].hd, up[1].hd), (None, Some(HdCopy::Built(content))));
        assert!(up[2].rgba.iter().all(|&b| b == 9), "another texture is left as the game made it");
        // Nothing changed: the same ids, nothing uploaded.
        assert_eq!(cache.resolve(key, &data, &[], Copies::None, 3, &mut up, &mut ev), exact);
        assert_eq!(cache.resolve(key, &data, &[], Copies::All, 3, &mut up, &mut ev), hd);
        assert_eq!((up.len(), ev.len()), (3, 0));
        // The picture changes while a frame is being made: that frame keeps what it has, and the
        // next makes the texture again.
        painter.generation.store(8, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(cache.resolve(key, &data, &[], Copies::None, 3, &mut up, &mut ev), exact);
        assert_eq!((up.len(), ev.len()), (3, 0));
        let again = cache.resolve(key, &data, &[], Copies::None, 4, &mut up, &mut ev);
        assert_ne!(again, exact);
        assert_eq!(ev, vec![exact, hd]);
        assert!(up[3].rgba.iter().all(|&b| b == 8));
        assert_eq!(cache.resolve(other, &plain, &[], Copies::None, 4, &mut up, &mut ev), untouched);
        assert_eq!(up.len(), 4);
        // Without replacements the texture is the game's own.
        let mut plain_cache = TextureCache::default();
        plain_cache.resolve(key, &data, &[], Copies::None, 1, &mut up, &mut ev);
        assert!(up[4].rgba.iter().all(|&b| b == 1));
    }

    /// A folder for a test's files, empty.
    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-gx-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The name a pack in Dolphin's format has for a texture of the given bytes.
    fn dolphin_name(key: &TextureKey, data: &[u8], palette: &[u8]) -> TextureName {
        let base = &data[..level_size(key.format, key.width, key.height) as usize];
        sb4_hd::dolphin::texture_name(key.format, key.width, key.height, key.mipmapped, base, palette).unwrap()
    }

    #[test]
    fn the_players_pack_comes_before_the_built_one_and_the_rest_is_as_without_it() {
        let dir = temp("precedence");
        let key = |address: u32| TextureKey { address, width: 8, height: 4, format: format::I8, levels: 1, mipmapped: false, tlut: 0 };
        // Three textures: `both` is in both packs, `built` only in the HD pack, `theirs` only
        // in the player's.
        let (both, built, theirs, neither) = (vec![1u8; 32], vec![2u8; 32], vec![3u8; 32], vec![4u8; 32]);
        let content = |data: &[u8]| sb4_hd::texture_key(format::I8, 8, 4, data, None);
        let picture = |data: &[u8]| {
            let name = dolphin_name(&key(0), data, &[]).full();
            sb4_hd::community::write_png(&dir.join(format!("{name}.png")), 16, 8, &[9; 16 * 8 * 4]).unwrap();
        };
        picture(&both);
        picture(&theirs);
        let pack = Arc::new(Pack::scan(&dir));
        assert_eq!(pack.len(), 2);
        let mut cache = TextureCache::default();
        cache.set_hd_pack(Some(Arc::new(HashSet::from([content(&both), content(&built)]))));
        cache.set_community_pack(Some(pack.clone()));
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        let file_of = |data: &[u8]| pack.find(&dolphin_name(&key(0), data, &[])).unwrap();
        cache.resolve(key(0x1000), &both, &[], Copies::All, 1, &mut up, &mut ev);
        cache.resolve(key(0x2000), &built, &[], Copies::All, 1, &mut up, &mut ev);
        cache.resolve(key(0x3000), &theirs, &[], Copies::All, 1, &mut up, &mut ev);
        cache.resolve(key(0x4000), &neither, &[], Copies::All, 1, &mut up, &mut ev);
        assert_eq!(
            up.iter().map(|u| u.hd).collect::<Vec<_>>(),
            vec![
                Some(HdCopy::Community { file: file_of(&both), content: Some(content(&both)), fall_back: true }),
                Some(HdCopy::Built(content(&built))),
                Some(HdCopy::Community { file: file_of(&theirs), content: Some(content(&theirs)), fall_back: true }),
                None,
            ]
        );
        // Read as data (an indirect map, a depth texture), a texture is the game's own bytes,
        // whichever pack has a picture for it.
        let exact = cache.resolve(key(0x1000), &both, &[], Copies::None, 1, &mut up, &mut ev);
        assert_eq!(up.last().map(|u| (u.id, u.hd)), Some((exact, None)));
        // Read without smoothing it is the player's picture still, but never a built copy: also
        // not where the picture is refused, which the copy for smoothed draws falls back to.
        let smoothed = up[0].id;
        let unsmoothed = cache.resolve(key(0x1000), &both, &[], Copies::Players, 1, &mut up, &mut ev);
        assert_ne!(unsmoothed, smoothed);
        assert_eq!(up.last().map(|u| (u.id, u.hd)), Some((unsmoothed, Some(HdCopy::Community { file: file_of(&both), content: Some(content(&both)), fall_back: false }))));
        let count = up.len();
        assert_eq!(cache.resolve(key(0x1000), &both, &[], Copies::Players, 1, &mut up, &mut ev), unsmoothed);
        assert_eq!(cache.resolve(key(0x1000), &both, &[], Copies::All, 1, &mut up, &mut ev), smoothed);
        assert_eq!(up.len(), count);
        cache.resolve(key(0x2000), &built, &[], Copies::Players, 1, &mut up, &mut ev);
        assert_eq!(up.last().unwrap().hd, None);
        // A texture sampled with a mipmap filter has another name. The pack has a picture for the
        // name without, and the texture is shown with it all the same: it would otherwise be
        // the player's picture in one model and the built pack's copy in another. A texture
        // the pack has no picture for under either name keeps the built pack's copy.
        let mipmapped = TextureKey { mipmapped: true, ..key(0x5000) };
        cache.resolve(mipmapped, &both, &[], Copies::All, 1, &mut up, &mut ev);
        assert_eq!(up.last().unwrap().hd, Some(HdCopy::Community { file: file_of(&both), content: Some(content(&both)), fall_back: true }));
        cache.resolve(TextureKey { mipmapped: true, ..key(0x6000) }, &built, &[], Copies::All, 1, &mut up, &mut ev);
        assert_eq!(up.last().unwrap().hd, Some(HdCopy::Built(content(&built))));
        // Without the built pack the player's is used all the same, and nothing else changes.
        let mut cache = TextureCache::default();
        cache.set_community_pack(Some(pack.clone()));
        up.clear();
        cache.resolve(key(0x1000), &both, &[], Copies::All, 1, &mut up, &mut ev);
        cache.resolve(key(0x2000), &built, &[], Copies::All, 1, &mut up, &mut ev);
        assert_eq!(up.iter().map(|u| u.hd).collect::<Vec<_>>(), vec![Some(HdCopy::Community { file: file_of(&both), content: None, fall_back: true }), None]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pack_given_while_the_game_runs_takes_over_at_the_next_frame() {
        let dir = temp("pack-swap");
        let key = |address: u32| TextureKey { address, width: 8, height: 4, format: format::I8, levels: 1, mipmapped: false, tlut: 0 };
        let data = [7u8; 32];
        let name = dolphin_name(&key(0x1000), &data, &[]);
        sb4_hd::community::write_png(&dir.join(format!("{}.png", name.full())), 16, 8, &[9; 16 * 8 * 4]).unwrap();
        let pack = Arc::new(Pack::scan(&dir));
        let mut cache = TextureCache::default();
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        let first = cache.resolve(key(0x1000), &data, &[], Copies::All, 1, &mut up, &mut ev);
        assert_eq!(up[0].hd, None);
        assert!(cache.take_pack_change().is_none(), "no pack, as before");
        // Given in the middle of frame 1: the rest of frame 1 is as before.
        cache.set_community_pack(Some(pack.clone()));
        assert_eq!(cache.resolve(key(0x1000), &data, &[], Copies::All, 1, &mut up, &mut ev), first);
        assert!(ev.is_empty() && cache.take_pack_change().is_none());
        // Frame 2 decides every texture anew with the pack, and says so once. The id decided
        // before is let go of at frame 3, not 2: a draw of frame 2 may have been given it.
        up.clear();
        let second = cache.resolve(key(0x1000), &data, &[], Copies::All, 2, &mut up, &mut ev);
        assert_ne!(second, first);
        assert!(ev.is_empty());
        assert!(matches!(up[0].hd, Some(HdCopy::Community { .. })));
        assert!(cache.take_pack_change().is_some_and(|p| p.is_some_and(|p| Arc::ptr_eq(&p, &pack))));
        assert!(cache.take_pack_change().is_none());
        // The same pack again changes nothing; read again (another pack), it all goes again.
        cache.set_community_pack(Some(pack.clone()));
        assert_eq!(cache.resolve(key(0x1000), &data, &[], Copies::All, 3, &mut up, &mut ev), second);
        assert_eq!(ev, vec![first]);
        assert!(cache.take_pack_change().is_none());
        cache.set_community_pack(None);
        (up.clear(), ev.clear());
        cache.resolve(key(0x1000), &data, &[], Copies::All, 4, &mut up, &mut ev);
        assert_eq!((ev.clone(), up[0].hd), (vec![], None));
        assert!(cache.take_pack_change().is_some_and(|p| p.is_none()));
        cache.resolve(key(0x1000), &data, &[], Copies::All, 5, &mut up, &mut ev);
        assert_eq!(ev, vec![second]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn painted_mip_levels_keep_the_games_own_whichever_pack_has_a_copy() {
        let dir = temp("painted");
        // 8x8 and 4x4 levels of I8: the smaller one much brighter than a smaller copy would be.
        let key = TextureKey { address: 0x1000, width: 8, height: 8, format: format::I8, levels: 2, mipmapped: true, tlut: 0 };
        let painted = [vec![10u8; 64], vec![200u8; 32]].concat();
        let plain = [vec![10u8; 64], vec![10u8; 32]].concat();
        for data in [&painted, &plain] {
            let name = dolphin_name(&key, data, &[]).full();
            sb4_hd::community::write_png(&dir.join(format!("{name}_arb.png")), 16, 16, &[9; 1024]).unwrap();
        }
        let mut cache = TextureCache::default();
        cache.set_community_pack(Some(Arc::new(Pack::scan(&dir))));
        cache.set_hd_pack(Some(Arc::new(HashSet::from([sb4_hd::texture_key(format::I8, 8, 8, &painted[..64], None)]))));
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        cache.resolve(key, &painted, &[], Copies::All, 1, &mut up, &mut ev);
        assert!(up[0].painted_mips.any());
        assert_eq!(up[0].hd, None, "the picture has one level, the texture two painted ones");
        // The same largest level with plain smaller levels takes the pack's picture. (Both have
        // the one name: a texture is named by its largest level.)
        cache.resolve(TextureKey { address: 0x2000, ..key }, &plain, &[], Copies::All, 1, &mut up, &mut ev);
        assert!(matches!(up[1].hd, Some(HdCopy::Community { .. })));
        // Its maker painted its smaller level too (`_mip1`): now the painted texture takes it,
        // with nothing of the built pack's to fall back on (its copy there is not one of each
        // level).
        let name = dolphin_name(&key, &painted, &[]).full();
        sb4_hd::community::write_png(&dir.join(format!("{name}_arb_mip1.png")), 8, 8, &[250; 256]).unwrap();
        let mut cache = TextureCache::default();
        let pack = Arc::new(Pack::scan(&dir));
        let file = pack.find(&dolphin_name(&key, &painted, &[])).unwrap();
        assert_eq!(pack.file(file).unwrap().made_levels, 2);
        cache.set_community_pack(Some(pack));
        cache.set_hd_pack(Some(Arc::new(HashSet::from([sb4_hd::texture_key(format::I8, 8, 8, &painted[..64], None)]))));
        let mut up = Vec::new();
        cache.resolve(key, &painted, &[], Copies::All, 1, &mut up, &mut ev);
        assert_eq!(up[0].hd, Some(HdCopy::Community { file, content: None, fall_back: true }));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_paletted_texture_is_found_by_its_palette_too() {
        let dir = temp("palette");
        // C4, every texel index 1 or 2; the palette is the sixteen entries the game loaded.
        let key = TextureKey { address: 0x1000, width: 8, height: 8, format: format::C4, levels: 1, mipmapped: false, tlut: 1 << 16 };
        let data = vec![0x12u8; 32];
        let red: Vec<u8> = (0..16).flat_map(|_| 0xF800u16.to_be_bytes()).collect();
        let blue: Vec<u8> = (0..16).flat_map(|_| 0x001Fu16.to_be_bytes()).collect();
        let name = dolphin_name(&key, &data, &red);
        assert!(name.tlut.is_some());
        sb4_hd::community::write_png(&dir.join(format!("{}.png", name.full())), 16, 16, &[9; 1024]).unwrap();
        let pack = Arc::new(Pack::scan(&dir));
        let mut cache = TextureCache::default();
        cache.set_community_pack(Some(pack.clone()));
        // The built pack has no paletted textures; its keys do not matter here.
        cache.set_hd_pack(Some(Arc::new(HashSet::new())));
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        cache.resolve(key, &data, &red, Copies::All, 1, &mut up, &mut ev);
        assert_eq!(up[0].hd, Some(HdCopy::Community { file: 0, content: None, fall_back: true }));
        // The same texels with another palette are another texture, which the pack lacks...
        cache.resolve(TextureKey { address: 0x2000, ..key }, &data, &blue, Copies::All, 1, &mut up, &mut ev);
        assert_eq!(up[1].hd, None);
        // ...unless the pack names a picture for any palette.
        let any = dolphin_name(&key, &data, &blue).any_tlut();
        sb4_hd::community::write_png(&dir.join(format!("{any}.png")), 16, 16, &[9; 1024]).unwrap();
        let mut cache = TextureCache::default();
        cache.set_community_pack(Some(Arc::new(Pack::scan(&dir))));
        up.clear();
        cache.resolve(key, &data, &red, Copies::All, 1, &mut up, &mut ev);
        cache.resolve(TextureKey { address: 0x2000, ..key }, &data, &blue, Copies::All, 1, &mut up, &mut ev);
        assert!(matches!(up[0].hd, Some(HdCopy::Community { .. })) && matches!(up[1].hd, Some(HdCopy::Community { .. })));
        assert_ne!(up[0].hd, up[1].hd, "the exact name comes before the one for any palette");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn textures_are_dumped_once_under_the_names_a_pack_needs() {
        let (dir, pack_dir) = (temp("dump"), temp("dump-pack"));
        let key = |address: u32| TextureKey { address, width: 8, height: 4, format: format::I8, levels: 1, mipmapped: false, tlut: 0 };
        let (shown, replaced) = (vec![7u8; 32], vec![8u8; 32]);
        let replaced_name = dolphin_name(&key(0), &replaced, &[]).full();
        sb4_hd::community::write_png(&pack_dir.join(format!("{replaced_name}.png")), 16, 8, &[9; 512]).unwrap();
        let dump = Dumper::start(&dir).unwrap();
        let mut cache = TextureCache::default();
        cache.set_texture_dump(Some(dump.clone()));
        cache.set_community_pack(Some(Arc::new(Pack::scan(&pack_dir))));
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        cache.resolve(key(0x1000), &shown, &[], Copies::All, 1, &mut up, &mut ev);
        // The same bytes somewhere else in memory, and a texture the pack already replaces.
        cache.resolve(key(0x2000), &shown, &[], Copies::None, 1, &mut up, &mut ev);
        cache.resolve(key(0x3000), &replaced, &[], Copies::All, 1, &mut up, &mut ev);
        for _ in 0..500 {
            if dump.counts().0 >= 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(dump.counts(), (1, 0));
        let file = dir.join(format!("{}.png", dolphin_name(&key(0), &shown, &[]).full()));
        let picture = sb4_hd::community::read_png(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!((picture.width, picture.height), (8, 4));
        assert_eq!(picture.levels[0], up[0].rgba, "the picture is the texture as the game decodes it");
        // Painted over at twice the size and put in a pack folder, it takes the texture's place.
        let mut cache = TextureCache::default();
        cache.set_community_pack(Some(Arc::new(Pack::scan(&dir))));
        up.clear();
        cache.resolve(key(0x1000), &shown, &[], Copies::All, 1, &mut up, &mut ev);
        assert_eq!(up[0].hd, Some(HdCopy::Community { file: 0, content: None, fall_back: true }));
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&pack_dir).unwrap();
    }

    #[test]
    fn dumping_started_while_the_game_runs_writes_the_textures_in_use_too() {
        let dir = temp("dump-late");
        let key = |address: u32| TextureKey { address, width: 8, height: 4, format: format::I8, levels: 1, mipmapped: false, tlut: 0 };
        let shown = vec![5u8; 32];
        let mut cache = TextureCache::default();
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        let first = cache.resolve(key(0x1000), &shown, &[], Copies::All, 1, &mut up, &mut ev);
        let dump = Dumper::start(&dir).unwrap();
        cache.set_texture_dump(Some(dump.clone()));
        // The rest of the frame keeps the texture; the next decodes it again, and the one after
        // lets the old id go.
        assert_eq!(cache.resolve(key(0x1000), &shown, &[], Copies::All, 1, &mut up, &mut ev), first);
        assert!(ev.is_empty());
        assert_ne!(cache.resolve(key(0x1000), &shown, &[], Copies::All, 2, &mut up, &mut ev), first);
        assert!(ev.is_empty());
        cache.resolve(key(0x1000), &shown, &[], Copies::All, 3, &mut up, &mut ev);
        assert_eq!(ev, vec![first]);
        for _ in 0..500 {
            if dump.counts().0 >= 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(dump.counts(), (1, 0), "written once it was decoded again");
        // Started again (already dumping), nothing more is let go.
        cache.set_texture_dump(Some(dump));
        ev.clear();
        cache.resolve(key(0x1000), &shown, &[], Copies::All, 4, &mut up, &mut ev);
        cache.resolve(key(0x1000), &shown, &[], Copies::All, 5, &mut up, &mut ev);
        assert!(ev.is_empty());
        drop(cache);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hd_copies_have_their_own_id() {
        let key = TextureKey { address: 0x1000, width: 4, height: 4, format: format::I8, levels: 1, mipmapped: false, tlut: 0 };
        let data = vec![1u8; 32];
        let hd_key = sb4_hd::texture_key(format::I8, 4, 4, &data, None);
        let mut cache = TextureCache::default();
        cache.set_hd_pack(Some(Arc::new(HashSet::from([hd_key]))));
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        // The same texture as an indirect map (exact) and as a colour map (HD) in one frame.
        let exact = cache.resolve(key, &data, &[], Copies::None, 1, &mut up, &mut ev);
        let hd = cache.resolve(key, &data, &[], Copies::All, 1, &mut up, &mut ev);
        assert_ne!(exact, hd);
        assert_eq!(up.iter().map(|u| u.hd).collect::<Vec<_>>(), vec![None, Some(HdCopy::Built(hd_key))]);
        assert_eq!(up[1].rgba, up[0].rgba, "the HD upload carries the original to show until loaded");
        assert_eq!(cache.resolve(key, &data, &[], Copies::All, 2, &mut up, &mut ev), hd);
        // Changed bytes drop both; a texture the pack lacks gets no HD id.
        let other = cache.resolve(key, &[2u8; 32], &[], Copies::All, 3, &mut up, &mut ev);
        assert_eq!(ev, vec![exact, hd]);
        assert_eq!(up.last().map(|u| (u.id, u.hd)), Some((other, None)));
        assert_eq!(cache.resolve(key, &[2u8; 32], &[], Copies::None, 3, &mut up, &mut ev), other);
    }

    #[test]
    fn the_hd_pack_switched_off_and_on_takes_effect_at_the_next_frame() {
        let key = TextureKey { address: 0x1000, width: 4, height: 4, format: format::I8, levels: 1, mipmapped: false, tlut: 0 };
        let data = vec![1u8; 32];
        let keys = Arc::new(HashSet::from([sb4_hd::texture_key(format::I8, 4, 4, &data, None)]));
        let mut cache = TextureCache::default();
        cache.set_hd_pack(Some(keys.clone()));
        let (mut up, mut ev) = (Vec::new(), Vec::new());
        let with = cache.resolve(key, &data, &[], Copies::All, 1, &mut up, &mut ev);
        assert!(up.last().is_some_and(|u| u.hd.is_some()));
        // Off: the rest of this frame keeps the copy; the next frame decides afresh, without it.
        cache.switch_hd_pack(None);
        assert_eq!(cache.resolve(key, &data, &[], Copies::All, 1, &mut up, &mut ev), with);
        up.clear();
        let without = cache.resolve(key, &data, &[], Copies::All, 2, &mut up, &mut ev);
        assert_ne!(without, with);
        assert_eq!(up.iter().map(|u| u.hd).collect::<Vec<_>>(), vec![None]);
        // The ids of before are let go of a frame later, as for another texture pack.
        assert!(ev.is_empty());
        cache.resolve(key, &data, &[], Copies::All, 3, &mut up, &mut ev);
        assert_eq!(ev, vec![with]);
        // On again: a copy again. The same keys given twice change nothing.
        cache.switch_hd_pack(Some(keys.clone()));
        up.clear();
        let again = cache.resolve(key, &data, &[], Copies::All, 4, &mut up, &mut ev);
        assert!(up.last().is_some_and(|u| u.hd.is_some()));
        cache.switch_hd_pack(Some(keys));
        assert_eq!(cache.resolve(key, &data, &[], Copies::All, 5, &mut up, &mut ev), again);
    }
}
