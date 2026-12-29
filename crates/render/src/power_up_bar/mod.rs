//! The power-up bar of the solo power-up switcher: a row of round buttons along the bottom of the
//! game's picture, one for each power-up Mario can be given. The player opens it with its
//! control, points at a button with the game's pointer and presses A.
//!
//! The game says what it can give with [`offer`] and takes the player's choice with
//! [`take_pick`]. [`read`] sits on the way from the player's remote to the game: it opens and
//! closes the bar and keeps A, B and + from the game while the bar is open. The overlay draws the
//! bar ([`PowerUpBar`]) on its own egui page, over the name tags and under the settings menu.

pub mod pictures;

use crate::painter::Page;
use pictures::Tint;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use egui::{Color32, ColorImage, FontId, Painter, Pos2, Rect, Rounding, Shape, Stroke, TextureHandle, TextureOptions, TexturesDelta, pos2, vec2};
use sb4_input::button;
use sb4_settings::{Action, Prompts};

/// The buttons: one for each power-up on the bar.
const BUTTONS: usize = 10;
/// The game's power-up numbers, left to right: Mario, Cloud, Rock, Bee, Boo, Fire, Spring, Rainbow, Ice, Flying.
const MODES: [u16; BUTTONS] = [0, 12, 13, 4, 6, 2, 5, 1, 3, 7];
/// The picture font's glyph that shows each power-up, where it has one.
const GLYPHS: [Option<u32>; BUTTONS] = [Some(19), Some(55), None, None, None, None, None, Some(40), None, Some(70)];
/// The picture font's pointing hand, drawn at the pointer.
const HAND_GLYPH: u32 = 38;
/// The slot of the hand among the glyphs.
const HAND: usize = BUTTONS;
/// Side of the pictures made of the items, in pixels.
const ITEM_SIZE: usize = 128;
/// An offer older than this (ten frames) counts as none: the game has stopped offering.
const OFFER_LIFE: Duration = Duration::from_millis(170);
/// How far past its edge a button still takes the pointer, squared.
const REACH: f32 = 1.2;
/// The layout's height in points: the game's own screen height.
const HEIGHT: f32 = 456.0;

// ---------------------------------------------------------------------------------------------
// What the game offers and takes
// ---------------------------------------------------------------------------------------------

const NO_PICK: u32 = u32::MAX;
static OFFER_MODES: AtomicU32 = AtomicU32::new(0);
static OFFER_NOW: AtomicU32 = AtomicU32::new(0);
/// When the offer was made, in microseconds from [`start`].
static OFFER_AT: AtomicU64 = AtomicU64::new(0);
static PICK: AtomicU32 = AtomicU32::new(NO_PICK);

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn micros() -> u64 {
    start().elapsed().as_micros() as u64
}

/// The game can give the power-ups in `modes` (bit n for power-up n) and Mario has `now`. Called
/// every frame while the switcher can be used; `0` modes shuts the bar.
pub fn offer(modes: u32, now: u16) {
    if modes == 0 {
        if OFFER_MODES.load(Ordering::Relaxed) != 0 {
            OFFER_MODES.store(0, Ordering::Relaxed);
        }
        return;
    }
    OFFER_NOW.store(u32::from(now), Ordering::Relaxed);
    OFFER_AT.store(micros(), Ordering::Relaxed);
    OFFER_MODES.store(modes, Ordering::Relaxed);
}

/// The power-up the player picked since this was last called.
pub fn take_pick() -> Option<u16> {
    let pick = PICK.swap(NO_PICK, Ordering::Relaxed);
    (pick != NO_PICK).then_some(pick as u16)
}

/// What is on offer now: the modes and Mario's own.
fn offered() -> Option<(u32, u16)> {
    let modes = OFFER_MODES.load(Ordering::Relaxed);
    let age = micros().saturating_sub(OFFER_AT.load(Ordering::Relaxed));
    (modes != 0 && Duration::from_micros(age) <= OFFER_LIFE).then(|| (modes, OFFER_NOW.load(Ordering::Relaxed) as u16))
}

/// The game has offered power-ups lately, so the bar can be opened.
pub(crate) fn usable() -> bool {
    offered().is_some()
}

pub(crate) fn is_open() -> bool {
    control().open
}

/// Whether the mouse's left button is A, as in a menu: until it is let go, or the click that picked would be a B in play.
pub fn takes_clicks() -> bool {
    let control = control();
    control.open || control.hidden != 0
}

// ---------------------------------------------------------------------------------------------
// Where the buttons are
// ---------------------------------------------------------------------------------------------

/// Where everything of the bar is on a picture of a given size (any unit: pixels or points).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    size: [f32; 2],
    bar_top: f32,
    bar_height: f32,
    radius: f32,
}

