//! Cosmic Co-op's menu over the game's title, in the game's window. The game says when its
//! title is shown, and is given the buttons that start it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui::epaint::ClippedPrimitive;
use egui::{Event, Modifiers, TexturesDelta};
use sb4_cosmic_ui::layout::HEIGHT;
use sb4_cosmic_ui::title_menu::{Choice, Input, TitleMenu};
use sb4_input::{Nav, button};
use sb4_look::ui::{NavInput, Sounds};
use sb4_settings::{Character, CoopSettings, Settings};

use crate::coop_page::{Action, CoopPage, Member, Mode, Status, Tab};
use crate::loading_screen::{Loading, LoadingScreen, What};
use crate::painter::{MenuFrame, Page};
use crate::saves_page::{Picked, SavesPage};
use crate::settings_menu::{Pointer, SettingsMenu, Shape};
use crate::window::{clipboard, dropped, typing};

/// The game's title waits for the player.
static WAITING: AtomicBool = AtomicBool::new(false);
/// How many more of the game's reads of its controller find the buttons pressed.
static PRESSED_READS: AtomicU32 = AtomicU32::new(0);
/// How many more reads press A now and then, to skip the film before the title.
static SKIP_READS: AtomicU32 = AtomicU32::new(0);

/// What the menu has to say when it is next shown.
static NEWS: Mutex<Option<String>> = Mutex::new(None);

const START_READS: u32 = 10;
/// A press of A, two reads long, comes this often (after as long a wait), until the title is there or
/// `SKIP_LONGEST` reads have passed.
const SKIP_EVERY: u32 = 20;
const SKIP_LONGEST: u32 = 30 * SKIP_EVERY;
const REDRAW: Duration = Duration::from_millis(8);

/// The game's title began or stopped waiting for the player.
pub fn set_waiting(waiting: bool) {
    WAITING.store(waiting, Ordering::Relaxed);
    if waiting {
        SKIP_READS.store(0, Ordering::Relaxed);
    }
}

/// The buttons the menu presses, for one read of the first player's remote.
pub fn pressed() -> u32 {
    let reads = PRESSED_READS.try_update(Ordering::Relaxed, Ordering::Relaxed, |reads| reads.checked_sub(1));
    if reads.is_ok() {
        return button::A | button::B;
    }
    match SKIP_READS.try_update(Ordering::Relaxed, Ordering::Relaxed, |reads| reads.checked_sub(1)) {
        Ok(left) if left % SKIP_EVERY < 2 => button::A,
        _ => 0,
    }
}

/// Says `text` on the title's menu for a few seconds, once it is shown.
pub fn tell(text: String) {
    *NEWS.lock().unwrap() = Some(text);
}

/// Has A pressed now and then until the title comes, as the player does to leave the film before it.
pub fn skip_intro() {
    SKIP_READS.store(SKIP_LONGEST + SKIP_EVERY - 1, Ordering::Relaxed);
}

/// Has the game go on from its title, as A and B pressed together do.
pub fn start_game() {
    PRESSED_READS.store(START_READS, Ordering::Relaxed);
}

/// The save that is on its way into the game: the game is not seen meanwhile.
#[derive(Clone)]
struct Starting {
    save: String,
    /// The game has read it.
    open: bool,
    since: Instant,
}

static STARTING: Mutex<Option<Starting>> = Mutex::new(None);
/// The game is shown again after this long, even if its start has not been seen.
const LONGEST_START: Duration = Duration::from_secs(60);

/// Covers the game while it starts on the save named `save`.
pub fn cover(save: String) {
    *STARTING.lock().unwrap() = Some(Starting { save, open: false, since: Instant::now() });
}

/// The game has read the save that it starts on.
pub fn save_open() {
    if let Some(starting) = &mut *STARTING.lock().unwrap() {
        starting.open = true;
    }
}

/// Shows the game again.
pub fn uncover() {
    *STARTING.lock().unwrap() = None;
}

/// Whether the loading screen stands in for the game.
pub fn covers_game() -> bool {
    starting().is_some()
}

fn starting() -> Option<Starting> {
    STARTING.lock().unwrap().clone().filter(|starting| starting.since.elapsed() < LONGEST_START)
}

/// A page over the title's menu.
enum Open {
    Coop(CoopPage),
    Saves(SavesPage),
}

enum State {
    Loading(Receiver<Result<TitleMenu, String>>),
    Ready(Box<TitleMenu>),
    Failed,
}

