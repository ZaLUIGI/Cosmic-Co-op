//! The pieces of the launcher's settings pages that the game's own settings menu is made of
//! too: rows the keys or the pointer change, the drop-down list, the short message at the
//! bottom, the button hints, the scrolling page, and the VR page itself (the other pages and
//! the screen round them are in [`crate::settings`]). The launcher's screens and the game's
//! settings menu both draw with these, so they look and behave the same.

use crate::ui::theme::{Face, Pic};
use crate::ui::widgets::{self, Kind, ROW, Rows, TEXT};
use crate::ui::{Cx, NavInput, Sfx, by_finger, color, fade, phone};
use egui::scroll_area::ScrollBarVisibility;
use egui::{self, Align2, Color32, Id, Order, Rect, Sense, Ui, pos2, vec2};
use sb4_settings::{BEND_SAME, EYE_RESOLUTIONS, EyeResolution, ScreenCurve, VR_CURVE_BEND, VR_PANEL_DISTANCE, VR_PANEL_WIDTH, VR_SCREEN_DISTANCE, VR_SCREEN_WIDTH, VR_SNAP_ANGLES, VR_TURN_SPEED, VR_WORLD_SIZE, VrServer, VrSettings, VrTheme, VrView};
use std::sync::atomic::{AtomicU32, Ordering};

/// How long a short message stays up, in seconds.
pub const TOAST_SECONDS: f64 = 3.5;

/// Left and Right step through `count` choices; select moves to the next one, wrapping.
pub fn key_choice(keys: Option<NavInput>, current: Option<usize>, count: usize) -> Option<usize> {
    let keys = keys?;
    if count == 0 {
        return None;
    }
    // (With none lit, whichever key it is lights the first.)
    let Some(at) = current else { return (keys.left || keys.right || keys.select).then_some(0) };
    let next = if keys.left {
        at.checked_sub(1)?
    } else if keys.right {
        if at + 1 >= count {
            return None;
        }
        at + 1
    } else if keys.select {
        (at + 1) % count
    } else {
        return None;
    };
    (Some(next) != current).then_some(next)
}

/// Left and Right move a slider by `step`.
pub fn key_slide(keys: Option<NavInput>, value: &mut f32, min: f32, max: f32, step: f32) -> bool {
    let Some(keys) = keys else { return false };
    // To the next step that way: from between two steps (a value set by the mouse, by hand, or
    // worked out), to the nearer one beyond.
    let at = (*value - min) / step;
    let to = if keys.left {
        (at - 1e-3).ceil() - 1.0
    } else if keys.right {
        (at + 1e-3).floor() + 1.0
    } else {
        return false;
    };
    let next = (to * step + min).clamp(min, max);
    let changed = (next - *value).abs() > 1e-6;
    *value = next;
    changed
}

/// Left and Right as a stepper's -1 and +1.
pub fn key_step(keys: Option<NavInput>) -> i32 {
    match keys {
        Some(k) if k.left => -1,
        Some(k) if k.right => 1,
        _ => 0,
    }
}

/// A row of choices, changed by clicking or by Left and Right.
#[allow(clippy::too_many_arguments)]
pub fn choice_row(
    ui: &Ui,
    cx: &Cx,
    rows: &mut Rows,
    label: &str,
    id: &str,
    labels: &[&str],
    current: Option<usize>,
    enabled: bool,
) -> Option<usize> {
    let mut control = rows.labeled(ui, cx, label, enabled);
    // Many choices, or a phone's narrow screen: a line of their own where they need one.
    if (phone() || labels.len() > SIDE_BY_SIDE) && !widgets::segments_fit(cx, control, labels) {
        control = rows.strip(ROW);
    }
    let keyed = if enabled {
        key_choice(rows.keys(), current, labels.len())
    } else {
        None
    };
    if keyed.is_some() {
        cx.sfx(Sfx::Hover);
    }
    widgets::segmented(ui, cx, control, Id::new(id), labels, current, enabled).or(keyed)
}

/// The most choices a row has side by side; more go in a list.
const SIDE_BY_SIDE: usize = 4;

/// A row of choices, or a drop-down list where they are too many for a row (`popup` and `picked`
/// as in [`dropdown`]).
#[allow(clippy::too_many_arguments)]
pub fn choice_or_list(
    popup: &mut Option<Popup>,
    picked: &mut Option<(Id, usize)>,
    ui: &Ui,
    cx: &Cx,
    rows: &mut Rows,
    label: &str,
    id: &str,
    labels: &[&str],
    current: Option<usize>,
) -> Option<usize> {
    if labels.len() <= SIDE_BY_SIDE {
        return choice_row(ui, cx, rows, label, id, labels, current, true);
    }
    let control = rows.labeled(ui, cx, label, true);
    let shown = current.map_or("", |i| labels[i]);
    let items = labels.iter().map(|label| label.to_string()).collect();
    dropdown(popup, picked, ui, cx, control, Id::new(id), shown, items, current, rows.keys())
}

