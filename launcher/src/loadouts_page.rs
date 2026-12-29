//! The Mods screen's Loadouts: the mods turned on saved by name, and used again with a press
//! ([`crate::loadouts`]). Save as New keeps them under a name of its own (renamed later, so a
//! gamepad needs no keyboard), Save to keeps them in the loadout they were changed from, and
//! each loadout's row has Use, Rename and Remove. Installed says which loadout is in use.

use crate::loadouts::{self, Refused};
use crate::mods_page::{DOT, View, clear_of_marker, line};
use crate::state::{Focus, Screen, State};
use crate::ui::text_field::{text_field, type_into};
use crate::ui::theme::{CutKind, Face};
use crate::ui::widgets::{self, Kind, ROW, Rows, SMALL, TEXT};
use crate::ui::{Cx, NavInput, Sfx, color};
use egui::{Id, Rect, Ui, pos2, vec2};

/// A loadout's name being typed.
pub(crate) struct Renaming {
    id: String,
    text: String,
}

/// The Loadouts view's own state.
#[derive(Default)]
pub(crate) struct LoadoutsView {
    /// The loadout last used or saved while the launcher has been open: the one the mods turned
    /// on are a changed copy of, while no loadout has them.
    last: Option<String>,
    /// The row and the button (Use, Rename, Remove) the keys are on.
    column: Option<(usize, usize)>,
    pub(crate) renaming: Option<Renaming>,
    /// The loadout whose Remove was pressed, asked about from the next frame: the press must not
    /// also answer the question.
    remove_next: Option<String>,
    /// The loadout asked about, and the question's button the keys are on.
    remove: Option<String>,
    remove_focus: usize,
}

/// What was pressed on the view.
enum Act {
    SaveNew,
    SaveOver(String),
    Use(String),
    Rename(String),
    Remove(String),
}

/// The buttons on a loadout's row, left to right.
const BUTTONS: [&str; 3] = ["Use", "Rename", "Remove"];

/// The width of one of a row's buttons.
const BUTTON_WIDTH: f32 = 116.0;

/// A row with one button at its left, as wide as its label needs. Returns whether it was pressed.
#[track_caller]
fn button_row(ui: &Ui, cx: &Cx, rows: &mut Rows, id: Id, label: &str) -> bool {
    let s = cx.s;
    let rect = rows.row(ui, cx, ROW);
    let pressed = rows.keys().is_some_and(|k| k.select);
    let width = (cx.theme.measure(Face::Body, label, TEXT * s) + 56.0 * s).clamp(220.0 * s, rect.width());
    let kind = if rows.keys().is_some() { Kind::Primary } else { Kind::Normal };
    let clicked = widgets::button(ui, cx, Rect::from_min_size(rect.min, vec2(width, rect.height())), id, label, kind, true);
    if clicked || pressed {
        cx.sfx(Sfx::Select);
    }
    clicked || pressed
}

/// The places of `count` buttons at the right end of `rect`, left to right.
fn buttons_at(cx: &Cx, rect: Rect, count: usize) -> Vec<Rect> {
    let (width, gap) = (BUTTON_WIDTH * cx.s, 8.0 * cx.s);
    (0..count)
        .map(|i| {
            let right = rect.right() - (count - 1 - i) as f32 * (width + gap);
            Rect::from_min_max(pos2((right - width).max(rect.left()), rect.top()), pos2(right, rect.bottom()))
        })
        .collect()
}

/// A loadout's row: its name (`current`: the one in use, lit), and Use, Rename and Remove. With
/// the keys on the row, Left and Right go between the buttons (`column`) and Enter presses the
/// one they are on. Returns the button pressed.
fn loadout_row(ui: &Ui, cx: &Cx, rows: &mut Rows, id: &str, name: &str, current: bool, column: &mut usize) -> Option<usize> {
    let s = cx.s;
    let rect = rows.row(ui, cx, ROW);
    let keys = rows.keys();
    if let Some(k) = keys {
        let moved = if k.right { (*column + 1).min(BUTTONS.len() - 1) } else if k.left { column.saturating_sub(1) } else { *column };
        if moved != *column {
            *column = moved;
            cx.sfx(Sfx::Hover);
        }
    }
    let buttons = buttons_at(cx, rect, BUTTONS.len());
    let name_rect = Rect::from_min_max(pos2(rect.left() + 8.0 * s, rect.top()), pos2(buttons[0].left() - 12.0 * s, rect.bottom()));
    cx.theme.words().keep(name);
    line(ui, cx, name_rect, name, TEXT * s, if current { color::CHOSEN } else { color::TEXT }, CutKind::ElidedUnknown);
    let mut pressed = None;
    for (i, (label, at)) in BUTTONS.iter().zip(buttons).enumerate() {
        let kind = if keys.is_some() && *column == i { Kind::Primary } else { Kind::Normal };
        if widgets::button(ui, cx, at, Id::new(("loadout_button", id, i)), label, kind, true) {
            pressed = Some(i);
        }
    }
    if keys.is_some_and(|k| k.select) {
        pressed = Some(*column);
    }
    if pressed.is_some() {
        cx.sfx(Sfx::Select);
    }
    pressed
}

