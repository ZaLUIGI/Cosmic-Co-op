//! The launcher's screens: Home, Game Files, Settings, Music, Mods (`mods_page.rs`) and Updates. Each is laid out the same way:
//! the game's logo at the top left with the launcher's name under it, a big menu down the left,
//! a framed panel on the right, and the version and button hints along the bottom.
//!
//! The arrow keys (or the gamepad) move the menu cursor, Enter (A) chooses, Escape (B) goes
//! back. On the Settings screen choosing a page moves into the panel, and on the Music screen Right
//! does; there Up and Down move between rows, and Left and Right change a setting's value.

use crate::gamefiles::Check;
use crate::state::{Focus, PathTarget, Screen, State};
use crate::ui::theme::{Face, Ink};
use crate::ui::widgets::{self, Kind, MenuItem, ROW, Rows, SMALL, TEXT};
use crate::ui::{Cx, NavInput, Sfx, color, fade};
use egui::{Align2, Color32, Id, Rect, Sense, Ui, pos2, vec2};
use sb4_look::page;
use sb4_look::settings;
use sb4_look::ui::{by_finger, phone};
pub use sb4_look::settings::{Layout, layout};

/// The recompilation's name.
pub const APP_NAME: &str = "Cosmic Co-op";
pub const LAUNCHER_NAME: &str = "Cosmic Co-op Launcher";

impl State {
    /// The menu moves this frame, unless a list, prompt or message has them.
    fn nav(&self, cx: &Cx) -> NavInput {
        if self.popup.is_some()
            || self.modal.is_some()
            || self.capture.is_some()
            || self.dialog.is_some()
            || self.app.busy()
            || self.update_question_up()
            || self.hd_question_up()
            || self.mods_question_up()
            || self.loadout_question_up()
            || self.saves.busy()
        {
            NavInput::default()
        } else {
            cx.nav
        }
    }

    /// Draws the screen that is up in `ui`'s area.
    pub fn draw_screen(&mut self, ui: &mut Ui, cx: &Cx) {
        let area = ui.max_rect();
        let l = layout(area, cx.s, cx.theme.logo_aspect());
        if self.logo_shown(&l) {
            self.draw_header(ui, cx, &l);
        }
        let nav = self.nav(cx);
        if self.game_running {
            self.draw_running(ui, cx, nav);
        } else {
            match self.screen {
                Screen::Home => self.draw_home(ui, cx, &l, nav),
                Screen::Files if self.host.is_some() => self.draw_app_files(ui, cx, &l, nav),
                Screen::Files => self.draw_files(ui, cx, &l, nav),
                Screen::Settings => self.draw_settings(ui, cx, &l, nav),
                Screen::Music => self.draw_music(ui, cx, &l, nav),
                Screen::Updates => self.draw_updates(ui, cx, &l, nav),
                Screen::Mods => self.draw_mods(ui, cx, &l, nav),
            }
        }
        self.draw_footer(ui, cx, &l);
    }

    /// While the game runs: that it is running, and a button that brings its window to the
    /// front. The launcher stays open behind the game and comes back to its screens when the
    /// game is closed.
    fn draw_running(&mut self, ui: &mut Ui, cx: &Cx, nav: NavInput) {
        let s = cx.s;
        let area = ui.max_rect();
        let mid = area.center().x;
        let width = (area.width() - 120.0 * s).max(200.0 * s);
        let top = area.top() + area.height() * 0.36;
        let painter = ui.painter();

        // "Playing now" in the game's gold, between two of its dotted rules.
        let kicker = cx.theme.text_ink(
            painter,
            Face::Title,
            pos2(mid, top),
            Align2::CENTER_CENTER,
            "Playing now",
            28.0 * s,
            cx.gold_ink(),
        );
        for side in [-1.0f32, 1.0] {
            let near = if side < 0.0 { kicker.left() } else { kicker.right() } + side * 18.0 * s;
            let far = near + side * 64.0 * s;
            let rule = Rect::from_min_max(
                pos2(near.min(far), kicker.center().y - 2.0 * s),
                pos2(near.max(far), kicker.center().y + 2.0 * s),
            );
            cx.theme.dotted_line(painter, rule, color::RULE, color::RULE);
        }

        let title = cx.theme.game_title.as_deref().unwrap_or(APP_NAME);
        let line = format!("{title} is running");
        // (Smaller where the window is too narrow for it.)
        let size = 60.0 * s * (width / cx.theme.measure(Face::Title, &line, 60.0 * s).max(1.0)).clamp(0.5, 1.0);
        let fitted = cx.theme.fit(Face::Title, &line, size, width + 1.0);
        cx.theme.text_ink(
            painter,
            Face::Title,
            pos2(mid, top + 76.0 * s),
            Align2::CENTER_CENTER,
            &fitted,
            size,
            cx.white_ink(),
        );

        let button = Rect::from_center_size(pos2(mid, top + 188.0 * s), vec2(380.0 * s, 64.0 * s));
        let clicked = widgets::button(
            ui,
            cx,
            button,
            Id::new("show_game"),
            "Show the game",
            Kind::Primary,
            true,
        );
        if nav.select {
            cx.sfx(Sfx::Select);
        }
        if clicked || nav.select {
            self.want_show_game = true;
        }
    }

