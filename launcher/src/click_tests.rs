//! Drives the launcher's interface without a window: feeds pointer and key events to egui, lets
//! the real drawing code run with a look loaded from a game-shaped folder of test patterns, and
//! checks what the clicks and keys did to the settings.

use crate::app::{Motion, draw_frame, interface_scale, move_on};
use crate::assets::{ThemeOverrides, load};
use crate::audio::Audio;
use crate::capture::Pads;
use crate::gamefiles::GameDir;
use crate::jukebox::Track;
use crate::state::{CaptureKind, Focus, PathTarget, Screen, State, Tab};
use crate::ui::theme::{Face, Theme};
use crate::ui::{Cx, NavInput};
use egui::{self, Event, Id, Key, PointerButton, Pos2, Rect, pos2, vec2};
use sb4_settings::{
    Action, AspectRatio, FramerateCap, HudPlacement, InputBind, PointerSource, Settings,
    WindowMode,
};
use std::cell::Cell;
use std::path::PathBuf;

mod loadouts;
mod mods;
mod phone;
mod versions;

/// Tall enough that every page fits without scrolling, so every control can be clicked.
const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1280.0, 3000.0));

const TITLE_STREAM: &str = "AudioRes/Stream/Test_title_strm.ast";
const WORLD_STREAM: &str = "AudioRes/Stream/Test_boss_strm.ast";

struct Harness {
    ctx: egui::Context,
    state: State,
    theme: Theme,
    audio: Audio,
    pads: Pads,
    time: f64,
    /// The clock what only moves goes by, as the window keeps it.
    motion: Motion,
    last_hovered: Option<Id>,
    /// The game-shaped folder the look was loaded from; also a valid "extracted game".
    game: PathBuf,
}

impl Harness {
    fn new(name: &str) -> Harness {
        let game = crate::assets::tests::build_test_game(&format!("click-{name}"));
        let look = load(&GameDir::locate(&game).unwrap(), &ThemeOverrides::default());
        Harness::with_look(game, look, true)
    }

    /// With the look read from `look` (the test folder's, or the game's own), the settings and
    /// the game paths in the test folder `game`, which is removed afterwards.
    fn with_look(game: PathBuf, look: crate::assets::ThemeAssets, test_tracks: bool) -> Harness {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let mut theme = Theme::from_assets(&ctx, look).expect("the test folder has a usable look");
        // The test folder has no music tables; name its two streams as the game would.
        if test_tracks {
            theme.tracks = vec![
                Track {
                    name: "Title Screen".into(),
                    stream: TITLE_STREAM.into(),
                    world: None,
                },
                Track {
                    name: "World 1".into(),
                    stream: WORLD_STREAM.into(),
                    world: Some(1),
                },
            ];
        }
        let mut harness = Harness {
            ctx,
            state: State::new(game.join("launcher").join("settings.toml")),
            theme,
            audio: Audio::new("", true),
            pads: Pads::new(),
            time: 1.0,
            motion: Motion::default(),
            last_hovered: None,
            game,
        };
        // Start from known settings whatever monitors this machine has, in English whatever
        // language it is set to (Automatic would follow it).
        let mut known = Settings::default();
        known.play.language = sb4_settings::Language::English;
        harness.state.settings = known.clone();
        harness.state.saved = known;
        harness.frame(vec![]);
        harness.frame(vec![]);
        harness
    }

    /// Runs one frame of the interface with the given input events and returns how many shapes
    /// it drew.
    fn frame_at(&mut self, screen: Rect, events: Vec<Event>) -> usize {
        self.run_at(screen, events).shapes.len()
    }

    /// Runs one frame with no input and says everything it drew, where and how.
    fn drawn(&mut self) -> String {
        format!("{:?}", self.run_at(SCREEN, vec![]).shapes)
    }

    /// Runs one frame of the interface with the given input events.
    fn run_at(&mut self, screen: Rect, events: Vec<Event>) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        self.state.update_capture(self.time, &[], &mut self.pads);
        // (As the window does each frame.)
        self.state.tick_hd(self.time);
        self.state.poll_mods();
        self.state.tick_app(self.time);
        self.state.poll_extraction(self.time);
        move_on(&mut self.motion, &mut self.state, self.time, self.theme.world_count(), false);
        let Harness {
            ctx,
            state,
            theme,
            audio,
            pads,
            time,
            last_hovered,
            ..
        } = self;
        let mut hovered = None;
        let output = ctx.run(input, |ctx| {
            let cx = Cx {
                look: sb4_look::ui::Cx {
                    theme,
                    sounds: audio,
                    s: interface_scale(screen),
                    time: *time,
                    nav: if state.typing_text() { NavInput::default() } else { NavInput::read(ctx, &[]) },
                    last_hovered: *last_hovered,
                    hovered: Cell::new(None),
                },
                audio,
                pads,
                held: &[],
            };
            draw_frame(ctx, state, &cx);
            hovered = cx.hovered.get();
        });
        self.last_hovered = hovered;
        output
    }

    fn frame(&mut self, events: Vec<Event>) -> usize {
        self.frame_at(SCREEN, events)
    }

    fn rect(&self, id: Id) -> Rect {
        self.ctx
            .read_response(id)
            .unwrap_or_else(|| panic!("the control {id:?} was not drawn this frame"))
            .rect
    }

    fn press(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    fn click_at(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![Self::press(pos, true)]);
        self.frame(vec![Self::press(pos, false)]);
        // More frames so anything the click queued (a list pick, a screen change) lands.
        self.frame(vec![]);
        self.frame(vec![]);
    }

    fn click(&mut self, id: Id) {
        let pos = self.rect(id).center();
        self.click_at(pos);
    }

    /// Moves the pointer onto `id`.
    fn hover(&mut self, id: Id) {
        let pos = self.rect(id).center();
        self.frame(vec![Event::PointerMoved(pos - vec2(3.0, 0.0))]);
        self.frame(vec![Event::PointerMoved(pos)]);
    }

    /// Takes the pointer off the window, so it hovers nothing while keys are pressed.
    fn pointer_away(&mut self) {
        self.frame(vec![Event::PointerGone]);
    }

    fn key(&mut self, key: Key) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
        self.frame(vec![]);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![Self::press(from, true)]);
        for step in 1..=4 {
            let pos = from + (to - from) * (step as f32 / 4.0);
            self.frame(vec![Event::PointerMoved(pos)]);
        }
        self.frame(vec![Self::press(to, false)]);
        self.frame(vec![]);
    }

    fn open_settings(&mut self, tab: Tab) {
        if self.state.screen != Screen::Settings {
            self.click(Id::new("home_menu").with(3usize));
        }
        let index = crate::state::settings_tabs().iter().position(|t| *t == tab).unwrap();
        self.click(Id::new("settings_menu").with(index));
        assert_eq!((self.state.screen, self.state.tab), (Screen::Settings, tab));
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.game);
    }
}

#[test]
fn home_menu_opens_the_right_screens() {
    let mut h = Harness::new("home");
    assert_eq!(h.state.screen, Screen::Home);
    let home = |i: usize| Id::new("home_menu").with(i);
    h.click(home(1));
    assert_eq!(h.state.screen, Screen::Files);
    h.click(Id::new("files_menu").with(9usize));
    assert_eq!(h.state.screen, Screen::Home);
    // Mods is under Game Files.
    h.click(home(2));
    assert_eq!(h.state.screen, Screen::Mods);
    h.click(Id::new("mods_menu").with(4usize));
    assert_eq!(h.state.screen, Screen::Home);
    h.click(home(3));
    assert_eq!((h.state.screen, h.state.tab), (Screen::Settings, Tab::Display));
    // Back comes after the pages.
    h.click(Id::new("settings_menu").with(crate::state::settings_tabs().len()));
    assert_eq!(h.state.screen, Screen::Home);
    h.click(home(4));
    assert_eq!(h.state.screen, Screen::Music);
    h.click(Id::new("music_menu").with(2usize));
    assert_eq!(h.state.screen, Screen::Home);
    h.click(home(2));
    assert_eq!(h.state.screen, Screen::Mods);
    h.click(Id::new("mods_menu").with(4usize));
    assert_eq!(h.state.screen, Screen::Home);
    h.click(home(5));
    assert_eq!(h.state.screen, Screen::Updates);
    // Back is the last line of the Updates menu: Check, Update Now, the three settings, the two
    // things an update builds, Back.
    h.click(Id::new("updates_menu").with(7usize));
    assert_eq!(h.state.screen, Screen::Home);
    assert!(!h.state.want_play);
    h.click(home(0));
    assert!(h.state.want_play);
    h.click(home(6));
    assert!(h.state.want_quit);
}

/// While the game runs nothing on the window moves, frame after frame as the window draws them
/// (`move_on` in app.rs): the sky, the logo, a glow's pulse, and no fade into the running screen.
/// When it ends, the screen moves again.
#[test]
fn nothing_moves_on_the_window_while_the_game_runs() {
    let mut h = Harness::new("still");
    // The home screen moves: the sky drifts, the logo bobs, the menu bar's glow pulses.
    let before = h.drawn();
    assert_ne!(h.drawn(), before, "the home screen moves");
    // The game starts, as Play starts it: the running screen comes up, at once.
    h.state.game_running = true;
    h.state.screen_changed = h.time;
    let first = h.drawn();
    // A second and a half later it is drawn just as it was.
    for _ in 0..90 {
        h.frame(vec![]);
    }
    assert!(h.drawn() == first, "something moved while the game ran");
    // The game ends: the screen moves again.
    h.state.game_running = false;
    h.frame(vec![]);
    let after = h.drawn();
    assert_ne!(h.drawn(), after, "the screen moves again after the game");
}

#[test]
fn the_keys_move_through_menus_and_pages() {
    let mut h = Harness::new("keys");
    h.pointer_away();
    // Home: Down three times is Settings (past Game Files and Mods); Enter opens it.
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    assert_eq!(h.state.cursors[0], 3);
    h.key(Key::Enter);
    assert_eq!(h.state.screen, Screen::Settings);

    // Down moves to Graphics, and the page follows the cursor; Enter goes into the page.
    h.key(Key::ArrowDown);
    assert_eq!(h.state.tab, Tab::Graphics);
    h.key(Key::Enter);
    assert_eq!((h.state.focus, h.state.row), (Focus::Panel, 0));
    // The first row is the preset: Left picks the one before.
    let presets = sb4_settings::Preset::ALL;
    let before = presets.iter().position(|p| Some(*p) == sb4_settings::Preset::of(&h.state.settings.graphics)).unwrap();
    h.key(Key::ArrowLeft);
    assert_eq!(sb4_settings::Preset::of(&h.state.settings.graphics), Some(presets[before - 1]));
    let _ = FramerateCap::ALL;
    h.key(Key::Escape);
    // Up is Display, which has the frame rate rows; its VSync row is found by going down.
    h.key(Key::ArrowUp);
    assert_eq!(h.state.tab, Tab::Display);
    h.key(Key::Enter);
    for _ in 0..40 {
        if crate::ui::widgets::focused_label() == "VSync" {
            break;
        }
        h.key(Key::ArrowDown);
    }
    assert_eq!(crate::ui::widgets::focused_label(), "VSync", "a row down the page is VSync");
    h.key(Key::ArrowLeft);
    assert!(!h.state.settings.graphics.vsync.on());
    h.key(Key::Enter);
    assert!(h.state.settings.graphics.vsync.on());

    // Escape leaves the page for the menu, then the screen for Home.
    h.key(Key::Escape);
    assert_eq!((h.state.screen, h.state.focus), (Screen::Settings, Focus::Menu));
    h.key(Key::Escape);
    assert_eq!(h.state.screen, Screen::Home);
    // On Home, Escape goes to Quit, and Escape on Quit quits.
    h.key(Key::Escape);
    assert_eq!(h.state.cursors[0], 6);
    assert!(!h.state.want_quit);
    h.key(Key::Escape);
    assert!(h.state.want_quit);
}

/// A harness on the Updates screen, in a made-up state that never talks to GitHub.
fn updates_harness(name: &str, state: &str) -> Harness {
    let mut h = Harness::new(name);
    assert!(crate::updates::pretend(&mut h.state.updates, state));
    h.click(Id::new("home_menu").with(5usize));
    assert_eq!(h.state.screen, Screen::Updates);
    h
}

#[test]
fn the_updates_menu_asks_for_a_check_and_for_the_install_only_when_there_is_one() {
    let line = |i: usize| Id::new("updates_menu").with(i);
    let mut h = updates_harness("updates-ask", "uptodate");
    // Nothing new: Update Now cannot be pressed, and a check can.
    h.click(line(1));
    assert!(!h.state.updates.want_install);
    h.click(line(0));
    assert!(h.state.updates.want_check);
    h.state.updates.want_check = false;

    // A new release: Update Now asks for the install.
    assert!(crate::updates::pretend(&mut h.state.updates, "available"));
    h.frame(vec![]);
    h.click(line(1));
    assert!(h.state.updates.want_install);
    h.state.updates.want_install = false;
    assert!(h.state.updates.available());

    // While it checks or installs, neither can be asked for again.
    assert!(crate::updates::pretend(&mut h.state.updates, "updating"));
    h.frame(vec![]);
    h.click(line(0));
    h.click(line(1));
    assert!(!h.state.updates.want_check && !h.state.updates.want_install);

    // Once installed, the line is the restart.
    assert!(crate::updates::pretend(&mut h.state.updates, "done"));
    h.frame(vec![]);
    h.click(line(1));
    assert!(h.state.updates.want_restart);
}

#[test]
fn the_updates_settings_are_changed_from_the_menu_and_saved_with_the_rest() {
    let line = |i: usize| Id::new("updates_menu").with(i);
    let mut h = updates_harness("updates-settings", "available");
    assert!(h.state.settings.updates.check_at_start && h.state.settings.updates.install_by_itself);
    h.click(line(2));
    assert!(!h.state.settings.updates.check_at_start);
    h.click(line(3));
    assert!(!h.state.settings.updates.install_by_itself);
    assert!(h.state.dirty(), "saved by itself like every other setting");
    // Follow goes round the two choices, and what was found for the other kind is forgotten.
    assert_eq!(h.state.settings.updates.follow, sb4_settings::UpdateFollow::Releases);
    h.click(line(4));
    assert_eq!(h.state.settings.updates.follow, sb4_settings::UpdateFollow::Nightly);
    assert!(matches!(h.state.updates.status, crate::updates::Status::Idle));
    h.click(line(4));
    assert_eq!(h.state.settings.updates.follow, sb4_settings::UpdateFollow::Releases);
    h.state.save().unwrap();
    let on_disk = Settings::load_from(&h.state.settings_path).unwrap();
    assert!(!on_disk.updates.check_at_start && !on_disk.updates.install_by_itself);
}

#[test]
fn what_an_update_builds_is_chosen_from_the_menu_and_kept_in_the_checkout() {
    use sb4_hd::choices::{Choices, Part};
    let line = |i: usize| Id::new("updates_menu").with(i);
    let mut h = updates_harness("updates-choices", "uptodate");
    // A checkout of its own, so that nothing is written into the real one.
    let checkout = h.game.join("checkout");
    std::fs::create_dir_all(&checkout).unwrap();
    h.state.updates.checkout = Ok(checkout.clone());
    h.state.updates.choices = Choices::default();
    h.frame(vec![]);
    // Nothing made: the HD texture pack is off, as an update has always left it. Turning it on is
    // kept in the checkout, where the build command reads it.
    assert!(!h.state.updates.wanted().hd);
    h.click(line(5));
    assert!(h.state.updates.wanted().hd);
    assert_eq!(Choices::read(&checkout).hd, Some(true));
    h.click(line(5));
    assert!(!h.state.updates.wanted().hd);
    assert_eq!(Choices::read(&checkout).hd, Some(false));
    // DLSS the same way, and the other parts are not touched. (Not chosen yet, it is what the
    // graphics card makes it, which a thread of its own finds out meanwhile: the first press
    // makes a choice of it, whichever way, and the second is told from that.)
    h.click(line(6));
    let chosen = Choices::read(&checkout).dlss.expect("a choice was made of it");
    assert_eq!(h.state.updates.wanted().dlss, chosen);
    h.click(line(6));
    assert_eq!(h.state.updates.wanted().dlss, !chosen);
    let kept = Choices::read(&checkout);
    assert_eq!((kept.dlss, kept.hd, kept.fsr, kept.xess), (Some(!chosen), Some(false), None, None));
    assert!(h.state.updates.choices_error.is_none());
    // The window draws what it says (and NVIDIA's words are there where DLSS is chosen).
    assert!(h.frame(vec![]) > 0);
    // While an update runs, they are not changed.
    assert!(crate::updates::pretend(&mut h.state.updates, "updating"));
    h.state.updates.checkout = Ok(checkout.clone());
    h.frame(vec![]);
    h.click(line(5));
    assert_eq!(Choices::read(&checkout).hd, Some(false));
    // Asked for again, a change somewhere else (the build command's own question at a terminal)
    // is taken in.
    Choices { hd: Some(true), ..Choices::read(&checkout) }.write(&checkout).unwrap();
    h.state.updates.reread_choices();
    assert!(h.state.updates.wanted().get(Part::Hd));
}

/// A program that says what the pack builder says and takes `seconds` about it, as a script of
/// this system (a test's builder).
fn fake_builder(dir: &std::path::Path, seconds: u32, exit: i32) -> crate::updates::update::BuildCommand {
    let lines = [
        "[hd-pack] 40 textures to upscale (4.0 M texels), 0 already done",
        "[hd-pack] 10/40 textures, 1.0/4.0 M texels, 12 s so far, about 36 s left",
        "[hd-pack] 40/40 textures, 4.0/4.0 M texels, 14 s so far, about 0 s left",
    ];
    let (program, args, script) = if cfg!(windows) {
        let mut text = String::from("@echo off\r\n");
        text.push_str(&format!("echo {} 1>&2\r\n", lines[0]));
        text.push_str(&format!("echo {} 1>&2\r\n", lines[1]));
        text.push_str(&format!("ping -n {} 127.0.0.1 >nul\r\n", seconds + 1));
        text.push_str(&format!("echo {} 1>&2\r\nexit /b {exit}\r\n", lines[2]));
        ("cmd", vec!["/C".to_string()], ("fake-builder.cmd", text))
    } else {
        let text = format!("echo '{}' >&2\necho '{}' >&2\nsleep {seconds}\necho '{}' >&2\nexit {exit}\n", lines[0], lines[1], lines[2]);
        ("sh", Vec::new(), ("fake-builder.sh", text))
    };
    let path = dir.join(script.0);
    std::fs::write(&path, script.1).unwrap();
    let mut args: Vec<std::ffi::OsString> = args.into_iter().map(Into::into).collect();
    args.push(path.into_os_string());
    crate::updates::update::BuildCommand { program: program.into(), args, dir: dir.to_path_buf(), env: Vec::new(), step: None }
}

/// A harness whose HD pack is looked after in a folder of its own, with a builder that is a script.
fn hd_harness(name: &str) -> Harness {
    let mut h = Harness::new(name);
    let root = h.game.join("faceship");
    std::fs::create_dir_all(root.join("hd")).unwrap();
    h.state.hd = crate::hdpack::Manager::new(Some(crate::hdpack::Root { dir: root, can_build: true }));
    h.state.settings.game.extracted_dir = Some(h.game.clone());
    h
}