/// An Off / On row.
pub fn switch_row(ui: &Ui, cx: &Cx, rows: &mut Rows, label: &str, id: &str, value: &mut bool) {
    let control = rows.labeled(ui, cx, label, true);
    if let Some(k) = rows.keys() {
        let next = if k.left {
            false
        } else if k.right {
            true
        } else if k.select {
            !*value
        } else {
            *value
        };
        if next != *value {
            *value = next;
            cx.sfx(Sfx::Hover);
        }
    }
    widgets::toggle(ui, cx, control, Id::new(id), value, true);
}

/// A slider row; Left and Right move it by `key_step`.
#[allow(clippy::too_many_arguments)]
pub fn slider_row(
    ui: &Ui,
    cx: &Cx,
    rows: &mut Rows,
    label: &str,
    id: &str,
    value: &mut f32,
    (min, max, step, key_step): (f32, f32, f32, f32),
    text: impl Fn(f32) -> String,
    enabled: bool,
) {
    let control = rows.labeled(ui, cx, label, enabled);
    if enabled && key_slide(rows.keys(), value, min, max, key_step) {
        cx.sfx(Sfx::Hover);
    }
    let shown = text(*value);
    widgets::slider(ui, cx, control, Id::new(id), value, min, max, step, &shown, enabled);
}

/// The last row of a settings page: a button that puts the page's settings back to their
/// defaults. Returns whether it was pressed (clicked, or A on the row).
pub fn reset_row(ui: &Ui, cx: &Cx, rows: &mut Rows) -> bool {
    rows.space(10.0);
    let strip = rows.row(ui, cx, ROW);
    let reset = Rect::from_min_size(strip.min, vec2(230.0 * cx.s, strip.height()));
    let pressed = rows.keys().is_some_and(|k| k.select);
    if widgets::button(ui, cx, reset, Id::new("settings_defaults"), "Reset This Page", Kind::Quiet, true) || pressed {
        if pressed {
            cx.sfx(Sfx::Select);
        }
        return true;
    }
    false
}

/// An open drop-down list.
pub struct Popup {
    pub id: Id,
    /// The button the list hangs from.
    pub anchor: Rect,
    pub items: Vec<String>,
    pub selected: Option<usize>,
    /// The line the keyboard or gamepad is on.
    pub cursor: usize,
    /// When it opened: the press that opened it must not also pick from it.
    pub opened_at: f64,
}

/// A drop-down list: draws the closed field, opens the list on click (or A), steps through
/// it with Left and Right, and returns the index picked. `popup` is the list open on the page
/// and `picked` what was picked from it; [`draw_popup`] draws it and fills `picked` in.
#[allow(clippy::too_many_arguments)]
pub fn dropdown(
    popup: &mut Option<Popup>,
    picked: &mut Option<(Id, usize)>,
    ui: &Ui,
    cx: &Cx,
    rect: Rect,
    id: Id,
    current: &str,
    items: Vec<String>,
    selected: Option<usize>,
    keys: Option<NavInput>,
) -> Option<usize> {
    let open = popup.as_ref().is_some_and(|p| p.id == id);
    let enabled = !items.is_empty();
    // A scripted run (for screenshots) can ask for one list to be opened by name.
    let scripted = ui.ctx().data_mut(|d| {
        let key = Id::new("scripted_open_list");
        let wanted = d
            .get_temp::<String>(key)
            .is_some_and(|name| Id::new(name.as_str()) == id);
        if wanted {
            d.remove::<String>(key);
        }
        wanted
    });
    let stepped = match keys {
        Some(k) if k.left || k.right => key_choice(Some(k), selected, items.len()),
        _ => None,
    };
    // (A list with nothing in it, drawn as not to be used, opens by no means.)
    let pressed = enabled && keys.is_some_and(|k| k.select);
    if widgets::dropdown_button(ui, cx, rect, id, current, open, enabled) || (enabled && scripted) || pressed
    {
        if pressed {
            cx.sfx(Sfx::Select);
        }
        *popup = if open {
            None
        } else {
            Some(Popup {
                id,
                anchor: rect,
                cursor: selected.unwrap_or(0),
                items,
                selected,
                opened_at: cx.time,
            })
        };
    }
    if stepped.is_some() {
        cx.sfx(Sfx::Hover);
        return stepped;
    }
    match *picked {
        Some((from, index)) if from == id => {
            *picked = None;
            Some(index)
        }
        _ => None,
    }
}

