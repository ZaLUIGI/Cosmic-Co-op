//! Guest address → recompiled function lookup, used for indirect calls and jumps.

use crate::cpu::Cpu;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// A recompiled guest function. All arguments and results travel in the guest registers.
pub type GuestFn = fn(&mut Cpu);

struct FnTable {
    base: u32,
    slots: Box<[Option<GuestFn>]>,
}

static FUNCTIONS: OnceLock<FnTable> = OnceLock::new();

/// Installs the function table. `list` holds `(guest address, function)` pairs in any order.
/// Call once at startup, before running guest code.
pub fn install_functions(list: &[(u32, GuestFn)]) {
    let base = list.iter().map(|&(a, _)| a).min().unwrap_or(0);
    let top = list.iter().map(|&(a, _)| a).max().unwrap_or(0);
    let mut slots = vec![None; ((top - base) / 4 + 1) as usize].into_boxed_slice();
    for &(addr, f) in list {
        slots[((addr - base) / 4) as usize] = Some(f);
    }
    if FUNCTIONS.set(FnTable { base, slots }).is_err() {
        panic!("function table installed twice");
    }
}

/// The most functions a program may have: one bit each in the set [`patched`] reads.
pub const MOST_FUNCTIONS: usize = 1 << 16;

static PATCHED: [AtomicU64; MOST_FUNCTIONS / 64] = [const { AtomicU64::new(0) }; MOST_FUNCTIONS / 64];

/// Whether the code of the function at `index` of the program's table was changed in memory
/// (by a mod), so that it is run from there by the [`Interpreter`] and not as recompiled. Every
/// recompiled function asks this first.
#[inline(always)]
pub fn patched(index: usize) -> bool {
    PATCHED[index / 64].load(Ordering::Relaxed) & (1 << (index % 64)) != 0
}

/// Runs the function at `index` from memory from its next call on (see [`patched`]).
pub fn mark_patched(index: usize) {
    PATCHED[index / 64].fetch_or(1 << (index % 64), Ordering::Relaxed);
}

/// Runs guest code from memory: code that mods change or add, which was not recompiled.
#[derive(Clone, Copy)]
pub struct Interpreter {
    /// Runs what is at the address as a call: it comes back when that code returns.
    pub run: fn(&mut Cpu, u32),
    /// `icbi`: the instruction-cache block at the address was invalidated, so the code there
    /// may have been changed.
    pub icbi: fn(&mut Cpu, u32),
}

static INTERPRETER: OnceLock<Interpreter> = OnceLock::new();

/// Installs the interpreter. Without one, a call to code that was not recompiled ends the
/// game, as it always did.
pub fn install_interpreter(interpreter: Interpreter) {
    if INTERPRETER.set(interpreter).is_err() {
        panic!("interpreter installed twice");
    }
}

#[inline]
pub fn interpreter() -> Option<&'static Interpreter> {
    INTERPRETER.get()
}

/// Called by a recompiled function that is [`patched`], at its start: runs it from memory
/// instead. False (and nothing run) if there is no interpreter.
#[cold]
#[inline(never)]
pub fn interp_redirect(c: &mut Cpu, entry: u32) -> bool {
    match INTERPRETER.get() {
        Some(interpreter) => {
            (interpreter.run)(c, entry);
            true
        }
        None => false,
    }
}

#[inline]
pub fn lookup_function(addr: u32) -> Option<GuestFn> {
    let table = FUNCTIONS.get()?;
    let offset = addr.wrapping_sub(table.base);
    if offset & 3 != 0 {
        return None;
    }
    table.slots.get((offset / 4) as usize).copied().flatten()
}
