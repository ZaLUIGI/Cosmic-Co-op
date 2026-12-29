//! The launcher's interface: the look it shares with the game's settings menu (`sb4_look::ui`: the
//! game's text and pictures, and the controls built from them), with what only the launcher
//! adds to each frame: its audio output, the gamepads, and the keys held.

use crate::audio::Audio;
use crate::capture::Pads;
use sb4_settings::InputBind;
use std::ops::Deref;

pub use sb4_look::ui::{NavInput, Sfx, Sounds, color, fade, mix, text_field, theme, widgets};

/// Everything a control needs in order to draw itself and make a sound: the shared context
/// (which the controls take), and the launcher's own devices.
pub struct Cx<'a> {
    pub look: sb4_look::ui::Cx<'a>,
    pub audio: &'a Audio,
    pub pads: &'a Pads,
    /// Keys and mouse buttons held this frame.
    pub held: &'a [InputBind],
}

impl<'a> Deref for Cx<'a> {
    type Target = sb4_look::ui::Cx<'a>;

    fn deref(&self) -> &Self::Target {
        &self.look
    }
}