/// How a name being typed ended this frame.
#[derive(PartialEq)]
enum Typed {
    Save,
    Cancel,
}

/// A loadout's row while its name is typed: the box, and Save and Cancel. A click elsewhere is
/// a Cancel.
fn rename_row(ui: &Ui, cx: &Cx, rows: &mut Rows, renaming: &Renaming) -> Option<Typed> {
    let rect = rows.box_row(ROW);
    let buttons = buttons_at(cx, rect, 2);
    let field = Rect::from_min_max(rect.min, pos2(buttons[0].left() - 8.0 * cx.s, rect.bottom()));
    cx.theme.words().keep(&renaming.text);
    let mut typing = true;
    text_field(ui, cx, field, Id::new(("loadout_name", renaming.id.as_str())), &renaming.text, "Loadout name", &mut typing, true, false);
    let save = widgets::button(ui, cx, buttons[0], Id::new(("loadout_name_save", renaming.id.as_str())), "Save", Kind::Primary, true);
    let cancel = widgets::button(ui, cx, buttons[1], Id::new(("loadout_name_cancel", renaming.id.as_str())), "Cancel", Kind::Normal, true);
    if save {
        Some(Typed::Save)
    } else if cancel || !typing {
        Some(Typed::Cancel)
    } else {
        None
    }
}

/// What the faint line under a loadout's row says: how many mods it has, how many of them are
/// not installed, and their names in their order.
fn summary(cx: &Cx, mods: &[String], missing: usize) -> String {
    let count = match mods.len() {
        0 => "No mods".to_string(),
        1 => "1 mod".to_string(),
        n => format!("{n} mods"),
    };
    let mut parts = vec![cx.theme.say(&count).into_owned()];
    if missing > 0 {
        parts.push(cx.theme.say(&format!("{missing} not installed")).into_owned());
    }
    if !mods.is_empty() {
        parts.push(mods.join(", "));
    }
    let text = parts.join(DOT);
    cx.theme.words().keep(&text);
    text
}

impl State {
    /// Opens the Loadouts view, the keys on the loadout in use (or on Save as New).
    pub(crate) fn open_loadouts(&mut self) {
        self.mods.view = View::Loadouts;
        self.mods.status.clear();
        self.mods.loadouts.renaming = None;
        self.refresh_mods();
        self.enter_panel();
        let all = &self.settings.launcher.loadouts;
        if let Some(current) = loadouts::current(all, &self.settings.game.mods, &self.mods.installed) {
            self.row = 1 + loadouts::in_order(all).iter().position(|(id, _)| *id == current).unwrap_or(0);
        }
    }

    /// The loadout the mods turned on were changed from, while no loadout has them.
    fn changed_from(&self, current: Option<&String>) -> Option<String> {
        let all = &self.settings.launcher.loadouts;
        if current.is_some() {
            return None;
        }
        self.mods.loadouts.last.clone().filter(|id| all.contains_key(id))
    }

    /// Whether a loadout's name is being typed: the keys are its, not the menus'.
    pub(crate) fn renaming_loadout(&self) -> bool {
        self.mods.loadouts.renaming.is_some() && self.screen == Screen::Mods && self.mods.view == View::Loadouts && !self.game_running
    }

    /// While a loadout's name is typed, the gamepad's presses are its: A saves it, B leaves it as it
    /// was, and none moves anything else. It ends when the view is left.
    pub(crate) fn loadout_name_keys(&mut self, nav: &mut NavInput) {
        if self.mods.loadouts.renaming.is_none() {
            return;
        }
        if self.mods.view != View::Loadouts || self.focus != Focus::Panel {
            self.mods.loadouts.renaming = None;
            return;
        }
        if nav.select {
            self.save_name();
        } else if nav.back {
            self.mods.loadouts.renaming = None;
        }
        *nav = NavInput::default();
    }

    /// Saves the name being typed: a blank one changes nothing; one another loadout has is said
    /// so, and the box stays.
    fn save_name(&mut self) {
        let Some(renaming) = &self.mods.loadouts.renaming else { return };
        match loadouts::rename(&mut self.settings.launcher.loadouts, &renaming.id, &renaming.text) {
            Ok(changed) => {
                if changed {
                    let name = &self.settings.launcher.loadouts[&renaming.id].name;
                    self.mods.status = format!("Renamed to {name}.");
                }
                self.mods.loadouts.renaming = None;
            }
            Err(Refused::Taken) => self.mods.status = "Another loadout has that name: choose another.".into(),
            Err(_) => {
                self.mods.status = "That loadout is not there any more.".into();
                self.mods.loadouts.renaming = None;
            }
        }
    }

