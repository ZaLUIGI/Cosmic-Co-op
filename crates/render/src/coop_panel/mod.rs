//! The basics of online play drawn over the game: the player list (held with its key), the
//! chat, the party's screens and the short notices, all in the settings menu's look. The game says who is in the session with [`set_players`] and what to tell with
//! [`notice`] and [`chat_line`], and takes what the player typed with [`take_typed`] and the
//! list's buttons with [`take_request`]. The overlay draws all of it on one egui page, over the
//! name tags and the power-up bar and under the settings menu; the window gives the keys and the
//! mouse to the chat and the list.

mod chat;
mod list;
mod look;
mod map;
mod notices;
mod party;
mod party_board;
mod party_clock;
mod party_hud;
mod party_list;
#[cfg(test)]
mod pictures;
mod scoreboard;
#[cfg(test)]
mod shots;

pub use map::{MapHead, Places, points, set_heads, want_points};
pub use party::{PartyChoices, PartyCommand, PartyPhase, PartyPlayer, PartyReturns, PartyRole, PartyView, party_standing, set_party};

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use egui::{Color32, FontId, Galley, Painter, Pos2, Rect, TexturesDelta, Vec2, pos2, vec2};
use sb4_settings::Portrait;

use crate::coop_page::Room;
use crate::faces::Faces;
use crate::painter::Page;
use crate::window::set_clipboard;

pub use scoreboard::Racer;

/// The most bytes a line of chat holds (the network's own limit).
pub const CHAT_MAX: usize = 160;

/// The layout's height in points: the game's own screen height.
const HEIGHT: f32 = 456.0;
const UNIT_UV: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(1.0, 1.0) };

/// A player of the session, as the list shows them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub id: u8,
    pub name: String,
    pub face: Portrait,
    /// Where they are: a stage, "in the menus".
    pub place: String,
    pub ping: Option<u16>,
    pub you: bool,
    pub host: bool,
    pub can_warp: bool,
    pub can_spectate: bool,
    /// The camera follows them now.
    pub watched: bool,
    /// What follows the name in a party: the role and the points.
    pub standing: String,
}

/// What a press on the list's buttons asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Warp(u8),
    /// Watch them, or stop watching them when they are the one watched.
    Spectate(u8),
    Party(PartyCommand),
    /// The room code goes on the clipboard: done here, on the window's thread.
    CopyRoom,
}

struct State {
    players: Vec<Player>,
    rules: String,
    race: Vec<Racer>,
    notices: notices::Notices,
    chat: chat::Chat,
    list: list::List,
    typed: Option<String>,
    request: Option<Request>,
    /// The party, when the session is one: how it stands, when the game said so, and when its result came up.
    party: Option<(PartyView, Instant, Option<Instant>)>,
    /// The mouse on the picture, -1 to 1 across and down.
    pointer: Option<[f32; 2]>,
}

static STATE: Mutex<State> = Mutex::new(State {
    players: Vec::new(),
    rules: String::new(),
    race: Vec::new(),
    notices: notices::Notices::new(),
    chat: chat::Chat::new(),
    list: list::List::new(),
    typed: None,
    request: None,
    party: None,
    pointer: None,
});
static IN_SESSION: AtomicBool = AtomicBool::new(false);
static FOLLOWS_HOST: AtomicBool = AtomicBool::new(false);
static CHAT_OPEN: AtomicBool = AtomicBool::new(false);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Who is in the session now, and its rules in a few words. Call it each frame or when it
/// changes while a session runs; an empty list says there is none, and shuts the chat and the list.
pub fn set_players(players: Vec<Player>, rules: String) {
    let mut state = state();
    let session = !players.is_empty();
    if !session {
        state.chat.close();
        state.list.held = false;
        state.list.room = Room::None;
        state.race.clear();
        state.party = None;
        CHAT_OPEN.store(false, Ordering::Relaxed);
    }
    IN_SESSION.store(session, Ordering::Relaxed);
    state.players = players;
    state.rules = rules;
}

/// How the host's room code stands, for the list.
pub fn set_room(room: Room) {
    state().list.room = room;
}

/// Who races for stars, in any order, or nobody when there is no race to show.
pub fn set_race(race: Vec<Racer>) {
    state().race = race;
}

/// Tells the player something for five seconds; six at most are shown.
pub fn notice(text: &str) {
    state().notices.push(text, Instant::now());
}

