//! Which device the player is using: the keyboard and mouse, a gamepad of some kind, or a VR
//! headset's hand controllers. The game's button prompts follow it.
//!
//! The device in use is the one touched last. A touch is something done on purpose: a key or
//! mouse button, a gamepad button or trigger, a stick pushed half way. Moving the mouse is not
//! one (it gets bumped), nor is a stick resting off centre. So that prompts do not flicker
//! while two devices are used together (a stick held while the mouse shoots), another device
//! takes over only once the one in use has been left alone for a moment.

use crate::Connected;
use sb4_settings::{Device, PadKind, VrPad};

/// How long the device in use must have been left alone before another takes over, in
/// seconds. Putting one down and picking up another takes longer.
pub const HANDOVER: f64 = 0.75;

/// Follows the device in use.
#[derive(Clone, Debug)]
pub struct Tracker {
    device: Device,
    /// When the device in use was last touched.
    touched: f64,
    /// Nothing has been touched yet: the device is a guess from what is connected.
    guessed: bool,
    /// The gamepad touched last: its kind and name.
    pad: Option<(PadKind, String)>,
    /// A headset's hand controllers, while they are there: their kind, and whether one is
    /// being touched (see [`Tracker::hands`]).
    hands: Option<(VrPad, bool)>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self { device: Device::KeyboardMouse, touched: f64::NEG_INFINITY, guessed: true, pad: None, hands: None }
    }
}

impl Tracker {
    pub fn device(&self) -> Device {
        self.device
    }

    /// True when the device in use is a gamepad that has been touched, not merely one taken to
    /// be in use because it is connected.
    pub fn on_gamepad(&self) -> bool {
        !self.guessed && matches!(self.device, Device::Gamepad(_))
    }

    /// True when a gamepad is the device in use: one that has been touched, or, before anything
    /// has been touched, one that is connected. The touch screen's controls give way to it.
    pub fn gamepad_leads(&self) -> bool {
        matches!(self.device, Device::Gamepad(_))
    }

    /// The kind of the gamepad touched last (or connected first, before any was touched).
    pub fn pad_kind(&self) -> PadKind {
        self.pad.as_ref().map_or(PadKind::default(), |(kind, _)| *kind)
    }

    /// When the device in use was last touched, on the clock [`Tracker::update`] is given; `None`
    /// while nothing has been touched yet.
    pub fn touched(&self) -> Option<f64> {
        (!self.guessed).then_some(self.touched)
    }

    pub fn pad_name(&self) -> Option<&str> {
        self.pad.as_ref().map(|(_, name)| name.as_str())
    }

    /// Takes in what is being touched at `now` (seconds on any steady clock): `keyboard` for a
    /// key or mouse button held, and the connected gamepads as they are. Returns true when the
    /// device in use changed.
    pub fn update(&mut self, now: f64, keyboard: bool, pads: &[Connected]) -> bool {
        let before = self.device;
        // Of two pads touched in the same moment the PlayStation or Switch one counts: an Xbox
        // pad moving with it is a tool presenting that same pad as one (Steam Input and the like).
        let own_kind = || pads.iter().find(|c| c.kind != PadKind::Xbox && c.pad.in_use());
        let touched_pad = own_kind().or_else(|| pads.iter().find(|c| c.pad.in_use()));
        // The pad shown by name: the one touched, else the one already known if it is still
        // there, else the first there is.
        if let Some(c) = touched_pad {
            self.pad = Some((c.kind, c.name.clone()));
        } else if !self.pad.as_ref().is_some_and(|(_, name)| pads.iter().any(|c| &c.name == name)) {
            self.pad = pads.first().map(|c| (c.kind, c.name.clone()));
        }
        // Before anything is touched, a headset's hand controllers are taken to be what will be
        // played on, and without a headset a connected gamepad.
        if self.guessed {
            self.device = match self.hands {
                Some((kind, _)) => Device::Vr(kind),
                None => pads.first().map_or(Device::KeyboardMouse, |c| Device::Gamepad(c.kind)),
            };
        }
        // A gamepad that is gone cannot be the one in use.
        if matches!(self.device, Device::Gamepad(_)) && pads.is_empty() {
            self.device = Device::KeyboardMouse;
            self.touched = f64::NEG_INFINITY;
        }
        // An Xbox pad in use gives way at once to a PlayStation or Switch pad touched with it
        // (see above).
        if let (Device::Gamepad(PadKind::Xbox), Some(c)) = (self.device, own_kind()) {
            self.device = Device::Gamepad(c.kind);
        }
        let touching = |device: Device| match device {
            Device::KeyboardMouse => keyboard,
            Device::Gamepad(kind) => pads.iter().any(|c| c.kind == kind && c.pad.in_use()),
            Device::Vr(_) => self.hands.is_some_and(|(_, touched)| touched),
        };
        if touching(self.device) {
            self.touched = now;
            self.guessed = false;
        } else if self.guessed || now - self.touched >= HANDOVER {
            let other = match touched_pad {
                Some(c) => Some(Device::Gamepad(c.kind)),
                None if keyboard => Some(Device::KeyboardMouse),
                None => None,
            };
            if let Some(other) = other {
                self.device = other;
                self.touched = now;
                self.guessed = false;
            }
        }
        self.device != before
    }