pub(crate) struct Title {
    state: State,
    open: bool,
    last: Nav,
    /// Another menu was over it at the last update.
    covered: bool,
    /// The loading screen is shown in place of the game.
    covers: bool,
    loading: LoadingScreen,
    input: Input,
    drawn: Instant,
    /// The page that is open, and what is meant for it.
    page: Option<Open>,
    last_pad: Nav,
    events: Vec<Event>,
    page_keys: NavInput,
    /// Files dropped on the window since the page last took them.
    dropped: Vec<PathBuf>,
    /// Why the last try to host or join failed.
    problem: String,
    /// The player joined a host and waits for its save: the game starts by itself when it has come.
    joining: bool,
}

impl Title {
    /// `files` is the game's `files` folder, and `pictures` has the loading screen's.
    pub fn new(files: PathBuf, pictures: PathBuf) -> Title {
        let loading = LoadingScreen::new(files.clone(), pictures);
        let (done, menu) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(TitleMenu::load(&files, sb4_settings::product::VERSION)));
        Title {
            state: State::Loading(menu),
            open: false,
            last: Nav::default(),
            covered: false,
            covers: false,
            loading,
            input: Input::default(),
            drawn: Instant::now(),
            page: None,
            last_pad: Nav::default(),
            events: Vec::new(),
            page_keys: NavInput::default(),
            dropped: Vec::new(),
            problem: String::new(),
            joining: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open || self.covers
    }

    pub fn pointer(&mut self, pointer: Pointer, shape: Shape) {
        if self.page.is_some() {
            self.events.push(page_event(pointer));
        }
        let mut moved = |at: [f32; 2]| self.input.pointer = Some(shape.on_layout(at));
        match pointer {
            Pointer::Moved(at) => {
                moved(at);
                self.input.pointer_moved = true;
            }
            Pointer::Button { at, button: egui::PointerButton::Primary, down: true } => {
                moved(at);
                self.input.clicked = true;
            }
            Pointer::Gone | Pointer::Lost => self.input.pointer = None,
            _ => {}
        }
    }