    // -----------------------------------------------------------------------------------------
    // What every screen has
    // -----------------------------------------------------------------------------------------

    /// Whether the logo has a place on the screen that is up: always, but on a small phone's
    /// screen only beside a menu that has nothing else beside it.
    fn logo_shown(&self, l: &Layout) -> bool {
        l.whole.is_none()
            || !self.game_running
                && match self.screen {
                    Screen::Home => true,
                    Screen::Settings | Screen::Mods => self.focus == Focus::Menu,
                    Screen::Files | Screen::Music | Screen::Updates => false,
                }
    }

    fn draw_header(&self, ui: &Ui, cx: &Cx, l: &Layout) {
        settings::header(ui.painter(), cx, l, APP_NAME);
    }

    fn draw_footer(&self, ui: &Ui, cx: &Cx, l: &Layout) {
        let s = cx.s;
        let painter = ui.painter();
        let f = l.footer;
        // (On a small phone's screen there is room for its name while no buttons are named.)
        if l.whole.is_none() || by_finger() && self.logo_shown(l) {
            let (at, align) = if l.whole.is_none() { (f.left_center(), Align2::LEFT_CENTER) } else { (f.center(), Align2::CENTER_CENTER) };
            cx.theme.text_ink(
                painter,
                Face::Body,
                at,
                align,
                &format!("{LAUNCHER_NAME} v{}", env!("CARGO_PKG_VERSION")),
                SMALL * s,
                Ink::plain(color::FAINT),
            );
        }
        if by_finger() {
            return;
        }
        // The game's own A and B button pictures, with what they do here.
        let hints: &[(char, &str)] = match (self.screen, self.focus) {
            _ if self.game_running => &[('0', "Show the game")],
            (Screen::Home, _) => &[('0', "Select"), ('1', "Quit")],
            (_, focus) => settings::hints(focus),
        };
        // The running screen has no cursor to move.
        page::button_hints(painter, cx, f, hints, !self.game_running);
    }

    /// The big menu of the screen that is up, at the layout's menu column.
    pub(crate) fn screen_menu(
        &mut self,
        ui: &Ui,
        cx: &Cx,
        l: &Layout,
        name: &str,
        items: &[MenuItem],
        nav: NavInput,
    ) -> Option<usize> {
        let mut cursor = *self.cursor();
        let before = cursor;
        let (top, text) = l.menu_lines(items.len(), cx.s);
        let picked = widgets::menu(ui, cx, Id::new(name), l.menu.left(), top, l.menu.width(), text, items, &mut cursor, nav);
        *self.cursor() = cursor;
        // The pointer moving the cursor takes the keys back to the menu.
        if cursor != before && self.focus == Focus::Panel {
            self.focus = Focus::Menu;
        }
        picked
    }

    /// Up, Down and Back while the keys are in the panel. Returns the moves left for the menu.
    pub(crate) fn panel_keys(&mut self, nav: NavInput) -> NavInput {
        if self.focus != Focus::Panel {
            return nav;
        }
        if nav.up {
            self.move_row(-1);
        }
        if nav.down {
            self.move_row(1);
        }
        if nav.back {
            self.focus = Focus::Menu;
        }
        NavInput::default()
    }

    /// A scrolling area inside `rect` whose rows the keys can move through.
    pub(crate) fn scrolled_rows(
        &mut self,
        ui: &mut Ui,
        cx: &Cx,
        rect: Rect,
        salt: impl std::hash::Hash,
        nav: NavInput,
        draw: impl FnOnce(&mut State, &mut Ui, &mut Rows),
    ) {
        let focus = (self.focus == Focus::Panel).then_some(self.row);
        let scroll_to = std::mem::take(&mut self.row_moved);
        if let Some(count) = page::scrolled_rows(ui, cx, rect, salt, nav, focus, scroll_to, |ui, rows| draw(self, ui, rows)) {
            self.row_count = count;
        }
        if self.row_count > 0 && self.row >= self.row_count {
            self.row = self.row_count - 1;
        }
    }

    // -----------------------------------------------------------------------------------------
    // Home
    // -----------------------------------------------------------------------------------------

