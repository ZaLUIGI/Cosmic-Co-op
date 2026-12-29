//! A party on the picture, in the settings menu's look: the clock, the blind seekers' screen, the result of a round and the board
//! of points.

use std::time::Duration;

use egui::{Align2, Color32, Id, LayerId, Pos2, Rect, Ui, UiBuilder, Vec2, pos2, vec2};
use sb4_look::ui::theme::{Face, Ink};
use sb4_look::ui::{Cx, color, fade};

use crate::faces::Faces;

use super::look;
use super::party::{PartyPhase, PartyRole, PartyView};
use super::party_board::board_of;
use super::party_clock::{GROWTH, clock_text, growth};

/// The board comes after the result has had this long, and fades in over the next.
const BOARD_AFTER: Duration = Duration::from_millis(1300);
const BOARD_FADE: Duration = Duration::from_millis(300);
/// The result grows to its size in this long.
const RESULT_POP: f32 = 0.35;
/// Sizes at scale 1.
const CLOCK: f32 = 40.0;
const CLOCK_TOP: f32 = 10.0;
const LINE: f32 = 17.0;
const MESSAGE: f32 = 22.0;
const RESULT: f32 = 84.0;
/// A seeker waiting for the hiders sees this, and the clock three times as big.
const BLIND: Color32 = Color32::from_rgb(0, 0, 8);
const BLIND_CLOCK: f32 = 3.0;
const BLIND_MESSAGE: f32 = 46.0;
const HIDERS_HIDING: &str = "Hiders are hiding...";
/// Where the pieces stand, as parts of the picture's height.
const BLIND_CLOCK_AT: f32 = 0.4;
const BLIND_MESSAGE_AT: f32 = 0.62;
const RESULT_AT: f32 = 0.24;
const BOARD_AT: f32 = 0.36;
const BOARD_MARGIN: f32 = 8.0;

/// What the party is doing at this moment.
pub(super) struct Frame<'a> {
    pub view: &'a PartyView,
    /// The time left of the phase.
    pub left_ms: u32,
    /// How long the round's result has been up.
    pub ended: Option<Duration>,
    /// The pause menu or the player list is up, and the clock stays off it.
    pub covered: bool,
    pub layout: Vec2,
}

/// The party's screens, which know when the phase they show began.
#[derive(Default)]
pub(super) struct Hud {
    /// The phase and round on show, and how long that phase was when it began.
    phase: Option<(PartyPhase, u16)>,
    phase_ms: f32,
}

impl Hud {
    pub fn draw(&mut self, ctx: &egui::Context, cx: &Cx, frame: &Frame, faces: &Faces) {
        let view = frame.view;
        if self.phase != Some((view.phase, view.round)) {
            self.phase = Some((view.phase, view.round));
            self.phase_ms = frame.left_ms as f32;
        }
        let area = Rect::from_min_size(Pos2::ZERO, frame.layout);
        let mut ui = Ui::new(ctx.clone(), LayerId::background(), Id::new("coop_party"), UiBuilder::new().max_rect(area));
        let middle = frame.layout.x / 2.0;
        match view.phase {
            PartyPhase::Off => {}
            PartyPhase::Lobby => {
                let text = if view.host {
                    format!("Hide and Seek ({}): hold Tab and press Start round", view.choices.map_name)
                } else {
                    "Hide and Seek: waiting for the host to start a round".to_owned()
                };
                balloon(&ui, cx, pos2(middle, (CLOCK_TOP + LINE) * cx.s), &text, LINE * cx.s);
            }
            PartyPhase::Loading => balloon(&ui, cx, area.center(), &format!("Loading {}...", view.round_map), MESSAGE * cx.s),
            PartyPhase::Hide | PartyPhase::Seek => self.playing(&ui, cx, frame),
            PartyPhase::End => {
                let ended = frame.ended.unwrap_or_default();
                if let Some((words, won)) = &view.result {
                    result(&ui, cx, words, *won, ended, frame.layout);
                }
                if let Some(since) = ended.checked_sub(BOARD_AFTER) {
                    ui.set_opacity((since.as_secs_f32() / BOARD_FADE.as_secs_f32()).min(1.0));
                    board(&ui, cx, view, frame.layout, faces);
                }
            }
        }
    }

    fn playing(&self, ui: &Ui, cx: &Cx, frame: &Frame) {
        let (s, view, layout) = (cx.s, frame.view, frame.layout);
        let clock = clock_text(frame.left_ms);
        if view.phase == PartyPhase::Hide && view.me == PartyRole::Seeker && !view.watching {
            ui.painter().rect_filled(Rect::from_min_size(Pos2::ZERO, layout), 0.0, BLIND);
            let at = pos2(layout.x / 2.0, layout.y * BLIND_CLOCK_AT);
            cx.theme.text_ink(ui.painter(), Face::Title, at, Align2::CENTER_CENTER, &clock, CLOCK * BLIND_CLOCK * s, cx.white_ink());
            let at = pos2(layout.x / 2.0, layout.y * BLIND_MESSAGE_AT);
            cx.theme.text_ink(ui.painter(), Face::Title, at, Align2::CENTER_CENTER, HIDERS_HIDING, BLIND_MESSAGE * s, cx.gold_ink());
            return;
        }
        let mut below = CLOCK_TOP * s;
        if !frame.covered {
            let growth = growth(frame.left_ms as f32, self.phase_ms);
            let size = CLOCK * s * (1.0 + GROWTH * growth.grow);
            let width = cx.theme.measure(Face::Title, "00:00", size) + 64.0 * s;
            let window = Rect::from_min_size(pos2((layout.x - width) / 2.0, below), vec2(width, size + 22.0 * s));
            let mut style = cx.panel_style();
            style.corner = 16.0 * s;
            if growth.last {
                (style.top, style.bottom) = (color::ORANGE_DEEP, color::ORANGE_DEEP);
            }
            cx.theme.game_box(ui.painter(), window, style);
            cx.theme.text_ink(ui.painter(), Face::Title, window.center(), Align2::CENTER_CENTER, &clock, size, cx.white_ink());
            below = window.bottom();
        }
        let hiding = view.phase == PartyPhase::Hide;
        let ink = if hiding { color::GOOD } else { color::ORANGE_DEEP };
        plate(ui, cx, pos2(layout.x / 2.0, below + 8.0 * s), &info_line(view), LINE * s, ink);
    }
}

