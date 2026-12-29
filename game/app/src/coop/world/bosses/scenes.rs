//! What a boss's scenes take from the player here. Its entrance and its reactions to hits play as plain animations: no camera, nothing
//! stands still, Mario stays where he is. Its power-ups and its defeat are whole scenes, for the players in its arena only.

use sb4_runtime::{Cpu, Mem};

use super::super::{actor, with};
use super::table::Config;
use super::{aim, present, state};
use crate::character;
use crate::coop::puppet::{call, is_ram};
use crate::talk;

unsafe extern "Rust" {
    /// `MR::tryStartDemo(actor, name)`, and the one in which Mario is moved.
    safe fn orig_fn_8001f790(c: &mut Cpu);
    safe fn orig_fn_8001f950(c: &mut Cpu);
    /// `DemoStartRequestUtil::requestStartDemo(actor, name, nerve, ...)`, and `(executor, actor, name, nerve, ...)`.
    safe fn orig_fn_8013ab90(c: &mut Cpu);
    safe fn orig_fn_8013af10(c: &mut Cpu);
    /// `DemoDirector::endDemo(this, actor, name, wait)`, and whether A skips the scene now.
    safe fn orig_fn_80136250(c: &mut Cpu);
    safe fn orig_fn_80020690(c: &mut Cpu);
    /// `MR::startEventCameraAnim`, `startMultiActorCameraTargetOther`, `startActorCameraProgrammable`, `endActorCameraProgrammable`
    /// and `isAnimCameraEnd(actor, ...)`.
    safe fn orig_fn_8001eb90(c: &mut Cpu);
    safe fn orig_fn_8000b5d0(c: &mut Cpu);
    safe fn orig_fn_8000b840(c: &mut Cpu);
    safe fn orig_fn_8000b9b0(c: &mut Cpu);
    safe fn orig_fn_8000bc70(c: &mut Cpu);
    /// `MR::hidePlayer`, `setPlayerPos(name)`, `setPlayerPosAndWait`, `setPlayerLinkPosAndWait`, `setPlayerBaseMtx`,
    /// `setPlayerStateWait`, `startBckPlayer` and `offPlayerControl`.
    safe fn orig_fn_80050fd0(c: &mut Cpu);
    safe fn orig_fn_8004fb90(c: &mut Cpu);
    safe fn orig_fn_8004fc50(c: &mut Cpu);
    safe fn orig_fn_8004fcb0(c: &mut Cpu);
    safe fn orig_fn_800513b0(c: &mut Cpu);
    safe fn orig_fn_8004f590(c: &mut Cpu);
    safe fn orig_fn_8004f5a0(c: &mut Cpu);
    safe fn orig_fn_800512b0(c: &mut Cpu);
    /// `MR::overlayWithPreviousScreen`, `forceToFrameCinemaFrame` and `startCenterScreenBlur`.
    safe fn orig_fn_8001e8c0(c: &mut Cpu);
    safe fn orig_fn_80059ca0(c: &mut Cpu);
    safe fn orig_fn_800598a0(c: &mut Cpu);
    /// `LiveActor::setNerve`, `NerveExecutor::setNerve` and `MR::isActionLoopedOrStopped(actor)`.
    safe fn fn_80237980(c: &mut Cpu);
    safe fn fn_804c4cc0(c: &mut Cpu);
    safe fn fn_80049270(c: &mut Cpu);
}

/// A player farther than this from a boss is not in its arena.
pub(super) const ARENA: f32 = 6000.0;
/// How many calls up the stack the boss's code is looked for.
const MOST_DEPTH: usize = 6;

/// What the boss's code that runs now is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doing {
    /// The fight, or a whole scene.
    Usual,
    /// A scene that takes nothing from the player. The last nerve of its scene, or not.
    Quiet { last: bool },
    /// A reaction to a hit outside any scene.
    Hit,
}

/// Whether a scene with this nerve stays an animation for a player this near.
pub(super) fn is_quiet(config: &Config, nerve: u32, near: bool) -> bool {
    !config.whole && (!config.follow.contains(&nerve) || config.hit_scenes.contains(&nerve) || !near)
}

