//! Diagnostics: leveled logging and guest stack traces.

use sb4_runtime::{Cpu, Mem};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering};

pub use sb4_perf::milestone;

/// 0 = quiet, 1 = notable events, 2 = every hardware register and service call.
pub static VERBOSITY: AtomicU32 = AtomicU32::new(1);

pub fn verbosity() -> u32 {
    VERBOSITY.load(Ordering::Relaxed)
}

#[macro_export]
macro_rules! log_at {
    ($level:expr, $($arg:tt)*) => {
        if $crate::diag::verbosity() >= $level {
            eprintln!($($arg)*);
        }
    };
}

/// Return addresses on the guest stack, innermost first, starting from the current LR.
pub fn guest_backtrace(cpu: &Cpu) -> Vec<u32> {
    let mem = cpu.mem;
    let mut trace = vec![cpu.lr];
    let mut sp = cpu.r[1];
    for _ in 0..48 {
        if !Mem::is_ram(sp, 8) || sp & 3 != 0 {
            break;
        }
        let next = mem.r32(sp);
        if !Mem::is_ram(next, 8) || next <= sp {
            break;
        }
        // A function stores its return address in its caller's frame, at 4(caller sp).
        let lr = mem.r32(next.wrapping_add(4));
        if lr != 0 {
            trace.push(lr);
        }
        sp = next;
    }
    trace
}

/// Return addresses found by walking a guest stack from `sp`.
fn stack_trace(mem: Mem, mut sp: u32) -> Vec<u32> {
    let mut trace = Vec::new();
    for _ in 0..24 {
        if !Mem::is_ram(sp, 8) || sp & 3 != 0 {
            break;
        }
        let next = mem.r32(sp);
        if !Mem::is_ram(next, 8) || next <= sp {
            break;
        }
        let lr = mem.r32(next.wrapping_add(4));
        if lr != 0 {
            trace.push(lr);
        }
        sp = next;
    }
    trace
}

/// Lists every guest thread the OS knows about, with where each one is suspended.
pub fn dump_threads(mem: Mem) {
    let mut text = String::new();
    write_threads(&mut text, mem);
    // (Lost where the log cannot be written: this is said in the panic hook too.)
    let _ = std::io::Write::write_all(&mut std::io::stderr(), text.as_bytes());
}

/// [`dump_threads`], as text.
pub fn write_threads(out: &mut String, mem: Mem) {
    // The OS keeps its active-thread list head and the current thread in low memory.
    const ACTIVE_HEAD: u32 = 0x8000_00DC;
    const CURRENT: u32 = 0x8000_00E4;
    let current = mem.r32(CURRENT);
    let mut thread = mem.r32(ACTIVE_HEAD);
    let _ = writeln!(out, "  guest threads (current {current:08x}):");
    for _ in 0..64 {
        if thread < 0x8000_0000 || !Mem::is_ram(thread, 0x318) {
            break;
        }
        let state = match mem.r16(thread + 0x2C8) {
            1 => "ready",
            2 => "running",
            4 => "waiting",
            8 => "exited",
            _ => "?",
        };
        let priority = mem.r32(thread + 0x2D0);
        let waiting_on = mem.r32(thread + 0x2DC);
        let trace: Vec<String> =
            stack_trace(mem, mem.r32(thread + 4)).iter().map(|a| format!("{a:08x}")).collect();
        let _ = writeln!(out, "    {thread:08x} {state:<8} priority {priority:<2} queue {waiting_on:08x}  stack: {}", trace.join(" < "));
        thread = mem.r32(thread + 0x2FC);
    }
}

pub fn dump_cpu(cpu: &Cpu) {
    let mut text = String::new();
    write_cpu(&mut text, cpu);
    let _ = std::io::Write::write_all(&mut std::io::stderr(), text.as_bytes());
}

