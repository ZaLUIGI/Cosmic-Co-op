//! A phone's touch screen as the Wii Remote and Nunchuk: controls over the picture, and fingers
//! on the picture itself, where the pointer goes.
//!
//! [`Touch`] is told of every finger by the window and says what they hold ([`Held`]) and what
//! else they ask for ([`Said`]). Everything here is in the screen's points, x right and y down.

use crate::button;

/// One of the controls on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    /// The Nunchuk's stick.
    Stick,
    /// The remote's + Control Pad, which turns the camera.
    Cross,
    A,
    B,
    Z,
    C,
    /// Shakes the remote.
    Spin,
    Plus,
    Minus,
    /// Opens the settings menu.
    Menu,
    /// Opens or closes the power-up bar.
    PowerUps,
    /// Opens or closes the list of players.
    Players,
    /// Opens or closes the chat box.
    Chat,
}

/// What is going on in the game, which decides the controls there are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scene {
    /// The game waits in a menu.
    pub menu: bool,
    /// The power-up bar can be opened.
    pub power_ups: bool,
    /// The power-up bar is open, along the screen's lower edge.
    pub bar: bool,
    /// Others are playing too.
    pub online: bool,
    /// The list of players is open, over everything else.
    pub players: bool,
}

impl Scene {
    pub fn has(self, control: Control) -> bool {
        match control {
            Control::Players => self.online,
            _ if self.players => false,
            Control::Chat => self.online,
            Control::PowerUps => self.power_ups && !self.menu,
            // The others would lie over what there is to choose.
            Control::Cross | Control::Z | Control::C | Control::Spin => !self.menu && !self.bar,
            Control::Stick | Control::A | Control::B => !self.bar,
            _ => true,
        }
    }
}

impl Control {
    pub const COUNT: usize = 13;

    /// The remote's or Nunchuk's button it is, for one that is a button.
    pub fn button(self) -> u32 {
        match self {
            Control::A => button::A,
            Control::B => button::B,
            Control::Z => button::Z,
            Control::C => button::C,
            Control::Plus => button::PLUS,
            Control::Minus => button::MINUS,
            _ => 0,
        }
    }

    /// Whether a tap on it does something once, when the finger is lifted.
    fn tapped(self) -> bool {
        matches!(self, Control::Menu | Control::PowerUps | Control::Players | Control::Chat)
    }

    /// A finger on it presses it, and may roll from it onto the ones beside it.
    fn pressed(self) -> bool {
        self.button() != 0 || self == Control::Spin
    }
}

/// Where a control is: a circle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub control: Control,
    pub centre: [f32; 2],
    pub radius: f32,
}

impl Place {
    /// How far `at` is outside of it (less than 0 on it).
    fn past(&self, at: [f32; 2]) -> f32 {
        length([at[0] - self.centre[0], at[1] - self.centre[1]]) - self.radius
    }

    /// How far outside of it a finger still counts as on it, for a finger's width of `reach`.
    fn reach(&self, reach: f32) -> f32 {
        match self.control {
            Control::Stick => self.radius * 0.4,
            _ => reach,
        }
    }

    /// `at` as a stick there would be pushed: x right, y up, within the unit circle.
    fn pushed(&self, at: [f32; 2]) -> [f32; 2] {
        // (All the way a little before the rim: a thumb does not see where it is.)
        let full = self.radius * 0.85;
        let v = [(at[0] - self.centre[0]) / full, (self.centre[1] - at[1]) / full];
        let long = length(v);
        if long > 1.0 { [v[0] / long, v[1] / long] } else { v }
    }
}

fn length(v: [f32; 2]) -> f32 {
    v[0].hypot(v[1])
}

/// The room the controls need at their usual size, in points: the left thumb's and the right
/// thumb's side by side with a gap between, and the higher of the two piles under the top row.
const ROOM: [f32; 2] = [420.0, 272.0];
/// How far beside a button a finger still presses it, in points at the usual size. Two that are
/// next to each other are nearer than twice this: a thumb between them presses both, as for a long
/// jump (Z, and A with it).
const REACH: f32 = 9.0;

