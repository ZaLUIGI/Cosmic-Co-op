//! The board a round ends on: the players by points, with how each did, in a window of the settings menu's look.

use egui::{Color32, Rect, Ui, Vec2, pos2, vec2};
use sb4_look::ui::theme::{Face, Pic, Theme};
use sb4_look::ui::widgets::{self, Rows};
use sb4_look::ui::{Cx, color};
use sb4_settings::Portrait;

use crate::faces::Faces;

use super::UNIT_UV;
use super::list::{COLUMN_GAP, FRAME_HEIGHT, FRAME_WIDTH, ROW_GAP, content};
use super::party::{PartyView, ranked, round_text};

/// Sizes at scale 1.
const ROW: f32 = 26.0;
const HEADER: f32 = 22.0;
const HEAD: f32 = 22.0;
const NUMBER: f32 = 56.0;
/// The wording of how points come.
const LEGEND: &str = "Catch +3  \u{b7}  Every 30 s free +1  \u{b7}  Never caught +5";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub name: String,
    pub face: Portrait,
    /// How the round went for them.
    pub result: String,
    pub seeker: bool,
    pub gain: u32,
    pub total: u32,
    pub you: bool,
    pub leader: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Board {
    pub title: String,
    /// Best first.
    pub rows: Vec<Row>,
}

/// The board for a round's end: the players by points, with how each did.
pub(super) fn board_of(view: &PartyView) -> Board {
    let players = ranked(&view.players);
    let best = players.first().map_or(0, |p| p.score);
    let rows = players.iter().map(|p| Row {
        name: p.name.clone(),
        face: p.face,
        result: round_text(p),
        seeker: p.free_secs == 0,
        gain: u32::from(p.gain),
        total: u32::from(p.score),
        you: p.you,
        leader: best > 0 && p.score == best,
    });
    Board { title: format!("Round {} \u{b7} {}", view.round, view.round_map), rows: rows.collect() }
}

/// How big the board is at scale 1: the room its columns take, and the window round them.
pub(super) struct Sizes {
    /// The player, the part they played, how it went, the points of the round and the total.
    columns: [f32; 5],
    pub width: f32,
    pub height: f32,
}

impl Board {
    pub fn measure(&self, theme: &Theme, icon: bool) -> Sizes {
        let text = |text: &str, size: f32| theme.measure(Face::Body, text, size);
        let mut columns = [0.0, text("Seeker", widgets::SMALL), text("This round", widgets::SMALL), NUMBER, NUMBER];
        columns[0] = text("Player", widgets::SMALL);
        for row in &self.rows {
            let lead = if icon { HEAD + 8.0 } else { 0.0 };
            columns[0] = columns[0].max(lead + text(&row.name, widgets::TEXT));
            columns[2] = columns[2].max(text(&row.result, widgets::SMALL));
        }
        let table = columns.iter().sum::<f32>() + COLUMN_GAP * 4.0;
        // The foot's line has seven tenths of the window's width.
        let width = (table + FRAME_WIDTH).max(text(LEGEND, widgets::TEXT) / 0.7);
        Sizes { columns, width, height: FRAME_HEIGHT + HEADER + ROW_GAP + self.rows.len() as f32 * (ROW + ROW_GAP) }
    }

