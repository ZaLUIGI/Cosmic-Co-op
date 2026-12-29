//! The party's part of the player list: the host's choices (sliders and drop-downs), the round's status and the Return buttons.

use egui::{Align2, Id, LayerId, Order, Rect, Ui, pos2, vec2};
use sb4_look::ui::theme::{Face, Theme};
use sb4_look::ui::widgets::{self, Kind, Rows, TEXT};
use sb4_look::ui::{Cx, color};
use sb4_settings::{PARTY_HIDE_SECS, PARTY_HIDE_STEP, PARTY_SEEK_SECS, PARTY_SEEK_STEP};

use super::Request;
use super::list::{FRAME_HEIGHT, FRAME_WIDTH, List, ROW_GAP, button_width, content};
use super::party::{PartyCommand, PartyPhase, PartyRole, PartyView, status_line};
use crate::coop_page::seconds_text;

/// Sizes at scale 1.
const WIDTH: f32 = 560.0;
const BUTTON: f32 = 28.0;
const BUTTON_GAP: f32 = 8.0;
const START_WIDTH: f32 = 210.0;
const ITEM: f32 = 38.0;
/// The share of a row's width the labels take.
const LABEL_SHARE: f32 = 0.36;
/// The seeker choices before the players: the rules, with what each does.
const RULES: [(&str, &str); 3] = [
    ("Random", "Anyone at random (not the same player twice in a row)"),
    ("First caught", "The first hider caught last round"),
    ("Last hider", "The last hider found last round (the one who stayed free longest)"),
];
const TIP_HIDE: &str = "How long the hiders have to hide (from the next round)";
const TIP_SEEK: &str = "How long the seekers have to find everyone (from the next round)";
const TIP_SEEKER: &str = "Who seeks the next round: a player, or a rule";
/// Most rows a drop-down's list has in a column.
const COLUMN_ROWS: usize = 8;
/// A tip wraps at this width.
const TIP_WIDTH: f32 = 360.0;

/// A time the host slides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Slider {
    hide: bool,
}

impl Slider {
    fn range(self) -> (std::ops::RangeInclusive<u16>, u16) {
        if self.hide { (PARTY_HIDE_SECS, PARTY_HIDE_STEP) } else { (PARTY_SEEK_SECS, PARTY_SEEK_STEP) }
    }

    /// The time at `fraction` of the way along, in whole steps.
    pub fn value(self, fraction: f32) -> u16 {
        let (range, step) = self.range();
        let (low, high) = (f32::from(*range.start()), f32::from(*range.end()));
        let steps = ((low + fraction.clamp(0.0, 1.0) * (high - low) - low) / f32::from(step)).round() as u16;
        (range.start() + steps * step).clamp(*range.start(), *range.end())
    }

    pub fn command(self, value: u16) -> PartyCommand {
        if self.hide { PartyCommand::HideTime(value) } else { PartyCommand::SeekTime(value) }
    }
}

/// A drop-down of the host's choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Combo {
    Map,
    Seeker,
}

/// Which rows the panel has.
struct Plan {
    status: bool,
    mode: bool,
    choices: bool,
    start: bool,
    round: bool,
}

impl Plan {
    fn of(view: &PartyView) -> Option<Plan> {
        let party = view.phase != PartyPhase::Off;
        (party || view.host).then(|| Plan {
            status: party,
            mode: view.host,
            choices: party && view.host,
            start: view.host && view.phase == PartyPhase::Lobby,
            round: matches!(view.phase, PartyPhase::Hide | PartyPhase::Seek) && view.me != PartyRole::None,
        })
    }
}

/// How big the panel is at scale 1.
pub(super) struct Sizes {
    pub width: f32,
    pub height: f32,
}

impl Sizes {
    /// `None` when the panel is not shown.
    pub fn measure(theme: &Theme, view: &PartyView) -> Option<Sizes> {
        let plan = Plan::of(view)?;
        let rows = f32::from(plan.mode) + 4.0 * f32::from(plan.choices) + f32::from(plan.start);
        let status = if plan.status { note_height(theme, &status_line(view)) } else { 0.0 };
        let returns = if plan.round { return_lines(theme, view).len() as f32 } else { 0.0 };
        Some(Sizes { width: WIDTH, height: FRAME_HEIGHT + status + (rows + returns) * (widgets::ROW + ROW_GAP) })
    }
}