/// Where the controls go on a screen of `size` points, clear of its `insets` (left, top, right,
/// bottom), `scale` times their usual size, or as large as there is room for.
pub fn layout(size: [f32; 2], insets: [f32; 4], scale: f32) -> [Place; Control::COUNT] {
    let [left, top, right, bottom] = insets;
    let s = scale.min((size[0] - left - right) / ROOM[0]).min((size[1] - top - bottom) / ROOM[1]).max(0.1);
    // Measured from the corner each is in.
    let place = |control, from_left: bool, from_top: bool, x: f32, y: f32, radius: f32| Place {
        control,
        centre: [if from_left { left + x * s } else { size[0] - right - x * s }, if from_top { top + y * s } else { size[1] - bottom - y * s }],
        radius: radius * s,
    };
    [
        place(Control::Stick, true, false, 84.0, 82.0, 56.0),
        place(Control::Cross, true, false, 58.0, 194.0, 31.0),
        place(Control::A, false, false, 62.0, 64.0, 38.0),
        place(Control::Spin, false, false, 136.0, 47.0, 31.0),
        place(Control::Z, false, false, 52.0, 136.0, 28.0),
        place(Control::B, false, false, 112.0, 114.0, 24.0),
        place(Control::C, false, false, 54.0, 192.0, 21.0),
        place(Control::Plus, false, true, 30.0, 28.0, 18.0),
        place(Control::Minus, false, true, 78.0, 28.0, 18.0),
        place(Control::Menu, true, true, 30.0, 28.0, 18.0),
        place(Control::PowerUps, false, true, 126.0, 28.0, 18.0),
        place(Control::Players, true, true, 78.0, 28.0, 18.0),
        place(Control::Chat, true, true, 126.0, 28.0, 18.0),
    ]
}

/// What the fingers on the controls hold.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    /// Buttons ([`button`]).
    pub buttons: u32,
    /// The Nunchuk's stick, as in [`crate::Remote::stick`].
    pub stick: [f32; 2],
    pub shake: bool,
}

/// What a finger did beside holding a control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Said {
    Nothing,
    /// It tapped this control, one of those that do something once.
    Pressed(Control),
    /// It landed on the picture here.
    Land([f32; 2]),
    /// It was drawn across the picture to here.
    Drag([f32; 2]),
    /// It tapped the picture where it landed.
    Tap,
}

/// How far a finger may wander and still have tapped, in points.
const WANDER: f32 = 14.0;
/// How long it may stay, in seconds, where the game is played: longer and it only points (at the
/// Star Bits it picks up). In a menu it may stay as long as it likes.
const TAP: f64 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
enum On {
    Stick,
    Cross,
    /// The buttons: whichever it is on now.
    Buttons,
    /// A control that does something once, when the finger is lifted from it.
    Tapped(Control),
    /// The picture, where it landed and when.
    Picture { from: [f32; 2], since: f64, wandered: bool },
    /// Nothing: a second one on the picture, or on a control another finger has.
    Nothing,
}

#[derive(Clone, Copy, Debug)]
struct Finger {
    id: u64,
    at: [f32; 2],
    on: On,
}

/// The fingers on the screen, and the controls they may be on.
#[derive(Clone, Debug, Default)]
pub struct Touch {
    /// None while the controls are not shown.
    places: Option<[Place; Control::COUNT]>,
    scene: Scene,
    fingers: Vec<Finger>,
}

impl Touch {
    /// The controls are here from now on, or are not shown. A finger on one that moves away or
    /// goes lets go of it.
    pub fn set(&mut self, places: Option<[Place; Control::COUNT]>, scene: Scene) {
        self.scene = scene;
        if self.places != places {
            self.places = places;
            for finger in &mut self.fingers {
                if !matches!(finger.on, On::Picture { .. }) {
                    finger.on = On::Nothing;
                }
            }
        }
    }

    /// How far beside a button a finger still presses it.
    fn finger_reach(&self) -> f32 {
        // (As large as the controls are: the stick's size says how large.)
        self.place(Control::Stick).map_or(0.0, |stick| REACH * stick.radius / 56.0)
    }

    /// The controls that are shown.
    pub fn shown(&self) -> impl Iterator<Item = &Place> {
        self.places.iter().flatten().filter(|place| self.scene.has(place.control))
    }

    pub fn place(&self, control: Control) -> Option<&Place> {
        self.shown().find(|place| place.control == control)
    }

    /// The control nearest to `at` of those a finger there is on.
    fn control_at(&self, at: [f32; 2]) -> Option<Control> {
        let reach = self.finger_reach();
        let on = self.shown().filter(|place| place.past(at) <= place.reach(reach));
        on.min_by(|a, b| a.past(at).total_cmp(&b.past(at))).map(|place| place.control)
    }

