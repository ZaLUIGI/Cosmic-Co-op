//! The settings menu inside the game: the launcher's own settings screen, drawn with the
//! launcher's look (the game's fonts, logo, window frames and pictures, through `sb4_look`)
//! over the darkened game, and worked while playing with the keyboard, the mouse, a gamepad or
//! the headset's controllers. F2 opens and closes it, as do a gamepad's View (while bound to
//! nothing) and holding both sticks pressed for a moment. While it is open the game hears
//! nothing.
//!
//! In a normal game it has the launcher's Display, Graphics, Audio, Controls and Game pages. The
//! VR page is offered only while the game is played in a headset, where the menu opens on it.
//! Its menu begins with Resume, which closes it, and ends in Restart Game and Quit Game, which
//! ask before they act.
//!
//! While it is open the game holds still: the window sees to that (see [`crate::hold`]).
//!
//! This runs the screen with egui and says what changed (see [`Effect`]); the window applies
//! and saves it, and the renderer paints the screen's triangles (see [`crate::painter`]).

use crate::painter::{MenuFrame, Page};
use crate::touch_controls::{self, Shown};
use egui::{Color32, Id, Pos2, Rect, pos2, vec2};
use sb4_cosmic_ui::layout::HEIGHT;
use sb4_input::Nav;
use sb4_look::assets::{ThemeOverrides, load_menu};
use sb4_look::gamefiles::GameDir;
use sb4_look::monitors::Monitor;
use sb4_look::page::{self, Popup};
use sb4_look::settings::{self, Capture, Focus, Host, Leave, Pages, Tab, VrHost};
use sb4_look::ui::theme::Theme;
use sb4_look::ui::{Cx, NavInput, Sfx, Sounds, by_finger, fade, interface_scale, note_hand, phone, play_sfx, use_fingers};
use sb4_settings::{FramerateCap, GamepadBind, InputBind, Settings};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// Both stick presses held this long open or close the menu.
const CHORD_HOLD: Duration = Duration::from_millis(800);
/// A direction held moves again after this, then this often.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(110);
/// While nothing is pressed the screen is still drawn this often: it has its animations.
const REDRAW: Duration = Duration::from_millis(8);
/// The screen's height in points: the launcher's window at its usual size, so the screen is
/// laid out as the launcher lays it out there.
pub const PAGE_HEIGHT: f32 = 720.0;
/// How much the game behind is darkened: as the launcher darkens its window behind a message.
pub(crate) const DIM: f32 = 0.6;
pub(crate) const DIM_COLOUR: Color32 = Color32::from_rgb(2, 4, 18);
/// What stands in for the logo if the game's could not be read, as in the launcher.
const NAME: &str = sb4_settings::product::NAME;
/// A stick or trigger pushed this far from within [`AXIS_REST`] is taken as a binding: the
/// launcher's own thresholds.
const AXIS_BIND: f32 = 0.6;
const AXIS_REST: f32 = 0.25;

/// The least time between two frames shown, for these settings on a monitor refreshing
/// `refresh_rate` times a second: the frame-rate cap, and with vsync no more frames than the
/// screen shows, even where the driver presents faster (a driver setting can override vsync):
/// `vsync_margin` times the refresh rate, a little over it, so that where vsync holds, it sets
/// the pace. `None`: as fast as frames can be drawn.
pub fn frame_interval(cap: FramerateCap, custom: u32, vsync: sb4_settings::Vsync, refresh_rate: Option<u32>, vsync_margin: f64) -> Option<Duration> {
    let limit = match cap {
        FramerateCap::Uncapped => None,
        FramerateCap::Monitor => refresh_rate.map(|hz| hz as f64),
        FramerateCap::Custom => Some(f64::from(custom.max(1))),
    };
    let limit = match (vsync.refreshes(), refresh_rate) {
        // (At half rate: half the screen's.)
        (Some(refreshes), Some(hz)) => {
            let screen = f64::from(hz) * vsync_margin / f64::from(refreshes);
            Some(limit.map_or(screen, |cap| cap.min(screen)))
        }
        _ => limit,
    };
    limit.map(|fps| Duration::from_secs_f64(1.0 / fps))
}

/// How long a scripted press (`SB4_MENU_KEYS`) is held.
const SCRIPT_PRESS: Duration = Duration::from_millis(60);

/// Development aid, `SB4_MENU_KEYS=<seconds>:<press>,...`: presses for the settings menu
/// (`up down left right accept back`), each made once the menu has been open so many seconds,
/// in the order given, for frame dumps of it being worked.
#[derive(Default)]
pub struct Script {
    presses: Vec<(Duration, Nav)>,
    /// The next press to make, and the one held now with when it went down.
    next: usize,
    held: Option<(Nav, Instant)>,
}

impl Script {
    /// What cannot be read of `text` is left out, with a word in the log.
    pub fn new(text: &str) -> Script {
        Script { presses: menu_script(text), ..Script::default() }
    }

    /// What the script holds at `now`, the menu having been open for `since`: each press is
    /// read as held at least once and as let go at least once, however seldom this is asked
    /// (a frame being dumped holds the window up).
    pub fn nav(&mut self, since: Duration, now: Instant) -> Nav {
        if let Some((nav, from)) = self.held {
            if now.duration_since(from) < SCRIPT_PRESS {
                return nav;
            }
            self.held = None;
            return Nav::default();
        }
        match self.presses.get(self.next) {
            Some(&(at, nav)) if since >= at => {
                self.next += 1;
                self.held = Some((nav, now));
                nav
            }
            _ => Nav::default(),
        }
    }
}

/// The presses `text` asks for, as [`Script`] takes them.
fn menu_script(text: &str) -> Vec<(Duration, Nav)> {
    let mut script = Vec::new();
    for entry in text.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let parsed = entry.split_once(':').and_then(|(at, press)| {
            let at = at.trim().parse::<f64>().ok().filter(|t| t.is_finite() && (0.0..=86_400.0).contains(t))?;
            let nav = match press.trim().to_ascii_lowercase().as_str() {
                "up" => Nav { up: true, ..Nav::default() },
                "down" => Nav { down: true, ..Nav::default() },
                "left" => Nav { left: true, ..Nav::default() },
                "right" => Nav { right: true, ..Nav::default() },
                "accept" | "a" => Nav { accept: true, ..Nav::default() },
                "back" | "b" => Nav { back: true, ..Nav::default() },
                _ => return None,
            };
            Some((Duration::from_secs_f64(at), nav))
        });
        match parsed {
            Some(press) => script.push(press),
            None => eprintln!("[menu] SB4_MENU_KEYS: `{entry}` is not <seconds>:<up|down|left|right|accept|back>"),
        }
    }
    script
}

/// What the menu asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// The settings were changed from `before` to `after`: apply what can be applied now, and
    /// save the change.
    Changed { before: Box<Settings>, after: Box<Settings> },
    /// Put the screen in front of where the player is looking.
    Recenter,
    /// Read the texture pack's folder again (its files changed).
    ReloadTexturePack,
    /// End the game: the player chose Quit Game, and said yes; or the game was started only to
    /// show the HDR calibration, which is done.
    Quit,
    /// Start the game again from its beginning: the player chose Restart Game, and said yes.
    Restart,
}

/// Where the menu's look is read from: the game's `files` folder, the finished HD pack (whose
/// sharper copies are shown when there is one), and the launcher's look overrides.
pub struct LookFiles {
    pub files: PathBuf,
    pub hd_pack: Option<PathBuf>,
    pub overrides: ThemeOverrides,
}

/// What the menu is of: the game as it is running.
pub struct Running {
    /// The settings the game started with. An option that only changes at the next start says
    /// so while it differs from these.
    pub settings: Settings,
    /// The VR page is offered, and the menu opens on it: the game is played in a headset.
    pub vr_page: bool,
    /// The game is running in a headset now (VR mode turns on and off at the next start).
    pub in_headset: bool,
    /// The HD texture pack has been built.
    pub hd_pack: bool,
    /// How many textures the player's own texture pack folder had pictures for when the game
    /// started with the pack on (none for an empty or missing folder).
    pub texture_pack_files: Option<usize>,
    /// The folder dumped textures are written to.
    pub texture_dump: PathBuf,
    /// The game's picture is shown in HDR: the HDR calibration can show its test patches.
    pub hdr_active: bool,
    /// What Windows says of the screen the window is on ([`SettingsMenu::set_screen`]).
    pub screen: Option<sb4_look::hdr::Screen>,
    /// The graphics cards the game could draw with, by name.
    pub gpus: Vec<String>,
    /// What of the graphics card makers' kits the game can use as it runs.
    pub kits: settings::Kits,
    /// The version of the game being played.
    pub region: sb4_settings::Region,
}

/// The screen's shape: the picture's width for its height, and the most pixels a point covers
/// where the screen is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub aspect: f32,
    pub pixels_per_point: f32,
    pub room: Room,
}

/// How much room there is for the screen, in points: how tall it is, and how far a phone's rounded
/// corners and camera reach into it from the left, top, right and bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub height: f32,
    pub insets: [f32; 4],
}

impl Default for Room {
    fn default() -> Room {
        Room { height: PAGE_HEIGHT, insets: [0.0; 4] }
    }
}

impl Room {
    /// The least a screen is laid out for: a small phone's, held sideways.
    const LEAST: f32 = 320.0;

    /// The room on a phone whose picture is `height` pixels tall, `scale` pixels to a point there,
    /// with `insets` in pixels. No more than a computer's: a tablet's screens are as large.
    pub fn on_a_phone(height: f32, scale: f32, insets: [f32; 4]) -> Room {
        let points = (height / scale.max(0.1)).clamp(Room::LEAST, PAGE_HEIGHT);
        Room { height: points, insets: insets.map(|inset| inset.max(0.0) * points / height.max(1.0)) }
    }
}

impl Shape {
    /// The screen's size, in points.
    pub fn size(&self) -> [f32; 2] {
        [self.room.height * self.aspect.max(0.5), self.room.height]
    }

    /// A point of the screen on a layout of the game's, which is `HEIGHT` high, with its middle at
    /// zero and up counting up.
    pub fn on_layout(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [w, h] = self.size();
        [x - w / 2.0, h / 2.0 - y].map(|v| v * HEIGHT / h)
    }

    /// The most pixels a unit of such a layout covers.
    pub fn pixels_per_layout_unit(&self) -> f32 {
        self.pixels_per_point * self.room.height / HEIGHT
    }
}

/// What the menu is told of the world outside it each time it is worked.
pub struct World<'a> {
    /// The settings in effect, which it opens on.
    pub current: &'a Settings,
    pub shape: Shape,
    /// Keys and mouse buttons held now, and the gamepad, for the Controls page.
    pub held: &'a [InputBind],
    pub pad: Option<sb4_input::Pad>,
    /// The sound output devices by name, and the output's state: open or not, in words.
    pub audio_devices: &'a [String],
    pub audio_status: (bool, &'a str),
    /// Where the screen's interface sounds go.
    pub sounds: &'a dyn Sounds,
    /// A touch screen's controls, which show while the menu is closed.
    pub touch: Option<Shown>,
}

/// The mouse, from the window, in the screen's points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Moved([f32; 2]),
    Button { at: [f32; 2], button: egui::PointerButton, down: bool },
    /// Lines turned on the wheel, down positive.
    Wheel(f32),
    Gone,
    /// The window lost the mouse (another window came to the front): every button is let go.
    Lost,
}

/// What [`SettingsMenu::update`] did.
#[derive(Default)]
pub struct Update {
    pub effects: Vec<Effect>,
    /// What the renderer should show now, when it changed.
    pub frame: Option<MenuFrame>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// The look, and the monitors the Display page lists: both read once, on a thread of their own.
struct Read {
    theme: Theme,
    monitors: Vec<Monitor>,
}

enum Look {
    Loading(Receiver<Option<Read>>),
    Ready(Box<Theme>),
    Failed,
}

/// The screen's own state, as the launcher keeps it for its settings screen.
struct ScreenState {
    tab: Tab,
    /// The menu's cursor: 0 is Resume, then the pages, then Restart Game, and last Quit Game.
    cursor: usize,
    focus: Focus,
    /// The row the keys are on, how many rows there are, and whether the row just moved (to
    /// bring it into view).
    row: usize,
    row_count: usize,
    row_moved: bool,
    popup: Option<Popup>,
    picked: Option<(Id, usize)>,
    toast: Option<(String, f64)>,
    capture: Option<Capture>,
    /// "Quit the game?" or "Restart the game?" is asked, and the button the keys are on: 0
    /// does it, 1 does not.
    asked: Option<(Leave, usize)>,
    bind_column: usize,
    saved_at: Option<f64>,
    last_hovered: Option<Id>,
}

impl Default for ScreenState {
    fn default() -> Self {
        ScreenState {
            tab: Tab::Display,
            cursor: 0,
            focus: Focus::Menu,
            row: 0,
            row_count: 0,
            row_moved: false,
            popup: None,
            picked: None,
            toast: None,
            capture: None,
            asked: None,
            bind_column: 0,
            saved_at: None,
            last_hovered: None,
        }
    }
}

/// The gamepad as the Controls page shows it.
struct PadView(Option<sb4_input::Pad>);

impl settings::Pad for PadView {
    fn name(&self) -> Option<String> {
        // The pad in use, by the name it gives; XInput's give none, and are numbered.
        self.0.map(|_| sb4_input::pad_name().unwrap_or_else(|| "Gamepad connected".to_string()))
    }

    fn kind(&self) -> sb4_settings::PadKind {
        sb4_input::pad_kind()
    }

    fn stick(&self, left: bool) -> (f32, f32) {
        self.0.map_or((0.0, 0.0), |pad| {
            let [x, y] = pad.stick(left);
            (x, y)
        })
    }

    fn is_held(&self, bind: GamepadBind, threshold: f32) -> bool {
        self.0.is_some_and(|pad| pad.is_held(bind, threshold.max(0.05)))
    }

    fn wii_remotes(&self) -> Option<settings::WiiRemotes> {
        let said = |info: sb4_input::wiimote::Info| settings::WiiRemote { battery: info.battery.min(4), nunchuk: info.nunchuk, sees_bar: info.sees_bar };
        match sb4_input::remote_state() {
            sb4_input::RemoteState::Off => None,
            sb4_input::RemoteState::Unreadable(why) => Some(settings::WiiRemotes::Unreadable(why)),
            sb4_input::RemoteState::Read(remotes) => Some(settings::WiiRemotes::Read(remotes.map(|remote| remote.map(said)))),
        }
    }
}

/// What was last pressed on the gamepad, for the prompt that takes a binding.
#[derive(Default)]
struct Presses {
    pressed: Option<GamepadBind>,
    before: sb4_input::Pad,
    /// Sticks and triggers that have been at rest since a binding last came from them.
    rested: [bool; 6],
}

impl Presses {
    fn watch(&mut self, pad: Option<sb4_input::Pad>) {
        let pad = pad.unwrap_or_default();
        if let Some(bind) = pad.newly_pressed(&self.before, &mut self.rested, AXIS_REST, AXIS_BIND) {
            self.pressed = Some(bind);
        }
        self.before = pad;
    }
}

impl settings::PadPresses for Presses {
    fn clear_pressed(&mut self) {
        self.pressed = None;
    }

