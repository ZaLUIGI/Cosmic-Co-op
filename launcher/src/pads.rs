//! The launcher's gamepads on Linux: read through the system's SDL 3, which the game and the
//! launcher load anyway (`sb4_sdl`, `sb4_input`), instead of through gilrs, which needs libudev's
//! development files and pkg-config to build. A Steam Deck has neither, and building must need
//! nothing from the system.
//!
//! On Windows too, where SDL's library (`SDL3.dll`) is beside the launcher or beside the game (a
//! build puts it beside the game): XInput's gamepads and SDL's, read as the game reads them. gilrs
//! reads there what Windows.Gaming.Input lists, and that left a DualSense on USB out altogether,
//! plugged in before the launcher started or after, while SDL read it at once (19 Dec). Without
//! the library, gilrs reads them as before (`capture.rs`).
//!
//! What the launcher does with a gamepad is the same as with gilrs: a button pressed becomes a menu
//! move (the d-pad, A, B) and a binding for the capture prompt, a stick pushed past the threshold
//! after being at rest becomes one too, the pad touched last is the one the Controls page shows and
//! tests, and a gamepad that is unplugged is forgotten. What is read of the pads is `sb4_input`'s
//! [`Connected`], as the game reads it, so it is the same pad with the same names and kinds.
//!
//! On Android it is as on Linux, with the SDL 3 the app brings.
//!
//! The logic is in [`Watch`], which takes the list of connected gamepads as it is each frame and
//! is tested on every system; `Pads`, which asks SDL (and on Windows XInput) for that list, is for
//! Linux and Windows.

use crate::capture::{AXIS_BIND_THRESHOLD, AXIS_REST_THRESHOLD, Nav, stick_nav};
use sb4_input::{Connected, Pad};
use sb4_settings::{GamepadBind, PadButton, PadKind};

/// The buttons that move through a menu, and where they move.
const MENU: [(PadButton, Nav); 6] = [
    (PadButton::DPadUp, Nav::Up),
    (PadButton::DPadDown, Nav::Down),
    (PadButton::DPadLeft, Nav::Left),
    (PadButton::DPadRight, Nav::Right),
    (PadButton::South, Nav::Select),
    (PadButton::East, Nav::Back),
];

/// What the gamepads did, frame by frame.
#[derive(Default)]
#[cfg_attr(not(any(target_os = "linux", target_os = "android", windows)), allow(dead_code))]
pub struct Watch {
    /// The gamepads as they were the frame before: each by its name and which of that name it
    /// is (two pads of one make have one name, and are two pads), with its axes that have been
    /// at rest since the last binding came from them.
    before: Vec<Was>,
    /// And as they are now.
    now: Vec<Connected>,
    /// The name of the one in use.
    active: Option<String>,
    /// Something bindable the player just did, waiting to be taken by a capture prompt.
    pressed: Option<GamepadBind>,
    /// Menu moves since the interface last asked.
    nav: Vec<Nav>,
    /// And the right stick's (see [`stick_nav`]).
    stick_nav: Vec<Nav>,
}

/// A gamepad as it was the frame before (see [`Watch::before`]).
struct Was {
    name: String,
    nth: usize,
    pad: Pad,
    rested: [bool; 6],
    /// Whether the right stick has been at rest since its last menu move.
    stick_rested: bool,
}

#[cfg_attr(not(any(target_os = "linux", target_os = "android", windows)), allow(dead_code))]
impl Watch {
    pub fn new() -> Watch {
        Watch::default()
    }

    /// Takes the gamepads as they are this frame.
    pub fn update(&mut self, list: Vec<Connected>) {
        // One that is gone is not the one in use any more.
        if self.active.as_ref().is_some_and(|name| !list.iter().any(|pad| &pad.name == name)) {
            self.active = None;
        }
        let mut next = Vec::with_capacity(list.len());
        for (at, connected) in list.iter().enumerate() {
            let nth = list[..at].iter().filter(|pad| pad.name == connected.name).count();
            let was = self.before.iter().find(|was| was.name == connected.name && was.nth == nth);
            // (A pad's first frame is where it starts from: a button held or a stick pushed as
            // it is plugged in is no press. And each pad is told from its own frame before: two
            // of one name, told from one, pressed again at every frame where one held a button.)
            let before = was.map_or(connected.pad, |was| was.pad);
            let mut rested = was.map_or([false; 6], |was| was.rested);
            let mut stick_rested = was.is_some_and(|was| was.stick_rested);
            let mut touched = false;
            for (button, nav) in MENU {
                if connected.pad.button(button) && !before.button(button) {
                    self.nav.push(nav);
                    touched = true;
                }
            }
            let [x, y] = connected.pad.stick(false);
            if let Some(nav) = stick_nav(x, y, &mut stick_rested) {
                self.stick_nav.push(nav);
                touched = true;
            }
            if let Some(bind) = connected.pad.newly_pressed(&before, &mut rested, AXIS_REST_THRESHOLD, AXIS_BIND_THRESHOLD) {
                self.pressed = Some(bind);
                touched = true;
            }
            // Whichever pad the player touches becomes the one shown and tested.
            if touched {
                self.active = Some(connected.name.clone());
            }
            next.push(Was { name: connected.name.clone(), nth, pad: connected.pad, rested, stick_rested });
        }
        self.before = next;
        self.now = list;
        if self.active.is_none() {
            self.active = self.now.first().map(|pad| pad.name.clone());
        }
        // Keep the queues short if nothing is reading them.
        for queue in [&mut self.nav, &mut self.stick_nav] {
            if queue.len() > 16 {
                queue.drain(..queue.len() - 16);
            }
        }
    }

