//! The title's Play Solo page: the player's saves, and what can be done with them.

use std::io;
use std::path::PathBuf;

use egui::{Align2, Event, Id, Sense, Ui, vec2};
use sb4_look::ui::theme::Face;
use sb4_look::page;
use sb4_look::ui::widgets::{self, Kind, Rows};
use sb4_look::ui::{Cx, Sfx, color};
use sb4_saves::{NAME_LENGTH, Profile, Saves, describe};

use crate::menu_page::{Contents, Field, Form, PageFrame, button};

const PAGES: [&str; 1] = ["Play Solo"];
const NAME: Field = Field { label: "Name", hint: "Type a name", most: NAME_LENGTH, takes: |_| true };
const ROW: f32 = 34.0;
const SKIP_PROLOGUE: &str = "Start on Starship Mario (skip the prologue)";
/// What the saves a file holds are called, which is then followed by the number of the game file.
const IMPORTED: &str = "Imported";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    List,
    New,
    Rename,
    Remove,
}

pub enum Picked {
    /// Play the save with this id.
    Play(String),
    Close,
}

pub struct SavesPage {
    frame: PageFrame,
    list: List,
    problem: String,
    /// What the last import made.
    said: String,
}

/// The saves as the page has them.
struct List {
    mode: Mode,
    saves: Vec<Profile>,
    /// The chosen one's id.
    chosen: String,
    /// The name that is typed.
    name: String,
    /// The new save starts on Starship Mario.
    skip_prologue: bool,
    /// The save Dolphin keeps, which can be imported.
    dolphin: Option<PathBuf>,
    /// A file the player asked to import.
    import: Option<PathBuf>,
}

impl SavesPage {
    pub fn new(saves: &Saves) -> SavesPage {
        let chosen = saves.last().map(|save| save.id).unwrap_or_default();
        SavesPage {
            frame: PageFrame::new(0, 0),
            list: List {
                mode: Mode::List,
                saves: saves.list(),
                chosen,
                name: String::new(),
                skip_prologue: false,
                dolphin: sb4_saves::dolphin::save(),
                import: None,
            },
            problem: String::new(),
            said: String::new(),
        }
    }

    /// One frame. `dropped` are the files dropped on the window, `now` is the time where the
    /// player is, in seconds of the console's clock.
    pub fn show(&mut self, ctx: &egui::Context, cx: &Cx, typed: &[Event], dropped: &[PathBuf], saves: &Saves, now: u64) -> Option<Picked> {
        let SavesPage { frame, list, problem, said } = self;
        let (mode, chosen) = (list.mode, list.chosen.clone());
        let mut play = false;
        let mut done = Ok(());
        let foot = if list.saves.len() == 1 { "1 save".to_string() } else { format!("{} saves", list.saves.len()) };
        let left = frame.show(ctx, cx, &Contents { pages: &PAGES, open: 0, foot: &foot }, |ui, rows| {
            let mut form = Form { typed, go_to: None };
            match mode {
                Mode::List => {
                    play = button(ui, cx, rows, "Play", Kind::Primary, !list.chosen.is_empty());
                    list.rows(ui, cx, rows, now);
                    done = list.manage(ui, cx, rows, saves);
                }
                Mode::New | Mode::Rename => done = list.name_rows(ui, cx, rows, &mut form, saves),
                Mode::Remove => done = list.remove_rows(ui, cx, rows, saves),
            }
            if !said.is_empty() {
                rows.note(ui, cx, said, color::TEXT);
            }
            if !problem.is_empty() {
                rows.note(ui, cx, problem, color::BAD);
            }
            form.go_to
        });
        if list.mode != mode {
            problem.clear();
            said.clear();
        }
        if let Err(e) = done {
            *problem = format!("That did not work: {e}");
        }
        let wanted = dropped.iter().cloned().chain(list.import.take());
        for file in wanted {
            match saves.import_file(&file, IMPORTED) {
                Ok(ids) => {
                    *said = if ids.len() == 1 { "Imported 1 save.".into() } else { format!("Imported {} saves.", ids.len()) };
                    problem.clear();
                    list.chosen.clone_from(&ids[0]);
                    list.look(saves);
                    frame.go_to(0);
                }
                Err(e) => {
                    *problem = format!("Not imported: {e}");
                    said.clear();
                }
            }
        }
        if list.mode != mode || list.chosen != chosen {
            let count = list.saves.len();
            list.look(saves);
            // The rows are others now.
            if list.mode != mode || list.saves.len() != count {
                frame.go_to(0);
            }
        }
        match (play, left) {
            (true, _) => Some(Picked::Play(list.chosen.clone())),
            (_, true) => Some(Picked::Close),
            _ => None,
        }
    }

    /// Says why the save could not be played.
    pub fn say(&mut self, problem: String) {
        self.problem = problem;
    }
}

/// What a save holds.
fn stars(save: &Profile) -> String {
    match save.game {
        None if save.skip_prologue => "New game (starts on Starship Mario)".into(),
        None => "New game".into(),
        Some(game) if game.stars == 1 => "1 Power Star".into(),
        Some(game) => format!("{} Power Stars", game.stars),
    }
}

