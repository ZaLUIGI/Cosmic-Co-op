//! What the title's pages share: the settings menu's screen, with a list at the left and rows in
//! a window, and the rows that take text.

use egui::{Event, Id, Key, Rect, Sense, Ui, pos2, vec2};
use sb4_look::page;
use sb4_look::settings::{self, Focus};
use sb4_look::ui::widgets::{self, Kind, MenuItem, Rows};
use sb4_look::ui::{Cx, NavInput, Sfx, by_finger, fade};
use sb4_settings::product::NAME;

use crate::settings_menu::{DIM, DIM_COLOUR};
use crate::window::typing;

/// What a page shows in its frame.
pub struct Contents<'a> {
    /// The pages the list leads to, after Back, and the one that is open.
    pub pages: &'a [&'a str],
    pub open: usize,
    pub foot: &'a str,
}

/// Where the keys are on a page.
pub struct PageFrame {
    /// The list's item: 0 is Back, then the pages.
    cursor: usize,
    focus: Focus,
    row: usize,
    rows: usize,
    row_moved: bool,
}

impl PageFrame {
    pub fn new(page: usize, row: usize) -> PageFrame {
        PageFrame { cursor: page + 1, focus: Focus::Panel, row, rows: row + 1, row_moved: true }
    }

    /// The page the list is on.
    pub fn page(&self) -> Option<usize> {
        self.cursor.checked_sub(1)
    }

    pub fn go_to(&mut self, row: usize) {
        (self.focus, self.row, self.row_moved) = (Focus::Panel, row, true);
    }

    /// One frame, with its rows drawn by `draw`, which may say what row to go to. Returns whether
    /// the page was left.
    pub fn show(&mut self, ctx: &egui::Context, cx: &Cx, contents: &Contents, draw: impl FnOnce(&mut Ui, &mut Rows) -> Option<usize>) -> bool {
        let screen = ctx.screen_rect();
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                cx.theme.fill(ui.painter(), screen, fade(DIM_COLOUR, DIM));
                settings::column_shade(ui.painter(), cx, screen);
                let area = Rect::from_min_max(pos2(screen.left(), screen.top() + settings::TITLE_STRIP * cx.s), screen.max);
                let layout = settings::layout(area, cx.s, cx.theme.logo_aspect());
                settings::header(ui.painter(), cx, &layout, NAME);
                let in_panel = self.focus == Focus::Panel;
                let left = self.menu(ui, cx, layout.menu, contents);
                // The press that led into the panel is not for its rows.
                let nav = if in_panel && self.focus == Focus::Panel { cx.nav } else { NavInput::default() };
                self.panel(ui, cx, layout.panel, nav, contents, draw);
                page::button_hints(ui.painter(), cx, layout.footer, settings::hints(self.focus), true);
                left
            })
            .inner
    }

    fn menu(&mut self, ui: &Ui, cx: &Cx, rect: Rect, contents: &Contents) -> bool {
        let in_panel = self.focus == Focus::Panel;
        if cx.nav.back {
            cx.sfx(Sfx::Back);
            if !in_panel {
                return true;
            }
            self.focus = Focus::Menu;
        }
        if in_panel && (cx.nav.up || cx.nav.down) {
            let by = if cx.nav.down { 1 } else { self.rows - 1 };
            self.go_to((self.row + by) % self.rows);
            cx.sfx(Sfx::Hover);
        }
        let mut items = vec![MenuItem::new("Back").back()];
        items.extend(contents.pages.iter().enumerate().map(|(i, page)| MenuItem::new(page).current(i == contents.open)));
        let nav = if in_panel { NavInput::default() } else { cx.nav };
        let before = self.cursor;
        let picked = widgets::menu(
            ui,
            cx,
            Id::new("title_page_menu"),
            rect.left(),
            rect.top(),
            rect.width(),
            widgets::MENU_TEXT,
            &items,
            &mut self.cursor,
            nav,
        );
        if self.cursor != before {
            self.focus = Focus::Menu;
        }
        if picked.is_some_and(|item| item > 0) {
            self.go_to(0);
        }
        picked == Some(0)
    }

    fn panel(
        &mut self,
        ui: &mut Ui,
        cx: &Cx,
        rect: Rect,
        nav: NavInput,
        contents: &Contents,
        draw: impl FnOnce(&mut Ui, &mut Rows) -> Option<usize>,
    ) {
        let title = contents.pages[contents.open];
        widgets::panel(ui, cx, rect);
        widgets::panel_title(ui, cx, rect, title);
        widgets::panel_foot(ui, cx, rect, contents.foot);
        let focus = (self.focus == Focus::Panel).then_some(self.row);
        let scroll_to = std::mem::take(&mut self.row_moved);
        let mut go_to = None;
        let count = page::scrolled_rows(ui, cx, page::panel_content(rect, cx.s), ("title_page", title), nav, focus, scroll_to, |ui, rows| {
            go_to = draw(ui, rows)
        });
        self.rows = count.unwrap_or(self.rows).max(1);
        if let Some(row) = go_to {
            self.go_to(row);
        }
        self.row = self.row.min(self.rows - 1);
    }
}

