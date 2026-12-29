//! The player's head in the game's own icons, for the characters it knows nothing of: the life
//! counter, the Star Bit bank and the head in its texts. The pictures are painted in the game's memory;
//! what was there is kept, for Mario and Luigi.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use sb4_cosmic_ui::character_icon::{Icon, Icons};
use sb4_runtime::{Cpu, Mem};
use sb4_settings::Portrait;

use crate::character;
use crate::coop::read_string;

unsafe extern "Rust" {
    /// `LayoutHolder::GetResource(this, type, name, size)`.
    safe fn orig_fn_804bd490(c: &mut Cpu);
    /// `nw4r::lyt::TexMap::ReplaceImage(this, palette, number)`.
    safe fn orig_fn_805b0710(c: &mut Cpu);
    /// `nw4r::lyt::AnimTransformBasic::SetResource(this, block, accessor, links)`.
    safe fn orig_fn_805b0c70(c: &mut Cpu);
    /// `nw4r::ut::detail::ResFontBase::SetResourceBuffer(this, buffer, information)`.
    safe fn orig_fn_8059e250(c: &mut Cpu);
}

/// The brothers' heads: the life counter's and the bank's. The game shows the one of the brother it plays.
const HEADS: [&str; 4] = ["MyMarios.tpl", "MyLuigi.tpl", "MyBankIconMario.tpl", "MyBankIconLuigi.tpl"];
const NAME_MOST: u32 = 40;
/// A TPL file: its mark and the place of its pictures; a picture's header, then its height and width (u16), format and pixels.
const TPL_MARK: u32 = 0x0020_AF30;
const TPL_PICTURES: u32 = 0x08;
const PICTURE_FORMAT: u32 = 0x04;
const PICTURE_PIXELS: u32 = 0x08;
const RGB5A3: u32 = 5;
const LARGEST: usize = 256;
/// `AnimTransformBasic`: its pictures. The block they are set from: their count (u16) and where their names are.
const ANIMATION_PICTURES: u32 = 0x14;
const BLOCK_COUNT: u32 = 0x0C;
const BLOCK_NAMES: u32 = 0x14;
const MOST_PICTURES: u32 = 64;
/// `FontInformation`: its glyphs. Those: a cell's size (u8 each), a sheet's bytes, the sheets' count, format, cells
/// across and down, width and height (u16 each), and the first sheet.
const FONT_GLYPHS: u32 = 0x08;
const GLYPHS_SHEET_SIZE: u32 = 0x04;
const GLYPHS_SHEETS: u32 = 0x08;
const GLYPHS_PIXELS: u32 = 0x14;
/// The font of the game's little pictures: its cells' size, and its sheets' count, format, cells across and down, width and height.
const PICTURE_CELL: (usize, usize) = (36, 35);
const PICTURE_SHEETS: [u16; 6] = [4, RGB5A3 as u16, 3, 7, 128, 256];
const MARIOS_GLYPH: usize = 19;
const LUIGIS_GLYPH: usize = 29;

/// A rectangle of pixels in a picture in memory.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    pixels: u32,
    width: usize,
    at: (usize, usize),
    size: (usize, usize),
}

impl Place {
    /// The address of its first pixel.
    fn key(&self) -> u32 {
        self.pixel(0, 0)
    }

    /// The console stores four rows of four pixels after each other.
    fn pixel(&self, x: usize, y: usize) -> u32 {
        let (x, y) = (self.at.0 + x, self.at.1 + y);
        self.pixels + (((y / 4 * (self.width / 4) + x / 4) * 16 + y % 4 * 4 + x % 4) * 2) as u32
    }

    fn each(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.size.1).flat_map(move |y| (0..self.size.0).map(move |x| self.pixel(x, y)))
    }

    fn read(&self, mem: Mem) -> Vec<u16> {
        self.each().map(|at| mem.r16(at)).collect()
    }

    fn write(&self, mem: Mem, pixels: &[u16]) {
        self.each().zip(pixels).for_each(|(at, &pixel)| mem.w16(at, pixel));
    }
}

/// A place's pixels as the game has them, and as painted here.
struct Kept {
    games: Vec<u16>,
    painted: Option<Vec<u16>>,
}

