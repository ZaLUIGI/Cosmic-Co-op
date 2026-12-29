//! The player's keyboard, mouse and gamepads, mapped through their bindings (the launcher's
//! input settings) to one Wii Remote with a Nunchuk.
//!
//! The window reports keys, mouse buttons, the cursor and focus as they happen; the game asks
//! for a [`Remote`] whenever it reads its controller. Gamepads are read at that moment.
#![deny(unsafe_op_in_unsafe_fn)]

pub mod aim;
pub mod camera;
pub mod device;
pub mod kpad;
pub mod motion;
#[cfg(all(any(windows, target_os = "macos"), not(test)))]
mod other;
pub mod scancode;
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
mod injected;
pub mod pad_speaker;
mod sdl;
/// The gamepads SDL reads (all of them on Linux, XInput's left out on Windows), for the launcher
/// as for the game.
#[cfg(not(target_os = "macos"))]
pub use sdl::Sdl as SdlPads;
/// XInput's gamepads, for the launcher on Windows (beside [`SdlPads`]), as for the game.
#[cfg(all(windows, not(test)))]
pub use xinput::Gamepads as XInputPads;
pub mod tilt;
pub mod touch;
pub mod wiimote;
#[cfg(all(windows, not(test)))]
mod xinput;

use device::Tracker;
pub use motion::Motion;
use motion::{Feel, Felt};
use sb4_settings::{
    Action, CoStar, Device, GamepadBind, InputBind, InputSettings, Key, MouseButton, PadAxis, PadButton, PadKind,
    PointerSource, PromptStyle, Prompts, RightStick, TouchControls, VrPad,
};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

/// Wii Remote and Nunchuk buttons in [`Remote::buttons`]. (The game's own bit layout is
/// applied where the game reads them.)
pub mod button {
    pub const A: u32 = 1 << 0;
    pub const B: u32 = 1 << 1;
    pub const ONE: u32 = 1 << 2;
    pub const TWO: u32 = 1 << 3;
    pub const PLUS: u32 = 1 << 4;
    pub const MINUS: u32 = 1 << 5;
    /// A real remote's Home button. The game is never told of it (it has no Home Menu here):
    /// it opens the PC port's own menu.
    pub const HOME: u32 = 1 << 6;
    /// The D-pad, as seen holding the remote pointed at the screen.
    pub const UP: u32 = 1 << 7;
    pub const DOWN: u32 = 1 << 8;
    pub const LEFT: u32 = 1 << 9;
    pub const RIGHT: u32 = 1 << 10;
    pub const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
    /// Nunchuk buttons.
    pub const Z: u32 = 1 << 11;
    pub const C: u32 = 1 << 12;
}

/// What the player is doing with the Wii Remote and Nunchuk right now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Remote {
    /// Held buttons ([`button`]).
    pub buttons: u32,
    /// Nunchuk stick: x right, y up, within the unit circle.
    pub stick: [f32; 2],
    /// Where the remote points: x right, y down, -1 to 1 across the picture the game draws.
    /// `None` when it points off screen.
    pub pointer: Option<[f32; 2]>,
    /// The shake binding is held.
    pub shake: bool,
    /// How far a gamepad that feels which way is up is leant (rolled right, tipped forwards, in
    /// radians: [`motion::lean`]), while the settings let it tilt the remote.
    pub lean: Option<[f32; 2]>,
    /// How a real Wii Remote in the player's hand moved since the last read ([`wiimote`]): the
    /// records the game reads then carry that remote's own acceleration, so its shakes and
    /// tilts are the player's, and `shake` and `lean` only add to them.
    pub real: Option<wiimote::Real>,
}

/// What our buttons beside the game's pause menu keep from the game, whose own hand would otherwise move to its buttons with
/// the same press.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Beside {
    /// They are not on show.
    #[default]
    Nothing,
    /// A push right, which leads to them.
    Right,
    /// The pointer too, which rests while the directions move the game's hand.
    ByKeys,
    /// Every direction and A: the player is on one of them, and the pointer is held here if the
    /// directions led there ([`Remote::pointer`]).
    On(Option<[f32; 2]>),
}

impl Beside {
    fn keep_from_game(self, remote: &mut Remote) {
        let [x, y] = remote.stick;
        match self {
            Beside::Nothing => {}
            Beside::Right | Beside::ByKeys => {
                if self == Beside::ByKeys {
                    remote.pointer = None;
                }
                if remote.buttons & button::RIGHT != 0 {
                    remote.buttons &= !button::DIRECTIONS;
                }
                if x > y.abs() {
                    remote.stick = [0.0; 2];
                }
            }
            Beside::On(at) => {
                remote.buttons &= !(button::DIRECTIONS | button::A);
                remote.stick = [0.0; 2];
                remote.pointer = at.or(remote.pointer);
            }
        }
    }
}

/// How long one stick's press has to be held without the other before it counts on its own
/// ([`StickAlone`]), in nanoseconds: longer than it takes to press both.
pub const STICK_ALONE_AFTER: i64 = 150_000_000;

/// One stick's press where both pressed together open the settings menu (a gamepad's, a
/// headset's controllers'): it counts on its own only once held [`STICK_ALONE_AFTER`] without
/// the other, and not at all, until let go, once the other has been pressed with it. So the
/// press of both is never also the press of one, whichever goes down first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StickAlone {
    /// When it was pressed (nanoseconds), and whether the other has been pressed since.
    since: Option<(i64, bool)>,
}

impl StickAlone {
    /// Takes whether this stick and the other are pressed at `now` (nanoseconds, from any
    /// start); gives whether this one counts as pressed alone.
    pub fn read(&mut self, this: bool, other: bool, now: i64) -> bool {
        if !this {
            self.since = None;
            return false;
        }
        let (from, both) = self.since.get_or_insert((now, false));
        *both |= other;
        !*both && now - *from >= STICK_ALONE_AFTER
    }
}

/// A menu of the PC port's own being worked, as held now: the four directions, choosing and
/// going back, and both stick presses together (what opens the settings menu).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Nav {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub accept: bool,
    pub back: bool,
    pub both_sticks: bool,
    /// A gamepad's View (Select), while nothing is bound to it: opens and closes the settings
    /// menu at once, where both sticks must be held.
    pub menu: bool,
}

impl Nav {
    /// What the game would hear as its menus' presses.
    pub fn from_remote(remote: &Remote) -> Nav {
        let held = |button: u32| remote.buttons & button != 0;
        let buttons = Nav {
            up: held(button::UP),
            down: held(button::DOWN),
            left: held(button::LEFT),
            right: held(button::RIGHT),
            accept: held(button::A),
            ..Nav::default()
        };
        Nav::from_stick(remote.stick).or(buttons)
    }

    /// Held on either.
    pub fn or(self, other: Nav) -> Nav {
        Nav {
            up: self.up || other.up,
            down: self.down || other.down,
            left: self.left || other.left,
            right: self.right || other.right,
            accept: self.accept || other.accept,
            back: self.back || other.back,
            both_sticks: self.both_sticks || other.both_sticks,
            menu: self.menu || other.menu,
        }
    }

    /// The directions of a stick pushed past halfway (x right, y up).
    pub fn from_stick(v: [f32; 2]) -> Nav {
        const PAST: f32 = 0.5;
        Nav { up: v[1] > PAST, down: v[1] < -PAST, left: v[0] < -PAST, right: v[0] > PAST, ..Nav::default() }
    }
}

/// One gamepad's state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    /// Held buttons, one bit per [`PadButton`] in declaration order.
    buttons: u32,
    /// [`PadAxis`] values in declaration order: sticks -1 to 1 (y up), triggers 0 to 1.
    axes: [f32; 6],
}

impl Pad {
    fn button_index(b: PadButton) -> usize {
        PadButton::ALL.iter().position(|&x| x == b).unwrap()
    }

    fn axis_index(a: PadAxis) -> usize {
        PadAxis::ALL.iter().position(|&x| x == a).unwrap()
    }

    pub fn set_button(&mut self, b: PadButton, held: bool) {
        let bit = 1 << Self::button_index(b);
        if held {
            self.buttons |= bit;
        } else {
            self.buttons &= !bit;
        }
    }

    pub fn button(&self, b: PadButton) -> bool {
        self.buttons & (1 << Self::button_index(b)) != 0
    }

    pub fn set_axis(&mut self, a: PadAxis, v: f32) {
        self.axes[Self::axis_index(a)] = v;
    }

    pub fn axis(&self, a: PadAxis) -> f32 {
        self.axes[Self::axis_index(a)]
    }

    /// The left (`true`) or right stick: x right, y up, each -1 to 1.
    pub fn stick(&self, left: bool) -> [f32; 2] {
        match left {
            true => [self.axis(PadAxis::LeftStickX), self.axis(PadAxis::LeftStickY)],
            false => [self.axis(PadAxis::RightStickX), self.axis(PadAxis::RightStickY)],
        }
    }

    /// True while the input of `bind` is held past `threshold`, as the game takes a binding for
    /// held (an analog trigger also counts as its button).
    pub fn is_held(&self, bind: GamepadBind, threshold: f32) -> bool {
        match bind {
            GamepadBind::Button(PadButton::LeftTrigger2) => self.button(PadButton::LeftTrigger2) || self.axis(PadAxis::LeftZ) >= threshold,
            GamepadBind::Button(PadButton::RightTrigger2) => self.button(PadButton::RightTrigger2) || self.axis(PadAxis::RightZ) >= threshold,
            GamepadBind::Button(b) => self.button(b),
            GamepadBind::Axis(a, dir) => self.axis(a) * dir.sign() >= threshold,
        }
    }

    /// What was just pressed or pushed, for binding it to an action: a button that went down
    /// since `before`, or a stick or trigger that came past `past` from within `rest`. A
    /// trigger is given as its button, which is how the game reads one.
    pub fn newly_pressed(&self, before: &Pad, rested: &mut [bool; 6], rest: f32, past: f32) -> Option<GamepadBind> {
        let mut found = None;
        for &b in PadButton::ALL {
            if self.button(b) && !before.button(b) {
                found = Some(GamepadBind::Button(b));
            }
        }
        for (slot, &a) in PadAxis::ALL.iter().enumerate() {
            let v = self.axis(a);
            if v.abs() < rest {
                rested[slot] = true;
            } else if v.abs() >= past && rested[slot] {
                rested[slot] = false;
                found = Some(match a {
                    PadAxis::LeftZ => GamepadBind::Button(PadButton::LeftTrigger2),
                    PadAxis::RightZ => GamepadBind::Button(PadButton::RightTrigger2),
                    _ => GamepadBind::Axis(a, if v > 0.0 { sb4_settings::AxisDirection::Positive } else { sb4_settings::AxisDirection::Negative }),
                });
            }
        }
        found
    }

    /// True while the pad is being used on purpose: a button held, a trigger pulled or a stick
    /// pushed well clear of where a worn one rests.
    pub fn in_use(&self) -> bool {
        const STICK: f32 = 0.5;
        const TRIGGER: f32 = 0.3;
        let far = |v: [f32; 2]| v[0] * v[0] + v[1] * v[1] > STICK * STICK;
        self.buttons != 0
            || far(self.stick(true))
            || far(self.stick(false))
            || self.axis(PadAxis::LeftZ) > TRIGGER
            || self.axis(PadAxis::RightZ) > TRIGGER
    }

    /// Buttons held on either; each axis from whichever is further from rest.
    pub fn merge(&self, other: &Pad) -> Pad {
        let mut out = Pad { buttons: self.buttons | other.buttons, axes: self.axes };
        for (a, b) in out.axes.iter_mut().zip(other.axes) {
            if b.abs() > a.abs() {
                *a = b;
            }
        }
        out
    }
}

/// One connected gamepad as it is now, with what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Connected {
    pub pad: Pad,
    pub kind: PadKind,
    pub name: String,
    /// Its motion sensors and touchpad, if it has either and they can be read.
    pub motion: Option<Motion>,
}

/// `name`, or where another connected gamepad has it, "name (2)" (or the first of "(3)", "(4)"
/// … not taken): so that the second player's gamepad is known apart from the first player's
/// when both are of one make (see [`Host::take_second_pad`]).
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    (2..).map(|n| format!("{name} ({n})")).find(|numbered| !taken(numbered)).unwrap_or_else(|| name.to_string())
}

/// The names connected gamepads are known by: made different from each other's
/// ([`unique_name`]) as each is first seen, and kept while it stays connected.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) struct PadNames<K> {
    names: Vec<(K, String)>,
}

impl<K> Default for PadNames<K> {
    fn default() -> Self {
        Self { names: Vec::new() }
    }
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
impl<K: PartialEq + Copy> PadNames<K> {
    /// Forgets the gamepads that are gone.
    pub(crate) fn keep(&mut self, connected: impl Fn(K) -> bool) {
        self.names.retain(|(id, _)| connected(*id));
    }

    /// The name gamepad `id`, which its maker calls `name`, is known by.
    pub(crate) fn name(&mut self, id: K, name: &str) -> String {
        if let Some((_, known)) = self.names.iter().find(|(known, _)| *known == id) {
            return known.clone();
        }
        let named = unique_name(name, |n| self.names.iter().any(|(_, taken)| taken == n));
        self.names.push((id, named.clone()));
        named
    }
}

/// Keyboard and mouse state reported by the window.
#[derive(Clone, Debug)]
struct Desk {
    keys: Vec<bool>,
    mouse: [bool; 5],
    /// Pressed since the last sample, even if already released: a tap shorter than a frame
    /// still counts once.
    tapped_keys: Vec<bool>,
    tapped_mouse: [bool; 5],
    /// Cursor in picture coordinates (x right, y down, -1 to 1 across the picture).
    cursor: Option<[f32; 2]>,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            keys: vec![false; Key::ALL.len()],
            mouse: [false; 5],
            tapped_keys: vec![false; Key::ALL.len()],
            tapped_mouse: [false; 5],
            cursor: None,
        }
    }
}

impl Desk {
    fn key(&self, k: Key) -> bool {
        self.keys[k as usize] || self.tapped_keys[k as usize]
    }

    fn mouse(&self, b: MouseButton) -> bool {
        self.mouse[mouse_index(b)] || self.tapped_mouse[mouse_index(b)]
    }

    fn clear_taps(&mut self) {
        self.tapped_keys.fill(false);
        self.tapped_mouse = [false; 5];
    }

    /// The taps the first player's read has used up while the mouse is the second player's:
    /// the mouse's are left for that player's own read.
    fn clear_key_taps(&mut self) {
        self.tapped_keys.fill(false);
    }

    fn release_all(&mut self) {
        self.keys.fill(false);
        self.mouse = [false; 5];
        self.clear_taps();
    }

    /// A key or mouse button is held, or was tapped since the last sample; with `mouse` false
    /// (the mouse is the second player's) only the keys count.
    fn in_use(&self, mouse: bool) -> bool {
        let any = |held: &[bool]| held.iter().any(|&h| h);
        any(&self.keys) || any(&self.tapped_keys) || mouse && (any(&self.mouse) || any(&self.tapped_mouse))
    }
}

fn mouse_index(b: MouseButton) -> usize {
    MouseButton::ALL.iter().position(|&x| x == b).unwrap()
}

/// How far an action's binding is pushed, 0 to 1. With `mouse` false (the mouse is the second
/// player's) a binding to a mouse button is never pushed.
fn keyboard_value(desk: &Desk, bind: Option<InputBind>, mouse: bool) -> f32 {
    let held = match bind {
        Some(InputBind::Key(k)) => desk.key(k),
        Some(InputBind::Mouse(b)) => mouse && desk.mouse(b),
        None => false,
    };
    if held { 1.0 } else { 0.0 }
}

fn gamepad_value(pad: &Pad, bind: Option<GamepadBind>, settings: &InputSettings) -> f32 {
    match bind {
        // The analog triggers also work as buttons.
        Some(GamepadBind::Button(PadButton::LeftTrigger2)) => {
            press(pad.button(PadButton::LeftTrigger2) || pad.axis(PadAxis::LeftZ) >= settings.trigger_threshold)
        }
        Some(GamepadBind::Button(PadButton::RightTrigger2)) => {
            press(pad.button(PadButton::RightTrigger2) || pad.axis(PadAxis::RightZ) >= settings.trigger_threshold)
        }
        Some(GamepadBind::Button(b)) => press(pad.button(b)),
        Some(GamepadBind::Axis(a, dir)) => (pad.axis(a) * dir.sign()).max(0.0),
        None => 0.0,
    }
}

fn press(held: bool) -> f32 {
    if held { 1.0 } else { 0.0 }
}

/// Drops a stick vector inside the deadzone and rescales the rest to start from zero.
fn deadzone(v: [f32; 2], zone: f32) -> [f32; 2] {
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if len <= zone || len == 0.0 {
        return [0.0, 0.0];
    }
    let scaled = ((len - zone) / (1.0 - zone)).min(1.0);
    [v[0] / len * scaled, v[1] / len * scaled]
}

fn clamp_unit(v: [f32; 2]) -> [f32; 2] {
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if len > 1.0 { [v[0] / len, v[1] / len] } else { v }
}

/// Whether any of the action's bindings is pushed, as [`map`] takes a button for pressed.
fn action_pushed(settings: &InputSettings, desk: &Desk, pad: Option<&Pad>, action: Action) -> bool {
    let mouse = settings.co_star != CoStar::Mouse;
    let on_desk = settings.keyboard.both(action).into_iter().any(|b| keyboard_value(desk, b, mouse) > 0.5);
    on_desk || pad.is_some_and(|p| settings.gamepad.both(action).into_iter().any(|b| gamepad_value(p, b, settings) >= settings.trigger_threshold))
}

/// Presses of the power-up bar's control since [`power_up_bar_presses`] last took them.
static POWER_UP_BAR_PRESSES: AtomicU32 = AtomicU32::new(0);

/// A finger opened the list of players, which stays open as if its key were held.
static PLAYERS_BY_TOUCH: AtomicBool = AtomicBool::new(false);

const BUTTONS: [(Action, u32); 12] = [
    (Action::A, button::A),
    (Action::B, button::B),
    (Action::Z, button::Z),
    (Action::C, button::C),
    (Action::One, button::ONE),
    (Action::Two, button::TWO),
    (Action::Plus, button::PLUS),
    (Action::Minus, button::MINUS),
    (Action::DpadUp, button::UP),
    (Action::DpadDown, button::DOWN),
    (Action::DpadLeft, button::LEFT),
    (Action::DpadRight, button::RIGHT),
];

/// Buttons, stick and shake from the keyboard, mouse and gamepad through the bindings: an
/// action counts by whichever of its bindings is pushed furthest.
#[cfg(test)]
fn map(settings: &InputSettings, desk: &Desk, pad: Option<&Pad>) -> Remote {
    map_picking(settings, desk, pad, [false; 2])
}

/// What the buttons on a gamepad's back do while the player has bound them to nothing (a Steam
/// Controller's L4, R4, L5 and R5, a DualSense Edge's): with the right thumb on the stick or
/// the trackpad that points, the upper right one jumps and the lower right one spins, and on
/// the left the upper one crouches and the lower one puts the camera behind Mario. The right
/// trackpad, which points, is pressed in for A, as the Wii Remote's A is pressed where it
/// points. Bound to an action or to fast-forward, a button does that alone, as the right
/// stick's click stops putting the pointer in the middle once it is bound.
pub const BACK_BUTTONS: [(PadButton, Action); 5] = [
    (PadButton::RightPaddle1, Action::A),
    (PadButton::RightPaddle2, Action::Shake),
    (PadButton::LeftPaddle1, Action::Z),
    (PadButton::LeftPaddle2, Action::C),
    (PadButton::RightPad, Action::A),
];

/// Whether a button that is bound to nothing ([`BACK_BUTTONS`]) holds `action`.
fn back_button_held(settings: &InputSettings, pad: &Pad, action: Action) -> bool {
    BACK_BUTTONS.iter().any(|&(button, does)| does == action && pad.button(button) && unbound(settings, button))
}

/// Neither an action nor fast-forward has `button`.
fn unbound(settings: &InputSettings, button: PadButton) -> bool {
    let bind = GamepadBind::Button(button);
    settings.gamepad.user_of(bind).is_none() && settings.fast_forward_button.0 != Some(bind)
}

/// Whether `button` is where [`BACK_BUTTONS`] has it on a pad of this kind, under a finger that
/// rests beside it. SDL gives the same names to other buttons elsewhere: the rail's on a Joy-Con,
/// which a hand holding it alone squeezes, and the two under the sticks on a DualSense Edge, which
/// change its profile. Those do something once they are bound, and nothing until then.
fn on_the_back(kind: PadKind, button: PadButton) -> bool {
    match kind {
        PadKind::Steam | PadKind::Xbox => true,
        PadKind::PlayStation => matches!(button, PadButton::RightPaddle1 | PadButton::LeftPaddle1),
        PadKind::Switch => false,
    }
}