/// Runs `draw` on a layer above the page, with a catcher under it covering `below`, so clicks
/// never reach the controls under it. `dim` darkens what is below. Returns true when the
/// catcher itself was clicked.
pub fn overlay(
    ctx: &egui::Context,
    cx: &Cx,
    name: &str,
    below: Rect,
    dim: f32,
    draw: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut missed = false;
    egui::Area::new(Id::new(("overlay", name)))
        .order(Order::Foreground)
        .fixed_pos(below.min)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.expand_to_include_rect(below);
            let catcher = ui.interact(
                below,
                Id::new(("overlay_catcher", name)),
                Sense::click_and_drag(),
            );
            missed = catcher.clicked();
            if dim > 0.0 {
                // Darkened the way the game darkens its own screens: its filler, tinted.
                cx.theme.fill(ui.painter(), below, fade(Color32::from_rgb(2, 4, 18), dim));
            }
            draw(ui);
        });
    missed
}

/// Draws the open drop-down list, if any, over everything, and moves through it with the keys.
/// A pick goes into `picked` (for [`dropdown`] to return next frame) and closes the list; a
/// click outside it (inside `below`), Back or Left closes it too.
pub fn draw_popup(
    popup: &mut Option<Popup>,
    picked: &mut Option<(Id, usize)>,
    ctx: &egui::Context,
    cx: &Cx,
    below: Rect,
) {
    let s = cx.s;
    let Some(open) = popup else { return };
    // The keys move through the list (not on the frame it opened, whose press opened it).
    let mut keyed_pick = None;
    let mut keyed_close = false;
    if open.opened_at < cx.time && !open.items.is_empty() {
        let nav = cx.nav;
        let last = open.items.len() - 1;
        if nav.up && open.cursor > 0 {
            open.cursor -= 1;
            cx.sfx(Sfx::Hover);
        }
        if nav.down && open.cursor < last {
            open.cursor += 1;
            cx.sfx(Sfx::Hover);
        }
        if nav.select {
            keyed_pick = Some(open.cursor.min(last));
            cx.sfx(Sfx::Select);
        }
        keyed_close = nav.back || nav.left;
    }
    let screen = ctx.screen_rect();
    // (Taller for a finger, and no more of them than a phone's screen has room for.)
    let row = if phone() { 46.0 } else { 38.0 } * s;
    let room = ((screen.height() - 44.0 * s) / row).max(1.0) as usize;
    let visible = open.items.len().clamp(1, room.min(9)) as f32;
    // Room inside the window's ring above and below the rows, and at the right for the
    // scroll marker.
    let inset = vec2(12.0 * s, 14.0 * s);
    let height = row * visible + inset.y * 2.0;
    // Below the field when there is room, otherwise above it.
    let room_below = open.anchor.bottom() + 4.0 * s + height <= screen.bottom() - 6.0 * s;
    let top = if room_below {
        open.anchor.bottom() + 4.0 * s
    } else {
        open.anchor.top() - 4.0 * s - height
    };
    // As wide as the field, or wider where a line needs it (see `widgets::list_item` for its
    // room), as far as the screen goes: it then reaches left from the field's right.
    let more = open.items.len() > visible as usize;
    let widest = open.items.iter().map(|item| cx.theme.measure(Face::Body, item, TEXT * s)).fold(0.0, f32::max);
    let needed = widest + row * 0.4 * 3.2 + inset.x * 2.0 + if more { 30.0 * s } else { 0.0 } + 4.0 * s;
    let width = open.anchor.width().max(needed).min(below.width() - 12.0 * s);
    let left = open.anchor.left().min(below.right() - 6.0 * s - width).max(below.left() + 6.0 * s);
    let list = Rect::from_min_size(pos2(left, top.min(screen.bottom() - 6.0 * s - height).max(screen.top() + 6.0 * s)), vec2(width, height));
    let id = open.id;
    let selected = open.selected;
    let cursor = open.cursor;
    let just_opened = open.opened_at == cx.time;
    let items = open.items.clone();
    let mut chosen = None;
    let missed = overlay(ctx, cx, "popup", below, 0.0, |ui| {
        // A list drops down as a white sheet in the window's teal ring.
        let mut style = cx.panel_style();
        style.rim = color::CHOSEN;
        style.top = color::PANEL_TOP;
        style.bottom = color::PANEL;
        style.corner = 16.0 * s;
        style.shadow_offset = vec2(3.0, 3.0) * s;
        cx.theme.game_box(ui.painter(), list, style);
        let inner = list.shrink2(inset);
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner), |ui| {
            let out = egui::ScrollArea::vertical()
                .id_salt(("popup_list", id))
                .auto_shrink([false, false])
                // Dragging is the scroll bar's job; dragging the list itself would pull it
                // the other way. (Not a finger's, which has no scroll bar.)
                .drag_to_scroll(phone())
                .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    let top_left = ui.cursor().min;
                    let width = ui.available_width() - if more { 30.0 * s } else { 0.0 };
                    for (i, item) in items.iter().enumerate() {
                        let rect = Rect::from_min_size(
                            pos2(top_left.x, top_left.y + row * i as f32),
                            vec2(width, row),
                        );
                        // (Opened at the line that is chosen, by the mouse too.)
                        if i == cursor && just_opened {
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                        } else if i == cursor && cx.nav.any() {
                            ui.scroll_to_rect(rect, None);
                        }
                        if widgets::list_item(
                            ui,
                            cx,
                            rect,
                            id.with(("item", i)),
                            item,
                            selected == Some(i),
                            i == cursor,
                        ) {
                            chosen = Some(i);
                        }
                    }
                    ui.allocate_rect(
                        Rect::from_min_size(top_left, vec2(width, row * items.len() as f32)),
                        Sense::hover(),
                    );
                });
            widgets::scroll_marker(ui, cx, &out);
        });
    });
    if let Some(index) = chosen.or(keyed_pick) {
        *picked = Some((id, index));
        *popup = None;
    } else if missed || keyed_close {
        *popup = None;
    }
}