impl Layout {
    fn new(size: [f32; 2]) -> Layout {
        let bar_height = size[1] * 0.17;
        let radius = (bar_height * 0.38).min(size[0] / BUTTONS as f32 * 0.42);
        Layout { size, bar_top: size[1] - bar_height, bar_height, radius }
    }

    /// The middle of button `slot`.
    fn centre(&self, slot: usize) -> [f32; 2] {
        [self.size[0] * (slot as f32 + 0.5) / BUTTONS as f32, self.bar_top + self.bar_height * 0.5]
    }

    /// The tab on the bar's top edge that shows the control's name: left, top, right, bottom.
    fn tab(&self) -> [f32; 4] {
        let [w, _] = self.size;
        [w * 0.38, self.bar_top - self.bar_height * 0.26, w * 0.62, self.bar_top]
    }

    /// Whether `at` is on button `slot`, which can be taken only if its power-up is in `modes`.
    fn on_button(&self, slot: usize, at: [f32; 2], modes: u32) -> bool {
        let [x, y] = self.centre(slot);
        let (dx, dy) = (at[0] - x, at[1] - y);
        modes >> MODES[slot] & 1 != 0 && dx * dx + dy * dy <= self.radius * self.radius * REACH
    }

    /// The power-up whose button `at` is on.
    fn hit(&self, at: [f32; 2], modes: u32) -> Option<u16> {
        (0..BUTTONS).find(|&slot| self.on_button(slot, at, modes)).map(|slot| MODES[slot])
    }
}

/// The game's pointer (-1 to 1 across and down the picture) as a point of a picture `size` big.
fn on_picture(pointer: [f32; 2], size: [f32; 2]) -> [f32; 2] {
    [(pointer[0] + 1.0) * 0.5 * size[0], (pointer[1] + 1.0) * 0.5 * size[1]]
}

// ---------------------------------------------------------------------------------------------
// Opening, closing and clicking
// ---------------------------------------------------------------------------------------------

struct Control {
    open: bool,
    /// The buttons as last read, for their presses.
    a_down: bool,
    b_down: bool,
    plus_down: bool,
    /// Buttons kept from the game until they are let go.
    hidden: u32,
    pointer: Option<[f32; 2]>,
    /// The size of the game's picture; only its shape matters here.
    picture: [f32; 2],
}

static CONTROL: Mutex<Control> = Mutex::new(Control::new());

fn control() -> std::sync::MutexGuard<'static, Control> {
    CONTROL.lock().unwrap_or_else(|e| e.into_inner())
}

impl Control {
    const fn new() -> Control {
        Control { open: false, a_down: false, b_down: false, plus_down: false, hidden: 0, pointer: None, picture: [16.0, 9.0] }
    }

    /// One read of the player's remote: `buttons` ([`button`]) and where it points, whether the
    /// control was `pressed`, and what the game offers. Returns the buttons the game gets, and
    /// the power-up picked, if one was.
    fn step(&mut self, buttons: u32, pointer: Option<[f32; 2]>, pressed: bool, offer: Option<(u32, u16)>) -> (u32, Option<u16>) {
        let edge = |now: bool, before: bool| now && !before;
        let a_press = edge(buttons & button::A != 0, self.a_down);
        let b_press = edge(buttons & button::B != 0, self.b_down);
        let plus_press = edge(buttons & button::PLUS != 0, self.plus_down);
        (self.a_down, self.b_down, self.plus_down) = (buttons & button::A != 0, buttons & button::B != 0, buttons & button::PLUS != 0);
        self.pointer = pointer;
        match offer {
            None => self.open = false,
            Some(_) if pressed => self.open = !self.open,
            // + closes it and goes on to pause.
            Some(_) if self.open && plus_press => self.open = false,
            Some(_) if self.open && b_press => {
                self.open = false;
                self.hidden |= button::B;
            }
            Some(_) => {}
        }
        let mut pick = None;
        if let (true, true, Some((modes, _)), Some(at)) = (self.open, a_press, offer, pointer) {
            pick = Layout::new(self.picture).hit(on_picture(at, self.picture), modes);
            if pick.is_some() {
                self.open = false;
                self.hidden |= button::A;
            }
        }
        self.hidden &= buttons;
        let mut game = buttons & !self.hidden;
        if self.open {
            game &= !(button::A | button::B | button::PLUS);
        }
        (game, pick)
    }
}

