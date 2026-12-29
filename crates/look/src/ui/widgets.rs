//! The launcher's controls. Nothing here draws a shape of its own: every control is assembled
//! from the game's pieces through the [`Theme`](super::theme::Theme): its system window for
//! panels, its galaxy name plate for every box that holds text (and for bars and marks), its
//! select button for buttons, its dotted line for rules and scroll tracks, its Star Bit bank
//! arrows for scrolling, its file-select arrow for the menu cursor and the steppers, its tick
//! and cross for switches, its power star for slider knobs, its yellow Luma beside the chosen
//! menu item, and its font for the lettering.
//!
//! Hovering changes things at once, with no easing: what the pointer is on is lit the frame it
//! arrives.
//!
//! Sizes passed in are already scaled; `cx.s` is used only for small details.

use super::theme::{BoxStyle, CutKind, Face, Fade, Ink, Pic};
use super::{Cx, NavInput, Sfx, by_finger, color, fade, mix, phone};
use crate::gamefiles::Check;
use egui::scroll_area::ScrollAreaOutput;
use egui::{Align2, Color32, Id, Rect, Sense, Ui, pos2, vec2};

/// Height of one settings row at scale 1.
pub const ROW: f32 = 40.0;
/// Body text size at scale 1.
pub const TEXT: f32 = 19.0;
/// Small text size at scale 1.
pub const SMALL: f32 = 15.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The one action a box is for (OK).
    Primary,
    Normal,
    /// Text only until hovered.
    Quiet,
}

fn sense(enabled: bool) -> Sense {
    if enabled {
        Sense::click()
    } else {
        Sense::hover()
    }
}

/// 1.0 when `on`, else 0.0: how lit something is.
fn lit(on: bool) -> f32 {
    if on { 1.0 } else { 0.0 }
}

/// Draws `text` centred in `rect`, shrunk if it is too wide.
#[track_caller]
pub fn centered_text(ui: &Ui, cx: &Cx, rect: Rect, text: &str, size: f32, color: Color32) {
    centered_ink(ui, cx, rect, text, size, Ink::plain(color));
}

/// [`centered_text`] with an [`Ink`].
#[track_caller]
pub fn centered_ink(ui: &Ui, cx: &Cx, rect: Rect, text: &str, size: f32, ink: Ink) {
    let width = cx.theme.measure(Face::Body, text, size);
    let room = (rect.width() - size * 0.6).max(1.0);
    cx.theme.note_cut(CutKind::Shrunk, text, width, room);
    let size = if width > room {
        size * room / width
    } else {
        size
    };
    cx.theme.text_ink(
        ui.painter(),
        Face::Body,
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        size,
        ink,
    );
}

/// Draws `text` left-aligned and vertically centred in `rect`, cut with "..." if too wide.
#[track_caller]
pub fn left_text(ui: &Ui, cx: &Cx, rect: Rect, text: &str, size: f32, color: Color32) {
    left_ink(ui, cx, rect, text, size, Ink::plain(color));
}

/// [`left_text`] with an [`Ink`].
#[track_caller]
pub fn left_ink(ui: &Ui, cx: &Cx, rect: Rect, text: &str, size: f32, ink: Ink) -> Rect {
    let fitted = cx.theme.fit(Face::Body, text, size, rect.width());
    cx.theme.text_ink(
        ui.painter(),
        Face::Body,
        rect.left_center(),
        Align2::LEFT_CENTER,
        &fitted,
        size,
        ink,
    )
}

/// Height of the teal band along the top of a [`panel`], which holds its title, and of the one
/// along its bottom, at scale 1.
pub const BAND_TOP: f32 = 56.0;
pub const BAND_BOTTOM: f32 = 42.0;

/// The window behind a group of controls, built as the game's "Select an icon" window: its
/// system window (white ring, teal inside) with a white sheet across the middle, leaving a
/// teal band along the top and the bottom.
pub fn panel(ui: &Ui, cx: &Cx, rect: Rect) {
    let s = cx.s;
    cx.theme.game_box(ui.painter(), rect, cx.panel_style());
    let sheet = Rect::from_min_max(
        pos2(rect.left() + 9.0 * s, rect.top() + BAND_TOP * s),
        pos2(rect.right() - 9.0 * s, rect.bottom() - BAND_BOTTOM * s),
    );
    cx.theme
        .fill_v(ui.painter(), sheet, color::PANEL_TOP, color::PANEL);
}

/// A [`panel`]'s title, white in the middle of its top band.
#[track_caller]
pub fn panel_title(ui: &Ui, cx: &Cx, rect: Rect, title: &str) {
    let s = cx.s;
    let drawn = cx.theme.text(
        ui.painter(),
        Face::Title,
        pos2(rect.center().x, rect.top() + (BAND_TOP * 0.5 + 3.0) * s),
        Align2::CENTER_CENTER,
        title,
        30.0 * s,
        Color32::WHITE,
    );
    // Inside the window's ring.
    cx.theme.check_room(title, drawn, rect.shrink2(vec2(24.0 * s, 0.0)));
}

/// The way back out of a [`panel`] that has the screen to itself (a phone's): the game's own
/// "back" arrow at the left of its top band. Returns true when it is pressed.
pub fn panel_back(ui: &Ui, cx: &Cx, rect: Rect) -> bool {
    let s = cx.s;
    let id = Id::new("panel_back");
    // (All of the band's corner answers to the finger, not the arrow alone.)
    let reach = Rect::from_min_size(rect.min, vec2(96.0 * s, BAND_TOP * s));
    let response = ui.interact(reach, id, Sense::click());
    let held = response.is_pointer_button_down_on();
    let side = 40.0 * s * if held { 0.88 } else { 1.0 };
    let arrow = Rect::from_center_size(pos2(rect.left() + 44.0 * s, rect.top() + (BAND_TOP * 0.5 + 3.0) * s), vec2(side, side));
    if !cx.theme.paint_back_arrow(ui.painter(), arrow, Color32::WHITE) {
        cx.theme.pic(ui.painter(), Pic::Arrow, arrow.shrink(8.0 * s), Color32::WHITE, true);
    }
    let clicked = response.clicked();
    if clicked {
        cx.sfx(Sfx::Back);
    }
    clicked
}

/// A short note at the right of a [`panel`]'s bottom band, in the game's white page-number
/// plate, lettered teal.
pub fn panel_page(ui: &Ui, cx: &Cx, rect: Rect, text: &str) {
    let s = cx.s;
    let size = 20.0 * s;
    let width = cx.theme.measure(Face::Body, text, size) + 34.0 * s;
    let plate = Rect::from_min_size(
        pos2(rect.right() - 30.0 * s - width, rect.bottom() - (BAND_BOTTOM - 5.0) * s),
        vec2(width, 28.0 * s),
    );
    cx.theme
        .game_box(ui.painter(), plate, cx.plate_style(Color32::WHITE, 14.0 * s));
    cx.theme.text(
        ui.painter(),
        Face::Body,
        plate.center(),
        Align2::CENTER_CENTER,
        text,
        size,
        color::CHOSEN,
    );
}

