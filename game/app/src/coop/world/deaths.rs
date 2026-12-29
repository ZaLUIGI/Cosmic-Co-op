//! Placed actors defeated or taken: when the dead flag of one goes up in a player's game it is killed for everyone in the stage, and
//! an enemy that comes back (respawns) comes back for everyone. What other players tell is done here the way the game does it: the
//! actor's own kill, a chip's own getting, a medal's own collecting.

use std::collections::BTreeSet;

use sb4_runtime::{Cpu, Mem};

use super::actor::{self, VT_APPEAR, VT_KILL};
use super::events::WorldEvent;
use super::placed::{Kind, Tracked};
use super::{World, bosses, call_at, send, while_applying, with};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// `ChipBase::requestGet(chip, sensor, sensor)`: the chip is got and its group counts it.
    safe fn fn_80282e40(c: &mut Cpu);
    /// `GameSequenceFunction::collectTicoCoinInStage()`: a Comet Medal collected.
    safe fn fn_804d8150(c: &mut Cpu);
    /// `TimeAttackClock::addTimer()`: the clock is taken, and the comet's timer gets its time.
    safe fn fn_80323450(c: &mut Cpu);
    /// A Whomp's own: kills the parts of it that are solid.
    safe fn fn_8015a6f0(c: &mut Cpu);
}

/// Frames in which an actor's dead flag is not looked at after one was applied to it: a Goomba killed flickers back for a frame.
const QUIET_FRAMES: u8 = 90;
/// The same for what a boss throws, which can be hit right after it came.
const QUIET_MINION: u8 = 10;
/// `ChipBase`: the actor holding it, 0 for a placed chip.
const CHIP_HOST: u32 = 0xA0;
const COMET_MEDAL: &str = "TicoCoin";
const CLOCK: &str = "TimeAttackClock";
const WHOMP: &str = "Battan";
/// What an enemy drops: it can appear after the one who took it told so.
const KEY: &str = "KeySwitch";

/// What looking at one actor's dead flag comes to.
#[derive(Debug, PartialEq)]
enum Verdict {
    Nothing,
    Tell(WorldEvent),
    /// A key that appears after its taking was told: gone again.
    KillAgain,
}

/// Whether an actor of this kind is told by its dead flag. A panel is told by its side, a Silver Star by its rescue, a launcher by its
/// shots, a Luma by what it is fed, a marker by what it sets.
fn goes_by_dead_flag(kind: Kind) -> bool {
    matches!(kind, Kind::Enemy | Kind::Item | Kind::Chip | Kind::Shot | Kind::Thrown | Kind::Minion)
}

fn judge(t: &mut Tracked, dead: u8, dead_ids: &mut BTreeSet<u32>) -> Verdict {
    if t.quiet > 0 {
        t.quiet -= 1;
        t.dead = dead;
        return Verdict::Nothing;
    }
    if dead == t.dead {
        return Verdict::Nothing;
    }
    // The first look at an actor is no change: one dead when it was made is not defeated.
    let died = t.dead == 0 && dead == 1;
    let back = t.dead == 1 && dead == 0;
    t.dead = dead;
    if back && t.name == KEY && dead_ids.contains(&t.id) {
        (t.dead, t.quiet) = (1, QUIET_FRAMES);
        return Verdict::KillAgain;
    }
    let comes_back = match t.kind {
        Kind::Enemy => dead_ids.remove(&t.id),
        Kind::Shot | Kind::Thrown | Kind::Minion => {
            dead_ids.remove(&t.id);
            true
        }
        _ => false,
    };
    if back && comes_back {
        return Verdict::Tell(WorldEvent::ActorAppears { id: t.id });
    }
    if !died || !dead_ids.insert(t.id) {
        return Verdict::Nothing;
    }
    Verdict::Tell(WorldEvent::ActorDead { id: t.id })
}

fn look(mem: Mem, w: &mut World) -> (Vec<WorldEvent>, Vec<u32>) {
    let (mut told, mut kill_again) = (Vec::new(), Vec::new());
    let World { placed, dead_ids, .. } = w;
    for (&actor, t) in placed.actors.iter_mut().filter(|(_, t)| goes_by_dead_flag(t.kind)) {
        if t.kind == Kind::Shot && !actor::has_nerve(mem, actor) {
            continue;
        }
        match judge(t, u8::from(actor::is_dead(mem, actor)), dead_ids) {
            Verdict::Nothing => {}
            Verdict::Tell(event) => told.push(event),
            Verdict::KillAgain => kill_again.push(actor),
        }
    }
    (told, kill_again)
}

