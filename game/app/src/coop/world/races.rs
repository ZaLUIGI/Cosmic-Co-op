//! Races (a Fluzzard's, against the Jibberjays): each player races in their own game, and who reaches the goal and in what time is
//! told to everyone in the stage, so they race each other too.

use sb4_runtime::Cpu;

use super::events::WorldEvent;
use super::{my_name, notice, send, who, with};

unsafe extern "Rust" {
    /// `PlayerRacer::startRacer(this)` and `goalRacer(this)`.
    safe fn orig_fn_80265b30(c: &mut Cpu);
    safe fn orig_fn_80265cf0(c: &mut Cpu);
}

#[unsafe(no_mangle)]
pub fn hle_world_race_start(c: &mut Cpu) {
    if crate::coop::active() {
        with(|w| {
            w.race_start = Some(crate::warp::frame());
            w.race_finished.clear();
        });
    }
    orig_fn_80265b30(c);
}

#[unsafe(no_mangle)]
pub fn hle_world_race_goal(c: &mut Cpu) {
    if crate::coop::active() {
        reached();
    }
    orig_fn_80265cf0(c);
}

/// This player reached the goal.
fn reached() {
    let me = my_name();
    let finished = with(|w| {
        let frames = crate::warp::frame().saturating_sub(w.race_start.take()?) as u32;
        w.race_finished.push(me);
        Some((frames, w.race_finished.len()))
    });
    if let Some((frames, place)) = finished {
        send(WorldEvent::RaceGoal { frames });
        notice(&format!("You finished the race in {} ({} of the players)", race_time(frames), ordinal(place)));
    }
}

/// Another player reached the goal.
pub(super) fn apply(from: u8, frames: u32) {
    let name = who(from);
    let place = with(|w| {
        if w.race_finished.contains(&name) {
            return None;
        }
        w.race_finished.push(name.clone());
        Some(w.race_finished.len())
    });
    if let Some(place) = place {
        notice(&format!("{name} finished the race in {} ({} of the players)", race_time(frames), ordinal(place)));
    }
}

/// Frames at 60 a second as minutes, seconds and hundredths.
fn race_time(frames: u32) -> String {
    format!("{}:{:02}.{:02}", frames / 3600, frames / 60 % 60, frames % 60 * 100 / 60)
}

fn ordinal(n: usize) -> String {
    let ending = match n {
        1 => "st",
        2 => "nd",
        3 => "rd",
        _ => "th",
    };
    format!("{n}{ending}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_minutes_seconds_and_hundredths() {
        assert_eq!(race_time(0), "0:00.00");
        assert_eq!(race_time(90), "0:01.50");
        assert_eq!(race_time(3600 + 61), "1:01.01");
    }

    #[test]
    fn places_have_their_endings() {
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(3), "3rd");
        assert_eq!(ordinal(4), "4th");
    }
}
