//! What a round does in the game: the calls that go to the game's own functions.

use sb4_code::at;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_coop::party::Request;
use sb4_render::coop_panel;
use sb4_runtime::{Cpu, Mem};

use super::frame::{Act, RETURN_RISE, Spot, flow};
use super::{ask, frame};
use crate::coop::puppet::{call, read_string};
use crate::coop::{spectate, warp_to};

unsafe extern "Rust" {
    /// `GameSequenceFunction::restartCurrentStageAndClearAfterMiss()`.
    safe fn fn_804d6840(c: &mut Cpu);
    /// `MR::offPlayerControl()` and `MR::onPlayerControl(bool)`.
    safe fn fn_800512b0(c: &mut Cpu);
    safe fn fn_800512e0(c: &mut Cpu);
    /// `MR::stopStageBGM(frames)`, `MR::startSubBGM(name, bool)`, `MR::stopSubBGM(frames)`, `MR::startLastStageBGM()`.
    safe fn fn_8001adf0(c: &mut Cpu);
    safe fn fn_8001b5f0(c: &mut Cpu);
    safe fn fn_8001b640(c: &mut Cpu);
    safe fn fn_8001b080(c: &mut Cpu);
    /// `LayoutActor::appear` and `kill`.
    safe fn fn_8047a3b0(c: &mut Cpu);
    safe fn fn_8047a3d0(c: &mut Cpu);
    /// `MR::showPane`, `hidePane`, `startPaneAnim(layout, pane, anim, 0)`, `emitEffect`, `setTextBoxMessageRecursive`.
    safe fn fn_8002ed50(c: &mut Cpu);
    safe fn fn_8002edd0(c: &mut Cpu);
    safe fn fn_8002f7e0(c: &mut Cpu);
    safe fn fn_800300d0(c: &mut Cpu);
    safe fn fn_8002e920(c: &mut Cpu);
    /// `MR::startSystemSE(name, -1, -1)`.
    safe fn fn_8005ae40(c: &mut Cpu);
    /// `operator new(size)`, `RaceLayout::RaceLayout(this, name)` and `NameObj::initWithoutIter`.
    safe fn fn_80501850(c: &mut Cpu);
    safe fn fn_8048c080(c: &mut Cpu);
    safe fn fn_80339720(c: &mut Cpu);
}

/// The race's jingles for the side that won and for the rest: names the game keeps in its own data, which stay put.
const JINGLE_WIN: (u32, &str) = (at(0x8069_9AB8), "BGM_RACE_WIN");
const JINGLE_LOSE: (u32, &str) = (at(0x8069_9AA8), "BGM_RACE_LOSE");
/// The race layout's own name in the game's data, and what a `RaceLayout` takes up.
const RACE_NAME: (u32, &str) = (at(0x806F_6A80), "Race");
const RACE_LAYOUT_SIZE: u32 = 0x2C;
const FADE_FRAMES: u32 = 30;
/// The race layout's panes and its effect.
const PANE_GOAL: &str = "Goal";
const PANE_TIME: &str = "ScoreTime";
const EFFECT_GOAL: &str = "RaceGoal";
/// What the guest stack holds for a call: the names, then an empty text.
const SCRATCH: u32 = 160;
const NAME_AT: u32 = 8;
const NAME_ROOM: u32 = 28;
const BLANK_AT: u32 = 120;

/// The timer's sounds, as `TimeLimitLayout` plays them.
pub(super) struct Tick;

