//! Reading raw input for rebinding: which keys and mouse buttons are held, and what the gamepad
//! is doing.

#[cfg(any(windows, target_os = "macos"))]
use gilrs::{Axis, Button, EventType, GamepadId, Gilrs};
use sb4_settings::InputBind;
#[cfg(any(windows, target_os = "macos"))]
use sb4_settings::{AxisDirection, GamepadBind, PadAxis, PadButton};

// ---------------------------------------------------------------------------------------------
// Keyboard and mouse
// ---------------------------------------------------------------------------------------------

#[cfg(windows)]
mod keys {
    use sb4_settings::{InputBind, Key, MouseButton};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyboardLayout, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW};

    /// Virtual-key code for every bindable key and mouse button, on a US keyboard.
    const TABLE: &[(i32, InputBind)] = {
        use InputBind::{Key as K, Mouse as M};
        &[
            (0x01, M(MouseButton::Left)),
            (0x02, M(MouseButton::Right)),
            (0x04, M(MouseButton::Middle)),
            (0x05, M(MouseButton::Extra1)),
            (0x06, M(MouseButton::Extra2)),
            (0x41, K(Key::KeyA)),
            (0x42, K(Key::KeyB)),
            (0x43, K(Key::KeyC)),
            (0x44, K(Key::KeyD)),
            (0x45, K(Key::KeyE)),
            (0x46, K(Key::KeyF)),
            (0x47, K(Key::KeyG)),
            (0x48, K(Key::KeyH)),
            (0x49, K(Key::KeyI)),
            (0x4A, K(Key::KeyJ)),
            (0x4B, K(Key::KeyK)),
            (0x4C, K(Key::KeyL)),
            (0x4D, K(Key::KeyM)),
            (0x4E, K(Key::KeyN)),
            (0x4F, K(Key::KeyO)),
            (0x50, K(Key::KeyP)),
            (0x51, K(Key::KeyQ)),
            (0x52, K(Key::KeyR)),
            (0x53, K(Key::KeyS)),
            (0x54, K(Key::KeyT)),
            (0x55, K(Key::KeyU)),
            (0x56, K(Key::KeyV)),
            (0x57, K(Key::KeyW)),
            (0x58, K(Key::KeyX)),
            (0x59, K(Key::KeyY)),
            (0x5A, K(Key::KeyZ)),
            (0x30, K(Key::Digit0)),
            (0x31, K(Key::Digit1)),
            (0x32, K(Key::Digit2)),
            (0x33, K(Key::Digit3)),
            (0x34, K(Key::Digit4)),
            (0x35, K(Key::Digit5)),
            (0x36, K(Key::Digit6)),
            (0x37, K(Key::Digit7)),
            (0x38, K(Key::Digit8)),
            (0x39, K(Key::Digit9)),
            (0x70, K(Key::F1)),
            (0x71, K(Key::F2)),
            (0x72, K(Key::F3)),
            (0x73, K(Key::F4)),
            (0x74, K(Key::F5)),
            (0x75, K(Key::F6)),
            (0x76, K(Key::F7)),
            (0x77, K(Key::F8)),
            (0x78, K(Key::F9)),
            (0x79, K(Key::F10)),
            (0x7A, K(Key::F11)),
            (0x7B, K(Key::F12)),
            (0x26, K(Key::ArrowUp)),
            (0x28, K(Key::ArrowDown)),
            (0x25, K(Key::ArrowLeft)),
            (0x27, K(Key::ArrowRight)),
            (0x20, K(Key::Space)),
            (0x0D, K(Key::Enter)),
            (0x1B, K(Key::Escape)),
            (0x09, K(Key::Tab)),
            (0x08, K(Key::Backspace)),
            (0x14, K(Key::CapsLock)),
            (0xA0, K(Key::ShiftLeft)),
            (0xA1, K(Key::ShiftRight)),
            (0xA2, K(Key::ControlLeft)),
            (0xA3, K(Key::ControlRight)),
            (0xA4, K(Key::AltLeft)),
            (0xA5, K(Key::AltRight)),
            (0x2D, K(Key::Insert)),
            (0x2E, K(Key::Delete)),
            (0x24, K(Key::Home)),
            (0x23, K(Key::End)),
            (0x21, K(Key::PageUp)),
            (0x22, K(Key::PageDown)),
            (0xBD, K(Key::Minus)),
            (0xBB, K(Key::Equal)),
            (0xDB, K(Key::BracketLeft)),
            (0xDD, K(Key::BracketRight)),
            (0xDC, K(Key::Backslash)),
            (0xBA, K(Key::Semicolon)),
            (0xDE, K(Key::Quote)),
            (0xBC, K(Key::Comma)),
            (0xBE, K(Key::Period)),
            (0xBF, K(Key::Slash)),
            (0xC0, K(Key::Backquote)),
            (0x60, K(Key::Numpad0)),
            (0x61, K(Key::Numpad1)),
            (0x62, K(Key::Numpad2)),
            (0x63, K(Key::Numpad3)),
            (0x64, K(Key::Numpad4)),
            (0x65, K(Key::Numpad5)),
            (0x66, K(Key::Numpad6)),
            (0x67, K(Key::Numpad7)),
            (0x68, K(Key::Numpad8)),
            (0x69, K(Key::Numpad9)),
            (0x6B, K(Key::NumpadAdd)),
            (0x6D, K(Key::NumpadSubtract)),
            (0x6A, K(Key::NumpadMultiply)),
            (0x6F, K(Key::NumpadDivide)),
            (0x6E, K(Key::NumpadDecimal)),
        ]
    };

    /// Keys whose virtual-key code goes with what they type, which another keyboard layout puts
    /// elsewhere: letters, digits and the punctuation between them.
    fn types(key: Key) -> bool {
        use Key::*;
        matches!(
            key,
            KeyA | KeyB | KeyC | KeyD | KeyE | KeyF | KeyG | KeyH | KeyI | KeyJ | KeyK | KeyL | KeyM | KeyN | KeyO | KeyP | KeyQ
                | KeyR | KeyS | KeyT | KeyU | KeyV | KeyW | KeyX | KeyY | KeyZ | Digit0 | Digit1 | Digit2 | Digit3 | Digit4 | Digit5
                | Digit6 | Digit7 | Digit8 | Digit9 | Minus | Equal | BracketLeft | BracketRight | Backslash | Semicolon | Quote
                | Comma | Period | Slash | Backquote
        )
    }

    /// The virtual-key code of `bind`, `us` being the one it has on a US keyboard. The settings
    /// name a key by its place, as the game reads it, so for one that types something this is the
    /// code the player's own layout gives that place.
    pub(super) fn code_of(us: i32, bind: InputBind) -> i32 {
        let InputBind::Key(key) = bind else { return us };
        if !types(key) {
            return us;
        }
        let Some(place) = (0..0x60u8).find(|&code| sb4_input::scancode::key(code, false) == Some(key)) else { return us };
        // SAFETY: MapVirtualKeyW only looks the code up; it has no preconditions.
        match unsafe { MapVirtualKeyW(u32::from(place), MAPVK_VSC_TO_VK_EX) } {
            0 => us,
            vk => vk as i32,
        }
    }

    #[cfg(test)]
    pub(super) fn table() -> &'static [(i32, InputBind)] {
        TABLE
    }

    fn is_down(vk: i32) -> bool {
        // SAFETY: GetAsyncKeyState takes any virtual-key code and has no other preconditions.
        (unsafe { GetAsyncKeyState(vk) } as u16) & 0x8000 != 0
    }

    /// Every bindable key and mouse button held right now, system-wide. Only call while the
    /// launcher window has focus.
    pub fn held(_ctx: &egui::Context) -> Vec<InputBind> {
        thread_local! {
            /// The table's codes on the keyboard layout they were looked up for.
            static CODES: std::cell::RefCell<(usize, Vec<i32>)> = const { std::cell::RefCell::new((0, Vec::new())) };
        }
        // SAFETY: GetKeyboardLayout has no preconditions (0: this thread's).
        let layout = unsafe { GetKeyboardLayout(0) } as usize;
        let held = CODES.with_borrow_mut(|(of, codes)| {
            if *of != layout || codes.is_empty() {
                (*of, *codes) = (layout, TABLE.iter().map(|&(vk, bind)| code_of(vk, bind)).collect());
            }
            TABLE.iter().zip(codes.iter()).filter(|&(_, &code)| is_down(code)).map(|((_, bind), _)| *bind).collect()
        });
        without_made_up_ctrl(held)
    }

    /// Where the right Alt is AltGr (German, French, Spanish and more), Windows makes up a left
    /// Ctrl that goes down with it. It is no key the player pressed, and the game leaves it out too.
    pub(super) fn without_made_up_ctrl(mut held: Vec<InputBind>) -> Vec<InputBind> {
        if held.contains(&InputBind::Key(Key::AltRight)) {
            held.retain(|bind| *bind != InputBind::Key(Key::ControlLeft));
        }
        held
    }
}

