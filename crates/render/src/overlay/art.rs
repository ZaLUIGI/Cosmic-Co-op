//! The pictures the overlay is drawn from: lettering and panel pieces read from the player's own
//! game files when the overlay is first switched on, packed into one atlas.
//!
//! Nothing is drawn or made up here. If any piece is missing the overlay is not shown (the
//! caller logs why), so a damaged or partial game folder never stops the game.

use sb4_formats::archive::Archive;
use sb4_formats::brfnt::{self, BitmapFont};
use sb4_formats::{Image, gxtex, tpl};
use std::collections::HashMap;
use std::path::Path;

pub const ATLAS_SIZE: u32 = 1024;
/// Levels of the atlas's mip chain: the text is drawn smaller than the font's own size on small windows.
pub const ATLAS_LEVELS: u32 = 4;
/// Empty texels kept around every piece, so neighbours do not bleed into each other.
const PADDING: u32 = 4;

/// A rectangle of the atlas in texels: left, top, right, bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Piece {
    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }
}

/// One glyph of a font, placed in the atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphArt {
    /// The glyph's cell, as wide as the glyph's pixels and as tall as the font's cells.
    pub piece: Piece,
    /// Gap before the glyph's pixels, and how far the pen moves on, in font pixels.
    pub left: f32,
    pub advance: f32,
}

#[derive(Clone, Debug, Default)]
pub struct FontArt {
    pub glyphs: HashMap<char, GlyphArt>,
    /// Height of a glyph cell in font pixels, and the distance from its top to the baseline.
    pub cell_height: f32,
    pub baseline: f32,
    /// The widest advance of a digit, for numbers whose digits all take the same room.
    pub digit_advance: f32,
}

impl FontArt {
    pub fn glyph(&self, c: char) -> Option<&GlyphArt> {
        self.glyphs.get(&c)
    }
}

/// A picture that is stretched into boxes: the top left corner of the box, whose other corners are
/// its mirror images and whose edges and middle are its last row and column.
#[derive(Clone, Copy, Debug)]
pub struct Corner {
    pub piece: Piece,
}

/// The atlas's pixels (all mip levels) and where everything is in it.
pub struct Art {
    pub mips: Vec<Vec<u8>>,
    /// The game's menu text, its HUD numerals and its lettering for titles.
    pub body: FontArt,
    pub numbers: FontArt,
    pub title: FontArt,
    /// A solid white texel the game stretches for flat fills.
    pub filler: Piece,
    /// The game's rounded name plate, for the panel's body, and its outline.
    pub plate: Corner,
    pub outline: Option<Corner>,
    /// The dot of the game's dotted rules.
    pub dot: Option<Piece>,
}

fn read_archive(files: &Path, rel: &str) -> Option<Archive> {
    Archive::open(std::fs::read(files.join(rel)).ok()?)
}

pub(crate) fn picture(files: &Path, rel: &str, inner: &str) -> Option<Image> {
    let archive = read_archive(files, rel)?;
    let file = archive.find_suffix(inner)?;
    let mut image = tpl::decode(archive.bytes(file), file.name()).into_iter().next()?;
    // A single-channel picture is a mask: white wherever it is solid, to be tinted.
    if matches!(image.format, gxtex::I4 | gxtex::I8) {
        for px in image.rgba.chunks_exact_mut(4) {
            px[..3].fill(255);
        }
    }
    Some(image)
}

pub(crate) fn first_picture(files: &Path, options: &[(&str, &str)]) -> Option<Image> {
    options.iter().find_map(|(rel, inner)| picture(files, rel, inner))
}

/// The language folders of the game, the English ones first.
pub(crate) fn languages(files: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(files.join("LocalizeData"))
        .map(|dir| dir.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).collect())
        .unwrap_or_default();
    found.sort_by_key(|name| (!name.eq_ignore_ascii_case("UsEnglish"), name.clone()));
    found
}

/// A font out of the first language's `Font.arc` that has it.
pub(crate) fn font(files: &Path, name: &str) -> Option<BitmapFont> {
    languages(files).iter().find_map(|lang| {
        let archive = read_archive(files, &format!("LocalizeData/{lang}/LayoutData/Font.arc"))?;
        let file = archive.find_suffix(&format!("/{name}.brfnt")).or_else(|| archive.find_suffix(&format!("{name}.brfnt")))?;
        brfnt::decode(archive.bytes(file), name)
    })
}