impl Tick {
    pub const SLOW: u8 = 0;
    pub const QUICK: u8 = 1;
    pub const QUICKEST: u8 = 2;
    pub const SWELL: u8 = 3;
    const NAMES: [&'static str; 4] = ["SE_SY_E3_TIMER_COUNT_1", "SE_SY_E3_TIMER_COUNT_2", "SE_SY_E3_TIMER_COUNT_4", "SE_SY_E3_TIMER_SCALE_UP"];
}

/// The race's layout made for this scene, and what it showed.
#[derive(Default)]
pub(super) struct Race {
    layout: u32,
    scene: u32,
    pub shown: u16,
    pub killed: bool,
}

impl Race {
    pub fn made_in(&self, scene: u32) -> bool {
        self.layout != 0 && self.scene == scene
    }
}

/// A frozen player's session is over: control comes back at the next frame.
static RELEASE: AtomicBool = AtomicBool::new(false);

pub(super) fn hold_released(was_frozen: bool) {
    if was_frozen {
        RELEASE.store(true, Ordering::Release);
    }
}

pub(super) fn release_if_held(c: &mut Cpu) {
    if RELEASE.swap(false, Ordering::AcqRel) {
        call(c, fn_800512e0, &[1]);
    }
}

pub(super) fn perform(c: &mut Cpu, mario: u32, act: Act) {
    match act {
        Act::Restart => drop(call(c, fn_804d6840, &[])),
        Act::GoTo { galaxy, scenario } => warp_to::go_to_stage(c, &galaxy, u32::from(scenario)),
        Act::Loaded(round) => ask(Request::Loaded { round }),
        Act::Watch(player) => spectate::follow(Some(player)),
        Act::StopWatching => spectate::follow(None),
        Act::Notice(text) => coop_panel::notice(&text),
        Act::Freeze => drop(call(c, fn_800512b0, &[])),
        Act::Unfreeze => drop(call(c, fn_800512e0, &[1])),
        Act::Jingle { won } => jingle(c, if won { JINGLE_WIN } else { JINGLE_LOSE }),
        Act::LobbyMusic => {
            call(c, fn_8001b640, &[FADE_FRAMES]);
            call(c, fn_8001b080, &[]);
        }
        Act::RaceEnd { won } => race_end(c, won),
        Act::RaceKill => {
            let layout = flow().as_ref().map_or(0, |f| f.race.layout);
            call(c, fn_8047a3d0, &[layout]);
        }
        Act::Tick(sound) => sound_effect(c, Tick::NAMES[usize::from(sound).min(Tick::NAMES.len() - 1)]),
        Act::Claim { hider, seeker } => ask(Request::Catch { hider, seeker }),
        Act::Return(spot) => put_back(c, mario, spot),
    }
}

/// The game's own text at `at`, when it is the one expected.
pub(super) fn is_text(mem: Mem, (at, text): (u32, &str)) -> bool {
    read_string(mem, at, 32) == text
}

fn jingle(c: &mut Cpu, name: (u32, &str)) {
    if !is_text(c.mem, name) {
        return;
    }
    call(c, fn_8001adf0, &[FADE_FRAMES]);
    call(c, fn_8001b5f0, &[name.0, 0]);
}

/// Runs `f` with room on the guest stack for the names and the empty text a call takes.
fn with_names<R>(c: &mut Cpu, names: &[&str], f: impl FnOnce(&mut Cpu, &[u32], u32) -> R) -> R {
    c.r[1] -= SCRATCH;
    let base = c.r[1];
    let mut at = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let to = base + NAME_AT + NAME_ROOM * i as u32;
        c.mem.write_bytes(to, name.as_bytes());
        c.mem.w8(to + name.len() as u32, 0);
        at.push(to);
    }
    c.mem.w16(base + BLANK_AT, 0);
    let out = f(c, &at, base + BLANK_AT);
    c.r[1] += SCRATCH;
    out
}

fn sound_effect(c: &mut Cpu, name: &str) {
    with_names(c, &[name], |c, at, _| {
        call(c, fn_8005ae40, &[at[0], u32::MAX, u32::MAX]);
    });
}

/// The race's goal for the side that won, with its sparkle; the time is gone from the picture for all. The words of the goal are
/// the frontend's, so the pane's own are blank.
fn race_end(c: &mut Cpu, won: bool) {
    let layout = flow().as_ref().map_or(0, |f| f.race.layout);
    if layout == 0 || !Mem::is_ram(layout, RACE_LAYOUT_SIZE) {
        return;
    }
    with_names(c, &[PANE_GOAL, PANE_TIME, EFFECT_GOAL], |c, at, blank| {
        call(c, fn_8047a3b0, &[layout]);
        call(c, fn_8002edd0, &[layout, at[1]]);
        if won {
            call(c, fn_8002e920, &[layout, at[0], blank]);
            call(c, fn_8002ed50, &[layout, at[0]]);
            call(c, fn_8002f7e0, &[layout, at[0], at[0], 0]);
            call(c, fn_800300d0, &[layout, at[2]]);
        }
    });
}

/// A new scene's race layout, made where the game makes its own pieces. Whether one was made.
pub(super) fn make_race_layout(c: &mut Cpu) -> bool {
    if !is_text(c.mem, RACE_NAME) {
        return false;
    }
    let layout = call(c, fn_80501850, &[RACE_LAYOUT_SIZE]);
    if layout == 0 {
        return false;
    }
    call(c, fn_8048c080, &[layout, RACE_NAME.0]);
    call(c, fn_80339720, &[layout]);
    let mut guard = flow();
    let f = guard.get_or_insert_with(frame::Flow::default);
    f.race = Race { layout, scene: f.scene(), shown: 0, killed: false };
    true
}

fn put_back(c: &mut Cpu, mario: u32, spot: Spot) {
    let at = [0, 1, 2].map(|i| spot.pos[i] + spot.up[i] * RETURN_RISE);
    warp_to::put_down(c, mario, at);
    spectate::reset_camera();
}
