//! The main menu over the title: five of the pause menu's buttons, with its animations.

use std::path::Path;

use egui::TexturesDelta;
use egui::epaint::ClippedPrimitive;

use crate::credits::Credits;
use crate::layout::{Colour, Instance, Painting, Shared};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    PlaySolo,
    Host,
    Join,
    Settings,
    Exit,
}

/// Each button's label and place. The first three are the upper row.
const BUTTONS: [(Choice, &str, [f32; 2]); 5] = [
    (Choice::PlaySolo, "Play Solo", [-196.0, -80.0]),
    (Choice::Host, "Host Co-op", [0.0, -80.0]),
    (Choice::Join, "Join Co-op", [196.0, -80.0]),
    (Choice::Settings, "Settings", [-98.0, -140.0]),
    (Choice::Exit, "Exit", [98.0, -140.0]),
];
const SCALE: f32 = 0.47;
/// Labels are larger than the pause menu's.
pub(crate) const LABEL_SCALE: f32 = 1.6;
/// Half of the part of a button that can be clicked, before `SCALE`.
pub(crate) const HALF_SIZE: [f32; 2] = [197.0, 43.0];
/// The pane that holds a whole button.
pub(crate) const BUTTON: &str = "NBackUp";
pub(crate) const LABEL: &str = "Txt1";
pub(crate) const LABEL_SHADOW: &str = "Sha1";

/// The layouts' animations run at this many frames a second.
pub(crate) const FRAME_RATE: f32 = 60.0;
/// Frames a picked button is animated for before its choice is made.
const DECIDE_FRAMES: f32 = 15.0;
/// After a long wait the animations go on from where they were.
pub(crate) const MOST_FRAMES: f32 = 4.0;

/// What the player did since the last update.
#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub confirm: bool,
    /// The pointer, from the middle of the picture, upwards, where the picture is
    /// [`crate::layout::HEIGHT`] high.
    pub pointer: Option<[f32; 2]>,
    pub pointer_moved: bool,
    pub clicked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Motion {
    Appear,
    Idle,
    SelectIn,
    SelectOut,
    Decide,
}

pub(crate) struct Button {
    pub(crate) look: Instance,
    motion: Motion,
    frame: f32,
    /// The label's two colours as the layout has them.
    ink: [Colour; 2],
}

impl Button {
    pub(crate) fn new(look: Instance, ink: [Colour; 2]) -> Button {
        Button { look, motion: Motion::Appear, frame: 0.0, ink }
    }

    pub(crate) fn start(&mut self, motion: Motion) {
        self.motion = motion;
        self.frame = 0.0;
    }

    pub(crate) fn step(&mut self, selected: bool, frames: f32) {
        self.frame += frames;
        match self.motion {
            Motion::Appear => {
                self.look.play("ButtonAppear", self.frame);
                if self.frame >= self.look.frames("ButtonAppear") {
                    self.start(if selected { Motion::SelectIn } else { Motion::Idle });
                }
            }
            Motion::Idle if selected => self.start(Motion::SelectIn),
            Motion::Idle => {}
            // Its last frame is how a selected button looks.
            Motion::SelectIn => {
                self.look.play("ButtonSelectIn", self.frame);
                if !selected {
                    self.start(Motion::SelectOut);
                }
            }
            Motion::SelectOut => {
                self.look.play("ButtonSelectOut", self.frame);
                if selected {
                    self.start(Motion::SelectIn);
                } else if self.frame >= self.look.frames("ButtonSelectOut") {
                    self.start(Motion::Idle);
                }
            }
            Motion::Decide => {
                self.look.play("ButtonDecide", self.frame);
                return;
            }
        }
        // The animations grey the labels of buttons that were left, but not of ones never
        // selected: all stay dark, so that they match.
        if let Some(label) = self.look.layout.material_mut(LABEL) {
            label.registers[..2].copy_from_slice(&self.ink);
        }
    }
}

pub struct TitleMenu {
    shared: Shared,
    buttons: Vec<Button>,
    selected: usize,
    /// Frames since the selected button was picked.
    picked: Option<f32>,
    painting: Painting,
    credits: Credits,
}

