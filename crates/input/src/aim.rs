//! Pointer aim assist: the gamepad's pointer, left at rest, drifts to a target close by.

use sb4_settings::AimAssist;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// How long a list of targets, or the pointer being the gamepad's, is believed without a fresh word from the game.
const STALE_MS: u64 = 100;
/// The gyro moving the pointer keeps the pull away for this long.
const AFTER_TURN_MS: u64 = 1000;
/// How near a target must be, in pointer units (the screen is 2 across).
const REACH_LIGHT: f32 = 0.10;
const REACH_STRONG: f32 = 0.16;
/// Of the way to the target covered in a second.
const PULL_LIGHT: f32 = 4.0;
const PULL_STRONG: f32 = 8.0;

struct Assist {
    level: AtomicU8,
    /// Times are milliseconds since the first call, plus one; 0 is never.
    armed_at: AtomicU64,
    turned_at: AtomicU64,
    targets: Mutex<(u64, Vec<[f32; 2]>)>,
}

static ASSIST: Assist = Assist::new();

fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// What the player chose, from the game's side, once a frame.
pub fn level(level: AimAssist) {
    ASSIST.level.store(level as u8, Ordering::Relaxed);
}

/// Whether the gamepad's pointer is in use and may be pulled: the game widens what it can point at only then.
pub fn armed() -> bool {
    ASSIST.armed(now())
}

/// What the game drew this frame: where each target is, in pointer units (-1 to 1, y down).
pub fn targets(list: Vec<[f32; 2]>) {
    *ASSIST.targets.lock().unwrap() = (now(), list);
}

/// The pointer is not the gamepad's now.
pub(crate) fn rest() {
    ASSIST.armed_at.store(0, Ordering::Relaxed);
}

/// Where the gamepad's pointer at `at` goes in `dt` seconds. `still`: the stick is not pushed; `turned`: the gamepad's
/// turning moved the pointer.
pub(crate) fn draw(at: [f32; 2], still: bool, turned: bool, dt: f32) -> [f32; 2] {
    ASSIST.draw(now(), at, still, turned, dt)
}

fn level_of(raw: u8) -> AimAssist {
    match raw {
        x if x == AimAssist::Light as u8 => AimAssist::Light,
        x if x == AimAssist::Strong as u8 => AimAssist::Strong,
        _ => AimAssist::Off,
    }
}

impl Assist {
    const fn new() -> Self {
        Self {
            level: AtomicU8::new(AimAssist::Off as u8),
            armed_at: AtomicU64::new(0),
            turned_at: AtomicU64::new(0),
            targets: Mutex::new((0, Vec::new())),
        }
    }

    fn armed(&self, now: u64) -> bool {
        let at = self.armed_at.load(Ordering::Relaxed);
        at != 0 && now.saturating_sub(at) <= STALE_MS
    }

    fn draw(&self, now: u64, at: [f32; 2], still: bool, turned: bool, dt: f32) -> [f32; 2] {
        if turned {
            self.turned_at.store(now, Ordering::Relaxed);
        }
        let turned_at = self.turned_at.load(Ordering::Relaxed);
        let level = level_of(self.level.load(Ordering::Relaxed));
        if level == AimAssist::Off || (turned_at != 0 && now.saturating_sub(turned_at) <= AFTER_TURN_MS) {
            self.armed_at.store(0, Ordering::Relaxed);
            return at;
        }
        self.armed_at.store(now, Ordering::Relaxed);
        if !still {
            return at;
        }
        let (reach, pull) = if level == AimAssist::Light { (REACH_LIGHT, PULL_LIGHT) } else { (REACH_STRONG, PULL_STRONG) };
        match self.nearest(now, at, reach) {
            Some(target) => {
                let k = (pull * dt).min(1.0);
                [at[0] + (target[0] - at[0]) * k, at[1] + (target[1] - at[1]) * k]
            }
            None => at,
        }
    }

    /// The target on screen closest to `at`, if one is within `reach`.
    fn nearest(&self, now: u64, at: [f32; 2], reach: f32) -> Option<[f32; 2]> {
        let (stamp, list) = &*self.targets.lock().unwrap();
        if now.saturating_sub(*stamp) > STALE_MS {
            return None;
        }
        let mut best = reach * reach;
        let mut found = None;
        for &t in list.iter().filter(|t| t[0].abs() <= 1.0 && t[1].abs() <= 1.0) {
            let (dx, dy) = (t[0] - at[0], t[1] - at[1]);
            let d = dx * dx + dy * dy;
            if d < best {
                best = d;
                found = Some(t);
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assist(level: AimAssist, at: [f32; 2]) -> Assist {
        let a = Assist::new();
        a.level.store(level as u8, Ordering::Relaxed);
        *a.targets.lock().unwrap() = (10, vec![at]);
        a
    }

    #[test]
    fn pulls_a_near_target() {
        let a = assist(AimAssist::Light, [0.05, 0.0]);
        let to = a.draw(10, [0.0, 0.0], true, false, 0.1);
        assert!(to[0] > 0.0 && to[0] < 0.05);
        assert!(a.armed(10));
    }

    #[test]
    fn leaves_a_far_target() {
        let a = assist(AimAssist::Light, [0.5, 0.0]);
        assert_eq!(a.draw(10, [0.0, 0.0], true, false, 0.1), [0.0, 0.0]);
    }

    #[test]
    fn does_nothing_when_off() {
        let a = assist(AimAssist::Off, [0.05, 0.0]);
        assert_eq!(a.draw(10, [0.0, 0.0], true, false, 0.1), [0.0, 0.0]);
        assert!(!a.armed(10));
    }

    #[test]
    fn waits_after_a_turn() {
        let a = assist(AimAssist::Light, [0.05, 0.0]);
        assert_eq!(a.draw(10, [0.0, 0.0], true, true, 0.1), [0.0, 0.0]);
        assert_eq!(a.draw(500, [0.0, 0.0], true, false, 0.1), [0.0, 0.0]);
        a.targets.lock().unwrap().0 = 1100;
        assert!(a.draw(1100, [0.0, 0.0], true, false, 0.1)[0] > 0.0);
    }

    #[test]
    fn does_not_pull_while_the_stick_is_pushed() {
        let a = assist(AimAssist::Strong, [0.05, 0.0]);
        assert_eq!(a.draw(10, [0.0, 0.0], false, false, 0.1), [0.0, 0.0]);
        assert!(a.armed(10));
    }

    #[test]
    fn forgets_old_targets_and_arming() {
        let a = assist(AimAssist::Light, [0.05, 0.0]);
        assert_eq!(a.draw(10 + 3 * STALE_MS, [0.0, 0.0], true, false, 0.1), [0.0, 0.0]);
        assert!(!a.armed(10 + 5 * STALE_MS));
    }
}
