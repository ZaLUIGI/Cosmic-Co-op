//! The game's message text for the controller in use.
//!
//! The game takes every message it shows from its message files through one routine of
//! Nintendo's message library (`LMS_GetText`, hooked here), which returns the UTF-16 text in the
//! file as it is in memory. A few of the game's messages speak of the Wii Remote in a way that a
//! gamepad, the keyboard or a headset's controllers do not fit: point it at the screen, tilt it,
//! another one for a friend. `sb4_look::messages` works out, from the player's own message files
//! at start, what those messages say for each kind of controller; here, when the game takes one
//! of them while another kind than the Wii's own is in use, it is handed that text instead. The
//! messages that speak to the second player are handed, while there is one, as they read for
//! what that player plays on, with that player's pictures. The files and the game's copy of
//! them in memory are never changed.
//!
//! The rewritten texts are put in guest memory the game never uses (see
//! [`sb4_hw::boot::PORT_MEMORY`]), each the first time it is asked for, and stay there: the game
//! may keep the pointer as long as it shows the text.
//!
//! Addresses are the American version's (see `game/sb4.cfg`); `sb4_code::at` is where they are in this one.

use sb4_look::messages::{Class, Rewrites};
use sb4_runtime::{Cpu, Mem};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

unsafe extern "Rust" {
    safe fn orig_fn_804df960(c: &mut Cpu);
}

/// What the messages say for each kind of controller, once read from the player's files.
static REWRITES: OnceLock<Rewrites> = OnceLock::new();

/// Where each rewritten text was put in guest memory (by message, kind of controller and
/// whether it is the second player's text), and where the next goes.
struct Placed {
    at: BTreeMap<(usize, Class, bool), u32>,
    next: u32,
}

static PLACED: Mutex<Placed> = Mutex::new(Placed { at: BTreeMap::new(), next: sb4_hw::boot::PORT_MEMORY.0 });

/// Reads the messages that speak of the Wii Remote from the game's `files` folder, on a thread
/// of its own. Until that is done, and if it cannot be, the game's own text is shown.
///
/// With `SB4_MESSAGE_DUMP` set to a file name, every message changed and what it says for each
/// kind of controller is written there (a development aid: the file holds the game's text, so
/// it belongs beside the player's game files, never in the repository).
pub fn start(files: PathBuf) {
    let spawned = std::thread::Builder::new().name("messages".into()).spawn(move || {
        let Some(game) = sb4_look::gamefiles::GameDir::locate(&files) else {
            eprintln!("[messages] the game's message files could not be found; its own text stays");
            return;
        };
        let rewrites = Rewrites::read(&game);
        eprintln!("[messages] {} of the game's messages have text for the controller in use", rewrites.len());
        for skipped in rewrites.skipped() {
            eprintln!("[messages] left as it is: {skipped}");
        }
        if let Some(path) = std::env::var_os("SB4_MESSAGE_DUMP") {
            if let Err(e) = std::fs::write(&path, rewrites.dump()) {
                eprintln!("[messages] could not write {}: {e}", PathBuf::from(&path).display());
            }
        }
        let _ = REWRITES.set(rewrites);
    });
    if spawned.is_err() {
        eprintln!("[messages] could not start the thread that reads the messages");
    }
}

/// `LMS_GetText(message file, number)`: the text of a message. The text for the controller in
/// use comes back in its place where there is one.
#[unsafe(no_mangle)]
pub fn hle_message_text(c: &mut Cpu) {
    orig_fn_804df960(c);
    let text = c.r[3];
    if text == 0 {
        return;
    }
    if let Some(at) = instead(&c.mem, text) {
        c.r[3] = at;
    }
}

/// Where the text for the controller in use is, if the text at `text` is one of the messages
/// that have one and it is not the Wii's own: for a message that speaks to the second player,
/// while there is one, that player's controller.
fn instead(mem: &Mem, text: u32) -> Option<u32> {
    let first = Class::of(sb4_input::prompts());
    // `None` with no second player; the Wii's own (no class) with the `wii` prompts.
    let second = sb4_input::second_prompts().map(Class::of);
    if first.is_none() && second.flatten().is_none() {
        return None;
    }
    let rewrites = REWRITES.get()?;
    let units = read_text(mem, text, rewrites.longest())?;
    let index = rewrites.find(&units)?;
    let key = match second {
        Some(theirs) if rewrites.for_second(index) => (index, theirs?, true),
        _ => (index, first?, false),
    };
    let mut placed = PLACED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&at) = placed.at.get(&key) {
        return Some(at);
    }
    let words = match key {
        (index, class, true) => rewrites.second_variant(index, class)?,
        (index, class, false) => rewrites.variant(index, class)?,
    };
    // Each text in a block of its own, whole words, the terminator after it.
    let size = (words.len() as u32 + 1) * 2;
    let at = placed.next;
    let end = at.checked_add(size)?;
    if end > sb4_hw::boot::PORT_MEMORY.1 {
        sb4_hw::log_at!(1, "[messages] no room left for another text; the game's own is shown");
        return None;
    }
    for (i, &unit) in words.iter().chain(std::iter::once(&0)).enumerate() {
        mem.w16(at + i as u32 * 2, unit);
    }
    placed.next = (end + 3) & !3;
    placed.at.insert(key, at);
    Some(at)
}

/// The text at `at` up to its terminator, control codes and all: None if it is longer than
/// `most` units (none of the messages that change is) or runs out of memory.
fn read_text(mem: &Mem, at: u32, most: usize) -> Option<Vec<u16>> {
    let unit = |i: usize| -> Option<u16> {
        let addr = at.checked_add(u32::try_from(i * 2).ok()?)?;
        Mem::is_ram(addr, 2).then(|| mem.r16(addr))
    };
    let mut units = Vec::new();
    while units.len() <= most {
        let u = unit(units.len())?;
        match u {
            0 => return Some(units),
            // A control code: group, type, the size of its parameters in bytes, the parameters
            // (which may hold zeros).
            0x0E => {
                let size = unit(units.len() + 3)? as usize;
                let count = 4 + size.div_ceil(2);
                for _ in 0..count {
                    units.push(unit(units.len())?);
                }
            }
            // The end of a region: two units after it.
            0x0F => {
                for _ in 0..3 {
                    units.push(unit(units.len())?);
                }
            }
            _ => units.push(u),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_read_to_its_terminator_past_the_zeros_in_its_codes() {
        let mem = Mem::new();
        let at = 0x8100_0000;
        // "A", a picture code whose parameter is 0, "B", the terminator, then more.
        let text = [0x41u16, 0x0E, 3, 0, 2, 0, 0x42, 0, 0x43];
        for (i, &u) in text.iter().enumerate() {
            mem.w16(at + i as u32 * 2, u);
        }
        assert_eq!(read_text(&mem, at, 64), Some(text[..7].to_vec()));
        // Longer than asked for: not one of the messages.
        assert_eq!(read_text(&mem, at, 3), None);
        // A region's end takes two units after it.
        let ended = [0x0F, 0, 0, 0x44, 0];
        for (i, &u) in ended.iter().enumerate() {
            mem.w16(at + i as u32 * 2, u);
        }
        assert_eq!(read_text(&mem, at, 64), Some(ended[..4].to_vec()));
        // Off the end of memory.
        mem.w16(0x817F_FFFE, 0x41);
        assert_eq!(read_text(&mem, 0x817F_FFFE, 64), None);
    }
}