    pub fn take_nav(&mut self) -> Vec<Nav> {
        std::mem::take(&mut self.nav)
    }

    pub fn take_stick_nav(&mut self) -> Vec<Nav> {
        std::mem::take(&mut self.stick_nav)
    }

    pub fn take_pressed(&mut self) -> Option<GamepadBind> {
        self.pressed.take()
    }

    pub fn clear_pressed(&mut self) {
        self.pressed = None;
    }

    /// The gamepad in use.
    fn current(&self) -> Option<&Connected> {
        let name = self.active.as_ref()?;
        self.now.iter().find(|pad| &pad.name == name)
    }

    pub fn name(&self) -> Option<String> {
        self.current().map(|pad| pad.name.clone())
    }

    /// What kind of gamepad the one in use is (an Xbox pad's, with none connected).
    pub fn kind(&self) -> PadKind {
        self.current().map_or_else(PadKind::default, |pad| pad.kind)
    }

    /// The gamepad in use as the game's device tracking takes one: with a button held while any of
    /// its buttons is, or a stick is pushed well clear of rest. None with none connected.
    pub fn connected(&self) -> Vec<Connected> {
        let Some(pad) = self.current() else { return Vec::new() };
        let mut state = Pad::default();
        state.set_button(PadButton::South, pad.pad.in_use());
        vec![Connected { pad: state, kind: pad.kind, name: pad.name.clone(), motion: None }]
    }

    /// Position of the left (`true`) or right stick, each axis in -1.0..1.0, up positive.
    pub fn stick(&self, left: bool) -> (f32, f32) {
        self.current().map_or((0.0, 0.0), |pad| {
            let [x, y] = pad.pad.stick(left);
            (x, y)
        })
    }

    /// True while the input of `bind` is held past `threshold`.
    pub fn is_held(&self, bind: GamepadBind, threshold: f32) -> bool {
        self.current().is_some_and(|pad| pad.pad.is_held(bind, threshold.max(0.05)))
    }
}

/// The gamepads, through SDL 3 (and on Windows XInput's, which SDL leaves to XInput).
#[cfg(any(target_os = "linux", target_os = "android", windows))]
pub struct Pads {
    sdl: Option<sb4_input::SdlPads>,
    #[cfg(windows)]
    xinput: sb4_input::XInputPads,
    watch: Watch,
}