/// A line of white text in the middle of a [`panel`]'s bottom band.
#[track_caller]
pub fn panel_foot(ui: &Ui, cx: &Cx, rect: Rect, text: &str) {
    let s = cx.s;
    let fitted = cx.theme.fit(Face::Body, text, TEXT * s, rect.width() * 0.7);
    cx.theme.text(
        ui.painter(),
        Face::Body,
        pos2(rect.center().x, rect.bottom() - (BAND_BOTTOM * 0.5 + 2.0) * s),
        Align2::CENTER_CENTER,
        &fitted,
        TEXT * s,
        Color32::WHITE,
    );
}

/// `style` drawn at `alpha` of its strength.
pub fn faded(mut style: BoxStyle, alpha: f32) -> BoxStyle {
    if alpha < 1.0 {
        for c in [
            &mut style.rim,
            &mut style.top,
            &mut style.bottom,
            &mut style.edge,
            &mut style.shine,
            &mut style.shadow,
        ] {
            *c = fade(*c, alpha);
        }
    }
    style
}

/// A box that holds text: the game's name plate, its outline lit orange while `hot`.
fn field(ui: &Ui, cx: &Cx, rect: Rect, hot: bool, alpha: f32) {
    cx.theme
        .game_box(ui.painter(), rect, faded(cx.field_style(hot), alpha));
}

/// The mark on a row the keyboard or gamepad is on: a light name plate with its outline in
/// orange round it.
pub fn focus_band(ui: &Ui, cx: &Cx, rect: Rect) {
    let mut style = cx.plate_style(fade(Color32::from_rgb(80, 108, 220), 0.26), 10.0 * cx.s);
    style.edge = color::CHOSEN;
    cx.theme.game_box(ui.painter(), rect, style);
}

/// The lighter plate behind a row the pointer is over.
fn hover_band(ui: &Ui, cx: &Cx, rect: Rect) {
    cx.theme.game_box(
        ui.painter(),
        rect,
        cx.plate_style(fade(color::FIELD_HOT, 0.8), 10.0 * cx.s),
    );
}

/// Size of the big menu's lettering at scale 1.
pub const MENU_TEXT: f32 = 34.0;

/// One entry of a [`menu`].
pub struct MenuItem<'a> {
    pub label: &'a str,
    /// Small text at the far right of the row (a setting's current value).
    pub value: Option<String>,
    pub enabled: bool,
    /// The sound it makes when chosen, if any.
    pub sound: Option<Sfx>,
    /// The page that is open, lettered gold while the bar is elsewhere.
    pub current: bool,
}

impl<'a> MenuItem<'a> {
    pub fn new(label: &'a str) -> MenuItem<'a> {
        MenuItem {
            label,
            value: None,
            enabled: true,
            sound: Some(Sfx::Select),
            current: false,
        }
    }

    /// Plays the "back" sound when chosen.
    pub fn back(mut self) -> Self {
        self.sound = Some(Sfx::Back);
        self
    }

    /// Makes no sound of its own when chosen (the action plays one).
    pub fn silent(mut self) -> Self {
        self.sound = None;
        self
    }

    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }
}

/// How far apart the big menu's items are, for lettering `size` tall.
pub fn menu_row(size: f32) -> f32 {
    size * 1.55
}

/// Where a menu's bar was left by the pointer, kept from frame to frame.
#[derive(Clone, Copy)]
struct Bar {
    /// The item the pointer was last over. `None`: the bar is on the menu's cursor.
    on: Option<usize>,
    /// The cursor then: moved by anything else since, the bar goes with it.
    cursor: usize,
    /// How many items there were: an item that comes or goes moves the others along.
    items: usize,
    /// When the menu was last drawn: one that was away starts on its cursor again.
    pass: u64,
}

/// Menu `id` is opened again, where nothing was drawn while it was away: its bar starts on the
/// cursor, as that of a menu another screen took the place of does by itself.
pub fn menu_opens(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| d.remove::<Bar>(id.with("bar")));
}

/// The item of menu `id` the bar is on, if the pointer left it somewhere other than the cursor.
pub fn menu_bar(ctx: &egui::Context, id: Id) -> Option<usize> {
    ctx.data(|d| d.get_temp::<Bar>(id.with("bar"))).and_then(|bar| bar.on)
}