/// A line of chat said by `name`, whose colour is `colour`.
pub fn chat_line(name: &str, colour: [u8; 3], text: &str) {
    let line = chat::Line { name: name.to_owned(), colour, text: text.to_owned(), at: Instant::now() };
    state().chat.say(line);
}

/// A line of chat the player sent since this was last called. It is not shown until the game
/// says it with [`chat_line`].
pub fn take_typed() -> Option<String> {
    state().typed.take()
}

/// The list's button the player pressed since this was last called.
pub fn take_request() -> Option<Request> {
    state().request.take()
}

pub fn chat_open() -> bool {
    CHAT_OPEN.load(Ordering::Relaxed)
}

pub(crate) fn in_session() -> bool {
    IN_SESSION.load(Ordering::Relaxed)
}

/// Whether the host decides how the stages are played, for the settings menu.
pub fn set_follows_host(follows: bool) {
    FOLLOWS_HOST.store(follows, Ordering::Relaxed);
}

pub(crate) fn online() -> sb4_look::settings::Online {
    sb4_look::settings::Online { follows_host: FOLLOWS_HOST.load(Ordering::Relaxed) }
}

/// There is something to lay out: a session, or notices still on show.
pub(crate) fn any() -> bool {
    in_session() || map::busy() || !state().notices.alive(Instant::now()).is_empty()
}

/// What the window does with a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyUse {
    /// The game and the menus hear it.
    Pass,
    /// The chat box takes it.
    Typed,
    /// It opens the chat box.
    Open,
    /// It is the chat's key going down again while held: nobody hears it.
    Hold,
}

/// `free`: there is a session and no menu is open; `chat_key`: the key is the chat's.
pub(crate) fn key_use(chat_open: bool, free: bool, chat_key: bool, down: bool, repeat: bool) -> KeyUse {
    match (chat_open, free && chat_key && down, repeat) {
        (true, _, _) => KeyUse::Typed,
        (false, true, false) => KeyUse::Open,
        (false, true, true) => KeyUse::Hold,
        _ => KeyUse::Pass,
    }
}

pub(crate) fn open_chat() {
    state().chat.open(Instant::now());
    CHAT_OPEN.store(true, Ordering::Relaxed);
}

pub(crate) fn close_chat() {
    state().chat.close();
    CHAT_OPEN.store(false, Ordering::Relaxed);
}

/// What was typed, pressed or pasted while the chat box is open.
pub(crate) fn chat_event(event: &egui::Event) {
    let mut state = state();
    if !state.chat.open {
        return;
    }
    if let Some(text) = state.chat.event(event, Instant::now()) {
        state.typed = Some(text);
    }
    CHAT_OPEN.store(state.chat.open, Ordering::Relaxed);
}

/// The list's key is held, or let go.
pub(crate) fn set_list_held(held: bool) {
    let mut state = state();
    state.list.held = held && in_session();
    if !state.list.held {
        state.list.open = None;
        state.list.dragging = None;
    }
}

pub(crate) fn list_held() -> bool {
    state().list.held
}

/// The mouse is at `at` on the picture (-1 to 1 across and down), or off it.
pub(crate) fn pointer(at: Option<[f32; 2]>) {
    let mut state = state();
    state.pointer = at;
    if let (Some(slider), Some(at)) = (state.list.dragging, at) {
        let rect = state.list.sliders.iter().find(|(_, s)| *s == slider).map(|(rect, _)| *rect);
        if let Some(rect) = rect {
            state.request = Some(state.list.slid(slider, rect, at));
        }
    }
}

/// A mouse button went up: whatever was being slid is let go.
pub(crate) fn release() {
    state().list.dragging = None;
}

/// A mouse button went down. While the list is held it takes the click, and a left click on one of
/// its buttons is a request. Whether the game is to hear nothing of it.
pub(crate) fn click(left: bool) -> bool {
    let mut state = state();
    if !state.list.held {
        return false;
    }
    if let (true, Some(at)) = (left, state.pointer) {
        press(&mut state, at);
    }
    true
}