/// Puts up a short message at the bottom for a few seconds.
pub fn show_toast(toast: &mut Option<(String, f64)>, text: impl Into<String>, now: f64) {
    *toast = Some((text.into(), now + TOAST_SECONDS));
}

/// The short message at the bottom, in the game's talk balloon, that fades away by itself.
pub fn draw_toast(ctx: &egui::Context, cx: &Cx, toast: &mut Option<(String, f64)>) {
    let Some((text, until)) = toast else { return };
    let remaining = (*until - cx.time) as f32;
    if remaining <= 0.0 {
        *toast = None;
        return;
    }
    let s = cx.s;
    let alpha = remaining.min(0.4) / 0.4;
    let painter = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("toast")));
    let screen = ctx.screen_rect();
    // One line in a balloon as wide as it, or more lines in one as wide as the screen allows.
    let most = screen.width() - 40.0 * s;
    let lines = cx.theme.wrap(Face::Body, text, TEXT * s, most - 72.0 * s);
    let widest = lines.iter().map(|l| cx.theme.measure(Face::Body, l, TEXT * s)).fold(0.0, f32::max);
    let line = 26.0 * s;
    let rect = Rect::from_center_size(
        pos2(screen.center().x, screen.bottom() - 100.0 * s - line * (lines.len() - 1) as f32 * 0.5),
        vec2((widest + 72.0 * s).min(most), 54.0 * s + line * (lines.len() - 1) as f32),
    );
    let style = widgets::faded(cx.balloon_style(), alpha);
    cx.theme.game_box(&painter, rect, style);
    for (i, text) in lines.iter().enumerate() {
        let at = pos2(rect.center().x, rect.center().y + line * (i as f32 - (lines.len() - 1) as f32 * 0.5));
        let drawn = cx.theme.text(&painter, Face::Body, at, Align2::CENTER_CENTER, text, TEXT * s, fade(color::INK, alpha));
        cx.theme.check_room(text, drawn, rect.shrink2(vec2(24.0 * s, 0.0)));
    }
}

/// The buttons that work a screen with what they do, right-aligned along `f`: '0' chooses and
/// '1' goes back, drawn as the buttons of the device in use (see [`Theme::show_prompts`]), or
/// as the game's own A and B pictures; then, with `arrows`, the game's up and down arrows and
/// "Move".
///
/// [`Theme::show_prompts`]: crate::ui::theme::Theme::show_prompts
pub fn button_hints(painter: &egui::Painter, cx: &Cx, f: Rect, hints: &[(char, &str)], arrows: bool) {
    let s = cx.s;
    let mut x = f.right();
    let icon = 26.0 * s;
    for (glyph, label) in hints.iter().rev() {
        let text = cx.theme.text_ink(
            painter,
            Face::Body,
            pos2(x, f.center().y),
            Align2::RIGHT_CENTER,
            label,
            TEXT * s,
            cx.white_ink(),
        );
        let rect = Rect::from_center_size(
            pos2(text.left() - 6.0 * s - icon * 0.5, f.center().y),
            vec2(icon, icon),
        );
        let symbol = match glyph {
            '0' | '1' => crate::prompts::menu_symbol(*glyph == '0', cx.theme.prompts()),
            _ => None,
        };
        let drawn = symbol
            .and_then(|symbol| cx.theme.prompt(painter, symbol, rect.right_center(), icon))
            .or_else(|| cx.theme.icon(painter, *glyph, rect, Color32::WHITE));
        x = drawn.map_or(text.left(), |r| r.left()) - 26.0 * s;
    }
    // Arrows move the cursor: the game's arrow, up and down.
    if arrows && cx.theme.has(Pic::Arrow) {
        let label = cx.theme.text_ink(
            painter,
            Face::Body,
            pos2(x, f.center().y),
            Align2::RIGHT_CENTER,
            "Move",
            TEXT * s,
            cx.white_ink(),
        );
        let mid = pos2(label.left() - 18.0 * s, f.center().y);
        cx.theme.text(
            painter,
            Face::Body,
            mid,
            Align2::CENTER_CENTER,
            &format!("{}{}", cx.theme.arrow_up, cx.theme.arrow_down),
            TEXT * s,
            Color32::from_rgb(255, 216, 72),
        );
    }
}

