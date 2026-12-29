//! The choices of the settings' "Gameplay" rows, and what is always eased: the pause menu opens on
//! a short press, and a Comet Medal counts as soon as it is picked up.

use crate::region::span;
use std::ops::Range;
use std::sync::{Mutex, RwLock, RwLockReadGuard};

use sb4_coop::HostOptions;
use crate::coop::party;
use sb4_runtime::Cpu;
use sb4_settings::Gameplay;

unsafe extern "Rust" {
    safe fn orig_fn_804d7e40(c: &mut Cpu);
    safe fn orig_fn_80024a20(c: &mut Cpu);
    safe fn orig_fn_8002a9a0(c: &mut Cpu);
    safe fn orig_fn_800249e0(c: &mut Cpu);
    safe fn orig_fn_8002a400(c: &mut Cpu);
    safe fn orig_fn_804c86e0(c: &mut Cpu);
    safe fn orig_fn_804d8150(c: &mut Cpu);
    /// `MR::testCorePadButtonPlus(pad)`.
    safe fn fn_8002a080(c: &mut Cpu);
    /// `MR::getCurrentStageName()`.
    safe fn fn_80056550(c: &mut Cpu);
    /// `GameDataFunction::onGalaxyFlagTicoCoin(galaxy)`.
    safe fn fn_804d2af0(c: &mut Cpu);
}

/// Where a galaxy's opening asks whether it may be skipped, and is: the opening's two parts.
const SKIPS_OPENING: [Range<u32>; 2] = [span(0x8014_3da0..0x8014_3e4c), span(0x8045_3390..0x8045_33d8)];
/// Where a cutscene asks the same.
const SKIPS_CUTSCENE: Range<u32> = span(0x8002_0690..0x8002_07c4);

/// The system sound that repeats while one health is left.
pub const LOW_HEALTH_BEEP: u32 = 0x125;

/// The game opens its pause menu on the frame a button has been held this long.
const PAUSE_HOLD: u32 = 12;

/// What is in force: the player's own choices, but the host's for what the host decides while joined.
static CHOICES: RwLock<Gameplay> = RwLock::new(Gameplay::AS_THE_GAME);
static OWN: Mutex<Gameplay> = Mutex::new(Gameplay::AS_THE_GAME);
static HOST: Mutex<Option<HostOptions>> = Mutex::new(None);

pub fn set(choices: &Gameplay) {
    *OWN.lock().unwrap() = choices.clone();
    sb4_audio::set_effects(choices.audio_effects);
    in_force();
}

/// Joined to a host, its options are the ones that count; `None` once the session is over.
pub fn follow_host(options: Option<HostOptions>) {
    sb4_render::coop_panel::set_follows_host(options.is_some());
    *HOST.lock().unwrap() = options;
    in_force();
}

/// What a host who played with the player's own choices would tell the others.
pub fn options_to_share() -> HostOptions {
    HostOptions::from(&*OWN.lock().unwrap())
}

fn in_force() {
    let mut choices = OWN.lock().unwrap().clone();
    if let Some(host) = *HOST.lock().unwrap() {
        host.apply(&mut choices);
    }
    *CHOICES.write().unwrap() = choices;
}

/// What the player chose, or what the host chose for what it decides.
pub fn choices() -> RwLockReadGuard<'static, Gameplay> {
    CHOICES.read().unwrap()
}

pub fn low_health_beep() -> bool {
    CHOICES.read().unwrap().low_health_beep
}

pub fn skip_cutscenes() -> bool {
    CHOICES.read().unwrap().skip_cutscenes
}

fn from_opening(c: &Cpu) -> bool {
    SKIPS_OPENING.iter().any(|code| code.contains(&c.lr))
}

fn opening_skips(c: &Cpu) -> bool {
    from_opening(c) && CHOICES.read().unwrap().skip_intros
}

fn cutscene_skips(c: &Cpu) -> bool {
    SKIPS_CUTSCENE.contains(&c.lr) && CHOICES.read().unwrap().skip_cutscenes
}

/// A round skips cutscenes without the option and without + held.
fn party_skips_cutscene(c: &Cpu) -> bool {
    SKIPS_CUTSCENE.contains(&c.lr) && party::skipping()
}

/// Runs the game's test of a press, and takes a held + for one if `skips`.
fn or_plus(c: &mut Cpu, test: fn(&mut Cpu), skips: bool) {
    let link = c.lr;
    test(c);
    if skips && c.r[3] & 0xff == 0 {
        c.r[3] = 0;
        fn_8002a080(c);
        c.lr = link;
    }
}

/// Whether enough tries were lost for the Cosmic Guide to come.
#[unsafe(no_mangle)]
pub fn hle_guide_allowed(c: &mut Cpu) {
    if CHOICES.read().unwrap().cosmic_guide {
        orig_fn_804d7e40(c);
    } else {
        c.r[3] = 0;
    }
}

/// Whether this mission was played before.
#[unsafe(no_mangle)]
pub fn hle_mission_visited(c: &mut Cpu) {
    if opening_skips(c) || (from_opening(c) && party::skipping()) {
        c.r[3] = 1;
    } else {
        orig_fn_80024a20(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_decide_pressed(c: &mut Cpu) {
    crate::menus::system_ui_asks_a();
    if from_opening(c) && party::skipping() {
        c.r[3] = 1;
        return;
    }
    let skips = opening_skips(c);
    or_plus(c, orig_fn_8002a9a0, skips);
}

/// Whether this cutscene was seen before.
#[unsafe(no_mangle)]
pub fn hle_cutscene_seen(c: &mut Cpu) {
    if cutscene_skips(c) || party_skips_cutscene(c) {
        c.r[3] = 1;
    } else {
        orig_fn_800249e0(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_a_pressed(c: &mut Cpu) {
    crate::menus::remote_asks_a(c);
    if party_skips_cutscene(c) {
        c.r[3] = 1;
        return;
    }
    let skips = cutscene_skips(c);
    or_plus(c, orig_fn_8002a400, skips);
}

/// Counts the frames + and - have been held.
#[unsafe(no_mangle)]
pub fn hle_pause_button(c: &mut Cpu) {
    let counts = c.r[3];
    orig_fn_804c86e0(c);
    for count in [counts, counts + 4] {
        if c.mem.r32(count) == 1 {
            c.mem.w32(count, PAUSE_HOLD);
        }
    }
}

/// A Comet Medal is picked up. The game puts it in the save only when a star ends the stage.
#[unsafe(no_mangle)]
pub fn hle_medal_taken(c: &mut Cpu) {
    let link = c.lr;
    fn_80056550(c);
    if c.r[3] != 0 {
        fn_804d2af0(c);
    }
    c.lr = link;
    orig_fn_804d8150(c);
}

/// The lesson in tilting the remote for the Star Ball, told as seen already: the stick does the tilting here.
#[unsafe(no_mangle)]
pub fn hle_star_ball_lesson(c: &mut Cpu) {
    c.r[3] = 1;
}

/// The same for Fluzzard's.
#[unsafe(no_mangle)]
pub fn hle_fluzzard_lesson(c: &mut Cpu) {
    c.r[3] = 1;
}
