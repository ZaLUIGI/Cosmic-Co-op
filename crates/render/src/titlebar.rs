//! The game window's own title bar, in the launcher's look and made only of the game's own
//! pictures: the sky of the first world's map, as behind the launcher, with the galaxy sky's stars
//! over it, the player's ship and the window's title in the game's lettering on the left, and the HOME Menu's minus, the world
//! map's frame and the guidance cross as the window's buttons, lit as the launcher lights them.
//!
//! Windows still draws the window's edges, corners and shadow and does the moving, sizing,
//! snapping and window menu: the bar is the top of the window's own area, which [`message`]
//! tells Windows to treat as its caption and buttons. It is painted with GDI from a picture
//! composed here on the CPU. The game is drawn in a child window below it (see [`install`]), so
//! the renderer and the bar never draw over each other. Where the pictures cannot be read the
//! window keeps Windows' own title bar.

use crate::overlay::art::{first_picture, font, languages, picture};
use sb4_formats::archive::Archive;
use sb4_formats::brfnt::BitmapFont;
use sb4_formats::{Image, bti, gxtex};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient,
    SetDIBitsToDevice,
};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The bar's height and each window button's width at 100 % scale: the launcher's title strip.
const HEIGHT: f32 = 38.0;
const BUTTON_WIDTH: f32 = 50.0;
/// The size of the window's name and of the rest of its title (frame rate, GPU), at 100 % scale.
const NAME_SIZE: f32 = 17.0;
const INFO_SIZE: f32 = 13.0;
/// Space before the ship, between it and the name, between the name and the rest of the title,
/// and kept clear before the buttons, at 100 % scale.
const MARGIN: f32 = 12.0;
const SHIP_GAP: f32 = 7.0;
const INFO_GAP: f32 = 14.0;
const BUTTON_CLEARANCE: f32 = 10.0;
/// The ship's height as a share of the bar's, as in the launcher.
const SHIP_SHARE: f32 = sb4_look::settings::SHIP_SHARE;
/// The marks' sizes as shares of the bar's height (the frame a little larger, as it is open),
/// and how much larger a mark grows under the pointer.
const MARK_SHARE: f32 = 0.38;
const FRAME_MARK_SHARE: f32 = 0.42;
const HOT_GROWTH: f32 = 1.15;

/// The launcher's colours for its strip: its pale sky blue for the name and the marks, white for
/// a mark under the pointer and red for the close mark under it.
const SKY_DIM: [f32; 3] = rgb(194, 202, 228);
const WHITE: [f32; 3] = [1.0; 3];
const DANGER: [f32; 3] = rgb(255, 96, 80);
/// How strongly the rest of the title shows beside the name.
const INFO_STRENGTH: f32 = 0.85;
/// The launcher's text shadow: black at this strength, moved by these shares of the text's size.
const SHADOW: f32 = 100.0 / 255.0;
const SHADOW_OFFSET: [f32; 2] = [0.05, 0.08];
/// How much of their strength the title and the marks keep while the window is in the background.
const INACTIVE: f32 = 0.6;

/// The sky: a strip of the first world's map sky across the whole bar, in its own proportions,
/// round this row of the picture (a share of its height). It is never drawn smaller than for a
/// bar this many pixels wide at 100 % scale, where the strip would show more than sky. Its day
/// blue is deepened to night with this tint, so the title reads well on it.
const SKY_ROW: f32 = 0.33;
const SKY_WIDTH: f32 = 1280.0;
const NIGHT: [f32; 4] = [0.26, 0.33, 0.58, 1.0];
/// Over it the galaxy sky's starfield, as light, twice: tiles this many pixels across at 100 %
/// scale, begun at this share of the picture so that the two do not line up, in this colour and
/// strength (the stars are warm in the picture; here they take the sky's blue).
const STARS: [(f32, [f32; 2], [f32; 4]); 2] = [
    (512.0, [0.0, 0.0], [0.80, 0.90, 1.0, 0.60]),
    (360.0, [0.31, 0.57], [0.66, 0.80, 1.0, 0.40]),
];

const fn rgb(r: u8, g: u8, b: u8) -> [f32; 3] {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
}

/// Left, top, right, bottom, in pixels (or texels).
type Area = [f32; 4];

// ---------------------------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------------------------

/// A picture premultiplied by its alpha, with copies each half the size of the one before down
/// to a single texel, so that it can be drawn small without shimmering.
struct Mipped {
    levels: Vec<Level>,
    /// The size of the game's own picture, which places in it are given in: the HD pack's copy
    /// has more texels over the same picture.
    size: [f32; 2],
}

struct Level {
    width: usize,
    height: usize,
    texels: Vec<[u8; 4]>,
}

impl Level {
    /// The level below: each texel the average of four.
    fn halve(&self) -> Level {
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let mut texels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0u32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((2 * x + dx).min(self.width - 1), (2 * y + dy).min(self.height - 1));
                    let texel = self.texels[sy * self.width + sx];
                    for (s, t) in sum.iter_mut().zip(texel) {
                        *s += u32::from(t);
                    }
                }
                texels.push(sum.map(|s| ((s + 2) / 4) as u8));
            }
        }
        Level { width, height, texels }
    }

    /// Bilinear sample at `(u, v)` in this level's texels, repeating the picture or holding its edges.
    fn sample(&self, u: f32, v: f32, wrap: bool) -> [f32; 4] {
        let (x, y) = (u - 0.5, v - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let (x0, y0) = (x.floor() as i64, y.floor() as i64);
        let (w, h) = (self.width as i64, self.height as i64);
        let at = |x: i64, y: i64| {
            let (x, y) = if wrap { (x.rem_euclid(w), y.rem_euclid(h)) } else { (x.clamp(0, w - 1), y.clamp(0, h - 1)) };
            self.texels[(y * w + x) as usize].map(f32::from)
        };
        let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            (top + (bottom - top) * fy) / 255.0
        })
    }
}

impl Mipped {
    fn new(width: u32, height: u32, rgba: &[u8]) -> Option<Mipped> {
        let (width, height) = (width as usize, height as usize);
        if width == 0 || height == 0 || rgba.len() < width * height * 4 {
            return None;
        }
        let texels = rgba
            .chunks_exact(4)
            .take(width * height)
            .map(|p| {
                let premultiply = |c: u8| ((u16::from(c) * u16::from(p[3]) + 127) / 255) as u8;
                [premultiply(p[0]), premultiply(p[1]), premultiply(p[2]), p[3]]
            })
            .collect();
        let mut levels = vec![Level { width, height, texels }];
        while let Some(last) = levels.last()
            && (last.width > 1 || last.height > 1)
        {
            let next = last.halve();
            levels.push(next);
        }
        Some(Mipped { levels, size: [width as f32, height as f32] })
    }

