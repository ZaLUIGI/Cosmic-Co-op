//! How a character moves: a few values of the tables Mario moves by, and the float of the ones in dresses.

use std::sync::atomic::{AtomicU32, Ordering};

use sb4_input::button;
use sb4_runtime::Mem;
use sb4_settings::Character;

/// The movement table of `MarioConst.arc`: the speeds of nine kinds of jump, and of others.
const JUMPS: u32 = 0x000;
const JUMP_KINDS: u32 = 9;
const BACK_JUMP: u32 = 0x0F4;
const SPIN_JUMP: u32 = 0x42C;
/// How fast a ground pound falls, and how fast it gets there.
const POUND: [u32; 2] = [0x0A8, 0x0AC];
const RUN: u32 = 0x224;
const TURNS: u32 = 0x25C;
const TURN_KINDS: u32 = 4;
/// Frames between two spins (u16).
const SPIN_WAIT: u32 = 0x42A;
const ROSALINA_SPIN_WAIT: u16 = 4;

/// Scales a table the game has just read.
pub fn scale(mem: Mem, table: u32, character: Character) {
    let moves = character.moves();
    let times = |at: u32, by: f32| mem.wf32(table + at, mem.rf32(table + at) * by);
    (0..JUMP_KINDS).for_each(|i| times(JUMPS + 4 * i, moves.jump));
    times(BACK_JUMP, moves.jump);
    times(SPIN_JUMP, moves.jump);
    POUND.into_iter().for_each(|at| times(at, moves.ground_pound));
    times(RUN, moves.run);
    (0..TURN_KINDS).for_each(|i| times(TURNS + 4 * i, moves.turn));
    if character == Character::Rosalina {
        mem.w16(table + SPIN_WAIT, ROSALINA_SPIN_WAIT);
    }
}

/// `MarioActor`: his `Mario`, his form (u16) and whether something carries him (u8).
const MARIO_INNER: u32 = 0x584;
const MARIO_MODE: u32 = 0x6F8;
const MARIO_RIDDEN: u32 = 0xE24;
/// `Mario`: flags, the highest set in the air; the way things fall, his jump, and the holder of what he is busy with.
const INNER_FLAGS: u32 = 0x00C;
const INNER_GRAVITY: u32 = 0x1D8;
const INNER_JUMP: u32 = 0x2D4;
const INNER_STATE: u32 = 0x980;
const STATE_NOW: u32 = 0x0C;
const IN_THE_AIR: u32 = 1 << 31;
/// On foot, invincible, Fire, Cloud and Rock.
const FLOATING_FORMS: [u16; 5] = [0, 1, 2, 12, 13];
/// How long a float lasts, as in Super Mario 3D World.
const FLOAT_FRAMES: u32 = 54;

/// Frames floated since she last stood, [`FLOAT_FRAMES`] once it is over.
static FLOATED: AtomicU32 = AtomicU32::new(0);

/// With A held past the top of a jump she sinks only by a frame's fall at a time. Runs before Mario moves.
pub fn float(mem: Mem, mario: u32) {
    let floats = matches!(crate::character::shown(), Character::Peach | Character::Daisy | Character::PrincessLuigi);
    if !floats || !Mem::is_ram(mario, MARIO_RIDDEN + 1) {
        return;
    }
    let inner = mem.r32(mario + MARIO_INNER);
    if !Mem::is_ram(inner, INNER_STATE + 4) {
        return;
    }
    if mem.r32(inner + INNER_FLAGS) & IN_THE_AIR == 0 {
        FLOATED.store(0, Ordering::Relaxed);
        return;
    }
    let floated = FLOATED.load(Ordering::Relaxed);
    let buttons = crate::remote::buttons();
    let held = buttons & button::A != 0 && buttons & button::Z == 0;
    if !held || floated >= FLOAT_FRAMES {
        if floated > 0 {
            FLOATED.store(FLOAT_FRAMES, Ordering::Relaxed);
        }
        return;
    }
    let state = mem.r32(inner + INNER_STATE);
    let busy = Mem::is_ram(state, STATE_NOW + 4) && mem.r32(state + STATE_NOW) != 0;
    if busy || mem.r8(mario + MARIO_RIDDEN) != 0 || !FLOATING_FORMS.contains(&mem.r16(mario + MARIO_MODE)) {
        return;
    }
    let vector = |at: u32| -> [f32; 3] { std::array::from_fn(|i| mem.rf32(inner + at + 4 * i as u32)) };
    if let Some(jump) = without_fall(vector(INNER_JUMP), vector(INNER_GRAVITY)) {
        (0..3).for_each(|i| mem.wf32(inner + INNER_JUMP + 4 * i as u32, jump[i]));
        FLOATED.store(floated + 1, Ordering::Relaxed);
    }
}

/// The jump without its part along gravity; `None` while it still rises.
fn without_fall(jump: [f32; 3], gravity: [f32; 3]) -> Option<[f32; 3]> {
    let dot = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    let (fall, size) = (dot(jump, gravity), dot(gravity, gravity));
    (size > 1e-6 && fall > 0.0).then(|| std::array::from_fn(|i| jump[i] - gravity[i] * fall / size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_float_takes_away_the_fall_alone() {
        assert_eq!(without_fall([3.0, -8.0, 1.0], [0.0, -2.0, 0.0]), Some([3.0, 0.0, 1.0]));
        assert_eq!(without_fall([3.0, 8.0, 1.0], [0.0, -2.0, 0.0]), None);
        assert_eq!(without_fall([3.0, -8.0, 1.0], [0.0; 3]), None);
    }
}