/// The mouse's left and right buttons.
const LEFT_CLICK: Option<InputBind> = Some(InputBind::Mouse(MouseButton::Left));
const RIGHT_CLICK: Option<InputBind> = Some(InputBind::Mouse(MouseButton::Right));

/// While the game waits in one of its menus ([`set_menu_pick`]), the mouse's left button is A
/// there and its right one B, whatever they are bound to in play, and nothing else.
static MENU_PICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Says whether the game waits in one of its menus (over a button, a save file, the title
/// screen): the mouse's left button is A and its right one B while it does, and the prompts
/// show it so.
pub fn set_menu_pick(on: bool) {
    MENU_PICK.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the game waits for a pick in one of its menus ([`set_menu_pick`]).
pub fn menu_pick() -> bool {
    MENU_PICK.load(std::sync::atomic::Ordering::Relaxed)
}

/// The prompts show the menus' buttons (the mouse's left one A, its right one B): while the game
/// waits in a menu, and for a moment after, as what was on the screen goes (the title screen's
/// "press A and B" fading out once they were pressed). See [`prompt_settings`].
static MENU_PROMPTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Says whether the prompts show the menus' buttons ([`MENU_PROMPTS`]).
pub fn set_menu_prompts(on: bool) {
    MENU_PROMPTS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the prompts show the menus' buttons ([`set_menu_prompts`]).
pub fn menu_prompts() -> bool {
    MENU_PROMPTS.load(std::sync::atomic::Ordering::Relaxed)
}

/// [`map`], and with `picking` ([`set_menu_pick`]) the mouse's left button A (the first) and its
/// right one B (the second), and nothing else.
fn map_picking(settings: &InputSettings, desk: &Desk, pad: Option<&Pad>, picking: [bool; 2]) -> Remote {
    let mouse = settings.co_star != CoStar::Mouse;
    let key = |a: Action| {
        settings.keyboard.both(a).into_iter().filter(|&b| !(picking[0] && b == LEFT_CLICK || picking[1] && b == RIGHT_CLICK)).map(|b| keyboard_value(desk, b, mouse)).fold(0.0, f32::max)
    };
    let padv = |a: Action| {
        let back = pad.is_some_and(|p| back_button_held(settings, p, a));
        let bound = pad.map_or(0.0, |p| settings.gamepad.both(a).into_iter().map(|b| gamepad_value(p, b, settings)).fold(0.0, f32::max));
        if back { 1.0 } else { bound }
    };

    let mut remote = Remote::default();
    for (action, bit) in BUTTONS {
        // A stick bound to a button counts once it is pushed past the trigger threshold.
        if key(action) > 0.5 || padv(action) >= settings.trigger_threshold {
            remote.buttons |= bit;
        }
    }
    if picking[0] && keyboard_value(desk, LEFT_CLICK, mouse) > 0.5 {
        remote.buttons |= button::A;
    }
    if picking[1] && keyboard_value(desk, RIGHT_CLICK, mouse) > 0.5 {
        remote.buttons |= button::B;
    }
    remote.shake = key(Action::Shake) > 0.5 || padv(Action::Shake) >= settings.trigger_threshold;

    let keys = [key(Action::StickRight) - key(Action::StickLeft), key(Action::StickUp) - key(Action::StickDown)];
    let keys = clamp_unit(keys);
    let analog = [padv(Action::StickRight) - padv(Action::StickLeft), padv(Action::StickUp) - padv(Action::StickDown)];
    let analog = clamp_unit(deadzone(analog, settings.stick_deadzone));
    let len = |v: [f32; 2]| v[0] * v[0] + v[1] * v[1];
    remote.stick = if len(keys) >= len(analog) { keys } else { analog };
    remote
}

/// Pointer speed from the right stick at full tilt and sensitivity 1, in pointer units a
/// second (the picture is 2 units wide): across the picture in a little under a second.
const STICK_POINTER_SPEED: f32 = 2.4;
/// How the stick's push becomes speed: a small push moves the pointer slowly enough to stop
/// on a star bit, a full one crosses the screen.
const STICK_POINTER_CURVE: f32 = 1.8;
/// The pointer's units are the picture's half width across and its half height down, so the
/// same push moves it as far on screen either way only when down is scaled by the picture's
/// shape: this one, the game's own, until [`picture_shape`] says otherwise.
const POINTER_ASPECT: f32 = 16.0 / 9.0;
/// The cursor has moved, not merely trembled, when it is this far (in pointer units) from where
/// it was: about a pixel and a half in a 1280-wide picture.
const CURSOR_MOVED: f32 = 0.0025;
/// The right stick is pushed on purpose past this much of its travel. With the automatic
/// pointer, that takes the pointer from the mouse, and the mouse takes it back only while
/// the stick is not pushed so: a stick that rests off centre does neither.
const STICK_TAKES_POINTER: f32 = 0.5;

/// While the mouse is the second player's: the keys that move the first player's pointer (up,
/// down, left, right) as the right stick pushed all the way does, for a first player on the
/// keyboard alone. None is bound by default; one the player binds is its action's instead.
pub const POINTER_KEYS: [Key; 4] = [Key::KeyI, Key::KeyK, Key::KeyJ, Key::KeyL];
/// A real Wii Remote left alone for this long (seconds) is no longer in the player's hand once
/// something else is touched: its own movement stops counting, and the game is given a remote
/// lying still again (see [`Host::with_real`]).
const REAL_IN_HAND: f64 = 5.0;

/// How long every gamepad must have been gone before the game is paused for it, in seconds:
/// longer than one look at an empty slot takes to be repeated, so a pad that fails to answer
/// once is not taken for one pulled out.
const PAD_GONE: f64 = 1.5;

/// The right stick's push as pointer movement a second at sensitivity 1 (x right, y down), in a
/// picture `aspect` times as wide as it is high.
fn stick_pointer_speed(stick: [f32; 2], zone: f32, aspect: f32) -> [f32; 2] {
    let v = deadzone(stick, zone);
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if len == 0.0 {
        return [0.0, 0.0];
    }
    let speed = len.powf(STICK_POINTER_CURVE) * STICK_POINTER_SPEED / len;
    // Stick up moves the pointer up the screen.
    [v[0] * speed, -v[1] * speed * aspect]
}

/// The second player's remote from the mouse: the cursor points, the left button is A, the
/// right one B, the middle one a shake.
fn mouse_remote(desk: &Desk) -> Remote {
    let held = |b: MouseButton, bit: u32| if desk.mouse(b) { bit } else { 0 };
    Remote {
        buttons: held(MouseButton::Left, button::A) | held(MouseButton::Right, button::B),
        pointer: desk.cursor.filter(|c| c.iter().all(|v| (-1.0..=1.0).contains(v))),
        shake: desk.mouse(MouseButton::Middle),
        ..Remote::default()
    }
}

/// The second player's buttons from a gamepad of their own: A (Cross), the right bumper or the
/// right trigger is A; B (Circle), the left bumper or the left trigger is B; X or Y (Square or
/// Triangle) is a shake.
fn second_pad_buttons(pad: &Pad, trigger_threshold: f32) -> (u32, bool) {
    let any = |buttons: &[PadButton]| buttons.iter().any(|&b| pad.button(b));
    let a = any(&[PadButton::South, PadButton::RightTrigger, PadButton::RightTrigger2]) || pad.axis(PadAxis::RightZ) >= trigger_threshold;
    let b = any(&[PadButton::East, PadButton::LeftTrigger, PadButton::LeftTrigger2]) || pad.axis(PadAxis::LeftZ) >= trigger_threshold;
    (if a { button::A } else { 0 } | if b { button::B } else { 0 }, any(&[PadButton::West, PadButton::North]))
}

/// The second player (the Co-Star Luma's): what a scripted run makes it do, and where its
/// gamepad has moved its pointer to.
#[derive(Default)]
struct Second {
    /// A scripted run plays it ([`point_second`], [`hold_second`]): it is there whatever the
    /// setting says.
    scripted: bool,
    scripted_pointer: Option<[f32; 2]>,
    held: u32,
    /// The gamepad that is the second player's, as last read, and the name it was taken by
    /// (with whether another gamepad had the same name then): that gamepad stays the second
    /// player's while the first player's is pulled out and put back.
    pad: Option<Pad>,
    /// That gamepad's kind, for the prompts that show the second player's buttons.
    kind: Option<PadKind>,
    /// A headset's hand controllers as last read, while they are the second player's
    /// ([`CoStar::Headset`]).
    hands: Option<(Remote, VrPad)>,
    /// When that gamepad was last there: one that fails to answer for a moment is not a second
    /// player who has left (see [`PAD_GONE`]).
    pad_seen: Option<f64>,
    pad_name: Option<(String, bool)>,
    /// The name of the gamepad that was the first player's while it was the only one: a
    /// gamepad that joins it is the second player's, wherever it comes in the list.
    first_name: Option<String>,
    /// The second remote was read since the first one last was (see [`Host::sample`]).
    read: bool,
    /// That gamepad's sensors and touchpad as last read, and what they have shown.
    motion: Option<Motion>,
    feel: Feel,
    /// Pointer driven by that gamepad's sticks (and its turning and touchpad).
    stick_pointer: [f32; 2],
    last_sample: Option<Instant>,
}

/// What the pointer follows while the pointer setting is automatic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pointing {
    Mouse,
    Stick,
}

/// A finger on the picture: the pointer goes to it, and its tap is a press the game hears once
/// its own pointer has got there. (A menu lights up what is pointed at and only then takes the
/// press; both told at once, the press would go to what was pointed at before.)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct OnPicture {
    /// Where it is, or was last (`None` before the first).
    at: Option<[f32; 2]>,
    /// When it landed, and how often the game has read the remote since (or since the press).
    landed: f64,
    reads: u8,
    /// The button its tap is, once it tapped; and when the game first heard it, if it has.
    tap: Option<(u32, Option<f64>)>,
}

impl OnPicture {
    /// How long the pointer is where the finger landed before a press in a menu, in seconds and
    /// in the game's reads. (Star Bits fly to where the pointer is, lit up or not: one read.)
    const FIRST: (f64, u8) = (0.05, 3);
    /// How long a press is.
    const LONG: (f64, u8) = (0.06, 3);

    fn lands(&mut self, at: [f32; 2], now: f64) {
        // (One that tapped a moment ago and was not heard yet still is.)
        *self = OnPicture { at: Some(at), landed: now, reads: 0, tap: self.tap.filter(|(_, heard)| heard.is_none()) };
    }

    /// The game reads the remote at `now`: the button its tap holds.
    fn read(&mut self, now: f64) -> u32 {
        let reads = self.reads;
        self.reads = reads.saturating_add(1);
        let Some((button, heard)) = self.tap else { return 0 };
        match heard {
            None => {
                let there = if button == button::A { reads >= Self::FIRST.1 && now - self.landed >= Self::FIRST.0 } else { reads > 0 };
                if !there {
                    return 0;
                }
                (self.tap, self.reads) = (Some((button, Some(now))), 1);
                button
            }
            Some(from) if reads >= Self::LONG.1 && now - from >= Self::LONG.0 => {
                self.tap = None;
                0
            }
            Some(_) => button,
        }
    }
}

struct Host {
    settings: InputSettings,
    desk: Desk,
    /// Whether the mouse's left and right buttons are the menus' A and B, each since it went down
    /// last (see [`set_menu_pick`]).
    picking: [bool; 2],
    /// Buttons pressed by [`tap`], for the next sample only.
    tapped: u32,
    /// A shake of the remote asked for by [`tap_shake`], for the next sample only.
    tapped_shake: bool,
    /// Buttons held by [`hold`] until it says otherwise.
    held: u32,
    focused: bool,
    /// The player is in a running headset session that has the headset's focus ([`headset`]):
    /// the gamepads count then whatever window is in front (the keyboard and mouse do not).
    headset: bool,
    /// The picture's width over its height (see [`picture_shape`]).
    aspect: f32,
    /// Only scripted presses count (a scripted run that should not depend on the mouse).
    scripted_only: bool,
    /// Where a scripted run points the remote, set by [`point`].
    scripted_pointer: Option<[f32; 2]>,
    /// Where a scripted run holds the Nunchuk stick, set by [`stick`].
    scripted_stick: [f32; 2],
    /// Pointer driven by the right stick (and the gamepad's turning and touchpad).
    stick_pointer: [f32; 2],
    /// The first player's gamepads' sensors and touchpad as last read (those of the first
    /// that has any), and what they have shown.
    motion: Option<Motion>,
    feel: Feel,
    /// What the pointer follows while the setting is automatic, and where the cursor was when
    /// it was last looked at.
    pointing: Pointing,
    cursor_seen: Option<[f32; 2]>,
    /// Which device the player is using (see [`device`]).
    tracker: Tracker,
    /// Since when (in seconds from the start) the gamepad that was being played on has been
    /// gone with no other connected; `None` while one is there, and once the game was paused.
    pad_gone: Option<f64>,
    started: Instant,
    /// What the VR headset's controllers are doing, set by [`vr`].
    vr: Option<Remote>,
    /// What the fingers on a touch screen's controls hold ([`touch_held`]), whether those are
    /// shown, and the finger on the picture.
    fingers: touch::Held,
    fingers_shown: bool,
    finger: OnPicture,
    second: Second,
    /// The game wants the remote's motor on.
    rumbling: bool,
    /// The game runs the second remote's motor (the second player's gamepad shakes).
    rumbling_second: bool,
    /// A menu of the PC port's is open: the game is told nothing is held.
    menu_open: bool,
    beside: Beside,
    /// The last sample, with what our buttons beside the pause menu kept from the game.
    sampled: Remote,
    /// The power-up bar's control was held at the last sample.
    power_up_bar_down: bool,
    /// The chat box has the keyboard: keys going down are not heard.
    typing: bool,
    /// Where the pointer was last put, and where it stays while the middle button turns the camera.
    pointer_put: Option<[f32; 2]>,
    last_sample: Option<Instant>,
    /// The mouse or the gamepad moved the pointer at the last read.
    pointer_moved: bool,
    /// When the first player's real Wii Remote was last moved or used, on [`Host::now`]'s
    /// clock (`None` while there is none); whether it is in the player's hand, and whether it
    /// has the pointer.
    real_used: Option<f64>,
    real_in_hand: bool,
    real_points: bool,
    /// It was moved or used within [`REAL_IN_HAND`] of its last read.
    real_recent: bool,
    /// The real Wii Remotes, while the settings have them read ([`wiimote`]).
    #[cfg(not(test))]
    remotes: Option<wiimote::Remotes>,
    /// The remotes a test holds, as they are read.
    #[cfg(test)]
    test_remotes: [Option<wiimote::Reading>; wiimote::REMOTES],
    #[cfg(not(test))]
    pads: Option<Pads>,
    /// The gamepads a test plugs in, and the time it sets.
    #[cfg(test)]
    test_pads: Vec<Connected>,
    #[cfg(test)]
    test_now: Option<f64>,
}

impl Host {
    fn new() -> Self {
        Self {
            settings: InputSettings::default(),
            desk: Desk::default(),
            picking: [false; 2],
            tapped: 0,
            tapped_shake: false,
            held: 0,
            focused: true,
            headset: false,
            aspect: POINTER_ASPECT,
            scripted_only: false,
            scripted_pointer: None,
            scripted_stick: [0.0, 0.0],
            stick_pointer: [0.0, 0.0],
            motion: None,
            feel: Feel::default(),
            pointing: Pointing::Mouse,
            cursor_seen: None,
            tracker: Tracker::default(),
            pad_gone: None,
            started: Instant::now(),
            vr: None,
            fingers: touch::Held::default(),
            fingers_shown: false,
            finger: OnPicture::default(),
            second: Second::default(),
            rumbling: false,
            rumbling_second: false,
            menu_open: false,
            beside: Beside::Nothing,
            sampled: Remote::default(),
            power_up_bar_down: false,
            typing: false,
            pointer_put: None,
            last_sample: None,
            pointer_moved: false,
            real_used: None,
            real_in_hand: false,
            real_points: false,
            real_recent: false,
            #[cfg(not(test))]
            remotes: None,
            #[cfg(test)]
            test_remotes: [None; wiimote::REMOTES],
            #[cfg(not(test))]
            pads: None,
            #[cfg(test)]
            test_pads: Vec::new(),
            #[cfg(test)]
            test_now: None,
        }
    }

    /// Every connected gamepad, as it is now. `take` is the game's own read, which takes the
    /// motion gathered since the last such read; any other read (a menu's, the window's
    /// controls, polled far more often) sees the buttons and sticks only and leaves the motion
    /// for the game, so a shake or a turn between two of the game's reads is not used up.
    fn read_pads(&mut self, take: bool) -> Vec<Connected> {
        #[cfg(not(test))]
        {
            let pads = self.pads.get_or_insert_with(Pads::new);
            let failed = match &pads.others {
                Others::Sdl(sdl) => sdl.failed(),
                _ => None,
            };
            if let Some(why) = failed {
                pads.others = Others::without_sdl(&why);
            }
            let mut out = Vec::new();
            #[cfg(windows)]
            pads.xinput.read(&mut out);
            match &mut pads.others {
                Others::Sdl(sdl) if take => sdl.read(&mut out),
                Others::Sdl(sdl) => sdl.peek(&mut out),
                #[cfg(any(windows, target_os = "macos"))]
                Others::Gilrs(gilrs) => gilrs.read(!out.is_empty(), &mut out),
                #[cfg(not(any(windows, target_os = "macos")))]
                Others::None => {}
            }
            out
        }
        #[cfg(test)]
        {
            let mut pads = self.test_pads.clone();
            if !take {
                pads.iter_mut().for_each(|c| c.motion = None);
            }
            pads
        }
    }

    /// The gamepads read and combined, after noting which device the player is using. When
    /// the gamepad being played on goes away and stays away (pulled out, or out of battery),
    /// the game is paused as its own + button pauses it, so nothing happens to Mario meanwhile.
    ///
    /// With a gamepad as the second player, the second one connected is that player's and is
    /// left out here.
    ///
    /// `take`: the game's own read, which takes the motion (see [`Host::read_pads`]); any other
    /// leaves both players' motion as the game's last read had it.
    fn read_pad(&mut self, take: bool) -> Option<Pad> {
        let mut pads = self.read_pads(take);
        let motions = (self.motion, self.second.motion);
        self.second.pad = self.take_second_pad(&mut pads);
        if take {
            self.motion = pads.iter().find_map(|c| c.motion);
        } else {
            (self.motion, self.second.motion) = motions;
        }
        self.update_rumble();
        let now = self.now();
        if self.second.pad.is_some() {
            self.second.pad_seen = Some(now);
        } else if self.second.pad_seen.is_some_and(|seen| now - seen >= PAD_GONE) {
            self.second.pad_seen = None;
        }
        let played_on = self.tracker.on_gamepad();
        self.tracker.update(now, self.desk.in_use(self.settings.co_star != CoStar::Mouse), &pads);
        if !pads.is_empty() {
            self.pad_gone = None;
        } else if played_on {
            self.pad_gone = Some(now);
        } else if self.pad_gone.is_some_and(|since| now - since >= PAD_GONE) {
            self.pad_gone = None;
            if !self.menu_open {
                self.tapped |= button::PLUS;
            }
        }
        if take {
            // (Another read is a menu's, which may be binding one of these.)
            for c in &mut pads {
                for (button, _) in BACK_BUTTONS {
                    if !on_the_back(c.kind, button) && unbound(&self.settings, button) {
                        c.pad.set_button(button, false);
                    }
                }
            }
        }
        pads.iter().map(|c| c.pad).reduce(|a, b| a.merge(&b))
    }

    /// Takes the second player's gamepad out of `pads`, if a gamepad plays the second player:
    /// the one taken before, known by its name; else, of two or more, one that is not the
    /// first player's. The first player's is the one that was connected alone before, or
    /// failing that the one played on last, or the first in the list; so a gamepad that joins
    /// the one being played on is the second player's, wherever it comes in the list (XInput's
    /// gamepads come before the others). With the first player's gamepad pulled out, the
    /// second player's stays that player's, and the first player has none. Two gamepads of one
    /// make are told apart by the names they are read with, the second "… (2)" ([`PadNames`]);
    /// should two still come with one name, the later in the list is the second player's, and
    /// when only one of them is left it is the first player's.
    fn take_second_pad(&mut self, pads: &mut Vec<Connected>) -> Option<Pad> {
        self.second.motion = None;
        if self.settings.co_star != CoStar::Gamepad {
            (self.second.pad_name, self.second.first_name, self.second.pad_seen) = (None, None, None);
            return None;
        }
        let named = |name: &str| pads.iter().filter(|c| c.name == name).count();
        let known = match &self.second.pad_name {
            Some((name, twins)) if named(name) > *twins as usize => pads.iter().rposition(|c| &c.name == name),
            _ => None,
        };
        let index = match known {
            Some(index) => index,
            // One gamepad, and not the second player's: it is the first player's from now on.
            None if pads.len() < 2 => {
                if let Some(only) = pads.first() {
                    self.second.first_name = Some(only.name.clone());
                }
                return None;
            }
            None => {
                let first = self.second.first_name.as_deref().or(self.tracker.pad_name());
                let first = first.and_then(|name| pads.iter().position(|c| c.name == name)).unwrap_or(0);
                if first == 0 { 1 } else { 0 }
            }
        };
        let taken = pads.remove(index);
        let twins = pads.iter().any(|c| c.name == taken.name);
        self.second.pad_name = Some((taken.name, twins));
        self.second.motion = taken.motion;
        self.second.kind = Some(taken.kind);
        Some(taken.pad)
    }

    fn hands(&mut self, hands: Option<(Remote, VrPad)>) {
        // The second player's, when the setting gives them to that player: then the first
        // player plays on the computer's screen and the device in use is never the headset.
        let (first, second) = if self.settings.co_star == CoStar::Headset { (None, hands) } else { (hands, None) };
        self.second.hands = second;
        let hands = first;
        self.vr = hands.map(|(remote, _)| remote);
        let now = self.now();
        // Touched on purpose: a button or trigger, the stick pushed half way, a swing.
        let touched = |r: Remote| r.buttons != 0 || r.shake || r.stick[0] * r.stick[0] + r.stick[1] * r.stick[1] > 0.25;
        self.tracker.hands(now, hands.map(|(remote, kind)| (kind, touched(remote))));
    }

    /// Seconds since this host was made (a test sets the clock itself).
    /// What the fingers on a touch screen hold, as the game reads it.
    fn by_finger(&mut self) -> Remote {
        let tap = self.finger.read(self.now());
        Remote { buttons: self.fingers.buttons | tap, stick: self.fingers.stick, shake: self.fingers.shake, ..Remote::default() }
    }

    /// A finger on a touch screen, which takes over from a gamepad as another device does.
    fn touched_by_finger(&mut self) {
        let now = self.now();
        self.tracker.finger(now);
    }

    fn now(&self) -> f64 {
        #[cfg(test)]
        if let Some(now) = self.test_now {
            return now;
        }
        self.started.elapsed().as_secs_f64()
    }

    /// What real Wii Remote `slot` (0 the first player's) has done since it was last read, while
    /// the settings have remotes read and there is one. The first call starts the reading, and
    /// a call with the setting off ends it.
    fn real(&mut self, slot: usize) -> Option<wiimote::Reading> {
        #[cfg(not(test))]
        {
            self.remotes()?.take(slot)
        }
        #[cfg(test)]
        {
            self.test_remotes[slot].filter(|_| self.settings.wii_remote)
        }
    }

    /// The real remotes' reader while the settings have them read, started if it is not yet and
    /// told what the settings say; with the setting off, the reading ends.
    #[cfg(not(test))]
    fn remotes(&mut self) -> Option<&wiimote::Remotes> {
        if !self.settings.wii_remote {
            self.remotes = None;
            return None;
        }
        let bar = match self.settings.sensor_bar {
            sb4_settings::SensorBar::Above => wiimote::Bar::Above,
            sb4_settings::SensorBar::Below => wiimote::Bar::Below,
        };
        let config = wiimote::Config { bar, sensitivity: self.settings.wii_remote_sensitivity, shape: self.aspect };
        let remotes = self.remotes.get_or_insert_with(wiimote::Remotes::start);
        remotes.configure(config, self.settings.co_star == CoStar::WiiRemote, self.settings.wii_remote_speaker);
        Some(remotes)
    }

    /// The buttons and the Nunchuk's stick real remote `slot` holds now, taking nothing from it:
    /// for a menu of the PC port's own, which is polled between the game's reads.
    fn real_held(&self, slot: usize) -> Option<(u32, Option<[f32; 2]>)> {
        #[cfg(not(test))]
        {
            self.remotes.as_ref().filter(|_| self.settings.wii_remote)?.held(slot)
        }
        #[cfg(test)]
        {
            self.test_remotes[slot].filter(|_| self.settings.wii_remote).map(|real| (real.buttons, real.stick))
        }
    }

    /// Adds what the first player's real Wii Remote does to `remote`, which is what the
    /// keyboard, the mouse and the gamepads do: all of them count, so a key still does what it
    /// is bound to with a remote in the hand.
    ///
    /// Its buttons are the game's own, and its Nunchuk's stick is the stick when it is pushed
    /// further. With the automatic pointer setting it points from when it first sees the
    /// sensor bar (off the screen when it sees none), until the mouse or the gamepad moves the
    /// pointer while it sees none or lies unused. Its own movement is what the game is given
    /// while it is in the player's hand: moved or used within [`REAL_IN_HAND`], or after
    /// whatever else was touched last. One left lying while a gamepad is played is not: the
    /// game is given a remote at rest again, and the stick tilts it for the Star Ball as before.
    fn with_real(&mut self, remote: &mut Remote, real: wiimote::Reading) {
        let used = self.now() - real.idle.as_secs_f64();
        self.real_used = Some(used);
        self.real_recent = real.idle.as_secs_f64() < REAL_IN_HAND;
        let in_hand = self.real_recent || self.tracker.touched().is_none_or(|touched| used >= touched);
        self.real_in_hand = in_hand;
        remote.buttons |= real.buttons & !button::HOME;
        if let Some(stick) = real.stick {
            remote.stick = further(remote.stick, stick);
        }
        if self.settings.pointer_source != PointerSource::Auto {
            self.real_points = false;
        } else if real.pointer.is_some() && in_hand {
            self.real_points = true;
        } else if self.pointer_moved {
            self.real_points = false;
        }
        if self.real_points {
            remote.pointer = real.pointer;
        }
        if in_hand {
            // (How it sees the sensor bar lie goes with its pointing: not with a mouse's.)
            let horizon = real.real.horizon.filter(|_| self.real_points);
            remote.real = Some(wiimote::Real { horizon, ..real.real });
            remote.lean = None;
        }
    }

    /// The first player's real Wii Remote is what is played on: it was moved or used after
    /// whatever else was touched last, or within a moment before (so that a key pressed with
    /// the remote in the other hand changes nothing).
    fn real_leads(&self) -> bool {
        self.real_used.is_some_and(|used| self.tracker.touched().is_none_or(|touched| used + device::HANDOVER >= touched))
    }

    /// What the mouse's left and right buttons are (with `menu`, A and B; else as bound) is settled
    /// as each goes down: one held as a menu opens or closes is not a press of the other.
    fn settle_picks(&mut self, menu: bool) {
        for (picks, button) in self.picking.iter_mut().zip([MouseButton::Left, MouseButton::Right].map(mouse_index)) {
            if !self.desk.mouse[button] || self.desk.tapped_mouse[button] {
                *picks = menu;
            }
        }
    }

    fn sample(&mut self) -> Remote {
        let mut remote = self.read_remote();
        self.sampled = remote;
        self.beside.keep_from_game(&mut remote);
        remote
    }

    fn read_remote(&mut self) -> Remote {
        let now = Instant::now();
        let dt = self.last_sample.map_or(0.0, |t| (now - t).as_secs_f32().min(0.1));
        self.last_sample = Some(now);
        self.settle_picks(menu_pick());
        // (Read whatever follows: what the remote did while a menu was open is not for later.)
        let real = self.real(0);
        if real.is_none() {
            // The remote that was being played on is gone (switched off, out of battery): the
            // game is paused as its own + button pauses it, as it is when a gamepad goes. Not
            // for one that was only lying there.
            if self.real_leads() && self.real_recent && !self.menu_open && self.settings.wii_remote {
                self.tapped |= button::PLUS;
            }
            (self.real_used, self.real_in_hand, self.real_points, self.real_recent) = (None, false, false, false);
        }
        // The headset's controllers count whatever window has the focus: the player is in the
        // headset, not at the desk. The turn of the hand tilts the remote as a gamepad's lean
        // does, while the settings let it.
        let tilt = self.settings.motion_tilt;
        let vr = self.vr.filter(|_| !self.scripted_only).map(|vr| Remote { lean: vr.lean.filter(|_| tilt), ..vr });
        if self.menu_open && !self.scripted_only {
            // What is pressed works the menu, not the game; taps made for the menu stay there.
            self.tapped = 0;
            self.tapped_shake = false;
            self.finger.tap = None;
            self.desk.clear_taps();
            self.feel.forget();
            // Held when the menu closes, the control is not a new press.
            self.power_up_bar_down = true;
            return Remote::default();
        }
        if !self.pads_count() || self.scripted_only {
            self.feel.forget();
            // Scripted presses and pointing still count; the player's input goes to another window.
            let scripted = Remote {
                buttons: std::mem::take(&mut self.tapped) | self.held,
                pointer: self.scripted_pointer,
                stick: self.scripted_stick,
                shake: std::mem::take(&mut self.tapped_shake),
                ..Remote::default()
            };
            // (So do fingers: there are none on another program's window, and a script's are part of
            // it.)
            let fingers = self.by_finger();
            let scripted = Remote { pointer: scripted.pointer.or(self.finger.at), ..join(scripted, fingers) };
            return vr.map_or(scripted, |vr| join(scripted, vr));
        }
        if !self.focused {
            // In the headset with another window in front: the gamepads play, and the mouse,
            // which may yet pass over the window, does not point.
            self.desk.cursor = None;
        }
        let pad = self.read_pad(true);
        let felt = self.feel.read(self.motion.as_ref(), dt);
        // The remote's sounds come from the grips of the gamepad in the player's hands, where they
        // can play them; and the thumb drawn across its trackpad, or the pointer gliding on after
        // it, ticks under the thumb, where there are haptics (a Steam Controller has both).
        pad_speaker::set_wanted(self.settings.pad_speaker);
        #[cfg(not(test))]
        if let Some(Pads { others: Others::Sdl(sdl), .. }) = self.pads.as_ref() {
            let name = self.tracker.pad_name().filter(|_| self.tracker.on_gamepad() && !self.real_leads());
            sdl.in_hand(name, if self.settings.touchpad_pointer { felt.travel } else { 0.0 });
        }
        let mut remote = map_picking(&self.settings, &self.desk, pad.as_ref(), self.picking);
        remote = join(remote, self.by_finger());
        if self.power_up_bar_pressed(pad.as_ref()) {
            POWER_UP_BAR_PRESSES.fetch_add(1, Ordering::Relaxed);
        }
        remote.buttons |= std::mem::take(&mut self.tapped) | self.held;
        if let (RightStick::Camera, Some(pad)) = (self.settings.right_stick, pad.as_ref()) {
            remote.buttons |= camera::stick_buttons(pad.stick(false));
        }
        remote.shake |= std::mem::take(&mut self.tapped_shake) || felt.shake && self.settings.motion_shake;
        // The mouse's taps are the second player's to use up, if that player's remote is
        // being read at all.
        if self.settings.co_star == CoStar::Mouse && std::mem::take(&mut self.second.read) {
            self.desk.clear_key_taps();
        } else {
            self.desk.clear_taps();
        }
        remote.pointer = self.point(pad.as_ref(), felt, dt);
        self.pointer_put = remote.pointer;
        remote.lean = felt.up.filter(|_| self.settings.motion_tilt).map(motion::lean);
        if let Some(real) = real {
            self.with_real(&mut remote, real);
            self.update_rumble();
        }
        vr.map_or(remote, |vr| join(remote, vr))
    }

    /// The power-up bar's control went down since the last sample.
    fn power_up_bar_pressed(&mut self, pad: Option<&Pad>) -> bool {
        let down = action_pushed(&self.settings, &self.desk, pad, Action::PowerUpBar);
        !std::mem::replace(&mut self.power_up_bar_down, down) && down
    }

    /// Where the remote points: at the mouse's cursor, or where the gamepad has moved the
    /// pointer to: by its right stick, and by turning it and drawing on its touchpad if it has
    /// them and the settings allow. With the automatic setting it is whichever of the two moved
    /// last, and the gamepad takes the pointer over from where the cursor had it. Played on a gamepad with the
    /// mouse not over the picture, the pointer is the stick's from the start (in the middle),
    /// so the game's menus, which are worked by pointing, have a pointer to work them with.
    ///
    /// While the mouse is the second player's, the first player's pointer is the stick's, or
    /// moved by the [`POINTER_KEYS`].
    fn point(&mut self, pad: Option<&Pad>, felt: Felt, dt: f32) -> Option<[f32; 2]> {
        if camera::dragging() {
            return self.pointer_put;
        }
        let mouse_is_second = self.settings.co_star == CoStar::Mouse;
        let right_is_camera = self.settings.right_stick == RightStick::Camera;
        let mouse = self.desk.cursor.filter(|c| !mouse_is_second && c.iter().all(|v| (-1.0..=1.0).contains(v)));
        let keys = if mouse_is_second { self.pointer_keys() } else { [0.0, 0.0] };
        let speed = match pad.map(|p| p.stick(false)) {
            Some(stick) if keys == [0.0, 0.0] && !right_is_camera => stick_pointer_speed(stick, self.settings.pointer_deadzone, self.aspect),
            _ => stick_pointer_speed(keys, 0.0, self.aspect),
        };
        let speed = if self.settings.invert_pointer { [speed[0], -speed[1]] } else { speed };
        let pushed = !right_is_camera
            && pad.is_some_and(|p| {
                let [x, y] = p.stick(false);
                x * x + y * y > STICK_TAKES_POINTER * STICK_TAKES_POINTER
            });
        let moved_by_pad = self.moved_by_pad(felt);
        // An explicit binding replaces the old unassigned right-stick click shortcut.
        // Keep the shortcut for existing layouts, including those that give R3 to fast-forward.
        let center = Action::CenterPointer;
        let by_pad = pad.is_some_and(|p| {
            if self.settings.gamepad.shown(center).is_none() {
                p.button(PadButton::RightThumb) && !self.bound(GamepadBind::Button(PadButton::RightThumb))
            } else {
                self.settings.gamepad.both(center).into_iter().flatten()
                    .any(|b| gamepad_value(p, Some(b), &self.settings) >= self.settings.trigger_threshold)
            }
        });
        let by_key = self.settings.keyboard.both(center).into_iter().flatten().any(|b| {
            let reserved = menu_pick() && matches!(b, InputBind::Mouse(MouseButton::Left | MouseButton::Right));
            !reserved && keyboard_value(&self.desk, Some(b), !mouse_is_second) > 0.5
        });
        let recenter = by_pad || by_key;
        let pushed = pushed || moved_by_pad.1 || recenter;
        let far = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) > CURSOR_MOVED;
        let moved = match (self.desk.cursor, self.cursor_seen) {
            (Some(now), Some(before)) => far(now, before),
            (now, before) => now.is_some() != before.is_some(),
        };
        if moved || self.cursor_seen.is_none() {
            self.cursor_seen = self.desk.cursor;
        }
        // (The second player's mouse moving is not the first player's pointer moving.)
        self.pointer_moved = pushed || moved && !mouse_is_second;
        let stick = match self.settings.pointer_source {
            _ if mouse_is_second => true,
            PointerSource::Mouse => false,
            PointerSource::RightStick => true,
            PointerSource::Auto => {
                if pushed && self.pointing == Pointing::Mouse {
                    self.pointing = Pointing::Stick;
                    if let Some(at) = mouse {
                        self.stick_pointer = at;
                    }
                } else if moved && !pushed && mouse.is_some() {
                    self.pointing = Pointing::Mouse;
                } else if mouse.is_none() && matches!(self.tracker.device(), Device::Gamepad(_)) {
                    self.pointing = Pointing::Stick;
                }
                self.pointing == Pointing::Stick
            }
        };
        if !stick {
            aim::rest();
            return mouse;
        }
        let s = self.settings.pointer_sensitivity * dt;
        let by = moved_by_pad.0;
        self.stick_pointer[0] = (self.stick_pointer[0] + speed[0] * s + by[0]).clamp(-1.0, 1.0);
        self.stick_pointer[1] = (self.stick_pointer[1] + speed[1] * s + by[1]).clamp(-1.0, 1.0);
        if recenter {
            self.stick_pointer = [0.0, 0.0];
        }
        self.stick_pointer = aim::draw(self.stick_pointer, speed == [0.0, 0.0], moved_by_pad.1, dt);
        Some(self.stick_pointer)
    }

    /// Whether the middle button, going `down` or up, is the camera's: pressed while the free camera takes turns it
    /// turns the camera with the mouse and the press does not reach the bindings, and let go without much
    /// movement it counts as a tap of the button's own binding.
    fn turns_camera(&mut self, down: bool) -> bool {
        let i = mouse_index(MouseButton::Middle);
        if down {
            if !camera::is_live() || self.menu_open || !self.focused || self.settings.co_star == CoStar::Mouse {
                return false;
            }
            camera::begin();
            return true;
        }
        if !camera::dragging() {
            return false;
        }
        self.desk.tapped_mouse[i] = camera::end();
        true
    }

    /// Where the [`POINTER_KEYS`] held push the first player's pointer, as a stick (x right, y
    /// up, at most one long); a key bound to an action, or to fast-forward, does not push it.
    fn pointer_keys(&self) -> [f32; 2] {
        let free = |key: Key| {
            let bind = InputBind::Key(key);
            self.settings.keyboard.user_of(bind).is_none() && self.settings.fast_forward_key.0 != Some(bind)
        };
        let [up, down, left, right] = POINTER_KEYS.map(|key| (self.desk.key(key) && free(key)) as i8 as f32);
        let (x, y) = (right - left, up - down);
        let len = (x * x + y * y).sqrt();
        if len == 0.0 { [0.0, 0.0] } else { [x / len, y / len] }
    }

    /// How far the gamepad's turning and touchpad move the pointer this read, as the settings
    /// allow them to, and whether either was moved on purpose.
    fn moved_by_pad(&self, felt: Felt) -> ([f32; 2], bool) {
        let mut by = [0.0, 0.0];
        if self.settings.motion_pointer {
            by = [felt.turn[0] * self.settings.motion_speed, felt.turn[1] * self.settings.motion_speed];
        }
        if self.settings.touchpad_pointer {
            by = [by[0] + felt.drag[0], by[1] + felt.drag[1]];
        }
        (by, self.settings.motion_pointer && felt.turned || self.settings.touchpad_pointer && felt.drew)
    }

    /// The second player's remote (no Nunchuk), or `None` while there is no second player: the
    /// setting is off, or its gamepad is not connected. Read after [`Host::sample`], which
    /// reads the gamepads. While a menu of the PC port's is open or the window is not in front
    /// the remote is still there and does nothing (the mouse's pointing away from the screen,
    /// the gamepad's pointer staying where it was).
    fn sample_second(&mut self) -> Option<Remote> {
        let now = Instant::now();
        let dt = self.second.last_sample.map_or(0.0, |t| (now - t).as_secs_f32().min(0.1));
        self.second.last_sample = Some(now);
        self.second.read = true;
        if self.second.scripted {
            return Some(Remote { buttons: self.second.held, pointer: self.second.scripted_pointer, ..Remote::default() });
        }
        if self.scripted_only {
            return None;
        }
        let quiet = self.menu_open || !self.pads_count();
        match self.settings.co_star {
            CoStar::Off => None,
            CoStar::Mouse => {
                let remote = if quiet || !self.focused { Remote::default() } else { mouse_remote(&self.desk) };
                self.desk.tapped_mouse = [false; 5];
                Some(remote)
            }
            // A headset's controllers count whatever window has the focus, as they do for the
            // first player: the second player is in the headset, not at the desk.
            CoStar::Headset => {
                let (hands, _) = self.second.hands?;
                if self.menu_open {
                    return Some(Remote::default());
                }
                Some(Remote { buttons: hands.buttons & (button::A | button::B), pointer: hands.pointer, shake: hands.shake, ..Remote::default() })
            }
            // The second real remote, as on the console: it points, its A and B, and its own
            // shake. (No second player while it is not there.)
            CoStar::WiiRemote => {
                let real = self.real(1)?;
                if quiet {
                    return Some(Remote::default());
                }
                Some(Remote { buttons: real.buttons & (button::A | button::B), pointer: real.pointer, real: Some(real.real), ..Remote::default() })
            }
            CoStar::Gamepad => {
                let still = Remote { pointer: Some(self.second.stick_pointer), ..Remote::default() };
                let Some(pad) = self.second.pad else { return self.second.pad_seen.map(|_| still) };
                if quiet {
                    self.second.feel.forget();
                    return Some(still);
                }
                let felt = self.second.feel.read(self.second.motion.as_ref(), dt);
                let (by, _) = self.moved_by_pad(felt);
                // Either stick points: the one pushed further.
                let (left, right) = (pad.stick(true), pad.stick(false));
                let len = |v: [f32; 2]| v[0] * v[0] + v[1] * v[1];
                let speed = stick_pointer_speed(if len(left) >= len(right) { left } else { right }, self.settings.pointer_deadzone, self.aspect);
                let speed = if self.settings.invert_pointer { [speed[0], -speed[1]] } else { speed };
                let s = self.settings.pointer_sensitivity * dt;
                let at = &mut self.second.stick_pointer;
                *at = [(at[0] + speed[0] * s + by[0]).clamp(-1.0, 1.0), (at[1] + speed[1] * s + by[1]).clamp(-1.0, 1.0)];
                if pad.button(PadButton::LeftThumb) || pad.button(PadButton::RightThumb) {
                    *at = [0.0, 0.0];
                }
                let (buttons, shake) = second_pad_buttons(&pad, self.settings.trigger_threshold);
                let shake = shake || felt.shake && self.settings.motion_shake;
                Some(Remote { buttons, pointer: Some(*at), shake, ..Remote::default() })
            }
        }
    }

    /// How hard the gamepads shake now, 0 (not at all) to 1: at the strength of the settings
    /// while the game runs the remote's motor, unless the settings switch it off, a menu of the
    /// PC port's is open or the window is behind another.
    fn rumble_level(&self) -> f32 {
        self.level_for(self.rumbling)
    }

    /// How hard the second player's gamepad shakes: as [`Host::rumble_level`], while the game
    /// runs the second remote's motor.
    fn second_rumble_level(&self) -> f32 {
        self.level_for(self.rumbling_second)
    }

    fn level_for(&self, rumbling: bool) -> f32 {
        if rumbling && self.settings.rumble && self.pads_count() && !self.menu_open { self.settings.rumble_strength } else { 0.0 }
    }

    /// Whether the gamepads (and the real remotes) are the player's to play with now: while the
    /// window is in front, or while the player is in the headset (whose runtime's window, or
    /// another, may be in front: issue 57).
    fn pads_count(&self) -> bool {
        self.focused || self.headset
    }

    /// Brings the gamepads' motors to [`Host::rumble_level`], and the second player's gamepad's
    /// to [`Host::second_rumble_level`].
    fn update_rumble(&mut self) {
        #[cfg(not(test))]
        {
            let level = self.rumble_level();
            let second_level = self.second_rumble_level();
            let second = self.second.pad_name.as_ref().map(|(name, _)| (name.as_str(), second_level));
            if let Some(pads) = self.pads.as_mut() {
                #[cfg(windows)]
                pads.xinput.rumble(level, second.and_then(|(name, level)| xinput::slot_of(name).map(|slot| (slot, level))));
                if let Others::Sdl(sdl) = &mut pads.others {
                    sdl.rumble(level, second);
                }
            }
            // A real remote's motor is on or off. The first player's runs while that remote is in
            // the player's hand: one left lying on the desk does not rattle there.
            if let Some(remotes) = self.remotes.as_ref() {
                remotes.motor(0, level > 0.0 && self.real_in_hand);
                remotes.motor(1, second_level > 0.0 && self.settings.co_star == CoStar::WiiRemote);
            }
        }
    }

    fn nav(&mut self) -> Nav {
        if !self.pads_count() || self.scripted_only {
            return Nav::default();
        }
        let key = |k: Key| self.desk.key(k);
        let nav = Nav {
            up: key(Key::ArrowUp),
            down: key(Key::ArrowDown),
            left: key(Key::ArrowLeft),
            right: key(Key::ArrowRight),
            accept: key(Key::Enter) || key(Key::NumpadEnter) || key(Key::Space),
            back: key(Key::Escape) || key(Key::Backspace),
            both_sticks: false,
            menu: false,
        };
        nav.or(self.pad_nav())
    }

    /// See [`pad_nav`].
    fn pad_nav(&mut self) -> Nav {
        if !self.pads_count() || self.scripted_only {
            return Nav::default();
        }
        let mut nav = self.read_pad(false).map_or(Nav::default(), |pad| {
            let stick = deadzone([pad.axis(PadAxis::LeftStickX), pad.axis(PadAxis::LeftStickY)], self.settings.stick_deadzone);
            Nav::from_stick(stick).or(Nav {
                up: pad.button(PadButton::DPadUp),
                down: pad.button(PadButton::DPadDown),
                left: pad.button(PadButton::DPadLeft),
                right: pad.button(PadButton::DPadRight),
                accept: pad.button(PadButton::South),
                back: pad.button(PadButton::East),
                both_sticks: pad.button(PadButton::LeftThumb) && pad.button(PadButton::RightThumb),
                menu: pad.button(PadButton::Select) && !self.bound(GamepadBind::Button(PadButton::Select)),
            })
        });
        // A real Wii Remote works the menus as it does the console's: its + Control Pad (and
        // the Nunchuk's stick), A and B. Its Home button, held as both sticks are, opens the
        // settings menu. (The menus are polled before the game first reads its controller:
        // the remotes are looked for from here on too.)
        #[cfg(not(test))]
        let _ = self.remotes();
        if let Some((buttons, stick)) = self.real_held(0) {
            let held = |button: u32| buttons & button != 0;
            nav = nav.or(Nav::from_stick(stick.unwrap_or([0.0, 0.0]))).or(Nav {
                up: held(button::UP),
                down: held(button::DOWN),
                left: held(button::LEFT),
                right: held(button::RIGHT),
                accept: held(button::A),
                back: held(button::B),
                both_sticks: held(button::HOME),
                menu: false,
            });
        }
        nav
    }

    /// The gamepad input is bound: to an action, or to fast-forward.
    fn bound(&self, bind: GamepadBind) -> bool {
        self.settings.gamepad.user_of(bind).is_some() || self.settings.fast_forward_button.0 == Some(bind)
    }

    /// The game has started to hold still, or goes on again (a menu of the PC port's, the
    /// window behind another): the game reads nothing meanwhile, so nothing of before or of
    /// meanwhile may reach it afterwards. The keys and mouse buttons tapped are dropped, and
    /// so are the finger last seen on a touchpad and the time of the last read, so the first
    /// read afterwards neither drags the pointer from where a finger was nor counts the hold
    /// as time the gamepad turned; nor does a shake or a turn the pads made meanwhile.
    /// (Scripted taps stay: a scripted run never holds.)
    fn hold_changed(&mut self) {
        self.desk.clear_taps();
        #[cfg(not(test))]
        if let Some(Pads { others: Others::Sdl(sdl), .. }) = self.pads.as_ref() {
            sdl.forget_motion();
        }
        self.feel.forget();
        self.second.feel.forget();
        self.last_sample = None;
        self.second.last_sample = None;
    }

    /// See [`menu_read`].
    fn menu_read(&mut self) {
        if self.menu_open {
            self.desk.clear_taps();
        }
    }

    /// See [`touch_wanted`].
    fn touch_wanted(&self) -> bool {
        match self.settings.touch_controls {
            TouchControls::On => true,
            TouchControls::Off => false,
            TouchControls::Auto => !self.tracker.gamepad_leads() && !self.real_leads(),
        }
    }

    /// The buttons the prompts show now: the setting's, or with the automatic setting those of
    /// the device in use.
    fn prompts(&self) -> Prompts {
        // Played on a real Wii Remote, the game's own pictures are the right ones.
        if self.settings.prompts == PromptStyle::Auto && self.real_leads() {
            return Prompts::Wii;
        }
        // On a touch screen's controls likewise: they show the same pictures.
        if self.settings.prompts == PromptStyle::Auto && self.fingers_shown && !self.tracker.on_gamepad() {
            return Prompts::Wii;
        }
        self.settings.prompts.shown(self.tracker.device())
    }

    /// The buttons the prompts show for the second player, `None` while there is none (see
    /// [`second_prompts`]).
    fn second_prompts(&self) -> Option<Prompts> {
        let style = self.settings.prompts;
        Some(match self.settings.co_star {
            CoStar::Off => return None,
            _ if style == PromptStyle::Wii => Prompts::Wii,
            CoStar::Mouse => Prompts::KeyboardMouse,
            CoStar::Gamepad => match style {
                // The setting names the make of pad whose pictures are shown.
                PromptStyle::Xbox | PromptStyle::PlayStation | PromptStyle::Switch | PromptStyle::Steam => style.shown(Device::Gamepad(PadKind::Xbox)),
                _ => Prompts::Gamepad(self.second.kind.unwrap_or_else(|| self.tracker.pad_kind())),
            },
            CoStar::Headset => Prompts::Vr(self.second.hands.map_or_else(VrPad::default, |(_, kind)| kind)),
            CoStar::WiiRemote => Prompts::Wii,
        })
    }

    /// Every key and mouse button held now (or tapped since the game last read them).
    fn held(&self) -> Vec<InputBind> {
        if !self.focused || self.scripted_only {
            return Vec::new();
        }
        let keys = Key::ALL.iter().filter(|&&k| self.desk.key(k)).map(|&k| InputBind::Key(k));
        let mouse = MouseButton::ALL.iter().filter(|&&b| self.desk.mouse(b)).map(|&b| InputBind::Mouse(b));
        keys.chain(mouse).collect()
    }
}

