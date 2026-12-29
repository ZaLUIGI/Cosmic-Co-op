//! Guest CPU state and the instruction helpers generated code calls.
//!
//! Simple instructions are emitted inline by the recompiler as plain expressions on these fields.
//! Anything with flags, carries, quantization or side effects goes through a method here so its
//! semantics live in one tested place.

use crate::mem::Mem;
use crate::ps::{self, Ps};
use crate::table::{interpreter, lookup_function};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Condition-register field bits.
pub const CR_LT: u8 = 8;
pub const CR_GT: u8 = 4;
pub const CR_EQ: u8 = 2;
pub const CR_SO: u8 = 1;

/// MSR external-interrupt enable.
pub const MSR_EE: u32 = 0x8000;

/// Time base ticks per second: bus clock (243 MHz) / 4.
pub const TIMEBASE_HZ: u64 = 60_750_000;

/// Non-zero when some host thread wants running guest code to stop at its next poll point
/// (interrupt pending, reschedule requested).
pub static POLL_REQUEST: AtomicU32 = AtomicU32::new(0);

static POLL_HOOK: OnceLock<fn(&mut Cpu)> = OnceLock::new();
static IDLE_HOOK: OnceLock<fn(&mut Cpu)> = OnceLock::new();
static SPR_HOOK: OnceLock<SprHook> = OnceLock::new();

/// Intercepts special-purpose register access. Called with `Some(value)` for a write and `None`
/// for a read; returns `Some` to handle the access (the value read, or anything for a write) or
/// `None` to fall back to plain storage.
pub type SprHook = fn(&mut Cpu, u32, Option<u32>) -> Option<u32>;

/// Installs the function run at a poll point when [`POLL_REQUEST`] is set.
pub fn install_poll_hook(hook: fn(&mut Cpu)) {
    if POLL_HOOK.set(hook).is_err() {
        panic!("poll hook installed twice");
    }
}

/// Installs the function run when guest code sits in a loop that only waits for an interrupt.
pub fn install_idle_hook(hook: fn(&mut Cpu)) {
    if IDLE_HOOK.set(hook).is_err() {
        panic!("idle hook installed twice");
    }
}

/// Installs the special-purpose register hook (decrementer, hardware configuration registers).
pub fn install_spr_hook(hook: SprHook) {
    if SPR_HOOK.set(hook).is_err() {
        panic!("SPR hook installed twice");
    }
}

/// Every register of a [`Cpu`], for saving around an interrupt handler.
#[derive(Clone)]
pub struct Registers {
    r: [u32; 32],
    lr: u32,
    ctr: u32,
    cr: [u8; 8],
    xer: u32,
    msr: u32,
    fpscr: u32,
    gqr: [u32; 8],
    f: [Ps; 32],
    reserve: Option<u32>,
}

/// What the time base stood at when the guest's clock began.
static CLOCK_START: AtomicU64 = AtomicU64::new(0);

/// Current value of the 64-bit time base: the guest's clock (see [`crate::clock`]), which stands
/// still while the game is held and runs faster while it is fast-forwarded, counted on from what
/// [`set_time_base`] made it.
pub fn time_base() -> u64 {
    CLOCK_START.load(Ordering::Relaxed).wrapping_add(crate::clock::time_base())
}

/// Sets the time base to `ticks` now. To be called before guest code runs: to a game the time
/// base is the date, and it counts on from what the console's menu left in it.
pub fn set_time_base(ticks: u64) {
    CLOCK_START.store(ticks.wrapping_sub(crate::clock::time_base()), Ordering::Relaxed);
}

#[repr(C)]
pub struct Cpu {
    pub r: [u32; 32],
    pub lr: u32,
    pub ctr: u32,
    /// The eight CR fields, four bits each: LT=8, GT=4, EQ=2, SO=1.
    pub cr: [u8; 8],
    /// XER summary overflow, overflow, and carry, each 0 or 1.
    pub so: u8,
    pub ov: u8,
    pub ca: u8,
    /// XER byte count used by `lswx`/`stswx`.
    pub xer_count: u8,
    pub msr: u32,
    pub fpscr: u32,
    pub gqr: [u32; 8],
    pub f: [Ps; 32],
    pub mem: Mem,
    /// Address reserved by `lwarx`, if any.
    pub reserve: Option<u32>,
    /// Every other special-purpose register, by number.
    pub spr: Box<[u32; 1024]>,
    /// Free for the runtime: identifies the guest thread this context belongs to.
    pub thread: usize,
}

