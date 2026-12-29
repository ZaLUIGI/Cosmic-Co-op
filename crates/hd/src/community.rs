//! Texture packs made by other people, in the Dolphin emulator's format: a folder (with any
//! folders inside it) of PNG or DDS files named after the textures they stand for (see
//! [`crate::dolphin`]), each of any size, with its smaller levels inside the DDS, in files of
//! their own (`<name>_mip1.png`, `<name>_mip2.png`, ...), or left for the reader to make.
//!
//! What is read here follows Dolphin's `VideoCommon/Assets/TextureAssetUtils.cpp` and
//! `CustomTextureData.cpp`. Where this differs from Dolphin, it takes more: a picture whose
//! smaller levels are not all there is given the rest (Dolphin shows it with the levels it
//! has, so a PNG alone shimmers in the distance there), and a DDS may also be tagged sRGB or
//! hold BGRA through the DX10 header.

use crate::dolphin::{self, TextureName};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// How the texels of a level are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// Four bytes a texel: red, green, blue, alpha.
    Rgba8,
    /// BC1 (DXT1): 8 bytes per 4x4 block.
    Bc1,
    /// BC2 (DXT3): 16 bytes per 4x4 block.
    Bc2,
    /// BC3 (DXT5): 16 bytes per 4x4 block.
    Bc3,
    /// BC7: 16 bytes per 4x4 block.
    Bc7,
    /// BC5: two channels, 16 bytes per 4x4 block. Only the built pack's normal maps (see
    /// `sb4-hd-pack maps`): no player's picture is read as it.
    Bc5,
}

impl Format {
    /// Bytes one level of the given size takes; partial blocks are whole in the file.
    pub fn level_size(self, width: u32, height: u32) -> usize {
        let blocks = width.div_ceil(4).max(1) as usize * height.div_ceil(4).max(1) as usize;
        match self {
            Format::Rgba8 => width as usize * height as usize * 4,
            Format::Bc1 => blocks * 8,
            Format::Bc2 | Format::Bc3 | Format::Bc7 | Format::Bc5 => blocks * 16,
        }
    }
}

/// A picture with its mip chain; level `i` is `max(width >> i, 1)` by `max(height >> i, 1)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub levels: Vec<Vec<u8>>,
}

impl From<crate::dds::Texture> for Picture {
    /// A copy from the built HD pack, as it is stored.
    fn from(texture: crate::dds::Texture) -> Picture {
        let format = match texture.format {
            crate::dds::Format::Bc7 => Format::Bc7,
            crate::dds::Format::Rgba8 => Format::Rgba8,
            crate::dds::Format::Bc5 => Format::Bc5,
        };
        Picture { format, width: texture.width, height: texture.height, levels: texture.levels }
    }
}

/// Largest side accepted, as a guard against corrupt or absurd files.
pub const MAX_SIDE: u32 = 16384;

/// Most texels a picture's largest level may have: 4096 by 4096, 64 MiB as RGBA8 and a third
/// more with its smaller levels. The game's largest texture is 512 by 512, so this is eight
/// times its side. A small file can claim far more than it holds.
pub const MAX_TEXELS: u64 = 1 << 24;

/// How many times larger than the texture it stands for a picture may be, each way: more is no
/// sharper on any screen, and a pack is a stranger's file.
pub const MAX_SCALE: u32 = 16;

/// Largest file read, in bytes: a picture of [`MAX_TEXELS`] with every level, uncompressed, is
/// under 90 MiB.
pub const MAX_FILE_BYTES: u64 = 96 << 20;

/// What a picture may be, for the texture it stands for and the GPU it is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The size of the texture the picture stands for, when that is known: the picture may be
    /// [`MAX_SCALE`] times as large each way.
    pub original: Option<(u32, u32)>,
    /// The largest side the GPU holds.
    pub max_side: u32,
}

impl Limits {
    /// Only the limits every picture has.
    pub const ANY: Limits = Limits { original: None, max_side: MAX_SIDE };

    /// Why a picture of this size is not read, if it is not.
    pub fn refuses(&self, width: u32, height: u32) -> Option<String> {
        let too_large = |than: String| Some(format!("a picture of {width}x{height}, larger than {than}"));
        if width == 0 || height == 0 {
            return Some(format!("a picture of {width}x{height}"));
        }
        if width > MAX_SIDE.min(self.max_side) || height > MAX_SIDE.min(self.max_side) {
            return too_large(format!("the {} a side that can be shown", MAX_SIDE.min(self.max_side)));
        }
        if u64::from(width) * u64::from(height) > MAX_TEXELS {
            return too_large("the 4096x4096 texels a picture may have".to_string());
        }
        if let Some((w, h)) = self.original
            && (u64::from(width) > u64::from(w.max(1)) * u64::from(MAX_SCALE) || u64::from(height) > u64::from(h.max(1)) * u64::from(MAX_SCALE))
        {
            return too_large(format!("{MAX_SCALE} times the {w}x{h} texture it stands for"));
        }
        None
    }
}

/// Folders inside folders followed at most this deep.
const MAX_DEPTH: usize = 16;

impl Picture {
    pub fn level_dims(&self, level: usize) -> (u32, u32) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }

    /// One level as RGBA8 texels, decoded if it is compressed.
    pub fn level_rgba(&self, level: usize) -> Option<Vec<u8>> {
        let data = self.levels.get(level)?;
        let (w, h) = self.level_dims(level);
        if data.len() < self.format.level_size(w, h) {
            return None;
        }
        type Decode = fn(&[u8], &mut [u8], usize);
        let (bytes, decode): (usize, Decode) = match self.format {
            Format::Rgba8 => return Some(data.clone()),
            Format::Bc1 => (8, bcdec_rs::bc1),
            Format::Bc2 => (16, bcdec_rs::bc2),
            Format::Bc3 => (16, bcdec_rs::bc3),
            Format::Bc7 => (16, bcdec_rs::bc7),
            Format::Bc5 => (16, |packed, block, _| {
                if let Ok(block) = <&mut [u8; 64]>::try_from(block) {
                    crate::dds::bc5_block(packed, block);
                }
            }),
        };
        let (w, h) = (w as usize, h as usize);
        let mut out = vec![0u8; w * h * 4];
        let mut block = [0u8; 64];
        for (i, packed) in data.chunks_exact(bytes).take(w.div_ceil(4) * h.div_ceil(4)).enumerate() {
            let (bx, by) = (i % w.div_ceil(4) * 4, i / w.div_ceil(4) * 4);
            decode(packed, &mut block, 16);
            for y in 0..4.min(h - by) {
                let n = 4.min(w - bx) * 4;
                let at = ((by + y) * w + bx) * 4;
                out[at..at + n].copy_from_slice(&block[y * 16..y * 16 + n]);
            }
        }
        Some(out)
    }

    /// The picture as RGBA8 texels, every level.
    pub fn into_rgba(self) -> Option<Picture> {
        if self.format == Format::Rgba8 {
            return Some(self);
        }
        let levels = (0..self.levels.len()).map(|l| self.level_rgba(l)).collect::<Option<Vec<_>>>()?;
        Some(Picture { format: Format::Rgba8, levels, ..self })
    }

    /// The picture with every level down to one texel: levels it lacks are made by halving the
    /// smallest it has (colours weighted by how opaque they are), for which a compressed
    /// picture is decoded.
    pub fn with_every_level(mut self) -> Option<Picture> {
        let full = crate::mip_chain_length(self.width, self.height) as usize;
        self.levels.truncate(full);
        if self.levels.len() == full {
            return Some(self);
        }
        let mut picture = self.into_rgba()?;
        while picture.levels.len() < full {
            let last = picture.levels.len() - 1;
            let (w, h) = picture.level_dims(last);
            let (hw, hh) = picture.level_dims(last + 1);
            let next = smaller(&picture.levels[last], w, h, hw, hh);
            picture.levels.push(next);
        }
        Some(picture)
    }
}