/// A left click at `at` while the list is held: a slider takes hold, a drop-down opens or closes, a button is a request.
fn press(state: &mut State, at: [f32; 2]) {
    if let Some((slider, rect)) = state.list.slider_at(at) {
        state.list.dragging = Some(slider);
        state.list.open = None;
        state.request = Some(state.list.slid(slider, rect, at));
    } else if let Some(combo) = state.list.toggle_at(at) {
        state.list.open = if state.list.open == Some(combo) { None } else { Some(combo) };
    } else {
        let hit = state.list.hit(at);
        if hit.is_some() || !state.list.in_popup(at) {
            state.list.open = None;
        }
        if let (Some(Request::CopyRoom), Room::Code(code)) = (hit, &state.list.room) {
            set_clipboard(code);
            return;
        }
        state.request = hit.or(state.request);
    }
}

/// What a layout is made of: the painter and the font that makes a line of a given height.
pub(super) struct Ink<'a> {
    painter: &'a Painter,
    /// egui's em over its line's height, for the font.
    em: f32,
}

impl<'a> Ink<'a> {
    fn new(painter: &'a Painter, ctx: &'a egui::Context) -> Ink<'a> {
        const PROBE: f32 = 32.0;
        let line = ctx.fonts(|f| f.row_height(&FontId::proportional(PROBE)));
        Ink { painter, em: PROBE / line }
    }

    /// The font whose lines are `height` tall (egui's size is the em's).
    fn font(&self, height: f32) -> FontId {
        FontId::proportional(height * self.em)
    }

    fn layout(&self, text: &str, height: f32, colour: Color32) -> Arc<Galley> {
        self.painter.layout_no_wrap(text.to_owned(), self.font(height), colour)
    }

    fn wrapped(&self, text: &str, height: f32, colour: Color32, wrap: f32) -> Arc<Galley> {
        self.painter.layout(text.to_owned(), self.font(height), colour, wrap)
    }

    fn width(&self, text: &str, height: f32) -> f32 {
        self.layout(text, height, Color32::WHITE).size().x
    }
}

/// `colour` with `alpha`, made of premultiplied parts: egui's own reading of see-through colours
/// makes them brighter than the game's kind of blending does.
pub(super) fn see_through(colour: [u8; 3], alpha: u8) -> Color32 {
    let part = |c: u8| ((u32::from(c) * u32::from(alpha) + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(part(colour[0]), part(colour[1]), part(colour[2]), alpha)
}

/// The panels' scale: what the settings menu has at this picture height, in the layout's points.
fn ui_scale(picture_height: f32) -> f32 {
    (picture_height / 720.0).clamp(0.7, 2.5) * HEIGHT / picture_height
}

/// A point of the picture (-1 to 1 across and down) on a layout, in its points.
fn point(at: [f32; 2], layout: Vec2) -> Pos2 {
    pos2((at[0] + 1.0) / 2.0 * layout.x, (at[1] + 1.0) / 2.0 * layout.y)
}

/// Runs one egui frame of `ui` on a layout `layout` points big, at `pixels_per_point` of a screen pixel to each.
fn run_egui(
    ctx: &egui::Context,
    max_texture_side: usize,
    time: f64,
    layout: Vec2,
    pixels_per_point: f32,
    events: Vec<egui::Event>,
    ui: impl FnMut(&egui::Context),
) -> egui::FullOutput {
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, layout)),
        max_texture_side: Some(max_texture_side),
        time: Some(time),
        focused: true,
        events,
        ..Default::default()
    };
    input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(pixels_per_point.max(0.25));
    ctx.run(input, ui)
}

/// Lays the parts out and paints them.
pub(crate) struct CoopPanel {
    ctx: egui::Context,
    /// The most pixels on a side the GPU takes of a picture.
    max_texture_side: usize,
    /// What egui made of its pictures, not yet given to the renderer.
    textures: TexturesDelta,
    start: Instant,
    look: look::Look,
    /// Read once, when they are first drawn.
    faces: Option<Faces>,
    hud: party_hud::Hud,
}