/// What gets packed: a name and its pixels.
struct Item {
    key: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Packs the items into rows of an atlas, tallest first; returns each one's top left corner.
fn pack(items: &[Item]) -> Result<Vec<(u32, u32)>, String> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse((items[i].height, items[i].width)));
    let mut at = vec![(0, 0); items.len()];
    let (mut x, mut y, mut row) = (PADDING, PADDING, 0);
    for i in order {
        let item = &items[i];
        if x + item.width + PADDING > ATLAS_SIZE {
            x = PADDING;
            y += row + PADDING;
            row = 0;
        }
        if y + item.height + PADDING > ATLAS_SIZE || item.width + 2 * PADDING > ATLAS_SIZE {
            return Err(format!("the pieces ({}) do not fit in the {ATLAS_SIZE}-pixel atlas", item.key));
        }
        at[i] = (x, y);
        x += item.width + PADDING;
        row = row.max(item.height);
    }
    Ok(at)
}

/// The next mip level: each texel the average of four, weighted by alpha so see-through texels
/// do not darken the edges of letters.
fn halve(src: &[u8], size: u32) -> Vec<u8> {
    let half = size / 2;
    let mut out = vec![0u8; (half * half * 4) as usize];
    for y in 0..half {
        for x in 0..half {
            let (mut sum, mut weight) = ([0u32; 3], 0u32);
            let mut alpha = 0u32;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = &src[(((2 * y + dy) * size + 2 * x + dx) * 4) as usize..][..4];
                let a = u32::from(p[3]);
                for c in 0..3 {
                    sum[c] += u32::from(p[c]) * a;
                }
                weight += a;
                alpha += a;
            }
            let o = &mut out[((y * half + x) * 4) as usize..][..4];
            if weight > 0 {
                for c in 0..3 {
                    o[c] = (sum[c] / weight) as u8;
                }
            }
            o[3] = (alpha / 4) as u8;
        }
    }
    out
}

fn mip_chain(base: Vec<u8>) -> Vec<Vec<u8>> {
    let mut mips = vec![base];
    let mut size = ATLAS_SIZE;
    for _ in 1..ATLAS_LEVELS {
        let next = halve(mips.last().unwrap(), size);
        size /= 2;
        mips.push(next);
    }
    mips
}

/// The characters the overlay and the VR options write, which the fonts must have.
const TEXT: &str = " ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.,:;%()/-+x*<>\u{b0}\u{d7}";