impl Harness {
    /// Runs the pack's own tick until `done` is so, for at most `seconds`.
    fn hd_until(&mut self, seconds: u64, mut done: impl FnMut(&State) -> bool) {
        let start = std::time::Instant::now();
        while !done(&self.state) {
            assert!(start.elapsed().as_secs() < seconds, "the pack's state never came to be");
            self.frame(vec![]);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // The rows take their places over a few frames (a note's lines follow the width the
        // labels left, as measured the frame before).
        for _ in 0..4 {
            self.frame(vec![]);
        }
    }

    /// Answers the pack's question with its first button (`yes`) or its second.
    fn hd_answer(&mut self, yes: bool) {
        self.frame(vec![]);
        self.click(Id::new(("hd_ask_button".to_string(), usize::from(!yes))));
    }
}

fn make_pack(root: &std::path::Path, textures: usize, recipe: u32) {
    let pack = sb4_hd::pack_dir_in_checkout(root);
    std::fs::create_dir_all(&pack).unwrap();
    for i in 0..textures {
        std::fs::write(pack.join(sb4_hd::file_name(i as u64)), vec![0u8; 2000]).unwrap();
    }
    std::fs::write(pack.join(sb4_hd::BUILD_NOTE), format!("version = {}\nrecipe = {recipe}\n", sb4_hd::PACK_VERSION)).unwrap();
    std::fs::write(pack.join(sb4_hd::MANIFEST), sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: "m".into(), textures, versions: Vec::new() }.to_text()).unwrap();
}

#[test]
fn the_graphics_page_asks_before_a_long_build_and_shows_how_it_goes() {
    let mut h = hd_harness("hd-build");
    let root = h.state.hd.root.clone().unwrap().dir;
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some());
    let (main, remove) = (Id::new(("hd_pack_button", 0usize)), Id::new(("hd_pack_button", 1usize)));
    h.frame(vec![]);
    // Nothing there: Install, and nothing to remove.
    let row = h.state.hd_row().unwrap();
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Install"));
    assert!(row.remove.is_none());
    assert!(row.notes.iter().any(|(_, text)| text.starts_with("HD texture pack not installed")));
    assert!(row.notes.iter().any(|(_, text)| text.contains("downloads 4 models")), "{:?}", row.notes);
    h.click(main);
    // It asks first, telling what it takes, and nothing is started by asking.
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::Build(crate::hdpack::BuildKind::Install)));
    assert!(h.state.hd.job.is_none());
    h.hd_answer(false);
    assert!(h.state.hd.ask.is_none() && h.state.hd.job.is_none());
    // Asked again and agreed to: the build runs, and says how far it is.
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 3, 0)]);
    h.click(main);
    h.hd_answer(true);
    assert!(h.state.hd.job.is_some(), "{:?}", h.state.hd.outcome);
    h.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.as_ref().is_some_and(|m| m.done == 10)));
    let row = h.state.hd_row().unwrap();
    let (fraction, words) = row.bar.clone().unwrap();
    assert!((fraction - 0.25).abs() < 1e-3 && words.starts_with("10 of 40 textures, about 36 s left"), "{fraction} {words}");
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Stop"));
    assert!(row.remove.is_none(), "nothing to remove while it is made, and nothing made yet");
    // The page draws it, and a click on Install again does nothing: the button is Stop now.
    assert!(h.frame(vec![]) > 0);
    // The build ends by itself: what it made is looked at.
    make_pack(&root, 40, sb4_hd::manage::PACK_RECIPE);
    h.hd_until(90, |s| s.hd.job.is_none());
    assert!(matches!(h.state.hd.outcome, Some(crate::hdpack::Outcome::Made { textures: Some(40), .. })), "{:?}", h.state.hd.outcome);
    // What was made is what updates keep up to date from now on, and the launcher uses it.
    assert_eq!(sb4_hd::choices::Choices::read(&root).hd, Some(true));
    assert!(h.state.hd.take_changed() || h.state.hd_pack.is_some() || h.state.hd.there.finished.is_some());
    h.hd_until(30, |s| s.hd.there.finished.as_ref().is_some_and(|f| f.textures == 40));
    let row = h.state.hd_row().unwrap();
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Rebuild"));
    assert_eq!(row.remove.as_ref().map(|(label, _)| label.as_str()), Some("Uninstall"));
    assert!(row.notes.iter().any(|(_, text)| text.starts_with("HD texture pack installed: 40 textures")), "{:?}", row.notes);
    assert!(h.frame(vec![]) > 0);
    h.click(remove);
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::Uninstall));
    h.hd_answer(false);
    assert!(sb4_hd::is_complete(&sb4_hd::pack_dir_in_checkout(&root)), "Keep It keeps it");
}

#[test]
fn a_build_can_be_stopped_and_goes_on_with_later() {
    let mut h = hd_harness("hd-stop");
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 60, 0)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some());
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_answer(true);
    h.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.is_some()));
    let stopped_at = std::time::Instant::now();
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_until(60, |s| s.hd.job.is_none());
    assert!(stopped_at.elapsed().as_secs() < 15, "stopping ends the program at once, not when it is done");
    assert_eq!(h.state.hd.outcome, Some(crate::hdpack::Outcome::Stopped));
    // What it had made stays, and the button goes on from there. (The look the end of the build
    // asked for is let finish first, or it could read the folder between the two files below.)
    h.hd_until(30, |s| s.hd.looking_done());
    let root = h.state.hd.root.clone().unwrap().dir;
    let pack = sb4_hd::pack_dir_in_checkout(&root);
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::write(pack.join(sb4_hd::file_name(1)), vec![0u8; 100]).unwrap();
    sb4_hd::manage::write_progress(&pack, sb4_hd::manage::Progress { done: 10, of: 40 });
    h.state.hd.look_again();
    h.hd_until(30, |s| s.hd.there.partial.is_some());
    let row = h.state.hd_row().unwrap();
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Continue"));
    assert!(row.notes.iter().any(|(_, text)| text.starts_with("Not finished: 10 of 40 textures made")), "{:?}", row.notes);
    assert!(row.notes.iter().any(|(_, text)| text.contains("goes on where it stopped")));
}

/// An update swaps the folders the pack builder is working in and builds the builder itself, and
/// the launcher starting again at its end would end the build without a word: so an update waits
/// for a build that is under way, and says so when it was asked for.
#[test]
fn an_update_waits_for_a_pack_build_under_way() {
    let mut h = hd_harness("hd-update");
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 60, 0)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some());
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_answer(true);
    h.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.is_some()));
    h.state.toast = None;
    h.state.updates.want_install = true;
    h.state.tick_updates(h.time, false, false);
    assert!(!h.state.updates.want_install && !h.state.updates.updating(), "the update did not start");
    assert!(h.state.toast.is_some(), "and the player is told");
    // Stopped: ended with the build, nothing left running.
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_until(60, |s| s.hd.job.is_none());
}

#[test]
fn a_build_that_fails_says_why_in_plain_words() {
    let mut h = hd_harness("hd-fail");
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 1, 1)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some());
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_answer(true);
    h.hd_until(90, |s| s.hd.job.is_none());
    let Some(crate::hdpack::Outcome::Failed(why)) = h.state.hd.outcome.clone() else { panic!("{:?}", h.state.hd.outcome) };
    assert!(why.starts_with("The pack builder stopped:") && why.ends_with("See the log."), "{why}");
    // No game files chosen: told before anything starts.
    h.state.settings.game.extracted_dir = None;
    h.state.hd.outcome = None;
    h.state.hd_pressed(sb4_look::settings::PackPress::Main);
    h.hd_until(15, |s| s.hd.ask.is_some());
    h.hd_answer(true);
    assert!(h.state.hd.job.is_none());
    let Some(crate::hdpack::Outcome::Failed(why)) = h.state.hd.outcome.clone() else { panic!("{:?}", h.state.hd.outcome) };
    assert!(why.contains("choose your extracted game folder"), "{why}");
}

#[test]
fn a_running_game_makes_the_build_wait_until_it_ends() {
    let mut h = hd_harness("hd-wait");
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 1, 0)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some());
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.state.game_running = true;
    h.hd_answer(true);
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::WaitForGame(crate::hdpack::BuildKind::Install)));
    h.hd_answer(true);
    assert_eq!(h.state.hd.waiting, Some(crate::hdpack::BuildKind::Install));
    h.state.tick_hd(h.time);
    assert!(h.state.hd.job.is_none(), "it waits while the game runs");
    assert!(h.state.hd_row().unwrap().notes.iter().any(|(_, text)| text.starts_with("Waiting for the game to end")));
    h.state.game_running = false;
    h.hd_until(30, |s| s.hd.job.is_some() || s.hd.outcome.is_some());
    assert!(h.state.hd.waiting.is_none());
}

#[test]
fn a_game_that_starts_pauses_the_build_and_the_build_goes_on_when_it_ends() {
    let mut h = hd_harness("hd-pause");
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 60, 0)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some());
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_answer(true);
    h.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.is_some()));
    // The game starts while the builder works the card: the build is stopped, not left to slow the game.
    h.state.game_running = true;
    h.hd_until(60, |s| s.hd.job.is_none() && s.hd.waiting.is_some());
    assert!(h.state.hd.outcome.is_none(), "it is not said to have been stopped by the player: {:?}", h.state.hd.outcome);
    let row = h.state.hd_row().unwrap();
    assert!(row.notes.iter().any(|(_, text)| text.starts_with("The build is paused while the game runs")), "{:?}", row.notes);
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Build Now"), "the player may still go on at once");
    // It stays paused as long as the game runs.
    for _ in 0..30 {
        h.frame(vec![]);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(h.state.hd.job.is_none() && h.state.hd.waiting.is_some());
    // And goes on by itself when the game ends.
    h.state.game_running = false;
    h.hd_until(60, |s| s.hd.job.is_some());
    assert!(h.state.hd.waiting.is_none() && !h.state.hd.was_paused);
}

#[test]
fn a_build_the_player_has_go_on_beside_the_game_is_not_paused_again() {
    let mut h = hd_harness("hd-build-now");
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 60, 0)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some());
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_answer(true);
    h.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.is_some()));
    // The game starts and the build is paused for it; the player has it go on (Build Now).
    h.state.game_running = true;
    h.hd_until(60, |s| s.hd.job.is_none() && s.hd.waiting.is_some());
    h.state.hd_build_now();
    h.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.is_some()));
    // It goes on beside the game, and is not stopped for it again.
    for _ in 0..30 {
        h.frame(vec![]);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(h.state.hd.job.as_ref().is_some_and(|j| !j.stopping) && h.state.hd.waiting.is_none() && !h.state.hd.paused_for_game);
    // The game it went on beside ends: a game started after that pauses it as any does.
    h.state.game_running = false;
    for _ in 0..5 {
        h.frame(vec![]);
    }
    assert!(!h.state.hd.despite_game && h.state.hd.job.is_some());
    h.state.game_running = true;
    h.hd_until(60, |s| s.hd.job.is_none() && s.hd.waiting.is_some());
}

/// A whole pack made again, paused for a game when the new one was in its place already (only its
/// maps were being made): what is left is done to it where it is, and it is not made a third time.
#[test]
fn a_pack_made_again_that_is_in_its_place_is_not_made_again_after_the_game() {
    let mut h = hd_harness("hd-again");
    let root = h.state.hd.root.clone().unwrap().dir;
    make_pack(&root, 30, sb4_hd::manage::PACK_RECIPE);
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 60, 0)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some() && s.hd.there.finished.is_some());
    assert_eq!(h.state.hd_row().unwrap().main.as_ref().map(|(label, _)| label.as_str()), Some("Rebuild"));
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_answer(true);
    h.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.is_some()));
    h.state.game_running = true;
    h.hd_until(60, |s| s.hd.job.is_none() && s.hd.waiting.is_some());
    assert_eq!(h.state.hd.waiting, Some(crate::hdpack::BuildKind::Add));
}

#[test]
fn a_build_the_player_stopped_stays_stopped_when_a_game_starts() {
    let mut h = hd_harness("hd-nopause");
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 60, 0)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.takes.is_some());
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_answer(true);
    h.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.is_some()));
    // Stopped by the player, then a game starts: nothing waits to go on.
    h.click(Id::new(("hd_pack_button", 0usize)));
    h.hd_until(60, |s| s.hd.job.is_none());
    h.state.game_running = true;
    for _ in 0..20 {
        h.frame(vec![]);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(h.state.hd.outcome, Some(crate::hdpack::Outcome::Stopped));
    assert!(h.state.hd.waiting.is_none() && h.state.hd.job.is_none());
}

/// Makes the harness's game files the European version's, as far as the launcher looks at them.
fn made_european(h: &Harness) {
    let boot = h.game.join("sys").join("boot.bin");
    let mut bytes = std::fs::read(&boot).expect("the test game has a boot.bin");
    bytes[..6].copy_from_slice(b"SB4P01");
    std::fs::write(&boot, bytes).unwrap();
}

#[test]
fn a_pack_made_for_another_version_says_what_it_lacks_and_adds_it_without_making_the_whole_pack_again() {
    let mut h = hd_harness("hd-add");
    made_european(&h);
    let root = h.state.hd.root.clone().unwrap().dir;
    make_pack(&root, 30, sb4_hd::manage::PACK_RECIPE);
    // What the builder says of the European files and this pack: 165 textures it has no copy for.
    h.state.hd.lack_override = Some(Some(sb4_hd::manage::Lack { game_id: "SB4P01".into(), textures: Some(165), texels: Some(4_631_040) }));
    h.state.hd.commands_override = Some(vec![fake_builder(&h.game, 2, 0)]);
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.lack.is_some());
    let row = h.state.hd_row().unwrap();
    // In a few words, with how many, and a button that makes them.
    assert!(row.notes.iter().any(|(_, text)| text == "The pack lacks 165 textures of the version for Europe: Add Textures makes them."), "{:?}", row.notes);
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Add Textures"));
    // A few minutes, not fifty, and little room.
    let takes = row.notes.iter().map(|(_, text)| text.as_str()).find(|text| text.starts_with("Adding them takes about")).unwrap_or_else(|| panic!("{:?}", row.notes));
    assert!(takes.starts_with("Adding them takes about 5 min"), "{takes}");
    assert!(!row.notes.iter().any(|(_, text)| text.starts_with("Making it takes")), "{:?}", row.notes);
    assert_eq!(h.state.hd.kind_for_test(), crate::hdpack::BuildKind::Add);
    h.click(Id::new(("hd_pack_button", 0usize)));
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::Build(crate::hdpack::BuildKind::Add)));
    h.hd_answer(true);
    let job = h.state.hd.job.as_ref().expect("the build runs");
    assert_eq!(job.kind, crate::hdpack::BuildKind::Add);
    // It goes on in the pack itself: no new pack beside the finished one.
    assert!(!h.state.hd.again_for_test(job.kind));
    // The textures are made; what the builder looks at then is a pack with nothing lacking.
    h.state.hd.lack_override = Some(None);
    h.hd_until(60, |s| s.hd.job.is_none());
    let Some(crate::hdpack::Outcome::Added { textures, game_id, .. }) = h.state.hd.outcome.clone() else { panic!("{:?}", h.state.hd.outcome) };
    assert_eq!((textures, game_id.as_str()), (Some(165), "SB4P01"));
    h.hd_until(30, |s| s.hd.lack.is_none() && s.hd.looking_done());
    let row = h.state.hd_row().unwrap();
    assert!(row.notes.iter().any(|(_, text)| text.starts_with("165 textures of the version for Europe were added to the HD texture pack")), "{:?}", row.notes);
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Rebuild"), "with nothing lacking, Rebuild makes the whole pack again as before");
    assert!(!row.notes.iter().any(|(_, text)| text.starts_with("The game is running")));
    // A game that is running when it is done is told to be started again.
    h.state.game_running = true;
    let row = h.state.hd_row().unwrap();
    assert!(row.notes.iter().any(|(_, text)| text == "The game is running: it shows these textures only when it is started again."), "{:?}", row.notes);
    h.state.game_running = false;
    // The words are said in the other languages too.
    let french = |text: &str| sb4_look::words::say_in(sb4_settings::Language::French, text);
    assert_eq!(french("Add Textures"), "Ajouter les textures");
    assert_eq!(french("The pack lacks 165 textures of the version for Europe: Add Textures makes them."), "Il manque 165 textures au pack pour la version pour Europe : Ajouter les textures les construit.");
}

#[test]
fn a_pack_made_before_the_versions_were_named_is_a_pack_of_the_first_and_lacks_the_others_by_its_manifest() {
    let mut h = hd_harness("hd-add-manifest");
    made_european(&h);
    let root = h.state.hd.root.clone().unwrap().dir;
    make_pack(&root, 30, sb4_hd::manage::PACK_RECIPE);
    // The builder is not built here, so the manifest answers: a pack that does not say is made for
    // the North American version, and lacks the European one's own textures (how many is not known).
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.lack.is_some());
    let row = h.state.hd_row().unwrap();
    assert!(row.notes.iter().any(|(_, text)| text == "The pack was not made for the version for Europe: Add Textures makes the textures it has of its own."), "{:?}", row.notes);
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Add Textures"));
    // With the North American files chosen again, nothing is lacking and nothing about it is said.
    let boot = h.game.join("sys").join("boot.bin");
    let mut bytes = std::fs::read(&boot).unwrap();
    bytes[..6].copy_from_slice(b"SB4E01");
    std::fs::write(&boot, bytes).unwrap();
    h.state.hd.look_again();
    h.hd_until(30, |s| s.hd.lack.is_none() && s.hd.looking_done());
    let row = h.state.hd_row().unwrap();
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Rebuild"));
    assert!(!row.notes.iter().any(|(_, text)| text.contains("lacks") || text.contains("was not made for")), "{:?}", row.notes);
    // A pack of an older recipe is made again whole whichever version: nothing is said of what it lacks.
    made_european(&h);
    make_pack(&root, 30, 7);
    h.state.hd.look_again();
    h.hd_until(30, |s| s.hd.there.finished.as_ref().is_some_and(|f| !f.up_to_date()) && s.hd.looking_done());
    assert!(h.state.hd.lack.is_none());
    assert_eq!(h.state.hd_row().unwrap().main.as_ref().map(|(label, _)| label.as_str()), Some("Rebuild"));
}

#[test]
fn a_swap_of_the_pack_cut_off_by_a_power_cut_is_finished_not_offered_as_a_whole_build() {
    let mut h = hd_harness("hd-swap");
    let root = h.state.hd.root.clone().unwrap().dir;
    // `hd/pack` was moved to `hd/pack.old`, and `hd/pack.next` was finished, before the power went.
    make_pack(&root, 7, sb4_hd::manage::PACK_RECIPE);
    let pack = sb4_hd::pack_dir_in_checkout(&root);
    let old = sb4_hd::sibling(&pack, "old");
    std::fs::rename(&pack, &old).unwrap();
    make_pack(&root, 9, sb4_hd::manage::PACK_RECIPE);
    let next = sb4_hd::sibling(&pack, "next");
    std::fs::rename(&pack, &next).unwrap();
    assert!(!pack.exists());
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.there.finished.is_some());
    // The new pack is in its place, the old one gone, and the row says what is there, not "not installed".
    assert!(sb4_hd::is_complete(&pack) && !old.exists() && !next.exists());
    let row = h.state.hd_row().unwrap();
    assert!(row.notes.iter().any(|(_, text)| text.starts_with("HD texture pack installed: 9 textures")), "{:?}", row.notes);
    assert!(!row.notes.iter().any(|(_, text)| text.starts_with("HD texture pack not installed")), "{:?}", row.notes);
    // Cut off before the new pack was whole: the old one comes back.
    std::fs::rename(&pack, &old).unwrap();
    std::fs::create_dir_all(&next).unwrap();
    std::fs::write(next.join("0000000000000001.dds"), b"half").unwrap();
    h.state.hd.look_again();
    h.hd_until(30, |s| s.hd.there.finished.as_ref().is_some_and(|f| f.textures == 9) && s.hd.looking_done());
    assert!(sb4_hd::is_complete(&pack) && !old.exists());
}