/// An RGBA8 picture of `w` by `h` made `to_w` by `to_h` (no larger): each texel the average of
/// the texels it covers, their colours weighted by how opaque they are.
pub fn smaller(rgba: &[u8], w: u32, h: u32, to_w: u32, to_h: u32) -> Vec<u8> {
    let (w, h, to_w, to_h) = (w as usize, h as usize, to_w.max(1) as usize, to_h.max(1) as usize);
    let mut out = Vec::with_capacity(to_w * to_h * 4);
    for y in 0..to_h {
        let (y0, y1) = (y * h / to_h, ((y + 1) * h).div_ceil(to_h).clamp(y * h / to_h + 1, h.max(1)));
        for x in 0..to_w {
            let (x0, x1) = (x * w / to_w, ((x + 1) * w).div_ceil(to_w).clamp(x * w / to_w + 1, w.max(1)));
            let (mut colour, mut plain, mut alpha) = ([0u64; 3], [0u64; 3], 0u64);
            for sy in y0..y1 {
                for texel in rgba[(sy * w + x0) * 4..(sy * w + x1) * 4].chunks_exact(4) {
                    let a = u64::from(texel[3]);
                    for c in 0..3 {
                        colour[c] += u64::from(texel[c]) * a;
                        plain[c] += u64::from(texel[c]);
                    }
                    alpha += a;
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            for c in 0..3 {
                // Where nothing is seen the colours themselves are kept, for surfaces that
                // ignore alpha.
                out.push(if alpha == 0 { (plain[c] + count / 2) / count } else { (colour[c] + alpha / 2) / alpha } as u8);
            }
            out.push(((alpha + count / 2) / count) as u8);
        }
    }
    out
}

/// One file of a pack: a texture's largest level, or all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackFile {
    pub path: PathBuf,
    /// Named `_arb`: its maker painted its smaller levels to differ from the largest.
    pub arbitrary_mips: bool,
    /// For an `_arb` file: how many levels its maker made, from the largest down (those in the
    /// file itself and the `_mip<n>` files after them), as the file's header and the names
    /// beside it say; 0 for the others. A texture whose levels are painted takes the picture
    /// only when every level it has is among them.
    pub made_levels: u32,
}

/// A pack: the files a folder holds, by the names of the textures they stand for.
#[derive(Debug, Default)]
pub struct Pack {
    folder: PathBuf,
    files: Vec<PackFile>,
    names: HashMap<String, u32>,
    /// Files left out because another file of the pack has the same name.
    pub duplicates: usize,
}

impl Pack {
    /// The pack in `folder` and the folders inside it: every `tex1_*.png` and `tex1_*.dds`.
    /// Where two files have the same name, the first in the order of their paths is the one
    /// used. A folder that cannot be read holds no files.
    pub fn scan(folder: &Path) -> Pack {
        Pack::scan_for(folder, None)
    }

    /// The same, for the player of the version with game ID `game_id`: a pack in Dolphin's layout
    /// has a folder for each game ID, and `SB4` for any version. The textures are known by what
    /// is in them, so a folder made for another version of the game has pictures for this one's
    /// too, and every folder is read; where two have a picture for one texture, the folder of the
    /// player's own version comes first, then `SB4`, then the files and folders that are none of
    /// these, then the other versions' (see [`folder_rank`]).
    pub fn scan_for(folder: &Path, game_id: Option<&str>) -> Pack {
        let mut paths = Vec::new();
        walk(folder, 0, &mut paths);
        paths.sort_by_cached_key(|path| (folder_rank(folder, path, game_id), path.clone()));
        let mut pack = Pack { folder: folder.to_path_buf(), ..Pack::default() };
        for path in paths {
            let Some((name, arbitrary_mips)) = path.file_stem().and_then(|s| s.to_str()).and_then(dolphin::pack_file) else { continue };
            if pack.names.contains_key(&name) {
                pack.duplicates += 1;
                continue;
            }
            pack.names.insert(name, pack.files.len() as u32);
            let made_levels = if arbitrary_mips { made_levels(&path) } else { 0 };
            pack.files.push(PackFile { path, arbitrary_mips, made_levels });
        }
        pack
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// How many textures the pack has files for.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The pack's file for a texture, by its number in the pack: the one named exactly after
    /// it, else one named for any palette, else one named for any texture with its palette, as
    /// Dolphin looks them up.
    pub fn find(&self, name: &TextureName) -> Option<u32> {
        if self.files.is_empty() {
            return None;
        }
        name.candidates().iter().find_map(|candidate| self.names.get(candidate).copied())
    }

    pub fn file(&self, number: u32) -> Option<&PackFile> {
        self.files.get(number as usize)
    }

    /// Reads a file of the pack, with its smaller levels (see [`read`]), if it is within
    /// `limits`.
    pub fn load(&self, number: u32, limits: &Limits) -> Result<Picture, String> {
        let file = self.file(number).ok_or("no such file in the pack")?;
        let (picture, read_levels) = read_counted(&file.path, limits)?;
        // An `_arb` file was taken for the levels its names promise; if fewer could be read
        // (one is damaged, or of another kind), the rest would be made by halving, not painted.
        if read_levels < file.made_levels as usize {
            return Err(format!("only {read_levels} of the {} levels its files hold could be read", file.made_levels));
        }
        Ok(picture)
    }
}

/// Where a file of a pack comes in the order its files are used: by the folder of the pack it is
/// in (the first below the pack's own), see [`Pack::scan_for`].
fn folder_rank(pack: &Path, path: &Path, game_id: Option<&str>) -> u8 {
    let Some(first) = path.strip_prefix(pack).ok().and_then(|rest| rest.components().next()).and_then(|c| c.as_os_str().to_str()) else { return 2 };
    if path.parent() == Some(pack) {
        return 2;
    }
    match first {
        name if game_id.is_some_and(|id| name.eq_ignore_ascii_case(id)) => 0,
        name if name.eq_ignore_ascii_case(GENERIC_FOLDER) => 1,
        name if crate::GAME_IDS.iter().any(|id| name.eq_ignore_ascii_case(id)) => 3,
        _ => 2,
    }
}

/// The name of the folder in a Dolphin pack that holds textures for every version of a game.
const GENERIC_FOLDER: &str = "SB4";

fn is_picture(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("png") || e.eq_ignore_ascii_case("dds"))
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, out);
            }
        } else if is_picture(&path) {
            out.push(path);
        }
    }
}

/// Reads a pack's file: the picture in it, the levels in the `_mip<n>` files beside it (each
/// half the one before, sides rounded down; a level of another size ends the chain there, as
/// in Dolphin), and the levels that are still missing made by halving. A picture outside
/// `limits` is refused before any of it is decoded.
pub fn read(path: &Path, limits: &Limits) -> Result<Picture, String> {
    read_counted(path, limits).map(|(picture, _)| picture)
}