/// The first player's remote on its way to the game: the buttons the game gets. Called each time
/// the game reads its controller, with the buttons ([`button`]) and where the remote points.
pub fn read(buttons: u32, pointer: Option<[f32; 2]>) -> u32 {
    // Taken whether or not the bar can be used, so that no press waits for later.
    let pressed = sb4_input::power_up_bar_presses() > 0;
    let offer = offered();
    let (game, pick) = control().step(buttons, pointer, pressed, offer);
    if let Some(mode) = pick {
        PICK.store(u32::from(mode), Ordering::Relaxed);
    }
    game
}

/// The size of the picture the game is drawn on, for where the buttons are.
pub(crate) fn set_picture(size: [f32; 2]) {
    if size[0] >= 1.0 && size[1] >= 1.0 {
        control().picture = size;
    }
}

/// What the drawing needs while the bar is open.
struct View {
    pointer: Option<[f32; 2]>,
    modes: u32,
    now: u16,
}

fn view() -> Option<View> {
    let control = control();
    let (modes, now) = offered().filter(|_| control.open)?;
    Some(View { pointer: control.pointer, modes, now })
}

/// The name of the control on the device in use, for the tab: the keyboard's where a gamepad has none, and nothing on a
/// touch screen, whose control has a picture of its own.
fn control_name() -> String {
    if sb4_input::played_by_touch() {
        return String::new();
    }
    let input = sb4_input::settings();
    let on_pad = match sb4_input::prompts() {
        Prompts::Gamepad(kind) => input.gamepad.shown(Action::PowerUpBar).map(|bind| bind.label_for(kind)),
        _ => None,
    };
    on_pad.or_else(|| input.keyboard.shown(Action::PowerUpBar).map(|bind| bind.label())).unwrap_or_else(|| "None".into())
}

// ---------------------------------------------------------------------------------------------
// The pictures
// ---------------------------------------------------------------------------------------------

/// What the thread that makes the pictures sends.
enum Made {
    /// Glyph cells of the picture font, by slot (the hand last).
    Glyphs(Vec<(usize, ColorImage)>),
    /// The items' pictures, by slot.
    Items(Vec<(usize, ColorImage)>),
}

/// The model each button's item is drawn from and its tint (the disc has no Ice Flower or Red
/// Star: they are the Fire Flower and the Power Star, tinted).
fn item_of(slot: usize) -> (&'static str, Tint) {
    match slot {
        0 => ("MarioCap", Tint::None),
        1 => ("PowerUpCloud", Tint::Cloud),
        2 => ("PowerUpRock", Tint::None),
        3 => ("PowerUpBee", Tint::None),
        4 => ("PowerUpTeresa", Tint::None),
        5 => ("PowerUpFire", Tint::None),
        6 => ("PowerUpHopper", Tint::None),
        7 => ("PowerUpInvincible", Tint::Rainbow),
        8 => ("PowerUpFire", Tint::Icy),
        _ => ("PowerStar", Tint::Red),
    }
}

fn make_pictures(files: PathBuf, send: impl Fn(Made)) {
    let wanted: Vec<(usize, u32)> = GLYPHS.iter().enumerate().filter_map(|(slot, g)| Some((slot, (*g)?))).chain([(HAND, HAND_GLYPH)]).collect();
    send(Made::Glyphs(glyph_cells(&files, &wanted)));
    let mut items: Vec<(usize, ColorImage)> = (0..BUTTONS)
        .filter_map(|slot| {
            let (archive, tint) = item_of(slot);
            Some((slot, pictures::item(&files, archive, ITEM_SIZE, tint)?))
        })
        .collect();
    // The disc has no Red Star model, so it has a picture of its own.
    if let Some(star) = red_star() {
        items.retain(|(slot, _)| *slot != BUTTONS - 1);
        items.push((BUTTONS - 1, star));
    }
    send(Made::Items(items));
}

/// `rgba` as a picture. egui's own reading of see-through pixels makes them brighter than the
/// game's kind of blending does.
pub(crate) fn image(size: [usize; 2], rgba: &[u8]) -> ColorImage {
    ColorImage { size, pixels: rgba.chunks_exact(4).map(|p| see_through([p[0], p[1], p[2]], p[3])).collect() }
}

fn see_through(colour: [u8; 3], alpha: u8) -> Color32 {
    let part = |c: u8| ((u32::from(c) * u32::from(alpha) + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(part(colour[0]), part(colour[1]), part(colour[2]), alpha)
}

fn red_star() -> Option<ColorImage> {
    let mut decoder = png::Decoder::new(&include_bytes!("../../assets/red_star.png")[..]);
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut bytes = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut bytes).ok()?;
    let fits = info.color_type == png::ColorType::Rgba && info.width > 0 && info.height > 0;
    fits.then(|| image([info.width as usize, info.height as usize], &bytes[..info.buffer_size()]))
}

fn be16(data: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?)))
}

