//! Talk and cutscenes: text that runs faster while B is held, and + held for a moment speeds up
//! a cutscene or a talk that holds Mario, pressing A for the player so its pages turn.
//!
//! The hooks only watch what the game is doing; [`hurry`] is called with the first player's
//! buttons each time the game reads them and decides from what was seen in the last two frames.

use crate::warp;
use sb4_input::button;
use sb4_runtime::{Cpu, Mem};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

unsafe extern "Rust" {
    safe fn orig_fn_8037d830(c: &mut Cpu);
    safe fn orig_fn_80135f90(c: &mut Cpu);
    safe fn orig_fn_80379db0(c: &mut Cpu);
    safe fn orig_fn_80379f50(c: &mut Cpu);
    /// `MR::testCorePadButtonB(pad)`.
    safe fn fn_8002a050(c: &mut Cpu);
    /// `MR::isPlayerInRush()`.
    safe fn fn_8004ff40(c: &mut Cpu);
    /// `MR::nextStepTagProcessorRecursive(layout, pane)`: the text's next step.
    safe fn fn_8037d4a0(c: &mut Cpu);
}

/// Steps of its text a balloon takes on top of its own while it is hurried.
const EXTRA_STEPS: u32 = 4;
/// In the text former: its layout and its text pane.
const FORMER_LAYOUT: u32 = 0;
const FORMER_PANE: u32 = 0xC;
/// In the demo director: whether a cutscene is running, and the actor that began it.
const DEMO_ACTIVE: u32 = 0x12;
const DEMO_STARTER: u32 = 0x30;

/// How long + is held before it hurries anything: a press to pause never does.
const HOLD_FRAMES: u64 = 20;
/// What was noted this long ago is still going on.
const RECENT: u64 = 2;
/// A choice is left alone for this long after it was shown, so a question waits for the player.
const CHOICE_WAIT: u64 = 30;

struct State {
    plus_since: Option<u64>,
    /// A cutscene was seen running, and when.
    demo_frame: Option<u64>,
    demo_running: bool,
    talk_frame: Option<u64>,
    choice_frame: Option<u64>,
    hurrying: bool,
    /// + is kept from the game until it is let go.
    plus_hidden: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    plus_since: None,
    demo_frame: None,
    demo_running: false,
    talk_frame: None,
    choice_frame: None,
    hurrying: false,
    plus_hidden: false,
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn within(since: Option<u64>, frame: u64) -> bool {
    since.is_some_and(|f| frame <= f + RECENT)
}

impl State {
    fn scene_going(&self, frame: u64) -> bool {
        (self.demo_running && within(self.demo_frame, frame)) || within(self.talk_frame, frame)
    }

    fn choice_waits(&self, frame: u64) -> bool {
        self.choice_frame.is_some_and(|f| frame <= f + CHOICE_WAIT)
    }
}

/// The buttons the game is about to read, with A pressed in the frames a hurried scene needs it.
pub fn hurry(mut buttons: u32) -> u32 {
    let frame = warp::frame();
    let party = crate::coop::party::skipping();
    let allowed = (crate::conveniences::skip_cutscenes() || party) && !crate::pause_menu::is_open();
    let mut s = state();
    if buttons & button::PLUS == 0 {
        s.plus_since = None;
    } else if s.plus_since.is_none() {
        s.plus_since = Some(frame);
    }
    let held_long = s.plus_since.is_some_and(|f| frame >= f + HOLD_FRAMES);
    let asked = party || (buttons & button::PLUS != 0 && (held_long || s.hurrying));
    let on = allowed && asked && s.scene_going(frame);
    // Pressed and let go by turns: only a new press turns a page.
    if on && !s.choice_waits(frame) && frame & 3 < 2 {
        buttons |= button::A;
    }
    // One frame of + after the scene is enough to open the pause menu.
    s.plus_hidden = (on || s.plus_hidden) && buttons & button::PLUS != 0;
    if s.plus_hidden {
        buttons &= !button::PLUS;
    }
    let changed = on != s.hurrying;
    s.hurrying = on;
    drop(s);
    if changed {
        sb4_render::hurry::set(on);
    }
    buttons
}

/// A cutscene was running in the last two frames.
pub fn demo_going() -> bool {
    let s = state();
    s.demo_running && within(s.demo_frame, warp::frame())
}

fn hurrying() -> bool {
    state().hurrying
}

/// `TalkTextFormer::updateTalking`: while B is held, or a scene is hurried, the text takes more steps.
#[unsafe(no_mangle)]
pub fn hle_talk_text(c: &mut Cpu) {
    let (former, link) = (c.r[3], c.lr);
    c.r[3] = 0;
    fn_8002a050(c);
    let faster = c.r[3] & 0xff != 0 || hurrying();
    if faster && Mem::is_ram(former, FORMER_PANE + 4) {
        let (layout, pane) = (c.mem.r32(former + FORMER_LAYOUT), c.mem.r32(former + FORMER_PANE));
        for _ in 0..EXTRA_STEPS {
            c.r[3] = layout;
            c.r[4] = pane;
            fn_8037d4a0(c);
        }
    }
    c.r[3] = former;
    c.lr = link;
    orig_fn_8037d830(c);
}

/// The scene's demo director, and whether a cutscene ran since that was last asked.
static DIRECTOR: AtomicU32 = AtomicU32::new(0);
static SCENE_RAN: AtomicBool = AtomicBool::new(false);

/// Whether the game runs a cutscene now, one that began in this frame too.
pub fn in_scene(mem: Mem) -> bool {
    let director = DIRECTOR.load(Ordering::Acquire);
    Mem::is_ram(director + DEMO_ACTIVE, 1) && mem.r8(director + DEMO_ACTIVE) != 0
}

/// The actor that began the cutscene that runs now.
pub fn scene_starter(mem: Mem) -> Option<u32> {
    in_scene(mem).then(|| mem.r32(DIRECTOR.load(Ordering::Acquire) + DEMO_STARTER))
}

/// Whether a cutscene ran since the last time this was asked.
pub fn scene_ran() -> bool {
    SCENE_RAN.swap(false, Ordering::AcqRel)
}

/// `DemoDirector::movement`.
#[unsafe(no_mangle)]
pub fn hle_demo_director(c: &mut Cpu) {
    let director = c.r[3];
    DIRECTOR.store(director, Ordering::Release);
    let running = in_scene(c.mem);
    if running {
        SCENE_RAN.store(true, Ordering::Release);
    }
    let mut s = state();
    s.demo_frame = Some(warp::frame());
    s.demo_running = running;
    drop(s);
    orig_fn_80135f90(c);
}

/// `TalkDirector::exeTalk`: a talk that holds Mario counts, not a balloon heard while he walks.
#[unsafe(no_mangle)]
pub fn hle_talk_goes_on(c: &mut Cpu) {
    let (director, link) = (c.r[3], c.lr);
    fn_8004ff40(c);
    if c.r[3] & 0xff != 0 {
        state().talk_frame = Some(warp::frame());
    }
    c.r[3] = director;
    c.lr = link;
    orig_fn_80379db0(c);
}

/// `TalkDirector::exeSlct`: a choice is shown.
#[unsafe(no_mangle)]
pub fn hle_talk_choice(c: &mut Cpu) {
    state().choice_frame = Some(warp::frame());
    orig_fn_80379f50(c);
}
