//! The headset's controllers as a Wii Remote (right hand) and Nunchuk (left hand).
//!
//! Right hand: trigger B, A (or the trackpad's click) A, B the spin, the stick the D-pad, the
//! stick's click 1, and the controller itself points at the screen. Left hand: the stick is the
//! Nunchuk's, trigger Z, grip C, X (or A) minus, Y (or B) plus; its stick's click, held, is the
//! PC port's fast-forward (the 2 button, which the game does not use, has none). Either menu
//! button is plus. A quick swing of either hand is a shake (the spin). Turning the right hand
//! tilts the remote, as a gamepad's lean does ([`lean_of`]): it steers the Star Ball and
//! Fluzzard. Holding both grips for a second puts the view straight again.
//!
//! The PC port's own menus read them as menus are read: either stick to move, A or X to choose,
//! B, Y or a menu button to go back; both sticks pressed together (held) open the settings menu.
//! Vive wands and the simple controller, with no click on both sticks, open it with both menu
//! buttons instead (see [`MenuButtons`]).
//!
//! What each input does is also what the button prompts show for these controllers
//! (`sb4_settings::VrPad::shown`, to be changed with [`Controls::read`]); a test here holds
//! the prompts to inputs the controllers are bound by.

use crate::screen::Screen;
use openxr as xr;
use sb4_input::{Nav, Remote, button};
use sb4_settings::VrPad;
use std::io::Write;

/// Trigger and grip pulls count as pressed past the first and let go below the second.
const PRESS: (f32, f32) = (0.55, 0.35);
/// The same for a grip read by how hard it is squeezed (Index controllers). They are strapped to
/// the hand and feel its fingers: what they give as the grip's value is how closed the hand is,
/// which just holding one brings past [`PRESS`] (C was held for as long as a player had the left
/// one in hand). How hard it is squeezed stays at 0 until the hand presses.
const SQUEEZE: (f32, f32) = (0.3, 0.15);
/// The grip's input on Index controllers, and what is read where a runtime does not have it.
const SQUEEZE_FORCE: &str = "input/squeeze/force";
const SQUEEZE_VALUE: &str = "input/squeeze/value";
/// The stick, as the D-pad, presses a direction past this.
const DPAD: f32 = 0.6;
/// VR's full dive: the right stick across turns past this.
const TURN_DEAD: f32 = 0.2;
/// A hand moving faster than this, in metres a second, is a shake.
const SHAKE_SPEED: f32 = 2.2;
/// Both grips held this long recentre the view, in seconds.
const RECENTER_HOLD: f64 = 1.0;
/// Once the runtime has said which controllers are in use, it is asked again every this many
/// readings: they can be swapped for others while playing. Until it has (it only knows once
/// a reading has been taken with the controllers on), it is asked at every reading.
const KIND_EVERY: u32 = 120;
/// On controllers that open the settings menu with both menu buttons ([`MenuButtons`]): how
/// long after it is pressed a menu button counts, so that the other can join it first, and
/// how long it counts at the least, in nanoseconds.
const MENU_WAIT: i64 = 100_000_000;
const MENU_LEAST: i64 = 50_000_000;
/// A menu button seen held this long ago, and let go since, is forgotten rather than counted:
/// the controller was not read meanwhile.
const MENU_STALE: i64 = 500_000_000;

const LEFT: usize = 0;
const RIGHT: usize = 1;

/// What the controllers say this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    /// The remote and Nunchuk they stand for, if a controller is in use.
    pub remote: Option<Remote>,
    /// Both grips have been held long enough: put the view straight (once per hold).
    pub recenter: bool,
    /// The controllers as a menu reads them.
    pub nav: Nav,
    /// The kind of controllers they are, as the runtime last said (Touch until it has).
    pub kind: VrPad,
    /// The left stick's click held on its own: fast-forward (with the right one too it opens
    /// the settings menu instead, see [`sb4_input::StickAlone`]).
    pub fast_forward: bool,
    /// VR's full dive: the right stick across, -1 (left) to 1 (right), the turn it asks for (it
    /// is then not the D-pad's left and right).
    pub turn: f32,
    /// The left and right hands' grips in the seat's space: where each is, in metres, and its
    /// turn (x, y, z, w); `None` while it is not seen.
    pub hands: [Option<([f32; 3], [f32; 4])>; 2],
    /// The right hand's aim in the seat's space: where it is and which way it points (of length
    /// 1); `None` while it is not seen.
    pub aim: Option<([f32; 3], [f32; 3])>,
}