/// What is on, whose side this player is on, and how many hiders are left.
fn info_line(view: &PartyView) -> String {
    let hiders = view.players.iter().filter(|p| p.role == PartyRole::Hider).count();
    let side = match (view.watching, view.me) {
        (true, _) | (_, PartyRole::None) => "Watching",
        (_, PartyRole::Seeker) => "You seek",
        _ => "You hide",
    };
    let phase = if view.phase == PartyPhase::Hide { "HIDE" } else { "SEEK" };
    format!("{phase}   {side}   Hiders left: {hiders}")
}

/// The game's talk balloon round `text`, centred on `centre`, as its messages are shown.
fn balloon(ui: &Ui, cx: &Cx, centre: Pos2, text: &str, size: f32) {
    let s = cx.s;
    let width = cx.theme.measure(Face::Body, text, size) + 72.0 * s;
    let rect = Rect::from_center_size(centre, vec2(width, size + 30.0 * s));
    cx.theme.game_box(ui.painter(), rect, cx.balloon_style());
    cx.theme.text(ui.painter(), Face::Body, rect.center(), Align2::CENTER_CENTER, text, size, color::INK);
}

/// A name plate round `text`, hanging by its top middle from `top`.
fn plate(ui: &Ui, cx: &Cx, top: Pos2, text: &str, size: f32, ink: Color32) {
    let width = cx.theme.measure(Face::Body, text, size) + 40.0 * cx.s;
    let rect = Rect::from_min_size(pos2(top.x - width / 2.0, top.y), vec2(width, size + 16.0 * cx.s));
    cx.theme.game_box(ui.painter(), rect, cx.field_style(false));
    cx.theme.text(ui.painter(), Face::Body, rect.center(), Align2::CENTER_CENTER, text, size, ink);
}

fn faded(ink: Ink, alpha: f32) -> Ink {
    Ink { top: fade(ink.top, alpha), bottom: fade(ink.bottom, alpha), outline: fade(ink.outline, alpha), shadow: fade(ink.shadow, alpha), ..ink }
}

/// "SEEKERS WIN!" and the like, in gold for the side that won, growing into place.
fn result(ui: &Ui, cx: &Cx, words: &str, won: bool, ended: Duration, layout: Vec2) {
    let s = cx.s;
    let grown = (ended.as_secs_f32() / RESULT_POP).min(1.0);
    let size = RESULT * s * (0.6 + 0.4 * (1.0 - (1.0 - grown).powi(3)));
    let ink = if won {
        cx.gold_ink()
    } else {
        Ink::gradient(Color32::from_rgb(214, 196, 255), Color32::from_rgb(150, 120, 230))
            .outlined(color::INK, 1.6 * s)
            .shadowed(Color32::from_black_alpha(120))
    };
    let room = layout.x * 0.92;
    let width = cx.theme.measure(Face::Title, words, size);
    let size = if width > room { size * room / width } else { size };
    let at = pos2(layout.x / 2.0, layout.y * RESULT_AT);
    cx.theme.text_ink(ui.painter(), Face::Title, at, Align2::CENTER_CENTER, words, size, faded(ink, (grown * 2.0).min(1.0)));
}

/// The board of the round's points, smaller than the settings menu's scale when it would not fit the picture.
fn board(ui: &Ui, cx: &Cx, view: &PartyView, layout: Vec2, faces: &Faces) {
    let board = board_of(view);
    let sizes = board.measure(cx.theme, !faces.is_empty());
    let top = layout.y * BOARD_AT;
    let s = cx.s.min((layout.y - top - BOARD_MARGIN) / sizes.height).min((layout.x - 2.0 * BOARD_MARGIN) / sizes.width);
    let rect = Rect::from_min_size(pos2((layout.x - sizes.width * s) / 2.0, top), vec2(sizes.width, sizes.height) * s);
    board.draw(ui, &look::cx(cx.theme, s, cx.time), rect, &sizes, faces);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coop_panel::party::PartyPlayer;

    fn player(role: PartyRole) -> PartyPlayer {
        PartyPlayer { role, ..PartyPlayer::default() }
    }

    #[test]
    fn the_line_says_what_is_on_whose_side_you_are_on_and_how_many_hide() {
        let mut view = PartyView {
            phase: PartyPhase::Hide,
            me: PartyRole::Hider,
            players: vec![player(PartyRole::Hider), player(PartyRole::Hider), player(PartyRole::Seeker)],
            ..PartyView::default()
        };
        assert_eq!(info_line(&view), "HIDE   You hide   Hiders left: 2");
        view.phase = PartyPhase::Seek;
        view.me = PartyRole::Seeker;
        assert_eq!(info_line(&view), "SEEK   You seek   Hiders left: 2");
        view.watching = true;
        assert_eq!(info_line(&view), "SEEK   Watching   Hiders left: 2");
    }
}
