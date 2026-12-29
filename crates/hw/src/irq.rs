//! Interrupt state: the processor interface's cause and mask registers plus the decrementer.
//!
//! Devices raise and clear cause bits from any host thread. Guest code only notices at poll
//! points, which check [`POLL_REQUEST`]; this module keeps that flag equal to "something is
//! deliverable" and wakes a guest thread that is blocked in the scheduler's idle loop.

use sb4_runtime::cpu::POLL_REQUEST;
use std::sync::atomic::Ordering;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// Processor-interface cause bits.
#[allow(dead_code)]
pub mod cause {
    pub const DI: u32 = 1 << 2;
    pub const SI: u32 = 1 << 3;
    pub const EXI: u32 = 1 << 4;
    pub const AI: u32 = 1 << 5;
    pub const DSP: u32 = 1 << 6;
    pub const VI: u32 = 1 << 8;
    pub const PE_TOKEN: u32 = 1 << 9;
    pub const PE_FINISH: u32 = 1 << 10;
    pub const CP: u32 = 1 << 11;
    /// Hollywood interrupts (IPC and friends), cascaded through one bit.
    pub const HOLLYWOOD: u32 = 1 << 14;
    /// Not an interrupt: reads as 1 while the reset button is released.
    pub const RESET_RELEASED: u32 = 1 << 16;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    Decrementer,
    External,
}

#[derive(Default)]
struct State {
    cause: u32,
    mask: u32,
    decrementer: bool,
    /// Set by diagnostics to force running guest code into its poll hook.
    attention: bool,
}

impl State {
    fn deliverable(&self) -> bool {
        self.decrementer || self.cause & self.mask != 0
    }
}

#[derive(Default)]
pub struct Irq {
    state: Mutex<State>,
    wake: Condvar,
}

impl Irq {
    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap();
        let was_pending = state.deliverable() || state.attention;
        change(&mut state);
        let pending = state.deliverable() || state.attention;
        POLL_REQUEST.store(pending as u32, Ordering::Relaxed);
        // (While something is pending nobody waits: `wait` looks first.)
        if pending && !was_pending {
            self.wake.notify_all();
        }
    }

    pub fn raise(&self, bits: u32) {
        self.update(|s| s.cause |= bits);
    }
    pub fn clear(&self, bits: u32) {
        self.update(|s| s.cause &= !bits);
    }
    /// Sets or clears cause bits according to a device's current interrupt line.
    pub fn set(&self, bits: u32, on: bool) {
        if on { self.raise(bits) } else { self.clear(bits) }
    }
    pub fn set_mask(&self, mask: u32) {
        self.update(|s| s.mask = mask);
    }
    pub fn fire_decrementer(&self) {
        self.update(|s| s.decrementer = true);
    }
    pub fn request_attention(&self) {
        self.update(|s| s.attention = true);
    }
    pub fn take_attention(&self) -> bool {
        let mut taken = false;
        self.update(|s| taken = std::mem::take(&mut s.attention));
        taken
    }

    pub fn cause(&self) -> u32 {
        self.state.lock().unwrap().cause | cause::RESET_RELEASED
    }
    pub fn mask(&self) -> u32 {
        self.state.lock().unwrap().mask
    }

    /// The next interrupt to deliver, if any. A decrementer interrupt is consumed; an external
    /// one stays pending until its device is acknowledged by the guest handler.
    pub fn take(&self) -> Option<Pending> {
        let mut result = None;
        self.update(|s| {
            if s.decrementer {
                s.decrementer = false;
                result = Some(Pending::Decrementer);
            } else if s.cause & s.mask != 0 {
                result = Some(Pending::External);
            }
        });
        result
    }

    /// Blocks until something is deliverable or the timeout passes.
    pub fn wait(&self, timeout: Duration) {
        let state = self.state.lock().unwrap();
        if !state.deliverable() && !state.attention {
            let _ = self.wake.wait_timeout(state, timeout).unwrap();
        }
    }
}
