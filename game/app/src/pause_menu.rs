//! What we ask in the pause menu's own yes/no box: `-` in a stage asks "Restart this stage?", and on yes the stage
//! starts over the way the game's retry does; `1` and the Character button ask to change who is played. It also tells
//! the window when the menu waits for a choice, which shows its buttons over it.

use sb4_code::at;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use sb4_runtime::Cpu;
use sb4_settings::Character;

use crate::character;
use crate::coop::party;

unsafe extern "Rust" {
    /// `PauseMenu::exeSelecting(this)`: one frame of the menu waiting for a choice.
    safe fn orig_fn_804876f0(c: &mut Cpu);
    /// `SysInfoWindow::appear(this, message, type, position, kind)`.
    safe fn orig_fn_804a2950(c: &mut Cpu);
    /// `GameSequenceFunction::requestChangeStageWorldMap()`: what the menu's "yes" asks for.
    safe fn orig_fn_804d6460(c: &mut Cpu);
    /// `GameSequenceFunction::notifyToGameSequenceProgressToEndScene()`: the same on the World Map and the Starship.
    safe fn orig_fn_804d6260(c: &mut Cpu);
    /// `MR::testCorePadTriggerMinus(pad)`: - was pressed this frame.
    safe fn fn_8002a4f0(c: &mut Cpu);
    /// `MR::testCorePadTrigger1(pad)`.
    safe fn fn_8002a460(c: &mut Cpu);
    /// `MR::setTextBoxMessageRecursive(layout, paneName, text)`.
    safe fn fn_8002e920(c: &mut Cpu);
    /// The menu's test for the World Map and the Starship, where there is nothing to restart.
    safe fn fn_80486bd0(c: &mut Cpu);
    /// `MR::isStageMarioFaceShip()`.
    safe fn fn_80056a20(c: &mut Cpu);
    /// `MR::isStageWorldMap()`.
    safe fn fn_80056a30(c: &mut Cpu);
    /// `GameSequenceFunction::requestChangeStageMarioFaceShip(scenario, start)`.
    safe fn fn_804d63f0(c: &mut Cpu);
    /// `PauseMenu::forceToWaitAllButton(this)`.
    safe fn fn_804874f0(c: &mut Cpu);
    /// `LayoutActor::setNerve(this, nerve)`.
    safe fn fn_8047a420(c: &mut Cpu);
    /// `GameSequenceFunction::restartCurrentStageAndClearAfterMiss()`.
    safe fn fn_804d6840(c: &mut Cpu);
}

/// The menu's Confirm state (a nerve object in the small data area).
const CONFIRM_NERVE: u32 = at(0x807D_5734);
/// Where `PauseMenu::exeConfirm` goes on after showing its box, and after the player answers yes.
const SHOWS_BOX: u32 = at(0x8048_7c60);
const ANSWERED_YES: u32 = at(0x8048_7cb8);
const ANSWERED_YES_IN_HUB: u32 = at(0x8048_7cb0);

/// The box's text pane.
const TEXT_PANE: &str = "TxtConfirm";
/// Where the strings go in the frame the calls here make for themselves.
const PANE_SLOT: u32 = 16;
const QUESTION_SLOT: u32 = 32;
const FRAME_SIZE: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Question {
    Restart,
    /// From one brother to the other.
    Switch(Character),
    /// Someone from the list of characters.
    PlayAs(Character),
}

impl Question {
    fn text(self) -> String {
        match self {
            Question::Restart => "Restart this stage?".into(),
            Question::Switch(to) => format!("Switch to {}?", to.label()),
            Question::PlayAs(to) => format!("Play as {}?", to.label()),
        }
    }
}

/// The question the menu's box is open for, when it is not one of the game's own.
static ASKING: Mutex<Option<Question>> = Mutex::new(None);

/// The main loop frame the menu last waited for a choice, plus one (0: never).
static LAST_SELECTING: AtomicU64 = AtomicU64::new(0);

/// Whether the pause menu is up: it waited for a choice in the last two frames.
pub fn is_open() -> bool {
    let last = LAST_SELECTING.load(Ordering::Relaxed);
    last != 0 && crate::warp::frame() - (last - 1) <= 2
}

/// Calls a game function with one argument in r3 and returns its r3.
fn call(c: &mut Cpu, f: fn(&mut Cpu), r3: u32) -> u32 {
    c.r[3] = r3;
    f(c);
    c.r[3]
}