    fn draw_home(&mut self, ui: &mut Ui, cx: &Cx, l: &Layout, nav: NavInput) {
        let mut items = vec![
            MenuItem::new("Play").silent(),
            MenuItem::new("Game Files"),
            MenuItem::new("Mods"),
            MenuItem::new("Settings"),
            MenuItem::new("Music"),
        ];
        // (On a phone a new version is a new app, which the system installs.)
        if !phone() {
            items.push(MenuItem::new("Check for Updates"));
        }
        items.push(MenuItem::new("Quit").back());
        let quit = items.len() - 1;
        // Back moves to Quit; Back on Quit quits.
        if nav.back {
            if *self.cursor() == quit {
                self.want_quit = true;
            } else {
                *self.cursor() = quit;
                cx.sfx(Sfx::Back);
            }
        }
        let picked = self.screen_menu(ui, cx, l, "home_menu", &items, nav);
        // No page follows Home's cursor, so it goes with the bar: Back does not quit from a Quit
        // the pointer has left. Nor from one it only rests on: Back goes there first.
        if let Some(on) = widgets::menu_bar(ui.ctx(), Id::new("home_menu")).filter(|&on| on != quit) {
            *self.cursor() = on;
        }
        match picked {
            Some(0) => self.want_play = true,
            Some(1) => self.go(Screen::Files, cx.time),
            Some(2) => self.go(Screen::Mods, cx.time),
            Some(3) => self.go(Screen::Settings, cx.time),
            Some(4) => self.go(Screen::Music, cx.time),
            Some(i) if i == quit => self.want_quit = true,
            Some(5) => self.go(Screen::Updates, cx.time),
            _ => {}
        }
        self.home_status(ui, cx, l);
    }

    /// The name of the music playing, from the game's own words.
    pub fn now_playing(&self, cx: &Cx) -> Option<String> {
        let source = cx.audio.music_source()?;
        Some(
            cx.theme
                .tracks
                .iter()
                .find(|t| t.stream.eq_ignore_ascii_case(&source))
                .map(|t| t.name.clone())
                .unwrap_or_else(|| {
                    source
                        .rsplit('/')
                        .next()
                        .unwrap_or(&source)
                        .trim_end_matches(".ast")
                        .to_string()
                }),
        )
    }

    /// Whether the game can start and what is playing, on a small glass plate at the bottom
    /// right of Home: the game's name plate in the translucent white of its information
    /// windows, lettered in their slate. The scene behind stays open.
    fn home_status(&mut self, ui: &Ui, cx: &Cx, l: &Layout) {
        let s = cx.s;
        let painter = ui.painter();
        let mut lines: Vec<(Color32, String)> = Vec::new();
        if self.checks.ready() {
            // The version the files are of: the one that will be played.
            let region = self.files_version.unwrap_or_default();
            lines.push((color::PLATE_TEXT, format!("Installed - {}", region.name())));
        } else {
            lines.push((color::ORANGE_DEEP, "Game files needed".to_string()));
        }
        if !self.game_built && self.host.is_some() {
            lines.push((color::ORANGE_DEEP, "Game program needed".to_string()));
        } else if !self.game_built {
            let exe = crate::state::game_exe_name();
            lines.push((color::ORANGE_DEEP, format!("{exe} not found")));
        }
        // The program is of another version than the files: the plate says so, and Play asks.
        if self.host.is_some() && self.version_mismatch().is_some() {
            lines.push((color::ORANGE_DEEP, "Game program for another version".to_string()));
        } else if self.version_mismatch().is_some()
            && matches!(self.updates.change.status, crate::updates::change::Status::Idle | crate::updates::change::Status::Done { .. })
        {
            lines.push((color::ORANGE_DEEP, "Game built for another version: Play changes it".to_string()));
        }
        // (In an app they come with the game bundle, or not at all.)
        if self.settings.graphics.hd_textures && self.hd_pack.is_none() && self.host.is_none() {
            lines.push((color::ORANGE_DEEP, "HD textures not built".to_string()));
        }
        if self.look_loading {
            lines.push((color::PLATE_TEXT, "Reading your game files...".to_string()));
        }
        if let Some((problem, text)) = self.updates.home_line(cx.time) {
            lines.push((if problem { color::ORANGE_DEEP } else { color::PLATE_TEXT }, text));
        }
        if !self.settings.launcher.mute_music
            && let Some(track) = self.now_playing(cx)
        {
            let note = cx.theme.note.map(|c| format!("{c} ")).unwrap_or_default();
            lines.push((color::PLATE_TEXT, format!("{note}{track}")));
        }

        let size = 17.0 * s;
        let line = 27.0 * s;
        let pad = vec2(26.0 * s, 13.0 * s);
        let widest = lines
            .iter()
            .map(|(_, text)| cx.theme.measure(Face::Body, text, size))
            .fold(0.0, f32::max);
        let width = (widest + pad.x * 2.0).min(l.panel.width());
        let height = line * lines.len() as f32 + pad.y * 2.0;
        let plate = Rect::from_min_size(
            pos2(l.footer.right() - width, l.footer.top() - 12.0 * s - height),
            vec2(width, height),
        );
        cx.theme.game_box(
            painter,
            plate,
            cx.plate_style(fade(Color32::WHITE, 0.86), 18.0 * s),
        );
        for (i, (colour, text)) in lines.iter().enumerate() {
            let fitted = cx.theme.fit(Face::Body, text, size, width - pad.x * 2.0);
            cx.theme.text(
                painter,
                Face::Body,
                pos2(plate.center().x, plate.top() + pad.y + line * (i as f32 + 0.5)),
                Align2::CENTER_CENTER,
                &fitted,
                size,
                *colour,
            );
        }
    }

