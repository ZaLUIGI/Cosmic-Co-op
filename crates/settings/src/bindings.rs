//! Input bindings: for every Wii Remote + Nunchuk action, a binding and an alternate on the
//! keyboard and mouse, and a binding and an alternate on the gamepad.
//!
//! In TOML each binding is a string, and an empty string means "not bound":
//!
//! ```toml
//! [input.keyboard]
//! stick_up = "KeyW"        # a key, spelled like winit's `KeyCode`
//! stick_up_alt = "ArrowUp" # the action's alternate: either works
//! b = "Mouse:Left"         # a mouse button
//! shake_alt = ""           # not bound
//!
//! [input.gamepad]
//! a = "Button:South"       # a gamepad button
//! a_alt = "Button:RightTrigger"
//! stick_up = "Axis:LeftStickY+"   # an axis pushed in one direction
//! ```

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

/// A binding string that could not be understood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseBindError(pub String);

impl fmt::Display for ParseBindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown binding `{}`", self.0)
    }
}

impl std::error::Error for ParseBindError {}

/// Declares a plain enum with a stable name (used in the settings file) and a short label (shown
/// to the player) for every variant.
macro_rules! named_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident { $( $variant:ident => $label:expr ),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name { $( $variant ),+ }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [$name] = &[ $( $name::$variant ),+ ];

            /// The spelling used in the settings file.
            pub fn name(self) -> &'static str {
                match self { $( $name::$variant => stringify!($variant) ),+ }
            }

            /// A short label for menus.
            pub fn label(self) -> &'static str {
                match self { $( $name::$variant => $label ),+ }
            }

            /// The inverse of [`Self::name`].
            pub fn from_name(name: &str) -> Option<Self> {
                match name { $( stringify!($variant) => Some($name::$variant), )+ _ => None }
            }
        }
    };
}

named_enum! {
    /// A keyboard key by physical position. The names match the variants of winit's `KeyCode`.
    pub enum Key {
        KeyA => "A", KeyB => "B", KeyC => "C", KeyD => "D", KeyE => "E", KeyF => "F", KeyG => "G",
        KeyH => "H", KeyI => "I", KeyJ => "J", KeyK => "K", KeyL => "L", KeyM => "M", KeyN => "N",
        KeyO => "O", KeyP => "P", KeyQ => "Q", KeyR => "R", KeyS => "S", KeyT => "T", KeyU => "U",
        KeyV => "V", KeyW => "W", KeyX => "X", KeyY => "Y", KeyZ => "Z",
        Digit0 => "0", Digit1 => "1", Digit2 => "2", Digit3 => "3", Digit4 => "4",
        Digit5 => "5", Digit6 => "6", Digit7 => "7", Digit8 => "8", Digit9 => "9",
        F1 => "F1", F2 => "F2", F3 => "F3", F4 => "F4", F5 => "F5", F6 => "F6",
        F7 => "F7", F8 => "F8", F9 => "F9", F10 => "F10", F11 => "F11", F12 => "F12",
        ArrowUp => "Up", ArrowDown => "Down", ArrowLeft => "Left", ArrowRight => "Right",
        Space => "Space", Enter => "Enter", Escape => "Esc", Tab => "Tab",
        Backspace => "Backspace", CapsLock => "Caps Lock",
        ShiftLeft => "L Shift", ShiftRight => "R Shift",
        ControlLeft => "L Ctrl", ControlRight => "R Ctrl",
        AltLeft => "L Alt", AltRight => "R Alt",
        Insert => "Insert", Delete => "Delete", Home => "Home", End => "End",
        PageUp => "Page Up", PageDown => "Page Down",
        Minus => "-", Equal => "=", BracketLeft => "[", BracketRight => "]", Backslash => "\\",
        Semicolon => ";", Quote => "'", Comma => ",", Period => ".", Slash => "/",
        Backquote => "`",
        Numpad0 => "Num 0", Numpad1 => "Num 1", Numpad2 => "Num 2", Numpad3 => "Num 3",
        Numpad4 => "Num 4", Numpad5 => "Num 5", Numpad6 => "Num 6", Numpad7 => "Num 7",
        Numpad8 => "Num 8", Numpad9 => "Num 9",
        NumpadAdd => "Num +", NumpadSubtract => "Num -", NumpadMultiply => "Num *",
        NumpadDivide => "Num /", NumpadDecimal => "Num .", NumpadEnter => "Num Enter",
    }
}

named_enum! {
    /// A mouse button.
    pub enum MouseButton {
        Left => "Left Click",
        Right => "Right Click",
        Middle => "Middle Click",
        Extra1 => "Mouse 4",
        Extra2 => "Mouse 5",
    }
}

named_enum! {
    /// A gamepad button, named by position like gilrs does (South is A on an Xbox pad and Cross
    /// on a PlayStation pad).
    pub enum PadButton {
        South => "A / Cross",
        East => "B / Circle",
        North => "Y / Triangle",
        West => "X / Square",
        LeftTrigger => "LB / L1",
        LeftTrigger2 => "LT / L2",
        RightTrigger => "RB / R1",
        RightTrigger2 => "RT / R2",
        Select => "Back / Share",
        Start => "Start / Options",
        Mode => "Guide",
        LeftThumb => "L Stick Click",
        RightThumb => "R Stick Click",
        DPadUp => "D-Pad Up",
        DPadDown => "D-Pad Down",
        DPadLeft => "D-Pad Left",
        DPadRight => "D-Pad Right",
        // The buttons on the back of a Steam Controller (L4 and R4 the upper pair, L5 and R5 the
        // lower), an Xbox Elite's paddles or a DualSense Edge's back buttons, as SDL names them
        // (`SDL_GAMEPAD_BUTTON_LEFT_PADDLE1` and so on). Only pads SDL reads have them.
        LeftPaddle1 => "L4",
        RightPaddle1 => "R4",
        LeftPaddle2 => "L5",
        RightPaddle2 => "R5",
        // A trackpad pressed in: a Steam Controller's left and right ones, or a PlayStation
        // pad's touchpad (its only one, the left here).
        LeftPad => "L Pad Click",
        RightPad => "R Pad Click",
    }
}

named_enum! {
    /// A gamepad axis. Positive X is right and positive Y is up; triggers rest at 0 and go to 1.
    pub enum PadAxis {
        LeftStickX => "L Stick X",
        LeftStickY => "L Stick Y",
        RightStickX => "R Stick X",
        RightStickY => "R Stick Y",
        LeftZ => "LT / L2",
        RightZ => "RT / R2",
    }
}

/// The family a gamepad belongs to, which decides what its buttons are called and drawn as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PadKind {
    /// Xbox pads, and every pad that is not known to be something else: Windows presents
    /// them with the Xbox layout.
    #[default]
    Xbox,
    /// DualShock and DualSense.
    PlayStation,
    /// Nintendo Switch pads: the Pro Controller and Joy-Con. Their letters sit the other way
    /// round: A is on the right and B at the bottom, X at the top and Y on the left.
    Switch,
    /// Valve's: the Steam Controller and the Steam Deck. Lettered as an Xbox pad on its face,
    /// but L1, R1, L2, R2, L3 and R3 around it, and L4, R4, L5 and R5 on the back.
    Steam,
}