fn be32(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The cells of the glyphs `wanted` (slot and glyph index) cut out of the picture font, from the
/// first language that has it.
fn glyph_cells(files: &Path, wanted: &[(usize, u32)]) -> Vec<(usize, ColorImage)> {
    for language in crate::overlay::art::languages(files) {
        let Ok(bytes) = std::fs::read(files.join(format!("LocalizeData/{language}/LayoutData/Font.arc"))) else { continue };
        let Some(archive) = sb4_formats::archive::Archive::open(bytes) else { continue };
        let file = ["PictureFont.brfnt", "picturefont.brfnt"].iter().find_map(|name| archive.find_suffix(name));
        if let Some(cells) = file.and_then(|file| cut_glyphs(archive.bytes(file), wanted)) {
            return cells;
        }
    }
    Vec::new()
}

/// A font file's glyph sheets, and the cells of `wanted` cut from them.
fn cut_glyphs(font: &[u8], wanted: &[(usize, u32)]) -> Option<Vec<(usize, ColorImage)>> {
    const TGLP: &[u8; 4] = b"TGLP";
    if font.get(..4)? != b"RFNT" {
        return None;
    }
    let (mut at, blocks) = (be16(font, 12)?, be16(font, 14)?);
    for _ in 0..blocks {
        let len = be32(font, at + 4)?;
        if len < 8 {
            return None;
        }
        if font.get(at..at + 4)? == TGLP {
            return sheet_cells(font, at, wanted);
        }
        at += len;
    }
    None
}

/// `block` is where the font's glyph sheet block begins.
fn sheet_cells(font: &[u8], block: usize, wanted: &[(usize, u32)]) -> Option<Vec<(usize, ColorImage)>> {
    let (cell_w, cell_h) = (usize::from(*font.get(block + 8)?), usize::from(*font.get(block + 9)?));
    let sheet_bytes = be32(font, block + 12)?;
    let (format, cols, rows) = (be16(font, block + 18)? & 0x7FFF, be16(font, block + 20)?, be16(font, block + 22)?);
    let (sheet_w, sheet_h) = (be16(font, block + 24)?, be16(font, block + 26)?);
    let data = be32(font, block + 28)?;
    let per_sheet = cols * rows;
    if per_sheet == 0 || cell_w == 0 || cell_h == 0 {
        return None;
    }
    let mut cells = Vec::new();
    for &(slot, glyph) in wanted {
        let (sheet, index) = (glyph as usize / per_sheet, glyph as usize % per_sheet);
        let start = data.checked_add(sheet.checked_mul(sheet_bytes)?)?;
        let pixels =
            sb4_formats::gxtex::decode(format as u32, sheet_w as u32, sheet_h as u32, font.get(start..start.checked_add(sheet_bytes)?)?, None)?;
        let (x0, y0) = ((index % cols) * (cell_w + 1), (index / cols) * (cell_h + 1));
        if x0 + cell_w > sheet_w || y0 + cell_h > sheet_h {
            continue;
        }
        let mut cell = Vec::with_capacity(cell_w * cell_h * 4);
        for y in 0..cell_h {
            let from = ((y0 + y) * sheet_w + x0) * 4;
            cell.extend_from_slice(pixels.get(from..from + cell_w * 4)?);
        }
        cells.push((slot, image([cell_w, cell_h], &cell)));
    }
    Some(cells)
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

const NAVY: [u8; 3] = [12, 30, 80];
const BAR_ALPHA: u8 = 235;
const FONT: &[u8] = include_bytes!("../../../cosmic-ui/assets/ProggyClean.ttf");

/// Lays the bar out and paints it, with the pictures it has been given.
pub(crate) struct PowerUpBar {
    ctx: egui::Context,
    glyphs: [Option<TextureHandle>; BUTTONS + 1],
    items: [Option<TextureHandle>; BUTTONS],
    /// The thread that makes the pictures, once the switcher is usable.
    making: Option<Receiver<Made>>,
    started: bool,
}

impl PowerUpBar {
    pub fn new() -> PowerUpBar {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("bar".into(), egui::FontData::from_static(FONT));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "bar".into());
        ctx.set_fonts(fonts);
        PowerUpBar { ctx, glyphs: Default::default(), items: Default::default(), making: None, started: false }
    }

    /// The bar to show now on a picture `size` pixels big (`files` is the game's `files` folder),
    /// and what changed of its pictures.
    pub fn page(&mut self, files: &Path, size: [f32; 2]) -> (Option<Page>, TexturesDelta) {
        if !self.started && usable() {
            self.start(files);
        }
        let loaded = self.take_made();
        // Before the first picture is drawn its size is not known: the game's own shape stands in.
        let size = if size[0] >= 1.0 && size[1] >= 1.0 { size } else { [1280.0, 720.0] };
        match view() {
            Some(view) => self.lay_out(&view, &control_name(), size),
            None if loaded => (None, self.run(size, |_| {}).1),
            None => (None, TexturesDelta::default()),
        }
    }

    fn start(&mut self, files: &Path) {
        self.started = true;
        let (send, receive) = channel();
        let files = files.to_path_buf();
        let spawned = std::thread::Builder::new().name("power-up-pictures".into()).spawn(move || make_pictures(files, |made| drop(send.send(made))));
        match spawned {
            Ok(_) => self.making = Some(receive),
            Err(e) => eprintln!("[render] the power-up bar's pictures cannot be made: {e}"),
        }
    }

    /// Takes what the thread has made so far. Whether there was anything.
    fn take_made(&mut self) -> bool {
        let Some(receive) = &self.making else { return false };
        let mut any = false;
        while let Ok(made) = receive.try_recv() {
            any = true;
            let (list, handles) = match made {
                Made::Glyphs(list) => (list, &mut self.glyphs[..]),
                Made::Items(list) => (list, &mut self.items[..]),
            };
            for (slot, image) in list {
                handles[slot] = Some(self.ctx.load_texture(format!("power-up-{slot}"), image, TextureOptions::LINEAR));
            }
        }
        any
    }

    fn run(&self, size: [f32; 2], draw: impl FnMut(&egui::Context)) -> (Page, TexturesDelta) {
        let layout = vec2(HEIGHT * size[0] / size[1], HEIGHT);
        let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, layout)), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some((size[1] / HEIGHT).max(0.25));
        let output = self.ctx.run(input, draw);
        let primitives = Arc::new(self.ctx.tessellate(output.shapes, output.pixels_per_point));
        (Page { primitives, size: layout.into(), whole: false, patches: Vec::new() }, output.textures_delta)
    }

    fn lay_out(&self, view: &View, name: &str, size: [f32; 2]) -> (Option<Page>, TexturesDelta) {
        let (page, textures) =
            self.run(size, |ctx| self.draw(&ctx.layer_painter(egui::LayerId::background()), view, name, ctx.screen_rect().size().into(), size[1]));
        (Some(page), textures)
    }

    /// Paints the bar on a layout `size` points big, shown on a picture `picture_height` pixels
    /// tall.
    fn draw(&self, painter: &Painter, view: &View, name: &str, size: [f32; 2], picture_height: f32) {
        let layout = Layout::new(size);
        // Lines and edges a fixed number of pixels thick, in points.
        let pixel = HEIGHT / picture_height;
        let navy = see_through(NAVY, BAR_ALPHA);
        let top = layout.bar_top;
        painter.rect_filled(Rect::from_min_max(pos2(0.0, top), pos2(size[0], size[1])), 0.0, navy);
        painter.line_segment([pos2(0.0, top), pos2(size[0], top)], Stroke::new(2.0 * pixel, Color32::from_rgb(90, 160, 235)));
        if !name.is_empty() {
            self.draw_tab(painter, &layout, name, pixel, navy);
        }
        let pointer = view.pointer.map(|p| on_picture(p, size));
        for slot in 0..BUTTONS {
            let hover = pointer.is_some_and(|p| layout.on_button(slot, p, view.modes));
            self.draw_button(painter, &layout, slot, hover, view);
        }
        if let Some(at) = pointer {
            self.draw_pointer(painter, pos2(at[0], at[1]), layout.radius);
        }
    }

    fn draw_tab(&self, painter: &Painter, layout: &Layout, name: &str, pixel: f32, navy: Color32) {
        let [x0, y0, x1, y1] = layout.tab();
        let tab = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1 + 2.0 * pixel));
        let round = layout.bar_height * 0.26;
        painter.rect_filled(tab, Rounding { nw: round, ne: round, sw: 0.0, se: 0.0 }, navy);
        let text = painter.layout_no_wrap(name.to_owned(), self.font(round), Color32::from_rgb(235, 245, 255));
        // The font is 13 pixels tall and sits one of them low.
        let low = vec2(0.0, round / 13.0);
        painter.galley(tab.center() - text.size() * 0.5 + low, text, Color32::WHITE);
    }

    fn draw_button(&self, painter: &Painter, layout: &Layout, slot: usize, hover: bool, view: &View) {
        let [cx, cy] = layout.centre(slot);
        let centre = pos2(cx, cy);
        let mode = MODES[slot];
        let takable = view.modes >> mode & 1 != 0;
        let r = if hover { layout.radius * 1.15 } else { layout.radius };
        let fade = if takable { 1.0 } else { 0.35 };
        let rim = if mode == view.now {
            [255, 205, 60]
        } else if hover {
            [255, 255, 255]
        } else {
            [150, 205, 255]
        };
        // A glass bubble: darker at the rim, lighter towards the middle.
        for k in 0..8 {
            let f = k as f32 / 7.0;
            let colour = [(25.0 + 70.0 * f) as u8, (60.0 + 95.0 * f) as u8, (140.0 + 90.0 * f) as u8];
            painter.circle_filled(centre - vec2(r * 0.12 * f, r * 0.12 * f), r * (1.0 - 0.55 * f), faded(colour, 255, fade));
        }
        // egui draws a circle's line outside its edge.
        painter.circle_stroke(centre, r * 0.95, Stroke::new(r * 0.1, faded(rim, 255, fade)));
        match self.items[slot].as_ref().map(|item| (item, 1.9)).or_else(|| self.glyphs[slot].as_ref().map(|glyph| (glyph, 1.3))) {
            Some((texture, scale)) => {
                let side = r * scale;
                let white = Color32::from_white_alpha((255.0 * fade) as u8);
                painter.image(texture.id(), Rect::from_center_size(centre, vec2(side, side)), UNIT_UV, white);
            }
            None => {
                drawn_icon(painter, mode, centre, r);
                if !takable {
                    painter.circle_filled(centre, r * 0.9, see_through([20, 50, 130], 165));
                }
            }
        }
        // The bubble's shine, over the item.
        let shine = arc(centre, r * 0.82, 3.6, 4.5, 12);
        painter.add(Shape::line(shine, Stroke::new(r * 0.1, faded([255, 255, 255], 120, fade))));
    }

    /// The game's hand, its fingertip at the pointer.
    fn draw_pointer(&self, painter: &Painter, at: Pos2, radius: f32) {
        match &self.glyphs[HAND] {
            Some(hand) => {
                let s = radius * 1.3;
                let rect = Rect::from_min_max(at - vec2(s * 0.45, s * 0.1), at + vec2(s * 0.55, s * 0.9));
                painter.image(hand.id(), rect, UNIT_UV, Color32::WHITE);
            }
            None => {
                painter.circle_filled(at, radius * 0.18, Color32::WHITE);
            }
        }
    }

    /// The font whose lines are `height` tall (egui's size is the em's).
    fn font(&self, height: f32) -> FontId {
        const PROBE: f32 = 32.0;
        let line = self.ctx.fonts(|f| f.row_height(&FontId::proportional(PROBE)));
        FontId::proportional(height * PROBE / line)
    }
}