    // -----------------------------------------------------------------------------------------
    // Game files
    // -----------------------------------------------------------------------------------------

    fn draw_files(&mut self, ui: &mut Ui, cx: &Cx, l: &Layout, nav: NavInput) {
        const EXTRACT: usize = 3;
        const RELOAD: usize = 4;
        const IMPORT: usize = 5;
        const OPTIONS: usize = 6;
        const PROGRAM: usize = 7;
        const MODS: usize = 8;
        // The game's program for the version of the files, where it is another: before Back.
        let mismatch = self.version_mismatch();
        let version = mismatch.map(|_| MODS + 1);
        let back = MODS + 1 + usize::from(mismatch.is_some());
        // The save's lists open over the window at the right.
        let anchor_width = (l.panel.width() - 80.0 * cx.s).max(200.0 * cx.s);
        self.saves.anchor = Some(Rect::from_min_size(l.panel.min + vec2(40.0 * cx.s, 96.0 * cx.s), vec2(anchor_width, 40.0 * cx.s)));
        self.poll_saves(cx.time);
        let can_reload = self.checks.extracted_dir.is_usable() && !self.look_loading;
        let mut items = vec![
            MenuItem::new("Game Folder"),
            MenuItem::new("Disc Image"),
            MenuItem::new("Common Key"),
            MenuItem::new("Extract Disc").enabled(self.can_extract_now()),
            MenuItem::new("Reload Look").enabled(can_reload),
            MenuItem::new("Import Save"),
            MenuItem::new("Save Options"),
            MenuItem::new("Game Program").enabled(self.path_editable(PathTarget::GameProgram)),
            MenuItem::new("Mods Folder").enabled(self.path_editable(PathTarget::ModsDir)),
        ];
        if mismatch.is_some() {
            items.push(MenuItem::new("Change Version").enabled(!self.updates.busy()));
        }
        items.push(MenuItem::new("Back").back());
        // Back moves when the line before it comes or goes: a cursor that was on it goes with it.
        if self.files_back != back && *self.cursor() == self.files_back && self.files_back != 0 {
            *self.cursor() = back;
        }
        self.files_back = back;
        if nav.back {
            cx.sfx(Sfx::Back);
            self.go(Screen::Home, cx.time);
            return;
        }
        let targets = [
            PathTarget::ExtractedDir,
            PathTarget::DiscImage,
            PathTarget::CommonKey,
        ];
        match self.screen_menu(ui, cx, l, "files_menu", &items, nav) {
            Some(i) if i < 3 => self.browse(targets[i]),
            Some(EXTRACT) => self.start_extraction(cx.time),
            Some(RELOAD) => self.want_reload_look = true,
            Some(IMPORT) => self.open_import_list(cx.time),
            Some(OPTIONS) => self.open_options_list(cx.time),
            Some(PROGRAM) => self.browse(PathTarget::GameProgram),
            Some(MODS) => self.browse(PathTarget::ModsDir),
            Some(i) if Some(i) == version => {
                if let Some((files, _)) = mismatch {
                    self.ask_version_change(files, cx.time);
                }
            }
            Some(i) if i == back => self.go(Screen::Home, cx.time),
            _ => {}
        }
        // The path of the item the bar is on is marked in the window.
        let bar = widgets::menu_bar(ui.ctx(), Id::new("files_menu"));
        let lit = match bar.unwrap_or(*self.cursor()) {
            PROGRAM => Some(PathTarget::GameProgram),
            MODS => Some(PathTarget::ModsDir),
            other => targets.get(other).copied(),
        };
        // On the save's own menu items the save comes first in the window: once they are chosen,
        // or the keys are on them, not as the pointer passes over them on its way there.
        let save_first = matches!(*self.cursor(), IMPORT | OPTIONS);

        let s = cx.s;
        widgets::panel(ui, cx, l.panel);
        widgets::panel_title(ui, cx, l.panel, "Game Files");
        // On the window's white sheet, with room at the right for the scroll marker.
        let inner = Rect::from_min_max(
            l.panel.min + vec2(12.0 * s, (widgets::BAND_TOP + 10.0) * s),
            l.panel.max - vec2(24.0 * s, (widgets::BAND_BOTTOM + 8.0) * s),
        );
        self.scrolled_rows(ui, cx, inner, "files_panel", NavInput::default(), |state, ui, rows| {
            if save_first {
                state.save_data_section(ui, cx, rows);
                rows.space(12.0);
            }
            rows.heading(ui, cx, "Your game");
            rows.note(
                ui,
                cx,
                "An extracted game folder, or a disc image to extract one from (with its key file, for a .wbfs or .iso).",
                color::DIM,
            );
            // Where the program is built for another version than the files are: said first, where
            // the files are chosen.
            state.game_program_version_rows(ui, cx, rows);
            rows.space(8.0);
            for (target, label, hint) in [
                (
                    PathTarget::ExtractedDir,
                    "Extracted game folder",
                    "The folder holding 'files' and 'sys'",
                ),
                (
                    PathTarget::DiscImage,
                    "Disc image",
                    "A .wbfs, .iso, .rvz or .wia of your disc",
                ),
                (
                    PathTarget::CommonKey,
                    "Common key file",
                    "The 16-byte key, for a .wbfs or .iso",
                ),
                (PathTarget::GameProgram, "Game Program", "Find the game automatically"),
                (PathTarget::ModsDir, "Mods Folder", "The mods folder beside settings.toml"),
            ] {
                state.path_block(ui, cx, rows, label, hint, target, lit == Some(target));
            }
            // The game reads a folder: a disc image is extracted into one beside the launcher.
            if let Some(job) = &state.extraction {
                let (done, total) = job.progress();
                let text = if total == 0 {
                    "Extracting the game from your disc image...".to_string()
                } else {
                    format!("Extracting the game from your disc image: {done} of {total} files")
                };
                rows.note(ui, cx, &text, color::ACCENT);
                rows.note(ui, cx, &format!("Into {}", job.dest.display()), color::FAINT);
            } else if state.can_extract_now() {
                rows.note(
                    ui,
                    cx,
                    "The game plays from a folder: choose Extract Disc to copy it out of the disc image into one beside the launcher (about 1.3 GB).",
                    color::ACCENT,
                );
            }

            rows.space(4.0);
            rows.heading(ui, cx, "Read from your game");
            if state.look_loading {
                rows.note(
                    ui,
                    cx,
                    "Reading fonts, pictures, sounds and music...",
                    color::ACCENT,
                );
            } else {
                rows.note(
                    ui,
                    cx,
                    "Everything you see and hear here comes from your game files:",
                    color::GOOD,
                );
            }
            for note in &cx.theme.notes {
                rows.note(ui, cx, &format!("  {note}"), color::FAINT);
            }

            rows.space(8.0);
            rows.heading(ui, cx, "Game program");
            let check = if state.game_built {
                Check::Good(format!("Ready: {}", state.game_exe.display()))
            } else {
                Check::Warn(format!(
                    "Not built yet. Expected here: {}",
                    state.game_exe.display()
                ))
            };
            rows.status(ui, cx, &check);
            rows.note(ui, cx, &format!("Settings file: {}", state.settings_path.display()), color::FAINT);
            if !save_first {
                rows.space(12.0);
                state.save_data_section(ui, cx, rows);
            }
        });
    }

