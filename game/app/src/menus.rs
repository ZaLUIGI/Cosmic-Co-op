//! Clicking in the game's menus. In play the mouse's left button is B (it shoots star bits)
//! and the right one spins, but on the Wii a menu is worked by pointing and pressing A, and B
//! goes back: so while the game waits in a menu, the left button is A there and the right one
//! B (`sb4_input::set_menu_pick`), and a click that misses does not go back.
//!
//! The game waits in a menu while, every frame, it asks whether A was pressed on what the
//! remote points at (save files, buttons, star select: `8002ab20`), whether A was pressed in
//! system UI (talk boxes, choices, storybook, prompts: `8002a9a0`), whether A or B was pressed on
//! the first remote from a menu/world-map/talk/info caller (`8002a400`, `8002a430` filtered by
//! return address so gameplay callers like Pull Stars, Sling Stars, Yoshi, Star Ball and Fluzzard
//! never switch the mouse to menu mode), or, on the title screen, whether B is held with A
//! ("press A and B": `8002a050` from `804a520c`).

use sb4_code::at;
use sb4_runtime::Cpu;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

unsafe extern "Rust" {
    safe fn orig_fn_8002ab20(c: &mut Cpu);
    safe fn orig_fn_8002a430(c: &mut Cpu);
    safe fn orig_fn_8002a050(c: &mut Cpu);
}

/// The game asked one of the menus' questions since the first remote was last read.
static ASKED: AtomicBool = AtomicBool::new(false);
/// Reads of the first remote running, each after a frame that asked.
static ASKING_FRAMES: AtomicU32 = AtomicU32::new(0);
/// Frames running that make a menu: more than one, so that a question asked once in play
/// (when B is pressed) is not one.
const MENU_AFTER: u32 = 2;
/// Reads of the first remote running with no question, since the last menu.
static QUIET_FRAMES: AtomicU32 = AtomicU32::new(0);
/// How long the prompts show the menus' buttons after the game stops asking (a second and a
/// half): what a menu leaves on the screen fades out after the pick, as the title screen's
/// "press A and B" does once they are pressed, and is not to show the buttons of play meanwhile.
/// The buttons themselves are as bound in play at once, so that a click as play starts again
/// does what play binds it to.
const PROMPTS_LINGER: u32 = 90;

/// Called as the first remote is read, once a frame: whether the frame before asked, and so
/// whether the left button is A now.
pub fn before_read() {
    let asked = ASKED.swap(false, Ordering::Relaxed);
    let frames = if asked { ASKING_FRAMES.load(Ordering::Relaxed).saturating_add(1) } else { 0 };
    ASKING_FRAMES.store(frames, Ordering::Relaxed);
    let picking = frames >= MENU_AFTER || sb4_render::power_up_bar::takes_clicks();
    let quiet = if asked { 0 } else { QUIET_FRAMES.load(Ordering::Relaxed).saturating_add(1) };
    QUIET_FRAMES.store(quiet, Ordering::Relaxed);
    sb4_input::set_menu_prompts(prompts_shown(sb4_input::menu_prompts(), picking, quiet));
    if picking != sb4_input::menu_pick() {
        sb4_input::set_menu_pick(picking);
        eprintln!("{}", if picking { "[input] in a menu: the mouse's left button is A, its right one B" } else { "[input] in play: the mouse's buttons are as bound" });
    }
}

/// The menus' "was A pressed on what is pointed at" (`() -> bool`, the first remote):
/// save files, Mii select, `ButtonPaneController`, and `ScenarioSelectLayout` (star select).
#[unsafe(no_mangle)]
pub fn hle_menu_decide(c: &mut Cpu) {
    ASKED.store(true, Ordering::Relaxed);
    orig_fn_8002ab20(c);
}

/// System UI "was A pressed" (`() -> bool`, the first remote): talk boxes, choice dialogs,
/// storybook pages, and layout prompts.
pub fn system_ui_asks_a() {
    ASKED.store(true, Ordering::Relaxed);
}

/// The pause menu waits for a choice. (The game itself asks only while its own buttons are pointed at,
/// and ours are beside them.)
pub fn pause_menu_waits() {
    ASKED.store(true, Ordering::Relaxed);
}

/// Return addresses for UI, world map, talk and info callers of `core_pad_trigger_a` (`8002a400`).
/// Gameplay callers (Pull Stars, Jump Stands, Mario Launchers, Fluzzard, Star Ball, Tube Sliders,
/// etc.) are intentionally excluded so pressing Space to jump/act stays in play mode.
/// (The American version's addresses, as they are in this one: see `sb4_code::at`.)
const UI_TRIGGER_A: [u32; 16] = [
    // Talk / choice dialogs (SyTalkOk, SelectOK, SelectNext)
    at(0x8014_13d0),
    at(0x8014_6b30),
    at(0x8014_6c28),
    at(0x8014_6c88),
    // Info / tutorial popups (CS_CLICK_CLOSE, SE_SY_TALK_OK, InformationObserverLifeUpLuigi)
    at(0x8047_9640),
    at(0x8047_9a94),
    // World map galaxy selection, navigation and confirmation (incl. tail calls via 804f60e0)
    at(0x804e_08e8),
    at(0x804e_1164),
    at(0x804e_13b4),
    at(0x804f_4574),
    at(0x804f_601c),
    at(0x804f_6054),
    at(0x804f_6544),
    at(0x804f_6784),
    at(0x804f_b67c),
    at(0x804f_d49c),
];