/// The rows that take text: what was typed, and the row that asks for the keys.
pub struct Form<'a> {
    pub typed: &'a [Event],
    pub go_to: Option<usize>,
}

/// What a row of text takes, and shows while it is empty.
pub struct Field {
    pub label: &'static str,
    pub hint: &'static str,
    pub most: usize,
    pub takes: fn(char) -> bool,
}

impl Form<'_> {
    /// Returns whether Enter was pressed in it.
    pub fn text(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, field: &Field, text: &mut String) -> bool {
        let row = rows.count;
        let rect = rows.labeled(ui, cx, field.label, true);
        let touch = ui.interact(rect, Id::new(("field", field.label)), Sense::click());
        if touch.clicked() {
            self.go_to = Some(row);
            typing::ask();
            if by_finger() {
                touch.request_focus();
            }
        } else if touch.clicked_elsewhere() {
            touch.surrender_focus();
        }
        // (No row has the keys while a finger works the page.)
        let here = rows.keys().is_some() || (by_finger() && touch.has_focus());
        if here {
            typing::field_drawn(rect);
            write(text, self.typed, field);
        }
        let entered = rows.keys().is_some_and(|keys| keys.select);
        if entered && touch.has_focus() {
            touch.surrender_focus();
            typing::put_away();
        } else if entered {
            self.go_to = Some(row + 1);
        }
        let caret = if cx.time.fract() < 0.5 { "|" } else { " " };
        let shown = if here { format!("{text}{caret}") } else { text.clone() };
        widgets::path_box(ui, cx, rect, (!shown.is_empty()).then_some(&shown), field.hint);
        entered
    }
}

fn write(text: &mut String, typed: &[Event], field: &Field) {
    for event in typed {
        match event {
            Event::Text(new) | Event::Paste(new) => {
                let room = field.most.saturating_sub(text.chars().count());
                text.extend(new.chars().filter(|&letter| !letter.is_control() && (field.takes)(letter)).take(room));
            }
            Event::Key { key: Key::Backspace, pressed: true, .. } => {
                text.pop();
            }
            _ => {}
        }
    }
}

/// A row with one button. Returns whether it was pressed.
pub fn button(ui: &Ui, cx: &Cx, rows: &mut Rows, label: &str, kind: Kind, enabled: bool) -> bool {
    let row = rows.row(ui, cx, 40.0);
    let rect = Rect::from_min_size(row.min + vec2(8.0 * cx.s, 0.0), vec2(240.0 * cx.s, row.height()));
    let clicked = widgets::button(ui, cx, rect, Id::new(("button", label)), label, kind, enabled);
    let pressed = enabled && rows.keys().is_some_and(|keys| keys.select);
    if clicked || pressed {
        cx.sfx(Sfx::Select);
    }
    clicked || pressed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keeps_to_the_length_and_the_letters_taken() {
        let port = Field { label: "", hint: "", most: 5, takes: |letter| letter.is_ascii_digit() };
        let mut text = "27".to_string();
        write(&mut text, &[Event::Text("0x5".into()), Event::Paste("1999\r\n".into())], &port);
        assert_eq!(text, "27051");
        let back = Event::Key { key: Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        write(&mut text, &[back], &port);
        assert_eq!(text, "2705");
    }
}