/// What is said when SDL is not there: what the gamepads read through gilrs lack.
#[cfg(all(windows, not(test)))]
const WITHOUT_SDL: &str = "PlayStation and Switch pads are read without their motion, touchpad and vibration";
#[cfg(all(target_os = "macos", not(test)))]
const WITHOUT_SDL: &str = "gamepads are read without their motion, touchpad and vibration";

/// The gamepads that are read: on Windows XInput's, and the others (every one, on macOS)
/// through SDL if its library is there, else through gilrs (which cannot read their motion
/// sensors, touchpads or motors); on Linux all of them through SDL, and none without it.
#[cfg(not(test))]
struct Pads {
    #[cfg(windows)]
    xinput: xinput::Gamepads,
    others: Others,
}

#[cfg(not(test))]
enum Others {
    Sdl(sdl::Sdl),
    #[cfg(any(windows, target_os = "macos"))]
    Gilrs(Box<other::Others>),
    /// Linux without SDL.
    #[cfg(not(any(windows, target_os = "macos")))]
    None,
}

#[cfg(not(test))]
impl Others {
    /// What reads the gamepads where SDL will not, for the reason `why` (which the log gets).
    fn without_sdl(why: &str) -> Others {
        // (Lost where the log cannot be written, which is not to end the game.)
        #[cfg(any(windows, target_os = "macos"))]
        {
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("[input] {why}: {WITHOUT_SDL}\n"));
            Others::Gilrs(Box::new(other::Others::new()))
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("[input] {why}: no gamepad is read\n"));
            Others::None
        }
    }
}