    /// The game's picture, or the HD pack's copy of it where there is one. A single-channel
    /// picture is a mask: white wherever it is solid, to be tinted (as [`picture`] makes the
    /// game's own; the copy is made so here).
    fn of(image: &Image) -> Option<Mipped> {
        let sharpest = image.sharpest();
        let mut rgba = std::borrow::Cow::Borrowed(&sharpest.rgba);
        if matches!(image.format, gxtex::I4 | gxtex::I8) {
            for px in rgba.to_mut().chunks_exact_mut(4) {
                px[..3].fill(255);
            }
        }
        let mut mipped = Mipped::new(sharpest.width, sharpest.height, &rgba)?;
        mipped.size = [image.width as f32, image.height as f32];
        Some(mipped)
    }

    fn width(&self) -> f32 {
        self.size[0]
    }

    fn height(&self) -> f32 {
        self.size[1]
    }

    /// The colour at `(u, v)` in texels of the game's picture, premultiplied, as seen by a
    /// pixel `footprint` of those texels across: blended from the two copies nearest that size.
    fn sample(&self, u: f32, v: f32, footprint: f32, wrap: bool) -> [f32; 4] {
        let sharper = self.levels[0].width as f32 / self.size[0];
        let lod = (footprint * sharper).max(1.0).log2().min((self.levels.len() - 1) as f32);
        let near = lod.floor() as usize;
        let at = |level: usize| {
            let l = &self.levels[level];
            l.sample(u * l.width as f32 / self.size[0], v * l.height as f32 / self.size[1], wrap)
        };
        let a = at(near);
        let t = lod - near as f32;
        if t < 0.01 || near + 1 >= self.levels.len() {
            return a;
        }
        let b = at(near + 1);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }

    /// `area` shrunk to this picture's shape, centred.
    fn fit(&self, area: Area) -> Area {
        let scale = ((area[2] - area[0]) / self.width()).min((area[3] - area[1]) / self.height());
        let (w, h) = (self.width() * scale, self.height() * scale);
        let (cx, cy) = ((area[0] + area[2]) / 2.0, (area[1] + area[3]) / 2.0);
        [cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0]
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Blend {
    /// Laid over what is there.
    Over,
    /// Added to it, as light.
    Add,
}

/// The bar's picture while it is being made: RGB, 0 to 1, rows top to bottom.
#[derive(Clone)]
struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<[f32; 3]>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Canvas {
        Canvas { width, height, pixels: vec![[0.0; 3]; width * height] }
    }

    /// Draws the part `source` of `picture` (in its texels; past its edges it repeats when `wrap`)
    /// stretched over `target`, multiplied by `tint` (RGB and strength). Pixels the target only
    /// partly covers are partly drawn.
    fn draw(&mut self, picture: &Mipped, source: Area, target: Area, tint: [f32; 4], blend: Blend, wrap: bool) {
        let [x0, y0, x1, y1] = target;
        if !(x1 > x0 && y1 > y0) {
            return;
        }
        let du = (source[2] - source[0]) / (x1 - x0);
        let dv = (source[3] - source[1]) / (y1 - y0);
        let footprint = du.abs().max(dv.abs());
        let columns = (x0.floor().max(0.0) as usize)..(x1.ceil().max(0.0) as usize).min(self.width);
        let rows = (y0.floor().max(0.0) as usize)..(y1.ceil().max(0.0) as usize).min(self.height);
        let colour = [tint[0] * tint[3], tint[1] * tint[3], tint[2] * tint[3]];
        for py in rows {
            let top = py as f32;
            let cover_y = (y1.min(top + 1.0) - y0.max(top)).clamp(0.0, 1.0);
            let v = source[1] + ((top + 0.5).clamp(y0, y1) - y0) * dv;
            for px in columns.clone() {
                let left = px as f32;
                let cover = cover_y * (x1.min(left + 1.0) - x0.max(left)).clamp(0.0, 1.0);
                let u = source[0] + ((left + 0.5).clamp(x0, x1) - x0) * du;
                let texel = picture.sample(u, v, footprint, wrap);
                let alpha = texel[3] * tint[3] * cover;
                let pixel = &mut self.pixels[py * self.width + px];
                for c in 0..3 {
                    let light = texel[c] * colour[c] * cover;
                    pixel[c] = match blend {
                        Blend::Over => pixel[c] * (1.0 - alpha) + light,
                        Blend::Add => pixel[c] + light,
                    };
                }
            }
        }
    }

    /// The picture as GDI takes it: blue, green, red and an unused byte per pixel.
    fn bgra(&self) -> Vec<u8> {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        self.pixels.iter().flat_map(|p| [byte(p[2]), byte(p[1]), byte(p[0]), 255]).collect()
    }
}

/// The game's message font, with its sheets ready to draw from.
struct Lettering {
    font: BitmapFont,
    sheets: Vec<Option<Mipped>>,
}

impl Lettering {
    /// Keeps only the sheets that hold the letters titles are written in (printable ASCII, and
    /// the font's stand-in for the rest).
    fn new(mut font: BitmapFont) -> Lettering {
        let used: Vec<u32> = (' '..='~').filter_map(|c| font.glyph(c)).chain(font.fallback.as_ref()).map(|g| g.sheet).collect();
        let sheets = std::mem::take(&mut font.sheets)
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if !used.contains(&(i as u32)) {
                    return None;
                }
                // The HD pack's copy where there is one; letters are still placed in the game's.
                let (width, height, rgba) = s.hd.as_ref().map_or((s.width, s.height, &s.rgba), |(w, h, p)| (*w, *h, p));
                let mut sheet = Mipped::new(width, height, rgba)?;
                sheet.size = [s.width as f32, s.height as f32];
                Some(sheet)
            })
            .collect();
        Lettering { font, sheets }
    }

    fn scale(&self, size: f32) -> f32 {
        size / self.font.cell_height.max(1) as f32
    }

    fn width(&self, text: &str, size: f32) -> f32 {
        self.font.measure(text) as f32 * self.scale(size)
    }

    /// Writes `text` with its cells' tops at `top`, from `left`, leaving out letters that would
    /// pass `limit`. Returns where the text ends.
    fn write(&self, canvas: &mut Canvas, left: f32, top: f32, size: f32, text: &str, colour: [f32; 4], limit: f32) -> f32 {
        let scale = self.scale(size);
        let mut pen = left;
        for c in text.chars() {
            let Some(glyph) = self.font.glyph(c) else { continue };
            let advance = glyph.advance as f32 * scale;
            if pen + advance > limit {
                break;
            }
            if let Some(Some(sheet)) = self.sheets.get(glyph.sheet as usize)
                && glyph.width > 0
            {
                let x = pen + glyph.left as f32 * scale;
                let source = [glyph.x as f32, glyph.y as f32, (glyph.x + glyph.width) as f32, (glyph.y + self.font.cell_height) as f32];
                canvas.draw(sheet, source, [x, top, x + glyph.width as f32 * scale, top + size], colour, Blend::Over, false);
            }
            pen += advance;
        }
        pen
    }

    /// As [`Self::write`], over the launcher's shadow.
    fn write_shadowed(&self, canvas: &mut Canvas, left: f32, top: f32, size: f32, text: &str, colour: [f32; 4], limit: f32) -> f32 {
        let [dx, dy] = SHADOW_OFFSET.map(|share| share * size);
        self.write(canvas, left + dx, top + dy, size, text, [0.0, 0.0, 0.0, SHADOW * colour[3]], limit + dx);
        self.write(canvas, left, top, size, text, colour, limit)
    }

    /// Distance from the top of a cell to the baseline, for text of `size`.
    fn baseline(&self, size: f32) -> f32 {
        self.font.baseline as f32 * self.scale(size)
    }
}