#[test]
fn the_pack_is_taken_away_with_its_models_only_when_asked_and_updates_do_not_bring_it_back() {
    let mut h = hd_harness("hd-uninstall");
    let root = h.state.hd.root.clone().unwrap().dir;
    make_pack(&root, 5, sb4_hd::manage::PACK_RECIPE);
    let models = sb4_hd::manage::models_dir_in_checkout(&root);
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(models.join(sb4_hd::manage::MODELS[2].0), vec![0u8; 50]).unwrap();
    let mut choices = sb4_hd::choices::Choices::default();
    choices.set(sb4_hd::choices::Part::Hd, true);
    choices.write(&root).unwrap();
    h.state.hd_pack = Some(sb4_hd::pack_dir_in_checkout(&root));
    h.open_settings(Tab::Graphics);
    h.hd_until(30, |s| s.hd.there.finished.is_some());
    h.click(Id::new(("hd_pack_button", 1usize)));
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::Uninstall));
    h.hd_answer(true);
    // The models are asked about apart.
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::Models));
    h.hd_answer(false);
    h.hd_until(60, |s| matches!(s.hd.outcome, Some(crate::hdpack::Outcome::Removed(_))));
    assert!(!sb4_hd::pack_dir_in_checkout(&root).exists());
    assert!(h.state.hd_pack.is_none(), "the launcher goes on with the game's own textures at once");
    assert!(models.join(sb4_hd::manage::MODELS[2].0).is_file(), "kept when asked to");
    assert_eq!(sb4_hd::choices::Choices::read(&root).hd, Some(false));
    assert!(!h.state.updates.wanted().hd || h.state.updates.checkout.is_err());
    let row = h.state.hd_row().unwrap();
    assert!(row.notes.iter().any(|(_, text)| text.starts_with("HD texture pack removed")), "{:?}", row.notes);
    assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some("Install"));
    assert!(row.remove.is_none() || row.remove.as_ref().is_some_and(|(label, _)| label == "Uninstall"));
    // Again, with the models too.
    make_pack(&root, 2, sb4_hd::manage::PACK_RECIPE);
    h.state.hd.look_again();
    h.hd_until(30, |s| s.hd.there.finished.is_some());
    h.state.hd.outcome = None;
    h.state.hd_pressed(sb4_look::settings::PackPress::Remove);
    h.hd_until(15, |s| s.hd.ask.is_some());
    h.hd_answer(true);
    h.hd_answer(true);
    h.hd_until(60, |s| matches!(s.hd.outcome, Some(crate::hdpack::Outcome::Removed(_))));
    assert!(!models.join(sb4_hd::manage::MODELS[2].0).exists());
}

/// With the real pack builder, on the graphics card: three textures made through the launcher's
/// own buttons (made, then made again beside the first, which stays in use), and the pack taken
/// away. Run by hand (`cargo test --release -p sb4-launcher real_builder -- --ignored`); it uses
/// `hd/` of this checkout, with the models in `hd/models` so that nothing is downloaded.
#[test]
#[ignore = "runs the real pack builder on the graphics card, in hd/ of this checkout"]
fn real_builder_makes_a_few_textures_and_the_pack_can_be_taken_away() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap();
    let game = extracted_game().expect("an extracted game beside the checkout").root().unwrap().to_path_buf();
    let mut h = Harness::new("hd-real");
    h.state.hd = crate::hdpack::Manager::new(Some(crate::hdpack::Root { dir: root.clone(), can_build: true }));
    h.state.hd.limit = Some("3".to_string());
    h.state.settings.game.extracted_dir = Some(game);
    h.open_settings(Tab::Graphics);
    h.hd_until(60, |s| s.hd.takes.is_some());
    assert!(h.state.hd.there.is_absent(), "start without a pack in hd/pack");
    let pack = sb4_hd::pack_dir_in_checkout(&root);
    for (round, label) in [(0, "Install"), (1, "Rebuild")] {
        let row = h.state.hd_row().unwrap();
        assert_eq!(row.main.as_ref().map(|(label, _)| label.as_str()), Some(label));
        h.click(Id::new(("hd_pack_button", 0usize)));
        h.hd_answer(true);
        assert!(h.state.hd.job.is_some(), "{:?}", h.state.hd.outcome);
        let mut shown = Vec::new();
        h.hd_until(3000, |s| {
            if let Some(job) = &s.hd.job {
                let words = job.making.as_ref().map(|m| format!("{}/{}", m.done, m.of)).unwrap_or_else(|| format!("{:?}", job.phase));
                if shown.last() != Some(&words) {
                    eprintln!("round {round}: {words}");
                    shown.push(words);
                }
            }
            s.hd.job.is_none()
        });
        assert!(matches!(h.state.hd.outcome, Some(crate::hdpack::Outcome::Made { textures: Some(3), .. })), "{:?}", h.state.hd.outcome);
        assert!(shown.iter().any(|w| w.contains('/')), "it said how far it was: {shown:?}");
        assert!(sb4_hd::is_complete(&pack) && sb4_hd::manage::inspect(&root).partial.is_none());
        assert!(!sb4_hd::sibling(&pack, "next").exists(), "the new one is in its place");
    }
    real_pack_is_taken_away(&mut h, &root);
}

/// The second half of the above, which can be run alone on the pack the first half made.
#[test]
#[ignore = "takes away the pack in hd/ of this checkout"]
fn real_pack_is_removed_through_the_buttons() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap();
    let mut h = Harness::new("hd-real-removal");
    h.state.hd = crate::hdpack::Manager::new(Some(crate::hdpack::Root { dir: root.clone(), can_build: true }));
    h.open_settings(Tab::Graphics);
    h.hd_until(60, |s| s.hd.takes.is_some());
    real_pack_is_taken_away(&mut h, &root);
}

fn real_pack_is_taken_away(h: &mut Harness, root: &std::path::Path) {
    let pack = sb4_hd::pack_dir_in_checkout(root);
    h.state.hd_pack = Some(pack.clone());
    h.hd_until(60, |s| s.hd.there.finished.is_some() && s.hd.looking_done());
    eprintln!("row after the builds: {:?}", h.state.hd_row());
    h.click(Id::new(("hd_pack_button", 1usize)));
    h.hd_answer(true);
    h.hd_answer(false);
    h.hd_until(60, |s| matches!(s.hd.outcome, Some(crate::hdpack::Outcome::Removed(_))));
    assert!(!pack.exists() && h.state.hd_pack.is_none());
    assert_eq!(sb4_hd::choices::Choices::read(root).hd, Some(false));
    assert!(sb4_hd::manage::models_dir_in_checkout(root).is_dir(), "the models stay when asked to");
}

#[test]
fn the_updates_menu_has_a_line_for_the_pack_that_opens_what_can_be_done() {
    let mut h = updates_harness("updates-pack", "uptodate");
    let root = h.game.join("faceship");
    std::fs::create_dir_all(root.join("hd")).unwrap();
    h.state.hd = crate::hdpack::Manager::new(Some(crate::hdpack::Root { dir: root.clone(), can_build: true }));
    h.state.settings.game.extracted_dir = Some(h.game.clone());
    h.hd_until(30, |s| s.hd.takes.is_some());
    h.frame(vec![]);
    let line = |i: usize| Id::new("updates_menu").with(i);
    let button = |i: usize| Id::new(("hd_manage_button".to_string(), i));
    // Check, Update Now, the three settings, HD Texture Pack, then the pack's own line, DLSS, Back.
    assert_eq!(h.state.hd_menu_value().as_deref(), Some("Not installed"));
    h.click(line(6));
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::Manage));
    // The first button makes it, after asking; the last closes.
    h.click(button(0));
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::Build(crate::hdpack::BuildKind::Install)));
    h.hd_answer(false);
    h.click(line(6));
    h.click(button(2));
    assert!(h.state.hd.ask.is_none());
    // Made: it says so, and the second button takes it away (after asking).
    make_pack(&root, 3, sb4_hd::manage::PACK_RECIPE);
    h.state.hd.look_again();
    h.hd_until(30, |s| s.hd.there.finished.is_some());
    assert_eq!(h.state.hd_menu_value().as_deref(), Some("Installed"));
    h.click(line(6));
    h.click(button(1));
    assert_eq!(h.state.hd.ask, Some(crate::hdpack::Ask::Uninstall));
    h.hd_answer(false);
    assert!(sb4_hd::is_complete(&sb4_hd::pack_dir_in_checkout(&root)));
    // A copy the setup program made is not a git checkout, and has the same line.
    h.state.updates.checkout = Err(crate::updates::git::UpdateError::NotCheckout);
    h.frame(vec![]);
    assert!(h.state.hd_menu_value().is_some());
    assert!(h.frame(vec![]) > 0);
    // The line is not there where this copy has no place for a pack.
    h.state.hd = crate::hdpack::Manager::default();
    assert_eq!(h.state.hd_menu_value(), None);
}

#[test]
fn the_updates_keys_move_through_the_menu_and_back_goes_home() {
    let mut h = updates_harness("updates-keys", "available");
    h.pointer_away();
    h.key(Key::ArrowDown);
    assert_eq!(h.state.cursors[Screen::Updates.index()], 1);
    h.key(Key::Enter);
    assert!(h.state.updates.want_install);
    h.state.updates.want_install = false;
    h.key(Key::Escape);
    assert_eq!(h.state.screen, Screen::Home);
}

#[test]
fn a_launcher_that_cannot_update_itself_only_says_so() {
    let line = |i: usize| Id::new("updates_menu").with(i);
    let mut h = updates_harness("updates-nocheckout", "notcheckout");
    h.click(line(0));
    h.click(line(1));
    assert!(!h.state.updates.want_check && !h.state.updates.want_install, "no update is offered");
    // Every state of the window draws.
    for name in ["uptodate", "norelease", "available", "changes", "checking", "updating", "done", "failed", "offline", "signin", "interrupted", "notcheckout", "copy"] {
        assert!(crate::updates::pretend(&mut h.state.updates, name));
        assert!(h.frame(vec![]) > 0, "{name}");
    }
}

#[test]
fn a_copy_the_setup_program_made_is_offered_its_update() {
    let line = |i: usize| Id::new("updates_menu").with(i);
    let mut h = updates_harness("updates-copy", "copy");
    assert!(h.state.updates.by_setup && h.state.updates.can_update() && h.state.updates.available());
    assert!(h.frame(vec![]) > 0);
    // Both lines can be pressed, as in a checkout.
    h.click(line(0));
    assert!(h.state.updates.want_check);
    h.state.updates.want_check = false;
    h.click(line(1));
    assert!(h.state.updates.want_install);
}

#[test]
fn a_broken_off_update_offers_to_go_on_or_go_back() {
    let line = |i: usize| Id::new("updates_menu").with(i);
    let mut h = updates_harness("updates-interrupted", "interrupted");
    h.click(line(2));
    assert!(h.state.updates.want_undo, "Go Back is the third line while an update is broken off");
    h.state.updates.want_undo = false;
    h.click(line(1));
    assert!(h.state.updates.want_install, "Continue Update");
}

#[test]
fn closing_during_an_update_asks_first_and_the_restart_can_be_stopped() {
    let mut h = updates_harness("updates-ask-quit", "updating");
    assert!(!h.state.may_quit());
    assert!(h.state.updates.ask_quit);
    h.frame(vec![]);
    h.frame(vec![]);
    // The menu does not hear presses behind the question.
    h.click(Id::new("updates_menu").with(7usize));
    assert_eq!(h.state.screen, Screen::Updates);
    h.click(Id::new("update_quit_keep"));
    assert!(!h.state.updates.ask_quit && !h.state.want_quit);
    // Asked again, and meant.
    assert!(!h.state.may_quit());
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(Id::new("update_quit_leave"));
    assert!(h.state.want_quit && h.state.updates.quit_confirmed && !h.state.updates.ask_quit);
    h.state.want_quit = false;

    // The restart that is about to happen has a way to stop it.
    assert!(crate::updates::pretend(&mut h.state.updates, "done"));
    h.state.updates.restart_at = Some(h.time + 5.0);
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(Id::new("update_restart_stop"));
    assert!(h.state.updates.restart_stopped && h.state.updates.restart_at.is_none());
}

/// The start of an RVZ image of the game, as much as the launcher reads to check one: enough
/// to be offered for extraction, not to extract.
fn fake_rvz(dir: &std::path::Path) -> PathBuf {
    let image = dir.join("SB4E01 (USA) (En,Fr,Es).rvz");
    let mut header = vec![0u8; 0x58 + 0x60];
    header[..4].copy_from_slice(b"RVZ\x01");
    header[0x58..0x5E].copy_from_slice(b"SB4E01");
    header[0x58 + 0x18..0x58 + 0x1C].copy_from_slice(&0x5D1C_9EA3u32.to_be_bytes());
    std::fs::write(&image, header).unwrap();
    image
}

#[test]
fn an_extraction_asks_before_closing_and_never_replaces_a_folder_that_plays_or_was_chosen() {
    use crate::extract::Job;
    let mut h = Harness::new("extract-quit");
    let image = fake_rvz(&h.game);
    // A game folder that plays is never extracted over: Extract Disc is for a player without one.
    h.state.settings.game.extracted_dir = Some(h.game.clone());
    h.state.settings.game.disc_image = Some(image.clone());
    h.state.refresh_checks();
    assert!(h.state.checks.ready() && h.state.checks.can_extract(), "{:?}", h.state.checks);
    h.state.start_extraction(h.time);
    assert!(h.state.extraction.is_none());

    // Closing while one runs asks first; staying keeps it going, closing stops it.
    h.state.screen = Screen::Files;
    h.state.extraction = Some(Job::pretend(image.clone(), h.game.join("game-files"), 10, 3940));
    assert!(!h.state.may_quit());
    assert!(h.state.updates.ask_quit);
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(Id::new("update_quit_keep"));
    assert!(!h.state.updates.ask_quit && !h.state.want_quit && h.state.extraction.is_some());
    assert!(!h.state.may_quit());
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(Id::new("update_quit_leave"));
    assert!(h.state.want_quit && h.state.extraction.is_none(), "stopped before closing");
    h.state.want_quit = false;
    h.state.updates.quit_confirmed = false;
    // Asked, and the extraction ends before the answer: the question goes, and the launcher stays.
    h.state.extraction = Some(Job::pretend(image.clone(), h.game.join("game-files"), 10, 3940));
    h.state.want_quit = true;
    assert!(!h.state.may_quit());
    h.frame(vec![]);
    h.state.extraction = None;
    h.frame(vec![]);
    assert!(!h.state.updates.ask_quit && !h.state.want_quit);

    // Done: the extracted folder takes the place of the one set when it started, saved at once.
    let summary = sb4_disc::ExtractSummary { files: 3940, ..Default::default() };
    let made = h.game.join("game-files");
    let job = Job::pretend(image.clone(), made.clone(), 3939, 3940);
    let mut job = job;
    job.folder_before = h.state.settings.game.extracted_dir.clone();
    job.finish(Ok(summary.clone()));
    h.state.extraction = Some(job);
    h.state.poll_extraction(h.time);
    assert!(h.state.extraction.is_none());
    assert_eq!(h.state.settings.game.extracted_dir.as_ref(), Some(&made));
    assert_eq!(h.state.saved.game.extracted_dir.as_ref(), Some(&made), "saved to the settings file");
    // A folder chosen while it ran stays.
    let mut job = Job::pretend(image, h.game.join("game-files-2"), 3939, 3940);
    job.folder_before = Some(h.game.join("the folder when it started"));
    job.finish(Ok(summary));
    h.state.extraction = Some(job);
    h.state.poll_extraction(h.time);
    assert_eq!(h.state.settings.game.extracted_dir.as_ref(), Some(&made));
    assert!(h.state.toast.as_ref().is_some_and(|(text, _)| text.contains("stays the game folder")), "{:?}", h.state.toast);
}

#[test]
fn the_question_about_closing_can_be_answered_with_the_keys_alone() {
    let mut h = updates_harness("updates-quit-keys", "updating");
    h.pointer_away();
    assert!(!h.state.may_quit());
    h.frame(vec![]);
    // Enter keeps updating, the arrow to the right chooses Close Anyway.
    h.key(Key::Enter);
    assert!(!h.state.updates.ask_quit && !h.state.want_quit);
    assert!(!h.state.may_quit());
    h.frame(vec![]);
    h.key(Key::ArrowRight);
    assert!(h.state.updates.quit_leave);
    h.key(Key::ArrowLeft);
    assert!(!h.state.updates.quit_leave);
    h.key(Key::ArrowRight);
    h.key(Key::Enter);
    assert!(h.state.want_quit && h.state.updates.quit_confirmed && !h.state.updates.ask_quit);
}

#[test]
fn home_says_when_an_update_is_there() {
    let mut h = Harness::new("updates-home");
    assert!(crate::updates::pretend(&mut h.state.updates, "available"));
    assert_eq!(h.state.updates.home_line(h.time).unwrap().1, "Update v1.1.0 is available");
    assert!(h.frame(vec![]) > 0);
    assert!(crate::updates::pretend(&mut h.state.updates, "updating"));
    assert_eq!(h.state.updates.home_line(h.time).unwrap().1, "Installing an update: step 4 of 10");
    assert!(h.frame(vec![]) > 0);
    assert!(crate::updates::pretend(&mut h.state.updates, "uptodate"));
    assert!(h.state.updates.home_line(h.time).is_none(), "nothing to say when all is well");
}

#[test]
fn the_keys_open_and_pick_from_lists() {
    let mut h = Harness::new("keys-list");
    // A window, at the screen's own size: the window size list is the third row.
    let current = h.state.monitors[0].current.clone();
    h.state.settings.display.window_mode = WindowMode::Windowed;
    (h.state.settings.display.width, h.state.settings.display.height) = (current.width, current.height);
    h.pointer_away();
    // Settings: past Game Files and Mods.
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    h.key(Key::Enter);
    assert_eq!(h.state.tab, Tab::Display);
    h.key(Key::Enter);
    // Window mode, monitor, then resolution.
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    let resolutions: Vec<(u32, u32)> =
        h.state.monitors[0].resolutions().into_iter().filter(|&(w, h)| w <= current.width && h <= current.height).collect();
    let display = &h.state.settings.display;
    let at = resolutions
        .iter()
        .position(|r| *r == (display.width, display.height))
        .unwrap_or(0);
    h.key(Key::Enter);
    assert!(h.state.popup.is_some(), "Enter opens the list");
    h.key(Key::ArrowDown);
    h.key(Key::Enter);
    assert!(h.state.popup.is_none(), "Enter picks and closes");
    // (Past the last size is "Other size", which keeps the size.)
    let expected = resolutions.get(at + 1).copied().unwrap_or(resolutions[at]);
    assert_eq!(
        (
            h.state.settings.display.width,
            h.state.settings.display.height
        ),
        expected
    );
    // Escape closes an open list without leaving the page.
    h.key(Key::Enter);
    assert!(h.state.popup.is_some());
    h.key(Key::Escape);
    assert!(h.state.popup.is_none());
    assert_eq!(h.state.focus, Focus::Panel);
}

