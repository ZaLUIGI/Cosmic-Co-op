//! BRFNT bitmap fonts (`RFNT`): glyph sheets plus per-glyph widths and a character map.
//!
//! The launcher draws its text with these, so its lettering is the game's own.

use super::{be, gxtex};
use std::collections::HashMap;

/// Where one glyph sits in the sheets and how it is spaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glyph {
    /// Which sheet the glyph is on.
    pub sheet: u32,
    /// Top-left corner of the glyph's cell on the sheet, in pixels.
    pub x: u32,
    pub y: u32,
    /// Gap before the glyph's pixels.
    pub left: i32,
    /// Width of the glyph's pixels inside its cell.
    pub width: u32,
    /// How far the pen moves to the next character.
    pub advance: i32,
}

/// One glyph sheet as RGBA. White with alpha for single-channel sheets, so the text can be
/// tinted; intensity and alpha for two-channel sheets, which keeps outlines dark.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The HD texture pack's sharper copy, drawn in its place: its width, height and pixels.
    pub hd: Option<(u32, u32, Vec<u8>)>,
}

#[derive(Clone, Debug)]
pub struct BitmapFont {
    pub name: String,
    /// Height of every glyph cell in pixels.
    pub cell_height: u32,
    pub cell_width: u32,
    /// Distance from the top of a cell to the baseline.
    pub baseline: i32,
    /// Distance between the tops of two lines.
    pub line_feed: i32,
    /// Font height (ascent plus descent) as the font itself reports it.
    pub height: u32,
    pub sheets: Vec<Sheet>,
    pub glyphs: HashMap<char, Glyph>,
    /// Drawn in place of characters the font does not have.
    pub fallback: Option<Glyph>,
}

impl BitmapFont {
    pub fn glyph(&self, ch: char) -> Option<&Glyph> {
        self.glyphs.get(&ch).or(self.fallback.as_ref())
    }

    /// Width of `text` in font pixels (no scaling), on one line.
    pub fn measure(&self, text: &str) -> i32 {
        text.chars()
            .filter_map(|c| self.glyph(c))
            .map(|g| g.advance)
            .sum()
    }

    /// True if the font has its own glyph for every character of `text`.
    pub fn covers(&self, text: &str) -> bool {
        text.chars().all(|c| self.glyphs.contains_key(&c))
    }
}

const MAX_GLYPHS: usize = 70_000;
const MAX_BLOCKS: usize = 4096;

struct Widths {
    left: i8,
    glyph: u8,
    advance: i8,
}

/// The key the HD texture pack knows each of a font's sheets by (`sb4_hd::texture_key`): the
/// key the game's renderer computes for the same bytes when the game uploads a sheet.
pub fn sheet_keys(data: &[u8]) -> Option<Vec<u64>> {
    if data.get(..4)? != b"RFNT" || be::u16(data, 4)? != 0xFEFF {
        return None;
    }
    let tglp = be::u32(data, find_block(data, b"FINF")? + 8)? as usize;
    let sheet_size = be::u32(data, tglp + 4)? as usize;
    let sheet_count = be::u16(data, tglp + 8)? as usize;
    let format = (be::u16(data, tglp + 10)? & 0x7FFF) as u32;
    let (width, height) = (be::u16(data, tglp + 16)? as u32, be::u16(data, tglp + 18)? as u32);
    let sheet_data = be::u32(data, tglp + 20)? as usize;
    if sheet_count > 512 || gxtex::is_indexed(format) {
        return None;
    }
    let size = gxtex::encoded_size(format, width, height)?;
    (0..sheet_count)
        .map(|i| {
            let start = sheet_data.checked_add(i.checked_mul(sheet_size)?)?;
            Some(sb4_hd::texture_key(format, width, height, data.get(start..start.checked_add(size)?)?, None))
        })
        .collect()
}