/// Everything the bar is drawn from, read from the player's game files.
pub struct Art {
    stars: Mipped,
    /// The first world's map sky.
    sky: Option<Mipped>,
    ship: Option<Mipped>,
    /// Minimise, maximise, close.
    marks: [Option<Mipped>; 3],
    lettering: Lettering,
}

/// The textures of the first model in an archive under the game's `files` folder.
fn model_textures(files: &Path, rel: &str) -> Vec<Image> {
    let Some(archive) = std::fs::read(sb4_look::gamefiles::replaced_in(files, rel)).ok().and_then(Archive::open) else { return Vec::new() };
    let Some(model) = archive.with_extension("bdl").next().or_else(|| archive.with_extension("bmd").next()) else { return Vec::new() };
    bti::decode_model_textures(archive.bytes(model), model.name())
}

impl Art {
    /// Reads the game's own pictures from its `files` folder. Fails, naming what is missing,
    /// without the game's lettering or its starry sky; the other pieces are drawn where they are
    /// found.
    pub fn load(files: &Path) -> Result<Art, String> {
        // No pack on this thread, whatever the process has chosen: the copies are read later,
        // on a thread of their own.
        sb4_formats::hd::with_pack(None, || Art::read(files))
    }

    /// As [`Art::load`], with the HD pack's copies from `pack` where it has them. The pack is
    /// set for this thread only, so pictures other threads read meanwhile are not affected.
    fn load_sharper(files: &Path, pack: &Path) -> Result<Art, String> {
        sb4_formats::hd::with_pack(Some(pack), || Art::read(files))
    }

    fn read(files: &Path) -> Result<Art, String> {
        let lettering = Lettering::new(font(files, "MessageFont26").ok_or("the game's message font (MessageFont26) is missing")?);
        // The galaxy sky model's starfield: the largest of its solid colour pictures.
        let stars = model_textures(files, "ObjectData/GalaxySky.arc")
            .into_iter()
            .filter(|i| !matches!(i.format, gxtex::I4 | gxtex::I8 | gxtex::IA4 | gxtex::IA8) && i.coverage() > 0.98)
            .max_by_key(Image::pixel_count)
            .as_ref()
            .and_then(Mipped::of)
            .ok_or("the game's starry sky (ObjectData/GalaxySky.arc) is missing")?;
        // Enlarged smoothly and with richer colours, as the launcher shows it: it is a small picture.
        let sky = picture(files, "LayoutData/ResultMapBG.arc", "timg/MyWorldMapBG1.tpl")
            .and_then(|image| Mipped::of(&sb4_look::ui::theme::grade_sky(&image, 4)));
        // The player's ship, as the launcher shows it beside its name.
        let ship = model_textures(files, "ObjectData/StaffRollDecorateFaceShip.arc").get(1).and_then(Mipped::of);
        let minus = languages(files)
            .iter()
            .find_map(|lang| picture(files, &format!("LocalizeData/{lang}/LayoutData/HomeButton.arc"), "timg/th_mnsIcon_a.tpl"));
        let frame = picture(files, "LayoutData/MapGalaxyWorld.arc", "timg/MyMapFrame.tpl");
        let cross = first_picture(files, &[("LayoutData/TiltGuidance.arc", "timg/ImBatsu.tpl"), ("LayoutData/BallGuidance.arc", "timg/ImBatsu.tpl")]);
        let marks = [minus, frame, cross].map(|image| image.as_ref().and_then(Mipped::of));
        Ok(Art { stars, sky, ship, marks, lettering })
    }
}

// ---------------------------------------------------------------------------------------------
// Layout and drawing
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Minimize,
    Maximize,
    Close,
}

impl Button {
    const ALL: [Button; 3] = [Button::Minimize, Button::Maximize, Button::Close];

    fn hit(self) -> u32 {
        match self {
            Button::Minimize => HTMINBUTTON,
            Button::Maximize => HTMAXBUTTON,
            Button::Close => HTCLOSE,
        }
    }

    fn from_hit(hit: WPARAM) -> Option<Button> {
        Button::ALL.into_iter().find(|b| b.hit() as WPARAM == hit)
    }

    /// The character of the game's font drawn where its picture is missing, as the launcher does.
    fn fallback(self) -> &'static str {
        match self {
            Button::Minimize => "-",
            Button::Maximize => "o",
            Button::Close => "x",
        }
    }
}

/// Where things go on a bar `width` by `height` pixels at `scale` (1 at 100 %).
#[derive(Clone, Copy, Debug)]
struct Layout {
    width: f32,
    height: f32,
    scale: f32,
}

impl Layout {
    /// The buttons sit at the right, close last, each the bar's full height.
    fn button(&self, button: Button) -> Area {
        let w = BUTTON_WIDTH * self.scale;
        let from_right = match button {
            Button::Close => 0.0,
            Button::Maximize => 1.0,
            Button::Minimize => 2.0,
        };
        let right = self.width - from_right * w;
        [right - w, 0.0, right, self.height]
    }