#[test]
fn graphics_page_controls_change_the_settings() {
    let mut h = Harness::new("graphics");
    h.open_settings(Tab::Graphics);

    // The frame rate is the Display page's now.
    assert!(h.ctx.read_response(Id::new("fps_cap").with(0usize)).is_none());
    h.click(Id::new("msaa").with(3usize));
    assert_eq!(h.state.settings.graphics.msaa, 8);
    h.click(Id::new("anisotropy").with(0usize));
    assert_eq!(h.state.settings.graphics.anisotropy, 1);
    h.click(Id::new("texture_filter").with(1usize));
    assert_eq!(
        h.state.settings.graphics.texture_filter,
        sb4_settings::TextureFilter::Linear
    );
    assert!(h.state.settings.graphics.hd_textures);
    h.click(Id::new("hd_textures").with(0usize));
    assert!(!h.state.settings.graphics.hd_textures);
    h.click(Id::new("hd_textures").with(1usize));
    assert!(h.state.settings.graphics.hd_textures);
    // The player's own texture pack and the texture dump: off until asked for.
    assert!(!h.state.settings.graphics.texture_pack && !h.state.settings.graphics.dump_textures);
    h.click(Id::new("texture_pack").with(1usize));
    assert!(h.state.settings.graphics.texture_pack);
    h.click(Id::new("texture_pack").with(0usize));
    assert!(!h.state.settings.graphics.texture_pack);
    let folder = h.game.clone();
    h.state.set_path(PathTarget::TexturePack, Some(folder.clone()));
    assert!(h.state.settings.graphics.texture_pack, "choosing a folder switches the pack on");
    assert_eq!(h.state.path(PathTarget::TexturePack), Some(&folder));
    h.frame(vec![]);
    h.click(Id::new("texture_pack_clear"));
    assert_eq!(h.state.settings.graphics.texture_pack_folder, None);
    h.click(Id::new("dump_textures").with(1usize));
    assert!(h.state.settings.graphics.dump_textures);
    h.click(Id::new("dump_textures").with(0usize));
    assert!(!h.state.settings.graphics.dump_textures);
    // There is no graphics API to choose: the game draws with Vulkan.
    assert!(h.ctx.read_response(Id::new("api").with(0usize)).is_none());

    // Dragging the slider from its left end to its right end goes from the minimum to the
    // maximum, in steps of a quarter.
    let track = h.rect(Id::new("internal_scale"));
    let y = track.center().y;
    h.drag(
        Pos2::new(track.left() + 2.0, y),
        Pos2::new(track.right() - 2.0, y),
    );
    assert_eq!(
        h.state.settings.graphics.internal_scale,
        sb4_settings::MAX_INTERNAL_SCALE
    );
    h.drag(
        Pos2::new(track.right() - 2.0, y),
        Pos2::new(track.center().x, y),
    );
    let scale = h.state.settings.graphics.internal_scale;
    assert!(
        (3.5..=5.0).contains(&scale),
        "middle of the track gave {scale}"
    );
    assert_eq!(scale % 0.25, 0.0);
    assert_eq!(h.state.settings.graphics.internal_resolution, sb4_settings::InternalResolution::Scale);

    // With an upscaler (FSR, where it runs): no MSAA (the upscaler is the anti-aliasing), the
    // size drawn as a share, and the player's own share only once it is chosen. None of it
    // changes the other sizes.
    if cfg!(any(windows, target_os = "linux")) {
    h.state.kits = Some(fake_fsr_kit(&h));
    h.state.settings.graphics.upscaler = sb4_settings::Upscaler::Fsr;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("render_resolution")).is_some(), "the share list");
    assert!(h.ctx.read_response(Id::new("msaa").with(0usize)).is_none());
    assert!(h.ctx.read_response(Id::new("internal_scale")).is_none());
    assert!(h.ctx.read_response(Id::new("upscale_scale")).is_none());
    let list = Id::new("render_resolution");
    h.click(list);
    let own = sb4_settings::UpscaleQuality::ALL.iter().position(|q| *q == sb4_settings::UpscaleQuality::Custom).unwrap();
    h.click(list.with(("item", own)));
    assert_eq!(h.state.settings.graphics.upscale_quality, sb4_settings::UpscaleQuality::Custom);
    let internal = (h.state.settings.graphics.internal_resolution, h.state.settings.graphics.internal_scale);
    let track = h.rect(Id::new("upscale_scale"));
    let y = track.center().y;
    h.drag(Pos2::new(track.right() - 2.0, y), Pos2::new(track.left() + 2.0, y));
    assert_eq!(h.state.settings.graphics.upscale_scale, 1.0 / sb4_settings::MAX_UPSCALE_RATIO);
    assert_eq!((h.state.settings.graphics.internal_resolution, h.state.settings.graphics.internal_scale), internal, "the upscaler's size is its own");
    }

    // "Reset This Page" puts graphics back and leaves other pages alone.
    h.state.settings.audio.master_volume = 0.3;
    h.click(Id::new("settings_defaults"));
    assert_eq!(h.state.settings.graphics, Settings::default().graphics);
    assert_eq!(h.state.settings.audio.master_volume, 0.3);
}

/// FSR's kit, fetched whole, with its Linux library beside it (which Windows does not look at).
fn fake_fsr_kit(h: &Harness) -> PathBuf {
    let kits = h.game.join("kits");
    std::fs::create_dir_all(kits.join("fsr")).unwrap();
    std::fs::write(kits.join("fsr").join(sb4_hd::FSR_LINUX_LIBRARY), b"").unwrap();
    std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"").unwrap();
    kits
}

/// Off Windows the kits are Windows programs, so none of theirs is offered, fetched or not: FSR
/// is, as the game's own passes (on Linux AMD's, where its Linux library is there; see
/// `linux_offers_fsr_with_its_linux_library`), and on a Mac Apple's MetalFX too.
#[cfg(not(windows))]
#[test]
fn fsr_alone_is_offered_off_windows() {
    let mut h = Harness::new("upscaler-off-windows");
    let kits = h.game.join("kits");
    for kit in ["fsr", "xess", "dlss"] {
        std::fs::create_dir_all(kits.join(kit)).unwrap();
        std::fs::write(kits.join(kit).join(sb4_hd::KIT_STAMP), b"").unwrap();
    }
    h.state.kits = Some(kits);
    h.state.gpus = vec!["NVIDIA GeForce RTX 4080".into()];
    h.open_settings(Tab::Graphics);
    h.click(Id::new("upscaler").with(1usize));
    assert_eq!(h.state.settings.graphics.upscaler, sb4_settings::Upscaler::Fsr);
    if cfg!(target_os = "macos") {
        h.click(Id::new("upscaler").with(2usize));
        assert_eq!(h.state.settings.graphics.upscaler, sb4_settings::Upscaler::MetalFx);
        assert!(h.ctx.read_response(Id::new("upscaler").with(3usize)).is_none(), "Off, FSR and MetalFX only");
    } else {
        assert!(h.ctx.read_response(Id::new("upscaler").with(2usize)).is_none(), "Off and FSR only");
    }
    assert!(h.ctx.read_response(Id::new("ray_reconstruction").with(1usize)).is_none(), "no Ray Reconstruction");
}

#[cfg(windows)]
#[test]
fn fsr_is_offered_with_or_without_its_kit_and_stands_in_for_msaa() {
    let mut h = Harness::new("upscaler");
    // No kit: FSR is the game's own passes.
    h.state.kits = None;
    h.open_settings(Tab::Graphics);
    assert!(h.ctx.read_response(Id::new("upscaler").with(1usize)).is_some(), "FSR needs no kit");
    assert!(h.ctx.read_response(Id::new("upscaler").with(2usize)).is_none(), "Off and FSR only");

    // FSR's kit fetched (whole: its stamp written last), XeSS's not.
    let kits = h.game.join("kits");
    std::fs::create_dir_all(kits.join("fsr")).unwrap();
    std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"").unwrap();
    std::fs::create_dir_all(kits.join("xess")).unwrap();
    h.state.kits = Some(kits);
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("upscaler").with(2usize)).is_none(), "Off and FSR only");
    h.click(Id::new("upscaler").with(1usize));
    assert_eq!(h.state.settings.graphics.upscaler, sb4_settings::Upscaler::Fsr);
    // While it is on it is the anti-aliasing: there is no MSAA row, and MSAA keeps its level.
    let msaa = h.state.settings.graphics.msaa;
    assert!(h.ctx.read_response(Id::new("msaa").with(0usize)).is_none(), "no MSAA row beside FSR");
    assert_eq!(h.state.settings.graphics.msaa, msaa);
    h.click(Id::new("upscaler").with(0usize));
    assert_eq!(h.state.settings.graphics.upscaler, sb4_settings::Upscaler::Off);
    h.click(Id::new("msaa").with(0usize));
    assert_eq!(h.state.settings.graphics.msaa, 1);
}

/// FSR 4 is offered with AMD's kit and a Radeon RX 6000 or newer among the cards, and by neither alone;
/// chosen, it has FSR's rows, is kept in the settings file, and where it is not offered but is what the
/// file says, FSR 3.1's rows stand in for it.
#[cfg(windows)]
#[test]
fn fsr4_is_offered_with_amds_kit_and_a_radeon_and_kept() {
    use sb4_settings::{FrameGeneration, Upscaler};
    let mut h = Harness::new("fsr4");
    let kits = h.game.join("kits");
    std::fs::create_dir_all(kits.join("fsr")).unwrap();
    std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"").unwrap();
    std::fs::write(kits.join("fsr").join(sb4_hd::frame_generation_program("fsr").unwrap()), b"").unwrap();
    let fsr4 = Id::new("upscaler").with(2usize);

    // The kit and an NVIDIA card alone, or the processor's own graphics: Off and FSR 3.1.
    for cards in [vec!["NVIDIA GeForce RTX 5090".to_string()], vec!["AMD Radeon(TM) Graphics".to_string()], vec![]] {
        h.state.kits = Some(kits.clone());
        h.state.gpus = cards.clone();
        h.open_settings(Tab::Graphics);
        h.frame(vec![]);
        assert!(h.ctx.read_response(fsr4).is_none(), "no Radeon RX among {cards:?}: Off and FSR 3.1 only");
    }
    // A Radeon without the kit: nor.
    h.state.kits = None;
    h.state.gpus = vec!["AMD Radeon RX 7900 XT".into()];
    h.frame(vec![]);
    assert!(h.ctx.read_response(fsr4).is_none(), "no kit, no FSR 4");

    // Both: it is the third in the list (Off, FSR 3.1, FSR 4), and chosen it has FSR's rows.
    h.state.kits = Some(kits.clone());
    h.state.gpus = vec!["NVIDIA GeForce RTX 5090".into(), "AMD Radeon RX 7900 XT".into()];
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("upscaler").with(3usize)).is_none(), "Off, FSR 3.1 and FSR 4 only");
    h.click(fsr4);
    assert_eq!(h.state.settings.graphics.upscaler, Upscaler::Fsr4);
    assert!(h.ctx.read_response(Id::new("msaa").with(0usize)).is_none(), "it is the anti-aliasing");
    assert!(h.ctx.read_response(Id::new("render_resolution")).is_some(), "the share list");
    assert!(h.ctx.read_response(Id::new("internal_scale")).is_none());
    h.click(Id::new("frame_generation").with(1usize));
    assert_eq!(h.state.settings.graphics.frame_generation, FrameGeneration::Fsr, "FSR 3 frame generation goes with it");
    // Kept over a restart.
    h.state.save().unwrap();
    let on_disk = Settings::load_from(&h.state.settings_path).unwrap();
    assert_eq!((on_disk.graphics.upscaler, on_disk.graphics.frame_generation), (Upscaler::Fsr4, FrameGeneration::Fsr));
    assert!(std::fs::read_to_string(&h.state.settings_path).unwrap().contains("upscaler = \"fsr4\""));

    // The Radeon gone (the file went to another PC): FSR 4 is still the choice, and FSR 3.1's rows are there.
    h.state.gpus = vec!["NVIDIA GeForce RTX 5090".into()];
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.state.settings.graphics.upscaler, Upscaler::Fsr4, "not changed behind the player's back");
    assert!(h.ctx.read_response(Id::new("msaa").with(0usize)).is_none(), "FSR 3.1 stands in: no MSAA row");
    assert!(h.ctx.read_response(Id::new("render_resolution")).is_some(), "its share list");
    assert!(h.ctx.read_response(Id::new("frame_generation").with(1usize)).is_some(), "and its frame generation");
    // The list has FSR 4 in it still, so that it can be put back to Off.
    h.click(Id::new("upscaler").with(0usize));
    assert_eq!(h.state.settings.graphics.upscaler, Upscaler::Off);
}

/// DLSS is offered where its kit was fetched and there is an NVIDIA card; NVIDIA is credited
/// wherever its kit is.
#[cfg(windows)]
#[test]
fn dlss_is_offered_with_its_kit_on_an_nvidia_card_and_credited_with_its_kit() {
    let mut h = Harness::new("dlss");
    let kits = h.game.join("kits");
    std::fs::create_dir_all(kits.join("dlss")).unwrap();
    std::fs::write(kits.join("dlss").join(sb4_hd::KIT_STAMP), b"").unwrap();
    h.state.kits = Some(kits.clone());
    h.state.gpus = vec!["AMD Radeon RX 7900 XTX".into()];
    h.open_settings(Tab::Graphics);
    assert!(h.ctx.read_response(Id::new("upscaler").with(2usize)).is_none(), "no NVIDIA card, no DLSS: Off and FSR only");
    h.state.gpus.push("NVIDIA GeForce RTX 4080".into());
    h.frame(vec![]);
    let dlss = sb4_settings::Upscaler::Dlss;
    for place in 1..3usize {
        h.click(Id::new("upscaler").with(place));
        if h.state.settings.graphics.upscaler == dlss {
            break;
        }
    }
    assert_eq!(h.state.settings.graphics.upscaler, dlss);

    // The credit is drawn (the launcher draws text with the game's font, as shapes of its own).
    let mut h = updates_harness("dlss-credit", "uptodate");
    h.state.kits = None;
    let without = h.frame(vec![]);
    assert_eq!(h.frame(vec![]), without);
    h.state.kits = Some(kits);
    assert!(h.frame(vec![]) > without, "the credit is drawn with its kit");
}

/// Path tracing is offered where a graphics card traces rays, and is off until asked for; its
/// light bounces are chosen while it is on.
#[cfg(not(target_os = "macos"))]
#[test]
fn path_tracing_is_offered_where_a_card_traces_rays() {
    let mut h = Harness::new("path-tracing");
    h.state.ray_tracing = false;
    h.open_settings(Tab::Graphics);
    assert!(h.ctx.read_response(Id::new("path_tracing").with(1usize)).is_none(), "no card that traces rays, no path tracing");
    h.state.ray_tracing = true;
    h.frame(vec![]);
    assert!(!h.state.settings.graphics.path_tracing);
    h.click(Id::new("path_tracing").with(1usize));
    assert!(h.state.settings.graphics.path_tracing);
    h.click(Id::new("path_tracing_bounces").with(3usize));
    assert_eq!(h.state.settings.graphics.path_tracing_bounces, 4);
    // (Materials are always on: there is no row for them.)
    assert!(h.ctx.read_response(Id::new("path_tracing_materials").with(0usize)).is_none(), "no Materials row");
    h.click(Id::new("path_tracing").with(0usize));
    assert!(!h.state.settings.graphics.path_tracing);
    // DLSS Ray Reconstruction denoises it where DLSS is offered (on by default, for DLSS): on
    // Windows, and on x86-64 Linux through NVIDIA's driver.
    assert!(h.ctx.read_response(Id::new("ray_reconstruction").with(1usize)).is_none(), "no DLSS, no Ray Reconstruction");
    if !cfg!(any(windows, all(target_os = "linux", target_arch = "x86_64"))) {
        return;
    }
    let kits = h.game.join("kits");
    std::fs::create_dir_all(kits.join("dlss")).unwrap();
    std::fs::write(kits.join("dlss").join(sb4_hd::KIT_STAMP), b"").unwrap();
    std::fs::write(kits.join("dlss").join(sb4_hd::DLSS_LINUX_LIBRARY), b"").unwrap();
    h.state.kits = Some(kits);
    h.state.gpus = vec!["NVIDIA GeForce RTX 4080".into()];
    h.frame(vec![]);
    assert!(h.state.settings.graphics.ray_reconstruction);
    h.click(Id::new("ray_reconstruction").with(0usize));
    assert!(!h.state.settings.graphics.ray_reconstruction);
}

/// Linux offers FSR's upscaler where the kit has its Linux library, and no frame generation.
#[cfg(target_os = "linux")]
#[test]
fn linux_offers_fsr_with_its_linux_library() {
    let mut h = Harness::new("upscaler-linux-fsr");
    let kits = h.game.join("kits");
    std::fs::create_dir_all(kits.join("fsr")).unwrap();
    std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"").unwrap();
    std::fs::write(kits.join("fsr").join(sb4_hd::FSR_LINUX_LIBRARY), b"").unwrap();
    std::fs::write(kits.join("fsr").join(sb4_hd::frame_generation_program("fsr").unwrap()), b"").unwrap();
    h.state.kits = Some(kits);
    h.open_settings(Tab::Graphics);
    assert!(h.ctx.read_response(Id::new("upscaler").with(1usize)).is_some(), "FSR, beside Off");
    h.click(Id::new("upscaler").with(1usize));
    assert_eq!(h.state.settings.graphics.upscaler, sb4_settings::Upscaler::Fsr);
    assert!(h.ctx.read_response(Id::new("frame_generation").with(1usize)).is_none(), "no frame generation");
}

/// x86-64 Linux offers DLSS where its kit has NVIDIA's Linux library and there is an NVIDIA card,
/// with Ray Reconstruction for the path tracer and no frame generation.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn linux_offers_dlss_with_its_linux_library_on_an_nvidia_card() {
    let mut h = Harness::new("upscaler-linux-dlss");
    let kits = h.game.join("kits");
    std::fs::create_dir_all(kits.join("dlss")).unwrap();
    std::fs::write(kits.join("dlss").join(sb4_hd::KIT_STAMP), b"").unwrap();
    // (Windows' frame generation plugin, were it there, is not Linux's.)
    std::fs::write(kits.join("dlss").join("sl.dlss_g.dll"), b"").unwrap();
    h.state.kits = Some(kits.clone());
    h.state.gpus = vec!["NVIDIA GeForce RTX 4080".into()];
    h.state.ray_tracing = true;
    h.open_settings(Tab::Graphics);
    assert!(h.ctx.read_response(Id::new("upscaler").with(2usize)).is_none(), "the kit without its Linux library: Off and FSR only");
    std::fs::write(kits.join("dlss").join(sb4_hd::DLSS_LINUX_LIBRARY), b"").unwrap();
    // (The kits are looked at with the paths, not at every frame.)
    h.state.forget_kit_files();
    h.state.gpus = vec!["AMD Radeon RX 7900 XTX".into()];
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("upscaler").with(2usize)).is_none(), "no NVIDIA card, no DLSS");
    h.state.gpus = vec!["NVIDIA GeForce RTX 4080".into()];
    h.frame(vec![]);
    h.click(Id::new("upscaler").with(2usize));
    assert_eq!(h.state.settings.graphics.upscaler, sb4_settings::Upscaler::Dlss);
    assert!(h.ctx.read_response(Id::new("frame_generation").with(1usize)).is_none(), "no frame generation");
    h.click(Id::new("path_tracing").with(1usize));
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("ray_reconstruction").with(1usize)).is_some(), "Ray Reconstruction");
}

/// A Mac offers FSR and MetalFX and none of the kits' upscalers, no frame generation or path
/// tracing, whatever it has beside it, and its own Low latency in the place of Reflex.
#[cfg(target_os = "macos")]
#[test]
fn a_mac_offers_fsr_and_metalfx_and_no_path_tracing() {
    let mut h = Harness::new("mac-kits");
    let kits = h.game.join("kits");
    for kit in ["fsr", "xess", "dlss"] {
        std::fs::create_dir_all(kits.join(kit)).unwrap();
        std::fs::write(kits.join(kit).join(sb4_hd::KIT_STAMP), b"").unwrap();
    }
    h.state.kits = Some(kits);
    h.state.gpus = vec!["NVIDIA GeForce RTX 4080".into()];
    h.state.ray_tracing = false;
    h.open_settings(Tab::Graphics);
    assert!(h.ctx.read_response(Id::new("upscaler").with(2usize)).is_some(), "Off, FSR and MetalFX");
    assert!(h.ctx.read_response(Id::new("upscaler").with(3usize)).is_none(), "no XeSS or DLSS");
    assert!(h.ctx.read_response(Id::new("path_tracing").with(1usize)).is_none(), "no path tracing");
    h.open_settings(Tab::Display);
    assert!(h.ctx.read_response(Id::new("reflex").with(0usize)).is_some(), "the Low latency row");
    assert!(!crate::state::settings_tabs().contains(&Tab::Vr));
}

