//! The names the Dolphin emulator gives a game's textures, which texture packs made for it are
//! stored under and its texture dumps are written under.
//!
//! Taken from Dolphin's source (`VideoCommon/TextureInfo.cpp`, `HiresTextures.cpp`,
//! `TextureUtils.cpp`), not from memory. A texture is named
//!
//! ```text
//! tex1_<width>x<height>[_m]_<texture hash>[_<palette hash>]_<format>
//! ```
//!
//! `_m` is there when the game samples the texture with a mipmap filter (whatever number of
//! levels it has). The texture hash is XXH64 (seed 0) of the largest level's bytes as the
//! console stores them, whole blocks and all; the palette hash, only for the paletted formats,
//! is XXH64 of the palette entries from the lowest to the highest index the texture uses. Both
//! are written as 16 lower-case hex digits; the format is the console's number for it, in
//! decimal. A pack may put `$` in place of one of the hashes to stand for any.

use xxhash_rust::xxh64::xxh64;

/// What every texture's name starts with.
pub const PREFIX: &str = "tex1_";

/// The console's paletted formats: 4, 8 and 14 bits of index a texel.
const C4: u32 = 0x8;
const C8: u32 = 0x9;
const C14X2: u32 = 0xA;

/// A texture's name, in its parts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextureName {
    pub width: u32,
    pub height: u32,
    /// The game samples it with a mipmap filter.
    pub mipmapped: bool,
    pub texture: u64,
    /// The hash of the palette entries it uses, for a paletted texture.
    pub tlut: Option<u64>,
    pub format: u32,
}

impl TextureName {
    fn base(&self) -> String {
        format!("{PREFIX}{}x{}{}", self.width, self.height, if self.mipmapped { "_m" } else { "" })
    }

    fn tlut_part(&self) -> String {
        self.tlut.map_or(String::new(), |tlut| format!("_{tlut:016x}"))
    }

    /// The name itself: what a dump is written under and a pack's file is looked for under
    /// first.
    pub fn full(&self) -> String {
        format!("{}_{:016x}{}_{}", self.base(), self.texture, self.tlut_part(), self.format)
    }

    /// The name a pack gives a file that stands for this texture with any palette.
    pub fn any_tlut(&self) -> String {
        format!("{}_{:016x}_$_{}", self.base(), self.texture, self.format)
    }

    /// The name a pack gives a file that stands for any texture of this size and format with
    /// this palette (for a texture without a palette: any texture of this size and format).
    pub fn any_texture(&self) -> String {
        format!("{}_${}_{}", self.base(), self.tlut_part(), self.format)
    }

    /// The names a pack's file for this texture can have, the most particular first: the name
    /// itself and the one for any palette, as Dolphin looks for them; then, which Dolphin does not
    /// do, those two as the other way of sampling would name it (see
    /// [`TextureName::other_filtering`]); last the one for any texture of its size.
    pub fn candidates(&self) -> [String; 5] {
        let other = self.other_filtering();
        [self.full(), self.any_tlut(), other.full(), other.any_tlut(), self.any_texture()]
    }

    /// The same texture as a draw that samples it the other way (with a mipmap filter, or
    /// without) would name it. One texture is drawn both ways by different models, and a pack
    /// made by hand holds one picture of it: under the other name the texture would show that
    /// picture in some places and the built pack's or the original in the rest.
    pub fn other_filtering(&self) -> TextureName {
        TextureName { mipmapped: !self.mipmapped, ..self.clone() }
    }

    /// The file one level of the texture is dumped to: `_arb` marks a texture whose smaller
    /// levels are not plain smaller copies, `_mip<n>` a level below the largest.
    pub fn dump_file(&self, level: u32, arbitrary_mips: bool) -> String {
        let arb = if arbitrary_mips { "_arb" } else { "" };
        let mip = if level > 0 { format!("_mip{level}") } else { String::new() };
        format!("{}{arb}{mip}.png", self.full())
    }
}

