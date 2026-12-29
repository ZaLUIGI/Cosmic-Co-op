//! Comet mode: a mission without a comet of its own is played under a Daredevil or Speedy one.
//! The game keeps a stage's comet name in its comet keeper; giving it one is all it takes.

use sb4_code::at;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use sb4_runtime::Cpu;

unsafe extern "Rust" {
    safe fn orig_fn_80372820(c: &mut Cpu);
    safe fn orig_fn_80372b40(c: &mut Cpu);
    safe fn orig_fn_80372ae0(c: &mut Cpu);
    /// `MR::isStageMarioFaceShipOrWorldMap()`.
    safe fn fn_80056af0(c: &mut Cpu);
    /// `MR::isStageFileSelect()`.
    safe fn fn_80056830(c: &mut Cpu);
    /// `MR::isStageStoryBook()`.
    safe fn fn_80056be0(c: &mut Cpu);
}

/// The game's own "Dark" string, which makes the stage a Daredevil comet.
const DARK: u32 = at(0x8065_d900);
/// The game's own "Red" string, which makes it a Speedy one.
const RED: u32 = at(0x807c_f888);
/// Where the keeper holds the comet's name.
const NAME_AT: u32 = 0xc;

/// The comet keeper being set up, or 0 outside its setup or where no comet is wanted.
static KEEPER: AtomicU32 = AtomicU32::new(0);
/// What the player chose when the setup began: 1 Daredevil, 2 Speedy, 3 both; 0 for none.
static MODE: AtomicU32 = AtomicU32::new(0);
/// The comet was given its name by us and is a Speedy one.
static SPEEDY: AtomicBool = AtomicBool::new(false);

const DAREDEVIL: u32 = 1;
const SPEEDY_BIT: u32 = 2;

fn is_no_place_for_comet(c: &mut Cpu) -> bool {
    [fn_80056af0, fn_80056830, fn_80056be0].into_iter().any(|is_stage| {
        is_stage(c);
        c.r[3] & 0xff != 0
    })
}

#[unsafe(no_mangle)]
pub fn hle_comet_setup(c: &mut Cpu) {
    let (link, keeper) = (c.lr, c.r[3]);
    SPEEDY.store(false, Ordering::Relaxed);
    let mode = {
        let choices = crate::conveniences::choices();
        u32::from(choices.comet_mode.daredevil()) * DAREDEVIL + u32::from(choices.comet_mode.speedy()) * SPEEDY_BIT
    };
    if mode != 0 && !is_no_place_for_comet(c) {
        MODE.store(mode, Ordering::Relaxed);
        KEEPER.store(keeper, Ordering::Relaxed);
    }
    c.lr = link;
    c.r[3] = keeper;
    orig_fn_80372820(c);
    KEEPER.store(0, Ordering::Relaxed);
}

/// Reads the comet's name from the scenario; ours goes in only where it found none.
#[unsafe(no_mangle)]
pub fn hle_comet_name(c: &mut Cpu) {
    let this = c.r[3];
    orig_fn_80372b40(c);
    let keeper = KEEPER.load(Ordering::Relaxed);
    if keeper == 0 || this != keeper || c.mem.r32(keeper + NAME_AT) != 0 {
        return;
    }
    let mode = MODE.load(Ordering::Relaxed);
    let name = if mode & DAREDEVIL != 0 { DARK } else { RED };
    c.mem.w32(keeper + NAME_AT, name);
    SPEEDY.store(mode & SPEEDY_BIT != 0, Ordering::Relaxed);
}

/// The seconds a Speedy comet gives.
#[unsafe(no_mangle)]
pub fn hle_comet_time(c: &mut Cpu) {
    orig_fn_80372ae0(c);
    if SPEEDY.load(Ordering::Relaxed) {
        c.r[3] = crate::conveniences::choices().speedy_time;
    }
}
