//! Guest threads on host threads.
//!
//! The console has one CPU core and the game's OS switches threads by saving the registers of one
//! thread into a context block and loading another's. Recompiled guest calls are host calls, so a
//! suspended guest thread is a suspended host call stack: every guest thread gets its own host
//! thread, and a "baton" lets exactly one of them run guest code at a time.
//!
//! Three guest functions are routed here:
//!
//! - **save context** (the scheduler calls it just before switching away): the saving host thread
//!   becomes the one that can resume that context.
//! - **init context** (thread creation): forgets any stale saver, so the context starts fresh.
//! - **load context**: hands the baton to the host thread that saved the context, or starts a new
//!   host thread for a fresh one, then blocks until the baton comes back. When it does, the
//!   scheduler function is re-entered at its resume point (the instruction after its save call)
//!   with the saved registers, and when that returns, every caller of load-context returns
//!   immediately, which is exactly the control flow the guest sees.
//!
//! Interrupts are delivered at poll points as nested guest calls on whichever host thread holds
//! the baton; the guest dispatcher's final load-context of the interrupted context is recognized
//! and simply returns.

use crate::irq::Pending;
use crate::{diag, log_at, machine};
use sb4_runtime::cpu::MSR_EE;
use sb4_runtime::{Cpu, Mem};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// Offsets inside the guest OS context block.
mod ctx {
    pub const CR: u32 = 0x80;
    pub const LR: u32 = 0x84;
    pub const CTR: u32 = 0x88;
    pub const XER: u32 = 0x8C;
    pub const SRR0: u32 = 0x198;
    pub const SRR1: u32 = 0x19C;
    pub const GQR: u32 = 0x1A4;
}

/// Low-memory global: the OS's current context (virtual address).
const OS_CURRENT_CONTEXT: u32 = 0x8000_00D4;

const MAIN_HOST: u64 = 1;
const GUEST_THREAD_STACK: usize = 64 << 20;

struct State {
    /// Host thread allowed to run guest code.
    running: u64,
    /// Saved context → host thread that can resume it.
    saved: HashMap<u32, u64>,
    /// Host thread → the context it was last asked to resume.
    resume: HashMap<u64, u32>,
    /// What each host thread waits on for its turn: only the one whose turn it is wakes. (With one
    /// for all of them, every switch, ten and more a frame, woke a dozen threads, which took the
    /// lock one after another to find that it was not theirs.)
    turns: HashMap<u64, Arc<Condvar>>,
    next_id: u64,
}

impl State {
    /// Lets the host thread `target` run guest code, and nobody else.
    fn hand_to(&mut self, target: u64) {
        self.running = target;
        if let Some(turn) = self.turns.get(&target) {
            turn.notify_one();
        }
    }
}

pub struct Sched {
    state: Mutex<State>,
}

impl Sched {
    /// Waits, with `state` let go of meanwhile, until it is `me`'s turn to run guest code.
    fn wait_for_turn<'a>(&self, mut state: MutexGuard<'a, State>, me: u64) -> MutexGuard<'a, State> {
        let turn = state.turns.entry(me).or_default().clone();
        while state.running != me {
            state = turn.wait(state).unwrap();
        }
        state
    }
}

thread_local! {
    static HOST_ID: Cell<u64> = const { Cell::new(0) };
    /// Contexts of interrupts being handled on this host thread, innermost last.
    static IRQ_FRAMES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static CURRENT_CPU: Cell<*const Cpu> = const { Cell::new(std::ptr::null()) };
}

impl Default for Sched {
    fn default() -> Self {
        Sched {
            state: Mutex::new(State {
                running: MAIN_HOST,
                saved: HashMap::new(),
                resume: HashMap::new(),
                turns: HashMap::from([(MAIN_HOST, Arc::default())]),
                next_id: MAIN_HOST + 1,
            }),
        }
    }
}

/// The CPU of the guest thread running on this host thread, for diagnostics.
pub fn with_current_cpu(f: impl FnOnce(&Cpu)) {
    let ptr = CURRENT_CPU.get();
    if !ptr.is_null() {
        // The pointer is set for the lifetime of the guest thread's `Cpu`, on its own thread.
        f(unsafe { &*ptr });
    }
}

