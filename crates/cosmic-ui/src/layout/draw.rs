//! Layouts as egui triangles. Points are the layouts' own units: the picture is 456 high.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use egui::epaint::{ClippedPrimitive, ImageDelta, Mesh, Primitive, Vertex};
use egui::{Color32, ColorImage, Pos2, Rect, TextureId, TextureOptions, TexturesDelta};

use super::material::corner_mix;
use crate::image::Plane;
use super::{Colour, Corners, Font, Instance, Kind, Material, Pane, Pictures, Quad, Shared, Text, WHITE, Window};

pub const HEIGHT: f32 = 456.0;

/// A picture not drawn for this many frames is let go of.
const KEPT_FRAMES: u64 = 600;
/// Most pixels per point a quad's picture is worked out at.
const MOST_DETAIL: f32 = 4.0;
const MOST_PIXELS: f32 = 2048.0;

/// A place, turn and scale: x' = a x + c y + tx, y' = b x + d y + ty.
#[derive(Clone, Copy)]
struct Affine {
    x: [f32; 2],
    y: [f32; 2],
    at: [f32; 2],
}

impl Affine {
    fn new(at: [f32; 2], scale: [f32; 2], turn: f32) -> Affine {
        let (sin, cos) = turn.to_radians().sin_cos();
        Affine { x: [cos * scale[0], sin * scale[0]], y: [-sin * scale[1], cos * scale[1]], at }
    }

    fn of(pane: &Pane) -> Affine {
        Affine::new(pane.at, pane.scale, pane.turn)
    }

    fn direction(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        [self.x[0] * x + self.y[0] * y, self.x[1] * x + self.y[1] * y]
    }

    fn point(&self, point: [f32; 2]) -> [f32; 2] {
        let [x, y] = self.direction(point);
        [x + self.at[0], y + self.at[1]]
    }

    fn then(&self, inner: Affine) -> Affine {
        Affine { x: self.direction(inner.x), y: self.direction(inner.y), at: self.point(inner.at) }
    }

    fn scale(&self) -> f32 {
        self.x[0].hypot(self.x[1]).max(self.y[0].hypot(self.y[1]))
    }
}

struct Kept {
    id: TextureId,
    last_frame: u64,
}

/// What a layout is drawn with.
#[derive(Clone, Copy)]
struct Source<'a> {
    layout: &'a super::Layout,
    pictures: &'a Arc<Pictures>,
    shared: &'a Shared,
}

/// The number of the next picture made. The menus' paintings share one renderer, so no two of them may use a number.
static NEXT_TEXTURE: AtomicU64 = AtomicU64::new(0);

/// Draws layouts, frame by frame, and keeps the pictures worked out for them.
pub struct Painting {
    middle: [f32; 2],
    pixels_per_point: f32,
    frame: u64,
    kept: HashMap<u64, Kept>,
    meshes: Vec<Mesh>,
    changes: TexturesDelta,
}

impl Default for Painting {
    fn default() -> Painting {
        Painting {
            middle: [0.0; 2],
            pixels_per_point: 1.0,
            frame: 0,
            kept: HashMap::new(),
            meshes: Vec::new(),
            changes: TexturesDelta::default(),
        }
    }
}

impl Painting {
    /// Starts a picture `width` points wide.
    pub fn begin(&mut self, width: f32, pixels_per_point: f32) {
        self.frame += 1;
        self.middle = [width / 2.0, HEIGHT / 2.0];
        self.pixels_per_point = pixels_per_point;
        self.meshes.clear();
    }

