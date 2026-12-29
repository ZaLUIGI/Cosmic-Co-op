//! The controls on a phone's touch screen, drawn over the finished picture: rings to put a
//! thumb on, with the game's own pictures of the Wii Remote's and Nunchuk's buttons in them.
//! What they do is `sb4_input::touch`'s.

use egui::{Color32, Pos2, Rect, Rounding, Shape, Stroke, pos2, vec2};
use sb4_input::button;
use sb4_input::touch::{Control, Held, Place, Scene};
use sb4_look::prompts::Wii;
use sb4_look::ui::theme::Theme;
use std::f32::consts::TAU;

/// The controls as they are to be shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub places: [Place; Control::COUNT],
    pub scene: Scene,
    /// What the fingers on them hold.
    pub held: Held,
    /// How well they are seen, 0 to 1.
    pub opacity: f32,
    /// The screen's size in points, and its pixels to each.
    pub size: [f32; 2],
    pub pixels_per_point: f32,
}

/// The game's picture of a control, if it has one. The settings menu's is the Home button's, whose place on the
/// console it has.
fn picture(control: Control) -> Option<char> {
    Some(match control {
        Control::Stick => Wii::Stick.glyph(),
        Control::Cross => Wii::Dpad.glyph(),
        Control::A => Wii::A.glyph(),
        Control::B => Wii::B.glyph(),
        Control::Z => Wii::Z.glyph(),
        Control::C => Wii::C.glyph(),
        Control::Spin => Wii::Remote.glyph(),
        Control::Plus => Wii::Plus.glyph(),
        Control::Minus => Wii::Minus.glyph(),
        Control::Menu => HOME,
        Control::PowerUps | Control::Players | Control::Chat => return None,
    })
}

/// The pictures of the controls the game has none for, `size` points high: a star, two people and
/// a speech bubble.
fn draw_picture(painter: &egui::Painter, control: Control, at: Pos2, size: f32, colour: Color32) {
    let half = size * 0.5;
    match control {
        Control::PowerUps => {
            let point = |i: usize| {
                let (angle, long) = (i as f32 * TAU / 10.0, if i % 2 == 0 { half } else { half * 0.45 });
                at + vec2(angle.sin(), -angle.cos()) * long
            };
            // (In triangles from the middle: egui fills only shapes with no dents.)
            for i in 0..10 {
                painter.add(Shape::convex_polygon(vec![at, point(i), point((i + 1) % 10)], colour, Stroke::NONE));
            }
        }
        Control::Players => {
            for (x, scale) in [(-0.45, 1.0), (0.5, 0.8)] {
                let middle = at + vec2(x * half, 0.0);
                painter.circle_filled(middle - vec2(0.0, half * 0.4 * scale), half * 0.36 * scale, colour);
                let body = Rect::from_center_size(middle + vec2(0.0, half * 0.45 * scale), vec2(half * 0.95, half * 0.7) * scale);
                painter.rect_filled(body, Rounding::same(half * 0.3), colour);
            }
        }
        Control::Chat => {
            painter.rect_filled(Rect::from_center_size(at - vec2(0.0, half * 0.12), vec2(size, size * 0.68)), Rounding::same(half * 0.35), colour);
            let tail = [vec2(-0.45, 0.45), vec2(0.05, 0.45), vec2(-0.45, 0.95)].map(|v| at + v * half);
            painter.add(Shape::convex_polygon(tail.to_vec(), colour, Stroke::NONE));
        }
        _ => {}
    }
}

/// The Home button in the game's picture font (which its text does not use: see
/// [`Wii::SecondB`]).
const HOME: char = 'F';

/// White, seen `alpha` well.
fn white(alpha: f32) -> Color32 {
    Color32::from_white_alpha((alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}

pub fn draw(ctx: &egui::Context, theme: &Theme, shown: &Shown) {
    let painter = ctx.layer_painter(egui::LayerId::background());
    let opacity = shown.opacity.clamp(0.0, 1.0);
    let ring = |at: Pos2, radius: f32, held: bool| {
        // Dark under a light rim, to be seen over snow as over space; lit while it is held.
        let fill = if held { white(0.45 * opacity) } else { Color32::from_black_alpha((0.4 * opacity * 255.0) as u8) };
        painter.circle_filled(at, radius, fill);
        painter.circle_stroke(at, radius - 1.0, Stroke::new(if held { 2.5_f32 } else { 1.75 }, white(if held { opacity } else { 0.75 * opacity })));
    };
    for place in shown.places.iter().filter(|place| shown.scene.has(place.control)) {
        let (at, radius) = (pos2(place.centre[0], place.centre[1]), place.radius);
        let icon = |at: Pos2, height: f32| {
            let colour = white(0.35 + 0.65 * opacity);
            match picture(place.control) {
                Some(glyph) => {
                    let _ = theme.icon(&painter, glyph, Rect::from_center_size(at, vec2(height, height)), colour);
                }
                None => draw_picture(&painter, place.control, at, height * 0.85, colour),
            }
        };
        match place.control {
            Control::Stick => {
                let [x, y] = shown.held.stick;
                let pushed = x != 0.0 || y != 0.0;
                ring(at, radius, false);
                let knob = at + vec2(x, -y) * radius * 0.55;
                ring(knob, radius * 0.45, pushed);
                icon(knob, radius * 0.62);
            }
            Control::Cross => {
                ring(at, radius, false);
                icon(at, radius * 1.25);
                for (arm, way) in [(button::UP, vec2(0.0, -1.0)), (button::DOWN, vec2(0.0, 1.0)), (button::LEFT, vec2(-1.0, 0.0)), (button::RIGHT, vec2(1.0, 0.0))] {
                    if shown.held.buttons & arm != 0 {
                        painter.circle_filled(at + way * radius * 0.72, radius * 0.24, white(0.9 * opacity));
                    }
                }
            }
            control => {
                let held = shown.held.buttons & control.button() != 0 || control == Control::Spin && shown.held.shake;
                ring(at, radius, held);
                icon(at, radius * if control == Control::Spin { 1.4 } else { 1.15 });
            }
        }
    }
}