/// How many of a save's stars are green, if any.
fn green_stars(save: &Profile) -> Option<String> {
    save.game.map(|game| game.green_stars).filter(|&count| count > 0).map(|count| format!("{count} Green"))
}

impl List {
    fn look(&mut self, saves: &Saves) {
        self.saves = saves.list();
        if !self.saves.iter().any(|save| save.id == self.chosen) {
            self.chosen = self.saves.first().map(|save| save.id.clone()).unwrap_or_default();
        }
    }

    fn rows(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, now: u64) {
        rows.heading(ui, cx, "Your saves");
        let size = widgets::TEXT * cx.s;
        for save in &self.saves {
            let row = rows.row(ui, cx, ROW);
            let clicked = ui.interact(row, Id::new(("save", &save.id)), Sense::click()).clicked();
            if (clicked || rows.keys().is_some_and(|keys| keys.select)) && self.chosen != save.id {
                self.chosen.clone_from(&save.id);
                cx.sfx(Sfx::Select);
            }
            let ink = if save.id == self.chosen { color::CHOSEN } else { color::TEXT };
            let inner = row.shrink2(vec2(8.0 * cx.s, 0.0));
            let name = cx.theme.fit_unknown(Face::Body, &save.name, size, inner.width() * 0.42);
            widgets::left_text(ui, cx, inner, &name, size, ink);
            let mut stars_at = inner.with_min_x(inner.left() + inner.width() * 0.45);
            if let Some(saved) = save.game.and_then(|game| game.saved) {
                let when = describe(saved, now);
                let small = widgets::SMALL * cx.s;
                cx.theme.text(ui.painter(), Face::Body, inner.right_center(), Align2::RIGHT_CENTER, &when, small, color::DIM);
                stars_at = stars_at.with_max_x(inner.right() - cx.theme.measure(Face::Body, &when, small) - 12.0 * cx.s);
            }
            let held = stars(save);
            widgets::left_text(ui, cx, stars_at, &held, size, ink);
            if let Some(green) = green_stars(save) {
                let after = cx.theme.measure(Face::Body, &held, size) + 14.0 * cx.s;
                widgets::left_text(ui, cx, stars_at.with_min_x(stars_at.left() + after), &green, size, color::GOOD);
            }
        }
    }

    fn manage(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, saves: &Saves) -> io::Result<()> {
        rows.heading(ui, cx, "Manage");
        if button(ui, cx, rows, "New save", Kind::Normal, true) {
            self.name = saves.next_name();
            self.skip_prologue = false;
            self.mode = Mode::New;
        }
        let copy = button(ui, cx, rows, "Duplicate", Kind::Normal, true);
        if button(ui, cx, rows, "Rename", Kind::Normal, true) {
            self.name = saves.get(&self.chosen).map(|save| save.name).unwrap_or_default();
            self.mode = Mode::Rename;
        }
        if button(ui, cx, rows, "Delete", Kind::Normal, true) {
            self.mode = Mode::Remove;
        }
        if copy {
            self.chosen = saves.duplicate(&self.chosen)?;
        }
        if self.dolphin.is_some() && button(ui, cx, rows, "Import Dolphin's save", Kind::Normal, true) {
            self.import.clone_from(&self.dolphin);
        }
        rows.note(ui, cx, "To import a GameData.bin from a Wii or Dolphin, drop it on this window.", color::FAINT);
        Ok(())
    }

    fn name_rows(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, form: &mut Form, saves: &Saves) -> io::Result<()> {
        let new = self.mode == Mode::New;
        rows.heading(ui, cx, if new { "New save" } else { "New name" });
        let entered = form.text(ui, cx, rows, &NAME, &mut self.name);
        if new {
            rows.fit_labels(cx, &[SKIP_PROLOGUE]);
            page::switch_row(ui, cx, rows, SKIP_PROLOGUE, "skip_prologue", &mut self.skip_prologue);
        }
        let named = !self.name.trim().is_empty();
        let pressed = button(ui, cx, rows, if new { "Create" } else { "Rename" }, Kind::Primary, named);
        let cancelled = button(ui, cx, rows, "Cancel", Kind::Normal, true);
        if pressed || (entered && named) || cancelled {
            self.mode = Mode::List;
        }
        if cancelled || self.mode != Mode::List {
            return Ok(());
        }
        if new {
            self.chosen = saves.create_with(&self.name, self.skip_prologue)?;
        } else {
            saves.rename(&self.chosen, &self.name)?;
        }
        Ok(())
    }

    fn remove_rows(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, saves: &Saves) -> io::Result<()> {
        rows.heading(ui, cx, "Delete");
        let name = saves.get(&self.chosen).map(|save| save.name).unwrap_or_default();
        rows.note(ui, cx, &format!("Delete \"{name}\"? A copy stays in the removed folder beside your saves."), color::TEXT);
        let kept = button(ui, cx, rows, "Keep it", Kind::Primary, true);
        let removed = button(ui, cx, rows, "Delete", Kind::Normal, true);
        if kept || removed {
            self.mode = Mode::List;
        }
        if removed {
            saves.remove(&self.chosen)?;
            if saves.list().is_empty() {
                saves.create("")?;
            }
        }
        Ok(())
    }
}
