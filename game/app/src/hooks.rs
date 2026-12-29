//! Guest functions replaced by native code. The recompiler routes each address listed
//! as a `hook` in `sb4.cfg` to the `hle_<name>` function here; the translated original stays
//! available as `orig_fn_<address>`.

use sb4_audio::volumes::{Class, ClassVolumes};
use sb4_code::at;
use sb4_hw::report::{self, GuestArgs};
use sb4_hw::sched;
use sb4_runtime::{Cpu, Ps};

use crate::conveniences::{LOW_HEALTH_BEEP, low_health_beep};

unsafe extern "Rust" {
    safe fn orig_fn_805b5af0(c: &mut Cpu);
    safe fn orig_fn_805b5cf0(c: &mut Cpu);
    safe fn orig_fn_80596440(c: &mut Cpu);
    safe fn orig_fn_803e26e0(c: &mut Cpu);
}

/// The music and effects volumes of the settings, which [`hle_sound_mix`] puts in effect.
pub static VOLUMES: ClassVolumes = ClassVolumes::new();

/// Where the sound system's per-sound mix returns to, for each of its callers: the mix of a
/// sound effect (and the one made as a sound effect starts), of a sequence and of a stream.
/// These are the game's three kinds of sound, and the three sections of its sound table: a
/// sound's number has its section in the top byte (0 the effects, `SE_`; 1 the sequences,
/// `BGM_` and `MBGM_`; 2 the streams, `STM_`).
const MIX_OF_EFFECT: [u32; 2] = [at(0x8059_36d4), at(0x8059_3800)];
const MIX_OF_SEQUENCE: u32 = at(0x8059_5678);
const MIX_OF_STREAM: u32 = at(0x8059_72fc);

/// The sound effects that are music: the game plays the tune of its title screen and file
/// select, and two short jingles, as system sound effects. By its own names for them, the
/// only ones of its 5,500 effects called background music or a jingle.
const MUSIC_AMONG_EFFECTS: [u32; 4] = [
    0x0000_00e8, // SE_SY_STAR_GET_JINGLE
    0x0000_0111, // SE_SY_GRAND_STAR_GET_JINGLE
    0x0000_0117, // SE_SY_LV_TITLE_BGM
    0x0000_0118, // SE_SY_LV_TITLE_BGM_RHYTHM
];

/// From the parameters the per-sound mix is given (a sound's own, in the sound object) back
/// to the sound's number in the same object.
const NUMBER_BEFORE_PARAMETERS: u32 = 0x24;

/// Whether a call of the per-sound mix is for music or for an effect: `caller` is where it
/// returns to, `number` reads the sound's number (asked only of a sound effect). Sequences and
/// streams are music; so are the few sound effects that are music by name; every other sound
/// effect is an effect.
fn sound_class(caller: u32, number: impl FnOnce() -> u32) -> Option<Class> {
    match caller {
        MIX_OF_SEQUENCE | MIX_OF_STREAM => Some(Class::Music),
        caller if MIX_OF_EFFECT.contains(&caller) => Some(if MUSIC_AMONG_EFFECTS.contains(&number()) { Class::Music } else { Class::Effects }),
        _ => None,
    }
}

/// The sound system's per-sound mix (JAudio2's `JAISoundParams::mixOutAll`), run every frame
/// for every playing sound: `(the sound's parameters, its kind's, the result)` with the
/// sound's fade level in `f1`, which only the resulting volume is multiplied by. The fade is
/// scaled by the music or the effects volume, by which kind of sound it is; at full volume
/// nothing is changed.
#[unsafe(no_mangle)]
pub fn hle_sound_mix(c: &mut Cpu) {
    let number = || c.mem.r32(c.r[3].wrapping_sub(NUMBER_BEFORE_PARAMETERS));
    if let Some(class) = sound_class(c.lr, number) {
        let silent = MIX_OF_EFFECT.contains(&c.lr) && number() == LOW_HEALTH_BEEP && !low_health_beep();
        let gain = if silent { 0.0 } else { VOLUMES.gain(class, std::time::Instant::now()) };
        if gain != 1.0 {
            c.f[1] = Ps::s(c.f[1].0 * gain as f64);
        }
    }
    orig_fn_80596440(c);
}