impl Art {
    /// Reads the pieces from the game's `files` folder and packs them.
    pub fn load(files: &Path) -> Result<Art, String> {
        let body = font(files, "MessageFont26").ok_or("the game's message font (MessageFont26) is missing")?;
        let numbers = font(files, "NumberFont").ok_or("the game's number font (NumberFont) is missing")?;
        let title = font(files, "MenuFont64").ok_or("the game's menu font (MenuFont64) is missing")?;
        let filler = first_picture(
            files,
            &[
                ("LayoutData/TitleLogo.arc", "timg/MyBase.tpl"),
                ("LayoutData/SysInfoWindow.arc", "timg/MyBase.tpl"),
                ("LayoutData/PauseMenu.arc", "timg/ImBase.tpl"),
                ("LayoutData/InformationWindow.arc", "timg/Base.tpl"),
            ],
        )
        .filter(|i| i.rgba.iter().all(|b| *b == 255))
        .ok_or("the game's flat white fill texture is missing")?;
        let plate = picture(files, "LayoutData/GalaxyNamePlate.arc", "timg/MyFileNamePlate.tpl").ok_or("the game's name plate picture is missing")?;
        let outline = picture(files, "LayoutData/GalaxyNamePlate.arc", "timg/MyFileNamePlateOutLine.tpl");
        let dot = first_picture(files, &[("LayoutData/GalaxyInfo.arc", "timg/MyDotLine.tpl"), ("LayoutData/FileInfo.arc", "timg/MyDotLine.tpl")]);

        let mut items: Vec<Item> = Vec::new();
        // Only the font sheets that hold a character the overlay writes.
        for (name, font, text) in [("body", &body, TEXT), ("numbers", &numbers, "0123456789+ "), ("title", &title, "FPS ")] {
            let mut used: Vec<u32> = text.chars().filter_map(|c| font.glyphs.get(&c)).map(|g| g.sheet).collect();
            used.sort_unstable();
            used.dedup();
            for &s in &used {
                let sheet = font.sheets.get(s as usize).ok_or("a font's glyph sheet is missing")?;
                items.push(Item { key: format!("{name}:{s}"), width: sheet.width, height: sheet.height, rgba: sheet.rgba.clone() });
            }
        }
        let mut add = |key: &str, image: &Image| {
            items.push(Item { key: key.into(), width: image.width, height: image.height, rgba: image.rgba.clone() });
        };
        add("filler", &filler);
        add("plate", &plate);
        if let Some(o) = &outline {
            add("outline", o);
        }
        if let Some(d) = &dot {
            add("dot", d);
        }
        let at = pack(&items)?;
        let mut base = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
        let mut place: HashMap<&str, Piece> = HashMap::new();
        for (item, &(x, y)) in items.iter().zip(&at) {
            for row in 0..item.height {
                let src = &item.rgba[(row * item.width * 4) as usize..][..(item.width * 4) as usize];
                base[(((y + row) * ATLAS_SIZE + x) * 4) as usize..][..src.len()].copy_from_slice(src);
            }
            place.insert(&item.key, Piece { x0: x as f32, y0: y as f32, x1: (x + item.width) as f32, y1: (y + item.height) as f32 });
        }

        let font_art = |name: &str, font: &BitmapFont, text: &str| {
            let mut art = FontArt { cell_height: font.cell_height as f32, baseline: font.baseline as f32, ..FontArt::default() };
            for c in text.chars() {
                let Some(g) = font.glyphs.get(&c) else { continue };
                let Some(sheet) = place.get(format!("{name}:{}", g.sheet).as_str()) else { continue };
                let (x, y) = (sheet.x0 + g.x as f32, sheet.y0 + g.y as f32);
                art.glyphs.insert(
                    c,
                    GlyphArt {
                        piece: Piece { x0: x, y0: y, x1: x + g.width as f32, y1: y + font.cell_height as f32 },
                        left: g.left as f32,
                        advance: g.advance as f32,
                    },
                );
            }
            art.digit_advance = ('0'..='9').filter_map(|c| art.glyphs.get(&c)).map(|g| g.advance).fold(0.0, f32::max);
            art
        };
        let missing = |font: &FontArt, what: &str| (!font.glyphs.contains_key(&'0')).then(|| format!("{what} lacks its digits"));
        let art = Art {
            body: font_art("body", &body, TEXT),
            numbers: font_art("numbers", &numbers, "0123456789+ "),
            title: font_art("title", &title, "FPS "),
            filler: place["filler"],
            plate: Corner { piece: place["plate"] },
            outline: place.get("outline").map(|&piece| Corner { piece }),
            dot: place.get("dot").copied(),
            mips: mip_chain(base),
        };
        if let Some(why) = missing(&art.body, "the message font").or_else(|| missing(&art.numbers, "the number font")) {
            return Err(why);
        }
        for c in "FPS".chars() {
            if !art.title.glyphs.contains_key(&c) {
                return Err(format!("the menu font lacks the letter {c}"));
            }
        }
        Ok(art)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_formats::encode::{FontSpec, GlyphSpec, TextureSpec, brfnt_build, rarc_build, tpl_build, yaz0_encode};
    use std::path::PathBuf;

    fn font() -> Vec<u8> {
        brfnt_build(&FontSpec {
            cell_width: 8,
            cell_height: 12,
            baseline: 10,
            line_feed: 13,
            sheet_width: 128,
            sheet_height: 128,
            sheet_format: gxtex::I4,
            alter_code: b'?' as u16,
            glyphs: (0x20u16..=0x7E).map(|code| GlyphSpec { code, left: 0, width: 7, advance: 8, alpha: vec![255; 8 * 12] }).collect(),
        })
    }

    fn picture(name: &str, size: u32) -> Vec<u8> {
        let rgba = vec![255u8; (size * size * 4) as usize];
        tpl_build(&[TextureSpec { name, width: size, height: size, format: gxtex::RGBA8, rgba: &rgba }])
    }

    /// A game folder with just the pieces the overlay reads (and, with `plate` false, without the name plate).
    fn game_files(name: &str, plate: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-overlay-art-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |rel: &str, bytes: Vec<u8>| {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let fonts = rarc_build(
            "Font",
            &[("MessageFont26.brfnt", font()), ("NumberFont.brfnt", font()), ("MenuFont64.brfnt", font())],
        );
        put("LocalizeData/UsEnglish/LayoutData/Font.arc", yaz0_encode(&fonts));
        put("LayoutData/TitleLogo.arc", rarc_build("TitleLogo", &[("timg/MyBase.tpl", picture("b", 8))]));
        put("LayoutData/GalaxyInfo.arc", rarc_build("GalaxyInfo", &[("timg/MyDotLine.tpl", picture("d", 8))]));
        if plate {
            put("LayoutData/GalaxyNamePlate.arc", rarc_build("Plate", &[("timg/MyFileNamePlate.tpl", picture("p", 16))]));
        }
        dir
    }

    #[test]
    fn the_pieces_are_packed_into_an_atlas_with_mips() {
        let dir = game_files("ok", true);
        let art = Art::load(&dir).expect("loads");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(art.mips.len() as u32, ATLAS_LEVELS);
        for (level, mip) in art.mips.iter().enumerate() {
            let size = (ATLAS_SIZE >> level) as usize;
            assert_eq!(mip.len(), size * size * 4);
        }
        let inside = |p: &Piece| p.x0 >= 0.0 && p.y0 >= 0.0 && p.x1 <= ATLAS_SIZE as f32 && p.y1 <= ATLAS_SIZE as f32 && p.x1 > p.x0 && p.y1 > p.y0;
        assert!(inside(&art.filler) && inside(&art.plate.piece) && art.dot.as_ref().is_some_and(inside));
        let a = art.body.glyph('A').expect("a letter");
        assert!(inside(&a.piece));
        assert_eq!((a.piece.width(), art.body.cell_height, art.body.digit_advance), (7.0, 12.0, 8.0));
        assert!(art.numbers.glyph('7').is_some() && art.title.glyph('F').is_some());
        // The filler is solid white in the atlas itself.
        let (x, y) = (art.filler.x0 as usize + 1, art.filler.y0 as usize + 1);
        assert_eq!(art.mips[0][(y * ATLAS_SIZE as usize + x) * 4..][..4], [255; 4]);
        // Pieces do not overlap.
        let pieces = [art.filler, art.plate.piece, art.dot.unwrap(), art.body.glyph('A').unwrap().piece];
        assert!(pieces.iter().enumerate().all(|(i, p)| pieces[i + 1..].iter().all(|q| p.x1 <= q.x0 || q.x1 <= p.x0 || p.y1 <= q.y0 || q.y1 <= p.y0)));
    }

    #[test]
    fn a_missing_piece_is_named_and_is_not_a_crash() {
        let dir = game_files("noplate", false);
        let missing = Art::load(&dir).err().expect("fails");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(missing.contains("name plate"), "{missing}");
        let empty = std::env::temp_dir().join(format!("sb4-overlay-art-{}-empty", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        assert!(Art::load(&empty).err().expect("fails").contains("font"));
        assert!(Art::load(&empty.join("nothing here")).is_err());
        let _ = std::fs::remove_dir_all(&empty);
    }

    /// The game's own font has every character the overlay and the VR options write (checked
    /// where the game's files are extracted in the checkout).
    #[test]
    fn the_games_message_font_has_every_character_written() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extracted/DATA/files");
        if !files.join("LocalizeData").is_dir() {
            return;
        }
        let art = Art::load(&files).expect("the game's pictures load");
        let missing: String = TEXT.chars().filter(|c| art.body.glyph(*c).is_none()).collect();
        assert!(missing.is_empty(), "missing: {missing:?}");
    }

    #[test]
    fn halving_keeps_colours_where_texels_are_see_through() {
        // Two solid red texels and two empty ones average to red at half opacity.
        let src = [255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0];
        let half = halve(&src, 2);
        assert_eq!(half, [255, 0, 0, 127]);
    }
}