    fn ship(&self) -> Area {
        let side = self.height * SHIP_SHARE;
        let (left, middle) = (MARGIN * self.scale, self.height / 2.0 + self.scale);
        [left, middle - side / 2.0, left + side, middle + side / 2.0]
    }

    /// What Windows should take the point `(x, y)` of the window's area for: the top edge (which
    /// sizes the window, `edge` pixels deep, unless it is maximised), a button, or the caption.
    fn hit(&self, x: f32, y: f32, edge: f32, maximized: bool) -> u32 {
        if y >= self.height {
            return HTCLIENT;
        }
        if !maximized && y < edge {
            return if x < 2.0 * edge {
                HTTOPLEFT
            } else if x >= self.width - 2.0 * edge {
                HTTOPRIGHT
            } else {
                HTTOP
            };
        }
        let inside = |a: Area| x >= a[0] && x < a[2];
        Button::ALL.into_iter().find(|&b| inside(self.button(b))).map_or(HTCAPTION, Button::hit)
    }
}

/// The window's title split into its name and the rest ("FaceShip", "60 fps - Vulkan on ...").
fn split_title(title: &str) -> (&str, &str) {
    title.split_once(" - ").unwrap_or((title, ""))
}

/// As much of `info` as fits in `room` pixels at `size`: whole parts only, from the left.
fn fit<'a>(lettering: &Lettering, info: &'a str, size: f32, room: f32) -> &'a str {
    let mut shown = info;
    loop {
        if lettering.width(shown, size) <= room {
            return shown;
        }
        match shown.rsplit_once(" - ") {
            Some((rest, _)) => shown = rest,
            None => return "",
        }
    }
}

/// The parts of the bar that change only with its size: the sky and the ship.
fn sky(art: &Art, layout: &Layout) -> Canvas {
    let (width, height) = (layout.width.ceil() as usize, layout.height.ceil() as usize);
    let mut canvas = Canvas::new(width, height);
    let whole = [0.0, 0.0, layout.width, layout.height];
    if let Some(sky) = &art.sky {
        let per_pixel = sky.width() / layout.width.max(SKY_WIDTH * layout.scale);
        let (middle, half) = (SKY_ROW * sky.height(), layout.height * per_pixel / 2.0);
        canvas.draw(sky, [0.0, middle - half, layout.width * per_pixel, middle + half], whole, NIGHT, Blend::Over, false);
    }
    let stars = &art.stars;
    for (tile, offset, tint) in STARS {
        let per_pixel = stars.width() / (tile * layout.scale);
        let (u, v) = (offset[0] * stars.width(), offset[1] * stars.height());
        canvas.draw(stars, [u, v, u + layout.width * per_pixel, v + layout.height * per_pixel], whole, tint, Blend::Add, true);
    }
    if let Some(ship) = &art.ship {
        canvas.draw(ship, [0.0, 0.0, ship.width(), ship.height()], ship.fit(layout.ship()), [1.0; 4], Blend::Over, false);
    }
    canvas
}

/// What the bar shows besides its sky.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct State {
    /// The button under the pointer.
    hot: Option<Button>,
    /// The window is in the background.
    inactive: bool,
}

/// Draws the title and the buttons over `canvas` (the bar's sky).
fn foreground(art: &Art, canvas: &mut Canvas, layout: &Layout, title: &str, state: State) {
    let s = layout.scale;
    let strength = if state.inactive { INACTIVE } else { 1.0 };
    let lettering = &art.lettering;

    let (name, info) = split_title(title);
    let left = if art.ship.is_some() { layout.ship()[2] + SHIP_GAP * s } else { MARGIN * s };
    let limit = layout.button(Button::Minimize)[0] - BUTTON_CLEARANCE * s;
    let (name_size, info_size) = (NAME_SIZE * s, INFO_SIZE * s);
    let top = (layout.height - name_size) / 2.0;
    let mut colour = [SKY_DIM[0], SKY_DIM[1], SKY_DIM[2], strength];
    let end = lettering.write_shadowed(canvas, left, top, name_size, name, colour, limit);
    let info_left = end + INFO_GAP * s;
    let info = fit(lettering, info, info_size, limit - info_left);
    if !info.is_empty() {
        // On the name's baseline.
        let info_top = top + lettering.baseline(name_size) - lettering.baseline(info_size);
        colour[3] = strength * INFO_STRENGTH;
        lettering.write_shadowed(canvas, info_left, info_top, info_size, info, colour, limit);
    }

    for (button, mark) in Button::ALL.into_iter().zip(&art.marks) {
        let hot = state.hot == Some(button);
        let share = if button == Button::Maximize { FRAME_MARK_SHARE } else { MARK_SHARE };
        let side = layout.height * share * if hot { HOT_GROWTH } else { 1.0 };
        let area = layout.button(button);
        let (cx, cy) = ((area[0] + area[2]) / 2.0, (area[1] + area[3]) / 2.0);
        let square = [cx - side / 2.0, cy - side / 2.0, cx + side / 2.0, cy + side / 2.0];
        let tint = match (hot, button) {
            (false, _) => SKY_DIM,
            (true, Button::Close) => DANGER,
            (true, _) => WHITE,
        };
        let tint = [tint[0], tint[1], tint[2], strength];
        match mark {
            Some(mark) => canvas.draw(mark, [0.0, 0.0, mark.width(), mark.height()], mark.fit(square), tint, Blend::Over, false),
            None => {
                let size = 18.0 * s;
                let text = button.fallback();
                let x = cx - lettering.width(text, size) / 2.0;
                lettering.write(canvas, x, cy - size / 2.0, size, text, tint, area[2]);
            }
        }
    }
}

/// The whole bar: its sky, then its title and buttons.
#[cfg(test)]
fn compose(art: &Art, layout: &Layout, title: &str, state: State) -> Canvas {
    let mut canvas = sky(art, layout);
    foreground(art, &mut canvas, layout, title, state);
    canvas
}

// ---------------------------------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------------------------------

/// Posted by the thread reading the HD pack's copies: they are ready.
const WM_SHARPER: u32 = WM_APP + 40;

struct Bar {
    art: Art,
    /// The pictures again with the HD pack's copies, once a thread of their own has read them.
    sharper: Option<Receiver<Art>>,
    /// The child window the game is drawn in.
    view: HWND,
    /// The sky as last made, and the size and scale it was made for.
    sky: Option<((usize, usize, u32), Canvas)>,
    state: State,
    /// The button a press started on.
    pressed: Option<Button>,
    /// Windows has been asked to say when the pointer leaves the bar.
    tracking: bool,
}

