//! The title's Host Co-op and Join Co-op pages.

use egui::{Event, Id, Sense, Ui};
use sb4_look::page;
use sb4_look::ui::theme::Face;
use sb4_look::ui::widgets::{self, Kind, Rows};
use sb4_look::ui::{Cx, Sfx, color, phone};
use sb4_saves::Profile;
use sb4_settings::{
    CoopNext, CoopSettings, CoopStars, CoopTouching, PARTY_HIDE_SECS, PARTY_HIDE_STEP, PARTY_SEEK_SECS, PARTY_SEEK_STEP, Portrait,
};

use crate::menu_page::{Contents, Field, Form, PageFrame, button};
use crate::window::set_clipboard;

const LEAST_PLAYERS: i32 = 2;
const MOST_PLAYERS: i32 = 16;
const NAME: Field = Field { label: "Your name", hint: "Type your name", most: 23, takes: |_| true };
const PORT: Field = Field { label: "Port", hint: "27051", most: 5, takes: |letter| letter.is_ascii_digit() };
const ADDRESS: Field = Field { label: "Room code", hint: "Room code", most: 63, takes: |letter| !letter.is_whitespace() };

const ADDRESS_ROW: usize = 1;
/// The row of the button that hosts or joins.
const fn main_row(tab: Tab, party: bool) -> usize {
    match tab {
        Tab::Host if party => 11,
        Tab::Host => 8,
        Tab::Join => 3,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Host,
    Join,
}

const PAGES: [&str; 2] = ["Host Co-op", "Join Co-op"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Offline,
    Hosting,
    Joining,
    Connected,
    Failed,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Offline => "Offline",
            Mode::Hosting => "Hosting",
            Mode::Joining => "Joining",
            Mode::Connected => "Connected",
            Mode::Failed => "Not connected",
        }
    }
}

/// How a host's room code stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Room {
    #[default]
    None,
    Asked,
    Code(String),
    Missing,
}

/// Someone in the session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub name: String,
    pub face: Portrait,
}

/// A game on the room server's public list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PublicGame {
    pub code: String,
    /// The host's name, and where they are.
    pub name: String,
    pub place: String,
    pub players: u8,
    pub most: u8,
    pub full: bool,
    pub mods: Vec<String>,
    pub same_version: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum PublicGames {
    #[default]
    Looking,
    Unreachable,
    Listed(Vec<PublicGame>),
}

/// How the session is doing.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub mode: Mode,
    pub message: String,
    /// Everyone in it, ourselves first.
    pub players: Vec<Member>,
    pub room: Room,
    /// What the Join page offers while there is no session.
    pub public: PublicGames,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Host,
    Join,
    /// Into the game, with the session there is.
    Play,
    Leave,
    Close,
}

pub struct CoopPage {
    frame: PageFrame,
    tab: Tab,
    port: String,
    saves: Vec<Profile>,
    /// The id of the save to play on.
    pub save: String,
}

impl CoopPage {
    /// `saves` has the one to play on first.
    pub fn new(tab: Tab, settings: &CoopSettings, saves: Vec<Profile>) -> CoopPage {
        // The first thing still to be typed, or else the main button.
        let row = match tab {
            _ if settings.name.is_empty() => 0,
            Tab::Join if settings.address.trim().is_empty() => ADDRESS_ROW,
            _ => main_row(tab, settings.party),
        };
        let save = saves.first().map(|save| save.id.clone()).unwrap_or_default();
        CoopPage { frame: PageFrame::new(tab as usize, row), tab, port: settings.port.to_string(), saves, save }
    }

    pub fn joins(&self) -> bool {
        self.tab == Tab::Join
    }