/// The big menu down the left of each screen: large white lettering, with the game's white
/// select button and its cyan glow under the item the pointer is over, or was last over: it
/// stays there when the pointer leaves the menu. The arrow keys and the gamepad go on from where
/// it is, and with them, as with a click, `cursor` moves too. Returns the item picked with a
/// click, Enter or the A button.
#[allow(clippy::too_many_arguments)]
#[track_caller]
pub fn menu(
    ui: &Ui,
    cx: &Cx,
    id: Id,
    left: f32,
    top: f32,
    width: f32,
    size: f32,
    items: &[MenuItem],
    cursor: &mut usize,
    nav: NavInput,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let s = cx.s;
    let row = menu_row(size);
    *cursor = (*cursor).min(items.len() - 1);
    let mut picked = None;

    let bar_id = id.with("bar");
    let pass = ui.ctx().cumulative_pass_nr();
    let last = ui.ctx().data(|d| d.get_temp::<Bar>(bar_id)).filter(|bar| pass <= bar.pass + 1);
    let opened = last.is_none();
    let mut rests = last
        .filter(|bar| bar.cursor == *cursor && bar.items == items.len())
        .and_then(|bar| bar.on)
        .filter(|&i| items.get(i).is_some_and(|item| item.enabled));
    // The keys go on from where the bar is seen to be.
    if nav.down || nav.up || nav.select {
        if let Some(on) = rests.take() {
            *cursor = on;
        }
    }

    // Keyboard and gamepad.
    let step = |from: usize, down: bool| -> usize {
        let n = items.len();
        let mut i = from;
        for _ in 0..n {
            i = if down { (i + 1) % n } else { (i + n - 1) % n };
            if items[i].enabled {
                break;
            }
        }
        i
    };
    if nav.down || nav.up {
        let next = step(*cursor, nav.down);
        if next != *cursor {
            *cursor = next;
            cx.sfx(Sfx::Hover);
        }
    }
    if nav.select && items[*cursor].enabled {
        picked = Some(*cursor);
    }

    // After a key press the bar stays with the keys until the pointer moves again; and a menu
    // that opens under a resting pointer starts on its cursor.
    let keys_id = id.with("keys_lead");
    let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
    let mut keys_lead = ui.ctx().data(|d| d.get_temp::<bool>(keys_id)).unwrap_or(false);
    if nav.any() || opened {
        keys_lead = true;
    } else if moved {
        keys_lead = false;
    }
    ui.ctx().data_mut(|d| d.insert_temp(keys_id, keys_lead));

    let rows: Vec<Rect> = (0..items.len())
        .map(|i| {
            Rect::from_min_size(
                pos2(left - 26.0 * s, top + row * i as f32),
                vec2(width + 26.0 * s, row),
            )
        })
        .collect();
    let mut hovered = None;
    for (i, (item, rect)) in items.iter().zip(&rows).enumerate() {
        let item_id = id.with(i);
        let response = ui.interact(*rect, item_id, sense(item.enabled));
        if item.enabled && response.hovered() {
            cx.hover(item_id);
            if !keys_lead {
                hovered = Some(i);
            }
        }
        if response.clicked() {
            *cursor = i;
            picked = Some(i);
        }
    }
    if hovered.is_some() {
        rests = hovered;
    }
    let shown = rests.unwrap_or(*cursor);
    ui.ctx().data_mut(|d| d.insert_temp(bar_id, Bar { on: rests, cursor: *cursor, items: items.len(), pass }));
    // A tick each time the pointer brings the bar to another item.
    let shown_id = id.with("shown");
    let before = ui.ctx().data(|d| d.get_temp::<usize>(shown_id));
    if hovered.is_some() && before.is_some_and(|b| b != shown) {
        cx.sfx(Sfx::Hover);
    }
    ui.ctx().data_mut(|d| d.insert_temp(shown_id, shown));

    // The game's white select button under the chosen item, its cyan glow round it.
    let bar = Rect::from_min_size(
        pos2(left - 26.0 * s, rows[shown].top() + row * 0.06),
        vec2((width + 26.0 * s).min(size * 9.6), row * 0.88),
    );
    let pulse = 0.72 + 0.28 * (cx.motion() as f32 * 2.6).sin().abs();
    let around = bar.expand(4.0 * s);
    cx.theme
        .game_box(ui.painter(), around, cx.glow_style(around.height(), 0.85 * pulse));
    cx.theme
        .game_box(ui.painter(), bar, cx.menu_button_style(bar.height()));

    // On a phone every line is lettered a little smaller where one would not fit its place.
    let letters = if phone() {
        let fits = |item: &MenuItem| {
            let value = item.value.as_ref().map_or(0.0, |v| cx.theme.measure(Face::Body, v, size * 0.62) + (left + width + 30.0 * s - bar.right()).max(0.0));
            (width - value) / cx.theme.measure(Face::Body, item.label, size).max(1.0)
        };
        size * items.iter().map(fits).fold(1.0, f32::min).max(0.6)
    } else {
        size
    };
    for (i, (item, rect)) in items.iter().zip(&rows).enumerate() {
        let on_bar = i == shown;
        let text_rect = Rect::from_min_max(pos2(left, rect.top()), pos2(left + width, rect.bottom()));
        let ink = if on_bar && item.enabled {
            Ink::plain(color::BUTTON_TEXT)
        } else if !item.enabled {
            Ink::plain(fade(color::FAINT, 0.7))
        } else if item.current {
            cx.gold_ink()
        } else {
            cx.menu_ink()
        };
        let drawn = cx.theme.text_ink(
            ui.painter(),
            Face::Body,
            text_rect.left_center(),
            Align2::LEFT_CENTER,
            item.label,
            letters,
            ink,
        );
        // Clear of the value at the right, if there is one.
        let label_room = match &item.value {
            Some(value) => {
                let value_left = bar.right() - 18.0 * s - cx.theme.measure(Face::Body, value, size * 0.62);
                Rect::from_min_max(text_rect.min, pos2(value_left - 12.0 * s, text_rect.bottom()))
            }
            None => text_rect,
        };
        cx.theme.check_room(item.label, drawn, label_room);
        if let Some(value) = &item.value {
            let value_ink = if on_bar {
                Ink::plain(fade(color::BUTTON_TEXT, 0.85))
            } else {
                Ink::plain(color::SKY_DIM).shadowed(Color32::from_rgba_unmultiplied(0, 0, 64, 110))
            };
            // Inside the button's span on every item, so the values line up and stay inside the
            // button when it moves under them.
            let right = bar.right() - 18.0 * s;
            cx.theme.text_ink(
                ui.painter(),
                Face::Body,
                pos2(right, text_rect.center().y),
                Align2::RIGHT_CENTER,
                value,
                size * 0.62,
                value_ink,
            );
        }
    }

    if let Some(sound) = picked.and_then(|i| items[i].sound) {
        cx.sfx(sound);
    }
    picked
}

/// A button with its label in the middle. Returns true when clicked.
#[track_caller]
pub fn button(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    label: &str,
    kind: Kind,
    enabled: bool,
) -> bool {
    lit_button(ui, cx, rect, id, label, kind, enabled, false)
}

/// One of a question's buttons: [`button`], `focused` while the keys and the gamepad are on it,
/// which lights it as the pointer does. A slightly deeper blue alone was not seen.
#[track_caller]
pub fn question_button(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    label: &str,
    focused: bool,
    enabled: bool,
) -> bool {
    let kind = if focused { Kind::Primary } else { Kind::Normal };
    lit_button(ui, cx, rect, id, label, kind, enabled, keys_light(focused, by_finger()))
}

/// Whether the keys' place lights a button: not while fingers are used, which have no place.
fn keys_light(focused: bool, by_finger: bool) -> bool {
    focused && !by_finger
}

#[track_caller]
#[allow(clippy::too_many_arguments)]
fn lit_button(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    label: &str,
    kind: Kind,
    enabled: bool,
    keys_on: bool,
) -> bool {
    let response = ui.interact(rect, id, sense(enabled));
    let hovered = enabled && response.hovered();
    if hovered {
        cx.hover(id);
    }
    let hot = lit(hovered || enabled && keys_on);
    let pressed = enabled && response.is_pointer_button_down_on();
    let alpha = if enabled { 1.0 } else { 0.4 };
    let drawn = if pressed {
        rect.shrink(1.5 * cx.s)
    } else {
        rect
    };
    let size = (rect.height() * 0.46).clamp(12.0 * cx.s, 28.0 * cx.s);
    match kind {
        Kind::Primary | Kind::Normal => {
            // The game's select button; its lettering dark, as on the game's own buttons.
            let primary = kind == Kind::Primary;
            let style = cx.button_style(drawn.height(), primary, hot > 0.0);
            cx.theme.game_box(ui.painter(), drawn, faded(style, alpha));
            let _ = primary;
            let text = color::BUTTON_TEXT;
            centered_ink(ui, cx, drawn, label, size, Ink::plain(fade(text, alpha)));
        }
        Kind::Quiet => {
            if hot > 0.0 {
                // Underlined with the game's dotted rule.
                let width = cx.theme.measure(Face::Body, label, size);
                let rule = Rect::from_center_size(
                    pos2(drawn.center().x, drawn.bottom() - 6.0 * cx.s),
                    vec2(width, 4.0 * cx.s),
                );
                cx.theme
                    .dotted_line(ui.painter(), rule, color::CHOSEN, color::CHOSEN);
            }
            let ink = Ink::plain(fade(mix(color::DIM, color::ACCENT, hot), alpha));
            centered_ink(ui, cx, drawn, label, size, ink);
        }
    }
    let clicked = response.clicked();
    if clicked {
        cx.sfx(Sfx::Select);
    }
    clicked
}

