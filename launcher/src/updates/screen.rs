//! The Updates screen: the menu at the left (check, install, the settings, back) and a
//! framed window at the right with the installed version, the state of things and the settings;
//! the questions asked over any screen (closing during an update, the restart that is about to
//! happen); and the words for them. Drawn with the launcher's own kit like the other screens.

use super::change::Status as ChangeStatus;
use super::git::{Found, UpdateError};
use super::logic::duration_words;
use super::update::Back;
use super::{RESTART_SECONDS, Status};
use crate::pages::Layout;
use crate::state::{Focus, Screen, State};
use crate::ui::widgets::{self, Kind, MenuItem, Rows, SMALL, TEXT};
use crate::ui::{Cx, NavInput, Sfx, color};
use egui::{Color32, Id, Rect, Ui, pos2, vec2};
use sb4_hd::choices::{DLSS_DOWNLOAD, DLSS_GIVES, DLSS_NOTICE, HD_TIME, Part};
use sb4_look::page;
use sb4_look::settings::{message_box, message_rect};
use sb4_settings::UpdateFollow;
use std::time::{Duration, SystemTime};

/// What each line of the menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Check,
    Install,
    Restart,
    Undo,
    /// The game's program for the version of the files chosen.
    Version,
    CheckAtStart,
    InstallByItself,
    Follow,
    /// What an update builds and fetches: the HD texture pack, and NVIDIA's DLSS kit.
    HdPack,
    /// The pack itself: what is there, and to make it, make it again, go on, stop or remove it.
    Pack,
    Dlss,
    Back,
}

