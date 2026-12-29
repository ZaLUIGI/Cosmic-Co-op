//! What Yoshi says in Mario's suits. The game has Mario jump there, whose voice is not to be heard, and nothing of Yoshi's.

use std::sync::Mutex;

use sb4_code::at;
use sb4_cosmic_ui::voices::{Saying, saying_of};
use sb4_runtime::Cpu;

use super::{call, stands_in};

unsafe extern "Rust" {
    /// `MR::startActionSound(actor, name, -1, -1, -1)`.
    safe fn fn_80008390(c: &mut Cpu);
}

/// The names of Yoshi's sounds as he jumps, jumps high, and is thrown up.
const JUMP: u32 = at(0x806C_3CD4);
const HIGH_JUMP: u32 = at(0x806C_3E58);
const THROWN: u32 = at(0x806C_41C0);

/// What he is to say in the next frame: it is asked for while another sound starts.
static SAYS: Mutex<Option<u32>> = Mutex::new(None);

fn in_place_of(saying: Saying) -> Option<u32> {
    match saying {
        Saying::Jump | Saying::Jump2 => Some(JUMP),
        Saying::TripleJump | Saying::Jump3 | Saying::Backflip | Saying::LongJump => Some(HIGH_JUMP),
        Saying::WallJump => Some(THROWN),
        _ => None,
    }
}

/// The Mario of this game has begun to say something.
pub fn mario_says(id: u32) {
    if let Some(sound) = saying_of(id).and_then(in_place_of).filter(|_| stands_in()) {
        *SAYS.lock().unwrap() = Some(sound);
    }
}

pub fn control(c: &mut Cpu, yoshi: u32) {
    let says = SAYS.lock().unwrap().take();
    if let Some(sound) = says {
        call(c, fn_80008390, &[yoshi, sound, u32::MAX, u32::MAX, u32::MAX]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn he_speaks_as_he_jumps_and_not_as_he_is_hurt() {
        assert_eq!(in_place_of(Saying::Jump), Some(JUMP));
        assert_eq!(in_place_of(Saying::LongJump), Some(HIGH_JUMP));
        assert_eq!(in_place_of(Saying::Damage), None);
    }
}