/// The cells of a row of choices in `rect`: equal while every label fits one; otherwise each
/// takes the room its label needs and an equal share of what is left over, so a long label is
/// not shrunk beside short ones.
pub fn segment_cells(cx: &Cx, rect: Rect, labels: &[&str], marks: &[Option<Pic>]) -> Vec<Rect> {
    let count = labels.len().max(1);
    let size = rect.height() * 0.42;
    let needs: Vec<f32> = (0..count)
        .map(|i| {
            let label = labels.get(i).map_or(0.0, |l| cx.theme.measure(Face::Body, l, size));
            let mark = if marks.get(i).copied().flatten().is_some() { size * 1.05 + 6.0 * cx.s } else { 0.0 };
            label + mark + size * 0.6
        })
        .collect();
    let equal = rect.width() / count as f32;
    let spare = rect.width() - needs.iter().sum::<f32>();
    let widths: Vec<f32> = if needs.iter().all(|n| *n <= equal) || spare <= 0.0 {
        vec![equal; count]
    } else {
        needs.iter().map(|n| n + spare / count as f32).collect()
    };
    widths
        .iter()
        .scan(rect.left(), |x, w| {
            let cell = Rect::from_min_size(pos2(*x, rect.top()), vec2(*w, rect.height()));
            *x += w;
            Some(cell)
        })
        .collect()
}