#[derive(Default)]
struct State {
    /// The picture last asked of a layout's files.
    asked: String,
    /// The heads' files and where their pixels are, by address.
    heads: HashMap<u32, Place>,
    kept: HashMap<u32, Kept>,
    /// The glyphs of the font of pictures.
    font: Option<u32>,
    painted_for: Option<Portrait>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
pub static ICONS: OnceLock<Icons> = OnceLock::new();

/// `files` is the game's `files` folder.
pub fn start(files: &Path) {
    if ICONS.set(Icons::read(files)).is_ok() {
        *STATE.lock().unwrap() = Some(State::default());
    }
}

fn with_state(f: impl FnOnce(&mut State)) {
    if let Some(state) = STATE.lock().unwrap().as_mut() {
        f(state);
    }
}

#[unsafe(no_mangle)]
pub fn hle_layout_resource(c: &mut Cpu) {
    with_state(|state| state.asked = read_string(c.mem, c.r[5], NAME_MOST));
    orig_fn_804bd490(c);
}

/// A layout asks for a picture by its name and puts it in place right after.
#[unsafe(no_mangle)]
pub fn hle_layout_picture(c: &mut Cpu) {
    with_state(|state| {
        let name = std::mem::take(&mut state.asked);
        state.take_head(c.mem, &name, c.r[4]);
    });
    orig_fn_805b0710(c);
}

/// An animation that changes a picture, as the life counter's does for Luigi, takes its files as it is set up.
#[unsafe(no_mangle)]
pub fn hle_layout_animation(c: &mut Cpu) {
    let (animation, block) = (c.r[3], c.r[4]);
    orig_fn_805b0c70(c);
    let mem = c.mem;
    if !Mem::is_ram(animation, ANIMATION_PICTURES + 4) || !Mem::is_ram(block, BLOCK_NAMES) {
        return;
    }
    let (pictures, names) = (mem.r32(animation + ANIMATION_PICTURES), block + BLOCK_NAMES);
    let count = u32::from(mem.r16(block + BLOCK_COUNT)).min(MOST_PICTURES);
    if !Mem::is_ram(pictures, count * 4) || !Mem::is_ram(names, count * 4) {
        return;
    }
    with_state(|state| {
        for i in 0..count {
            let name = read_string(mem, names + mem.r32(names + 4 * i), NAME_MOST);
            state.take_head(mem, &name, mem.r32(pictures + 4 * i));
        }
    });
}

#[unsafe(no_mangle)]
pub fn hle_font_set(c: &mut Cpu) {
    let information = c.r[5];
    if Mem::is_ram(information, FONT_GLYPHS + 4) {
        let glyphs = c.mem.r32(information + FONT_GLYPHS);
        if is_picture_font(c.mem, glyphs) {
            with_state(|state| state.font = Some(glyphs));
        }
    }
    orig_fn_8059e250(c);
}

/// A scene begins: its layouts were filled before the character was known.
pub fn scene_begins(mem: Mem) {
    with_state(|state| state.repaint(mem));
}

/// Every frame: another character or colour shows at once.
pub fn frame(mem: Mem) {
    with_state(|state| {
        if state.painted_for != Some(character::portrait()) {
            state.repaint(mem);
        }
    });
}

fn is_picture_font(mem: Mem, glyphs: u32) -> bool {
    Mem::is_ram(glyphs, GLYPHS_PIXELS + 4)
        && (usize::from(mem.r8(glyphs)), usize::from(mem.r8(glyphs + 1))) == PICTURE_CELL
        && PICTURE_SHEETS.iter().enumerate().all(|(i, &value)| mem.r16(glyphs + GLYPHS_SHEETS + 2 * i as u32) == value)
}

/// The first picture of a TPL file, if it can be painted. Once a layout has the file its places are addresses.
fn first_picture(mem: Mem, tpl: u32) -> Option<Place> {
    let inside = |at: u32| if at >= 0x8000_0000 { at } else { tpl + at };
    let word = |at: u32| Mem::is_ram(at, 4).then(|| mem.r32(at));
    if word(tpl)? != TPL_MARK {
        return None;
    }
    let picture = inside(word(inside(word(tpl + TPL_PICTURES)?))?);
    let (format, pixels) = (word(picture + PICTURE_FORMAT)?, inside(word(picture + PICTURE_PIXELS)?));
    let [h, w] = [0, 2].map(|at| usize::from(mem.r16(picture + at)));
    let fits = w % 4 == 0 && h % 4 == 0 && (4..=LARGEST).contains(&w) && (4..=LARGEST).contains(&h);
    let place = Place { pixels, width: w, at: (0, 0), size: (w, h) };
    (format == RGB5A3 && fits && Mem::is_ram(pixels, (w * h * 2) as u32)).then_some(place)
}

fn glyph(mem: Mem, glyphs: u32, number: usize) -> Option<Place> {
    let [_, _, across, down, width, _] = PICTURE_SHEETS.map(usize::from);
    let (sheet, cell) = (number / (across * down), number % (across * down));
    let size = mem.r32(glyphs + GLYPHS_SHEET_SIZE);
    let pixels = mem.r32(glyphs + GLYPHS_PIXELS) + sheet as u32 * size;
    // A pixel is free between two cells.
    let at = (cell % across * (PICTURE_CELL.0 + 1), cell / across * (PICTURE_CELL.1 + 1));
    Mem::is_ram(pixels, size).then_some(Place { pixels, width, at, size: PICTURE_CELL })
}

impl State {
    fn take_head(&mut self, mem: Mem, name: &str, tpl: u32) {
        if !HEADS.contains(&name) {
            return;
        }
        if let Some(place) = first_picture(mem, tpl) {
            self.heads.insert(tpl, place);
            self.paint(mem, place, 0);
        }
    }