#[test]
fn display_page_lists_and_choices_work() {
    let mut h = Harness::new("display");
    // The same monitors whatever this machine has (none, while its screen sleeps).
    test_devices(&mut h.state);
    h.open_settings(Tab::Display);

    h.click(Id::new("window_mode").with(0usize));
    assert_eq!(h.state.settings.display.window_mode, WindowMode::Windowed);
    // (The list has grown: the choice is found by what it is.)
    let wide = AspectRatio::ALL.iter().position(|a| *a == AspectRatio::SuperUltrawide32x9).unwrap();
    h.click(Id::new("aspect").with(wide));
    assert_eq!(
        h.state.settings.display.aspect_ratio,
        AspectRatio::SuperUltrawide32x9
    );
    h.click(Id::new("hud").with(1usize));
    assert_eq!(h.state.settings.display.hud, HudPlacement::Edges);

    // The ratio's own numbers are shown only when "Other" is chosen.
    assert!(h.ctx.read_response(Id::new("aspect_w").with(1i32)).is_none());
    let custom = AspectRatio::ALL.iter().position(|a| *a == AspectRatio::Custom).unwrap();
    h.click(Id::new("aspect").with(custom));
    h.click(Id::new("aspect_w").with(1i32));
    h.click(Id::new("aspect_h").with(-1i32));
    assert_eq!(h.state.settings.display.custom_aspect_width, 22.0);
    assert_eq!(h.state.settings.display.custom_aspect_height, 8.0);

    // A window's size: one of the screen's sizes, no larger than the screen, or one of its own.
    let monitor = h.state.monitors[0].clone();
    let sizes: Vec<(u32, u32)> =
        monitor.resolutions().into_iter().filter(|&(w, h)| w <= monitor.current.width && h <= monitor.current.height).collect();
    let list = Id::new("resolution");
    h.click(list);
    assert!(h.state.popup.is_some(), "clicking the field opens the list");
    h.click(list.with(("item", 0usize)));
    assert!(h.state.popup.is_none(), "picking an item closes the list");
    assert_eq!((h.state.settings.display.width, h.state.settings.display.height), sizes[0]);
    assert!(h.ctx.read_response(Id::new("window_width")).is_none(), "a listed size has no width row");
    h.click(list);
    h.click(list.with(("item", sizes.len())));
    assert_eq!((h.state.settings.display.width, h.state.settings.display.height), sizes[0], "Other size keeps the size");
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("window_width")).is_some(), "and shows its width and height");

    // With the keys: Left and Right change the ratio's first number, and after Enter the second.
    h.click(list);
    h.click(list.with(("item", 0usize)));
    h.pointer_away();
    h.state.enter_panel();
    // Below the window mode, the monitor and the window size, then the aspect ratio and its numbers.
    h.state.row = 4;
    h.frame(vec![]);
    h.key(Key::ArrowRight);
    assert_eq!((h.state.settings.display.custom_aspect_width, h.state.settings.display.custom_aspect_height), (23.0, 8.0));
    h.key(Key::Enter);
    h.key(Key::ArrowRight);
    h.key(Key::ArrowRight);
    assert_eq!((h.state.settings.display.custom_aspect_width, h.state.settings.display.custom_aspect_height), (23.0, 10.0));
    h.key(Key::Enter);
    h.key(Key::ArrowLeft);
    assert_eq!((h.state.settings.display.custom_aspect_width, h.state.settings.display.custom_aspect_height), (22.0, 10.0));
    h.key(Key::Escape);
    h.state.settings.display.custom_aspect_height = 8.0;

    // Fullscreen: one list of the screen's modes, each a size and a refresh rate.
    h.click(Id::new("window_mode").with(2usize));
    assert_eq!(h.state.settings.display.window_mode, WindowMode::Fullscreen);
    assert!(h.ctx.read_response(list).is_none());
    let modes = Id::new("screen_mode");
    h.click(modes);
    h.click(modes.with(("item", 1usize)));
    assert!(h.state.popup.is_none());
    assert_ne!(h.state.settings.display.refresh_rate, 0, "a mode with its refresh rate");

    // Clicking outside an open list closes it without changing anything.
    let before = h.state.settings.display.clone();
    h.click(modes);
    assert!(h.state.popup.is_some());
    h.click_at(Pos2::new(SCREEN.right() - 30.0, SCREEN.bottom() - 30.0));
    assert!(h.state.popup.is_none());
    assert_eq!(h.state.settings.display, before);

    // Borderless: the monitor's size, and no size rows.
    h.click(Id::new("window_mode").with(1usize));
    assert_eq!(h.state.settings.display.window_mode, WindowMode::Borderless);
    assert!(h.ctx.read_response(list).is_none() && h.ctx.read_response(modes).is_none());

    // The monitor list sets both the index and the device name.
    h.click(Id::new("monitor"));
    h.click(Id::new("monitor").with(("item", 0usize)));
    assert_eq!(h.state.settings.display.monitor, 0);
    assert_eq!(h.state.settings.display.monitor_name, h.state.monitors[0].device);

    // The frame rate: its own cap shown only when chosen, VSync, interpolation and the counter.
    assert!(h.ctx.read_response(Id::new("fps_custom").with(1i32)).is_none());
    h.click(Id::new("fps_cap").with(2usize));
    assert_eq!(h.state.settings.graphics.framerate_cap, FramerateCap::Custom);
    let before = h.state.settings.graphics.framerate_custom;
    // A frame a second a step.
    h.click(Id::new("fps_custom").with(1i32));
    assert_eq!(h.state.settings.graphics.framerate_custom, before + 1);
    h.click(Id::new("fps_custom").with(-1i32));
    h.click(Id::new("fps_custom").with(-1i32));
    assert_eq!(h.state.settings.graphics.framerate_custom, before - 1);
    h.click(Id::new("vsync").with(1usize));
    assert!(h.state.settings.graphics.vsync.on());
    h.click(Id::new("interpolation").with(0usize));
    assert!(!h.state.settings.graphics.frame_interpolation);
    h.click(Id::new("performance_overlay").with(2usize));
    assert_eq!(h.state.settings.graphics.performance_overlay, sb4_settings::PerformanceOverlay::Dev);
}

#[test]
fn audio_page_sliders_and_switches_work() {
    let mut h = Harness::new("audio");
    h.open_settings(Tab::Audio);

    let track = h.rect(Id::new("vol_master"));
    let y = track.center().y;
    h.drag(
        Pos2::new(track.right() - 2.0, y),
        Pos2::new(track.left() + 2.0, y),
    );
    assert_eq!(h.state.settings.audio.master_volume, 0.0);
    let track = h.rect(Id::new("vol_music"));
    h.drag(
        Pos2::new(track.left() + 2.0, track.center().y),
        Pos2::new(track.right() - 2.0, track.center().y),
    );
    assert_eq!(h.state.settings.audio.music_volume, 1.0);

    h.click(Id::new("launcher_music").with(0usize));
    assert!(h.state.settings.launcher.mute_music);

    // "System default" is always the first output device.
    h.state.settings.audio.output_device = "Some Device".into();
    h.click(Id::new("audio_device"));
    h.click(Id::new("audio_device").with(("item", 0usize)));
    assert_eq!(h.state.settings.audio.output_device, "");
}

#[test]
fn controls_page_binds_clears_and_resets() {
    let mut h = Harness::new("controls");
    h.open_settings(Tab::Controls);

    assert_eq!(h.state.settings.input.pointer_source, PointerSource::Auto);
    h.click(Id::new("pointer_source").with(2usize));
    assert_eq!(
        h.state.settings.input.pointer_source,
        PointerSource::RightStick
    );

    // Pointing by turning the gamepad, and its shake, switch off and on.
    assert!(h.state.settings.input.motion_pointer && h.state.settings.input.motion_shake);
    h.click(Id::new("motion_pointer").with(0usize));
    h.click(Id::new("motion_shake").with(0usize));
    assert!(!h.state.settings.input.motion_pointer && !h.state.settings.input.motion_shake);
    h.click(Id::new("motion_pointer").with(1usize));
    assert!(h.state.settings.input.motion_pointer);

    // The prompt setting's list: Automatic first, then Xbox.
    assert_eq!(h.state.settings.input.prompts, sb4_settings::PromptStyle::Auto);
    h.click(Id::new("prompts"));
    h.click(Id::new("prompts").with(("item", 1usize)));
    assert_eq!(h.state.settings.input.prompts, sb4_settings::PromptStyle::Xbox);

    // An action's alternate has its own field, and the prompt it opens is for the alternate.
    h.click(Id::new(("bind", Action::Z, 1usize)));
    let capture = h.state.capture.as_ref().expect("the prompt opened");
    assert_eq!((capture.kind, capture.action, capture.slot), (CaptureKind::Keyboard, Action::Z, sb4_settings::Slot::Alt));
    let now = h.time;
    let v = InputBind::Key(sb4_settings::Key::KeyV);
    h.state.update_capture(now, &[v], &mut h.pads);
    assert_eq!(h.state.settings.input.keyboard.alt(Action::Z), Some(v));
    assert_eq!(h.state.settings.input.keyboard.get(Action::Z), Settings::default().input.keyboard.get(Action::Z));
    h.frame(vec![]);

    // Clicking a binding opens the prompt; while it is open nothing underneath reacts.
    h.click(Id::new(("bind", Action::A, 0usize)));
    let capture = h.state.capture.as_ref().expect("the prompt opened");
    assert_eq!(
        (capture.kind, capture.action, capture.slot),
        (CaptureKind::Keyboard, Action::A, sb4_settings::Slot::Main)
    );
    let source_before = h.state.settings.input.pointer_source;
    h.click(Id::new("pointer_source").with(0usize));
    assert_eq!(
        h.state.settings.input.pointer_source, source_before,
        "the prompt blocks clicks"
    );
    assert!(
        h.state.capture.is_some(),
        "a keyboard prompt is not cancelled by clicking"
    );

    // The next key pressed becomes the binding.
    let q = InputBind::Key(sb4_settings::Key::KeyQ);
    let now = h.time;
    h.state.update_capture(now, &[q], &mut h.pads);
    assert!(h.state.capture.is_none());
    assert_eq!(h.state.settings.input.keyboard.get(Action::A), Some(q));
    h.frame(vec![]);

    // A gamepad prompt is cancelled by clicking anywhere below the title strip.
    h.click(Id::new(("bind", Action::B, 2usize)));
    assert_eq!(
        h.state.capture.as_ref().map(|c| c.kind),
        Some(CaptureKind::Gamepad)
    );
    h.click_at(Pos2::new(40.0, 400.0));
    assert!(h.state.capture.is_none());

    // Right-click clears a binding.
    let pos = h.rect(Id::new(("bind", Action::Z, 2usize))).center();
    let secondary = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Default::default(),
    };
    h.frame(vec![Event::PointerMoved(pos)]);
    h.frame(vec![secondary(true)]);
    h.frame(vec![secondary(false)]);
    h.frame(vec![]);
    assert_eq!(h.state.settings.input.gamepad.get(Action::Z), None);

    // The reset buttons, at the page's end, restore each device's defaults separately. (The
    // page is longer than the window: its end is pulled into view by the scroll bar.)
    let pull = |h: &mut Harness, by: f32| {
        let handle = h.ctx.data(|d| d.get_temp::<Rect>(Id::new("scroll_bar_handle"))).expect("the page is long enough to scroll").center();
        let to = pos2(handle.x, handle.y + by);
        h.frame(vec![Event::PointerMoved(handle)]);
        h.frame(vec![Harness::press(handle, true)]);
        h.frame(vec![Event::PointerMoved(to)]);
        h.frame(vec![Event::PointerMoved(to)]);
        h.frame(vec![Harness::press(to, false)]);
        h.frame(vec![]);
    };
    pull(&mut h, 600.0);
    h.click(Id::new("reset_keys"));
    assert_eq!(
        h.state.settings.input.keyboard,
        Settings::default().input.keyboard
    );
    assert_eq!(h.state.settings.input.gamepad.get(Action::Z), None);
    h.click(Id::new("reset_pad"));
    assert_eq!(
        h.state.settings.input.gamepad,
        Settings::default().input.gamepad
    );

    // Swap A and B (just above, once the page has settled): the pad's bottom and right buttons change places, and
    // back.
    use sb4_settings::{GamepadBind, PadButton};
    pull(&mut h, -100.0);
    h.click(Id::new("swap_ab"));
    assert_eq!(h.state.settings.input.gamepad.get(Action::A), Some(GamepadBind::Button(PadButton::East)));
    assert_eq!(h.state.settings.input.gamepad.alt(Action::B), Some(GamepadBind::Button(PadButton::South)));
    assert_eq!(h.state.settings.input.keyboard, Settings::default().input.keyboard);
    h.click(Id::new("swap_ab"));
    assert_eq!(h.state.settings.input.gamepad, Settings::default().input.gamepad);
}

#[test]
fn music_screen_switches_tracks_and_remembers_them() {
    let mut h = Harness::new("music");
    h.click(Id::new("home_menu").with(4usize));
    assert_eq!(h.state.screen, Screen::Music);

    h.click(Id::new(("track", 1usize)));
    assert_eq!(h.state.want_track.as_deref(), Some(WORLD_STREAM));
    assert_eq!(h.state.settings.launcher.music_track, WORLD_STREAM);

    h.click(Id::new("music_menu").with(0usize));
    assert!(h.state.settings.launcher.music_shuffle);
    h.click(Id::new("music_menu").with(1usize));
    assert!(h.state.settings.launcher.mute_music);
    // Choosing a track turns the music back on.
    h.click(Id::new(("track", 0usize)));
    assert!(!h.state.settings.launcher.mute_music);
    assert_eq!(h.state.want_track.as_deref(), Some(TITLE_STREAM));

    // The choices are written by themselves once the changes stop.
    let now = h.time;
    assert!(!h.state.autosave(now, false), "not straight after a change");
    assert!(h.state.autosave(now + 5.0, false));
    let on_disk = Settings::load_from(&h.state.settings_path).unwrap();
    assert_eq!(on_disk.launcher.music_track, TITLE_STREAM);
    assert!(on_disk.launcher.music_shuffle);
}

#[test]
fn play_explains_what_is_missing() {
    let mut h = Harness::new("play");
    // Play with no game files chosen: a message, and the Game Files screen.
    h.click(Id::new("home_menu").with(0usize));
    assert!(h.state.want_play);
    let now = h.time;
    assert_eq!(h.state.prepare_play(now, false), None);
    assert_eq!(h.state.modal.as_ref().unwrap().title, "Game files needed");
    assert_eq!(h.state.screen, Screen::Files);
    // The message blocks the screen until OK is pressed.
    h.frame(vec![]);
    h.click(Id::new(("browse", PathTarget::ExtractedDir)));
    assert!(h.state.modal.is_some() && h.state.dialog.is_none());
    h.click(Id::new("message_ok"));
    assert!(h.state.modal.is_none());

    // With game files but no game program: settings are saved and a clear message is shown.
    let game = h.game.clone();
    h.state
        .set_path(PathTarget::ExtractedDir, Some(game.clone()));
    h.state.settings.graphics.msaa = 8;
    h.state.game_exe = game.join("missing").join("sb4-game.exe");
    assert_eq!(h.state.prepare_play(now, false), None);
    let modal = h.state.modal.take().unwrap();
    assert_eq!(modal.title, "Game not built yet");
    assert!(modal.lines.iter().any(|l| l.contains("sb4-game.exe")));
    let on_disk = Settings::load_from(&h.state.settings_path).unwrap();
    assert_eq!(
        on_disk.graphics.msaa, 8,
        "Play saves before it looks for the game"
    );
    assert_eq!(on_disk.game.extracted_dir, Some(game.clone()));

    // With the program present, Play hands back what to start.
    let exe = game.join("sb4-game.exe");
    std::fs::write(&exe, b"stand-in program for the test").unwrap();
    h.state.game_exe = exe.clone();
    assert_eq!(h.state.prepare_play(now, false), Some(exe.clone()));
    assert!(h.state.modal.is_none());

    // The game started again right after it ran (Restart Game) does not have its files counted
    // over: the count made before stands. Play's own is made afresh.
    h.state.files_scan = Some((game.clone(), Some("1 of the disc's 2 files is missing".into())));
    assert_eq!(h.state.prepare_play(now, true), None, "the count made before stands");
    assert_eq!(h.state.modal.take().unwrap().title, "Game files needed");
    assert_eq!(h.state.prepare_play(now, false), Some(exe));
    assert!(h.state.modal.is_none());

    // The Clear button on the Game Files screen removes the path again.
    h.frame(vec![]);
    h.click(Id::new(("clear", PathTarget::ExtractedDir)));
    assert_eq!(h.state.settings.game.extracted_dir, None);
}

#[test]
fn while_the_game_runs_the_launcher_says_so_and_can_show_it() {
    let mut h = Harness::new("running");
    h.state.game_running = true;
    // Two frames: egui remembers the controls of the frame before.
    h.frame(vec![]);
    h.frame(vec![]);
    // The menus give way to the "playing now" screen and its one button.
    assert!(h.ctx.read_response(Id::new("home_menu").with(0usize)).is_none());
    h.click(Id::new("show_game"));
    assert!(h.state.want_show_game);
    h.state.want_show_game = false;
    // Enter (A) does the same.
    h.pointer_away();
    h.key(Key::Enter);
    assert!(h.state.want_show_game);
    assert!(!h.state.want_play && !h.state.want_quit);
    // Once the game is closed the launcher's own screens are back.
    h.state.game_running = false;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("show_game")).is_none());
    assert!(h.ctx.read_response(Id::new("home_menu").with(0usize)).is_some());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn window_strip_closes() {
    let mut h = Harness::new("window");
    // Home has no world picker: the skies take turns by themselves.
    assert!(h.ctx.read_response(Id::new(("world", 0usize))).is_none());
    h.click(Id::new("window_minimize"));
    assert!(!h.state.want_quit);
    h.click(Id::new("window_close"));
    assert!(h.state.want_quit);
}

/// On macOS the system's own buttons close the window, and the strip has none.
#[cfg(target_os = "macos")]
#[test]
fn the_strip_has_no_window_buttons_on_macos() {
    let mut h = Harness::new("window");
    h.frame(vec![]);
    for id in ["window_minimize", "window_maximize", "window_close"] {
        assert!(h.ctx.read_response(Id::new(id)).is_none(), "{id}");
    }
    assert!(h.ctx.read_response(Id::new("title_strip")).is_some(), "the strip still moves the window");
}

/// Which item of a menu its bar is on this frame.
fn bar_on(h: &Harness, menu: &str) -> Option<usize> {
    h.ctx
        .data(|d| d.get_temp::<usize>(Id::new(menu).with("shown")))
}