#[cfg(not(test))]
impl Pads {
    fn new() -> Pads {
        let others = match sdl::Sdl::new() {
            Ok(sdl) => Others::Sdl(sdl),
            Err(why) => Others::without_sdl(&why),
        };
        Pads {
            #[cfg(windows)]
            xinput: xinput::Gamepads::new(),
            others,
        }
    }
}

/// Two ways of playing at once: buttons and shakes from either, the stick pushed further, and
/// the headset's controller pointing when it points at the screen (it switches by itself).
fn join(desk: Remote, vr: Remote) -> Remote {
    Remote {
        buttons: desk.buttons | vr.buttons,
        stick: further(desk.stick, vr.stick),
        pointer: vr.pointer.or(desk.pointer),
        shake: desk.shake || vr.shake,
        // The hand's, played in a headset: a gamepad left lying beside it leans the same way
        // all the while.
        lean: vr.lean.or(desk.lean),
        real: desk.real,
    }
}

/// Of two sticks, the one pushed further.
fn further(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    if a[0] * a[0] + a[1] * a[1] >= b[0] * b[0] + b[1] * b[1] { a } else { b }
}

static HOST: Mutex<Option<Host>> = Mutex::new(None);

fn with_host<R>(f: impl FnOnce(&mut Host) -> R) -> R {
    let mut host = HOST.lock().unwrap_or_else(|e| e.into_inner());
    f(host.get_or_insert_with(Host::new))
}

/// Uses these bindings and options from now on.
pub fn configure(settings: InputSettings) {
    with_host(|h| {
        h.settings = settings;
        h.update_rumble();
    });
}

/// A key went down or up.
pub fn key(key: Key, down: bool) {
    with_host(|h| {
        if h.typing && down {
            return;
        }
        h.desk.keys[key as usize] = down;
        if down {
            h.desk.tapped_keys[key as usize] = true;
        }
    });
}

/// The chat box has the keyboard, or lets it go: what is held comes off at once, and no key goes
/// down for the game until it is let go. The mouse and the gamepads are not affected.
pub fn typing(on: bool) {
    with_host(|h| {
        if on && !h.typing {
            h.desk.keys.fill(false);
            h.desk.clear_key_taps();
        }
        h.typing = on;
    });
}

/// Whether `key` is one of the keys bound to `action`.
pub fn key_is(action: Action, key: Key) -> bool {
    with_host(|h| h.settings.keyboard.both(action).contains(&Some(InputBind::Key(key))))
}

/// Whether any input bound to `action` is held now: false while the window is not in front.
pub fn action_held(action: Action) -> bool {
    if action == Action::PlayerList && PLAYERS_BY_TOUCH.load(Ordering::Relaxed) {
        return true;
    }
    with_host(|h| {
        let pad = if h.focused { h.read_pad(false) } else { None };
        h.focused && action_pushed(&h.settings, &h.desk, pad.as_ref(), action)
    })
}

/// A mouse button went down or up.
pub fn mouse_button(button: MouseButton, down: bool) {
    with_host(|h| {
        if button == MouseButton::Middle && h.turns_camera(down) {
            return;
        }
        let i = mouse_index(button);
        h.desk.mouse[i] = down;
        if down {
            h.desk.tapped_mouse[i] = true;
        }
    });
}

/// The cursor moved: picture coordinates (x right, y down, -1 to 1 across the picture), or
/// `None` when it left the window.
pub fn cursor(position: Option<[f32; 2]>) {
    with_host(|h| h.desk.cursor = position);
}

/// The window gained or lost the keyboard focus. Losing it releases every key and button.
pub fn focus(focused: bool) {
    #[cfg(all(windows, not(test)))]
    injected::set_focused(focused);
    with_host(|h| {
        h.focused = focused;
        if !focused {
            camera::end();
            h.desk.release_all();
            (h.fingers, h.finger.tap) = (touch::Held::default(), None);
        }
        h.update_rumble();
    });
}

/// Whether the player is in a running headset session with the headset's focus (not in the
/// runtime's own menu, the headset not taken off): the gamepads count then whatever window is
/// in front, as the headset's controllers do. The keyboard and mouse still go by [`focus`].
pub fn headset(active: bool) {
    with_host(|h| {
        if h.headset != active {
            h.headset = active;
            h.update_rumble();
        }
    });
}

/// Presses `buttons` ([`button`]) for the next sample, whatever the player holds (for
/// scripted test runs).
pub fn tap(buttons: u32) {
    with_host(|h| h.tapped |= buttons);
}

/// Shakes the remote once (the spin) at the next sample, whatever the player does (for scripted test runs).
pub fn tap_shake() {
    with_host(|h| h.tapped_shake = true);
}

/// Holds exactly `buttons` ([`button`]) from now on, on top of taps, until the next call (`0` lets go).
pub fn hold(buttons: u32) {
    with_host(|h| h.held = buttons);
}

/// From now on the remote only does what [`tap`] and [`point`] say: keys, mouse, gamepads and
/// the player's pointer are ignored, so a scripted run plays out the same wherever the mouse is.
pub fn scripted_only() {
    with_host(|h| h.scripted_only = true);
}

/// Points the remote at `position` (picture coordinates, as for [`cursor`]) in a scripted run,
/// or away from the screen with `None`.
pub fn point(position: Option<[f32; 2]>) {
    with_host(|h| h.scripted_pointer = position);
}

/// Holds the Nunchuk stick at `position` (x right, y up, kept within the unit circle) in a
/// scripted run; `[0, 0]` lets go.
pub fn stick(position: [f32; 2]) {
    with_host(|h| h.scripted_stick = clamp_unit(position));
}

/// Turns the gamepads' rumble on or off (the Wii Remote's motor).
pub fn rumble(on: bool) {
    with_host(|h| {
        h.rumbling = on;
        h.update_rumble();
    });
}

/// Turns the second player's gamepad's rumble on or off (the second Wii Remote's motor).
pub fn rumble_second(on: bool) {
    with_host(|h| {
        h.rumbling_second = on;
        h.update_rumble();
    });
}

/// Stops every gamepad's motor, and waits until the order has been given: for the moment
/// before the program exits, as a pad read through SDL goes on shaking when the order to stop
/// never reaches it.
pub fn stop_rumble() {
    with_host(|h| {
        (h.rumbling, h.rumbling_second) = (false, false);
        h.update_rumble();
        #[cfg(not(test))]
        if let Some(Pads { others: Others::Sdl(sdl), .. }) = h.pads.as_ref() {
            sdl.wait_for_orders();
        }
        #[cfg(not(test))]
        if let Some(remotes) = h.remotes.as_ref() {
            remotes.stop_motors();
        }
    });
}

/// Steam's own controls for a Steam Controller, kept out of the game while it runs (Windows, where
/// `injected.rs` says how; on the other systems none of these does anything).
pub mod steam {
    use std::path::Path;

    /// At the program's start: where the settings are, beside which it is noted that Steam has
    /// been told to use another layout. The launcher (`game` false) puts Steam back at once if a
    /// game that crashed or was killed left it changed; the game does a while after its window is
    /// there, if it has no use for the change itself.
    pub fn keep_note_in(folder: &Path, game: bool) {
        #[cfg(all(windows, not(test)))]
        super::injected::keep_note_in(folder, game);
        #[cfg(not(all(windows, not(test))))]
        let _ = (folder, game);
    }

    /// The game gave the screen a display mode of its own (`true`), or the desktop's back.
    pub fn display_mode_taken(taken: bool) {
        #[cfg(all(windows, not(test)))]
        super::injected::set_own_mode(taken);
        #[cfg(not(all(windows, not(test))))]
        let _ = taken;
    }

    /// The program ends and Steam is not told: Windows is shutting down, or the game starts again
    /// at once. [`give_back`] does nothing after it.
    pub fn leave_alone() {
        #[cfg(all(windows, not(test)))]
        super::injected::leave_alone();
    }

    /// The program ends: Steam has its desktop controls again. Called last, when nothing is left
    /// to do, as it takes a third of a second where Steam had been told (and three at most).
    pub fn give_back() {
        #[cfg(all(windows, not(test)))]
        super::injected::leaving();
    }
}

/// [`stop_rumble`] for the end after a crash, where the thread that crashed may hold the input
/// in use: then nothing is done, rather than waiting for ever.
pub fn stop_rumble_now() {
    let Ok(mut host) = HOST.try_lock() else { return };
    if let Some(h) = host.as_mut() {
        (h.rumbling, h.rumbling_second) = (false, false);
        h.update_rumble();
        #[cfg(not(test))]
        if let Some(Pads { others: Others::Sdl(sdl), .. }) = h.pads.as_ref() {
            sdl.wait_for_orders();
        }
        #[cfg(not(test))]
        if let Some(remotes) = h.remotes.as_ref() {
            remotes.stop_motors();
        }
    }
}

/// The game wants the remote's motor on (for the VR controller to rumble).
///
/// Whatever window has the focus: the player is in the headset, not at the desk. Not while the
/// settings switch vibration off or a menu of the PC port's is open.
pub fn rumbling() -> bool {
    with_host(|h| h.rumbling && h.settings.rumble && !h.menu_open)
}

/// What the fingers on a touch screen's controls hold now. What they press counts once, even if
/// it is let go again before the game reads it.
pub fn touch_held(held: touch::Held) {
    with_host(|h| {
        h.tapped |= held.buttons & !h.fingers.buttons;
        h.tapped_shake |= held.shake && !h.fingers.shake;
        if held != h.fingers {
            h.fingers = held;
            h.touched_by_finger();
        }
    });
}

/// Whether the touch screen's controls belong on the screen now: always or never as the settings
/// say, or while nothing else is played on. A gamepad that is connected counts from the start, so
/// they are not over the title screen until its first press; a finger brings them back.
pub fn touch_wanted() -> bool {
    with_host(|h| h.touch_wanted())
}

/// The touch screen's controls are shown: the prompts then show the remote's own buttons, as they
/// do.
pub fn touch_shown(shown: bool) {
    with_host(|h| h.fingers_shown = shown);
}

/// The game is played on the touch screen's controls.
pub fn played_by_touch() -> bool {
    with_host(|h| h.fingers_shown && !h.tracker.on_gamepad())
}

