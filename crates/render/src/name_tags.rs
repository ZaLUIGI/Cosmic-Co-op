//! The other players' name tags in online co-op, drawn as Cosmic Co-op draws them: a dark pill
//! with the player's head icon, smaller and fainter with distance, and for a player off the
//! picture the icon at its edge with a point their way. The game says what to show with [`show`].

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, TexturesDelta, Vec2, pos2, vec2};
use sb4_settings::Portrait;

use crate::faces::Faces;
use crate::painter::Page;

/// A player's part in a Hide and Seek round: the tag's edge is red for a seeker and green for a hider, and no arrow points at them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagRole {
    #[default]
    None,
    Seeker,
    Hider,
}

impl TagRole {
    const SEEKER: [u8; 3] = [235, 50, 45];
    const HIDER: [u8; 3] = [90, 220, 110];

    fn edge(self, own: [u8; 3]) -> [u8; 3] {
        match self {
            TagRole::None => own,
            TagRole::Seeker => Self::SEEKER,
            TagRole::Hider => Self::HIDER,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NameTag {
    pub name: String,
    pub face: Portrait,
    /// The point above the player's head: -1 to 1 across and down the picture, further off it.
    pub at: [f32; 2],
    /// From this player, in game units.
    pub distance: f32,
    /// How far above the point the tag is, of the picture's height: over the bubble they float in.
    pub lift: f32,
    pub role: TagRole,
}

/// The tags, and when the game last said so.
static TAGS: Mutex<(Vec<NameTag>, Option<Instant>)> = Mutex::new((Vec::new(), None));
/// A game that says nothing for this long is paused or shows a message, and no tag belongs over those.
const STOPPED: Duration = Duration::from_millis(500);

/// Shows these tags, and no others. They go when the next call is long in coming.
pub fn show(tags: Vec<NameTag>) {
    *TAGS.lock().unwrap() = (tags, Some(Instant::now()));
}

fn current() -> Vec<NameTag> {
    match &*TAGS.lock().unwrap() {
        (tags, Some(at)) if at.elapsed() < STOPPED => tags.clone(),
        _ => Vec::new(),
    }
}

pub(crate) fn any() -> bool {
    !current().is_empty()
}

/// The layout's height in points: the game's own screen height.
const HEIGHT: f32 = 456.0;
const NAVY: [u8; 3] = [10, 22, 60];
const SHADOW: [u8; 3] = [0, 10, 30];
const WHITE: [u8; 3] = [255, 255, 255];

pub(crate) const FONTS: [&str; 8] = [
    "C:/Windows/Fonts/segoeui.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/Library/Fonts/Arial.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/system/fonts/Roboto-Regular.ttf",
];

/// Lays the tags out.
pub(crate) struct NameTags {
    ctx: egui::Context,
    faces: Faces,
}

impl NameTags {
    /// `files` is the game's `files` folder.
    pub fn new(files: &Path) -> NameTags {
        let ctx = egui::Context::default();
        if let Some(font) = FONTS.iter().find_map(|path| std::fs::read(path).ok()) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert("tags".into(), egui::FontData::from_owned(font));
            fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "tags".into());
            ctx.set_fonts(fonts);
        }
        NameTags { faces: Faces::load(&ctx, files), ctx }
    }

    /// The tags to show now on a picture `size` pixels big, and what changed of their pictures.
    pub fn page(&self, size: [f32; 2]) -> (Option<Page>, TexturesDelta) {
        let tags = current();
        if tags.is_empty() || size[0] < 1.0 || size[1] < 1.0 {
            return (None, TexturesDelta::default());
        }
        let layout = vec2(HEIGHT * size[0] / size[1], HEIGHT);
        let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, layout)), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some((size[1] / HEIGHT).max(0.25));
        let output = self.ctx.run(input, |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            for tag in &tags {
                if tag.at.iter().any(|v| v.abs() > 1.0) {
                    if tag.role != TagRole::None {
                        continue;
                    }
                    self.draw_arrow(&painter, layout, tag);
                } else {
                    self.draw_tag(&painter, layout, tag);
                }
            }
        });
        let primitives = Arc::new(self.ctx.tessellate(output.shapes, output.pixels_per_point));
        (Some(Page { primitives, size: layout.into(), whole: false, patches: Vec::new() }), output.textures_delta)
    }

    fn draw_tag(&self, painter: &Painter, layout: Vec2, tag: &NameTag) {
        // Closer reads larger; far away fades to a small tag.
        let k = (1.0 - (tag.distance - 600.0) / 4000.0).clamp(0.55, 1.0);
        let alpha = (1.0 - (tag.distance - 3000.0) / 3000.0).clamp(0.35, 1.0);
        let size = 17.0 * k;
        let text = painter.layout_no_wrap(tag.name.clone(), self.font(size), faded(WHITE, alpha));
        let (pad_x, height) = (size * 0.5, size * 1.44);
        let icon_side = height * 1.45;
        let lead = icon_side * 0.78;
        let width = lead + pad_x * 1.7 + text.size().x;
        let point = pos2((tag.at[0] + 1.0) / 2.0 * layout.x, ((tag.at[1] + 1.0) / 2.0 - tag.lift) * layout.y);
        let pill = Rect::from_min_size(pos2(point.x - width / 2.0, point.y - height - 6.0 * k), vec2(width, height));
        let round = height / 2.0;
        let shadow = vec2(1.5, 2.0);
        painter.rect_filled(pill.translate(shadow), round, faded(SHADOW, alpha / 3.0));
        painter.rect(pill, round, faded(NAVY, alpha * PLATE), Stroke::new(2.0 * k, faded(tag.role.edge(tag.face.character.colour()), alpha)));
        if tag.role == TagRole::Seeker {
            let label = painter.layout_no_wrap("SEEKER".into(), self.font(size * LABEL_SIZE), faded(LABEL, alpha));
            let at = pos2(point.x - label.size().x / 2.0, pill.top() - label.size().y - 1.0);
            painter.galley(at, label, Color32::WHITE);
        }
        let icon = Rect::from_min_size(pos2(pill.left() - icon_side * 0.12, pill.center().y - icon_side / 2.0), Vec2::splat(icon_side));
        self.draw_icon(painter, tag.face, icon.translate(shadow), faded(SHADOW, alpha / 3.0));
        self.draw_icon(painter, tag.face, icon, faded(WHITE, alpha));
        let text_at = pos2(pill.left() + lead + pad_x * 0.7, pill.center().y - text.size().y / 2.0);
        painter.galley(text_at, text, Color32::WHITE);
        let foot = pill.bottom() - 0.5;
        let pointer = vec![pos2(point.x - 5.0 * k, foot), pos2(point.x + 5.0 * k, foot), pos2(point.x, pill.bottom() + 6.0 * k)];
        painter.add(Shape::convex_polygon(pointer, faded(NAVY, alpha * PLATE), Stroke::NONE));
    }

    fn draw_arrow(&self, painter: &Painter, layout: Vec2, tag: &NameTag) {
        const RADIUS: f32 = 15.0;
        let half = layout / 2.0;
        let room = half - Vec2::splat(RADIUS + 14.0);
        let way = vec2(tag.at[0] * half.x, tag.at[1] * half.y);
        let to_edge = (room.x / way.x.abs().max(1e-3)).min(room.y / way.y.abs().max(1e-3));
        let centre = half.to_pos2() + way * to_edge;
        let (ahead, side) = (way.normalized(), way.normalized().rot90());
        let alpha = (1.0 - (tag.distance - 3000.0) / 3000.0).clamp(0.5, 1.0);
        let base = centre + ahead * RADIUS * 0.5;
        let point = vec![centre + ahead * (RADIUS + 10.0), base + side * RADIUS * 0.75, base - side * RADIUS * 0.75];
        painter.add(Shape::convex_polygon(point, faded(tag.face.character.colour(), alpha), Stroke::NONE));
        painter.circle(centre, RADIUS, faded(NAVY, alpha * PLATE), Stroke::new(2.0_f32, faded(tag.face.character.colour(), alpha)));
        self.draw_icon(painter, tag.face, Rect::from_center_size(centre, Vec2::splat(RADIUS * 1.8)), faded(WHITE, alpha));
    }

    fn draw_icon(&self, painter: &Painter, face: Portrait, at: Rect, tint: Color32) {
        if let Some(icon) = self.faces.of(face) {
            painter.image(icon.id(), at, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), tint);
        }
    }

    /// The font whose lines are `height` tall (egui's size is the em's).
    fn font(&self, height: f32) -> FontId {
        const PROBE: f32 = 32.0;
        let line = self.ctx.fonts(|f| f.row_height(&FontId::proportional(PROBE)));
        FontId::proportional(height * PROBE / line)
    }
}

