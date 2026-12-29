//! Each player's ping in milliseconds, written by the network thread and read by the game without waiting.

use crate::wire::MAX_IDS;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

const UNKNOWN: u16 = u16::MAX;

pub struct Pings([AtomicU16; MAX_IDS]);

impl Default for Pings {
    fn default() -> Self {
        Pings(std::array::from_fn(|_| AtomicU16::new(UNKNOWN)))
    }
}

impl Pings {
    pub fn set(&self, id: u8, ms: u16) {
        if let Some(slot) = self.0.get(usize::from(id)) {
            slot.store(ms.min(UNKNOWN - 1), Ordering::Relaxed);
        }
    }

    pub fn set_duration(&self, id: u8, rtt: Duration) {
        self.set(id, rtt.as_millis().min(u128::from(UNKNOWN - 1)) as u16);
    }

    pub fn clear(&self, id: u8) {
        if let Some(slot) = self.0.get(usize::from(id)) {
            slot.store(UNKNOWN, Ordering::Relaxed);
        }
    }

    /// Every known ping except `skip`'s, by id.
    pub fn list(&self, skip: Option<u8>) -> Vec<(u8, u16)> {
        (0..MAX_IDS as u8)
            .filter(|&id| Some(id) != skip)
            .filter_map(|id| Some((id, self.0[usize::from(id)].load(Ordering::Relaxed))).filter(|&(_, ms)| ms != UNKNOWN))
            .collect()
    }
}