/// A finger landed on the picture, which the pointer goes to (`at` as in [`cursor`]).
pub fn touch_lands(at: [f32; 2]) {
    with_host(|h| {
        let now = h.now();
        h.desk.cursor = Some(at);
        h.finger.lands(at, now);
        h.touched_by_finger();
    });
}

/// It is drawn across the picture, and the pointer with it.
pub fn touch_drags(at: [f32; 2]) {
    with_host(|h| (h.desk.cursor, h.finger.at) = (Some(at), Some(at)));
}

/// It tapped: where there is something to choose (`chooses`) that is A, and where the game is
/// played B, which shoots a Star Bit there.
pub fn touch_taps(chooses: bool) {
    with_host(|h| h.finger.tap = Some((if chooses { button::A } else { button::B }, None)));
}

/// A finger pressed the power-up bar's control.
pub fn touch_power_up_bar() {
    POWER_UP_BAR_PRESSES.fetch_add(1, Ordering::Relaxed);
}

/// A finger opened the list of players, or it is to be closed.
pub fn touch_players(open: bool) {
    PLAYERS_BY_TOUCH.store(open, Ordering::Relaxed);
}

/// What the VR headset's controllers are doing now, as a remote and Nunchuk, played along
/// with everything else, and their kind; `None` when none is in use. They count as the device
/// played on as a gamepad does (see [`device::Tracker::hands`]).
pub fn vr(hands: Option<(Remote, VrPad)>) {
    with_host(|h| h.hands(hands));
}

/// VR's full dive: how fast the player turns, -1 (left) to 1 (right), from the headset's
/// controllers; read by the game's camera (an `f32`'s bits).
static VR_TURN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static VR_SNAPS: std::sync::Mutex<f32> = std::sync::Mutex::new(0.0);
static VR_VIEW: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(VR_THEATER);

/// The VR view in effect (see [`vr_view`]): none or the theater, immersive, full dive.
pub const VR_THEATER: u8 = 0;
pub const VR_IMMERSIVE: u8 = 1;
pub const VR_FULL_DIVE: u8 = 2;