/// Whether this nerve plays the boss's entrance, as an animation.
pub(super) fn is_entrance(config: &Config, nerve: u32) -> bool {
    !config.whole && config.demos.contains(&nerve) && !config.follow.contains(&nerve)
}

fn is_last(config: &Config, nerve: u32) -> bool {
    let before_follow = config.demos.iter().rev().find(|nerve| !config.follow.contains(nerve));
    config.demos.last() == Some(&nerve) || before_follow == Some(&nerve)
}

/// What the code that called is doing, when it is a boss's. `next` is the nerve of the scene it asks for, if it does.
fn doing(c: &Cpu, next: u32) -> Doing {
    // In a scene the game runs, the boss's own code is what drives it. The fight goes on while Mario changes his form in a scene of his own.
    if !present() || (talk::in_scene(c.mem) && !is_marios_scene(c.mem)) {
        return Doing::Usual;
    }
    let mem = c.mem;
    let Some(code) = aim::callers(c).take(MOST_DEPTH).find(|address| super::table::all().iter().any(|config| config.code.contains(address)))
    else {
        return Doing::Usual;
    };
    with(|w| {
        let mario = w.bosses.mario;
        let Some((obj, boss)) = running(mem, &w.bosses, code, mario) else { return Doing::Usual };
        let config = boss.config;
        if config.hit_code.iter().any(|range| range.contains(&code)) {
            return Doing::Hit;
        }
        let nerve = state::scene_nerve(mem, obj, config).or_else(|| config.demos.contains(&next).then_some(next));
        match nerve {
            Some(nerve) if is_quiet(config, nerve, boss.near) => Doing::Quiet { last: is_last(config, nerve) },
            _ => Doing::Usual,
        }
    })
}

/// The boss whose code this is. Two of a kind share their code: the nearest living one.
fn running(mem: Mem, bosses: &super::Bosses, code: u32, mario: Option<[f32; 3]>) -> Option<(u32, &super::Boss)> {
    let mario = mario?;
    let distance = |obj: u32| actor::distance(actor::position(mem, obj), mario);
    bosses
        .list
        .iter()
        .filter(|&(&obj, boss)| boss.config.code.contains(&code) && !actor::is_dead(mem, obj))
        .map(|(&obj, boss)| (obj, boss))
        .min_by(|a, b| distance(a.0).total_cmp(&distance(b.0)))
}

fn takes_nothing(c: &Cpu) -> bool {
    doing(c, 0) != Doing::Usual
}

fn is_marios_scene(mem: Mem) -> bool {
    talk::scene_starter(mem).is_some_and(character::is_player)
}