    fn take_pressed(&mut self) -> Option<GamepadBind> {
        self.pressed.take()
    }
}

/// What a phone's finger did, for egui: there is only the one that is the pointer.
fn finger(phase: egui::TouchPhase, pos: egui::Pos2) -> egui::Event {
    egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(0), phase, pos, force: None }
}

pub struct SettingsMenu {
    open: bool,
    /// It was open when last looked at: its popping up has been heard (see
    /// [`SettingsMenu::update`]).
    heard_open: bool,
    /// Asked to open before its look was read: opens as soon as it is.
    pending_open: bool,
    /// Where the mouse is over the screen, kept while it is closed too.
    pointer_at: Option<[f32; 2]>,
    /// A phone's finger is on the screen, and egui knows (see [`SettingsMenu::pointer`]).
    finger_down: bool,
    /// The settings being worked on: in effect as soon as changed (where they can be).
    settings: Settings,
    running: Running,
    monitors: Vec<Monitor>,
    last: Nav,
    /// The direction held, and when it next moves again.
    repeat: Option<(Dir, Instant)>,
    /// Since when both sticks have been held, and whether that hold has opened or closed the
    /// menu already.
    chord: Option<(Instant, bool)>,
    /// A gamepad's View was held when last looked at: it opens or closes the menu once a press.
    menu_held: bool,
    ctx: egui::Context,
    look: Look,
    start: Instant,
    max_texture_side: usize,
    screen: ScreenState,
    presses: Presses,
    /// Presses since the screen was last drawn, and the mouse's events.
    keys: NavInput,
    events: Vec<egui::Event>,
    drawn: Option<Instant>,
    /// The last try to write the settings file failed (see [`SettingsMenu::set_unsaved`]).
    unsaved: bool,
    /// Pictures egui made or let go of, not yet handed to the renderer.
    textures: egui::TexturesDelta,
    /// The renderer is showing the screen.
    showing: bool,
    /// The touch screen's controls the renderer is showing.
    touch: Option<Shown>,
}

impl SettingsMenu {
    /// `look` is where the menu's look is read from (on a thread of its own, starting now);
    /// without it the menu cannot be drawn. `max_texture_side` is the GPU's biggest picture.
    pub fn new(running: Running, look: Option<LookFiles>, max_texture_side: usize) -> SettingsMenu {
        let ctx = egui::Context::default();
        let mut menu = SettingsMenu {
            open: false,
            heard_open: false,
            pending_open: false,
            pointer_at: None,
            finger_down: false,
            settings: running.settings.clone(),
            running,
            monitors: Vec::new(),
            last: Nav::default(),
            repeat: None,
            chord: None,
            menu_held: false,
            ctx: ctx.clone(),
            look: Look::Failed,
            start: Instant::now(),
            max_texture_side,
            screen: ScreenState::default(),
            presses: Presses { rested: [true; 6], ..Presses::default() },
            keys: NavInput::default(),
            events: Vec::new(),
            drawn: None,
            unsaved: false,
            textures: egui::TexturesDelta::default(),
            showing: false,
            touch: None,
        };
        // A first frame tells egui how big a picture may be, which the look checks its pictures
        // against.
        menu.run(Shape { aspect: 16.0 / 9.0, pixels_per_point: 1.0, room: Room::default() }, |_| {});
        use_fingers(&menu.ctx);
        if let Some(look) = look {
            sb4_look::ui::theme::show_hd(look.hd_pack.is_some());
            let (tx, rx) = channel();
            // The menu's words are in the language the game is in: one chosen here shows at the
            // next start, the game's text and the menu's together.
            let language = menu.running.settings.play.language;
            let spawned = std::thread::Builder::new().name("settings-menu-look".into()).spawn(move || {
                let theme = read_look(&ctx, &look);
                if let Some(theme) = &theme {
                    theme.set_language(language);
                }
                let _ = tx.send(theme.map(|theme| Read { theme, monitors: sb4_look::monitors::enumerate() }));
            });
            menu.look = match spawned {
                Ok(_) => Look::Loading(rx),
                Err(e) => {
                    eprintln!("[menu] the settings menu cannot be drawn: could not start reading its look: {e}");
                    Look::Failed
                }
            };
        }
        menu
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Where the keys are, for the log of a scripted run (`SB4_MENU_KEYS`).
    pub fn whereabouts(&self) -> String {
        let s = &self.screen;
        format!(
            "{:?} page, cursor {}, {:?}, row {} of {} (last labelled: {:?})",
            s.tab,
            s.cursor,
            s.focus,
            s.row,
            s.row_count,
            sb4_look::ui::widgets::focused_label()
        )
    }

    /// Asked to open, and opening once its look is read.
    pub fn is_pending(&self) -> bool {
        self.pending_open
    }

    /// The pages it has: the launcher's, with the VR page only in a headset.
    pub fn tabs(&self) -> &'static [Tab] {
        const NORMAL: [Tab; 5] = [Tab::Display, Tab::Graphics, Tab::Audio, Tab::Controls, Tab::Game];
        if self.running.vr_page { &Tab::ALL } else { &NORMAL }
    }

    /// Opens it on `current` (the settings in effect), or closes it. While its look is still
    /// being read it opens once it is (the game hears everything until then); it does not open
    /// when its look could not be read: it could not be seen, and the game would hear nothing.
    pub fn toggle(&mut self, current: &Settings) {
        if self.open {
            self.close();
        } else if self.pending_open {
            // Asked again before it could open: no longer wanted.
            self.pending_open = false;
        } else {
            match self.look {
                Look::Ready(_) => self.open_on(current),
                Look::Loading(_) => self.pending_open = true,
                Look::Failed => {
                    eprintln!("[menu] the settings menu cannot be opened: its look could not be read, or it could not be drawn (see above); the launcher has the settings")
                }
            }
        }
    }

    /// The settings in effect, for a menu that has just opened by itself (see
    /// [`SettingsMenu::update`]) to work on in place of the ones it was given then.
    pub fn set_current(&mut self, current: &Settings) {
        self.settings = current.clone();
    }

    /// What of the graphics card makers' kits the game can use, once the renderer knows.
    pub fn set_kits(&mut self, kits: settings::Kits) {
        self.running.kits = kits;
    }

    /// The graphics card or its driver turned out to have no FSR 4: the page says that FSR 3.1 runs.
    pub fn fsr4_falls_back(&mut self) {
        self.running.kits.fsr4_falls_back = true;
    }

    /// For a game started only to calibrate HDR: the calibration opens with the menu, and the
    /// game ends when it is closed.
    /// What Windows says of the screen the window is on now.
    pub fn set_screen(&mut self, screen: Option<sb4_look::hdr::Screen>) {
        self.running.screen = screen;
    }

    pub fn start_calibration(&mut self) {
        self.start_on(Tab::Display);
        sb4_look::settings::open_calibration(&self.ctx, true);
        // Development aid, `SB4_CALIBRATION_STEP=<1-4>[c]`: on that step (`c`: compared).
        if let Ok(text) = std::env::var("SB4_CALIBRATION_STEP") {
            let compare = text.ends_with('c');
            if let Ok(step) = text.trim_end_matches('c').parse::<usize>() {
                sb4_look::settings::calibration_at(&self.ctx, step.saturating_sub(1), compare);
            }
        }
    }

    /// Development aid: the page it opens on next, whatever it would open on.
    pub fn start_on(&mut self, tab: Tab) {
        if let Some(at) = settings::menu_place(self.tabs(), tab, true) {
            self.screen.tab = tab;
            self.screen.cursor = at;
        }
    }

    /// The renderer could not draw it (see `Renderer::menu_failed`): it closes, and does not open
    /// again, as if its look could not be read (the game would hear nothing while it stood open
    /// unseen).
    pub fn cannot_show(&mut self) {
        self.close();
        self.pending_open = false;
        self.look = Look::Failed;
    }

    fn close(&mut self) {
        self.open = false;
        settings::close_calibration(&self.ctx);
        self.screen.popup = None;
        self.screen.picked = None;
        self.screen.capture = None;
        self.screen.asked = None;
    }

    fn open_on(&mut self, current: &Settings) {
        self.open = true;
        sb4_look::ui::widgets::menu_opens(&self.ctx, settings::menu_id());
        self.settings = current.clone();
        let tabs = self.tabs();
        let screen = &mut self.screen;
        if self.running.vr_page {
            // In a headset: on the VR page's view (VR mode itself only changes at the next
            // start).
            screen.tab = Tab::Vr;
            screen.focus = Focus::Panel;
            screen.row = 2;
        } else {
            // On the menu of pages, at the page last open.
            if !tabs.contains(&screen.tab) {
                screen.tab = tabs[0];
            }
            screen.focus = Focus::Menu;
            screen.row = 0;
        }
        screen.cursor = settings::menu_place(tabs, screen.tab, true).unwrap_or(0);
        screen.row_moved = true;
        screen.popup = None;
        screen.picked = None;
        screen.capture = None;
        screen.asked = None;
        self.repeat = None;
        self.keys = NavInput::default();
        // egui heard nothing while it was closed: no button it saw pressed is still down.
        self.events = self.let_go();
    }

    /// Every mouse button let go, as egui events, without clicking anything: let go away from
    /// the screen (egui takes a press let go after moving away for no click), then back where
    /// the mouse is, where a slider being dragged stays.
    fn let_go(&mut self) -> Vec<egui::Event> {
        let away = pos2(-10_000.0, -10_000.0);
        let mut events = Vec::new();
        if std::mem::take(&mut self.finger_down) {
            events.push(finger(egui::TouchPhase::Cancel, away));
        }
        events.push(egui::Event::PointerMoved(away));
        events.extend(
            [egui::PointerButton::Primary, egui::PointerButton::Secondary, egui::PointerButton::Middle]
                .map(|button| egui::Event::PointerButton { pos: away, button, pressed: false, modifiers: egui::Modifiers::default() }),
        );
        events.push(match self.pointer_at {
            Some(p) => egui::Event::PointerMoved(pos2(p[0], p[1])),
            None => egui::Event::PointerGone,
        });
        events
    }

