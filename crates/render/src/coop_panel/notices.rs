//! The short lines that tell the player what happened in the session, under the top of the picture.

use std::time::{Duration, Instant};

use egui::{Align2, Painter, Rect, pos2};
use sb4_look::ui::theme::Face;
use sb4_look::ui::widgets::{TEXT, faded};
use sb4_look::ui::{Cx, color, fade};

const LIFE: Duration = Duration::from_secs(5);
const FADE: Duration = Duration::from_millis(400);
const MOST: usize = 6;
const TOP: f32 = 85.0;
const LINE_HEIGHT: f32 = 44.0;
const PAD: f32 = 30.0;
const GAP: f32 = 5.0;

#[derive(Default)]
pub(super) struct Notices {
    lines: Vec<(String, Instant)>,
}

impl Notices {
    pub const fn new() -> Notices {
        Notices { lines: Vec::new() }
    }

    pub fn push(&mut self, text: &str, now: Instant) {
        self.lines.push((text.to_owned(), now));
        if self.lines.len() > MOST {
            self.lines.remove(0);
        }
    }

    /// The lines still to be shown at `now`, oldest first, and how much of each: it fades at its end.
    pub fn alive(&mut self, now: Instant) -> Vec<(String, f32)> {
        self.lines.retain(|(_, at)| now.saturating_duration_since(*at) <= LIFE);
        let left = |at: Instant| LIFE.saturating_sub(now.saturating_duration_since(at));
        self.lines.iter().map(|(text, at)| (text.clone(), (left(*at).as_secs_f32() / FADE.as_secs_f32()).min(1.0))).collect()
    }
}

/// Paints `lines` one under the other at the top of a layout `width` points across, each in the talk balloon of the menus' messages.
pub(super) fn draw(painter: &Painter, cx: &Cx, lines: &[(String, f32)], width: f32) {
    let s = cx.s;
    let mut y = TOP * s;
    for (line, alpha) in lines {
        let half = cx.theme.measure(Face::Body, line, TEXT * s) / 2.0 + PAD * s;
        let balloon = Rect::from_min_max(pos2(width / 2.0 - half, y), pos2(width / 2.0 + half, y + LINE_HEIGHT * s));
        cx.theme.game_box(painter, balloon, faded(cx.balloon_style(), *alpha));
        cx.theme.text(painter, Face::Body, balloon.center(), Align2::CENTER_CENTER, line, TEXT * s, fade(color::INK, *alpha));
        y = balloon.bottom() + GAP * s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_lives_five_seconds_and_at_most_six_are_kept() {
        let start = Instant::now();
        let texts = |alive: Vec<(String, f32)>| alive.into_iter().map(|(text, _)| text).collect::<Vec<_>>();
        let mut notices = Notices::new();
        notices.push("one", start);
        notices.push("two", start + Duration::from_secs(3));
        assert_eq!(texts(notices.alive(start + Duration::from_secs(4))), ["one", "two"]);
        assert_eq!(texts(notices.alive(start + Duration::from_millis(5500))), ["two"]);
        assert!(notices.alive(start + Duration::from_secs(9)).is_empty());
        for i in 0..8 {
            notices.push(&i.to_string(), start);
        }
        assert_eq!(texts(notices.alive(start)), ["2", "3", "4", "5", "6", "7"]);
    }

    #[test]
    fn a_line_fades_at_its_end() {
        let start = Instant::now();
        let mut notices = Notices::new();
        notices.push("one", start);
        assert_eq!(notices.alive(start + Duration::from_secs(4))[0].1, 1.0);
        assert!((notices.alive(start + Duration::from_millis(4800))[0].1 - 0.5).abs() < 0.01);
    }
}