const UNIT_UV: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(1.0, 1.0) };

/// `colour` with `alpha`, made `fade` times as solid.
fn faded(colour: [u8; 3], alpha: u8, fade: f32) -> Color32 {
    see_through(colour, (f32::from(alpha) * fade) as u8)
}

/// The points of an arc, from angle `from` to `to` (radians, y down) in `segments` steps.
fn arc(centre: Pos2, radius: f32, from: f32, to: f32, segments: usize) -> Vec<Pos2> {
    (0..=segments)
        .map(|i| {
            let angle = from + (to - from) * i as f32 / segments as f32;
            centre + vec2(angle.cos(), angle.sin()) * radius
        })
        .collect()
}

const HALF_TURN: f32 = 3.14159;
const FULL_TURN: f32 = 6.28318;

/// `c` moved by (`x`, `y`) radii.
fn at(c: Pos2, r: f32, x: f32, y: f32) -> Pos2 {
    pos2(c.x + x * r, c.y + y * r)
}

fn rect_of(c: Pos2, r: f32, from: [f32; 2], to: [f32; 2]) -> Rect {
    Rect::from_min_max(at(c, r, from[0], from[1]), at(c, r, to[0], to[1]))
}

fn solid(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn star(painter: &Painter, c: Pos2, r: f32, colour: Color32) {
    let points: Vec<Pos2> = (0..10)
        .map(|i| {
            let angle = -1.5708 + i as f32 * 0.62832;
            let reach = if i % 2 == 1 { r * 0.45 } else { r };
            pos2(c.x + angle.cos() * reach, c.y + angle.sin() * reach)
        })
        .collect();
    // A fan from the middle: the star is not convex.
    for i in 0..10 {
        painter.add(Shape::convex_polygon(vec![c, points[i], points[(i + 1) % 10]], colour, Stroke::NONE));
    }
}

fn mushroom(painter: &Painter, c: Pos2, r: f32, cap: Color32, stem: Color32) {
    painter.rect_filled(rect_of(c, r, [-0.25, 0.1], [0.25, 0.65]), r * 0.1, stem);
    painter.add(Shape::convex_polygon(arc(at(c, r, 0.0, 0.15), r * 0.65, HALF_TURN, FULL_TURN, 16), cap, Stroke::NONE));
}

fn flower(painter: &Painter, c: Pos2, r: f32, outer: Color32, middle: Color32) {
    painter.rect_filled(rect_of(c, r, [-0.08, 0.2], [0.08, 0.7]), 0.0, solid(60, 170, 70));
    painter.circle_filled(at(c, r, 0.0, -0.2), r * 0.5, outer);
    painter.circle_filled(at(c, r, 0.0, -0.2), r * 0.28, middle);
}

/// A power-up's icon drawn in shapes, in a circle of radius `r` around `c`.
fn drawn_icon(painter: &Painter, mode: u16, c: Pos2, r: f32) {
    let white = Color32::WHITE;
    let dark = solid(40, 40, 50);
    let beige = solid(240, 220, 170);
    match mode {
        0 => {
            let red = solid(225, 40, 40);
            painter.add(Shape::convex_polygon(arc(at(c, r, 0.0, 0.1), r * 0.65, HALF_TURN, FULL_TURN, 16), red, Stroke::NONE));
            painter.rect_filled(rect_of(c, r, [-0.65, 0.1], [0.65, 0.3]), r * 0.1, red);
            painter.circle_filled(at(c, r, 0.0, -0.3), r * 0.2, white);
        }
        12 => {
            for i in 0..5 {
                let a = i as f32 * 1.2566;
                painter.circle_filled(at(c, r, a.cos() * 0.4, a.sin() * 0.4), r * 0.3, white);
            }
            painter.circle_filled(c, r * 0.2, solid(250, 220, 90));
        }
        13 => {
            mushroom(painter, c, r, solid(150, 150, 160), beige);
            painter.circle_filled(at(c, r, -0.25, -0.15), r * 0.1, solid(90, 90, 100));
            painter.circle_filled(at(c, r, 0.25, -0.2), r * 0.1, solid(90, 90, 100));
        }
        4 => {
            mushroom(painter, c, r, solid(250, 210, 40), beige);
            painter.rect_filled(rect_of(c, r, [-0.4, -0.3], [0.4, -0.18]), 0.0, dark);
            painter.rect_filled(rect_of(c, r, [-0.55, -0.05], [0.55, 0.07]), 0.0, dark);
        }
        6 => {
            mushroom(painter, c, r, white, solid(220, 220, 235));
            painter.circle_filled(at(c, r, -0.2, -0.2), r * 0.08, dark);
            painter.circle_filled(at(c, r, 0.2, -0.2), r * 0.08, dark);
        }
        2 => flower(painter, c, r, solid(240, 90, 30), solid(255, 220, 60)),
        3 => flower(painter, c, r, solid(150, 235, 250), white),
        5 => {
            for i in 0..3 {
                let down = i as f32 * 0.4;
                painter.rect_filled(rect_of(c, r, [-0.4, -0.55 + down], [0.4, -0.3 + down]), r * 0.12, solid(170, 170, 180));
            }
        }
        1 => {
            star(painter, c, r * 0.7, solid(250, 190, 40));
            painter.circle_filled(c, r * 0.25, solid(80, 200, 120));
            painter.circle_filled(c, r * 0.12, solid(90, 140, 255));
        }
        7 => star(painter, c, r * 0.7, solid(230, 50, 50)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_MODES: u32 = 0xFFFF;

    #[test]
    fn a_click_picks_the_button_it_is_on_and_only_a_button_that_can_be_taken() {
        for size in [[1280.0, 720.0], [1920.0, 800.0], [800.0, 800.0]] {
            let layout = Layout::new(size);
            for slot in 0..BUTTONS {
                assert_eq!(layout.hit(layout.centre(slot), ALL_MODES), Some(MODES[slot]), "{size:?} slot {slot}");
                assert_eq!(layout.hit(layout.centre(slot), ALL_MODES & !(1 << MODES[slot])), None, "a power-up that is not on offer");
            }
            assert_eq!(layout.hit([size[0] / 2.0, size[1] * 0.3], ALL_MODES), None, "above the bar");
            let [x, y] = layout.centre(0);
            assert_eq!(layout.hit([x, y + layout.radius * 1.2], ALL_MODES), None, "just under the button");
            for slot in 0..BUTTONS {
                let [x, y] = layout.centre(slot);
                assert!(y + layout.radius <= size[1] && x - layout.radius >= 0.0 && x + layout.radius <= size[0], "button {slot} is on the picture");
            }
        }
    }

    #[test]
    fn the_pointer_is_taken_across_the_picture() {
        assert_eq!(on_picture([-1.0, -1.0], [200.0, 100.0]), [0.0, 0.0]);
        assert_eq!(on_picture([1.0, 1.0], [200.0, 100.0]), [200.0, 100.0]);
        assert_eq!(on_picture([0.0, 0.0], [200.0, 100.0]), [100.0, 50.0]);
    }

    fn offer_all() -> Option<(u32, u16)> {
        Some((ALL_MODES, 0))
    }

    fn pointing_at(slot: usize) -> Option<[f32; 2]> {
        let size = Control::new().picture;
        let [x, y] = Layout::new(size).centre(slot);
        Some([x / size[0] * 2.0 - 1.0, y / size[1] * 2.0 - 1.0])
    }

    #[test]
    fn the_control_opens_and_closes_it_and_hides_a_b_and_plus_while_open() {
        let mut c = Control::new();
        let all = button::A | button::B | button::PLUS | button::Z;
        assert_eq!(c.step(all, None, false, offer_all()).0, all, "shut, the game gets everything");
        let mut c = Control::new();
        assert_eq!(c.step(0, None, true, offer_all()), (0, None));
        assert!(c.open);
        assert_eq!(c.step(button::A | button::Z, None, false, offer_all()).0, button::Z);
        assert!(c.open);
        assert_eq!(c.step(0, None, true, offer_all()).0, 0);
        assert!(!c.open);
        // Nothing on offer: it cannot be opened.
        c.step(0, None, true, None);
        assert!(!c.open);
    }

    #[test]
    fn plus_closes_it_and_goes_on_and_b_closes_it_and_stays_hidden_until_let_go() {
        let mut c = Control::new();
        c.step(0, None, true, offer_all());
        assert_eq!(c.step(button::PLUS, None, false, offer_all()).0, button::PLUS);
        assert!(!c.open);
        let mut c = Control::new();
        c.step(0, None, true, offer_all());
        assert_eq!(c.step(button::B, None, false, offer_all()).0, 0);
        assert!(!c.open);
        assert_eq!(c.step(button::B, None, false, offer_all()).0, 0, "still held");
        assert_eq!(c.step(0, None, false, offer_all()).0, 0);
        assert_eq!(c.step(button::B, None, false, offer_all()).0, button::B, "pressed again");
    }

    #[test]
    fn a_presses_the_button_the_pointer_is_on_and_shuts_the_bar() {
        let mut c = Control::new();
        c.step(0, None, true, offer_all());
        // Pressed with the pointer off every button, or off the screen: nothing.
        assert_eq!(c.step(button::A, Some([0.0, -0.5]), false, offer_all()), (0, None));
        assert!(c.open);
        c.step(0, None, false, offer_all());
        assert_eq!(c.step(button::A, None, false, offer_all()), (0, None));
        c.step(0, None, false, offer_all());
        let (game, pick) = c.step(button::A, pointing_at(5), false, offer_all());
        assert_eq!(pick, Some(2));
        assert!(!c.open);
        assert_eq!(game, 0);
        assert_eq!(c.step(button::A, pointing_at(5), false, offer_all()).0, 0, "the click does not go on as a jump");
        assert_eq!(c.step(0, None, false, offer_all()).0, 0);
        // A power-up that is not on offer is not picked.
        let mut c = Control::new();
        c.step(0, None, true, Some((1, 0)));
        assert_eq!(c.step(button::A, pointing_at(5), false, Some((1, 0))).1, None);
    }

    /// The bar with this name on its tab, and what it covers.
    fn drawn(name: &str) -> (Page, Rect) {
        let view = View { pointer: None, modes: 0b11, now: 1 };
        let page = PowerUpBar::new().lay_out(&view, name, [1280.0, 720.0]).0.unwrap();
        let mut bounds = Rect::NOTHING;
        for primitive in page.primitives.iter() {
            if let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive {
                bounds = bounds.union(mesh.calc_bounds());
            }
        }
        (page, bounds)
    }

    #[test]
    fn without_a_name_the_bar_has_no_tab() {
        let (page, bounds) = drawn("");
        let bar_top = page.size[1] * (1.0 - 0.17);
        assert!(bounds.min.y > bar_top - 3.0, "{bounds:?}");
    }

    #[test]
    fn the_bar_is_drawn_on_the_bottom_of_the_picture() {
        let (page, bounds) = drawn("G");
        assert!((page.size[0] / page.size[1] - 16.0 / 9.0).abs() < 1e-3);
        let bar_top = page.size[1] * (1.0 - 0.17);
        assert!(bounds.min.y < bar_top && bounds.min.y > bar_top - page.size[1] * 0.1, "the tab rises a little over the bar: {bounds:?}");
        assert!(bounds.max.y <= page.size[1] + 1.0 && bounds.min.x >= -1.0 && bounds.max.x <= page.size[0] + 1.0, "{bounds:?}");
    }
}