/// A row of mutually exclusive choices inside one field, the chosen one filling its part of
/// the field edge to edge. `marks` optionally puts one of the game's pictures before each
/// label. Returns the newly picked index.
#[allow(clippy::too_many_arguments)]
#[track_caller]
fn choices(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    labels: &[&str],
    marks: &[Option<Pic>],
    selected: Option<usize>,
    enabled: bool,
) -> Option<usize> {
    let count = labels.len().max(1);
    let alpha = if enabled { 1.0 } else { 0.4 };
    let style = cx.field_style(false);
    field(ui, cx, rect, false, alpha);
    // The cells tile the plate exactly; the end ones take its rounded corners, so the chosen
    // one fills its part of the plate to the edge.
    let painter = ui.painter();
    let mut picked = None;
    let cells = segment_cells(cx, rect, labels, marks);
    for (i, label) in labels.iter().enumerate() {
        let cell = cells[i];
        let cell_id = id.with(i);
        let response = ui.interact(cell, cell_id, sense(enabled));
        let is_on = selected == Some(i);
        let hovered = enabled && response.hovered();
        if hovered {
            cx.hover(cell_id);
        }
        let first = i == 0;
        let last = i + 1 == count;
        let sides = [first, last, true, true];
        let lit_cell = if is_on {
            Some(fade(color::CHOSEN, alpha))
        } else if hovered {
            Some(color::FIELD_HOT)
        } else {
            None
        };
        if let Some(inside) = lit_cell {
            cx.theme.game_box_with(
                painter,
                cell,
                cx.plate_style(inside, style.corner),
                sides,
                Fade::NONE,
            );
        }
        // The game's dotted rule between two cells that are both unlit.
        if !last && !is_on && selected != Some(i + 1) {
            let x = cell.right();
            let divider = Rect::from_min_max(
                pos2(x - 1.5 * cx.s, cell.top() + cell.height() * 0.22),
                pos2(x + 1.5 * cx.s, cell.bottom() - cell.height() * 0.22),
            );
            let dots = fade(color::FIELD_EDGE, alpha);
            cx.theme.dotted_line(painter, divider, dots, dots);
        }
        let text = fade(
            if is_on {
                color::ON_ACCENT
            } else if hovered {
                Color32::WHITE
            } else {
                color::DIM
            },
            alpha,
        );
        let size = rect.height() * 0.42;
        match marks.get(i).copied().flatten() {
            Some(mark) => {
                let label_width = cx.theme.measure(Face::Body, label, size);
                let icon = size * 1.05;
                let total = icon + 6.0 * cx.s + label_width;
                let x = cell.center().x - total * 0.5;
                let icon_rect =
                    Rect::from_center_size(pos2(x + icon * 0.5, cell.center().y), vec2(icon, icon));
                let tint = if is_on {
                    color::ON_ACCENT
                } else if mark == Pic::Check {
                    color::GOOD
                } else {
                    color::BAD
                };
                cx.theme.pic(painter, mark, icon_rect, fade(tint, alpha), false);
                cx.theme.text(
                    painter,
                    Face::Body,
                    pos2(x + icon + 6.0 * cx.s, cell.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    size,
                    text,
                );
            }
            None => centered_text(ui, cx, cell, label, size, text),
        }
        if response.clicked() && !is_on {
            picked = Some(i);
            cx.sfx(Sfx::Select);
        }
    }
    picked
}

/// A row of mutually exclusive choices. Returns the newly picked index.
#[track_caller]
pub fn segmented(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    labels: &[&str],
    selected: Option<usize>,
    enabled: bool,
) -> Option<usize> {
    choices(ui, cx, rect, id, labels, &[], selected, enabled)
}

/// Whether [`segmented`] shows all of `labels` in `rect` at their own size.
pub fn segments_fit(cx: &Cx, rect: Rect, labels: &[&str]) -> bool {
    let size = rect.height() * 0.42;
    labels.iter().map(|l| cx.theme.measure(Face::Body, l, size) + size * 0.6).sum::<f32>() <= rect.width()
}

/// An Off / On switch, marked with the game's cross and tick. Returns true when flipped.
#[track_caller]
pub fn toggle(ui: &Ui, cx: &Cx, rect: Rect, id: Id, value: &mut bool, enabled: bool) -> bool {
    let rect = Rect::from_min_size(
        rect.min,
        vec2(rect.width().min(240.0 * cx.s), rect.height()),
    );
    match choices(
        ui,
        cx,
        rect,
        id,
        &["Off", "On"],
        &[Some(Pic::Cross), Some(Pic::Check)],
        Some(*value as usize),
        enabled,
    ) {
        Some(i) => {
            *value = i == 1;
            true
        }
        None => false,
    }
}

/// How far in from the track's ends the knob stops, at scale 1.
pub const SLIDER_KNOB: f32 = 14.0;

/// The part of a [`slider`]'s `rect` its track takes, the value `text` having the rest.
pub fn slider_track(cx: &Cx, rect: Rect, text: &str) -> Rect {
    // Room for the value, in steps, so that the track keeps its length while digits change.
    let step_width = 24.0 * cx.s;
    let text_width = cx.theme.measure(Face::Body, text, TEXT * cx.s) + 10.0 * cx.s;
    let value_width = (rect.width() * 0.3)
        .clamp(70.0 * cx.s, 160.0 * cx.s)
        .max((text_width / step_width).ceil() * step_width)
        .min(rect.width() * 0.6);
    Rect::from_min_max(rect.min, pos2(rect.right() - value_width, rect.bottom()))
}

/// Whether the finger on slider `id` moves its value now. A finger that comes down on a slider may
/// be about to scroll the page: which of the two it does is told by the way it goes first, and
/// going up or down it takes the page along from here. One lifted without having gone anywhere
/// puts the value where it was.
fn finger_slides(ui: &Ui, id: Id, response: &egui::Response) -> bool {
    /// How far it goes before it is told, in points.
    const TOLD: f32 = 8.0;
    let way = id.with("way");
    let sideways = ui.ctx().data(|d| d.get_temp::<bool>(way));
    if !response.is_pointer_button_down_on() {
        ui.ctx().data_mut(|d| d.remove::<bool>(way));
        // (Taken away by the system and not lifted, it ends far outside the screen: no value.)
        let lifted = response.interact_pointer_pos().is_some_and(|at| ui.ctx().screen_rect().contains(at));
        return response.drag_stopped() && lifted && sideways != Some(false);
    }
    let sideways = sideways.or_else(|| {
        let (from, at) = (ui.input(|i| i.pointer.press_origin())?, response.interact_pointer_pos()?);
        let gone = at - from;
        let told = (gone.length() > TOLD).then_some(gone.x.abs() > gone.y.abs());
        if let Some(told) = told {
            ui.ctx().data_mut(|d| d.insert_temp(way, told));
        }
        told
    });
    if sideways == Some(false) {
        let down = ui.input(|i| i.pointer.delta().y);
        ui.scroll_with_delta_animation(vec2(0.0, down), egui::style::ScrollAnimation::none());
    }
    sideways == Some(true)
}

/// A horizontal slider with its value written to the right: an orange track filling from the
/// left and the game's power star as the knob. Returns true while it changes.
#[allow(clippy::too_many_arguments)]
#[track_caller]
pub fn slider(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
    text: &str,
    enabled: bool,
) -> bool {
    let track = slider_track(cx, rect, text);
    let knob = SLIDER_KNOB * cx.s;
    let (x0, x1) = (track.left() + knob, track.right() - knob);
    let response = ui.interact(
        track,
        id,
        if !enabled {
            Sense::hover()
        } else if phone() {
            // (Without the click: a finger that rests would end the drag, as a long press.)
            Sense::drag()
        } else {
            Sense::click_and_drag()
        },
    );
    let mut changed = false;
    let follows = if phone() { finger_slides(ui, id, &response) } else { response.dragged() || response.is_pointer_button_down_on() };
    if enabled && follows {
        if let Some(pointer) = response.interact_pointer_pos() {
            let t = ((pointer.x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
            let mut v = min + t * (max - min);
            if step > 0.0 {
                v = ((v - min) / step).round() * step + min;
            }
            v = v.clamp(min, max);
            if (v - *value).abs() > 1e-6 {
                *value = v;
                changed = true;
            }
        }
    }
    let hovered = enabled && (response.hovered() || response.dragged());
    if hovered {
        cx.hover(id);
    }
    if response.drag_stopped() && (follows || !phone()) {
        cx.sfx(Sfx::Select);
    }
    let hot = lit(hovered);
    let alpha = if enabled { 1.0 } else { 0.4 };
    let t = ((*value - min) / (max - min).max(1e-6)).clamp(0.0, 1.0);
    let y = track.center().y;
    let x = x0 + (x1 - x0) * t;
    let half = 4.0 * cx.s;
    let groove = Rect::from_min_max(pos2(x0 - half, y - half), pos2(x1 + half, y + half));
    let painter = ui.painter();
    let empty = fade(mix(color::FIELD_EDGE, color::FIELD_HOT, 0.4), alpha);
    cx.theme
        .game_box(painter, groove, cx.plate_style(empty, half));
    let full = fade(color::CHOSEN, alpha);
    cx.theme.game_box(
        painter,
        Rect::from_min_max(groove.min, pos2(x + half, groove.bottom())),
        cx.plate_style(full, half),
    );
    let star = knob * 2.3 + hot * 5.0 * cx.s;
    let placed = cx.theme.pic(
        painter,
        Pic::PowerStar,
        Rect::from_center_size(pos2(x, y), vec2(star, star)),
        fade(Color32::WHITE, alpha),
        false,
    );
    if placed.is_none() {
        cx.theme.pic(
            painter,
            Pic::Sparkle,
            Rect::from_center_size(pos2(x, y), vec2(star, star)),
            fade(color::ACCENT, alpha),
            false,
        );
    }
    let drawn = cx.theme.text_ink(
        painter,
        Face::Body,
        pos2(rect.right(), y),
        Align2::RIGHT_CENTER,
        text,
        TEXT * cx.s,
        Ink::plain(fade(color::TEXT, alpha)),
    );
    // Clear of the track's end and the knob there.
    cx.theme.check_room(text, drawn, Rect::from_min_max(pos2(track.right() + 4.0 * cx.s, rect.top()), rect.max));
    changed
}

/// The closed face of a drop-down list, with an arrow character from the game's font.
/// Returns true when clicked.
#[track_caller]
pub fn dropdown_button(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    label: &str,
    open: bool,
    enabled: bool,
) -> bool {
    let response = ui.interact(rect, id, sense(enabled));
    let hovered = enabled && response.hovered();
    if hovered {
        cx.hover(id);
    }
    let alpha = if enabled { 1.0 } else { 0.4 };
    field(ui, cx, rect, hovered || open, alpha);
    let pad = rect.height() * 0.42;
    let arrow = if open {
        cx.theme.arrow_up
    } else {
        cx.theme.arrow_down
    };
    // The text may run up to a little before the arrow.
    let arrow_width = cx.theme.measure(Face::Body, &arrow.to_string(), TEXT * 0.8 * cx.s);
    let text_rect = Rect::from_min_max(
        pos2(rect.left() + pad, rect.top()),
        pos2(rect.right() - pad * 1.2 - arrow_width * 0.5 - 8.0 * cx.s, rect.bottom()),
    );
    left_text(
        ui,
        cx,
        text_rect,
        label,
        TEXT * cx.s,
        fade(color::TEXT, alpha),
    );
    cx.theme.text(
        ui.painter(),
        Face::Body,
        pos2(rect.right() - pad * 1.2, rect.center().y),
        Align2::CENTER_CENTER,
        &arrow.to_string(),
        TEXT * 0.8 * cx.s,
        fade(color::CHOSEN, alpha),
    );
    let clicked = response.clicked();
    if clicked {
        cx.sfx(Sfx::Select);
    }
    clicked
}

/// One line of an open drop-down list or of the music list; `marked` is the keyboard's place
/// in it. Returns true when clicked.
#[track_caller]
pub fn list_item(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    label: &str,
    selected: bool,
    marked: bool,
) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    let hovered = response.hovered();
    if hovered {
        cx.hover_tick(id);
    }
    let band = rect.shrink2(vec2(4.0 * cx.s, 2.0 * cx.s));
    if marked {
        focus_band(ui, cx, band);
    } else if hovered {
        cx.theme.game_box(
            ui.painter(),
            band,
            cx.plate_style(color::FIELD_HOT, 10.0 * cx.s),
        );
    }
    let pad = rect.height() * 0.4;
    if selected {
        let mark = Rect::from_center_size(
            pos2(rect.left() + pad * 1.1, rect.center().y),
            vec2(rect.height() * 0.4, rect.height() * 0.56),
        );
        cx.theme.pic(ui.painter(), Pic::Arrow, mark, Color32::WHITE, true);
    }
    let ink = if selected {
        Ink::plain(color::ACCENT)
    } else if hovered || marked {
        Ink::plain(color::TEXT)
    } else {
        Ink::plain(color::DIM)
    };
    left_ink(
        ui,
        cx,
        Rect::from_min_max(
            pos2(rect.left() + pad * 2.2, rect.top()),
            pos2(rect.right() - pad, rect.bottom()),
        ),
        label,
        TEXT * cx.s,
        ink,
    );
    let clicked = response.clicked();
    if clicked {
        cx.sfx(Sfx::Select);
    }
    clicked
}

/// A value between the game's two arrows: the left one lowers it, the right one raises it.
/// Returns how many steps to move: holding an arrow repeats.
#[track_caller]
pub fn stepper(ui: &Ui, cx: &Cx, rect: Rect, id: Id, text: &str, enabled: bool) -> i32 {
    let side = rect.height();
    let alpha = if enabled { 1.0 } else { 0.4 };
    let minus = Rect::from_min_size(rect.min, vec2(side, side));
    let plus = Rect::from_min_size(pos2(rect.right() - side, rect.top()), vec2(side, side));
    let middle = Rect::from_min_max(
        pos2(minus.right(), rect.top()),
        pos2(plus.left(), rect.bottom()),
    );
    field(ui, cx, rect, false, alpha);
    let mut delta = 0;
    let now = ui.input(|i| i.time);
    for (cell, sign) in [(minus, -1), (plus, 1)] {
        let cell_id = id.with(sign);
        let response = ui.interact(cell, cell_id, sense(enabled));
        let hovered = enabled && response.hovered();
        if hovered {
            cx.hover(cell_id);
        }
        let hot = lit(hovered);
        let pressed = enabled && response.is_pointer_button_down_on();
        let arrow = Rect::from_center_size(
            cell.center(),
            vec2(side * 0.34, side * 0.56) * if pressed { 0.85 } else { 1.0 + hot * 0.12 },
        );
        cx.theme.pic(
            ui.painter(),
            Pic::Arrow,
            arrow,
            fade(mix(color::CHOSEN, Color32::WHITE, hot), alpha),
            sign > 0,
        );
        // Holding the arrow repeats after a short pause; letting go of it then is no step more.
        let repeat_id = cell_id.with("repeat");
        let repeated = ui.ctx().data(|d| d.get_temp::<bool>(repeat_id)).unwrap_or(false);
        if response.clicked() && !repeated {
            delta += sign;
            cx.sfx(Sfx::Select);
        }
        if pressed {
            let next: f64 = ui
                .ctx()
                .data(|d| d.get_temp(repeat_id))
                .unwrap_or(now + 0.45);
            if now >= next {
                delta += sign;
                ui.ctx().data_mut(|d| {
                    d.insert_temp(repeat_id, now + 0.06);
                    d.insert_temp(repeat_id, true);
                });
            } else {
                ui.ctx().data_mut(|d| d.insert_temp(repeat_id, next));
            }
        } else {
            ui.ctx().data_mut(|d| {
                d.remove::<f64>(repeat_id);
                d.remove::<bool>(repeat_id);
            });
        }
    }
    // (The wheel scrolls the page: it stepped the value too, of whichever stepper came under the
    // pointer on the way.)
    centered_text(ui, cx, middle, text, TEXT * cx.s, fade(color::TEXT, alpha));
    delta
}

/// A read-only field showing a path, or a hint when nothing is chosen.
#[track_caller]
pub fn path_box(ui: &Ui, cx: &Cx, rect: Rect, path: Option<&str>, hint: &str) {
    field(ui, cx, rect, false, 1.0);
    let pad = rect.height() * 0.42;
    let inner = Rect::from_min_max(
        pos2(rect.left() + pad, rect.top()),
        pos2(rect.right() - pad, rect.bottom()),
    );
    match path {
        Some(path) => {
            let fitted = cx.theme.fit_unknown(Face::Body, path, TEXT * cx.s, inner.width());
            cx.theme.text(ui.painter(), Face::Body, inner.left_center(), Align2::LEFT_CENTER, &fitted, TEXT * cx.s, color::TEXT);
        }
        None => left_text(ui, cx, inner, hint, TEXT * cx.s, color::FAINT),
    }
}

/// The game's mark for a [`Check`]: a tick for good, a cross for bad, the "?" block (from the
/// picture font) for a warning, a sparkle for a note. Drawn centred in `rect`.
pub fn check_mark(ui: &Ui, cx: &Cx, rect: Rect, check: &Check) {
    let painter = ui.painter();
    match check {
        Check::Good(_) => {
            cx.theme.pic(painter, Pic::Check, rect, color::GOOD, false);
        }
        Check::Bad(_) => {
            cx.theme.pic(painter, Pic::Cross, rect, color::BAD, false);
        }
        Check::Warn(_) => {
            if cx.theme.icon(painter, 'Z', rect.expand(rect.height() * 0.1), Color32::WHITE).is_none() {
                cx.theme.pic(painter, Pic::Cross, rect, color::WARN, false);
            }
        }
        Check::Empty | Check::Note(_) => {
            cx.theme.pic(painter, Pic::Sparkle, rect, color::FAINT, false);
        }
    }
}

/// Distance between the lines of a note or status line that takes more than one, at scale 1.
pub const NOTE_LINE: f32 = 19.0;

/// Width of a status line's mark and the gap after it, at scale 1.
const STATUS_MARK: f32 = 27.0;

/// The lines a [`status_line`] `width` wide breaks its sentence into.
pub fn status_lines(cx: &Cx, width: f32, check: &Check) -> Vec<String> {
    cx.theme.wrap(Face::Body, check.message(), SMALL * cx.s, width - STATUS_MARK * cx.s)
}

/// A [`check_mark`] and the sentence it carries, broken into lines [`NOTE_LINE`] apart where it
/// is too long for one (`rect` is as tall as they take: see [`Rows::status`]).
#[track_caller]
pub fn status_line(ui: &Ui, cx: &Cx, rect: Rect, check: &Check) {
    let lines = status_lines(cx, rect.width(), check);
    let first_height = (rect.height() - NOTE_LINE * cx.s * (lines.len() - 1) as f32).max(18.0 * cx.s);
    let first = Rect::from_min_size(rect.min, vec2(rect.width(), first_height));
    let side = (first.height() * 0.8).min(18.0 * cx.s);
    let mark = Rect::from_center_size(
        pos2(rect.left() + side * 0.5, first.center().y),
        vec2(side, side),
    );
    check_mark(ui, cx, mark, check);
    let text_left = rect.left() + STATUS_MARK * cx.s;
    let text = match check {
        Check::Empty => color::FAINT,
        Check::Note(_) => color::DIM,
        Check::Good(_) => mix(color::GOOD, color::TEXT, 0.45),
        Check::Warn(_) => mix(color::WARN, color::TEXT, 0.35),
        Check::Bad(_) => mix(color::BAD, color::TEXT, 0.35),
    };
    for (i, line) in lines.iter().enumerate() {
        let strip = first.translate(vec2(0.0, NOTE_LINE * cx.s * i as f32));
        left_text(ui, cx, Rect::from_min_max(pos2(text_left, strip.top()), strip.max), line, SMALL * cx.s, text);
    }
}

/// What a binding button is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindState {
    Idle,
    /// Waiting for the player to press something.
    Listening,
    /// The bound input is being held right now.
    Held,
}

/// A field showing one binding, or `empty` when `label` is empty. Returns (clicked,
/// right-clicked).
#[track_caller]
pub fn bind_button(
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    label: &str,
    empty: &str,
    state: BindState,
) -> (bool, bool) {
    let response = ui.interact(rect, id, Sense::click());
    if response.hovered() {
        cx.hover(id);
    }
    let held = state == BindState::Held;
    let listening = state == BindState::Listening;
    // While it waits for a press, its edge pulses.
    let pulse = if listening {
        0.5 + 0.5 * (cx.motion() as f32 * 6.0).sin()
    } else {
        0.0
    };
    let mut style = cx.field_style(response.hovered());
    style.edge = fade(color::CHOSEN, lit(response.hovered()).max(pulse));
    if held {
        style.top = color::CHOSEN;
        style.bottom = color::CHOSEN;
    }
    cx.theme.game_box(ui.painter(), rect, style);
    let unbound = label.is_empty();
    let text = if listening {
        color::ACCENT
    } else if held {
        color::ON_ACCENT
    } else if unbound {
        color::FAINT
    } else {
        color::TEXT
    };
    let shown = if listening {
        "Press..."
    } else if unbound {
        empty
    } else {
        label
    };
    // The Controls table is tight at the narrowest window: its longest names ("L Stick Right")
    // get all but 0.2 of the text size on each side, not the usual 0.3.
    let size = TEXT * cx.s;
    centered_text(ui, cx, rect.expand2(vec2(size * 0.1, 0.0)), shown, size, text);
    let clicked = response.clicked();
    let cleared = response.secondary_clicked();
    if clicked {
        cx.sfx(Sfx::Select);
    } else if cleared {
        cx.sfx(Sfx::Back);
    }
    (clicked, cleared)
}

/// A section heading in the game's teal with its grey dotted rule under it.
#[track_caller]
pub fn heading(ui: &Ui, cx: &Cx, rect: Rect, text: &str) {
    let drawn = cx.theme.text_ink(
        ui.painter(),
        Face::Title,
        rect.left_center(),
        Align2::LEFT_CENTER,
        text,
        rect.height() * 0.66,
        Ink::plain(color::CHOSEN),
    );
    cx.theme.check_room(text, drawn, rect);
    let rule = Rect::from_min_max(
        pos2(rect.left(), rect.bottom() - 2.0 * cx.s),
        pos2(rect.right(), rect.bottom() + 2.0 * cx.s),
    );
    cx.theme.dotted_line(
        ui.painter(),
        rule,
        color::RULE,
        color::RULE,
    );
}

/// The scroll bar of a scrolled area, at its right edge, built from the game's pieces: its
/// dotted rule as the track, a name plate as the handle, and the Star Bit bank's arrows above
/// and below while there is more that way. The handle can be dragged and stays under the
/// pointer; pressing the track brings the handle there; the arrows step. Drawn only when there
/// is more than fits. On a phone it only shows where the page is, which is dragged itself: it is
/// too narrow for a finger, and would take what was meant for the row beside it.
pub fn scroll_marker<R>(ui: &Ui, cx: &Cx, out: &ScrollAreaOutput<R>) {
    let view = out.inner_rect;
    let content = out.content_size.y;
    if content <= view.height() + 1.0 {
        return;
    }
    let s = cx.s;
    let width = 8.0 * s;
    let arrow = vec2(22.0 * s, 18.0 * s);
    let x = view.right() - arrow.x * 0.5;
    let range = content - view.height();
    let up = Rect::from_center_size(pos2(x, view.top() + arrow.y * 0.5), arrow);
    let down = Rect::from_center_size(pos2(x, view.bottom() - arrow.y * 0.5), arrow);
    let track = Rect::from_min_max(
        pos2(x - 1.5 * s, up.bottom() + 4.0 * s),
        pos2(x + 1.5 * s, down.top() - 4.0 * s),
    );
    let handle_height = (track.height() * view.height() / content)
        .max(28.0 * s)
        .min(track.height());
    let free = (track.height() - handle_height).max(1.0);
    let mut offset = out.state.offset.y.clamp(0.0, range);
    let handle_top = |offset: f32| track.top() + free * (offset / range).clamp(0.0, 1.0);

    // Dragging: the handle keeps the point it was taken by under the pointer, so moving the
    // pointer down moves the handle down with it. A press on the track beside the handle
    // puts the handle's middle there.
    let id = out.id.with("game_scroll_bar");
    let reach = Rect::from_min_max(
        pos2(x - arrow.x * 0.5, track.top()),
        pos2(x + arrow.x * 0.5, track.bottom()),
    );
    let (takes, taps) = if phone() { (Sense::hover(), Sense::hover()) } else { (Sense::click_and_drag(), Sense::click()) };
    let response = ui.interact(reach, id, takes);
    let grip_id = id.with("grip");
    if let Some(pointer) = response.interact_pointer_pos() {
        if response.is_pointer_button_down_on() {
            let held = ui.ctx().data(|d| d.get_temp::<f32>(grip_id));
            let grip = held.unwrap_or_else(|| {
                let top = handle_top(offset);
                if (top..=top + handle_height).contains(&pointer.y) {
                    pointer.y - top
                } else {
                    handle_height * 0.5
                }
            });
            ui.ctx().data_mut(|d| d.insert_temp(grip_id, grip));
            let top = (pointer.y - grip).clamp(track.top(), track.top() + free);
            offset = (top - track.top()) / free * range;
        }
    }
    if !response.is_pointer_button_down_on() {
        ui.ctx().data_mut(|d| d.remove::<f32>(grip_id));
    }
    // The arrows step a third of a page.
    for (rect, direction, name) in [(up, -1.0, "up"), (down, 1.0, "down")] {
        if ui.interact(rect, id.with(name), taps).clicked() {
            offset = (offset + direction * view.height() * 0.33).clamp(0.0, range);
        }
    }
    if (offset - out.state.offset.y).abs() > 0.01 {
        let mut state = out.state;
        state.offset.y = offset;
        state.store(ui.ctx(), out.id);
        ui.ctx().request_repaint();
    }

    let painter = ui.painter();
    let travel = (offset / range).clamp(0.0, 1.0);
    let dots = fade(color::FAINT, 0.9);
    cx.theme.dotted_line(painter, track, dots, dots);
    let handle = Rect::from_min_size(
        pos2(x - width * 0.5, handle_top(offset)),
        vec2(width, handle_height),
    );
    // Where the handle is, for the tests that drag it.
    #[cfg(any(test, feature = "test-support"))]
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::new("scroll_bar_handle"), handle));
    let held = response.is_pointer_button_down_on();
    let mut style = cx.plate_style(
        if held || response.hovered() {
            color::SHINE
        } else {
            color::CHOSEN
        },
        width * 0.5,
    );
    style.shadow = Color32::from_black_alpha(90);
    style.shadow_offset = vec2(1.0, 1.0) * s;
    cx.theme.game_box(painter, handle, style);
    let shown = |more: bool| if more { color::CHOSEN } else { fade(color::FAINT, 0.45) };
    cx.theme.scroll_arrow(painter, up, true, shown(travel > 0.001));
    cx.theme.scroll_arrow(painter, down, false, shown(travel < 0.999));
}

