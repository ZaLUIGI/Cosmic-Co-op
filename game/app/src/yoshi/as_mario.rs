//! Yoshi swims, hangs from Fluzzard's claws and carries the Spin Drill as Mario does. The game's own Yoshi does it with
//! Mario on his back, or not at all.

use std::sync::Mutex;

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::motions::{PLAYER, PLAYER_GROUP, group_of, load_file, set_up, starts_with};
use super::{is_ram, moves, ram_word, state};
use crate::coop::player_of;

unsafe extern "Rust" {
    /// `XanimePlayer::changeTrackWeight(this, track, weight)`.
    safe fn orig_fn_8006da80(c: &mut Cpu);
}

/// Lent to Fluzzard: what he would do as a bee, on ice and with a hammer.
const PERCHES: u32 = at(0x806E_0200);
const IS_READY: u32 = at(0x806E_1930);
const IS_ASKED: u32 = at(0x806E_1944);
const TAKES_OFF: u32 = at(0x806E_1964);
const GLIDES: u32 = at(0x806E_1984);
const GLIDES_DOWN: u32 = at(0x806E_19A8);
const GLIDES_FAST: u32 = at(0x806E_19F8);
const GLIDES_UP: u32 = at(0x806E_1A1C);
const HITS_SOMETHING: u32 = at(0x806E_1A40);
const DROPS_OFF: u32 = at(0x806E_0AE8);
/// Lent to the Spin Drill: pulling something out, and carrying it.
const TAKES_DRILL: u32 = at(0x806E_0AA8);
const JUMPS_WITH_DRILL: u32 = at(0x806E_0A88);
/// How he stands, walks and runs, which has the drill in it while he holds one.
const GAITS: u32 = at(0x806D_D5D4);

/// What he does on Fluzzard, by how the name of Mario's animation starts. The first that fits counts.
const ON_FLUZZARD: [(&[u8], u32); 10] = [
    (b"GliBirdStartWait", PERCHES),
    (b"GliBirdStartEnd", TAKES_OFF),
    (b"GliBirdStart", IS_ASKED),
    (b"GliBirdReadyWait", IS_READY),
    (b"GliBirdGlideDamage", HITS_SOMETHING),
    (b"GliBirdGlideDead", DROPS_OFF),
    // グライバード滑空
    (b"\x83\x4F\x83\x89\x83\x43\x83\x6F\x81\x5B\x83\x68\x8A\x8A\x8B\xF3Wait", GLIDES),
    (b"\x83\x4F\x83\x89\x83\x43\x83\x6F\x81\x5B\x83\x68\x8A\x8A\x8B\xF3Fast", GLIDES_FAST),
    (b"\x83\x4F\x83\x89\x83\x43\x83\x6F\x81\x5B\x83\x68\x8A\x8A\x8B\xF3Down", GLIDES_DOWN),
    (b"\x83\x4F\x83\x89\x83\x43\x83\x6F\x81\x5B\x83\x68\x8A\x8A\x8B\xF3Up", GLIDES_UP),
];
/// Those that lean to the left and the right as he steers.
const STEERED: [u32; 4] = [GLIDES, GLIDES_DOWN, GLIDES_FAST, GLIDES_UP];
/// ドリルひろい
const TAKING_DRILL: &[u8] = b"\x83\x68\x83\x8A\x83\x8B\x82\xD0\x82\xEB\x82\xA2";

/// `XanimePlayer`: how much of each animation of its group it plays.
const PLAYER_WEIGHTS: u32 = 0x10;

/// One of the game's names, the frames in which he goes over to it, and what it mixes, the first in full.
struct Move {
    name: u32,
    blends: u32,
    files: &'static [&'static [u8]],
}

macro_rules! moves {
    ($($name:expr, $blends:literal, $($file:literal)*;)*) => {
        &[$(Move { name: $name, blends: $blends, files: &[$(include_bytes!(concat!("motions/", $file, ".bck"))),*] }),*]
    };
}