pub(crate) struct Controls {
    set: xr::ActionSet,
    // Kept for as long as the hands' spaces made from them are used.
    #[allow(dead_code)]
    grip: xr::Action<xr::Posef>,
    #[allow(dead_code)]
    aim: xr::Action<xr::Posef>,
    trigger: xr::Action<f32>,
    squeeze: xr::Action<f32>,
    stick: xr::Action<xr::Vector2f>,
    stick_click: xr::Action<bool>,
    primary: xr::Action<bool>,
    secondary: xr::Action<bool>,
    menu: xr::Action<bool>,
    haptic: xr::Action<xr::Haptic>,
    hands: [xr::Path; 2],
    grip_spaces: [xr::Space; 2],
    aim_spaces: [xr::Space; 2],
    /// Trigger and grip of each hand, as pressed or not (see [`PRESS`]).
    held: [[bool; 2]; 2],
    /// Index controllers' grips are read by how hard they are squeezed (see [`SQUEEZE`]).
    squeeze_by_force: bool,
    /// When both grips were first held together, and whether that hold has recentred already.
    grips_since: Option<(xr::Time, bool)>,
    rumbling: bool,
    kind: VrPad,
    /// Readings taken since the runtime was last asked for the kind.
    since_kind: u32,
    menus: MenuButtons,
    fast: sb4_input::StickAlone,
    /// VR's full dive: the right stick across turns the player.
    pub(crate) turning: bool,
    /// VR's full dive: the screen goes with the head, from this place in the seat's space, and is
    /// turned by its turn (see `Session::set_pointer_from`).
    pub(crate) pointer_from: [f32; 3],
    pub(crate) pointer_turn: Option<[f32; 4]>,
}

/// An action, where bindings are suggested for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum A {
    Grip,
    Aim,
    Trigger,
    Squeeze,
    Stick,
    StickClick,
    Primary,
    Secondary,
    Menu,
    Haptic,
}

/// Which input of each hand goes to which action, for every controller suggested: (action,
/// left hand's input, right hand's input).
type Suggested = Vec<(A, Option<&'static str>, Option<&'static str>)>;