/// The name of a texture: `base_level` holds the bytes of its largest level (every block the
/// level takes, as [`crate::texture_key`] is given them), `tlut` the palette memory from where
/// the texture's palette starts, for a paletted format. `None` for a paletted texture whose
/// palette is not all there.
pub fn texture_name(format: u32, width: u32, height: u32, mipmapped: bool, base_level: &[u8], tlut: &[u8]) -> Option<TextureName> {
    let texture = xxh64(base_level, 0);
    let tlut = match used_indices(format, base_level) {
        None => None,
        Some((min, max)) => Some(xxh64(tlut.get(2 * min..2 * (max + 1))?, 0)),
    };
    Some(TextureName { width, height, mipmapped, texture, tlut, format })
}

/// The lowest and highest palette index a paletted texture's bytes use, as Dolphin finds
/// them; `None` for a format without a palette.
fn used_indices(format: u32, data: &[u8]) -> Option<(usize, usize)> {
    let mut range: Option<(usize, usize)> = None;
    let mut see = |index: usize| {
        range = Some(range.map_or((index, index), |(min, max)| (min.min(index), max.max(index))));
    };
    match format {
        C4 => data.iter().for_each(|&b| {
            see(usize::from(b & 0xF));
            see(usize::from(b >> 4));
        }),
        C8 => data.iter().for_each(|&b| see(usize::from(b))),
        // Dolphin reads one byte of each 16-bit texel here (`Common::swap16(m_data[i])` swaps a
        // single byte widened to 16 bits), so the index it sees is the texel's high byte with
        // the low byte as zero. The name must come out as Dolphin's does, so this does the same.
        C14X2 => data.iter().step_by(2).for_each(|&b| see((usize::from(b) << 8) & 0x3FFF)),
        _ => return None,
    }
    // A paletted texture with no bytes has no name in Dolphin either (its data is not valid).
    Some(range.unwrap_or((0, 0)))
}

