//! What is typed in the window, for the pages that take text.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use egui::{Event, Modifiers, Rect};
use sb4_settings::Key;

thread_local! {
    static TYPED: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static MODIFIERS: Cell<Modifiers> = const { Cell::new(Modifiers::NONE) };
    static FIELD_DRAWN: Cell<Option<(Instant, Rect)>> = const { Cell::new(None) };
    /// The keyboard on the screen was closed over the row that still has the keys.
    static PUT_AWAY: Cell<bool> = const { Cell::new(false) };
}

/// Letters kept while nothing reads them.
const MOST: usize = 256;

/// A row of text that has the keys is drawn again well within this.
const FIELD_GONE: Duration = Duration::from_millis(250);

/// Told each time a row of text is drawn that has the keys, and where, in points.
pub fn field_drawn(at: Rect) {
    if field().is_none() {
        ask();
    }
    FIELD_DRAWN.set(Some((Instant::now(), at)));
}

/// The row of text that has the keys.
pub fn field() -> Option<Rect> {
    FIELD_DRAWN.get().filter(|(drawn, _)| drawn.elapsed() < FIELD_GONE).map(|(_, at)| at)
}

/// The keyboard on the screen is to come (back).
pub fn ask() {
    PUT_AWAY.set(false);
}

/// The keyboard on the screen is closed until a row of text is touched again.
pub fn put_away() {
    PUT_AWAY.set(true);
    crate::coop_panel::close_chat();
}

/// Whether letters are wanted: some systems send them, and show a keyboard on the screen, only
/// when asked.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub fn wanted() -> bool {
    crate::coop_panel::chat_open() || (!PUT_AWAY.get() && field().is_some())
}

fn push(event: Event) {
    if crate::coop_panel::chat_open() {
        crate::coop_panel::chat_event(&event);
        return;
    }
    TYPED.with_borrow_mut(|typed| {
        if typed.len() < MOST {
            typed.push(event);
        }
    });
}

pub fn key(key: Key, down: bool, repeat: bool) {
    let mut held = MODIFIERS.get();
    match key {
        Key::ControlLeft | Key::ControlRight => {
            held.ctrl = down;
            held.command = down;
        }
        Key::ShiftLeft | Key::ShiftRight => held.shift = down,
        _ => {}
    }
    MODIFIERS.set(held);
    if down && held.ctrl && key == Key::KeyV {
        paste();
        return;
    }
    let key = match key {
        Key::Backspace => egui::Key::Backspace,
        Key::Delete => egui::Key::Delete,
        Key::ArrowLeft => egui::Key::ArrowLeft,
        Key::ArrowRight => egui::Key::ArrowRight,
        Key::ArrowUp => egui::Key::ArrowUp,
        Key::ArrowDown => egui::Key::ArrowDown,
        Key::Home => egui::Key::Home,
        Key::End => egui::Key::End,
        Key::Tab => egui::Key::Tab,
        Key::Escape => egui::Key::Escape,
        Key::Enter | Key::NumpadEnter if !repeat => egui::Key::Enter,
        Key::KeyA if held.ctrl => egui::Key::A,
        _ => return,
    };
    push(press(key, down, held));
}

pub fn paste() {
    if let Some(text) = super::clipboard() {
        push(Event::Paste(text));
    }
}

pub fn press(key: egui::Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
}

pub fn letter(letter: char) {
    if !letter.is_control() {
        push(Event::Text(letter.to_string()));
    }
}

/// What was typed since the last call, and the modifiers held.
pub fn take() -> (Vec<Event>, Modifiers) {
    (TYPED.take(), MODIFIERS.get())
}