#[test]
fn the_pointer_lights_menu_items_without_turning_pages() {
    let mut h = Harness::new("hover");
    h.click(Id::new("home_menu").with(3usize));
    assert_eq!((h.state.screen, h.state.tab), (Screen::Settings, Tab::Display));
    let menu = |i: usize| Id::new("settings_menu").with(i);

    // Passing over Audio on the way to the page lights it, but Display stays open.
    let audio = h.rect(menu(2)).center();
    h.frame(vec![Event::PointerMoved(audio)]);
    h.frame(vec![Event::PointerMoved(audio + vec2(3.0, 0.0))]);
    assert_eq!(bar_on(&h, "settings_menu"), Some(2));
    assert_eq!(h.state.tab, Tab::Display);

    // Back can be pointed at, and the bar stays on it while the pointer does.
    let back_item = crate::state::settings_tabs().len();
    let back = h.rect(menu(back_item)).center();
    h.frame(vec![Event::PointerMoved(back)]);
    for _ in 0..5 {
        h.frame(vec![Event::PointerMoved(back + vec2(1.0, 0.0))]);
        h.frame(vec![Event::PointerMoved(back)]);
        assert_eq!(bar_on(&h, "settings_menu"), Some(back_item));
    }
    h.frame(vec![]);
    assert_eq!(bar_on(&h, "settings_menu"), Some(back_item), "resting on Back");
    assert_eq!(h.state.tab, Tab::Display);

    // Off the menu, the bar stays where the pointer left it, and the open page stays open.
    h.frame(vec![Event::PointerMoved(audio)]);
    h.pointer_away();
    for _ in 0..5 {
        h.frame(vec![]);
    }
    assert_eq!((bar_on(&h, "settings_menu"), h.state.tab), (Some(2), Tab::Display));
    // The keys go on from there, and Select takes what is lit.
    h.key(Key::ArrowDown);
    assert_eq!((bar_on(&h, "settings_menu"), h.state.tab), (Some(3), Tab::Controls));
    h.hover(menu(1));
    h.pointer_away();
    h.key(Key::Enter);
    assert_eq!((h.state.tab, h.state.focus), (Tab::Graphics, Focus::Panel));
    h.key(Key::Escape);

    // A click opens a page; the keys then lead until the pointer moves again.
    h.click(menu(3));
    assert_eq!(h.state.tab, Tab::Controls);
    h.key(Key::ArrowUp);
    assert_eq!(h.state.tab, Tab::Audio);
    assert_eq!(bar_on(&h, "settings_menu"), Some(2), "the bar follows the keys");
}

/// Home's bar stays where the pointer left it; away and back, a menu starts on its cursor; and
/// Back quits only from a Quit that is lit.
#[test]
fn a_menus_bar_stays_where_the_pointer_left_it() {
    let mut h = Harness::new("stays");
    let item = |i: usize| Id::new("home_menu").with(i);
    for i in [3usize, 1] {
        h.hover(item(i));
        h.pointer_away();
        for _ in 0..3 {
            h.frame(vec![]);
        }
        assert_eq!(bar_on(&h, "home_menu"), Some(i));
    }
    // Escape goes to Quit; pointed away from it, Escape goes back to it instead of quitting.
    h.key(Key::Escape);
    assert_eq!((bar_on(&h, "home_menu"), h.state.want_quit), (Some(6), false));
    h.hover(item(0));
    h.pointer_away();
    h.frame(vec![]);
    assert_eq!(bar_on(&h, "home_menu"), Some(0));
    h.key(Key::Escape);
    assert_eq!((bar_on(&h, "home_menu"), h.state.want_quit), (Some(6), false));
    h.key(Key::Escape);
    assert!(h.state.want_quit);
    h.state.want_quit = false;
    // With the pointer only resting on Quit, the first Escape goes there and the second quits.
    h.hover(item(0));
    h.hover(item(6));
    h.key(Key::Escape);
    assert_eq!((bar_on(&h, "home_menu"), h.state.want_quit), (Some(6), false));
    h.key(Key::Escape);
    assert!(h.state.want_quit);
    h.state.want_quit = false;

    // A screen left and opened again has its bar on its cursor, not where the pointer was.
    h.click(item(4));
    assert_eq!(h.state.screen, Screen::Music);
    h.hover(Id::new("music_menu").with(1usize));
    h.pointer_away();
    h.frame(vec![]);
    assert_eq!(bar_on(&h, "music_menu"), Some(1));
    h.key(Key::Escape);
    assert_eq!(h.state.screen, Screen::Home);
    h.frame(vec![]);
    h.key(Key::Enter);
    h.frame(vec![]);
    assert_eq!((h.state.screen, bar_on(&h, "music_menu")), (Screen::Music, Some(0)));
}

#[test]
fn every_screen_draws_from_the_games_pieces_at_every_size() {
    let mut h = Harness::new("sizes");
    // Text is measured in the game font: the test font advances 12 units in a 16-unit cell,
    // so four characters at size 32 are 96 points wide; titles use its 20-unit font.
    assert_eq!(h.theme.measure(Face::Body, "Play", 32.0), 96.0);
    assert_eq!(h.theme.measure(Face::Title, "Play", 24.0), 80.0);
    let long = "C:/a/very/long/path/that/will/not/fit/in/the/box/at/all/file.wbfs";
    let fitted = h.theme.fit(Face::Body, long, 16.0, 300.0);
    assert!(fitted.contains("...") && fitted.len() < long.len());
    assert!(h.theme.measure(Face::Body, &fitted, 16.0) <= 300.0);

    for (width, height) in [(960.0, 600.0), (1280.0, 800.0), (3440.0, 1440.0)] {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
        for screen_kind in [Screen::Home, Screen::Files, Screen::Music] {
            h.state.screen = screen_kind;
            let mut shapes = 0;
            for _ in 0..3 {
                shapes = h.frame_at(screen, vec![]);
            }
            // The sky, the logo's pieces, the frames, the menu and its lettering.
            assert!(
                shapes >= 30,
                "{screen_kind:?} at {width}x{height} drew {shapes} shapes"
            );
        }
        h.state.screen = Screen::Settings;
        for (i, tab) in crate::state::settings_tabs().iter().copied().enumerate() {
            h.state.cursors[2] = i;
            let mut shapes = 0;
            for _ in 0..3 {
                shapes = h.frame_at(screen, vec![]);
            }
            assert_eq!(h.state.tab, tab);
            assert!(
                shapes >= 40,
                "{tab:?} at {width}x{height} drew {shapes} shapes"
            );
        }
    }
}

#[test]
fn the_scroll_bar_handle_follows_the_pointer() {
    let mut h = Harness::new("scroll_bar");
    // The Controls page lists every binding, so it is always longer than the window.
    h.open_settings(Tab::Controls);
    let handle = |h: &Harness| {
        h.ctx
            .data(|d| d.get_temp::<Rect>(Id::new("scroll_bar_handle")))
            .expect("the page is long enough to scroll")
    };
    let before = handle(&h);
    let from = before.center();
    let to = pos2(from.x, from.y + 60.0);
    h.frame(vec![Event::PointerMoved(from)]);
    h.frame(vec![Harness::press(from, true)]);
    h.frame(vec![Event::PointerMoved(to)]);
    h.frame(vec![Event::PointerMoved(to)]);
    // Pulled down, the handle goes down, and stays under the pointer.
    let during = handle(&h);
    assert!(
        (during.center().y - to.y).abs() < 1.5,
        "handle at {} with the pointer at {}",
        during.center().y,
        to.y
    );
    h.frame(vec![Harness::press(to, false)]);
    h.frame(vec![]);
    let after = handle(&h);
    assert!(after.top() > before.top() + 50.0, "{before:?} -> {after:?}");
    // Pulled back up, it comes back.
    let up = pos2(to.x, to.y - 40.0);
    h.frame(vec![Harness::press(to, true)]);
    h.frame(vec![Event::PointerMoved(up)]);
    h.frame(vec![Event::PointerMoved(up)]);
    h.frame(vec![Harness::press(up, false)]);
    h.frame(vec![]);
    let back = handle(&h);
    assert!(back.top() < after.top() - 30.0, "{after:?} -> {back:?}");
}

#[test]
fn going_into_a_page_with_the_keys_changes_no_setting() {
    let mut h = Harness::new("enter_page");
    h.pointer_away();
    // Settings: past Game Files and Mods.
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    h.key(Key::Enter);
    assert_eq!(h.state.screen, Screen::Settings);
    for tab in crate::state::settings_tabs().iter().copied() {
        assert_eq!(h.state.tab, tab);
        let before = format!("{:?}", h.state.settings);
        // Select (Enter, or A on a gamepad) goes into the page and leaves its first row alone.
        h.key(Key::Enter);
        assert_eq!((h.state.focus, h.state.row), (Focus::Panel, 0));
        assert_eq!(format!("{:?}", h.state.settings), before, "{tab:?} changed on Select");
        h.key(Key::Escape);
        assert_eq!(h.state.focus, Focus::Menu);
        // Right and Left do nothing on the menu: neither steps in, where the other would then
        // change the first row (the master volume, on the Audio page) instead of stepping out.
        for key in [Key::ArrowRight, Key::ArrowLeft, Key::ArrowLeft] {
            h.key(key);
            assert_eq!(h.state.focus, Focus::Menu);
            assert_eq!(format!("{:?}", h.state.settings), before, "{tab:?} changed on {key:?}");
        }
        h.key(Key::ArrowDown);
    }
}

/// The Game Files screen with a console storage and a Dolphin folder of its own.
fn saves_harness(name: &str) -> (Harness, crate::saves::Place, PathBuf) {
    use crate::saves::{Place, backups_beside};
    let mut h = Harness::new(name);
    let nand = h.game.join("storage");
    let dolphin = h.game.join("dolphin");
    h.state.saves.nand = Some(nand.clone());
    h.state.saves.dolphin_roots = Some(vec![dolphin.clone()]);
    h.state.saves.own_game_only = true;
    let place = Place { nand, backups: backups_beside(&h.state.settings_path), version: sb4_settings::Region::NorthAmerica };
    // A console that has been played has the picture file the game keeps beside its save.
    put(&place.data_dir().join("banner.bin"), &crate::saves::made::picture());
    h.click(Id::new("home_menu").with(1usize));
    assert_eq!(h.state.screen, Screen::Files);
    (h, place, dolphin)
}

fn made_save(stars: u32, seconds: u64) -> Vec<u8> {
    use crate::saves::made::{Made, make_save};
    make_save([Some(Made { stars, seconds }), None, None])
}

fn put(path: &std::path::Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn dolphin_file(dolphin: &std::path::Path) -> PathBuf {
    dolphin.join("Wii/title/00010000/53423445/data/GameData.bin")
}

#[test]
fn the_game_files_menu_has_the_save_items_and_the_window_shows_the_save() {
    let (mut h, place, _) = saves_harness("save-menu");
    put(&place.save_file(), &made_save(3, 1767));
    h.frame(vec![]);
    // The menu: the three paths, Extract Disc and Reload Look, the two save items, program, mods and Back.
    for index in 0..10usize {
        h.rect(Id::new("files_menu").with(index));
    }
    // The save is read for the window: where it is, and its files.
    h.click(Id::new("files_menu").with(5usize));
    assert!(h.state.popup.is_some(), "Import Save opens its list");
    h.key(Key::Escape);
    assert!(h.state.popup.is_none());
    assert_eq!(h.state.screen, Screen::Files);
}

#[test]
fn importing_asks_first_and_keeps_the_old_save() {
    use crate::saves::{BackupKind, Present, list_backups, parse, read_present};
    let (mut h, place, dolphin) = saves_harness("save-import");
    put(&place.save_file(), &made_save(3, 1767));
    put(&dolphin_file(&dolphin), &made_save(40, 86_400));
    let list_item = |i: usize| Id::new("save_import_list").with(("item", i));

    // Import Save lists Dolphin's save first, by date and stars.
    h.click(Id::new("files_menu").with(5usize));
    let items = h.state.popup.as_ref().unwrap().items.clone();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0], "From Dolphin: 2000-01-02 00:00, 40 stars");
    assert!(items[1].contains("file") && items[2].contains("folder"));

    // Picking it asks "Replace your save?" and changes nothing yet.
    h.click(list_item(0));
    assert!(h.state.saves.busy());
    h.frame(vec![]);
    assert_eq!(std::fs::read(place.save_file()).unwrap(), made_save(3, 1767));
    // Enter alone does not replace: the question starts on "Keep mine".
    h.pointer_away();
    h.key(Key::Enter);
    assert!(!h.state.saves.busy());
    assert_eq!(std::fs::read(place.save_file()).unwrap(), made_save(3, 1767));
    assert!(list_backups(&place).is_empty());

    // Again, and this time say yes with the keys: Left to "Replace", Enter.
    h.click(Id::new("files_menu").with(5usize));
    h.click(list_item(0));
    assert!(h.state.saves.busy());
    h.key(Key::ArrowLeft);
    h.key(Key::Enter);
    assert!(!h.state.saves.busy());
    assert_eq!(std::fs::read(place.save_file()).unwrap(), made_save(40, 86_400));
    assert!(matches!(read_present(&place), Present::Valid(s) if s.stars() == 40));
    let backups = list_backups(&place);
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].kind, BackupKind::Automatic);
    assert_eq!(parse(&std::fs::read(&backups[0].path).unwrap()).unwrap().stars(), 3);
    assert!(h.state.toast.as_ref().unwrap().0.contains("kept in the backups"));

    // Importing what is already there says so instead of asking.
    h.click(Id::new("files_menu").with(5usize));
    h.click(list_item(0));
    assert_eq!(h.state.modal.as_ref().unwrap().title, "Nothing to import");
}

#[test]
fn clicking_the_buttons_of_the_question_answers_it() {
    use crate::saves::list_backups;
    let (mut h, place, dolphin) = saves_harness("save-buttons");
    put(&place.save_file(), &made_save(1, 60));
    put(&dolphin_file(&dolphin), &made_save(2, 120));
    let open = |h: &mut Harness| {
        h.click(Id::new("files_menu").with(5usize));
        h.click(Id::new("save_import_list").with(("item", 0usize)));
    };
    open(&mut h);
    h.click(Id::new(("save_confirm_button", 1)));
    assert!(!h.state.saves.busy());
    assert_eq!(std::fs::read(place.save_file()).unwrap(), made_save(1, 60));
    open(&mut h);
    h.click(Id::new(("save_confirm_button", 0)));
    assert_eq!(std::fs::read(place.save_file()).unwrap(), made_save(2, 120));
    assert_eq!(list_backups(&place).len(), 1);
}

#[test]
fn a_save_that_cannot_be_used_is_explained_and_nothing_is_replaced() {
    let (mut h, place, dolphin) = saves_harness("save-bad");
    put(&place.save_file(), &made_save(3, 1767));
    // A Wii's locked data.bin: 0xF0C0 locked bytes, then the "Bk" header and the locked files.
    let mut locked = vec![7u8; 0xF0C0];
    locked.extend([0, 0, 0, 0x70, b'B', b'k', 0, 1]);
    locked.extend(vec![9u8; 5000]);
    let file = h.game.join("data.bin");
    put(&file, &locked);
    h.state.import_from(&file);
    let modal = h.state.modal.take().unwrap();
    assert_eq!(modal.title, "This can't be imported");
    assert!(modal.lines.join(" ").contains("Dolphin"), "{:?}", modal.lines);
    // A save with a wrong check number.
    let mut bad = made_save(9, 5);
    bad[0x900] ^= 1;
    put(&dolphin_file(&dolphin), &bad);
    h.state.import_from(&dolphin_file(&dolphin));
    assert!(h.state.modal.take().unwrap().lines.join(" ").contains("damaged"));
    assert!(!h.state.saves.busy());
    assert_eq!(std::fs::read(place.save_file()).unwrap(), made_save(3, 1767));
}

#[test]
fn a_save_from_another_region_is_imported_only_after_a_warning() {
    let (mut h, place, _) = saves_harness("save-region");
    put(&place.save_file(), &made_save(3, 1767));
    let europe = h.game.join("eu/title/00010000/53423450/data/GameData.bin");
    put(&europe, &made_save(8, 600));
    h.state.import_from(&europe);
    let lines = h.state.saves_question_lines().unwrap();
    assert!(lines.iter().any(|l| l.contains("European")), "{lines:?}");
    // Somewhere that says nothing about the game's region.
    let plain = h.game.join("elsewhere/GameData.bin");
    put(&plain, &made_save(8, 601));
    h.state.saves.dismiss_question();
    h.state.import_from(&plain);
    let lines = h.state.saves_question_lines().unwrap();
    assert!(lines.iter().any(|l| l.contains("not known")), "{lines:?}");
}

#[test]
fn the_save_is_not_touched_while_the_game_runs() {
    use crate::saves::list_backups;
    let (mut h, place, dolphin) = saves_harness("save-running");
    put(&place.save_file(), &made_save(3, 1767));
    put(&dolphin_file(&dolphin), &made_save(4, 90));
    h.state.game_running = true;
    h.state.import_from(&dolphin_file(&dolphin));
    let modal = h.state.modal.take().unwrap();
    assert_eq!(modal.title, "The game is running");
    assert!(modal.lines.join(" ").contains("Close the game"));
    assert!(!h.state.saves.busy());
    // The question that was already up when the game started is not carried out either.
    h.state.game_running = false;
    h.state.import_from(&dolphin_file(&dolphin));
    assert!(h.state.saves.busy());
    h.state.game_running = true;
    h.state.saves_answer(true, h.time);
    assert_eq!(h.state.modal.take().unwrap().title, "The game is running");
    assert_eq!(std::fs::read(place.save_file()).unwrap(), made_save(3, 1767));
    assert!(list_backups(&place).is_empty());
}

#[test]
fn save_options_back_up_restore_and_delete() {
    use crate::saves::{BackupKind, Present, list_backups, read_present};
    let (mut h, place, _) = saves_harness("save-options");
    let option = |i: usize| Id::new("save_options_list").with(("item", i));
    let original = made_save(6, 3000);
    put(&place.save_file(), &original);

    // Back Up Save: a copy made by hand, with the date in its name.
    h.click(Id::new("files_menu").with(6usize));
    let items = h.state.popup.as_ref().unwrap().items.clone();
    assert_eq!(items.len(), 6);
    assert_eq!(items[4], "Delete Save");
    assert_eq!(items[5], "Save Key File");
    h.click(option(0));
    let backups = list_backups(&place);
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].kind, BackupKind::ByHand);
    assert_eq!(std::fs::read(&backups[0].path).unwrap(), original);
    assert!(h.state.toast.as_ref().unwrap().0.starts_with("Backed up your save"));

    // Delete Save asks, says what is lost, and then keeps a backup all the same.
    h.click(Id::new("files_menu").with(6usize));
    h.click(option(4));
    assert!(h.state.saves.busy());
    let lines = h.state.saves_question_lines().unwrap();
    assert!(lines.iter().any(|l| l.contains("1: 6 stars")) && lines.iter().any(|l| l.contains("backup is kept")), "{lines:?}");
    h.click(Id::new(("save_confirm_button", 1)));
    assert!(place.save_file().is_file(), "Cancel keeps the save");
    h.click(Id::new("files_menu").with(6usize));
    h.click(option(4));
    h.click(Id::new(("save_confirm_button", 0)));
    assert_eq!(read_present(&place), Present::Missing);
    let backups = list_backups(&place);
    assert_eq!(backups.len(), 2);
    assert!(backups.iter().any(|b| b.kind == BackupKind::Automatic));

    // Restore a Backup lists them newest first, by date and stars; restoring asks first. The
    // picture file that went with the save is made again from the game's files.
    crate::saves::made::add_banner_sources(&h.game);
    h.state.settings.game.extracted_dir = Some(h.game.clone());
    h.click(Id::new("files_menu").with(6usize));
    h.click(option(1));
    let items = h.state.popup.as_ref().unwrap().items.clone();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.contains("6 stars")), "{items:?}");
    h.click(Id::new("save_restore_list").with(("item", 0usize)));
    assert!(h.state.saves.busy());
    h.click(Id::new(("save_confirm_button", 0)));
    assert_eq!(std::fs::read(place.save_file()).unwrap(), original);
    assert_eq!(std::fs::read(place.data_dir().join("banner.bin")).unwrap().len(), 0x72A0);
}