impl Cpu {
    pub fn new(mem: Mem) -> Box<Cpu> {
        Box::new(Cpu {
            r: [0; 32],
            lr: 0,
            ctr: 0,
            cr: [0; 8],
            so: 0,
            ov: 0,
            ca: 0,
            xer_count: 0,
            msr: 0x2000, // FP available
            fpscr: 0,
            gqr: [0; 8],
            f: [Ps::default(); 32],
            mem,
            reserve: None,
            spr: Box::new([0; 1024]),
            thread: 0,
        })
    }

    /// Copies out every register.
    pub fn save_registers(&self) -> Registers {
        Registers {
            r: self.r,
            lr: self.lr,
            ctr: self.ctr,
            cr: self.cr,
            xer: self.get_xer(),
            msr: self.msr,
            fpscr: self.fpscr,
            gqr: self.gqr,
            f: self.f,
            reserve: self.reserve,
        }
    }

    /// Puts back registers taken with [`Cpu::save_registers`].
    pub fn restore_registers(&mut self, saved: &Registers) {
        self.r = saved.r;
        self.lr = saved.lr;
        self.ctr = saved.ctr;
        self.cr = saved.cr;
        self.set_xer(saved.xer);
        self.msr = saved.msr;
        self.fpscr = saved.fpscr;
        self.gqr = saved.gqr;
        self.f = saved.f;
        self.reserve = saved.reserve;
    }

    // ---- condition register -------------------------------------------------------------

    /// Signed compare as a CR field.
    #[inline(always)]
    pub fn cmps(&self, a: i32, b: i32) -> u8 {
        (if a < b { CR_LT } else if a > b { CR_GT } else { CR_EQ }) | self.so
    }
    /// Unsigned compare as a CR field.
    #[inline(always)]
    pub fn cmpu(&self, a: u32, b: u32) -> u8 {
        (if a < b { CR_LT } else if a > b { CR_GT } else { CR_EQ }) | self.so
    }
    /// Record-form update of CR0 from an integer result.
    #[inline(always)]
    pub fn cr0(&mut self, v: u32) {
        self.cr[0] = self.cmps(v as i32, 0);
    }
    /// Record-form update of CR1 from the FPSCR exception summary bits.
    #[inline(always)]
    pub fn cr1_fp(&mut self) {
        self.cr[1] = (self.fpscr >> 28) as u8;
    }
    /// Reads CR bit `i` (0 = CR0[LT] … 31 = CR7[SO]).
    #[inline(always)]
    pub fn crb(&self, i: usize) -> bool {
        self.cr[i >> 2] & (8 >> (i & 3)) != 0
    }
    #[inline(always)]
    pub fn set_crb(&mut self, i: usize, v: bool) {
        let mask = 8u8 >> (i & 3);
        if v {
            self.cr[i >> 2] |= mask;
        } else {
            self.cr[i >> 2] &= !mask;
        }
    }
    /// The whole CR as a 32-bit value (CR0 in the top nibble).
    pub fn get_cr(&self) -> u32 {
        self.cr.iter().fold(0u32, |acc, &f| acc << 4 | f as u32)
    }
    pub fn set_cr(&mut self, v: u32) {
        for i in 0..8 {
            self.cr[i] = (v >> (28 - 4 * i)) as u8 & 0xF;
        }
    }
    /// `mtcrf`: replaces the CR fields selected by the 8-bit mask.
    pub fn mtcrf(&mut self, mask: u32, v: u32) {
        for i in 0..8 {
            if mask & (0x80 >> i) != 0 {
                self.cr[i] = (v >> (28 - 4 * i)) as u8 & 0xF;
            }
        }
    }

    // ---- XER ----------------------------------------------------------------------------