thread_local! {
    /// The label of the labelled row the keys were last drawn on, for logs of scripted presses.
    static FOCUSED_LABEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// The label of the labelled row the keyboard or gamepad was on when last drawn (empty if
/// none has been).
pub fn focused_label() -> String {
    FOCUSED_LABEL.with(|l| l.borrow().clone())
}

/// Walks down a column handing out row rectangles, and keeps count of the rows the keyboard and
/// gamepad can stop on.
pub struct Rows {
    pub left: f32,
    pub right: f32,
    pub y: f32,
    /// Interface scale.
    pub s: f32,
    /// Fraction of the width given to labels.
    pub label_share: f32,
    /// The row the keyboard or gamepad is on, when it is in this panel.
    pub focus: Option<usize>,
    /// Their sideways and select presses this frame, for that row.
    pub nav: NavInput,
    /// Rows they can stop on, drawn so far.
    pub count: usize,
    /// Where the row they are on was drawn.
    pub focused_rect: Option<Rect>,
    /// The width of the widest label [`Rows::labeled`] drew.
    pub widest_label: f32,
    /// The widest label the column was widened for (see [`Rows::fit_width`]), for a page that
    /// sets its own share to keep.
    pub fitted: f32,
    current: bool,
}

impl Rows {
    pub fn new(area: Rect, s: f32) -> Rows {
        Rows {
            left: area.left(),
            right: area.right(),
            y: area.top(),
            s,
            label_share: 0.36,
            focus: None,
            nav: NavInput::default(),
            count: 0,
            focused_rect: None,
            widest_label: 0.0,
            fitted: 0.0,
            current: false,
        }
    }

    pub fn with_focus(mut self, focus: Option<usize>, nav: NavInput) -> Rows {
        self.focus = focus;
        self.nav = NavInput {
            up: false,
            down: false,
            back: false,
            ..nav
        };
        self
    }

    /// A row the keyboard and gamepad can stop on, `height` tall (unscaled). Marked while they
    /// are on it, and faintly lit while the pointer is over it.
    pub fn row(&mut self, ui: &Ui, cx: &Cx, height: f32) -> Rect {
        let rect = self.strip(height);
        let index = self.count;
        self.count += 1;
        self.current = self.focus == Some(index);
        let band = rect.expand2(vec2(12.0 * self.s, 3.0 * self.s));
        if self.current {
            self.focused_rect = Some(rect);
            focus_band(ui, cx, band);
        } else if ui.rect_contains_pointer(band) {
            hover_band(ui, cx, band);
        }
        rect
    }

    /// A row the keyboard and gamepad can stop on that is a box of its own, as a text field
    /// is: the box itself shows that they are on it ([`Rows::keys`]), so no plate is drawn
    /// around it.
    pub fn box_row(&mut self, height: f32) -> Rect {
        let rect = self.strip(height);
        let index = self.count;
        self.count += 1;
        self.current = self.focus == Some(index);
        if self.current {
            self.focused_rect = Some(rect);
        }
        rect
    }

    /// The keyboard and gamepad presses for the row just handed out, when they are on it.
    pub fn keys(&self) -> Option<NavInput> {
        self.current.then_some(self.nav)
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    /// A full-width strip `height` tall (unscaled), followed by a small gap.
    pub fn strip(&mut self, height: f32) -> Rect {
        let rect = Rect::from_min_max(
            pos2(self.left, self.y),
            pos2(self.right, self.y + height * self.s),
        );
        self.y = rect.bottom() + 8.0 * self.s;
        rect
    }

    pub fn space(&mut self, height: f32) {
        self.y += height * self.s;
    }

    #[track_caller]
    pub fn heading(&mut self, ui: &Ui, cx: &Cx, text: &str) {
        let rect = self.strip(34.0);
        heading(ui, cx, rect, text);
        self.space(6.0);
    }

    /// Widens the label column, up to half the width, so the longest of `labels` fits in it
    /// at the text size [`Rows::labeled`] draws them at. Never narrows it.
    pub fn fit_labels(&mut self, cx: &Cx, labels: &[&str]) {
        let widest = labels
            .iter()
            .map(|label| cx.theme.measure(Face::Body, label, TEXT * self.s))
            .fold(0.0, f32::max);
        self.fit_width(widest);
    }

    /// Widens the label column, up to half the width, so a label `widest` wide fits in it.
    pub fn fit_width(&mut self, widest: f32) {
        if widest <= 0.0 {
            return;
        }
        self.fitted = self.fitted.max(widest);
        // `labeled` keeps 8 before the label and 12 after it; 1 more for rounding.
        let share = (widest + 21.0 * self.s) / self.width().max(1.0);
        self.label_share = self.label_share.max(share.min(0.5));
    }

    /// A row with `label` on the left; returns the area for its control on the right.
    #[track_caller]
    pub fn labeled(&mut self, ui: &Ui, cx: &Cx, label: &str, enabled: bool) -> Rect {
        let rect = self.row(ui, cx, ROW);
        self.widest_label = self.widest_label.max(cx.theme.measure(Face::Body, label, TEXT * self.s));
        if self.current {
            FOCUSED_LABEL.with(|l| label.clone_into(&mut l.borrow_mut()));
        }
        let split = rect.left() + rect.width() * self.label_share;
        let label_rect = Rect::from_min_max(
            pos2(rect.left() + 8.0 * self.s, rect.top()),
            pos2(split - 12.0 * self.s, rect.bottom()),
        );
        let color = if enabled {
            color::TEXT
        } else {
            fade(color::TEXT, 0.4)
        };
        left_text(ui, cx, label_rect, label, TEXT * self.s, color);
        Rect::from_min_max(pos2(split, rect.top()), rect.max)
    }

    /// Small explanatory text, on as many lines as it takes.
    #[track_caller]
    pub fn note(&mut self, ui: &Ui, cx: &Cx, text: &str, color: Color32) {
        let size = SMALL * self.s;
        let lines = cx.theme.wrap(Face::Body, text, size, self.width());
        let rect = self.strip(22.0 + NOTE_LINE * (lines.len() - 1) as f32);
        for (i, line) in lines.iter().enumerate() {
            let strip = Rect::from_min_size(
                pos2(rect.left(), rect.top() + NOTE_LINE * self.s * i as f32),
                vec2(rect.width(), 22.0 * self.s),
            );
            left_text(ui, cx, strip, line, size, color);
        }
        self.y -= 4.0 * self.s;
    }

    /// A [`status_line`] on as many lines as its sentence takes.
    #[track_caller]
    pub fn status(&mut self, ui: &Ui, cx: &Cx, check: &Check) {
        let lines = status_lines(cx, self.width(), check);
        let rect = self.strip(24.0 + NOTE_LINE * (lines.len() - 1) as f32);
        status_line(ui, cx, rect, check);
    }
}

#[cfg(test)]
mod tests {
    use super::keys_light;

    #[test]
    fn a_questions_focused_button_is_lit_for_the_keys_and_not_for_fingers() {
        assert!(keys_light(true, false));
        assert!(!keys_light(false, false));
        assert!(!keys_light(true, true), "fingers have no place to show");
    }
}