/// A time since in plain words.
pub fn ago_words(seconds: u64) -> String {
    match seconds {
        0..=44 => "just now".to_string(),
        45..=3599 => format!("{} min ago", (seconds + 30) / 60),
        3600..=86_399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

/// The credit for NVIDIA DLSS, in the Updates screen's panel (the launcher's version and the
/// like) while its kit is there.
const CREDIT_DLSS: &str = "NVIDIA DLSS: the DLSS upscaler is NVIDIA's own, used through NVIDIA Streamline.";

impl State {
    /// The lines of the menu, with what each does.
    fn updates_menu(&self) -> (Vec<Act>, Vec<MenuItem<'static>>) {
        let u = &self.updates;
        let can = u.can_update();
        let broken_off = u.broken_off().is_some();
        let mut entries: Vec<(Act, MenuItem<'static>)> = vec![(Act::Check, MenuItem::new("Check Now").enabled(can && !u.busy() && !broken_off && !matches!(u.status, Status::Done(_))))];
        entries.push(match &u.status {
            Status::Done(_) => (Act::Restart, MenuItem::new("Restart the Launcher")),
            _ if broken_off => (Act::Install, MenuItem::new("Continue Update").enabled(can && !u.busy())),
            _ => (Act::Install, MenuItem::new("Update Now").enabled(can && !u.busy() && u.available())),
        });
        if broken_off {
            entries.push((Act::Undo, MenuItem::new("Go Back").enabled(can && !u.busy())));
        }
        // The game's program is of another version than the files: the same button as the update's.
        // (Not while an update is broken off or waits for its restart: it builds the game too, and the
        // menu has a line more then already.)
        let changing = self.version_mismatch().is_some() && !broken_off && !matches!(u.status, Status::Done(_));
        if changing {
            entries.push((Act::Version, MenuItem::new("Change Version").enabled(!u.busy())));
        }
        let settings = &self.settings.updates;
        entries.push((Act::CheckAtStart, MenuItem::new("Check at Start").value(on_off(settings.check_at_start))));
        entries.push((Act::InstallByItself, MenuItem::new("Install by Itself").value(on_off(settings.install_by_itself))));
        entries.push((Act::Follow, MenuItem::new("Follow").value(settings.follow.label())));
        // What an update builds and fetches. Not while one runs: it has begun with what was chosen.
        let wanted = u.wanted_shown(self.settings.graphics.hd_textures);
        let choosable = can && !u.updating();
        entries.push((Act::HdPack, MenuItem::new("HD Texture Pack").value(on_off(wanted.hd)).enabled(choosable)));
        // The pack itself, from a checkout and from a copy the setup program made. (Not while an
        // update is broken off, or the game's version is to be changed: the menu has a line more then.)
        if let Some(value) = self.hd_menu_value().filter(|_| !broken_off && !changing) {
            entries.push((Act::Pack, MenuItem::new("HD Pack").value(value)));
        }
        entries.push((Act::Dlss, MenuItem::new("NVIDIA DLSS").value(on_off(wanted.dlss)).enabled(choosable)));
        entries.push((Act::Back, MenuItem::new("Back").back()));
        entries.into_iter().unzip()
    }

    pub(crate) fn draw_updates(&mut self, ui: &mut Ui, cx: &Cx, l: &Layout, nav: NavInput) {
        self.hd_seen();
        let (acts, items) = self.updates_menu();
        let back = acts.len() - 1;
        if nav.back {
            cx.sfx(Sfx::Back);
            self.go(Screen::Home, cx.time);
            return;
        }
        // The cursor stays on the same line when the menu gains or loses one: on what it was on
        // when last drawn, unless it was moved since (on coming back to the page, say).
        if let Some((on, at)) = self.updates_on
            && *self.cursor() == at
            && let Some(now) = acts.iter().position(|act| *act as u8 == on)
        {
            *self.cursor() = now;
        }
        *self.cursor() = (*self.cursor()).min(back);
        let picked = self.screen_menu(ui, cx, l, "updates_menu", &items, nav);
        let at = (*self.cursor()).min(back);
        self.updates_on = Some((acts[at] as u8, at));
        if let Some(picked) = picked {
            match acts[picked] {
                Act::Check => self.updates.want_check = true,
                Act::Install => self.updates.want_install = true,
                Act::Restart => self.updates.want_restart = true,
                Act::Undo => self.updates.want_undo = true,
                Act::Version => {
                    if let Some((files, _)) = self.version_mismatch() {
                        self.ask_version_change(files, cx.time);
                    }
                }
                Act::CheckAtStart => self.settings.updates.check_at_start = !self.settings.updates.check_at_start,
                Act::InstallByItself => self.settings.updates.install_by_itself = !self.settings.updates.install_by_itself,
                Act::Follow => {
                    let all = UpdateFollow::ALL;
                    let at = all.iter().position(|f| *f == self.settings.updates.follow).unwrap_or(0);
                    self.settings.updates.follow = all[(at + 1) % all.len()];
                    // What was found was for the other kind of version. (Not in a copy the setup
                    // program made, which is offered releases whichever is followed.)
                    if !self.updates.by_setup && matches!(self.updates.status, Status::Checked(_) | Status::CheckFailed(_)) {
                        self.updates.status = Status::Idle;
                    }
                }
                Act::HdPack => self.updates.toggle(Part::Hd, self.settings.graphics.hd_textures),
                Act::Pack => self.hd_menu_pressed(),
                Act::Dlss => self.updates.toggle(Part::Dlss, self.settings.graphics.hd_textures),
                Act::Back => self.go(Screen::Home, cx.time),
            }
        }
        // Keys never go into the window: it has nothing to choose in.
        self.focus = Focus::Menu;

        let s = cx.s;
        let panel = l.panel;
        widgets::panel(ui, cx, panel);
        widgets::panel_title(ui, cx, panel, "Updates");
        widgets::panel_foot(ui, cx, panel, &self.updates_headline());
        let content = page::panel_content(panel, s);
        self.scrolled_rows(ui, cx, content, "updates_panel", NavInput::default(), |state, ui, rows| state.updates_rows(ui, cx, rows));
    }

    /// The short state in the window's foot.
    fn updates_headline(&self) -> String {
        let u = &self.updates;
        if let Err(error) = &u.checkout {
            return match error {
                UpdateError::ByRecompLauncher => "Updated by RecompLauncher".into(),
                _ if error.is_permanent() => "Can't update this copy".into(),
                _ => "Not available".into(),
            };
        }
        match &u.change.status {
            ChangeStatus::Running { progress, quick: false, .. } => return format!("Building the game: step {} of {}", progress.step.max(1), progress.steps),
            ChangeStatus::Running { to, .. } => return format!("Changing to {}", super::change::version_phrase(*to)),
            _ => {}
        }
        match &u.status {
            Status::Idle => "Not checked yet".into(),
            Status::Checking => "Checking...".into(),
            Status::Checked(c) => match &c.found {
                Found::UpToDate => "Up to date".into(),
                Found::NoRelease => "No release yet".into(),
                _ => format!("{} is available", u.new_version().unwrap_or_default()),
            },
            Status::CheckFailed(_) => "Could not check".into(),
            Status::Updating { progress, .. } => format!("Step {} of {}", progress.step.max(1), progress.steps),
            Status::Done(done) => format!("{} installed", done.label),
            Status::Failed(_) => "The update did not work".into(),
            Status::Interrupted(_) => "An update was broken off".into(),
            Status::GoingBack => "Going back...".into(),
        }
    }

    fn updates_rows(&self, ui: &Ui, cx: &Cx, rows: &mut Rows) {
        let u = &self.updates;
        rows.heading(ui, cx, "Installed");
        let (version, commit) = match &u.installed {
            Some(i) => {
                let version = match (&i.tag, i.after) {
                    (Some(tag), 0) => tag.clone(),
                    (Some(tag), 1) => format!("{tag}, with 1 later change"),
                    (Some(tag), n) => format!("{tag}, with {n} later changes"),
                    (None, _) => format!("{}, before the first release", i.version()),
                };
                (version, format!("{}, made {}", i.short, i.date))
            }
            None if u.can_update() && u.unread.is_none() => ("Reading...".to_string(), "Reading...".to_string()),
            None if u.can_update() => ("Not known".to_string(), "Not known".to_string()),
            None => (format!("v{}", env!("CARGO_PKG_VERSION")), "Not known: not in a checkout".to_string()),
        };
        pair(ui, cx, rows, "Version", &version, color::TEXT);
        if u.by_setup {
            // A copy the setup program made is of a release, and has no commit to name.
            pair(ui, cx, rows, "Installed by", "Cosmic Co-op's setup program", color::TEXT);
        } else {
            pair(ui, cx, rows, "Commit", &commit, color::TEXT);
        }
        rows.space(8.0);
        self.version_rows(ui, cx, rows);

        rows.heading(ui, cx, "State");
        if let Err(error) = &u.checkout {
            wrapped(ui, cx, rows, &error.plain(), color::TEXT);
            if error.is_permanent() && *error != UpdateError::ByRecompLauncher {
                wrapped(ui, cx, rows, "Build the project from its checkout, or get a new copy of the launcher, to use updates.", color::DIM);
            }
        } else {
            self.status_rows(ui, cx, rows);
        }
        rows.space(8.0);

        rows.heading(ui, cx, "Settings");
        let settings = &self.settings.updates;
        pair(ui, cx, rows, "Check at start", on_off(settings.check_at_start), color::TEXT);
        pair(ui, cx, rows, "Install by itself", on_off(settings.install_by_itself), color::TEXT);
        pair(ui, cx, rows, "Follow", settings.follow.label(), color::TEXT);
        let follow = match settings.follow {
            UpdateFollow::Releases => "Only numbered releases are offered.",
            // (A setup program is made for a release only.)
            UpdateFollow::Nightly if u.by_setup => "This copy was made by the setup program, which updates it: only numbered releases are offered here. The newest work before a release needs a git checkout.",
            UpdateFollow::Nightly => "The newest work is offered as soon as it lands, before it is in a release.",
        };
        wrapped(ui, cx, rows, follow, color::DIM);
        let sent = if u.by_setup {
            "Nothing about you is sent: the launcher only asks GitHub which release is the newest, and downloads that release's setup program from it."
        } else {
            "Nothing about you is sent: the launcher only asks GitHub, through git, which versions exist."
        };
        wrapped(ui, cx, rows, sent, color::FAINT);
        if u.can_update() {
            rows.space(8.0);
            rows.heading(ui, cx, "What an update builds");
            let wanted = u.wanted_shown(self.settings.graphics.hd_textures);
            pair(ui, cx, rows, "HD texture pack", on_off(wanted.hd), color::TEXT);
            let hd = if wanted.hd {
                format!("An update makes the HD texture pack too, or finishes it: {HD_TIME}.")
            } else {
                "An update leaves the HD texture pack alone: one already made stays in use. Turn it on to make it at the next update; a pack left half made is gone on with.".to_string()
            };
            wrapped(ui, cx, rows, &hd, color::DIM);
            if let Some(row) = self.hd_row() {
                sb4_look::settings::pack_status_rows(ui, cx, rows, &row);
            }
            pair(ui, cx, rows, "NVIDIA DLSS", on_off(wanted.dlss), color::TEXT);
            let dlss = if wanted.dlss {
                format!("An update fetches NVIDIA's DLSS kit once ({DLSS_DOWNLOAD}): {DLSS_GIVES}, for GeForce RTX cards.")
            } else {
                format!("An update does not fetch NVIDIA's DLSS kit ({DLSS_DOWNLOAD}: {DLSS_GIVES}, for GeForce RTX cards). A kit already fetched stays in use.")
            };
            wrapped(ui, cx, rows, &dlss, color::DIM);
            wrapped(ui, cx, rows, DLSS_NOTICE, color::FAINT);
            if let Some(error) = &u.choices_error {
                wrapped(ui, cx, rows, error, color::BAD);
            }
        }
        // A copy the setup program made has no git history to update from, and has the pack all the same.
        if !u.can_update()
            && let Some(row) = self.hd_row()
        {
            rows.space(8.0);
            rows.heading(ui, cx, "HD texture pack");
            sb4_look::settings::pack_status_rows(ui, cx, rows, &row);
        }
        // NVIDIA's licence asks that DLSS be credited where it is used: only where its files are.
        if self.kits.as_deref().is_some_and(|k| sb4_hd::kit_fetched(k, "dlss")) {
            rows.space(8.0);
            rows.heading(ui, cx, "Credits");
            wrapped(ui, cx, rows, CREDIT_DLSS, color::TEXT);
        }
    }

    /// At the top of the Game Files screen's window: that the program is built for another version
    /// than the files are, and the change under way or that failed; nothing where all is well.
    pub(crate) fn game_program_version_rows(&self, ui: &Ui, cx: &Cx, rows: &mut Rows) {
        match &self.updates.change.status {
            ChangeStatus::Running { to, progress, quick: false, .. } => {
                wrapped(ui, cx, rows, &format!("Building the game for {}: step {} of {}: {}", super::change::version_phrase(*to), progress.step.max(1), progress.steps, progress.what), color::ACCENT);
                wrapped(ui, cx, rows, "The game cannot be played until it is done. The Updates screen shows how far it is.", color::DIM);
            }
            ChangeStatus::Running { to, .. } => wrapped(ui, cx, rows, &format!("Putting the game's program for {} in place...", super::change::version_phrase(*to)), color::ACCENT),
            ChangeStatus::Failed(failed) => {
                wrapped(ui, cx, rows, &failed.why, color::BAD);
                if let Some(still) = failed.still {
                    wrapped(ui, cx, rows, &format!("The game's program is still there, and built for {}.", super::change::version_phrase(still)), color::GOOD);
                }
            }
            _ => {}
        }
        if let Some((files, program)) = self.version_mismatch()
            && !matches!(self.updates.change.status, ChangeStatus::Running { .. })
        {
            let line = format!("It is built for {}, and your game files are of {}. Play changes it, or choose Change Version.", super::change::version_phrase(program), super::change::version_phrase(files));
            wrapped(ui, cx, rows, &line, color::ORANGE_DEEP);
        }
    }

    /// What version of the game the files are and the program is built for, and a change of it.
    fn version_rows(&self, ui: &Ui, cx: &Cx, rows: &mut Rows) {
        let (files, program) = (self.files_version, self.program_version());
        let change = &self.updates.change;
        if files.is_none() && program.is_none() && matches!(change.status, ChangeStatus::Idle) {
            return;
        }
        rows.heading(ui, cx, "Game version");
        let name = |region: Option<sb4_settings::Region>, none: &str| region.map_or(none.to_string(), |r| r.name().to_string());
        pair(ui, cx, rows, "Game files", &name(files, "Not known"), color::TEXT);
        let built_ink = if self.version_mismatch().is_some() { color::ORANGE_DEEP } else { color::TEXT };
        pair(ui, cx, rows, "Built for", &name(program, if self.game_built { "Reading..." } else { "Not built" }), built_ink);
        let log = format!("Log: {}", self.updates.files.log.display());
        match &change.status {
            ChangeStatus::Running { to, progress, started, quick } => {
                if *quick {
                    wrapped(ui, cx, rows, &format!("Putting the game's program for {} in place...", super::change::version_phrase(*to)), color::ACCENT);
                } else {
                    pair(ui, cx, rows, "Step", &format!("{} of {}: {}", progress.step.max(1), progress.steps, progress.what), color::TEXT);
                    let bar = rows.strip(16.0);
                    let (track, done) = (bar, Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * progress.fraction(), bar.bottom())));
                    cx.theme.fill(ui.painter(), track, color::FIELD);
                    cx.theme.fill(ui.painter(), done, color::CHOSEN);
                    cx.theme.outline(ui.painter(), track, (1.5 * cx.s).max(1.0), color::FIELD_EDGE);
                    pair(ui, cx, rows, "Time taken", &duration_words(started.elapsed().as_secs()), color::TEXT);
                    if !progress.news.is_empty() {
                        let strip = rows.strip(22.0);
                        let fitted = cx.theme.fit_unknown(sb4_look::ui::theme::Face::Body, &progress.news, SMALL * cx.s, strip.width());
                        widgets::left_text(ui, cx, strip, &fitted, SMALL * cx.s, color::FAINT);
                    }
                    rows.space(4.0);
                    wrapped(ui, cx, rows, "The game cannot be played until this is done, which takes some minutes the first time for each version. Closing the launcher stops it; the game's program stays as it was.", color::DIM);
                    wrapped(ui, cx, rows, &log, color::FAINT);
                }
            }
            ChangeStatus::Failed(failed) => {
                wrapped(ui, cx, rows, &failed.why, color::BAD);
                match failed.still {
                    Some(still) => wrapped(ui, cx, rows, &format!("The game's program is still there, and built for {}.", super::change::version_phrase(still)), color::GOOD),
                    None => wrapped(ui, cx, rows, "The game's program could not be read: build the game again.", color::BAD),
                }
                if failed.log {
                    wrapped(ui, cx, rows, &log, color::FAINT);
                }
            }
            ChangeStatus::Done { to, seconds, quick } => {
                pair(ui, cx, rows, "Changed to", to.name(), color::GOOD);
                if !quick {
                    pair(ui, cx, rows, "Time taken", &duration_words(*seconds), color::TEXT);
                }
            }
            ChangeStatus::Idle => {
                if let Some((files, program)) = self.version_mismatch() {
                    let line = format!("Your game files are of {}, and the game was built for {}. Play asks to change it, or choose Change Version.", super::change::version_phrase(files), super::change::version_phrase(program));
                    wrapped(ui, cx, rows, &line, color::TEXT);
                }
            }
        }
        rows.space(8.0);
    }

    fn status_rows(&self, ui: &Ui, cx: &Cx, rows: &mut Rows) {
        let u = &self.updates;
        let log = format!("Log: {}", u.files.log.display());
        match &u.status {
            Status::Idle => {
                if let Some(error) = &u.unread {
                    wrapped(ui, cx, rows, &error.plain(), color::BAD);
                }
                wrapped(ui, cx, rows, "Not checked yet. Choose Check Now.", color::DIM);
            }
            Status::GoingBack => wrapped(ui, cx, rows, "Putting the version from before back...", color::ACCENT),
            Status::Checking => wrapped(ui, cx, rows, "Asking GitHub which versions there are...", color::ACCENT),
            Status::Checked(c) => {
                let ago = SystemTime::now().duration_since(c.when).unwrap_or(Duration::ZERO).as_secs();
                match &c.found {
                    Found::UpToDate => {
                        pair(ui, cx, rows, "Up to date", &format!("checked {}", ago_words(ago)), color::GOOD);
                    }
                    Found::NoRelease => {
                        wrapped(ui, cx, rows, "No release has been published yet.", color::TEXT);
                        wrapped(ui, cx, rows, &format!("Checked {}. Nothing to install: the launcher will offer the first one when it comes.", ago_words(ago)), color::DIM);
                    }
                    Found::Release { release, notes } => {
                        pair(ui, cx, rows, "New release", &release.tag, color::ACCENT);
                        pair(ui, cx, rows, "Checked", &ago_words(ago), color::DIM);
                        if !notes.is_empty() {
                            rows.space(4.0);
                            for line in notes.iter().take(14) {
                                if line.is_empty() {
                                    rows.space(6.0);
                                } else {
                                    wrapped(ui, cx, rows, line, color::TEXT);
                                }
                            }
                            if notes.len() > 14 {
                                wrapped(ui, cx, rows, "...", color::DIM);
                            }
                        }
                        self.install_hint(ui, cx, rows);
                    }
                    Found::Change { subjects, more, .. } => {
                        let new = match subjects.len() as u32 + more {
                            1 => "1 change on the main branch".to_string(),
                            count => format!("{count} changes on the main branch"),
                        };
                        pair(ui, cx, rows, "New", &new, color::ACCENT);
                        pair(ui, cx, rows, "Checked", &ago_words(ago), color::DIM);
                        rows.space(4.0);
                        for line in subjects {
                            wrapped(ui, cx, rows, &format!("- {line}"), color::TEXT);
                        }
                        if *more > 0 {
                            wrapped(ui, cx, rows, &format!("and {more} more"), color::DIM);
                        }
                        self.install_hint(ui, cx, rows);
                    }
                }
            }
            Status::CheckFailed(error) => {
                wrapped(ui, cx, rows, &error.plain(), color::BAD);
                if !error.is_permanent() {
                    wrapped(ui, cx, rows, "Nothing was changed.", color::DIM);
                }
            }
            Status::Updating { progress, started } => {
                pair(ui, cx, rows, "Step", &format!("{} of {}: {}", progress.step.max(1), progress.steps, progress.what), color::TEXT);
                let bar = rows.strip(16.0);
                let (track, done) = (bar, Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * progress.fraction(), bar.bottom())));
                cx.theme.fill(ui.painter(), track, color::FIELD);
                cx.theme.fill(ui.painter(), done, color::CHOSEN);
                cx.theme.outline(ui.painter(), track, (1.5 * cx.s).max(1.0), color::FIELD_EDGE);
                pair(ui, cx, rows, "Time taken", &duration_words(started.elapsed().as_secs()), color::TEXT);
                if !progress.news.is_empty() {
                    let strip = rows.strip(22.0);
                    // The build's own output, of any length: cut in the middle where too long.
                    let fitted = cx.theme.fit_unknown(sb4_look::ui::theme::Face::Body, &progress.news, SMALL * cx.s, strip.width());
                    widgets::left_text(ui, cx, strip, &fitted, SMALL * cx.s, color::FAINT);
                }
                rows.space(4.0);
                wrapped(ui, cx, rows, "You can keep playing meanwhile: Play uses the old game until the new one is ready. Closing the launcher stops the update, and the next start can go on or go back.", color::DIM);
                wrapped(ui, cx, rows, &log, color::FAINT);
            }
            Status::Done(done) => {
                pair(ui, cx, rows, "Updated to", &done.label, color::GOOD);
                pair(ui, cx, rows, "Time taken", &duration_words(done.seconds), color::TEXT);
                rows.space(4.0);
                match u.restart_at {
                    Some(at) => {
                        let left = (at - cx.time).ceil().max(0.0) as u32;
                        wrapped(ui, cx, rows, &format!("Restarting in {left} s."), color::ACCENT);
                    }
                    None => wrapped(ui, cx, rows, "Restart the launcher to use the new version.", color::TEXT),
                }
                if let Some(note) = &done.note {
                    wrapped(ui, cx, rows, note, color::ORANGE_DEEP);
                }
            }
            Status::Failed(failure) => {
                wrapped(ui, cx, rows, &failure.error.plain(), color::BAD);
                match &failure.back {
                    Back::Done => wrapped(ui, cx, rows, "The old version is still here and works.", color::GOOD),
                    Back::NotNeeded => wrapped(ui, cx, rows, "Nothing was changed.", color::DIM),
                    Back::Failed(why) => wrapped(ui, cx, rows, &format!("Going back to the old version did not work by itself: {why} The next start of the launcher offers to go on or go back."), color::BAD),
                }
                if matches!(failure.error, UpdateError::Build { .. }) || matches!(failure.back, Back::Failed(_)) {
                    wrapped(ui, cx, rows, &log, color::FAINT);
                }
            }
            Status::Interrupted(saved) => {
                pair(ui, cx, rows, "Broken off", &format!("an update to {}", saved.label()), color::ORANGE_DEEP);
                let back = if u.by_setup {
                    // (The setup program had written the new source already; there is no older one to put back.)
                    "Go Back puts the programs from before back; the new source stays, and the next update builds it."
                } else {
                    "Go Back puts the version from before back."
                };
                wrapped(ui, cx, rows, &format!("The launcher was closed while it was being installed. Continue Update carries on from there; {back}"), color::TEXT);
            }
        }
    }

    fn install_hint(&self, ui: &Ui, cx: &Cx, rows: &mut Rows) {
        rows.space(4.0);
        let computer = super::git::this_computer();
        let text = if self.updates.by_setup {
            // A copy the setup program made: what Update does there, said before it is done.
            let how = format!("The launcher downloads this release's setup program from GitHub, checks it against the release's checksums, and runs it on this folder: it is built on this {computer} from your own game files, which takes a while, and you can keep playing meanwhile.");
            if self.updates.installed_before {
                // (Not by itself a second time: see `copy::installed_before`.)
                format!("This launcher installed that release before and is still the version it was, so it is not installed by itself again. Choose Update Now to install it once more. {how}")
            } else if self.settings.updates.install_by_itself {
                format!("It is installed by itself. {how}")
            } else {
                format!("Choose Update Now to install it. {how}")
            }
        } else if self.settings.game.extracted_dir.is_none() {
            "To install it, first choose your extracted game folder on the Game Files screen: the update is built from your own game files.".to_string()
        } else if self.settings.updates.install_by_itself {
            format!("It is installed by itself. It is built on this {computer} from your own game files, which takes a while, and you can keep playing meanwhile.")
        } else {
            format!("Choose Update Now to install it. It is built on this {computer} from your own game files, which takes a while, and you can keep playing meanwhile.")
        };
        wrapped(ui, cx, rows, &text, color::DIM);
    }

    /// The questions asked over every screen: closing while an update runs, and the restart that
    /// is about to happen.
    pub(crate) fn draw_update_overlays(&mut self, ctx: &egui::Context, cx: &Cx) {
        let below = crate::app::below_title(ctx, cx);
        let s = cx.s;
        // What it asked about has ended while it was up: nothing to ask about now, and the
        // launcher stays open, as it was when the question was not answered.
        if self.updates.ask_quit && !self.updates.building() && self.extraction.is_none() && !self.app.importing() && !self.mods.is_installing() {
            self.updates.ask_quit = false;
            self.updates.quit_leave = false;
            self.want_quit = false;
        }
        if self.updates.ask_quit {
            // The same question for an extraction or a mod's install, when no update is running.
            let updating = self.updates.updating();
            let changing = self.updates.change.running();
            let (title, staying) = if updating {
                ("Close during an update?", "Keep Updating")
            } else if changing {
                ("Close while the game is built?", "Keep Building")
            } else if self.extraction.is_some() {
                ("Close during an extraction?", "Keep Extracting")
            } else if self.app.importing() {
                ("Close during an import?", "Keep Importing")
            } else {
                ("Close during an install?", "Keep Installing")
            };
            let lines = if updating {
                [
                    "An update is being installed.".to_string(),
                    "If you close the launcher now it stops, and the next time".to_string(),
                    "you open it you can go on with the update or go back.".to_string(),
                    String::new(),
                    String::new(),
                ]
            } else if changing {
                [
                    "The game is being built for another version.".to_string(),
                    "If you close the launcher now it stops, and the game's program".to_string(),
                    "stays as it was. Changing again goes on from what was built.".to_string(),
                    String::new(),
                    String::new(),
                ]
            } else if self.extraction.is_some() {
                [
                    "The game is being extracted from your disc image.".to_string(),
                    "If you close the launcher now it stops, and what it".to_string(),
                    "extracted so far is cleared away.".to_string(),
                    String::new(),
                    String::new(),
                ]
            } else if self.app.importing() {
                [
                    "A game bundle is being imported.".to_string(),
                    "If you close the app now it stops, and what it".to_string(),
                    "unpacked so far is cleared away.".to_string(),
                    String::new(),
                    String::new(),
                ]
            } else {
                [
                    "A mod is being installed.".to_string(),
                    "If you close the launcher now it stops, and what was".to_string(),
                    "downloaded so far is cleared away.".to_string(),
                    String::new(),
                    String::new(),
                ]
            };
            let (mut keep, mut leave) = (false, false);
            // The keys choose between the two buttons; Keep Updating is the one that is there first.
            if cx.nav.left || cx.nav.right {
                self.updates.quit_leave = cx.nav.right;
                cx.sfx(Sfx::Hover);
            }
            let leaving = self.updates.quit_leave;
            page::overlay(ctx, cx, "update_quit", below, 0.65, |ui| {
                message_box(ui, cx, title, &lines, false);
                let rect = message_rect(cx, ui.ctx().screen_rect(), &lines, false);
                let y = rect.bottom() - 52.0 * s;
                let size = vec2(210.0 * s, 46.0 * s);
                let stay = Rect::from_center_size(pos2(rect.center().x - 120.0 * s, y), size);
                let go = Rect::from_center_size(pos2(rect.center().x + 120.0 * s, y), size);
                keep = widgets::question_button(ui, cx, stay, Id::new("update_quit_keep"), staying, !leaving, true);
                leave = widgets::question_button(ui, cx, go, Id::new("update_quit_leave"), "Close Anyway", leaving, true);
            });
            if keep || cx.nav.back || (cx.nav.select && !leaving) {
                self.updates.ask_quit = false;
                self.updates.quit_leave = false;
                self.want_quit = false;
            } else if leave || cx.nav.select {
                self.updates.ask_quit = false;
                self.updates.quit_leave = false;
                self.updates.quit_confirmed = true;
                self.want_quit = true;
                // An extraction stops, and clears away what it wrote before the launcher closes.
                if let Some(job) = self.extraction.take() {
                    let _ = job.stop_and_wait(std::time::Duration::from_secs(10));
                }
                self.stop_import_and_wait(std::time::Duration::from_secs(10));
                self.stop_install_and_wait(std::time::Duration::from_secs(5));
            }
        }
        self.draw_change_question(ctx, cx);
        if let (Some(at), Status::Done(done)) = (self.updates.restart_at, &self.updates.status) {
            let left = (at - cx.time).ceil().clamp(0.0, RESTART_SECONDS) as u32;
            let lines = [format!("{} is installed.", done.label), format!("Restarting in {left} s"), String::new(), String::new()];
            let mut stop = false;
            page::overlay(ctx, cx, "update_restart", below, 0.45, |ui| {
                message_box(ui, cx, "Update installed", &lines, false);
                let rect = message_rect(cx, ui.ctx().screen_rect(), &lines, false);
                let button = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 52.0 * s), vec2(210.0 * s, 46.0 * s));
                stop = widgets::button(ui, cx, button, Id::new("update_restart_stop"), "Stay Here", Kind::Primary, true);
            });
            if stop || cx.nav.select || cx.nav.back {
                self.updates.restart_stopped = true;
                self.updates.restart_at = None;
            }
        }
    }

    /// A question over the screen has the keys.
    pub(crate) fn update_question_up(&self) -> bool {
        self.updates.ask_quit || self.change_question_up() || (self.updates.restart_at.is_some() && matches!(self.updates.status, Status::Done(_)))
    }
}