    /// One game path: its name, the path in a field, Browse and Clear, and what was found there.
    #[allow(clippy::too_many_arguments)]
    fn path_block(
        &mut self,
        ui: &Ui,
        cx: &Cx,
        rows: &mut Rows,
        label: &str,
        hint: &str,
        target: PathTarget,
        lit: bool,
    ) {
        let s = cx.s;
        let top = rows.y;
        // What was found there, on as many lines as it takes.
        let status_lines = match target {
            PathTarget::ExtractedDir => widgets::status_lines(cx, rows.width(), &self.checks.extracted_dir).len(),
            PathTarget::DiscImage => widgets::status_lines(cx, rows.width(), &self.checks.disc_image).len(),
            PathTarget::CommonKey => widgets::status_lines(cx, rows.width(), &self.checks.common_key).len(),
            PathTarget::GameProgram | PathTarget::ModsDir | PathTarget::TexturePack => 1,
        };
        let title = rows.strip(28.0);
        let strip = rows.strip(ROW);
        let status = rows.strip(22.0 + widgets::NOTE_LINE * (status_lines - 1) as f32);
        rows.space(10.0);
        let block = Rect::from_min_max(
            pos2(title.left() - 12.0 * s, top - 4.0 * s),
            pos2(title.right() + 8.0 * s, status.bottom() + 6.0 * s),
        );
        if lit {
            widgets::focus_band(ui, cx, block);
        }

        widgets::left_ink(ui, cx, title, label, TEXT * s, Ink::plain(color::CHOSEN));
        let clear = Rect::from_min_max(pos2(strip.right() - 92.0 * s, strip.top()), strip.max);
        let browse = Rect::from_min_max(
            pos2(clear.left() - 8.0 * s - 122.0 * s, strip.top()),
            pos2(clear.left() - 8.0 * s, strip.bottom()),
        );
        let field = Rect::from_min_max(strip.min, pos2(browse.left() - 8.0 * s, strip.bottom()));
        let text = self.path(target).map(|p| p.display().to_string());
        widgets::path_box(ui, cx, field, text.as_deref(), hint);
        if widgets::button(
            ui,
            cx,
            browse,
            Id::new(("browse", target)),
            "Browse",
            Kind::Normal,
            self.dialog.is_none() && self.path_editable(target),
        ) {
            self.browse(target);
        }
        if widgets::button(
            ui,
            cx,
            clear,
            Id::new(("clear", target)),
            "Clear",
            Kind::Quiet,
            text.is_some() && self.path_editable(target),
        ) {
            self.set_path(target, None);
        }
        let check = match target {
            PathTarget::ExtractedDir => &self.checks.extracted_dir,
            PathTarget::DiscImage => &self.checks.disc_image,
            PathTarget::CommonKey => &self.checks.common_key,
            PathTarget::GameProgram => {
                let line = if text.is_some() && !self.game_built { "Game program not found" } else { "Choose only a program you trust. Saves follow the program." };
                widgets::left_text(ui, cx, status, line, 16.0 * s, if self.game_built { color::DIM } else { color::ACCENT });
                return;
            }
            PathTarget::ModsDir => {
                widgets::left_text(ui, cx, status, "Existing mods stay where they are.", 16.0 * s, color::DIM);
                return;
            }
            // Not one of the game's files: it has its row on the Graphics page.
            PathTarget::TexturePack => return,
        };
        widgets::status_line(ui, cx, status, check);
    }