impl PadKind {
    /// Sony's USB vendor id.
    const SONY: u16 = 0x054C;
    /// Nintendo's.
    const NINTENDO: u16 = 0x057E;

    /// The kind of a gamepad, from its USB vendor id (when the system gives one) and its name.
    pub fn detect(vendor: Option<u16>, name: &str) -> PadKind {
        match vendor {
            Some(Self::SONY) => return PadKind::PlayStation,
            Some(Self::NINTENDO) => return PadKind::Switch,
            _ => {}
        }
        let name = name.to_ascii_lowercase();
        // Sony's pads call themselves "Wireless Controller" and nothing more.
        let sony = ["dualsense", "dualshock", "playstation", "ps3", "ps4", "ps5", "sony"];
        // Nintendo's Pro Controller calls itself "Pro Controller" and nothing more; other
        // makers' pads with those words in a longer name are not taken for one.
        let nintendo = ["nintendo", "switch", "joy-con", "joycon"];
        if sony.iter().any(|word| name.contains(word)) || name.trim() == "wireless controller" {
            PadKind::PlayStation
        } else if nintendo.iter().any(|word| name.contains(word)) || name.trim() == "pro controller" {
            PadKind::Switch
        } else {
            PadKind::Xbox
        }
    }

    /// Whether `vendor` is Nintendo's USB vendor id: a gamepad Nintendo made itself.
    pub fn nintendos_own(vendor: Option<u16>) -> bool {
        vendor == Some(Self::NINTENDO)
    }

    pub fn label(self) -> &'static str {
        match self {
            PadKind::Xbox => "Xbox",
            PadKind::PlayStation => "PlayStation",
            PadKind::Switch => "Nintendo Switch",
            PadKind::Steam => "Steam Controller",
        }
    }
}

/// A hand, for a VR headset's controllers: the left one stands for the Nunchuk, the right one
/// for the Wii Remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hand {
    Left,
    Right,
}

/// A way a stick is pushed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Way {
    Up,
    Down,
    Left,
    Right,
}

/// An input of a VR headset's hand controllers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VrInput {
    /// The lower of a hand's two buttons (A, X), or the trackpad's click on controllers
    /// that have a trackpad in their place, or the one button of a simple controller.
    Primary(Hand),
    /// The upper of a hand's two buttons (B, Y).
    Secondary(Hand),
    Trigger(Hand),
    Grip(Hand),
    /// The whole stick (the trackpad of a Vive wand).
    Stick(Hand),
    /// The stick pushed one way.
    Push(Hand, Way),
    /// The stick pressed in.
    StickClick(Hand),
    Menu(Hand),
    /// The controller itself: held, pointed or swung.
    Itself(Hand),
}

/// The kind of a VR headset's hand controllers, which decides what their inputs are called and
/// drawn as. Their inputs are not bindings: each does one thing (`sb4_xr`'s `controls`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VrPad {
    /// Touch controllers (Meta Quest and Rift), and every kind not known to be another: on
    /// each hand a stick, a trigger, a grip and two buttons, X and Y on the left, A and B on
    /// the right.
    #[default]
    Touch,
    /// Valve Index: as Touch, with an A and a B on both hands.
    Index,
    /// HTC Vive wands: a trackpad, a trigger, a grip and a menu button each.
    Wand,
    /// Windows Mixed Reality: a stick and a trackpad each, with a menu button.
    Wmr,
    /// A controller the headset only tells a select and a menu button of.
    Simple,
}

impl VrPad {
    pub const ALL: [VrPad; 5] = [VrPad::Touch, VrPad::Index, VrPad::Wand, VrPad::Wmr, VrPad::Simple];

    pub fn label(self) -> &'static str {
        match self {
            VrPad::Touch => "Touch controllers",
            VrPad::Index => "Index controllers",
            VrPad::Wand => "Vive wands",
            VrPad::Wmr => "Mixed Reality controllers",
            VrPad::Simple => "VR controllers",
        }
    }

    /// The kind of the controllers in use, from the OpenXR interaction profile the headset's
    /// runtime says is current (`/interaction_profiles/valve/index_controller` and so on).
    pub fn detect(profile: &str) -> VrPad {
        let profile = profile.to_ascii_lowercase();
        let has = |word: &str| profile.contains(word);
        if has("valve/index") {
            VrPad::Index
        } else if has("htc/vive_controller") {
            VrPad::Wand
        } else if has("microsoft/motion_controller") {
            VrPad::Wmr
        } else if has("khr/simple_controller") {
            VrPad::Simple
        } else {
            VrPad::Touch
        }
    }

    /// The input of these controllers that does `action`, or `None` where they have none for
    /// it. The left hand is the Nunchuk (stick, Z on the trigger, C on the grip, minus and
    /// plus on its buttons; its stick's click is the PC port's fast-forward, so 2 has none);
    /// the right hand the Wii Remote (B on the trigger, A, the D-pad on the stick, 1 on the
    /// stick's click, the spin on its upper button or, where it has none, on a swing of the
    /// hand).
    pub fn shown(self, action: Action) -> Option<VrInput> {
        use Hand::{Left, Right};
        use VrPad::{Index, Simple, Touch, Wand};
        let way = |action| match action {
            Action::StickUp | Action::DpadUp => Way::Up,
            Action::StickDown | Action::DpadDown => Way::Down,
            Action::StickLeft | Action::DpadLeft => Way::Left,
            _ => Way::Right,
        };
        Some(match (action, self) {
            (Action::A, _) => VrInput::Primary(Right),
            (Action::Z, _) => VrInput::Trigger(Left),
            (Action::Shake, Touch | Index) => VrInput::Secondary(Right),
            (Action::Shake, _) => VrInput::Itself(Right),
            (Action::Plus, Touch | Index) => VrInput::Secondary(Left),
            (Action::Plus, _) => VrInput::Menu(Right),
            // A simple controller has nothing more.
            (_, Simple) => return None,
            (Action::B, _) => VrInput::Trigger(Right),
            (Action::C, _) => VrInput::Grip(Left),
            (Action::StickUp | Action::StickDown | Action::StickLeft | Action::StickRight, _) => VrInput::Push(Left, way(action)),
            (Action::DpadUp | Action::DpadDown | Action::DpadLeft | Action::DpadRight, _) => VrInput::Push(Right, way(action)),
            // The left stick's click is fast-forward; the game does not use 2.
            (Action::Two | Action::PowerUpBar | Action::PlayerList | Action::Chat | Action::CenterPointer, _) => return None,
            // A wand's right trackpad click is A, and its left hand has no button for minus.
            (Action::One | Action::Minus, Wand) => return None,
            (Action::One, _) => VrInput::StickClick(Right),
            (Action::Minus, _) => VrInput::Primary(Left),
        })
    }

    /// What chooses (`accept`) and what goes back in the PC port's own menus.
    pub fn menu(self, accept: bool) -> VrInput {
        match (accept, self) {
            (true, _) => VrInput::Primary(Hand::Right),
            (false, VrPad::Touch | VrPad::Index) => VrInput::Secondary(Hand::Right),
            (false, _) => VrInput::Menu(Hand::Right),
        }
    }
}