impl CoopPanel {
    /// `max_texture_side` is the most pixels on a side the GPU takes of a picture.
    pub fn new(max_texture_side: usize) -> CoopPanel {
        let ctx = egui::Context::default();
        if let Some(font) = crate::name_tags::FONTS.iter().find_map(|path| std::fs::read(path).ok()) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert("coop".into(), egui::FontData::from_owned(font));
            fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "coop".into());
            ctx.set_fonts(fonts);
        }
        // A first frame tells egui how big a picture may be, which the look checks its pictures against.
        let mut first = run_egui(&ctx, max_texture_side, 0.0, vec2(HEIGHT, HEIGHT), 1.0, Vec::new(), |_| {});
        let textures = std::mem::take(&mut first.textures_delta);
        CoopPanel {
            ctx,
            max_texture_side,
            textures,
            start: Instant::now(),
            look: look::Look::Unread,
            faces: None,
            hud: party_hud::Hud::default(),
        }
    }

    /// The page to show now on a picture `size` pixels big (`files` is the game's `files` folder),
    /// and what changed of its pictures.
    pub fn page(&mut self, files: &Path, size: [f32; 2]) -> (Option<Page>, TexturesDelta) {
        let now = Instant::now();
        map::load(files);
        self.look.start(&self.ctx, files);
        let heads = map::heads();
        let mut state = state();
        let notes = state.notices.alive(now);
        let list = state.list.held && !state.players.is_empty();
        let chat = in_session() && (state.chat.open || !state.chat.is_empty());
        let race = !state.race.is_empty();
        let party = state.party.as_ref().is_some_and(|(view, _, _)| view.phase != PartyPhase::Off);
        if size[0] < 1.0 || size[1] < 1.0 || !(list || chat || race || party || !notes.is_empty() || !heads.is_empty()) {
            return (None, std::mem::take(&mut self.textures));
        }
        if (list || race || party || !heads.is_empty()) && self.faces.is_none() {
            self.faces = Some(Faces::load(&self.ctx, files));
        }
        let layout = vec2(HEIGHT * size[0] / size[1], HEIGHT);
        let mut events = Vec::new();
        if list {
            events.push(match state.pointer {
                Some(at) => egui::Event::PointerMoved(point(at, layout)),
                None => egui::Event::PointerGone,
            });
        }
        let covered = list || crate::pause_button::menu_is_up();
        let time = self.start.elapsed().as_secs_f64();
        let scale = ui_scale(size[1]);
        let mut output = {
            let CoopPanel { ctx, look, faces, hud, max_texture_side, .. } = &mut *self;
            let none = Faces::default();
            let faces = faces.as_ref().unwrap_or(&none);
            let theme = look.theme();
            run_egui(ctx, *max_texture_side, time, layout, size[1] / HEIGHT, events, |ctx| {
                let painter = ctx.layer_painter(egui::LayerId::background());
                let ink = Ink::new(&painter, ctx);
                let state = &mut *state;
                if let (Some((view, set, ended)), Some(theme)) = (&state.party, theme) {
                    let left_ms = view.left_ms.saturating_sub(now.saturating_duration_since(*set).as_millis() as u32);
                    let ended = ended.map(|at| now.saturating_duration_since(at));
                    let frame = party_hud::Frame { view, left_ms, ended, covered, layout };
                    hud.draw(ctx, &look::cx(theme, scale, time), &frame, faces);
                }
                map::draw(&ink, &heads, layout, faces);
                if let Some(theme) = theme {
                    theme.as_written(|| notices::draw(&painter, &look::cx(theme, scale, time), &notes, layout.x));
                    scoreboard::draw(ctx, &look::cx(theme, scale, time), &state.race, layout, faces);
                }
                if let (true, Some(theme)) = (chat, theme) {
                    let (cx, pixel) = (look::cx(theme, scale, time), HEIGHT / size[1]);
                    theme.as_written(|| chat::draw(&ink, &cx, &mut state.chat, now, layout, pixel));
                }
                if let (true, Some(theme)) = (list, theme) {
                    let party = state.party.as_ref().map(|(view, _, _)| view);
                    state.list.draw(ctx, theme, scale, time, &state.players, &state.rules, layout, faces, party);
                }
            })
        };
        let mut textures = std::mem::take(&mut self.textures);
        textures.append(std::mem::take(&mut output.textures_delta));
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        (Some(Page { primitives: Arc::new(primitives), size: layout.into(), whole: false, patches: Vec::new() }), textures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The state is shared: one test at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    /// The part of the page that was drawn, in the layout's points.
    fn bounds(page: &Page) -> Rect {
        let mut bounds = Rect::NOTHING;
        for primitive in page.primitives.iter() {
            if let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive {
                bounds = bounds.union(mesh.calc_bounds());
            }
        }
        bounds
    }

    fn player(id: u8, name: &str) -> Player {
        Player { id, name: name.into(), place: "Starship (1)".into(), ping: Some(40), ..Player::default() }
    }

    #[test]
    fn keys_go_to_the_chat_only_when_it_is_open_or_its_key_goes_down_in_a_session() {
        use KeyUse::*;
        assert_eq!(key_use(false, true, true, true, false), Open);
        assert_eq!(key_use(false, true, true, true, true), Hold);
        assert_eq!(key_use(false, true, true, false, false), Pass, "its release goes on");
        assert_eq!(key_use(false, false, true, true, false), Pass, "no session, or a menu is open");
        assert_eq!(key_use(false, true, false, true, false), Pass);
        for (down, repeat) in [(true, false), (false, false), (true, true)] {
            assert_eq!(key_use(true, true, true, down, repeat), Typed);
            assert_eq!(key_use(true, false, false, down, repeat), Typed, "a menu does not take it from the box");
        }
    }

    /// A panel whose look is read from a test game; the game's folder is removed with the guard.
    struct Stage {
        panel: CoopPanel,
        root: std::path::PathBuf,
    }

    impl Stage {
        fn new(name: &str) -> Stage {
            let root = sb4_look::assets::tests::build_test_game(&format!("coop-panel-{name}"));
            let mut panel = CoopPanel::new(8192);
            panel.look.start(&panel.ctx, &root.join("files"));
            let waited = Instant::now();
            while panel.look.theme().is_none() && waited.elapsed() < Duration::from_secs(60) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(panel.look.theme().is_some(), "the test game's look is read");
            Stage { panel, root }
        }

        fn page(&mut self) -> Page {
            self.panel.page(&self.root.join("files"), [1280.0, 720.0]).0.expect("something to show")
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn at(page: &Page, point: Pos2) -> [f32; 2] {
        [point.x / page.size[0] * 2.0 - 1.0, point.y / page.size[1] * 2.0 - 1.0]
    }

    #[test]
    fn the_list_hangs_from_the_top_in_the_middle_and_its_buttons_are_found() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let mut stage = Stage::new("list");
        let mut me = player(0, "Me");
        me.you = true;
        let mut bob = player(1, "Bob");
        bob.can_warp = true;
        set_players(vec![me, bob], "Co-op, stars shared, bumping bounce".into());
        set_list_held(true);
        let page = stage.page();
        let bounds = bounds(&page);
        let top = list::TOP * ui_scale(720.0);
        assert!((bounds.center().x - page.size[0] / 2.0).abs() < 2.0, "{bounds:?}");
        assert!((bounds.top() - top).abs() < 3.0, "{bounds:?}");
        let state = state();
        assert_eq!(state.list.buttons.len(), 1, "only Warp can be pressed");
        let at = at(&page, state.list.buttons[0].0.center());
        assert_eq!(state.list.hit(at), Some(Request::Warp(1)));
        assert_eq!(state.list.hit([0.0, -0.99]), None);
        drop(state);
        set_players(Vec::new(), String::new());
        assert!(stage.panel.page(&stage.root.join("files"), [1280.0, 720.0]).0.is_none());
    }

    #[test]
    fn a_press_on_a_time_slider_asks_for_the_time_under_the_pointer() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let mut stage = Stage::new("slider");
        set_players(vec![player(0, "Me")], String::new());
        set_party(Some(PartyView {
            phase: PartyPhase::Lobby,
            host: true,
            choices: PartyChoices { hide_secs: 30, seek_secs: 120, ..PartyChoices::default() },
            ..PartyView::default()
        }));
        set_list_held(true);
        let page = stage.page();
        let track = state().list.sliders[0].0;
        pointer(Some(at(&page, track.center())));
        assert!(click(true));
        assert_eq!(take_request(), Some(Request::Party(PartyCommand::HideTime(65))));
        pointer(Some(at(&page, pos2(track.right() + 40.0, track.center().y))));
        assert_eq!(take_request(), Some(Request::Party(PartyCommand::HideTime(120))), "dragging past the end gives the end");
        release();
        pointer(Some(at(&page, pos2(track.left(), track.center().y))));
        assert_eq!(take_request(), None, "a let go slider does not follow");
        set_party(None);
        set_players(Vec::new(), String::new());
    }

    #[test]
    fn a_click_while_the_list_is_held_is_kept_from_the_game() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        set_players(vec![player(0, "Me")], String::new());
        set_list_held(false);
        assert!(!click(true));
        set_list_held(true);
        assert!(click(false));
        set_players(Vec::new(), String::new());
        assert!(!click(true), "the session is over");
    }
}