    pub fn get_xer(&self) -> u32 {
        (self.so as u32) << 31 | (self.ov as u32) << 30 | (self.ca as u32) << 29 | self.xer_count as u32
    }
    pub fn set_xer(&mut self, v: u32) {
        self.so = (v >> 31) as u8 & 1;
        self.ov = (v >> 30) as u8 & 1;
        self.ca = (v >> 29) as u8 & 1;
        self.xer_count = (v & 0x7F) as u8;
    }
    /// `mcrxr`: moves XER[SO, OV, CA] into a CR field and clears them.
    pub fn mcrxr(&mut self, field: usize) {
        self.cr[field] = self.so << 3 | self.ov << 2 | self.ca << 1;
        self.so = 0;
        self.ov = 0;
        self.ca = 0;
    }
    /// Overflow-enabled arithmetic: records whether the last result overflowed.
    #[inline(always)]
    pub fn set_ov(&mut self, overflow: bool) {
        self.ov = overflow as u8;
        self.so |= overflow as u8;
    }
    /// Whether `a + b` (with a carry in or not) that came to `r` overflowed as signed numbers:
    /// the two had the same sign and the result has the other. Subtractions are additions of
    /// the complement (`b - a` is `!a + b + 1`).
    #[inline(always)]
    pub fn add_overflowed(a: u32, b: u32, r: u32) -> bool {
        (a ^ r) & (b ^ r) & 0x8000_0000 != 0
    }
    /// Whether `mullw a, b` overflowed: the product does not fit in 32 bits signed.
    #[inline(always)]
    pub fn mullw_overflowed(a: u32, b: u32) -> bool {
        (a as i32).checked_mul(b as i32).is_none()
    }
    /// Whether `divw a, b` overflowed: a division by zero, or the most negative number by -1.
    #[inline(always)]
    pub fn divw_overflowed(a: u32, b: u32) -> bool {
        b == 0 || (a == 0x8000_0000 && b == u32::MAX)
    }

    // ---- carrying arithmetic ------------------------------------------------------------

    /// `a + b`, setting CA.
    #[inline(always)]
    pub fn addc(&mut self, a: u32, b: u32) -> u32 {
        let (r, c) = a.overflowing_add(b);
        self.ca = c as u8;
        r
    }
    /// `a + b + CA`, setting CA.
    #[inline(always)]
    pub fn adde(&mut self, a: u32, b: u32) -> u32 {
        let (r1, c1) = a.overflowing_add(b);
        let (r2, c2) = r1.overflowing_add(self.ca as u32);
        self.ca = (c1 | c2) as u8;
        r2
    }
    /// `b - a`, setting CA (set when there is no borrow).
    #[inline(always)]
    pub fn subfc(&mut self, a: u32, b: u32) -> u32 {
        self.ca = (b >= a) as u8;
        b.wrapping_sub(a)
    }

    // ---- shifts -------------------------------------------------------------------------

    #[inline(always)]
    pub fn slw(v: u32, n: u32) -> u32 {
        if n & 0x20 != 0 { 0 } else { v << (n & 31) }
    }
    #[inline(always)]
    pub fn srw(v: u32, n: u32) -> u32 {
        if n & 0x20 != 0 { 0 } else { v >> (n & 31) }
    }
    /// Arithmetic shift right by a register amount, setting CA.
    #[inline(always)]
    pub fn sraw(&mut self, v: u32, n: u32) -> u32 {
        if n & 0x20 != 0 {
            let r = ((v as i32) >> 31) as u32;
            self.ca = (r & 1) as u8;
            r
        } else {
            self.srawi(v, n & 31)
        }
    }
    /// Arithmetic shift right by 0–31, setting CA when a negative value loses one bits.
    #[inline(always)]
    pub fn srawi(&mut self, v: u32, n: u32) -> u32 {
        let lost = n != 0 && (v << (32 - n)) != 0;
        self.ca = ((v as i32) < 0 && lost) as u8;
        ((v as i32) >> n) as u32
    }

    // ---- division -----------------------------------------------------------------------

    #[inline(always)]
    pub fn divw(a: u32, b: u32) -> u32 {
        let (a, b) = (a as i32, b as i32);
        if b == 0 || (a == i32::MIN && b == -1) {
            if a < 0 { u32::MAX } else { 0 }
        } else {
            (a / b) as u32
        }
    }
    #[inline(always)]
    pub fn divwu(a: u32, b: u32) -> u32 {
        if b == 0 { 0 } else { a / b }
    }