impl PadButton {
    /// What the button is called on a pad of `kind`.
    pub fn label_for(self, kind: PadKind) -> &'static str {
        use PadButton as B;
        match (kind, self) {
            (PadKind::Xbox, B::South) => "A",
            (PadKind::Xbox, B::East) => "B",
            (PadKind::Xbox, B::North) => "Y",
            (PadKind::Xbox, B::West) => "X",
            (PadKind::Xbox, B::LeftTrigger) => "LB",
            (PadKind::Xbox, B::LeftTrigger2) => "LT",
            (PadKind::Xbox, B::RightTrigger) => "RB",
            (PadKind::Xbox, B::RightTrigger2) => "RT",
            (PadKind::Xbox, B::Select) => "View",
            (PadKind::Xbox, B::Start) => "Menu",
            (PadKind::Xbox, B::Mode) => "Guide",
            (PadKind::Xbox, B::LeftThumb) => "L Stick Click",
            (PadKind::Xbox, B::RightThumb) => "R Stick Click",
            (PadKind::PlayStation, B::South) => "Cross",
            (PadKind::PlayStation, B::East) => "Circle",
            (PadKind::PlayStation, B::North) => "Triangle",
            (PadKind::PlayStation, B::West) => "Square",
            (PadKind::PlayStation, B::LeftTrigger) => "L1",
            (PadKind::PlayStation, B::LeftTrigger2) => "L2",
            (PadKind::PlayStation, B::RightTrigger) => "R1",
            (PadKind::PlayStation, B::RightTrigger2) => "R2",
            (PadKind::PlayStation, B::Select) => "Create",
            (PadKind::PlayStation, B::Start) => "Options",
            (PadKind::PlayStation, B::Mode) => "PS",
            (PadKind::PlayStation, B::LeftThumb) => "L3",
            (PadKind::PlayStation, B::RightThumb) => "R3",
            // By where they sit: the bottom button, South, is the Switch's B.
            (PadKind::Switch, B::South) => "B",
            (PadKind::Switch, B::East) => "A",
            (PadKind::Switch, B::North) => "X",
            (PadKind::Switch, B::West) => "Y",
            (PadKind::Switch, B::LeftTrigger) => "L",
            (PadKind::Switch, B::LeftTrigger2) => "ZL",
            (PadKind::Switch, B::RightTrigger) => "R",
            (PadKind::Switch, B::RightTrigger2) => "ZR",
            (PadKind::Switch, B::Select) => "Minus",
            (PadKind::Switch, B::Start) => "Plus",
            (PadKind::Switch, B::Mode) => "Home",
            (PadKind::Switch, B::LeftThumb) => "L Stick Click",
            (PadKind::Switch, B::RightThumb) => "R Stick Click",
            (PadKind::Steam, B::South) => "A",
            (PadKind::Steam, B::East) => "B",
            (PadKind::Steam, B::North) => "Y",
            (PadKind::Steam, B::West) => "X",
            (PadKind::Steam, B::LeftTrigger) => "L1",
            (PadKind::Steam, B::LeftTrigger2) => "L2",
            (PadKind::Steam, B::RightTrigger) => "R1",
            (PadKind::Steam, B::RightTrigger2) => "R2",
            (PadKind::Steam, B::Select) => "View",
            (PadKind::Steam, B::Start) => "Menu",
            (PadKind::Steam, B::Mode) => "Steam",
            (PadKind::Steam, B::LeftThumb) => "L3",
            (PadKind::Steam, B::RightThumb) => "R3",
            (PadKind::PlayStation, B::LeftPad) => "Touchpad",
            (_, B::DPadUp | B::DPadDown | B::DPadLeft | B::DPadRight) => self.label(),
            (_, B::LeftPaddle1 | B::RightPaddle1 | B::LeftPaddle2 | B::RightPaddle2 | B::LeftPad | B::RightPad) => self.label(),
        }
    }
}

/// Which half of an axis a binding listens to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AxisDirection {
    Positive,
    Negative,
}

impl AxisDirection {
    pub fn sign(self) -> f32 {
        match self {
            Self::Positive => 1.0,
            Self::Negative => -1.0,
        }
    }

    fn symbol(self) -> char {
        match self {
            Self::Positive => '+',
            Self::Negative => '-',
        }
    }
}

/// A keyboard key or a mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputBind {
    Key(Key),
    Mouse(MouseButton),
}

impl InputBind {
    /// A short label for menus.
    pub fn label(&self) -> String {
        match self {
            Self::Key(k) => k.label().to_string(),
            Self::Mouse(b) => b.label().to_string(),
        }
    }
}

impl fmt::Display for InputBind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(k) => f.write_str(k.name()),
            Self::Mouse(b) => write!(f, "Mouse:{}", b.name()),
        }
    }
}

impl FromStr for InputBind {
    type Err = ParseBindError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let bad = || ParseBindError(s.to_string());
        if let Some(rest) = s.strip_prefix("Mouse:") {
            return MouseButton::from_name(rest.trim())
                .map(Self::Mouse)
                .ok_or_else(bad);
        }
        let key = s.strip_prefix("Key:").map(str::trim).unwrap_or(s);
        Key::from_name(key).map(Self::Key).ok_or_else(bad)
    }
}

/// A gamepad button, or an axis pushed in one direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GamepadBind {
    Button(PadButton),
    Axis(PadAxis, AxisDirection),
}

impl GamepadBind {
    /// A short label for menus.
    pub fn label(&self) -> String {
        match self {
            Self::Button(b) => b.label().to_string(),
            Self::Axis(axis @ (PadAxis::LeftZ | PadAxis::RightZ), _) => axis.label().to_string(),
            Self::Axis(axis, dir) => {
                let (stick, horizontal) = match axis {
                    PadAxis::LeftStickX => ("L Stick", true),
                    PadAxis::LeftStickY => ("L Stick", false),
                    PadAxis::RightStickX => ("R Stick", true),
                    _ => ("R Stick", false),
                };
                let way = match (horizontal, dir) {
                    (true, AxisDirection::Positive) => "Right",
                    (true, AxisDirection::Negative) => "Left",
                    (false, AxisDirection::Positive) => "Up",
                    (false, AxisDirection::Negative) => "Down",
                };
                format!("{stick} {way}")
            }
        }
    }
}

impl GamepadBind {
    /// A short label for menus, with the names a pad of `kind` has.
    pub fn label_for(&self, kind: PadKind) -> String {
        match self {
            Self::Button(b) => b.label_for(kind).to_string(),
            Self::Axis(PadAxis::LeftZ, _) => PadButton::LeftTrigger2.label_for(kind).to_string(),
            Self::Axis(PadAxis::RightZ, _) => PadButton::RightTrigger2.label_for(kind).to_string(),
            Self::Axis(..) => self.label(),
        }
    }
}