/// How far a note of `text` moves the next row down.
fn note_height(theme: &Theme, text: &str) -> f32 {
    let lines = theme.wrap(Face::Body, text, widgets::SMALL, WIDTH - FRAME_WIDTH).len().max(1);
    22.0 + widgets::NOTE_LINE * (lines - 1) as f32 + ROW_GAP - 4.0
}

/// The Return buttons (their words and the checkpoint they go to), in the lines they take in the room the controls have.
fn return_lines(theme: &Theme, view: &PartyView) -> Vec<Vec<(String, u8)>> {
    let room = (WIDTH - FRAME_WIDTH) * (1.0 - LABEL_SHARE);
    let mut lines: Vec<Vec<(String, u8)>> = vec![Vec::new()];
    let mut used = 0.0;
    for to in 0..=view.returns.flags {
        let label = if to == 0 { "Start".to_owned() } else { format!("Checkpoint {to}") };
        let width = button_width(theme, &label) + BUTTON_GAP;
        if used + width > room && used > 0.0 {
            lines.push(Vec::new());
            used = 0.0;
        }
        used += width;
        if let Some(line) = lines.last_mut() {
            line.push((label, to));
        }
    }
    lines
}

impl List {
    /// Paints the party's panel in `rect`, and keeps its buttons. Returns the drop-down that is open and the box it hangs from.
    pub(super) fn party_window(&mut self, ui: &Ui, cx: &Cx, view: &PartyView, rect: Rect) -> Option<(Combo, Rect)> {
        let plan = Plan::of(view)?;
        self.tip = None;
        widgets::panel(ui, cx, rect);
        widgets::panel_title(ui, cx, rect, "Hide and Seek");
        let mut rows = Rows::new(content(rect, cx.s), cx.s);
        let mut open = None;
        if plan.status {
            rows.note(ui, cx, &status_line(view), color::TEXT);
        }
        if plan.mode {
            self.mode_row(ui, cx, &mut rows, view.phase != PartyPhase::Off);
        }
        if plan.choices {
            let c = &view.choices;
            self.slider_row(ui, cx, &mut rows, "Hide time", Slider { hide: true }, c.hide_secs, TIP_HIDE);
            self.slider_row(ui, cx, &mut rows, "Seek time", Slider { hide: false }, c.seek_secs, TIP_SEEK);
            let map = self.combo_row(ui, cx, &mut rows, "Map", Combo::Map, &c.map_name, None);
            let seeker = self.combo_row(ui, cx, &mut rows, "Seeker", Combo::Seeker, &c.seeker_name, Some(TIP_SEEKER));
            open = map.or(seeker);
        }
        if plan.start {
            self.start_row(ui, cx, &mut rows);
        }
        if plan.round {
            self.return_rows(ui, cx, &mut rows, view);
        }
        open
    }

    fn mode_row(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, on: bool) {
        let control = rows.labeled(ui, cx, "Mode", true);
        let labels = ["Co-op", "Hide and Seek"];
        widgets::segmented(ui, cx, control, Id::new("coop_party_mode"), &labels, Some(usize::from(on)), true);
        for (cell, mode) in widgets::segment_cells(cx, control, &labels, &[]).into_iter().zip([false, true]) {
            self.buttons.push((cell, Request::Party(PartyCommand::Mode(mode))));
        }
    }

    /// A row: its name, and a track with a knob at the time's place and the time written beside it.
    #[allow(clippy::too_many_arguments)]
    fn slider_row(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, label: &str, slider: Slider, value: u16, tip: &'static str) {
        let control = rows.labeled(ui, cx, label, true);
        let (range, step) = slider.range();
        let text = seconds_text(value);
        let mut shown = f32::from(value);
        let (low, high) = (f32::from(*range.start()), f32::from(*range.end()));
        widgets::slider(ui, cx, control, Id::new(("coop_slider", label)), &mut shown, low, high, f32::from(step), &text, true);
        let track = widgets::slider_track(cx, control, &text);
        self.sliders.push((track, slider));
        if ui.rect_contains_pointer(track) {
            self.tip = Some(tip);
        }
    }

