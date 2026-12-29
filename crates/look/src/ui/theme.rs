//! The launcher's look. Every glyph and picture on screen comes from the player's game files:
//! the text is the game's font, the button pictures its picture font, the backdrop the skies of
//! its world maps with its title-screen stars over them, the logo its title layout, the boxes
//! its system window, galaxy name plate, talk balloon and select button (each built from its
//! corner picture as the game's layouts build it), the rules its dotted line, the marks its own
//! tick, cross, arrows and stars, flat fills its own filler texture, and the pointer its
//! pointing hand. The launcher draws no shape of its own; a [`Theme`] cannot be made without
//! the game's font and button piece.

use crate::assets::{BackdropLayer, LayerKind, Logo, SoundSet, ThemeAssets};
use crate::formats::Image;
use crate::formats::brfnt::BitmapFont;
use crate::jukebox::Track;
use crate::prompts::{Art, Symbol};
use egui::epaint::Vertex;
use sb4_settings::Prompts;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use egui::{
    self, Align2, Color32, ColorImage, Id, LayerId, Mesh, Order, Painter, Pos2, Rect, Shape,
    TextureHandle, TextureId, TextureOptions, TextureWrapMode, Vec2, pos2, vec2,
};

/// Which lettering to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    /// Running text and controls.
    Body,
    /// Headings and the title.
    Title,
}

/// A game font with its glyph sheets uploaded as textures.
pub struct GameFont {
    font: BitmapFont,
    textures: Vec<TextureHandle>,
    /// Each sheet's copies from the HD texture pack (see [`Picture::texture_for`]).
    sharper: Vec<Sharper>,
}

/// A game picture uploaded as a texture.
pub struct Picture {
    pub texture: TextureHandle,
    pub size: Vec2,
    sharper: Sharper,
}

/// Copies of a texture from the HD texture pack: how many times as sharp each is on a side,
/// and the copy, least sharp first.
type Sharper = Vec<(f32, TextureHandle)>;

/// How far a copy may be shrunk on screen. Without mipmaps (egui's renderer has none), a
/// texture shrunk much further starts to shimmer, so a less sharp copy is drawn instead.
const MOST_SHRINK: f32 = 1.5;

/// Whether the HD texture pack's copies are drawn: the Graphics page's HD textures switch,
/// which the launcher follows as it is flipped.
static SHOW_HD: AtomicBool = AtomicBool::new(true);

/// Draws the HD texture pack's copies, or the game's own pictures.
pub fn show_hd(on: bool) {
    SHOW_HD.store(on, Ordering::Relaxed);
}

/// The texture to draw: of `base` and its `sharper` copies, the sharpest one that is not
/// shrunk by more than [`MOST_SHRINK`] when one of `base`'s texels covers `pixels` pixels across
/// (a copy no larger than `base` always suits).
fn sharpest_for(base: &TextureHandle, sharper: &Sharper, pixels: f32) -> TextureId {
    if !SHOW_HD.load(Ordering::Relaxed) {
        return base.id();
    }
    sharper
        .iter()
        .rev()
        .find(|(times, _)| *times <= (MOST_SHRINK * pixels).max(1.0))
        .map_or(base.id(), |(_, copy)| copy.id())
}

impl Picture {
    /// The texture to draw the picture with when it is drawn `width` points wide (with `uv`
    /// spanning `uv_width` of it): its HD copy, when that suits the size.
    fn texture_for(&self, painter: &Painter, width: f32, uv_width: f32) -> TextureId {
        let texels = (uv_width.abs() * self.size.x).max(1e-3);
        let pixels = width.abs() * painter.ctx().pixels_per_point() / texels;
        sharpest_for(&self.texture, &self.sharper, pixels)
    }
}

/// Uploads the HD texture pack's copy of a texture `base_width` wide (four times as sharp,
/// or as large as the texture for one already enlarged), and a copy at half that size too.
fn upload_sharper(
    ctx: &egui::Context,
    name: &str,
    base_width: u32,
    (width, height, rgba): (u32, u32, &[u8]),
    repeat: bool,
) -> Sharper {
    let times = width as f32 / base_width.max(1) as f32;
    let mut copies = vec![(times, upload(ctx, &format!("{name} (HD)"), width, height, rgba, repeat))];
    if times >= 4.0 {
        let (hw, hh, half) = crate::formats::hd::half(width, height, rgba);
        copies.insert(0, (times / 2.0, upload(ctx, &format!("{name} (HD half)"), hw, hh, &half, repeat)));
    }
    copies
}

/// The game's small pictures the interface uses by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pic {
    /// The file-select arrow, pointing left.
    Arrow,
    Check,
    Cross,
    PowerStar,
    /// Mario's portrait.
    Portrait,
    /// The player's ship, the launcher's mark.
    Ship,
    /// The yellow Luma that follows the menu cursor.
    Luma,
    /// The red Luma of the title logo.
    TitleLuma,
    Minus,
    Square,
    /// The pointer's sparkle.
    Sparkle,
}

/// How a line of text is coloured: a vertical gradient, with an optional dark edge and shadow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub top: Color32,
    pub bottom: Color32,
    /// Drawn around every glyph, `outline_width` points wide. Transparent for none.
    pub outline: Color32,
    pub outline_width: f32,
    /// Drawn below and to the right, a tenth of the text size away. Transparent for none.
    pub shadow: Color32,
}

impl Ink {
    pub fn plain(color: Color32) -> Ink {
        Ink {
            top: color,
            bottom: color,
            outline: Color32::TRANSPARENT,
            outline_width: 0.0,
            shadow: Color32::TRANSPARENT,
        }
    }

    pub fn gradient(top: Color32, bottom: Color32) -> Ink {
        Ink {
            top,
            bottom,
            ..Ink::plain(top)
        }
    }

    pub fn outlined(mut self, color: Color32, width: f32) -> Ink {
        self.outline = color;
        self.outline_width = width;
        self
    }

    pub fn shadowed(mut self, color: Color32) -> Ink {
        self.shadow = color;
        self
    }
}

/// Which of the game's boxes to build. Each is built the way the game's own layouts build it:
/// one corner picture mirrored into the four corners and stretched along the edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxKind {
    /// The system window (`SysInfoWindow`): a thick rounded ring round its inside, over the
    /// same shape as a soft shadow.
    Window,
    /// The galaxy name plate (`GalaxyNamePlate`): a soft-cornered plate, with its outline
    /// piece for a shadow and, lit, for an edge.
    Plate,
    /// The talk balloon (`TalkBalloonStretch`), with its outline piece round it.
    Balloon,
    /// The select button: an inside with a rim, over a shadow, with the game's shine laid on
    /// it while it is pointed at.
    Button,
}

/// How a box is coloured, the way the game's layouts colour theirs: the corner picture's dark
/// texels take `rim` and its light ones `top` fading to `bottom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxStyle {
    pub kind: BoxKind,
    pub rim: Color32,
    pub top: Color32,
    pub bottom: Color32,
    /// The box's outline piece laid over it (plates and balloons have one); transparent for
    /// none.
    pub edge: Color32,
    /// The whole shape laid over it, as the game's buttons light up; transparent for none.
    pub shine: Color32,
    /// The shadow under it and how far it is moved.
    pub shadow: Color32,
    pub shadow_offset: Vec2,
    /// Size of the rounded corners, in points.
    pub corner: f32,
}

/// Which sides of a box show the game piece's edge: left, right, top, bottom. A side without
/// its edge runs flat to the box's bounds, so boxes laid side by side meet with no seam.
pub const ALL_SIDES: [bool; 4] = [true; 4];

/// How a box fades across: full strength up to `from` (a fraction of its width), then down
/// to `to` at its right end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    pub from: f32,
    pub to: f32,
}

impl Fade {
    pub const NONE: Fade = Fade { from: 1.0, to: 1.0 };
}

/// One of the game's box corners, split the way the game colours it.
struct Slices {
    /// Its light texels (the inside), as a white mask.
    ink: Picture,
    /// Its dark texels (a rim), as a white mask, when it has any.
    rim: Option<Picture>,
    /// The whole shape, for shadows and shine.
    whole: Picture,
    /// The outline piece that goes with it, if the game has one.
    outline: Option<Picture>,
}

/// Splits a corner picture into its light and dark texels and its whole shape, each a white
/// mask. A picture whose texels are all light (the game's intensity textures) has no rim.
fn split_piece(piece: &Image) -> (Image, Option<Image>, Image) {
    let (mut ink, mut rim, mut whole, has_rim) = split_texels(piece);
    // The HD copy splits the same way; whether there is a rim is the original's call.
    if let Some(hd) = &piece.hd {
        let (hd_ink, hd_rim, hd_whole, _) = split_texels(hd);
        ink.hd = Some(Box::new(hd_ink));
        rim.hd = Some(Box::new(hd_rim));
        whole.hd = Some(Box::new(hd_whole));
    }
    (ink, has_rim.then_some(rim), whole)
}

/// One picture's light, dark and whole masks, and whether it has dark texels to speak of.
fn split_texels(piece: &Image) -> (Image, Image, Image, bool) {
    let mask = |suffix: &str| {
        let mut image = piece.clone();
        image.name = format!("{}#{suffix}", piece.name);
        image.hd = None;
        image
    };
    let (mut ink, mut rim, mut whole) = (mask("ink"), mask("rim"), mask("whole"));
    let mut has_rim = false;
    for (i, px) in piece.rgba.chunks_exact(4).enumerate() {
        let level = px[0].max(px[1]).max(px[2]) as u32;
        let alpha = px[3] as u32;
        let at = i * 4;
        let light = (alpha * level / 255) as u8;
        let dark = (alpha * (255 - level) / 255) as u8;
        has_rim |= dark > 24;
        for (image, a) in [(&mut ink, light), (&mut rim, dark), (&mut whole, alpha as u8)] {
            image.rgba[at..at + 3].copy_from_slice(&[255, 255, 255]);
            image.rgba[at + 3] = a;
        }
    }
    (ink, rim, whole, has_rim)
}