#[cfg(any(target_os = "linux", target_os = "android"))]
impl Default for Pads {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(target_os = "linux", target_os = "android", windows))]
impl Pads {
    /// Without an SDL 3 there are no gamepads in the launcher: the keyboard and mouse do all it
    /// needs, and the game says what is missing.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub fn new() -> Pads {
        let sdl = match sb4_input::SdlPads::new() {
            Ok(sdl) => Some(sdl),
            Err(why) => {
                eprintln!("[launcher] no gamepads: {why}");
                None
            }
        };
        Pads { sdl, watch: Watch::new() }
    }

    /// Windows: XInput's gamepads and SDL's, with SDL's library beside the launcher or in
    /// `game_folder` (the game's own); or why not, where it is in neither (gilrs reads them then).
    #[cfg(windows)]
    pub fn open(game_folder: Option<&std::path::Path>) -> Result<Pads, String> {
        let sdl = match game_folder {
            Some(folder) => sb4_input::SdlPads::new_also_in(folder),
            None => sb4_input::SdlPads::new(),
        }?;
        Ok(Pads { sdl: Some(sdl), xinput: sb4_input::XInputPads::new(), watch: Watch::new() })
    }

    /// Windows: SDL's library loaded but SDL would not start, and why (gilrs takes over then).
    #[cfg(windows)]
    pub fn failed(&self) -> Option<String> {
        self.sdl.as_ref().and_then(sb4_input::SdlPads::failed)
    }

    /// The menu moves made since the last call.
    pub fn take_nav(&mut self) -> Vec<Nav> {
        self.watch.take_nav()
    }

    /// The right stick's menu moves made since the last call.
    pub fn take_stick_nav(&mut self) -> Vec<Nav> {
        self.watch.take_stick_nav()
    }

    /// Reads the gamepads. Call once per frame.
    pub fn poll(&mut self, _now: f64) {
        let Some(sdl) = &self.sdl else { return };
        let mut list = Vec::new();
        #[cfg(windows)]
        self.xinput.read(&mut list);
        sdl.peek(&mut list);
        self.watch.update(list);
    }

    /// Takes the most recent button press or stick push, if there was one since the last call.
    pub fn take_pressed(&mut self) -> Option<GamepadBind> {
        self.watch.take_pressed()
    }

    /// Forgets any press that happened before a capture prompt opened.
    pub fn clear_pressed(&mut self) {
        self.watch.clear_pressed();
    }

    /// Name of the gamepad in use, if one is connected.
    pub fn name(&self) -> Option<String> {
        self.watch.name()
    }

    pub fn kind(&self) -> PadKind {
        self.watch.kind()
    }

    pub fn connected(&self) -> Vec<Connected> {
        self.watch.connected()
    }

    pub fn stick(&self, left: bool) -> (f32, f32) {
        self.watch.stick(left)
    }

    pub fn is_held(&self, bind: GamepadBind, threshold: f32) -> bool {
        self.watch.is_held(bind, threshold)
    }
}

/// The settings screen's binding prompt takes its presses from here.
#[cfg(any(target_os = "linux", target_os = "android"))]
impl sb4_look::settings::PadPresses for Pads {
    fn clear_pressed(&mut self) {
        Pads::clear_pressed(self);
    }

    fn take_pressed(&mut self) -> Option<GamepadBind> {
        Pads::take_pressed(self)
    }
}

/// The Controls page shows this gamepad.
#[cfg(any(target_os = "linux", target_os = "android"))]
impl sb4_look::settings::Pad for Pads {
    fn name(&self) -> Option<String> {
        Pads::name(self)
    }

