//! Shows another player smoothly when their states come seldom or unevenly: a little late, and between two of them.
//!
//! On an even line that is no later than the newest state, and on a good one a frame or two.

use crate::joint::matrix_between;
use crate::state::{Part, PlayerState};
use std::collections::VecDeque;

/// Frames looked back over for how unevenly the states come.
const LOOK_BACK: usize = 120;
/// The most frames a player is shown late.
const LATEST: f64 = 30.0;
/// Frames without a state that mean a pause of the player's, not a slow line.
const SILENT: u32 = 60;
/// A player this many frames from where the time shown should be is taken there at once.
const LOST: f64 = 45.0;
/// How fast the time shown goes back to where it should be: a share of the way each frame, and the most frames.
const EASE: f64 = 0.1;
const EASE_MOST: f64 = 0.25;
const MOST_KEPT: usize = 64;
/// Farther than this in a frame is a jump to elsewhere.
const JUMP: f32 = 300.0;

/// The states of one player, and which moment of theirs shows.
#[derive(Default)]
pub struct Glide {
    kept: VecDeque<PlayerState>,
    frame: u32,
    /// The frame the newest state arrived in.
    heard: u32,
    /// How old the newest state was in each of the last frames, against a clock of its own.
    ages: VecDeque<f64>,
    shown: Option<f64>,
}

impl Glide {
    /// Keeps a state that arrived.
    pub fn note(&mut self, state: &PlayerState) {
        let same_place = |last: &&PlayerState| last.stage == state.stage && last.scenario == state.scenario;
        let last = self.kept.back().filter(same_place).map(|last| last.tick);
        if last.is_some_and(|last| last >= state.tick) {
            return;
        }
        if last.is_none() {
            self.kept.clear();
            self.ages.clear();
            self.shown = None;
        }
        // Someone who loaded sent nothing for a while, which says nothing of the line.
        if self.frame - self.heard > SILENT {
            self.ages.clear();
        }
        self.heard = self.frame;
        self.kept.push_back(state.clone());
        if self.kept.len() > MOST_KEPT {
            self.kept.pop_front();
        }
    }

    /// What to show in the next frame.
    pub fn next(&mut self) -> Option<PlayerState> {
        self.frame += 1;
        let newest = f64::from(self.kept.back()?.tick);
        let shown = self.time_to_show(newest);
        self.shown = Some(shown);
        while self.kept.get(1).is_some_and(|next| f64::from(next.tick) <= shown) {
            self.kept.pop_front();
        }
        let from = self.kept.front()?;
        let Some(to) = self.kept.get(1) else { return Some(from.clone()) };
        let way = (shown - f64::from(from.tick)) / f64::from(to.tick - from.tick);
        Some(between(from, to, way.clamp(0.0, 1.0) as f32))
    }

    fn time_to_show(&mut self, newest: f64) -> f64 {
        let clock = f64::from(self.frame);
        let age = clock - newest;
        let least = self.ages.iter().copied().fold(age, f64::min);
        if self.frame - self.heard <= SILENT {
            self.ages.push_back(age);
        }
        if self.ages.len() > LOOK_BACK {
            self.ages.pop_front();
        }
        let uneven = self.ages.iter().copied().fold(least, f64::max) - least;
        let target = (clock - least - uneven.min(LATEST)).min(newest);
        let Some(before) = self.shown.filter(|shown| (target - shown).abs() <= LOST) else { return target };
        let next = before + 1.0;
        (next + ((target - next) * EASE).clamp(-EASE_MOST, EASE_MOST)).min(newest).max(before)
    }
}

