//! A player who joined: what the host's welcome brought, until the game at its title takes it up.

use std::sync::Mutex;

use super::{COOP, place};

/// Frames a guest waits at the file select for the host to be in a stage.
const LONGEST_WAIT: u32 = 2700;

/// What the host's welcome brought.
pub struct Welcome {
    /// Its save; none if it had none to give.
    pub save: Option<Vec<u8>>,
}

static WELCOMED: Mutex<Option<Welcome>> = Mutex::new(None);

pub(super) fn welcomed(save: Option<Vec<u8>>) {
    *WELCOMED.lock().unwrap() = Some(Welcome { save });
}

pub fn take_welcome() -> Option<Welcome> {
    WELCOMED.lock().unwrap().take()
}

/// The session is over.
pub(super) fn forget() {
    WELCOMED.lock().unwrap().take();
}

fn host_in_stage() -> bool {
    let coop = COOP.lock().unwrap();
    coop.as_ref().and_then(|coop| coop.infos.get(&place::HOST)).is_some_and(|info| !info.stage.is_empty())
}

/// Whether the file select holds the game back, `frames` in, for the host to be in a stage.
pub fn waits_for_host(frames: u32) -> bool {
    frames < LONGEST_WAIT && super::active() && !super::hosting() && !host_in_stage()
}
