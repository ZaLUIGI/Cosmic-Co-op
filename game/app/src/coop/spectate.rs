//! Watching another player: the game's camera follows them instead of Mario, until the player asks to stop, the player list's key
//! is pressed, the other player leaves the stage, or the game takes the camera for a scene of its own.
//!
//! The camera director takes its target from a holder of four words (the target now, the actor target, the player target). While
//! watching, the director's own matrix target is put where the other player stands, facing as they face, and made the target.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use sb4_input::Remote;
use sb4_render::coop_panel;
use sb4_runtime::{Cpu, Mem};
use sb4_settings::Action;

use super::puppet::{call, is_ram};
use super::{COOP, party};

unsafe extern "Rust" {
    /// `CameraDirector::movement(this)`.
    safe fn orig_fn_80113880(c: &mut Cpu);
    /// `MR::startCameraInterpolation(frames)`.
    safe fn fn_8001d250(c: &mut Cpu);
}

/// `CameraDirector`: its holder of targets, its matrix target and the byte that has the camera reset onto its target next frame.
const DIRECTOR_HOLDER: u32 = 0x3C;
const DIRECTOR_TARGET: u32 = 0x184;
const DIRECTOR_RESET: u32 = 0x1B8;
/// In the holder: the target now and the player's own.
const HOLDER_NOW: u32 = 4;
const HOLDER_PLAYER: u32 = 12;
const HOLDER_SIZE: u32 = 16;
/// `CameraTargetMtx`: its matrix, and the byte that forgets the last move (else the follow camera would turn from Mario to them).
const TARGET_MATRIX: u32 = 0x14;
const TARGET_FORGET_MOVE: u32 = 0x8C;
const TARGET_SIZE: u32 = 0x94;

/// Frames the camera takes to ease over to the player watched.
const EASE_FRAMES: u32 = 60;

const NOBODY: i32 = -1;
/// The player asked for, and the player the camera follows now.
static WANTED: AtomicI32 = AtomicI32::new(NOBODY);
static WATCHING: AtomicI32 = AtomicI32::new(NOBODY);
/// Watching just began: the camera is to ease over.
static EASE: AtomicBool = AtomicBool::new(false);
/// The camera is to be put back behind Mario.
static RESET: AtomicBool = AtomicBool::new(false);
/// The player list's key was down at the last frame.
static LIST_KEY: AtomicBool = AtomicBool::new(false);
/// This player's own stage and scenario, which the player watched has to share.
static HERE: Mutex<(String, u8)> = Mutex::new((String::new(), 0));

/// The camera follows another player now: Mario stands still.
pub fn watching() -> bool {
    WATCHING.load(Ordering::Relaxed) != NOBODY
}

/// The camera follows another player, or is asked to.
pub(super) fn spectating() -> bool {
    watching() || WANTED.load(Ordering::Relaxed) != NOBODY
}

/// Watches `player`, or no one: a round's own say.
pub(super) fn follow(player: Option<u8>) {
    WANTED.store(player.map_or(NOBODY, i32::from), Ordering::Relaxed);
}

/// The camera goes back behind Mario at the next frame: he was put down somewhere else.
pub(super) fn reset_camera() {
    RESET.store(true, Ordering::Relaxed);
}

/// This player is watched, or asked to be.
pub(super) fn watched(player: u8) -> bool {
    let player = i32::from(player);
    WANTED.load(Ordering::Relaxed) == player || WATCHING.load(Ordering::Relaxed) == player
}

/// The player list's Spectate button for `player`: watch them, or stop watching them when they are the one watched.
pub(super) fn toggle(player: u8) {
    let wanted = if watched(player) { NOBODY } else { i32::from(player) };
    WANTED.store(wanted, Ordering::Relaxed);
}

/// Keeps Mario still while the camera is on someone else: it is not the camera his stick was read against.
pub fn hold_still(remote: &mut Remote) {
    if watching() {
        *remote = Remote { pointer: remote.pointer, ..Remote::default() };
    }
}

/// The game's frame, while Mario updates.
pub(super) fn frame(c: &mut Cpu, stage: &str, scenario: u8) {
    remember_place(stage, scenario);
    let key = sb4_input::action_held(Action::PlayerList);
    if key && !LIST_KEY.swap(true, Ordering::Relaxed) && watching() {
        WANTED.store(next_in_round().map_or(NOBODY, i32::from), Ordering::Relaxed);
    }
    if !key {
        LIST_KEY.store(false, Ordering::Relaxed);
    }
    if EASE.swap(false, Ordering::Relaxed) {
        call(c, fn_8001d250, &[EASE_FRAMES]);
    }
}