/// [`dump_cpu`], as text: the registers, the guest call stack and the guest's threads.
pub fn write_cpu(out: &mut String, cpu: &Cpu) {
    let _ = writeln!(out, "  lr {:08x}  ctr {:08x}  msr {:08x}  cr {:08x}", cpu.lr, cpu.ctr, cpu.msr, cpu.get_cr());
    for row in 0..8 {
        let regs: Vec<String> =
            (0..4).map(|i| format!("r{:<2} {:08x}", row * 4 + i, cpu.r[row * 4 + i])).collect();
        let _ = writeln!(out, "  {}", regs.join("  "));
    }
    let trace: Vec<String> = guest_backtrace(cpu).iter().map(|a| format!("{a:08x}")).collect();
    let _ = writeln!(out, "  guest call stack: {}", trace.join(" < "));
    write_threads(out, cpu.mem);
}

/// Reports a crash caused by a guest access outside the console's memory (the address space
/// faults there by design): the guest address and the guest state of the faulting thread. The
/// process still dies as before. (Linux: the crash report's own fault handler, `crash::fault`,
/// names the guest address and keeps the thread's guest state; nothing more is said here.)
pub fn install_crash_report(mem: Mem) {
    #[cfg(any(windows, unix))]
    crash::install(mem);
    #[cfg(not(any(windows, unix)))]
    let _ = mem;
}

/// The words for the log that a bad memory access at the host address `address` was the guest's,
/// if it lies in the guest's address space, with the guest state `cpu` of the faulting thread
/// (which must be standing still). For the crash report's thread (see `crash`).
#[cfg(unix)]
pub(crate) fn guest_fault(address: usize, write: Option<bool>, cpu: Option<&Cpu>) -> Option<String> {
    crash::guest_fault(address, write, cpu)
}

#[cfg(unix)]
mod crash {
    use super::write_cpu;
    use sb4_runtime::{Cpu, Mem};
    use std::sync::OnceLock;

    static MEM: OnceLock<Mem> = OnceLock::new();

    pub fn install(mem: Mem) {
        let _ = MEM.set(mem);
    }

    pub fn guest_fault(address: usize, write: Option<bool>, cpu: Option<&Cpu>) -> Option<String> {
        let phys = MEM.get().and_then(|m| m.physical_of(address))?;
        let kind = match write {
            Some(true) => "write to",
            Some(false) => "read of",
            None => "access to",
        };
        let mut text = format!("[crash] guest {kind} physical {phys:#010x}, outside the console's memory\n");
        if let Some(cpu) = cpu {
            write_cpu(&mut text, cpu);
        }
        Some(text)
    }
}

#[cfg(windows)]
mod crash {
    use super::dump_cpu;
    use crate::sched::with_current_cpu;
    use core::ffi::c_void;
    use sb4_runtime::Mem;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[repr(C)]
    struct ExceptionRecord {
        code: u32,
        flags: u32,
        next: *mut ExceptionRecord,
        address: *mut c_void,
        parameter_count: u32,
        information: [usize; 15],
    }

    #[repr(C)]
    struct ExceptionPointers {
        record: *mut ExceptionRecord,
        context: *mut c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AddVectoredExceptionHandler(first: u32, handler: unsafe extern "system" fn(*mut ExceptionPointers) -> i32) -> *mut c_void;
    }

    const ACCESS_VIOLATION: u32 = 0xC000_0005;
    const CONTINUE_SEARCH: i32 = 0;

    static MEM: OnceLock<Mem> = OnceLock::new();
    static REPORTED: AtomicBool = AtomicBool::new(false);

    pub fn install(mem: Mem) {
        if MEM.set(mem).is_ok() {
            unsafe { AddVectoredExceptionHandler(1, handler) };
        }
    }

    unsafe extern "system" fn handler(info: *mut ExceptionPointers) -> i32 {
        let record = unsafe { &*(*info).record };
        if record.code != ACCESS_VIOLATION || record.parameter_count < 2 {
            return CONTINUE_SEARCH;
        }
        let Some(phys) = MEM.get().and_then(|m| m.physical_of(record.information[1])) else {
            return CONTINUE_SEARCH;
        };
        if !REPORTED.swap(true, Ordering::AcqRel) {
            let kind = if record.information[0] == 1 { "write to" } else { "read of" };
            eprintln!(
                "[crash] guest {kind} physical {phys:#010x}, outside the console's memory (host code at {:p})",
                record.address
            );
            with_current_cpu(dump_cpu);
        }
        CONTINUE_SEARCH
    }
}
