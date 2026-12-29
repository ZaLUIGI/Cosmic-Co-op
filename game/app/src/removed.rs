//! Parts of the console game this PC port leaves out, routed here by `sb4.cfg`:
//!
//! - The wrist-strap warning shown at boot.
//! - The HOME menu. The game would read its six files at boot, link its module
//!   (`ModuleData/HomeButtonMenuWrapperRSO.rso`) and call it through seven jump functions. None of
//!   that happens, and no input sends the HOME button, so the game never asks for the menu.

use sb4_code::at;
use sb4_runtime::Cpu;

unsafe extern "Rust" {
    /// `NerveExecutor::setNerve(this, nerve)`: moves a game object to another state.
    safe fn fn_804c4cc0(c: &mut Cpu);
    /// The game's reader for its startup files of "type 0".
    safe fn orig_fn_80025970(c: &mut Cpu);
}

/// The boot scene's state that waits for the system, then starts the next scene: a nerve
/// object in small data.
const BOOT_WAIT_FOR_SYSTEM: u32 = at(0x807d_5350);

/// The boot scene's first state, which fades the wrist-strap warning in (`r3`: the scene). The
/// scene goes straight to waiting for the system instead. The warning's layout starts hidden and
/// the scene's fader starts opaque black, which is where the three skipped states would have left
/// them, so nothing of the warning is ever shown.
#[unsafe(no_mangle)]
pub fn hle_strap_screen(c: &mut Cpu) {
    c.r[4] = BOOT_WAIT_FOR_SYSTEM;
    fn_804c4cc0(c);
}

/// The HOME menu's files, as the game's startup file table points at their paths:
/// `/HomeButton2/SpeakerSe.arc`, `/HomeButton2/home.csv`, `/HomeButton2/config.txt`,
/// `/ModuleData/HomeButtonMenuWrapperRSO.rso`, `/ModuleData/product.sel` and the localized
/// `/LayoutData/HomeButton.arc`, about 730 KB in all. They are the table's only entries of
/// "type 0".
const HOME_MENU_FILES: [u32; 6] = [
    at(0x806f_ce58),
    at(0x806f_ce74),
    at(0x806f_ce90),
    at(0x806f_cf78),
    at(0x806f_cfa8),
    at(0x806f_cfc0),
];

/// Reads one startup file of "type 0" at boot (`r3`: its path, as the table points at it). The
/// HOME menu's files are skipped. They are the only files read this way, so this reads nothing;
/// the original stays as a fallback for any other path.
#[unsafe(no_mangle)]
pub fn hle_startup_file_load(c: &mut Cpu) {
    if !HOME_MENU_FILES.contains(&c.r[3]) {
        orig_fn_80025970(c);
    }
}

/// Would look the HOME menu's files up by name (and open `config.txt` for its size) to fill in
/// the data block `HBMCreate` takes. Nothing reads that block now.
#[unsafe(no_mangle)]
pub fn hle_home_menu_data(_c: &mut Cpu) {}

/// Would look up `product.sel` and the HOME menu module, link it, run its start-up code and look
/// up its seven functions. Nothing is linked.
#[unsafe(no_mangle)]
pub fn hle_home_menu_load(_c: &mut Cpu) {}

/// Each of the seven HOME menu functions. They return 0, which from `HBMGetSelectBtnNum` means
/// the menu has closed and the game carries on (what `HBMCalc` returns is ignored).
#[unsafe(no_mangle)]
pub fn hle_home_menu_call(c: &mut Cpu) {
    c.r[3] = 0;
}