/// Once a frame: tells the others of the placed actors that were defeated, taken or came back here since the last.
pub(super) fn watch(c: &mut Cpu) {
    let mem = c.mem;
    let (told, kill_again) = with(|w| if w.stage == 0 { Default::default() } else { look(mem, w) });
    told.into_iter().for_each(send);
    if !kill_again.is_empty() {
        while_applying(|| kill_again.into_iter().for_each(|actor| kill(c, actor)));
    }
}

/// The actor's own `kill`, as the game would call it.
pub(super) fn kill(c: &mut Cpu, actor: u32) {
    let table = if is_ram(actor, 4) { c.mem.r32(actor) } else { 0 };
    if is_ram(table + VT_KILL, 4) {
        call_at(c, c.mem.r32(table + VT_KILL), &[actor]);
    }
}

/// Kills the actor another player defeated or took, the way the game does it for that kind: the actor's own kill, but a chip is got.
pub(super) fn apply_dead(c: &mut Cpu, id: u32) {
    let Some((actor, kind, is_medal, is_whomp, is_clock)) = with(|w| {
        w.dead_ids.insert(id);
        let actor = w.placed.actor(id)?;
        let t = w.placed.actors.get(&actor)?;
        Some((actor, t.kind, t.name == COMET_MEDAL, t.name == WHOMP, t.name == CLOCK))
    }) else {
        return;
    };
    // A medal is collected here too, whether or not its coin is still standing: what it was set off by is saved by the stage's end.
    if is_medal {
        call(c, fn_804d8150, &[]);
    }
    let mem = c.mem;
    let table = mem.r32(actor);
    let cannot_kill = actor::is_dead(mem, actor) || !is_ram(table + VT_KILL, 4);
    let kill_it = with(|w| {
        let t = w.placed.actors.get_mut(&actor)?;
        let was_dead = std::mem::replace(&mut t.dead, 1) == 1;
        (!was_dead && !cannot_kill).then(|| t.quiet = QUIET_FRAMES)
    });
    // It loses them as it breaks, which one asleep out of view never does.
    if is_whomp && kill_it.is_some() {
        call(c, fn_8015a6f0, &[actor]);
    }
    match kill_it {
        None => {}
        Some(()) if kind == Kind::Chip && mem.r32(actor + CHIP_HOST) == 0 => {
            call(c, fn_80282e40, &[actor, 0, 0]);
        }
        // It would go by itself, but not while it is asleep out of view.
        Some(()) if is_clock => {
            call(c, fn_80323450, &[actor]);
            kill(c, actor);
        }
        Some(()) => {
            call_at(c, mem.r32(table + VT_KILL), &[actor]);
        }
    }
}