    /// A finger landed at `at`, `now` in seconds on any steady clock.
    pub fn down(&mut self, id: u64, at: [f32; 2], now: f64) -> Said {
        self.fingers.retain(|finger| finger.id != id);
        let has = |on: fn(&On) -> bool| self.fingers.iter().any(|finger| on(&finger.on));
        let on = match self.control_at(at) {
            Some(Control::Stick) if !has(|on| *on == On::Stick) => On::Stick,
            Some(Control::Cross) if !has(|on| *on == On::Cross) => On::Cross,
            Some(control) if control.tapped() => On::Tapped(control),
            Some(control) if control.pressed() => On::Buttons,
            Some(_) => On::Nothing,
            // (The list hears fingers as the mouse they also are.)
            None if !self.scene.players && !has(|on| matches!(on, On::Picture { .. })) => On::Picture { from: at, since: now, wandered: false },
            None => On::Nothing,
        };
        self.fingers.push(Finger { id, at, on });
        if matches!(on, On::Picture { .. }) { Said::Land(at) } else { Said::Nothing }
    }

    pub fn moved(&mut self, id: u64, at: [f32; 2]) -> Said {
        let Some(finger) = self.fingers.iter_mut().find(|finger| finger.id == id) else { return Said::Nothing };
        finger.at = at;
        let On::Picture { from, wandered, .. } = &mut finger.on else { return Said::Nothing };
        *wandered |= length([at[0] - from[0], at[1] - from[1]]) > WANDER;
        // (A finger that rests is never quite still: it points where it landed until it means it.)
        if *wandered { Said::Drag(at) } else { Said::Nothing }
    }

    /// A finger was lifted at `at`; `menu`: the game waits in a menu.
    pub fn up(&mut self, id: u64, at: [f32; 2], now: f64, menu: bool) -> Said {
        let last = self.moved(id, at);
        let Some(i) = self.fingers.iter().position(|finger| finger.id == id) else { return Said::Nothing };
        match self.fingers.remove(i).on {
            On::Tapped(control) if self.control_at(at) == Some(control) => Said::Pressed(control),
            On::Picture { since, wandered: false, .. } if menu || now - since <= TAP => Said::Tap,
            _ => last,
        }
    }

    /// The system took a finger away (a call came in, or the hand's side was on the screen): it did
    /// nothing.
    pub fn canceled(&mut self, id: u64) {
        self.fingers.retain(|finger| finger.id != id);
    }

    /// Every finger is off the screen, or no longer this program's.
    pub fn clear(&mut self) {
        self.fingers.clear();
    }