    fn repaint(&mut self, mem: Mem) {
        self.painted_for = Some(character::portrait());
        // A file may be gone since, and its memory something else's.
        let (heads, kept) = (&mut self.heads, &self.kept);
        heads.retain(|&tpl, place| {
            let known = |kept: &Kept| {
                let now = place.read(mem);
                now == kept.games || kept.painted.as_ref() == Some(&now)
            };
            first_picture(mem, tpl) == Some(*place) && kept.get(&place.key()).is_some_and(known)
        });
        for place in self.heads.values().copied().collect::<Vec<_>>() {
            self.paint(mem, place, 0);
        }
        let Some(font) = self.font.filter(|&font| is_picture_font(mem, font)) else { return };
        if let Some(place) = glyph(mem, font, MARIOS_GLYPH) {
            self.paint(mem, place, 1);
        }
        // Texts about Luigi keep his own face unless he is underneath.
        if let Some(place) = glyph(mem, font, LUIGIS_GLYPH) {
            if character::chosen().is_luigi_underneath() { self.paint(mem, place, 1) } else { self.give_back(mem, place) }
        }
    }

    fn paint(&mut self, mem: Mem, place: Place, margin: usize) {
        let now = place.read(mem);
        let kept = self.kept.entry(place.key()).or_insert_with(|| Kept { games: now.clone(), painted: None });
        if kept.painted.as_ref() != Some(&now) {
            *kept = Kept { games: now.clone(), painted: None };
        }
        let games = Icon { w: place.size.0, h: place.size.1, px: kept.games.iter().map(|&pixel| colour(pixel)).collect() };
        kept.painted = ICONS.get().and_then(|icons| icons.paint(character::portrait(), &games, margin)).map(|icon| icon.px.into_iter().map(stored).collect());
        place.write(mem, kept.painted.as_ref().unwrap_or(&kept.games));
    }

    fn give_back(&mut self, mem: Mem, place: Place) {
        let Some(kept) = self.kept.get_mut(&place.key()) else { return };
        if kept.painted.take().is_some() {
            place.write(mem, &kept.games);
        }
    }
}

/// A pixel as the console stores it: five bits a colour when solid, else four and three of alpha.
fn stored([r, g, b, a]: [u8; 4]) -> u16 {
    let part = |value: u8, bits: u32, at: u32| u16::from(value >> (8 - bits)) << at;
    if a >= 0xE0 {
        0x8000 | part(r, 5, 10) | part(g, 5, 5) | part(b, 5, 0)
    } else {
        part(a, 3, 12) | part(r, 4, 8) | part(g, 4, 4) | part(b, 4, 0)
    }
}

fn colour(pixel: u16) -> [u8; 4] {
    let part = |at: u32, most: u16| (u32::from(pixel >> at & most) * 255 / u32::from(most)) as u8;
    if pixel & 0x8000 != 0 {
        [part(10, 31), part(5, 31), part(0, 31), 255]
    } else {
        [part(8, 15), part(4, 15), part(0, 15), part(12, 7)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_pixel_keeps_its_colour() {
        for pixel in [[0, 0, 0, 0], [255, 255, 255, 255], [132, 66, 33, 255]] {
            assert_eq!(colour(stored(pixel))[3], pixel[3]);
            assert!(colour(stored(pixel)).iter().zip(pixel).all(|(a, b)| a.abs_diff(b) < 9), "{pixel:?}");
        }
    }

    #[test]
    fn pixels_are_stored_in_blocks_of_four_rows() {
        let place = Place { pixels: 0x1000, width: 8, at: (0, 0), size: (8, 8) };
        assert_eq!([place.pixel(3, 0), place.pixel(0, 1), place.pixel(4, 0), place.pixel(0, 4)], [0x1006, 0x1008, 0x1020, 0x1040]);
        let cell = Place { at: (4, 4), ..place };
        assert_eq!(cell.key(), 0x1060);
    }
}