/// "Saved", with the game's tick, in a settings window's top band for a moment after its
/// settings were written (at `saved_at`): they are written by themselves.
pub fn saved_mark(ui: &Ui, cx: &Cx, panel: Rect, saved_at: Option<f64>) {
    let Some(at) = saved_at else { return };
    let s = cx.s;
    let alpha = (1.0 - ((cx.time - at) as f32 - 1.6) / 0.6).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    // The window's top band.
    let head = Rect::from_min_size(
        panel.min + vec2(32.0 * s, 10.0 * s),
        vec2(panel.width() - 64.0 * s, (widgets::BAND_TOP - 12.0) * s),
    );
    let text = cx.theme.text(
        ui.painter(),
        Face::Body,
        head.right_center(),
        Align2::RIGHT_CENTER,
        "Saved",
        TEXT * s,
        fade(Color32::WHITE, alpha),
    );
    cx.theme.pic(
        ui.painter(),
        Pic::Check,
        Rect::from_center_size(pos2(text.left() - 16.0 * s, text.center().y), vec2(20.0 * s, 20.0 * s)),
        fade(Color32::WHITE, alpha),
        false,
    );
}

/// The part of a settings window (see [`widgets::panel`]) its rows go in: the white sheet
/// between its top and bottom bands.
pub fn panel_content(panel: Rect, s: f32) -> Rect {
    Rect::from_min_max(
        pos2(panel.left() + 12.0 * s, panel.top() + (widgets::BAND_TOP + 10.0) * s),
        pos2(panel.right() - 24.0 * s, panel.bottom() - (widgets::BAND_BOTTOM + 8.0) * s),
    )
}

/// How far down, in points, a page's rows are scrolled for a scripted screenshot of its lower
/// part (the launcher's `--scroll`); zero leaves them where the keys and the wheel put them.
/// Kept as the bits of an `f32`.
static SHOT_SCROLL: AtomicU32 = AtomicU32::new(0);

/// Holds every page's rows this far down (in points), for scripted screenshots.
pub fn set_shot_scroll(points: f32) {
    SHOT_SCROLL.store(points.max(0.0).to_bits(), Ordering::Relaxed);
}

/// A scrolling area inside `rect` whose rows the keys can move through: `focus` is the row the
/// keys are on (`None` while they are elsewhere; not marked while a finger works the page),
/// `scroll_to` brings it into view. Returns how many rows `draw` laid out.
#[allow(clippy::too_many_arguments)]
pub fn scrolled_rows(
    ui: &mut Ui,
    cx: &Cx,
    rect: Rect,
    salt: impl std::hash::Hash,
    nav: NavInput,
    focus: Option<usize>,
    scroll_to: bool,
    draw: impl FnOnce(&mut Ui, &mut Rows),
) -> Option<usize> {
    let s = cx.s;
    let focus = focus.filter(|_| !by_finger());
    let mut count = None;
    // The label column fits the widest label the page drew the frame before (up to half the
    // width): the labels are words of the game's language, and some are longer than English's.
    let widest_key = Id::new(("widest label", &salt));
    let widest = ui.ctx().data(|d| d.get_temp::<f32>(widest_key)).unwrap_or(0.0);
    let mut widest_now = 0.0;
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect), |ui| {
        let mut area = egui::ScrollArea::vertical()
            .id_salt(salt)
            .auto_shrink([false, false])
            // Dragging is the scroll bar's job; dragging the page itself would pull it
            // the other way. (Not a finger's, which has no scroll bar.)
            .drag_to_scroll(phone())
            // The scroll position is shown with the game's own pieces instead.
            .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden);
        let shot = f32::from_bits(SHOT_SCROLL.load(Ordering::Relaxed));
        if shot > 0.0 {
            area = area.vertical_scroll_offset(shot * s);
        }
        let out = area.show(ui, |ui| {
            let top_left = ui.cursor().min;
            // Room at the left for the row arrow, at the right for the scroll marker.
            let area = Rect::from_min_size(
                top_left + vec2(26.0 * s, 4.0 * s),
                vec2(ui.available_width() - 44.0 * s, 0.0),
            );
            let mut rows = Rows::new(area, s).with_focus(focus, nav);
            rows.fit_width(widest * s);
            draw(ui, &mut rows);
            widest_now = rows.widest_label / s;
            let used = rows.y - top_left.y + 8.0 * s;
            ui.allocate_rect(
                Rect::from_min_size(top_left, vec2(area.width(), used)),
                Sense::hover(),
            );
            if let (true, Some(row)) = (scroll_to, rows.focused_rect) {
                ui.scroll_to_rect(row.expand(30.0 * s), None);
            }
            count = Some(rows.count);
        });
        widgets::scroll_marker(ui, cx, &out);
    });
    if widest_now != widest {
        ui.ctx().data_mut(|d| d.insert_temp(widest_key, widest_now));
    }
    count
}