    /// Follows the game's title. `look`: the settings menu, which may be open over it. Returns what to show, when
    /// that changed, and what the player picked.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        nav: Nav,
        pad: Nav,
        now: Instant,
        shape: Shape,
        look: &mut SettingsMenu,
        settings: &mut Settings,
        host: Option<&dyn crate::MenuHost>,
        sounds: &dyn Sounds,
    ) -> (Option<MenuFrame>, Option<Choice>) {
        let Settings { coop, play, .. } = settings;
        let covered = look.is_open();
        let (typed, _) = typing::take();
        let files = dropped::take();
        if self.page.is_some() {
            self.dropped.extend(files);
        }
        let last_pad = std::mem::replace(&mut self.last_pad, pad);
        if self.page.is_some() {
            note_keys(&mut self.page_keys, &typed, pad, last_pad);
            self.events.extend(typed);
        }
        self.load();
        self.give_up_joining(host, coop, play.gameplay.classic_file_select);
        let last = std::mem::replace(&mut self.last, nav);
        self.input.up |= nav.up && !last.up;
        self.input.down |= nav.down && !last.down;
        self.input.left |= nav.left && !last.left;
        self.input.right |= nav.right && !last.right;
        self.input.confirm |= nav.accept && !last.accept;
        // The press that closed the menu over it is not for this one.
        if std::mem::replace(&mut self.covered, covered) {
            self.input = Input { pointer: self.input.pointer, ..Input::default() };
        }
        if let Some(starting) = starting() {
            if !std::mem::replace(&mut self.covers, true) {
                self.loading.start();
            }
            self.open = false;
            if now.duration_since(self.drawn) < REDRAW {
                return (None, None);
            }
            self.drawn = now;
            look.prepare(|ctx| self.loading.load(ctx, true));
            let shown = loading(&starting, coop, play.gameplay.character, &host.map(|host| host.coop_status()).unwrap_or_default());
            let frame = look.draw_other(Vec::new(), NavInput::default(), shape, sounds, |ctx, cx| self.loading.draw(ctx, cx.time, &shown));
            return (frame, None);
        }
        look.prepare(|ctx| self.loading.load(ctx, false));
        if std::mem::take(&mut self.covers) {
            return (Some(MenuFrame::default()), None);
        }
        if WAITING.load(Ordering::Relaxed)
            && !covered
            && let Some(code) = host.and_then(|host| host.coop_invite())
        {
            self.join_invited(code, coop, host, play.gameplay.classic_file_select);
        }
        let State::Ready(menu) = &mut self.state else { return (None, None) };
        let was_open = std::mem::replace(&mut self.open, WAITING.load(Ordering::Relaxed));
        if !self.open || covered {
            self.input = Input { pointer: self.input.pointer, ..Input::default() };
            self.drawn = now;
            return ((was_open && !covered).then(MenuFrame::default), None);
        }
        if !was_open {
            let item = if play.gameplay.remember_menu_item { usize::from(play.last_menu_item) } else { 0 };
            menu.open(item);
        }
        let since = now.duration_since(self.drawn);
        if since < REDRAW {
            return (None, None);
        }
        self.drawn = now;
        if self.page.is_some() {
            self.input = Input::default();
            return (self.show_page(shape, look, coop, host, sounds), None);
        }
        if let Some(news) = NEWS.lock().unwrap().take() {
            menu.tell(&news);
        }
        let choice = menu.update(&self.input, since.as_secs_f32());
        self.input = Input { pointer: self.input.pointer, ..Input::default() };
        let width = HEIGHT * shape.aspect;
        let pixels_per_point = shape.pixels_per_layout_unit();
        let (primitives, textures) = menu.draw(width, pixels_per_point);
        let frame = menu_frame(primitives, textures, width);
        if choice.is_some_and(|choice| choice != Choice::Exit) {
            play.last_menu_item = menu.selected() as u8;
        }
        let classic = play.gameplay.classic_file_select;
        self.page = choice.and_then(|choice| open_page(choice, coop, host?.saves()?, classic));
        if self.page.is_some() {
            self.events.clear();
            self.dropped.clear();
            self.page_keys = NavInput::default();
            self.problem.clear();
            return (Some(frame), None);
        }
        (Some(frame), choice)
    }

    fn show_page(
        &mut self,
        shape: Shape,
        look: &mut SettingsMenu,
        coop: &mut CoopSettings,
        host: Option<&dyn crate::MenuHost>,
        sounds: &dyn Sounds,
    ) -> Option<MenuFrame> {
        let (Some(page), Some(host)) = (&mut self.page, host) else { return None };
        let typed = std::mem::take(&mut self.events);
        let keys = std::mem::take(&mut self.page_keys);
        let files = std::mem::take(&mut self.dropped);
        let frame;
        match page {
            Open::Coop(page) => {
                let mut status = host.coop_status();
                if !self.problem.is_empty() {
                    (status.mode, status.message) = (Mode::Failed, self.problem.clone());
                }
                if page.joins() {
                    status.public = host.coop_public_games();
                }
                let public = coop.public;
                let mut action = None;
                frame = look.draw_other(typed.clone(), keys, shape, sounds, |ctx, cx| {
                    action = page.show(ctx, cx, &typed, coop, &status, clipboard);
                });
                if coop.public != public {
                    host.coop_set_public(coop.public);
                }
                if let Some(action) = action {
                    let save = page.save.clone();
                    self.act(action, &save, coop, host);
                }
            }
            Open::Saves(page) => {
                let saves = host.saves()?;
                let mut picked = None;
                frame = look.draw_other(typed.clone(), keys, shape, sounds, |ctx, cx| {
                    picked = page.show(ctx, cx, &typed, &files, saves, host.console_seconds());
                });
                let done = picked.map(|picked| match picked {
                    Picked::Play(save) => host.play_save(&save),
                    Picked::Close => Ok(()),
                });
                match done {
                    Some(Err(problem)) => page.say(problem),
                    Some(Ok(())) => self.page = None,
                    None => {}
                }
            }
        }
        if look.failed() {
            self.page = None;
        }
        frame
    }

    /// Does what was picked on the co-op page; a session and the game start together.
    fn act(&mut self, action: Action, save: &str, coop: &CoopSettings, host: &dyn crate::MenuHost) {
        self.problem.clear();
        let done = match action {
            Action::Host => host.coop_start(true, coop).and_then(|()| host.play_save(save)),
            Action::Join => host.coop_start(false, coop).map(|()| self.wait_for_host(coop)),
            // The game of someone who joined is the host's: it starts by itself.
            Action::Play if matches!(host.coop_status().mode, Mode::Joining | Mode::Connected) => {
                self.wait_for_host(coop);
                Ok(())
            }
            Action::Play => host.play_save(save),
            Action::Leave => return host.coop_leave(),
            Action::Close => Ok(()),
        };
        match done {
            Ok(()) => self.page = None,
            Err(problem) => self.problem = problem,
        }
    }

    /// Joins the room of a Discord invitation, over the Join page, which says why if that fails.
    fn join_invited(&mut self, code: String, coop: &mut CoopSettings, host: Option<&dyn crate::MenuHost>, classic: bool) {
        let Some(host) = host.filter(|host| matches!(host.coop_status().mode, Mode::Offline | Mode::Failed)) else { return };
        let Some(saves) = host.saves() else { return };
        coop.address = code;
        self.page = open_page(Choice::Join, coop, saves, classic);
        self.act(Action::Join, "", coop, host);
    }

    /// The loading screen stands in for the game until the host's save has come and the game has started on it.
    fn wait_for_host(&mut self, coop: &CoopSettings) {
        cover(coop.address.trim().to_string());
        self.joining = true;
    }

    /// A join that failed: the loading screen goes, and the Join page comes back with why.
    fn give_up_joining(&mut self, host: Option<&dyn crate::MenuHost>, coop: &CoopSettings, classic: bool) {
        let Some(host) = host.filter(|_| self.joining) else { return };
        let session = host.coop_status();
        if session.mode != Mode::Failed {
            self.joining = starting().is_some();
            return;
        }
        self.joining = false;
        uncover();
        host.coop_leave();
        self.page = host.saves().and_then(|saves| open_page(Choice::Join, coop, saves, classic));
        self.events.clear();
        self.dropped.clear();
        self.page_keys = NavInput::default();
        self.problem = session.message;
    }

    fn load(&mut self) {
        let State::Loading(menu) = &self.state else { return };
        let error = match menu.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok(menu)) => {
                self.state = State::Ready(Box::new(menu));
                return;
            }
            Ok(Err(error)) => error,
            Err(TryRecvError::Disconnected) => "reading it stopped early".to_string(),
        };
        eprintln!("[menu] the title's menu cannot be drawn: {error}");
        self.state = State::Failed;
    }
}