fn upload_slices(ctx: &egui::Context, piece: &Image, outline: Option<&Image>) -> Slices {
    let (ink, rim, whole) = split_piece(piece);
    Slices {
        ink: upload_picture(ctx, &ink, false),
        rim: rim.map(|r| upload_picture(ctx, &r, false)),
        whole: upload_picture(ctx, &whole, false),
        outline: outline.map(|o| upload_picture(ctx, &split_piece(o).2, false)),
    }
}

/// One picture of the logo, positioned relative to the centre of the logo's solid pieces.
struct LogoPart {
    picture: Picture,
    centre: Vec2,
    size: Vec2,
    tint: [u8; 3],
    alpha: f32,
    glow: bool,
}

struct LogoLook {
    parts: Vec<LogoPart>,
    /// Size of the box around the solid pieces, in layout units.
    size: Vec2,
}

struct Layer {
    picture: Picture,
    kind: LayerKind,
    tint: [u8; 3],
    opacity: f32,
    drift: f32,
}

pub struct Theme {
    body: GameFont,
    title: Option<GameFont>,
    icons: Option<GameFont>,
    logo: Option<LogoLook>,
    backdrop: Vec<Layer>,
    worlds: Vec<Picture>,
    button: Picture,
    /// The game's boxes, from their corner pictures (the button's stands in for any missing).
    window_box: Slices,
    plate_box: Slices,
    balloon_box: Slices,
    button_box: Slices,
    /// The dot the game repeats for its dotted rules, and its up arrow for lists that scroll.
    dot: Option<Picture>,
    up_down: Option<Picture>,
    filler: Option<Picture>,
    back_arrow: Option<Picture>,
    pointer: Option<Picture>,
    pointer_shadow: Option<Picture>,
    pointer_grip: Option<Picture>,
    pointer_grip_shadow: Option<Picture>,
    arrow: Option<Picture>,
    check: Option<Picture>,
    cross: Option<Picture>,
    power_star: Option<Picture>,
    portrait: Option<Picture>,
    ship: Option<Picture>,
    luma: Option<Picture>,
    title_luma: Option<Picture>,
    minus: Option<Picture>,
    square: Option<Picture>,
    sparkle: Option<Picture>,
    /// The art the button prompts are built from (see [`crate::prompts`]): at the game's own
    /// size, and from the HD texture pack's copies when it has them.
    prompt_art: [Option<Art>; 2],
    /// The prompt pictures uploaded so far, by what they show and whether from the HD art.
    prompt_pictures: RefCell<HashMap<(Symbol, bool), TextureHandle>>,
    /// The buttons the hints show now.
    prompts: Cell<Prompts>,
    /// The characters drawn on a closed and an open list, chosen from what the font has.
    pub arrow_down: char,
    pub arrow_up: char,
    /// The music-note character, if the font has one.
    pub note: Option<char>,
    pub sounds: SoundSet,
    pub tracks: Vec<Track>,
    pub game_title: Option<String>,
    /// What the loader found, for the game-files page.
    pub notes: Vec<String>,
    /// While on, text that did not get its room and every line drawn are noted (see
    /// [`Theme::watch_text`]).
    watching: Cell<bool>,
    cuts: RefCell<Vec<Cut>>,
    drawn: RefCell<Vec<Drawn>>,
    /// The language the words are drawn in (see [`crate::words`]).
    words: crate::words::Words,
    /// Texts broken into lines, by their lettering, size and room (the two as their bits): a
    /// page's notes are drawn every frame, and breaking them measures each line word by word.
    wrapped: RefCell<Wrapped>,
}

type Wrapped = HashMap<(Face, u32, u32), HashMap<String, Vec<String>>>;

/// How many texts broken into lines are kept: more than any page has. (Those whose words change,
/// a download's progress, are not kept for ever.)
const KEPT_WRAPPED: usize = 1024;

/// How a piece of text failed to get the room it needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutKind {
    /// Shortened with "..." in the middle.
    Elided,
    /// Shortened with "..." where its length cannot be known ahead (a path, a device's name).
    /// Allowed: the tests list these but do not fail on them.
    ElidedUnknown,
    /// Drawn smaller than its size so that it fits.
    Shrunk,
    /// Runs past the room it was given.
    Overflows,
}

/// A piece of text that did not get the room it needed, noted while [`Theme::watch_text`] is on.
#[derive(Clone, Debug)]
pub struct Cut {
    pub kind: CutKind,
    pub text: String,
    /// The width it needed and the width it had, in points.
    pub needed: f32,
    pub room: f32,
    /// The line of code that drew it.
    pub site: &'static std::panic::Location<'static>,
}

/// A line of text drawn while [`Theme::watch_text`] is on: its area, and the layer and clip it
/// was drawn with.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub text: String,
    pub rect: Rect,
    pub layer: LayerId,
    pub clip: Rect,
    pub site: &'static std::panic::Location<'static>,
}

/// Lines in `drawn` that cover each other on the same layer, as pairs of indices: one is drawn
/// over the other, so neither shows in full.
pub fn overlapping(drawn: &[Drawn]) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for (i, a) in drawn.iter().enumerate() {
        for (j, b) in drawn.iter().enumerate().skip(i + 1) {
            if a.layer != b.layer || a.text.trim().is_empty() || b.text.trim().is_empty() {
                continue;
            }
            // Only what is seen: a line scrolled out of its area covers nothing.
            let (a_seen, b_seen) = (a.rect.intersect(a.clip), b.rect.intersect(b.clip));
            let both = a_seen.intersect(b_seen);
            let lower = a.rect.height().min(b.rect.height());
            if both.width() > 1.0 && both.height() > lower * 0.25 {
                pairs.push((i, j));
            }
        }
    }
    pairs
}

/// How strongly the logo's glows are drawn. At rest the layout holds them at full strength,
/// ready for the game's animations to fade; a still picture needs them gentler, and the big
/// blooms that reach past the logo gentler still.
const GLOW_STRENGTH: f32 = 0.42;
const BLOOM_STRENGTH: f32 = 0.13;

/// A texture's pixels, size and wrapping, as uploads are shared by.
type UploadKey = (u64, u32, u32, bool);

thread_local! {
    /// While a look is being built (see [`SharedUploads`]): what it has uploaded so far.
    static SHARED: RefCell<Option<HashMap<UploadKey, TextureHandle>>> = const { RefCell::new(None) };
}

/// While it lives, a picture or font sheet uploaded again with the same pixels, size and
/// wrapping gets the texture already uploaded. A look uses some pictures twice (a font for two
/// faces, a sky in two layers), and with their HD copies each costs tens of megabytes.
struct SharedUploads;

impl SharedUploads {
    fn begin() -> SharedUploads {
        SHARED.with(|s| *s.borrow_mut() = Some(HashMap::new()));
        SharedUploads
    }
}

impl Drop for SharedUploads {
    fn drop(&mut self) {
        SHARED.with(|s| *s.borrow_mut() = None);
    }
}

fn upload(
    ctx: &egui::Context,
    name: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
    repeat: bool,
) -> TextureHandle {
    let key = (xxhash_rust::xxh3::xxh3_64(rgba), width, height, repeat);
    if let Some(shared) = SHARED.with(|s| s.borrow().as_ref().and_then(|m| m.get(&key).cloned())) {
        return shared;
    }
    let handle = upload_new(ctx, name, width, height, rgba, repeat);
    SHARED.with(|s| {
        if let Some(m) = s.borrow_mut().as_mut() {
            m.insert(key, handle.clone());
        }
    });
    handle
}

fn upload_new(
    ctx: &egui::Context,
    name: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
    repeat: bool,
) -> TextureHandle {
    let image = ColorImage::from_rgba_unmultiplied([width as usize, height as usize], rgba);
    let options = TextureOptions {
        wrap_mode: if repeat {
            TextureWrapMode::Repeat
        } else {
            TextureWrapMode::ClampToEdge
        },
        ..TextureOptions::LINEAR
    };
    ctx.load_texture(name, image, options)
}

fn upload_font(ctx: &egui::Context, mut font: BitmapFont) -> GameFont {
    let textures = font
        .sheets
        .iter()
        .enumerate()
        .map(|(i, sheet)| {
            let name = format!("font:{}:{i}", font.name);
            upload(ctx, &name, sheet.width, sheet.height, &sheet.rgba, false)
        })
        .collect();
    // Glyphs are placed by their cells on the original sheet; the HD copies cover the same
    // area, so they only sharpen them.
    let sharper = font
        .sheets
        .iter()
        .enumerate()
        .map(|(i, sheet)| match &sheet.hd {
            Some((w, h, rgba)) => {
                upload_sharper(ctx, &format!("font:{}:{i}", font.name), sheet.width, (*w, *h, rgba), false)
            }
            None => Vec::new(),
        })
        .collect();
    // The pixels live on the GPU now; keep only the sheet sizes.
    for sheet in &mut font.sheets {
        sheet.rgba = Vec::new();
        sheet.hd = None;
    }
    GameFont { font, textures, sharper }
}

/// Uploads a picture (its HD copy, when it has one), keeping its own size for layout.
fn upload_picture(ctx: &egui::Context, image: &Image, repeat: bool) -> Picture {
    let sharper = match &image.hd {
        Some(hd) => upload_sharper(ctx, &image.name, image.width, (hd.width, hd.height, &hd.rgba), repeat),
        None => Vec::new(),
    };
    Picture {
        texture: upload(
            ctx,
            &image.name,
            image.width,
            image.height,
            &image.rgba,
            repeat,
        ),
        size: vec2(image.width as f32, image.height as f32),
        sharper,
    }
}