/// In a round the key goes on to the next player in it, and does not stop watching.
fn next_in_round() -> Option<u8> {
    if !party::in_round() {
        return None;
    }
    let (stage, scenario) = HERE.lock().unwrap().clone();
    party::next_to_watch(&stage, scenario, u8::try_from(WATCHING.load(Ordering::Relaxed)).ok())
}

fn remember_place(stage: &str, scenario: u8) {
    let mut here = HERE.lock().unwrap();
    if here.0 != stage {
        here.0 = stage.to_owned();
    }
    here.1 = scenario;
}

#[unsafe(no_mangle)]
pub fn hle_coop_camera_movement(c: &mut Cpu) {
    if WANTED.load(Ordering::Relaxed) != NOBODY || watching() {
        steer(c.mem, c.r[3]);
    }
    if RESET.swap(false, Ordering::Relaxed) && is_ram(c.r[3] + DIRECTOR_RESET, 1) {
        c.mem.w8(c.r[3] + DIRECTOR_RESET, 1);
    }
    orig_fn_80113880(c);
}

/// The model's matrix and the name of the player `wanted`, when they stand in this stage.
fn followed(wanted: i32) -> Option<(String, [f32; 12])> {
    let player = u8::try_from(wanted).ok()?;
    let (stage, scenario) = HERE.lock().unwrap().clone();
    let guard = COOP.lock().unwrap();
    let coop = guard.as_ref()?;
    let state = coop.players.get(&player).filter(|state| !stage.is_empty() && state.stage == stage && state.scenario == scenario)?;
    Some((coop.names.get(&player).cloned().unwrap_or_default(), state.base))
}

/// Moves the camera director's target to the player watched, or puts it back on Mario.
fn steer(mem: Mem, director: u32) {
    let (wanted, watching) = (WANTED.load(Ordering::Relaxed), WATCHING.load(Ordering::Relaxed));
    let holder = mem.r32(director + DIRECTOR_HOLDER);
    let target = mem.r32(director + DIRECTOR_TARGET);
    if !is_ram(holder, HOLDER_SIZE) {
        return;
    }
    let (now, player) = (mem.r32(holder + HOLDER_NOW), mem.r32(holder + HOLDER_PLAYER));
    let other = followed(wanted).filter(|_| is_ram(target, TARGET_SIZE) && (watching != NOBODY || now == player));
    match other {
        // The game took the camera for a scene of its own: watching ends.
        Some(_) if watching != NOBODY && now != target => WANTED.store(NOBODY, Ordering::Relaxed),
        Some((name, base)) => {
            for (i, v) in base.iter().enumerate() {
                mem.wf32(target + TARGET_MATRIX + 4 * i as u32, *v);
            }
            if watching != wanted {
                mem.w8(target + TARGET_FORGET_MOVE, 1);
                EASE.store(true, Ordering::Relaxed);
                let how = if party::in_round() { "Tab: the next player" } else { "press the Player List key to stop" };
                coop_panel::notice(&format!("watching {name} ({how})"));
            }
            mem.w32(holder + HOLDER_NOW, target);
            WATCHING.store(wanted, Ordering::Relaxed);
        }
        None if watching != NOBODY => {
            // Back to Mario at once, when the camera is still ours.
            if now == target {
                mem.w32(holder + HOLDER_NOW, player);
                mem.w8(target + TARGET_FORGET_MOVE, 1);
                mem.w8(director + DIRECTOR_RESET, 1);
            }
            WATCHING.store(NOBODY, Ordering::Relaxed);
            if wanted != NOBODY {
                WANTED.store(NOBODY, Ordering::Relaxed);
            }
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state is shared: one test at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn reset() {
        WANTED.store(NOBODY, Ordering::Relaxed);
        WATCHING.store(NOBODY, Ordering::Relaxed);
    }

    #[test]
    fn the_button_starts_watching_and_stops_it_for_the_one_watched() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        toggle(2);
        assert!(watched(2) && !watched(1));
        toggle(1);
        assert!(watched(1) && !watched(2), "another player's button changes who is watched");
        WATCHING.store(1, Ordering::Relaxed);
        toggle(1);
        assert_eq!(WANTED.load(Ordering::Relaxed), NOBODY, "pressed for the one the camera follows, the camera is to go back");
        reset();
    }

    #[test]
    fn mario_stands_still_only_while_the_camera_is_on_someone_else() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        let held = Remote { buttons: 0b1011, stick: [1.0, 0.5], shake: true, pointer: Some([0.1, 0.2]), lean: Some([0.0, 0.1]), ..Remote::default() };
        let mut remote = held;
        hold_still(&mut remote);
        assert_eq!(remote, held);
        WATCHING.store(3, Ordering::Relaxed);
        hold_still(&mut remote);
        assert_eq!(remote, Remote { pointer: Some([0.1, 0.2]), ..Remote::default() });
        reset();
    }
}
