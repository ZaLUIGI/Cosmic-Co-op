//! The game's own functions a party changes: no talk, no lives lost, a Launch Star and a Sling Star out from the start, no way out
//! of the pause menu, and a layout for the round's end.

use sb4_code::at;
use sb4_runtime::Cpu;

use super::{effects, ending, on, skipping};
use crate::coop::puppet::{call, is_ram, ram_word};

unsafe extern "Rust" {
    /// `TalkDirector::isInvalidTalk`.
    safe fn orig_fn_803799d0(c: &mut Cpu);
    /// `SuperSpinDriver::initAppearState(this, iter)`.
    safe fn orig_fn_8031e950(c: &mut Cpu);
    /// `MR::useStageSwitchSyncAppear(actor, iter)` and `MR::useStageSwitchAwake(actor, iter)`.
    safe fn orig_fn_8001aa10(c: &mut Cpu);
    safe fn orig_fn_8001a570(c: &mut Cpu);
    /// `MR::decPlayerLeft()` and `GameDataFunction::addPlayerLeft(change)`.
    safe fn orig_fn_800238d0(c: &mut Cpu);
    safe fn orig_fn_804d3ae0(c: &mut Cpu);
    /// `GameScene::initSequences(this)`.
    safe fn orig_fn_80451ec0(c: &mut Cpu);
    /// `PauseMenu::appear(this)`, and the menu's test for the places it offers no way back from.
    safe fn orig_fn_80487070(c: &mut Cpu);
    safe fn orig_fn_80486bd0(c: &mut Cpu);
    /// `MR::hidePaneRecursive(layout, pane)`.
    safe fn fn_8002ee10(c: &mut Cpu);
}

/// `SpinDriver::init` asks for its appear switch and its awake switch from these places; a Launch Star's `init` asks for its awake
/// switch from the last.
const SLING_APPEAR_SWITCH: u32 = at(0x8030_BBCC);
const SLING_AWAKE_SWITCH: u32 = at(0x8030_BBF0);
const LAUNCH_AWAKE_SWITCH: u32 = at(0x8031_E388);
/// A live actor's table of functions, and where `makeActorAppeared` is in it.
const VTABLE_APPEAR: u32 = 0x30;
/// `PauseMenu`: the button that offers Save and Quit, and its pane's name in the game's data.
const PAUSE_DOWN_BUTTON: u32 = 0x30;
const PAUSE_DOWN_PANE: (u32, &str) = (at(0x806F_5DDC), "DownButton");

/// In a round nobody talks: it would stop the player mid-hunt. Nor over the round's end.
#[unsafe(no_mangle)]
pub fn hle_party_talk(c: &mut Cpu) {
    if skipping() || ending() {
        c.r[3] = 1;
    } else {
        orig_fn_803799d0(c);
    }
}

/// The actor appears at once, as if its appear switch had been turned.
fn appears_now(c: &mut Cpu) {
    let actor = c.r[3];
    let Some(table) = ram_word(c.mem, actor) else { return };
    if !is_ram(table + VTABLE_APPEAR, 4) {
        return;
    }
    let (link, appear) = (c.lr, c.mem.r32(table + VTABLE_APPEAR));
    c.call_indirect(appear);
    c.lr = link;
}

/// With the whole map open, a Launch Star is out from the start whatever would bring it.
#[unsafe(no_mangle)]
pub fn hle_party_launch_star(c: &mut Cpu) {
    if skipping() {
        appears_now(c);
    } else {
        orig_fn_8031e950(c);
    }
}

/// A Sling Star's appear switch is not waited for: it appears, and `SpinDriver::init` goes on as if the switch were not there.
#[unsafe(no_mangle)]
pub fn hle_party_sling_appear(c: &mut Cpu) {
    if c.lr == SLING_APPEAR_SWITCH && skipping() {
        appears_now(c);
        c.r[3] = 0;
    } else {
        orig_fn_8001aa10(c);
    }
}

/// ... and neither is an awake switch.
#[unsafe(no_mangle)]
pub fn hle_party_awake(c: &mut Cpu) {
    if skipping() && (c.lr == SLING_AWAKE_SWITCH || c.lr == LAUNCH_AWAKE_SWITCH) {
        c.r[3] = 0;
    } else {
        orig_fn_8001a570(c);
    }
}

/// A party takes no lives: a death starts the stage again, or the player is out, and no game over comes.
#[unsafe(no_mangle)]
pub fn hle_party_lose_life(c: &mut Cpu) {
    if !on() {
        orig_fn_800238d0(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_party_change_lives(c: &mut Cpu) {
    if !on() || (c.r[3] as i32) >= 0 {
        orig_fn_804d3ae0(c);
    }
}

/// The round's end is drawn by the race's layout, made where the game makes its own pieces of a scene.
#[unsafe(no_mangle)]
pub fn hle_party_init_sequences(c: &mut Cpu) {
    if crate::coop::active() && super::in_round() {
        effects::make_race_layout(c);
    }
    orig_fn_80451ec0(c);
}

/// Through a round the pause menu offers no way out: leaving would break the round.
#[unsafe(no_mangle)]
pub fn hle_party_pause_back(c: &mut Cpu) {
    if skipping() {
        c.r[3] = 1;
    } else {
        orig_fn_80486bd0(c);
    }
}

/// ... nor Save and Quit: the middle button is left out the way the game leaves it out itself (no controller, pane hidden).
#[unsafe(no_mangle)]
pub fn hle_party_pause_appear(c: &mut Cpu) {
    if skipping() && is_ram(c.r[3] + PAUSE_DOWN_BUTTON, 4) && effects::is_text(c.mem, PAUSE_DOWN_PANE) {
        let menu = c.r[3];
        c.mem.w32(menu + PAUSE_DOWN_BUTTON, 0);
        let link = c.lr;
        call(c, fn_8002ee10, &[menu, PAUSE_DOWN_PANE.0]);
        c.r[3] = menu;
        c.lr = link;
    }
    orig_fn_80487070(c);
}