/// Save context: run the original, then note which host thread can resume this context.
#[unsafe(no_mangle)]
pub fn hle_os_save_context(c: &mut Cpu) {
    let context = c.r[3];
    orig_fn_805b5af0(c);
    sched::context_saved(context);
}

/// Load context: a thread switch (or the return from an interrupt handler).
#[unsafe(no_mangle)]
pub fn hle_os_load_context(c: &mut Cpu) {
    sched::load_context(c);
}

/// Init context: a new thread is being set up in this block.
#[unsafe(no_mangle)]
pub fn hle_os_init_context(c: &mut Cpu) {
    let context = c.r[3];
    orig_fn_805b5cf0(c);
    sched::context_initialized(context);
}

/// The game's debug print: `(format, ...)`.
#[unsafe(no_mangle)]
pub fn hle_os_report(c: &mut Cpu) {
    let text = report::format(c.mem, c.r[3], &mut GuestArgs::new(c, 4));
    let text = text.strip_suffix('\n').unwrap_or(&text);
    if sb4_hw::diag::verbosity() >= 2 {
        eprintln!("[game @{:08x}] {text}", c.lr);
    } else {
        eprintln!("[game] {text}");
    }
}

/// The game's fatal error: `(file, line, format, ...)`.
#[unsafe(no_mangle)]
pub fn hle_os_panic(c: &mut Cpu) {
    let file = c.mem.read_cstr(c.r[3], 256);
    let line = c.r[4];
    let text = report::format(c.mem, c.r[5], &mut GuestArgs::new(c, 6));
    panic!("the game reported a fatal error at {file}:{line}: {text}");
}

/// Offset of the look-at shoulder lift parameter (`8.0` by default) in `MarioConst`/`LuigiConst`.
const LOOK_AT_SHOULDER_SHIFT: u32 = 0x7d0;

/// `MarioConst::init` (`0x803e26e0`): loads `MarioConst.bin`, `LuigiConst.bin`, and
/// `YoshiConst.bin` into `[this + 0..8]`. Zeroing `+0x7d0` on the Mario and Luigi tables keeps
/// `0x803de380` from shifting `ShoulderL`/`ShoulderR` upward toward the head when looking aside.
#[unsafe(no_mangle)]
pub fn hle_mario_const_init(c: &mut Cpu) {
    orig_fn_803e26e0(c);
    let manager = c.r[3];
    if manager != 0 {
        for slot in [0u32, 4] {
            let table = c.mem.r32(manager.wrapping_add(slot));
            if table != 0 {
                c.mem.wf32(table.wrapping_add(LOOK_AT_SHOULDER_SHIFT), 0.0);
                crate::character_moves::scale(c.mem, table, crate::character::chosen());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_and_streams_are_music_and_sound_effects_are_effects() {
        // Starship Mario's tune as a sequence and as a stream; a jingle from the sequences.
        assert_eq!(sound_class(MIX_OF_SEQUENCE, || 0x0100_0073), Some(Class::Music));
        assert_eq!(sound_class(MIX_OF_SEQUENCE, || 0x0100_007e), Some(Class::Music));
        assert_eq!(sound_class(MIX_OF_STREAM, || 0x0200_0055), Some(Class::Music));
        // A coin, Mario's voice, a seagull, Starship Mario's engine: at either call of the mix.
        for caller in MIX_OF_EFFECT {
            for number in [0x0000_0000, 0x0000_0020, 0x0001_0000, 0x0005_003f, 0x0005_04b1] {
                assert_eq!(sound_class(caller, || number), Some(Class::Effects), "{number:#010x}");
            }
        }
    }

    #[test]
    fn the_title_tune_and_the_jingles_played_as_effects_are_music() {
        for caller in MIX_OF_EFFECT {
            for number in MUSIC_AMONG_EFFECTS {
                assert_eq!(sound_class(caller, || number), Some(Class::Music), "{number:#010x}");
            }
            // The same places in another group of effects are ordinary effects.
            assert_eq!(sound_class(caller, || 0x0005_0117), Some(Class::Effects));
        }
        // A sequence or a stream is music whatever its number.
        assert_eq!(sound_class(MIX_OF_STREAM, || 0x0000_0000), Some(Class::Music));
    }

    #[test]
    fn a_call_from_anywhere_else_is_left_alone() {
        assert_eq!(sound_class(at(0x8059_36d0), || 0x0000_0117), None);
        assert_eq!(sound_class(0, || 0), None);
    }
}