/// What the VR page needs from the program showing it, beside the settings themselves.
pub struct VrPage<'a> {
    pub vr: &'a mut VrSettings,
    /// The page's drop-down list and what was picked from it (see [`dropdown`]).
    pub popup: &'a mut Option<Popup>,
    pub picked: &'a mut Option<(Id, usize)>,
    /// The short message at the bottom (see [`show_toast`]).
    pub toast: &'a mut Option<(String, f64)>,
    /// Puts the screen in front of where the player is looking; returns what to tell them.
    pub recenter: &'a mut dyn FnMut() -> &'static str,
    /// A line under VR mode saying when a change to it takes effect, if not at once.
    pub mode_note: Option<&'a str>,
}

/// The VR page: the mode and the place, the screen's size, distance, curve and position, and
/// the headset's resolution per eye.
pub fn vr_page(ui: &Ui, cx: &Cx, rows: &mut Rows, page: VrPage) {
    let VrPage { vr, popup, picked, toast, recenter, mode_note } = page;
    let s = cx.s;
    if cfg!(target_os = "macos") {
        // (The page is not offered there; this is for a program that shows it anyway.)
        rows.heading(ui, cx, "VR theater");
        rows.note(ui, cx, "VR is not available on macOS.", color::FAINT);
        return;
    }
    rows.heading(ui, cx, "VR");
    switch_row(ui, cx, rows, "VR mode", "vr_enabled", &mut vr.enabled);
    rows.note(
        ui,
        cx,
        "Plays in your headset, as the VR view below shows it.",
        color::FAINT,
    );
    if let Some(note) = mode_note {
        rows.note(ui, cx, note, color::WARN);
    }

    let servers = VrServer::offered();
    let control = rows.labeled(ui, cx, "VR server", true);
    let keys = rows.keys();
    let items: Vec<String> = servers.iter().map(|v| v.label().to_string()).collect();
    let current = servers.iter().position(|v| *v == vr.server);
    if let Some(i) = dropdown(popup, picked, ui, cx, control, Id::new("vr_server"), vr.server.label(), items, current, keys) {
        vr.server = servers[i];
    }
    rows.note(
        ui,
        cx,
        if cfg!(windows) {
            "Auto: the system's active VR runtime, then Virtual Desktop, Meta Link and SteamVR, whichever runs. One chosen here goes first. From the next start."
        } else {
            "Auto: WiVRn, Monado and SteamVR (ALVR too), whichever runs, then the system's active VR runtime. One chosen here goes first. From the next start."
        },
        color::FAINT,
    );

    let views = VrView::ALL;
    let labels: Vec<&str> = views.iter().map(|v| v.label()).collect();
    let current = views.iter().position(|v| *v == vr.view);
    if let Some(i) = choice_row(ui, cx, rows, "VR view", "vr_view", &labels, current, true) {
        vr.view = views[i];
    }
    rows.note(
        ui,
        cx,
        "Theater: the game on a big screen in a room of its own. Immersive: the game's world all round you, from its own camera, which your head looks round in. First person: from Mario's own eyes.",
        color::FAINT,
    );
    rows.note(ui, cx, "In the headset the game is drawn without path tracing and without an upscaler: those are for the window.", color::FAINT);

    rows.space(8.0);
    rows.heading(ui, cx, "Immersive and First person");
    let turns = ["Snap", "Smooth"];
    if let Some(i) = choice_row(ui, cx, rows, "Turning", "vr_snap_turn", &turns, Some(usize::from(!vr.snap_turn)), true) {
        vr.snap_turn = i == 0;
    }
    let angles: Vec<String> = VR_SNAP_ANGLES.iter().map(|a| format!("{a:.0}°")).collect();
    let labels: Vec<&str> = angles.iter().map(String::as_str).collect();
    let current = VR_SNAP_ANGLES.iter().position(|a| *a == vr.snap_angle);
    if let Some(i) = choice_row(ui, cx, rows, "Snap angle", "vr_snap_angle", &labels, current, vr.snap_turn) {
        vr.snap_angle = VR_SNAP_ANGLES[i];
    }
    slider_row(
        ui,
        cx,
        rows,
        "Turn speed",
        "vr_turn_speed",
        &mut vr.turn_speed,
        (VR_TURN_SPEED.0, VR_TURN_SPEED.1, 5.0, 15.0),
        |v| format!("{v:.0}° a second"),
        !vr.snap_turn,
    );
    rows.note(ui, cx, "First person: the right stick turns you, a step at a time or smoothly.", color::FAINT);
    slider_row(
        ui,
        cx,
        rows,
        "World size",
        if vr.view == VrView::Immersive { "vr_immersive_world_size" } else { "vr_world_size" },
        if vr.view == VrView::Immersive { &mut vr.immersive_world_size } else { &mut vr.world_size },
        (VR_WORLD_SIZE.0, VR_WORLD_SIZE.1, 0.05, 0.05),
        |v| if v >= 0.995 { "Life size".to_string() } else { format!("{:.0}% of life size", v * 100.0) },
        true,
    );
    if vr.view == VrView::Immersive {
        switch_row(ui, cx, rows, "Aim around you", "vr_immersive_aim", &mut vr.immersive_aim);
        slider_row(ui, cx, rows, "Automatic camera motion", "vr_camera_follow", &mut vr.camera_follow,
            (0.0, 1.0, 0.05, 0.05), |v| format!("{:.0}%", v * 100.0), true);
        rows.note(ui, cx, "At zero the camera follows your position without automatic turns. Head tracking stays live.", color::FAINT);
    }
    let note = if vr.view == VrView::Immersive {
        "Immersive keeps its own world size. A smaller world makes camera movement feel shorter."
    } else {
        "First person: how big the world is around you. Smaller is easier to get around in; at life size Mario is as tall as you."
    };
    rows.note(ui, cx, note, color::FAINT);
    slider_row(
        ui,
        cx,
        rows,
        "Comfort vignette",
        "vr_vignette",
        &mut vr.vignette,
        (0.0, 1.0, 0.01, 0.05),
        |v| if v <= 0.0 { "Off".to_string() } else { format!("{:.0}%", v * 100.0) },
        true,
    );
    rows.note(ui, cx, "First person, in play: the edges of your view darken while you turn or move, which eases motion sickness.", color::FAINT);
    slider_row(
        ui,
        cx,
        rows,
        "Panel width",
        "vr_panel_width",
        &mut vr.panel_width,
        (VR_PANEL_WIDTH.0, VR_PANEL_WIDTH.1, 0.1, 0.1),
        |v| format!("{v:.1} m"),
        true,
    );
    slider_row(
        ui,
        cx,
        rows,
        "Panel distance",
        "vr_panel_distance",
        &mut vr.panel_distance,
        (VR_PANEL_DISTANCE.0, VR_PANEL_DISTANCE.1, 0.05, 0.1),
        |v| format!("{v:.2} m away"),
        true,
    );
    rows.note(ui, cx, "The panel the game's HUD and menus are on, in front of you.", color::FAINT);
    let players = ["1P", "2P"];
    if let Some(i) = choice_row(ui, cx, rows, "Player Count", "vr_player_count", &players, Some(usize::from(vr.two_players)), true) {
        vr.two_players = i == 1;
    }
    rows.note(ui, cx, "First person: with 2P, the window shows the game in third person, for a second player to play on.", color::FAINT);

    rows.space(8.0);
    rows.heading(ui, cx, "VR theater");
    let themes = VrTheme::ALL;
    let control = rows.labeled(ui, cx, "Place", true);
    let keys = rows.keys();
    let items: Vec<String> = themes.iter().map(|t| t.label().to_string()).collect();
    let current = themes.iter().position(|t| *t == vr.theme);
    if let Some(i) = dropdown(popup, picked, ui, cx, control, Id::new("vr_theme"), vr.theme.label(), items, current, keys) {
        vr.theme = themes[i];
    }
    rows.note(ui, cx, "You sit in the world map's own scenery, moving with its own animations.", color::FAINT);

    rows.space(8.0);
    rows.heading(ui, cx, "Screen");
    let shape = vr.clone();
    slider_row(
        ui,
        cx,
        rows,
        "Width",
        "vr_width",
        &mut vr.screen_width,
        (VR_SCREEN_WIDTH.0, VR_SCREEN_WIDTH.1, 0.1, 0.25),
        |v| {
            let fills = VrSettings { screen_width: v, ..shape.clone() }.degrees_wide();
            format!("{v:.1} m  ({fills:.0}° of your view)")
        },
        true,
    );
    slider_row(
        ui,
        cx,
        rows,
        "Distance",
        "vr_distance",
        &mut vr.screen_distance,
        (VR_SCREEN_DISTANCE.0, VR_SCREEN_DISTANCE.1, 0.05, 0.1),
        |v| format!("{v:.2} m away"),
        true,
    );
    let mut bend = vr.bend();
    let shape = vr.clone();
    slider_row(
        ui,
        cx,
        rows,
        "Curve",
        "vr_curve_bend",
        &mut bend,
        (VR_CURVE_BEND.0, VR_CURVE_BEND.1, 0.01, 0.05),
        |v| {
            let mut curved = shape.clone();
            curved.set_bend(v);
            let fills = curved.degrees_wide();
            match ScreenCurve::of_bend(v) {
                Some(preset) => format!("{:.0}%  {}, {fills:.0}°", v * 100.0, preset.label()),
                None => format!("{:.0}%  {fills:.0}°", v * 100.0),
            }
        },
        true,
    );
    if (bend - vr.bend()).abs() >= BEND_SAME / 2.0 {
        vr.set_bend(bend);
    }
    let curves = ScreenCurve::ALL;
    let labels: Vec<&str> = curves.iter().map(|c| c.label()).collect();
    // (lit only while the slider is exactly on it)
    let current = ScreenCurve::of_bend(vr.bend()).and_then(|on| curves.iter().position(|c| *c == on));
    if let Some(i) = choice_row(ui, cx, rows, "Curve (Presets)", "vr_curve", &labels, current, true) {
        vr.set_curve(curves[i]);
    }
    let control = rows.labeled(ui, cx, "Position", true);
    let button = Rect::from_min_size(control.min, vec2((200.0 * s).min(control.width()), control.height()));
    let pressed = rows.keys().is_some_and(|k| k.select);
    if widgets::button(ui, cx, button, Id::new("vr_recenter"), "Recenter", Kind::Quiet, true) || pressed {
        if pressed {
            cx.sfx(Sfx::Select);
        }
        let now = ui.input(|i| i.time);
        show_toast(toast, recenter(), now);
    }
    rows.note(
        ui,
        cx,
        "Puts the screen in front of where you are looking. In the game, hold both grips for a second.",
        color::FAINT,
    );


    rows.space(8.0);
    rows.heading(ui, cx, "Headset");
    let name = |r: EyeResolution| match r {
        EyeResolution::Auto => "Auto".to_string(),
        EyeResolution::Fixed { width, height } => match EYE_RESOLUTIONS.iter().find(|e| (e.0, e.1) == (width, height)) {
            Some((_, _, headsets)) => format!("{width} x {height}  ({headsets})"),
            None => format!("{width} x {height}"),
        },
    };
    let choices: Vec<EyeResolution> = std::iter::once(EyeResolution::Auto)
        .chain(EYE_RESOLUTIONS.iter().map(|&(width, height, _)| EyeResolution::Fixed { width, height }))
        .collect();
    let resolution = vr.eye_resolution;
    let control = rows.labeled(ui, cx, "Resolution per eye", true);
    let keys = rows.keys();
    let items: Vec<String> = choices.iter().map(|&r| name(r)).collect();
    let current = choices.iter().position(|r| *r == resolution);
    if let Some(i) = dropdown(popup, picked, ui, cx, control, Id::new("vr_resolution"), &name(resolution), items, current, keys) {
        vr.eye_resolution = choices[i];
    }
    rows.note(
        ui,
        cx,
        "Auto follows the size the runtime recommends per eye: SteamVR's resolution setting, or Meta Link's.",
        color::FAINT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_step_through_choices_and_sliders() {
        let right = Some(NavInput {
            right: true,
            ..Default::default()
        });
        let left = Some(NavInput {
            left: true,
            ..Default::default()
        });
        let select = Some(NavInput {
            select: true,
            ..Default::default()
        });
        assert_eq!(key_choice(right, Some(0), 3), Some(1));
        assert_eq!(key_choice(right, Some(2), 3), None, "stops at the end");
        assert_eq!(key_choice(left, Some(0), 3), None);
        assert_eq!(key_choice(left, Some(2), 3), Some(1));
        assert_eq!(key_choice(select, Some(2), 3), Some(0), "A wraps round");
        assert_eq!(key_choice(None, Some(1), 3), None);

        let mut v = 0.5;
        assert!(key_slide(right, &mut v, 0.0, 1.0, 0.05));
        assert!((v - 0.55).abs() < 1e-6);
        let mut v = 0.98;
        assert!(key_slide(right, &mut v, 0.0, 1.0, 0.05));
        assert_eq!(v, 1.0);
        assert!(!key_slide(right, &mut v, 0.0, 1.0, 0.05));
        assert_eq!(key_step(left), -1);
        assert_eq!(key_step(select), 0);
    }

    #[test]
    fn a_toast_lasts_its_time() {
        let mut toast = None;
        show_toast(&mut toast, "Hello", 10.0);
        assert_eq!(toast, Some(("Hello".to_string(), 10.0 + TOAST_SECONDS)));
    }
}