#[test]
fn there_is_nothing_to_restore_or_back_up_without_a_save() {
    let (mut h, place, _) = saves_harness("save-none");
    let option = |i: usize| Id::new("save_options_list").with(("item", i));
    h.click(Id::new("files_menu").with(6usize));
    h.click(option(1));
    assert!(h.state.popup.is_none());
    assert!(h.state.toast.as_ref().unwrap().0.contains("no backups"));
    h.click(Id::new("files_menu").with(6usize));
    h.click(option(0));
    assert_eq!(h.state.modal.take().unwrap().title, "Couldn't back up your save");
    h.click(Id::new("files_menu").with(6usize));
    h.click(option(4));
    assert_eq!(h.state.modal.take().unwrap().title, "Nothing to delete");
    assert!(!place.save_file().exists());
}

#[test]
fn importing_into_a_console_that_never_played_brings_the_picture_file_along() {
    use crate::saves::{Present, read_present};
    let (mut h, place, dolphin) = saves_harness("save-fresh");
    std::fs::remove_dir_all(&place.nand).unwrap();
    assert_eq!(read_present(&place), Present::Missing);
    // Dolphin's folder has the picture file beside the save.
    put(&dolphin_file(&dolphin), &made_save(5, 600));
    put(&dolphin_file(&dolphin).with_file_name("banner.bin"), &crate::saves::made::picture());
    h.click(Id::new("files_menu").with(5usize));
    h.click(Id::new("save_import_list").with(("item", 0usize)));
    assert!(h.state.saves.busy());
    h.click(Id::new(("save_confirm_button", 0)));
    assert!(matches!(read_present(&place), Present::Valid(s) if s.stars() == 5));
    assert_eq!(std::fs::read(place.data_dir().join("banner.bin")).unwrap(), crate::saves::made::picture());
    assert!(place.nand.join("title/00010000/53423445/content").is_dir());
    assert!(h.state.toast.as_ref().unwrap().0.starts_with("Your save was replaced."));
    assert!(!h.state.toast.as_ref().unwrap().0.contains("kept in the backups"), "there was nothing to keep");
}

#[test]
fn a_consoles_locked_save_is_opened_once_the_players_key_file_is_chosen() {
    use crate::saves::{Present, read_present};
    use crate::wiisave::tests::{build, test_key};
    let (mut h, place, dolphin) = saves_harness("save-locked");
    put(&place.save_file(), &made_save(3, 1767));
    let theirs = made_save(9, 3600);
    let archive = dolphin.join("data.bin");
    put(&archive, &build(&test_key(), b"SB4E", &crate::saves::made::picture(), &[("GameData.bin", &theirs)]));
    let key = dolphin.join("keys.txt");
    // The key as hex, which is how a key is usually written down.
    let raw = [*b"a made-up key 01", *b"made-up start 02"].concat();
    put(&key, raw.iter().map(|b| format!("{b:02x}")).collect::<String>().as_bytes());

    // Without a key the file is said to be what it is, and what to do; nothing changes.
    h.state.import_from(&archive);
    let modal = h.state.modal.take().unwrap();
    assert!(modal.lines.join(" ").contains("Save Key File"), "{:?}", modal.lines);
    assert_eq!(read_present(&place), Present::Valid(crate::saves::parse(&made_save(3, 1767)).unwrap()));

    // Choosing the key file (a key that does not fit first) tries the same file again.
    put(&dolphin.join("wrong.bin"), &[7u8; 32]);
    h.state.chose_save_key(dolphin.join("wrong.bin"), 1.0);
    assert!(h.state.modal.take().unwrap().lines.join(" ").contains("does not open this save"));
    assert!(!h.state.saves.busy());
    h.state.chose_save_key(key.clone(), 2.0);
    assert_eq!(h.state.settings.game.save_key, Some(key));
    assert!(h.state.saves.busy(), "the question to replace the save is up");
    h.frame(vec![]);
    h.click(Id::new(("save_confirm_button", 0)));
    assert_eq!(std::fs::read(place.save_file()).unwrap(), theirs);
    assert!(matches!(read_present(&place), Present::Valid(s) if s.stars() == 9));
    // A key file that is not one is said so, and does not change the save.
    h.state.chose_save_key(dolphin.join("data.bin"), 3.0);
    h.state.import_from(&archive);
    assert!(h.state.modal.take().unwrap().lines.join(" ").contains("key file"));
    // A save that is not locked needs none, and is not held up by one that is gone.
    h.state.settings.game.save_key = Some(dolphin.join("gone.bin"));
    let plain = dolphin.join("plain").join("GameData.bin");
    std::fs::create_dir_all(plain.parent().unwrap()).unwrap();
    put(&plain, &made_save(3, 1767));
    h.state.import_from(&plain);
    assert!(h.state.modal.take().is_none_or(|modal| !modal.lines.join(" ").contains("key file")));
    assert!(h.state.saves.busy(), "the question to replace the save is up");
}

// ---------------------------------------------------------------------------------------------
// Every text in full
// ---------------------------------------------------------------------------------------------

/// The game's files extracted in the checkout (git-ignored, never committed), for the tests that
/// measure text in the game's own font: the test folder's block font is much wider than it, so
/// text can only be measured against its room in the real one.
fn extracted_game() -> Option<GameDir> {
    // (`SB4_TEST_GAME`: an extracted game elsewhere than the checkout.)
    let folder = std::env::var_os("SB4_TEST_GAME").map(PathBuf::from).unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../extracted"));
    GameDir::locate(&folder)
}

/// The launcher's window sizes: its smallest, the size it opens at, and screens from 16:9 to
/// 32:9 (the window is laid out by its narrower side, so 4:3 and 16:10 windows are laid out as
/// the smallest one).
const WINDOW_SIZES: [(f32, f32); 7] = [
    (960.0, 600.0),
    (1280.0, 800.0),
    (1280.0, 720.0),
    (1920.0, 1080.0),
    (2560.0, 1080.0),
    (3840.0, 2160.0),
    (5120.0, 1440.0),
];

/// The sizes the sweeps look at: a window's, or while the launcher is a phone's, a phone's.
fn window_sizes() -> &'static [(f32, f32)] {
    if sb4_look::ui::phone() { &phone::PHONE_SIZES } else { &WINDOW_SIZES }
}

thread_local! {
    /// Every text the watched frames drew, to make sure the sweep reached what it means to.
    static SEEN: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
}

/// A line of text that was not shown in full.
#[derive(Clone, Debug)]
struct Short {
    place: String,
    what: String,
    text: String,
    /// Width needed and width there was, at scale 1.
    needed: f32,
    room: f32,
    site: String,
    allowed: bool,
}

/// Runs a few frames at `size` and returns what the last one did not show in full: text cut
/// with "...", shrunk, running past its room, or drawn over other text.
fn watched(h: &mut Harness, size: (f32, f32), place: &str) -> Vec<Short> {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(size.0, size.1));
    let s = interface_scale(screen);
    // The window shell gives the theme the prompts the setting shows, as when playing on the
    // keyboard and mouse.
    h.theme.show_prompts(h.state.settings.input.prompts.shown(sb4_settings::Device::KeyboardMouse));
    for _ in 0..2 {
        h.frame_at(screen, vec![]);
    }
    h.theme.watch_text(true);
    h.frame_at(screen, vec![]);
    let (cuts, drawn) = h.theme.take_watched();
    h.theme.watch_text(false);
    SEEN.with(|seen| seen.borrow_mut().extend(drawn.iter().map(|d| d.text.clone())));
    let place = format!("{place} at {}x{}", size.0, size.1);
    let mut out: Vec<Short> = cuts
        .into_iter()
        .map(|c| Short {
            place: place.clone(),
            what: format!("{:?}", c.kind),
            text: c.text,
            needed: c.needed / s,
            room: c.room / s,
            site: c.site.to_string(),
            allowed: c.kind == sb4_look::ui::theme::CutKind::ElidedUnknown,
        })
        .collect();
    for (a, b) in sb4_look::ui::theme::overlapping(&drawn) {
        let (a, b) = (&drawn[a], &drawn[b]);
        out.push(Short {
            place: place.clone(),
            what: format!("Overlaps {:?} ({})", b.text, b.site),
            text: a.text.clone(),
            needed: a.rect.width() / s,
            room: (b.rect.left().max(a.rect.left()) - a.rect.left()).max(0.0) / s,
            site: a.site.to_string(),
            allowed: false,
        });
    }
    out
}

/// Devices with names of a usual length, whatever this machine has: a device's name can be of
/// any length, so it may be cut (see `Theme::fit_unknown`), but usual ones are shown in full.
fn test_devices(state: &mut State) {
    use sb4_look::monitors::{Mode, Monitor};
    let m = |width, height, refresh| Mode { width, height, refresh };
    state.monitors = vec![
        Monitor {
            id: "test".into(),
            device: r"\\.\DISPLAY1".into(),
            label: "1: Generic PnP Monitor (2560x1440, primary)".into(),
            primary: true,
            current: m(2560, 1440, 144),
            modes: vec![m(1280, 720, 60), m(1920, 1080, 60), m(2560, 1440, 60), m(2560, 1440, 144)],
        },
        Monitor {
            id: "test".into(),
            device: r"\\.\DISPLAY2".into(),
            label: "2: DELL U2723QE (3840x2160)".into(),
            primary: false,
            current: m(3840, 2160, 60),
            modes: vec![m(1920, 1080, 60), m(3840, 2160, 60)],
        },
    ];
    state.audio_devices = vec!["Speakers (Realtek(R) Audio)".into(), "Headphones (Quest 3 Audio)".into()];
    state.gpus = vec!["NVIDIA GeForce RTX 4070 Ti SUPER".into(), "AMD Radeon(TM) Graphics".into()];
}

/// Every screen and page of the launcher, with each of its lists open, at each window size.
fn sweep_launcher(h: &mut Harness) -> Vec<Short> {
    let mut found = Vec::new();
    let lists: Vec<(Tab, &[&str])> = [
        (Tab::Display, &["monitor", "resolution", "screen_mode"][..]),
        (Tab::Graphics, &["upscaler", "render_resolution", "gpu"]),
        (Tab::Audio, &["audio_device"]),
        (Tab::Controls, &["co_star", "prompts"]),
        (Tab::Game, &["language"]),
        (Tab::Vr, &["vr_theme", "vr_resolution"]),
    ]
    .into_iter()
    .filter(|(tab, _)| crate::state::settings_tabs().contains(tab))
    .collect();
    for &size in window_sizes() {
        // (A phone has no Updates screen: a new version is a new app.)
        for screen in [Screen::Home, Screen::Files, Screen::Music, Screen::Updates].into_iter().filter(|s| *s != Screen::Updates || !sb4_look::ui::phone()) {
            h.state.screen = screen;
            found.extend(watched(h, size, &format!("{screen:?}")));
        }
        found.extend(mods::sweep(h, size));
        h.state.game_running = true;
        found.extend(watched(h, size, "Playing now"));
        h.state.game_running = false;
        h.state.screen = Screen::Settings;
        for (i, (tab, names)) in lists.iter().enumerate() {
            h.state.cursors[Screen::Settings.index()] = i;
            h.state.popup = None;
            if sb4_look::ui::phone() {
                // On a small screen the menu is up by itself, and then the page.
                h.state.focus = Focus::Menu;
                found.extend(watched(h, size, &format!("Settings menu at {tab:?}")));
                h.state.focus = Focus::Panel;
            }
            found.extend(watched(h, size, &format!("Settings {tab:?}")));
            assert_eq!(h.state.tab, *tab);
            for name in *names {
                h.ctx.data_mut(|d| d.insert_temp(Id::new("scripted_open_list"), name.to_string()));
                found.extend(watched(h, size, &format!("Settings {tab:?}, list {name}")));
                h.state.popup = None;
            }
        }
        h.state.focus = Focus::Menu;
        h.state.screen = Screen::Home;
    }
    found
}

/// Where a state is looked at: a screen, or a settings page and the lists to open on it.
#[derive(Clone, Copy)]
enum At {
    Screen(Screen),
    Page(Tab, &'static [&'static str]),
}

/// Looks at `at` in the state the harness is in, at each window size.
fn look_at(h: &mut Harness, state: &str, at: At) -> Vec<Short> {
    let mut found = Vec::new();
    for &size in window_sizes() {
        h.state.popup = None;
        match at {
            At::Screen(screen) => {
                h.state.screen = screen;
                found.extend(watched(h, size, &format!("{state}: {screen:?}")));
            }
            At::Page(tab, lists) => {
                h.state.screen = Screen::Settings;
                h.state.cursors[Screen::Settings.index()] = crate::state::settings_tabs().iter().position(|t| *t == tab).unwrap();
                if sb4_look::ui::phone() {
                    h.state.focus = Focus::Panel;
                }
                found.extend(watched(h, size, &format!("{state}: Settings {tab:?}")));
                assert_eq!(h.state.tab, tab);
                for name in lists {
                    h.ctx.data_mut(|d| d.insert_temp(Id::new("scripted_open_list"), name.to_string()));
                    found.extend(watched(h, size, &format!("{state}: Settings {tab:?}, list {name}")));
                    h.state.popup = None;
                }
            }
        }
    }
    h.state.focus = Focus::Menu;
    h.state.screen = Screen::Home;
    found
}

thread_local! {
    /// The language the sweeps look at the launcher in: [`reset`] keeps it.
    static LANGUAGE: Cell<sb4_settings::Language> = Cell::new(sb4_settings::Language::English);
}

/// Back to the default settings, with nothing open and no update going on, and the game built
/// (whatever this PC has beside the test program).
fn reset(h: &mut Harness) {
    h.state.settings = Settings::default();
    h.state.settings.play.language = LANGUAGE.with(Cell::get);
    h.state.refresh_checks();
    h.state.modal = None;
    h.state.toast = None;
    h.state.capture = None;
    h.state.popup = None;
    h.state.game_running = false;
    h.state.look_loading = false;
    h.state.game_built = true;
    h.state.hd_pack = None;
    h.state.kits = None;
    h.state.texture_pack_files = None;
    h.state.updates = crate::updates::Updates::new(&h.state.settings_path);
    h.state.extraction = None;
    h.state.files_scan = None;
    h.state.hd = crate::hdpack::Manager::default();
    h.state.app = Default::default();
    if h.state.host.is_some() {
        h.state.program = Some(crate::host::Program::Ready("libmain.so".into()));
    }
}

/// A path of a usual length on someone's PC: paths can be of any length, and are broken onto
/// more lines where they are too long for one.
fn long_path(rest: &str) -> PathBuf {
    PathBuf::from(format!(r"C:\Users\Someone\Documents\FaceShip Recomp\{rest}"))
}