/// Makes the calling host thread the guest's initial thread.
pub fn adopt_main_thread(cpu: &Cpu) {
    HOST_ID.set(MAIN_HOST);
    CURRENT_CPU.set(cpu);
}

/// Loads the registers a context switch restores. `fresh` contexts (never run) get every
/// general-purpose register; saved ones only what the save routine stored.
fn restore_registers(cpu: &mut Cpu, context: u32, fresh: bool) {
    let m = cpu.mem;
    let gpr = |i: usize| m.r32(context + 4 * i as u32);
    for i in 0..32 {
        if fresh || i <= 4 || i >= 13 {
            cpu.r[i] = gpr(i);
        }
    }
    for i in 1..8 {
        cpu.gqr[i] = m.r32(context + ctx::GQR + 4 * i as u32);
    }
    cpu.set_cr(m.r32(context + ctx::CR));
    cpu.lr = m.r32(context + ctx::LR);
    cpu.ctr = m.r32(context + ctx::CTR);
    cpu.set_xer(m.r32(context + ctx::XER));
    // Floating point is always available here: each host thread has its own FP registers.
    cpu.msr = m.r32(context + ctx::SRR1) | 0x2000;
}

/// Called after the guest's save-context routine ran for `context`.
pub fn context_saved(context: u32) {
    let sched = &machine().sched;
    sched.state.lock().unwrap().saved.insert(context, HOST_ID.get());
}

/// Called when the guest initializes `context` for a new thread.
pub fn context_initialized(context: u32) {
    let sched = &machine().sched;
    sched.state.lock().unwrap().saved.remove(&context);
}

/// The guest's load-context routine.
pub fn load_context(cpu: &mut Cpu) {
    let context = cpu.r[3];
    let me = HOST_ID.get();
    let sched = &machine().sched;

    let mut state = sched.state.lock().unwrap();
    let saver = state.saved.remove(&context);
    if saver.is_none() && IRQ_FRAMES.with_borrow(|frames| frames.last() == Some(&context)) {
        // The interrupt dispatcher returning to the interrupted code: unwind to the poll point.
        return;
    }

    let mine = match saver {
        Some(owner) if owner == me => context,
        other => {
            let target = match other {
                Some(owner) => {
                    state.resume.insert(owner, context);
                    owner
                }
                None => {
                    let id = state.next_id;
                    state.next_id += 1;
                    state.turns.insert(id, Arc::default());
                    spawn_guest_thread(id, context, cpu.mem);
                    id
                }
            };
            log_at!(2, "[thread] host {me} -> host {target} (context {context:08x})");
            state.hand_to(target);
            state = sched.wait_for_turn(state, me);
            state.resume.remove(&me).expect("resumed host thread has a context to resume")
        }
    };
    drop(state);

    // Resume: behave as if the save call just returned (its saved r3 says "resumed"), then run
    // the rest of the scheduler function. Our caller returns as soon as we do.
    restore_registers(cpu, mine, false);
    let pc = cpu.mem.r32(mine + ctx::SRR0);
    cpu.call_indirect(pc);
}

fn spawn_guest_thread(id: u64, context: u32, mem: Mem) {
    std::thread::Builder::new()
        .name(format!("guest-{id}"))
        .stack_size(GUEST_THREAD_STACK)
        .spawn(move || {
            crate::start_thread();
            HOST_ID.set(id);
            let sched = &machine().sched;
            drop(sched.wait_for_turn(sched.state.lock().unwrap(), id));
            let mut cpu = Cpu::new(mem);
            CURRENT_CPU.set(&*cpu);
            restore_registers(&mut cpu, context, true);
            let mut pc = mem.r32(context + ctx::SRR0);
            log_at!(2, "[thread] host {id} starts guest thread {context:08x} at {pc:08x}");
            // When the thread function returns, control goes to its return address: the OS's
            // thread-exit routine, which never returns.
            loop {
                cpu.call_indirect(pc);
                pc = cpu.lr;
            }
        })
        .expect("spawn guest thread");
}