#[cfg(any(not(windows), feature = "sdl-window"))]
mod names {
    use sb4_settings::Key;

    /// The settings' name of the key egui calls `key`, by its place.
    pub(super) fn map_key(key: egui::Key) -> Option<Key> {
        use egui::Key as E;
        Some(match key {
            E::A => Key::KeyA,
            E::B => Key::KeyB,
            E::C => Key::KeyC,
            E::D => Key::KeyD,
            E::E => Key::KeyE,
            E::F => Key::KeyF,
            E::G => Key::KeyG,
            E::H => Key::KeyH,
            E::I => Key::KeyI,
            E::J => Key::KeyJ,
            E::K => Key::KeyK,
            E::L => Key::KeyL,
            E::M => Key::KeyM,
            E::N => Key::KeyN,
            E::O => Key::KeyO,
            E::P => Key::KeyP,
            E::Q => Key::KeyQ,
            E::R => Key::KeyR,
            E::S => Key::KeyS,
            E::T => Key::KeyT,
            E::U => Key::KeyU,
            E::V => Key::KeyV,
            E::W => Key::KeyW,
            E::X => Key::KeyX,
            E::Y => Key::KeyY,
            E::Z => Key::KeyZ,
            E::Num0 => Key::Digit0,
            E::Num1 => Key::Digit1,
            E::Num2 => Key::Digit2,
            E::Num3 => Key::Digit3,
            E::Num4 => Key::Digit4,
            E::Num5 => Key::Digit5,
            E::Num6 => Key::Digit6,
            E::Num7 => Key::Digit7,
            E::Num8 => Key::Digit8,
            E::Num9 => Key::Digit9,
            E::F1 => Key::F1,
            E::F2 => Key::F2,
            E::F3 => Key::F3,
            E::F4 => Key::F4,
            E::F5 => Key::F5,
            E::F6 => Key::F6,
            E::F7 => Key::F7,
            E::F8 => Key::F8,
            E::F9 => Key::F9,
            E::F10 => Key::F10,
            E::F11 => Key::F11,
            E::F12 => Key::F12,
            E::ArrowUp => Key::ArrowUp,
            E::ArrowDown => Key::ArrowDown,
            E::ArrowLeft => Key::ArrowLeft,
            E::ArrowRight => Key::ArrowRight,
            E::Space => Key::Space,
            E::Enter => Key::Enter,
            E::Escape => Key::Escape,
            E::Tab => Key::Tab,
            E::Backspace => Key::Backspace,
            E::Insert => Key::Insert,
            E::Delete => Key::Delete,
            E::Home => Key::Home,
            E::End => Key::End,
            E::PageUp => Key::PageUp,
            E::PageDown => Key::PageDown,
            E::Minus => Key::Minus,
            // (Only the numeric pad's key is named so by its place: the other is `Equals`.)
            E::Plus => Key::NumpadAdd,
            E::Equals => Key::Equal,
            E::OpenBracket => Key::BracketLeft,
            E::CloseBracket => Key::BracketRight,
            E::Backslash => Key::Backslash,
            E::Semicolon => Key::Semicolon,
            E::Quote => Key::Quote,
            E::Comma => Key::Comma,
            E::Period => Key::Period,
            E::Slash => Key::Slash,
            E::Backtick => Key::Backquote,
            _ => return None,
        })
    }

