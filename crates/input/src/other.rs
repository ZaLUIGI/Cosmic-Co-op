//! Gamepads that XInput does not serve (DualShock, DualSense and other controllers Windows
//! knows as game controllers but not as Xbox pads), through gilrs, which names their buttons by
//! position from its table of controllers. The launcher reads its gamepads the same way. On
//! macOS, where there is no XInput, these are the gamepads SDL's library could not be loaded
//! for.

use crate::{Connected, Pad};
use gilrs::{Axis, Button, Gilrs, MappingSource};
use sb4_settings::{PadAxis, PadButton, PadKind};
use std::io::Write;

pub struct Others {
    gilrs: Option<Gilrs>,
    /// The names the pads are known by: a second pad of one make is "… (2)", as SDL's are, so
    /// the second player's is known apart from the first player's.
    names: crate::PadNames<gilrs::GamepadId>,
}

const BUTTONS: [(PadButton, Button); 17] = [
    (PadButton::South, Button::South),
    (PadButton::East, Button::East),
    (PadButton::North, Button::North),
    (PadButton::West, Button::West),
    (PadButton::LeftTrigger, Button::LeftTrigger),
    (PadButton::LeftTrigger2, Button::LeftTrigger2),
    (PadButton::RightTrigger, Button::RightTrigger),
    (PadButton::RightTrigger2, Button::RightTrigger2),
    (PadButton::Select, Button::Select),
    (PadButton::Start, Button::Start),
    (PadButton::Mode, Button::Mode),
    (PadButton::LeftThumb, Button::LeftThumb),
    (PadButton::RightThumb, Button::RightThumb),
    (PadButton::DPadUp, Button::DPadUp),
    (PadButton::DPadDown, Button::DPadDown),
    (PadButton::DPadLeft, Button::DPadLeft),
    (PadButton::DPadRight, Button::DPadRight),
];

impl Others {
    pub fn new() -> Self {
        let gilrs = match Gilrs::new() {
            Ok(g) => Some(g),
            Err(gilrs::Error::NotImplemented(g)) => Some(g),
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "[input] gamepads other than Xbox pads are not read: {e}");
                None
            }
        };
        Self { gilrs, names: crate::PadNames::default() }
    }

    /// Adds to `out` every connected gamepad that XInput does not already give. With
    /// `xinput_has_pads`, a pad the system itself presents with the Xbox layout is taken to be
    /// one of XInput's and left out, so it is not read twice.
    pub fn read(&mut self, xinput_has_pads: bool, out: &mut Vec<Connected>) {
        let Some(gilrs) = self.gilrs.as_mut() else { return };
        // The pads' state is brought up to date by taking the events.
        while gilrs.next_event().is_some() {}
        self.names.keep(|id| gilrs.connected_gamepad(id).is_some());
        for (id, gamepad) in gilrs.gamepads() {
            let kind = PadKind::detect(gamepad.vendor_id(), gamepad.name());
            // Sony's and Nintendo's own pads are never XInput's. Another maker's pad with the
            // Switch's layout may be (in its XInput mode), whatever it calls itself.
            let xinputs = match kind {
                PadKind::Xbox | PadKind::Steam => true,
                PadKind::Switch => !PadKind::nintendos_own(gamepad.vendor_id()),
                PadKind::PlayStation => false,
            };
            if xinput_has_pads && gamepad.mapping_source() == MappingSource::Driver && xinputs {
                continue;
            }
            let mut pad = Pad::default();
            for (to, from) in BUTTONS {
                pad.set_button(to, gamepad.is_pressed(from));
            }
            for (to, from) in [
                (PadAxis::LeftStickX, Axis::LeftStickX),
                (PadAxis::LeftStickY, Axis::LeftStickY),
                (PadAxis::RightStickX, Axis::RightStickX),
                (PadAxis::RightStickY, Axis::RightStickY),
            ] {
                pad.set_axis(to, gamepad.value(from).clamp(-1.0, 1.0));
            }
            // A trigger is a button with a value here, or an axis of its own on some pads.
            for (to, button, axis) in [
                (PadAxis::LeftZ, Button::LeftTrigger2, Axis::LeftZ),
                (PadAxis::RightZ, Button::RightTrigger2, Axis::RightZ),
            ] {
                let pulled = gamepad.button_data(button).map_or(0.0, |d| d.value());
                pad.set_axis(to, pulled.max(gamepad.value(axis)).clamp(0.0, 1.0));
            }
            out.push(Connected { pad, kind, name: self.names.name(id, gamepad.name()), motion: None });
        }
    }
}