    // ---- multi-word and string loads/stores ---------------------------------------------

    pub fn lmw(&mut self, first: usize, ea: u32) {
        for (i, reg) in (first..32).enumerate() {
            self.r[reg] = self.mem.r32(ea.wrapping_add(4 * i as u32));
        }
    }
    pub fn stmw(&mut self, first: usize, ea: u32) {
        for (i, reg) in (first..32).enumerate() {
            self.mem.w32(ea.wrapping_add(4 * i as u32), self.r[reg]);
        }
    }
    /// `lswi`/`lswx`: loads `n` bytes into successive registers, most significant byte first.
    pub fn lsw(&mut self, first: usize, ea: u32, n: u32) {
        let mut reg = first;
        for i in 0..n {
            if i % 4 == 0 {
                self.r[reg] = 0;
            }
            let byte = self.mem.r8(ea.wrapping_add(i)) as u32;
            self.r[reg] |= byte << (24 - 8 * (i % 4));
            if i % 4 == 3 {
                reg = (reg + 1) & 31;
            }
        }
    }
    /// `stswi`/`stswx`: stores `n` bytes from successive registers.
    pub fn stsw(&mut self, first: usize, ea: u32, n: u32) {
        let mut reg = first;
        for i in 0..n {
            self.mem.w8(ea.wrapping_add(i), (self.r[reg] >> (24 - 8 * (i % 4))) as u8);
            if i % 4 == 3 {
                reg = (reg + 1) & 31;
            }
        }
    }
    /// `stwcx.`: this model never loses a reservation, so the store always succeeds.
    pub fn stwcx(&mut self, ea: u32, v: u32) {
        self.mem.w32(ea, v);
        self.reserve = None;
        self.cr[0] = CR_EQ | self.so;
    }

    // ---- quantized paired-single loads and stores ---------------------------------------

    /// `psq_l*`: loads one value (`w`) or a pair using the format in GQR `i`.
    #[inline(always)]
    pub fn psq_load(&mut self, ea: u32, w: bool, i: usize) -> Ps {
        let gqr = self.gqr[i];
        if (gqr >> 16) & 7 == 0 {
            let a = self.mem.rf32(ea) as f64;
            let b = if w { 1.0 } else { self.mem.rf32(ea.wrapping_add(4)) as f64 };
            return Ps(a, b);
        }
        self.psq_load_quantized(ea, w, gqr)
    }

    #[cold]
    fn psq_load_quantized(&mut self, ea: u32, w: bool, gqr: u32) -> Ps {
        let factor = ps::dequantize_factor(gqr >> 24);
        let m = self.mem;
        let read = |index: u32| -> f64 {
            let raw = match (gqr >> 16) & 7 {
                4 => m.r8(ea.wrapping_add(index)) as f32,
                5 => m.r16(ea.wrapping_add(index * 2)) as f32,
                6 => m.r8(ea.wrapping_add(index)) as i8 as f32,
                7 => m.r16(ea.wrapping_add(index * 2)) as i16 as f32,
                _ => return m.rf32(ea.wrapping_add(index * 4)) as f64,
            };
            (raw * factor) as f64
        };
        Ps(read(0), if w { 1.0 } else { read(1) })
    }

    /// `psq_st*`: stores one value (`w`) or a pair using the format in GQR `i`.
    #[inline(always)]
    pub fn psq_store(&mut self, ea: u32, v: Ps, w: bool, i: usize) {
        let gqr = self.gqr[i];
        if gqr & 7 == 0 {
            self.mem.wf32(ea, v.0 as f32);
            if !w {
                self.mem.wf32(ea.wrapping_add(4), v.1 as f32);
            }
            return;
        }
        self.psq_store_quantized(ea, v, w, gqr)
    }