/// [`read`], and how many of the levels came from the files (the others were made by halving).
fn read_counted(path: &Path, limits: &Limits) -> Result<(Picture, usize), String> {
    let mut picture = read_file(path, limits)?;
    let full = crate::mip_chain_length(picture.width, picture.height) as usize;
    while picture.levels.len() < full {
        let level = picture.levels.len();
        let Some(mip_path) = mip_file(path, level).filter(|p| p.is_file()) else { break };
        // A level that cannot be used ends the chain; the rest is made from the last good one.
        // One whose header gives another size is not read any further.
        if header_size_of(&mip_path) != Some(picture.level_dims(level)) {
            break;
        }
        let Ok(mut mip) = read_file(&mip_path, limits) else { break };
        if mip.format != picture.format || (mip.width, mip.height) != picture.level_dims(level) {
            break;
        }
        picture.levels.push(mip.levels.swap_remove(0));
    }
    let read_levels = picture.levels.len();
    let picture = picture.with_every_level().ok_or_else(|| "its texels could not be decoded".to_string())?;
    Ok((picture, read_levels))
}

/// The picture in one file, with the levels the file itself holds.
fn read_file(path: &Path, limits: &Limits) -> Result<Picture, String> {
    // Asked of the file system first: a file too large to be a picture is never read.
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_FILE_BYTES {
        return Err(format!("a file of {} MiB, more than the {} a picture can take", size >> 20, MAX_FILE_BYTES >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    // By what the file holds, whatever it is called.
    if bytes.starts_with(b"DDS ") { read_dds_within(&bytes, limits) } else { read_png_within(&bytes, limits) }
}

/// How many levels the file at `path` and the `_mip<n>` files after it hold: the levels its
/// DDS header counts (one for a PNG), then one for each `_mip<n>` file that follows, the first
/// missing one, or one whose header gives another size, ending the chain, as [`read`] reads
/// them. Only the headers are read: a file damaged further in is found when the picture is
/// loaded ([`Pack::load`] then turns it away).
fn made_levels(path: &Path) -> u32 {
    let mut head = [0u8; 32];
    let read = std::fs::File::open(path).and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head));
    let le = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
    let inside = match read {
        Ok(()) if head.starts_with(b"DDS ") && le(8) & 0x2_0000 != 0 => {
            let full = crate::mip_chain_length(le(16), le(12));
            if le(28) == 0 { full } else { le(28).min(full) }
        }
        _ => 1,
    };
    let mut levels = inside.max(1);
    let Some((width, height)) = header_size_of(path) else { return levels };
    let full = crate::mip_chain_length(width, height);
    while levels < full {
        let Some(mip) = mip_file(path, levels as usize).filter(|mip| mip.is_file()) else { break };
        if header_size_of(&mip) != Some(((width >> levels).max(1), (height >> levels).max(1))) {
            break;
        }
        levels += 1;
    }
    levels.min(full)
}

/// The file a pack file's level `level` may be in: `<stem>_mip<level>.<same extension>`.
fn mip_file(path: &Path, level: usize) -> Option<PathBuf> {
    let stem = path.file_stem()?.to_str()?;
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("png");
    Some(path.with_file_name(format!("{stem}_mip{level}.{extension}")))
}

/// The first bytes of the file at `path`: as far as a PNG's header goes.
fn head_of(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut head = Vec::with_capacity(29);
    std::fs::File::open(path).ok()?.take(29).read_to_end(&mut head).ok()?;
    Some(head)
}

/// The size the header of the PNG or DDS file at `path` claims.
fn header_size_of(path: &Path) -> Option<(u32, u32)> {
    header_size(&head_of(path)?)
}

/// Bytes a texel the rows of an interlaced PNG take, packed, beside its RGBA8 texels while it
/// is read (see [`read_png_within`]), from its header: none for a PNG of RGBA texels, which go
/// straight where they stay, nor for one stored row after row, nor for a DDS. Grey and colour
/// that the decoder may give an alpha channel count with it.
fn interlaced_packed_bytes(head: &[u8]) -> usize {
    if !head.starts_with(b"\x89PNG\r\n\x1a\n") || head.get(12..16) != Some(b"IHDR") || head.get(28) != Some(&1) {
        return 0;
    }
    match head.get(25) {
        Some(0 | 4) => 2,
        Some(2 | 3) => 3,
        _ => 0,
    }
}

/// The size a PNG or DDS file's header claims, from its first 24 bytes.
pub fn header_size(head: &[u8]) -> Option<(u32, u32)> {
    let be = |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
    if head.starts_with(b"\x89PNG\r\n\x1a\n") && head.get(12..16) == Some(b"IHDR") {
        return Some((be(16)?, be(20)?));
    }
    if head.starts_with(b"DDS ") {
        return Some((u32_at(head, 16)?, u32_at(head, 12)?));
    }
    None
}

/// What decoding a PNG holds whatever the picture's size: its inflater's tables and the
/// stream's buffers, measured at 100 to 150 KiB (`tests/peak.rs`), more than all of a small
/// picture's texels.
pub const PNG_DECODER_BYTES: usize = 256 << 10;

/// The most bytes reading the pack file at `path` holds while it is read and once it is: the
/// file twice over (its bytes, and its levels as the file has them), the largest of its
/// `_mip<n>` files (read one at a time, each let go of once its level is taken), every level
/// as RGBA8, for an interlaced PNG that is not RGBA its rows as they are packed, and for a PNG
/// what its decoder holds (see [`PNG_DECODER_BYTES`]). Worked out from the files' sizes and the header alone, so a loading thread can set
/// the room aside before it reads anything. A file that [`read`] refuses (too large a file, or a
/// picture outside `limits`) or that is no picture at all is let go of after its header, and
/// needs none.
pub fn bytes_to_read(path: &Path, limits: &Limits) -> usize {
    let Ok(size) = std::fs::metadata(path).map(|m| m.len()) else { return 0 };
    if size > MAX_FILE_BYTES {
        return 0;
    }
    let Some(head) = head_of(path) else { return 0 };
    match header_size(&head) {
        Some((width, height)) if limits.refuses(width, height).is_none() => {
            let levels = crate::mip_chain_length(width, height) as usize;
            let rgba: usize = (0..levels).map(|level| Format::Rgba8.level_size((width >> level).max(1), (height >> level).max(1))).sum();
            // As `read` goes through them: in order, up to the first that is not there.
            let largest_mip = (1..levels)
                .map_while(|level| mip_file(path, level).and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len().min(MAX_FILE_BYTES)))
                .max()
                .unwrap_or(0);
            let packed = interlaced_packed_bytes(&head) * width as usize * height as usize;
            let decoder = if head.starts_with(b"\x89PNG") { PNG_DECODER_BYTES } else { 0 };
            2 * size as usize + largest_mip as usize + rgba + packed + decoder
        }
        _ => 0,
    }
}

/// A PNG of any kind, as one level of RGBA8.
pub fn read_png(bytes: &[u8]) -> Result<Picture, String> {
    read_png_within(bytes, &Limits::ANY)
}