impl fmt::Display for GamepadBind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Button(b) => write!(f, "Button:{}", b.name()),
            Self::Axis(axis, dir) => write!(f, "Axis:{}{}", axis.name(), dir.symbol()),
        }
    }
}

impl FromStr for GamepadBind {
    type Err = ParseBindError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let bad = || ParseBindError(s.to_string());
        if let Some(rest) = s.strip_prefix("Button:") {
            return PadButton::from_name(rest.trim())
                .map(Self::Button)
                .ok_or_else(bad);
        }
        if let Some(rest) = s.strip_prefix("Axis:") {
            let rest = rest.trim();
            let (name, dir) = if let Some(name) = rest.strip_suffix('+') {
                (name, AxisDirection::Positive)
            } else if let Some(name) = rest.strip_suffix('-') {
                (name, AxisDirection::Negative)
            } else {
                return Err(bad());
            };
            return PadAxis::from_name(name.trim())
                .map(|axis| Self::Axis(axis, dir))
                .ok_or_else(bad);
        }
        Err(bad())
    }
}

/// A Wii Remote + Nunchuk input the game reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    StickUp,
    StickDown,
    StickLeft,
    StickRight,
    A,
    B,
    Z,
    C,
    One,
    Two,
    Plus,
    Minus,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    Shake,
    /// Opens and closes the power-up bar. Not a Wii Remote button: the game never sees it.
    PowerUpBar,
    /// Held to show the players of an online session. Not a Wii Remote button.
    PlayerList,
    /// Opens the chat box of an online session. Not a Wii Remote button.
    Chat,
    CenterPointer,
}

impl Action {
    pub const COUNT: usize = 21;

    /// Every action, in the order the settings file lists them.
    pub const ALL: [Action; Action::COUNT] = [
        Action::StickUp,
        Action::StickDown,
        Action::StickLeft,
        Action::StickRight,
        Action::A,
        Action::B,
        Action::Z,
        Action::C,
        Action::One,
        Action::Two,
        Action::Plus,
        Action::Minus,
        Action::DpadUp,
        Action::DpadDown,
        Action::DpadLeft,
        Action::DpadRight,
        Action::Shake,
        Action::PowerUpBar,
        Action::PlayerList,
        Action::Chat,
        Action::CenterPointer,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    /// The key used in the settings file.
    pub fn name(self) -> &'static str {
        match self {
            Action::StickUp => "stick_up",
            Action::StickDown => "stick_down",
            Action::StickLeft => "stick_left",
            Action::StickRight => "stick_right",
            Action::A => "a",
            Action::B => "b",
            Action::Z => "z",
            Action::C => "c",
            Action::One => "one",
            Action::Two => "two",
            Action::Plus => "plus",
            Action::Minus => "minus",
            Action::DpadUp => "dpad_up",
            Action::DpadDown => "dpad_down",
            Action::DpadLeft => "dpad_left",
            Action::DpadRight => "dpad_right",
            Action::Shake => "shake",
            Action::PowerUpBar => "powerup_bar",
            Action::PlayerList => "player_list",
            Action::Chat => "chat",
            Action::CenterPointer => "center_pointer",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Action::ALL.into_iter().find(|a| a.name() == name)
    }

    /// What the action does in the game, for menus.
    pub fn does(self) -> &'static str {
        match self {
            Action::StickUp => "Move Up",
            Action::StickDown => "Move Down",
            Action::StickLeft => "Move Left",
            Action::StickRight => "Move Right",
            Action::A => "Jump",
            Action::B => "Shoot, Tongue",
            Action::Z => "Crouch",
            Action::C => "Center Camera",
            Action::One => "1 Button",
            Action::Two => "2 Button",
            Action::Plus => "Pause",
            Action::Minus => "Pause (Minus)",
            Action::DpadUp => "Look Around",
            Action::DpadDown => "Camera Back",
            Action::DpadLeft => "Camera Left",
            Action::DpadRight => "Camera Right",
            Action::Shake => "Spin",
            Action::PowerUpBar => "Power-up Bar",
            Action::PlayerList => "Player List",
            Action::Chat => "Chat",
            Action::CenterPointer => "Center Pointer",
        }
    }

    /// The Wii Remote or Nunchuk input the action is, for menus.
    pub fn label(self) -> &'static str {
        match self {
            Action::StickUp => "Stick Up",
            Action::StickDown => "Stick Down",
            Action::StickLeft => "Stick Left",
            Action::StickRight => "Stick Right",
            Action::A => "A Button",
            Action::B => "B Button",
            Action::Z => "Z Button",
            Action::C => "C Button",
            Action::One => "1 Button",
            Action::Two => "2 Button",
            Action::Plus => "+ Button",
            Action::Minus => "- Button",
            Action::DpadUp => "D-Pad Up",
            Action::DpadDown => "D-Pad Down",
            Action::DpadLeft => "D-Pad Left",
            Action::DpadRight => "D-Pad Right",
            Action::Shake => "Shake",
            Action::PowerUpBar => "Power-up Bar",
            Action::PlayerList => "Player List",
            Action::Chat => "Chat",
            Action::CenterPointer => "Center Pointer",
        }
    }
}

/// Which of an action's two bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    Main,
    /// The alternate: a second input that does the same.
    Alt,
}

impl Slot {
    pub const ALL: [Slot; 2] = [Slot::Main, Slot::Alt];

    fn index(self) -> usize {
        self as usize
    }
}

/// Up to two bindings of type `T` for every [`Action`]: the main one and an alternate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bindings<T> {
    /// By [`Slot`], then by [`Action`].
    slots: [[Option<T>; Action::COUNT]; 2],
}

impl<T: Copy> Bindings<T> {
    /// No action bound.
    pub fn unbound() -> Self {
        Self {
            slots: [[None; Action::COUNT]; 2],
        }
    }

    /// The action's main binding.
    pub fn get(&self, action: Action) -> Option<T> {
        self.slot(action, Slot::Main)
    }

    /// The action's alternate binding.
    pub fn alt(&self, action: Action) -> Option<T> {
        self.slot(action, Slot::Alt)
    }

    pub fn slot(&self, action: Action, slot: Slot) -> Option<T> {
        self.slots[slot.index()][action.index()]
    }

    /// The action's bindings, the main one first.
    pub fn both(&self, action: Action) -> [Option<T>; 2] {
        [self.get(action), self.alt(action)]
    }

    /// The binding to show for the action: the main one, or the alternate when only that is
    /// set.
    pub fn shown(&self, action: Action) -> Option<T> {
        self.get(action).or(self.alt(action))
    }

    /// Sets the action's main binding.
    pub fn set(&mut self, action: Action, bind: Option<T>) {
        self.set_slot(action, Slot::Main, bind);
    }

    pub fn set_slot(&mut self, action: Action, slot: Slot, bind: Option<T>) {
        self.slots[slot.index()][action.index()] = bind;
    }

