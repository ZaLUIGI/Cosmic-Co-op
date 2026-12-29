//! The buttons we add to the game's pause menu, over its picture. The game says each frame that
//! its menu waits for a choice ([`menu_waits`]); the window shows the buttons while it does and
//! hands on what is picked.

use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use sb4_cosmic_ui::layout::HEIGHT;
use sb4_cosmic_ui::pause_button::{self, Choice, PauseButtons};
use sb4_cosmic_ui::title_menu::Input;
use sb4_input::{Beside, Nav};
use sb4_look::ui::{NavInput, Sounds};
use sb4_settings::Portrait;

use crate::character_page::CharacterPage;
use crate::painter::{MenuFrame, Page};
use crate::settings_menu::{Pointer, SettingsMenu, Shape};
use crate::title::page_event;

/// Microseconds from [`start`] to the game's last word, plus one (0: never).
static WAITED_AT: AtomicU64 = AtomicU64::new(0);
static CHARACTERS: AtomicBool = AtomicBool::new(false);
/// The hand is drawn over our buttons.
static HAND_SHOWN: AtomicBool = AtomicBool::new(false);
/// The game is taken to have left its menu after this long without a word.
const MENU_LIFE: Duration = Duration::from_millis(120);
/// A hand holding a remote is never quite still: how far the pointer moves before it counts.
const STILL: f32 = 2.0;
const REDRAW: Duration = Duration::from_millis(8);

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// The game's pause menu waits for a choice. Called every frame it does. `characters`: the player may change who they play.
pub fn menu_waits(characters: bool) {
    CHARACTERS.store(characters, Ordering::Relaxed);
    WAITED_AT.store(start().elapsed().as_micros() as u64 + 1, Ordering::Relaxed);
}

/// The game's pause menu is no longer waiting for a choice.
pub fn menu_left() {
    WAITED_AT.store(0, Ordering::Relaxed);
}

pub(crate) fn menu_is_up() -> bool {
    let at = WAITED_AT.load(Ordering::Relaxed);
    at != 0 && start().elapsed().saturating_sub(Duration::from_micros(at - 1)) < MENU_LIFE
}

/// Whether we draw the first player's hand, and the game is not to.
pub fn draws_hand() -> bool {
    menu_is_up() && HAND_SHOWN.load(Ordering::Relaxed)
}

enum State {
    Loading(Receiver<Result<PauseButtons, String>>),
    Ready(Box<PauseButtons>),
    Failed,
}

pub(crate) struct PauseButton {
    state: State,
    /// The pause menu was up at the last look that no other menu covered.
    up: bool,
    /// A picture of the buttons is on the screen.
    shown: bool,
    covered: bool,
    /// The directions move the game's hand, and the pointer has rested since.
    by_keys: bool,
    last: Nav,
    input: Input,
    drawn: Instant,
    /// The Character page, once its button is picked, and what is meant for it.
    page: Option<CharacterPage>,
    events: Vec<egui::Event>,
    page_keys: NavInput,
}