/// What a file of a pack is, from its name without the extension: the name it stands for (see
/// [`TextureName::candidates`]) and whether it is marked `_arb`; `None` for a file that is not
/// a texture's largest level (another prefix, or a `_mip<n>` file, which belongs to the file
/// named without it). Capitals are taken as small letters, as the file system of the player's
/// machine takes them (a pack made on Windows may have its hashes in capitals).
pub fn pack_file(stem: &str) -> Option<(String, bool)> {
    let stem = stem.to_ascii_lowercase();
    let stem = stem.as_str();
    if !stem.starts_with(PREFIX) {
        return None;
    }
    if let Some((_, level)) = stem.rsplit_once("_mip")
        && !level.is_empty()
        && level.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(match stem.rfind("_arb") {
        Some(at) => (format!("{}{}", &stem[..at], &stem[at + 4..]), true),
        None => (stem.to_string(), false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xxh64_is_the_reference_one() {
        // The reference implementation's own test values for seed 0.
        assert_eq!(xxh64(b"", 0), 0xEF46_DB37_51D8_E999);
        assert_eq!(xxh64(b"a", 0), 0xD24E_C4F1_A98C_6E5B);
        assert_eq!(xxh64(b"abc", 0), 0x44BC_2CF5_AD77_0999);
    }

    #[test]
    fn a_name_has_size_mip_marker_hash_and_format() {
        let data = [7u8; 32];
        let name = texture_name(14, 64, 32, false, &data, &[]).unwrap();
        assert_eq!(name.full(), format!("tex1_64x32_{:016x}_14", xxh64(&data, 0)));
        let mipped = texture_name(14, 64, 32, true, &data, &[]).unwrap();
        assert_eq!(mipped.full(), format!("tex1_64x32_m_{:016x}_14", xxh64(&data, 0)));
        assert_eq!(mipped.any_tlut(), format!("tex1_64x32_m_{:016x}_$_14", xxh64(&data, 0)));
        assert_eq!(mipped.any_texture(), "tex1_64x32_m_$_14");
        // A file for the other way of sampling stands in before one for any texture of the size.
        assert_eq!(
            mipped.candidates(),
            [mipped.full(), mipped.any_tlut(), name.full(), name.any_tlut(), mipped.any_texture()].map(String::from)
        );
        assert_eq!(name.other_filtering(), TextureName { mipmapped: true, ..name.clone() });
        assert_eq!(name.dump_file(0, false), format!("{}.png", name.full()));
        assert_eq!(name.dump_file(2, true), format!("{}_arb_mip2.png", name.full()));
        // A hash with leading zeros keeps its sixteen digits.
        let name = TextureName { width: 1, height: 1, mipmapped: false, texture: 0xAB, tlut: Some(1), format: 9 };
        assert_eq!(name.full(), "tex1_1x1_00000000000000ab_0000000000000001_9");
        assert_eq!(name.any_tlut(), "tex1_1x1_00000000000000ab_$_9");
        assert_eq!(name.any_texture(), "tex1_1x1_$_0000000000000001_9");
    }

    #[test]
    fn a_palette_is_hashed_over_the_entries_the_texture_uses() {
        // Sixteen entries of two bytes, each entry's bytes its own number.
        let tlut: Vec<u8> = (0..32).collect();
        // C4: nibbles 2, 5, 3 and 5 are used, so entries 2 to 5.
        let c4 = texture_name(C4, 8, 8, false, &[0x25, 0x35], &tlut).unwrap();
        assert_eq!(c4.tlut, Some(xxh64(&tlut[4..12], 0)));
        // Entries the texture does not use do not change the name.
        let mut other = tlut.clone();
        other[0] = 99;
        other[31] = 99;
        assert_eq!(texture_name(C4, 8, 8, false, &[0x25, 0x35], &other), Some(c4.clone()));
        other[5] = 99;
        assert_ne!(texture_name(C4, 8, 8, false, &[0x25, 0x35], &other), Some(c4));
        // C8: whole bytes.
        let tlut: Vec<u8> = (0..=255).flat_map(|i| [i, i]).collect();
        let c8 = texture_name(C8, 8, 4, false, &[9, 200, 17], &tlut).unwrap();
        assert_eq!(c8.tlut, Some(xxh64(&tlut[18..402], 0)));
        assert_eq!(c8.full(), format!("tex1_8x4_{:016x}_{:016x}_9", xxh64(&[9, 200, 17], 0), xxh64(&tlut[18..402], 0)));
        // C14X2, as Dolphin does it: the high byte of each texel, the low one taken as zero.
        let tlut = vec![3u8; 2 * 0x400];
        let c14 = texture_name(C14X2, 4, 4, false, &[0x01, 0xFF, 0x43, 0x00], &tlut).unwrap();
        assert_eq!(c14.tlut, Some(xxh64(&tlut[2 * 0x100..2 * 0x301], 0)));
        // A palette that is not all there: no name.
        assert_eq!(texture_name(C8, 8, 4, false, &[9, 200], &tlut[..40]), None);
        // No palette, no palette hash, whatever palette memory holds.
        assert_eq!(texture_name(1, 8, 4, false, &[9, 200], &tlut).unwrap().tlut, None);
    }

    #[test]
    fn pack_files_are_known_by_their_names() {
        assert_eq!(pack_file("tex1_64x64_m_0123456789abcdef_14"), Some(("tex1_64x64_m_0123456789abcdef_14".into(), false)));
        assert_eq!(pack_file("tex1_64x64_m_0123456789abcdef_14_arb"), Some(("tex1_64x64_m_0123456789abcdef_14".into(), true)));
        assert_eq!(pack_file("tex1_8x8_$_00000000000000ff_9"), Some(("tex1_8x8_$_00000000000000ff_9".into(), false)));
        // Smaller levels belong to the file named without `_mip<n>`.
        assert_eq!(pack_file("tex1_64x64_m_0123456789abcdef_14_mip1"), None);
        assert_eq!(pack_file("tex1_64x64_m_0123456789abcdef_14_arb_mip12"), None);
        // Capitals in a name (the hash's digits, the marks) make no difference.
        assert_eq!(pack_file("TEX1_64x64_M_0123456789ABCDEF_14_ARB"), Some(("tex1_64x64_m_0123456789abcdef_14".into(), true)));
        assert_eq!(pack_file("Tex1_64x64_0123456789ABCDEF_14_MIP2"), None);
        // Other things Dolphin dumps or a folder holds.
        assert_eq!(pack_file("efb1_n000001_640x528_6"), None);
        assert_eq!(pack_file("readme"), None);
    }
}