    #[cold]
    fn psq_store_quantized(&mut self, ea: u32, v: Ps, w: bool, gqr: u32) {
        // Storing multiplies by 2^scale: the inverse of the load factor.
        let factor = 1.0 / ps::dequantize_factor(gqr >> 8);
        let m = self.mem;
        let write = |index: u32, value: f64| {
            let scaled = value as f32 * factor;
            match gqr & 7 {
                4 => m.w8(ea.wrapping_add(index), scaled.clamp(0.0, 255.0) as u8),
                5 => m.w16(ea.wrapping_add(index * 2), scaled.clamp(0.0, 65535.0) as u16),
                6 => m.w8(ea.wrapping_add(index), scaled.clamp(-128.0, 127.0) as i8 as u8),
                7 => m.w16(ea.wrapping_add(index * 2), scaled.clamp(-32768.0, 32767.0) as i16 as u16),
                _ => m.wf32(ea.wrapping_add(index * 4), value as f32),
            }
        };
        write(0, v.0);
        if !w {
            write(1, v.1);
        }
    }

    // ---- FPSCR --------------------------------------------------------------------------

    /// `mtfsf`: replaces the FPSCR fields selected by the 8-bit mask.
    pub fn mtfsf(&mut self, mask: u32, v: u32) {
        for i in 0..8 {
            if mask & (0x80 >> i) != 0 {
                let field = 0xFu32 << (28 - 4 * i);
                self.fpscr = (self.fpscr & !field) | (v & field);
            }
        }
    }
    pub fn mtfsfi(&mut self, field: usize, imm: u32) {
        let shift = 28 - 4 * field as u32;
        self.fpscr = (self.fpscr & !(0xF << shift)) | (imm << shift);
    }
    pub fn mtfsb(&mut self, bit: usize, set: bool) {
        let mask = 0x8000_0000u32 >> bit;
        if set {
            self.fpscr |= mask;
        } else {
            self.fpscr &= !mask;
        }
    }
    /// `mcrfs`: copies an FPSCR field to a CR field.
    pub fn mcrfs(&mut self, cr_field: usize, fpscr_field: usize) {
        self.cr[cr_field] = (self.fpscr >> (28 - 4 * fpscr_field as u32)) as u8 & 0xF;
    }

    // ---- special-purpose registers ------------------------------------------------------

    pub fn mfspr(&mut self, n: u32) -> u32 {
        if let Some(value) = SPR_HOOK.get().and_then(|hook| hook(self, n, None)) {
            return value;
        }
        match n {
            1 => self.get_xer(),
            8 => self.lr,
            9 => self.ctr,
            268 => time_base() as u32,
            269 => (time_base() >> 32) as u32,
            912..=919 => self.gqr[(n - 912) as usize],
            _ => self.spr[(n & 1023) as usize],
        }
    }
    pub fn mtspr(&mut self, n: u32, v: u32) {
        if SPR_HOOK.get().and_then(|hook| hook(self, n, Some(v))).is_some() {
            return;
        }
        match n {
            1 => self.set_xer(v),
            8 => self.lr = v,
            9 => self.ctr = v,
            912..=919 => self.gqr[(n - 912) as usize] = v,
            _ => self.spr[(n & 1023) as usize] = v,
        }
    }
    /// `mftb`: 268 reads the lower half of the time base, 269 the upper.
    pub fn mftb(&mut self, n: u32) -> u32 {
        if n == 269 { (time_base() >> 32) as u32 } else { time_base() as u32 }
    }
    /// `mtmsr`. Re-enabling interrupts is a poll point so a pending one is taken promptly.
    #[inline(always)]
    pub fn set_msr(&mut self, v: u32) {
        let enabling = v & MSR_EE != 0 && self.msr & MSR_EE == 0;
        self.msr = v;
        if enabling {
            self.poll();
        }
    }

    // ---- control ------------------------------------------------------------------------

    /// Calls the recompiled function at a guest address (`bctrl`, `blrl`, virtual calls).
    #[inline]
    pub fn call_indirect(&mut self, addr: u32) {
        match lookup_function(addr) {
            Some(f) => f(self),
            None => self.not_recompiled(addr),
        }
    }

    /// A call to code that was not recompiled: a mod's, run by the interpreter if there is one.
    #[cold]
    #[inline(never)]
    fn not_recompiled(&mut self, addr: u32) {
        match interpreter() {
            Some(interpreter) => (interpreter.run)(self, addr),
            None => self.unknown_function(addr),
        }
    }