/// A vertex colour that tints a texture `rgb` at `opacity`; `additive` makes it add light
/// instead of covering what is behind.
fn tint(rgb: [u8; 3], opacity: f32, additive: bool) -> Color32 {
    let o = opacity.clamp(0.0, 1.0);
    let f = |c: u8| (c as f32 * o).round() as u8;
    Color32::from_rgba_premultiplied(
        f(rgb[0]),
        f(rgb[1]),
        f(rgb[2]),
        if additive {
            0
        } else {
            (255.0 * o).round() as u8
        },
    )
}

/// The same colour, adding light instead of covering.
pub fn additive(c: Color32) -> Color32 {
    Color32::from_rgba_premultiplied(c.r(), c.g(), c.b(), 0)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    super::mix(a, b, t)
}

fn textured(painter: &Painter, picture: &Picture, rect: Rect, uv: Rect, color: Color32) {
    let mut mesh = Mesh::with_texture(picture.texture_for(painter, rect.width(), uv.width()));
    mesh.add_rect_with_uv(rect, uv, color);
    painter.add(Shape::mesh(mesh));
}

/// Adds a quad whose top and bottom edges have their own colours.
fn quad_v(mesh: &mut Mesh, rect: Rect, uv: Rect, top: Color32, bottom: Color32) {
    quad4(mesh, rect, uv, [top, top, bottom, bottom]);
}

/// Adds a quad with a colour at each corner: top left, top right, bottom left, bottom right.
fn quad4(mesh: &mut Mesh, rect: Rect, uv: Rect, colors: [Color32; 4]) {
    let base = mesh.vertices.len() as u32;
    let corners = [
        (rect.left_top(), uv.left_top()),
        (rect.right_top(), uv.right_top()),
        (rect.left_bottom(), uv.left_bottom()),
        (rect.right_bottom(), uv.right_bottom()),
    ];
    for ((pos, uv), color) in corners.into_iter().zip(colors) {
        mesh.vertices.push(Vertex { pos, uv, color });
    }
    mesh.indices
        .extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
}

const FULL_UV: Rect = Rect {
    min: pos2(0.0, 0.0),
    max: pos2(1.0, 1.0),
};

const FLIPPED_UV: Rect = Rect {
    min: pos2(1.0, 0.0),
    max: pos2(0.0, 1.0),
};

/// The first of `wanted` the font can draw; the last one if it has none of them.
fn first_glyph(font: &BitmapFont, wanted: &[char]) -> char {
    wanted
        .iter()
        .copied()
        .find(|c| font.glyphs.contains_key(c))
        .unwrap_or(*wanted.last().unwrap_or(&'v'))
}

// ---------------------------------------------------------------------------------------------
// World skies
// ---------------------------------------------------------------------------------------------

/// Catmull-Rom weight for a sample `x` texels away.
fn cubic(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        1.5 * x * x * x - 2.5 * x * x + 1.0
    } else if x < 2.0 {
        -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0
    } else {
        0.0
    }
}

/// Enlarges a small sky picture `factor` times with a smooth (bicubic) filter, so it can be
/// stretched over a whole window without blocks, and deepens its colours a little: the world
/// map skies are made pale to sit behind the game's map.
pub fn grade_sky(image: &Image, factor: u32) -> Image {
    let mut graded = grade_texels(image, factor);
    // The HD copy, graded the same way to the same size: it is already part of the way there,
    // so it needs less enlarging and no guessing.
    if let Some(hd) = image.hd.as_deref().filter(|_| factor % sb4_hd::SCALE == 0) {
        graded.hd = Some(Box::new(grade_texels(hd, factor / sb4_hd::SCALE)));
    }
    graded
}

fn grade_texels(image: &Image, factor: u32) -> Image {
    let (w, h) = (image.width as usize, image.height as usize);
    let (ow, oh) = (w * factor as usize, h * factor as usize);
    // Each output column's and row's four source texels (clamped to the picture) and their
    // weights, worked out once for all the rows and columns that share them.
    let taps = |o: usize, size: usize| -> ([usize; 4], [f32; 4]) {
        let s = (o as f32 + 0.5) / factor as f32 - 0.5;
        let s0 = s.floor();
        let weights: [f32; 4] = std::array::from_fn(|k| cubic(s - (s0 + k as f32 - 1.0)));
        let at = std::array::from_fn(|k| (s0 as isize + k as isize - 1).clamp(0, size as isize - 1) as usize);
        (at, weights)
    };
    let columns: Vec<([usize; 4], [f32; 4])> = (0..ow).map(|ox| taps(ox, w)).collect();
    let grade_row = |oy: usize, out_row: &mut [u8]| {
        let (ys, wy) = taps(oy, h);
        for (ox, out) in out_row.chunks_exact_mut(4).enumerate() {
            let (xs, wx) = &columns[ox];
            let mut c = [0f32; 3];
            for (y, wyk) in ys.iter().zip(&wy) {
                let row = &image.rgba[y * w * 4..];
                for (x, wxk) in xs.iter().zip(wx) {
                    let weight = wyk * wxk;
                    for (ch, value) in c.iter_mut().enumerate() {
                        *value += row[x * 4 + ch] as f32 * weight;
                    }
                }
            }
            // Richer colour: more saturation and contrast around the middle grey.
            let grey = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            for ch in 0..3 {
                let saturated = grey + (c[ch] - grey) * 1.35;
                let contrasted = (saturated - 128.0) * 1.12 + 128.0 - 10.0;
                out[ch] = contrasted.round().clamp(0.0, 255.0) as u8;
            }
            out[3] = 255;
        }
    };
    let mut rgba = vec![0u8; ow * oh * 4];
    // Bands of rows on the processor's cores: each texel is worked out alone, so the picture
    // is the same however it is shared out.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 8);
    let band = oh.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        if ow == 0 {
            return;
        }
        for (n, rows) in rgba.chunks_mut(band * ow * 4).enumerate() {
            let grade_row = &grade_row;
            scope.spawn(move || {
                for (i, out_row) in rows.chunks_exact_mut(ow * 4).enumerate() {
                    grade_row(n * band + i, out_row);
                }
            });
        }
    });
    Image {
        name: format!("{} (smoothed)", image.name),
        width: ow as u32,
        height: oh as u32,
        rgba,
        format: image.format,
        hd: None,
    }
}