/// A scene that would stop the game counts as started, and the boss goes on in it.
fn try_start(c: &mut Cpu, original: fn(&mut Cpu)) {
    if takes_nothing(c) {
        c.r[3] = 1;
    } else {
        original(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_boss_scene_try(c: &mut Cpu) {
    try_start(c, orig_fn_8001f790);
}

#[unsafe(no_mangle)]
pub fn hle_boss_scene_try_moving(c: &mut Cpu) {
    try_start(c, orig_fn_8001f950);
}

fn request(c: &mut Cpu, holder: u32, nerve: u32, set_nerve: fn(&mut Cpu), original: fn(&mut Cpu)) {
    if doing(c, nerve) == Doing::Usual {
        original(c);
        return;
    }
    if is_ram(nerve, 4) {
        call(c, set_nerve, &[holder, nerve]);
    }
    c.r[3] = 1;
}

#[unsafe(no_mangle)]
pub fn hle_boss_scene_request(c: &mut Cpu) {
    request(c, c.r[3], c.r[5], fn_80237980, orig_fn_8013ab90);
}

#[unsafe(no_mangle)]
pub fn hle_boss_scene_request_state(c: &mut Cpu) {
    request(c, c.r[3], c.r[6], fn_804c4cc0, orig_fn_8013af10);
}

#[unsafe(no_mangle)]
pub fn hle_boss_scene_end(c: &mut Cpu) {
    let others = is_marios_scene(c.mem) && !character::is_player(c.r[4]);
    if !others && !takes_nothing(c) {
        orig_fn_80136250(c);
    }
}

/// A is a jump while the boss's scene is only an animation, or when it could not begin because Mario changes his form. Skipping shuts
/// the bars of the screen, and only the end of a scene that began with them opens them again.
#[unsafe(no_mangle)]
pub fn hle_boss_scene_skip(c: &mut Cpu) {
    let runs = talk::scene_starter(c.mem).is_some_and(|starter| !character::is_player(starter));
    if !runs || takes_nothing(c) {
        c.r[3] = 0;
    } else {
        orig_fn_80020690(c);
    }
}

/// With no camera to wait for, the scene is over with its last animation, or once that has begun again: one that repeats never ends.
#[unsafe(no_mangle)]
pub fn hle_boss_camera_end(c: &mut Cpu) {
    match doing(c, 0) {
        Doing::Quiet { last } => c.r[3] = u32::from(last && call(c, fn_80049270, &[c.r[3]]) & 0xFF != 0),
        _ => orig_fn_8000bc70(c),
    }
}

/// The camera of the fight goes on through a hit. A scene ends and starts it as always.
#[unsafe(no_mangle)]
pub fn hle_boss_fight_camera(c: &mut Cpu) {
    if doing(c, 0) != Doing::Hit {
        orig_fn_8000b840(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_boss_fight_camera_end(c: &mut Cpu) {
    if doing(c, 0) != Doing::Hit {
        orig_fn_8000b9b0(c);
    }
}

/// What a scene does to the camera, the screen or Mario, left out of one that takes nothing.
macro_rules! only_in_whole_scenes {
    ($($hook:ident => $original:ident;)*) => {$(
        #[unsafe(no_mangle)]
        pub fn $hook(c: &mut Cpu) {
            if !takes_nothing(c) {
                $original(c);
            }
        }
    )*};
}

only_in_whole_scenes! {
    hle_boss_scene_camera => orig_fn_8001eb90;
    hle_boss_target_camera => orig_fn_8000b5d0;
    hle_boss_hides_player => orig_fn_80050fd0;
    hle_boss_places_player => orig_fn_8004fb90;
    hle_boss_places_player_waiting => orig_fn_8004fc50;
    hle_boss_places_player_linked => orig_fn_8004fcb0;
    hle_boss_turns_player => orig_fn_800513b0;
    hle_boss_player_waits => orig_fn_8004f590;
    hle_boss_player_animation => orig_fn_8004f5a0;
    hle_boss_holds_player => orig_fn_800512b0;
    hle_boss_screen_overlay => orig_fn_8001e8c0;
    hle_boss_screen_frame => orig_fn_80059ca0;
    hle_boss_screen_blur => orig_fn_800598a0;
}

#[cfg(test)]
mod tests {
    use super::super::table::named;
    use super::*;
    use sb4_code::at;

    const KALIENTE_ENTRANCE: u32 = at(0x807D_19AC);
    const KALIENTE_DEFEAT: u32 = at(0x807D_19D0);

    #[test]
    fn an_entrance_is_only_an_animation() {
        assert!(is_quiet(named("OtaKing").unwrap(), KALIENTE_ENTRANCE, true));
    }

    #[test]
    fn a_defeat_is_a_scene_in_the_arena_only() {
        let kaliente = named("OtaKing").unwrap();
        assert!(!is_quiet(kaliente, KALIENTE_DEFEAT, true));
        assert!(is_quiet(kaliente, KALIENTE_DEFEAT, false));
    }

    #[test]
    fn a_hit_that_plays_a_scene_is_only_an_animation() {
        let piranha = named("DinoPackunVs1").unwrap();
        assert!(is_quiet(piranha, at(0x807D_12D0), true), "a hit");
        assert!(!is_quiet(piranha, at(0x807D_130C), true), "a new phase");
    }

    #[test]
    fn a_boss_with_a_directed_cutscene_keeps_it() {
        let bowser = named("Koopa").unwrap();
        assert!(bowser.demos.iter().all(|&nerve| !is_quiet(bowser, nerve, true) && !is_quiet(bowser, nerve, false)));
    }

    #[test]
    fn a_scene_ends_on_the_last_nerve_before_the_fight_or_the_end() {
        let burrows = named("Dodoryu").unwrap();
        assert!(is_last(burrows, at(0x807D_1400)) && is_last(burrows, at(0x807D_1418)));
        assert!(!is_last(burrows, at(0x807D_13EC)));
    }
}