/// A PNG of any kind within `limits`, as one level of RGBA8. Its size is looked at before any
/// texel is decoded, and the texels are decoded into the buffer they stay in.
pub fn read_png_within(bytes: &[u8], limits: &Limits) -> Result<Picture, String> {
    let mut decoder = png::Decoder::new(bytes);
    // Palettes, grey levels under eight bits and sixteen-bit samples all come out as eight
    // bits a channel.
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let (width, height) = (reader.info().width, reader.info().height);
    if let Some(why) = limits.refuses(width, height) {
        return Err(why);
    }
    let texels = width as usize * height as usize;
    let (color, _) = reader.output_color_type();
    let expand = |texel: &[u8], out: &mut Vec<u8>| match color {
        png::ColorType::Rgb => out.extend_from_slice(&[texel[0], texel[1], texel[2], 255]),
        png::ColorType::Grayscale => out.extend_from_slice(&[texel[0], texel[0], texel[0], 255]),
        png::ColorType::GrayscaleAlpha => out.extend_from_slice(&[texel[0], texel[0], texel[0], texel[1]]),
        _ => out.extend_from_slice(texel),
    };
    let samples = match color {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return Err("a palette the decoder left as it was".into()),
    };
    let rgba = if samples == 4 {
        // Already what is wanted: straight into its own buffer.
        let mut rgba = vec![0u8; reader.output_buffer_size()];
        let frame = reader.next_frame(&mut rgba).map_err(|e| e.to_string())?;
        rgba.truncate(frame.buffer_size());
        rgba
    } else if reader.info().interlaced {
        // The rows of an interlaced picture come out of order: the whole of it, then widened.
        let mut packed = vec![0u8; reader.output_buffer_size()];
        let frame = reader.next_frame(&mut packed).map_err(|e| e.to_string())?;
        let mut rgba = Vec::with_capacity(texels * 4);
        packed[..frame.buffer_size()].chunks_exact(samples).for_each(|texel| expand(texel, &mut rgba));
        rgba
    } else {
        // A row at a time, widened as it goes into the buffer it stays in.
        let mut rgba = Vec::with_capacity(texels * 4);
        while let Some(row) = reader.next_row().map_err(|e| e.to_string())? {
            row.data().chunks_exact(samples).take(width as usize).for_each(|texel| expand(texel, &mut rgba));
        }
        rgba
    };
    if rgba.len() != texels * 4 {
        return Err("a picture cut short".into());
    }
    Ok(Picture { format: Format::Rgba8, width, height, levels: vec![rgba] })
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// A DDS file: BC1, BC2, BC3 or BC7 blocks, or plain texels of 24 or 32 bits, with the levels
/// the file holds. Cube maps, volumes and arrays are not textures of the game's.
pub fn read_dds(d: &[u8]) -> Result<Picture, String> {
    read_dds_within(d, &Limits::ANY)
}

/// A DDS file within `limits` (see [`read_dds`]).
pub fn read_dds_within(d: &[u8], limits: &Limits) -> Result<Picture, String> {
    let get = |at: usize| u32_at(d, at).ok_or_else(|| "a DDS file cut short".to_string());
    if d.get(..4) != Some(b"DDS ") || get(4)? < 124 {
        return Err("not a DDS file".into());
    }
    let (flags, height, width, mip_count) = (get(8)?, get(12)?, get(16)?, get(28)?);
    let (pf_flags, four_cc, bits) = (get(80)?, d.get(84..88).ok_or("a DDS file cut short")?, get(88)?);
    let masks = [get(92)?, get(96)?, get(100)?, get(104)?];
    let caps2 = get(112)?;
    if let Some(why) = limits.refuses(width, height) {
        return Err(why);
    }
    // A cube map (0x200) or a volume (0x200000, and the header's depth flag).
    if caps2 & 0x20_0200 != 0 || flags & 0x80_0000 != 0 {
        return Err("a cube map or volume".into());
    }
    let mut at = 128;
    // How plain texels are laid out: bytes a texel, and where each of red, green, blue and
    // alpha is in it (`None`: not there, fully opaque).
    let mut plain: Option<(usize, [Option<usize>; 4])> = None;
    let format = if pf_flags & 0x4 != 0 {
        match four_cc {
            b"DXT1" => Format::Bc1,
            b"DXT3" => Format::Bc2,
            b"DXT5" => Format::Bc3,
            b"DX10" => {
                let (dxgi, dimension, misc, array) = (get(128)?, get(132)?, get(136)?, get(140)?);
                at = 148;
                // Not a volume (4), not a cube (bit 2 of the flags), one picture. (Dolphin does
                // not look at the dimension; some tools leave it out of a 2D texture's header.)
                if dimension == 4 || misc & 0x4 != 0 || array > 1 {
                    return Err("a cube map, volume or array".into());
                }
                match dxgi {
                    71 | 72 => Format::Bc1,
                    74 | 75 => Format::Bc2,
                    77 | 78 => Format::Bc3,
                    98 | 99 => Format::Bc7,
                    28 | 29 => Format::Rgba8,
                    87 | 91 => {
                        plain = Some((4, [Some(2), Some(1), Some(0), Some(3)]));
                        Format::Rgba8
                    }
                    88 | 93 => {
                        plain = Some((4, [Some(2), Some(1), Some(0), None]));
                        Format::Rgba8
                    }
                    other => return Err(format!("DXGI format {other}, which is not read")),
                }
            }
            other => return Err(format!("the compression {}, which is not read", String::from_utf8_lossy(other))),
        }
    } else if pf_flags & 0x40 != 0 && (bits == 32 || bits == 24) {
        // Plain texels: each channel a whole byte, wherever the masks put it.
        let byte_of = |mask: u32| match mask {
            0 => Ok(None),
            0xFF => Ok(Some(0)),
            0xFF00 => Ok(Some(1)),
            0xFF_0000 => Ok(Some(2)),
            0xFF00_0000 => Ok(Some(3)),
            _ => Err("texels that are not a byte a channel".to_string()),
        };
        let alpha = if pf_flags & 0x1 != 0 { byte_of(masks[3])? } else { None };
        let channels = [byte_of(masks[0])?, byte_of(masks[1])?, byte_of(masks[2])?, alpha];
        if channels[..3].iter().any(Option::is_none) || channels.iter().flatten().any(|&b| b >= bits as usize / 8) {
            return Err("texels without red, green and blue bytes".into());
        }
        plain = Some((bits as usize / 8, channels));
        Format::Rgba8
    } else {
        return Err("a pixel format that is not read".into());
    };
    // The header's own count of levels, when it gives one; a file that says it has levels
    // without saying how many has them all.
    let full = crate::mip_chain_length(width, height);
    let count = if flags & 0x2_0000 == 0 { 1 } else if mip_count == 0 { full } else { mip_count.min(full) };
    let mut levels = Vec::new();
    for level in 0..count {
        let (w, h) = ((width >> level).max(1), (height >> level).max(1));
        let stored = match plain {
            Some((bytes, _)) => w as usize * h as usize * bytes,
            None => format.level_size(w, h),
        };
        // A file cut short keeps the levels that are whole.
        let Some(data) = d.get(at..at + stored) else { break };
        at += stored;
        levels.push(match plain {
            None => data.to_vec(),
            Some((bytes, channels)) => {
                data.chunks_exact(bytes).flat_map(|texel| channels.map(|c| c.map_or(255, |byte| texel[byte]))).collect()
            }
        });
    }
    if levels.is_empty() {
        return Err("a DDS file cut short".into());
    }
    Ok(Picture { format, width, height, levels })
}

/// Writes RGBA8 texels as a PNG file: beside it first, then under its name, so a file that is
/// there is whole.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| std::io::Error::other("a file name that is not text"))?;
    let beside = path.with_file_name(format!("{name}.part"));
    let file = std::io::BufWriter::new(std::fs::File::create(&beside)?);
    let write = || -> std::io::Result<()> {
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(rgba).map_err(std::io::Error::other)?;
        writer.finish().map_err(std::io::Error::other)
    };
    // On a full disk, say: the part written would only take up more of it.
    write().and_then(|()| std::fs::rename(&beside, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&beside);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_cannot_be_written_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("sb4-hd-write-{}", std::process::id()));
        // A folder is in the place the file is to have.
        let path = dir.join("a.png");
        std::fs::create_dir_all(path.join("inside")).unwrap();
        assert!(write_png(&path, 1, 1, &[1, 2, 3, 4]).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "only the folder that was there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-community-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The 3x2 RGB picture with texels 1 to 18, interlaced (Adam7), made by hand: the encoder
    /// writes none.
    const INTERLACED_RGB_3X2: [u8; 87] = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 3, 0, 0, 0, 2, 8, 2, 0, 0, 1, 101, 17, 193, 219, 0, 0, 0, 30, 73, 68, 65, 84, 120, 156, 99, 96,
        100, 98, 102, 96, 231, 224, 100, 96, 97, 101, 99, 224, 226, 230, 225, 229, 227, 23, 16, 20, 2, 0, 4, 246, 0, 172, 59, 232, 216, 164, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
        96, 130,
    ];

    fn name(texture: u64, tlut: Option<u64>) -> TextureName {
        TextureName { width: 8, height: 8, mipmapped: true, texture, tlut, format: if tlut.is_some() { 9 } else { 14 } }
    }

    /// A DDS header for `format` (a FourCC, or `dxgi` through the DX10 header).
    fn dds(width: u32, height: u32, levels: u32, four_cc: &[u8; 4], dxgi: Option<u32>, data: &[u8]) -> Vec<u8> {
        let mut out = b"DDS ".to_vec();
        let mut put = |v: u32| out.extend_from_slice(&v.to_le_bytes());
        put(124);
        put(0x1007 | if levels > 0 { 0x2_0000 } else { 0 });
        put(height);
        put(width);
        put(0);
        put(0);
        put(levels);
        (0..11).for_each(|_| put(0));
        put(32);
        put(0x4);
        put(u32::from_le_bytes(*four_cc));
        (0..5).for_each(|_| put(0));
        put(0x1000);
        (0..4).for_each(|_| put(0));
        if let Some(dxgi) = dxgi {
            [dxgi, 3, 0, 1, 0].into_iter().for_each(&mut put);
        }
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn a_folder_is_read_with_the_folders_inside_it() {
        let dir = temp("scan");
        std::fs::create_dir_all(dir.join("ui").join("fonts")).unwrap();
        let png = |path: PathBuf| write_png(&path, 1, 1, &[1, 2, 3, 4]).unwrap();
        png(dir.join("tex1_8x8_m_0000000000000001_14.png"));
        png(dir.join("tex1_8x8_m_0000000000000001_14_mip1.png"));
        png(dir.join("ui").join("tex1_8x8_m_0000000000000002_14_arb.PNG"));
        png(dir.join("ui").join("fonts").join("tex1_8x8_m_0000000000000003_$_9.png"));
        png(dir.join("ui").join("fonts").join("tex1_8x8_m_$_0000000000000007_9.png"));
        // The same name twice: the first path is the one used.
        png(dir.join("ui").join("tex1_8x8_m_0000000000000001_14.png"));
        // Not textures.
        png(dir.join("efb1_n000001_8x8_6.png"));
        std::fs::write(dir.join("readme.txt"), "a pack").unwrap();
        std::fs::write(dir.join("tex1_8x8_m_0000000000000009_14.jpg"), "no").unwrap();

        let pack = Pack::scan(&dir);
        assert_eq!((pack.len(), pack.duplicates), (4, 1));
        let plain = pack.find(&name(1, None)).unwrap();
        assert_eq!(pack.file(plain).unwrap().path, dir.join("tex1_8x8_m_0000000000000001_14.png"));
        assert!(!pack.file(plain).unwrap().arbitrary_mips);
        let arb = pack.find(&name(2, None)).unwrap();
        assert!(pack.file(arb).unwrap().arbitrary_mips);
        assert_eq!((pack.file(plain).unwrap().made_levels, pack.file(arb).unwrap().made_levels), (0, 1));
        // Any palette for texture 3; any texture with palette 7; the exact name comes first.
        let any_tlut = pack.find(&name(3, Some(99))).unwrap();
        let any_texture = pack.find(&name(55, Some(7))).unwrap();
        assert_ne!(any_tlut, any_texture);
        assert_eq!(pack.find(&name(3, Some(7))), Some(any_tlut));
        assert_eq!(pack.find(&name(55, Some(8))), None);
        // Another size is another texture. Sampled without a mipmap filter, a texture is the
        // same one as the file with the marker names (see `TextureName::other_filtering`), unless
        // a file names it without the marker, which comes first.
        assert_eq!(pack.find(&TextureName { width: 16, ..name(1, None) }), None);
        assert_eq!(pack.find(&TextureName { mipmapped: false, ..name(1, None) }), Some(plain));
        // (A file for any texture of a size and palette is not carried over: it is too broad.)
        assert_eq!(pack.find(&TextureName { mipmapped: false, ..name(55, Some(7)) }), None);
        png(dir.join("tex1_8x8_0000000000000001_14.png"));
        let pack = Pack::scan(&dir);
        let unmarked = pack.find(&TextureName { mipmapped: false, ..name(1, None) }).unwrap();
        assert_eq!(pack.file(unmarked).unwrap().path, dir.join("tex1_8x8_0000000000000001_14.png"));
        assert_eq!(pack.find(&name(1, None)).map(|file| pack.file(file).unwrap().path.clone()), Some(dir.join("tex1_8x8_m_0000000000000001_14.png")));
        assert!(Pack::scan(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_folder_of_the_players_own_version_comes_first() {
        let dir = temp("versions");
        let png = |folder: &str, texture: u8| {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            write_png(&dir.join(folder).join(format!("tex1_8x8_m_00000000000000{texture:02x}_14.png")), 1, 1, &[1, 2, 3, 4]).unwrap();
        };
        // One texture in every folder, and one in each alone.
        for folder in ["SB4E01", "sb4p01", "SB4J01", "SB4", "Extras"] {
            png(folder, 1);
        }
        png("SB4W01", 2);
        png("SB4", 3);
        let file_of = |pack: &Pack, texture: u64| pack.file(pack.find(&name(texture, None)).unwrap()).unwrap().path.clone();
        let wanted = |folder: &str| dir.join(folder).join("tex1_8x8_m_0000000000000001_14.png");
        // Each version's player is given the folder of their version; with none, the first by path.
        assert_eq!(file_of(&Pack::scan_for(&dir, Some("SB4P01")), 1), wanted("sb4p01"));
        assert_eq!(file_of(&Pack::scan_for(&dir, Some("SB4J01")), 1), wanted("SB4J01"));
        assert_eq!(file_of(&Pack::scan_for(&dir, Some("SB4E01")), 1), wanted("SB4E01"));
        // A version with no folder of its own is given the one for any version, then what is none of them, then the others.
        assert_eq!(file_of(&Pack::scan_for(&dir, Some("SB4W01")), 1), wanted("SB4"));
        std::fs::remove_file(dir.join("SB4").join("tex1_8x8_m_0000000000000001_14.png")).unwrap();
        assert_eq!(file_of(&Pack::scan_for(&dir, Some("SB4W01")), 1), wanted("Extras"));
        // Every folder is read, whichever version it was made for: the textures are found by what is in them.
        let pack = Pack::scan_for(&dir, Some("SB4P01"));
        assert_eq!(pack.len(), 3);
        assert!(pack.find(&name(2, None)).is_some() && pack.find(&name(3, None)).is_some());
        // A folder chosen as such, with the pictures in it, is read as it was.
        assert_eq!(Pack::scan_for(&dir.join("SB4E01"), Some("SB4P01")).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_arb_files_levels_count_only_as_far_as_they_can_be_read() {
        let dir = temp("arb-levels");
        std::fs::create_dir_all(&dir).unwrap();
        let png = |file: &str, side: u32| write_png(&dir.join(file), side, side, &vec![9; (side * side * 4) as usize]).unwrap();
        // Texture 1: its second level is of another size, so the chain ends before it.
        png("tex1_8x8_m_0000000000000001_14_arb.png", 4);
        png("tex1_8x8_m_0000000000000001_14_arb_mip1.png", 3);
        // Texture 2: three levels by their headers, but the third is damaged past its header.
        png("tex1_8x8_m_0000000000000002_14_arb.png", 4);
        png("tex1_8x8_m_0000000000000002_14_arb_mip1.png", 2);
        png("tex1_8x8_m_0000000000000002_14_arb_mip2.png", 1);
        let damaged = dir.join("tex1_8x8_m_0000000000000002_14_arb_mip2.png");
        let bytes = std::fs::read(&damaged).unwrap();
        std::fs::write(&damaged, &bytes[..40]).unwrap();
        // Texture 3: all three whole.
        png("tex1_8x8_m_0000000000000003_14_arb.png", 4);
        png("tex1_8x8_m_0000000000000003_14_arb_mip1.png", 2);
        png("tex1_8x8_m_0000000000000003_14_arb_mip2.png", 1);

        let pack = Pack::scan(&dir);
        let made = |texture| pack.file(pack.find(&name(texture, None)).unwrap()).unwrap().made_levels;
        assert_eq!((made(1), made(2), made(3)), (1, 3, 3));
        let load = |texture| pack.load(pack.find(&name(texture, None)).unwrap(), &Limits::ANY);
        assert_eq!(load(1).unwrap().levels.len(), 3, "the rest made by halving");
        assert!(load(2).unwrap_err().contains("only 2 of the 3"));
        assert_eq!(load(3).unwrap().levels.len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_png_alone_is_given_its_smaller_levels() {
        let dir = temp("png");
        let path = dir.join("tex1_2x2_0000000000000001_6.png");
        // 6x4: opaque red beside see-through green, so the levels below are red, fainter.
        let texels: Vec<u8> = (0..24).flat_map(|i| if i % 6 < 3 { [200, 0, 0, 255] } else { [0, 255, 0, 0] }).collect();
        write_png(&path, 6, 4, &texels).unwrap();
        let picture = read(&path, &Limits::ANY).unwrap();
        assert_eq!((picture.format, picture.width, picture.height, picture.levels.len()), (Format::Rgba8, 6, 4, 3));
        assert_eq!(picture.levels[0], texels);
        assert_eq!(picture.levels.iter().map(Vec::len).collect::<Vec<_>>(), vec![96, 24, 4]);
        // 3x2: a red texel, one half red and half nothing (red, half as opaque), an empty one.
        assert_eq!(picture.levels[1][..12], [200, 0, 0, 255, 200, 0, 0, 128, 0, 255, 0, 0]);
        assert_eq!(picture.levels[2], [200, 0, 0, 128]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn levels_in_files_of_their_own_are_used_as_far_as_they_fit() {
        let dir = temp("mips");
        let path = dir.join("tex1_2x2_m_0000000000000001_6.png");
        write_png(&path, 8, 8, &[10; 256]).unwrap();
        write_png(&dir.join("tex1_2x2_m_0000000000000001_6_mip1.png"), 4, 4, &[20; 64]).unwrap();
        write_png(&dir.join("tex1_2x2_m_0000000000000001_6_mip2.png"), 2, 2, &[30; 16]).unwrap();
        let picture = read(&path, &Limits::ANY).unwrap();
        // The painted levels as painted, the last made from the one above it.
        assert_eq!(picture.levels, vec![vec![10; 256], vec![20; 64], vec![30; 16], vec![30; 4]]);
        // A level of the wrong size ends the chain: it and those after it are made instead.
        write_png(&dir.join("tex1_2x2_m_0000000000000001_6_mip1.png"), 3, 3, &[20; 36]).unwrap();
        let picture = read(&path, &Limits::ANY).unwrap();
        assert_eq!(picture.levels, vec![vec![10; 256], vec![10; 64], vec![10; 16], vec![10; 4]]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pngs_of_every_kind_become_rgba() {
        let encode = |color: png::ColorType, depth: png::BitDepth, palette: Option<&[u8]>, data: &[u8]| {
            let mut out = Vec::new();
            let mut encoder = png::Encoder::new(&mut out, 2, 1);
            encoder.set_color(color);
            encoder.set_depth(depth);
            if let Some(palette) = palette {
                encoder.set_palette(palette.to_vec());
            }
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(data).unwrap();
            writer.finish().unwrap();
            out
        };
        let read = |bytes: Vec<u8>| read_png(&bytes).unwrap().levels.remove(0);
        assert_eq!(read(encode(png::ColorType::Rgb, png::BitDepth::Eight, None, &[1, 2, 3, 4, 5, 6])), [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(read(encode(png::ColorType::Grayscale, png::BitDepth::Eight, None, &[7, 9])), [7, 7, 7, 255, 9, 9, 9, 255]);
        assert_eq!(read(encode(png::ColorType::GrayscaleAlpha, png::BitDepth::Eight, None, &[7, 1, 9, 2])), [7, 7, 7, 1, 9, 9, 9, 2]);
        assert_eq!(read(encode(png::ColorType::Indexed, png::BitDepth::Eight, Some(&[9, 8, 7, 1, 2, 3]), &[1, 0])), [1, 2, 3, 255, 9, 8, 7, 255]);
        let sixteen = [0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0x80, 0];
        assert_eq!(read(encode(png::ColorType::Rgba, png::BitDepth::Sixteen, None, &sixteen)), [0x12, 0x56, 0x9A, 0xFF, 0, 0, 0, 0x80]);
        assert!(read_png(b"not a picture").is_err());
    }

    #[test]
    fn a_large_png_is_read_and_an_absurd_one_is_not() {
        // The largest there may be: 4096x4096, 64 MiB as RGBA.
        let dir = temp("large");
        let path = dir.join("tex1_512x512_0000000000000001_6.png");
        write_png(&path, 4096, 4096, &vec![77u8; 4096 * 4096 * 4]).unwrap();
        let limits = Limits { original: Some((512, 512)), max_side: 16384 };
        let picture = read(&path, &limits).unwrap();
        assert_eq!((picture.width, picture.height, picture.levels.len()), (4096, 4096, 13));
        assert!(picture.levels[12] == [77; 4]);
        // The same file for a smaller texture, or a GPU that holds less, is not decoded at all.
        let refused = read(&path, &Limits { original: Some((128, 128)), ..limits });
        assert_eq!(refused, Err("a picture of 4096x4096, larger than 16 times the 128x128 texture it stands for".to_string()));
        assert!(read(&path, &Limits { max_side: 2048, ..limits }).is_err_and(|why| why.contains("2048 a side")));
        // A file too large to be a picture is not read: this one claims 97 MiB without holding them.
        let huge = dir.join("tex1_512x512_0000000000000002_6.png");
        std::fs::File::create(&huge).unwrap().set_len(97 << 20).unwrap();
        assert!(read(&huge, &limits).is_err_and(|why| why.contains("a file of 97 MiB")));
        std::fs::remove_dir_all(&dir).unwrap();
        // A file that claims 16384x16384 is refused before anything of that size is made: here
        // one bit a texel, 32 MiB of nothing that packs into a few kilobytes.
        let mut claims = Vec::new();
        let mut encoder = png::Encoder::new(&mut claims, 16384, 16384);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::One);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&vec![0u8; 16384 * 2048]).unwrap();
        writer.finish().unwrap();
        assert!(claims.len() < 1 << 20);
        assert!(read_png(&claims).is_err_and(|why| why.starts_with("a picture of 16384x16384, larger than")));
        let any = |w, h| Limits::ANY.refuses(w, h).is_none();
        assert!(!any(4097, 4096) && any(4096, 4096) && any(16384, 1024) && !any(16384, 1025) && !any(0, 4));
        // As large as sixteen times the texture each way, and no larger.
        let for_8x4 = Limits { original: Some((8, 4)), max_side: 16384 };
        assert!(for_8x4.refuses(128, 64).is_none() && for_8x4.refuses(129, 64).is_some() && for_8x4.refuses(8, 65).is_some());
    }

    #[test]
    fn damaged_files_are_refused_and_never_bring_the_reader_down() {
        // In the game any panic ends it, and a pack is a stranger's files: pictures of each kind a
        // pack may hold, each damaged thousands of ways (bytes changed, a bit turned, the file cut
        // short), are read, decoded and given every level, or refused.
        let encode = |color: png::ColorType, depth: png::BitDepth, palette: Option<Vec<u8>>, w: u32, h: u32, data: &[u8]| {
            let mut out = Vec::new();
            let mut encoder = png::Encoder::new(&mut out, w, h);
            encoder.set_color(color);
            encoder.set_depth(depth);
            if let Some(palette) = palette {
                encoder.set_palette(palette);
            }
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(data).unwrap();
            writer.finish().unwrap();
            out
        };
        let ramp = |n: usize| (0..n).map(|i| (i * 37 % 251) as u8).collect::<Vec<u8>>();
        let originals = [
            encode(png::ColorType::Rgba, png::BitDepth::Eight, None, 16, 8, &ramp(16 * 8 * 4)),
            encode(png::ColorType::Rgb, png::BitDepth::Eight, None, 7, 5, &ramp(7 * 5 * 3)),
            encode(png::ColorType::Indexed, png::BitDepth::Four, Some(ramp(16 * 3)), 8, 4, &ramp(16)),
            encode(png::ColorType::Grayscale, png::BitDepth::Sixteen, None, 4, 4, &ramp(32)),
            dds(16, 16, 3, b"DXT1", None, &ramp(128 + 32 + 8)),
            dds(16, 8, 0, b"DXT5", None, &ramp(128)),
            dds(8, 8, 4, b"DX10", Some(98), &ramp(64 + 16 + 16 + 16)),
            dds(4, 4, 1, b"DX10", Some(28), &ramp(64)),
            INTERLACED_RGB_3X2.to_vec(),
        ];
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        // Every PNG chunk's checksum made right again after the damage, so the damage reaches the
        // decoder rather than the checksum test in front of it.
        fn crc32(bytes: &[u8]) -> u32 {
            !bytes.iter().fold(!0u32, |crc, &byte| (0..8).fold(crc ^ u32::from(byte), |c, _| if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 }))
        }
        let checksummed = |bytes: &mut Vec<u8>| {
            let mut at = 8;
            while let Some(length) = bytes.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize) {
                let end = at + 8 + length;
                if end + 4 > bytes.len() {
                    break;
                }
                let crc = crc32(&bytes[at + 4..end]);
                bytes[end..end + 4].copy_from_slice(&crc.to_be_bytes());
                at = end + 4;
            }
        };
        let (mut read_whole, mut pngs, mut pngs_decoded) = (0, 0, 0);
        for original in &originals {
            for _ in 0..2000 {
                let mut bytes = original.clone();
                match next() % 4 {
                    0 => (0..1 + next() % 4).for_each(|_| {
                        let at = next() as usize % bytes.len();
                        bytes[at] = next() as u8;
                    }),
                    1 => {
                        let at = next() as usize % bytes.len();
                        bytes[at] ^= 1 << (next() % 8);
                    }
                    2 => bytes.truncate(next() as usize % bytes.len()),
                    // The header's numbers, where a reader is most likely to trust them.
                    _ => {
                        let at = 8 + next() as usize % 24;
                        bytes[at] = [0, 1, 0xFF, 0x7F, 0x80, next() as u8][next() as usize % 6];
                    }
                }
                let picture = if original.starts_with(b"DDS ") {
                    read_dds_within(&bytes, &Limits::ANY)
                } else {
                    checksummed(&mut bytes);
                    pngs += 1;
                    let picture = read_png_within(&bytes, &Limits::ANY);
                    // Past the checksums and the signature: into the decoder's work.
                    if !picture.as_ref().is_err_and(|why| why.starts_with("CRC error") || why.contains("signature")) {
                        pngs_decoded += 1;
                    }
                    picture
                };
                let _ = header_size(&bytes);
                let _ = interlaced_packed_bytes(&bytes);
                if let Ok(picture) = picture {
                    read_whole += 1;
                    let _ = picture.clone().into_rgba();
                    let _ = picture.with_every_level();
                }
            }
        }
        // Some damage leaves a picture that can still be read (a changed texel, a palette entry).
        assert!(read_whole > 0);
        // Nearly all the damaged PNGs reach the decoder (a changed signature does not).
        assert_eq!(pngs, 5 * 2000);
        assert!(pngs_decoded > pngs * 9 / 10, "{pngs_decoded} of {pngs} damaged PNGs reached the decoder");
    }

    #[test]
    fn what_reading_a_file_takes_is_known_from_its_header() {
        let dir = temp("bytes");
        // 6x4 as RGBA with its levels (3x2, 1x1): 96 + 24 + 4 bytes, and the file twice over.
        let png = dir.join("tex1_2x2_0000000000000001_6.png");
        write_png(&png, 6, 4, &[9; 96]).unwrap();
        let size = std::fs::metadata(&png).unwrap().len() as usize;
        assert_eq!(header_size(&std::fs::read(&png).unwrap()), Some((6, 4)));
        assert_eq!(bytes_to_read(&png, &Limits::ANY), 2 * size + 124 + PNG_DECODER_BYTES);
        let read_back = read(&png, &Limits::ANY).unwrap();
        assert!(read_back.levels.iter().map(Vec::len).sum::<usize>() <= bytes_to_read(&png, &Limits::ANY));
        // With levels in files of their own, the largest of those is held while it is read.
        let (mip1, mip2) = (dir.join("tex1_2x2_0000000000000001_6_mip1.png"), dir.join("tex1_2x2_0000000000000001_6_mip2.png"));
        write_png(&mip1, 3, 2, &[8; 24]).unwrap();
        write_png(&mip2, 1, 1, &[7; 4]).unwrap();
        let largest = std::fs::metadata(&mip1).unwrap().len().max(std::fs::metadata(&mip2).unwrap().len()) as usize;
        assert_eq!(bytes_to_read(&png, &Limits::ANY), 2 * size + largest + 124 + PNG_DECODER_BYTES);
        assert_eq!(read(&png, &Limits::ANY).unwrap().levels, vec![vec![9; 96], vec![8; 24], vec![7; 4]]);
        // A level file that claims another size is not read at all: here one that claims to be
        // 4096 by 4096. The levels from there on are made from the one above.
        let mut claims = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        claims.extend_from_slice(&4096u32.to_be_bytes());
        claims.extend_from_slice(&4096u32.to_be_bytes());
        std::fs::write(&mip1, &claims).unwrap();
        assert_eq!(read(&png, &Limits::ANY).unwrap().levels, vec![vec![9; 96], vec![9; 24], vec![9; 4]]);
        std::fs::remove_file(&mip1).unwrap();
        std::fs::remove_file(&mip2).unwrap();
        // A DDS: 8x8, whatever its blocks, at most 256 + 64 + 16 + 4 as RGBA.
        let dds_file = dir.join("tex1_2x2_0000000000000002_6.dds");
        std::fs::write(&dds_file, dds(8, 8, 1, b"DXT1", None, &[0; 32])).unwrap();
        assert_eq!(bytes_to_read(&dds_file, &Limits::ANY), 2 * std::fs::metadata(&dds_file).unwrap().len() as usize + 340);
        // An interlaced PNG that is not RGBA holds its rows, packed, beside its RGBA texels: here
        // 3x2 of RGB, three bytes a texel, beside 3x2 and 1x1 as RGBA.
        let interlaced = dir.join("tex1_2x2_0000000000000006_6.png");
        std::fs::write(&interlaced, INTERLACED_RGB_3X2).unwrap();
        assert_eq!(bytes_to_read(&interlaced, &Limits::ANY), 2 * 87 + (24 + 4) + 3 * 6 + PNG_DECODER_BYTES);
        // What is refused after its header, or never read, needs no room.
        assert_eq!(bytes_to_read(&png, &Limits { original: None, max_side: 4 }), 0);
        let text = dir.join("tex1_2x2_0000000000000003_6.png");
        std::fs::write(&text, b"not a picture").unwrap();
        assert_eq!(bytes_to_read(&text, &Limits::ANY), 0);
        assert_eq!(bytes_to_read(&dir.join("missing.png"), &Limits::ANY), 0);
        let huge = dir.join("tex1_2x2_0000000000000004_6.png");
        std::fs::File::create(&huge).unwrap().set_len(97 << 20).unwrap();
        assert_eq!(bytes_to_read(&huge, &Limits::ANY), 0);
        // A header that claims more texels than a picture may have.
        let mut claims = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        claims.extend_from_slice(&16384u32.to_be_bytes());
        claims.extend_from_slice(&16384u32.to_be_bytes());
        let absurd = dir.join("tex1_2x2_0000000000000005_6.png");
        std::fs::write(&absurd, &claims).unwrap();
        assert_eq!(header_size(&claims), Some((16384, 16384)));
        assert_eq!(bytes_to_read(&absurd, &Limits::ANY), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pngs_are_widened_a_row_at_a_time_or_whole_when_interlaced() {
        // 3x2 RGB: the same texels whether the file stores its rows in order or interlaced.
        let texels = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18];
        let wanted: Vec<u8> = texels.chunks_exact(3).flat_map(|t| [t[0], t[1], t[2], 255]).collect();
        let mut plain = Vec::new();
        let mut encoder = png::Encoder::new(&mut plain, 3, 2);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&texels).unwrap();
        writer.finish().unwrap();
        assert_eq!(read_png(&plain).unwrap().levels[0], wanted);
        // The same picture interlaced.
        assert_eq!(read_png(&INTERLACED_RGB_3X2).unwrap().levels[0], wanted);
    }

    #[test]
    fn dds_files_are_read_compressed_or_plain() {
        // A BC1 block of one colour: both end colours pure red (RGB565 0xF800), every texel the first.
        let red = [0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0];
        let picture = read_dds(&dds(4, 4, 0, b"DXT1", None, &red)).unwrap();
        assert_eq!((picture.format, picture.levels.len()), (Format::Bc1, 1));
        assert_eq!(picture.level_rgba(0).unwrap()[..8], [255, 0, 0, 255, 255, 0, 0, 255]);
        // The same through the DX10 header, with all three levels of an 8x4 picture.
        let data = [red.as_slice(), &red, &red, &red].concat();
        let picture = read_dds(&dds(8, 4, 3, b"DX10", Some(71), &data)).unwrap();
        assert_eq!((picture.format, picture.levels.iter().map(Vec::len).collect::<Vec<_>>()), (Format::Bc1, vec![16, 8, 8]));
        // A level short: the whole ones are kept, and the reader makes the rest, decoded.
        let picture = read_dds(&dds(8, 4, 4, b"DX10", Some(71), &data[..24])).unwrap();
        assert_eq!(picture.levels.len(), 2);
        let whole = picture.with_every_level().unwrap();
        assert_eq!((whole.format, whole.levels.len()), (Format::Rgba8, 4));
        assert!(whole.levels.iter().all(|level| level.chunks_exact(4).all(|texel| texel == [255, 0, 0, 255])));
        assert_eq!(whole.levels[3].len(), 4);
        // BGRA through DX10, and the old headers' masks: A8R8G8B8 and 24-bit R8G8B8.
        let picture = read_dds(&dds(1, 1, 0, b"DX10", Some(87), &[3, 2, 1, 4])).unwrap();
        assert_eq!(picture.levels[0], [1, 2, 3, 4]);
        let mut old = dds(1, 1, 0, b"\0\0\0\0", None, &[3, 2, 1, 4]);
        old[80..84].copy_from_slice(&0x41u32.to_le_bytes());
        old[88..92].copy_from_slice(&32u32.to_le_bytes());
        for (at, mask) in [(92, 0xFF_0000u32), (96, 0xFF00), (100, 0xFF), (104, 0xFF00_0000)] {
            old[at..at + 4].copy_from_slice(&mask.to_le_bytes());
        }
        assert_eq!(read_dds(&old).unwrap().levels[0], [1, 2, 3, 4]);
        old[80..84].copy_from_slice(&0x40u32.to_le_bytes());
        old[88..92].copy_from_slice(&24u32.to_le_bytes());
        old.truncate(old.len() - 1);
        assert_eq!(read_dds(&old).unwrap().levels[0], [1, 2, 3, 255]);
        // Not read: other compressions, cube maps, files cut short.
        assert!(read_dds(&dds(4, 4, 0, b"ATI2", None, &[0; 16])).is_err());
        assert!(read_dds(&dds(4, 4, 0, b"DX10", Some(95), &[0; 16])).is_err());
        let mut cube = dds(4, 4, 0, b"DXT1", None, &red);
        cube[112..116].copy_from_slice(&0xFE00u32.to_le_bytes());
        assert!(read_dds(&cube).is_err());
        assert!(read_dds(&dds(4, 4, 0, b"DXT1", None, &red[..4])).is_err());
        assert!(read_dds(b"DDS ").is_err());
    }

    #[test]
    fn a_bc7_file_of_the_built_pack_reads_the_same_here() {
        let built = crate::dds::Texture { format: crate::dds::Format::Bc7, width: 6, height: 6, levels: vec![vec![9; 64], vec![8; 16], vec![7; 16]] };
        let picture = read_dds(&crate::dds::write(&built)).unwrap();
        assert_eq!((picture.format, picture.width, picture.height), (Format::Bc7, 6, 6));
        assert_eq!(picture.levels, built.levels);
        assert_eq!(picture.level_rgba(0), crate::dds::level_rgba(&built, 0));
    }
}
