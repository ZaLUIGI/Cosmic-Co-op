//! Gamepads through XInput: Xbox controllers, and other controllers that Steam Input or similar
//! tools present as one. Up to four are read and combined.

use crate::{Connected, Pad};
use sb4_settings::{PadAxis, PadButton, PadKind};
use std::io::Write as _;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Input::XboxController::*;

/// The Guide button: reported only by the unnamed `XInputGetStateEx` (ordinal 100).
const GUIDE: u16 = 0x0400;
/// How often an empty slot is checked again: asking an empty slot is slow.
const RETRY: Duration = Duration::from_secs(1);

type GetState = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;

pub struct Gamepads {
    get_state: GetState,
    /// When each empty slot was last checked.
    empty_since: [Option<Instant>; 4],
    /// The slots that had a gamepad at the last look (for the log).
    there: [bool; 4],
    /// How hard the motors run, 0 (off) to 1, and the slot that runs at a level of its own
    /// (the second player's).
    level: f32,
    second: Option<(usize, f32)>,
    /// The level each slot's motor was last given.
    told: [f32; 4],
}

/// The Wii Remote has one small motor: a firm buzz, mostly on the high-frequency side.
fn vibration(level: f32) -> XINPUT_VIBRATION {
    let speed = |full: f32| (full * level.clamp(0.0, 1.0)) as u16;
    XINPUT_VIBRATION { wLeftMotorSpeed: speed(12288.0), wRightMotorSpeed: speed(49152.0) }
}

/// The slot of the gamepad [`Gamepads::read`] gave this name, if it was one of XInput's.
pub fn slot_of(name: &str) -> Option<usize> {
    name.strip_prefix(NAME)?.parse::<usize>().ok()?.checked_sub(1).filter(|&slot| slot < 4)
}

/// What an XInput gamepad is called, before its number.
const NAME: &str = "Xbox controller ";

impl Default for Gamepads {
    fn default() -> Self {
        Self::new()
    }
}

impl Gamepads {
    pub fn new() -> Self {
        Self { get_state: get_state_ex().unwrap_or(XInputGetState), empty_since: [None; 4], there: [false; 4], level: 0.0, second: None, told: [0.0; 4] }
    }

    /// Runs the motors of every gamepad at `level` (0 is off, 1 the full buzz), but for the
    /// one in the slot `second` names, which runs at the level given with it (the second
    /// player's, shaken by the second player's remote, not the first player's).
    pub fn rumble(&mut self, level: f32, second: Option<(usize, f32)>) {
        if level == self.level && second == self.second {
            return;
        }
        (self.level, self.second) = (level, second);
        for slot in 0..4 {
            if self.empty_since[slot].is_none() {
                self.tell(slot);
            }
        }
    }

    /// Gives the motor of the gamepad in `slot` its level.
    fn tell(&mut self, slot: usize) {
        self.told[slot] = self.level_of(slot);
        unsafe { XInputSetState(slot as u32, &vibration(self.told[slot])) };
    }

    /// How hard the motor of the gamepad in `slot` runs.
    fn level_of(&self, slot: usize) -> f32 {
        match self.second {
            Some((second, level)) if second == slot => level,
            _ => self.level,
        }
    }

    /// Adds every connected gamepad to `out`. XInput says nothing of what a pad is: each is
    /// taken for an Xbox pad, which is what it looks like to a program.
    pub fn read(&mut self, out: &mut Vec<Connected>) {
        for slot in 0..4 {
            if let Some(since) = self.empty_since[slot] {
                if since.elapsed() < RETRY {
                    continue;
                }
            }
            let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
            if unsafe { (self.get_state)(slot as u32, &mut state) } != 0 {
                self.empty_since[slot] = Some(Instant::now());
                if std::mem::take(&mut self.there[slot]) {
                    let _ = writeln!(std::io::stderr(), "[input] gamepad gone: {NAME}{}", slot + 1);
                }
                continue;
            }
            if !std::mem::replace(&mut self.there[slot], true) {
                let _ = writeln!(std::io::stderr(), "[input] gamepad connected through XInput: {NAME}{}", slot + 1);
            }
            // A pad that has just appeared starts with the motor as the game wants it: stopped too,
            // if it was running when the pad dropped out. (Not where neither is so: the launcher
            // reads the pads behind the game, and would stop the game's rumble.)
            if self.empty_since[slot].is_some() && (self.level_of(slot) > 0.0 || self.told[slot] > 0.0) {
                self.tell(slot);
            }
            self.empty_since[slot] = None;
            out.push(Connected { pad: convert(&state.Gamepad), kind: PadKind::Xbox, name: format!("{NAME}{}", slot + 1), motion: None });
        }
    }
}

fn get_state_ex() -> Option<GetState> {
    let name: Vec<u16> = "xinput1_4.dll".encode_utf16().chain(Some(0)).collect();
    unsafe {
        let module = LoadLibraryW(name.as_ptr());
        if module.is_null() {
            return None;
        }
        // An ordinal is passed in place of a name.
        let f = GetProcAddress(module, 100usize as *const u8)?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, GetState>(f))
    }
}

fn convert(g: &XINPUT_GAMEPAD) -> Pad {
    let mut pad = Pad::default();
    let held = |mask: u16| g.wButtons & mask != 0;
    for (button, mask) in [
        (PadButton::South, XINPUT_GAMEPAD_A),
        (PadButton::East, XINPUT_GAMEPAD_B),
        (PadButton::West, XINPUT_GAMEPAD_X),
        (PadButton::North, XINPUT_GAMEPAD_Y),
        (PadButton::LeftTrigger, XINPUT_GAMEPAD_LEFT_SHOULDER),
        (PadButton::RightTrigger, XINPUT_GAMEPAD_RIGHT_SHOULDER),
        (PadButton::Select, XINPUT_GAMEPAD_BACK),
        (PadButton::Start, XINPUT_GAMEPAD_START),
        (PadButton::Mode, GUIDE),
        (PadButton::LeftThumb, XINPUT_GAMEPAD_LEFT_THUMB),
        (PadButton::RightThumb, XINPUT_GAMEPAD_RIGHT_THUMB),
        (PadButton::DPadUp, XINPUT_GAMEPAD_DPAD_UP),
        (PadButton::DPadDown, XINPUT_GAMEPAD_DPAD_DOWN),
        (PadButton::DPadLeft, XINPUT_GAMEPAD_DPAD_LEFT),
        (PadButton::DPadRight, XINPUT_GAMEPAD_DPAD_RIGHT),
    ] {
        pad.set_button(button, held(mask));
    }
    let stick = |v: i16| (v as f32 / 32767.0).clamp(-1.0, 1.0);
    let trigger = |v: u8| v as f32 / 255.0;
    pad.set_axis(PadAxis::LeftStickX, stick(g.sThumbLX));
    pad.set_axis(PadAxis::LeftStickY, stick(g.sThumbLY));
    pad.set_axis(PadAxis::RightStickX, stick(g.sThumbRX));
    pad.set_axis(PadAxis::RightStickY, stick(g.sThumbRY));
    pad.set_axis(PadAxis::LeftZ, trigger(g.bLeftTrigger));
    pad.set_axis(PadAxis::RightZ, trigger(g.bRightTrigger));
    pad
}