    /// A row: its name and a box with what is chosen; it opens the list of choices. Returns the drop-down and its box when it is open.
    #[allow(clippy::too_many_arguments)]
    fn combo_row(
        &mut self,
        ui: &Ui,
        cx: &Cx,
        rows: &mut Rows,
        label: &str,
        combo: Combo,
        shown: &str,
        tip: Option<&'static str>,
    ) -> Option<(Combo, Rect)> {
        let control = rows.labeled(ui, cx, label, true);
        let open = self.open == Some(combo);
        widgets::dropdown_button(ui, cx, control, Id::new(("coop_combo", combo)), shown, open, true);
        self.toggles.push((control, combo));
        if let (false, true, Some(tip)) = (open, ui.rect_contains_pointer(control), tip) {
            self.tip = Some(tip);
        }
        open.then_some((combo, control))
    }

    fn start_row(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows) {
        let strip = rows.row(ui, cx, widgets::ROW);
        let rect = Rect::from_min_size(strip.min + vec2(8.0 * cx.s, 0.0), vec2(START_WIDTH * cx.s, strip.height()));
        widgets::button(ui, cx, rect, Id::new("coop_start"), "Start round", Kind::Primary, true);
        self.buttons.push((rect, Request::Party(PartyCommand::Start)));
    }

    /// The Return rows: where the round's start and the checkpoints touched send this player.
    fn return_rows(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, view: &PartyView) {
        let r = view.returns;
        let mut label = "Return".to_owned();
        match (view.me, r.left) {
            (PartyRole::Hider, Some(left)) => label += &format!(" ({left} left)"),
            (PartyRole::Seeker, _) if view.phase == PartyPhase::Seek && r.wait_secs > 0 => label += &format!(" ({} s)", r.wait_secs),
            _ => {}
        }
        for (i, line) in return_lines(cx.theme, view).into_iter().enumerate() {
            let control = if i == 0 {
                rows.labeled(ui, cx, &label, true)
            } else {
                let strip = rows.row(ui, cx, widgets::ROW);
                Rect::from_min_max(pos2(strip.left() + strip.width() * LABEL_SHARE, strip.top()), strip.max)
            };
            let mut x = control.left();
            for (text, to) in line {
                let width = button_width(cx.theme, &text) * cx.s;
                let rect = Rect::from_min_size(pos2(x, control.center().y - BUTTON * cx.s / 2.0), vec2(width, BUTTON * cx.s));
                widgets::button(ui, cx, rect, Id::new(("coop_return", to)), &text, Kind::Normal, true);
                self.buttons.push((rect, Request::Party(PartyCommand::Return(to))));
                x += width + BUTTON_GAP * cx.s;
            }
        }
    }

    /// Paints the open drop-down's list over the rest, and the tip of what the pointer is on.
    pub(super) fn party_finish(&mut self, ctx: &egui::Context, cx: &Cx, view: &PartyView, open: Option<(Combo, Rect)>) {
        if let Some((combo, anchor)) = open {
            self.popup(ctx, cx, view, combo, anchor);
        }
        if let Some(tip) = self.tip.take() {
            self.show_tip(ctx, cx, tip);
        }
    }