/// Play Solo goes straight on, to the game's own file select, with `classic`.
fn open_page(choice: Choice, coop: &CoopSettings, saves: &sb4_saves::Saves, classic: bool) -> Option<Open> {
    let tab = match choice {
        Choice::PlaySolo if classic => return None,
        Choice::PlaySolo => return Some(Open::Saves(SavesPage::new(saves))),
        Choice::Host => Tab::Host,
        Choice::Join => Tab::Join,
        _ => return None,
    };
    let last = saves.last();
    let mut list = saves.list();
    list.sort_by_key(|save| last.as_ref() != Some(save));
    Some(Open::Coop(CoopPage::new(tab, coop, list)))
}

fn menu_frame(primitives: Vec<ClippedPrimitive>, textures: TexturesDelta, width: f32) -> MenuFrame {
    let page = Page { primitives: Arc::new(primitives), size: [width, HEIGHT], whole: false, patches: Vec::new() };
    MenuFrame { page: Some(page), textures }
}

/// What the loading screen says of a save on its way, and of the session it is for.
fn loading(starting: &Starting, coop: &CoopSettings, hero: Character, session: &Status) -> Loading {
    let host = session.players.get(1).map_or("the host", |host| host.name.as_str());
    let places = if session.mode == Mode::Hosting { coop.players.into() } else { 0 };
    let with = |players: &[Member]| What::Session { places, players: players.to_vec() };
    let (status, progress, what) = match (session.mode, starting.open) {
        (Mode::Hosting, false) => ("Hosting: opening your save file...".into(), 0.65, with(&session.players)),
        (Mode::Hosting, true) => ("Hosting: getting your galaxy ready...".into(), 0.85, with(&session.players)),
        (Mode::Joining, _) => ("Connecting to the Galactic Lobby...".into(), 0.12, with(&[])),
        (Mode::Connected, false) => ("Opening the save file...".into(), 0.7, with(&session.players)),
        (Mode::Connected, true) => (format!("Traveling to {host}'s galaxy..."), 0.88, with(&session.players)),
        (_, false) => ("Opening the save file...".into(), 0.65, What::Save(starting.save.clone())),
        (_, true) => ("Getting your galaxy ready...".into(), 0.85, What::Save(starting.save.clone())),
    };
    Loading { status, progress, what, hero }
}

pub(crate) fn page_event(pointer: Pointer) -> Event {
    match pointer {
        Pointer::Moved([x, y]) => Event::PointerMoved(egui::pos2(x, y)),
        Pointer::Button { at: [x, y], button, down } => Event::PointerButton { pos: egui::pos2(x, y), button, pressed: down, modifiers: Modifiers::NONE },
        Pointer::Gone | Pointer::Lost => Event::PointerGone,
        Pointer::Wheel(lines) => Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, -lines), modifiers: Modifiers::NONE },
    }
}

/// Adds the presses that move through the page. Letters are left for its fields.
fn note_keys(keys: &mut NavInput, typed: &[Event], pad: Nav, last: Nav) {
    let pressed = |wanted: egui::Key| typed.iter().any(|event| matches!(event, Event::Key { key, pressed: true, .. } if *key == wanted));
    keys.up |= pressed(egui::Key::ArrowUp) || (pad.up && !last.up);
    keys.down |= pressed(egui::Key::ArrowDown) || pressed(egui::Key::Tab) || (pad.down && !last.down);
    keys.left |= pressed(egui::Key::ArrowLeft) || (pad.left && !last.left);
    keys.right |= pressed(egui::Key::ArrowRight) || (pad.right && !last.right);
    keys.select |= pressed(egui::Key::Enter) || (pad.accept && !last.accept);
    keys.back |= pressed(egui::Key::Escape) || (pad.back && !last.back);
}