    /// The line at the top of Installed: which loadout is in use, and a button to the loadouts.
    pub(crate) fn loadout_line(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows) {
        let s = cx.s;
        let rect = rows.strip(ROW);
        let all = &self.settings.launcher.loadouts;
        let current = loadouts::current(all, &self.settings.game.mods, &self.mods.installed);
        let said = match (current, self.changed_from(current)) {
            (Some(id), _) => format!("Loadout: {}", all[id].name),
            (None, Some(id)) => format!("Loadout: {} (changed)", all[&id].name),
            (None, None) => "No saved loadout has these mods".into(),
        };
        let width = (cx.theme.measure(Face::Body, "Loadouts", TEXT * s) + 48.0 * s).max(BUTTON_WIDTH * s);
        let button = Rect::from_min_max(pos2(rect.right() - width, rect.top()), rect.max);
        let text = Rect::from_min_max(pos2(rect.left() + 8.0 * s, rect.top()), pos2(button.left() - 12.0 * s, rect.bottom()));
        line(ui, cx, text, &said, SMALL * s, color::DIM, CutKind::ElidedUnknown);
        if widgets::button(ui, cx, button, Id::new("loadouts_open"), "Loadouts", Kind::Normal, true) {
            cx.sfx(Sfx::Select);
            self.open_loadouts();
        }
    }