    /// Every action with its main binding, in [`Action::ALL`] order.
    pub fn iter(&self) -> impl Iterator<Item = (Action, Option<T>)> + '_ {
        Action::ALL.into_iter().map(|a| (a, self.get(a)))
    }

    /// Every binding there is room for: each action's main one, then each action's alternate.
    pub fn iter_all(&self) -> impl Iterator<Item = (Action, Slot, Option<T>)> + '_ {
        Slot::ALL
            .into_iter()
            .flat_map(move |slot| Action::ALL.into_iter().map(move |a| (a, slot, self.slot(a, slot))))
    }
}

impl<T: Copy + PartialEq> Bindings<T> {
    /// Binds `action`'s main binding to `bind` (see [`Self::assign_slot`]).
    pub fn assign(&mut self, action: Action, bind: T) -> Vec<Action> {
        self.assign_slot(action, Slot::Main, bind)
    }

    /// Binds `action` to `bind` and takes that input away from wherever else it was bound, so
    /// one input never drives two actions. Returns the other actions that lost a binding.
    pub fn assign_slot(&mut self, action: Action, slot: Slot, bind: T) -> Vec<Action> {
        let mut cleared = Vec::new();
        for (other, other_slot, _) in self.clone().iter_all().filter(|(_, _, b)| *b == Some(bind)) {
            if (other, other_slot) != (action, slot) {
                self.set_slot(other, other_slot, None);
                if other != action {
                    cleared.push(other);
                }
            }
        }
        self.set_slot(action, slot, Some(bind));
        cleared
    }

    /// Where `bind` is bound, if anywhere.
    pub fn user_of(&self, bind: T) -> Option<(Action, Slot)> {
        self.iter_all().find(|(_, _, b)| *b == Some(bind)).map(|(a, s, _)| (a, s))
    }

    /// True when every action's main binding is `other`'s.
    pub fn same_mains(&self, other: &Bindings<T>) -> bool {
        self.slots[0] == other.slots[0]
    }

    /// Leaves each input with one action. Of two bindings to the same input, the one `stated`
    /// names (one the settings file spelled out, against one filled in from the defaults) is
    /// kept, then the earlier in [`Self::iter_all`] order.
    fn keep_inputs_apart(&mut self, stated: impl Fn(Action, Slot) -> bool) {
        let all: Vec<(Action, Slot, T)> = self.iter_all().filter_map(|(a, s, b)| Some((a, s, b?))).collect();
        for (i, &(action, slot, bind)) in all.iter().enumerate() {
            let loses = all.iter().enumerate().any(|(j, &(a, s, b))| {
                b == bind && j != i && !may_share((action, slot), (a, s)) && (stated(a, s), std::cmp::Reverse(j)) > (stated(action, slot), std::cmp::Reverse(i))
            });
            if loses {
                self.set_slot(action, slot, None);
            }
        }
    }
}

/// Two bindings that may be on one input: in a session the chat takes Enter, out of one it is
/// A's second key.
fn may_share(x: (Action, Slot), y: (Action, Slot)) -> bool {
    let pair = [(Action::Chat, Slot::Main), (Action::A, Slot::Alt)];
    x != y && pair.contains(&x) && pair.contains(&y)
}

/// Binding types that know their own default layout.
pub trait DefaultLayout: Sized {
    fn default_layout() -> Bindings<Self>;
}

impl DefaultLayout for InputBind {
    fn default_layout() -> Bindings<Self> {
        default_keyboard()
    }
}

impl DefaultLayout for GamepadBind {
    fn default_layout() -> Bindings<Self> {
        default_gamepad()
    }
}

impl<T: DefaultLayout> Default for Bindings<T> {
    fn default() -> Self {
        T::default_layout()
    }
}

fn layout<T: Copy>(binds: &[(Action, T)], alts: &[(Action, T)]) -> Bindings<T> {
    let mut b = Bindings::unbound();
    for &(action, bind) in binds {
        b.set_slot(action, Slot::Main, Some(bind));
    }
    for &(action, bind) in alts {
        b.set_slot(action, Slot::Alt, Some(bind));
    }
    b
}

/// The left hand on WASD and the keys around it, the right hand on the mouse, which points.
///
/// Space jumps, the left button shoots star bits (B), the right button or E spins, Left Shift
/// crouches. The camera is under the left hand: Z and X turn it, C puts it behind Mario, R
/// looks around and F goes back. Esc pauses and Backspace is minus. The arrow keys move as
/// well and Enter is A, so the game's menus can be worked from the keyboard alone; in an online
/// session Enter opens the chat instead.
pub fn default_keyboard() -> Bindings<InputBind> {
    use Action as Act;
    use InputBind::{Key as K, Mouse as M};
    layout(
        &[
            (Act::StickUp, K(Key::KeyW)),
            (Act::StickDown, K(Key::KeyS)),
            (Act::StickLeft, K(Key::KeyA)),
            (Act::StickRight, K(Key::KeyD)),
            (Act::A, K(Key::Space)),
            (Act::B, M(MouseButton::Left)),
            (Act::Z, K(Key::ShiftLeft)),
            (Act::C, K(Key::KeyC)),
            (Act::One, K(Key::Digit1)),
            (Act::Two, K(Key::Digit2)),
            (Act::Plus, K(Key::Escape)),
            (Act::Minus, K(Key::Backspace)),
            (Act::DpadUp, K(Key::KeyR)),
            (Act::DpadDown, K(Key::KeyF)),
            (Act::DpadLeft, K(Key::KeyZ)),
            (Act::DpadRight, K(Key::KeyX)),
            (Act::Shake, M(MouseButton::Right)),
            (Act::PowerUpBar, K(Key::KeyG)),
            (Act::PlayerList, K(Key::Tab)),
            (Act::Chat, K(Key::Enter)),
        ],
        &[
            (Act::StickUp, K(Key::ArrowUp)),
            (Act::StickDown, K(Key::ArrowDown)),
            (Act::StickLeft, K(Key::ArrowLeft)),
            (Act::StickRight, K(Key::ArrowRight)),
            (Act::A, K(Key::Enter)),
            (Act::Z, K(Key::ControlLeft)),
            (Act::C, M(MouseButton::Middle)),
            (Act::Shake, K(Key::KeyE)),
        ],
    )
}

