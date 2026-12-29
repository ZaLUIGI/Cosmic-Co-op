//! A program of many small functions, recompiled by the recompiler as the game is (see
//! `build.rs`), for `tests/agree.rs` to check that the interpreter runs each as its recompiled
//! code does.

use sb4_runtime::GuestFn;

/// The recompiled code.
#[allow(unused_mut, unused_variables, unused_assignments, unused_parens, unused_imports, unreachable_code, clippy::all)]
pub mod generated {
    include!(concat!(env!("OUT_DIR"), "/code.rs"));
}

/// One function of the program.
pub struct Snippet {
    pub entry: u32,
    pub words: &'static [u32],
    /// How a test sets the registers before it: [`PLAIN`], [`MEMORY`], [`BRANCH`], or
    /// [`CHANGED`] for one the tests change in memory.
    pub kind: u8,
    pub name: &'static str,
}

pub const PLAIN: u8 = 0;
pub const MEMORY: u8 = 1;
pub const BRANCH: u8 = 2;
pub const CHANGED: u8 = 3;

include!(concat!(env!("OUT_DIR"), "/table.rs"));