    /// The mouse (heard by the screen only while it is open).
    pub fn pointer(&mut self, pointer: Pointer) {
        match pointer {
            Pointer::Moved(p) | Pointer::Button { at: p, .. } => self.pointer_at = Some(p),
            Pointer::Gone => self.pointer_at = None,
            Pointer::Wheel(_) | Pointer::Lost => {}
        }
        if !self.open {
            return;
        }
        let at = |p: [f32; 2]| pos2(p[0], p[1]);
        // On a phone this mouse is a finger, which egui must be told: only a finger that stays
        // where it is stands for the right button there.
        let phase = match pointer {
            Pointer::Button { button: egui::PointerButton::Primary, down, .. } if phone() && down != self.finger_down => {
                self.finger_down = down;
                Some(if down { egui::TouchPhase::Start } else { egui::TouchPhase::End })
            }
            Pointer::Moved(_) if self.finger_down => Some(egui::TouchPhase::Move),
            _ => None,
        };
        if let (Some(phase), Pointer::Moved(p) | Pointer::Button { at: p, .. }) = (phase, &pointer) {
            self.events.push(finger(phase, at(*p)));
        }
        match pointer {
            Pointer::Moved(p) => self.events.push(egui::Event::PointerMoved(at(p))),
            Pointer::Button { at: p, button, down } => {
                self.events.push(egui::Event::PointerButton { pos: at(p), button, pressed: down, modifiers: egui::Modifiers::default() })
            }
            Pointer::Wheel(lines) => self.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: vec2(0.0, -lines),
                modifiers: egui::Modifiers::default(),
            }),
            Pointer::Gone => self.events.push(egui::Event::PointerGone),
            Pointer::Lost => {
                let released = self.let_go();
                self.events.extend(released);
            }
        }
    }

    /// Takes what is held now and what the world outside is like (`world.current` being the
    /// settings in effect, for opening on), draws the screen when it is due, and returns what
    /// the presses asked for and what to show.
    pub fn update(&mut self, nav: Nav, now: Instant, world: &World) -> Update {
        let mut update = Update::default();
        self.poll_look(world.shape);
        if self.pending_open {
            match self.look {
                Look::Ready(_) => {
                    self.pending_open = false;
                    self.open_on(world.current);
                }
                Look::Failed => self.pending_open = false,
                Look::Loading(_) => {}
            }
        }
        // Both sticks held: open or close, once per hold.
        if nav.both_sticks {
            let (since, done) = *self.chord.get_or_insert((now, false));
            if !done && now.duration_since(since) >= CHORD_HOLD {
                self.toggle(world.current);
                self.chord = Some((since, true));
            }
        } else {
            self.chord = None;
        }
        // A gamepad's View, bound to nothing: open or close at once, once per press. (Not while a
        // binding waits for a press: it is what is being bound.)
        if nav.menu && !self.menu_held && self.screen.capture.is_none() {
            self.toggle(world.current);
        }
        self.menu_held = nav.menu;
        // Popped up since the last look, however it was opened (the F2 key, both sticks held
        // on a gamepad or a headset's controllers, or asked for while its look was still
        // being read): the game's own sound for its pause menu appearing.
        if self.open && !self.heard_open {
            if let Look::Ready(theme) = &self.look {
                play_sfx(theme, world.sounds, Sfx::Open, self.start.elapsed().as_secs_f64());
            }
        }
        self.heard_open = self.open;
        let last = std::mem::replace(&mut self.last, nav);
        // While a prompt waits for a key or button, what is pressed is for it, not the screen;
        // nor does a direction held for it start moving the rows afterwards.
        if self.open && self.chord.is_none() && self.screen.capture.is_none() {
            self.read_keys(nav, last, now);
        } else {
            self.repeat = None;
        }
        self.presses.watch(world.pad);
        if self.open && matches!(self.look, Look::Ready(_)) {
            let due = self.keys.any() || !self.events.is_empty() || self.drawn.is_none_or(|t| now.duration_since(t) >= REDRAW);
            if due {
                update.frame = Some(self.draw(now, world, &mut update.effects));
            }
        }
        if !self.open {
            let touch = world.touch.filter(|_| matches!(self.look, Look::Ready(_)));
            if self.showing || self.touch != touch || !self.textures.is_empty() {
                // Hidden, but for a touch screen's controls; what egui changed of its pictures
                // still goes to the renderer.
                (self.showing, self.touch) = (false, touch);
                let page = touch.map(|touch| self.draw_touch(&touch));
                update.frame = Some(MenuFrame { page, textures: std::mem::take(&mut self.textures) });
            }
        }
        update
    }

    /// Draws a touch screen's controls.
    fn draw_touch(&mut self, shown: &Shown) -> Page {
        let SettingsMenu { ctx, textures, look, start, max_texture_side, .. } = self;
        let time = start.elapsed().as_secs_f64();
        let output = run_egui(ctx, Vec::new(), textures, time, *max_texture_side, shown.size, shown.pixels_per_point, |ctx| {
            if let Look::Ready(theme) = &*look {
                touch_controls::draw(ctx, theme, shown);
            }
        });
        Page { primitives: Arc::new(ctx.tessellate(output.shapes, output.pixels_per_point)), size: shown.size, whole: true, patches: Vec::new() }
    }

    /// Notes the presses made since the last call: each press once, a held direction again
    /// after a pause and then steadily.
    fn read_keys(&mut self, nav: Nav, last: Nav, now: Instant) {
        if nav.back && !last.back {
            self.keys.back = true;
        }
        if nav.accept && !last.accept {
            self.keys.select = true;
        }
        let held = [(nav.up, Dir::Up), (nav.down, Dir::Down), (nav.left, Dir::Left), (nav.right, Dir::Right)];
        let was = [last.up, last.down, last.left, last.right];
        for (k, &(on, dir)) in held.iter().enumerate() {
            if !on {
                if self.repeat.is_some_and(|(d, _)| d == dir) {
                    self.repeat = None;
                }
                continue;
            }
            let moved = if !was[k] {
                self.repeat = Some((dir, now + REPEAT_DELAY));
                true
            } else if let Some((d, at)) = self.repeat
                && d == dir
                && now >= at
            {
                self.repeat = Some((dir, now + REPEAT_EVERY));
                true
            } else {
                false
            };
            if moved {
                match dir {
                    Dir::Up => self.keys.up = true,
                    Dir::Down => self.keys.down = true,
                    Dir::Left => self.keys.left = true,
                    Dir::Right => self.keys.right = true,
                }
            }
        }
    }

    /// Takes the look once its thread has read it, and hands its pictures to the renderer
    /// straight away, so that the menu opens at once.
    fn poll_look(&mut self, shape: Shape) {
        let Look::Loading(rx) = &self.look else { return };
        self.look = match rx.try_recv() {
            Ok(Some(read)) => {
                self.monitors = read.monitors;
                Look::Ready(Box::new(read.theme))
            }
            Ok(None) => {
                eprintln!("[menu] the settings menu cannot be drawn: the launcher's look could not be read from the game's files");
                Look::Failed
            }
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                eprintln!("[menu] the settings menu cannot be drawn: reading its look stopped early");
                Look::Failed
            }
        };
        if matches!(self.look, Look::Ready(_)) {
            self.run(shape, |_| {});
        }
    }

    /// Runs one egui frame of `ui` at `shape`, keeping what it changed of its pictures.
    fn run(&mut self, shape: Shape, ui: impl FnMut(&egui::Context)) -> egui::FullOutput {
        let events = std::mem::take(&mut self.events);
        run_egui(&self.ctx, events, &mut self.textures, self.start.elapsed().as_secs_f64(), self.max_texture_side, shape.size(), shape.pixels_per_point, ui)
    }

    /// A frame of another page in this menu's look. `None` while the look is not read.
    pub fn draw_other(&mut self, events: Vec<egui::Event>, nav: NavInput, shape: Shape, sounds: &dyn Sounds, mut page: impl FnMut(&egui::Context, &Cx)) -> Option<MenuFrame> {
        let SettingsMenu { ctx, textures, look, screen, start, max_texture_side, .. } = self;
        let Look::Ready(theme) = &*look else { return None };
        theme.show_prompts(sb4_input::prompts());
        let time = start.elapsed().as_secs_f64();
        let output = run_egui(ctx, events, textures, time, *max_texture_side, shape.size(), shape.pixels_per_point, |ctx| {
            note_hand(ctx, &nav);
            let cx = Cx { theme, sounds, s: interface_scale(ctx.screen_rect()), time, nav, last_hovered: screen.last_hovered, hovered: Cell::new(None) };
            page(ctx, &cx);
            screen.last_hovered = cx.hovered.get();
        });
        let primitives = Arc::new(ctx.tessellate(output.shapes, output.pixels_per_point));
        let page = crate::painter::Page { primitives, size: shape.size(), whole: false, patches: Vec::new() };
        Some(MenuFrame { page: Some(page), textures: std::mem::take(textures) })
    }

    /// Has `load` make pictures for [`SettingsMenu::draw_other`].
    pub fn prepare(&self, load: impl FnOnce(&egui::Context)) {
        load(&self.ctx);
    }

    #[cfg(test)]
    pub fn place_of(&self, id: egui::Id) -> Rect {
        self.ctx.read_response(id).expect("it was drawn").rect
    }

    /// Whether the look could not be read, so that nothing can be drawn in it.
    pub fn failed(&self) -> bool {
        matches!(self.look, Look::Failed)
    }

    /// Whether what was changed could not be written to the settings file (it is tried again
    /// every second): the screen says so in place of "Saved", for as long as it is so.
    pub fn set_unsaved(&mut self, unsaved: bool) {
        self.unsaved = unsaved;
        if unsaved {
            self.screen.saved_at = None;
            let time = self.start.elapsed().as_secs_f64();
            sb4_look::page::show_toast(&mut self.screen.toast, "Couldn't save your settings. Trying again...", time);
            // Drawn at the next step, whatever is or is not pressed.
            self.drawn = None;
        }
    }

    /// Draws the screen with the presses noted since it was last drawn.
    fn draw(&mut self, now: Instant, world: &World, effects: &mut Vec<Effect>) -> MenuFrame {
        let keys = std::mem::take(&mut self.keys);
        let before = self.settings.clone();
        let time = self.start.elapsed().as_secs_f64();
        // A binding prompt takes what is pressed first; the press it took is not also a move.
        let prompted = self.screen.capture.is_some();
        settings::update_capture(&mut self.screen.capture, &mut self.settings.input, &mut self.screen.toast, time, world.held, &mut self.presses);
        let keys = if prompted { NavInput::default() } else { keys };

        let recenter = Cell::new(false);
        let reload_pack = Cell::new(false);
        let tabs = self.tabs();
        let mut left = None;
        let output = {
            let SettingsMenu { ctx, events, textures, look, settings, screen, monitors, running, max_texture_side, .. } = self;
            let Look::Ready(theme) = &*look else { unreachable!("drawn only with the look read") };
            let pad = PadView(world.pad);
            let scene = Scene {
                theme,
                keys,
                time,
                tabs,
                host: Host {
                    monitors,
                    audio_devices: world.audio_devices,
                    audio_status: world.audio_status,
                    hd_pack: running.hd_pack,
                    textures: sb4_look::settings::Textures {
                        // The count is of the folder as the game last read it: of another one
                        // chosen since (in the launcher), nothing is known here.
                        pack_files: crate::texture_pack_files(settings.graphics.texture_pack_folder.as_deref()).or(
                            running.texture_pack_files.filter(|_| settings.graphics.texture_pack_folder == running.settings.graphics.texture_pack_folder),
                        ),
                        dump_folder: &running.texture_dump,
                        choose_pack: None,
                        reload_pack: Some(&reload_pack),
                    },
                    world: 0,
                    pad: &pad,
                    held: world.held,
                    running: Some(&running.settings),
                    hdr_active: running.hdr_active,
                    screen: Some(running.screen),
                    gpus: &running.gpus,
                    kits: running.kits,
                    online: crate::coop_panel::online(),
                    region: running.region,
                },
                in_headset: running.in_headset,
                recenter: &recenter,
                sounds: world.sounds,
                insets: world.shape.room.insets,
            };
            let events = std::mem::take(events);
            run_egui(ctx, events, textures, time, *max_texture_side, world.shape.size(), world.shape.pixels_per_point, |ctx| left = draw_screen(ctx, &scene, settings, screen))
        };
        self.drawn = Some(now);
        if self.settings != before {
            self.screen.saved_at = (!self.unsaved).then_some(time);
            effects.push(Effect::Changed { before: Box::new(before), after: Box::new(self.settings.clone()) });
        }
        if recenter.get() {
            effects.push(Effect::Recenter);
        }
        if reload_pack.get() {
            effects.push(Effect::ReloadTexturePack);
        }
        match left {
            Some(Leave::Quit) => effects.push(Effect::Quit),
            Some(Leave::Restart) => effects.push(Effect::Restart),
            Some(Leave::Back) | None => {}
        }
        // Back on the menu of pages (or Resume) closes the menu; so do quitting and restarting.
        if left.is_some() {
            self.close();
        }
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let textures = std::mem::take(&mut self.textures);
        self.showing = self.open;
        self.touch = None;
        // The HDR calibration's test patches, for the renderer to show at their true brightness.
        let patches = settings::take_patches(&self.ctx)
            .into_iter()
            .map(|p| crate::painter::Patch { rect: [p.rect.left(), p.rect.top(), p.rect.right(), p.rect.bottom()], levels: p.levels, signal: p.signal, compare: p.compare })
            .collect();
        let page = self.open.then(|| Page { primitives: Arc::new(primitives), size: world.shape.size(), whole: false, patches });
        MenuFrame { page, textures }
    }
}

/// Runs one egui frame of `ui` on a screen of `size` points with `events`, at `time` seconds,
/// adding what it changed of its pictures to `textures`.
#[allow(clippy::too_many_arguments)]
fn run_egui(
    ctx: &egui::Context,
    mut events: Vec<egui::Event>,
    textures: &mut egui::TexturesDelta,
    time: f64,
    max_texture_side: usize,
    size: [f32; 2],
    pixels_per_point: f32,
    ui: impl FnMut(&egui::Context),
) -> egui::FullOutput {
    // A lifted finger points nowhere: the way to where the next one lands would count as dragged.
    let lifted = |event: &egui::Event| matches!(event, egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. });
    if let Some(at) = events.iter().rposition(lifted).filter(|_| phone()) {
        events.insert(at + 1, egui::Event::PointerGone);
    }
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(size[0], size[1]))),
        max_texture_side: Some(max_texture_side),
        time: Some(time),
        focused: true,
        events,
        ..Default::default()
    };
    input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(pixels_per_point.max(0.25));
    let mut output = ctx.run(input, ui);
    textures.append(std::mem::take(&mut output.textures_delta));
    output
}

/// Reads the launcher's look from the game's files (with the HD pack's copies, for this thread
/// only) and makes it ready to draw with in `ctx`.
fn read_look(ctx: &egui::Context, look: &LookFiles) -> Option<Theme> {
    let game = GameDir { files: look.files.clone(), sys: look.files.parent().map(|p| p.join("sys")) };
    let assets = sb4_formats::hd::with_pack(look.hd_pack.as_deref(), || load_menu(&game, &look.overrides));
    Theme::from_assets(ctx, assets)
}

/// What one frame of the screen is drawn from, beside the settings and the screen's own state.
struct Scene<'a> {
    theme: &'a Theme,
    keys: NavInput,
    time: f64,
    tabs: &'a [Tab],
    host: Host<'a>,
    in_headset: bool,
    recenter: &'a Cell<bool>,
    sounds: &'a dyn Sounds,
    /// See [`Room::insets`].
    insets: [f32; 4],
}