/// Parses a font. `None` if the data is not a BRFNT or its tables are inconsistent.
pub fn decode(data: &[u8], name: &str) -> Option<BitmapFont> {
    if data.get(..4)? != b"RFNT" || be::u16(data, 4)? != 0xFEFF {
        return None;
    }
    // FINF: font information, with pointers to the other tables.
    let finf = find_block(data, b"FINF")?;
    let line_feed = be::u8(data, finf + 1)? as i8 as i32;
    let alter_index = be::u16(data, finf + 2)? as usize;
    let default_widths = Widths {
        left: be::u8(data, finf + 4)? as i8,
        glyph: be::u8(data, finf + 5)?,
        advance: be::u8(data, finf + 6)? as i8,
    };
    let tglp = be::u32(data, finf + 8)? as usize;
    let mut cwdh = be::u32(data, finf + 12)? as usize;
    let mut cmap = be::u32(data, finf + 16)? as usize;
    let height = be::u8(data, finf + 20)? as u32;

    // TGLP: the glyph sheets.
    let cell_width = be::u8(data, tglp)? as u32;
    let cell_height = be::u8(data, tglp + 1)? as u32;
    let baseline = be::u8(data, tglp + 2)? as i8 as i32;
    let sheet_size = be::u32(data, tglp + 4)? as usize;
    let sheet_count = be::u16(data, tglp + 8)? as usize;
    let sheet_format = (be::u16(data, tglp + 10)? & 0x7FFF) as u32;
    let cells_per_row = be::u16(data, tglp + 12)? as u32;
    let cells_per_column = be::u16(data, tglp + 14)? as u32;
    let sheet_width = be::u16(data, tglp + 16)? as u32;
    let sheet_height = be::u16(data, tglp + 18)? as u32;
    let sheet_data = be::u32(data, tglp + 20)? as usize;
    if cell_width == 0
        || cell_height == 0
        || cells_per_row == 0
        || cells_per_column == 0
        || sheet_count == 0
        || sheet_count > 512
    {
        return None;
    }
    let mut sheets = Vec::with_capacity(sheet_count);
    for i in 0..sheet_count {
        let bytes = data.get(sheet_data.checked_add(i.checked_mul(sheet_size)?)?..)?;
        let mut rgba = gxtex::decode(sheet_format, sheet_width, sheet_height, bytes, None)?;
        let mut hd = super::hd::copy_of(sheet_format, sheet_width, sheet_height, bytes);
        if matches!(sheet_format, gxtex::I4 | gxtex::I8) {
            let hd_pixels = hd.as_mut().map(|(_, _, p)| p.chunks_exact_mut(4)).into_iter().flatten();
            for px in rgba.chunks_exact_mut(4).chain(hd_pixels) {
                px[0] = 255;
                px[1] = 255;
                px[2] = 255;
            }
        }
        sheets.push(Sheet {
            width: sheet_width,
            height: sheet_height,
            rgba,
            hd,
        });
    }
    let cells_per_sheet = cells_per_row * cells_per_column;
    let glyph_capacity = cells_per_sheet as usize * sheet_count;

    // CWDH: widths per glyph index, as a chain of ranges.
    let mut widths: HashMap<usize, Widths> = HashMap::new();
    let mut guard = 0;
    while cwdh != 0 && guard < MAX_BLOCKS {
        guard += 1;
        let begin = be::u16(data, cwdh)? as usize;
        let end = be::u16(data, cwdh + 2)? as usize;
        let next = be::u32(data, cwdh + 4)? as usize;
        if end < begin {
            return None;
        }
        for (n, index) in (begin..=end).enumerate() {
            let o = cwdh + 8 + n * 3;
            widths.insert(
                index,
                Widths {
                    left: be::u8(data, o)? as i8,
                    glyph: be::u8(data, o + 1)?,
                    advance: be::u8(data, o + 2)? as i8,
                },
            );
        }
        cwdh = next;
    }

    let make_glyph = |index: usize| -> Option<Glyph> {
        if index >= glyph_capacity {
            return None;
        }
        let w = widths.get(&index).unwrap_or(&default_widths);
        let cell = index as u32 % cells_per_sheet;
        Some(Glyph {
            sheet: index as u32 / cells_per_sheet,
            x: (cell % cells_per_row) * (cell_width + 1) + 1,
            y: (cell / cells_per_row) * (cell_height + 1) + 1,
            left: w.left as i32,
            width: (w.glyph as u32).min(cell_width),
            advance: w.advance as i32,
        })
    };

    // CMAP: character code to glyph index, as a chain of ranges with three encodings.
    let mut glyphs: HashMap<char, Glyph> = HashMap::new();
    let add = |code: u32, index: usize, glyphs: &mut HashMap<char, Glyph>| {
        if index == 0xFFFF {
            return;
        }
        if let (Some(ch), Some(glyph)) = (char::from_u32(code), make_glyph(index)) {
            glyphs.entry(ch).or_insert(glyph);
        }
    };
    guard = 0;
    while cmap != 0 && guard < MAX_BLOCKS {
        guard += 1;
        let begin = be::u16(data, cmap)? as u32;
        let end = be::u16(data, cmap + 2)? as u32;
        let method = be::u16(data, cmap + 4)?;
        let next = be::u32(data, cmap + 8)? as usize;
        let body = cmap + 12;
        match method {
            // Direct: consecutive codes map to consecutive glyphs.
            0 => {
                let first = be::u16(data, body)? as usize;
                if end >= begin {
                    for code in begin..=end {
                        add(code, first + (code - begin) as usize, &mut glyphs);
                    }
                }
            }
            // Table: one glyph index per code in the range.
            1 => {
                if end >= begin {
                    for code in begin..=end {
                        let index = be::u16(data, body + (code - begin) as usize * 2)? as usize;
                        add(code, index, &mut glyphs);
                    }
                }
            }
            // Scan: a list of (code, glyph index) pairs.
            2 => {
                let count = be::u16(data, body)? as usize;
                for i in 0..count {
                    let code = be::u16(data, body + 2 + i * 4)? as u32;
                    let index = be::u16(data, body + 4 + i * 4)? as usize;
                    add(code, index, &mut glyphs);
                }
            }
            _ => return None,
        }
        if glyphs.len() > MAX_GLYPHS {
            return None;
        }
        cmap = next;
    }
    if glyphs.is_empty() {
        return None;
    }

    Some(BitmapFont {
        name: name.to_string(),
        cell_height,
        cell_width,
        baseline,
        line_feed,
        height: if height == 0 { cell_height } else { height },
        sheets,
        fallback: make_glyph(alter_index),
        glyphs,
    })
}