    /// A finger is on a touch screen at `now`: it takes over from a gamepad as any device does,
    /// and counts as the mouse, which it moves.
    pub fn finger(&mut self, now: f64) {
        if self.device == Device::KeyboardMouse || self.guessed || now - self.touched >= HANDOVER {
            (self.device, self.touched, self.guessed) = (Device::KeyboardMouse, now, false);
        }
    }

    /// Takes in a headset's hand controllers at `now`: their kind and whether one is being
    /// touched (a button, a trigger, a stick pushed half way, a swing), or `None` while there
    /// are none (no headset, or the controllers are asleep). They take over as any device
    /// does, once the one in use has been left alone for a moment, and stay the device in use
    /// while asleep until another is touched. Returns true when the device in use changed.
    pub fn hands(&mut self, now: f64, hands: Option<(VrPad, bool)>) -> bool {
        let before = self.device;
        self.hands = hands;
        if let Some((kind, touched)) = hands {
            let in_use = matches!(self.device, Device::Vr(_));
            if in_use || self.guessed || (touched && now - self.touched >= HANDOVER) {
                self.device = Device::Vr(kind);
                if touched {
                    self.touched = now;
                    self.guessed = false;
                }
            }
        }
        self.device != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pad;
    use sb4_settings::{PadAxis, PadButton};

    fn pad(kind: PadKind, held: bool) -> Connected {
        let mut pad = Pad::default();
        pad.set_button(PadButton::South, held);
        let name = if kind == PadKind::Xbox { "Xbox controller 1" } else { "Wireless Controller" };
        Connected { pad, kind, name: name.into(), motion: None }
    }

    const XBOX: Device = Device::Gamepad(PadKind::Xbox);
    const PLAYSTATION: Device = Device::Gamepad(PadKind::PlayStation);

    #[test]
    fn a_finger_takes_over_from_a_gamepad_left_alone() {
        let mut tracker = Tracker::default();
        tracker.update(1.0, false, &[pad(PadKind::Xbox, true)]);
        assert!(tracker.on_gamepad());
        tracker.finger(1.2);
        assert!(tracker.on_gamepad(), "still in the hands");
        tracker.finger(1.0 + HANDOVER);
        assert!(!tracker.on_gamepad() && !tracker.gamepad_leads());
        // Touched again a moment later, it is played on again.
        tracker.update(1.1 + HANDOVER, false, &[pad(PadKind::Xbox, true)]);
        assert!(!tracker.on_gamepad());
        tracker.update(1.0 + 2.0 * HANDOVER, false, &[pad(PadKind::Xbox, true)]);
        assert!(tracker.on_gamepad());
    }

    #[test]
    fn a_headsets_controllers_are_the_first_guess_and_hand_over_like_any_device() {
        let mut t = Tracker::default();
        let touch = Some((VrPad::Touch, false));
        // In a headset, its controllers are what will be played on, whatever else is connected.
        assert!(t.hands(0.0, touch));
        t.update(0.0, false, &[pad(PadKind::Xbox, false)]);
        assert_eq!(t.device(), Device::Vr(VrPad::Touch));
        // The runtime names another kind: the prompts follow at once.
        t.hands(0.1, Some((VrPad::Index, false)));
        assert_eq!(t.device(), Device::Vr(VrPad::Index));
        // A gamepad picked up before a controller was touched takes over.
        t.update(0.2, false, &[pad(PadKind::Xbox, true)]);
        assert_eq!(t.device(), XBOX);
        // A controller touched while the gamepad is still in use waits its moment.
        t.hands(0.3, Some((VrPad::Index, true)));
        assert_eq!(t.device(), XBOX);
        t.update(0.3, false, &[pad(PadKind::Xbox, false)]);
        t.hands(0.2 + HANDOVER, Some((VrPad::Index, true)));
        assert_eq!(t.device(), Device::Vr(VrPad::Index));
        // Held, it keeps the keyboard out; left alone, the keyboard takes over.
        t.hands(5.0, Some((VrPad::Index, true)));
        t.update(5.0, true, &[]);
        assert_eq!(t.device(), Device::Vr(VrPad::Index));
        t.hands(5.1, Some((VrPad::Index, false)));
        t.update(5.0 + HANDOVER, true, &[]);
        assert_eq!(t.device(), Device::KeyboardMouse);
        // Controllers that fall asleep stay the device in use until another is touched.
        t.hands(8.0, Some((VrPad::Index, true)));
        assert_eq!(t.device(), Device::Vr(VrPad::Index));
        t.hands(8.1, None);
        t.update(9.5, false, &[]);
        assert_eq!(t.device(), Device::Vr(VrPad::Index));
        t.update(9.6, true, &[]);
        assert_eq!(t.device(), Device::KeyboardMouse);
        // Without a headset nothing changes.
        assert!(!t.hands(10.0, None));
    }

    #[test]
    fn a_switch_pad_touched_with_an_xbox_pad_is_the_one_in_use() {
        // A tool that presents the Switch pad as an Xbox pad too moves both at once.
        let switch = |held: bool| Connected { name: "Pro Controller".into(), kind: PadKind::Switch, ..pad(PadKind::Xbox, held) };
        let mut t = Tracker::default();
        t.update(0.0, false, &[pad(PadKind::Xbox, true), switch(true)]);
        assert_eq!(t.device(), Device::Gamepad(PadKind::Switch));
        assert_eq!((t.pad_kind(), t.pad_name()), (PadKind::Switch, Some("Pro Controller")));
        // An Xbox pad in use gives way to it at once, with no wait.
        let mut t = Tracker::default();
        t.update(0.0, false, &[pad(PadKind::Xbox, true), switch(false)]);
        assert_eq!(t.device(), XBOX);
        t.update(0.1, false, &[pad(PadKind::Xbox, true), switch(true)]);
        assert_eq!(t.device(), Device::Gamepad(PadKind::Switch));
    }

    #[test]
    fn the_first_guess_is_a_connected_gamepad() {
        let mut t = Tracker::default();
        assert_eq!(t.device(), Device::KeyboardMouse);
        t.update(0.0, false, &[pad(PadKind::PlayStation, false)]);
        assert_eq!(t.device(), PLAYSTATION);
        assert!(!t.on_gamepad(), "a guess, not a pad that was touched");
        assert!(t.gamepad_leads(), "but it leads until something else is touched");
        assert_eq!((t.pad_kind(), t.pad_name()), (PadKind::PlayStation, Some("Wireless Controller")));
        // A guess gives way at the first touch of anything, with no wait.
        assert!(t.update(0.1, true, &[pad(PadKind::PlayStation, false)]));
        assert_eq!(t.device(), Device::KeyboardMouse);
        // The pad is still the one a menu shows by name.
        assert_eq!(t.pad_kind(), PadKind::PlayStation);
    }

    #[test]
    fn the_device_touched_last_is_the_one_in_use() {
        let mut t = Tracker::default();
        t.update(0.0, true, &[pad(PadKind::Xbox, false)]);
        assert_eq!(t.device(), Device::KeyboardMouse);
        // Left alone for a moment, the keyboard gives way to the gamepad at its first press.
        assert!(!t.update(1.0, false, &[pad(PadKind::Xbox, false)]));
        assert!(t.update(1.1, false, &[pad(PadKind::Xbox, true)]));
        assert_eq!(t.device(), XBOX);
        assert!(t.update(2.5, true, &[pad(PadKind::Xbox, false)]));
        assert_eq!(t.device(), Device::KeyboardMouse);
    }

    #[test]
    fn two_devices_used_together_do_not_flicker() {
        let mut t = Tracker::default();
        t.update(0.0, false, &[pad(PadKind::Xbox, true)]);
        assert_eq!(t.device(), XBOX);
        // The stick stays held while the mouse clicks: the gamepad stays the device.
        let mut changes = 0;
        for step in 1..200 {
            let click = step % 7 == 0;
            changes += usize::from(t.update(step as f64 * 0.016, click, &[pad(PadKind::Xbox, true)]));
        }
        assert_eq!((changes, t.device()), (0, XBOX));
        // Let go of, the gamepad still holds on for a moment after its last touch.
        let end = 200.0 * 0.016;
        assert!(!t.update(end + HANDOVER * 0.5, true, &[pad(PadKind::Xbox, false)]));
        assert!(t.update(end + HANDOVER * 2.0, true, &[pad(PadKind::Xbox, false)]));
    }

    #[test]
    fn a_resting_stick_or_a_bumped_trigger_is_not_a_touch() {
        let mut worn = pad(PadKind::Xbox, false);
        worn.pad.set_axis(PadAxis::LeftStickX, 0.3);
        worn.pad.set_axis(PadAxis::RightZ, 0.2);
        assert!(!worn.pad.in_use());
        let mut t = Tracker::default();
        t.update(0.0, true, &[worn.clone()]);
        for step in 1..100 {
            assert!(!t.update(step as f64, false, &[worn.clone()]));
        }
        assert_eq!(t.device(), Device::KeyboardMouse);
        worn.pad.set_axis(PadAxis::LeftStickX, 0.8);
        assert!(worn.pad.in_use());
        assert!(t.update(200.0, false, &[worn]));
    }

    #[test]
    fn a_gamepad_pulled_out_hands_over_at_once_and_comes_back_when_touched() {
        let mut t = Tracker::default();
        t.update(0.0, false, &[pad(PadKind::PlayStation, true)]);
        assert_eq!(t.device(), PLAYSTATION);
        assert!(t.update(0.1, false, &[]));
        assert_eq!((t.device(), t.pad_name()), (Device::KeyboardMouse, None));
        // Plugged back in, it is the device again once it is touched.
        assert!(!t.update(0.2, false, &[pad(PadKind::PlayStation, false)]));
        assert!(t.update(0.3, false, &[pad(PadKind::PlayStation, true)]));
        assert_eq!(t.device(), PLAYSTATION);
    }

    #[test]
    fn a_playstation_pad_shown_as_an_xbox_pad_too_is_a_playstation_pad() {
        // Both report every press at once, the Xbox one listed first.
        let both = |held: bool| [pad(PadKind::Xbox, held), pad(PadKind::PlayStation, held)];
        let mut t = Tracker::default();
        t.update(0.0, false, &both(false));
        t.update(0.1, false, &both(true));
        assert_eq!((t.device(), t.pad_name()), (PLAYSTATION, Some("Wireless Controller")));
        for step in 2..50 {
            assert!(!t.update(step as f64 * 0.1, false, &both(step % 3 == 0)));
        }
        assert_eq!(t.device(), PLAYSTATION);
    }

    #[test]
    fn the_kind_follows_the_pad_touched() {
        let both = |xbox: bool, playstation: bool| [pad(PadKind::Xbox, xbox), pad(PadKind::PlayStation, playstation)];
        let mut t = Tracker::default();
        t.update(0.0, false, &both(true, false));
        assert_eq!(t.device(), XBOX);
        assert!(t.update(2.0, false, &both(false, true)));
        assert_eq!((t.device(), t.pad_kind()), (PLAYSTATION, PadKind::PlayStation));
        // The Xbox pad pressed while the PlayStation one is still held changes nothing; once
        // that one has been let go a moment, it does.
        assert!(!t.update(2.1, false, &both(true, true)));
        assert!(!t.update(2.2, false, &both(true, false)));
        assert!(t.update(2.2 + HANDOVER, false, &both(true, false)));
        assert_eq!(t.device(), XBOX);
    }
}