    /// The key egui knows at the place of `key`: none for one egui has no name for. The numeric
    /// pad's digits and Enter are the row's, as egui has them.
    #[cfg(any(target_os = "android", feature = "sdl-window"))]
    pub(crate) fn egui_key(key: Key) -> Option<egui::Key> {
        let key = match key {
            Key::NumpadEnter => Key::Enter,
            Key::Numpad0 => Key::Digit0,
            Key::Numpad1 => Key::Digit1,
            Key::Numpad2 => Key::Digit2,
            Key::Numpad3 => Key::Digit3,
            Key::Numpad4 => Key::Digit4,
            Key::Numpad5 => Key::Digit5,
            Key::Numpad6 => Key::Digit6,
            Key::Numpad7 => Key::Digit7,
            Key::Numpad8 => Key::Digit8,
            Key::Numpad9 => Key::Digit9,
            key => key,
        };
        egui::Key::ALL.iter().copied().find(|named| map_key(*named) == Some(key))
    }

    #[cfg(all(test, any(target_os = "android", feature = "sdl-window")))]
    #[test]
    fn a_key_is_named_to_egui_by_its_place() {
        assert_eq!(egui_key(Key::Enter), Some(egui::Key::Enter));
        assert_eq!(egui_key(Key::NumpadEnter), Some(egui::Key::Enter));
        assert_eq!(egui_key(Key::Numpad7), Some(egui::Key::Num7));
        assert_eq!(egui_key(Key::Equal), Some(egui::Key::Equals));
        assert_eq!(egui_key(Key::NumpadAdd), Some(egui::Key::Plus));
        assert_eq!(egui_key(Key::ShiftLeft), None, "a modifier");
        for key in egui::Key::ALL.iter().copied().filter(|key| map_key(*key).is_some()) {
            assert_eq!(map_key(key).and_then(egui_key), Some(key));
        }
    }
}
#[cfg(any(target_os = "android", feature = "sdl-window"))]
pub(crate) use names::egui_key;

#[cfg(not(windows))]
mod keys {
    use super::names::map_key;
    use sb4_settings::{InputBind, Key, MouseButton};

    /// The keys held, by their place on the keyboard, after `events`: what each key does on the
    /// player's layout does not matter to the game, which reads their places. Every key
    /// event names its place (`physical_key`), and a press that does not is taken as typed.
    /// Nothing is held as the window loses the keyboard or has it back (what was let go of in
    /// between was not told), and a key pressed with Command is not held at all: the system
    /// tells of no letting go of it.
    pub(super) fn track(held: &mut Vec<egui::Key>, events: &[egui::Event]) {
        for event in events {
            match event {
                egui::Event::Key { key, physical_key, pressed, modifiers, .. } => {
                    let key = physical_key.unwrap_or(*key);
                    held.retain(|k| *k != key);
                    if *pressed && !modifiers.mac_cmd {
                        held.push(key);
                    }
                }
                egui::Event::WindowFocused(_) => held.clear(),
                _ => {}
            }
        }
    }

    /// Keys and mouse buttons held right now, as far as the windowing layer reports them.
    /// Left and right modifier keys cannot be told apart here, so the left one is reported; nor
    /// can the numeric pad's digits from the row's, and Caps Lock is not reported at all.
    pub fn held(ctx: &egui::Context) -> Vec<InputBind> {
        // The keys are taken by their place, from the key events (egui's own list is by what
        // they type). On macOS a key pressed with Command is never let go of as far as the
        // system tells, and Command is not a key the game binds, so none count while it is down.
        let places: Vec<egui::Key> = {
            let id = egui::Id::new("held_keys_by_place");
            let mut held: Vec<egui::Key> = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
            ctx.input(|i| track(&mut held, &i.raw.events));
            ctx.data_mut(|d| d.insert_temp(id, held.clone()));
            if ctx.input(|i| i.modifiers.mac_cmd) { Vec::new() } else { held }
        };
        ctx.input(|i| {
            let mut out: Vec<InputBind> = places
                .iter()
                .filter_map(|k| map_key(*k))
                .map(InputBind::Key)
                .collect();
            for (flag, key) in [
                (i.modifiers.shift, Key::ShiftLeft),
                (i.modifiers.ctrl, Key::ControlLeft),
                (i.modifiers.alt, Key::AltLeft),
            ] {
                if flag {
                    out.push(InputBind::Key(key));
                }
            }
            for (button, bind) in [
                (egui::PointerButton::Primary, MouseButton::Left),
                (egui::PointerButton::Secondary, MouseButton::Right),
                (egui::PointerButton::Middle, MouseButton::Middle),
                (egui::PointerButton::Extra1, MouseButton::Extra1),
                (egui::PointerButton::Extra2, MouseButton::Extra2),
            ] {
                if i.pointer.button_down(button) {
                    out.push(InputBind::Mouse(bind));
                }
            }
            out
        })
    }
}

/// Every bindable key and mouse button held right now.
pub fn held_inputs(ctx: &egui::Context) -> Vec<InputBind> {
    keys::held(ctx)
}

/// True while the key or button of `bind` is held.
pub fn is_held(held: &[InputBind], bind: InputBind) -> bool {
    held.contains(&bind)
}

/// Keys the capture prompt must never treat as a binding while they are still held from the
/// click or key press that opened it.
pub fn is_mouse(bind: InputBind) -> bool {
    matches!(bind, InputBind::Mouse(_))
}

// ---------------------------------------------------------------------------------------------
// Gamepad
// ---------------------------------------------------------------------------------------------