    pub(crate) fn draw_loadouts(&mut self, ui: &mut Ui, cx: &Cx, content: Rect, keys: NavInput) {
        if let Some(renaming) = &mut self.mods.loadouts.renaming {
            let typed = type_into(ui.ctx(), &mut renaming.text, loadouts::NAME_MOST);
            if typed.enter {
                self.save_name();
            } else if typed.escape {
                self.mods.loadouts.renaming = None;
            }
            // The caret blinks.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        let mut act = None;
        let mut name_typed = None;
        self.scrolled_rows(ui, cx, content, "mods_loadouts", keys, |state, ui, rows| {
            clear_of_marker(rows);
            let first = rows.y;
            let all = &state.settings.launcher.loadouts;
            let current = loadouts::current(all, &state.settings.game.mods, &state.mods.installed);
            let changed_from = state.changed_from(current);
            if button_row(ui, cx, rows, Id::new("loadouts_save_new"), "Save as New") {
                act = Some(Act::SaveNew);
            }
            if let Some(id) = &changed_from {
                cx.theme.words().keep(&all[id].name);
                if button_row(ui, cx, rows, Id::new("loadouts_save_over"), &format!("Save to {}", all[id].name)) {
                    act = Some(Act::SaveOver(id.clone()));
                }
            }
            rows.space(6.0);
            let installed: std::collections::HashSet<_> = state.mods.installed.iter().collect();
            let mut missing_names = std::collections::HashSet::new();
            if all.is_empty() {
                rows.note(ui, cx, "No loadouts yet. Save as New keeps the mods turned on, in their order, to turn on together again with Use.", color::FAINT);
            }
            for (id, loadout) in loadouts::in_order(all) {
                let index = rows.count;
                match state.mods.loadouts.renaming.as_ref().filter(|r| r.id == *id) {
                    Some(renaming) => name_typed = rename_row(ui, cx, rows, renaming),
                    None => {
                        let mut column = state.mods.loadouts.column.filter(|(row, _)| *row == index).map_or(0, |(_, c)| c);
                        let pressed = loadout_row(ui, cx, rows, id, &loadout.name, current == Some(id), &mut column);
                        if rows.keys().is_some() {
                            state.mods.loadouts.column = Some((index, column));
                        }
                        match pressed {
                            Some(0) => act = Some(Act::Use(id.clone())),
                            Some(1) => act = Some(Act::Rename(id.clone())),
                            Some(2) => act = Some(Act::Remove(id.clone())),
                            _ => {}
                        }
                    }
                }
                missing_names.clear();
                let missing = loadout.mods.iter().filter(|m| !installed.contains(m) && missing_names.insert(*m)).count();
                let strip = rows.strip(20.0);
                let detail = Rect::from_min_max(pos2(strip.left() + 8.0 * cx.s, strip.top()), strip.max);
                line(ui, cx, detail, &summary(cx, &loadout.mods, missing), SMALL * cx.s, color::FAINT, CutKind::ElidedUnknown);
                rows.space(4.0);
            }
            state.mods.extent = Some((first, rows.y));
        });
        match name_typed {
            Some(Typed::Save) => self.save_name(),
            Some(Typed::Cancel) => self.mods.loadouts.renaming = None,
            None => {}
        }
        if let Some(act) = act {
            self.act_on_loadout(act);
        }
    }

    fn act_on_loadout(&mut self, act: Act) {
        let all = &mut self.settings.launcher.loadouts;
        let mods = self.settings.game.mods.clone();
        match act {
            Act::SaveNew => match loadouts::save_as_new(all, &mods) {
                Ok(id) => {
                    self.mods.status = format!("Saved as {}.", all[&id].name);
                    self.mods.loadouts.last = Some(id);
                }
                Err(_) => self.mods.status = format!("{} loadouts is the most there can be: remove one first.", loadouts::MOST),
            },
            Act::SaveOver(id) => match loadouts::save_over(all, &id, &mods) {
                Ok(()) => {
                    self.mods.status = format!("Saved to {}.", all[&id].name);
                    self.mods.loadouts.last = Some(id);
                }
                Err(_) => self.mods.status = "That loadout is not there any more.".into(),
            },
            Act::Use(id) => self.use_loadout(&id),
            Act::Rename(id) => {
                let text = all.get(&id).map(|l| l.name.clone()).unwrap_or_default();
                self.mods.loadouts.renaming = Some(Renaming { id, text });
                self.mods.status.clear();
            }
            Act::Remove(id) => self.mods.loadouts.remove_next = Some(id),
        }
    }

    /// Turns on exactly loadout `id`'s mods that are installed, in its order, and every other off.
    /// Allowed while the game runs: the game reads the mods turned on when it starts.
    fn use_loadout(&mut self, id: &str) {
        self.refresh_mods();
        let Some(loadout) = self.settings.launcher.loadouts.get(id) else {
            self.mods.status = "That loadout is not there any more.".into();
            return;
        };
        let used = loadouts::switch(loadout, &self.mods.installed);
        let name = loadout.name.clone();
        self.settings.game.mods = used.mods;
        self.mods.loadouts.last = Some(id.to_string());
        self.mods.status = match used.missing.as_slice() {
            [] => format!("{name} is in use: it plays from the game's next start."),
            // The loadout's row is lit as the one in use, so the foot's room goes to the mods left off.
            [one] => format!("In use. Not installed, so left off: {one}."),
            many => format!("In use. {} not installed, so left off: {}.", many.len(), many.join(", ")),
        };
    }

    /// Asks about the Remove pressed last frame.
    pub(crate) fn ask_remove_loadout_now(&mut self) {
        if let Some(id) = self.mods.loadouts.remove_next.take().filter(|id| self.settings.launcher.loadouts.contains_key(id)) {
            self.mods.loadouts.remove = Some(id);
            // Keep It first: Enter pressed twice by mistake removes nothing.
            self.mods.loadouts.remove_focus = 1;
        }
    }

    /// Whether the question about removing a loadout is up (the keys are its).
    pub(crate) fn loadout_question_up(&self) -> bool {
        self.mods.loadouts.remove.is_some()
    }

    /// The question about removing a loadout, over the screen.
    pub(crate) fn draw_loadout_question(&mut self, ctx: &egui::Context, cx: &Cx) {
        let Some(id) = &self.mods.loadouts.remove else { return };
        let Some(loadout) = self.settings.launcher.loadouts.get(id) else {
            self.mods.loadouts.remove = None;
            return;
        };
        let name = loadout.name.clone();
        cx.theme.words().keep(&name);
        let lines = [name.clone(), "Its mods stay installed: only the loadout goes.".to_string()];
        let below = crate::app::below_title(ctx, cx);
        let Some(yes) = sb4_look::settings::question(ctx, cx, below, "loadout_remove", "Remove this loadout?", &lines, ["Remove", "Keep It"], &mut self.mods.loadouts.remove_focus) else { return };
        let Some(id) = self.mods.loadouts.remove.take() else { return };
        if yes && loadouts::remove(&mut self.settings.launcher.loadouts, &id).is_some() {
            self.mods.status = format!("{name} is removed. Its mods stay installed.");
            if self.mods.loadouts.last.as_ref() == Some(&id) {
                self.mods.loadouts.last = None;
            }
        }
    }
}

#[cfg(test)]
impl LoadoutsView {
    /// The loadout whose removal is asked about.
    pub(crate) fn asking_remove(&self) -> Option<&str> {
        self.remove.as_deref()
    }

    /// The name being typed, and for which loadout.
    pub(crate) fn renaming_for_tests(&self) -> Option<(&str, &str)> {
        self.renaming.as_ref().map(|r| (r.id.as_str(), r.text.as_str()))
    }
}