    /// The picture's triangles, and what changed of their textures.
    pub fn finish(&mut self) -> (Vec<ClippedPrimitive>, TexturesDelta) {
        let frame = self.frame;
        let changes = &mut self.changes;
        self.kept.retain(|_, kept| {
            let keep = frame - kept.last_frame < KEPT_FRAMES;
            if !keep {
                changes.free.push(kept.id);
            }
            keep
        });
        let clip_rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(self.middle[0] * 2.0, HEIGHT));
        let triangles = self.meshes.drain(..).map(|mesh| ClippedPrimitive { clip_rect, primitive: Primitive::Mesh(mesh) }).collect();
        (triangles, std::mem::take(&mut self.changes))
    }

    /// Draws a pane and all in it where its layout has it.
    pub fn draw(&mut self, instance: &Instance, shared: &Shared, pane: &str, alpha: f32) {
        let panes = &instance.layout.panes;
        let Some(pane) = instance.layout.find(pane) else { return };
        let parents: Vec<&Pane> = std::iter::successors(pane.parent, |&index| panes[index].parent).map(|index| &panes[index]).collect();
        let mut place = Affine::new([0.0; 2], [1.0; 2], 0.0);
        let (mut alpha, mut fades) = (alpha, false);
        for parent in parents.into_iter().rev() {
            place = place.then(Affine::of(parent));
            if fades {
                alpha *= parent.alpha;
            }
            fades = parent.fades_children;
        }
        self.pane(Source::of(instance, shared), pane, place, if fades { alpha } else { 1.0 });
    }

    /// Draws a pane and all in it at a place and scale of our own.
    pub fn draw_at(&mut self, instance: &Instance, shared: &Shared, pane: &str, at: [f32; 2], scale: f32, alpha: f32) {
        let Some(pane) = instance.layout.find(pane) else { return };
        self.pane(Source::of(instance, shared), pane, Affine::new(at, [scale; 2], 0.0), alpha);
    }

    /// Draws a white picture in a colour, its top left corner at `at`, `scale` units a pixel.
    pub(crate) fn stamp(&mut self, name: &str, picture: &Plane, at: [f32; 2], scale: f32, colour: Colour) {
        let mut key = DefaultHasher::new();
        ("stamp", name).hash(&mut key);
        let size = [picture.w, picture.h];
        let texture = self.texture(key.finish(), || (size, picture.v.iter().map(|&cover| [1.0, 1.0, 1.0, cover]).collect()));
        let place = Affine::new([0.0; 2], [1.0; 2], 0.0);
        self.rectangle(texture, place, at, size.map(|v| v as f32 * scale), [colour; 4], super::WHOLE_PICTURE, 1.0, false);
    }

    fn pane(&mut self, from: Source, pane: &Pane, parent: Affine, parent_alpha: f32) {
        const UNSEEN: f32 = 0.002;
        if !pane.visible {
            return;
        }
        let place = parent.then(Affine::of(pane));
        let alpha = pane.alpha * parent_alpha;
        if alpha > UNSEEN {
            match &pane.kind {
                Kind::Empty => {}
                Kind::Picture(quad) => self.quad(from, place, quad, pane.corner(), pane.size, alpha),
                Kind::Text(text) => self.text(from, place, pane, text, alpha),
                Kind::Window(window) => self.window(from, place, pane, window, alpha),
            }
        }
        let children_alpha = if pane.fades_children { alpha } else { 1.0 };
        for &child in &pane.children {
            self.pane(from, &from.layout.panes[child], place, children_alpha);
        }
    }

    /// `corner` is the top left one, in the pane's own units.
    fn quad(&mut self, from: Source, place: Affine, quad: &Quad, corner: [f32; 2], size: [f32; 2], alpha: f32) {
        let Some(material) = from.layout.materials.get(quad.material) else { return };
        let mut colours = quad.colours;
        for colour in &mut colours {
            if !material.from_corners[0] {
                colour[..3].copy_from_slice(&material.colour[..3]);
            }
            if !material.from_corners[1] {
                colour[3] = material.colour[3];
            }
        }
        // egui's colours end at 1, so a material that brightens them takes them into its picture.
        let tint = material.corner_scale().filter(|&scale| scale != 1.0).map(|scale| colours.map(|[r, g, b, _]| [r * scale, g * scale, b * scale]));
        if tint.is_some() || material.corner_scale().is_none() {
            colours = colours.map(|[.., a]| [1.0, 1.0, 1.0, a]);
        }
        let detail = (self.pixels_per_point * place.scale()).ceil().clamp(1.0, MOST_DETAIL);
        let pixels = size.map(|v| (v.abs() * detail).round().clamp(1.0, MOST_PIXELS) as usize);
        let picture = self.baked(from, material, pixels, quad.uv, tint);
        self.rectangle(picture, place, corner, size, colours, super::WHOLE_PICTURE, alpha, material.adds);
    }

    #[allow(clippy::too_many_arguments)]
    fn rectangle(
        &mut self,
        picture: TextureId,
        place: Affine,
        [x, y]: [f32; 2],
        [w, h]: [f32; 2],
        colours: Corners<Colour>,
        uv: Corners<[f32; 2]>,
        alpha: f32,
        adds: bool,
    ) {
        if self.meshes.last().is_none_or(|mesh| mesh.texture_id != picture) {
            self.meshes.push(Mesh::with_texture(picture));
        }
        let middle = self.middle;
        let Some(mesh) = self.meshes.last_mut() else { return };
        let first = mesh.vertices.len() as u32;
        for (i, corner) in [[x, y], [x + w, y], [x, y - h], [x + w, y - h]].into_iter().enumerate() {
            let [px, py] = place.point(corner);
            let [r, g, b, a] = colours[i];
            let a = a * alpha;
            let [r, g, b] = [r, g, b].map(|v| byte(v * a));
            // No alpha with a colour adds it to what is behind.
            let color = Color32::from_rgba_premultiplied(r, g, b, if adds { 0 } else { byte(a) });
            mesh.vertices.push(Vertex { pos: Pos2::new(middle[0] + px, middle[1] - py), uv: uv[i].into(), color });
        }
        mesh.indices.extend([0, 1, 2, 2, 1, 3].map(|i| first + i));
    }

    fn baked(&mut self, from: Source, material: &Material, size: [usize; 2], uv: Corners<[f32; 2]>, tint: Option<Corners<[f32; 3]>>) -> TextureId {
        let mut key = DefaultHasher::new();
        (&material.name, size, Arc::as_ptr(from.pictures), &material.maps).hash(&mut key);
        for map in &material.maps {
            from.layout.pictures.get(map.picture).hash(&mut key);
        }
        let numbers = material.registers.iter().chain(&material.constants).flatten();
        let numbers = numbers.chain(material.moves.iter().flatten()).chain(uv.iter().flatten()).chain(tint.iter().flatten().flatten());
        numbers.for_each(|number| number.to_bits().hash(&mut key));
        self.texture(key.finish(), || {
            let pictures: Vec<_> =
                material.maps.iter().map(|map| from.pictures.get(from.layout.pictures.get(map.picture)?)).collect();
            let mut pixels = material.bake(size, uv, &pictures);
            if let Some(tint) = tint {
                for (i, pixel) in pixels.iter_mut().enumerate() {
                    let (x, y) = (i % size[0], i / size[0]);
                    let colour = corner_mix(tint, (x as f32 + 0.5) / size[0] as f32, (y as f32 + 0.5) / size[1] as f32);
                    (0..3).for_each(|c| pixel[c] = (pixel[c] * colour[c]).min(1.0));
                }
            }
            (size, pixels)
        })
    }

    /// The texture kept under `key`, made first if there is none.
    fn texture(&mut self, key: u64, make: impl FnOnce() -> ([usize; 2], Vec<Colour>)) -> TextureId {
        if let Some(kept) = self.kept.get_mut(&key) {
            kept.last_frame = self.frame;
            return kept.id;
        }
        let (size, pixels) = make();
        let pixels = pixels.iter().map(|&[r, g, b, a]| Color32::from_rgba_premultiplied(byte(r * a), byte(g * a), byte(b * a), byte(a)));
        let image = ColorImage { size, pixels: pixels.collect() };
        let id = TextureId::User(NEXT_TEXTURE.fetch_add(1, Ordering::Relaxed));
        self.changes.set.push((id, ImageDelta::full(image, TextureOptions::LINEAR)));
        self.kept.insert(key, Kept { id, last_frame: self.frame });
        id
    }

    /// A font's sheet in a text's two colours.
    fn sheet(&mut self, font: &Font, sheet: u32, material: Option<&Material>) -> Option<(TextureId, [f32; 2])> {
        let picture = font.letters.sheets.get(sheet as usize)?;
        let [black, white] = material.map_or([[0.0; 4], WHITE], |material| [material.registers[0], material.registers[1]]);
        let mut key = DefaultHasher::new();
        (&font.letters.name, sheet).hash(&mut key);
        black.iter().chain(&white).for_each(|part| part.to_bits().hash(&mut key));
        let size = [picture.width as usize, picture.height as usize];
        let id = self.texture(key.finish(), || {
            // A sheet of one channel is read as white with alpha; the console has the channel in
            // the colours too.
            let one_channel = picture.rgba.chunks_exact(4).all(|pixel| pixel[..3] == [255; 3]);
            let pixels = picture.rgba.chunks_exact(4).map(|pixel| {
                std::array::from_fn(|c| {
                    let part = f32::from(pixel[if one_channel { 3 } else { c }]) / 255.0;
                    (black[c] + (white[c] - black[c]) * part).clamp(0.0, 1.0)
                })
            });
            (size, pixels.collect())
        });
        Some((id, size.map(|v| v as f32)))
    }

    /// How wide a text is at its size, in its pane's units.
    pub fn text_width(shared: &Shared, font: Option<&String>, style: &Text, text: &str) -> f32 {
        text.lines().map(|line| line_width(shared, shared.font(font), style, line)).fold(0.0, f32::max)
    }

    fn text(&mut self, from: Source, place: Affine, pane: &Pane, text: &Text, alpha: f32) {
        let shared = from.shared;
        let font = shared.font(from.layout.fonts.get(text.font));
        let material = from.layout.materials.get(text.material);
        let up = text.size[1] / font.letters.height.max(1) as f32;
        let line_height = font.letters.line_feed as f32 * up + text.line_space;
        let lines: Vec<(&str, f32)> = text.text.split('\n').map(|line| (line, line_width(shared, font, text, line))).collect();
        let width = lines.iter().map(|&(_, width)| width).fold(0.0, f32::max);
        let height = (lines.len() - 1) as f32 * line_height + text.size[1];
        let part = |place: u8| f32::from(place) / 2.0;
        let corner = pane.corner();
        let left = corner[0] + (pane.size[0] - width) * part(text.position % 3);
        let top = corner[1] - (pane.size[1] - height) * part(text.position / 3);
        let align = part(if text.align == 0 { text.position % 3 } else { text.align - 1 });
        let colours = [text.top, text.top, text.bottom, text.bottom];

        for (i, &(line, line_width)) in lines.iter().enumerate() {
            let mut pen = left + (width - line_width) * align;
            let top = top - i as f32 * line_height;
            for letter in line.chars() {
                let (used, advance) = pick(shared, font, letter);
                let scale = [text.size[0] / used.width, text.size[1] / used.letters.height.max(1) as f32];
                if let Some(glyph) = used.letters.glyphs.get(&letter).filter(|glyph| glyph.width > 0) {
                    if let Some((sheet, [w, h])) = self.sheet(used, glyph.sheet, material) {
                        // A letter from the spare font stands on the same line.
                        let drop = if std::ptr::eq(used, font) { 0.0 } else { font.letters.baseline as f32 * up - used.letters.baseline as f32 * scale[1] };
                        let at = [pen + glyph.left as f32 * scale[0], top - drop];
                        let size = [glyph.width as f32, used.letters.cell_height as f32];
                        let (u, v) = (glyph.x as f32, glyph.y as f32);
                        let uv = [[u, v], [u + size[0], v], [u, v + size[1]], [u + size[0], v + size[1]]].map(|[u, v]| [u / w, v / h]);
                        let adds = material.is_some_and(|material| material.adds);
                        self.rectangle(sheet, place, at, [size[0] * scale[0], size[1] * scale[1]], colours, uv, alpha, adds);
                    }
                }
                pen += advance * scale[0] + text.letter_space;
            }
        }
    }

    /// A window's content, then its four corners, each drawn on to the next one along an edge.
    fn window(&mut self, from: Source, place: Affine, pane: &Pane, window: &Window, alpha: f32) {
        let [x, y] = pane.corner();
        let [w, h] = pane.size;
        let [left, right, top, bottom] = window.inflate;
        self.quad(from, place, &window.content, [x - left, y + top], [w + left + right, h + top + bottom], alpha);
        let Some(&first) = window.frames.first() else { return };
        let materials = if let [a, b, c, d, ..] = window.frames[..] { [a, b, c, d] } else { [first; 4] };
        let [tl, tr, bl, br] = materials.map(|material| (material, from.picture_size(material)));

        // Each samples its picture from the window's outer corner inwards.
        let mut piece = |(material, [pw, ph]): (usize, [f32; 2]), [from_right, from_bottom]: [bool; 2], corner: [f32; 2], size: [f32; 2]| {
            let uv = super::WHOLE_PICTURE.map(|[u, v]| {
                [if from_right { 1.0 - u } else { u } * size[0] / pw, if from_bottom { 1.0 - v } else { v } * size[1] / ph]
            });
            self.quad(from, place, &Quad { material, colours: [WHITE; 4], uv }, corner, size, alpha);
        };
        let ([edge_left, edge_top], edge_right, edge_bottom) = (tl.1, tr.1[0], br.1[1]);
        piece(tl, [false, false], [x, y], [w - edge_right, edge_top]);
        piece(tr, [true, false], [x + w - edge_right, y], [edge_right, h - edge_bottom]);
        piece(br, [true, true], [x + edge_left, y - h + edge_bottom], [w - edge_left, edge_bottom]);
        piece(bl, [false, true], [x, y - edge_top], [edge_left, h - edge_top]);
    }
}