/// A label at the left and its value beside it.
fn pair(ui: &Ui, cx: &Cx, rows: &mut Rows, label: &str, value: &str, ink: Color32) {
    let s = cx.s;
    let strip = rows.strip(26.0);
    let split = strip.left() + strip.width() * 0.34;
    widgets::left_text(ui, cx, Rect::from_min_max(strip.min, pos2(split - 10.0 * s, strip.bottom())), label, SMALL * s, color::DIM);
    widgets::left_text(ui, cx, Rect::from_min_max(pos2(split, strip.top()), strip.max), value, TEXT * s, ink);
}

/// Text broken into lines that fit the window, each in the small note size.
fn wrapped(ui: &Ui, cx: &Cx, rows: &mut Rows, text: &str, ink: Color32) {
    for line in cx.theme.wrap(sb4_look::ui::theme::Face::Body, text, SMALL * cx.s, rows.width()) {
        rows.note(ui, cx, &line, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_since_are_told_in_plain_words() {
        assert_eq!(ago_words(3), "just now");
        assert_eq!(ago_words(190), "3 min ago");
        assert_eq!(ago_words(7300), "2 h ago");
        assert_eq!(ago_words(200_000), "2 days ago");
    }

    #[test]
    fn a_copy_the_setup_program_made_is_offered_updates_and_one_from_nowhere_is_not() {
        let dir = std::env::temp_dir().join(format!("sb4-updates-screen-{}", std::process::id()));
        let mut state = State::new(dir.join("settings.toml"));
        let line = |state: &State, act: Act| {
            let (acts, items) = state.updates_menu();
            items[acts.iter().position(|a| *a == act).unwrap()].enabled
        };
        assert!(crate::updates::pretend(&mut state.updates, "copy"));
        assert_eq!(state.updates_headline(), "v9.0.0 is available");
        assert!(line(&state, Act::Check) && line(&state, Act::Install));
        // What an update builds can be chosen there too: the setup program is told the choices.
        assert!(line(&state, Act::HdPack) && line(&state, Act::Dlss));
        assert!(crate::updates::pretend(&mut state.updates, "notcheckout"));
        assert_eq!(state.updates_headline(), "Can't update this copy");
        assert!(!line(&state, Act::Check) && !line(&state, Act::Install));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