    /// What the fingers hold now.
    pub fn held(&self) -> Held {
        let mut held = Held::default();
        let reach = self.finger_reach();
        for finger in &self.fingers {
            match finger.on {
                On::Stick => held.stick = self.place(Control::Stick).map_or([0.0; 2], |stick| stick.pushed(finger.at)),
                On::Cross => {
                    let [x, y] = self.place(Control::Cross).map_or([0.0; 2], |cross| cross.pushed(finger.at));
                    if length([x, y]) > 0.3 {
                        held.buttons |= match (x.abs() > y.abs(), x > 0.0, y > 0.0) {
                            (true, true, _) => button::RIGHT,
                            (true, false, _) => button::LEFT,
                            (false, _, true) => button::UP,
                            (false, _, false) => button::DOWN,
                        };
                    }
                }
                On::Buttons => {
                    for place in self.shown().filter(|place| place.control.pressed() && place.past(finger.at) <= reach) {
                        held.buttons |= place.control.button();
                        held.shake |= place.control == Control::Spin;
                    }
                }
                On::Tapped(_) | On::Picture { .. } | On::Nothing => {}
            }
        }
        held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: [f32; 2] = [800.0, 360.0];

    fn shown() -> Touch {
        let mut touch = Touch::default();
        touch.set(Some(layout(PHONE, [0.0; 4], 1.0)), Scene::default());
        touch
    }

    fn at(touch: &Touch, control: Control) -> [f32; 2] {
        touch.place(control).unwrap().centre
    }

    #[test]
    fn the_controls_fit_every_screen_and_none_covers_another() {
        for (size, insets) in [([568.0, 320.0], [0.0; 4]), (PHONE, [44.0, 0.0, 24.0, 16.0]), ([915.0, 412.0], [0.0, 0.0, 48.0, 0.0]), ([1280.0, 800.0], [0.0; 4]), ([480.0, 480.0], [0.0; 4])] {
            for scale in [0.6, 1.0, 1.6] {
                let places = layout(size, insets, scale);
                for (i, a) in places.iter().enumerate() {
                    let [x, y] = a.centre;
                    let inside = x - a.radius >= insets[0] && y - a.radius >= insets[1] && x + a.radius <= size[0] - insets[2] && y + a.radius <= size[1] - insets[3];
                    assert!(inside, "{:?} on {size:?} at {scale}: {a:?}", a.control);
                    for b in &places[i + 1..] {
                        assert!(b.past(a.centre) >= a.radius, "{:?} and {:?} on {size:?} at {scale}", a.control, b.control);
                    }
                }
            }
        }
    }

    #[test]
    fn a_thumb_on_the_stick_pushes_it_and_keeps_it_off_its_rim() {
        let mut touch = shown();
        let [x, y] = at(&touch, Control::Stick);
        assert_eq!(touch.down(1, [x, y], 0.0), Said::Nothing);
        assert_eq!(touch.held(), Held::default());
        touch.moved(1, [x, y - 24.0]);
        let half = touch.held().stick;
        assert!(half[0].abs() < 1e-6 && (0.4..0.6).contains(&half[1]), "{half:?}");
        // Drawn far off, over the middle of the screen: all the way right, and no pointer moves.
        assert_eq!(touch.moved(1, [x + 300.0, y]), Said::Nothing);
        assert_eq!(touch.held().stick, [1.0, 0.0]);
        assert_eq!(touch.up(1, [x + 300.0, y], 0.1, false), Said::Nothing);
        assert_eq!(touch.held(), Held::default());
    }

    #[test]
    fn the_thumbs_work_at_the_same_time_and_one_rolls_from_button_to_button() {
        let mut touch = shown();
        let (stick, a, z) = (at(&touch, Control::Stick), at(&touch, Control::A), at(&touch, Control::Z));
        touch.down(1, [stick[0] - 60.0, stick[1]], 0.0);
        touch.down(2, z, 0.0);
        assert_eq!(touch.held(), Held { buttons: button::Z, stick: [-1.0, 0.0], shake: false });
        // Between the two: a long jump.
        let (za, zr) = ([a[0] - z[0], a[1] - z[1]], touch.place(Control::Z).unwrap().radius);
        let k = (zr + 3.0) / length(za);
        touch.moved(2, [z[0] + za[0] * k, z[1] + za[1] * k]);
        assert_eq!(touch.held().buttons, button::Z | button::A);
        touch.moved(2, a);
        assert_eq!(touch.held().buttons, button::A);
        touch.moved(2, at(&touch, Control::Spin));
        assert_eq!(touch.held(), Held { buttons: 0, stick: [-1.0, 0.0], shake: true });
        touch.up(2, a, 0.1, false);
        assert_eq!(touch.held(), Held { stick: [-1.0, 0.0], ..Held::default() });
    }

    #[test]
    fn the_cross_goes_one_way_at_a_time() {
        let mut touch = shown();
        let [x, y] = at(&touch, Control::Cross);
        touch.down(1, [x, y], 0.0);
        assert_eq!(touch.held().buttons, 0);
        for (to, button) in [([20.0, 6.0], button::RIGHT), ([-20.0, 6.0], button::LEFT), ([4.0, -20.0], button::UP), ([4.0, 40.0], button::DOWN)] {
            touch.moved(1, [x + to[0], y + to[1]]);
            assert_eq!(touch.held().buttons, button, "{to:?}");
        }
    }

    #[test]
    fn a_tap_on_the_picture_is_one_and_a_drag_only_points() {
        let mut touch = shown();
        let middle = [400.0, 150.0];
        assert_eq!(touch.down(1, middle, 5.0), Said::Land(middle));
        // (A second finger there changes nothing.)
        assert_eq!(touch.down(2, [420.0, 100.0], 5.0), Said::Nothing);
        assert_eq!(touch.up(2, [420.0, 100.0], 5.05, false), Said::Nothing);
        assert_eq!(touch.moved(1, [404.0, 151.0]), Said::Nothing);
        assert_eq!(touch.up(1, [404.0, 151.0], 5.1, false), Said::Tap);
        // Held: it pointed. In a menu it chose what it was on.
        touch.down(1, middle, 6.0);
        assert_eq!(touch.up(1, middle, 7.0, false), Said::Nothing);
        touch.down(1, middle, 8.0);
        assert_eq!(touch.up(1, middle, 9.0, true), Said::Tap);
        // Drawn away, and back again.
        touch.down(1, middle, 10.0);
        assert_eq!(touch.moved(1, [460.0, 150.0]), Said::Drag([460.0, 150.0]));
        assert_eq!(touch.up(1, middle, 10.1, true), Said::Drag(middle));
        // Drawn across the controls it still points, and presses none of them.
        touch.down(1, middle, 11.0);
        let a = at(&touch, Control::A);
        assert_eq!(touch.moved(1, a), Said::Drag(a));
        assert_eq!(touch.held(), Held::default());
        assert_eq!(touch.held().buttons, 0);
    }

    #[test]
    fn the_menu_opens_when_the_finger_is_lifted_from_its_button() {
        let mut touch = shown();
        let menu = at(&touch, Control::Menu);
        assert_eq!(touch.down(1, menu, 0.0), Said::Nothing);
        assert_eq!(touch.up(1, menu, 0.1, false), Said::Pressed(Control::Menu));
        touch.down(1, menu, 0.0);
        assert_eq!(touch.up(1, [400.0, 200.0], 0.1, false), Said::Nothing);
    }

    #[test]
    fn in_a_menu_only_what_it_takes_is_there() {
        let mut touch = shown();
        let spin = at(&touch, Control::Spin);
        touch.down(1, spin, 0.0);
        assert!(touch.held().shake);
        touch.set(touch.places, Scene { menu: true, ..Scene::default() });
        assert_eq!(touch.held(), Held::default());
        touch.up(1, spin, 0.1, true);
        // What was under it can be chosen, and A and B still are there.
        assert_eq!(touch.down(1, spin, 1.0), Said::Land(spin));
        assert_eq!(touch.up(1, spin, 1.1, true), Said::Tap);
        let (a, b) = (*touch.place(Control::A).unwrap(), *touch.place(Control::B).unwrap());
        // A thumb between them presses both, as the title screen asks.
        let way = [b.centre[0] - a.centre[0], b.centre[1] - a.centre[1]];
        let k = (a.radius + 4.0) / length(way);
        touch.down(1, [a.centre[0] + way[0] * k, a.centre[1] + way[1] * k], 2.0);
        assert_eq!(touch.held().buttons, button::A | button::B);
    }

    #[test]
    fn the_co_op_controls_are_there_when_they_can_be_used() {
        let extra = [Control::PowerUps, Control::Players, Control::Chat];
        let mut touch = shown();
        assert!(extra.iter().all(|&control| touch.place(control).is_none()));
        let online = Scene { power_ups: true, online: true, ..Scene::default() };
        touch.set(touch.places, online);
        for control in extra {
            let on = at(&touch, control);
            touch.down(1, on, 0.0);
            assert_eq!(touch.held(), Held::default());
            assert_eq!(touch.up(1, on, 0.1, false), Said::Pressed(control));
        }
        // The bar's power-ups are under the thumbs' controls, which make way for them.
        let spin = at(&touch, Control::Spin);
        touch.set(touch.places, Scene { bar: true, ..online });
        assert_eq!(touch.down(1, spin, 0.0), Said::Land(spin));
        assert_eq!(touch.up(1, spin, 0.1, true), Said::Tap);
        assert!(touch.place(Control::PowerUps).is_some());
        touch.set(touch.places, online);
        // With the list open only what closes it is left, and the picture under it hears nothing.
        let a = at(&touch, Control::A);
        touch.set(touch.places, Scene { players: true, ..online });
        assert_eq!(touch.shown().map(|place| place.control).collect::<Vec<_>>(), [Control::Players]);
        assert_eq!(touch.down(1, a, 1.0), Said::Nothing);
        assert_eq!(touch.held(), Held::default());
    }

    #[test]
    fn what_goes_away_holds_nothing() {
        let mut touch = shown();
        let (a, stick) = (at(&touch, Control::A), at(&touch, Control::Stick));
        touch.down(1, a, 0.0);
        touch.canceled(1);
        assert_eq!(touch.held(), Held::default());
        assert_eq!(touch.up(1, a, 0.1, false), Said::Nothing);
        // Hidden while held (a gamepad is played on), and shown again: held no more.
        touch.down(1, a, 0.0);
        touch.down(2, [stick[0] + 30.0, stick[1]], 0.0);
        touch.set(None, Scene::default());
        assert_eq!(touch.held(), Held::default());
        touch.set(Some(layout(PHONE, [0.0; 4], 1.0)), Scene::default());
        assert_eq!(touch.held(), Held::default());
        // With no controls there is only the picture.
        touch.clear();
        touch.set(None, Scene::default());
        assert_eq!(touch.down(3, a, 0.0), Said::Land(a));
    }
}
