//! The pause menu's Character page: who the player can play as. The game asks "Play as ...?" about
//! the one picked, and says here once it has changed.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use egui::{Event, Id, Rect, Sense, Ui, pos2, vec2};
use sb4_look::ui::widgets::{self, Rows};
use sb4_look::ui::{Cx, Sfx, color};
use sb4_settings::{Character, Portrait, ToadColour, YoshiColour};

use crate::menu_page::{Contents, PageFrame};

const PAGES: [&str; 1] = ["Character"];
const ROW: f32 = 34.0;
const COLOUR_WIDTH: f32 = 190.0;
const NOBODY: u8 = u8::MAX;

static PICKED: AtomicU8 = AtomicU8::new(NOBODY);
static SWITCHED: AtomicU8 = AtomicU8::new(NOBODY);
static COLOURED: Mutex<Option<Portrait>> = Mutex::new(None);

fn take(from: &AtomicU8) -> Option<Character> {
    Some(from.swap(NOBODY, Ordering::Relaxed)).filter(|&number| number != NOBODY).map(Character::numbered)
}

/// Who was picked on the page, for the game to ask about.
pub fn take_picked() -> Option<Character> {
    take(&PICKED)
}

/// The game plays `character` from here on: the settings are to say so.
pub fn switched(character: Character) {
    SWITCHED.store(character.number(), Ordering::Relaxed);
}

pub(crate) fn take_switched() -> Option<Character> {
    take(&SWITCHED)
}

/// The colours of Toad and Yoshi, once one was changed on the page.
pub(crate) fn take_coloured() -> Option<Portrait> {
    COLOURED.lock().unwrap().take()
}

pub(crate) struct CharacterPage {
    frame: PageFrame,
    playing: Portrait,
    /// The one the keys are on.
    focused: Character,
    /// The one the keys or the pointer went to last, which is described.
    looked_at: Character,
}

impl CharacterPage {
    pub fn new(playing: Portrait) -> CharacterPage {
        let character = playing.character;
        let row = Character::OFFERED.iter().position(|&c| c == character).unwrap_or(0);
        CharacterPage { frame: PageFrame::new(0, row), playing, focused: character, looked_at: character }
    }

    /// One frame. Returns whether the page is done with.
    pub fn show(&mut self, ctx: &egui::Context, cx: &Cx) -> bool {
        let CharacterPage { frame, playing, focused, looked_at } = self;
        let mut picked = None;
        let foot = format!("Playing as {}", playing.character.label());
        let left = frame.show(ctx, cx, &Contents { pages: &PAGES, open: 0, foot: &foot }, |ui, rows| {
            rows.heading(ui, cx, "Play as");
            let moved = ui.input(|i| i.events.iter().any(|event| matches!(event, Event::PointerMoved(_))));
            for character in Character::OFFERED {
                let row = rows.row(ui, cx, ROW);
                let pointer = ui.interact(row, Id::new(("character", character.number())), Sense::click());
                let keys_came = rows.keys().is_some() && std::mem::replace(focused, character) != character;
                if colour_choice(ui, cx, rows, row, character, playing) {
                    *COLOURED.lock().unwrap() = Some(*playing);
                }
                if keys_came || (moved && pointer.hovered()) {
                    *looked_at = character;
                }
                if pointer.clicked() || rows.keys().is_some_and(|keys| keys.select) {
                    cx.sfx(Sfx::Select);
                    picked = Some(character);
                }
                let ink = if character == playing.character { color::CHOSEN } else { color::TEXT };
                widgets::left_text(ui, cx, row.shrink2(vec2(8.0 * cx.s, 0.0)), character.label(), widgets::TEXT * cx.s, ink);
            }
            rows.note(ui, cx, &format!("{} Picking one restarts the stage.", looked_at.about()), color::FAINT);
            None
        });
        if let Some(character) = picked {
            PICKED.store(character.number(), Ordering::Relaxed);
        }
        left || picked.is_some()
    }
}

/// The colour of Toad or Yoshi at the right of their row, changed with Left and Right or by its arrows. Returns
/// whether it was.
fn colour_choice(ui: &Ui, cx: &Cx, rows: &Rows, row: Rect, character: Character, looks: &mut Portrait) -> bool {
    let (label, count) = match character {
        Character::Toad => (looks.toad.label(), ToadColour::ALL.len()),
        Character::Yoshi => (looks.yoshi.label(), YoshiColour::ALL.len()),
        _ => return false,
    };
    let control = Rect::from_min_max(pos2(row.right() - COLOUR_WIDTH * cx.s, row.top()), row.max);
    let clicked = widgets::stepper(ui, cx, control, Id::new(("colour", character.number())), label, true);
    let keyed = rows.keys().map_or(0, |keys| i32::from(keys.right) - i32::from(keys.left));
    if keyed != 0 {
        cx.sfx(Sfx::Hover);
    }
    let by = clicked + keyed;
    let moved = |number: u8| (i32::from(number) + by).rem_euclid(count as i32) as u8;
    match character {
        Character::Toad => looks.toad = ToadColour::numbered(moved(looks.toad.number())),
        _ => looks.yoshi = YoshiColour::numbered(moved(looks.yoshi.number())),
    }
    by != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_is_taken_once() {
        PICKED.store(Character::Luigi.number(), Ordering::Relaxed);
        assert_eq!(take_picked(), Some(Character::Luigi));
        assert_eq!(take_picked(), None);
    }
}