impl<'a> Source<'a> {
    fn of(instance: &'a Instance, shared: &'a Shared) -> Source<'a> {
        Source { layout: &instance.layout, pictures: &instance.pictures, shared }
    }

    fn picture_size(&self, material: usize) -> [f32; 2] {
        const UNKNOWN: [f32; 2] = [16.0; 2];
        let find = || {
            let map = self.layout.materials.get(material)?.maps.first()?;
            let image = self.pictures.get(self.layout.pictures.get(map.picture)?)?;
            Some([image.width as f32, image.height as f32])
        };
        find().unwrap_or(UNKNOWN)
    }
}

/// The font that has a letter, and how far the letter moves the pen in it.
fn pick<'a>(shared: &'a Shared, font: &'a Font, letter: char) -> (&'a Font, f32) {
    let used = if font.letters.glyphs.contains_key(&letter) { font } else { shared.spare() };
    (used, used.letters.glyph(letter).map_or(0.0, |glyph| glyph.advance as f32))
}

fn line_width(shared: &Shared, font: &Font, style: &Text, line: &str) -> f32 {
    let letters = line.chars().map(|letter| {
        let (used, advance) = pick(shared, font, letter);
        advance * style.size[0] / used.width + style.letter_space
    });
    let width: f32 = letters.sum();
    if line.is_empty() { 0.0 } else { width - style.letter_space }
}

fn byte(value: f32) -> u8 {
    (value * 255.0).round() as u8
}