impl Bar {
    /// The bar's picture, `width` by `height` pixels at `dpi`, for GDI.
    fn picture(&mut self, width: usize, height: usize, dpi: u32, title: &str) -> Vec<u8> {
        let layout = Layout { width: width as f32, height: height as f32, scale: dpi as f32 / 96.0 };
        let key = (width, height, dpi);
        if self.sky.as_ref().is_none_or(|(made, _)| *made != key) {
            self.sky = Some((key, sky(&self.art, &layout)));
        }
        let Some((_, sky)) = &self.sky else { return Vec::new() };
        let mut canvas = sky.clone();
        foreground(&self.art, &mut canvas, &layout, title, self.state);
        canvas.bgra()
    }
}

thread_local! {
    /// The bar of the window on this thread, once it has one.
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

/// Whether the window on this thread has the bar (the game drawn in the window under it).
pub fn has_bar() -> bool {
    BAR.with(|bar| bar.try_borrow().map_or(true, |bar| bar.is_some()))
}

/// Runs `f` on the bar unless there is none or it is in use further up the stack.
fn with_bar<T>(f: impl FnOnce(&mut Bar) -> T) -> Option<T> {
    BAR.with(|bar| bar.try_borrow_mut().ok().and_then(|mut bar| bar.as_mut().map(f)))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn client_size(hwnd: HWND) -> (usize, usize) {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut r) };
    ((r.right - r.left).max(0) as usize, (r.bottom - r.top).max(0) as usize)
}

fn dpi_of(hwnd: HWND) -> u32 {
    unsafe { GetDpiForWindow(hwnd) }.max(1)
}

/// The bar's height in pixels at `dpi`.
fn bar_height(dpi: u32) -> i32 {
    (HEIGHT * dpi as f32 / 96.0).round() as i32
}

/// The sizing frame Windows keeps round a framed window's area at `dpi`, on each side.
fn frame(dpi: u32) -> RECT {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, 0, 0, dpi) };
    RECT { left: -r.left, top: -r.top, right: r.right, bottom: r.bottom }
}

/// The size of a framed window with the bar whose picture is `width` by `height` pixels.
pub fn window_size(dpi: u32, width: u32, height: u32) -> (i32, i32) {
    let frame = frame(dpi);
    (width as i32 + frame.left + frame.right, height as i32 + bar_height(dpi) + frame.bottom)
}

/// Reads the bar's pictures with the HD pack's copies on a thread of their own, telling `hwnd`
/// with [`WM_SHARPER`] when they are ready to take from the returned end.
fn read_sharper(hwnd: HWND, files: PathBuf, pack: PathBuf) -> Option<Receiver<Art>> {
    let (send, receive) = channel();
    // Posting is thread-safe; the handle is only posted to.
    let target = hwnd as isize;
    let read = move || {
        if let Ok(art) = Art::load_sharper(&files, &pack)
            && send.send(art).is_ok()
        {
            // SAFETY: posting to a window that is gone only fails.
            unsafe { PostMessageW(target as HWND, WM_SHARPER, 0, 0) };
        }
    };
    std::thread::Builder::new().name("title-bar-hd".into()).spawn(read).ok().map(|_| receive)
}

/// Gives the framed window `hwnd` the bar, and makes the child window under it that the game is
/// drawn in (its messages go to `view_proc`), which it returns. `None` if Windows would not
/// make the child; the window then keeps its own title bar. With `sharper` (the game's `files`
/// folder and the HD pack's), the bar is drawn from the pack's copies once a thread has read
/// them.
pub fn install(hwnd: HWND, instance: HINSTANCE, art: Art, view_proc: WNDPROC, sharper: Option<(PathBuf, PathBuf)>) -> Option<HWND> {
    let class_name = wide("SB4RecompView");
    // SAFETY: plain Win32 calls on this thread's live window; the strings outlive the calls.
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: view_proc,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&class) == 0 {
            return None;
        }
        let view = CreateWindowExW(
            0,
            class_name.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            hwnd,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if view.is_null() {
            return None;
        }
        let sharper = sharper.and_then(|(files, pack)| read_sharper(hwnd, files, pack));
        BAR.with(|bar| *bar.borrow_mut() = Some(Bar { art, sharper, view, sky: None, state: State::default(), pressed: None, tracking: false }));
        // The caption is now the bar: Windows works the window's area out again.
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        layout(hwnd);
        Some(view)
    }
}

/// Handles the messages of a window that has the bar. `None` for other messages, and for every
/// message of a window without it.
pub fn message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if !BAR.with(|bar| bar.try_borrow().map_or(true, |bar| bar.is_some())) {
        return None;
    }
    // SAFETY: the parameters are the ones Windows passed with each message.
    unsafe {
        match msg {
            WM_NCCALCSIZE if wparam != 0 => Some(calc_size(hwnd, wparam, lparam)),
            WM_NCHITTEST => Some(hit_test(hwnd, lparam)),
            WM_SIZE => {
                layout(hwnd);
                Some(0)
            }
            WM_PAINT => {
                paint(hwnd);
                Some(0)
            }
            // The frame rate and GPU are written into the title every second.
            WM_SETTEXT => {
                let result = DefWindowProcW(hwnd, msg, wparam, lparam);
                redraw(hwnd);
                Some(result)
            }
            WM_NCACTIVATE => {
                with_bar(|bar| bar.state.inactive = wparam == 0);
                redraw(hwnd);
                // -1: Windows has no caption of its own to repaint.
                Some(DefWindowProcW(hwnd, msg, wparam, -1))
            }
            WM_NCMOUSEMOVE => {
                let button = Button::from_hit(wparam);
                hover(hwnd, button);
                button.map(|_| 0)
            }
            WM_NCMOUSELEAVE => {
                with_bar(|bar| {
                    bar.state.hot = None;
                    bar.pressed = None;
                    bar.tracking = false;
                });
                redraw(hwnd);
                Some(0)
            }
            // The buttons are worked here, so Windows does not draw its own over them.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                let button = Button::from_hit(wparam)?;
                with_bar(|bar| bar.pressed = Some(button));
                Some(0)
            }
            WM_NCLBUTTONUP => {
                let button = Button::from_hit(wparam)?;
                if with_bar(|bar| bar.pressed.take()).flatten() == Some(button) {
                    press(hwnd, button);
                }
                Some(0)
            }
            WM_SHARPER => {
                with_bar(|bar| {
                    if let Some(art) = bar.sharper.take().and_then(|r| r.try_recv().ok()) {
                        bar.art = art;
                        bar.sky = None;
                    }
                });
                redraw(hwnd);
                Some(0)
            }
            // Moved to a screen of another scale: the size Windows suggests for it.
            WM_DPICHANGED => {
                let r = &*(lparam as *const RECT);
                SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                Some(0)
            }
            _ => None,
        }
    }
}