static OURS: &[Move] = moves![
    at(0x806D_FA14), 30, "swim_wait" "swim_surface" "swim_flutter" "swim_drift";
    at(0x806E_0DE8), 6, "swim_wait";
    at(0x806E_0DF8), 6, "swim_stroke";
    at(0x806E_0E1C), 6, "swim_stroke_surface";
    at(0x806E_0E28), 6, "swim_dive";
    at(0x806E_0E44), 1, "swim_enter";
    at(0x806E_0E68), 1, "swim_enter_dive";
    at(0x806E_0E94), 16, "swim_rise";
    at(0x806E_0EB4), 6, "swim_start";
    at(0x806E_0EE0), 1, "swim_spin_surface";
    at(0x806E_0F04), 1, "swim_spin";
    at(0x806E_0F20), 1, "swim_dash";
    at(0x806E_0F44), 1, "swim_dash_surface";
    at(0x806E_0F70), 6, "swim_leap";
    at(0x806E_0F94), 6, "swim_hurt";
    at(0x806E_0FBC), 6, "shell_hurt";
    at(0x806E_0FF0), 6, "swim_hit";
    at(0x806E_1018), 6, "swim_hit_surface";
    at(0x806E_1048), 6, "swim_hit_land";
    at(0x806E_1080), 6, "shell_swim";
    at(0x806E_10A8), 6, "swim_hit";
    at(0x806E_10BC), 6, "shell_throw";
    at(0x806E_10E4), 6, "shell_start";
    at(0x806E_1114), 6, "shell_turn";
    at(0x806E_1154), 20, "swim_left";
    at(0x806E_1164), 20, "swim_right";
    at(0x806E_1174), 6, "swim_bump";
    at(0x806E_1198), 20, "swim_down";
    at(0x806E_1220), 6, "swim_ring";
    at(0x806E_1244), 6, "swim_ring_start";
    at(0x806E_1270), 6, "shell_ring_start";
    at(0x806E_12A8), 6, "shell_ring";
    PERCHES, 8, "bird_perch";
    IS_READY, 8, "bird_ready";
    IS_ASKED, 4, "bird_start";
    TAKES_OFF, 4, "bird_go";
    GLIDES, 20, "bird_glide" "bird_left" "bird_right";
    GLIDES_DOWN, 20, "bird_down" "bird_left" "bird_right";
    GLIDES_FAST, 20, "bird_fast" "bird_left" "bird_right";
    GLIDES_UP, 10, "bird_up" "bird_left" "bird_right";
    HITS_SOMETHING, 4, "bird_hurt";
    DROPS_OFF, 4, "bird_dead";
    TAKES_DRILL, 6, "drill_take";
    JUMPS_WITH_DRILL, 6, "drill_air";
];

/// Our animations as the game has loaded them for this scene, by file.
static LOADED: Mutex<Vec<(&'static [u8], u32)>> = Mutex::new(Vec::new());

/// Once in each scene, whose memory they are in.
pub fn load(c: &mut Cpu) {
    let mut loaded: Vec<(&'static [u8], u32)> = Vec::new();
    for &file in OURS.iter().flat_map(|one| one.files) {
        if !loaded.iter().any(|(known, _)| *known == file) {
            loaded.push((file, load_file(c, file)));
        }
    }
    *LOADED.lock().unwrap() = loaded;
}

/// Gives the names their animations.
pub fn fill_in(c: &mut Cpu, player: u32) {
    let loaded = LOADED.lock().unwrap().clone();
    let animation_of = |file: &[u8]| loaded.iter().find(|(known, _)| *known == file).map(|&(_, animation)| animation).filter(|&animation| is_ram(animation, 8));
    for one in OURS {
        let Some(animations) = one.files.iter().map(|file| animation_of(file)).collect::<Option<Vec<u32>>>() else { return };
        let Some(group) = group_of(c, player, one.name) else { continue };
        if !set_up(c.mem, group, one.blends, &animations, 0) {
            // They are filled in together.
            return;
        }
    }
}

/// What he does on Fluzzard for that animation of Mario's.
pub fn on_fluzzard(mem: Mem, name: u32) -> Option<u32> {
    ON_FLUZZARD.iter().find(|(start, _)| starts_with(mem, name, start)).map(|&(_, ours)| ours)
}

/// What he does instead of what the game has named, on Fluzzard or with a drill over his head.
pub fn instead_of(mem: Mem, name: u32) -> Option<u32> {
    if !super::holds_drill() {
        return on_fluzzard(mem, name);
    }
    Some(match () {
        _ if starts_with(mem, name, TAKING_DRILL) => TAKES_DRILL,
        _ if moves::is_in_the_air(mem, state().actor) => JUMPS_WITH_DRILL,
        _ => GAITS,
    })
}

/// Whether he is doing that already.
pub fn is_doing(c: &mut Cpu, yoshi: u32, name: u32) -> bool {
    let Some(player) = ram_word(c.mem, yoshi + PLAYER) else { return false };
    group_of(c, player, name).is_some_and(|group| c.mem.r32(player + PLAYER_GROUP) == group)
}

/// Fluzzard is steered by leaning, and the game leans Mario alone.
pub fn lean(c: &mut Cpu, actor: u32, yoshi: u32) {
    if !STEERED.iter().any(|&name| is_doing(c, yoshi, name)) {
        return;
    }
    let (Some(his), Some(marios)) = (ram_word(c.mem, yoshi + PLAYER), player_of(c.mem, actor)) else { return };
    for track in 0..3 {
        c.f[1].0 = c.mem.rf32(marios + PLAYER_WEIGHTS + 4 * track).into();
        super::call(c, orig_fn_8006da80, &[his, track]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_animations_are_for_yoshis_joints() {
        for file in OURS.iter().flat_map(|one| one.files) {
            let half = |at: usize| u16::from_be_bytes([file[at], file[at + 1]]);
            assert!(file.starts_with(b"J3D1bck1"));
            assert_eq!(half(0x2C), 29);
            assert!(half(0x2A) > 0);
        }
    }

    #[test]
    fn no_name_is_given_twice() {
        let mut names: Vec<u32> = OURS.iter().map(|one| one.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), OURS.len());
    }
}
