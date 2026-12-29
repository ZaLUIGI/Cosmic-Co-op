//! The race for Power Stars: when stars are not shared, each player's count on the right of the picture, the most stars first.

use egui::epaint::PathStroke;
use egui::{Align2, Color32, Pos2, Rect, Shape, pos2, vec2};
use sb4_look::ui::theme::{Face, Pic};
use sb4_look::ui::{Cx, fade};
use sb4_settings::Portrait;

use crate::faces::Faces;

use super::UNIT_UV;

/// Sizes at scale 1.
const TEXT: f32 = 20.0;
const ROW: f32 = 36.0;
const PAD: f32 = 16.0;
const ICON: f32 = 28.0;
const STAR: f32 = 24.0;
const EDGE: f32 = 12.0;
const POINTS: usize = 5;
const YELLOW: Color32 = Color32::from_rgb(255, 214, 40);

/// One player in the race.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Racer {
    pub name: String,
    pub face: Portrait,
    pub stars: u16,
    pub you: bool,
}

/// The racers with the most stars first; players with as many stars keep their order.
fn ranked(racers: &[Racer]) -> Vec<&Racer> {
    let mut rows: Vec<&Racer> = racers.iter().collect();
    rows.sort_by(|a, b| b.stars.cmp(&a.stars));
    rows
}

/// The outline of a star of five points, tip up, around `centre`.
fn star(centre: Pos2, radius: f32) -> Vec<Pos2> {
    (0..POINTS * 2)
        .map(|i| {
            let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / POINTS as f32;
            let reach = if i % 2 == 1 { radius * 0.45 } else { radius };
            centre + vec2(angle.cos(), angle.sin()) * reach
        })
        .collect()
}

/// Paints the board on a layout, in the middle of its right edge. Nothing is painted for no racers.
pub(super) fn draw(ctx: &egui::Context, cx: &Cx, racers: &[Racer], layout: egui::Vec2, faces: &Faces) {
    if racers.is_empty() {
        return;
    }
    let (s, theme) = (cx.s, cx.theme);
    let painter = ctx.layer_painter(egui::LayerId::background());
    let rows = ranked(racers);
    let count_width = theme.measure(Face::Body, "000", TEXT);
    let name_width = rows.iter().map(|r| theme.measure(Face::Body, &r.name, TEXT)).fold(0.0, f32::max);
    let width = (PAD * 4.0 + ICON + name_width + STAR + count_width) * s;
    let height = (rows.len() as f32 * ROW + PAD * 2.0) * s;
    let plate = Rect::from_min_size(pos2(layout.x - width - EDGE * s, layout.y / 2.0 - height / 2.0), vec2(width, height));
    theme.game_box(&painter, plate, cx.panel_style());
    for (i, racer) in rows.iter().enumerate() {
        let top = plate.top() + (PAD + i as f32 * ROW) * s;
        let middle = top + ROW * s / 2.0;
        if racer.you {
            let band = Rect::from_min_max(pos2(plate.left() + 8.0 * s, top), pos2(plate.right() - 8.0 * s, top + ROW * s));
            theme.game_box(&painter, band, cx.plate_style(fade(Color32::WHITE, 0.24), 10.0 * s));
        }
        let head = Rect::from_center_size(pos2(plate.left() + (PAD + ICON / 2.0) * s, middle), vec2(ICON, ICON) * s);
        match faces.of(racer.face) {
            Some(icon) => painter.image(icon.id(), head, UNIT_UV, Color32::WHITE),
            None => painter.circle_filled(head.center(), ICON * 0.4 * s, super::see_through(racer.face.character.colour(), 255)),
        };
        let name_at = pos2(plate.left() + (PAD * 2.0 + ICON) * s, middle);
        theme.text(&painter, Face::Body, name_at, Align2::LEFT_CENTER, &racer.name, TEXT * s, Color32::WHITE);
        let mark = Rect::from_center_size(pos2(plate.right() - (PAD + count_width + STAR / 2.0) * s - 4.0 * s, middle), vec2(STAR, STAR) * s);
        if theme.pic(&painter, Pic::PowerStar, mark, Color32::WHITE, false).is_none() {
            painter.add(Shape::convex_polygon(star(mark.center(), STAR * s / 2.0), YELLOW, PathStroke::NONE));
        }
        let count_at = pos2(plate.right() - PAD * s, middle);
        theme.text(&painter, Face::Body, count_at, Align2::RIGHT_CENTER, &racer.stars.to_string(), TEXT * s, Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn racer(name: &str, stars: u16) -> Racer {
        Racer { name: name.into(), stars, ..Racer::default() }
    }

    fn names(rows: Vec<&Racer>) -> Vec<&str> {
        rows.into_iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn the_most_stars_come_first_and_ties_keep_their_order() {
        let racers = [racer("a", 2), racer("b", 5), racer("c", 2), racer("d", 5), racer("e", 0)];
        assert_eq!(names(ranked(&racers)), ["b", "d", "a", "c", "e"]);
    }

    #[test]
    fn a_star_has_ten_points_with_its_tip_up() {
        let points = star(pos2(10.0, 10.0), 7.0);
        assert_eq!(points.len(), 10);
        assert!((points[0].x - 10.0).abs() < 1e-4 && (points[0].y - 3.0).abs() < 1e-4);
        assert!((points[1] - pos2(10.0, 10.0)).length() < 7.0 * 0.45 + 1e-4);
    }
}