/// The window's area reaches up to its top: the bar is drawn there. Maximised, the window
/// reaches past the screen by its frame, which stays outside the area.
unsafe fn calc_size(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: with `wparam` set, `lparam` is the NCCALCSIZE_PARAMS Windows passed.
    unsafe {
        let top = (*(lparam as *const NCCALCSIZE_PARAMS)).rgrc[0].top;
        let result = DefWindowProcW(hwnd, WM_NCCALCSIZE, wparam, lparam);
        let maximized = IsZoomed(hwnd) != 0;
        (*(lparam as *mut NCCALCSIZE_PARAMS)).rgrc[0].top = top + if maximized { frame(dpi_of(hwnd)).bottom } else { 0 };
        result
    }
}

unsafe fn hit_test(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    // SAFETY: plain Win32 calls on this thread's live window.
    unsafe {
        let default = DefWindowProcW(hwnd, WM_NCHITTEST, 0, lparam);
        if default != HTCLIENT as LRESULT {
            return default;
        }
        let mut point = POINT { x: (lparam & 0xFFFF) as i16 as i32, y: ((lparam >> 16) & 0xFFFF) as i16 as i32 };
        ScreenToClient(hwnd, &mut point);
        let dpi = dpi_of(hwnd);
        let layout = Layout { width: client_size(hwnd).0 as f32, height: bar_height(dpi) as f32, scale: dpi as f32 / 96.0 };
        layout.hit(point.x as f32 + 0.5, point.y as f32 + 0.5, frame(dpi).bottom as f32, IsZoomed(hwnd) != 0) as LRESULT
    }
}

/// Puts the game's child window under the bar, and has the bar drawn again.
fn layout(hwnd: HWND) {
    let Some(view) = with_bar(|bar| bar.view) else { return };
    let (width, height) = client_size(hwnd);
    let top = bar_height(dpi_of(hwnd)).clamp(0, height as i32);
    // SAFETY: both windows are live and belong to this thread.
    unsafe { SetWindowPos(view, std::ptr::null_mut(), 0, top, width as i32, height as i32 - top, SWP_NOZORDER | SWP_NOACTIVATE) };
    redraw(hwnd);
}

fn redraw(hwnd: HWND) {
    let bar = RECT { left: 0, top: 0, right: client_size(hwnd).0 as i32, bottom: bar_height(dpi_of(hwnd)) };
    // SAFETY: `hwnd` is live; the rectangle is read during the call.
    unsafe { InvalidateRect(hwnd, &bar, 0) };
}

fn hover(hwnd: HWND, button: Option<Button>) {
    let Some((changed, track)) = with_bar(|bar| {
        let changed = bar.state.hot != button;
        bar.state.hot = button;
        (changed, !std::mem::replace(&mut bar.tracking, true))
    }) else {
        return;
    };
    if track {
        let mut track = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE | TME_NONCLIENT,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: the structure is filled in and outlives the call.
        unsafe { TrackMouseEvent(&mut track) };
    }
    if changed {
        redraw(hwnd);
    }
}

fn press(hwnd: HWND, button: Button) {
    // SAFETY: `hwnd` is live; the system commands are Windows' own.
    unsafe {
        let command = match button {
            Button::Minimize => SC_MINIMIZE,
            Button::Maximize if IsZoomed(hwnd) != 0 => SC_RESTORE,
            Button::Maximize => SC_MAXIMIZE,
            Button::Close => SC_CLOSE,
        };
        PostMessageW(hwnd, WM_SYSCOMMAND, command as WPARAM, 0);
    }
}

/// The window's title, as Windows has it.
fn window_text(hwnd: HWND) -> String {
    // SAFETY: the buffer is as long as the call is told.
    unsafe {
        let mut buffer = vec![0u16; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
        let n = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32).max(0) as usize;
        String::from_utf16_lossy(&buffer[..n.min(buffer.len())])
    }
}