/// One frame of the menu: the launcher's settings screen over the darkened game, laid out as
/// in the launcher's window (below where its title strip is) or on its phone screens, with the
/// button hints at the foot. Returns how the player left it, when they did: to quit or restart only once they
/// said yes.
fn draw_screen(ctx: &egui::Context, scene: &Scene, settings: &mut Settings, screen: &mut ScreenState) -> Option<Leave> {
    let Scene { theme, time, tabs, host, in_headset, recenter, sounds, .. } = scene;
    note_hand(ctx, &scene.keys);
    let rect = ctx.screen_rect();
    let s = interface_scale(rect);
    // While a prompt waits for a key or button, nothing else hears the keys; while a list is
    // open, it has them.
    let nav = if screen.capture.is_some() { NavInput::default() } else { scene.keys };
    // The hints show the buttons of what is played on, as the game's own prompts do.
    theme.show_prompts(sb4_input::prompts());
    let cx = Cx { theme, sounds: *sounds, s, time: *time, nav, last_hovered: screen.last_hovered, hovered: Cell::new(None) };
    // Asked on an earlier frame: the press that chose Quit Game does not answer it as well.
    let asked = screen.asked.map(|(what, _)| what);
    // The HDR calibration has the keys while it is open (and the press that closes it).
    let calibrating = settings::calibrating(ctx);
    let screen_nav = if screen.popup.is_some() || asked.is_some() || calibrating { NavInput::default() } else { nav };
    let mode_note = match (settings.vr.enabled, *in_headset) {
        (true, false) => Some("VR mode comes on the next time the game starts."),
        (false, true) => Some("VR mode goes off the next time the game starts."),
        _ => None,
    };
    let mut left = None;
    // (Not under the calibration, which is seen beside the game's own picture.)
    egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
        if calibrating {
            return;
        }
        theme.fill(ui.painter(), rect, fade(DIM_COLOUR, DIM));
        settings::column_shade(ui.painter(), &cx, rect);
        let area = if phone() {
            let [left, top, right, bottom] = scene.insets;
            Rect::from_min_max(rect.min + vec2(left, top), rect.max - vec2(right, bottom))
        } else {
            Rect::from_min_max(pos2(rect.left(), rect.top() + settings::TITLE_STRIP * s), rect.max)
        };
        let l = settings::layout(area, s, theme.logo_aspect());
        // (A page has the whole of a small phone's screen.)
        if l.whole.is_none() || screen.focus == Focus::Menu {
            settings::header(ui.painter(), &cx, &l, NAME);
        }
        let mut asked = || {
            recenter.set(true);
            if *in_headset {
                "The screen is now in front of where you are looking."
            } else {
                "Recentering works while the game is running in VR."
            }
        };
        left = settings::settings_screen(
            ui,
            &cx,
            &l,
            screen_nav,
            settings::Screen {
                tabs,
                in_game: true,
                tab: &mut screen.tab,
                cursor: &mut screen.cursor,
                focus: &mut screen.focus,
                row: &mut screen.row,
                row_count: &mut screen.row_count,
                row_moved: &mut screen.row_moved,
                saved_at: screen.saved_at,
            },
            Pages {
                settings,
                popup: &mut screen.popup,
                picked: &mut screen.picked,
                toast: &mut screen.toast,
                capture: &mut screen.capture,
                bind_column: &mut screen.bind_column,
            },
            host,
            VrHost { recenter: &mut asked, mode_note },
        );
        if !by_finger() {
            page::button_hints(ui.painter(), &cx, l.footer, settings::hints(screen.focus), true);
        }
    });
    page::draw_popup(&mut screen.popup, &mut screen.picked, ctx, &cx, rect);
    settings::draw_capture(&mut screen.capture, ctx, &cx, rect);
    // Closed in a game that was started to show it and nothing else: the game ends, unasked.
    if settings::draw_calibration(ctx, &cx, rect, &mut settings.display, &host, host.hdr_active) == Some(true) {
        return Some(Leave::Quit);
    }
    if let Some(what @ (Leave::Quit | Leave::Restart)) = left {
        // Asked from the next frame on, with the keys on "Keep Playing".
        screen.asked = Some((what, 1));
        left = None;
    } else if let (Some(what), Some((_, focus))) = (asked, &mut screen.asked) {
        let lines = ["What you did since the game last saved is lost.".to_string()];
        let (name, title, yes) = match what {
            Leave::Restart => ("restart", "Restart the game?", "Restart Game"),
            _ => ("quit", "Quit the game?", "Quit Game"),
        };
        match settings::question(ctx, &cx, rect, name, title, &lines, [yes, "Keep Playing"], focus) {
            Some(true) => left = Some(what),
            Some(false) => screen.asked = None,
            None => {}
        }
    }
    page::draw_toast(ctx, &cx, &mut screen.toast);
    screen.last_hovered = cx.hovered.get();
    left
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use sb4_look::monitors::Mode;
    use sb4_look::ui::Silent;
    use sb4_settings::{Action, Key, PadButton, ScreenCurve, VR_SCREEN_WIDTH};
    #[cfg(not(target_os = "macos"))]
    use sb4_settings::{VrSettings, VrView};

    #[test]
    fn a_tap_lands_on_the_same_place_of_a_layout_on_a_phone() {
        for height in [360.0, PAGE_HEIGHT] {
            let shape = Shape { aspect: 2.0, pixels_per_point: 2.0, room: Room { height, insets: [0.0; 4] } };
            let [w, h] = shape.size();
            assert_eq!(shape.on_layout([w / 2.0, h / 2.0]), [0.0, 0.0]);
            assert_eq!(shape.on_layout([w, h]), [HEIGHT, -HEIGHT / 2.0]);
        }
    }

    pub(crate) const SHAPE: Shape = Shape { aspect: 16.0 / 9.0, pixels_per_point: 1.5, room: Room { height: PAGE_HEIGHT, insets: [0.0; 4] } };

    fn world(current: &Settings) -> World<'_> {
        World { current, shape: SHAPE, held: &[], pad: None, audio_devices: &[], audio_status: (false, "No sound in this test"), sounds: &Silent, touch: None }
    }

    /// One monitor, whatever this machine has.
    fn monitor() -> Monitor {
        let m = |width, height, refresh| Mode { width, height, refresh };
        Monitor {
            device: r"\\.\DISPLAY1".into(),
            id: "test".into(),
            label: "1: Test (2560x1440, primary)".into(),
            primary: true,
            current: m(2560, 1440, 144),
            modes: vec![m(1920, 1080, 60), m(2560, 1440, 60), m(2560, 1440, 144)],
        }
    }

    /// A menu with the look of the test game the launcher's tests use: of a normal game, or
    /// (`headset`) of one played in a headset.
    pub(crate) fn menu(headset: bool, name: &str) -> SettingsMenu {
        let root = sb4_look::assets::tests::build_test_game(&format!("render-settings-menu-{name}"));
        let look = LookFiles { files: root.join("files"), hd_pack: None, overrides: ThemeOverrides::default() };
        let running = Running { settings: Settings::default(), vr_page: headset, in_headset: headset, hd_pack: true, texture_pack_files: None, texture_dump: PathBuf::new(), hdr_active: false, screen: None, gpus: Vec::new(), kits: Default::default(), region: Default::default() };
        let mut menu = SettingsMenu::new(running, Some(look), 8192);
        let waited = Instant::now();
        while matches!(menu.look, Look::Loading(_)) && waited.elapsed() < Duration::from_secs(20) {
            menu.poll_look(SHAPE);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(menu.look, Look::Ready(_)), "the test game's look is read");
        menu.monitors = vec![monitor()];
        menu
    }

    /// A press and its release, each drawn.
    fn press(menu: &mut SettingsMenu, nav: Nav, at: &mut Instant, current: &Settings) -> Update {
        let mut first = menu.update(nav, *at, &world(current));
        *at += Duration::from_millis(20);
        let second = menu.update(Nav::default(), *at, &world(current));
        *at += Duration::from_millis(20);
        first.effects.extend(second.effects);
        if second.frame.is_some() {
            first.frame = second.frame;
        }
        first
    }

    fn open(menu: &mut SettingsMenu, at: &mut Instant, current: &Settings) {
        menu.toggle(current);
        // Drawn twice: the first frame lays the rows out.
        press(menu, Nav::default(), at, current);
    }

    const NONE: Nav = Nav { up: false, down: false, left: false, right: false, accept: false, back: false, both_sticks: false, menu: false };
    const UP: Nav = Nav { up: true, ..NONE };
    const DOWN: Nav = Nav { down: true, ..NONE };
    const LEFT: Nav = Nav { left: true, ..NONE };
    const RIGHT: Nav = Nav { right: true, ..NONE };
    const ACCEPT: Nav = Nav { accept: true, ..NONE };
    const BACK: Nav = Nav { back: true, ..NONE };

    fn changes(update: &Update) -> Vec<(Settings, Settings)> {
        update
            .effects
            .iter()
            .filter_map(|e| if let Effect::Changed { before, after } = e { Some(((**before).clone(), (**after).clone())) } else { None })
            .collect()
    }

    #[test]
    fn the_hdr_calibration_changes_every_setting_with_the_keys() {
        // With HDR off and the picture not in HDR, as a new player has it.
        let mut menu = menu(false, "calibration");
        let current = Settings::default();
        assert!(!current.display.hdr);
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        sb4_look::settings::open_calibration(&menu.ctx, false);
        press(&mut menu, NONE, &mut at, &current);
        let mut step = |menu: &mut SettingsMenu, nav: Nav| -> Option<(Settings, Settings)> { changes(&press(menu, nav, &mut at, &current)).pop() };
        // Step 1, max brightness: from automatic to what automatic was, then on by steps.
        let (_, after) = step(&mut menu, RIGHT).expect("max brightness moves");
        assert!((200..=4000).contains(&after.display.hdr_peak), "{}", after.display.hdr_peak);
        // (The first step lands on the next of the slider's own.)
        let (_, again) = step(&mut menu, RIGHT).expect("and again");
        let (was, is) = (after.display.hdr_peak, again.display.hdr_peak);
        assert!(is > was && is - was <= 50 && is % 50 == 0, "{was} to {is}");
        // Down to the buttons, which start on Next: on to step 2.
        step(&mut menu, DOWN);
        assert!(step(&mut menu, ACCEPT).is_none());
        // Step 2, paper white, and back to automatic at the bottom.
        let (_, after) = step(&mut menu, RIGHT).expect("paper white moves");
        let paper = after.display.hdr_paper_white;
        assert!((80..=500).contains(&paper), "{paper}");
        for _ in 0..60 {
            step(&mut menu, LEFT);
        }
        let (_, after) = step(&mut menu, RIGHT).expect("up from automatic");
        assert_eq!(after.display.hdr_paper_white, paper);
        // Reset (left of Next) puts the step's setting back to automatic; then Next.
        step(&mut menu, DOWN);
        step(&mut menu, LEFT);
        let (_, after) = step(&mut menu, ACCEPT).expect("reset");
        assert_eq!(after.display.hdr_paper_white, 0);
        step(&mut menu, RIGHT);
        assert!(step(&mut menu, ACCEPT).is_none());
        // Step 3, the shadows, by steps of 5.
        let (_, after) = step(&mut menu, RIGHT).expect("shadows");
        assert_eq!(after.display.hdr_black_level, 5);
        step(&mut menu, DOWN);
        step(&mut menu, ACCEPT);
        // Step 4: the midpoint from automatic to what automatic was (the world's white at paper
        // white, here the reference white), then highlights, saturation and glow by steps.
        let (_, after) = step(&mut menu, RIGHT).expect("midpoint");
        assert_eq!(after.display.hdr_midpoint, 100);
        for (field, was, by) in [("highlights", 40, 5), ("saturation", 0, 5), ("glow", 100, 10)] {
            step(&mut menu, DOWN);
            let (_, after) = step(&mut menu, RIGHT).expect(field);
            let d = &after.display;
            let value = match field {
                "highlights" => d.hdr_highlights,
                "saturation" => d.hdr_saturation,
                _ => d.hdr_glow,
            };
            assert_eq!(value, was + by, "{field}");
        }
        // Compare changes no setting.
        step(&mut menu, DOWN);
        assert!(step(&mut menu, RIGHT).is_none());
        // Done closes it, and the menu has its keys back.
        step(&mut menu, DOWN);
        step(&mut menu, ACCEPT);
        assert!(!sb4_look::settings::calibrating(&menu.ctx));
    }

    // HDR is off on macOS, with none of its settings on the page.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_display_pages_hdr_settings_change_with_hdr_off() {
        let mut menu = menu(false, "hdr-off");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        // Into the Display page, then every row down it, each moved once.
        press(&mut menu, ACCEPT, &mut at, &current);
        let mut moved = std::collections::HashSet::new();
        for _ in 0..60 {
            for (before, after) in changes(&press(&mut menu, RIGHT, &mut at, &current)) {
                let (b, a) = (&before.display, &after.display);
                for (name, changed) in [
                    ("peak", b.hdr_peak != a.hdr_peak),
                    ("paper", b.hdr_paper_white != a.hdr_paper_white),
                    ("midpoint", b.hdr_midpoint != a.hdr_midpoint),
                    ("highlights", b.hdr_highlights != a.hdr_highlights),
                    ("saturation", b.hdr_saturation != a.hdr_saturation),
                    ("glow", b.hdr_glow != a.hdr_glow),
                    ("signal", b.hdr_signal != a.hdr_signal),
                ] {
                    if changed {
                        moved.insert(name);
                    }
                }
            }
            press(&mut menu, DOWN, &mut at, &current);
        }
        for name in ["peak", "paper", "midpoint", "highlights", "saturation", "glow", "signal"] {
            assert!(moved.contains(name), "{name} cannot be changed with HDR off: {moved:?}");
        }
    }

    /// On macOS the Display page has no HDR settings until the screen has said that it can show
    /// EDR: moving every row changes none of them.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_display_page_has_no_hdr_settings_until_the_screen_says_it_can() {
        let mut menu = menu(false, "hdr-mac");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        let mut rows = 0;
        for _ in 0..60 {
            for (before, after) in changes(&press(&mut menu, RIGHT, &mut at, &current)) {
                let mut hdr = after.display.clone();
                (hdr.hdr_peak, hdr.hdr_paper_white, hdr.hdr_midpoint) = (before.display.hdr_peak, before.display.hdr_paper_white, before.display.hdr_midpoint);
                (hdr.hdr_highlights, hdr.hdr_saturation, hdr.hdr_glow, hdr.hdr_signal) =
                    (before.display.hdr_highlights, before.display.hdr_saturation, before.display.hdr_glow, before.display.hdr_signal);
                assert_eq!(hdr, after.display, "row {} changed an HDR setting", menu.screen.row);
                rows += 1;
            }
            press(&mut menu, DOWN, &mut at, &current);
        }
        assert!(rows > 0, "the page's other rows still change something");
    }

    /// On macOS the HDR settings are on the Display page where the screen can show EDR, as on
    /// Windows but for the format (a Mac's is always the same), and not where it cannot.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_display_pages_hdr_settings_follow_what_a_macs_screen_can_show() {
        for (screen, shown) in [(sb4_look::hdr::edr_screen(16.0, 4.0), true), (sb4_look::hdr::edr_screen(1.0, 1.0), false)] {
            let mut menu = menu(false, "hdr-mac-screen");
            menu.set_screen(Some(screen));
            let current = Settings::default();
            let mut at = Instant::now();
            open(&mut menu, &mut at, &current);
            press(&mut menu, ACCEPT, &mut at, &current);
            let mut moved = std::collections::HashSet::new();
            for _ in 0..60 {
                for (before, after) in changes(&press(&mut menu, RIGHT, &mut at, &current)) {
                    let (b, a) = (&before.display, &after.display);
                    for (name, changed) in [
                        ("peak", b.hdr_peak != a.hdr_peak),
                        ("paper", b.hdr_paper_white != a.hdr_paper_white),
                        ("midpoint", b.hdr_midpoint != a.hdr_midpoint),
                        ("highlights", b.hdr_highlights != a.hdr_highlights),
                        ("saturation", b.hdr_saturation != a.hdr_saturation),
                        ("glow", b.hdr_glow != a.hdr_glow),
                        ("signal", b.hdr_signal != a.hdr_signal),
                    ] {
                        if changed {
                            moved.insert(name);
                        }
                    }
                }
                press(&mut menu, DOWN, &mut at, &current);
            }
            for name in ["peak", "paper", "midpoint", "highlights", "saturation", "glow"] {
                assert_eq!(moved.contains(name), shown, "{name}, on a screen that can show EDR: {shown}; moved {moved:?}");
            }
            assert!(!moved.contains("signal"), "a Mac has no HDR format to choose");
        }
    }

    #[test]
    fn a_normal_game_has_the_launchers_pages_without_vr() {
        let mut menu = menu(false, "pages");
        assert_eq!(menu.tabs(), [Tab::Display, Tab::Graphics, Tab::Audio, Tab::Controls, Tab::Game]);
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        assert!(menu.is_open());
        assert_eq!((menu.screen.tab, menu.screen.focus, menu.screen.cursor), (Tab::Display, Focus::Menu, 1));
        // Down the menu: every page in turn, then Restart Game and Quit Game, and round to Resume and the first; never VR.
        let mut seen = vec![menu.screen.tab];
        for _ in 0..4 {
            press(&mut menu, DOWN, &mut at, &current);
            seen.push(menu.screen.tab);
        }
        assert_eq!(seen, [Tab::Display, Tab::Graphics, Tab::Audio, Tab::Controls, Tab::Game]);
        press(&mut menu, DOWN, &mut at, &current);
        assert_eq!((menu.screen.cursor, menu.screen.tab), (6, Tab::Game), "on Restart Game, the last page stays up");
        press(&mut menu, DOWN, &mut at, &current);
        assert_eq!((menu.screen.cursor, menu.screen.tab), (7, Tab::Game), "and on Quit Game");
        press(&mut menu, DOWN, &mut at, &current);
        assert_eq!((menu.screen.cursor, menu.screen.tab), (0, Tab::Game), "and on Resume");
        press(&mut menu, DOWN, &mut at, &current);
        assert_eq!((menu.screen.cursor, menu.screen.tab), (1, Tab::Display));
        // The headset's menu has the VR page as well.
        assert_eq!(self::menu(true, "pages-vr").tabs(), Tab::ALL);
    }

    #[test]
    fn graphics_options_change_at_once_and_say_what_changed() {
        let mut menu = menu(false, "graphics");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        press(&mut menu, DOWN, &mut at, &current);
        // A carries on into the page, at its first row: the preset.
        press(&mut menu, ACCEPT, &mut at, &current);
        assert_eq!((menu.screen.tab, menu.screen.focus, menu.screen.row), (Tab::Graphics, Focus::Panel, 0));
        let presets = sb4_settings::Preset::ALL;
        let was = presets.iter().position(|p| Some(*p) == sb4_settings::Preset::of(&current.graphics)).unwrap();
        let update = press(&mut menu, LEFT, &mut at, &current);
        let changed = changes(&update);
        assert_eq!(changed.len(), 1, "{:?}", update.effects);
        assert_eq!(changed[0].0, current, "each change says what it was before");
        assert_eq!(sb4_settings::Preset::of(&changed[0].1.graphics), Some(presets[was - 1]));
        assert!(menu.screen.saved_at.is_some(), "saved, and the window says so");
        // And back with Right: the preset's settings as they were.
        press(&mut menu, RIGHT, &mut at, &current);
        assert_eq!(sb4_settings::Preset::of(&menu.settings.graphics), Some(presets[was]));
        let _ = FramerateCap::ALL;
        // Everything but graphics is as it was.
        assert_eq!(Settings { graphics: current.graphics.clone(), ..menu.settings.clone() }, current);
    }

    #[test]
    fn back_leaves_the_page_then_the_menu_and_resume_closes_it() {
        let mut menu = menu(false, "back");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        press(&mut menu, RIGHT, &mut at, &current);
        assert_eq!(menu.screen.focus, Focus::Menu, "Right stays on the menu");
        press(&mut menu, ACCEPT, &mut at, &current);
        assert_eq!(menu.screen.focus, Focus::Panel, "Select moves into the page");
        press(&mut menu, BACK, &mut at, &current);
        assert!(menu.is_open());
        assert_eq!(menu.screen.focus, Focus::Menu, "B goes back to the menu of pages");
        let update = press(&mut menu, BACK, &mut at, &current);
        assert!(!menu.is_open(), "B on the menu closes it");
        assert!(update.frame.is_some_and(|f| f.page.is_none()), "the renderer is told to hide it");
        // Resume, above the first page, closes it too; it opens again on the page it was on.
        open(&mut menu, &mut at, &current);
        press(&mut menu, DOWN, &mut at, &current);
        press(&mut menu, UP, &mut at, &current);
        press(&mut menu, UP, &mut at, &current);
        assert_eq!(menu.screen.cursor, 0, "Up from the first page is Resume");
        let update = press(&mut menu, ACCEPT, &mut at, &current);
        assert!(!menu.is_open() && !update.effects.contains(&Effect::Quit));
        menu.screen.tab = Tab::Audio;
        open(&mut menu, &mut at, &current);
        assert_eq!((menu.screen.tab, menu.screen.cursor, menu.screen.focus), (Tab::Audio, 3, Focus::Menu));
    }

    /// Restart Game and Quit Game are last, in the window and in a headset. Each asks first,
    /// on "Keep Playing", and acts only on a yes: the one asked, never the other.
    #[test]
    fn restart_game_and_quit_game_ask_and_then_act() {
        for (headset, what, effect, other) in [
            (false, Leave::Quit, Effect::Quit, Effect::Restart),
            (true, Leave::Quit, Effect::Quit, Effect::Restart),
            (false, Leave::Restart, Effect::Restart, Effect::Quit),
            (true, Leave::Restart, Effect::Restart, Effect::Quit),
        ] {
            let mut menu = menu(headset, &format!("ask-{what:?}-{headset}"));
            let current = Settings::default();
            let mut at = Instant::now();
            open(&mut menu, &mut at, &current);
            if headset {
                press(&mut menu, BACK, &mut at, &current);
            }
            // After Resume and the pages, Restart Game, then Quit Game.
            let item = 1 + menu.tabs().len() + if what == Leave::Restart { 0 } else { 1 };
            while menu.screen.cursor != item {
                press(&mut menu, DOWN, &mut at, &current);
            }
            let acts = |update: &Update| update.effects.contains(&effect) || update.effects.contains(&other);
            let update = press(&mut menu, ACCEPT, &mut at, &current);
            assert!(!acts(&update) && menu.is_open());
            assert_eq!(menu.screen.asked, Some((what, 1)), "asked, on the button that does nothing");
            // No, both ways: the menu is still there, on the item.
            for no in [ACCEPT, BACK] {
                menu.screen.asked = Some((what, 1));
                assert!(!acts(&press(&mut menu, no, &mut at, &current)));
                assert!(menu.is_open() && menu.screen.asked.is_none());
                assert_eq!(menu.screen.cursor, item);
            }
            // Closed while it asks (F2), it does not ask when it opens again.
            press(&mut menu, ACCEPT, &mut at, &current);
            assert!(menu.screen.asked.is_some());
            menu.toggle(&current);
            assert!(menu.screen.asked.is_none());
            open(&mut menu, &mut at, &current);
            assert!(menu.screen.asked.is_none());
            if headset {
                press(&mut menu, BACK, &mut at, &current);
            }
            while menu.screen.cursor != item {
                press(&mut menu, DOWN, &mut at, &current);
            }
            press(&mut menu, ACCEPT, &mut at, &current);
            press(&mut menu, LEFT, &mut at, &current);
            assert_eq!(menu.screen.asked, Some((what, 0)));
            let update = press(&mut menu, ACCEPT, &mut at, &current);
            assert!(update.effects.contains(&effect) && !update.effects.contains(&other), "{:?}", update.effects);
            assert!(!menu.is_open());
        }
    }

    #[test]
    fn the_game_page_sets_what_the_game_does_in_the_background() {
        let mut menu = menu(false, "game-page");
        let current = Settings::default();
        let mut at = Instant::now();
        menu.start_on(Tab::Game);
        open(&mut menu, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        assert_eq!((menu.screen.tab, menu.screen.focus, menu.screen.row), (Tab::Game, Focus::Panel, 0));
        let update = press(&mut menu, RIGHT, &mut at, &current);
        assert_eq!(changes(&update)[0].1.play.in_background, sb4_settings::InBackground::Mute);
        press(&mut menu, DOWN, &mut at, &current);
        // Automatic comes first, so one step right is English.
        let update = press(&mut menu, RIGHT, &mut at, &current);
        assert_eq!(changes(&update)[0].1.play.language, sb4_settings::Language::English);
        // Everything but the game's own table is as it was.
        assert_eq!(Settings { play: current.play.clone(), ..menu.settings.clone() }, current);
    }

    #[test]
    fn the_audio_page_changes_the_master_volume_in_the_launchers_steps() {
        let mut menu = menu(false, "audio");
        let current = Settings::default();
        let mut at = Instant::now();
        menu.start_on(Tab::Audio);
        open(&mut menu, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        assert_eq!((menu.screen.tab, menu.screen.focus, menu.screen.row), (Tab::Audio, Focus::Panel, 0));
        let update = press(&mut menu, LEFT, &mut at, &current);
        assert!((changes(&update)[0].1.audio.master_volume - 0.95).abs() < 1e-4);
        for _ in 0..30 {
            press(&mut menu, LEFT, &mut at, &current);
        }
        assert_eq!(menu.settings.audio.master_volume, 0.0);
    }

    /// Interface sounds as they would be played: which, and how loud.
    #[derive(Default)]
    struct Heard(std::cell::RefCell<Vec<(String, f32)>>);

    impl Sounds for Heard {
        fn play(&self, sound: &sb4_look::assets::Sound, level: f32) {
            self.0.borrow_mut().push((sound.source.clone(), level));
        }
    }

    #[test]
    fn moving_selecting_and_going_back_make_the_launchers_sounds_at_its_levels() {
        let mut menu = menu(false, "sounds");
        let current = Settings::default();
        let heard = Heard::default();
        let mut at = Instant::now();
        let mut press = |menu: &mut SettingsMenu, nav: Nav| {
            for nav in [nav, NONE] {
                menu.update(nav, at, &World { sounds: &heard, ..world(&current) });
                at += Duration::from_millis(20);
            }
        };
        menu.toggle(&current);
        press(&mut menu, NONE);
        assert!(heard.0.borrow().is_empty(), "opening it and drawing it make no sound");
        // Down the menu of pages, into a page, back out of it, and out of the menu.
        press(&mut menu, DOWN);
        press(&mut menu, ACCEPT);
        press(&mut menu, BACK);
        press(&mut menu, BACK);
        assert!(!menu.is_open());
        let Look::Ready(theme) = &menu.look else { unreachable!() };
        let source = |s: &Option<sb4_look::assets::Sound>| s.as_ref().expect("the test game has the four sounds").source.clone();
        assert_eq!(
            *heard.0.borrow(),
            [(source(&theme.sounds.hover), 0.16), (source(&theme.sounds.select), 0.32), (source(&theme.sounds.back), 0.32)],
            "the launcher's sound for each, at the launcher's level"
        );
    }

    #[test]
    fn popping_up_makes_the_games_pause_sound_however_it_is_opened() {
        let mut menu = menu(false, "open-sound");
        let current = Settings::default();
        let heard = Heard::default();
        // The test game has no sound bank, so no pause sound of its own: one stands in.
        let Look::Ready(theme) = &mut menu.look else { unreachable!() };
        let mut pop = theme.sounds.play.clone().expect("the test game has the four sounds");
        pop.source = "pop".into();
        theme.sounds.open = Some(pop);
        let mut at = Instant::now();
        let mut look = |menu: &mut SettingsMenu, nav: Nav, after: u64| {
            at += Duration::from_millis(after);
            menu.update(nav, at, &World { sounds: &heard, ..world(&current) });
        };
        let pops = || heard.0.borrow().iter().filter(|(source, level)| source == "pop" && *level == 0.42).count();
        // Toggled from outside (the F2 key): heard at the next look, once, and closing is silent.
        look(&mut menu, NONE, 20);
        assert!(heard.0.borrow().is_empty());
        menu.toggle(&current);
        look(&mut menu, NONE, 20);
        look(&mut menu, NONE, 20);
        assert_eq!((pops(), heard.0.borrow().len()), (1, 1));
        // Still open once the sound's own gap is over: it does not play again.
        std::thread::sleep(Duration::from_millis(450));
        look(&mut menu, NONE, 20);
        assert_eq!((pops(), heard.0.borrow().len()), (1, 1));
        menu.toggle(&current);
        look(&mut menu, NONE, 20);
        assert_eq!((menu.is_open(), heard.0.borrow().len()), (false, 1));
        // Both sticks held (a gamepad, or a headset's controllers): heard when it opens. The
        // same sound does not play twice within its gap, which runs on the real clock.
        std::thread::sleep(Duration::from_millis(450));
        let both = Nav { both_sticks: true, ..NONE };
        look(&mut menu, both, 20);
        assert_eq!(pops(), 1);
        look(&mut menu, both, CHORD_HOLD.as_millis() as u64 + 20);
        assert!(menu.is_open());
        assert_eq!(pops(), 2);
        std::thread::sleep(Duration::from_millis(450));
        look(&mut menu, NONE, 20);
        assert_eq!(pops(), 2);
    }

    #[test]
    fn the_audio_page_has_no_sound_test_in_the_game() {
        let mut menu = menu(false, "audio-rows");
        let current = Settings::default();
        let mut at = Instant::now();
        menu.start_on(Tab::Audio);
        open(&mut menu, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        // Master, music and effects volume, the output device, the speakers, the launcher's music
        // and the page's reset: the launcher's fourth row, "Test effects" with its "Play a
        // Sound" button, is the launcher's alone.
        assert_eq!((menu.screen.tab, menu.screen.focus, menu.screen.row_count), (Tab::Audio, Focus::Panel, 7));
        // Three rows down from the master volume is the output device, where the launcher has
        // the test: selecting it opens the list of devices.
        for _ in 0..3 {
            press(&mut menu, DOWN, &mut at, &current);
        }
        press(&mut menu, ACCEPT, &mut at, &current);
        assert!(menu.screen.popup.is_some(), "the fourth row is the output device");
    }

    /// The Controls page's row of the first binding: after the prompt style, vibration, its
    /// strength and the Wii Remote's speaker on the pad, the real Wii Remote's switch, its sensor
    /// bar and its pointer speed, the second player, the pointer's source, the pointer speed, the
    /// right stick, two dead zones, the inverted pointer
    /// and the trigger threshold, and pointing by turning, its speed, the touchpad, the shake and
    /// the tilt.
    const FIRST_BINDING: usize = 20;

    #[test]
    fn a_binding_is_taken_from_the_keyboard_and_from_the_gamepad() {
        let mut menu = menu(false, "bind");
        let current = Settings::default();
        let mut at = Instant::now();
        menu.start_on(Tab::Controls);
        open(&mut menu, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        // Past the prompt, second player, pointer and stick rows to the first binding: its
        // keyboard column.
        for _ in 0..FIRST_BINDING {
            press(&mut menu, DOWN, &mut at, &current);
        }
        assert_eq!(menu.screen.row, FIRST_BINDING);
        let action = Action::ALL[0];
        press(&mut menu, ACCEPT, &mut at, &current);
        assert!(menu.screen.capture.as_ref().is_some_and(|c| c.action == action), "A asks for a key");
        // The keys are the prompt's now: Down, held as a key, becomes the binding and moves nothing.
        let held = [InputBind::Key(Key::ArrowDown)];
        let update = menu.update(DOWN, at, &World { held: &held, ..world(&current) });
        at += Duration::from_millis(20);
        assert!(menu.screen.capture.is_none());
        assert_eq!(menu.settings.input.keyboard.get(action), Some(held[0]));
        assert_eq!(changes(&update).len(), 1, "saved as a change");
        assert_eq!(menu.screen.row, FIRST_BINDING, "the press the prompt took is not also a move");
        // Still held when the prompt has gone: not a fresh press, so nothing moves.
        menu.update(DOWN, at, &World { held: &held, ..world(&current) });
        at += Duration::from_millis(600);
        menu.update(DOWN, at, &World { held: &held, ..world(&current) });
        assert_eq!(menu.screen.row, FIRST_BINDING);
        press(&mut menu, Nav::default(), &mut at, &current);

        // The gamepad's first column, past the keyboard's alternate: Right twice, then A, then
        // a button on the pad.
        press(&mut menu, RIGHT, &mut at, &current);
        press(&mut menu, RIGHT, &mut at, &current);
        assert_eq!(menu.screen.bind_column, 2);
        press(&mut menu, ACCEPT, &mut at, &current);
        assert!(menu.screen.capture.is_some());
        let mut pad = sb4_input::Pad::default();
        pad.set_button(PadButton::North, true);
        menu.update(Nav::default(), at, &World { pad: Some(pad), ..world(&current) });
        assert!(menu.screen.capture.is_none());
        assert_eq!(menu.settings.input.gamepad.get(action), Some(GamepadBind::Button(PadButton::North)));
        // View, bound to nothing, opens and closes the menu; at a prompt it is what is bound.
        at += Duration::from_millis(20);
        press(&mut menu, Nav::default(), &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        assert!(menu.screen.capture.is_some());
        let mut pad = sb4_input::Pad::default();
        pad.set_button(PadButton::Select, true);
        let view = Nav { menu: true, ..Nav::default() };
        menu.update(view, at, &World { pad: Some(pad), ..world(&current) });
        assert!(menu.is_open() && menu.screen.capture.is_none());
        assert_eq!(menu.settings.input.gamepad.get(action), Some(GamepadBind::Button(PadButton::Select)));
        at += Duration::from_millis(20);
        menu.update(view, at, &World { pad: Some(pad), ..world(&current) });
        assert!(menu.is_open(), "still held after the prompt took it: not a press of its own");
        // Closing the menu ends a prompt.
        at += Duration::from_millis(20);
        press(&mut menu, Nav::default(), &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        assert!(menu.screen.capture.is_some());
        menu.toggle(&current);
        assert!(menu.screen.capture.is_none() && !menu.is_open());
    }

    #[test]
    fn a_display_list_takes_the_keys_and_back_closes_only_the_list() {
        let mut menu = menu(false, "list");
        // A window, whose size is chosen from a list.
        let mut current = Settings::default();
        current.display.window_mode = sb4_settings::WindowMode::Windowed;
        (current.display.width, current.display.height) = (1920, 1080);
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        // Window mode, then the monitor's list.
        press(&mut menu, DOWN, &mut at, &current);
        assert_eq!(menu.screen.row, 1);
        press(&mut menu, ACCEPT, &mut at, &current);
        assert!(menu.screen.popup.is_some(), "A opens the monitor's list");
        press(&mut menu, DOWN, &mut at, &current);
        assert_eq!(menu.screen.row, 1, "Down moves in the list, not the page");
        press(&mut menu, BACK, &mut at, &current);
        assert!(menu.screen.popup.is_none());
        assert!(menu.is_open(), "B closed the list only");
        assert_eq!(menu.screen.focus, Focus::Panel);
        // The window size's list, a row further down: picking from it changes the settings.
        press(&mut menu, DOWN, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        assert!(menu.screen.popup.is_some());
        press(&mut menu, UP, &mut at, &current);
        press(&mut menu, UP, &mut at, &current);
        let update = press(&mut menu, ACCEPT, &mut at, &current);
        let update2 = press(&mut menu, Nav::default(), &mut at, &current);
        let changed: Vec<_> = changes(&update).into_iter().chain(changes(&update2)).collect();
        assert_eq!(changed.len(), 1);
        assert_eq!((changed[0].1.display.width, changed[0].1.display.height), (2560, 1440), "the list's first line: the largest");
    }

    // A headset is never used on macOS, which has no VR runtime.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn in_a_headset_it_opens_on_the_vr_pages_view_and_changes_it_at_once() {
        let mut menu = menu(true, "view");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        assert!(menu.is_open());
        // After Resume and the five other pages; under VR mode and VR server.
        assert_eq!((menu.screen.tab, menu.screen.focus, menu.screen.row, menu.screen.cursor), (Tab::Vr, Focus::Panel, 2, 6));
        assert_eq!(current.vr.view, VrView::Theater);
        let update = press(&mut menu, RIGHT, &mut at, &current);
        let changed = changes(&update);
        assert_eq!(changed.len(), 1, "{:?}", update.effects);
        assert_eq!(changed[0].1.vr.view, VrView::Immersive);
        assert!(menu.screen.saved_at.is_some(), "saved, and the window says so");
    }

    // A headset is never used on macOS, which has no VR runtime.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn down_and_right_move_the_screen_width_in_the_launchers_steps() {
        let mut menu = menu(true, "width");
        let current = Settings { vr: VrSettings { screen_width: 4.0, ..Default::default() }, ..Default::default() };
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        // From the View, past Immersive and First person's eight rows and the theater's Place, to Width.
        for _ in 0..10 {
            press(&mut menu, DOWN, &mut at, &current);
        }
        assert_eq!(menu.screen.row, 12);
        press(&mut menu, RIGHT, &mut at, &current);
        assert!((menu.settings.vr.screen_width - 4.25).abs() < 1e-4, "{}", menu.settings.vr.screen_width);
        for _ in 0..60 {
            press(&mut menu, RIGHT, &mut at, &current);
        }
        assert_eq!(menu.settings.vr.screen_width, VR_SCREEN_WIDTH.1);
    }

    // A headset is never used on macOS, which has no VR runtime.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_held_direction_repeats_after_a_pause() {
        let mut menu = menu(true, "repeat");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        menu.update(DOWN, at, &world(&current));
        assert_eq!(menu.screen.row, 3);
        at += Duration::from_millis(200);
        menu.update(DOWN, at, &world(&current));
        assert_eq!(menu.screen.row, 3, "not yet");
        at += Duration::from_millis(250);
        menu.update(DOWN, at, &world(&current));
        assert_eq!(menu.screen.row, 4);
        at += Duration::from_millis(120);
        menu.update(DOWN, at, &world(&current));
        assert_eq!(menu.screen.row, 5);
    }

    #[test]
    fn both_sticks_held_open_and_close_it() {
        let mut menu = menu(false, "chord");
        let current = Settings::default();
        let mut at = Instant::now();
        let sticks = Nav { both_sticks: true, ..Default::default() };
        menu.update(sticks, at, &world(&current));
        at += Duration::from_millis(500);
        menu.update(sticks, at, &world(&current));
        assert!(!menu.is_open(), "not held long enough");
        at += Duration::from_millis(400);
        menu.update(sticks, at, &world(&current));
        assert!(menu.is_open());
        at += Duration::from_millis(2000);
        menu.update(sticks, at, &world(&current));
        assert!(menu.is_open(), "once per hold");
        // Let go, then held again: closed.
        menu.update(Nav::default(), at, &world(&current));
        at += Duration::from_millis(20);
        menu.update(sticks, at, &world(&current));
        at += Duration::from_millis(900);
        let update = menu.update(sticks, at, &world(&current));
        assert!(!menu.is_open(), "held again, it closes");
        assert!(update.frame.is_some_and(|f| f.page.is_none()), "the renderer is told to hide it");
    }

    #[test]
    fn a_gamepads_view_opens_and_closes_it_at_once_once_a_press() {
        let mut menu = menu(false, "view");
        let current = Settings::default();
        let mut at = Instant::now();
        let view = Nav { menu: true, ..Default::default() };
        menu.update(view, at, &world(&current));
        assert!(menu.is_open(), "at once, not held");
        at += Duration::from_millis(1500);
        menu.update(view, at, &world(&current));
        assert!(menu.is_open(), "once per press");
        menu.update(Nav::default(), at, &world(&current));
        at += Duration::from_millis(20);
        menu.update(view, at, &world(&current));
        assert!(!menu.is_open(), "pressed again, it closes");
    }

    #[test]
    fn asked_to_open_while_its_look_is_read_it_opens_once_read_without_the_presses_made_before() {
        let root = sb4_look::assets::tests::build_test_game("render-settings-menu-early");
        let files = LookFiles { files: root.join("files"), hd_pack: None, overrides: ThemeOverrides::default() };
        let running = || Running { settings: Settings::default(), vr_page: false, in_headset: false, hd_pack: false, texture_pack_files: None, texture_dump: PathBuf::new(), hdr_active: false, screen: None, gpus: Vec::new(), kits: Default::default(), region: Default::default() };
        let mut menu = SettingsMenu::new(running(), None, 8192);
        let (tx, rx) = channel();
        menu.look = Look::Loading(rx);
        let current = Settings::default();
        let mut at = Instant::now();
        menu.toggle(&current);
        assert!(!menu.is_open(), "not open before it can be seen: the game still hears everything");
        assert!(menu.is_pending());
        // Back pressed meanwhile is not kept for later (it would close the menu as it opens).
        press(&mut menu, BACK, &mut at, &current);
        assert!(!menu.is_open());
        tx.send(read_look(&menu.ctx, &files).map(|theme| Read { theme, monitors: vec![monitor()] })).unwrap();
        let update = menu.update(Nav::default(), at, &world(&current));
        assert!(menu.is_open(), "opened once its look was read");
        assert!(!menu.is_pending());
        assert_eq!(menu.monitors, vec![monitor()]);
        assert!(update.frame.is_some_and(|f| f.page.is_some()));
        // Asked twice while it is read: not wanted any more.
        let mut menu = SettingsMenu::new(running(), None, 8192);
        let (_tx, rx) = channel::<Option<Read>>();
        menu.look = Look::Loading(rx);
        menu.toggle(&current);
        menu.toggle(&current);
        assert!(!menu.pending_open);
    }

    #[test]
    fn a_button_let_go_while_it_was_closed_is_not_held_when_it_opens_again() {
        let mut menu = menu(false, "held");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        // Over the game's picture, clear of every control.
        let free = [640.0, 700.0];
        menu.pointer(Pointer::Moved(free));
        menu.pointer(Pointer::Button { at: free, button: egui::PointerButton::Primary, down: true });
        at += Duration::from_millis(20);
        menu.update(Nav::default(), at, &world(&current));
        assert!(menu.ctx.input(|i| i.pointer.primary_down()));
        // Closed with the button down; let go while closed.
        menu.toggle(&current);
        menu.pointer(Pointer::Button { at: [660.0, 700.0], button: egui::PointerButton::Primary, down: false });
        at += Duration::from_millis(20);
        menu.update(Nav::default(), at, &world(&current));
        menu.toggle(&current);
        at += Duration::from_millis(20);
        menu.update(Nav::default(), at, &world(&current));
        assert!(!menu.ctx.input(|i| i.pointer.any_down()), "egui hears it let go");
        // The window losing the mouse lets go too.
        menu.pointer(Pointer::Button { at: [660.0, 700.0], button: egui::PointerButton::Primary, down: true });
        at += Duration::from_millis(20);
        menu.update(Nav::default(), at, &world(&current));
        assert!(menu.ctx.input(|i| i.pointer.primary_down()));
        menu.pointer(Pointer::Lost);
        at += Duration::from_millis(20);
        menu.update(Nav::default(), at, &world(&current));
        assert!(!menu.ctx.input(|i| i.pointer.any_down()));
        // Pressed a moment ago and let go that way: not a click on what was pressed.
        assert!(!menu.ctx.input(|i| i.pointer.any_click()), "losing the mouse clicks nothing");
        assert_eq!(menu.ctx.input(|i| i.pointer.latest_pos()), Some(pos2(660.0, 700.0)), "back where the mouse is");
    }

    #[test]
    fn the_mouse_turns_pages_and_switches_an_option() {
        let mut menu = menu(false, "mouse");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        let mut click = |menu: &mut SettingsMenu, p: [f32; 2]| {
            let mut effects = Vec::new();
            for event in [Pointer::Moved(p), Pointer::Button { at: p, button: egui::PointerButton::Primary, down: true }, Pointer::Button { at: p, button: egui::PointerButton::Primary, down: false }] {
                menu.pointer(event);
                at += Duration::from_millis(20);
                effects.extend(menu.update(Nav::default(), at, &world(&current)).effects);
            }
            at += Duration::from_millis(20);
            effects.extend(menu.update(Nav::default(), at, &world(&current)).effects);
            effects
        };
        // The menu's third item, after Resume and Display, as the launcher lays it out at
        // 1280 x 720: Graphics; then the second, Display.
        let l = settings::layout(Rect::from_min_max(pos2(0.0, settings::TITLE_STRIP), pos2(1280.0, 720.0)), 1.0, menu_logo_aspect(&menu));
        let row = sb4_look::ui::widgets::menu_row(sb4_look::ui::widgets::MENU_TEXT);
        click(&mut menu, [l.menu.left() + 60.0, l.menu.top() + row * 2.5]);
        assert_eq!(menu.screen.tab, Tab::Graphics);
        click(&mut menu, [l.menu.left() + 60.0, l.menu.top() + row * 1.5]);
        assert_eq!(menu.screen.tab, Tab::Display);
        // Its window mode: the first row of the page (under the heading, rows 48 points apart),
        // and the Windowed third of its control, which starts where the labels end.
        let content = page::panel_content(l.panel, 1.0);
        let (left, width) = (content.left() + 26.0, content.width() - 44.0);
        let windowed = [left + width * 0.36 + 80.0, content.top() + 4.0 + 48.0 + 20.0];
        assert_eq!(menu.settings.display.window_mode, sb4_settings::WindowMode::Borderless);
        let effects = click(&mut menu, windowed);
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Changed { after, .. } if after.display.window_mode == sb4_settings::WindowMode::Windowed)),
            "a click on Windowed makes a window: {effects:?}"
        );
    }

    /// The bar stays on the item the pointer was last over when it goes to the page or off the
    /// menu, the page stays open, and a click on Resume closes the menu.
    #[test]
    fn the_bar_stays_where_the_pointer_left_it_and_resume_is_first() {
        let mut menu = menu(false, "bar");
        let current = Settings::default();
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        let l = settings::layout(Rect::from_min_max(pos2(0.0, settings::TITLE_STRIP), pos2(1280.0, 720.0)), 1.0, menu_logo_aspect(&menu));
        let row = sb4_look::ui::widgets::menu_row(sb4_look::ui::widgets::MENU_TEXT);
        let item = |i: usize| [l.menu.left() + 60.0, l.menu.top() + row * (i as f32 + 0.5)];
        let mut point = |menu: &mut SettingsMenu, event: Pointer| {
            menu.pointer(event);
            at += Duration::from_millis(20);
            menu.update(Nav::default(), at, &world(&current));
        };
        point(&mut menu, Pointer::Moved(item(1)));
        for audio in [item(3), [item(3)[0] + 4.0, item(3)[1]], [l.panel.center().x, l.panel.top() + 8.0], [l.panel.center().x, 715.0]] {
            point(&mut menu, Pointer::Moved(audio));
        }
        let bar = |menu: &SettingsMenu| sb4_look::ui::widgets::menu_bar(&menu.ctx, settings::menu_id());
        assert_eq!(bar(&menu), Some(3), "still on Audio");
        assert_eq!(menu.screen.tab, Tab::Display);
        // Closed and opened again, it is on the open page, and Select takes that.
        menu.toggle(&current);
        point(&mut menu, Pointer::Moved([1270.0, 715.0]));
        menu.toggle(&current);
        point(&mut menu, Pointer::Moved([1270.0, 716.0]));
        assert_eq!((bar(&menu), menu.screen.cursor, menu.screen.tab), (None, 1, Tab::Display));
        for down in [true, false] {
            point(&mut menu, Pointer::Button { at: item(0), button: egui::PointerButton::Primary, down });
        }
        assert!(!menu.is_open(), "Resume");
    }

    #[test]
    fn the_frame_rate_cap_follows_the_settings_and_vsync() {
        let hz = |interval: Option<Duration>| interval.map(|d| (1.0 / d.as_secs_f64()).round() as u32);
        let margin = 1.02;
        assert_eq!(frame_interval(FramerateCap::Uncapped, 144, Vsync::Off, Some(165), margin), None);
        assert_eq!(hz(frame_interval(FramerateCap::Monitor, 144, Vsync::Off, Some(165), margin)), Some(165));
        assert_eq!(frame_interval(FramerateCap::Monitor, 144, Vsync::Off, None, margin), None, "no refresh rate known: no cap");
        assert_eq!(hz(frame_interval(FramerateCap::Custom, 90, Vsync::Off, Some(165), margin)), Some(90));
        // With vsync: never more than a little over the screen's rate.
        assert_eq!(hz(frame_interval(FramerateCap::Uncapped, 144, Vsync::On, Some(60), margin)), Some(61));
        assert_eq!(hz(frame_interval(FramerateCap::Custom, 30, Vsync::On, Some(60), margin)), Some(30));
        assert_eq!(hz(frame_interval(FramerateCap::Custom, 0, Vsync::Off, None, margin)), Some(1));
        // At half rate: a little over half the screen's, unless the cap is lower still.
        assert_eq!(hz(frame_interval(FramerateCap::Uncapped, 144, Vsync::Half, Some(120), margin)), Some(61));
        assert_eq!(hz(frame_interval(FramerateCap::Monitor, 144, Vsync::Half, Some(120), margin)), Some(61));
        assert_eq!(hz(frame_interval(FramerateCap::Custom, 40, Vsync::Half, Some(120), margin)), Some(40));
        assert_eq!(frame_interval(FramerateCap::Uncapped, 144, Vsync::Half, None, margin), None, "no refresh rate known: no cap");
        use sb4_settings::Vsync;
    }

    #[test]
    fn scripted_presses_are_read_and_held_briefly() {
        let script = menu_script("0.5:down, 1:ACCEPT,2.25:b,nonsense,3:jump,-1:up");
        assert_eq!(script.len(), 3);
        assert_eq!(script[0], (Duration::from_millis(500), DOWN));
        assert_eq!(script[1], (Duration::from_secs(1), ACCEPT));
        assert_eq!(script[2], (Duration::from_millis(2250), BACK));
        assert!(menu_script("").is_empty());
        // Asked for often: each press held for a moment at its time.
        let mut script = Script::new("0.5:down,1:accept");
        let start = Instant::now();
        let at = |ms: u64| (Duration::from_millis(ms), start + Duration::from_millis(ms));
        let mut ask = |ms: u64| script.nav(at(ms).0, at(ms).1);
        assert_eq!(ask(499), NONE);
        assert_eq!(ask(520), DOWN);
        assert_eq!(ask(550), DOWN);
        assert_eq!(ask(590), NONE, "let go again");
        assert_eq!(ask(1010), ACCEPT);
        // Asked for seldom (the window was held up): still each press once, and let go between.
        let mut script = Script::new("0.5:down,0.6:down,0.7:accept");
        let mut ask = |ms: u64| script.nav(at(ms).0, at(ms).1);
        assert_eq!([ask(2000), ask(2300), ask(2600), ask(2900), ask(3200), ask(3500), ask(3800)], [DOWN, NONE, DOWN, NONE, ACCEPT, NONE, NONE]);
    }

    #[test]
    fn a_right_click_clears_a_binding() {
        let mut menu = menu(false, "clear");
        let current = Settings::default();
        let mut at = Instant::now();
        menu.start_on(Tab::Controls);
        open(&mut menu, &mut at, &current);
        let action = Action::ALL[0];
        assert!(menu.settings.input.keyboard.get(action).is_some());
        // The first binding's keyboard button is below the page's option rows, out of sight at
        // 1280 x 720: the keys go down to its row, which scrolls it into view, and it is
        // clicked where the page then draws it.
        press(&mut menu, ACCEPT, &mut at, &current);
        for _ in 0..FIRST_BINDING {
            press(&mut menu, DOWN, &mut at, &current);
        }
        let l = settings::layout(Rect::from_min_max(pos2(0.0, settings::TITLE_STRIP), pos2(1280.0, 720.0)), 1.0, menu_logo_aspect(&menu));
        let content = page::panel_content(l.panel, 1.0);
        let place = |menu: &SettingsMenu| menu.ctx.read_response(egui::Id::new(("bind", action, 0usize))).expect("the first binding is drawn").rect;
        // The page eases the row into place by the clock, so this waits for it, up to three
        // seconds: until it is in view and has come to rest.
        let (mut button, waiting) = (place(&menu), Instant::now());
        loop {
            press(&mut menu, Nav::default(), &mut at, &current);
            std::thread::sleep(Duration::from_millis(5));
            let now = place(&menu);
            let rests = now == button;
            button = now;
            if (rests && content.contains(button.center())) || waiting.elapsed() > Duration::from_secs(3) {
                break;
            }
        }
        assert!(content.contains(button.center()), "{button:?} in {content:?}");
        let p = [button.center().x, button.center().y];
        let mut effects = Vec::new();
        for event in [Pointer::Moved(p), Pointer::Button { at: p, button: egui::PointerButton::Secondary, down: true }, Pointer::Button { at: p, button: egui::PointerButton::Secondary, down: false }] {
            menu.pointer(event);
            at += Duration::from_millis(20);
            effects.extend(menu.update(Nav::default(), at, &world(&current)).effects);
        }
        assert_eq!(menu.settings.input.keyboard.get(action), None, "{effects:?}");
        assert!(effects.iter().any(|e| matches!(e, Effect::Changed { after, .. } if after.input.keyboard.get(action).is_none())));
        assert!(menu.screen.capture.is_none(), "cleared, not asked for anew");
    }

    #[test]
    fn a_finger_held_on_a_binding_clears_it_on_a_phone() {
        sb4_look::ui::set_phone(true);
        let mut menu = menu(false, "hold");
        let current = Settings::default();
        let phone = Shape { aspect: 1690.0 / 780.0, pixels_per_point: 2.0, room: Room::on_a_phone(780.0, 2.0, [0.0; 4]) };
        let world = || World { shape: phone, ..world(&current) };
        let mut at = Instant::now();
        let mut effects = Vec::new();
        let mut draw = |menu: &mut SettingsMenu, nav: Nav, ms: u64| {
            at += Duration::from_millis(ms);
            effects.extend(menu.update(nav, at, &world()).effects);
        };
        menu.start_on(Tab::Controls);
        menu.toggle(&current);
        draw(&mut menu, NONE, 20);
        draw(&mut menu, ACCEPT, 20);
        // Down the page until the first button that is bound is well in view.
        let bound = |menu: &SettingsMenu| {
            Action::ALL.into_iter().filter(|a| menu.settings.input.gamepad.get(*a).is_some()).find_map(|a| {
                let place = menu.ctx.read_response(egui::Id::new(("bind", a, 2usize)))?.rect.center();
                (120.0..270.0).contains(&place.y).then_some((a, [place.x, place.y]))
            })
        };
        let mut steps = 0;
        while bound(&menu).is_none() {
            steps += 1;
            assert!(steps < 80, "no binding came into view");
            draw(&mut menu, DOWN, 20);
            for _ in 0..12 {
                std::thread::sleep(Duration::from_millis(5));
                draw(&mut menu, NONE, 20);
            }
        }
        // (The first touch after the keys lays the page out anew, without their hints: one beside
        // everything, and then it rests.)
        let beside = [420.0, 12.0];
        for down in [true, false] {
            menu.pointer(Pointer::Button { at: beside, button: egui::PointerButton::Primary, down });
            draw(&mut menu, NONE, 20);
        }
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(5));
            draw(&mut menu, NONE, 20);
        }
        let (action, p) = bound(&menu).expect("a binding is still in view");
        menu.pointer(Pointer::Moved(p));
        menu.pointer(Pointer::Button { at: p, button: egui::PointerButton::Primary, down: true });
        draw(&mut menu, NONE, 20);
        assert!(menu.settings.input.gamepad.get(action).is_some());
        // (egui goes by the real clock.)
        let held = Instant::now();
        while menu.settings.input.gamepad.get(action).is_some() {
            assert!(held.elapsed() < Duration::from_secs(5), "held long enough");
            std::thread::sleep(Duration::from_millis(20));
            draw(&mut menu, NONE, 20);
        }
        assert!(held.elapsed() > Duration::from_millis(500), "a tap does not clear it");
        menu.pointer(Pointer::Button { at: p, button: egui::PointerButton::Primary, down: false });
        draw(&mut menu, NONE, 20);
        draw(&mut menu, NONE, 20);
        assert!(menu.settings.input.gamepad.get(action).is_none() && menu.screen.capture.is_none(), "letting go asks for nothing");
        assert!(!menu.ctx.input(|i| i.any_touches()));
        sb4_look::ui::set_phone(false);
    }

    #[test]
    fn a_finger_on_the_name_asks_for_letters_and_moves_nothing() {
        use crate::coop_page::{CoopPage, Status, Tab as Page};
        sb4_look::ui::set_phone(true);
        let mut menu = menu(false, "name");
        let current = Settings::default();
        open(&mut menu, &mut Instant::now(), &current);
        let phone = Shape { aspect: 2340.0 / 1080.0, pixels_per_point: 3.0, room: Room::on_a_phone(1080.0, 3.0, [0.0; 4]) };
        let mut coop = sb4_settings::CoopSettings { name: "Old".into(), ..Default::default() };
        let mut page = CoopPage::new(Page::Host, &coop, Vec::new());
        let mut draw = |menu: &mut SettingsMenu, events: Vec<egui::Event>, nav: NavInput| {
            menu.draw_other(events.clone(), nav, phone, &sb4_look::ui::Silent, |ctx, cx| {
                page.show(ctx, cx, &events, &mut coop, &Status::default(), || None);
            });
            std::thread::sleep(Duration::from_millis(5));
            coop.name.clone()
        };
        let place = |menu: &SettingsMenu| menu.ctx.read_response(egui::Id::new(("field", "Your name"))).expect("the name is drawn").rect;
        // A gamepad was in use before the finger.
        draw(&mut menu, Vec::new(), NavInput { left: true, ..Default::default() });
        for _ in 0..40 {
            draw(&mut menu, Vec::new(), NavInput::default());
        }
        let before = place(&menu);
        for down in [true, false] {
            let at = before.center().into();
            draw(&mut menu, vec![crate::title::page_event(Pointer::Button { at, button: egui::PointerButton::Primary, down })], NavInput::default());
        }
        for _ in 0..40 {
            draw(&mut menu, Vec::new(), NavInput::default());
        }
        assert_eq!(place(&menu), before);
        assert!(crate::window::typing::wanted());
        assert_eq!(draw(&mut menu, vec![egui::Event::Text("er".into())], NavInput::default()), "Older");
        sb4_look::ui::set_phone(false);
    }

    fn menu_logo_aspect(menu: &SettingsMenu) -> Option<f32> {
        match &menu.look {
            Look::Ready(theme) => theme.logo_aspect(),
            _ => None,
        }
    }

    #[test]
    fn the_texture_pack_is_read_again_when_asked_and_only_while_it_is_on() {
        let mut menu = menu(false, "reload");
        let mut current = Settings::default();
        current.graphics.texture_pack_folder = Some(PathBuf::from(r"C:\packs\mine"));
        let mut at = Instant::now();
        menu.start_on(Tab::Graphics);
        open(&mut menu, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        // The page's last rows: Read Again, Dump textures, and the page's reset.
        let read_again = |menu: &mut SettingsMenu, at: &mut Instant, current: &Settings| {
            // Down as far as the rows go (the last moves on to nothing more).
            let mut rows = vec![menu.screen.row];
            for _ in 0..80 {
                press(menu, DOWN, at, current);
                if menu.screen.row == *rows.last().unwrap() {
                    break;
                }
                rows.push(menu.screen.row);
            }
            press(menu, UP, at, current);
            press(menu, UP, at, current);
            assert_eq!(menu.screen.row, rows[rows.len() - 3]);
            press(menu, ACCEPT, at, current)
        };
        let off = read_again(&mut menu, &mut at, &current);
        assert!(!off.effects.contains(&Effect::ReloadTexturePack) && changes(&off).is_empty(), "the pack is off: {:?}", off.effects);
        menu.settings.graphics.texture_pack = true;
        let on = read_again(&mut menu, &mut at, &current);
        assert!(on.effects.contains(&Effect::ReloadTexturePack), "{:?}", on.effects);
        assert!(changes(&on).is_empty(), "reading it again changes no setting");
    }

    #[test]
    fn dumping_is_turned_on_from_the_menu() {
        let mut menu = menu(false, "dump");
        let current = Settings::default();
        let mut at = Instant::now();
        menu.start_on(Tab::Graphics);
        open(&mut menu, &mut at, &current);
        press(&mut menu, ACCEPT, &mut at, &current);
        let mut last = menu.screen.row;
        for _ in 0..80 {
            press(&mut menu, DOWN, &mut at, &current);
            if menu.screen.row == last {
                break;
            }
            last = menu.screen.row;
        }
        // Without a graphics card to choose (none listed here), Dump textures is the last row
        // before the page's reset.
        press(&mut menu, UP, &mut at, &current);
        let update = press(&mut menu, ACCEPT, &mut at, &current);
        let changes = changes(&update);
        assert!(changes.iter().any(|(_, after)| after.graphics.dump_textures), "row {}: {:?}", menu.screen.row, update.effects.len());
    }

    // A headset is never used on macOS, which has no VR runtime.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn reset_keeps_the_mode_and_recenter_is_asked_for() {
        let mut menu = menu(true, "reset");
        let vr = VrSettings { enabled: true, screen_width: 7.0, curve: ScreenCurve::ALL[0], ..Default::default() };
        let current = Settings { vr: vr.clone(), ..Default::default() };
        let mut at = Instant::now();
        open(&mut menu, &mut at, &current);
        // Position (row 16, under the Curve slider and its presets): A recenters.
        for _ in 0..14 {
            press(&mut menu, DOWN, &mut at, &current);
        }
        let update = press(&mut menu, ACCEPT, &mut at, &current);
        assert!(update.effects.contains(&Effect::Recenter), "{:?}", update.effects);
        // The last row: Reset This Page.
        for _ in 0..10 {
            press(&mut menu, DOWN, &mut at, &current);
        }
        press(&mut menu, ACCEPT, &mut at, &current);
        assert_eq!(menu.settings.vr, vr.reset());
        assert!(menu.settings.vr.enabled);
        assert_eq!(Settings { vr: vr.clone(), ..menu.settings.clone() }, current, "only the VR page's settings");
    }

    #[test]
    fn the_screen_is_drawn_with_the_launchers_pictures() {
        let mut menu = menu(false, "drawn");
        let current = Settings::default();
        let mut at = Instant::now();
        menu.toggle(&current);
        let update = menu.update(Nav::default(), at, &world(&current));
        let frame = update.frame.expect("drawn when opened");
        let page = frame.page.expect("shown");
        assert_eq!(page.size, [1280.0, 720.0]);
        let meshes: Vec<_> = page
            .primitives
            .iter()
            .filter_map(|p| match &p.primitive {
                egui::epaint::Primitive::Mesh(m) if !m.indices.is_empty() => Some(m),
                _ => None,
            })
            .collect();
        assert!(meshes.len() > 20, "{} meshes", meshes.len());
        // The launcher's pictures (the game's window pieces and icons) come with the first
        // frame, beside the font, and the screen draws with them.
        let font = egui::TextureId::default();
        let pictures: Vec<_> = frame.textures.set.iter().map(|(id, _)| *id).filter(|id| *id != font).collect();
        assert!(pictures.len() > 5, "{} pictures", pictures.len());
        let drawn = meshes.iter().filter(|m| m.texture_id != font && pictures.contains(&m.texture_id)).count();
        assert!(drawn > 3, "{drawn} meshes draw the look's pictures");
        at += Duration::from_millis(1);
        assert!(menu.update(Nav::default(), at, &world(&current)).frame.is_none(), "not drawn again before it is due");
    }

    // -----------------------------------------------------------------------------------------
    // Every text in full
    // -----------------------------------------------------------------------------------------

    /// The game's files extracted in the checkout (git-ignored, never committed): text can only
    /// be measured against its room in the game's own font, which the test game's block font is
    /// much wider than.
    fn extracted_files() -> Option<PathBuf> {
        let files = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extracted/DATA/files");
        files.join("LocalizeData").is_dir().then_some(files)
    }

    /// The shapes the menu is drawn at: the game's picture's, from 4:3 (the narrowest a picture
    /// is, on a 5:4 monitor or one on its side too) to 32:9.
    const ASPECTS: [f32; 5] = [4.0 / 3.0, 16.0 / 10.0, 16.0 / 9.0, 64.0 / 27.0, 32.0 / 9.0];

    const TEST_DEVICES: [&str; 2] = ["Speakers (Realtek(R) Audio)", "Headphones (Quest 3 Audio)"];

    /// A menu with the game's own look, devices with names of a usual length, every upscaler
    /// kit and a texture pack and dump folder of a usual length, in a game started in
    /// `language`.
    fn real_menu_in(headset: bool, files: &std::path::Path, language: sb4_settings::Language) -> SettingsMenu {
        let look = LookFiles { files: files.to_path_buf(), hd_pack: None, overrides: ThemeOverrides::default() };
        let mut started = Settings::default();
        started.play.language = language;
        let running = Running {
            settings: started,
            vr_page: headset,
            in_headset: headset,
            hd_pack: true,
            texture_pack_files: Some(12345),
            texture_dump: PathBuf::from(r"C:\Users\Someone\AppData\Roaming\sb4-recomp\Dump\Textures\SB4E01"),
            hdr_active: true,
            screen: Some(sb4_look::hdr::Screen { capable: true, on: true, sdr_white: Some(240.0), peak: Some(1000.0), full_frame: Some(400.0) }),
            gpus: vec!["NVIDIA GeForce RTX 4070 Ti SUPER".into(), "AMD Radeon(TM) Graphics".into()],
            kits: settings::Kits { reflex: true, own_low_latency: false, fsr: true, fsr_kit: true, fsr4: true, fsr4_falls_back: false, xess: true, dlss: true, metalfx: true, fsr_frame_generation: true, dlss_frame_generation: true, ray_tracing: true },
            region: Default::default(),
        };
        let mut menu = SettingsMenu::new(running, Some(look), 8192);
        let waited = Instant::now();
        while matches!(menu.look, Look::Loading(_)) && waited.elapsed() < Duration::from_secs(120) {
            menu.poll_look(SHAPE);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(menu.look, Look::Ready(_)), "the game's look is read");
        let m = |width, height, refresh| Mode { width, height, refresh };
        menu.monitors = vec![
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
        let current = Settings::default();
        menu.toggle(&current);
        menu.update(NONE, Instant::now(), &world(&current));
        assert!(menu.is_open());
        menu
    }

    fn theme(menu: &SettingsMenu) -> &Theme {
        let Look::Ready(theme) = &menu.look else { panic!("the look is read") };
        theme
    }

    /// Draws the menu a few times at `aspect` and returns, one line each, what the last frame
    /// did not show in full: text cut with "...", shrunk, running past its room or over other
    /// text. A path or a device name cut ("ElidedUnknown") is allowed and left out.
    fn watched(menu: &mut SettingsMenu, aspect: f32, place: &str, seen: &mut std::collections::HashSet<String>) -> Vec<String> {
        use sb4_look::ui::theme::{CutKind, overlapping};
        let shape = Shape { aspect, pixels_per_point: 1.0, room: Room::default() };
        let [width, height] = shape.size();
        let s = interface_scale(Rect::from_min_size(Pos2::ZERO, vec2(width, height)));
        let devices: Vec<String> = TEST_DEVICES.iter().map(|d| d.to_string()).collect();
        let current = Settings::default();
        let status = format!("Playing on {}", TEST_DEVICES[0]);
        let world = World { current: &current, shape, held: &[], pad: None, audio_devices: &devices, audio_status: (true, &status), sounds: &Silent, touch: None };
        let mut at = Instant::now();
        for _ in 0..2 {
            menu.drawn = None;
            menu.update(NONE, at, &world);
            at += Duration::from_millis(20);
        }
        theme(menu).watch_text(true);
        menu.drawn = None;
        menu.update(NONE, at, &world);
        let (cuts, drawn) = theme(menu).take_watched();
        theme(menu).watch_text(false);
        seen.extend(drawn.iter().map(|d| d.text.clone()));
        let place = format!("{place} at {aspect:.2}:1");
        let mut out: Vec<String> = cuts
            .iter()
            .filter(|c| c.kind != CutKind::ElidedUnknown)
            .map(|c| format!("{:?}: {:?} needs {:.0}, has {:.0} ({}); {place}", c.kind, c.text, c.needed / s, c.room / s, c.site))
            .collect();
        for (a, b) in overlapping(&drawn) {
            let (a, b) = (&drawn[a], &drawn[b]);
            out.push(format!("Overlaps: {:?} ({}) and {:?} ({}); {place}", a.text, a.site, b.text, b.site));
        }
        out
    }

    /// Each page the menu has, with each of its lists open, at each shape.
    fn sweep(menu: &mut SettingsMenu, state: &str, seen: &mut std::collections::HashSet<String>) -> Vec<String> {
        let lists = |tab| -> &'static [&'static str] {
            match tab {
                Tab::Display => &["monitor", "resolution", "screen_mode"],
                Tab::Graphics => &["upscaler", "render_resolution", "gpu"],
                Tab::Audio => &["audio_device"],
                Tab::Controls => &["co_star", "prompts"],
                Tab::Game => &["language"],
                Tab::Vr => &["vr_theme", "vr_resolution"],
            }
        };
        let mut found = Vec::new();
        for aspect in ASPECTS {
            for &tab in menu.tabs() {
                menu.start_on(tab);
                menu.screen.popup = None;
                found.extend(watched(menu, aspect, &format!("{state}: {tab:?}"), seen));
                for name in lists(tab) {
                    menu.ctx.data_mut(|d| d.insert_temp(Id::new("scripted_open_list"), name.to_string()));
                    found.extend(watched(menu, aspect, &format!("{state}: {tab:?}, list {name}"), seen));
                    menu.screen.popup = None;
                }
            }
        }
        found
    }

    /// Back to the settings the game started with, with nothing asked or open over the pages.
    fn reset(menu: &mut SettingsMenu) {
        menu.settings = menu.running.settings.clone();
        menu.screen.popup = None;
        menu.screen.toast = None;
        menu.screen.capture = None;
        menu.screen.asked = None;
        menu.running.hdr_active = true;
        sb4_look::settings::close_calibration(&menu.ctx);
    }

    #[test]
    fn every_text_shows_in_full_at_every_shape() {
        let Some((found, seen)) = sweep_everything(sb4_settings::Language::English) else { return };
        // The sweep reached the states it sets up: a few of their texts.
        for text in [
            "NVIDIA DLSS",
            "Your own size",
            "Screen mode",
            "Frames a second",
            "HDR Calibration",
            "Always these, whatever you play on.",
            "R Stick Click",
            "Binding: Shoot, Tongue",
            "Binding: Fast-forward",
            "Restart the game?",
            "1440 x 1600  (Valve Index, HTC Vive Pro)",
            "VR mode goes off the next time the game starts.",
        ] {
            assert!(seen.contains(text), "the sweep never drew {text:?}");
        }
        assert!(found.is_empty(), "text not shown in full:\n{}", found.join("\n"));
    }

    /// The menu in a game started in French and in Spanish: its words are in that language, and
    /// each gets its room.
    #[test]
    fn every_text_shows_in_full_in_french_and_spanish() {
        let mut failing = Vec::new();
        for language in [sb4_settings::Language::French, sb4_settings::Language::Spanish] {
            let Some((found, seen)) = sweep_everything(language) else { return };
            for text in ["HDR Calibration", "Restart the game?", "Binding: Fast-forward"] {
                let said = sb4_look::words::say_in(language, text);
                assert!(seen.contains(&said), "{language:?}: the sweep never drew {said:?}");
            }
            failing.extend(found.into_iter().map(|f| format!("{language:?}: {f}")));
        }
        assert!(failing.is_empty(), "text not shown in full:\n{}", failing.join("\n"));
    }

    /// Every page, list, state, question and prompt of the menu in a game started in
    /// `language`: what was not shown in full, and every text drawn. `None` without the game's
    /// files to measure its font with.
    fn sweep_everything(language: sb4_settings::Language) -> Option<(Vec<String>, std::collections::HashSet<String>)> {
        use sb4_settings::{
            AspectRatio, AxisDirection, Bindings, Bound, CoStar, ColorDepth, EyeResolution, MouseButton, PadAxis, PromptStyle, Slot, Upscaler,
            VR_SCREEN_DISTANCE,
        };
        let Some(files) = extracted_files() else {
            eprintln!("skipped: no extracted game in the checkout to measure the game's font with");
            return None;
        };
        let mut seen = std::collections::HashSet::new();
        let mut found = Vec::new();
        for headset in [false, true] {
            let mut menu = real_menu_in(headset, &files, language);
            let name = if headset { "Headset" } else { "Game" };
            found.extend(sweep(&mut menu, name, &mut seen));

            // Every upscaler, with Reflex boosting; the widest screens; a texture pack and dumping.
            for upscaler in [Upscaler::Fsr, Upscaler::Fsr4, Upscaler::Xess, Upscaler::Dlss, Upscaler::MetalFx] {
                reset(&mut menu);
                menu.settings.graphics.upscaler = upscaler;
                menu.settings.graphics.reflex = sb4_settings::Reflex::Boost;
                // (FSR with the player's own size, and its row.)
                if upscaler == Upscaler::Fsr {
                    menu.settings.graphics.upscale_quality = sb4_settings::UpscaleQuality::Custom;
                }
                found.extend(sweep(&mut menu, &format!("{name}, {upscaler:?}"), &mut seen));
            }
            reset(&mut menu);
            let pack = PathBuf::from(r"C:\Users\Someone\Documents\Dolphin Emulator\Load\Textures\SB4E01");
            menu.running.settings.graphics.texture_pack_folder = Some(pack.clone());
            menu.settings.graphics.texture_pack_folder = Some(pack);
            menu.settings.graphics.texture_pack = true;
            menu.settings.graphics.dump_textures = true;
            menu.settings.display.width = 5120;
            menu.settings.display.height = 1440;
            menu.settings.display.aspect_ratio = AspectRatio::Ultrawide21x9;
            menu.settings.display.hdr = true;
            menu.settings.display.color_depth = ColorDepth::Ten;
            menu.settings.display.window_mode = sb4_settings::WindowMode::Windowed;
            menu.settings.display.monitor = 1;
            menu.settings.display.monitor_name = r"\\.\DISPLAY2".into();
            found.extend(sweep(&mut menu, &format!("{name}, changed for the next start"), &mut seen));
            menu.running.settings.graphics.texture_pack_folder = None;
            // Fullscreen, its list of the screen's modes; a frame rate cap of its own.
            reset(&mut menu);
            menu.settings.display.window_mode = sb4_settings::WindowMode::Fullscreen;
            menu.settings.display.refresh_rate = 144;
            menu.settings.graphics.framerate_cap = sb4_settings::FramerateCap::Custom;
            found.extend(sweep(&mut menu, &format!("{name}, fullscreen"), &mut seen));

            // The HDR calibration, with the picture in HDR and not.
            for active in [true, false] {
                reset(&mut menu);
                menu.running.hdr_active = active;
                menu.start_on(Tab::Display);
                sb4_look::settings::open_calibration(&menu.ctx, false);
                // Each step, the last with the picture compared too.
                for (step, compare) in [(0, false), (1, false), (2, false), (3, false), (3, true)] {
                    sb4_look::settings::calibration_at(&menu.ctx, step, compare);
                    for aspect in ASPECTS {
                        found.extend(watched(&mut menu, aspect, &format!("{name}, HDR calibration step {}{}, HDR {active}", step + 1, if compare { " compared" } else { "" }), &mut seen));
                    }
                }
            }

            // Each prompt style and second player; the longest input names; nothing bound. (The
            // game names a pad's inputs as the input crate's prompts say, by the device in use:
            // the launcher's test goes through each kind of pad.)
            for prompts in PromptStyle::ALL {
                reset(&mut menu);
                menu.settings.input.prompts = prompts;
                menu.start_on(Tab::Controls);
                for aspect in ASPECTS {
                    found.extend(watched(&mut menu, aspect, &format!("{name}, prompts {prompts:?}"), &mut seen));
                }
            }
            for co_star in [CoStar::Mouse, CoStar::Gamepad, CoStar::WiiRemote, CoStar::Headset] {
                reset(&mut menu);
                menu.settings.input.co_star = co_star;
                menu.start_on(Tab::Controls);
                for aspect in ASPECTS {
                    found.extend(watched(&mut menu, aspect, &format!("{name}, second player {co_star:?}"), &mut seen));
                }
            }
            for prompts in [PromptStyle::Xbox, PromptStyle::PlayStation, PromptStyle::Switch] {
                reset(&mut menu);
                menu.settings.input.prompts = prompts;
                let pad = &mut menu.settings.input.gamepad;
                pad.set_slot(Action::A, Slot::Main, Some(GamepadBind::Button(PadButton::LeftThumb)));
                pad.set_slot(Action::A, Slot::Alt, Some(GamepadBind::Button(PadButton::RightThumb)));
                pad.set_slot(Action::B, Slot::Main, Some(GamepadBind::Axis(PadAxis::RightStickX, AxisDirection::Positive)));
                pad.set_slot(Action::B, Slot::Alt, Some(GamepadBind::Axis(PadAxis::RightStickY, AxisDirection::Negative)));
                pad.set_slot(Action::C, Slot::Main, Some(GamepadBind::Button(PadButton::Mode)));
                let keys = &mut menu.settings.input.keyboard;
                keys.set_slot(Action::A, Slot::Main, Some(InputBind::Mouse(MouseButton::Middle)));
                keys.set_slot(Action::A, Slot::Alt, Some(InputBind::Key(Key::Backspace)));
                menu.start_on(Tab::Controls);
                for aspect in ASPECTS {
                    found.extend(watched(&mut menu, aspect, &format!("{name}, long input names, {prompts:?}"), &mut seen));
                }
            }
            reset(&mut menu);
            menu.settings.input.keyboard = Bindings::unbound();
            menu.settings.input.gamepad = Bindings::unbound();
            menu.settings.input.fast_forward_key = Bound(None);
            menu.settings.input.fast_forward_button = Bound(None);
            for tab in [Tab::Controls, Tab::Game] {
                menu.start_on(tab);
                for aspect in ASPECTS {
                    found.extend(watched(&mut menu, aspect, &format!("{name}, nothing bound"), &mut seen));
                }
            }

            // The binding prompt for each action from either device, and for fast-forward.
            for action in Action::ALL {
                for (kind, fast_forward) in [(settings::CaptureKind::Keyboard, false), (settings::CaptureKind::Gamepad, false), (settings::CaptureKind::Gamepad, true)] {
                    reset(&mut menu);
                    menu.start_on(Tab::Controls);
                    menu.screen.capture = Some(Capture { kind, action, slot: Slot::Main, started: menu.start.elapsed().as_secs_f64() + 1000.0, armed: false, fresh: true, fast_forward });
                    found.extend(watched(&mut menu, ASPECTS[0], &format!("{name}, binding {action:?} by {kind:?}"), &mut seen));
                }
            }

            // The questions, and the longest message that pops up.
            for leave in [Leave::Restart, Leave::Quit] {
                reset(&mut menu);
                menu.screen.asked = Some((leave, 1));
                for aspect in ASPECTS {
                    found.extend(watched(&mut menu, aspect, &format!("{name}, asked {leave:?}"), &mut seen));
                }
            }
            reset(&mut menu);
            menu.screen.toast = Some(("That is Shoot, Tongue's input: choose another, or free it on the Controls page".into(), 1e9));
            for aspect in ASPECTS {
                found.extend(watched(&mut menu, aspect, &format!("{name}, toast"), &mut seen));
            }

            // VR: mode changing at the next start, each fixed size per eye, the widest screen.
            if headset {
                for (width, height, _) in sb4_settings::EYE_RESOLUTIONS {
                    reset(&mut menu);
                    menu.settings.vr.enabled = false;
                    menu.settings.vr.eye_resolution = EyeResolution::Fixed { width, height };
                    found.extend(sweep(&mut menu, &format!("{name}, eye {width}x{height}"), &mut seen));
                }
                reset(&mut menu);
                menu.settings.vr.screen_width = VR_SCREEN_WIDTH.1;
                menu.settings.vr.screen_distance = VR_SCREEN_DISTANCE.0;
                menu.settings.vr.set_curve(ScreenCurve::AroundYou);
                menu.start_on(Tab::Vr);
                for aspect in ASPECTS {
                    found.extend(watched(&mut menu, aspect, &format!("{name}, widest screen"), &mut seen));
                }
            }
        }
        found.sort();
        found.dedup();
        Some((found, seen))
    }
}
