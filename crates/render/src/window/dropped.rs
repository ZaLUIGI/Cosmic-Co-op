//! Files dropped on the window, for the pages that take them.

use std::path::PathBuf;
use std::sync::Mutex;

static DROPPED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Files kept while nothing takes them.
const MOST: usize = 16;

pub fn file(path: PathBuf) {
    let mut dropped = DROPPED.lock().unwrap_or_else(|e| e.into_inner());
    if dropped.len() < MOST {
        dropped.push(path);
    }
}

/// What was dropped since the last call.
pub fn take() -> Vec<PathBuf> {
    std::mem::take(&mut *DROPPED.lock().unwrap_or_else(|e| e.into_inner()))
}