    /// Paints the board in `rect`, which is `sizes` at the scale of `cx`.
    pub fn draw(&self, ui: &Ui, cx: &Cx, rect: Rect, sizes: &Sizes, faces: &Faces) {
        let s = cx.s;
        widgets::panel(ui, cx, rect);
        widgets::panel_title(ui, cx, rect, &self.title);
        widgets::panel_foot(ui, cx, rect, LEGEND);
        let mut grid = Rows::new(content(rect, s), s);
        let cell = |strip: Rect, column: usize| {
            let at = strip.left() + sizes.columns[..column].iter().map(|w| w + COLUMN_GAP).sum::<f32>() * s;
            Rect::from_min_size(pos2(at, strip.top()), vec2(sizes.columns[column] * s + 1.0, strip.height()))
        };
        let header = grid.strip(HEADER);
        for (column, text) in [(0, "Player"), (2, "This round")] {
            widgets::left_text(ui, cx, cell(header, column), text, widgets::SMALL * s, color::DIM);
        }
        for (column, text) in [(3, "Points"), (4, "Total")] {
            widgets::centered_text(ui, cx, cell(header, column), text, widgets::SMALL * s, color::DIM);
        }
        for row in &self.rows {
            let strip = grid.row(ui, cx, ROW);
            if row.you {
                widgets::focus_band(ui, cx, strip.expand2(vec2(12.0 * s, 3.0 * s)));
            }
            self.draw_row(ui, cx, row, strip, &cell, faces);
        }
    }

    fn draw_row(&self, ui: &Ui, cx: &Cx, row: &Row, strip: Rect, cell: &impl Fn(Rect, usize) -> Rect, faces: &Faces) {
        let s = cx.s;
        let mut name = cell(strip, 0);
        if let Some(icon) = faces.of(row.face) {
            let head = Rect::from_center_size(pos2(name.left() + HEAD * s / 2.0, strip.center().y), Vec2::splat(HEAD * s));
            ui.painter().image(icon.id(), head, UNIT_UV, Color32::WHITE);
            name.min.x += (HEAD + 8.0) * s;
        }
        let ink = if row.leader { color::ORANGE_DEEP } else { color::TEXT };
        widgets::left_text(ui, cx, name, &row.name, widgets::TEXT * s, ink);
        let (role, colour) = if row.seeker { ("Seeker", color::ORANGE_DEEP) } else { ("Hider", color::GOOD) };
        widgets::left_text(ui, cx, cell(strip, 1), role, widgets::SMALL * s, colour);
        widgets::left_text(ui, cx, cell(strip, 2), &row.result, widgets::SMALL * s, color::DIM);
        widgets::centered_text(ui, cx, cell(strip, 3), &format!("+{}", row.gain), widgets::TEXT * s, color::TEXT);
        let total = cell(strip, 4);
        widgets::centered_text(ui, cx, total, &row.total.to_string(), widgets::TEXT * s, ink);
        if row.leader {
            let star = Rect::from_center_size(pos2(total.left() + 4.0 * s, strip.center().y), Vec2::splat(ROW * s * 0.8));
            cx.theme.pic(ui.painter(), Pic::PowerStar, star, Color32::WHITE, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coop_panel::party::PartyPlayer;

    fn player(name: &str, score: u16, free_secs: u16, you: bool) -> PartyPlayer {
        PartyPlayer { name: name.to_owned(), score, free_secs, you, gain: 3, catches: 1, ..PartyPlayer::default() }
    }

    #[test]
    fn the_board_lists_the_players_by_points_and_marks_the_leader_and_the_viewer() {
        let view = PartyView {
            round: 2,
            round_map: "Fluffy Bluff".into(),
            players: vec![player("A", 5, 0, false), player("B", 9, 0xFFFF, true), player("C", 9, 40, false)],
            ..PartyView::default()
        };
        let board = board_of(&view);
        assert_eq!(board.title, "Round 2 \u{b7} Fluffy Bluff");
        let names: Vec<_> = board.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["B", "C", "A"]);
        assert!(board.rows[0].leader && board.rows[1].leader && !board.rows[2].leader);
        assert!(board.rows[0].you && !board.rows[1].you);
        assert_eq!(board.rows[0].result, "never caught!");
        assert!(board.rows[2].seeker && !board.rows[0].seeker);
    }

    #[test]
    fn nobody_leads_a_board_of_no_points() {
        let view = PartyView { players: vec![player("A", 0, 0, false)], ..PartyView::default() };
        assert!(!board_of(&view).rows[0].leader);
    }
}