impl TitleMenu {
    /// `files` is the disc's `files` folder; `version` is shown in the corner.
    pub fn load(files: &Path, version: &str) -> Result<TitleMenu, String> {
        let shared = Shared::load(files)?;
        let mut look = Instance::load(files, "PauseMenu")?;
        if look.layout.find(BUTTON).is_none() {
            return Err(format!("PauseMenu.arc has no {BUTTON}"));
        }
        let label = look.layout.material_mut(LABEL).ok_or("PauseMenu.arc has no label")?;
        let ink = [label.registers[0], label.registers[1]];
        let buttons = BUTTONS.iter().map(|(_, label, _)| {
            let mut look = look.clone();
            for pane in [LABEL, LABEL_SHADOW] {
                look.set_text(&shared, pane, label, LABEL_SCALE);
            }
            Button { look, motion: Motion::Appear, frame: 0.0, ink }
        });
        Ok(TitleMenu { buttons: buttons.collect(), shared, selected: 0, picked: None, painting: Painting::default(), credits: Credits::new(version) })
    }

    /// Shows the menu from its start, on button number `item`.
    pub fn open(&mut self, item: usize) {
        self.selected = item.min(BUTTONS.len() - 1);
        self.picked = None;
        self.buttons.iter_mut().for_each(|button| button.start(Motion::Appear));
    }

    /// Says `text` at the top of the picture for a few seconds.
    pub fn tell(&mut self, text: &str) {
        self.credits.tell(text);
    }

    /// The button the menu is on, or was on when its choice was made.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Moves the menu on by `seconds`. Returns what was picked, once its button has shown it.
    pub fn update(&mut self, input: &Input, seconds: f32) -> Option<Choice> {
        self.credits.update(seconds);
        let frames = (seconds * FRAME_RATE).clamp(0.0, MOST_FRAMES);
        if self.picked.is_none() {
            let under = input.pointer.and_then(button_at);
            self.selected = match under {
                Some(button) if input.pointer_moved || input.clicked => button,
                _ => neighbour(self.selected, input),
            };
            if input.confirm || (input.clicked && under.is_some()) {
                self.picked = Some(0.0);
                self.buttons[self.selected].start(Motion::Decide);
            }
        }
        for (i, button) in self.buttons.iter_mut().enumerate() {
            button.step(i == self.selected, frames);
        }
        let since = self.picked.as_mut()?;
        *since += frames;
        if *since < DECIDE_FRAMES {
            return None;
        }
        self.picked = None;
        self.buttons[self.selected].start(Motion::SelectIn);
        Some(BUTTONS[self.selected].0)
    }

    /// The menu on a picture `width` wide and [`crate::layout::HEIGHT`] high.
    pub fn draw(&mut self, width: f32, pixels_per_point: f32) -> (Vec<ClippedPrimitive>, TexturesDelta) {
        self.painting.begin(width, pixels_per_point);
        for (button, (_, _, at)) in self.buttons.iter().zip(BUTTONS) {
            self.painting.draw_at(&button.look, &self.shared, BUTTON, at, SCALE, 1.0);
        }
        self.credits.draw(&mut self.painting, width);
        self.painting.finish()
    }
}

fn button_at(point: [f32; 2]) -> Option<usize> {
    BUTTONS.iter().position(|(_, _, at)| (0..2).all(|i| (point[i] - at[i]).abs() <= HALF_SIZE[i] * SCALE))
}

/// The button the arrows lead to. Sideways goes through all of them and round again.
fn neighbour(from: usize, input: &Input) -> usize {
    let count = BUTTONS.len();
    match from {
        _ if input.right => (from + 1) % count,
        _ if input.left => (from + count - 1) % count,
        0 | 1 if input.down => 3,
        2 if input.down => 4,
        3 if input.up => 0,
        4 if input.up => 2,
        _ => from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_lead_between_the_rows_and_round() {
        let go = |from, input: Input| neighbour(from, &input);
        let [up, down] = [Input { up: true, ..Input::default() }, Input { down: true, ..Input::default() }];
        let [left, right] = [Input { left: true, ..Input::default() }, Input { right: true, ..Input::default() }];
        assert_eq!([0, 1, 2, 3, 4].map(|from| go(from, down)), [3, 3, 4, 3, 4]);
        assert_eq!([0, 1, 2, 3, 4].map(|from| go(from, up)), [0, 1, 2, 0, 2]);
        assert_eq!((go(4, right), go(0, left)), (0, 4));
    }

    #[test]
    fn the_pointer_finds_the_button_under_it() {
        assert_eq!(button_at([-196.0, -80.0]), Some(0));
        assert_eq!(button_at([98.0, -150.0]), Some(4));
        assert_eq!(button_at([0.0, 100.0]), None);
    }
}