fn is_ui_trigger_a(lr: u32) -> bool {
    UI_TRIGGER_A.contains(&lr)
}

/// "Was A pressed on remote `chan`" (`(chan) -> bool`): counts as a menu only on channel 0 from
/// known UI, world map, talk and info callers.
pub fn remote_asks_a(c: &Cpu) {
    if c.r[3] == 0 && is_ui_trigger_a(c.lr) {
        ASKED.store(true, Ordering::Relaxed);
    }
}

/// Return addresses for menu and world map "back" callers of `core_pad_trigger_b` (`8002a430`).
/// Gameplay callers (Pull Stars, Mario Launchers, Yoshi) are intentionally excluded.
const UI_TRIGGER_B: [u32; 3] = [
    // Menu cancel (SE_SY_GALAXY_DECIDE_CANCEL)
    at(0x8045_eb98),
    at(0x8046_fba8),
    // World map back / cancel
    at(0x804f_b68c),
];

fn is_ui_trigger_b(lr: u32) -> bool {
    UI_TRIGGER_B.contains(&lr)
}

/// "Was B pressed on remote `chan`" (`(chan) -> bool`): counts as a menu's "back" only on
/// channel 0 from known menu and world map callers.
#[unsafe(no_mangle)]
pub fn hle_core_pad_trigger_b(c: &mut Cpu) {
    if c.r[3] == 0 && is_ui_trigger_b(c.lr) {
        ASKED.store(true, Ordering::Relaxed);
    }
    if crate::yoshi::keeps_b_from(c.lr) {
        c.r[3] = 0;
        return;
    }
    orig_fn_8002a430(c);
}

/// Where the title screen's "press A and B" asks whether B is held returns to.
const TITLE_ASKS_B: u32 = at(0x804a_5210);

/// "Is B held on remote `chan`" (`(chan) -> bool`): from the title screen, its "press A and B".
#[unsafe(no_mangle)]
pub fn hle_core_pad_button_b(c: &mut Cpu) {
    if c.lr == TITLE_ASKS_B {
        ASKED.store(true, Ordering::Relaxed);
    }
    orig_fn_8002a050(c);
}

/// Whether the prompts show the menus' buttons, from whether they did, whether the game waits in
/// a menu now and how many frames running it has not asked.
fn prompts_shown(were: bool, picking: bool, quiet: u32) -> bool {
    picking || were && quiet < PROMPTS_LINGER
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompts_keep_the_menus_buttons_while_a_menu_fades_out() {
        // In a menu: shown.
        assert!(prompts_shown(false, true, 0));
        // A and B pressed on the title screen: the game stops asking, the prompt fades, and it
        // still shows the mouse's buttons.
        assert!(prompts_shown(true, false, 1));
        assert!(prompts_shown(true, false, PROMPTS_LINGER - 1));
        // Then the buttons of play.
        assert!(!prompts_shown(true, false, PROMPTS_LINGER));
        // In play, a question asked once (B pressed) makes no menu.
        assert!(!prompts_shown(false, false, 0));
    }

    #[test]
    fn core_pad_allowlists_separate_ui_from_gameplay() {
        // World map galaxy select, talk OK, info popup.
        assert!(is_ui_trigger_a(at(0x804f_d49c)));
        assert!(is_ui_trigger_a(at(0x804f_b67c)));
        assert!(is_ui_trigger_a(at(0x804e_08e8)));
        assert!(is_ui_trigger_a(at(0x804f_4574)));
        assert!(is_ui_trigger_a(at(0x8014_13d0)));
        assert!(is_ui_trigger_a(at(0x8047_9640)));
        // Gameplay callers must stay out (Pull Star, Launcher, Fluzzard, Star Ball, Tube Slider).
        assert!(!is_ui_trigger_a(at(0x802a_77ac)));
        assert!(!is_ui_trigger_a(at(0x802c_e32c)));
        assert!(!is_ui_trigger_a(at(0x8042_d9cc)));
        assert!(!is_ui_trigger_a(at(0x8043_bae8)));
        assert!(!is_ui_trigger_a(at(0x8044_c088)));

        // Menu cancel and world map back.
        assert!(is_ui_trigger_b(at(0x8045_eb98)));
        assert!(is_ui_trigger_b(at(0x8046_fba8)));
        assert!(is_ui_trigger_b(at(0x804f_b68c)));
        // Gameplay callers must stay out (Pull Star, Launcher, Yoshi).
        assert!(!is_ui_trigger_b(at(0x802a_77bc)));
        assert!(!is_ui_trigger_b(at(0x802c_e368)));
        assert!(!is_ui_trigger_b(at(0x8041_e060)));
    }
}