/// VR's full dive: the smooth turn the controllers ask for now, in radians a second, right
/// positive (see [`vr_turning`]).
pub fn vr_turn(rate: f32) {
    VR_TURN.store(if rate.is_finite() { rate } else { 0.0 }.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// VR's full dive: how fast the player turns now, in radians a second, right positive.
pub fn vr_turning() -> f32 {
    f32::from_bits(VR_TURN.load(std::sync::atomic::Ordering::Relaxed))
}

/// VR's full dive: a snap turn by `angle` radians, right positive (see [`vr_snapped`]).
pub fn vr_snap(angle: f32) {
    *VR_SNAPS.lock().unwrap() += angle;
}

/// VR's full dive: the snap turns asked for since last asked, in radians, right positive.
pub fn vr_snapped() -> f32 {
    std::mem::take(&mut *VR_SNAPS.lock().unwrap())
}

/// VR: the game's units to the metre the player's head and hands move (an `f32`'s bits; see
/// [`set_vr_units_per_metre`]).
static VR_UNITS_PER_METRE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100f32.to_bits());

/// VR: the game's units to the metre the player's head and hands move in the view shown now:
/// life size, or full dive's at its world size.
pub fn set_vr_units_per_metre(units: f32) {
    if units.is_finite() && units > 0.0 {
        VR_UNITS_PER_METRE.store(units.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
}

/// VR: the game's units to the metre the player's head and hands move now (see
/// [`set_vr_units_per_metre`]).
pub fn vr_units_per_metre() -> f32 {
    f32::from_bits(VR_UNITS_PER_METRE.load(std::sync::atomic::Ordering::Relaxed))
}

/// The VR view now in effect, as the game is shown in the headset ([`VR_THEATER`] without one).
pub fn set_vr_view(view: u8) {
    VR_VIEW.store(view, std::sync::atomic::Ordering::Relaxed);
}

static IMMERSIVE_FOLLOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Store both settings together. The sign bit selects head-relative targeting
/// independently of camera smoothing, including at zero follow.
pub fn set_immersive_follow(amount: Option<f32>, aim: bool) {
    let bits = amount.filter(|v| v.is_finite()).map_or(u32::MAX, |v| {
        v.clamp(0.0, 1.0).copysign(if aim { -1.0 } else { 1.0 }).to_bits()
    });
    IMMERSIVE_FOLLOW.store(bits, std::sync::atomic::Ordering::Relaxed);
}

pub fn immersive_follow() -> Option<(f32, bool)> {
    let amount = f32::from_bits(IMMERSIVE_FOLLOW.load(std::sync::atomic::Ordering::Relaxed));
    amount.is_finite().then_some((amount.abs(), amount.is_sign_negative()))
}

static VR_HEAD: std::sync::Mutex<Option<([f32; 4], f32)>> = std::sync::Mutex::new(None);

/// VR: the head's turn now, as a quaternion (x, y, z, w) in the seat's space (-z ahead, y up),
/// and how wide the headset sees across from straight ahead (the tangent of the wider side's
/// half angle, both eyes together); `None` without a headset. Full dive turns the game's camera
/// by it, and widens its view to it.
pub fn set_vr_head(head: Option<([f32; 4], f32)>) {
    *VR_HEAD.lock().unwrap() = head;
}

/// VR: the head's turn and the headset's width now (see [`set_vr_head`]).
pub fn vr_head() -> Option<([f32; 4], f32)> {
    *VR_HEAD.lock().unwrap()
}

/// One hand held in VR: where it is from the head, in metres, and its turn as a quaternion (x, y,
/// z, w), both in the seat's space (see [`set_vr_head`]).
pub type VrHand = ([f32; 3], [f32; 4]);

static VR_HANDS: std::sync::Mutex<[Option<VrHand>; 2]> = std::sync::Mutex::new([None, None]);

/// VR: the left and right hands now (each `None` while it is not seen). Full dive puts Mario's
/// gloves on them.
pub fn set_vr_hands(hands: [Option<VrHand>; 2]) {
    *VR_HANDS.lock().unwrap() = hands;
}

/// VR: the left and right hands now (see [`set_vr_hands`]).
pub fn vr_hands() -> [Option<VrHand>; 2] {
    *VR_HANDS.lock().unwrap()
}

static VR_WORLD_MAP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The game is on a world map now (where a galaxy is picked): immersive and full dive show it in
/// the theater, from Starship Mario's helm.
pub fn set_vr_world_map(on: bool) {
    VR_WORLD_MAP.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The game is on a world map now (see [`set_vr_world_map`]).
pub fn vr_world_map() -> bool {
    VR_WORLD_MAP.load(std::sync::atomic::Ordering::Relaxed)
}

static VR_THIRD_PERSON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// VR's full dive: the window shows the game's own camera (third person) rather than what the
/// headset sees (`sb4_settings::VrSettings::two_players`).
pub fn set_vr_third_person(on: bool) {
    VR_THIRD_PERSON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The window shows the game's own camera in full dive (see [`set_vr_third_person`]).
pub fn vr_third_person() -> bool {
    VR_THIRD_PERSON.load(std::sync::atomic::Ordering::Relaxed)
}

static VR_AIMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The game's pointer aims at the world now (play, pull stars, star bits), not at a menu: VR's
/// views all round point the right hand in 3D then.
pub fn set_vr_aiming(on: bool) {
    VR_AIMING.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The game's pointer aims at the world now (see [`set_vr_aiming`]).
pub fn vr_aiming() -> bool {
    VR_AIMING.load(std::sync::atomic::Ordering::Relaxed)
}

static VR_AIM: std::sync::Mutex<(Option<([f32; 3], [f32; 3])>, Option<f32>)> = std::sync::Mutex::new((None, None));

/// VR, aiming at the world: the right hand's ray in the game's camera's space (where, in the
/// game's units, and which way, of length 1); `None` while it does not aim. The game finds where
/// it meets its world (see [`set_vr_aim_reach`]).
pub fn set_vr_aim(aim: Option<([f32; 3], [f32; 3])>) {
    VR_AIM.lock().unwrap().0 = aim;
}

/// The right hand's ray as VR last gave it (see [`set_vr_aim`]).
pub fn vr_aim() -> Option<([f32; 3], [f32; 3])> {
    VR_AIM.lock().unwrap().0
}

/// How far along the right hand's ray (metres) the game found its world (`None`: nothing on it).
pub fn set_vr_aim_reach(reach: Option<f32>) {
    VR_AIM.lock().unwrap().1 = reach;
}

/// How far along the right hand's ray the game last found its world (see [`set_vr_aim_reach`]).
pub fn vr_aim_reach() -> Option<f32> {
    VR_AIM.lock().unwrap().1
}

/// The VR view now in effect (see [`set_vr_view`]).
pub fn vr_view() -> u8 {
    VR_VIEW.load(std::sync::atomic::Ordering::Relaxed)
}

/// True when the mouse can drive the pointer, so the window should hide its own cursor over
/// the picture (the game draws one). Not while another window is in front: then the game draws
/// none, and the player would not see where the mouse is.
pub fn mouse_points() -> bool {
    with_host(|h| h.focused && (h.settings.pointer_source != PointerSource::RightStick || h.settings.co_star == CoStar::Mouse))
}

/// The game's picture is `aspect` times as wide as it is high: the stick moves the pointer as
/// fast down as across.
pub fn picture_shape(aspect: f32) {
    if aspect.is_finite() && aspect > 0.0 {
        with_host(|h| h.aspect = aspect);
    }
}

/// The device the player is using: the one touched last, a gamepad at the start if one is
/// connected (see [`device::Tracker`]).
pub fn device() -> Device {
    with_host(|h| h.tracker.device())
}

/// The buttons prompts should show now, by the prompt setting and the device in use.
pub fn prompts() -> Prompts {
    with_host(|h| h.prompts())
}

/// The name of the gamepad in use, or of the one used last; `None` with none connected.
pub fn pad_name() -> Option<String> {
    with_host(|h| h.tracker.pad_name().map(str::to_string))
}

/// The buttons prompts should show for the second player (the Co-Star Luma's), by the prompt
/// setting and what plays that player: the mouse's, the second gamepad's (or the make the
/// setting names), a headset's controllers'. `None` while there is no second player; the Wii's
/// own with the `wii` setting.
pub fn second_prompts() -> Option<Prompts> {
    with_host(|h| h.second_prompts())
}

/// The kind of the gamepad in use, or of the one used last.
pub fn pad_kind() -> PadKind {
    with_host(|h| h.tracker.pad_kind())
}

/// What the Controls page says of the real Wii Remotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteState {
    /// The settings do not have them read, or the game has not read its controller yet.
    Off,
    /// They cannot be read, and why.
    Unreadable(String),
    /// Each player's remote, where there is one (none: they are being looked for).
    Read([Option<wiimote::Info>; wiimote::REMOTES]),
}

/// What the real Wii Remotes are doing.
pub fn remote_state() -> RemoteState {
    #[cfg(not(test))]
    {
        // (Asked by the settings menu, which may be open while the game reads nothing: the
        // reading starts here too, so that switching it on shows at once what is found.)
        with_host(|h| match h.remotes() {
            None => RemoteState::Off,
            Some(remotes) => match remotes.problem() {
                Some(why) => RemoteState::Unreadable(why),
                None => RemoteState::Read(std::array::from_fn(|slot| remotes.info(slot))),
            },
        })
    }
    #[cfg(test)]
    {
        RemoteState::Off
    }
}

/// The battery of player `player`'s real Wii Remote (0 the first), 0 (empty) to 4 (full), and
/// whether the remote itself says it is low, while that player has one.
pub fn real_battery(player: usize) -> Option<(u8, bool)> {
    match remote_state() {
        RemoteState::Read(remotes) => remotes.get(player).copied().flatten().map(|info| (info.battery, info.battery_low)),
        _ => None,
    }
}

/// The remote and Nunchuk as the player is holding them now.
pub fn sample() -> Remote {
    with_host(Host::sample)
}

/// The second player's remote as it is held now (it has no Nunchuk), or `None` while there is
/// no second player (see [`CoStar`]). To be read after [`sample`].
pub fn sample_second() -> Option<Remote> {
    with_host(Host::sample_second)
}

/// In a scripted run, a second player whose remote points at `position` (as for [`point`]) from
/// now on, or away from the screen with `None`.
pub fn point_second(position: Option<[f32; 2]>) {
    with_host(|h| {
        h.second.scripted = true;
        h.second.scripted_pointer = position;
    });
}

/// In a scripted run, the second player leaves: there is no second remote from now on.
pub fn leave_second() {
    with_host(|h| h.second = Second::default());
}

/// In a scripted run, a second player holding exactly `buttons` ([`button`]) from now on.
pub fn hold_second(buttons: u32) {
    with_host(|h| {
        h.second.scripted = true;
        h.second.held = buttons;
    });
}

/// The keyboard and gamepads as a menu of the PC port's reads them: the arrow keys, Enter or
/// Space to choose and Esc or Backspace to go back; the gamepad's D-pad or left stick, A (or
/// Cross) and B (or Circle). Leaves what the game reads as it is. Nothing while the window is not
/// in front.
pub fn nav() -> Nav {
    with_host(Host::nav)
}

/// The same from the gamepads alone, for a page where the keyboard types.
pub fn pad_nav() -> Nav {
    with_host(Host::pad_nav)
}

/// The keys and mouse buttons held now, for a menu of the PC port's that shows or takes
/// bindings. None while the window is not in front.
pub fn held() -> Vec<InputBind> {
    with_host(|h| h.held())
}

/// The gamepads as they are now (all of them combined), for such a menu: `None` with none
/// connected, or while the window is not in front.
pub fn pad() -> Option<Pad> {
    with_host(|h| if h.pads_count() && !h.scripted_only { h.read_pad(false) } else { None })
}

/// The game has started to hold still or goes on again: see [`Host::hold_changed`].
pub fn hold_changed() {
    with_host(Host::hold_changed);
}

/// A menu of the PC port's has read the keys and mouse buttons for this poll (through
/// [`nav`] and [`held`]). While it is open the game reads none of them, so the taps it was
/// shown are used up here; else a quick press would read as held for as long as the menu
/// stays open, and would reach the game once it closed.
pub fn menu_read() {
    with_host(Host::menu_read);
}

/// How many times the power-up bar's control was pressed since this was last called. It is no
/// Wii Remote button, so the game's read leaves it out of the remote.
pub fn power_up_bar_presses() -> u32 {
    POWER_UP_BAR_PRESSES.swap(0, Ordering::Relaxed)
}

/// The bindings and options in use (see [`configure`]).
pub fn settings() -> InputSettings {
    with_host(|h| h.settings.clone())
}

/// The last [`sample`] as our buttons beside the game's pause menu hear it: whatever the player
/// plays on, with the bindings the game goes by.
pub fn sampled() -> Remote {
    with_host(|h| h.sampled)
}

/// Tells what our buttons beside the game's pause menu keep from the game.
pub fn beside_pause_menu(beside: Beside) {
    with_host(|h| h.beside = beside);
}

/// The bindings as the game's prompts show them: [`settings`], but while the game waits in a
/// menu and a moment after ([`set_menu_prompts`]) with the mouse's left button as A there and its
/// right one as B, and an action they are bound to otherwise shown by its other binding.
pub fn prompt_settings() -> InputSettings {
    let mut settings = settings();
    if menu_prompts() && settings.co_star != CoStar::Mouse {
        picking_bindings(&mut settings.keyboard);
    }
    settings
}

/// `keyboard` as it works while the game waits in a menu: the left button is A's and the right
/// one B's, and taken from what else they are bound to.
fn picking_bindings(keyboard: &mut sb4_settings::Bindings<InputBind>) {
    use sb4_settings::Slot;
    for action in Action::ALL {
        for slot in Slot::ALL {
            let bind = if slot == Slot::Main { keyboard.get(action) } else { keyboard.alt(action) };
            if bind == LEFT_CLICK || bind == RIGHT_CLICK {
                keyboard.set_slot(action, slot, None);
            }
        }
    }
    keyboard.set_slot(Action::A, Slot::Main, LEFT_CLICK);
    keyboard.set_slot(Action::B, Slot::Main, RIGHT_CLICK);
}

/// Opens or closes the game's ears: while a menu of the PC port's is open the game reads nothing
/// held, so working the menu never moves Mario.
pub fn menu_open(open: bool) {
    with_host(|h| {
        h.menu_open = open;
        if open {
            camera::end();
        }
        h.update_rumble();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_pause_buttons_keep_the_presses_that_work_them() {
        let pointer = Some([0.8, 0.5]);
        let pressed = Remote { buttons: button::A | button::RIGHT | button::B, stick: [0.9, 0.1], pointer, ..Remote::default() };
        let kept = |beside: Beside| {
            let mut remote = pressed;
            beside.keep_from_game(&mut remote);
            remote
        };
        assert_eq!(kept(Beside::Nothing), pressed);
        assert_eq!(kept(Beside::Right), Remote { buttons: button::A | button::B, pointer, ..Remote::default() });
        assert_eq!(kept(Beside::ByKeys), Remote { buttons: button::A | button::B, ..Remote::default() });
        assert_eq!(kept(Beside::On(None)), Remote { buttons: button::B, pointer, ..Remote::default() });
        assert_eq!(kept(Beside::On(Some([0.7, 0.3]))), Remote { buttons: button::B, pointer: Some([0.7, 0.3]), ..Remote::default() });
        let mut up = Remote { buttons: button::UP, stick: [0.1, 0.9], ..Remote::default() };
        Beside::Right.keep_from_game(&mut up);
        assert_eq!((up.buttons, up.stick), (button::UP, [0.1, 0.9]));
    }

    #[test]
    fn a_connected_gamepad_keeps_the_touch_controls_away_until_a_finger_lands() {
        let mut h = Host::new();
        h.test_now = Some(1.0);
        h.sample();
        h.fingers_shown = h.touch_wanted();
        assert!(h.fingers_shown, "nothing connected: the fingers are all there is");
        assert_eq!(h.prompts(), Prompts::Wii, "and the prompts are the remote's, as on the controls");
        h.test_pads = vec![plugged(PadKind::Xbox, Pad::default())];
        h.test_now = Some(1.1);
        h.sample();
        h.fingers_shown = h.touch_wanted();
        assert!(!h.fingers_shown, "a pad connected and not yet pressed");
        assert_eq!(h.prompts(), Prompts::Gamepad(PadKind::Xbox), "and the prompts are the pad's");
        h.tracker.finger(2.0);
        assert!(h.touch_wanted(), "a finger brings them back");
        h.settings.touch_controls = TouchControls::Off;
        assert!(!h.touch_wanted());
    }

    #[test]
    fn touch_controls_kept_on_show_the_remotes_prompts_beside_an_untouched_gamepad() {
        let mut h = Host::new();
        h.settings.touch_controls = TouchControls::On;
        h.test_pads = vec![plugged(PadKind::Xbox, Pad::default())];
        h.test_now = Some(1.0);
        h.sample();
        h.fingers_shown = h.touch_wanted();
        assert!(h.fingers_shown);
        assert_eq!(h.prompts(), Prompts::Wii, "the pictures on the screen's controls");
        let mut pressed = Pad::default();
        pressed.set_button(PadButton::South, true);
        h.test_pads = vec![plugged(PadKind::Xbox, pressed)];
        h.test_now = Some(2.0);
        h.sample();
        assert_eq!(h.prompts(), Prompts::Gamepad(PadKind::Xbox), "the pad's, once it is played on");
    }

    #[test]
    fn a_finger_plays_through_the_controls_on_the_screen() {
        let mut h = Host::new();
        h.fingers = touch::Held { buttons: button::Z, stick: [0.0, 1.0], shake: true };
        let remote = h.sample();
        assert_eq!((remote.buttons, remote.stick, remote.shake), (button::Z, [0.0, 1.0], true));
        // Not while the settings menu is open.
        h.menu_open = true;
        assert_eq!(h.sample(), Remote::default());
    }

    #[test]
    fn a_tap_on_the_picture_is_heard_once_the_pointer_is_there() {
        // In a menu: a few reads at the place first, then A for a few, then let go.
        let mut finger = OnPicture::default();
        finger.lands([0.0; 2], 1.0);
        finger.tap = Some((button::A, None));
        let read: Vec<u32> = (1..=12).map(|i| finger.read(1.0 + f64::from(i) / 60.0)).collect();
        let first = read.iter().position(|b| *b != 0).unwrap();
        let long = read.iter().filter(|b| **b == button::A).count();
        assert!((3..=4).contains(&first) && (3..=5).contains(&long), "{read:?}");
        assert!(read[first..first + long].iter().all(|b| *b == button::A) && read[first + long..].iter().all(|b| *b == 0), "{read:?}");
        // Where the game is played: at once, as the finger has been there for a while.
        let mut finger = OnPicture::default();
        finger.lands([0.0; 2], 1.0);
        assert_eq!((finger.read(1.02), finger.read(1.04)), (0, 0));
        finger.tap = Some((button::B, None));
        assert_eq!(finger.read(1.06), button::B);
        // The next finger lands: that press is over, and one not heard yet is not lost.
        finger.lands([0.0; 2], 1.07);
        assert_eq!(finger.read(1.08), 0);
        finger.tap = Some((button::B, None));
        finger.lands([0.0; 2], 1.09);
        assert_eq!((finger.read(1.1), finger.read(1.12)), (0, button::B));
    }

    #[test]
    fn a_click_held_as_a_menu_opens_or_closes_stays_what_it_was() {
        let mut h = Host::new();
        let left = mouse_index(MouseButton::Left);
        let buttons = |h: &Host| map_picking(&h.settings, &h.desk, None, h.picking).buttons;
        // Star bits shot (B) as a talk opens: B until it is let go, then A.
        (h.desk.mouse[left], h.desk.tapped_mouse[left]) = (true, true);
        h.settle_picks(false);
        assert_eq!(buttons(&h), button::B);
        h.desk.clear_taps();
        h.settle_picks(true);
        assert_eq!(buttons(&h), button::B, "still the press it was");
        h.desk.mouse[left] = false;
        h.settle_picks(true);
        (h.desk.mouse[left], h.desk.tapped_mouse[left]) = (true, true);
        h.settle_picks(true);
        assert_eq!(buttons(&h), button::A);
        // The click that closes it shoots nothing while it is held; the next one does, also one
        // let go and made again between two reads.
        h.desk.clear_taps();
        h.settle_picks(false);
        assert_eq!(buttons(&h), button::A);
        h.desk.tapped_mouse[left] = true;
        h.settle_picks(false);
        assert_eq!(buttons(&h), button::B);
    }

    #[test]
    fn buttons_named_as_a_back_ones_elsewhere_do_nothing_until_they_are_bound() {
        let all = |kind| {
            let mut pad = Pad::default();
            BACK_BUTTONS.iter().for_each(|&(b, _)| pad.set_button(b, true));
            plugged(kind, pad)
        };
        let mut h = Host::new();
        // A Joy-Con's rail, squeezed by the hand that holds it.
        h.test_pads = vec![all(PadKind::Switch)];
        let r = h.sample();
        assert_eq!((r.buttons, r.shake), (0, false));
        assert!(h.read_pad(false).unwrap().button(PadButton::RightPaddle1), "a menu that binds one sees it");
        h.settings.gamepad.set(Action::One, Some(GamepadBind::Button(PadButton::RightPaddle1)));
        assert_eq!(h.sample().buttons, button::ONE);
        // A DualSense Edge's two on the back do as a Steam Controller's upper ones; the two under
        // its sticks change its profile.
        h.settings = InputSettings::default();
        h.test_pads = vec![all(PadKind::PlayStation)];
        let r = h.sample();
        assert_eq!((r.buttons, r.shake), (button::A | button::Z, false));
        h.test_pads = vec![all(PadKind::Steam)];
        let r = h.sample();
        assert_eq!((r.buttons, r.shake), (button::A | button::Z | button::C, true));
    }

    #[test]
    fn in_a_menu_the_left_button_picks_and_does_not_go_back() {
        let s = InputSettings::default();
        let click = desk(&[], &[MouseButton::Left]);
        // In play it shoots star bits (B), as bound.
        assert_eq!(map_picking(&s, &click, None, [false; 2]).buttons, button::B);
        // In a menu, it is A and nothing else.
        assert_eq!(map_picking(&s, &click, None, [true; 2]).buttons, button::A);
        // The right button spins in play, and goes back (B) in a menu.
        let right = desk(&[], &[MouseButton::Right]);
        assert!(map_picking(&s, &right, None, [false; 2]).shake);
        let back = map_picking(&s, &right, None, [true; 2]);
        assert_eq!((back.buttons, back.shake), (button::B, false));
        // The keys keep their bindings: Space is A, Backspace is minus.
        assert_eq!(map_picking(&s, &desk(&[Key::Space], &[]), None, [true; 2]).buttons, button::A);
        assert_eq!(map_picking(&s, &desk(&[Key::Backspace], &[]), None, [true; 2]).buttons, button::MINUS);
    }

    #[test]
    fn in_a_menu_the_prompts_show_the_mouse_buttons_for_a_and_b() {
        let mut keyboard = InputSettings::default().keyboard;
        picking_bindings(&mut keyboard);
        assert_eq!(keyboard.shown(Action::A), LEFT_CLICK);
        assert_eq!(keyboard.shown(Action::B), RIGHT_CLICK);
        assert_eq!(keyboard.alt(Action::A), Some(InputBind::Key(Key::Enter)));
        // The spin is shown by its key, E.
        assert_eq!(keyboard.shown(Action::Shake), Some(InputBind::Key(Key::KeyE)));
    }

    #[test]
    fn two_gamepads_of_one_make_are_known_apart_while_they_stay_connected() {
        let mut names = PadNames::default();
        assert_eq!(names.name(7, "DualSense Wireless Controller"), "DualSense Wireless Controller");
        assert_eq!(names.name(9, "DualSense Wireless Controller"), "DualSense Wireless Controller (2)");
        assert_eq!(names.name(7, "DualSense Wireless Controller"), "DualSense Wireless Controller", "a gamepad keeps its name");
        // The first is pulled out: the second keeps its name, and the one that comes next has
        // the plain name again.
        names.keep(|id| id != 7);
        assert_eq!(names.name(9, "DualSense Wireless Controller"), "DualSense Wireless Controller (2)");
        assert_eq!(names.name(11, "DualSense Wireless Controller"), "DualSense Wireless Controller");
        assert_eq!(names.name(12, "Pro Controller"), "Pro Controller");
        assert_eq!(unique_name("Pad", |n| n == "Pad" || n == "Pad (2)"), "Pad (3)");
    }

    fn desk(keys: &[Key], mouse: &[MouseButton]) -> Desk {
        let mut d = Desk::default();
        for &k in keys {
            d.keys[k as usize] = true;
        }
        for &b in mouse {
            d.mouse[mouse_index(b)] = true;
        }
        d
    }

    #[test]
    fn default_keyboard_layout() {
        let s = InputSettings::default();
        let r = map(&s, &desk(&[Key::KeyW, Key::KeyD, Key::Space], &[MouseButton::Left, MouseButton::Right]), None);
        assert_eq!(r.buttons, button::A | button::B);
        assert!(r.shake);
        let d = std::f32::consts::FRAC_1_SQRT_2;
        assert!((r.stick[0] - d).abs() < 1e-6 && (r.stick[1] - d).abs() < 1e-6, "{:?}", r.stick);
        let r = map(&s, &desk(&[Key::KeyS, Key::ShiftLeft, Key::KeyC, Key::Escape], &[]), None);
        assert_eq!(r.stick, [0.0, -1.0]);
        // Escape pauses, as a PC player expects.
        assert_eq!(r.buttons, button::Z | button::C | button::PLUS);
        assert!(!r.shake);
        // The camera under the left hand.
        let r = map(&s, &desk(&[Key::KeyZ, Key::KeyR], &[]), None);
        assert_eq!(r.buttons, button::LEFT | button::UP);
    }

    #[test]
    fn an_alternate_binding_does_what_the_main_one_does() {
        let s = InputSettings::default();
        // The arrows move, Enter is A, E spins, Left Ctrl crouches.
        let r = map(&s, &desk(&[Key::ArrowUp, Key::ArrowLeft, Key::Enter, Key::KeyE, Key::ControlLeft], &[]), None);
        let d = std::f32::consts::FRAC_1_SQRT_2;
        assert!((r.stick[0] + d).abs() < 1e-6 && (r.stick[1] - d).abs() < 1e-6, "{:?}", r.stick);
        assert_eq!(r.buttons, button::A | button::Z);
        assert!(r.shake);
        // Both held are one press, and opposite directions from the two cancel as on one.
        let r = map(&s, &desk(&[Key::KeyW, Key::ArrowUp, Key::KeyA, Key::ArrowRight], &[]), None);
        assert_eq!(r.stick, [0.0, 1.0]);
        // On the gamepad: the right bumper is A, East is B, North spins.
        let mut pad = Pad::default();
        pad.set_button(PadButton::RightTrigger, true);
        pad.set_button(PadButton::East, true);
        let r = map(&s, &Desk::default(), Some(&pad));
        assert_eq!((r.buttons, r.shake), (button::A | button::B, false));
        pad.set_button(PadButton::North, true);
        assert!(map(&s, &Desk::default(), Some(&pad)).shake);
        // Cleared, an alternate does nothing.
        let mut s = s;
        s.gamepad.set_slot(Action::A, sb4_settings::Slot::Alt, None);
        assert_eq!(map(&s, &Desk::default(), Some(&pad)).buttons, button::B);
    }

    #[test]
    fn the_buttons_on_the_back_jump_spin_crouch_and_turn_the_camera_until_they_are_bound() {
        let s = InputSettings::default();
        let held = |buttons: &[PadButton]| {
            let mut pad = Pad::default();
            buttons.iter().for_each(|&b| pad.set_button(b, true));
            pad
        };
        let r = map(&s, &Desk::default(), Some(&held(&[PadButton::RightPaddle1, PadButton::LeftPaddle1, PadButton::LeftPaddle2])));
        assert_eq!((r.buttons, r.shake), (button::A | button::Z | button::C, false));
        assert!(map(&s, &Desk::default(), Some(&held(&[PadButton::RightPaddle2]))).shake);
        // The right trackpad pressed in is A, where it points.
        assert_eq!(map(&s, &Desk::default(), Some(&held(&[PadButton::RightPad]))).buttons, button::A);
        // R4 bound to the 1 button: it is that alone, and no longer jumps.
        let mut s = s;
        s.gamepad.set(Action::One, Some(GamepadBind::Button(PadButton::RightPaddle1)));
        assert_eq!(map(&s, &Desk::default(), Some(&held(&[PadButton::RightPaddle1]))).buttons, button::ONE);
        // Held to fast-forward, R5 no longer spins.
        s.fast_forward_button = sb4_settings::Bound(Some(GamepadBind::Button(PadButton::RightPaddle2)));
        assert!(!map(&s, &Desk::default(), Some(&held(&[PadButton::RightPaddle2]))).shake);
    }

    fn plugged(kind: PadKind, pad: Pad) -> Connected {
        Connected { pad, kind, name: "Test pad".into(), motion: None }
    }

    #[test]
    fn the_pointer_follows_whichever_of_mouse_and_stick_moved_last() {
        let mut h = Host::new();
        h.desk.cursor = Some([0.5, -0.25]);
        let mut pad = Pad::default();
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        assert_eq!(h.sample().pointer, Some([0.5, -0.25]));
        // A stick resting off centre does not take the pointer; pushed, it takes it over from
        // where the mouse had it.
        pad.set_axis(PadAxis::RightStickX, 0.3);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        assert_eq!(h.sample().pointer, Some([0.5, -0.25]));
        pad.set_axis(PadAxis::RightStickX, 1.0);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        std::thread::sleep(std::time::Duration::from_millis(20));
        let at = h.sample().pointer.unwrap();
        assert!(at[0] > 0.5 && at[0] < 0.8 && at[1] == -0.25, "{at:?}");
        // Let go, it stays where the stick left it, though the mouse's cursor is elsewhere.
        pad.set_axis(PadAxis::RightStickX, 0.0);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        assert_eq!(h.sample().pointer, Some(at));
        // A tremble of the mouse does not take it back; a move does, also while the stick
        // rests off centre.
        h.desk.cursor = Some([0.501, -0.25]);
        assert_eq!(h.sample().pointer, Some(at));
        pad.set_axis(PadAxis::RightStickX, 0.3);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        h.desk.cursor = Some([0.1, 0.1]);
        assert_eq!(h.sample().pointer, Some([0.1, 0.1]));
        assert_eq!(h.sample().pointer, Some([0.1, 0.1]), "and the resting stick does not take it again");
        pad.set_axis(PadAxis::RightStickX, 0.0);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        // Told to use one of them, it uses that one.
        h.settings.pointer_source = PointerSource::RightStick;
        h.stick_pointer = [0.0, 0.0];
        assert_eq!(h.sample().pointer, Some([0.0, 0.0]));
        h.settings.pointer_source = PointerSource::Mouse;
        pad.set_axis(PadAxis::RightStickX, 1.0);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        assert_eq!(h.sample().pointer, Some([0.1, 0.1]));
        assert!(mouse_hides(&h) && { h.settings.pointer_source = PointerSource::RightStick; !mouse_hides(&h) });

        // Played on a gamepad with the mouse elsewhere, there is a pointer from the start.
        let mut h = Host::new();
        assert_eq!(h.sample().pointer, None, "keyboard and mouse, the mouse not on the picture");
        h.test_pads = vec![plugged(PadKind::Xbox, Pad::default())];
        assert_eq!(h.sample().pointer, Some([0.0, 0.0]));
        // The mouse coming onto the picture takes it.
        h.desk.cursor = Some([0.3, 0.3]);
        assert_eq!(h.sample().pointer, Some([0.3, 0.3]));
    }

    fn mouse_hides(h: &Host) -> bool {
        h.settings.pointer_source != PointerSource::RightStick
    }

    #[test]
    fn the_stick_points_slowly_near_rest_and_evenly_across_the_screen() {
        let stick_pointer_speed = |stick, zone| super::stick_pointer_speed(stick, zone, POINTER_ASPECT);
        assert_eq!(stick_pointer_speed([0.1, 0.1], 0.2), [0.0, 0.0]);
        // As fast on screen down as across, however wide the picture: its units down are a half
        // of its height, across a half of its width.
        for aspect in [4.0 / 3.0, 16.0 / 9.0, 32.0 / 9.0] {
            let (across, down) = (super::stick_pointer_speed([1.0, 0.0], 0.2, aspect)[0], super::stick_pointer_speed([0.0, -1.0], 0.2, aspect)[1]);
            assert!((across * aspect - down).abs() < 1e-4, "{aspect}: {across} {down}");
        }
        let full = stick_pointer_speed([1.0, 0.0], 0.2);
        assert!((full[0] - STICK_POINTER_SPEED).abs() < 1e-5 && full[1] == 0.0, "{full:?}");
        // Half way out of the dead zone is well under half speed.
        let half = stick_pointer_speed([0.6, 0.0], 0.2);
        assert!(half[0] > 0.2 * STICK_POINTER_SPEED && half[0] < 0.35 * STICK_POINTER_SPEED, "{half:?}");
        // Up is up, and as fast on screen as across.
        let up = stick_pointer_speed([0.0, 1.0], 0.2);
        assert!((up[1] + STICK_POINTER_SPEED * POINTER_ASPECT).abs() < 1e-4, "{up:?}");
    }

    #[test]
    fn prompts_follow_the_device_and_the_setting() {
        let mut h = Host::new();
        assert_eq!(h.prompts(), Prompts::KeyboardMouse);
        let mut pad = Pad::default();
        pad.set_button(PadButton::South, true);
        h.test_pads = vec![plugged(PadKind::PlayStation, pad)];
        h.sample();
        assert_eq!(h.tracker.device(), Device::Gamepad(PadKind::PlayStation));
        assert_eq!(h.prompts(), Prompts::Gamepad(PadKind::PlayStation));
        h.settings.prompts = sb4_settings::PromptStyle::Wii;
        assert_eq!(h.prompts(), Prompts::Wii);
        h.settings.prompts = sb4_settings::PromptStyle::Xbox;
        assert_eq!(h.prompts(), Prompts::Gamepad(PadKind::Xbox));
        // The port's own menu follows the device too, while the game hears nothing.
        h.settings.prompts = sb4_settings::PromptStyle::Auto;
        h.menu_open = true;
        h.test_pads.clear();
        h.sample();
        h.nav();
        assert_eq!(h.prompts(), Prompts::KeyboardMouse);
        // A headset's controllers, once one is touched: played along with the rest, and what
        // the prompts show.
        h.test_now = Some(h.now().max(0.0) + 10.0);
        h.hands(Some((Remote { buttons: button::A, ..Remote::default() }, VrPad::Index)));
        assert_eq!(h.vr.map(|r| r.buttons), Some(button::A));
        assert_eq!(h.prompts(), Prompts::Vr(VrPad::Index));
        h.settings.prompts = sb4_settings::PromptStyle::Vr;
        h.hands(None);
        assert_eq!(h.vr, None);
        assert_eq!(h.prompts(), Prompts::Vr(VrPad::Index));
    }

    #[test]
    fn the_gamepad_shakes_only_while_the_game_is_played_and_the_setting_allows() {
        let mut h = Host::new();
        assert_eq!(h.rumble_level(), 0.0);
        h.rumbling = true;
        assert_eq!(h.rumble_level(), 1.0);
        h.settings.rumble_strength = 0.4;
        assert_eq!(h.rumble_level(), 0.4);
        // Not with a menu of the port's open, the window behind another, or the setting off;
        // and again once each is over, if the game still runs the motor.
        h.menu_open = true;
        assert_eq!(h.rumble_level(), 0.0);
        h.menu_open = false;
        h.focused = false;
        assert_eq!(h.rumble_level(), 0.0);
        h.focused = true;
        h.settings.rumble = false;
        assert_eq!(h.rumble_level(), 0.0);
        h.settings.rumble = true;
        assert_eq!(h.rumble_level(), 0.4);
        h.rumbling = false;
        assert_eq!(h.rumble_level(), 0.0);
        // The second remote's motor shakes the second player's gamepad alone, under the same
        // setting and strength.
        h.rumbling_second = true;
        assert_eq!((h.rumble_level(), h.second_rumble_level()), (0.0, 0.4));
        h.menu_open = true;
        assert_eq!(h.second_rumble_level(), 0.0);
        h.menu_open = false;
        h.settings.rumble = false;
        assert_eq!(h.second_rumble_level(), 0.0);
    }

    #[test]
    fn an_inverted_pointer_goes_down_when_the_stick_goes_up() {
        let mut pad = Pad::default();
        pad.set_axis(PadAxis::RightStickY, 1.0);
        let after = |invert: bool| {
            let mut h = Host::new();
            h.settings.pointer_source = PointerSource::RightStick;
            h.settings.invert_pointer = invert;
            h.point(Some(&pad), Felt::default(), 0.05).unwrap()
        };
        let (plain, inverted) = (after(false), after(true));
        assert!(plain[1] < -0.05 && plain[0] == 0.0, "{plain:?}");
        assert_eq!(inverted, [plain[0], -plain[1]]);
    }

    #[test]
    fn the_right_stick_as_the_camera_presses_the_d_pad_and_leaves_the_pointer() {
        let mut pad = Pad::default();
        pad.set_axis(PadAxis::RightStickX, 1.0);
        let mut h = Host::new();
        h.settings.pointer_source = PointerSource::RightStick;
        assert_ne!(h.point(Some(&pad), Felt::default(), 0.05), Some([0.0, 0.0]));
        h.settings.right_stick = RightStick::Camera;
        h.stick_pointer = [0.0, 0.0];
        assert_eq!(h.point(Some(&pad), Felt::default(), 0.05), Some([0.0, 0.0]));
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        assert_eq!(h.sample().buttons & button::RIGHT, button::RIGHT);
    }

    #[test]
    fn turning_the_gamepad_or_drawing_on_its_touchpad_moves_the_pointer_as_the_settings_allow() {
        let pad = Pad::default();
        let turned = Felt { turn: [0.1, -0.05], turned: true, ..Felt::default() };
        let drawn = Felt { drag: [0.2, 0.0], drew: true, ..Felt::default() };
        let near = |at: Option<[f32; 2]>, want: [f32; 2]| at.is_some_and(|at| (at[0] - want[0]).abs() < 1e-5 && (at[1] - want[1]).abs() < 1e-5);
        let mut h = Host::new();
        h.settings.pointer_source = PointerSource::RightStick;
        assert!(near(h.point(Some(&pad), turned, 0.0), [0.1, -0.05]));
        h.settings.motion_speed = 2.0;
        assert!(near(h.point(Some(&pad), turned, 0.0), [0.3, -0.15]));
        assert!(near(h.point(Some(&pad), drawn, 0.0), [0.5, -0.15]), "the touchpad is not sped up");
        h.settings.motion_pointer = false;
        h.settings.touchpad_pointer = false;
        assert!(near(h.point(Some(&pad), turned, 0.0), [0.5, -0.15]));
        assert!(near(h.point(Some(&pad), drawn, 0.0), [0.5, -0.15]));

        // With the automatic pointer, a turn on purpose takes the pointer from the mouse, from
        // where the cursor had it; a slight one does not.
        let mut h = Host::new();
        h.desk.cursor = Some([0.5, 0.5]);
        assert_eq!(h.point(Some(&pad), Felt::default(), 0.0), Some([0.5, 0.5]));
        let slight = Felt { turn: [0.01, 0.0], ..Felt::default() };
        assert_eq!(h.point(Some(&pad), slight, 0.0), Some([0.5, 0.5]));
        assert!(near(h.point(Some(&pad), turned, 0.0), [0.6, 0.45]));
        let mut h = Host::new();
        h.settings.motion_pointer = false;
        h.desk.cursor = Some([0.5, 0.5]);
        assert_eq!(h.point(Some(&pad), turned, 0.0), Some([0.5, 0.5]), "a turn the settings ignore takes nothing");
    }

    #[test]
    fn a_sharp_shake_of_the_gamepad_is_the_remotes_shake_unless_the_settings_say_otherwise() {
        let shaken = |allowed: bool| {
            let mut h = Host::new();
            h.settings.motion_shake = allowed;
            let motion = Motion { accel: Some([3.0, 1.0, 0.0]), ..Motion::default() };
            h.test_pads = vec![Connected { motion: Some(motion), ..plugged(PadKind::PlayStation, Pad::default()) }];
            h.sample().shake
        };
        assert!(shaken(true));
        assert!(!shaken(false));
    }

    #[test]
    fn a_read_that_is_not_the_games_leaves_the_motion_for_the_game() {
        let mut h = Host::new();
        h.settings.motion_shake = true;
        let shaken = Motion { accel: Some([3.0, 1.0, 0.0]), ..Motion::default() };
        h.test_pads = vec![Connected { motion: Some(shaken), ..plugged(PadKind::PlayStation, Pad::default()) }];
        // The window polls the controls (the menu's keys, fast-forward) far more often than
        // the game reads the remote: those polls see no motion and take none.
        h.nav();
        assert_eq!(h.motion, None);
        assert!(h.sample().shake, "the game's read has the shake");
        let still = Motion { accel: Some([0.0, 1.0, 0.0]), ..Motion::default() };
        h.test_pads[0].motion = Some(still);
        h.nav();
        assert_eq!(h.motion, Some(shaken), "a poll leaves what the game read last");
    }

    #[test]
    fn the_second_players_motion_outlasts_a_poll_between_the_two_reads() {
        let mut h = Host::new();
        h.settings.co_star = CoStar::Gamepad;
        let turning = Motion { gyro: Some([0.0, -2.0, 0.0]), accel: Some([0.0, 1.0, 0.0]), touch: None, trackball: false };
        let named = |name: &str, motion| Connected { name: name.into(), motion, ..plugged(PadKind::PlayStation, Pad::default()) };
        h.test_pads = vec![named("One", None), named("Two", Some(turning))];
        h.sample();
        // The window polls its controls between the game's two reads.
        h.nav();
        assert_eq!(h.second.motion, Some(turning));
    }

    #[test]
    fn a_hold_leaves_nothing_of_before_or_meanwhile_for_the_game() {
        let mut h = Host::new();
        h.settings.pointer_source = PointerSource::RightStick;
        h.settings.touchpad_pointer = true;
        let touched = |at: [f32; 2]| Connected { motion: Some(Motion { touch: Some(at), ..Motion::default() }), ..plugged(PadKind::PlayStation, Pad::default()) };
        h.test_pads = vec![touched([0.2, 0.5])];
        let before = h.sample().pointer;
        h.sample_second();
        // The menu opens and the game holds still; meanwhile a key is tapped and the finger
        // is put down somewhere else. Then the game goes on.
        h.hold_changed();
        h.desk.tapped_keys[Key::Space as usize] = true;
        h.test_pads = vec![touched([0.8, 0.5])];
        h.hold_changed();
        assert!(!h.desk.key(Key::Space), "the tap made meanwhile does not reach the game");
        assert!(h.last_sample.is_none() && h.second.last_sample.is_none(), "the hold is not counted as time the pads turned");
        assert_eq!(h.sample().pointer, before, "no drag from where the finger was before");
    }

    #[test]
    fn a_menu_uses_up_the_taps_it_was_shown() {
        let mut h = Host::new();
        h.menu_open = true;
        h.desk.tapped_keys[Key::Enter as usize] = true;
        assert!(h.nav().accept);
        h.menu_read();
        assert!(!h.nav().accept, "a quick press is one press, not one held while the menu is open");
        // With the menu closed the taps are the game's to read.
        h.menu_open = false;
        h.desk.tapped_keys[Key::Enter as usize] = true;
        h.menu_read();
        assert!(h.desk.key(Key::Enter));
    }

    #[test]
    fn a_pointer_binding_replaces_the_click_and_can_take_over_from_the_mouse() {
        let mut h = Host::new();
        let mut pad = Pad::default();
        h.settings.pointer_source = PointerSource::Auto;
        h.desk.cursor = Some([0.25, 0.75]);
        h.pointing = Pointing::Mouse;
        h.settings.gamepad.assign_slot(Action::CenterPointer, sb4_settings::Slot::Alt, GamepadBind::Button(PadButton::North));
        pad.set_button(PadButton::RightThumb, true);
        assert_eq!(h.point(Some(&pad), Felt::default(), 0.0), h.desk.cursor);
        pad.set_button(PadButton::North, true);
        assert_eq!(h.point(Some(&pad), Felt::default(), 0.0), Some([0.0, 0.0]));
        h.settings.pointer_source = PointerSource::Mouse;
        assert_eq!(h.point(Some(&pad), Felt::default(), 0.0), h.desk.cursor);
        h.settings.pointer_source = PointerSource::RightStick;
        h.settings.keyboard.assign(Action::CenterPointer, InputBind::Key(Key::KeyJ));
        h.stick_pointer = [0.6, -0.4];
        h.desk.keys[Key::KeyJ as usize] = true;
        assert_eq!(h.point(None, Felt::default(), 0.0), Some([0.0, 0.0]));
    }

    #[test]
    fn the_right_sticks_click_recentres_only_while_nothing_has_it() {
        let mut pad = Pad::default();
        pad.set_button(PadButton::RightThumb, true);
        let pointed = |fast_forward: Option<GamepadBind>| {
            let mut h = Host::new();
            h.settings.pointer_source = PointerSource::RightStick;
            h.settings.fast_forward_button = sb4_settings::Bound(fast_forward);
            h.stick_pointer = [0.5, 0.5];
            h.point(Some(&pad), Felt::default(), 0.0)
        };
        assert_eq!(pointed(None), Some([0.0, 0.0]));
        assert_eq!(pointed(Some(GamepadBind::Button(PadButton::RightThumb))), Some([0.5, 0.5]), "held to fast-forward, it leaves the pointer be");
    }

    #[test]
    fn the_second_players_gamepad_points_by_its_own_turning() {
        let mut h = Host::new();
        h.settings.co_star = CoStar::Gamepad;
        let turning = Motion { gyro: Some([0.0, -2.0, 0.0]), accel: Some([0.0, 1.0, 0.0]), touch: None, trackball: false };
        let named = |name: &str, motion| Connected { name: name.into(), motion, ..plugged(PadKind::PlayStation, Pad::default()) };
        h.test_pads = vec![named("One", None), named("Two", Some(turning))];
        h.sample();
        h.sample_second();
        std::thread::sleep(std::time::Duration::from_millis(30));
        h.sample();
        assert!(h.motion.is_none(), "the first player's gamepad has none");
        let second = h.sample_second().and_then(|r| r.pointer).unwrap();
        assert!(second[0] > 0.0 && second[1] == 0.0, "{second:?}");
    }

    #[test]
    fn without_a_second_player_there_is_no_second_remote() {
        let mut h = Host::new();
        h.test_pads = vec![plugged(PadKind::Xbox, Pad::default()), plugged(PadKind::Xbox, Pad::default())];
        h.desk = desk(&[], &[MouseButton::Left]);
        h.sample();
        assert_eq!(h.sample_second(), None);
        // A scripted run has one once it is given something to do, whatever the setting.
        h.scripted_only = true;
        assert_eq!(h.sample_second(), None);
        h.second.scripted = true;
        h.second.scripted_pointer = Some([0.25, -0.5]);
        h.second.held = button::A;
        assert_eq!(h.sample_second(), Some(Remote { buttons: button::A, pointer: Some([0.25, -0.5]), ..Remote::default() }));
    }

    /// Issue 57: in the headset, a gamepad plays though another window (the runtime's) is in
    /// front; the mouse does not point then, and out of the headset nothing counts but scripts.
    #[test]
    fn a_gamepad_plays_in_the_headset_whatever_window_is_in_front() {
        let mut h = Host::new();
        let mut pad = Pad::default();
        pad.set_button(PadButton::South, true);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        h.focused = false;
        h.desk.cursor = Some([0.5, 0.5]);
        assert_eq!(h.sample().buttons & button::A, 0, "another window in front, no headset");
        h.headset = true;
        let remote = h.sample();
        assert_eq!(remote.buttons & button::A, button::A, "in the headset the pad plays");
        assert_ne!(remote.pointer, Some([0.5, 0.5]), "the mouse does not point");
        assert!(h.nav().accept, "and works the menus");
        // The window in front again, out of the headset: as ever.
        h.headset = false;
        h.focused = true;
        assert_eq!(h.sample().buttons & button::A, button::A);
        // A menu of the port's still takes the pad from the game.
        h.headset = true;
        h.focused = false;
        h.menu_open = true;
        assert_eq!(h.sample(), Remote::default());
    }

    #[test]
    fn a_headsets_controllers_can_be_the_second_players() {
        let mut h = Host::new();
        h.focused = true;
        h.settings.co_star = CoStar::Headset;
        let hands = Remote {
            real: None,
            buttons: button::A | button::B | button::Z | button::PLUS,
            stick: [0.0, 1.0],
            pointer: Some([0.25, 0.5]),
            shake: true,
            lean: Some([0.2, 0.0]),
        };
        // No headset: no second player.
        h.sample();
        assert_eq!(h.sample_second(), None);
        h.hands(Some((hands, VrPad::Index)));
        // The first player plays on without them: the device in use is not the headset, and
        // nothing of theirs reaches the first remote.
        let first = h.sample();
        assert_eq!((first.buttons, first.shake, first.stick), (0, false, [0.0, 0.0]));
        assert!(!matches!(h.tracker.device(), Device::Vr(_)));
        // The second remote: pointer, A, B and the shake, nothing a second remote has not.
        let second = h.sample_second().unwrap();
        assert_eq!((second.buttons, second.pointer, second.shake), (button::A | button::B, Some([0.25, 0.5]), true));
        assert_eq!((second.stick, second.lean), ([0.0, 0.0], None));
        // With another window in front too (the player is in the headset), not with a menu open.
        h.focused = false;
        assert_eq!(h.sample_second().unwrap().buttons, button::A | button::B);
        h.menu_open = true;
        assert_eq!(h.sample_second(), Some(Remote::default()));
        // The prompts show that player's controllers.
        assert_eq!(h.second_prompts(), Some(Prompts::Vr(VrPad::Index)));
        // As the first player's again.
        h.menu_open = false;
        h.settings.co_star = CoStar::Off;
        h.hands(Some((hands, VrPad::Index)));
        assert_eq!(h.sample_second(), None);
        let first = h.sample();
        assert_eq!(first.buttons & button::A, button::A);
        assert_eq!(first.lean, Some([0.2, 0.0]), "the hand's turn tilts the remote");
        h.settings.motion_tilt = false;
        assert_eq!(h.sample().lean, None);
    }

    #[test]
    fn the_second_players_prompts_follow_what_plays_that_player() {
        let mut h = Host::new();
        assert_eq!(h.second_prompts(), None);
        h.settings.co_star = CoStar::Mouse;
        assert_eq!(h.second_prompts(), Some(Prompts::KeyboardMouse));
        // The second gamepad's own kind, or the make the setting names.
        h.settings.co_star = CoStar::Gamepad;
        h.second.kind = Some(PadKind::PlayStation);
        assert_eq!(h.second_prompts(), Some(Prompts::Gamepad(PadKind::PlayStation)));
        h.settings.prompts = PromptStyle::Switch;
        assert_eq!(h.second_prompts(), Some(Prompts::Gamepad(PadKind::Switch)));
        h.settings.prompts = PromptStyle::Steam;
        assert_eq!(h.second_prompts(), Some(Prompts::Gamepad(PadKind::Steam)));
        // The keyboard's pictures for the first player are no reason to show them for a pad.
        h.settings.prompts = PromptStyle::Keyboard;
        assert_eq!(h.second_prompts(), Some(Prompts::Gamepad(PadKind::PlayStation)));
        // The Wii's own pictures for both.
        h.settings.prompts = PromptStyle::Wii;
        assert_eq!(h.second_prompts(), Some(Prompts::Wii));
        h.settings.co_star = CoStar::Headset;
        assert_eq!(h.second_prompts(), Some(Prompts::Wii));
        h.settings.prompts = PromptStyle::Auto;
        assert_eq!(h.second_prompts(), Some(Prompts::Vr(VrPad::default())), "a headset not yet seen");
    }

    #[test]
    fn the_mouse_as_the_second_player_leaves_the_first_the_keys_and_the_stick() {
        let mut h = Host::new();
        h.settings.co_star = CoStar::Mouse;
        // Left click is the first player's B by default and W walks: the click is now the
        // second player's A, and the cursor that player's pointer.
        h.desk = desk(&[Key::KeyW], &[MouseButton::Left, MouseButton::Middle]);
        h.desk.cursor = Some([0.5, -0.25]);
        let first = h.sample();
        assert_eq!((first.buttons, first.stick), (0, [0.0, 1.0]));
        assert_eq!(first.pointer, Some([0.0, 0.0]), "the first player's pointer is the stick's, in the middle");
        let second = h.sample_second().unwrap();
        assert_eq!((second.buttons, second.pointer, second.shake), (button::A, Some([0.5, -0.25]), true));
        assert_eq!(second.stick, [0.0, 0.0]);
        // A click shorter than a frame is the second player's too, once.
        h.desk = desk(&[], &[]);
        h.desk.tapped_mouse[mouse_index(MouseButton::Right)] = true;
        assert_eq!(h.sample().buttons, 0);
        assert_eq!(h.sample_second().unwrap().buttons, button::B);
        assert_eq!(h.sample_second().unwrap().buttons, 0);
        // While the game does not read the second remote, such a click is not kept for later.
        h.sample();
        h.desk.tapped_mouse[mouse_index(MouseButton::Right)] = true;
        h.sample();
        h.sample();
        assert_eq!(h.sample_second().unwrap().buttons, 0);
        // The mouse is not what the first player plays on: prompts stay the keyboard's or the pad's.
        assert!(!h.desk.in_use(false));
        // With a menu of the port's open, or the window behind another, it is there and still.
        h.desk = desk(&[], &[MouseButton::Left]);
        h.menu_open = true;
        assert_eq!(h.sample_second(), Some(Remote::default()));
        h.menu_open = false;
        h.focused = false;
        assert_eq!(h.sample_second(), Some(Remote::default()));
    }

    #[test]
    fn with_the_mouse_the_second_players_the_first_points_with_keys_too() {
        let mut h = Host::new();
        h.settings.co_star = CoStar::Mouse;
        h.desk = desk(&[Key::KeyL, Key::KeyI], &[]);
        let at = h.point(None, Felt::default(), 0.05).unwrap();
        assert!(at[0] > 0.0 && at[1] < 0.0, "L and I: right and up the screen, {at:?}");
        // Held long enough, the pointer goes no further than the edge.
        h.desk = desk(&[Key::KeyJ], &[]);
        for _ in 0..100 {
            h.point(None, Felt::default(), 0.05);
        }
        assert_eq!(h.point(None, Felt::default(), 0.05).unwrap()[0], -1.0);
        // A key bound to an action is that action's, and the pointer stays.
        h.settings.keyboard.assign(Action::A, InputBind::Key(Key::KeyK));
        h.desk = desk(&[Key::KeyK], &[]);
        let before = h.stick_pointer;
        assert_eq!(h.point(None, Felt::default(), 0.05), Some(before));
        // Not while the mouse is the first player's: then the keys do nothing to the pointer.
        h.settings.co_star = CoStar::Off;
        h.settings.pointer_source = PointerSource::RightStick;
        h.desk = desk(&[Key::KeyL], &[]);
        assert_eq!(h.point(None, Felt::default(), 0.05), Some(before));
    }

    #[test]
    fn the_second_gamepad_is_the_second_players_and_no_longer_the_firsts() {
        let mut h = Host::new();
        let (mut one, mut two) = (Pad::default(), Pad::default());
        one.set_button(PadButton::West, true);
        two.set_button(PadButton::South, true);
        two.set_button(PadButton::North, true);
        two.set_axis(PadAxis::LeftZ, 1.0);
        h.test_pads = vec![plugged(PadKind::Xbox, one), plugged(PadKind::PlayStation, two)];
        // Off: both gamepads are the first player's, as ever.
        let merged = h.sample();
        assert!(merged.buttons & button::A != 0 && merged.shake);
        assert_eq!(h.sample_second(), None);
        // On: the second one's A does not make Mario jump, and its buttons are the second player's.
        h.settings.co_star = CoStar::Gamepad;
        let first = h.sample();
        assert!(first.buttons & button::A == 0 && first.shake, "{first:?}");
        let second = h.sample_second().unwrap();
        assert_eq!((second.buttons, second.shake, second.pointer), (button::A | button::B, true, Some([0.0, 0.0])));
        // Its stick moves its pointer, and a stick's click puts it back in the middle.
        two.set_axis(PadAxis::RightStickX, 1.0);
        h.test_pads[1] = plugged(PadKind::PlayStation, two);
        h.sample();
        h.second.last_sample = Some(Instant::now() - std::time::Duration::from_millis(50));
        let moved = h.sample_second().unwrap().pointer.unwrap();
        assert!(moved[0] > 0.05 && moved[1] == 0.0, "{moved:?}");
        two.set_button(PadButton::LeftThumb, true);
        h.test_pads[1] = plugged(PadKind::PlayStation, two);
        h.sample();
        assert_eq!(h.sample_second().unwrap().pointer, Some([0.0, 0.0]));
        // Away for a moment (a wireless pad that failed to answer once), the second player is still
        // there and does nothing; pulled out, gone. The first gamepad stays the first player's.
        h.test_now = Some(10.0);
        h.sample();
        h.test_pads.pop();
        h.test_now = Some(10.5);
        assert!(h.sample().shake);
        assert_eq!(h.sample_second(), Some(Remote { pointer: Some([0.0, 0.0]), ..Remote::default() }));
        h.test_now = Some(10.0 + PAD_GONE);
        assert!(h.sample().shake);
        assert_eq!(h.sample_second(), None);
        // Put back, it is the second player's again. With the first player's pulled out
        // instead, it stays the second player's and does not become the first's.
        let named = |name: &str, pad: Pad| Connected { pad, kind: PadKind::Xbox, name: name.into(), motion: None };
        let mut two = Pad::default();
        two.set_button(PadButton::South, true);
        h.test_pads = vec![named("One", one), named("Two", two)];
        h.sample();
        assert_eq!(h.sample_second().unwrap().buttons, button::A);
        h.test_pads.remove(0);
        let first = h.sample();
        assert!(first.buttons & button::A == 0 && !first.shake, "{first:?}");
        assert_eq!(h.sample_second().unwrap().buttons, button::A);
        h.test_pads.insert(0, named("One", one));
        assert!(h.sample().shake);
        assert_eq!(h.sample_second().unwrap().buttons, button::A);
        // Switched off, both are the first player's again, and nothing is remembered.
        h.settings.co_star = CoStar::Off;
        assert!(h.sample().buttons & button::A != 0);
        assert_eq!((h.sample_second(), h.second.pad_name.clone(), h.second.first_name.clone()), (None, None, None));
    }

    #[test]
    fn a_gamepad_that_joins_the_one_played_on_is_the_second_players() {
        let named = |name: &str, kind: PadKind, pad: Pad| Connected { pad, kind, name: name.into(), motion: None };
        let (mut sense, mut xbox) = (Pad::default(), Pad::default());
        sense.set_button(PadButton::West, true);
        xbox.set_button(PadButton::South, true);
        // Player 1 plays on a PlayStation pad, alone at first.
        let mut h = Host::new();
        h.settings.co_star = CoStar::Gamepad;
        h.test_pads = vec![named("Wireless Controller", PadKind::PlayStation, sense)];
        assert!(h.sample().shake);
        assert_eq!(h.sample_second(), None);
        // A friend plugs in an Xbox pad, which the list puts first: it is the friend's, and
        // the pad played on stays player 1's.
        h.test_pads.insert(0, named("Xbox controller 1", PadKind::Xbox, xbox));
        let first = h.sample();
        assert!(first.shake && first.buttons & button::A == 0, "{first:?}");
        assert_eq!(h.sample_second().unwrap().buttons, button::A);
        // The same with the setting switched on while both are connected and the PlayStation
        // pad is the one being played on.
        let mut h = Host::new();
        h.test_pads = vec![named("Xbox controller 1", PadKind::Xbox, Pad::default()), named("Wireless Controller", PadKind::PlayStation, sense)];
        h.test_now = Some(1.0);
        h.sample();
        assert_eq!(h.tracker.pad_name(), Some("Wireless Controller"));
        h.settings.co_star = CoStar::Gamepad;
        h.test_pads[0] = named("Xbox controller 1", PadKind::Xbox, xbox);
        h.test_now = Some(1.1);
        let first = h.sample();
        assert!(first.shake && first.buttons & button::A == 0, "{first:?}");
        assert_eq!(h.sample_second().unwrap().buttons, button::A);
    }

    #[test]
    fn the_game_is_paused_when_the_gamepad_played_on_goes_away() {
        let mut h = Host::new();
        let mut pad = Pad::default();
        pad.set_button(PadButton::South, true);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        h.test_now = Some(10.0);
        assert_eq!(h.sample().buttons, button::A);
        h.test_pads.clear();
        // Nothing is left held at once; + is pressed once it has stayed away a moment.
        h.test_now = Some(10.1);
        assert_eq!(h.sample().buttons, 0);
        h.test_now = Some(10.2 + PAD_GONE);
        assert_eq!(h.sample().buttons, button::PLUS);
        h.test_now = Some(20.0);
        assert_eq!(h.sample().buttons, 0);
        // A pad that fails to answer once and is back within the moment pauses nothing.
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        h.test_now = Some(30.0);
        h.sample();
        h.test_pads.clear();
        h.test_now = Some(30.5);
        assert_eq!(h.sample().buttons, 0);
        h.test_pads = vec![plugged(PadKind::Xbox, pad)];
        h.test_now = Some(31.0);
        assert_eq!(h.sample().buttons, button::A);
        h.test_now = Some(40.0);
        assert_eq!(h.sample().buttons, button::A);
        // Played on the keyboard with a gamepad lying about, its going away changes nothing;
        // nor does that of a pad nobody has touched yet.
        h.test_pads = vec![plugged(PadKind::Xbox, Pad::default())];
        h.desk.keys[Key::KeyW as usize] = true;
        h.test_now = Some(50.0);
        h.sample();
        h.test_pads.clear();
        for now in [50.1, 55.0, 60.0] {
            h.test_now = Some(now);
            assert_eq!(h.sample().buttons, 0);
        }
        let mut fresh = Host::new();
        fresh.test_pads = vec![plugged(PadKind::Xbox, Pad::default())];
        fresh.test_now = Some(1.0);
        fresh.sample();
        fresh.test_pads.clear();
        for now in [1.1, 5.0] {
            fresh.test_now = Some(now);
            assert_eq!(fresh.sample().buttons, 0);
        }
    }

    #[test]
    fn default_gamepad_layout() {
        let s = InputSettings::default();
        let mut pad = Pad::default();
        pad.set_button(PadButton::South, true);
        pad.set_button(PadButton::West, true);
        pad.set_axis(PadAxis::LeftStickX, 0.1); // inside the deadzone
        pad.set_axis(PadAxis::LeftZ, 0.2); // below the trigger threshold
        pad.set_axis(PadAxis::RightZ, 0.9); // past it
        let r = map(&s, &Desk::default(), Some(&pad));
        assert_eq!(r.buttons, button::A | button::B);
        assert!(r.shake);
        assert_eq!(r.stick, [0.0, 0.0]);

        pad.set_axis(PadAxis::LeftStickY, -1.0);
        pad.set_axis(PadAxis::LeftStickX, 0.0);
        let r = map(&s, &Desk::default(), Some(&pad));
        assert!((r.stick[1] + 1.0).abs() < 1e-6, "{:?}", r.stick);
    }

    #[test]
    fn deadzone_rescales() {
        assert_eq!(deadzone([0.1, 0.0], 0.15), [0.0, 0.0]);
        let v = deadzone([0.575, 0.0], 0.15);
        assert!((v[0] - 0.5).abs() < 1e-6);
        assert!((deadzone([1.0, 0.0], 0.15)[0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn pads_merge() {
        let mut a = Pad::default();
        a.set_button(PadButton::South, true);
        a.set_axis(PadAxis::LeftStickX, 0.3);
        let mut b = Pad::default();
        b.set_button(PadButton::East, true);
        b.set_axis(PadAxis::LeftStickX, -0.8);
        let m = a.merge(&b);
        assert!(m.button(PadButton::South) && m.button(PadButton::East));
        assert_eq!(m.axis(PadAxis::LeftStickX), -0.8);
    }

    #[test]
    fn pointer_from_mouse_and_focus() {
        let mut h = Host::new();
        h.desk.cursor = Some([0.5, -0.25]);
        assert_eq!(h.sample().pointer, Some([0.5, -0.25]));
        h.desk.cursor = Some([1.2, 0.0]); // over the black bars
        assert_eq!(h.sample().pointer, None);
        h.desk.keys[Key::Space as usize] = true;
        h.focused = false;
        assert_eq!(h.sample(), Remote::default());
    }

    #[test]
    fn a_scripted_run_points_only_where_told() {
        let mut h = Host::new();
        h.scripted_only = true;
        h.desk.cursor = Some([0.5, -0.25]);
        assert_eq!(h.sample().pointer, None);
        h.scripted_pointer = Some([-0.5, 0.25]);
        assert_eq!(h.sample().pointer, Some([-0.5, 0.25]));
    }

    #[test]
    fn a_scripted_hold_lasts_and_a_scripted_shake_counts_once() {
        let mut h = Host::new();
        h.scripted_only = true;
        h.held = button::A | button::Z;
        h.tapped_shake = true;
        let first = h.sample();
        assert_eq!((first.buttons, first.shake), (button::A | button::Z, true));
        let second = h.sample();
        assert_eq!((second.buttons, second.shake), (button::A | button::Z, false));
        h.held = 0;
        assert_eq!(h.sample().buttons, 0);
    }

    #[test]
    fn an_open_menu_keeps_the_game_from_hearing_anything() {
        let mut h = Host::new();
        h.desk.keys[Key::Space as usize] = true;
        h.desk.tapped_keys[Key::KeyW as usize] = true;
        h.vr = Some(Remote { buttons: button::A, ..Remote::default() });
        h.menu_open = true;
        assert_eq!(h.sample(), Remote::default());
        // The keys still work the menu.
        let nav = h.nav();
        assert!(nav.accept && !nav.back && !nav.up);
        h.menu_open = false;
        // A tap made while the menu was open is not replayed to the game afterwards.
        assert_eq!(h.sample().buttons, button::A);
        assert_eq!(h.sample().stick, [0.0, 0.0]);
    }

    #[test]
    fn menus_read_the_arrows_and_sticks() {
        let mut h = Host::new();
        h.desk.keys[Key::ArrowLeft as usize] = true;
        h.desk.keys[Key::Escape as usize] = true;
        let nav = h.nav();
        assert!(nav.left && nav.back && !nav.right && !nav.accept);
        h.focused = false;
        assert_eq!(h.nav(), Nav::default());
        assert_eq!(Nav::from_stick([0.0, 0.9]), Nav { up: true, ..Nav::default() });
        assert_eq!(Nav::from_stick([0.3, -0.2]), Nav::default());
        let both = Nav { left: true, ..Nav::default() }.or(Nav { accept: true, ..Nav::default() });
        assert!(both.left && both.accept);
    }

    #[test]
    fn a_menu_sees_what_is_held_and_what_was_just_pressed() {
        let mut h = Host::new();
        h.desk.keys[Key::KeyQ as usize] = true;
        h.desk.mouse[mouse_index(MouseButton::Right)] = true;
        assert_eq!(h.held(), vec![InputBind::Key(Key::KeyQ), InputBind::Mouse(MouseButton::Right)]);
        h.focused = false;
        assert!(h.held().is_empty());

        // A button going down, then a stick and a trigger coming from rest.
        let (rest, past) = (0.25, 0.6);
        let mut rested = [true; 6];
        let before = Pad::default();
        let mut pad = Pad::default();
        pad.set_button(PadButton::North, true);
        assert_eq!(pad.newly_pressed(&before, &mut rested, rest, past), Some(GamepadBind::Button(PadButton::North)));
        assert_eq!(pad.newly_pressed(&pad, &mut rested, rest, past), None, "held, not pressed again");
        let before = pad;
        pad.set_axis(PadAxis::LeftStickY, -0.9);
        let down = GamepadBind::Axis(PadAxis::LeftStickY, sb4_settings::AxisDirection::Negative);
        assert_eq!(pad.newly_pressed(&before, &mut rested, rest, past), Some(down));
        assert_eq!(pad.newly_pressed(&pad, &mut rested, rest, past), None, "not until it has been back at rest");
        assert!(pad.is_held(down, 0.5));
        pad.set_axis(PadAxis::LeftStickY, 0.0);
        pad.set_axis(PadAxis::RightZ, 1.0);
        let trigger = GamepadBind::Button(PadButton::RightTrigger2);
        assert_eq!(pad.newly_pressed(&pad, &mut rested, rest, past), Some(trigger), "a trigger is its button");
        assert!(pad.is_held(trigger, 0.5) && !pad.is_held(down, 0.5));
        assert_eq!(pad.stick(true), [0.0, 0.0]);
    }

    /// A real remote as it is read: these buttons held, pointing there, last moved or used
    /// `idle` seconds ago, held tipped.
    fn real_remote(buttons: u32, pointer: Option<[f32; 2]>, idle: f64) -> wiimote::Reading {
        let felt = wiimote::Moment { acc: [0.0, -0.8, 0.6], nunchuk_acc: [0.0, -1.0, 0.0] };
        wiimote::Reading { buttons, stick: None, pointer, real: wiimote::Real::of(&[felt], felt), idle: std::time::Duration::from_secs_f64(idle) }
    }

    #[test]
    fn a_real_wii_remote_plays_beside_the_keyboard_once_it_is_switched_on() {
        let mut h = Host::new();
        h.test_now = Some(100.0);
        h.desk.keys[Key::Space as usize] = true;
        h.test_remotes[0] = Some(real_remote(button::B | button::HOME, Some([0.25, -0.5]), 0.0));
        // The setting is off: the remote is not read.
        let r = h.sample();
        assert_eq!((r.buttons, r.real, h.prompts()), (button::A, None, Prompts::KeyboardMouse));
        // On: its B with the key's A (Home is the port's own, never the game's), its pointer,
        // its own movement, and nothing leaning it.
        h.settings.wii_remote = true;
        let r = h.sample();
        assert_eq!((r.buttons, r.pointer, r.lean), (button::A | button::B, Some([0.25, -0.5]), None));
        assert_eq!(r.real.map(|real| real.last.acc), Some([0.0, -0.8, 0.6]));
        // How it sees the bar lie is the game's while it points, and not with the mouse pointing.
        let mut seeing = real_remote(0, Some([0.25, -0.5]), 0.0);
        seeing.real.horizon = Some(([0.0, 1.0], 2.0));
        h.test_remotes[0] = Some(seeing);
        assert_eq!(h.sample().real.and_then(|real| real.horizon), Some(([0.0, 1.0], 2.0)));
        h.settings.pointer_source = PointerSource::Mouse;
        assert_eq!(h.sample().real.map(|real| real.horizon), Some(None));
        h.settings.pointer_source = PointerSource::Auto;
        h.test_remotes[0] = Some(real_remote(button::B | button::HOME, Some([0.25, -0.5]), 0.0));
        // Used in the same moment as the keyboard, the game shows its own pictures; unless the
        // setting names what the prompts show.
        assert_eq!(h.prompts(), Prompts::Wii);
        h.settings.prompts = PromptStyle::Keyboard;
        assert_eq!(h.prompts(), Prompts::KeyboardMouse);
        // Its Nunchuk's stick is the stick when it is pushed further than the keys push it.
        h.desk.keys[Key::KeyW as usize] = true;
        let mut with_nunchuk = real_remote(0, None, 0.0);
        with_nunchuk.stick = Some([0.5, 0.0]);
        h.test_remotes[0] = Some(with_nunchuk);
        assert_eq!(h.sample().stick, [0.0, 1.0]);
        h.desk.keys[Key::KeyW as usize] = false;
        assert_eq!(h.sample().stick, [0.5, 0.0]);
    }

    #[test]
    fn a_real_remote_points_from_when_it_sees_the_bar_until_something_else_moves_the_pointer() {
        let mut h = Host::new();
        h.test_now = Some(100.0);
        h.settings.wii_remote = true;
        h.desk.cursor = Some([0.5, 0.5]);
        // It sees no sensor bar: the mouse points.
        h.test_remotes[0] = Some(real_remote(0, None, 0.0));
        assert_eq!(h.sample().pointer, Some([0.5, 0.5]));
        // It sees it: it points.
        h.test_remotes[0] = Some(real_remote(0, Some([-0.2, 0.1]), 0.0));
        assert_eq!(h.sample().pointer, Some([-0.2, 0.1]));
        // Pointed away from the screen, the pointer is off it, as on the console; the mouse,
        // which has not moved, does not take it.
        h.test_remotes[0] = Some(real_remote(0, None, 0.0));
        assert_eq!(h.sample().pointer, None);
        // The mouse moves: it points again. The remote takes over when it sees the bar.
        h.desk.cursor = Some([0.1, 0.1]);
        assert_eq!(h.sample().pointer, Some([0.1, 0.1]));
        h.test_remotes[0] = Some(real_remote(0, Some([0.0, 0.0]), 0.0));
        assert_eq!(h.sample().pointer, Some([0.0, 0.0]));
        // With the pointer set to the mouse, the remote does not point.
        h.settings.pointer_source = PointerSource::Mouse;
        assert_eq!(h.sample().pointer, Some([0.1, 0.1]));
    }

    #[test]
    fn a_remote_left_lying_while_something_else_is_played_gives_the_game_no_movement() {
        let mut h = Host::new();
        h.test_now = Some(100.0);
        h.settings.wii_remote = true;
        // Moved just now: its movement is the game's, and it is what is played on.
        h.test_remotes[0] = Some(real_remote(0, None, 0.0));
        assert!(h.sample().real.is_some() && h.real_in_hand && h.real_leads());
        // Still for a minute with nothing else touched: the player's all the same (a remote
        // held steady while the Star Ball rolls).
        h.test_now = Some(160.0);
        h.test_remotes[0] = Some(real_remote(0, None, 60.0));
        assert!(h.sample().real.is_some() && h.real_in_hand);
        // A key is pressed with the remote long still: it is lying somewhere. The game is given
        // a remote at rest, and the keyboard's pictures.
        h.desk.keys[Key::Space as usize] = true;
        let r = h.sample();
        assert_eq!((r.buttons, r.real), (button::A, None));
        assert!(!h.real_in_hand && !h.real_leads());
        assert_eq!(h.prompts(), Prompts::KeyboardMouse);
        // A remote lying there that happens to see the bar does not take the pointer either.
        h.test_remotes[0] = Some(real_remote(0, Some([0.0, 0.0]), 60.0));
        assert_eq!(h.sample().pointer, None);
        // Picked up again, it is the player's at once, key or no key; and it stays so for the
        // moments it is held still between two moves.
        h.test_remotes[0] = Some(real_remote(0, None, 0.0));
        assert!(h.sample().real.is_some() && h.real_in_hand);
        h.test_now = Some(163.0);
        h.test_remotes[0] = Some(real_remote(0, None, 3.0));
        assert!(h.sample().real.is_some());
        // It goes away while it is played on: the game is paused, once.
        h.desk.keys[Key::Space as usize] = false;
        h.test_remotes[0] = Some(real_remote(0, None, 0.0));
        h.sample();
        h.test_remotes[0] = None;
        assert_eq!(h.sample().buttons, button::PLUS);
        assert_eq!(h.sample().buttons, 0);
    }

    #[test]
    fn a_remote_nobody_was_using_goes_away_without_pausing_the_game() {
        let mut h = Host::new();
        h.test_now = Some(100.0);
        h.settings.wii_remote = true;
        // Switched on and lying there, with nothing else touched yet either.
        h.test_remotes[0] = Some(real_remote(0, None, 60.0));
        h.sample();
        h.test_remotes[0] = None;
        assert_eq!(h.sample().buttons, 0);
    }

    #[test]
    fn the_second_players_mouse_does_not_take_the_pointer_from_the_first_players_remote() {
        let mut h = Host::new();
        h.test_now = Some(100.0);
        h.settings.wii_remote = true;
        h.settings.co_star = CoStar::Mouse;
        h.desk.cursor = Some([0.5, 0.5]);
        h.test_remotes[0] = Some(real_remote(0, Some([0.2, 0.2]), 0.0));
        assert_eq!(h.sample().pointer, Some([0.2, 0.2]));
        // The remote points away from the screen while the second player moves the mouse: the
        // first player's pointer is off the screen, as it would be without the mouse.
        h.test_remotes[0] = Some(real_remote(0, None, 0.0));
        h.desk.cursor = Some([0.1, 0.1]);
        assert_eq!(h.sample().pointer, None);
    }

    #[test]
    fn a_real_remote_works_the_ports_menus_and_its_home_button_opens_them() {
        let mut h = Host::new();
        h.settings.wii_remote = true;
        h.test_remotes[0] = Some(real_remote(button::HOME | button::UP | button::B, None, 0.0));
        let nav = h.nav();
        assert!(nav.both_sticks && nav.up && nav.back && !nav.accept && !nav.down);
        // With a menu open the game hears nothing of it, its movement included.
        h.menu_open = true;
        assert_eq!(h.sample(), Remote::default());
        // Switched off, it works nothing.
        h.settings.wii_remote = false;
        assert_eq!(h.nav(), Nav::default());
    }

    #[test]
    fn a_second_real_remote_is_the_second_player() {
        let mut h = Host::new();
        h.settings.wii_remote = true;
        h.test_remotes[1] = Some(real_remote(button::A | button::ONE | button::HOME, Some([0.3, 0.3]), 0.0));
        // Not unless the settings give that player a remote.
        h.sample();
        assert_eq!(h.sample_second(), None);
        h.settings.co_star = CoStar::WiiRemote;
        h.sample();
        let second = h.sample_second().unwrap();
        assert_eq!((second.buttons, second.pointer), (button::A, Some([0.3, 0.3])));
        assert!(second.real.is_some());
        assert_eq!(h.second_prompts(), Some(Prompts::Wii));
        // A menu open: there, and doing nothing. The remote gone: no second player.
        h.menu_open = true;
        assert_eq!(h.sample_second(), Some(Remote::default()));
        h.menu_open = false;
        h.test_remotes[1] = None;
        assert_eq!(h.sample_second(), None);
    }

    #[test]
    fn the_power_up_bar_control_counts_each_press_and_is_no_wii_button() {
        let mut h = Host::new();
        assert!(!h.power_up_bar_pressed(None));
        h.desk.keys[Key::KeyG as usize] = true;
        assert!(h.power_up_bar_pressed(None));
        assert!(!h.power_up_bar_pressed(None), "held is not pressed again");
        h.desk.keys[Key::KeyG as usize] = false;
        assert!(!h.power_up_bar_pressed(None));
        h.desk.tapped_keys[Key::KeyG as usize] = true;
        assert!(h.power_up_bar_pressed(None), "a tap shorter than a sample counts");
        // The remote the game reads has nothing of it.
        assert_eq!(map(&h.settings, &desk(&[Key::KeyG], &[]), None), Remote::default());
        // A press made while a menu was open is not one when it closes.
        h.menu_open = true;
        h.desk.keys[Key::KeyG as usize] = true;
        h.sample();
        h.menu_open = false;
        assert!(!h.power_up_bar_pressed(None));
        // The bar's control on a gamepad button counts the same.
        h.settings.gamepad.set(Action::PowerUpBar, Some(GamepadBind::Button(PadButton::LeftThumb)));
        let mut pad = Pad::default();
        pad.set_button(PadButton::LeftThumb, true);
        h.desk.keys[Key::KeyG as usize] = false;
        h.power_up_bar_pressed(None);
        assert!(h.power_up_bar_pressed(Some(&pad)));
    }

    #[test]
    fn a_tap_between_samples_counts_once() {
        let mut h = Host::new();
        h.desk.tapped_keys[Key::Space as usize] = true; // pressed and released before the read
        assert_eq!(h.sample().buttons, button::A);
        assert_eq!(h.sample().buttons, 0);
    }
}