impl PauseButton {
    /// `files` is the game's `files` folder.
    pub fn new(files: std::path::PathBuf) -> PauseButton {
        let (done, buttons) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(PauseButtons::load(&files)));
        PauseButton {
            state: State::Loading(buttons),
            up: false,
            shown: false,
            covered: false,
            by_keys: false,
            last: Nav::default(),
            input: Input::default(),
            drawn: Instant::now(),
            page: None,
            events: Vec::new(),
            page_keys: NavInput::default(),
        }
    }

    /// Its page is open: the game waits.
    pub fn is_open(&self) -> bool {
        self.page.is_some()
    }

    /// The game's pause menu is up with our buttons over it.
    pub fn is_up(&self) -> bool {
        self.up
    }

    /// The mouse, for the page. (The buttons go by the game's own pointer.)
    pub fn pointer(&mut self, pointer: Pointer) {
        if self.page.is_some() {
            self.events.push(page_event(pointer));
        }
    }

    /// Follows the game's pointer, on a picture `width` wide. Returns where it is.
    fn follow(&mut self, pointer: Option<[f32; 2]>, width: f32) -> Option<[f32; 2]> {
        let at = pointer.map(|[x, y]| [x * width / 2.0, -y * HEIGHT / 2.0]);
        let still = match (self.input.pointer, at) {
            (Some([x, y]), Some(at)) => (at[0] - x).hypot(at[1] - y) < STILL,
            (before, at) => before == at,
        };
        if !still {
            (self.input.pointer, self.input.pointer_moved) = (at, true);
        }
        at
    }

    /// Follows the game's pause menu. `covered`: another menu is open over it. `look` draws the page,
    /// where `playing` is marked. Returns what to show,
    /// when that changed, and what the player picked.
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, nav: Nav, now: Instant, shape: Shape, covered: bool, look: &mut SettingsMenu, playing: Portrait, sounds: &dyn Sounds) -> (Option<MenuFrame>, Option<Choice>) {
        if matches!(self.state, State::Loading(_)) {
            self.load();
        }
        let remote = sb4_input::sampled();
        // (The game reads no controller while the page holds it still.)
        let nav = if self.page.is_some() { nav } else { nav.or(Nav::from_remote(&remote)) };
        let last = std::mem::replace(&mut self.last, nav);
        self.input.up |= nav.up && !last.up;
        self.input.down |= nav.down && !last.down;
        self.input.left |= nav.left && !last.left;
        self.input.right |= nav.right && !last.right;
        self.input.confirm |= nav.accept && !last.accept;
        if self.page.is_some() {
            note_keys(&mut self.page_keys, nav, last);
            return (self.show_page(now, shape, look, sounds), None);
        }
        if !matches!(self.state, State::Ready(_)) {
            return (None, None);
        }
        // The press that closed the menu over it is not for this one.
        if std::mem::replace(&mut self.covered, covered) {
            self.input = Input { pointer: self.input.pointer, ..Input::default() };
        }
        if covered {
            sb4_input::beside_pause_menu(Beside::Nothing);
            self.drawn = now;
            return (None, None);
        }
        self.up = menu_is_up();
        let since = now.duration_since(self.drawn);
        if self.up && since < REDRAW {
            return (None, None);
        }
        self.drawn = now;
        let width = HEIGHT * shape.aspect;
        let pointer = self.follow(remote.pointer.filter(|_| self.up), width);
        let State::Ready(buttons) = &mut self.state else { return (None, None) };
        let choice = buttons.update(self.up, CHARACTERS.load(Ordering::Relaxed), width, &self.input, since.as_secs_f32());
        let Input { up, down, left, right, pointer_moved, .. } = self.input;
        self.input = Input { pointer: self.input.pointer, ..Input::default() };
        let on_ours = buttons.has_player();
        self.by_keys = self.up && !pointer_moved && !on_ours && (self.by_keys || up || down || left || right);
        let held = buttons.held_at(width);
        let hand = held.or(pointer.filter(|&at| !self.by_keys && pause_button::near(at, width)));
        HAND_SHOWN.store(hand.is_some(), Ordering::Relaxed);
        sb4_input::beside_pause_menu(match held {
            _ if !self.up => Beside::Nothing,
            _ if on_ours => Beside::On(held.map(|[x, y]| [x * 2.0 / width, -y * 2.0 / HEIGHT])),
            _ if self.by_keys => Beside::ByKeys,
            _ => Beside::Right,
        });
        if !self.up {
            return ((std::mem::take(&mut self.shown)).then(MenuFrame::default), None);
        }
        self.shown = true;
        if choice == Some(Choice::Character) {
            self.page = Some(CharacterPage::new(playing));
            self.events.clear();
            self.page_keys = NavInput::default();
            sb4_input::beside_pause_menu(Beside::Nothing);
        }
        let pixels_per_point = shape.pixels_per_layout_unit();
        let (primitives, textures) = buttons.draw(width, pixels_per_point, hand);
        let page = Page { primitives: Arc::new(primitives), size: [width, HEIGHT], whole: false, patches: Vec::new() };
        (Some(MenuFrame { page: Some(page), textures }), choice)
    }

    fn show_page(&mut self, now: Instant, shape: Shape, look: &mut SettingsMenu, sounds: &dyn Sounds) -> Option<MenuFrame> {
        if now.duration_since(self.drawn) < REDRAW {
            return None;
        }
        self.drawn = now;
        self.input = Input::default();
        let page = self.page.as_mut()?;
        let mut done = false;
        let frame = look.draw_other(std::mem::take(&mut self.events), std::mem::take(&mut self.page_keys), shape, sounds, |ctx, cx| {
            done = page.show(ctx, cx);
        });
        if done || look.failed() {
            self.page = None;
            // The menu waits again only after a frame of the game.
            menu_waits(true);
        }
        frame
    }

    fn load(&mut self) {
        let State::Loading(buttons) = &self.state else { return };
        let error = match buttons.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok(buttons)) => {
                self.state = State::Ready(Box::new(buttons));
                return;
            }
            Ok(Err(error)) => error,
            Err(TryRecvError::Disconnected) => "reading it stopped early".to_string(),
        };
        eprintln!("[menu] the pause menu's buttons cannot be drawn: {error}");
        self.state = State::Failed;
    }
}