/// The states the default settings do not show: other choices, the upscaler kits, the update
/// screen's states, messages, questions and bindings. Each is looked at on the screens it shows on.
fn sweep_states(h: &mut Harness) -> Vec<Short> {
    use sb4_settings::{
        AxisDirection, Bindings, Bound, CoStar, ColorDepth, EyeResolution, GamepadBind, InBackground,
        InternalResolution, MouseButton, PadAxis, PadButton, PromptStyle, Reflex, ScreenCurve, Slot, Upscaler, Vsync,
    };
    let mut found = Vec::new();
    let graphics = At::Page(Tab::Graphics, &["upscaler", "render_resolution", "gpu"]);
    let display = At::Page(Tab::Display, &["monitor", "resolution", "screen_mode"]);
    let controls = At::Page(Tab::Controls, &["prompts"]);

    // Every upscaler's kit fetched, on an NVIDIA card: the upscaler row, its notes and Reflex.
    let kits = h.game.join("kits");
    for kit in ["fsr", "xess", "dlss"] {
        std::fs::create_dir_all(kits.join(kit)).unwrap();
        std::fs::write(kits.join(kit).join(sb4_hd::KIT_STAMP), b"").unwrap();
    }
    std::fs::write(kits.join("fsr").join(sb4_hd::FSR_LINUX_LIBRARY), b"").unwrap();
    for upscaler in [Upscaler::Off, Upscaler::Fsr, Upscaler::Fsr4, Upscaler::Xess, Upscaler::Dlss] {
        reset(h);
        h.state.kits = Some(kits.clone());
        // (A Radeon beside the NVIDIA card, for FSR 4 to be offered.)
        if !h.state.gpus.iter().any(|g| g.contains("RX 7900")) {
            h.state.gpus.push("AMD Radeon RX 7900 XT".into());
        }
        h.state.settings.graphics.upscaler = upscaler;
        h.state.settings.graphics.reflex = Reflex::Boost;
        found.extend(look_at(h, &format!("Kits, {upscaler:?}"), graphics));
    }
    // FSR 4 chosen where there is no Radeon RX to run it: FSR 3.1 stands in, and the page says so.
    reset(h);
    h.state.kits = Some(kits.clone());
    h.state.gpus.retain(|g| !g.contains("RX 7900"));
    h.state.settings.graphics.upscaler = Upscaler::Fsr4;
    found.extend(look_at(h, "FSR 4 without a Radeon", graphics));
    // An upscaler chosen whose kit was not fetched.
    reset(h);
    h.state.settings.graphics.upscaler = Upscaler::Dlss;
    found.extend(look_at(h, "No kit", graphics));

    // The widest screens give the longest sizes in the render resolution list and slider, with
    // FSR (its own size too) and without.
    for (width, height) in [(3440, 1440), (5120, 1440), (7680, 4320)] {
        for upscaler in [Upscaler::Off, Upscaler::Fsr] {
            reset(h);
            h.state.kits = Some(kits.clone());
            h.state.settings.display.window_mode = WindowMode::Windowed;
            h.state.settings.display.width = width;
            h.state.settings.display.height = height;
            h.state.settings.graphics.upscaler = upscaler;
            h.state.settings.graphics.upscale_quality = sb4_settings::UpscaleQuality::Custom;
            h.state.settings.graphics.upscale_scale = 0.99;
            found.extend(look_at(h, &format!("Screen {width}x{height}, {upscaler:?}"), graphics));
        }
    }
    // The longest values: an 8x multiple of a 4K screen, a 1000 fps cap, full sharpening.
    reset(h);
    h.state.settings.display.width = 3840;
    h.state.settings.display.height = 2160;
    h.state.settings.graphics.internal_resolution = InternalResolution::Scale;
    h.state.settings.graphics.internal_scale = 8.0;
    h.state.settings.graphics.framerate_cap = sb4_settings::FramerateCap::Custom;
    h.state.settings.graphics.framerate_custom = 1000;
    h.state.settings.graphics.sharpening = 100;
    h.state.settings.graphics.vsync = Vsync::Half;
    found.extend(look_at(h, "Largest values", graphics));
    found.extend(look_at(h, "Largest values", display));
    // The HD pack built, on and off; a texture pack and texture dumping with their folders.
    for on in [true, false] {
        reset(h);
        h.state.hd_pack = Some(h.game.join("hd"));
        h.state.settings.graphics.hd_textures = on;
        let pack = long_path(r"Dolphin Emulator\Load\Textures\SB4E01");
        h.state.settings.graphics.texture_pack = true;
        h.state.settings.graphics.texture_pack_folder = Some(pack.clone());
        h.state.texture_pack_files = Some((pack, if on { 12345 } else { 0 }));
        h.state.settings.graphics.dump_textures = true;
        h.state.texture_dump = long_path(r"AppData\Roaming\sb4-recomp\Dump\Textures\SB4E01");
        found.extend(look_at(h, &format!("HD pack, textures {on}"), graphics));
    }

    // The HD pack's rows and questions, in each state they can be in: on the Graphics page, and
    // on the Updates screen, in a checkout and in a copy the setup program made. (On a phone no
    // pack is made.)
    let desk = !sb4_look::ui::phone();
    for name in crate::hdpack::PRETENDS.into_iter().filter(|_| desk) {
        reset(h);
        assert!(crate::hdpack::pretend(&mut h.state.hd, name));
        found.extend(look_at(h, &format!("HD pack {name}"), At::Page(Tab::Graphics, &[])));
        assert!(crate::updates::pretend(&mut h.state.updates, "uptodate"));
        found.extend(look_at(h, &format!("HD pack {name}"), At::Screen(Screen::Updates)));
        assert!(crate::updates::pretend(&mut h.state.updates, "notcheckout"));
        found.extend(look_at(h, &format!("HD pack {name}, no checkout"), At::Screen(Screen::Updates)));
    }
    reset(h);

    // A picture of another shape than the screen, both ways; a three-digit custom ratio; HDR
    // with ten bits and the brightest peak; a window.
    for (aspect, hud) in [
        (AspectRatio::Ultrawide21x9, HudPlacement::default()),
        (AspectRatio::Standard4x3, HudPlacement::Edges),
        (AspectRatio::Custom, HudPlacement::Centered16x9),
    ] {
        reset(h);
        h.state.settings.display.width = 3840;
        h.state.settings.display.height = 2160;
        h.state.settings.display.aspect_ratio = aspect;
        h.state.settings.display.hud = hud;
        h.state.settings.display.custom_aspect_width = 100.0;
        h.state.settings.display.custom_aspect_height = 43.0;
        found.extend(look_at(h, &format!("Aspect {aspect:?}"), display));
    }
    reset(h);
    h.state.settings.display.hdr = true;
    h.state.settings.display.color_depth = ColorDepth::Ten;
    h.state.settings.display.hdr_peak = 10000;
    h.state.settings.display.hdr_paper_white = 0;
    h.state.settings.display.window_mode = WindowMode::Windowed;
    found.extend(look_at(h, "HDR, windowed", display));
    // A window of a size of its own; fullscreen, with a mode of a given refresh rate.
    reset(h);
    h.state.settings.display.window_mode = WindowMode::Windowed;
    h.state.settings.display.width = 1234;
    h.state.settings.display.height = 567;
    found.extend(look_at(h, "Window of its own size", display));
    reset(h);
    h.state.settings.display.window_mode = WindowMode::Fullscreen;
    h.state.settings.display.refresh_rate = 144;
    found.extend(look_at(h, "Fullscreen", display));

    // Audio on another device.
    reset(h);
    h.state.settings.audio.output_device = "Headphones (Quest 3 Audio)".into();
    found.extend(look_at(h, "Other output", At::Page(Tab::Audio, &["audio_device"])));

    // Each button prompt style and second player, and the longest names an input has.
    for prompts in PromptStyle::ALL {
        reset(h);
        h.state.settings.input.prompts = prompts;
        found.extend(look_at(h, &format!("Prompts {prompts:?}"), controls));
    }
    for co_star in [CoStar::Mouse, CoStar::Gamepad, CoStar::WiiRemote, CoStar::Headset] {
        reset(h);
        h.state.settings.input.co_star = co_star;
        found.extend(look_at(h, &format!("Second player {co_star:?}"), controls));
    }
    for prompts in [PromptStyle::Xbox, PromptStyle::PlayStation, PromptStyle::Switch] {
        reset(h);
        h.state.settings.input.prompts = prompts;
        let pad = &mut h.state.settings.input.gamepad;
        let axis = |axis, way| Some(GamepadBind::Axis(axis, way));
        pad.set_slot(Action::A, Slot::Main, Some(GamepadBind::Button(PadButton::LeftThumb)));
        pad.set_slot(Action::A, Slot::Alt, Some(GamepadBind::Button(PadButton::RightThumb)));
        pad.set_slot(Action::B, Slot::Main, axis(PadAxis::RightStickX, AxisDirection::Positive));
        pad.set_slot(Action::B, Slot::Alt, axis(PadAxis::RightStickY, AxisDirection::Negative));
        pad.set_slot(Action::Z, Slot::Main, axis(PadAxis::RightStickX, AxisDirection::Negative));
        pad.set_slot(Action::Z, Slot::Alt, axis(PadAxis::RightStickY, AxisDirection::Positive));
        pad.set_slot(Action::C, Slot::Main, Some(GamepadBind::Button(PadButton::Mode)));
        pad.set_slot(Action::C, Slot::Alt, Some(GamepadBind::Button(PadButton::Select)));
        let keys = &mut h.state.settings.input.keyboard;
        keys.set_slot(Action::A, Slot::Main, Some(InputBind::Mouse(MouseButton::Middle)));
        keys.set_slot(Action::A, Slot::Alt, Some(InputBind::Key(sb4_settings::Key::Backspace)));
        keys.set_slot(Action::B, Slot::Main, Some(InputBind::Mouse(MouseButton::Right)));
        keys.set_slot(Action::B, Slot::Alt, Some(InputBind::Key(sb4_settings::Key::PageDown)));
        found.extend(look_at(h, &format!("Long input names, {prompts:?}"), controls));
    }
    // Nothing bound: the notes that say what nothing does.
    reset(h);
    h.state.settings.input.keyboard = Bindings::unbound();
    h.state.settings.input.gamepad = Bindings::unbound();
    h.state.settings.input.fast_forward_key = Bound(None);
    h.state.settings.input.fast_forward_button = Bound(None);
    found.extend(look_at(h, "Nothing bound", controls));
    found.extend(look_at(h, "Nothing bound", At::Page(Tab::Game, &[])));
    // The binding prompt for each action, from either device, and for fast-forward.
    for action in Action::ALL {
        for kind in [CaptureKind::Keyboard, CaptureKind::Gamepad] {
            reset(h);
            let time = h.time;
            h.state.start_capture(kind, action, time);
            found.extend(look_at(h, &format!("Binding {action:?} by {kind:?}"), At::Page(Tab::Controls, &[])));
        }
    }
    reset(h);
    let time = h.time;
    h.state.start_capture(CaptureKind::Gamepad, Action::A, time);
    if let Some(capture) = &mut h.state.capture {
        capture.fast_forward = true;
    }
    found.extend(look_at(h, "Binding fast-forward", At::Page(Tab::Game, &[])));
    for in_background in [InBackground::Pause, InBackground::Mute] {
        reset(h);
        h.state.settings.play.in_background = in_background;
        found.extend(look_at(h, &format!("In the background {in_background:?}"), At::Page(Tab::Game, &[])));
    }

    // What follows is a computer's: a phone has its own (see `phone`).
    if !desk {
        reset(h);
        return found;
    }

    // VR: each fixed size per eye, and the widest screen all around you. (A Mac has no VR page.)
    for (width, height, _) in sb4_settings::EYE_RESOLUTIONS.into_iter().filter(|_| !cfg!(target_os = "macos")) {
        reset(h);
        h.state.settings.vr.eye_resolution = EyeResolution::Fixed { width, height };
        found.extend(look_at(h, &format!("Eye {width}x{height}"), At::Page(Tab::Vr, &["vr_resolution"])));
    }
    if !cfg!(target_os = "macos") {
        reset(h);
        h.state.settings.vr.screen_width = sb4_settings::VR_SCREEN_WIDTH.1;
        h.state.settings.vr.screen_distance = sb4_settings::VR_SCREEN_DISTANCE.0;
        h.state.settings.vr.set_curve(ScreenCurve::AroundYou);
        found.extend(look_at(h, "Widest VR screen", At::Page(Tab::Vr, &[])));
    }

    // Every state of updating, on its screen and on Home.
    for name in [
        "uptodate", "norelease", "available", "changes", "checking", "updating", "done", "failed", "offline", "signin",
        "interrupted", "notcheckout", "copy",
    ] {
        reset(h);
        assert!(crate::updates::pretend(&mut h.state.updates, name));
        h.state.settings.updates.follow = sb4_settings::UpdateFollow::Nightly;
        found.extend(look_at(h, &format!("Update {name}"), At::Screen(Screen::Updates)));
        found.extend(look_at(h, &format!("Update {name}"), At::Screen(Screen::Home)));
    }
    // Each step of the build as the screen tells it, as the project's build tool heads them.
    for heading in [
        "==> [1/7] Recompiling the game's code (game/code)",
        "==> [2/7] HD texture pack (hd/pack)",
        "==> [3/7] Upscaler kits (hd/kits)",
        "==> [4/7] Building the launcher (target/release)",
        "==> [5/7] The programs' icons (launcher/icon.ico, game/app/icon.ico)",
        "==> [6/7] Building the game (game/target/release)",
        "==> [7/7] Gamepad motion, touchpad and vibration (SDL 3.2.28 beside the game)",
    ] {
        reset(h);
        crate::updates::pretend(&mut h.state.updates, "updating");
        if let crate::updates::Status::Updating { progress, .. } = &mut h.state.updates.status {
            progress.feed(&crate::updates::logic::parse_build_line(heading));
            progress.feed(&crate::updates::logic::parse_build_line("   Compiling sb4-launcher v0.1.0 (C:\\Users\\Someone\\Documents\\FaceShip\\launcher)"));
        }
        found.extend(look_at(h, heading, At::Screen(Screen::Updates)));
    }
    // The restart question after an update, and the one when closing during one.
    reset(h);
    crate::updates::pretend(&mut h.state.updates, "done");
    h.state.updates.restart_at = Some(h.time + 1000.0);
    found.extend(look_at(h, "Restarting", At::Screen(Screen::Updates)));
    reset(h);
    crate::updates::pretend(&mut h.state.updates, "updating");
    h.state.updates.ask_quit = true;
    found.extend(look_at(h, "Close during an update", At::Screen(Screen::Home)));

    // Game files that are not there, the game not built, the look being read.
    reset(h);
    h.state.settings.game.extracted_dir = Some(long_path(r"Game\extracted\SB4E01 (USA, revision 1)"));
    h.state.settings.game.disc_image = Some(long_path(r"Game\Disc images\SB4E01 (USA) (En,Fr,Es).wbfs"));
    h.state.settings.game.common_key = Some(long_path(r"Game\keys\common-key.bin"));
    h.state.refresh_checks();
    h.state.game_built = false;
    h.state.look_loading = true;
    crate::updates::pretend(&mut h.state.updates, "failed");
    found.extend(look_at(h, "Game files missing", At::Screen(Screen::Files)));
    found.extend(look_at(h, "Game files missing", At::Screen(Screen::Home)));

    // A disc image to extract the game from, the extraction going on, and a folder that lacks
    // a file of its disc.
    reset(h);
    let image = fake_rvz(&h.game);
    h.state.settings.game.disc_image = Some(image.clone());
    h.state.refresh_checks();
    assert!(h.state.checks.can_extract() && !h.state.checks.ready(), "{:?}", h.state.checks);
    found.extend(look_at(h, "Disc image to extract", At::Screen(Screen::Files)));
    found.extend(look_at(h, "Disc image to extract", At::Screen(Screen::Home)));
    h.state.extraction = Some(crate::extract::Job::pretend(image, long_path(r"FaceShip\game-files-2"), 1234, 3940));
    found.extend(look_at(h, "Extracting", At::Screen(Screen::Files)));
    h.state.updates.ask_quit = true;
    found.extend(look_at(h, "Close during an extraction", At::Screen(Screen::Files)));
    reset(h);
    h.state.settings.game.extracted_dir = Some(h.game.clone());
    h.state.files_scan = Some((
        h.game.clone(),
        Some("1 of the disc's 3940 files is missing or cut short, such as StageData/TimerSwitchingPlatformGalaxy/TimerSwitchingPlatformGalaxyUseResource.arc. Extract the game again.".into()),
    ));
    h.state.refresh_checks();
    assert!(!h.state.checks.ready(), "{:?}", h.state.checks);
    found.extend(look_at(h, "A file missing", At::Screen(Screen::Files)));
    found.extend(look_at(h, "A file missing", At::Screen(Screen::Home)));

    // Messages over the screens, with lines as long as they come.
    for (title, lines) in [
        (
            "The game stopped",
            vec![
                "thread 'main' panicked at game/app/src/main.rs:812:14: called `Result::unwrap()` on an `Err` value: Os { code: 5, kind: PermissionDenied, message: \"Access is denied.\" }".to_string(),
                "Exit code 101".to_string(),
                format!("Crash report: {}", long_path(r"AppData\Roaming\sb4-recomp\crashes\crash-20261214-213000.txt").display()),
                format!("Full log: {}", long_path(r"AppData\Roaming\sb4-recomp\game.log").display()),
            ],
        ),
        (
            "Couldn't start the game",
            vec![
                "The system cannot find the file specified. (os error 2)".to_string(),
                format!("Program: {}", long_path(r"target\release\sb4-game.exe").display()),
            ],
        ),
    ] {
        reset(h);
        h.state.show_modal(title, lines);
        found.extend(look_at(h, title, At::Screen(Screen::Home)));
    }
    // Each other version's files, with a program built for another: the plate and the screens that
    // say so, the question, a change under way, one that went through and one that failed; and the
    // Game page's language row, which has the languages of the version.
    for region in [sb4_settings::Region::Europe, sb4_settings::Region::Japan, sb4_settings::Region::Asia] {
        versions::make_files_of(&h.game, region);
        for state in ["mismatch", "asking", "running", "running-quick", "done", "failed"] {
            reset(h);
            h.state.settings.game.extracted_dir = Some(h.game.clone());
            h.state.refresh_checks_now();
            assert!(crate::updates::change::pretend(&mut h.state, state), "{state}");
            let name = format!("{region:?}, {state}");
            for screen in [Screen::Home, Screen::Files, Screen::Updates] {
                found.extend(look_at(h, &name, At::Screen(screen)));
            }
            if state == "running" {
                h.state.updates.ask_quit = true;
                found.extend(look_at(h, &format!("{name}, closing"), At::Screen(Screen::Home)));
            }
        }
        reset(h);
        h.state.settings.game.extracted_dir = Some(h.game.clone());
        h.state.refresh_checks_now();
        h.state.settings.play.language = sb4_settings::Language::German;
        found.extend(look_at(h, &format!("{region:?}'s languages"), At::Page(Tab::Game, &["language"])));
        // The save of the version, and where it comes from.
        found.extend(look_at(h, &format!("{region:?}'s save"), At::Screen(Screen::Files)));
    }
    versions::make_files_of(&h.game, sb4_settings::Region::NorthAmerica);
    // The longest toasts.
    for toast in [
        "That is Shoot, Tongue's input: choose another, or free it on the Controls page",
        "That was the fast-forward button: fast-forward is now unbound on the gamepad",
        "That folder lacks the game's font or button art; keeping the look already loaded",
        "There is no save folder yet: the game makes it when you start a file.",
    ] {
        reset(h);
        h.state.toast = Some((toast.to_string(), h.time + 1000.0));
        found.extend(look_at(h, "Toast", At::Screen(Screen::Home)));
    }
    reset(h);
    found
}

/// Lists `found` once per text and place in the code, with the sizes it happened at.
fn report(found: &[Short]) -> String {
    let mut seen: Vec<(String, String, String, f32, f32, Vec<String>, bool)> = Vec::new();
    for f in found {
        let key = (f.what.clone(), f.text.clone(), f.site.clone());
        match seen.iter_mut().find(|e| (e.0.clone(), e.1.clone(), e.2.clone()) == key) {
            Some(e) => {
                if f.needed - f.room > e.3 - e.4 {
                    e.3 = f.needed;
                    e.4 = f.room;
                }
                e.5.push(f.place.clone());
            }
            None => seen.push((key.0, key.1, key.2, f.needed, f.room, vec![f.place.clone()], f.allowed)),
        }
    }
    let mut out = String::new();
    for (what, text, site, needed, room, places, allowed) in seen {
        out.push_str(&format!(
            "{}{what}: {text:?} needs {needed:.0}, has {room:.0} ({site}); {} places, first {}\n",
            if allowed { "(allowed) " } else { "" },
            places.len(),
            places[0]
        ));
    }
    out
}

/// Every screen, page, list and state the sweeps reach, in `language`, at every window size:
/// what was not shown in full. `None` without the game's files to measure its font with.
fn sweep_in(language: sb4_settings::Language, folder: &str) -> Option<Vec<Short>> {
    let Some(game_files) = extracted_game() else {
        eprintln!("skipped: no extracted game in the checkout to measure the game's font with");
        return None;
    };
    LANGUAGE.with(|l| l.set(language));
    let game = crate::assets::tests::build_test_game(folder);
    let look = load(&game_files, &ThemeOverrides::default());
    let mut h = Harness::with_look(game, look, false);
    test_devices(&mut h.state);
    if sb4_look::ui::phone() {
        phone::in_an_app(&mut h);
    }
    reset(&mut h);
    // The save is looked for in the test folder only, never in this PC's own storage.
    h.state.saves.nand = Some(h.game.join("storage"));
    h.state.saves.dolphin_roots = Some(vec![h.game.join("dolphin")]);
    h.state.saves.own_game_only = true;
    h.theme.words().watch();
    let mut found = sweep_launcher(&mut h);
    found.extend(sweep_states(&mut h));
    if sb4_look::ui::phone() {
        found.extend(phone::sweep(&mut h));
    }
    if std::env::var_os("SB4_TEST_MISSED").is_some() {
        for text in h.theme.words().missed() {
            println!("missed: {text:?}");
        }
    }
    Some(found)
}

/// The launcher in French and Spanish: their words are longer than English's, and each must
/// still get its room.
#[test]
fn every_text_shows_in_full_in_french_and_spanish() {
    let mut failing = Vec::new();
    for (language, folder) in [(sb4_settings::Language::French, "fit-fr"), (sb4_settings::Language::Spanish, "fit-es")] {
        let Some(found) = sweep_in(language, folder) else { return };
        // The sweep drew the launcher's own words in the language, not in English.
        let said = |text: &str| sb4_look::words::say_in(language, text);
        for text in ["Update installed", "Close during an update?", "Keep Extracting", "Binding: Fast-forward", "Install the HD texture pack?", "HD texture pack not installed. Install makes it from your own game files."] {
            assert!(SEEN.with(|seen| seen.borrow().contains(&said(text))), "{language:?}: the sweep never drew {:?}", said(text));
        }
        println!("{language:?}:\n{}", report(&found));
        failing.extend(found.into_iter().filter(|f| !f.allowed).map(|f| Short { place: format!("{language:?}, {}", f.place), ..f }));
    }
    assert!(failing.is_empty(), "text not shown in full:\n{}", report(&failing));
}

#[test]
fn every_text_shows_in_full_at_every_window_size() {
    let Some(found) = sweep_in(sb4_settings::Language::English, "fit") else { return };
    // The sweep reached the states it sets up: a few of their texts, one per kind of state.
    for text in [
        "NVIDIA DLSS",
        "Your own size",
        "Screen mode",
        "1440 x 1600  (Valve Index, HTC Vive Pro)",
        "R Stick Click",
        "Gamepad (PlayStation)",
        "Gamepad (Nintendo Switch)",
        "Binding: Shoot, Tongue",
        "Binding: Fast-forward",
        "Update installed",
        "Close during an update?",
        "The game stopped",
        "That is Shoot, Tongue's input: choose another, or free it on the Controls page",
        "Folder not found",
        "Extracting the game from your disc image: 1234 of 3940 files",
        "Close during an extraction?",
        "Keep Extracting",
        "HD texture pack not installed. Install makes it from your own game files.",
        "Install the HD texture pack?",
        "Uninstall the HD texture pack?",
        "HD Pack",
        "Build the game for the European version?",
        "Game built for another version: Play changes it",
        "Change Version",
        "GameBanana Page",
        "Starlight Remix",
        "Close while the game is built?",
        "This version of the game has one language.",
    ] {
        assert!(SEEN.with(|seen| seen.borrow().contains(text)), "the sweep never drew {text:?}");
    }
    let failing: Vec<Short> = found.iter().filter(|f| !f.allowed).cloned().collect();
    println!("{}", report(&found));
    assert!(failing.is_empty(), "text not shown in full:\n{}", report(&failing));
}
