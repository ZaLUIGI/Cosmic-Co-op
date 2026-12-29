//! The player list, shown while its key is held: who is in the session, where, how far away, and
//! the buttons to go to them or watch them. It is drawn as the settings menu draws its pages. The
//! mouse is read here by hand: the places of the buttons are kept for the window, which has to
//! tell at once whether a click is for the list.

use egui::{Color32, Id, Rect, Ui, Vec2, pos2, vec2};
use sb4_look::page;
use sb4_look::ui::theme::{Face, Theme};
use sb4_look::ui::widgets::{self, Kind, Rows};
use sb4_look::ui::{Cx, color};
use sb4_settings::Portrait;

use crate::faces::Faces;

use super::party::PartyView;
use super::party_list::{self, Combo, Slider};
use super::{Player, Request, UNIT_UV, look, point};
use crate::coop_page::Room;

/// Sizes at scale 1.
const ROW: f32 = 34.0;
const BUTTON: f32 = 28.0;
const HEAD: f32 = 26.0;
pub(super) const COLUMN_GAP: f32 = 14.0;
pub(super) const TOP: f32 = 56.0;
const MARGIN: f32 = 10.0;
const PANEL_GAP: f32 = 14.0;
/// What a window's frame takes of its width and height beside its rows.
pub(super) const FRAME_WIDTH: f32 = 64.0;
pub(super) const FRAME_HEIGHT: f32 = 124.0;
const INSET: f32 = 14.0;
/// The gap a row leaves under itself.
pub(super) const ROW_GAP: f32 = 8.0;

#[derive(Default)]
pub(super) struct List {
    pub held: bool,
    /// The buttons that can be pressed, the topmost last.
    pub buttons: Vec<(Rect, Request)>,
    /// The layout they are in, in points.
    pub layout: Vec2,
    /// The party's time sliders (their tracks) and drop-downs, and the drop-down that is open and where its list is.
    pub sliders: Vec<(Rect, Slider)>,
    pub toggles: Vec<(Rect, Combo)>,
    pub open: Option<Combo>,
    pub popup_area: Option<Rect>,
    /// The slider the pointer is dragging.
    pub dragging: Option<Slider>,
    /// How far in from a slider track's ends its knob stops.
    pub knob: f32,
    /// What the pointer is on has a tip.
    pub tip: Option<&'static str>,
    /// The host's room code, under the players.
    pub room: Room,
}

/// A button of a row.
struct Button {
    label: &'static str,
    enabled: bool,
    request: Request,
}

struct Row {
    name: String,
    face: Portrait,
    place: String,
    ping: (String, bool),
    you: bool,
    buttons: Vec<Button>,
}

impl List {
    pub const fn new() -> List {
        List {
            held: false,
            buttons: Vec::new(),
            layout: Vec2::ZERO,
            sliders: Vec::new(),
            toggles: Vec::new(),
            open: None,
            popup_area: None,
            dragging: None,
            knob: 0.0,
            tip: None,
            room: Room::None,
        }
    }

    /// The request of the button at `at`, a point on a picture whose shape is the last layout's:
    /// -1 to 1 across and down.
    pub fn hit(&self, at: [f32; 2]) -> Option<Request> {
        let point = point(at, self.layout);
        self.buttons.iter().rev().find(|(rect, _)| rect.contains(point)).map(|(_, request)| *request)
    }

    /// The slider at `at`, and its track.
    pub fn slider_at(&self, at: [f32; 2]) -> Option<(Slider, Rect)> {
        let point = point(at, self.layout);
        self.sliders.iter().find(|(rect, _)| rect.contains(point)).map(|(rect, slider)| (*slider, *rect))
    }

    /// The command that sliding `slider`, whose track is `track`, to the pointer at `at` gives.
    pub fn slid(&self, slider: Slider, track: Rect, at: [f32; 2]) -> Request {
        let travel = (track.width() - 2.0 * self.knob).max(1.0);
        Request::Party(slider.command(slider.value((point(at, self.layout).x - track.left() - self.knob) / travel)))
    }

    /// The drop-down whose box is at `at`.
    pub fn toggle_at(&self, at: [f32; 2]) -> Option<Combo> {
        let point = point(at, self.layout);
        self.toggles.iter().find(|(rect, _)| rect.contains(point)).map(|(_, combo)| *combo)
    }