/// The state `f` of the way from `a` to `b`: their models and place between the two, the rest as in `a`.
fn between(a: &PlayerState, b: &PlayerState, f: f32) -> PlayerState {
    let far = JUMP * (b.tick - a.tick) as f32;
    let moved = [3, 7, 11].map(|i| b.base[i] - a.base[i]);
    let jumps = moved.iter().map(|d| d * d).sum::<f32>() > far * far;
    let Some(base) = matrix_between(&a.base, &b.base, f).filter(|_| !jumps) else {
        // The sounds stay with their moment.
        let (base, parts) = if f < 0.5 { (a.base, a.parts.clone()) } else { (b.base, b.parts.clone()) };
        return PlayerState { base, parts, ..a.clone() };
    };
    PlayerState { base, parts: a.parts.iter().map(|part| part_between(part, &b.parts, f)).collect(), ..a.clone() }
}

fn part_between(a: &Part, others: &[Part], f: f32) -> Part {
    let same = |b: &&Part| b.archive == a.archive && b.joints.len() == a.joints.len();
    let Some(b) = others.iter().find(same) else { return a.clone() };
    Part { joints: a.joints.iter().zip(&b.joints).map(|(a, b)| a.towards(b, f)).collect(), ..a.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(tick: u32, x: f32) -> PlayerState {
        PlayerState { tick, stage: "A".into(), base: [1.0, 0.0, 0.0, x, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0], ..Default::default() }
    }

    /// Someone who runs ten units a frame, each state of theirs arriving `wait(tick)` frames after it was made, if at all:
    /// how far they are seen to move in each frame of the last five seconds, and how late they are then.
    fn seen(wait: impl Fn(u32) -> Option<u32>) -> (Vec<f32>, f32) {
        let mut glide = Glide::default();
        let (mut last, mut steps, mut late) = (0.0, Vec::new(), 0.0);
        for frame in 1..=900_u32 {
            for tick in frame.saturating_sub(60)..=frame {
                if wait(tick).is_some_and(|wait| tick + wait == frame) {
                    glide.note(&at(tick, tick as f32 * 10.0));
                }
            }
            let x = glide.next().map_or(0.0, |state| state.base[3]);
            if frame > 600 {
                steps.push(x - last);
                late = frame as f32 - x / 10.0;
            }
            last = x;
        }
        (steps, late)
    }

    #[test]
    fn an_even_line_shows_the_newest() {
        let (steps, late) = seen(|_| Some(3));
        assert!(steps.iter().all(|step| (step - 10.0).abs() < 0.01) && late == 3.0, "{late}");
    }

    #[test]
    fn a_few_states_a_second_still_make_an_even_run() {
        for every in [4, 8, 15] {
            let (steps, late) = seen(|tick| (tick % every == 0).then_some(5));
            assert!(steps.iter().all(|step| (5.0..15.0).contains(step)), "every {every}: {steps:?}");
            assert!(late <= 5.0 + every as f32 + 1.0, "every {every}: {late} late");
        }
    }

    #[test]
    fn uneven_states_make_an_even_run() {
        let (steps, late) = seen(|tick| (tick % 2 == 0).then_some(4 + tick * 7 % 9));
        assert!(steps.iter().all(|step| (5.0..15.0).contains(step)), "{steps:?}");
        assert!(late < 20.0, "{late} late");
    }

    #[test]
    fn a_pause_does_not_make_a_player_late() {
        let (steps, late) = seen(|tick| (!(300..590).contains(&tick)).then_some(3));
        assert!(steps[20..].iter().all(|step| (step - 10.0).abs() < 0.01) && late == 3.0, "{late}");
    }

    #[test]
    fn a_warp_is_not_a_glide() {
        let (a, b) = (at(10, 0.0), at(12, 5000.0));
        assert_eq!((between(&a, &b, 0.4).base[3], between(&a, &b, 0.6).base[3]), (0.0, 5000.0));
    }

    #[test]
    fn another_stage_shows_at_once() {
        let mut glide = Glide::default();
        glide.note(&at(10, 0.0));
        glide.next();
        glide.note(&PlayerState { stage: "B".into(), ..at(40, 70.0) });
        assert_eq!(glide.next().unwrap().base[3], 70.0);
    }
}