    /// `icbi`: tells the interpreter, if there is one, that code at `ea` may have changed.
    #[inline]
    pub fn icbi(&mut self, ea: u32) {
        if let Some(interpreter) = interpreter() {
            (interpreter.icbi)(self, ea);
        }
    }

    /// Poll point, emitted on loop back-edges: lets the runtime deliver interrupts and switch
    /// guest threads even inside a loop that makes no calls.
    #[inline(always)]
    pub fn poll(&mut self) {
        if POLL_REQUEST.load(Ordering::Relaxed) != 0 {
            self.poll_slow();
        }
    }

    #[cold]
    #[inline(never)]
    fn poll_slow(&mut self) {
        if let Some(hook) = POLL_HOOK.get() {
            hook(self);
        }
    }

    /// Emitted in place of a poll on a loop that only waits for an interrupt (the scheduler's
    /// idle spin): lets the runtime block the host thread until there is one to deliver.
    #[inline(never)]
    pub fn idle(&mut self) {
        match IDLE_HOOK.get() {
            Some(hook) => hook(self),
            None => self.poll(),
        }
    }

    /// `tw`/`twi`: traps if any selected comparison holds.
    #[inline(always)]
    pub fn trap_if(&mut self, addr: u32, to: u32, a: u32, b: u32) {
        let (sa, sb) = (a as i32, b as i32);
        if (to & 16 != 0 && sa < sb)
            || (to & 8 != 0 && sa > sb)
            || (to & 4 != 0 && a == b)
            || (to & 2 != 0 && a < b)
            || (to & 1 != 0 && a > b)
        {
            self.trap(addr);
        }
    }

    #[cold]
    #[inline(never)]
    pub fn trap(&mut self, addr: u32) {
        panic!("guest trap instruction at {addr:#010x} (lr {:#010x})", self.lr);
    }

    #[cold]
    #[inline(never)]
    pub fn unknown_function(&mut self, addr: u32) {
        panic!(
            "indirect call or jump to {addr:#010x}, which is not a known function (lr {:#010x}, r1 {:#010x})",
            self.lr, self.r[1]
        );
    }

    #[cold]
    #[inline(never)]
    pub fn illegal(&mut self, addr: u32, code: u32) {
        panic!("guest executed an undecodable word {code:#010x} at {addr:#010x} (lr {:#010x})", self.lr);
    }

    #[cold]
    #[inline(never)]
    pub fn unimplemented(&mut self, addr: u32, what: &str) {
        panic!("guest instruction `{what}` at {addr:#010x} is not implemented (lr {:#010x})", self.lr);
    }

    /// `sc`: system call. The OS installs its own handler for it, and that handler only
    /// synchronizes the instruction cache and returns, so there is nothing to do here.
    #[inline(always)]
    pub fn syscall(&mut self, _addr: u32) {}