/// The word over a seeker's tag: its size against the name's, and its colour.
const LABEL_SIZE: f32 = 0.7;
const LABEL: [u8; 3] = [255, 70, 60];

/// How solid the dark plates are.
const PLATE: f32 = 200.0 / 255.0;

fn faded(colour: [u8; 3], alpha: f32) -> Color32 {
    let [r, g, b] = colour;
    Color32::from_rgba_unmultiplied(r, g, b, (alpha * 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The middle of what a tag at `at` draws, in the layout's points.
    fn drawn_at(at: [f32; 2]) -> (Pos2, Vec2) {
        let tags = NameTags::new(Path::new("nowhere"));
        show(vec![NameTag { name: "Bob".into(), face: Portrait::default(), at, distance: 0.0, lift: 0.0, role: TagRole::None }]);
        let (page, _) = tags.page([1280.0, 720.0]);
        show(Vec::new());
        let page = page.unwrap();
        let mut bounds = Rect::NOTHING;
        for primitive in page.primitives.iter() {
            if let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive {
                bounds = bounds.union(mesh.calc_bounds());
            }
        }
        (bounds.center(), page.size.into())
    }

    #[test]
    fn tags_stand_over_their_place_and_arrows_stay_on_the_picture() {
        let (centre, size) = drawn_at([0.0, 0.0]);
        assert!((centre.x - size.x / 2.0).abs() < 3.0 && centre.y < size.y / 2.0, "{centre:?} of {size:?}");
        let (centre, size) = drawn_at([10.0, 0.0]);
        assert!(centre.x > size.x * 0.9 && centre.x < size.x && (centre.y - size.y / 2.0).abs() < 1.0, "{centre:?} of {size:?}");
    }
}