/// A little random-looking number in 0..1 for `n`, the same every time.
fn hash(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

/// Colours of the game's star bits, for the drifting sparkles.
const STAR_BIT_COLORS: [[u8; 3]; 6] = [
    [255, 226, 90],
    [120, 200, 255],
    [200, 140, 255],
    [255, 140, 190],
    [140, 240, 160],
    [255, 255, 255],
];

impl Theme {
    /// Builds the look from decoded game assets. `None` when the game files did not give the
    /// font and button piece the launcher needs to draw anything at all.
    pub fn from_assets(ctx: &egui::Context, assets: ThemeAssets) -> Option<Theme> {
        if !assets.usable() {
            return None;
        }
        let _shared = SharedUploads::begin();
        let max_side = ctx.input(|i| i.max_texture_side) as u32;
        let fits = |image: &Image| image.width <= max_side && image.height <= max_side;
        let picture = |image: &Option<Image>| -> Option<Picture> {
            image
                .as_ref()
                .filter(|i| fits(i))
                .map(|i| upload_picture(ctx, i, false))
        };
        let body_font = assets.body_font?;
        let arrow_down = first_glyph(&body_font, &['▼', '▽', '↓', 'v']);
        let arrow_up = first_glyph(&body_font, &['▲', '△', '↑', '^']);
        let note = ['♪', '♫'].into_iter().find(|c| body_font.glyphs.contains_key(c));
        let kit = &assets.kit;
        let button_piece = kit.button.as_ref().filter(|i| fits(i))?;
        let slices = |piece: &Option<Image>, outline: &Option<Image>| {
            let piece = piece.as_ref().filter(|i| fits(i)).unwrap_or(button_piece);
            upload_slices(ctx, piece, outline.as_ref().filter(|i| fits(i)))
        };
        let window_box = slices(&kit.panel, &None);
        let plate_box = slices(&kit.plate, &kit.plate_outline);
        let balloon_box = slices(
            if kit.balloon.is_some() {
                &kit.balloon
            } else {
                &kit.plate
            },
            &kit.balloon_outline,
        );
        let button_box = slices(&kit.button, &None);
        let prompt_art = match &assets.icon_font {
            Some(pictures) => [Art::new(pictures, &body_font, false), Art::new(pictures, &body_font, true).filter(|art| art.scale() > 1)],
            None => [None, None],
        };
        Some(Theme {
            body: upload_font(ctx, body_font),
            title: assets.title_font.map(|f| upload_font(ctx, f)),
            icons: assets.icon_font.map(|f| upload_font(ctx, f)),
            logo: assets
                .logo
                .as_ref()
                .map(|logo| Self::upload_logo(ctx, logo, max_side)),
            backdrop: assets
                .backdrop
                .iter()
                .filter(|l| fits(&l.image))
                .map(|l: &BackdropLayer| Layer {
                    picture: upload_picture(ctx, &l.image, true),
                    kind: l.kind,
                    tint: l.tint,
                    opacity: l.opacity,
                    drift: l.drift,
                })
                .collect(),
            worlds: assets
                .worlds
                .iter()
                .map(|w| grade_sky(w, 4))
                .filter(|w| fits(w))
                .map(|w| upload_picture(ctx, &w, false))
                .collect(),
            button: picture(&kit.button)?,
            window_box,
            plate_box,
            balloon_box,
            button_box,
            dot: kit
                .dot
                .as_ref()
                .filter(|i| fits(i))
                .map(|i| upload_picture(ctx, i, true)),
            up_down: picture(&kit.up_down),
            filler: picture(&kit.filler),
            back_arrow: picture(&kit.back_arrow),
            pointer: picture(&kit.pointer),
            pointer_shadow: picture(&kit.pointer_shadow),
            pointer_grip: picture(&kit.pointer_grip),
            pointer_grip_shadow: picture(&kit.pointer_grip_shadow),
            arrow: picture(&kit.arrow),
            check: picture(&kit.check),
            cross: picture(&kit.cross),
            power_star: picture(&kit.power_star),
            portrait: picture(&kit.portrait),
            ship: picture(&kit.ship),
            luma: picture(&kit.luma),
            title_luma: picture(&kit.title_luma),
            minus: picture(&kit.minus),
            square: picture(&kit.square),
            sparkle: picture(&kit.star),
            prompt_art,
            prompt_pictures: RefCell::new(HashMap::new()),
            prompts: Cell::new(Prompts::KeyboardMouse),
            arrow_down,
            arrow_up,
            note,
            sounds: assets.sounds,
            tracks: assets.tracks,
            game_title: assets.game_title,
            notes: assets.notes,
            watching: Cell::new(false),
            cuts: RefCell::new(Vec::new()),
            drawn: RefCell::new(Vec::new()),
            words: Default::default(),
            wrapped: Default::default(),
        })
    }

    fn upload_logo(ctx: &egui::Context, logo: &Logo, max_side: u32) -> LogoLook {
        let [left, top, right, bottom] = logo.bounds;
        let centre = vec2((left + right) * 0.5, (top + bottom) * 0.5);
        LogoLook {
            size: vec2((right - left).max(1.0), (bottom - top).max(1.0)),
            parts: logo
                .pieces
                .iter()
                .filter(|p| p.image.width <= max_side && p.image.height <= max_side)
                .map(|p| LogoPart {
                    picture: upload_picture(ctx, &p.image, false),
                    centre: vec2(p.x, p.y) - centre,
                    size: vec2(p.width, p.height),
                    tint: p.tint,
                    alpha: p.alpha,
                    glow: p.glow,
                })
                .collect(),
        }
    }

    pub fn has_logo(&self) -> bool {
        self.logo.is_some()
    }

    pub fn has_backdrop(&self) -> bool {
        !self.backdrop.is_empty() || !self.worlds.is_empty()
    }

    /// How many world skies there are to show.
    pub fn world_count(&self) -> usize {
        self.worlds.len()
    }

    /// Width over height of the logo's solid pieces, if there is a logo.
    pub fn logo_aspect(&self) -> Option<f32> {
        self.logo.as_ref().map(|l| l.size.x / l.size.y)
    }

    // -----------------------------------------------------------------------------------------
    // Text
    // -----------------------------------------------------------------------------------------

    /// The game font for `face` that can draw all of `text`.
    fn font_for(&self, face: Face, text: &str) -> &GameFont {
        match (face, &self.title) {
            (Face::Title, Some(title)) if title.font.covers(text) => title,
            _ => &self.body,
        }
    }

    /// Whether the menus' font has every letter of `text`.
    pub fn covers(&self, text: &str) -> bool {
        self.body.font.covers(text)
    }

    /// Draws what players wrote, with none of it put in the look's language.
    pub fn as_written<T>(&self, draw: impl FnOnce() -> T) -> T {
        self.words.as_written(draw)
    }

    /// The words in the language the look is drawn in.
    pub fn words(&self) -> &crate::words::Words {
        &self.words
    }

    /// The language the look's own words are drawn in from now on: the launcher's follows the
    /// setting as it changes, the game's menu the language the game started in.
    pub fn set_language(&self, language: sb4_settings::Language) {
        if self.words.language() != language {
            self.wrapped.borrow_mut().clear();
        }
        self.words.set(language);
    }

    /// `text` in the look's language, as it is drawn (see [`crate::words`]).
    pub fn say<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
        self.words.say(text)
    }

    /// Width of `text` at `size` (the height of one line, in points), in the look's language.
    pub fn measure(&self, face: Face, text: &str, size: f32) -> f32 {
        self.measure_said(face, &self.say(text), size)
    }

    /// Width of `text`, said already.
    fn measure_said(&self, face: Face, text: &str, size: f32) -> f32 {
        let font = self.font_for(face, text);
        font.font.measure(text) as f32 * size / font.font.cell_height.max(1) as f32
    }

    /// Adds the glyph quads of one line of text to `meshes` (one per glyph sheet).
    fn glyphs(
        font: &GameFont,
        meshes: &mut [Mesh],
        rect: Rect,
        text: &str,
        size: f32,
        colors: (Color32, Color32),
    ) {
        let scale = size / font.font.cell_height.max(1) as f32;
        let mut pen = rect.left();
        for ch in text.chars() {
            let Some(glyph) = font.font.glyph(ch) else {
                continue;
            };
            let sheet = glyph.sheet as usize;
            if glyph.width > 0 && sheet < meshes.len() {
                let (sw, sh) = (
                    font.font.sheets[sheet].width as f32,
                    font.font.sheets[sheet].height as f32,
                );
                let quad = Rect::from_min_size(
                    pos2(pen + glyph.left as f32 * scale, rect.top()),
                    vec2(glyph.width as f32 * scale, size),
                );
                let uv = Rect::from_min_max(
                    pos2(glyph.x as f32 / sw, glyph.y as f32 / sh),
                    pos2(
                        (glyph.x + glyph.width) as f32 / sw,
                        (glyph.y + font.font.cell_height) as f32 / sh,
                    ),
                );
                quad_v(&mut meshes[sheet], quad, uv, colors.0, colors.1);
            }
            pen += glyph.advance as f32 * scale;
        }
    }

    /// Starts (or stops) noting text that does not get the room it needs and every line drawn,
    /// for the tests that check every page shows its text in full. Clears what was noted.
    pub fn watch_text(&self, on: bool) {
        self.watching.set(on);
        self.cuts.borrow_mut().clear();
        self.drawn.borrow_mut().clear();
    }

    /// What was noted since the last call (see [`Theme::watch_text`]).
    pub fn take_watched(&self) -> (Vec<Cut>, Vec<Drawn>) {
        (std::mem::take(&mut *self.cuts.borrow_mut()), std::mem::take(&mut *self.drawn.borrow_mut()))
    }

    /// Notes `text`, which needed `needed` points across and had `room`, while watching.
    #[track_caller]
    pub fn note_cut(&self, kind: CutKind, text: &str, needed: f32, room: f32) {
        if self.watching.get() && needed > room + 0.5 {
            self.cuts.borrow_mut().push(Cut {
                kind,
                text: text.to_string(),
                needed,
                room,
                site: std::panic::Location::caller(),
            });
        }
    }

    /// Notes `text`, drawn over `drawn`, if it runs past the sides of `room`, while watching.
    #[track_caller]
    pub fn check_room(&self, text: &str, drawn: Rect, room: Rect) {
        // How wide the room would have to be to hold it.
        let past = (room.left() - drawn.left()).max(0.0) + (drawn.right() - room.right()).max(0.0);
        self.note_cut(CutKind::Overflows, text, room.width() + past, room.width());
    }

    /// Draws one line of text in the game's font, anchored at `pos`, and returns the area it
    /// covers.
    #[allow(clippy::too_many_arguments)]
    #[track_caller]
    pub fn text(
        &self,
        painter: &Painter,
        face: Face,
        pos: Pos2,
        align: Align2,
        text: &str,
        size: f32,
        color: Color32,
    ) -> Rect {
        self.text_ink(painter, face, pos, align, text, size, Ink::plain(color))
    }

    /// Draws one line of text with a gradient, an edge and a shadow, and returns its area.
    #[allow(clippy::too_many_arguments)]
    #[track_caller]
    pub fn text_ink(
        &self,
        painter: &Painter,
        face: Face,
        pos: Pos2,
        align: Align2,
        text: &str,
        size: f32,
        ink: Ink,
    ) -> Rect {
        let said = self.say(text);
        let text: &str = &said;
        let font = self.font_for(face, text);
        let scale = size / font.font.cell_height.max(1) as f32;
        let width = font.font.measure(text) as f32 * scale;
        let rect = align.anchor_size(pos, vec2(width, size));
        if self.watching.get() {
            let clip = painter.clip_rect();
            let site = std::panic::Location::caller();
            // Cut off at the sides by what it is drawn inside (a scrolled area cuts off at its
            // top and bottom by design).
            if rect.left() < clip.left() - 0.5 || rect.right() > clip.right() + 0.5 {
                self.cuts.borrow_mut().push(Cut { kind: CutKind::Overflows, text: text.to_string(), needed: width, room: clip.width(), site });
            }
            self.drawn.borrow_mut().push(Drawn { text: text.to_string(), rect, layer: painter.layer_id(), clip, site });
        }
        let pixels = scale * painter.ctx().pixels_per_point();
        let new_meshes = || -> Vec<Mesh> {
            font.textures
                .iter()
                .zip(&font.sharper)
                .map(|(t, sharper)| Mesh::with_texture(sharpest_for(t, sharper, pixels)))
                .collect()
        };
        let mut meshes = new_meshes();
        if ink.shadow != Color32::TRANSPARENT {
            let offset = vec2(size * 0.05, size * 0.08);
            Self::glyphs(
                font,
                &mut meshes,
                rect.translate(offset),
                text,
                size,
                (ink.shadow, ink.shadow),
            );
        }
        if ink.outline != Color32::TRANSPARENT && ink.outline_width > 0.0 {
            let w = ink.outline_width;
            for (dx, dy) in [
                (-1.0, 0.0),
                (1.0, 0.0),
                (0.0, -1.0),
                (0.0, 1.0),
                (-0.7, -0.7),
                (0.7, -0.7),
                (-0.7, 0.7),
                (0.7, 0.7),
            ] {
                Self::glyphs(
                    font,
                    &mut meshes,
                    rect.translate(vec2(dx * w, dy * w)),
                    text,
                    size,
                    (ink.outline, ink.outline),
                );
            }
        }
        Self::glyphs(font, &mut meshes, rect, text, size, (ink.top, ink.bottom));
        for mesh in meshes {
            if !mesh.is_empty() {
                painter.add(Shape::mesh(mesh));
            }
        }
        rect
    }

    /// `text` broken into lines no wider than `width`: at spaces, and inside a word only where
    /// the word alone is wider (a path, after one of its slashes where one fits). Each line
    /// break in `text` starts a new line, and its leading spaces indent every line it makes.
    pub fn wrap(&self, face: Face, text: &str, size: f32, width: f32) -> Vec<String> {
        let room = (face, size.to_bits(), width.to_bits());
        let kept = self.wrapped.borrow().get(&room).and_then(|texts| texts.get(text)).cloned();
        let lines = kept.unwrap_or_else(|| {
            let lines = self.wrap_anew(face, text, size, width);
            let mut wrapped = self.wrapped.borrow_mut();
            if wrapped.values().map(HashMap::len).sum::<usize>() >= KEPT_WRAPPED {
                wrapped.clear();
            }
            wrapped.entry(room).or_default().insert(text.to_string(), lines.clone());
            lines
        });
        // Drawn line by line, they are not said a second time.
        for line in &lines {
            self.words.keep(line);
        }
        lines
    }

    fn wrap_anew(&self, face: Face, text: &str, size: f32, width: f32) -> Vec<String> {
        let said = self.say(text);
        let mut lines = Vec::new();
        for paragraph in said.split('\n') {
            let indent: String = paragraph.chars().take_while(|c| *c == ' ').collect();
            let room = (width - self.measure_said(face, &indent, size)).max(size);
            let fits = |t: &str| self.measure_said(face, t, size) <= room;
            let mut words: Vec<String> = Vec::new();
            for word in paragraph.split_whitespace() {
                let mut rest: Vec<char> = word.chars().collect();
                while rest.len() > 1 && !fits(&rest.iter().collect::<String>()) {
                    // The longest start of it that fits, at least one character...
                    let (mut low, mut high) = (1usize, rest.len() - 1);
                    while low < high {
                        let mid = (low + high).div_ceil(2);
                        if fits(&rest[..mid].iter().collect::<String>()) {
                            low = mid;
                        } else {
                            high = mid - 1;
                        }
                    }
                    // ...ending after a slash, where it has one past its first few characters.
                    let cut = rest[..low]
                        .iter()
                        .rposition(|c| matches!(c, '\\' | '/'))
                        .map(|at| at + 1)
                        .filter(|at| *at * 2 > low)
                        .unwrap_or(low);
                    words.push(rest.drain(..cut).collect());
                }
                words.push(rest.into_iter().collect());
            }
            let mut line = String::new();
            for word in words {
                let longer = if line.is_empty() { word.clone() } else { format!("{line} {word}") };
                if !line.is_empty() && !fits(&longer) {
                    lines.push(format!("{indent}{line}"));
                    line = word;
                } else {
                    line = longer;
                }
            }
            lines.push(format!("{indent}{line}"));
        }
        lines
    }

    /// `text` cut to fit `max_width`, with "..." in the middle when it had to be shortened. Only
    /// for text whose length cannot be known ahead, such as a path or a device's name: every
    /// other text is given the room it needs (a test checks), and is noted if it was cut.
    #[track_caller]
    pub fn fit(&self, face: Face, text: &str, size: f32, max_width: f32) -> String {
        self.fit_noting(CutKind::Elided, face, text, size, max_width)
    }

    /// [`Theme::fit`] for text that may be cut: a path, a device's name, or a line with one in
    /// it. Noted as allowed.
    #[track_caller]
    pub fn fit_unknown(&self, face: Face, text: &str, size: f32, max_width: f32) -> String {
        self.fit_noting(CutKind::ElidedUnknown, face, text, size, max_width)
    }

    #[track_caller]
    fn fit_noting(&self, kind: CutKind, face: Face, text: &str, size: f32, max_width: f32) -> String {
        let said = self.say(text);
        let text: &str = &said;
        let width = self.measure_said(face, text, size);
        // A room made to measure for this very text may come out a rounding error short of it.
        let max_width = max_width + 0.05;
        if width <= max_width {
            return text.to_string();
        }
        self.note_cut(kind, text, width, max_width);
        let total = text.chars().count();
        let (mut low, mut high) = (5usize, total);
        // Largest length whose elided form still fits.
        while low < high {
            let mid = (low + high).div_ceil(2);
            if self.measure_said(face, &crate::util::elide_middle(text, mid), size) <= max_width {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        let cut = crate::util::elide_middle(text, low);
        self.words.keep(&cut);
        cut
    }

    /// Draws a picture from the game's picture font (its button and item icons) centred in
    /// `rect`, as tall as `rect`. Returns its area, or `None` when there is no such picture.
    pub fn icon(&self, painter: &Painter, ch: char, rect: Rect, color: Color32) -> Option<Rect> {
        let icons = self.icons.as_ref()?;
        let glyph = icons.font.glyph(ch)?;
        if !icons.font.glyphs.contains_key(&ch) {
            return None;
        }
        let sheet = glyph.sheet as usize;
        let texture = icons.textures.get(sheet)?;
        let (sw, sh) = (
            icons.font.sheets[sheet].width as f32,
            icons.font.sheets[sheet].height as f32,
        );
        let cell_h = icons.font.cell_height.max(1) as f32;
        let height = rect.height();
        let width = glyph.width as f32 * height / cell_h;
        let quad = Rect::from_center_size(rect.center(), vec2(width, height));
        let uv = Rect::from_min_max(
            pos2(glyph.x as f32 / sw, glyph.y as f32 / sh),
            pos2(
                (glyph.x + glyph.width) as f32 / sw,
                (glyph.y + icons.font.cell_height) as f32 / sh,
            ),
        );
        let pixels = height * painter.ctx().pixels_per_point() / cell_h;
        let sharper = icons.sharper.get(sheet)?;
        let mut mesh = Mesh::with_texture(sharpest_for(texture, sharper, pixels));
        mesh.add_rect_with_uv(quad, uv, color);
        painter.add(Shape::mesh(mesh));
        Some(quad)
    }

    /// Shows these buttons in the hints from now on: those of the device in use, or the ones
    /// the prompt setting names.
    pub fn show_prompts(&self, prompts: Prompts) {
        self.prompts.set(prompts);
    }

    /// The buttons the hints show.
    pub fn prompts(&self) -> Prompts {
        self.prompts.get()
    }

    /// Draws the prompt picture for `symbol` as the picture font's buttons are drawn in a line
    /// `height` tall, its right edge and middle at `at`. Returns its area, or `None` when the
    /// game's files did not give the art to build it from.
    pub fn prompt(&self, painter: &Painter, symbol: Symbol, at: Pos2, height: f32) -> Option<Rect> {
        let hd = SHOW_HD.load(Ordering::Relaxed) && self.prompt_art[1].is_some();
        let art = self.prompt_art[usize::from(hd)].as_ref()?;
        let mut pictures = self.prompt_pictures.borrow_mut();
        let texture = pictures.entry((symbol, hd)).or_insert_with(|| {
            let picture = art.hint(symbol);
            let image = egui::ColorImage::from_rgba_unmultiplied([picture.width as usize, picture.height as usize], &picture.rgba);
            painter.ctx().load_texture(format!("prompt {symbol:?}"), image, egui::TextureOptions::LINEAR)
        });
        // A cell of the picture font is as tall as the line.
        let scale = height / art.cell().1.max(1) as f32;
        let size = texture.size_vec2() * scale;
        let quad = Rect::from_min_size(pos2(at.x - size.x, at.y - size.y * 0.5), size);
        let mut mesh = Mesh::with_texture(texture.id());
        mesh.add_rect_with_uv(quad, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        painter.add(Shape::mesh(mesh));
        Some(quad)
    }

    pub fn has_icon(&self, ch: char) -> bool {
        self.icons
            .as_ref()
            .is_some_and(|i| i.font.glyphs.contains_key(&ch))
    }

    // -----------------------------------------------------------------------------------------
    // Fills and frames
    // -----------------------------------------------------------------------------------------

    /// The filler texture and the point of it that is solid.
    fn solid(&self) -> (&Picture, Pos2) {
        match &self.filler {
            Some(filler) => (filler, pos2(0.5, 0.5)),
            None => (
                &self.button,
                pos2(
                    1.0 - 0.5 / self.button.size.x.max(1.0),
                    1.0 - 0.5 / self.button.size.y.max(1.0),
                ),
            ),
        }
    }

    /// Covers `rect` with one flat colour, by stretching the game's own solid filler texture
    /// (the one the game uses for its fades and flashes) and tinting it. Without that texture
    /// the solid middle of the button piece is stretched instead.
    pub fn fill(&self, painter: &Painter, rect: Rect, color: Color32) {
        self.fill4(painter, rect, [color; 4]);
    }

    /// Fills `rect` with a colour at each corner (top left, top right, bottom left, bottom
    /// right), blended between them.
    pub fn fill4(&self, painter: &Painter, rect: Rect, colors: [Color32; 4]) {
        if colors.iter().all(|c| *c == Color32::TRANSPARENT)
            || rect.width() <= 0.0
            || rect.height() <= 0.0
        {
            return;
        }
        let (picture, at) = self.solid();
        let mut mesh = Mesh::with_texture(picture.texture.id());
        quad4(&mut mesh, rect, Rect { min: at, max: at }, colors);
        painter.add(Shape::mesh(mesh));
    }

    /// Fills `rect` fading from `left` to `right`.
    pub fn fill_h(&self, painter: &Painter, rect: Rect, left: Color32, right: Color32) {
        self.fill4(painter, rect, [left, right, left, right]);
    }

    /// Fills `rect` fading from `top` to `bottom`.
    pub fn fill_v(&self, painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
        self.fill4(painter, rect, [top, top, bottom, bottom]);
    }

    /// Draws the outline of `rect`, `thickness` wide, from four fills.
    pub fn outline(&self, painter: &Painter, rect: Rect, thickness: f32, color: Color32) {
        let t = thickness;
        let (l, r, top, b) = (rect.left(), rect.right(), rect.top(), rect.bottom());
        self.fill(painter, Rect::from_min_max(pos2(l, top), pos2(r, top + t)), color);
        self.fill(painter, Rect::from_min_max(pos2(l, b - t), pos2(r, b)), color);
        self.fill(
            painter,
            Rect::from_min_max(pos2(l, top + t), pos2(l + t, b - t)),
            color,
        );
        self.fill(
            painter,
            Rect::from_min_max(pos2(r - t, top + t), pos2(r, b - t)),
            color,
        );
    }

    /// Stretches a corner picture over `rect` the way the game stretches its window corners:
    /// the picture as the top-left corner, mirrored into the others, its last column and row
    /// drawn out along the edges, and its last texel filling the middle. A side whose entry in
    /// `sides` (left, right, top, bottom) is false shows no edge: it runs flat to `rect`.
    /// `breaks` are extra x positions the colours change at; `color` gives the tint at each
    /// point.
    fn slice9(
        painter: &Painter,
        piece: &Picture,
        rect: Rect,
        corner: f32,
        sides: [bool; 4],
        breaks: &[f32],
        color: &dyn Fn(Pos2) -> Color32,
    ) {
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let c = corner.min(rect.height() * 0.5).min(rect.width() * 0.5).max(0.0);
        let (x0, x1, y0, y1) = (rect.left(), rect.right(), rect.top(), rect.bottom());
        let eu = 1.0 - 0.5 / piece.size.x.max(1.0);
        let ev = 1.0 - 0.5 / piece.size.y.max(1.0);
        let [left, right, top, bottom] = sides;
        // Texture ranges across a column and down a row: the corner picture where that side
        // shows its edge (mirrored on the far side), the inside texel where it does not.
        let us = |shown: bool, far: bool| match (shown, far) {
            (false, _) => (eu, eu),
            (true, false) => (0.0, 1.0),
            (true, true) => (1.0, 0.0),
        };
        let columns = {
            let mut xs = vec![x0 + c];
            xs.extend(breaks.iter().copied().filter(|x| *x > x0 + c && *x < x1 - c));
            xs.push(x1 - c);
            xs
        };
        let rows = [
            (y0, y0 + c, us(top, false)),
            (y0 + c, y1 - c, (ev, ev)),
            (y1 - c, y1, us(bottom, true)),
        ];
        // A corner `c` across shows the whole corner picture.
        let mut mesh = Mesh::with_texture(piece.texture_for(painter, c, 1.0));
        let mut add = |l: f32, r: f32, (u0, u1): (f32, f32), t: f32, b: f32, (v0, v1): (f32, f32)| {
            if r > l && b > t {
                let at = Rect::from_min_max(pos2(l, t), pos2(r, b));
                quad4(
                    &mut mesh,
                    at,
                    Rect::from_min_max(pos2(u0, v0), pos2(u1, v1)),
                    [
                        color(at.left_top()),
                        color(at.right_top()),
                        color(at.left_bottom()),
                        color(at.right_bottom()),
                    ],
                );
            }
        };
        for (t, b, v) in rows {
            add(x0, x0 + c, us(left, false), t, b, v);
            for pair in columns.windows(2) {
                add(pair[0], pair[1], (eu, eu), t, b, v);
            }
            add(x1 - c, x1, us(right, true), t, b, v);
        }
        painter.add(Shape::mesh(mesh));
    }

    fn slices(&self, kind: BoxKind) -> &Slices {
        match kind {
            BoxKind::Window => &self.window_box,
            BoxKind::Plate => &self.plate_box,
            BoxKind::Balloon => &self.balloon_box,
            BoxKind::Button => &self.button_box,
        }
    }

    /// One of the game's boxes over `rect`, coloured by `style`.
    pub fn game_box(&self, painter: &Painter, rect: Rect, style: BoxStyle) {
        self.game_box_with(painter, rect, style, ALL_SIDES, Fade::NONE);
    }

    /// [`Theme::game_box`] with only some sides showing their edge, faded across by `fade`.
    pub fn game_box_with(
        &self,
        painter: &Painter,
        rect: Rect,
        style: BoxStyle,
        sides: [bool; 4],
        fade: Fade,
    ) {
        if rect.width() <= 1.0 || rect.height() <= 1.0 {
            return;
        }
        let slices = self.slices(style.kind);
        let (x0, y0) = (rect.left(), rect.top());
        let (w, h) = (rect.width().max(1.0), rect.height().max(1.0));
        let from = fade.from.clamp(0.0, 1.0);
        let strength = move |p: Pos2| {
            let tx = ((p.x - x0) / w).clamp(0.0, 1.0);
            if tx <= from || from >= 1.0 {
                1.0
            } else {
                1.0 + (fade.to - 1.0) * (tx - from) / (1.0 - from)
            }
        };
        let split = [x0 + w * from];
        let breaks: &[f32] = if from < 1.0 { &split } else { &[] };
        let flat = |c: Color32| move |p: Pos2| super::fade(c, strength(p));
        // The shadow first, moved; plates and balloons use their outline piece for it.
        if style.shadow.a() > 0 {
            let piece = match style.kind {
                BoxKind::Plate | BoxKind::Balloon => slices.outline.as_ref().unwrap_or(&slices.whole),
                BoxKind::Window | BoxKind::Button => &slices.whole,
            };
            let offset = style.shadow_offset;
            let shade = flat(style.shadow);
            let moved: Vec<f32> = breaks.iter().map(|x| x + offset.x).collect();
            Self::slice9(
                painter,
                piece,
                rect.translate(offset),
                style.corner,
                sides,
                &moved,
                &|p| shade(p - offset),
            );
        }
        if let Some(rim) = &slices.rim {
            if style.rim.a() > 0 {
                Self::slice9(painter, rim, rect, style.corner, sides, breaks, &flat(style.rim));
            }
        }
        let (top, bottom) = (style.top, style.bottom);
        Self::slice9(painter, &slices.ink, rect, style.corner, sides, breaks, &|p| {
            let ty = ((p.y - y0) / h).clamp(0.0, 1.0);
            super::fade(lerp_color(top, bottom, ty), strength(p))
        });
        if style.shine.a() > 0 {
            Self::slice9(
                painter,
                &slices.whole,
                rect,
                style.corner,
                sides,
                breaks,
                &flat(style.shine),
            );
        }
        if style.edge.a() > 0 {
            if let Some(outline) = &slices.outline {
                Self::slice9(painter, outline, rect, style.corner, sides, breaks, &flat(style.edge));
            }
        }
    }

    /// The game's dotted rule along `rect`: its dot repeated, as many as fit, each as tall as
    /// the rule (or as wide, for an upright rule), tinted from `from` at the left (or top) to
    /// `to` at the other end.
    pub fn dotted_line(&self, painter: &Painter, rect: Rect, from: Color32, to: Color32) {
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let across = rect.width() >= rect.height();
        let Some(dot) = &self.dot else {
            // Without the dot, a thin line of the game's filler.
            let thin = if across {
                Rect::from_center_size(rect.center(), vec2(rect.width(), rect.height() * 0.4))
            } else {
                Rect::from_center_size(rect.center(), vec2(rect.width() * 0.4, rect.height()))
            };
            if across {
                self.fill_h(painter, thin, from, to);
            } else {
                self.fill_v(painter, thin, from, to);
            }
            return;
        };
        let (uv, colors) = if across {
            let count = (rect.width() / rect.height()).round().max(1.0);
            (
                Rect::from_min_max(pos2(0.0, 0.0), pos2(count, 1.0)),
                [from, to, from, to],
            )
        } else {
            let count = (rect.height() / rect.width()).round().max(1.0);
            (
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, count)),
                [from, from, to, to],
            )
        };
        let mut mesh = Mesh::with_texture(dot.texture_for(painter, rect.width(), uv.width()));
        quad4(&mut mesh, rect, uv, colors);
        painter.add(Shape::mesh(mesh));
    }

    /// The game's scroll arrow in `rect`, pointing up or down. Returns false when there is none.
    pub fn scroll_arrow(&self, painter: &Painter, rect: Rect, up: bool, color: Color32) -> bool {
        let Some(arrow) = &self.up_down else {
            return false;
        };
        let scale = (rect.width() / arrow.size.x).min(rect.height() / arrow.size.y);
        let placed = Rect::from_center_size(rect.center(), arrow.size * scale);
        let uv = if up {
            FULL_UV
        } else {
            Rect::from_min_max(pos2(0.0, 1.0), pos2(1.0, 0.0))
        };
        textured(painter, arrow, placed, uv, color);
        true
    }

    /// The game's rounded button piece as a box (kept for the few marks that are round).
    pub fn paint_box(&self, painter: &Painter, rect: Rect, fill: Color32) {
        if fill == Color32::TRANSPARENT || rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let piece = &self.button;
        let c = (rect.height() * 0.5).min(rect.width() * 0.5).max(0.5);
        let (x0, x1, y0, y1) = (rect.left(), rect.right(), rect.top(), rect.bottom());
        let eu = 1.0 - 0.5 / piece.size.x.max(1.0);
        let ev = 1.0 - 0.5 / piece.size.y.max(1.0);
        let mut mesh = Mesh::with_texture(piece.texture_for(painter, c, 1.0));
        let mut quad = |l: f32, t: f32, r: f32, b: f32, u0: f32, v0: f32, u1: f32, v1: f32| {
            if r > l && b > t {
                mesh.add_rect_with_uv(
                    Rect::from_min_max(pos2(l, t), pos2(r, b)),
                    Rect::from_min_max(pos2(u0, v0), pos2(u1, v1)),
                    fill,
                );
            }
        };
        quad(x0, y0, x0 + c, y0 + c, 0.0, 0.0, 1.0, 1.0);
        quad(x1 - c, y0, x1, y0 + c, 1.0, 0.0, 0.0, 1.0);
        quad(x0, y1 - c, x0 + c, y1, 0.0, 1.0, 1.0, 0.0);
        quad(x1 - c, y1 - c, x1, y1, 1.0, 1.0, 0.0, 0.0);
        quad(x0 + c, y0, x1 - c, y0 + c, eu, 0.0, eu, 1.0);
        quad(x0 + c, y1 - c, x1 - c, y1, eu, 1.0, eu, 0.0);
        quad(x0, y0 + c, x0 + c, y1 - c, 0.0, ev, 1.0, ev);
        quad(x1 - c, y0 + c, x1, y1 - c, 1.0, ev, 0.0, ev);
        quad(x0 + c, y0 + c, x1 - c, y1 - c, eu, ev, eu, ev);
        painter.add(Shape::mesh(mesh));
    }

    // -----------------------------------------------------------------------------------------
    // Pictures
    // -----------------------------------------------------------------------------------------

    fn picture(&self, which: Pic) -> Option<&Picture> {
        match which {
            Pic::Arrow => self.arrow.as_ref(),
            Pic::Check => self.check.as_ref(),
            Pic::Cross => self.cross.as_ref(),
            Pic::PowerStar => self.power_star.as_ref(),
            Pic::Portrait => self.portrait.as_ref(),
            Pic::Ship => self.ship.as_ref(),
            Pic::Luma => self.luma.as_ref(),
            Pic::TitleLuma => self.title_luma.as_ref(),
            Pic::Minus => self.minus.as_ref(),
            Pic::Square => self.square.as_ref(),
            Pic::Sparkle => self.sparkle.as_ref(),
        }
    }

    pub fn has(&self, which: Pic) -> bool {
        self.picture(which).is_some()
    }

    /// Draws one of the game's pictures as large as fits in `rect` (keeping its shape),
    /// mirrored left to right when `mirror` is set. Returns where it went, or `None` when the
    /// game files did not have it.
    pub fn pic(
        &self,
        painter: &Painter,
        which: Pic,
        rect: Rect,
        color: Color32,
        mirror: bool,
    ) -> Option<Rect> {
        let picture = self.picture(which)?;
        let scale = (rect.width() / picture.size.x).min(rect.height() / picture.size.y);
        let placed = Rect::from_center_size(rect.center(), picture.size * scale);
        textured(
            painter,
            picture,
            placed,
            if mirror { FLIPPED_UV } else { FULL_UV },
            color,
        );
        Some(placed)
    }

    /// Draws the game's "back" arrow in `rect`. Returns false when there is none.
    pub fn paint_back_arrow(&self, painter: &Painter, rect: Rect, color: Color32) -> bool {
        let Some(arrow) = &self.back_arrow else {
            return false;
        };
        let side = rect.width().min(rect.height());
        textured(
            painter,
            arrow,
            Rect::from_center_size(rect.center(), Vec2::splat(side)),
            FULL_UV,
            color,
        );
        true
    }

    /// A still picture of world `index`'s sky filling `rect` (the middle of it, cut to shape).
    /// Returns false when there is no such sky.
    pub fn paint_world_thumb(&self, painter: &Painter, rect: Rect, index: usize, color: Color32) -> bool {
        let Some(sky) = self.worlds.get(index) else {
            return false;
        };
        let (aspect, sky_aspect) = (rect.width() / rect.height().max(1.0), sky.size.x / sky.size.y.max(1.0));
        let uv = if aspect > sky_aspect {
            let h = sky_aspect / aspect;
            Rect::from_min_max(pos2(0.0, 0.5 - h * 0.5), pos2(1.0, 0.5 + h * 0.5))
        } else {
            let w = aspect / sky_aspect;
            Rect::from_min_max(pos2(0.5 - w * 0.5, 0.0), pos2(0.5 + w * 0.5, 1.0))
        };
        textured(painter, sky, rect, uv, color);
        true
    }

    /// One world's sky covering `rect`, slowly drifting, at `alpha`.
    fn paint_world(&self, painter: &Painter, rect: Rect, index: usize, time: f64, alpha: f32) {
        let Some(sky) = self.worlds.get(index) else {
            return;
        };
        if alpha <= 0.0 {
            return;
        }
        let t = time as f32;
        let zoom = 1.08 + 0.03 * (t * 0.045 + index as f32).sin();
        let cover = (rect.width() / sky.size.x).max(rect.height() / sky.size.y) * zoom;
        let size = sky.size * cover;
        let slack = size - rect.size();
        let pan = vec2(
            0.5 + 0.35 * (t * 0.021 + index as f32 * 1.7).sin(),
            0.5 + 0.25 * (t * 0.017 + index as f32).cos(),
        );
        let min = rect.min - vec2(slack.x * pan.x.clamp(0.0, 1.0), slack.y * pan.y.clamp(0.0, 1.0));
        textured(
            painter,
            sky,
            Rect::from_min_size(min, size),
            FULL_UV,
            tint([255, 255, 255], alpha, false),
        );
    }

    /// Fills `rect` with the backdrop: the sky of world `from` blending into world `to` by
    /// `blend`, with the game's title-screen stars drifting over it and star bits floating up.
    /// It moves on its own only: the pointer does not move it.
    pub fn paint_sky(&self, painter: &Painter, rect: Rect, time: f64, from: usize, to: usize, blend: f32) {
        let painter = &painter.with_clip_rect(rect);
        if self.worlds.is_empty() {
            self.fill(painter, rect, Color32::from_rgb(6, 10, 36));
        } else {
            let count = self.worlds.len();
            self.paint_world(painter, rect, from % count, time, 1.0);
            if to % count != from % count {
                self.paint_world(painter, rect, to % count, time, blend);
            }
        }

        // The title screen's stars and clouds, as light over the sky.
        for layer in &self.backdrop {
            let size = layer.picture.size;
            let strength = match layer.kind {
                LayerKind::Tile { .. } => 0.55,
                LayerKind::Band { .. } => 0.22,
            };
            let shade = tint(layer.tint, layer.opacity * strength, true);
            let travel = time as f32 * layer.drift;
            match layer.kind {
                LayerKind::Tile { tile_height } => {
                    let tile = vec2(size.x / size.y.max(1.0), 1.0) * rect.height() * tile_height;
                    let uv = Rect::from_min_size(
                        pos2(
                            travel,
                            time as f32 * layer.drift * 0.3,
                        ),
                        vec2(
                            rect.width() / tile.x.max(1.0),
                            rect.height() / tile.y.max(1.0),
                        ),
                    );
                    textured(painter, &layer.picture, rect, uv, shade);
                }
                LayerKind::Band { top, bottom } => {
                    let band = Rect::from_min_max(
                        pos2(rect.left(), rect.top() + rect.height() * top),
                        pos2(rect.right(), rect.top() + rect.height() * bottom),
                    );
                    let tile_width = size.x / size.y.max(1.0) * band.height();
                    let inset = 0.5 / size.y.max(1.0);
                    let uv = Rect::from_min_max(
                        pos2(travel, inset),
                        pos2(travel + band.width() / tile_width.max(1.0), 1.0 - inset),
                    );
                    textured(painter, &layer.picture, band, uv, shade);
                }
            }
        }

        // Star bits drifting up, twinkling.
        if let Some(sparkle) = &self.sparkle {
            let scale = rect.height() / 720.0;
            for n in 0..22u32 {
                let speed = 0.012 + 0.02 * hash(n * 7 + 1);
                let rise = (hash(n * 7 + 2) + time as f32 * speed).fract();
                let x = rect.left()
                    + rect.width() * hash(n * 7 + 3)
                    + (time as f32 * 0.3 + n as f32).sin() * 18.0 * scale;
                let y = rect.bottom() + 40.0 * scale - (rect.height() + 80.0 * scale) * rise;
                let twinkle = 0.5 + 0.5 * (time as f32 * (1.5 + hash(n * 7 + 4) * 2.5) + n as f32).sin();
                let fade_edges = (rise * 6.0).min(1.0) * ((1.0 - rise) * 6.0).min(1.0);
                let side = (10.0 + 16.0 * hash(n * 7 + 5)) * scale * (0.7 + 0.3 * twinkle);
                let color = STAR_BIT_COLORS[(n as usize) % STAR_BIT_COLORS.len()];
                textured(
                    painter,
                    sparkle,
                    Rect::from_center_size(pos2(x, y), Vec2::splat(side)),
                    FULL_UV,
                    tint(color, (0.35 + 0.65 * twinkle) * fade_edges * 0.9, true),
                );
            }
        }
    }

    /// Draws the game's title logo inside `area`, assembled as the game's layout arranges it.
    /// Returns false when the game files had no logo.
    pub fn paint_logo(&self, painter: &Painter, area: Rect, time: f64) -> bool {
        let Some(logo) = &self.logo else { return false };
        let scale = (area.width() / logo.size.x).min(area.height() / logo.size.y);
        let bob = vec2(0.0, (time as f32 * 0.8).sin() * area.height() * 0.012);
        let breath = 0.85 + 0.15 * (time as f32 * 0.6).sin();
        for part in &logo.parts {
            let rect = Rect::from_center_size(
                area.center() + bob + part.centre * scale,
                part.size * scale,
            );
            let shade = if part.glow {
                let big = part.size.x > logo.size.x || part.size.y > logo.size.y;
                let strength = if big { BLOOM_STRENGTH } else { GLOW_STRENGTH };
                tint(part.tint, part.alpha * strength * breath, true)
            } else {
                tint(part.tint, part.alpha, false)
            };
            textured(painter, &part.picture, rect, FULL_UV, shade);
        }
        true
    }

    // -----------------------------------------------------------------------------------------
    // Pointer
    // -----------------------------------------------------------------------------------------

    /// Replaces the system pointer with the game's pointing hand (closed while the mouse button
    /// is held). Call last in the frame. Leaves the system pointer alone while egui shows a
    /// resize arrow (at the window's edges). On a phone there is none: it would be under the finger.
    pub fn paint_pointer(&self, ctx: &egui::Context, scale: f32) {
        if super::phone() {
            return;
        }
        let Some(pos) = ctx.pointer_latest_pos() else {
            return;
        };
        let resizing = ctx.output(|o| {
            !matches!(
                o.cursor_icon,
                egui::CursorIcon::Default | egui::CursorIcon::PointingHand | egui::CursorIcon::None
            )
        });
        if resizing {
            return;
        }
        let held = ctx.input(|i| i.pointer.primary_down());
        if self.paint_pointer_at(ctx, pos, held, scale) {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
    }

    /// Draws the game's pointing hand with its fingertip at `pos`, with the shadow that belongs
    /// to the hand shown (the closed hand has its own). Returns false when the game files had no
    /// pointer (the system pointer stays).
    pub fn paint_pointer_at(&self, ctx: &egui::Context, pos: Pos2, held: bool, scale: f32) -> bool {
        let Some(hand) = &self.pointer else {
            return false;
        };
        let (picture, shadow) = match (&self.pointer_grip, held) {
            (Some(grip), true) => (grip, self.pointer_grip_shadow.as_ref()),
            _ => (hand, self.pointer_shadow.as_ref()),
        };
        let side = 54.0 * scale;
        // The fingertip is near the top left of the picture.
        let rect = Rect::from_min_size(pos - vec2(side * 0.36, side * 0.08), Vec2::splat(side));
        let painter = ctx.layer_painter(LayerId::new(Order::Debug, Id::new("pointer")));
        if let Some(shadow) = shadow {
            let offset = vec2(side * 0.05, side * 0.07);
            textured(
                &painter,
                shadow,
                rect.translate(offset),
                FULL_UV,
                tint([0, 0, 0], 0.45, false),
            );
        }
        textured(&painter, picture, rect, FULL_UV, Color32::WHITE);
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_look_uploads_the_same_picture_once() {
        let ctx = egui::Context::default();
        let rgba = [10u8, 20, 30, 255].repeat(16);
        let other = [10u8, 20, 31, 255].repeat(16);
        let id = |rgba: &[u8], repeat| super::upload(&ctx, "t", 4, 4, rgba, repeat).id();
        {
            let _shared = super::SharedUploads::begin();
            assert_eq!(id(&rgba, false), id(&rgba, false));
            assert_ne!(id(&rgba, false), id(&other, false));
            assert_ne!(id(&rgba, false), id(&rgba, true));
        }
        // Outside a look being built, nothing is shared (or kept alive).
        assert_ne!(id(&rgba, false), id(&rgba, false));
    }

    use super::*;

    #[test]
    fn tints_are_premultiplied() {
        assert_eq!(
            tint([255, 128, 0], 1.0, false),
            Color32::from_rgba_premultiplied(255, 128, 0, 255)
        );
        assert_eq!(
            tint([255, 128, 0], 0.5, false),
            Color32::from_rgba_premultiplied(128, 64, 0, 128)
        );
        // Additive: colour without coverage.
        assert_eq!(
            tint([200, 100, 50], 0.5, true),
            Color32::from_rgba_premultiplied(100, 50, 25, 0)
        );
        assert_eq!(tint([9, 9, 9], 0.0, false), Color32::TRANSPARENT);
        assert_eq!(additive(Color32::from_rgb(1, 2, 3)).a(), 0);
    }

    /// The grading as it was first written, a texel and a tap at a time: the faster one must
    /// give the very same bytes.
    fn grade_texels_one_by_one(image: &Image, factor: u32) -> Vec<u8> {
        let (w, h) = (image.width as usize, image.height as usize);
        let (ow, oh) = (w * factor as usize, h * factor as usize);
        let px = |x: isize, y: isize, c: usize| -> f32 {
            let x = x.clamp(0, w as isize - 1) as usize;
            let y = y.clamp(0, h as isize - 1) as usize;
            image.rgba[(y * w + x) * 4 + c] as f32
        };
        let mut rgba = vec![0u8; ow * oh * 4];
        for oy in 0..oh {
            let sy = (oy as f32 + 0.5) / factor as f32 - 0.5;
            let y0 = sy.floor();
            let wy: [f32; 4] = std::array::from_fn(|k| cubic(sy - (y0 + k as f32 - 1.0)));
            for ox in 0..ow {
                let sx = (ox as f32 + 0.5) / factor as f32 - 0.5;
                let x0 = sx.floor();
                let wx: [f32; 4] = std::array::from_fn(|k| cubic(sx - (x0 + k as f32 - 1.0)));
                let mut c = [0f32; 3];
                for (ky, wyk) in wy.iter().enumerate() {
                    for (kx, wxk) in wx.iter().enumerate() {
                        let weight = wyk * wxk;
                        let (x, y) = (x0 as isize + kx as isize - 1, y0 as isize + ky as isize - 1);
                        for (ch, value) in c.iter_mut().enumerate() {
                            *value += px(x, y, ch) * weight;
                        }
                    }
                }
                let grey = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
                let out = &mut rgba[(oy * ow + ox) * 4..][..4];
                for ch in 0..3 {
                    let saturated = grey + (c[ch] - grey) * 1.35;
                    let contrasted = (saturated - 128.0) * 1.12 + 128.0 - 10.0;
                    out[ch] = contrasted.round().clamp(0.0, 255.0) as u8;
                }
                out[3] = 255;
            }
        }
        rgba
    }

    #[test]
    fn skies_are_graded_as_one_texel_at_a_time_would() {
        for (w, h) in [(13u32, 7u32), (1, 1), (4, 9), (64, 33)] {
            let rgba: Vec<u8> = (0..w * h * 4).map(|i| i.wrapping_mul(2654435761).to_le_bytes()[3]).collect();
            let image = Image { name: "sky".into(), width: w, height: h, rgba, format: crate::formats::gxtex::RGBA8, hd: None };
            for factor in [1, 2, 3, 4] {
                assert!(grade_texels(&image, factor).rgba == grade_texels_one_by_one(&image, factor), "{w}x{h} at {factor}x");
            }
        }
    }

    #[test]
    fn skies_are_enlarged_smoothly_and_deepened() {
        // A left-to-right ramp of greys and one coloured column.
        let (w, h) = (8u32, 4u32);
        let mut rgba = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                let v = (x * 32) as u8;
                if x == 7 {
                    rgba.extend_from_slice(&[200, 120, 120, 255]);
                } else {
                    rgba.extend_from_slice(&[v, v, v, 255]);
                }
            }
        }
        let image = Image {
            name: "sky".into(),
            width: w,
            height: h,
            rgba,
            format: crate::formats::gxtex::RGBA8,
            hd: None,
        };
        let big = grade_sky(&image, 4);
        assert_eq!((big.width, big.height), (32, 16));
        assert!(big.rgba.chunks(4).all(|p| p[3] == 255));
        // The ramp still rises from left to right, in small steps.
        let row: Vec<u8> = (0..24).map(|x| big.rgba[(8 * 32 + x) * 4]).collect();
        for pair in row.windows(2) {
            assert!(pair[1] + 1 >= pair[0], "ramp falls: {row:?}");
            assert!(pair[1].abs_diff(pair[0]) < 24, "ramp jumps: {row:?}");
        }
        // The coloured column is more strongly coloured than it was.
        let px = &big.rgba[(8 * 32 + 31) * 4..][..3];
        assert!(px[0] as i32 - px[1] as i32 > 80, "{px:?}");
    }

    #[test]
    fn a_theme_needs_the_games_font_and_button_piece() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        assert!(Theme::from_assets(&ctx, ThemeAssets::default()).is_none());

        let root = crate::assets::tests::build_test_game("theme");
        let game = crate::gamefiles::GameDir::locate(&root).unwrap();
        let load = || crate::assets::load(&game, &crate::assets::ThemeOverrides::default());
        let theme = Theme::from_assets(&ctx, load()).unwrap();
        assert!(theme.has_logo() && theme.has_backdrop());
        assert_eq!(theme.world_count(), 2);
        assert!(theme.has(Pic::Arrow) && theme.has(Pic::Luma));
        assert!(!theme.has(Pic::Portrait));
        // The test font has no arrow symbols, so letters are used.
        assert_eq!((theme.arrow_down, theme.arrow_up), ('v', '^'));

        let mut without_button = load();
        without_button.kit.button = None;
        assert!(Theme::from_assets(&ctx, without_button).is_none());
        let mut without_font = load();
        without_font.body_font = None;
        assert!(Theme::from_assets(&ctx, without_font).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