    /// One frame. `typed` is what the keyboard typed, and `clipboard` is asked for what to paste.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        cx: &Cx,
        typed: &[Event],
        settings: &mut CoopSettings,
        status: &Status,
        clipboard: impl Fn() -> Option<String>,
    ) -> Option<Action> {
        let CoopPage { frame, tab, port, saves, save } = self;
        let live = matches!(status.mode, Mode::Hosting | Mode::Joining | Mode::Connected);
        let joined = matches!(status.mode, Mode::Joining | Mode::Connected);
        let mut action = None;
        let contents = Contents { pages: &PAGES, open: *tab as usize, foot: status.mode.label() };
        let left = frame.show(ctx, cx, &contents, |ui, rows| {
            let mut form = Form { typed, go_to: None };
            rows.heading(ui, cx, "You");
            form.text(ui, cx, rows, &NAME, &mut settings.name);
            // Someone who joins plays on the host's save.
            if *tab == Tab::Host && !joined {
                save_row(ui, cx, rows, saves, save);
            }
            rows.heading(ui, cx, "Session");
            action = match tab {
                Tab::Host if joined => {
                    rows.note(ui, cx, "The host decides how this game is played.", color::DIM);
                    None
                }
                Tab::Host => host_rows(ui, cx, rows, &mut form, settings, port, live, &status.room),
                Tab::Join => join_rows(ui, cx, rows, &mut form, settings, live, &status.public, &clipboard),
            };
            let leave = if status.mode == Mode::Hosting { "Stop hosting" } else { "Disconnect" };
            if live && button(ui, cx, rows, leave, Kind::Normal, true) {
                action = Some(Action::Leave);
            }
            if !status.message.is_empty() {
                rows.note(ui, cx, &status.message, color::TEXT);
            }
            player_rows(ui, cx, rows, &status.players);
            form.go_to
        });
        match frame.page() {
            Some(0) => *tab = Tab::Host,
            Some(1) => *tab = Tab::Join,
            _ => {}
        }
        if left { Some(Action::Close) } else { action }
    }
}

fn save_row(ui: &Ui, cx: &Cx, rows: &mut Rows, saves: &[Profile], chosen: &mut String) {
    let at = saves.iter().position(|save| save.id == *chosen).unwrap_or(0);
    let Some(save) = saves.get(at) else { return };
    let control = rows.labeled(ui, cx, "Save", true);
    let name = cx.theme.fit_unknown(Face::Body, &save.name, widgets::TEXT * cx.s, control.width() - 3.0 * control.height());
    let by = widgets::stepper(ui, cx, control, Id::new("save"), &name, saves.len() > 1) + page::key_step(rows.keys());
    let to = (at as i32 + by).rem_euclid(saves.len() as i32) as usize;
    chosen.clone_from(&saves[to].id);
}

fn host_rows(ui: &Ui, cx: &Cx, rows: &mut Rows, form: &mut Form, settings: &mut CoopSettings, port: &mut String, live: bool, room: &Room) -> Option<Action> {
    let control = rows.labeled(ui, cx, "Most players", !live);
    let by = widgets::stepper(ui, cx, control, Id::new("players"), &settings.players.to_string(), !live) + page::key_step(rows.keys());
    form.text(ui, cx, rows, &PORT, port);
    if live {
        *port = settings.port.to_string();
    } else {
        settings.players = (i32::from(settings.players) + by).clamp(LEAST_PLAYERS, MOST_PLAYERS) as u8;
        settings.port = port.parse().ok().filter(|&port| port > 0).unwrap_or(settings.port);
    }
    party_rows(ui, cx, rows, settings, !live);
    rule_rows(ui, cx, rows, settings, !live);
    page::switch_row(ui, cx, rows, "Show in public list", "coop_public", &mut settings.public);
    if settings.public {
        rows.note(ui, cx, "Everyone sees this game on the Join page and in our Discord, and can join it.", color::DIM);
    }
    let go = button(ui, cx, rows, if live { "Play" } else { "Host" }, Kind::Primary, true);
    room_rows(ui, cx, rows, room);
    go.then_some(if live { Action::Play } else { Action::Host })
}

fn room_rows(ui: &Ui, cx: &Cx, rows: &mut Rows, room: &Room) {
    match room {
        Room::None if phone() => rows.note(ui, cx, "You get a room code to give to your friends: touch the players button in the game to see it.", color::DIM),
        Room::None => rows.note(ui, cx, "You get a room code to give to your friends: hold Tab in the game to see it.", color::DIM),
        Room::Asked => rows.note(ui, cx, "Getting a room code...", color::DIM),
        Room::Missing => rows.note(ui, cx, "Couldn't get a room code. Check your internet.", color::TEXT),
        Room::Code(code) => {
            if button(ui, cx, rows, &format!("Copy room code: {code}"), Kind::Normal, true) {
                set_clipboard(code);
            }
            rows.note(ui, cx, "Give this code to your friends.", color::DIM);
        }
    }
}