unsafe fn paint(hwnd: HWND) {
    // Read before the bar is borrowed: asking for the title sends a message to the window.
    let title = window_text(hwnd);
    let dpi = dpi_of(hwnd);
    let (width, height) = client_size(hwnd);
    let bar = (bar_height(dpi).max(0) as usize).min(height);
    // SAFETY: the paint structure and the pixels outlive the calls that use them.
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if width > 0
            && bar > 0
            && let Some(pixels) = with_bar(|b| b.picture(width, bar, dpi, &title))
            && pixels.len() == width * bar * 4
        {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Rows top to bottom.
                biHeight: -(bar as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            SetDIBitsToDevice(hdc, 0, 0, width as u32, bar as u32, 0, 0, 0, bar as u32, pixels.as_ptr().cast(), &info, DIB_RGB_COLORS);
        }
        EndPaint(hwnd, &ps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_formats::brfnt;
    use sb4_formats::encode::{FontSpec, GlyphSpec, TextureSpec, brfnt_build, model_build, rarc_build, tpl_build, yaz0_encode};
    use std::path::PathBuf;

    fn font_bytes() -> Vec<u8> {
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

    fn lettering() -> Lettering {
        Lettering::new(brfnt::decode(&font_bytes(), "test").expect("font"))
    }

    fn solid(size: u32, rgba: [u8; 4]) -> Vec<u8> {
        rgba.repeat((size * size) as usize)
    }

    fn tpl(name: &str, size: u32, format: u32) -> Vec<u8> {
        tpl_build(&[TextureSpec { name, width: size, height: size, format, rgba: &solid(size, [255; 4]) }])
    }

    /// A game folder with every piece the bar reads; `sky` false leaves the starry sky out.
    fn game_files(name: &str, sky: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-titlebar-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |rel: &str, bytes: Vec<u8>| {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        put("LocalizeData/UsEnglish/LayoutData/Font.arc", yaz0_encode(&rarc_build("Font", &[("MessageFont26.brfnt", font_bytes())])));
        if sky {
            // A dark starfield and a smaller nebula, as in the game's galaxy sky, and the first
            // world's map sky.
            let stars = solid(16, [10, 20, 40, 255]);
            let nebula = solid(8, [200, 50, 200, 255]);
            let model = model_build(&[
                TextureSpec { name: "stars", width: 16, height: 16, format: gxtex::RGBA8, rgba: &stars },
                TextureSpec { name: "nebula", width: 8, height: 8, format: gxtex::RGBA8, rgba: &nebula },
            ]);
            put("ObjectData/GalaxySky.arc", rarc_build("GalaxySky", &[("GalaxySky.bdl", model)]));
            let day = solid(16, [120, 170, 250, 255]);
            let sky = tpl_build(&[TextureSpec { name: "sky", width: 16, height: 16, format: gxtex::RGBA8, rgba: &day }]);
            put("LayoutData/ResultMapBG.arc", rarc_build("ResultMapBG", &[("timg/MyWorldMapBG1.tpl", sky)]));
        }
        put("LocalizeData/UsEnglish/LayoutData/HomeButton.arc", rarc_build("HomeButton", &[("arc/timg/th_mnsIcon_a.tpl", tpl("minus", 8, gxtex::I8))]));
        put("LayoutData/MapGalaxyWorld.arc", rarc_build("Map", &[("timg/MyMapFrame.tpl", tpl("frame", 8, gxtex::I8))]));
        put("LayoutData/TiltGuidance.arc", rarc_build("Tilt", &[("timg/ImBatsu.tpl", tpl("cross", 8, gxtex::I8))]));
        dir
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.02
    }

    #[test]
    fn the_buttons_sit_at_the_right_close_last() {
        let layout = Layout { width: 800.0, height: 38.0, scale: 1.0 };
        assert_eq!(layout.button(Button::Close), [750.0, 0.0, 800.0, 38.0]);
        assert_eq!(layout.button(Button::Maximize), [700.0, 0.0, 750.0, 38.0]);
        assert_eq!(layout.button(Button::Minimize), [650.0, 0.0, 700.0, 38.0]);
        let big = Layout { width: 800.0, height: 57.0, scale: 1.5 };
        assert_eq!(big.button(Button::Close), [725.0, 0.0, 800.0, 57.0]);
    }

    #[test]
    fn windows_is_told_what_each_part_of_the_bar_is() {
        let layout = Layout { width: 800.0, height: 38.0, scale: 1.0 };
        let hit = |x, y, maximized| layout.hit(x, y, 8.0, maximized);
        assert_eq!(hit(300.0, 20.0, false), HTCAPTION);
        assert_eq!(hit(300.0, 2.0, false), HTTOP);
        assert_eq!(hit(3.0, 2.0, false), HTTOPLEFT);
        assert_eq!(hit(797.0, 2.0, false), HTTOPRIGHT);
        assert_eq!(hit(780.0, 20.0, false), HTCLOSE);
        assert_eq!(hit(720.0, 20.0, false), HTMAXBUTTON);
        assert_eq!(hit(660.0, 20.0, false), HTMINBUTTON);
        assert_eq!(hit(300.0, 40.0, false), HTCLIENT);
        // Maximised, the window cannot be sized and the buttons reach the top of the screen.
        assert_eq!(hit(300.0, 2.0, true), HTCAPTION);
        assert_eq!(hit(780.0, 1.0, true), HTCLOSE);
        assert_eq!(Button::from_hit(HTMAXBUTTON as WPARAM), Some(Button::Maximize));
        assert_eq!(Button::from_hit(HTCAPTION as WPARAM), None);
    }

    #[test]
    fn the_title_keeps_whole_parts_that_fit() {
        assert_eq!(split_title("FaceShip - 60 fps - Vulkan on GPU"), ("FaceShip", "60 fps - Vulkan on GPU"));
        assert_eq!(split_title("FaceShip"), ("FaceShip", ""));
        let lettering = lettering();
        // Every letter of the test font is 8 font pixels wide, 12 tall: at size 12, 8 pixels.
        let info = "60 fps - Vulkan on GPU";
        assert_eq!(fit(&lettering, info, 12.0, 1000.0), info);
        assert_eq!(fit(&lettering, info, 12.0, 8.0 * 6.0), "60 fps");
        assert_eq!(fit(&lettering, info, 12.0, 8.0 * 5.0), "");
    }

    #[test]
    fn partly_covered_pixels_are_partly_drawn() {
        let white = Mipped::new(2, 2, &[255; 16]).unwrap();
        let mut canvas = Canvas::new(4, 1);
        canvas.draw(&white, [0.0, 0.0, 2.0, 2.0], [0.5, 0.0, 2.5, 1.0], [1.0; 4], Blend::Over, false);
        let red: Vec<f32> = canvas.pixels.iter().map(|p| p[0]).collect();
        assert!(close(red[0], 0.5) && close(red[1], 1.0) && close(red[2], 0.5) && close(red[3], 0.0), "{red:?}");
    }

    #[test]
    fn light_adds_and_is_tinted() {
        let white = Mipped::new(1, 1, &[255; 4]).unwrap();
        let mut canvas = Canvas::new(1, 1);
        canvas.pixels[0] = [0.1, 0.1, 0.1];
        canvas.draw(&white, [0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0], [1.0, 0.5, 0.0, 0.5], Blend::Add, false);
        let p = canvas.pixels[0];
        assert!(close(p[0], 0.6) && close(p[1], 0.35) && close(p[2], 0.1), "{p:?}");
        // Laid over, half strength half covers.
        canvas.pixels[0] = [0.0; 3];
        canvas.draw(&white, [0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 0.5], Blend::Over, false);
        assert!(close(canvas.pixels[0][0], 0.5));
        assert_eq!(canvas.bgra(), [128, 128, 128, 255]);
    }

    #[test]
    fn smaller_copies_halve_down_to_one_texel_and_keep_colour_under_clear_texels() {
        let rgba: Vec<u8> = (0..5 * 3).flat_map(|i| if i % 2 == 0 { [255, 0, 0, 255] } else { [0, 0, 0, 0] }).collect();
        let picture = Mipped::new(5, 3, &rgba).unwrap();
        let sizes: Vec<(usize, usize)> = picture.levels.iter().map(|l| (l.width, l.height)).collect();
        assert_eq!(sizes, [(5, 3), (2, 1), (1, 1)]);
        // Premultiplied: the clear texels add no black, so red stays red where it shows.
        let t = picture.levels[2].texels[0];
        assert!(t[3] > 0 && t[1] == 0 && t[0] == t[3], "{t:?}");
        assert!(Mipped::new(0, 4, &[]).is_none() && Mipped::new(2, 2, &[0; 8]).is_none());
    }

    #[test]
    fn the_hd_copy_is_drawn_in_the_games_places_and_masks_stay_white() {
        let grey = |side: u32| [100u8, 100, 100, 200].repeat((side * side) as usize);
        let image = Image {
            name: "mask".into(),
            width: 2,
            height: 2,
            rgba: [255u8, 255, 255, 200].repeat(4),
            format: gxtex::I8,
            hd: Some(Box::new(Image { name: String::new(), width: 8, height: 8, rgba: grey(8), format: gxtex::I8, hd: None })),
        };
        let picture = Mipped::of(&image).unwrap();
        assert_eq!((picture.width(), picture.height(), picture.levels[0].width), (2.0, 2.0, 8));
        // White at the mask's strength, premultiplied, wherever it is sampled in the game's texels.
        assert_eq!(picture.levels[0].texels[0], [200, 200, 200, 200]);
        let s = picture.sample(1.0, 1.0, 1.0, false);
        assert!(close(s[0], 200.0 / 255.0) && close(s[3], 200.0 / 255.0), "{s:?}");
        // A game picture's footprint of one texel is four of the copy's: two levels down.
        let mut canvas = Canvas::new(2, 2);
        canvas.draw(&picture, [0.0, 0.0, 2.0, 2.0], [0.0, 0.0, 2.0, 2.0], [1.0; 4], Blend::Over, false);
        assert!(close(canvas.pixels[0][0], 200.0 / 255.0));
    }

    #[test]
    fn the_bar_is_drawn_from_the_game_files() {
        let dir = game_files("ok", true);
        let art = Art::load(&dir).expect("loads");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(art.stars.width(), 16.0, "the starfield is the larger solid picture");
        assert!(art.sky.is_some(), "the first world's sky");
        assert!(art.marks.iter().all(Option::is_some) && art.ship.is_none());
        let layout = Layout { width: 320.0, height: 38.0, scale: 1.0 };
        let plain = compose(&art, &layout, "FaceShip - 60 fps", State::default());
        assert_eq!((plain.width, plain.height), (320, 38));
        // The sky is the world's blue, deepened for the title to read on, and the close mark is
        // the launcher's pale blue.
        let sky = plain.pixels[37 * 320 + 200];
        assert!(sky[2] > 0.5 && sky[1] < sky[2] * 0.6 && sky[0] < sky[1], "{sky:?}");
        let mark = plain.pixels[19 * 320 + 295];
        assert!(close(mark[0], SKY_DIM[0]) && close(mark[2], SKY_DIM[2]), "{mark:?}");
        // Under the pointer it turns red; in the background it dims towards the sky.
        let hot = compose(&art, &layout, "FaceShip", State { hot: Some(Button::Close), inactive: false });
        assert!(close(hot.pixels[19 * 320 + 295][0], DANGER[0]) && hot.pixels[19 * 320 + 295][1] < 0.5);
        let dim = compose(&art, &layout, "FaceShip", State { hot: None, inactive: true });
        assert!(dim.pixels[19 * 320 + 295][0] < mark[0] - 0.05);
        // The name is written in the font's letters: something lighter than the sky left of the buttons.
        assert!(plain.pixels.iter().enumerate().any(|(i, p)| i % 320 < 160 && p[0] > sky[0] + 0.2));
    }

    #[test]
    fn without_the_lettering_or_the_sky_windows_keeps_its_bar() {
        let dir = game_files("nosky", false);
        let missing = Art::load(&dir).err().expect("fails");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(missing.contains("GalaxySky"), "{missing}");
        let empty = std::env::temp_dir().join(format!("sb4-titlebar-{}-empty", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        assert!(Art::load(&empty).err().expect("fails").contains("font"));
        let _ = std::fs::remove_dir_all(&empty);
    }

    /// Development aid: `SB4_GAME_FILES=<files folder> SB4_TITLEBAR_OUT=<folder> cargo test -p
    /// sb4-render titlebar::tests::preview -- --ignored` writes the bar as PNGs, at 100 % and
    /// 150 %, as it looks and with the close button under the pointer.
    #[test]
    #[ignore]
    fn preview() {
        let files = PathBuf::from(std::env::var_os("SB4_GAME_FILES").expect("SB4_GAME_FILES"));
        let out = PathBuf::from(std::env::var_os("SB4_TITLEBAR_OUT").expect("SB4_TITLEBAR_OUT"));
        std::fs::create_dir_all(&out).unwrap();
        let started = std::time::Instant::now();
        let pack = std::env::var_os("SB4_HD_PACK").map(PathBuf::from);
        let art = match &pack {
            Some(pack) => Art::load_sharper(&files, pack),
            None => Art::load(&files),
        }
        .expect("loads");
        eprintln!("read in {:.0?}", started.elapsed());
        let texels = |m: &Mipped| format!("{}x{} texels for {}x{}", m.levels[0].width, m.levels[0].height, m.width(), m.height());
        eprintln!("starfield {}; sky {:?}; ship {:?}", texels(&art.stars), art.sky.as_ref().map(texels), art.ship.as_ref().map(texels));
        eprintln!("marks {:?}; letters {:?}", art.marks.iter().map(|m| m.as_ref().map(texels)).collect::<Vec<_>>(), art.lettering.sheets.first().map(|s| s.as_ref().map(texels)));
        let title = "FaceShip - 60 fps - Vulkan on NVIDIA GeForce RTX 5090";
        for (name, width, scale, state) in [
            ("bar-100", 1280.0, 1.0, State::default()),
            ("bar-100-hot", 1280.0, 1.0, State { hot: Some(Button::Close), inactive: false }),
            ("bar-150", 1920.0, 1.5, State { hot: Some(Button::Maximize), inactive: false }),
            ("bar-100-inactive", 1280.0, 1.0, State { hot: None, inactive: true }),
        ] {
            let layout = Layout { width, height: (HEIGHT * scale).round(), scale };
            let started = std::time::Instant::now();
            let canvas = compose(&art, &layout, title, state);
            eprintln!("{name}: composed in {:.1?}", started.elapsed());
            let rgba: Vec<u8> = canvas.bgra().chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            let file = std::io::BufWriter::new(std::fs::File::create(out.join(format!("{name}.png"))).unwrap());
            let mut encoder = png::Encoder::new(file, canvas.width as u32, canvas.height as u32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&rgba).unwrap();
        }
    }
}