    // -----------------------------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------------------------

    /// The settings screen: the one the game's own settings menu shows too (see
    /// [`sb4_look::settings`]), here with every page and the launcher's devices.
    fn draw_settings(&mut self, ui: &mut Ui, cx: &Cx, l: &Layout, nav: NavInput) {
        let mut recenter = || {
            if crate::vr::recenter() {
                "The screen is now in front of where you are looking."
            } else {
                "Recentering works while the game is running in VR."
            }
        };
        let choose_pack = std::cell::Cell::new(false);
        // What the pack is, what making it takes and its buttons, under the HD textures switch.
        self.hd_seen();
        settings::set_pack_row(ui.ctx(), self.hd_row());
        let pack_files = self.texture_pack_count();
        let dump_folder = self.texture_dump.clone();
        // The kits are Windows programs, but FSR's upscaler, which Linux has built from AMD's open
        // source: frame generation is offered on Windows only, and on a Mac no kit.
        let kits = self.kit_files();
        let host = settings::Host {
            monitors: &self.monitors,
            audio_devices: &self.audio_devices,
            audio_status: (cx.audio.is_open(), &cx.audio.status),
            hd_pack: self.hd_pack.is_some(),
            textures: settings::Textures { pack_files, dump_folder: &dump_folder, choose_pack: Some(&choose_pack), reload_pack: None },
            world: self.sky.to,
            pad: cx.pads,
            held: cx.held,
            running: None,
            online: settings::Online::default(),
            hdr_active: false,
            // (Asked about the screen the settings choose.)
            screen: None,
            gpus: &self.gpus,
            // Reflex is NVIDIA's: offered where one of its cards is there (the game uses it if
            // the card it draws with has it). On a Mac the row is the game's own low latency, which
            // the game uses where its MoltenVK can wait for a present (as recent ones can; the
            // game's own menu asks the device, and its row says what it needs). On Linux with
            // another maker's card it is AMD's Anti-Lag, where the driver has it. An
            // upscaler where `sb4 build` fetched its kit and it runs here (XeSS and DLSS on
            // Windows; AMD's FSR there and, built from its open source, on Linux, and NVIDIA's
            // DLSS on x86-64 Linux through its driver, without frame generation); FSR is offered
            // everywhere, as the game runs its own passes of it where AMD's library is not there.
            kits: settings::Kits {
                // (Android's drivers have none of these.)
                reflex: cfg!(not(target_os = "android")) && (cfg!(not(windows)) || self.gpus.iter().any(|g| g.contains("NVIDIA") || g.contains("GeForce"))),
                own_low_latency: cfg!(target_os = "macos")
                    || (cfg!(target_os = "linux") && !self.gpus.iter().any(|g| g.contains("NVIDIA") || g.contains("GeForce"))),
                fsr: true,
                fsr_kit: kits.fsr,
                // The SDK 2.x loader may offer FSR 4. The game asks the card itself.
                fsr4: kits.fsr4 && self.gpus.iter().any(|g| settings::may_run_fsr4(g)),
                fsr4_falls_back: settings::fsr4_falls_back(&self.gpus, &self.settings.graphics.gpu),
                xess: kits.xess,
                // DLSS runs on NVIDIA's RTX cards only.
                dlss: kits.dlss && self.gpus.iter().any(|g| g.contains("NVIDIA") || g.contains("GeForce")),
                // MetalFX is macOS's own (the game's menu checks MoltenVK hands over what it needs).
                metalfx: cfg!(target_os = "macos"),
                fsr_frame_generation: kits.fsr_frame_generation,
                dlss_frame_generation: kits.dlss_frame_generation
                    && self.gpus.iter().any(|g| g.contains("NVIDIA") || g.contains("GeForce")),
                // Path tracing, where a card traces rays (the game checks the one it draws with, and
                // on Android leaves it alone).
                ray_tracing: self.ray_tracing && cfg!(not(target_os = "android")),
            },
            region: self.files_version.unwrap_or_default(),
        };
        let cursor = self.screen.index();
        let back = settings::settings_screen(
            ui,
            cx,
            l,
            nav,
            settings::Screen {
                tabs: crate::state::settings_tabs(),
                in_game: false,
                tab: &mut self.tab,
                cursor: &mut self.cursors[cursor],
                focus: &mut self.focus,
                row: &mut self.row,
                row_count: &mut self.row_count,
                row_moved: &mut self.row_moved,
                saved_at: self.saved_at,
            },
            settings::Pages {
                settings: &mut self.settings,
                popup: &mut self.popup,
                picked: &mut self.popup_result,
                toast: &mut self.toast,
                capture: &mut self.capture,
                bind_column: &mut self.bind_column,
            },
            &host,
            settings::VrHost { recenter: &mut recenter, mode_note: None },
        );
        if choose_pack.get() {
            self.browse(PathTarget::TexturePack);
        }
        if let Some(press) = settings::take_pack_press(ui.ctx()) {
            self.hd_pressed(press);
        }
        if back.is_some() {
            self.go(Screen::Home, cx.time);
        }
        // The launcher's window is not HDR: the game shows the calibration's test pictures.
        if settings::take_calibration_request(ui.ctx()) {
            self.calibrate_hdr = true;
        }
    }