    /// `rfi`: jump to the address in SRR0 with the machine state in SRR1.
    ///
    /// Outside interrupt handling (which the runtime replaces), the OS uses this only as a jump:
    /// to enter a routine in real-address mode, and for that routine to return to its caller.
    /// The return form targets the link register, so it becomes a plain return; anything else is
    /// a call whose return also returns from here.
    #[inline(never)]
    pub fn rfi(&mut self, _addr: u32) {
        const SRR0: usize = 26;
        const SRR1: usize = 27;
        let target = self.spr[SRR0];
        self.set_msr(self.spr[SRR1] | 0x2000);
        // Real-mode targets are physical addresses of code that lives in the cached window.
        let target = if target < 0x8000_0000 { target | 0x8000_0000 } else { target };
        if target != self.lr | 0x8000_0000 {
            self.call_indirect(target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu() -> Box<Cpu> {
        Cpu::new(Mem::new())
    }

    #[test]
    fn signed_overflow_is_told_from_the_operands_and_the_result() {
        let add = |a: u32, b: u32| Cpu::add_overflowed(a, b, a.wrapping_add(b));
        assert!(add(0x7FFF_FFFF, 1) && add(0x8000_0000, 0xFFFF_FFFF));
        assert!(!add(0xFFFF_FFFF, 1) && !add(5, 0xFFFF_FFFB) && !add(0x7FFF_FFFF, 0x8000_0000));
        // With a carry in: MAX + 0 + 1 overflows, -1 + MIN + 1 does not.
        assert!(Cpu::add_overflowed(0x7FFF_FFFF, 0, 0x8000_0000));
        assert!(!Cpu::add_overflowed(0xFFFF_FFFF, 0x8000_0000, 0x8000_0000));
        // subf: b - a as !a + b + 1. MIN - 1 overflows; 0 - MIN does too; 0 - 1 does not.
        let subf = |a: u32, b: u32| Cpu::add_overflowed(!a, b, b.wrapping_sub(a));
        assert!(subf(1, 0x8000_0000) && subf(0x8000_0000, 0) && !subf(1, 0));
        assert!(Cpu::mullw_overflowed(0x1_0000, 0x1_0000) && !Cpu::mullw_overflowed(0xFFFF_FFFF, 0x8000_0001));
        assert!(Cpu::mullw_overflowed(0x8000_0000, 0xFFFF_FFFF));
        assert!(Cpu::divw_overflowed(1, 0) && Cpu::divw_overflowed(0x8000_0000, u32::MAX) && !Cpu::divw_overflowed(7, u32::MAX));
        // OV follows each result; SO stays once set.
        let mut c = cpu();
        c.set_ov(true);
        c.set_ov(false);
        assert_eq!((c.ov, c.so), (0, 1));
    }

    #[test]
    fn compares() {
        let mut c = cpu();
        assert_eq!(c.cmps(-1, 0), CR_LT);
        assert_eq!(c.cmpu(0xFFFF_FFFF, 0), CR_GT);
        assert_eq!(c.cmps(5, 5), CR_EQ);
        c.so = 1;
        assert_eq!(c.cmps(5, 5), CR_EQ | CR_SO);
        c.so = 0;
        c.cr0(0x8000_0000);
        assert_eq!(c.cr[0], CR_LT);
    }

    #[test]
    fn cr_bits_and_whole_register() {
        let mut c = cpu();
        c.set_cr(0x8421_0000);
        assert_eq!(&c.cr[..4], &[8, 4, 2, 1]);
        assert!(c.crb(0) && c.crb(5) && c.crb(10) && c.crb(15));
        assert!(!c.crb(1));
        c.set_crb(31, true);
        assert_eq!(c.get_cr(), 0x8421_0001);
        c.mtcrf(0x80, 0x2FFF_FFFF);
        assert_eq!(c.get_cr(), 0x2421_0001);
    }

    #[test]
    fn carries() {
        let mut c = cpu();
        assert_eq!(c.addc(0xFFFF_FFFF, 1), 0);
        assert_eq!(c.ca, 1);
        assert_eq!(c.adde(1, 1), 3);
        assert_eq!(c.ca, 0);
        // subfc computes b - a; CA means "no borrow".
        assert_eq!(c.subfc(1, 5), 4);
        assert_eq!(c.ca, 1);
        assert_eq!(c.subfc(5, 1), 0xFFFF_FFFC);
        assert_eq!(c.ca, 0);
        // 64-bit subtraction 0x1_0000_0000 - 1 via subfc/subfe.
        let lo = c.subfc(1, 0);
        let hi = c.adde(!0u32, 1); // subfe a=0, b=1
        assert_eq!((hi, lo), (0, 0xFFFF_FFFF));
    }

    #[test]
    fn shifts() {
        let mut c = cpu();
        assert_eq!(Cpu::slw(1, 31), 0x8000_0000);
        assert_eq!(Cpu::slw(1, 32), 0);
        assert_eq!(Cpu::srw(0x8000_0000, 31), 1);
        assert_eq!(Cpu::srw(0x8000_0000, 63), 0);
        assert_eq!(c.srawi(0xFFFF_FFF1, 2), 0xFFFF_FFFC);
        assert_eq!(c.ca, 1, "negative value lost one bits");
        assert_eq!(c.srawi(0xFFFF_FFF0, 2), 0xFFFF_FFFC);
        assert_eq!(c.ca, 0);
        assert_eq!(c.srawi(0x7FFF_FFFF, 4), 0x07FF_FFFF);
        assert_eq!(c.ca, 0);
        assert_eq!(c.sraw(0x8000_0000, 40), 0xFFFF_FFFF);
        assert_eq!(c.ca, 1);
        assert_eq!(c.sraw(5, 0), 5);
        assert_eq!(c.ca, 0);
    }

    #[test]
    fn division_edge_cases() {
        assert_eq!(Cpu::divw(7, 0), 0);
        assert_eq!(Cpu::divw(-7i32 as u32, 0), u32::MAX);
        assert_eq!(Cpu::divw(i32::MIN as u32, -1i32 as u32), u32::MAX);
        assert_eq!(Cpu::divw(-7i32 as u32, 2), -3i32 as u32);
        assert_eq!(Cpu::divwu(7, 0), 0);
        assert_eq!(Cpu::divwu(0xFFFF_FFFE, 2), 0x7FFF_FFFF);
    }

    #[test]
    fn multiple_and_string_words() {
        let mut c = cpu();
        for i in 29..32 {
            c.r[i] = 0x1000 + i as u32;
        }
        c.stmw(29, 0x8000_0100);
        c.r[29..32].fill(0);
        c.lmw(29, 0x8000_0100);
        assert_eq!(&c.r[29..32], &[0x101D, 0x101E, 0x101F]);

        c.mem.write_bytes(0x8000_0200, &[1, 2, 3, 4, 5, 6]);
        c.lsw(3, 0x8000_0200, 6);
        assert_eq!((c.r[3], c.r[4]), (0x0102_0304, 0x0506_0000));
        c.stsw(3, 0x8000_0210, 6);
        assert_eq!(c.mem.read_bytes(0x8000_0210, 6), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn quantized_loads_and_stores() {
        let mut c = cpu();
        // GQR1: load u8 scaled by 2^-4, store s16 scaled by 2^8.
        c.gqr[1] = (4 << 16) | (4 << 24) | 7 | (8 << 8);
        c.mem.write_bytes(0x8000_0300, &[32, 48]);
        assert_eq!(c.psq_load(0x8000_0300, false, 1), Ps(2.0, 3.0));
        assert_eq!(c.psq_load(0x8000_0300, true, 1), Ps(2.0, 1.0));
        c.psq_store(0x8000_0310, Ps(1.5, -200.0), false, 1);
        assert_eq!(c.mem.r16(0x8000_0310) as i16, 384);
        assert_eq!(c.mem.r16(0x8000_0312) as i16, -32768, "saturates");
        // GQR0 = 0: plain floats.
        c.psq_store(0x8000_0320, Ps(1.25, 2.5), false, 0);
        assert_eq!(c.psq_load(0x8000_0320, false, 0), Ps(1.25, 2.5));
        c.psq_store(0x8000_0330, Ps(9.0, 7.0), true, 0);
        assert_eq!(c.mem.r32(0x8000_0334), 0, "w=1 stores only the first value");
    }

    #[test]
    fn spr_access() {
        let mut c = cpu();
        c.mtspr(8, 0x1234);
        c.mtspr(9, 0x5678);
        c.mtspr(914, 0x0007_0007);
        c.mtspr(1008, 0xABCD);
        assert_eq!((c.lr, c.ctr, c.gqr[2]), (0x1234, 0x5678, 0x0007_0007));
        assert_eq!(c.mfspr(1008), 0xABCD);
        c.set_xer(0xA000_0005);
        assert_eq!((c.so, c.ov, c.ca, c.xer_count), (1, 0, 1, 5));
        assert_eq!(c.mfspr(1), 0xA000_0005);
    }

    #[test]
    fn fpscr_fields() {
        let mut c = cpu();
        c.mtfsf(0x01, 0x0000_0003);
        assert_eq!(c.fpscr & 3, 3);
        c.mtfsfi(7, 1);
        assert_eq!(c.fpscr & 0xF, 1);
        c.mtfsb(31, false);
        assert_eq!(c.fpscr & 1, 0);
        c.mtfsb(0, true);
        c.cr1_fp();
        assert_eq!(c.cr[1], 8);
    }
}