/// What the player asked for this frame.
fn asked(c: &mut Cpu) -> Option<Question> {
    let picked = sb4_render::character_page::take_picked();
    if party::skipping() {
        return None;
    }
    if let Some(character) = picked {
        return Some(Question::PlayAs(character));
    }
    if call(c, fn_8002a4f0, 0) & 0xff != 0 && call(c, fn_80486bd0, 0) & 0xff == 0 {
        return Some(Question::Restart);
    }
    if call(c, fn_8002a460, 0) & 0xff != 0 {
        return Some(Question::Switch(if character::luigi_plays(c) { Character::Mario } else { Character::Luigi }));
    }
    None
}

#[unsafe(no_mangle)]
pub fn hle_pause_selecting(c: &mut Cpu) {
    let (link, menu) = (c.lr, c.r[3]);
    LAST_SELECTING.store(crate::warp::frame() + 1, Ordering::Relaxed);
    sb4_render::pause_button::menu_waits(!party::skipping());
    crate::menus::pause_menu_waits();
    let question = asked(c);
    *ASKING.lock().unwrap() = question;
    if question.is_some() {
        sb4_render::pause_button::menu_left();
        call(c, fn_804874f0, menu);
        c.r[3] = menu;
        c.r[4] = CONFIRM_NERVE;
        fn_8047a420(c);
        c.lr = link;
        return;
    }
    c.r[3] = menu;
    c.lr = link;
    orig_fn_804876f0(c);
}

/// Puts the question in the box once the menu has shown it.
#[unsafe(no_mangle)]
pub fn hle_message_window(c: &mut Cpu) {
    let (link, window, sp) = (c.lr, c.r[3], c.r[1]);
    orig_fn_804a2950(c);
    let Some(question) = ASKING.lock().unwrap().filter(|_| link == SHOWS_BOX) else { return };
    c.r[1] = sp - FRAME_SIZE;
    let pane = c.r[1] + PANE_SLOT;
    c.mem.write_bytes(pane, TEXT_PANE.as_bytes());
    c.mem.w8(pane + TEXT_PANE.len() as u32, 0);
    let text = c.r[1] + QUESTION_SLOT;
    for (i, unit) in question.text().encode_utf16().chain([0]).enumerate() {
        c.mem.w16(text + 2 * i as u32, unit);
    }
    c.r[3] = window;
    c.r[4] = pane;
    c.r[5] = text;
    fn_8002e920(c);
    c.r[1] = sp;
    c.lr = link;
}

/// The menu's "yes" asks for the world map; for our questions the stage starts over instead.
#[unsafe(no_mangle)]
pub fn hle_world_map_request(c: &mut Cpu) {
    let link = c.lr;
    let question = if link == ANSWERED_YES { ASKING.lock().unwrap().take() } else { None };
    match question {
        None => orig_fn_804d6460(c),
        Some(Question::Switch(to) | Question::PlayAs(to)) if character::restart_as(c, to) => {}
        Some(_) => fn_804d6840(c),
    }
    c.lr = link;
}

/// On the World Map, on the Starship and in the prologue the menu's "yes" goes back to the title; for our questions the
/// place is loaded anew with the new character.
#[unsafe(no_mangle)]
pub fn hle_hub_reload(c: &mut Cpu) {
    let link = c.lr;
    let question = if link == ANSWERED_YES_IN_HUB { ASKING.lock().unwrap().take() } else { None };
    let Some(Question::Switch(to) | Question::PlayAs(to)) = question else { return orig_fn_804d6260(c) };
    character::change_in_hub(c, to);
    if call(c, fn_80056a20, 0) & 0xff != 0 {
        c.r[3] = 0;
        c.r[4] = u32::MAX;
        fn_804d63f0(c);
    } else if call(c, fn_80056a30, 0) & 0xff != 0 {
        orig_fn_804d6460(c);
    } else {
        fn_804d6840(c);
    }
    c.lr = link;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_question_fits_the_frame_it_is_put_in() {
        for character in Character::ALL {
            for question in [Question::Restart, Question::Switch(character), Question::PlayAs(character)] {
                let units = question.text().encode_utf16().count() as u32 + 1;
                assert!(QUESTION_SLOT + 2 * units <= FRAME_SIZE, "{question:?}");
            }
        }
    }
}