    fn kind(&self) -> PadKind {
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
    use sb4_settings::{AxisDirection, PadAxis};

    fn pad(name: &str, build: impl FnOnce(&mut Pad)) -> Connected {
        let mut state = Pad::default();
        build(&mut state);
        Connected { pad: state, kind: PadKind::default(), name: name.into(), motion: None }
    }

    #[test]
    fn a_button_pressed_is_a_menu_move_and_a_binding_once() {
        let mut watch = Watch::new();
        watch.update(vec![pad("Deck", |_| {})]);
        assert!(watch.take_nav().is_empty() && watch.take_pressed().is_none());
        let down = || pad("Deck", |p| p.set_button(PadButton::DPadDown, true));
        watch.update(vec![down()]);
        assert_eq!(watch.take_nav(), [Nav::Down]);
        assert_eq!(watch.take_pressed(), Some(GamepadBind::Button(PadButton::DPadDown)));
        // Held on the next frame: not pressed again.
        watch.update(vec![down()]);
        assert!(watch.take_nav().is_empty() && watch.take_pressed().is_none());
        // Let go and press again: again.
        watch.update(vec![pad("Deck", |_| {})]);
        watch.update(vec![pad("Deck", |p| p.set_button(PadButton::South, true))]);
        assert_eq!(watch.take_nav(), [Nav::Select]);
    }

    #[test]
    fn a_stick_pushed_from_rest_is_a_binding_once_until_it_rests_again() {
        let mut watch = Watch::new();
        let pushed = |x: f32| pad("Deck", move |p| p.set_axis(PadAxis::LeftStickX, x));
        watch.update(vec![pushed(0.0)]);
        watch.update(vec![pushed(0.9)]);
        assert_eq!(watch.take_pressed(), Some(GamepadBind::Axis(PadAxis::LeftStickX, AxisDirection::Positive)));
        watch.update(vec![pushed(1.0)]);
        assert_eq!(watch.take_pressed(), None, "still pushed: no second binding");
        watch.update(vec![pushed(0.1)]);
        watch.update(vec![pushed(-0.9)]);
        assert_eq!(watch.take_pressed(), Some(GamepadBind::Axis(PadAxis::LeftStickX, AxisDirection::Negative)));
        // Not so far as to be one.
        watch.update(vec![pushed(0.0)]);
        watch.update(vec![pushed(0.4)]);
        assert_eq!(watch.take_pressed(), None);
        assert_eq!(watch.stick(true), (0.4, 0.0));
    }

    #[test]
    fn the_right_stick_pushed_from_rest_is_one_menu_move_of_its_own() {
        let mut watch = Watch::new();
        let right = |x: f32, y: f32| pad("Deck", move |p| {
            p.set_axis(PadAxis::RightStickX, x);
            p.set_axis(PadAxis::RightStickY, y);
        });
        // Pushed as the pad is first seen: no move until it has been at rest.
        watch.update(vec![right(0.0, 1.0)]);
        watch.update(vec![right(0.0, 1.0)]);
        assert!(watch.take_stick_nav().is_empty());
        watch.update(vec![right(0.0, 0.0)]);
        watch.update(vec![right(0.0, 0.9)]);
        assert_eq!(watch.take_stick_nav(), [Nav::Up]);
        assert!(watch.take_nav().is_empty(), "kept apart from the buttons' moves");
        // Held, or let back only part of the way: no second move.
        watch.update(vec![right(0.0, 1.0)]);
        watch.update(vec![right(0.0, 0.4)]);
        watch.update(vec![right(0.0, 0.9)]);
        assert!(watch.take_stick_nav().is_empty());
        // Back to rest, then down and to the left, more to the left.
        watch.update(vec![right(0.1, 0.0)]);
        watch.update(vec![right(-0.8, -0.7)]);
        assert_eq!(watch.take_stick_nav(), [Nav::Left]);
        watch.update(vec![right(0.0, 0.0)]);
        watch.update(vec![right(0.2, -0.7)]);
        assert_eq!(watch.take_stick_nav(), [Nav::Down]);
        // The left stick moves nothing.
        watch.update(vec![pad("Deck", |p| p.set_axis(PadAxis::LeftStickX, 1.0))]);
        assert!(watch.take_stick_nav().is_empty() && watch.take_nav().is_empty());
    }

    #[test]
    fn two_pads_of_one_name_are_two_pads_and_a_pad_plugged_in_held_is_no_press() {
        let mut watch = Watch::new();
        let (idle, held) = (|| pad("Pad", |_| {}), || pad("Pad", |p| p.set_button(PadButton::South, true)));
        watch.update(vec![idle(), idle()]);
        // The first holds A: pressed once, not again at every frame the second does not.
        watch.update(vec![held(), idle()]);
        assert_eq!(watch.take_nav(), [Nav::Select]);
        assert_eq!(watch.take_pressed(), Some(GamepadBind::Button(PadButton::South)));
        for _ in 0..3 {
            watch.update(vec![held(), idle()]);
        }
        assert!(watch.take_nav().is_empty());
        // A third plugged in with a button held and a stick pushed: where it starts from.
        let third = || pad("Other", |p| {
            p.set_button(PadButton::East, true);
            p.set_axis(PadAxis::LeftStickX, 1.0);
        });
        watch.update(vec![held(), idle(), third()]);
        watch.update(vec![held(), idle(), third()]);
        assert!(watch.take_nav().is_empty() && watch.take_pressed().is_none());
    }

    #[test]
    fn the_pad_touched_last_is_the_one_in_use_and_a_pad_unplugged_is_forgotten() {
        let mut watch = Watch::new();
        watch.update(vec![pad("First", |_| {}), pad("Second", |_| {})]);
        assert_eq!(watch.name().as_deref(), Some("First"));
        watch.update(vec![pad("First", |_| {}), pad("Second", |p| p.set_button(PadButton::North, true))]);
        assert_eq!(watch.name().as_deref(), Some("Second"));
        assert!(watch.is_held(GamepadBind::Button(PadButton::North), 0.5));
        assert!(!watch.is_held(GamepadBind::Button(PadButton::South), 0.5));
        watch.update(vec![pad("First", |_| {})]);
        assert_eq!(watch.name().as_deref(), Some("First"));
        watch.update(Vec::new());
        assert_eq!(watch.name(), None);
        assert_eq!(watch.stick(false), (0.0, 0.0));
        assert!(watch.connected().is_empty() && watch.take_nav().is_empty());
    }

    #[test]
    fn the_pad_in_use_is_told_as_the_game_tells_one_and_the_queue_stays_short() {
        let mut watch = Watch::new();
        watch.update(vec![pad("Deck", |p| p.set_axis(PadAxis::RightStickY, 0.8))]);
        let connected = watch.connected();
        assert_eq!(connected.len(), 1);
        assert!(connected[0].pad.button(PadButton::South), "a stick pushed well clear of rest is a pad in use");
        for round in 0..40 {
            let on = round % 2 == 0;
            watch.update(vec![pad("Deck", |p| p.set_button(PadButton::DPadUp, on))]);
        }
        assert!(watch.take_nav().len() <= 16);
    }
}