    // -----------------------------------------------------------------------------------------
    // Music
    // -----------------------------------------------------------------------------------------

    fn draw_music(&mut self, ui: &mut Ui, cx: &Cx, l: &Layout, nav: NavInput) {
        const BACK: usize = 2;
        let on_off = |on: bool| if on { "On" } else { "Off" };
        let items = [
            MenuItem::new("Shuffle").value(on_off(self.settings.launcher.music_shuffle)),
            MenuItem::new("Music").value(on_off(!self.settings.launcher.mute_music)),
            MenuItem::new("Back").back(),
        ];
        let tracks = &cx.theme.tracks;
        let playing = cx.audio.music_source();
        let playing_index = playing
            .as_deref()
            .and_then(|p| tracks.iter().position(|t| t.stream.eq_ignore_ascii_case(p)));
        // The row last picked here, to tell apart two titles that are one recording.
        let picked_id = Id::new("music_picked_row");
        let picked_row = ui.ctx().data(|d| d.get_temp::<usize>(picked_id));

        let in_panel = self.focus == Focus::Panel;
        let nav_menu = self.panel_keys(nav);
        if !in_panel {
            if nav.back {
                cx.sfx(Sfx::Back);
                self.go(Screen::Home, cx.time);
                return;
            }
            if nav.right && !tracks.is_empty() {
                cx.sfx(Sfx::Select);
                self.enter_panel();
                self.row = playing_index.unwrap_or(0);
            }
        }
        match self.screen_menu(ui, cx, l, "music_menu", &items, nav_menu) {
            Some(0) => {
                self.settings.launcher.music_shuffle = !self.settings.launcher.music_shuffle;
            }
            Some(1) => {
                self.settings.launcher.mute_music = !self.settings.launcher.mute_music;
            }
            Some(BACK) => {
                self.go(Screen::Home, cx.time);
                return;
            }
            _ => {}
        }

        let s = cx.s;
        let panel = l.panel;
        widgets::panel(ui, cx, panel);
        widgets::panel_title(ui, cx, panel, "Music");
        let now = if self.settings.launcher.mute_music {
            "Music is off".to_string()
        } else {
            match self.now_playing(cx) {
                Some(name) => format!("Now playing: {name}"),
                None => "Nothing playing".to_string(),
            }
        };
        widgets::panel_foot(ui, cx, panel, &now);
        let content = Rect::from_min_max(
            pos2(panel.left() + 12.0 * s, panel.top() + (widgets::BAND_TOP + 10.0) * s),
            pos2(panel.right() - 24.0 * s, panel.bottom() - (widgets::BAND_BOTTOM + 8.0) * s),
        );

        // The press that brought the keys into the page stays with the menu: only presses made
        // once the page already had them reach its rows.
        let keys = if in_panel && self.focus == Focus::Panel {
            nav
        } else {
            NavInput::default()
        };
        let mut chosen = None;
        // On a small phone's screen the numbers and the letters are closer.
        let small = l.whole.is_some();
        let (number_right, title_left) = if small { (46.0, 56.0) } else { (62.0, 78.0) };
        self.scrolled_rows(ui, cx, content, "music_list", keys, |state, ui, rows| {
            if tracks.is_empty() {
                rows.note(
                    ui,
                    cx,
                    "No music was found in your game files.",
                    color::FAINT,
                );
                return;
            }
            let mut letters = TEXT * 1.05 * s;
            if small {
                let room = rows.width() - (title_left + 8.0) * s - 1.0;
                let widest = tracks.iter().map(|t| cx.theme.measure(Face::Body, &t.name, letters)).fold(1.0, f32::max);
                letters *= (room / widest).clamp(0.7, 1.0);
            }
            for (i, track) in tracks.iter().enumerate() {
                let rect = rows.row(ui, cx, 36.0);
                let id = Id::new(("track", i));
                // A piece the game plays from notes has no recording to play here.
                let playable = !track.stream.is_empty();
                let response = ui.interact(
                    rect.expand2(vec2(12.0 * s, 3.0 * s)),
                    id,
                    if playable { Sense::click() } else { Sense::hover() },
                );
                if playable && response.hovered() {
                    cx.hover_tick(id);
                }
                // Two titles can be one recording; the row that was picked is the one marked.
                let same = playing_index
                    .is_some_and(|p| playable && tracks[p].stream.eq_ignore_ascii_case(&track.stream));
                let current = !state.settings.launcher.mute_music
                    && same
                    && match picked_row {
                        Some(row) if tracks.get(row).is_some_and(|t| t.stream.eq_ignore_ascii_case(&track.stream)) => row == i,
                        _ => playing_index == Some(i),
                    };
                // A note beside the track that is playing.
                if current {
                    if let Some(note) = cx.theme.note {
                        let bounce = (cx.motion() as f32 * 4.0).sin().abs() * 3.0 * s;
                        cx.theme.text(
                            ui.painter(),
                            Face::Body,
                            pos2(rect.left() + 16.0 * s, rect.center().y - bounce),
                            Align2::CENTER_CENTER,
                            &note.to_string(),
                            TEXT * 1.15 * s,
                            color::ACCENT,
                        );
                    }
                }
                // Its number on the soundtrack, then its title.
                cx.theme.text(
                    ui.painter(),
                    Face::Body,
                    pos2(rect.left() + number_right * s, rect.center().y),
                    Align2::RIGHT_CENTER,
                    &(i + 1).to_string(),
                    TEXT * s,
                    if playable { color::DIM } else { color::FAINT },
                );
                let text_rect = Rect::from_min_max(
                    pos2(rect.left() + title_left * s, rect.top()),
                    pos2(rect.right() - 8.0 * s, rect.bottom()),
                );
                let ink = if current {
                    Ink::plain(color::CHOSEN)
                } else if playable {
                    Ink::plain(color::TEXT)
                } else {
                    Ink::plain(color::FAINT)
                };
                widgets::left_ink(ui, cx, text_rect, &track.name, letters, ink);
                let pressed = rows.keys().is_some_and(|k| k.select);
                if playable && (response.clicked() || pressed) {
                    cx.sfx(Sfx::Select);
                    chosen = Some(i);
                }
            }
        });
        if let Some(i) = chosen {
            ui.ctx().data_mut(|d| d.insert_temp(picked_id, i));
            let stream = tracks[i].stream.clone();
            self.settings.launcher.music_track = stream.clone();
            self.settings.launcher.mute_music = false;
            self.want_track = Some(stream);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_step_through_choices() {
        // Choices and sliders are tested with the shared rows (`sb4_look::page`).
        let left = Some(NavInput {
            left: true,
            ..Default::default()
        });
        let select = Some(NavInput {
            select: true,
            ..Default::default()
        });
        assert_eq!(page::key_step(left), -1);
        assert_eq!(page::key_step(select), 0);
    }

    #[test]
    fn the_launcher_lays_its_screens_out_as_the_settings_screen_does() {
        // The layout itself is tested with the shared screen (`sb4_look::settings`).
        let area = Rect::from_min_size(pos2(0.0, 38.0), vec2(1280.0, 682.0));
        let l = layout(area, 1.0, Some(1.9));
        assert_eq!(l.panel.size(), vec2(726.0, 606.0));
    }
}
