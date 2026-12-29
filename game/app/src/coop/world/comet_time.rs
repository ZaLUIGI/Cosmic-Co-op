//! A comet's time: a player who comes in while its timer runs starts with what the others have left. With all of it, the clocks taken
//! before would be missing, and players out of time by turns would keep them from ever coming back.

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::events::WorldEvent;
use super::with;
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `MR::getSceneObjHolder()` and `SceneObjHolder::getObj(holder, id)`.
    safe fn fn_8045a970(c: &mut Cpu);
    safe fn fn_80459a00(c: &mut Cpu);
}

const EVENT_DIRECTOR: u32 = 4;
const DIRECTOR_COMET: u32 = 0x1C;
/// `CometEventExecutorTimeLimit` and the one with the bomb: the part the comet's keeper holds, the timer on screen, and its seconds.
const EXECUTOR_PART: u32 = 0x90;
const EXECUTOR_LAYOUT: u32 = 0x94;
const EXECUTOR_SECONDS: u32 = 0x98;
/// The timer's vtable, the frames it has left and the frames it starts with; the bomb's has the frames it runs and those gone by.
const TIMER_VTABLE: u32 = at(0x806F_91F0);
const TIMER_LEFT: u32 = 0x2C;
const TIMER_START: u32 = 0x30;
const BOMB_VTABLE: u32 = at(0x806F_1AA0);
const BOMB_START: u32 = 0x2C;
const BOMB_GONE: u32 = 0x34;
const FRAMES_PER_SECOND: u32 = 60;
/// The most a timer shows.
const MOST_LEFT: u32 = 999 * FRAMES_PER_SECOND;

/// The comet's timer in this player's game, as far as the others matter.
#[derive(Default)]
pub(super) struct CometTime {
    started: bool,
    /// What another player had left, and the frame here when they told it.
    told: Option<(u32, u64)>,
}

impl CometTime {
    /// The frames to start with at frame `now`: none if nobody told of any, or it has run out since.
    fn left(&self, now: u64) -> Option<u32> {
        let (left, since) = self.told?;
        let gone = u32::try_from(now.saturating_sub(since)).unwrap_or(u32::MAX);
        left.checked_sub(gone).filter(|&left| left > 0)
    }
}

/// The comet's executor of this stage, if it has a timer.
fn executor(c: &mut Cpu) -> Option<u32> {
    let holder = call(c, fn_8045a970, &[]);
    let director = call(c, fn_80459a00, &[holder, EVENT_DIRECTOR]);
    let mem = c.mem;
    let follow = |from: u32| is_ram(from, 4).then(|| mem.r32(from)).filter(|&to| is_ram(to, 4));
    let part = follow(follow(director + DIRECTOR_COMET)?)?;
    let executor = part - EXECUTOR_PART;
    follow(executor + EXECUTOR_LAYOUT)?;
    Some(executor)
}

fn frames_left(mem: Mem, timer: u32) -> u32 {
    match mem.r32(timer) {
        TIMER_VTABLE => mem.r32(timer + TIMER_LEFT),
        BOMB_VTABLE => mem.r32(timer + BOMB_START).saturating_sub(mem.r32(timer + BOMB_GONE)),
        _ => 0,
    }
}

/// What a newcomer is told of this player's timer, if it runs.
pub(super) fn news(c: &mut Cpu) -> Option<WorldEvent> {
    if !with(|w| w.comet_time.started) {
        return None;
    }
    let executor = executor(c)?;
    let left = frames_left(c.mem, c.mem.r32(executor + EXECUTOR_LAYOUT));
    (left > 0).then_some(WorldEvent::CometTime { left })
}

pub(super) fn apply(left: u32) {
    with(|w| w.comet_time.told = Some((left.min(MOST_LEFT), crate::warp::frame())));
}

/// The comet's timer is about to start here.
pub(super) fn starts(c: &mut Cpu) {
    let left = with(|w| {
        w.comet_time.started = true;
        w.comet_time.left(crate::warp::frame())
    });
    let Some(left) = left else { return };
    let Some(executor) = executor(c) else { return };
    let mem = c.mem;
    let timer = mem.r32(executor + EXECUTOR_LAYOUT);
    mem.w32(executor + EXECUTOR_SECONDS, left.div_ceil(FRAMES_PER_SECOND));
    if mem.r32(timer) == TIMER_VTABLE {
        mem.w32(timer + TIMER_START, left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newcomer_starts_with_what_is_left_after_their_intro() {
        let time = CometTime { started: false, told: Some((1200, 500)) };
        assert_eq!(time.left(500), Some(1200));
        assert_eq!(time.left(900), Some(800));
    }

    #[test]
    fn time_that_ran_out_during_the_intro_gives_a_full_timer() {
        let time = CometTime { started: false, told: Some((300, 500)) };
        assert_eq!(time.left(800), None);
        assert_eq!(time.left(2000), None);
        assert_eq!(CometTime::default().left(500), None);
    }
}