fn note_keys(keys: &mut NavInput, nav: Nav, last: Nav) {
    keys.up |= nav.up && !last.up;
    keys.down |= nav.down && !last.down;
    keys.left |= nav.left && !last.left;
    keys.right |= nav.right && !last.right;
    keys.select |= nav.accept && !last.accept;
    keys.back |= nav.back && !last.back;
}

#[cfg(test)]
mod tests {
    use sb4_look::ui::Silent;
    use sb4_settings::{Character, YoshiColour};

    use super::*;
    use crate::settings_menu::tests::{SHAPE, menu};

    const DOWN: Nav = Nav { down: true, ..NONE };
    const RIGHT: Nav = Nav { right: true, ..NONE };
    const ACCEPT: Nav = Nav { accept: true, ..NONE };
    const NONE: Nav = Nav { up: false, down: false, left: false, right: false, accept: false, back: false, both_sticks: false, menu: false };

    #[test]
    fn the_directions_pick_a_character_and_a_colour() {
        let mut look = menu(false, "character-page");
        let mut press = |from: Character, presses: &[Nav]| {
            let mut button = PauseButton::new(std::path::PathBuf::new());
            button.page = Some(CharacterPage::new(from.into()));
            let mut now = button.drawn;
            for nav in presses.iter().flat_map(|&nav| [NONE, nav]) {
                now += Duration::from_millis(20);
                button.update(nav, now, SHAPE, false, &mut look, from.into(), &Silent);
            }
            button.is_open()
        };
        assert!(!press(Character::Mario, &[DOWN, ACCEPT]));
        assert_eq!(crate::character_page::take_picked(), Some(Character::Luigi));
        assert!(press(Character::Mario, &[RIGHT]));
        assert_eq!(crate::character_page::take_coloured(), None);
        assert!(press(Character::Yoshi, &[RIGHT]));
        assert_eq!(crate::character_page::take_coloured().map(|looks| looks.yoshi), Some(YoshiColour::Red));
        assert_eq!(crate::character_page::take_picked(), None);
    }

    #[test]
    fn the_list_stays_where_a_finger_left_it() {
        use egui::{Event, Modifiers, PointerButton, pos2};
        sb4_look::ui::set_phone(true);
        let phone = Shape { aspect: 2340.0 / 1080.0, pixels_per_point: 3.0, room: crate::settings_menu::Room::on_a_phone(1080.0, 3.0, [0.0; 4]) };
        let mut look = menu(false, "character-list");
        let mut page = CharacterPage::new(Character::Mario.into());
        let mut draw = |look: &mut SettingsMenu, events: Vec<Event>| {
            look.draw_other(events, NavInput::default(), phone, &Silent, |ctx, cx| {
                page.show(ctx, cx);
            });
            std::thread::sleep(Duration::from_millis(8));
            look.place_of(egui::Id::new(("character", Character::Mario.number())))
        };
        for _ in 0..10 {
            draw(&mut look, Vec::new());
        }
        let start = draw(&mut look, Vec::new());
        let at = |y: f32| pos2(start.center().x, y);
        let button = |y: f32, pressed: bool| Event::PointerButton { pos: at(y), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        // (The system moves its mouse to the finger as it lands.)
        let lands = |y: f32| vec![Event::PointerMoved(at(y)), button(y, true)];
        let (top, bottom) = (start.center().y, start.center().y + 100.0);
        draw(&mut look, lands(bottom));
        for step in 1..=10 {
            draw(&mut look, vec![Event::PointerMoved(at(bottom - 10.0 * step as f32))]);
        }
        draw(&mut look, vec![button(top, false)]);
        for _ in 0..80 {
            draw(&mut look, Vec::new());
        }
        let left = draw(&mut look, Vec::new());
        assert!(left.top() < start.top() - 50.0);
        draw(&mut look, lands(bottom));
        draw(&mut look, vec![Event::PointerMoved(at(bottom - 1.0))]);
        assert!((draw(&mut look, Vec::new()).top() - left.top()).abs() < 2.0);
        sb4_look::ui::set_phone(false);
    }
}