/// The controllers the common runtimes know, each with its inputs' bindings.
fn profiles() -> [(&'static str, Suggested); 5] {
    [
        (
            "/interaction_profiles/oculus/touch_controller",
            vec![
                (A::Trigger, Some("input/trigger/value"), Some("input/trigger/value")),
                (A::Squeeze, Some("input/squeeze/value"), Some("input/squeeze/value")),
                (A::Stick, Some("input/thumbstick"), Some("input/thumbstick")),
                (A::StickClick, Some("input/thumbstick/click"), Some("input/thumbstick/click")),
                (A::Primary, Some("input/x/click"), Some("input/a/click")),
                (A::Secondary, Some("input/y/click"), Some("input/b/click")),
                (A::Menu, Some("input/menu/click"), None),
            ],
        ),
        (
            "/interaction_profiles/valve/index_controller",
            vec![
                (A::Trigger, Some("input/trigger/value"), Some("input/trigger/value")),
                (A::Squeeze, Some(SQUEEZE_FORCE), Some(SQUEEZE_FORCE)),
                (A::Stick, Some("input/thumbstick"), Some("input/thumbstick")),
                (A::StickClick, Some("input/thumbstick/click"), Some("input/thumbstick/click")),
                (A::Primary, Some("input/a/click"), Some("input/a/click")),
                (A::Secondary, Some("input/b/click"), Some("input/b/click")),
            ],
        ),
        (
            "/interaction_profiles/htc/vive_controller",
            vec![
                (A::Trigger, Some("input/trigger/value"), Some("input/trigger/value")),
                (A::Squeeze, Some("input/squeeze/click"), Some("input/squeeze/click")),
                (A::Stick, Some("input/trackpad"), Some("input/trackpad")),
                (A::StickClick, Some("input/trackpad/click"), None),
                (A::Primary, None, Some("input/trackpad/click")),
                (A::Menu, Some("input/menu/click"), Some("input/menu/click")),
            ],
        ),
        (
            "/interaction_profiles/microsoft/motion_controller",
            vec![
                (A::Trigger, Some("input/trigger/value"), Some("input/trigger/value")),
                (A::Squeeze, Some("input/squeeze/click"), Some("input/squeeze/click")),
                (A::Stick, Some("input/thumbstick"), Some("input/thumbstick")),
                (A::StickClick, Some("input/thumbstick/click"), Some("input/thumbstick/click")),
                (A::Primary, Some("input/trackpad/click"), Some("input/trackpad/click")),
                (A::Menu, Some("input/menu/click"), Some("input/menu/click")),
            ],
        ),
        (
            "/interaction_profiles/khr/simple_controller",
            vec![
                (A::Trigger, Some("input/select/click"), None),
                (A::Primary, None, Some("input/select/click")),
                (A::Menu, Some("input/menu/click"), Some("input/menu/click")),
            ],
        ),
    ]
}

fn fail(what: &'static str) -> impl Fn(xr::sys::Result) -> String {
    move |e| format!("VR controllers: {what}: {e}")
}

impl Controls {
    /// The actions and their suggested bindings, made before the session starts.
    pub(crate) fn actions(instance: &xr::Instance) -> Result<Unattached, String> {
        let hands = [
            instance.string_to_path("/user/hand/left").map_err(fail("hand path"))?,
            instance.string_to_path("/user/hand/right").map_err(fail("hand path"))?,
        ];
        let set = instance.create_action_set("play", "Play", 0).map_err(fail("action set"))?;
        let make = |e| fail("action")(e);
        let mut u = Unattached {
            grip: set.create_action("grip", "Hand position", &hands).map_err(make)?,
            aim: set.create_action("aim", "Pointing", &hands).map_err(make)?,
            trigger: set.create_action("trigger", "Trigger", &hands).map_err(make)?,
            squeeze: set.create_action("squeeze", "Grip", &hands).map_err(make)?,
            stick: set.create_action("stick", "Stick", &hands).map_err(make)?,
            stick_click: set.create_action("stick_click", "Stick press", &hands).map_err(make)?,
            primary: set.create_action("primary", "A or X", &hands).map_err(make)?,
            secondary: set.create_action("secondary", "B or Y", &hands).map_err(make)?,
            menu: set.create_action("menu", "Menu", &hands).map_err(make)?,
            haptic: set.create_action("rumble", "Rumble", &hands).map_err(make)?,
            set,
            hands,
            squeeze_by_force: true,
        };
        u.suggest(instance);
        Ok(u)
    }
}

/// The actions before the session exists.
pub(crate) struct Unattached {
    set: xr::ActionSet,
    grip: xr::Action<xr::Posef>,
    aim: xr::Action<xr::Posef>,
    trigger: xr::Action<f32>,
    squeeze: xr::Action<f32>,
    stick: xr::Action<xr::Vector2f>,
    stick_click: xr::Action<bool>,
    primary: xr::Action<bool>,
    secondary: xr::Action<bool>,
    menu: xr::Action<bool>,
    haptic: xr::Action<xr::Haptic>,
    hands: [xr::Path; 2],
    squeeze_by_force: bool,
}

impl Unattached {
    /// Suggests bindings for the controllers the common runtimes know. A runtime that does not
    /// know a controller, or one of its inputs, turns that one down; the others still count.
    fn suggest(&mut self, instance: &xr::Instance) {
        for (profile, list) in &profiles() {
            let mut suggested = self.suggest_for(instance, profile, list);
            // (One input a runtime does not have costs the controller all of its own.)
            if suggested.is_err() && list.iter().any(|&(_, left, _)| left == Some(SQUEEZE_FORCE)) {
                let list = without_force(list);
                suggested = self.suggest_for(instance, profile, &list);
                self.squeeze_by_force = false;
            }
            if let Err(e) = suggested {
                let _ = writeln!(std::io::stderr(), "[vr] the runtime turned down the bindings for {profile}: {e}");
            }
        }
    }

    fn suggest_for(&self, instance: &xr::Instance, profile: &str, list: &Suggested) -> xr::Result<()> {
        let common: [(A, Option<&str>, Option<&str>); 3] = [
            (A::Grip, Some("input/grip/pose"), Some("input/grip/pose")),
            (A::Aim, Some("input/aim/pose"), Some("input/aim/pose")),
            (A::Haptic, Some("output/haptic"), Some("output/haptic")),
        ];
        let mut bindings = Vec::new();
        for &(action, left, right) in common.iter().chain(list.iter()) {
            for (hand, input) in [("left", left), ("right", right)] {
                let Some(input) = input else { continue };
                let Ok(path) = instance.string_to_path(&format!("/user/hand/{hand}/{input}")) else { continue };
                bindings.push(match action {
                    A::Grip => xr::Binding::new(&self.grip, path),
                    A::Aim => xr::Binding::new(&self.aim, path),
                    A::Trigger => xr::Binding::new(&self.trigger, path),
                    A::Squeeze => xr::Binding::new(&self.squeeze, path),
                    A::Stick => xr::Binding::new(&self.stick, path),
                    A::StickClick => xr::Binding::new(&self.stick_click, path),
                    A::Primary => xr::Binding::new(&self.primary, path),
                    A::Secondary => xr::Binding::new(&self.secondary, path),
                    A::Menu => xr::Binding::new(&self.menu, path),
                    A::Haptic => xr::Binding::new(&self.haptic, path),
                });
            }
        }
        let profile = instance.string_to_path(profile)?;
        instance.suggest_interaction_profile_bindings(profile, &bindings)
    }

    /// Attaches the actions to the session and makes the hands' spaces.
    pub(crate) fn attach<G: xr::Graphics>(self, session: &xr::Session<G>) -> Result<Controls, String> {
        session.attach_action_sets(&[&self.set]).map_err(fail("attach"))?;
        let space = |action: &xr::Action<xr::Posef>, hand| action.create_space(session, hand, xr::Posef::IDENTITY).map_err(fail("hand space"));
        let grip_spaces = [space(&self.grip, self.hands[LEFT])?, space(&self.grip, self.hands[RIGHT])?];
        let aim_spaces = [space(&self.aim, self.hands[LEFT])?, space(&self.aim, self.hands[RIGHT])?];
        Ok(Controls {
            set: self.set,
            grip: self.grip,
            aim: self.aim,
            trigger: self.trigger,
            squeeze: self.squeeze,
            stick: self.stick,
            stick_click: self.stick_click,
            primary: self.primary,
            secondary: self.secondary,
            menu: self.menu,
            haptic: self.haptic,
            hands: self.hands,
            grip_spaces,
            aim_spaces,
            held: [[false; 2]; 2],
            squeeze_by_force: self.squeeze_by_force,
            grips_since: None,
            rumbling: false,
            kind: VrPad::default(),
            since_kind: KIND_EVERY,
            menus: MenuButtons::default(),
            fast: sb4_input::StickAlone::default(),
            turning: false,
            pointer_from: [0.0; 3],
            pointer_turn: None,
        })
    }
}

impl Controls {
    /// While the session is not focused (the runtime's own menu is up): nothing is held, so that
    /// a hold begun before does not count on after it (both grips, held through, recentred at
    /// once on coming back).
    pub(crate) fn release(&mut self) {
        self.held = [[false; 2]; 2];
        self.grips_since = None;
    }

    /// Reads the controllers for the frame shown at `time`, as seen from `seat`, pointing at
    /// `screen`.
    pub(crate) fn read<G: xr::Graphics>(&mut self, session: &xr::Session<G>, seat: &xr::Space, time: xr::Time, screen: &Screen) -> Reading {
        if session.sync_actions(&[xr::ActiveActionSet::new(&self.set)]).is_err() {
            return Reading { kind: self.kind, ..Reading::default() };
        }
        self.since_kind = self.since_kind.saturating_add(1);
        if self.since_kind >= KIND_EVERY {
            // The right hand's, or the left's when only that one is on.
            let named = [RIGHT, LEFT].into_iter().find_map(|hand| {
                let profile = session.current_interaction_profile(self.hands[hand]).ok().filter(|p| *p != xr::Path::NULL)?;
                session.instance().path_to_string(profile).ok()
            });
            if let Some(profile) = named {
                self.kind = VrPad::detect(&profile);
                self.since_kind = 0;
            }
        }
        let mut remote = Remote::default();
        let mut active = false;
        let mut flag = |action: &xr::Action<bool>, hand: usize| {
            action.state(session, self.hands[hand]).map(|s| {
                active |= s.is_active;
                s.is_active && s.current_state
            })
        };
        let mut values = [[0.0f32; 2]; 2];
        let mut sticks = [[0.0f32; 2]; 2];
        let mut buttons = [[false; 4]; 2];
        for hand in [LEFT, RIGHT] {
            let path = self.hands[hand];
            for (k, action) in [&self.trigger, &self.squeeze].into_iter().enumerate() {
                if let Ok(s) = action.state(session, path)
                    && s.is_active
                {
                    values[hand][k] = s.current_state;
                }
            }
            if let Ok(s) = self.stick.state(session, path)
                && s.is_active
            {
                sticks[hand] = [s.current_state.x, s.current_state.y];
            }
            for (k, action) in [&self.primary, &self.secondary, &self.menu, &self.stick_click].into_iter().enumerate() {
                buttons[hand][k] = flag(action, hand).unwrap_or(false);
            }
        }
        let squeeze = if self.kind == VrPad::Index && self.squeeze_by_force { SQUEEZE } else { PRESS };
        for hand in [LEFT, RIGHT] {
            for (k, past) in [PRESS, squeeze].into_iter().enumerate() {
                self.held[hand][k] = held_at(self.held[hand][k], values[hand][k], past);
            }
            active |= values[hand].iter().any(|&v| v > 0.0) || sticks[hand] != [0.0, 0.0];
        }
        let [left, right] = buttons;
        let [l_held, r_held] = self.held;
        // Both sticks pressed together open the settings menu: not 1 and 2 for the game. Where
        // there are no two sticks to click, both menu buttons do, and neither is plus or back.
        let options = left[3] && right[3];
        let (menus, both_menus) = match self.kind {
            VrPad::Wand | VrPad::Simple => self.menus.read([left[2], right[2]], time.as_nanos()),
            _ => ([left[2], right[2]], false),
        };
        let mut set = |on: bool, bit: u32| {
            if on {
                remote.buttons |= bit;
            }
        };
        // Right hand: the remote.
        set(r_held[0], button::B);
        set(right[0], button::A);
        set(right[3] && !options, button::ONE);
        set(menus[RIGHT], button::PLUS);
        let [x, y] = sticks[RIGHT];
        let turn = if self.turning && x.abs() > TURN_DEAD { (x - TURN_DEAD * x.signum()) / (1.0 - TURN_DEAD) } else { 0.0 };
        set(!self.turning && x < -DPAD, button::LEFT);
        set(!self.turning && x > DPAD, button::RIGHT);
        set(y > DPAD, button::UP);
        set(y < -DPAD, button::DOWN);
        // Left hand: the Nunchuk.
        set(l_held[0], button::Z);
        set(l_held[1], button::C);
        set(left[0], button::MINUS);
        set(left[1] || menus[LEFT], button::PLUS);
        let fast_forward = self.fast.read(left[3], right[3], time.as_nanos());
        remote.stick = clamp_unit(sticks[LEFT]);
        remote.shake = right[1];
        // A swing of either hand.
        for hand in [LEFT, RIGHT] {
            if let Ok((_, velocity)) = self.grip_spaces[hand].relate(seat, time)
                && velocity.velocity_flags.contains(xr::SpaceVelocityFlags::LINEAR_VALID)
            {
                let v = velocity.linear_velocity;
                remote.shake |= (v.x * v.x + v.y * v.y + v.z * v.z).sqrt() > SHAKE_SPEED;
            }
        }
        // The right hand points.
        if let Ok(aim) = self.aim_spaces[RIGHT].locate(seat, time) {
            let valid = xr::SpaceLocationFlags::POSITION_VALID | xr::SpaceLocationFlags::ORIENTATION_VALID;
            if aim.location_flags.contains(valid) {
                let p = aim.pose.position;
                let (mut at, mut forward) = ([p.x, p.y, p.z], rotate(aim.pose.orientation, [0.0, 0.0, -1.0]));
                // (Into the screen's own space: from where the head is, turned by it.)
                let from = self.pointer_from;
                at = [at[0] - from[0], at[1] - from[1], at[2] - from[2]];
                if let Some(t) = self.pointer_turn {
                    let back = xr::Quaternionf { x: -t[0], y: -t[1], z: -t[2], w: t[3] };
                    (at, forward) = (rotate(back, at), rotate(back, forward));
                }
                remote.pointer = screen.hit(at, forward);
                remote.lean = Some(lean_of(aim.pose.orientation));
            }
        }
        // Both grips held a while: put the view straight, once.
        let aim = self.aim_spaces[RIGHT].locate(seat, time).ok().filter(|a| a.location_flags.contains(xr::SpaceLocationFlags::POSITION_VALID | xr::SpaceLocationFlags::ORIENTATION_VALID)).map(|a| {
            let p = a.pose.position;
            ([p.x, p.y, p.z], rotate(a.pose.orientation, [0.0, 0.0, -1.0]))
        });
        let mut recenter = false;
        if l_held[1] && r_held[1] {
            let (since, done) = *self.grips_since.get_or_insert((time, false));
            if !done && (time.as_nanos() - since.as_nanos()) as f64 / 1e9 >= RECENTER_HOLD {
                recenter = true;
                self.grips_since = Some((since, true));
            }
        } else {
            self.grips_since = None;
        }
        let nav = Nav::from_stick(sticks[LEFT]).or(Nav::from_stick(sticks[RIGHT])).or(Nav {
            accept: left[0] || right[0],
            // The upper buttons, or a menu button (all there is on a wand).
            back: left[1] || right[1] || menus[LEFT] || menus[RIGHT],
            both_sticks: options || both_menus,
            ..Nav::default()
        });
        let hands = [LEFT, RIGHT].map(|hand| {
            let grip = self.grip_spaces[hand].locate(seat, time).ok()?;
            let valid = xr::SpaceLocationFlags::POSITION_VALID | xr::SpaceLocationFlags::ORIENTATION_VALID;
            let (p, o) = (grip.pose.position, grip.pose.orientation);
            grip.location_flags.contains(valid).then_some(([p.x, p.y, p.z], [o.x, o.y, o.z, o.w]))
        });
        Reading { remote: active.then_some(remote), recenter, nav, kind: self.kind, fast_forward, turn, hands, aim }
    }

    /// Makes the right controller rumble (the remote's motor) or stops it.
    pub(crate) fn rumble<G: xr::Graphics>(&mut self, session: &xr::Session<G>, on: bool) {
        let hand = self.hands[RIGHT];
        if on {
            // Short pulses, renewed each frame while on, so it never runs on past the game's say.
            let pulse = xr::HapticVibration::new().amplitude(0.6).frequency(xr::FREQUENCY_UNSPECIFIED).duration(xr::Duration::from_nanos(60_000_000));
            let _ = self.haptic.apply_feedback(session, hand, &pulse);
        } else if self.rumbling {
            let _ = self.haptic.stop_feedback(session, hand);
        }
        self.rumbling = on;
    }
}

/// Whether a pull that was `held` or not still is, now at `value`: past the first of `past` it is,
/// below the second it is let go.
fn held_at(held: bool, value: f32, past: (f32, f32)) -> bool {
    value > if held { past.1 } else { past.0 }
}

/// A controller's inputs with the grip read by its value, for a runtime that does not give how
/// hard it is squeezed.
fn without_force(list: &Suggested) -> Suggested {
    let value = |input: Option<&'static str>| if input == Some(SQUEEZE_FORCE) { Some(SQUEEZE_VALUE) } else { input };
    list.iter().map(|&(action, left, right)| (action, value(left), value(right))).collect()
}

fn clamp_unit(v: [f32; 2]) -> [f32; 2] {
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if len > 1.0 { [v[0] / len, v[1] / len] } else { v }
}

/// How far a controller turned by `orientation` is leant, as a gamepad's sensors give it
/// (`sb4_input::motion::lean`): rolled to the right and tipped forwards (its nose down), in
/// radians, from which way is up as the controller sees it. A controller's axes are a pad's: x
/// to its right, y up out of its top, z back towards the hand. The ride takes the lean from how
/// the controller is held when it starts, so it is the turn from there that steers.
pub(crate) fn lean_of(orientation: xr::Quaternionf) -> [f32; 2] {
    let o = orientation;
    let up = rotate(xr::Quaternionf { x: -o.x, y: -o.y, z: -o.z, w: o.w }, [0.0, 1.0, 0.0]);
    sb4_input::motion::lean(up)
}

/// `v` turned by the unit quaternion `q`.
pub(crate) fn rotate(q: xr::Quaternionf, v: [f32; 3]) -> [f32; 3] {
    let (x, y, z, w) = (q.x, q.y, q.z, q.w);
    // v + 2w(u × v) + 2u × (u × v), with u = (x, y, z).
    let u = [x, y, z];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let t = cross(u, v).map(|c| 2.0 * c);
    let ut = cross(u, t);
    [v[0] + w * t[0] + ut[0], v[1] + w * t[1] + ut[1], v[2] + w * t[2] + ut[2]]
}

/// The two menu buttons of controllers with no click on both sticks (Vive wands, the simple
/// controller), which open the settings menu with both pressed together and held instead. So
/// that pressing the two is not also plus for the game, or back in a menu, a menu button counts
/// [`MENU_WAIT`] after it is pressed until as long after it is let go (and [`MENU_LEAST`] at the
/// least), and not at all when the other is pressed meanwhile: then neither counts until it is
/// let go.
#[derive(Default)]
struct MenuButtons {
    presses: [Option<MenuPress>; 2],
}

#[derive(Clone, Copy)]
struct MenuPress {
    /// When it was pressed and let go (if it has been), in nanoseconds.
    from: i64,
    to: Option<i64>,
    /// When it was last seen held.
    seen: i64,
    /// The other button was pressed while it was held.
    both: bool,
    /// It has counted as pressed: a press that has not counts once, however late the reading
    /// that sees it is.
    shown: bool,
}

impl MenuButtons {
    /// Takes the buttons as `held` at `now` (nanoseconds); gives whether each counts as pressed,
    /// and whether the two are held together.
    fn read(&mut self, held: [bool; 2], now: i64) -> ([bool; 2], bool) {
        let both = held[LEFT] && held[RIGHT];
        for (slot, &held) in self.presses.iter_mut().zip(&held) {
            match slot {
                Some(press) if press.to.is_none() => {
                    if held {
                        press.seen = now;
                    } else if now - press.seen > MENU_STALE {
                        // Not read for long (the controller was another kind meanwhile): what
                        // it was doing then is not news now.
                        *slot = None;
                    } else {
                        press.to = Some(now);
                    }
                }
                // Pressed (again).
                _ if held => *slot = Some(MenuPress { from: now, to: None, seen: now, both: false, shown: false }),
                _ => {}
            }
            if let Some(press) = slot.as_mut().filter(|press| both && press.to.is_none()) {
                press.both = true;
            }
        }
        let counts = self.presses.map(|press| {
            press.is_some_and(|press| {
                let until = press.to.map(|to| to.max(press.from + MENU_LEAST) + MENU_WAIT);
                !press.both && now >= press.from + MENU_WAIT && (until.is_none_or(|until| now < until) || !press.shown)
            })
        });
        for (slot, counted) in self.presses.iter_mut().zip(counts) {
            if let Some(press) = slot.as_mut() {
                press.shown |= counted;
            }
            if slot.is_some_and(|press| (press.shown || press.both) && press.to.is_some_and(|to| now >= to.max(press.from + MENU_LEAST) + MENU_WAIT)) {
                *slot = None;
            }
        }
        (counts, both)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_menu_buttons_together_are_neither_plus_nor_back() {
        const MS: i64 = 1_000_000;
        let mut menus = MenuButtons::default();
        let mut at = |held, ms| menus.read(held, ms * MS);
        // One alone counts a moment after it is pressed, until as long after it is let go.
        assert_eq!(at([false, true], 0), ([false, false], false));
        assert_eq!(at([false, true], 90), ([false, false], false));
        assert_eq!(at([false, true], 100), ([false, true], false));
        assert_eq!(at([false, false], 300), ([false, true], false));
        assert_eq!(at([false, false], 399), ([false, true], false));
        assert_eq!(at([false, false], 400), ([false, false], false));
        // A tap as short as a frame still counts for a while.
        assert_eq!(at([true, false], 1000), ([false, false], false));
        assert_eq!(at([false, false], 1010), ([false, false], false));
        assert_eq!(at([false, false], 1100), ([true, false], false));
        assert_eq!(at([false, false], 1149), ([true, false], false));
        assert_eq!(at([false, false], 1160), ([false, false], false));
        // The two pressed one just after the other: neither counts, while held or after, and
        // the two count as held together.
        assert_eq!(at([true, false], 2000), ([false, false], false));
        assert_eq!(at([true, true], 2040), ([false, false], true));
        assert_eq!(at([true, true], 2900), ([false, false], true));
        assert_eq!(at([false, true], 3000), ([false, false], false));
        assert_eq!(at([false, false], 3010), ([false, false], false));
        assert_eq!(at([false, false], 3200), ([false, false], false));
        // One held a while is plus (or back) until the other joins it.
        assert_eq!(at([true, false], 4000), ([false, false], false));
        assert_eq!(at([true, false], 4200), ([true, false], false));
        assert_eq!(at([true, true], 4300), ([false, false], true));
        assert_eq!(at([false, false], 4400), ([false, false], false));
        assert_eq!(at([false, false], 4600), ([false, false], false));
        // And afterwards a press counts as before.
        assert_eq!(at([false, true], 5000), ([false, false], false));
        assert_eq!(at([false, true], 5100), ([false, true], false));
        assert_eq!(at([false, false], 5200), ([false, true], false));
        assert_eq!(at([false, false], 5400), ([false, false], false));
        // A tap that the next reading comes too late to count in time counts once all the same.
        assert_eq!(at([true, false], 6000), ([false, false], false));
        assert_eq!(at([false, false], 6010), ([false, false], false));
        assert_eq!(at([false, false], 6300), ([true, false], false));
        assert_eq!(at([false, false], 6310), ([false, false], false));
        // One seen held before the readings stopped for a while, and let go when they start
        // again, is not counted then.
        assert_eq!(at([false, true], 7000), ([false, false], false));
        assert_eq!(at([false, false], 8000), ([false, false], false));
        assert_eq!(at([false, false], 8100), ([false, false], false));
    }

    #[test]
    fn an_index_controller_just_held_presses_no_grip() {
        // Its grip is read by how hard it is squeezed, on both hands, and no other controller's is
        // (they do not have that input: one that is not there costs a controller all of its own).
        for (profile, list) in &profiles() {
            let grips = list.iter().find(|&&(action, ..)| action == A::Squeeze).map(|&(_, left, right)| (left, right));
            let by_force = grips == Some((Some(SQUEEZE_FORCE), Some(SQUEEZE_FORCE)));
            assert_eq!(by_force, profile.contains("valve/index"), "{profile}: {grips:?}");
            let plain = without_force(list);
            assert!(!plain.iter().any(|&(_, left, right)| [left, right].contains(&Some(SQUEEZE_FORCE))), "{profile}");
            assert_eq!(plain.len(), list.len());
        }
        // A squeeze, and one that eases a little without letting go.
        let mut held = false;
        for (value, expected) in [(0.0, false), (0.1, false), (0.25, false), (0.35, true), (0.2, true), (0.1, false), (0.25, false), (1.0, true), (0.0, false)] {
            held = held_at(held, value, SQUEEZE);
            assert_eq!(held, expected, "at {value}");
        }
    }

    #[test]
    fn turns_vectors_by_quaternions() {
        // A quarter turn to the left about Y takes straight ahead (-Z) to the left (-X).
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let q = xr::Quaternionf { x: 0.0, y: h, z: 0.0, w: h };
        let v = rotate(q, [0.0, 0.0, -1.0]);
        assert!((v[0] + 1.0).abs() < 1e-5 && v[1].abs() < 1e-5 && v[2].abs() < 1e-5, "{v:?}");
        assert_eq!(clamp_unit([3.0, 4.0]), [0.6, 0.8]);
    }

    #[test]
    fn a_hand_turned_leans_the_remote_as_a_gamepad_tilted() {
        let about = |axis: [f32; 3], angle: f32| {
            let s = (angle * 0.5).sin();
            xr::Quaternionf { x: axis[0] * s, y: axis[1] * s, z: axis[2] * s, w: (angle * 0.5).cos() }
        };
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
        let turn = 0.4;
        // Held level, pointing ahead: not leant.
        assert!(near(lean_of(about([0.0, 1.0, 0.0], 0.0)), [0.0, 0.0]));
        // Rolled right (its right side down: a turn about the way it points, -Z).
        assert!(near(lean_of(about([0.0, 0.0, -1.0], turn)), [turn, 0.0]), "{:?}", lean_of(about([0.0, 0.0, -1.0], turn)));
        // Its nose tipped down: forwards.
        assert!(near(lean_of(about([1.0, 0.0, 0.0], -turn)), [0.0, turn]), "{:?}", lean_of(about([1.0, 0.0, 0.0], -turn)));
        // Turned left or right, as when pointing, is no lean.
        assert!(near(lean_of(about([0.0, 1.0, 0.0], 0.7)), [0.0, 0.0]));
    }

    #[test]
    fn the_prompts_show_only_inputs_the_controllers_are_bound_by() {
        use sb4_settings::{Action, Hand, VrInput};
        // The action an input is read through, as `Controls::read` reads it.
        let read_as = |input: VrInput| match input {
            VrInput::Primary(hand) => Some((A::Primary, hand)),
            VrInput::Secondary(hand) => Some((A::Secondary, hand)),
            VrInput::Trigger(hand) => Some((A::Trigger, hand)),
            VrInput::Grip(hand) => Some((A::Squeeze, hand)),
            VrInput::Stick(hand) | VrInput::Push(hand, _) => Some((A::Stick, hand)),
            VrInput::StickClick(hand) => Some((A::StickClick, hand)),
            VrInput::Menu(hand) => Some((A::Menu, hand)),
            // A swing needs no button.
            VrInput::Itself(_) => None,
        };
        let profiles = profiles();
        for (kind, (profile, list)) in VrPad::ALL.into_iter().zip(&profiles) {
            assert_eq!(VrPad::detect(profile), kind, "the kinds are listed in the order of the profiles");
            let bound = |input: VrInput| {
                read_as(input).is_none_or(|(action, hand)| {
                    list.iter().any(|&(a, left, right)| a == action && if hand == Hand::Left { left } else { right }.is_some())
                })
            };
            for action in Action::ALL {
                if let Some(input) = kind.shown(action) {
                    assert!(bound(input), "{kind:?} shows {input:?} for {action:?}, which {profile} does not bind");
                }
            }
            assert!(bound(kind.menu(true)) && bound(kind.menu(false)), "{kind:?}'s menu inputs");
        }
    }
}