/// An enemy that came back for another player comes back here too, if it is gone here.
pub(super) fn apply_appears(c: &mut Cpu, id: u32) {
    let Some(actor) = with(|w| {
        w.dead_ids.remove(&id);
        w.placed.actor(id)
    }) else {
        return;
    };
    let mem = c.mem;
    let table = mem.r32(actor);
    if !actor::is_dead(mem, actor) || !is_ram(table + VT_APPEAR, 4) {
        return;
    }
    with(|w| {
        if let Some(t) = w.placed.actors.get_mut(&actor) {
            (t.dead, t.quiet) = (0, if t.kind == Kind::Minion { QUIET_MINION } else { QUIET_FRAMES });
        }
    });
    if bosses::has_minions() {
        bosses::give_owner(mem, actor);
    }
    call_at(c, mem.r32(table + VT_APPEAR), &[actor]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::placed::DEAD_UNSEEN;

    fn tracked(kind: Kind, name: &str) -> Tracked {
        Tracked::new(7, name, kind)
    }

    fn looks(t: &mut Tracked, dead: &mut BTreeSet<u32>, flags: &[u8]) -> Vec<Verdict> {
        flags.iter().map(|&flag| judge(t, flag, dead)).collect()
    }

    #[test]
    fn a_defeat_is_told_once() {
        let (mut t, mut dead) = (tracked(Kind::Enemy, "Kuribo"), BTreeSet::new());
        let seen = looks(&mut t, &mut dead, &[0, 0, 1, 1]);
        assert_eq!(seen, [Verdict::Nothing, Verdict::Nothing, Verdict::Tell(WorldEvent::ActorDead { id: 7 }), Verdict::Nothing]);
        assert!(dead.contains(&7));
    }

    #[test]
    fn what_was_dead_when_first_seen_is_not_a_defeat() {
        let (mut t, mut dead) = (tracked(Kind::Enemy, "Kuribo"), BTreeSet::new());
        assert_eq!(looks(&mut t, &mut dead, &[1, 1]), [Verdict::Nothing, Verdict::Nothing]);
        assert!(dead.is_empty());
    }

    #[test]
    fn a_defeat_another_told_is_not_told_back() {
        let (mut t, mut dead) = (tracked(Kind::Item, "Coin"), BTreeSet::from([7]));
        assert_eq!(looks(&mut t, &mut dead, &[0, 1]), [Verdict::Nothing, Verdict::Nothing]);
    }

    #[test]
    fn what_an_applied_kill_does_settles_unheard() {
        let (mut t, mut dead) = (tracked(Kind::Enemy, "Kuribo"), BTreeSet::from([7]));
        (t.dead, t.quiet) = (1, 2);
        assert_eq!(looks(&mut t, &mut dead, &[0, 1, 1]), [Verdict::Nothing, Verdict::Nothing, Verdict::Nothing], "a flicker back in the quiet frames is not a respawn");
        assert_eq!((t.dead, t.quiet), (1, 0));
    }

    #[test]
    fn an_enemy_that_comes_back_is_told_only_when_it_was_told_defeated() {
        let (mut t, mut dead) = (tracked(Kind::Enemy, "Kuribo"), BTreeSet::new());
        assert_eq!(looks(&mut t, &mut dead, &[1, 0]), [Verdict::Nothing, Verdict::Nothing], "first seen dead, then appearing");
        let again = looks(&mut t, &mut dead, &[1, 0]);
        assert_eq!(again, [Verdict::Tell(WorldEvent::ActorDead { id: 7 }), Verdict::Tell(WorldEvent::ActorAppears { id: 7 })]);
        assert!(dead.is_empty());
    }

    #[test]
    fn a_shot_that_comes_back_is_always_told() {
        let (mut t, mut dead) = (tracked(Kind::Shot, "HomingKiller shot 0"), BTreeSet::new());
        assert_eq!(looks(&mut t, &mut dead, &[1, 0]), [Verdict::Nothing, Verdict::Tell(WorldEvent::ActorAppears { id: 7 })]);
    }

    #[test]
    fn a_taken_item_does_not_come_back() {
        let (mut t, mut dead) = (tracked(Kind::Item, "Coin"), BTreeSet::new());
        let seen = looks(&mut t, &mut dead, &[0, 1, 0]);
        assert_eq!(seen, [Verdict::Nothing, Verdict::Tell(WorldEvent::ActorDead { id: 7 }), Verdict::Nothing]);
    }

    #[test]
    fn a_key_that_appears_after_its_taking_was_told_is_killed_again() {
        let (mut t, mut dead) = (tracked(Kind::Item, "KeySwitch"), BTreeSet::from([7]));
        assert_eq!(looks(&mut t, &mut dead, &[1, 0]), [Verdict::Nothing, Verdict::KillAgain]);
        assert_eq!((t.dead, t.quiet), (1, QUIET_FRAMES));
    }

    #[test]
    fn only_what_goes_by_its_dead_flag_is_looked_at() {
        let by_flag = [Kind::Enemy, Kind::Item, Kind::Chip, Kind::Shot, Kind::Thrown, Kind::Minion];
        let others = [Kind::Stray, Kind::Launcher, Kind::Fed, Kind::Panel, Kind::Breakable, Kind::CoinMaker, Kind::Coin, Kind::Luma, Kind::Marker];
        assert!(by_flag.into_iter().all(goes_by_dead_flag));
        assert!(!others.into_iter().any(goes_by_dead_flag));
        assert_eq!(DEAD_UNSEEN, 0xFF);
    }
}