    /// The choices of an open drop-down, in columns of eight, hanging from the box `anchor`.
    fn popup(&mut self, ctx: &egui::Context, cx: &Cx, view: &PartyView, combo: Combo, anchor: Rect) {
        let s = cx.s;
        let options = self.options(view, combo);
        let columns = options.len().div_ceil(COLUMN_ROWS);
        // A line's room in the list is its words, the mark's room before them and some after.
        let widths: Vec<f32> = (0..columns)
            .map(|c| {
                options.iter().skip(c * COLUMN_ROWS).take(COLUMN_ROWS).map(|o| cx.theme.measure(Face::Body, &o.label, TEXT * s)).fold(0.0, f32::max)
                    + 56.0 * s
            })
            .collect();
        let inset = vec2(12.0 * s, 14.0 * s);
        let rows = options.len().min(COLUMN_ROWS);
        let size = vec2(widths.iter().sum::<f32>() + 2.0 * inset.x, rows as f32 * ITEM * s + 2.0 * inset.y);
        let layout = self.layout;
        let below = anchor.bottom() + 4.0 * s;
        let top = if below + size.y <= layout.y - 6.0 * s { below } else { (anchor.top() - 4.0 * s - size.y).max(6.0 * s) };
        let area = Rect::from_min_size(pos2(anchor.left().min(layout.x - 6.0 * s - size.x).max(6.0 * s), top), size);
        let id = Id::new("coop_popup");
        // A new area is laid out unseen for its first pass, so a fresh popup is shown twice.
        let passes = if ctx.memory(|m| m.area_rect(id)).is_some() { 1 } else { 2 };
        let mut shown = Vec::new();
        for _ in 0..passes {
            shown.clear();
            egui::Area::new(id).order(Order::Foreground).fixed_pos(area.min).fade_in(false).show(ctx, |ui| {
                ui.expand_to_include_rect(area);
                let mut style = cx.panel_style();
                style.rim = color::CHOSEN;
                style.top = color::PANEL_TOP;
                style.bottom = color::PANEL;
                style.corner = 16.0 * s;
                style.shadow_offset = vec2(3.0, 3.0) * s;
                cx.theme.game_box(ui.painter(), area, style);
                let mut x = area.left() + inset.x;
                for (c, width) in widths.iter().enumerate() {
                    for (i, option) in options.iter().skip(c * COLUMN_ROWS).take(COLUMN_ROWS).enumerate() {
                        let rect = Rect::from_min_size(pos2(x, area.top() + inset.y + i as f32 * ITEM * s), vec2(*width, ITEM * s));
                        widgets::list_item(ui, cx, rect, Id::new(("coop_item", combo, c, i)), &option.label, option.chosen, false);
                        if let (true, Some(tip)) = (ui.rect_contains_pointer(rect), option.tip) {
                            self.tip = Some(tip);
                        }
                        shown.push((rect, option.request));
                    }
                    x += width;
                }
            });
        }
        self.buttons.extend(shown);
        self.popup_area = Some(area);
    }

    fn options(&self, view: &PartyView, combo: Combo) -> Vec<Choice> {
        let c = &view.choices;
        match combo {
            Combo::Map => (0..=c.map_names.len() as u8)
                .map(|map| Choice {
                    label: if map == 0 { "Random".to_owned() } else { map_label(view, map) },
                    request: Request::Party(PartyCommand::Map(map)),
                    chosen: c.map == map,
                    tip: None,
                })
                .collect(),
            Combo::Seeker => {
                let rules = RULES.iter().enumerate().map(|(i, (name, tip))| Choice {
                    label: (*name).to_owned(),
                    request: Request::Party(SeekerChoice::Rule(i as u8).command()),
                    chosen: c.seeker.is_none() && c.next == i as u8,
                    tip: Some(*tip),
                });
                let players = view.players.iter().map(|p| Choice {
                    label: p.name.clone(),
                    request: Request::Party(SeekerChoice::Player(p.id).command()),
                    chosen: c.seeker == Some(p.id),
                    tip: None,
                });
                rules.chain(players).collect()
            }
        }
    }