    /// Whether `at` is in the open drop-down's list.
    pub fn in_popup(&self, at: [f32; 2]) -> bool {
        self.popup_area.is_some_and(|area| area.contains(point(at, self.layout)))
    }

    /// Paints the list and the party's controls on a layout `layout` points big, at scale `scale` (the settings menu's size)
    /// or smaller when the windows would not fit.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        scale: f32,
        time: f64,
        players: &[Player],
        rules: &str,
        layout: Vec2,
        faces: &Faces,
        party: Option<&PartyView>,
    ) {
        self.layout = layout;
        self.buttons.clear();
        self.popup_area = None;
        self.sliders.clear();
        self.toggles.clear();
        let rows: Vec<Row> = players.iter().map(row).collect();
        let mut sizes = Sizes::measure(theme, &rows, rules, !faces.is_empty());
        if self.room != Room::None {
            sizes.height += ROW + ROW_GAP;
        }
        let party_sizes = party.and_then(|view| party_list::Sizes::measure(theme, view));
        let width = sizes.width.max(party_sizes.as_ref().map_or(0.0, |p| p.width));
        let height = TOP + sizes.height + party_sizes.as_ref().map_or(0.0, |p| PANEL_GAP + p.height);
        let s = scale.min((layout.y - MARGIN) / height).min((layout.x - 2.0 * MARGIN) / width);
        let cx = look::cx(theme, s, time);
        self.knob = widgets::SLIDER_KNOB * s;
        let window = Rect::from_min_size(pos2((layout.x - sizes.width * s) / 2.0, TOP * s), vec2(sizes.width, sizes.height) * s);
        let mut anchor = None;
        egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
            self.window(ui, &cx, window, &rows, &sizes, rules, faces);
            if let (Some(view), Some(sizes)) = (party, &party_sizes) {
                let at = pos2((layout.x - sizes.width * s) / 2.0, window.bottom() + PANEL_GAP * s);
                anchor = self.party_window(ui, &cx, view, Rect::from_min_size(at, vec2(sizes.width, sizes.height) * s));
            }
        });
        if let Some(view) = party {
            self.party_finish(ctx, &cx, view, anchor);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn window(&mut self, ui: &Ui, cx: &Cx, rect: Rect, rows: &[Row], sizes: &Sizes, rules: &str, faces: &Faces) {
        let s = cx.s;
        widgets::panel(ui, cx, rect);
        widgets::panel_title(ui, cx, rect, "Players");
        widgets::panel_foot(ui, cx, rect, rules);
        let mut grid = Rows::new(content(rect, s), s);
        for (index, row) in rows.iter().enumerate() {
            let strip = grid.row(ui, cx, ROW);
            if row.you {
                widgets::focus_band(ui, cx, strip.expand2(vec2(12.0 * s, 3.0 * s)));
            }
            self.draw_row(ui, cx, index, row, strip, sizes, faces);
        }
        if self.room != Room::None {
            let strip = grid.row(ui, cx, ROW);
            self.room_row(ui, cx, strip);
        }
    }

    fn room_row(&mut self, ui: &Ui, cx: &Cx, strip: Rect) {
        let (text, ink) = match &self.room {
            Room::Code(code) => (format!("Room code: {code}"), color::TEXT),
            Room::Missing => ("Couldn't get a room code. Check your internet.".to_owned(), color::DIM),
            Room::None | Room::Asked => ("Getting a room code...".to_owned(), color::DIM),
        };
        let size = widgets::TEXT * cx.s;
        widgets::left_text(ui, cx, strip, &text, size, ink);
        if matches!(self.room, Room::Code(_)) {
            let x = strip.left() + cx.theme.measure(Face::Body, &text, size) + COLUMN_GAP * cx.s;
            let button = vec2(button_width(cx.theme, "Copy"), BUTTON) * cx.s;
            let rect = Rect::from_min_size(pos2(x, strip.center().y - button.y / 2.0), button);
            widgets::button(ui, cx, rect, Id::new("coop_copy_room"), "Copy", Kind::Normal, true);
            self.buttons.push((rect, Request::CopyRoom));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(&mut self, ui: &Ui, cx: &Cx, index: usize, row: &Row, strip: Rect, sizes: &Sizes, faces: &Faces) {
        let s = cx.s;
        let cell = |column: usize| {
            let at = strip.left() + sizes.columns[..column].iter().map(|w| w + COLUMN_GAP).sum::<f32>() * s;
            Rect::from_min_size(pos2(at, strip.top()), vec2(sizes.columns[column] * s + 1.0, strip.height()))
        };
        let mut name = cell(0);
        if let Some(icon) = faces.of(row.face) {
            let head = Rect::from_center_size(pos2(name.left() + HEAD * s / 2.0, strip.center().y), Vec2::splat(HEAD * s));
            ui.painter().image(icon.id(), head, UNIT_UV, Color32::WHITE);
            name.min.x += (HEAD + 8.0) * s;
        }
        let size = widgets::TEXT * s;
        widgets::left_text(ui, cx, name, &row.name, size, color::TEXT);
        widgets::left_text(ui, cx, cell(1), row.face.character.label(), size, color::DIM);
        widgets::left_text(ui, cx, cell(2), &row.place, size, color::TEXT);
        widgets::left_text(ui, cx, cell(3), &row.ping.0, size, if row.ping.1 { color::DIM } else { color::TEXT });
        let mut x = cell(4).left();
        for button in &row.buttons {
            let width = button_width(cx.theme, button.label) * s;
            let rect = Rect::from_min_size(pos2(x, strip.center().y - BUTTON * s / 2.0), vec2(width, BUTTON * s));
            widgets::button(ui, cx, rect, Id::new(("coop_button", index, button.label)), button.label, Kind::Normal, button.enabled);
            if button.enabled {
                self.buttons.push((rect, button.request));
            }
            x += (width / s + COLUMN_GAP) * s;
        }
    }
}

/// The room a window's rows have inside its frame.
pub(super) fn content(window: Rect, s: f32) -> Rect {
    let sheet = page::panel_content(window, s);
    Rect::from_min_max(pos2(sheet.left() + INSET * s, sheet.top() + 4.0 * s), pos2(sheet.right() - INSET * s, sheet.bottom() - 4.0 * s))
}

/// How wide a button with `label` is, at scale 1.
pub(super) fn button_width(theme: &Theme, label: &str) -> f32 {
    theme.measure(Face::Body, label, BUTTON * 0.46) + 30.0
}

fn row(player: &Player) -> Row {
    let tag = if player.you {
        " (you)"
    } else if player.host {
        " (host)"
    } else {
        ""
    };
    let ping = match player.ping {
        _ if player.you => ("-".to_owned(), true),
        Some(ms) => (format!("{ms} ms"), false),
        None => ("?".to_owned(), true),
    };
    let buttons = if player.you {
        Vec::new()
    } else {
        vec![
            Button { label: "Warp", enabled: player.can_warp, request: Request::Warp(player.id) },
            Button { label: if player.watched { "Stop" } else { "Spectate" }, enabled: player.can_spectate, request: Request::Spectate(player.id) },
        ]
    };
    Row {
        name: format!("{}{tag}{}", player.name, player.standing),
        face: player.face,
        place: player.place.clone(),
        ping,
        you: player.you,
        buttons,
    }
}

/// How big the list is at scale 1: its columns, and the window round them.
struct Sizes {
    columns: [f32; 5],
    width: f32,
    height: f32,
}

impl Sizes {
    fn measure(theme: &Theme, rows: &[Row], rules: &str, icon: bool) -> Sizes {
        let text = |text: &str| theme.measure(Face::Body, text, widgets::TEXT);
        let mut columns = [0.0_f32; 5];
        for row in rows {
            let lead = if icon { HEAD + 8.0 } else { 0.0 };
            let buttons: f32 = row.buttons.iter().map(|b| button_width(theme, b.label)).sum();
            let cells = [
                lead + text(&row.name),
                text(row.face.character.label()),
                text(&row.place),
                text(&row.ping.0),
                buttons + COLUMN_GAP * row.buttons.len().saturating_sub(1) as f32,
            ];
            for (column, cell) in columns.iter_mut().zip(cells) {
                *column = column.max(cell);
            }
        }
        let table = columns.iter().sum::<f32>() + COLUMN_GAP * 4.0;
        // The foot's line has seven tenths of the window's width.
        let width = (table + FRAME_WIDTH).max(text(rules) / 0.7).max(300.0);
        Sizes { columns, width, height: FRAME_HEIGHT + rows.len() as f32 * (ROW + ROW_GAP) }
    }
}