#[cfg(any(windows, target_os = "macos"))]
fn map_button(button: Button) -> Option<PadButton> {
    Some(match button {
        Button::South => PadButton::South,
        Button::East => PadButton::East,
        Button::North => PadButton::North,
        Button::West => PadButton::West,
        Button::LeftTrigger => PadButton::LeftTrigger,
        Button::LeftTrigger2 => PadButton::LeftTrigger2,
        Button::RightTrigger => PadButton::RightTrigger,
        Button::RightTrigger2 => PadButton::RightTrigger2,
        Button::Select => PadButton::Select,
        Button::Start => PadButton::Start,
        Button::Mode => PadButton::Mode,
        Button::LeftThumb => PadButton::LeftThumb,
        Button::RightThumb => PadButton::RightThumb,
        Button::DPadUp => PadButton::DPadUp,
        Button::DPadDown => PadButton::DPadDown,
        Button::DPadLeft => PadButton::DPadLeft,
        Button::DPadRight => PadButton::DPadRight,
        _ => return None,
    })
}

#[cfg(any(windows, target_os = "macos"))]
fn unmap_button(button: PadButton) -> Option<Button> {
    Some(match button {
        PadButton::South => Button::South,
        PadButton::East => Button::East,
        PadButton::North => Button::North,
        PadButton::West => Button::West,
        PadButton::LeftTrigger => Button::LeftTrigger,
        PadButton::LeftTrigger2 => Button::LeftTrigger2,
        PadButton::RightTrigger => Button::RightTrigger,
        PadButton::RightTrigger2 => Button::RightTrigger2,
        PadButton::Select => Button::Select,
        PadButton::Start => Button::Start,
        PadButton::Mode => Button::Mode,
        PadButton::LeftThumb => Button::LeftThumb,
        PadButton::RightThumb => Button::RightThumb,
        PadButton::DPadUp => Button::DPadUp,
        PadButton::DPadDown => Button::DPadDown,
        PadButton::DPadLeft => Button::DPadLeft,
        PadButton::DPadRight => Button::DPadRight,
        // gilrs has none of these: only SDL reads them (a Steam Controller's back buttons and
        // trackpad clicks), and without SDL they are never held. (Not its `Unknown`: asked
        // whether that is pressed, it panics.)
        PadButton::LeftPaddle1 | PadButton::RightPaddle1 | PadButton::LeftPaddle2 | PadButton::RightPaddle2 | PadButton::LeftPad | PadButton::RightPad => {
            return None;
        }
    })
}

#[cfg(any(windows, target_os = "macos"))]
fn map_axis(axis: Axis) -> Option<PadAxis> {
    Some(match axis {
        Axis::LeftStickX => PadAxis::LeftStickX,
        Axis::LeftStickY => PadAxis::LeftStickY,
        Axis::RightStickX => PadAxis::RightStickX,
        Axis::RightStickY => PadAxis::RightStickY,
        Axis::LeftZ => PadAxis::LeftZ,
        Axis::RightZ => PadAxis::RightZ,
        _ => return None,
    })
}

#[cfg(any(windows, target_os = "macos"))]
fn unmap_axis(axis: PadAxis) -> Axis {
    match axis {
        PadAxis::LeftStickX => Axis::LeftStickX,
        PadAxis::LeftStickY => Axis::LeftStickY,
        PadAxis::RightStickX => Axis::RightStickX,
        PadAxis::RightStickY => Axis::RightStickY,
        PadAxis::LeftZ => Axis::LeftZ,
        PadAxis::RightZ => Axis::RightZ,
    }
}

/// How far an axis must be pushed to be taken as a binding.
pub const AXIS_BIND_THRESHOLD: f32 = 0.6;
/// How close to rest an axis must return before it can be bound again.
pub(crate) const AXIS_REST_THRESHOLD: f32 = 0.25;

/// The menu move of the right stick at `x`, `y` (up positive): one each time it is pushed past
/// [`AXIS_BIND_THRESHOLD`] from rest, like a D-pad press, to the side it is pushed furthest.
/// `rested` says whether it has come back near the middle since its last move.
pub(crate) fn stick_nav(x: f32, y: f32, rested: &mut bool) -> Option<Nav> {
    let far = x.abs().max(y.abs());
    if far < AXIS_REST_THRESHOLD {
        *rested = true;
        return None;
    }
    if far < AXIS_BIND_THRESHOLD || !*rested {
        return None;
    }
    *rested = false;
    Some(match (x.abs() > y.abs(), x > 0.0, y > 0.0) {
        (true, true, _) => Nav::Right,
        (true, false, _) => Nav::Left,
        (false, _, true) => Nav::Up,
        (false, _, false) => Nav::Down,
    })
}

/// The gamepads, through the system's SDL 3 on Linux (`pads.rs`), which needs no libudev to build.
#[cfg(not(any(windows, target_os = "macos")))]
pub use crate::pads::Pads;

/// A menu move made on a gamepad (shared with the look's `NavInput`).
pub use sb4_look::ui::Nav;

#[cfg(any(windows, target_os = "macos"))]
/// The gamepads, through gilrs.
pub struct GilrsPads {
    gilrs: Option<Gilrs>,
    active: Option<GamepadId>,
    /// Something bindable the player just did, waiting to be taken by a capture prompt.
    pressed: Option<GamepadBind>,
    /// Axes that have been at rest since the last binding came from them.
    rested: [bool; PadAxis::ALL.len()],
    /// Menu moves since the interface last asked.
    nav: Vec<Nav>,
    /// And the right stick's (see [`stick_nav`]), and whether it has been at rest since its last.
    stick_nav: Vec<Nav>,
    stick_rested: bool,
    /// When gilrs is to be started again, after it failed to (see `poll_events`).
    reopen_at: Option<f64>,
}

#[cfg(any(windows, target_os = "macos"))]
impl Default for GilrsPads {
    fn default() -> Self {
        Self::new()
    }
}

/// gilrs, started: `None` where it cannot read gamepads here, and where it panicked starting (it
/// reads every pad there is as it starts, and gilrs-core's Windows code unwraps what Windows says
/// of each, which fails for a pad pulled out at that moment).
#[cfg(any(windows, target_os = "macos"))]
fn open_gilrs() -> Option<Gilrs> {
    match std::panic::catch_unwind(Gilrs::new) {
        Ok(Ok(g)) => Some(g),
        Ok(Err(gilrs::Error::NotImplemented(g))) => Some(g),
        Ok(Err(_)) | Err(_) => None,
    }
}