/// Plain co-op or Hide and Seek, and what Hide and Seek is played by.
fn party_rows(ui: &Ui, cx: &Cx, rows: &mut Rows, settings: &mut CoopSettings, enabled: bool) {
    let modes = ["Co-op", "Hide and Seek"];
    if let Some(at) = page::choice_row(ui, cx, rows, "Mode", "coop_mode", &modes, Some(usize::from(settings.party)), enabled) {
        settings.party = at == 1;
    }
    if !settings.party {
        return;
    }
    let next = CoopNext::ALL.map(CoopNext::label);
    let current = CoopNext::ALL.iter().position(|&next| next == settings.party_next);
    if let Some(at) = page::choice_row(ui, cx, rows, "Next seeker", "coop_next", &next, current, enabled) {
        settings.party_next = CoopNext::ALL[at];
    }
    settings.party_hide_secs = seconds_row(ui, cx, rows, "Hide time", "coop_hide", settings.party_hide_secs, PARTY_HIDE_SECS, PARTY_HIDE_STEP, enabled);
    settings.party_seek_secs = seconds_row(ui, cx, rows, "Seek time", "coop_seek", settings.party_seek_secs, PARTY_SEEK_SECS, PARTY_SEEK_STEP, enabled);
}

/// How the hide and seek times are worded: seconds, or minutes and seconds from a minute on.
pub fn seconds_text(secs: u16) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

#[allow(clippy::too_many_arguments)]
fn seconds_row(ui: &Ui, cx: &Cx, rows: &mut Rows, label: &str, id: &str, secs: u16, range: std::ops::RangeInclusive<u16>, step: u16, enabled: bool) -> u16 {
    let control = rows.labeled(ui, cx, label, enabled);
    let by = widgets::stepper(ui, cx, control, Id::new(id), &seconds_text(secs), enabled) + page::key_step(rows.keys());
    (i32::from(secs) + by * i32::from(step)).clamp(i32::from(*range.start()), i32::from(*range.end())) as u16
}

/// The session's rules, which only the host chooses and which stay as they are while it runs.
fn rule_rows(ui: &Ui, cx: &Cx, rows: &mut Rows, settings: &mut CoopSettings, enabled: bool) {
    let touching = CoopTouching::ALL.map(CoopTouching::label);
    let current = CoopTouching::ALL.iter().position(|&touching| touching == settings.touching);
    if let Some(at) = page::choice_row(ui, cx, rows, "Bumping", "coop_bumping", &touching, current, enabled) {
        settings.touching = CoopTouching::ALL[at];
    }
    let stars = CoopStars::ALL.map(CoopStars::label);
    let current = CoopStars::ALL.iter().position(|&stars| stars == settings.stars);
    if let Some(at) = page::choice_row(ui, cx, rows, "Stars", "coop_stars", &stars, current, enabled) {
        settings.stars = CoopStars::ALL[at];
    }
}

fn join_rows(
    ui: &Ui,
    cx: &Cx,
    rows: &mut Rows,
    form: &mut Form,
    settings: &mut CoopSettings,
    live: bool,
    public: &PublicGames,
    clipboard: &impl Fn() -> Option<String>,
) -> Option<Action> {
    form.text(ui, cx, rows, &ADDRESS, &mut settings.address);
    if button(ui, cx, rows, "Paste", Kind::Normal, true)
        && let Some(text) = clipboard()
    {
        settings.address = text.trim().chars().take(ADDRESS.most).collect();
    }
    let ready = live || !settings.address.trim().is_empty();
    let go = button(ui, cx, rows, if live { "Play" } else { "Join" }, Kind::Primary, ready);
    rows.note(ui, cx, "Type the room code your friend gave you. An IP address and port work too.", color::DIM);
    let picked = !live && public_rows(ui, cx, rows, settings, public);
    (go || picked).then_some(if live { Action::Play } else { Action::Join })
}