/// Offset of the data (after the 8-byte block header) of the first block with this magic.
fn find_block(data: &[u8], magic: &[u8; 4]) -> Option<usize> {
    let mut offset = be::u16(data, 12)? as usize;
    let count = be::u16(data, 14)? as usize;
    for _ in 0..count.min(MAX_BLOCKS) {
        let size = be::u32(data, offset + 4)? as usize;
        if data.get(offset..offset + 4)? == magic {
            return Some(offset + 8);
        }
        if size < 8 {
            return None;
        }
        offset = offset.checked_add(size)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::encode::{FontSpec, GlyphSpec, brfnt_build};
    use super::*;

    /// A font whose glyph for code `c` is a solid block `c % 5 + 2` pixels wide.
    fn spec(codes: &[u16], format: u32) -> FontSpec {
        let (cw, ch) = (10u32, 12u32);
        FontSpec {
            cell_width: cw,
            cell_height: ch,
            baseline: 9,
            line_feed: 14,
            sheet_width: 64,
            sheet_height: 32,
            sheet_format: format,
            alter_code: codes[0],
            glyphs: codes
                .iter()
                .map(|&code| {
                    let width = (code % 5 + 2) as u32;
                    let mut alpha = vec![0u8; (cw * ch) as usize];
                    for y in 0..ch {
                        for x in 0..width {
                            alpha[(y * cw + x) as usize] = 255;
                        }
                    }
                    GlyphSpec {
                        code,
                        left: 1,
                        width: width as u8,
                        advance: width as i8 + 2,
                        alpha,
                    }
                })
                .collect(),
        }
    }

    fn alpha_at(font: &BitmapFont, glyph: &Glyph, x: u32, y: u32) -> u8 {
        let sheet = &font.sheets[glyph.sheet as usize];
        sheet.rgba[(((glyph.y + y) * sheet.width + glyph.x + x) * 4 + 3) as usize]
    }

    #[test]
    fn glyphs_land_where_the_map_says() {
        // 'A'..'F' are consecutive (direct map), the rest are scattered (scan map), and there are
        // enough glyphs to need a second sheet (64x32 holds 5x2 cells of 10x12).
        let codes: Vec<u16> = (0x41..=0x46)
            .chain([0x20, 0x61, 0xE9, 0x3042, 0x263A])
            .collect();
        let font = decode(&brfnt_build(&spec(&codes, gxtex::I4)), "test.brfnt").unwrap();
        assert_eq!(font.cell_height, 12);
        assert_eq!(font.baseline, 9);
        assert_eq!(font.line_feed, 14);
        assert_eq!(font.sheets.len(), 2);
        assert_eq!(font.glyphs.len(), codes.len());
        for &code in &codes {
            let ch = char::from_u32(code as u32).unwrap();
            let glyph = font.glyphs[&ch];
            let width = (code % 5 + 2) as u32;
            assert_eq!(glyph.width, width, "{ch:?}");
            assert_eq!(glyph.advance, width as i32 + 2);
            assert_eq!(glyph.left, 1);
            // The solid block is inside the cell, and the pixel to its right is empty.
            assert_eq!(alpha_at(&font, &glyph, 0, 0), 255, "{ch:?}");
            assert_eq!(alpha_at(&font, &glyph, width - 1, 11), 255, "{ch:?}");
            assert_eq!(alpha_at(&font, &glyph, width, 5), 0, "{ch:?}");
        }
        // Single-channel sheets come out white so they can be tinted.
        let a = font.glyphs[&'A'];
        let sheet = &font.sheets[a.sheet as usize];
        let i = ((a.y * sheet.width + a.x) * 4) as usize;
        assert_eq!(&sheet.rgba[i..i + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn measure_and_fallback() {
        let codes: Vec<u16> = (0x41..=0x44).collect();
        let font = decode(&brfnt_build(&spec(&codes, gxtex::I4)), "t").unwrap();
        // A=0x41 -> width 2, advance 4; B -> 5; C -> 6; D -> 7.
        assert_eq!(font.measure("ABCD"), 4 + 5 + 6 + 7);
        assert!(font.covers("ABBA"));
        assert!(!font.covers("ABE"));
        // Unknown characters use the alternate glyph ('A' here).
        assert_eq!(font.measure("?"), 4);
        assert_eq!(font.glyph('?'), font.glyphs.get(&'A'));
    }

    #[test]
    fn two_channel_sheets_keep_their_intensity() {
        let codes: Vec<u16> = (0x30..=0x33).collect();
        let font = decode(&brfnt_build(&spec(&codes, gxtex::IA4)), "t").unwrap();
        let g = font.glyphs[&'0'];
        assert_eq!(alpha_at(&font, &g, 0, 0), 255);
        assert_eq!(alpha_at(&font, &g, g.width, 0), 0);
    }

    #[test]
    fn table_map_is_understood() {
        // Hand-patch the scan block of a built font into a table block is fiddly; build the
        // CMAP by hand instead on top of a font with one direct range.
        let codes: Vec<u16> = (0x41..=0x43).collect();
        let mut file = brfnt_build(&spec(&codes, gxtex::I4));
        // Append a table CMAP covering 0x61..=0x63 -> glyphs 2, none, 0 and link it in.
        let direct_cmap = {
            let finf = find_block(&file, b"FINF").unwrap();
            be::u32(&file, finf + 16).unwrap() as usize
        };
        let new_block = file.len();
        file.extend_from_slice(b"CMAP");
        file.extend_from_slice(&(8u32 + 12 + 6 + 2).to_be_bytes());
        file.extend_from_slice(&0x61u16.to_be_bytes());
        file.extend_from_slice(&0x63u16.to_be_bytes());
        file.extend_from_slice(&1u16.to_be_bytes());
        file.extend_from_slice(&0u16.to_be_bytes());
        file.extend_from_slice(&0u32.to_be_bytes());
        for index in [2u16, 0xFFFF, 0] {
            file.extend_from_slice(&index.to_be_bytes());
        }
        file.extend_from_slice(&[0, 0]);
        file[direct_cmap + 8..direct_cmap + 12]
            .copy_from_slice(&((new_block + 8) as u32).to_be_bytes());
        let blocks = be::u16(&file, 14).unwrap() + 1;
        file[14..16].copy_from_slice(&blocks.to_be_bytes());

        let font = decode(&file, "t").unwrap();
        assert_eq!(font.glyphs[&'a'], font.glyphs[&'C']);
        assert_eq!(font.glyphs[&'c'], font.glyphs[&'A']);
        assert!(!font.glyphs.contains_key(&'b'));
    }

    #[test]
    fn damaged_fonts_never_panic() {
        assert!(decode(b"RFNT", "t").is_none());
        assert!(decode(&[0; 128], "t").is_none());
        let codes: Vec<u16> = (0x41..=0x4A).collect();
        let file = brfnt_build(&spec(&codes, gxtex::I4));
        for cut in (0..file.len()).step_by(5) {
            let _ = decode(&file[..cut], "t");
        }
        for i in 0x10..0x60 {
            let mut bad = file.clone();
            bad[i] ^= 0xFF;
            let _ = decode(&bad, "t");
        }
    }
}