/// How long after gilrs failed to start again it is tried once more, in seconds.
#[cfg(any(windows, target_os = "macos"))]
const REOPEN_AFTER: f64 = 2.0;

/// Takes the events `next` gives until it has no more, handing each to `take`; `false` where
/// `next` panicked, which ends the taking.
///
/// gilrs 0.11 can panic in `next_event` on Windows when a gamepad is plugged in (issue 23: the
/// launcher closed then, with a Switch Pro Controller, Nintendo's and 8BitDo's). Its own thread
/// finds the new pad in Windows' list of controllers and reads it every 8 ms, and a pad that keeps
/// sending reports, as a Switch pad does with its sticks never quite still, gives events at once.
/// The pad's `Connected` comes from Windows' callback, on another thread. An event that comes
/// before it is for a pad gilrs knows but its own list of gamepads does not have yet, and
/// `Gilrs::gamepad` indexes that list past its end. (An Xbox pad at rest reads the same twice and
/// gives no event, and pads already there when gilrs starts are on both lists.) The launcher has
/// no panic hook that ends it, so the panic is caught here. That gilrs is not used again, its two
/// lists of pads being of different lengths by then: it is started anew (see
/// `GilrsPads::poll_events`), and lists the pad as it starts.
#[cfg(any(windows, target_os = "macos"))]
fn drain<E>(mut next: impl FnMut() -> Option<E>, mut take: impl FnMut(E)) -> bool {
    loop {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut next)) {
            Ok(Some(event)) => take(event),
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl GilrsPads {
    pub fn new() -> GilrsPads {
        let gilrs = open_gilrs();
        let active = gilrs
            .as_ref()
            .and_then(|g| g.gamepads().next().map(|(id, _)| id));
        GilrsPads {
            gilrs,
            active,
            pressed: None,
            rested: [true; PadAxis::ALL.len()],
            nav: Vec::new(),
            stick_nav: Vec::new(),
            // (A stick held as the launcher starts is no move.)
            stick_rested: false,
            reopen_at: None,
        }
    }

    /// The menu moves made since the last call.
    pub fn take_nav(&mut self) -> Vec<Nav> {
        std::mem::take(&mut self.nav)
    }

    /// The right stick's menu moves made since the last call.
    pub fn take_stick_nav(&mut self) -> Vec<Nav> {
        std::mem::take(&mut self.stick_nav)
    }

    /// Drains pending gamepad events. Call once per frame, with the time in seconds.
    pub fn poll(&mut self, now: f64) {
        if self.gilrs.is_none() {
            match self.reopen_at {
                // (Not opened at the start: tried again in a while, as after it stopped.)
                None => self.reopen_at = Some(now + REOPEN_AFTER),
                Some(at) if now >= at => {
                    self.gilrs = open_gilrs();
                    self.reopen_at = self.gilrs.is_none().then_some(now + REOPEN_AFTER);
                }
                Some(_) => {}
            }
        }
        self.poll_events(now);
        let (x, y) = self.stick(false);
        if let Some(nav) = stick_nav(x, y, &mut self.stick_rested) {
            self.stick_nav.push(nav);
        }
        // Keep the queues short if nothing is reading them.
        for queue in [&mut self.nav, &mut self.stick_nav] {
            if queue.len() > 16 {
                queue.drain(..queue.len() - 16);
            }
        }
    }

    fn poll_events(&mut self, now: f64) {
        let Some(gilrs) = &mut self.gilrs else { return };
        let mut events = Vec::new();
        let whole = drain(|| gilrs.next_event(), |event| events.push(event));
        for event in events {
            match event.event {
                EventType::Connected => {
                    if self.active.is_none() {
                        self.active = Some(event.id);
                    }
                }
                EventType::Disconnected => {
                    if self.active == Some(event.id) {
                        self.active = None;
                    }
                }
                EventType::ButtonPressed(button, _) => {
                    // Whichever pad the player touches becomes the one shown and tested.
                    self.active = Some(event.id);
                    if let Some(nav) = match button {
                        Button::DPadUp => Some(Nav::Up),
                        Button::DPadDown => Some(Nav::Down),
                        Button::DPadLeft => Some(Nav::Left),
                        Button::DPadRight => Some(Nav::Right),
                        Button::South => Some(Nav::Select),
                        Button::East => Some(Nav::Back),
                        _ => None,
                    } {
                        self.nav.push(nav);
                    }
                    if let Some(button) = map_button(button) {
                        self.pressed = Some(GamepadBind::Button(button));
                    }
                }
                EventType::AxisChanged(axis, value, _) => {
                    let Some(axis) = map_axis(axis) else { continue };
                    let slot = PadAxis::ALL.iter().position(|a| *a == axis).unwrap_or(0);
                    if value.abs() < AXIS_REST_THRESHOLD {
                        self.rested[slot] = true;
                    } else if value.abs() >= AXIS_BIND_THRESHOLD && self.rested[slot] {
                        self.rested[slot] = false;
                        self.active = Some(event.id);
                        let direction = if value > 0.0 {
                            AxisDirection::Positive
                        } else {
                            AxisDirection::Negative
                        };
                        self.pressed = Some(GamepadBind::Axis(axis, direction));
                    }
                }
                _ => {}
            }
        }
        if !whole {
            // (See `drain`.) Started again, gilrs lists the gamepads that are there now, the new
            // one too, so the next events find it; the ids of the gilrs before mean nothing to it.
            eprintln!("[launcher] gilrs failed on a gamepad that had just been plugged in, and is started again");
            self.gilrs = open_gilrs();
            self.active = None;
            // (Tried again later where it does not start: see `poll`.)
            self.reopen_at = self.gilrs.is_none().then_some(now + REOPEN_AFTER);
        }
        if self.active.is_none() {
            let first = self.gilrs.as_ref().and_then(|g| g.gamepads().next());
            self.active = first.map(|(id, _)| id);
        }
    }

    /// Takes the most recent button press or stick push, if there was one since the last call.
    pub fn take_pressed(&mut self) -> Option<GamepadBind> {
        self.pressed.take()
    }
}

#[cfg(any(windows, target_os = "macos"))]
/// The settings screen's binding prompt takes its presses from here.
impl sb4_look::settings::PadPresses for GilrsPads {
    fn clear_pressed(&mut self) {
        GilrsPads::clear_pressed(self);
    }

    fn take_pressed(&mut self) -> Option<GamepadBind> {
        GilrsPads::take_pressed(self)
    }
}

#[cfg(any(windows, target_os = "macos"))]
/// The Controls page shows this gamepad.
impl sb4_look::settings::Pad for GilrsPads {
    fn name(&self) -> Option<String> {
        GilrsPads::name(self)
    }

    fn kind(&self) -> sb4_settings::PadKind {
        GilrsPads::kind(self)
    }

    fn stick(&self, left: bool) -> (f32, f32) {
        GilrsPads::stick(self, left)
    }

    fn is_held(&self, bind: GamepadBind, threshold: f32) -> bool {
        GilrsPads::is_held(self, bind, threshold)
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl GilrsPads {

    /// Forgets any press that happened before a capture prompt opened.
    pub fn clear_pressed(&mut self) {
        self.pressed = None;
    }

    /// Name of the gamepad in use, if one is connected.
    pub fn name(&self) -> Option<String> {
        let gilrs = self.gilrs.as_ref()?;
        let pad = gilrs.connected_gamepad(self.active?)?;
        Some(pad.name().to_string())
    }

    /// What kind of gamepad the one in use is (an Xbox pad's, with none connected).
    pub fn kind(&self) -> sb4_settings::PadKind {
        let pad = self.gilrs.as_ref().zip(self.active).and_then(|(g, id)| g.connected_gamepad(id));
        pad.map_or(sb4_settings::PadKind::default(), |pad| sb4_settings::PadKind::detect(pad.vendor_id(), pad.name()))
    }

    /// The gamepad in use as the game's device tracking takes one: with a button held while
    /// any of its buttons is, or a stick is pushed well clear of rest. None with none connected.
    pub fn connected(&self) -> Vec<sb4_input::Connected> {
        let Some(pad) = self.gilrs.as_ref().zip(self.active).and_then(|(g, id)| g.connected_gamepad(id)) else {
            return Vec::new();
        };
        let pushed = |x: Axis, y: Axis| pad.value(x).hypot(pad.value(y)) > 0.5;
        let in_use = sb4_settings::PadButton::ALL.iter().filter_map(|&b| unmap_button(b)).any(|b| pad.is_pressed(b))
            || pushed(Axis::LeftStickX, Axis::LeftStickY)
            || pushed(Axis::RightStickX, Axis::RightStickY);
        let mut state = sb4_input::Pad::default();
        state.set_button(sb4_settings::PadButton::South, in_use);
        vec![sb4_input::Connected { pad: state, kind: self.kind(), name: pad.name().to_string(), motion: None }]
    }

    /// Position of the left (`true`) or right stick, each axis in -1.0..1.0, up positive.
    pub fn stick(&self, left: bool) -> (f32, f32) {
        let Some(pad) = self
            .gilrs
            .as_ref()
            .zip(self.active)
            .and_then(|(g, id)| g.connected_gamepad(id))
        else {
            return (0.0, 0.0);
        };
        if left {
            (pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY))
        } else {
            (pad.value(Axis::RightStickX), pad.value(Axis::RightStickY))
        }
    }

    /// True while the input of `bind` is held past `threshold`.
    pub fn is_held(&self, bind: GamepadBind, threshold: f32) -> bool {
        let Some(pad) = self
            .gilrs
            .as_ref()
            .zip(self.active)
            .and_then(|(g, id)| g.connected_gamepad(id))
        else {
            return false;
        };
        match bind {
            GamepadBind::Button(button) => {
                let Some(button) = unmap_button(button) else { return false };
                pad.is_pressed(button)
                    || pad
                        .button_data(button)
                        .is_some_and(|d| d.value() >= threshold.max(0.05))
            }
            GamepadBind::Axis(axis, direction) => {
                pad.value(unmap_axis(axis)) * direction.sign() >= threshold.max(0.05)
            }
        }
    }
}

/// The launcher's gamepads on macOS: gilrs's.
#[cfg(target_os = "macos")]
pub type Pads = GilrsPads;

/// The launcher's gamepads on Windows. Where SDL's library is beside the launcher or beside the
/// game (a build puts it beside the game), XInput's and SDL's, read as the game reads them
/// (`crate::pads`): gilrs reads what Windows.Gaming.Input lists, and that left a DualSense on USB
/// out altogether, while SDL read it at once (19 Dec). Elsewhere gilrs's, as before, which also
/// takes over where SDL's library loads but SDL will not start.
#[cfg(windows)]
pub enum Pads {
    Sdl(crate::pads::Pads),
    /// gilrs's, and, while it reads them for want of SDL's library, when and where that is
    /// looked for again (a game built while the launcher is open brings it).
    Gilrs(GilrsPads, Option<LookAgain>),
}

/// When SDL's library is looked for again, and the game's folder it is looked for in.
#[cfg(windows)]
pub struct LookAgain {
    at: f64,
    folder: Option<std::path::PathBuf>,
}

/// How long gilrs reads the gamepads before SDL's library is looked for again, in seconds.
#[cfg(windows)]
const LOOK_AGAIN_AFTER: f64 = 5.0;

/// The same call on either kind of [`Pads`].
#[cfg(windows)]
macro_rules! either {
    ($pads:expr, $each:ident => $call:expr) => {
        match $pads {
            Pads::Sdl($each) => $call,
            Pads::Gilrs($each, _) => $call,
        }
    };
}

#[cfg(windows)]
impl Default for Pads {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
impl Pads {
    /// With SDL's library where it is beside the launcher's own program only.
    pub fn new() -> Pads {
        Pads::with(crate::pads::Pads::open(None), None)
    }

    /// With SDL's library beside the launcher or beside `game_exe`, the game's program.
    pub fn for_game(game_exe: &std::path::Path) -> Pads {
        let folder = game_exe.parent().filter(|folder| !folder.as_os_str().is_empty());
        let folder = folder.map(|folder| std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf()));
        Pads::with(crate::pads::Pads::open(folder.as_deref()), folder)
    }

    /// SDL's gamepads if its library was found (in `folder` too, if given), else gilrs's until it is.
    fn with(sdl: Result<crate::pads::Pads, String>, folder: Option<std::path::PathBuf>) -> Pads {
        match sdl {
            Ok(pads) => Pads::Sdl(pads),
            Err(why) => Pads::without_sdl(&why, Some(LookAgain { at: LOOK_AGAIN_AFTER, folder })),
        }
    }

    fn without_sdl(why: &str, again: Option<LookAgain>) -> Pads {
        eprintln!("[launcher] {why}: gamepads are read through gilrs, which may not see a PlayStation pad");
        Pads::Gilrs(GilrsPads::new(), again)
    }

    /// Reads the gamepads. Call once per frame, with the time in seconds.
    pub fn poll(&mut self, now: f64) {
        match self {
            // SDL that would not start is not tried again.
            Pads::Sdl(pads) => {
                if let Some(why) = pads.failed() {
                    *self = Pads::without_sdl(&why, None);
                }
            }
            Pads::Gilrs(_, Some(again)) if now >= again.at => match crate::pads::Pads::open(again.folder.as_deref()) {
                Ok(pads) => {
                    eprintln!("[launcher] SDL's library is there now: gamepads are read as the game reads them");
                    *self = Pads::Sdl(pads);
                }
                Err(_) => again.at = now + LOOK_AGAIN_AFTER,
            },
            Pads::Gilrs(..) => {}
        }
        either!(self, pads => pads.poll(now))
    }

    /// The menu moves made since the last call.
    pub fn take_nav(&mut self) -> Vec<Nav> {
        either!(self, pads => pads.take_nav())
    }

    /// The right stick's menu moves made since the last call.
    pub fn take_stick_nav(&mut self) -> Vec<Nav> {
        either!(self, pads => pads.take_stick_nav())
    }

    /// Takes the most recent button press or stick push, if there was one since the last call.
    pub fn take_pressed(&mut self) -> Option<GamepadBind> {
        either!(self, pads => pads.take_pressed())
    }

    /// Forgets any press that happened before a capture prompt opened.
    pub fn clear_pressed(&mut self) {
        either!(self, pads => pads.clear_pressed())
    }

    /// Name of the gamepad in use, if one is connected.
    pub fn name(&self) -> Option<String> {
        either!(self, pads => pads.name())
    }

    /// What kind of gamepad the one in use is (an Xbox pad's, with none connected).
    pub fn kind(&self) -> sb4_settings::PadKind {
        either!(self, pads => pads.kind())
    }

    /// The gamepad in use as the game's device tracking takes one (see `GilrsPads::connected`).
    pub fn connected(&self) -> Vec<sb4_input::Connected> {
        either!(self, pads => pads.connected())
    }

    /// Position of the left (`true`) or right stick, each axis in -1.0..1.0, up positive.
    pub fn stick(&self, left: bool) -> (f32, f32) {
        either!(self, pads => pads.stick(left))
    }

    /// True while the input of `bind` is held past `threshold`.
    pub fn is_held(&self, bind: GamepadBind, threshold: f32) -> bool {
        either!(self, pads => pads.is_held(bind, threshold))
    }
}

/// The settings screen's binding prompt takes its presses from here.
#[cfg(windows)]
impl sb4_look::settings::PadPresses for Pads {
    fn clear_pressed(&mut self) {
        Pads::clear_pressed(self);
    }

    fn take_pressed(&mut self) -> Option<GamepadBind> {
        Pads::take_pressed(self)
    }
}

/// The Controls page shows this gamepad.
#[cfg(windows)]
impl sb4_look::settings::Pad for Pads {
    fn name(&self) -> Option<String> {
        Pads::name(self)
    }

    fn kind(&self) -> sb4_settings::PadKind {
        Pads::kind(self)
    }

    fn stick(&self, left: bool) -> (f32, f32) {
        Pads::stick(self, left)
    }

    fn is_held(&self, bind: GamepadBind, threshold: f32) -> bool {
        Pads::is_held(self, bind, threshold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_settings::{GamepadBind, Key, MouseButton, PadButton};

    #[test]
    fn the_right_stick_moves_once_a_push_to_the_side_it_is_pushed_furthest() {
        let mut rested = false;
        assert_eq!(stick_nav(1.0, 0.0, &mut rested), None, "not yet seen at rest");
        assert_eq!(stick_nav(0.1, -0.1, &mut rested), None);
        assert!(rested);
        assert_eq!(stick_nav(0.5, 0.0, &mut rested), None, "not far enough");
        assert_eq!(stick_nav(0.7, 0.0, &mut rested), Some(Nav::Right));
        assert_eq!(stick_nav(1.0, 0.0, &mut rested), None, "held");
        for (x, y, nav) in [(-0.7, 0.2, Nav::Left), (0.3, 0.8, Nav::Up), (0.6, -0.65, Nav::Down)] {
            assert_eq!(stick_nav(0.0, 0.0, &mut rested), None);
            assert_eq!(stick_nav(x, y, &mut rested), Some(nav), "{x}, {y}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn altgr_is_one_key_and_not_ctrl_with_it() {
        let [ctrl, alt, a] = [Key::ControlLeft, Key::AltRight, Key::KeyA].map(InputBind::Key);
        assert_eq!(keys::without_made_up_ctrl(vec![a, ctrl, alt]), [a, alt]);
        assert_eq!(keys::without_made_up_ctrl(vec![a, ctrl]), [a, ctrl]);
    }

    #[cfg(windows)]
    #[test]
    fn keys_are_told_by_their_place_whatever_they_type() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC, MapVirtualKeyW};
        let mut codes = Vec::new();
        for &(us, bind) in keys::table() {
            let code = keys::code_of(us, bind);
            assert!(!codes.contains(&code), "{bind:?} shares its code with another key");
            codes.push(code);
            // The code leads back to the key's own place on the keyboard.
            if let InputBind::Key(key @ (Key::KeyZ | Key::KeyQ | Key::Semicolon | Key::Digit1)) = bind {
                // SAFETY: only looks the code up.
                let place = unsafe { MapVirtualKeyW(code as u32, MAPVK_VK_TO_VSC) };
                assert_eq!(sb4_input::scancode::key(place as u8, false), Some(key));
            }
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn keys_are_told_by_their_place_from_their_events() {
        use egui::{Event, Key as E, Modifiers};
        let key = |key, physical_key, pressed| Event::Key { key, physical_key, pressed, repeat: false, modifiers: Modifiers::NONE };
        let mut held = Vec::new();
        // On a French layout the key in A's place types Q.
        keys::track(&mut held, &[key(E::Q, Some(E::A), true), key(E::Space, None, true)]);
        assert_eq!(held, [E::A, E::Space]);
        keys::track(&mut held, &[key(E::Q, Some(E::A), false)]);
        assert_eq!(held, [E::Space]);
        keys::track(&mut held, &[Event::WindowFocused(false)]);
        assert!(held.is_empty());
        // A key held as the window lost the keyboard and let go of elsewhere is not held when it
        // comes back.
        keys::track(&mut held, &[key(E::W, Some(E::W), true)]);
        keys::track(&mut held, &[Event::WindowFocused(true)]);
        assert!(held.is_empty());
        // Cmd+H: no letting go of the H comes, so it is never held.
        let with_command = Event::Key { key: E::H, physical_key: Some(E::H), pressed: true, repeat: false, modifiers: Modifiers::MAC_CMD };
        keys::track(&mut held, &[with_command]);
        assert!(held.is_empty());
    }

#[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn every_button_and_axis_maps_both_ways() {
        for &button in PadButton::ALL {
            match unmap_button(button) {
                // Only SDL reads it.
                None => assert!(PadButton::ALL.iter().position(|&b| b == button) >= PadButton::ALL.iter().position(|&b| b == PadButton::LeftPaddle1)),
                Some(gilrs) => {
                    assert_ne!(gilrs, Button::Unknown, "gilrs panics when it is asked for this one");
                    assert_eq!(map_button(gilrs), Some(button));
                }
            }
        }
        for &axis in PadAxis::ALL {
            assert_eq!(map_axis(unmap_axis(axis)), Some(axis));
        }
        assert_eq!(map_button(Button::Unknown), None);
        assert_eq!(map_axis(Axis::Unknown), None);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_panic_of_gilrs_ends_the_taking_and_does_not_end_the_launcher() {
        // Every event, then none: all taken.
        let mut queue = vec![1, 2, 3].into_iter();
        let mut taken = Vec::new();
        assert!(drain(|| queue.next(), |e| taken.push(e)));
        assert_eq!(taken, [1, 2, 3]);
        // As gilrs does with a pad's event that comes before its `Connected` (issue 23): the
        // events before the panic are taken, and the panic goes no further.
        let mut given = 0;
        let mut taken = Vec::new();
        let next = || {
            given += 1;
            assert!(given < 3, "index out of bounds: the len is 0 but the index is 0");
            Some(given)
        };
        assert!(!drain(next, |e| taken.push(e)));
        assert_eq!(taken, [1, 2]);
        // An empty queue.
        assert!(drain(|| None::<u8>, |_| unreachable!()));
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn gilrs_that_failed_to_start_again_is_tried_later() {
        let mut pads = GilrsPads::new();
        let starts = pads.gilrs.is_some();
        pads.gilrs = None;
        pads.reopen_at = Some(10.0);
        pads.poll(9.0);
        assert!(pads.gilrs.is_none(), "not before its time");
        pads.poll(10.0);
        // Where gilrs starts here at all, it does now; where not, it is tried again later.
        assert_eq!(pads.gilrs.is_some(), starts);
        assert_eq!(pads.reopen_at, (!starts).then_some(10.0 + REOPEN_AFTER));
    }

    #[cfg(windows)]
    #[test]
    fn sdl_s_library_missing_is_looked_for_again_now_and_then() {
        // A folder with no SDL3.dll in it (nor is there one beside the tests' program).
        let folder = std::env::temp_dir().join(format!("sb4-no-sdl-{}", std::process::id()));
        let mut pads = Pads::Gilrs(GilrsPads::new(), Some(LookAgain { at: 10.0, folder: Some(folder.clone()) }));
        let again_at = |pads: &Pads| match pads {
            Pads::Gilrs(_, again) => again.as_ref().map(|again| again.at),
            Pads::Sdl(_) => panic!("no SDL library here"),
        };
        pads.poll(9.0);
        assert_eq!(again_at(&pads), Some(10.0), "not before its time");
        pads.poll(10.0);
        assert_eq!(again_at(&pads), Some(10.0 + LOOK_AGAIN_AFTER), "still missing: later again");
        // gilrs taken for SDL that would not start is kept.
        let mut kept = Pads::Gilrs(GilrsPads::new(), None);
        kept.poll(100.0);
        assert_eq!(again_at(&kept), None);
        // Made from scratch with no library to be found, it reads through gilrs and looks again.
        let made = Pads::for_game(&folder.join("sb4-game.exe"));
        assert_eq!(again_at(&made), Some(LOOK_AGAIN_AFTER));
    }

    #[test]
    fn pads_work_without_a_gamepad() {
        let mut pads = Pads::new();
        pads.poll(0.0);
        pads.poll(1.0);
        assert_eq!(pads.take_pressed(), None);
        if pads.name().is_none() {
            assert!(pads.take_nav().is_empty(), "no pad, no menu moves");
        }
        // With no pad connected every query has a quiet answer.
        if pads.name().is_none() {
            assert_eq!(pads.stick(true), (0.0, 0.0));
            assert!(!pads.is_held(GamepadBind::Button(PadButton::South), 0.5));
        }
    }

    #[test]
    fn helpers_classify_binds() {
        let w = InputBind::Key(Key::KeyW);
        let click = InputBind::Mouse(MouseButton::Left);
        assert!(is_held(&[w, click], w));
        assert!(!is_held(&[click], w));
        assert!(is_mouse(click) && !is_mouse(w));
    }
}