/// The public games: one press puts a game's code above, another joins it. Says when to join.
fn public_rows(ui: &Ui, cx: &Cx, rows: &mut Rows, settings: &mut CoopSettings, public: &PublicGames) -> bool {
    rows.heading(ui, cx, "Public games");
    let games = match public {
        PublicGames::Looking => {
            rows.note(ui, cx, "Looking for public games...", color::DIM);
            return false;
        }
        PublicGames::Unreachable => {
            rows.note(ui, cx, "Couldn't load the public games. Check your internet.", color::TEXT);
            return false;
        }
        PublicGames::Listed(games) => games,
    };
    if games.is_empty() {
        rows.note(ui, cx, "No public games right now.", color::DIM);
    }
    let mut join = false;
    for game in games {
        let picked = settings.address.trim().eq_ignore_ascii_case(&game.code);
        if !game_row(ui, cx, rows, game, picked) {
            continue;
        }
        if picked {
            join = game.same_version && !game.full;
        } else {
            settings.address.clone_from(&game.code);
        }
    }
    let Some(game) = games.iter().find(|game| settings.address.trim().eq_ignore_ascii_case(&game.code)) else { return join };
    if !game.same_version {
        rows.note(ui, cx, "That game is on another version of Cosmic Co-op. You both need the same one to play together.", color::WARN);
        return join;
    }
    if !game.mods.is_empty() {
        rows.note(ui, cx, &format!("Playing with mods: {}. Turn the same mods on to see the same game.", game.mods.join(", ")), color::WARN);
    }
    rows.note(ui, cx, if game.full { "That game is full." } else { "Pick it again to join." }, color::DIM);
    join
}

/// The host and their mods, where they are, and how many play.
fn game_row(ui: &Ui, cx: &Cx, rows: &mut Rows, game: &PublicGame, picked: bool) -> bool {
    let row = rows.row(ui, cx, 34.0);
    let size = widgets::TEXT * cx.s;
    let gap = 8.0 * cx.s;
    let count = if game.same_version { format!("{}/{}{}", game.players, game.most, if game.full { " full" } else { "" }) } else { "Other version".into() };
    let count_left = row.right() - cx.theme.measure(Face::Body, &count, size) - 2.0 * gap;
    let split = row.left() + row.width() * 0.4;
    let fitted = |text: &str, width: f32| cx.theme.fit_unknown(Face::Body, text, size, width.max(1.0));

    let name = fitted(&game.name, split - row.left() - 2.0 * gap);
    let name_left = row.left() + gap;
    widgets::left_text(ui, cx, row.with_min_x(name_left), &name, size, if picked { color::ACCENT } else { color::TEXT });
    let mods_left = name_left + cx.theme.measure(Face::Body, &name, size) + gap;
    if !game.mods.is_empty() && mods_left + 4.0 * gap < split {
        let mods = fitted(&format!("[{}]", game.mods.join(", ")), split - mods_left - gap);
        widgets::left_text(ui, cx, row.with_min_x(mods_left), &mods, size, color::WARN);
    }
    widgets::left_text(ui, cx, row.with_min_x(split), &fitted(&game.place, count_left - split - gap), size, color::DIM);
    let open = game.same_version && !game.full;
    widgets::left_text(ui, cx, row.with_min_x(count_left), &count, size, if open { color::GOOD } else { color::BAD });

    let clicked = ui.interact(row, Id::new(("public game", &game.code)), Sense::click()).clicked();
    let pressed = clicked || rows.keys().is_some_and(|keys| keys.select);
    if pressed {
        cx.sfx(Sfx::Select);
    }
    pressed
}

fn player_rows(ui: &Ui, cx: &Cx, rows: &mut Rows, players: &[Member]) {
    rows.heading(ui, cx, "Players");
    if players.is_empty() {
        rows.note(ui, cx, "No one connected yet.", color::DIM);
    }
    for (i, player) in players.iter().enumerate() {
        let line = rows.strip(26.0);
        let you = if i == 0 { " (you)" } else { "" };
        widgets::left_text(ui, cx, line.with_min_x(line.left() + 8.0 * cx.s), &format!("{}{you}", player.name), widgets::TEXT * cx.s, color::TEXT);
    }
}