/// The layout players know from the game's own release for a gamepad: the left stick moves,
/// the two lower face buttons jump (South) and go back or shoot (East, the B button), the two
/// upper ones spin, the left trigger crouches and the right one shoots star bits.
///
/// The right bumper is A as well: with the right thumb on the stick that points, it is the
/// only way to hold A on what the pointer is over (Pull Stars). The left bumper puts the
/// camera behind Mario and the D-pad turns it. The 1 and 2 buttons, which the game does not
/// use with one player, are left for the player to bind. So is −, which pauses the game as +
/// does: View (Select), bound to nothing, opens the port's own menu instead. And so is the power-up
/// bar: its button in Cosmic Co-op, the right bumper, is A's alternate here, and the sticks' clicks are taken.
pub fn default_gamepad() -> Bindings<GamepadBind> {
    use Action as Act;
    use AxisDirection::{Negative, Positive};
    use GamepadBind::{Axis, Button};
    layout(
        &[
            (Act::StickUp, Axis(PadAxis::LeftStickY, Positive)),
            (Act::StickDown, Axis(PadAxis::LeftStickY, Negative)),
            (Act::StickLeft, Axis(PadAxis::LeftStickX, Negative)),
            (Act::StickRight, Axis(PadAxis::LeftStickX, Positive)),
            (Act::A, Button(PadButton::South)),
            (Act::B, Button(PadButton::RightTrigger2)),
            (Act::Z, Button(PadButton::LeftTrigger2)),
            (Act::C, Button(PadButton::LeftTrigger)),
            (Act::Plus, Button(PadButton::Start)),
            (Act::DpadUp, Button(PadButton::DPadUp)),
            (Act::DpadDown, Button(PadButton::DPadDown)),
            (Act::DpadLeft, Button(PadButton::DPadLeft)),
            (Act::DpadRight, Button(PadButton::DPadRight)),
            (Act::Shake, Button(PadButton::West)),
        ],
        &[
            (Act::A, Button(PadButton::RightTrigger)),
            (Act::B, Button(PadButton::East)),
            (Act::Shake, Button(PadButton::North)),
        ],
    )
}

/// Swaps the bottom and right face buttons wherever they are bound: A and B on an Xbox pad,
/// Cross and Circle on a PlayStation pad, and B and A on a Switch pad, whose A is on the right
/// (so that a Switch pad's A jumps, as the Wii Remote's A does). The prompts follow, since
/// they show what is bound.
pub fn swap_face_buttons(bindings: &mut Bindings<GamepadBind>) {
    let swapped: Vec<_> = bindings
        .iter_all()
        .filter_map(|(action, slot, bind)| {
            let other = match bind? {
                GamepadBind::Button(PadButton::South) => PadButton::East,
                GamepadBind::Button(PadButton::East) => PadButton::South,
                _ => return None,
            };
            Some((action, slot, GamepadBind::Button(other)))
        })
        .collect();
    for (action, slot, bind) in swapped {
        bindings.set_slot(action, slot, Some(bind));
    }
}

/// The keyboard layout of settings files up to version 1, which had no alternates.
pub fn keyboard_v1() -> Bindings<InputBind> {
    use Action as Act;
    use InputBind::{Key as K, Mouse as M};
    layout(
        &[
            (Act::StickUp, K(Key::KeyW)),
            (Act::StickDown, K(Key::KeyS)),
            (Act::StickLeft, K(Key::KeyA)),
            (Act::StickRight, K(Key::KeyD)),
            (Act::A, K(Key::Space)),
            (Act::B, M(MouseButton::Left)),
            (Act::Z, K(Key::ShiftLeft)),
            (Act::C, K(Key::KeyC)),
            (Act::One, K(Key::Digit1)),
            (Act::Two, K(Key::Digit2)),
            (Act::Plus, K(Key::Enter)),
            (Act::Minus, K(Key::Backspace)),
            (Act::DpadUp, K(Key::ArrowUp)),
            (Act::DpadDown, K(Key::ArrowDown)),
            (Act::DpadLeft, K(Key::ArrowLeft)),
            (Act::DpadRight, K(Key::ArrowRight)),
            (Act::Shake, M(MouseButton::Right)),
            (Act::PowerUpBar, K(Key::KeyG)),
        ],
        &[],
    )
}

/// The gamepad layout of settings files up to version 1.
pub fn gamepad_v1() -> Bindings<GamepadBind> {
    use Action as Act;
    use AxisDirection::{Negative, Positive};
    use GamepadBind::{Axis, Button};
    layout(
        &[
            (Act::StickUp, Axis(PadAxis::LeftStickY, Positive)),
            (Act::StickDown, Axis(PadAxis::LeftStickY, Negative)),
            (Act::StickLeft, Axis(PadAxis::LeftStickX, Negative)),
            (Act::StickRight, Axis(PadAxis::LeftStickX, Positive)),
            (Act::A, Button(PadButton::South)),
            (Act::B, Button(PadButton::RightTrigger2)),
            (Act::Z, Button(PadButton::LeftTrigger2)),
            (Act::C, Button(PadButton::LeftTrigger)),
            (Act::One, Button(PadButton::North)),
            (Act::Two, Button(PadButton::East)),
            (Act::Plus, Button(PadButton::Start)),
            (Act::Minus, Button(PadButton::Select)),
            (Act::DpadUp, Button(PadButton::DPadUp)),
            (Act::DpadDown, Button(PadButton::DPadDown)),
            (Act::DpadLeft, Button(PadButton::DPadLeft)),
            (Act::DpadRight, Button(PadButton::DPadRight)),
            (Act::Shake, Button(PadButton::West)),
        ],
        &[],
    )
}

/// The settings file's name for an action's alternate binding.
fn alt_name(action: Action) -> String {
    format!("{}_alt", action.name())
}

impl<T: Copy + fmt::Display> Serialize for Bindings<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(Action::COUNT * 2))?;
        let text = |bind: Option<T>| bind.map(|b| b.to_string()).unwrap_or_default();
        for action in Action::ALL {
            map.serialize_entry(action.name(), &text(self.get(action)))?;
            map.serialize_entry(&alt_name(action), &text(self.alt(action)))?;
        }
        map.end()
    }
}