/// Development aid (`SB4_CRASH`): the thread running the game's code fails at its next poll
/// point: with a panic (1), or with a read outside the console's memory (2).
static FAIL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub(crate) fn fail_at_next_poll(fault: bool) {
    FAIL.store(if fault { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    machine().irq.request_attention();
}

/// Poll point with something pending: deliver interrupts if the guest has them enabled.
pub fn poll(cpu: &mut Cpu) {
    let m = machine();
    match FAIL.swap(0, std::sync::atomic::Ordering::Relaxed) {
        1 => panic!("SB4_CRASH asked for a panic in the game's thread"),
        2 => {
            m.irq.take_attention();
            std::hint::black_box(cpu.mem.r32(0x0400_0000));
        }
        _ => {}
    }
    if m.irq.take_attention() {
        eprintln!("[diag] guest state on request:");
        diag::dump_cpu(cpu);
        let stats = m.bus.graphics.lock().unwrap().stream.stats;
        eprintln!(
            "  graphics: {} frames finished, {} shown, {} primitives, {} vertices, {} display lists",
            stats.frames, stats.presents, stats.primitives, stats.vertices, stats.display_lists
        );
        (m.on_attention)();
    }
    if cpu.msr & MSR_EE == 0 {
        return;
    }
    for _ in 0..32 {
        match m.irq.take() {
            Some(pending) => deliver(cpu, pending),
            None => return,
        }
        if cpu.msr & MSR_EE == 0 {
            return;
        }
    }
    log_at!(1, "[irq] interrupt not acknowledged by the guest: cause {:08x} mask {:08x}", m.irq.cause(), m.irq.mask());
}

/// The scheduler's idle loop: nothing is runnable, so block until an interrupt arrives.
pub fn idle(cpu: &mut Cpu) {
    let idle = sb4_perf::idle_begin();
    machine().irq.wait(Duration::from_millis(100));
    sb4_perf::idle_end(idle);
    poll(cpu);
}

/// Runs the guest's handler for one interrupt as a nested call, preserving the interrupted
/// code's registers.
fn deliver(cpu: &mut Cpu, pending: Pending) {
    let m = machine();
    let saved = cpu.save_registers();
    let mem = cpu.mem;
    let context = mem.r32(OS_CURRENT_CONTEXT);

    cpu.msr &= !(MSR_EE | 0x2);
    // Like the console's handler stub: open a small frame so the handler's link-register save
    // cannot land in a slot the interrupted function still needs.
    let sp = cpu.r[1].wrapping_sub(8);
    mem.w32(sp, cpu.r[1]);
    cpu.r[1] = sp;

    let (exception, handler) = match pending {
        Pending::External => (4, m.os.dispatch_interrupt),
        Pending::Decrementer => (8, m.os.decrementer_callback),
    };
    cpu.r[3] = exception;
    cpu.r[4] = context;
    cpu.lr = 0;
    IRQ_FRAMES.with_borrow_mut(|frames| frames.push(context));
    cpu.call_indirect(handler);
    IRQ_FRAMES.with_borrow_mut(|frames| frames.pop());
    cpu.restore_registers(&saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_baton_goes_to_the_thread_named_whether_it_waits_yet_or_not() {
        let sched = Sched::default();
        let said = Mutex::new(Vec::new());
        const THREADS: u64 = 5;
        const ROUNDS: usize = 400;
        std::thread::scope(|scope| {
            for id in 2..2 + THREADS {
                sched.state.lock().unwrap().turns.insert(id, Arc::default());
                let (sched, said) = (&sched, &said);
                scope.spawn(move || {
                    let next = if id == 1 + THREADS { MAIN_HOST } else { id + 1 };
                    for _ in 0..ROUNDS {
                        let mut state = sched.wait_for_turn(sched.state.lock().unwrap(), id);
                        said.lock().unwrap().push(id);
                        state.hand_to(next);
                    }
                });
            }
            for _ in 0..ROUNDS {
                let mut state = sched.wait_for_turn(sched.state.lock().unwrap(), MAIN_HOST);
                said.lock().unwrap().push(MAIN_HOST);
                state.hand_to(2);
            }
        });
        let round: Vec<u64> = (1..2 + THREADS).collect();
        assert!(said.into_inner().unwrap().chunks(round.len()).all(|said| said == round));
    }
}