    /// A tip in a balloon by the pointer.
    fn show_tip(&self, ctx: &egui::Context, cx: &Cx, text: &str) {
        let Some(pointer) = ctx.pointer_hover_pos() else { return };
        let s = cx.s;
        let size = widgets::SMALL * s;
        let lines = cx.theme.wrap(Face::Body, text, size, TIP_WIDTH * s);
        let widest = lines.iter().map(|line| cx.theme.measure(Face::Body, line, size)).fold(0.0, f32::max);
        let line = widgets::NOTE_LINE * s;
        let box_size = vec2(widest + 40.0 * s, line * lines.len() as f32 + 24.0 * s);
        let at = pos2((pointer.x + 14.0 * s).min(self.layout.x - box_size.x), (pointer.y + 18.0 * s).min(self.layout.y - box_size.y));
        let rect = Rect::from_min_size(at, box_size);
        let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("coop_tip")));
        cx.theme.game_box(&painter, rect, cx.balloon_style());
        for (i, text) in lines.iter().enumerate() {
            let middle = pos2(rect.left() + 20.0 * s, rect.top() + 12.0 * s + line * (i as f32 + 0.5));
            cx.theme.text(&painter, Face::Body, middle, Align2::LEFT_CENTER, text, size, color::INK);
        }
    }
}

/// A map's name, from the choices' own.
fn map_label(view: &PartyView, map: u8) -> String {
    view.choices.map_names.get(usize::from(map) - 1).cloned().unwrap_or_else(|| format!("Map {map}"))
}

/// One line of a drop-down's list.
struct Choice {
    label: String,
    request: Request,
    chosen: bool,
    tip: Option<&'static str>,
}

/// Who can seek next, as the Seeker drop-down lists them: the rules, then the players.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SeekerChoice {
    Rule(u8),
    Player(u8),
}

impl SeekerChoice {
    fn command(self) -> PartyCommand {
        match self {
            SeekerChoice::Rule(rule) => PartyCommand::Next(rule),
            SeekerChoice::Player(id) => PartyCommand::Seeker(Some(id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::party::PartyPlayer;
    use super::*;

    #[test]
    fn a_slider_gives_whole_steps_inside_its_range() {
        let hide = Slider { hide: true };
        assert_eq!(hide.value(0.0), 10);
        assert_eq!(hide.value(1.0), 120);
        assert_eq!(hide.value(0.5), 65);
        assert_eq!(hide.value(-3.0), 10);
        assert_eq!(hide.value(9.0), 120);
        let seek = Slider { hide: false };
        assert_eq!(seek.value(0.0), 60);
        assert_eq!(seek.value(1.0), 900);
        assert_eq!(seek.value(0.5) % 30, 0);
    }

    #[test]
    fn the_seeker_choices_are_the_rules_then_the_players() {
        let view = PartyView {
            players: vec![PartyPlayer { id: 4, name: "Ann".into(), ..PartyPlayer::default() }],
            choices: super::super::party::PartyChoices { next: 1, ..Default::default() },
            ..PartyView::default()
        };
        let options = List::new().options(&view, Combo::Seeker);
        let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["Random", "First caught", "Last hider", "Ann"]);
        assert_eq!(options.iter().position(|o| o.chosen), Some(1));
        assert_eq!(options[3].request, Request::Party(PartyCommand::Seeker(Some(4))));
    }

    #[test]
    fn the_map_choices_start_with_random() {
        let mut view = PartyView::default();
        view.choices.map_names = vec!["Starshine Beach".into(), "Fluffy Bluff".into()];
        view.choices.map = 2;
        let options = List::new().options(&view, Combo::Map);
        assert_eq!(options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["Random", "Starshine Beach", "Fluffy Bluff"]);
        assert_eq!(options.iter().position(|o| o.chosen), Some(2));
    }

    #[test]
    fn only_a_host_or_a_party_has_the_panel() {
        let mut view = PartyView::default();
        assert!(Plan::of(&view).is_none());
        view.host = true;
        let plan = Plan::of(&view).unwrap();
        assert!(plan.mode && !plan.choices && !plan.status);
        view.phase = PartyPhase::Lobby;
        let plan = Plan::of(&view).unwrap();
        assert!(plan.choices && plan.start && plan.status && !plan.round);
        view.host = false;
        view.phase = PartyPhase::Seek;
        view.me = PartyRole::Hider;
        let plan = Plan::of(&view).unwrap();
        assert!(plan.round && !plan.mode && !plan.choices);
    }
}