impl<'de, T> Deserialize<'de> for Bindings<T>
where
    T: Copy + PartialEq + FromStr + DefaultLayout,
{
    /// Starts from the default layout, then applies each entry. An empty string unbinds the
    /// action; an unknown action name or an unreadable binding leaves the default in place, so a
    /// typo never throws away the whole settings file. Where a default left in place uses an
    /// input the file gives to something else (a file from before there were alternates, or
    /// one written by hand), the file's binding keeps the input.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BindingsVisitor<T>(PhantomData<T>);

        impl<'de, T: Copy + PartialEq + FromStr + DefaultLayout> Visitor<'de> for BindingsVisitor<T> {
            type Value = Bindings<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table of action = \"binding\" entries")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = T::default_layout();
                let mut stated = [[false; Action::COUNT]; 2];
                while let Some((key, value)) = map.next_entry::<String, String>()? {
                    let (name, slot) = match key.strip_suffix("_alt") {
                        Some(name) => (name, Slot::Alt),
                        None => (key.as_str(), Slot::Main),
                    };
                    let Some(action) = Action::from_name(name) else {
                        continue;
                    };
                    let value = value.trim();
                    if value.is_empty() {
                        out.set_slot(action, slot, None);
                    } else if let Ok(bind) = value.parse::<T>() {
                        out.set_slot(action, slot, Some(bind));
                        stated[slot.index()][action.index()] = true;
                    }
                }
                out.keep_inputs_apart(|action, slot| stated[slot.index()][action.index()]);
                Ok(out)
            }
        }

        deserializer.deserialize_map(BindingsVisitor(PhantomData))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn swapping_the_face_buttons_twice_puts_them_back() {
        use super::*;
        let mut pad = default_gamepad();
        swap_face_buttons(&mut pad);
        assert_eq!(pad.both(Action::A), [Some(GamepadBind::Button(PadButton::East)), Some(GamepadBind::Button(PadButton::RightTrigger))]);
        assert_eq!(pad.both(Action::B), [Some(GamepadBind::Button(PadButton::RightTrigger2)), Some(GamepadBind::Button(PadButton::South))]);
        // Nothing else moves.
        assert_eq!(pad.both(Action::Shake), default_gamepad().both(Action::Shake));
        swap_face_buttons(&mut pad);
        assert!(pad.same_mains(&default_gamepad()));
        assert_eq!(pad.alt(Action::B), Some(GamepadBind::Button(PadButton::East)));
    }

    use super::*;

    #[test]
    fn action_table_is_consistent() {
        assert_eq!(Action::ALL.len(), Action::COUNT);
        for (i, action) in Action::ALL.into_iter().enumerate() {
            assert_eq!(action.index(), i);
            assert_eq!(Action::from_name(action.name()), Some(action));
        }
    }

    #[test]
    fn every_key_and_button_round_trips_as_text() {
        for &key in Key::ALL {
            let bind = InputBind::Key(key);
            assert_eq!(bind.to_string().parse::<InputBind>(), Ok(bind));
        }
        for &button in MouseButton::ALL {
            let bind = InputBind::Mouse(button);
            assert_eq!(bind.to_string().parse::<InputBind>(), Ok(bind));
        }
        for &button in PadButton::ALL {
            let bind = GamepadBind::Button(button);
            assert_eq!(bind.to_string().parse::<GamepadBind>(), Ok(bind));
        }
        for &axis in PadAxis::ALL {
            for dir in [AxisDirection::Positive, AxisDirection::Negative] {
                let bind = GamepadBind::Axis(axis, dir);
                assert_eq!(bind.to_string().parse::<GamepadBind>(), Ok(bind));
                assert!(!bind.label().is_empty());
            }
        }
    }

    #[test]
    fn text_forms_are_the_documented_ones() {
        assert_eq!(InputBind::Key(Key::KeyW).to_string(), "KeyW");
        assert_eq!(
            InputBind::Mouse(MouseButton::Left).to_string(),
            "Mouse:Left"
        );
        assert_eq!(
            GamepadBind::Button(PadButton::South).to_string(),
            "Button:South"
        );
        assert_eq!(
            GamepadBind::Axis(PadAxis::LeftStickY, AxisDirection::Negative).to_string(),
            "Axis:LeftStickY-"
        );
        assert_eq!(
            "Key:Space".parse::<InputBind>(),
            Ok(InputBind::Key(Key::Space))
        );
        assert!("Mouse:Sideways".parse::<InputBind>().is_err());
        assert!("Axis:LeftStickY".parse::<GamepadBind>().is_err());
        assert!("South".parse::<GamepadBind>().is_err());
    }

    #[test]
    fn assign_steals_a_binding_that_is_already_used() {
        let mut b = default_keyboard();
        let cleared = b.assign(Action::Shake, InputBind::Key(Key::Space));
        assert_eq!(cleared, vec![Action::A]);
        assert_eq!(b.get(Action::A), None);
        assert_eq!(b.get(Action::Shake), Some(InputBind::Key(Key::Space)));
        // Re-assigning the same input to the same action clears nothing.
        assert!(
            b.assign(Action::Shake, InputBind::Key(Key::Space))
                .is_empty()
        );
    }

    #[test]
    fn default_layouts_use_each_input_once() {
        fn check<T: Copy + PartialEq + fmt::Debug>(layout: &Bindings<T>) {
            let used: Vec<(Action, Slot, T)> = layout.iter_all().filter_map(|(a, s, b)| Some((a, s, b?))).collect();
            for (i, x) in used.iter().enumerate() {
                for y in used[i + 1..].iter().filter(|y| !may_share((x.0, x.1), (y.0, y.1))) {
                    assert_ne!(x.2, y.2, "{:?} and {:?} share an input", (x.0, x.1), (y.0, y.1));
                }
            }
        }
        check(&default_keyboard());
        check(&default_gamepad());
        check(&keyboard_v1());
        check(&gamepad_v1());
    }

    #[test]
    fn default_layouts_reach_everything_the_game_asks_for() {
        let kb = default_keyboard();
        let pad = default_gamepad();
        for action in Action::ALL {
            if action == Action::CenterPointer {
                assert!(kb.shown(action).is_none() && pad.shown(action).is_none());
                continue;
            }
            assert!(kb.get(action).is_some(), "{action:?} has no key");
            // The 1 and 2 buttons do nothing with one player; the pad leaves them to the player,
            // and − too, which pauses as + does (View opens the port's menu).
            let unused = matches!(action, Action::One | Action::Two | Action::Minus | Action::PowerUpBar | Action::PlayerList | Action::Chat);
            assert_eq!(pad.get(action).is_some(), !unused, "{action:?}");
        }
        // Pause is where a PC player looks for it, and never on a key the port's own menu takes.
        assert_eq!(kb.get(Action::Plus), Some(InputBind::Key(Key::Escape)));
        for (action, slot, bind) in kb.iter_all() {
            assert!(!matches!(bind, Some(InputBind::Key(Key::F2 | Key::F3 | Key::F4))), "{action:?} {slot:?}");
        }
        // A can be held without taking the right thumb off the stick that points.
        assert_eq!(pad.alt(Action::A), Some(GamepadBind::Button(PadButton::RightTrigger)));
        // The camera is under the hand that is not on the mouse.
        for action in [Action::DpadUp, Action::DpadDown, Action::DpadLeft, Action::DpadRight, Action::C] {
            assert!(matches!(kb.get(action), Some(InputBind::Key(k)) if (Key::KeyA..=Key::KeyZ).contains(&k)), "{action:?}");
        }
    }

    #[test]
    fn alternates_are_written_and_read() {
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            gamepad: Bindings<GamepadBind>,
        }
        let mut pad = default_gamepad();
        pad.set_slot(Action::A, Slot::Alt, None);
        pad.set_slot(Action::Z, Slot::Alt, Some(GamepadBind::Button(PadButton::LeftThumb)));
        let text = toml::to_string(&Wrapper { gamepad: pad.clone() }).unwrap();
        assert!(text.contains("a_alt = \"\""), "{text}");
        assert!(text.contains("z_alt = \"Button:LeftThumb\""), "{text}");
        assert!(text.contains("shake_alt = \"Button:North\""), "{text}");
        let back: Wrapper = toml::from_str(&text).unwrap();
        assert_eq!(back.gamepad, pad);
    }

    #[test]
    fn a_binding_the_file_states_keeps_its_input_from_a_default() {
        #[derive(Deserialize)]
        struct Wrapper {
            gamepad: Bindings<GamepadBind>,
            keyboard: Bindings<InputBind>,
        }
        // A file from before there were alternates, with East on the 2 button and E on the
        // 1 button: the new defaults' alternates on East and E give way.
        let w: Wrapper = toml::from_str(
            r#"
            [gamepad]
            two = "Button:East"
            [keyboard]
            one = "KeyE"
            two = "KeyE"
            "#,
        )
        .unwrap();
        assert_eq!(w.gamepad.get(Action::Two), Some(GamepadBind::Button(PadButton::East)));
        assert_eq!(w.gamepad.alt(Action::B), None);
        assert_eq!(w.gamepad.alt(Action::A), default_gamepad().alt(Action::A));
        // Two stated bindings to one key: the first keeps it.
        assert_eq!(w.keyboard.get(Action::One), Some(InputBind::Key(Key::KeyE)));
        assert_eq!(w.keyboard.get(Action::Two), None);
        assert_eq!(w.keyboard.alt(Action::Shake), None);
        assert_eq!(w.keyboard.user_of(InputBind::Key(Key::KeyE)), Some((Action::One, Slot::Main)));
    }

    #[test]
    fn assigning_an_alternate_takes_the_input_from_anywhere() {
        let mut pad = default_gamepad();
        let south = GamepadBind::Button(PadButton::South);
        // The same action's other binding gives the input up without being reported as lost.
        assert!(pad.assign_slot(Action::A, Slot::Alt, south).is_empty());
        assert_eq!(pad.both(Action::A), [None, Some(south)]);
        assert_eq!(pad.shown(Action::A), Some(south));
        let north = GamepadBind::Button(PadButton::North);
        assert_eq!(pad.assign_slot(Action::Z, Slot::Alt, north), vec![Action::Shake]);
        assert_eq!(pad.alt(Action::Shake), None);
        assert_eq!(pad.user_of(north), Some((Action::Z, Slot::Alt)));
    }

    #[test]
    fn pads_are_told_apart_and_name_their_buttons() {
        assert_eq!(PadKind::detect(Some(0x054C), "Wireless Controller"), PadKind::PlayStation);
        assert_eq!(PadKind::detect(None, "DualSense Wireless Controller"), PadKind::PlayStation);
        assert_eq!(PadKind::detect(None, "Wireless Controller"), PadKind::PlayStation);
        assert_eq!(PadKind::detect(Some(0x045E), "Xbox Wireless Controller"), PadKind::Xbox);
        assert_eq!(PadKind::detect(None, "Logitech Gamepad F310"), PadKind::Xbox);
        assert_eq!(PadKind::detect(Some(0x057E), "Wireless Gamepad"), PadKind::Switch);
        assert_eq!(PadKind::detect(None, "Nintendo Switch Pro Controller"), PadKind::Switch);
        assert_eq!(PadKind::detect(None, "Joy-Con (L)"), PadKind::Switch);
        assert_eq!(PadKind::detect(None, "Pro Controller"), PadKind::Switch);
        // Other makers' "Pro Controller"s keep what they were.
        assert_eq!(PadKind::detect(None, "Wireless PS4 Pro Controller"), PadKind::PlayStation);
        assert_eq!(PadKind::detect(None, "Acme Pro Controller for PC"), PadKind::Xbox);
        assert_eq!(PadKind::detect(Some(0x054C), "Pad for Nintendo Switch"), PadKind::PlayStation);
        assert!(PadKind::nintendos_own(Some(0x057E)) && !PadKind::nintendos_own(Some(0x045E)) && !PadKind::nintendos_own(None));
        // The Switch's letters go by where the buttons sit: the bottom one is its B.
        let on_switch = |b: PadButton| b.label_for(PadKind::Switch);
        assert_eq!([PadButton::South, PadButton::East, PadButton::North, PadButton::West].map(on_switch), ["B", "A", "X", "Y"]);
        assert_eq!([PadButton::LeftTrigger2, PadButton::RightTrigger, PadButton::Start].map(on_switch), ["ZL", "R", "Plus"]);
        let south = GamepadBind::Button(PadButton::South);
        assert_eq!(south.label_for(PadKind::Xbox), "A");
        assert_eq!(south.label_for(PadKind::PlayStation), "Cross");
        let trigger = GamepadBind::Axis(PadAxis::RightZ, AxisDirection::Positive);
        assert_eq!((trigger.label_for(PadKind::Xbox), trigger.label_for(PadKind::PlayStation)), ("RT".to_string(), "R2".to_string()));
        for &button in PadButton::ALL {
            for kind in [PadKind::Xbox, PadKind::PlayStation] {
                assert!(!button.label_for(kind).is_empty());
            }
        }
        for action in Action::ALL {
            assert!(!action.does().is_empty() && action.does().len() <= 17, "{action:?}");
        }
    }

    #[test]
    fn the_power_up_bar_takes_g_unless_the_file_gives_g_away() {
        #[derive(Deserialize)]
        struct Wrapper {
            keyboard: Bindings<InputBind>,
            gamepad: Bindings<GamepadBind>,
        }
        let g = InputBind::Key(Key::KeyG);
        assert_eq!(default_keyboard().get(Action::PowerUpBar), Some(g));
        assert_eq!(default_gamepad().shown(Action::PowerUpBar), None);
        assert_eq!(Action::PowerUpBar.name(), "powerup_bar");
        // A file from before the action existed does not name it.
        let w: Wrapper = toml::from_str("[keyboard]\nspace = \"KeyJ\"\n[gamepad]\n").unwrap();
        assert_eq!(w.keyboard.get(Action::PowerUpBar), Some(g));
        // One that already uses G for something else keeps that, and the bar has no key.
        let w: Wrapper = toml::from_str("[keyboard]\nz = \"KeyG\"\n[gamepad]\n").unwrap();
        assert_eq!(w.keyboard.get(Action::Z), Some(g));
        assert_eq!(w.keyboard.get(Action::PowerUpBar), None);
        // One that names the bar keeps it, even on the right bumper.
        let w: Wrapper = toml::from_str("[keyboard]\n[gamepad]\npowerup_bar = \"Button:RightTrigger\"\n").unwrap();
        assert_eq!(w.gamepad.get(Action::PowerUpBar), Some(GamepadBind::Button(PadButton::RightTrigger)));
        assert_eq!(w.gamepad.alt(Action::A), None);
    }

    #[test]
    fn bad_entries_keep_the_default() {
        #[derive(Deserialize)]
        struct Wrapper {
            keyboard: Bindings<InputBind>,
        }
        let w: Wrapper = toml::from_str(
            r#"
            [keyboard]
            a = "NotAKey"
            b = ""
            warp_drive = "KeyQ"
            z = "  KeyQ  "
            "#,
        )
        .unwrap();
        let defaults = default_keyboard();
        assert_eq!(w.keyboard.get(Action::A), defaults.get(Action::A));
        assert_eq!(w.keyboard.get(Action::B), None);
        assert_eq!(w.keyboard.get(Action::Z), Some(InputBind::Key(Key::KeyQ)));
        assert_eq!(w.keyboard.get(Action::C), defaults.get(Action::C));
    }
}
