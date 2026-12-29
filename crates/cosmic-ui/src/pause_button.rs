//! The buttons we add to the pause menu, at its right edge between the game's own buttons and its
//! counters, made of the pause menu's button layout and its animations.

use std::path::Path;

use egui::TexturesDelta;
use egui::epaint::ClippedPrimitive;

use crate::layout::{Instance, Painting, Shared};
use crate::title_menu::{BUTTON, Button, FRAME_RATE, HALF_SIZE, Input, LABEL, LABEL_SCALE, LABEL_SHADOW, MOST_FRAMES, Motion};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Character,
    Settings,
}

/// Each button's label and height, from the top.
const BUTTONS: [(Choice, &str, f32); 2] = [(Choice::Character, "Character", -74.0), (Choice::Settings, "Settings", -112.0)];
const SCALE: f32 = 0.38;
/// How far a button's middle is from the picture's right edge.
const EDGE_GAP: f32 = 92.0;
/// The game's hand, and the animation whose first frame has it point.
const HAND: &str = "HandPointer";
const HAND_POSES: &str = "HandType";
/// How far from the picture's right edge and from the buttons' middles the hand may touch them.
const HAND_WITHIN: [f32; 2] = [210.0, 50.0];
/// Frames a picked button is animated for before its choice is made.
const DECIDE_FRAMES: f32 = 10.0;

pub struct PauseButtons {
    shared: Shared,
    buttons: Vec<Button>,
    /// The button the arrows or the pointer are on.
    selected: Option<usize>,
    /// The arrows put the player on it, not the pointer.
    by_arrows: bool,
    /// Frames since the selected button was picked.
    picked: Option<f32>,
    shown: bool,
    /// The first button on show: the Character button may be left out.
    first: usize,
    painting: Painting,
    hand: Option<Instance>,
}

impl PauseButtons {
    /// `files` is the disc's `files` folder.
    pub fn load(files: &Path) -> Result<PauseButtons, String> {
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
            Button::new(look, ink)
        });
        let hand = Instance::load(files, "DPDPointer").ok().map(|mut hand| {
            hand.play(HAND_POSES, 0.0);
            hand
        });
        Ok(PauseButtons { hand, buttons: buttons.collect(), shared, selected: None, by_arrows: false, picked: None, shown: false, first: 0, painting: Painting::default() })
    }

    /// Whether the buttons are on show.
    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// Whether the arrows or the pointer are on one of them.
    pub fn has_player(&self) -> bool {
        self.shown && self.selected.is_some()
    }

    /// The middle of the button the arrows hold the player on, on a picture `width` wide.
    pub fn held_at(&self, width: f32) -> Option<[f32; 2]> {
        let button = self.selected.filter(|_| self.shown && self.by_arrows)?;
        Some([middle(width), BUTTONS[button].2])
    }

    /// Moves the buttons on by `seconds` on a picture `width` wide. `show`: the pause menu is up; the
    /// buttons appear with it and go with it. `characters`: there is a Character button. Returns what was picked, once its button has shown it.
    pub fn update(&mut self, show: bool, characters: bool, width: f32, input: &Input, seconds: f32) -> Option<Choice> {
        if !show {
            self.shown = false;
            self.selected = None;
            self.picked = None;
            return None;
        }
        if !std::mem::replace(&mut self.shown, true) {
            self.buttons.iter_mut().for_each(|button| button.start(Motion::Appear));
        }
        self.first = usize::from(!characters);
        let frames = (seconds * FRAME_RATE).clamp(0.0, MOST_FRAMES);
        if self.picked.is_none() {
            let under = input.pointer.and_then(|point| button_at(point, width)).filter(|&button| button >= self.first);
            if input.pointer_moved || input.clicked {
                self.selected = under;
                self.by_arrows = false;
            } else {
                let to = arrow(self.selected, self.first, input);
                self.by_arrows = to.is_some() && (self.by_arrows || to != self.selected);
                self.selected = to;
            }
            let pick = if input.clicked { under } else { self.selected.filter(|_| input.confirm) };
            if let Some(button) = pick {
                self.selected = Some(button);
                self.picked = Some(0.0);
                self.buttons[button].start(Motion::Decide);
            }
        }
        for (i, button) in self.buttons.iter_mut().enumerate() {
            button.step(Some(i) == self.selected, frames);
        }
        let since = self.picked.as_mut()?;
        *since += frames;
        if *since < DECIDE_FRAMES {
            return None;
        }
        self.picked = None;
        let picked = self.selected?;
        self.buttons[picked].start(Motion::SelectIn);
        Some(BUTTONS[picked].0)
    }

    /// The buttons on a picture `width` wide and [`crate::layout::HEIGHT`] high, under a hand
    /// that points at `hand`.
    pub fn draw(&mut self, width: f32, pixels_per_point: f32, hand: Option<[f32; 2]>) -> (Vec<ClippedPrimitive>, TexturesDelta) {
        self.painting.begin(width, pixels_per_point);
        for (button, (_, _, height)) in self.buttons.iter().zip(BUTTONS).skip(self.first) {
            self.painting.draw_at(&button.look, &self.shared, BUTTON, [middle(width), height], SCALE, 1.0);
        }
        if let (Some(look), Some(at)) = (&self.hand, hand) {
            self.painting.draw_at(look, &self.shared, HAND, at, 1.0, 1.0);
        }
        self.painting.finish()
    }
}

/// Whether a hand that points there may touch the buttons: the game would draw it under them.
pub fn near([x, y]: [f32; 2], width: f32) -> bool {
    x > width / 2.0 - HAND_WITHIN[0] && BUTTONS.iter().any(|(_, _, height)| (y - height).abs() < HAND_WITHIN[1])
}

fn middle(width: f32) -> f32 {
    width / 2.0 - EDGE_GAP
}

fn button_at([x, y]: [f32; 2], width: f32) -> Option<usize> {
    BUTTONS.iter().position(|(_, _, height)| (x - middle(width)).abs() <= HALF_SIZE[0] * SCALE && (y - height).abs() <= HALF_SIZE[1] * SCALE)
}

/// The button the arrows lead to: right puts them on the top one, left lets go, up and down go between.
fn arrow(from: Option<usize>, first: usize, input: &Input) -> Option<usize> {
    match from {
        _ if input.left => None,
        None if input.right => Some(first),
        Some(i) if input.up => Some(i.saturating_sub(1).max(first)),
        Some(i) if input.down => Some((i + 1).min(BUTTONS.len() - 1)),
        _ => from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_finds_the_button_under_it() {
        let width = 800.0;
        assert_eq!(button_at([middle(width), -112.0], width), Some(1));
        assert_eq!(button_at([middle(width), -74.0], width), Some(0));
        assert_eq!(button_at([middle(width), 100.0], width), None);
        assert_eq!(button_at([0.0, -112.0], width), None);
    }

    #[test]
    fn the_arrows_take_hold_and_let_go() {
        let press = |from, input: Input| arrow(from, 0, &input);
        let right = Input { right: true, ..Input::default() };
        let left = Input { left: true, ..Input::default() };
        assert_eq!(press(None, right), Some(0));
        assert_eq!(press(Some(0), left), None);
        let down = Input { down: true, ..Input::default() };
        let up = Input { up: true, ..Input::default() };
        assert_eq!(press(Some(0), down), Some(1));
        assert_eq!(press(Some(1), up), Some(0));
        assert_eq!(arrow(None, 1, &right), Some(1));
        assert_eq!(arrow(Some(1), 1, &up), Some(1));
        assert_eq!(press(None, Input::default()), None);
    }
}
