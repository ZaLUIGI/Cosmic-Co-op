//! Runs guest code from memory: the code mods change or add, which was not recompiled.
//!
//! A mod made for the console changes the game's code where it lies in memory: it writes
//! instructions over the game's (Riivolution's `<memory>`), puts code of its own somewhere free
//! and points the game at it, or loads code as the game runs and writes branches to it. The
//! recompiled game does not run what is in memory, so a function whose code was written over is
//! run from memory instead, by this interpreter, and so is any code that is not a recompiled
//! function at all ([`sb4_runtime::Interpreter`]).
//!
//! It runs each instruction as the recompiled code does (`sb4_recomp::codegen`), down to which
//! helpers of the runtime it calls, so that the two agree wherever they meet. Calls are made as
//! the recompiled code makes them: a call is a call on the host (`bl` runs the callee and goes
//! on after it), a return (`blr`) ends the call it is in, and a branch to another function is
//! that function run in place of the rest of this one. A recompiled function whose code is the
//! game's own still runs as recompiled: the interpreter calls it.
#![forbid(unsafe_code)]

use sb4_ppc::{Ins, Op, spr};
use sb4_runtime::{Cpu, GuestFn, Interpreter, Mem, Ps, lookup_function, ps};
use std::collections::BTreeSet;
use std::sync::OnceLock;

/// What the interpreter knows of the game's program: the recompiled code's table of it.
pub struct Program {
    /// Every recompiled function by its address, in address order.
    pub functions: &'static [(u32, GuestFn)],
    /// Where each function's code is: from, up to, and its place in `functions`, by where it
    /// starts.
    pub code: &'static [(u32, u32, u32)],
    /// Calls after which the recompiled code returns.
    pub noreturn: &'static [u32],
    /// Branches of loops that only wait for an interrupt.
    pub idle: &'static [u32],
    /// The program's code as it was loaded, before any mod: where each text section starts and
    /// its bytes.
    pub text: Vec<(u32, Vec<u8>)>,
}

static PROGRAM: OnceLock<Program> = OnceLock::new();

/// Installs the interpreter for `program`, and has every function whose code in `mem` is not
/// the program's own run from memory. The functions that are, in address order.
pub fn install(mem: Mem, program: Program) -> Vec<u32> {
    let program = PROGRAM.get_or_init(|| program);
    let mut changed = BTreeSet::new();
    for (start, bytes) in &program.text {
        let Some(now) = mem.bytes(*start, bytes.len() as u32) else { continue };
        for (i, (old, new)) in bytes.chunks_exact(4).zip(now.chunks_exact(4)).enumerate() {
            if old != new {
                changed.extend(mark(program, start + 4 * i as u32));
            }
        }
    }
    sb4_runtime::install_interpreter(Interpreter { run, icbi });
    changed.into_iter().map(|i| program.functions[i].0).collect()
}

/// Has every function whose code takes in `addr` run from memory: the places in the table of
/// those that were not already.
fn mark(program: &Program, addr: u32) -> Vec<usize> {
    // The ranges start in order, but one may hold another (a shared end of two functions):
    // every range that starts at or before `addr` is looked at.
    let before = program.code.partition_point(|&(start, _, _)| start <= addr);
    let mut out = Vec::new();
    for &(_, end, i) in &program.code[..before] {
        if addr < end && !sb4_runtime::patched(i as usize) {
            sb4_runtime::mark_patched(i as usize);
            out.push(i as usize);
        }
    }
    out
}

/// `icbi`: code in the cache block at `ea` may have changed (a mod's loader writes branches into
/// the game's code as it runs, and then tells the cache). The functions it changed are run from
/// memory from then on.
fn icbi(c: &mut Cpu, ea: u32) {
    let Some(program) = PROGRAM.get() else { return };
    let block = ea & !31 & 0xBFFF_FFFF;
    for (start, bytes) in &program.text {
        let Some(offset) = block.checked_sub(*start).map(|o| o as usize).filter(|&o| o < bytes.len()) else { continue };
        let len = (bytes.len() - offset).min(32);
        let Some(now) = c.mem.bytes(block, len as u32) else { return };
        for (i, (old, new)) in bytes[offset..offset + len].chunks_exact(4).zip(now.chunks_exact(4)).enumerate() {
            if old != new {
                for i in mark(program, block + 4 * i as u32) {
                    eprintln!("[mods] code at {:#010x} was changed as the game ran: {:#010x} is run from memory from now on", block, program.functions[i].0);
                }
            }
        }
    }
}

/// Whether the recompiled function that starts at `addr` is run from memory.
fn is_patched(program: &Program, addr: u32) -> bool {
    program.functions.binary_search_by_key(&addr, |&(a, _)| a).is_ok_and(sb4_runtime::patched)
}

/// What comes after an instruction.
enum Next {
    /// The one after it.
    On,
    /// The one at this address, in this call.
    At(u32),
    /// Nothing: the call is over.
    Return,
}

/// Runs the code at `entry` as a call, until it returns.
pub fn run(c: &mut Cpu, entry: u32) {
    let program = PROGRAM.get().expect("the interpreter runs only once it is installed");
    let mut pc = entry;
    loop {
        // (What a call to nowhere did before there was an interpreter.)
        if pc & 3 != 0 || !Mem::is_ram(pc, 4) {
            c.unknown_function(pc);
            return;
        }
        let ins = Ins::new(c.mem.r32(pc), pc);
        match step(c, program, &ins) {
            Next::On => pc = pc.wrapping_add(4),
            Next::At(target) => pc = target,
            Next::Return => return,
        }
    }
}

/// A branch to `target` from the branch at `from` that does not come back: to code of this
/// call, or a function run in place of the rest of it.
fn goto(c: &mut Cpu, program: &Program, target: u32, from: u32) -> Next {
    if let Some(f) = lookup_function(target)
        && !is_patched(program, target)
    {
        f(c);
        return Next::Return;
    }
    // A backward branch closes a loop: the runtime may interrupt it there, as it may the
    // recompiled code's; a loop that only waits for an interrupt waits for one.
    if program.idle.binary_search(&from).is_ok() {
        c.idle();
    } else if target <= from {
        c.poll();
    }
    Next::At(target)
}

/// A call to `target` that goes on at `ret` after it.
fn call(c: &mut Cpu, target: u32, ret: u32) -> Next {
    c.lr = ret;
    if target == ret {
        // `bl` to the next instruction: only loads the address into LR.
        return Next::On;
    }
    c.call_indirect(target);
    Next::On
}

/// `bc`, `bclr`, `bcctr`: conditional (or unconditional) branches, returns and indirect jumps.
fn conditional(c: &mut Cpu, program: &Program, ins: &Ins) -> Next {
    let (bo, bi) = (ins.bo(), ins.bi());
    let (addr, ret) = (ins.addr, ins.addr.wrapping_add(4));
    let mut taken = true;
    if bo & 4 == 0 {
        // CTR is decremented whether or not the branch is taken.
        c.ctr = c.ctr.wrapping_sub(1);
        taken &= if bo & 2 != 0 { c.ctr == 0 } else { c.ctr != 0 };
    }
    if bo & 16 == 0 {
        let (field, mask) = ((bi >> 2) as usize, 8u8 >> (bi & 3));
        taken &= (c.cr[field] & mask != 0) == (bo & 8 != 0);
    }
    if !taken {
        return Next::On;
    }
    match (ins.op, ins.lk()) {
        (Op::Bc, false) => goto(c, program, ins.branch_target().unwrap(), addr),
        (Op::Bc, true) => call(c, ins.branch_target().unwrap(), ret),
        (Op::Bclr, false) => Next::Return,
        (Op::Bclr, true) => {
            let target = c.lr;
            c.lr = ret;
            c.call_indirect(target);
            Next::On
        }
        (Op::Bcctr, true) => {
            c.lr = ret;
            c.call_indirect(c.ctr);
            Next::On
        }
        // `bctr`: a switch's jump, or a jump to another function.
        _ => goto(c, program, c.ctr, addr),
    }
}

/// Runs one instruction.
fn step(c: &mut Cpu, program: &Program, ins: &Ins) -> Next {
    use Op::*;
    let (d, a, b, cc) = (ins.d(), ins.a(), ins.b(), ins.c());
    let s = d; // source register for stores and logical ops
    let addr = ins.addr;
    let simm = ins.simm();
    let simm_u = simm as u32;
    let uimm = ins.uimm();

    // Effective addresses.
    let ea_d = if a == 0 { simm_u } else { c.r[a].wrapping_add(simm_u) };
    let ea_x = if a == 0 { c.r[b] } else { c.r[a].wrapping_add(c.r[b]) };
    let psq_disp = ins.psq_disp() as u32;
    let ea_q = if a == 0 { psq_disp } else { c.r[a].wrapping_add(psq_disp) };

    // An overflow-enabled form's operands, from before (the result may overwrite them).
    let (ova, ovb) = (c.r[a], c.r[b]);
    match ins.op {
        Illegal => {
            c.illegal(addr, ins.code);
            return Next::Return;
        }

        // ---- integer arithmetic -------------------------------------------------------
        Add => c.r[d] = c.r[a].wrapping_add(c.r[b]),
        Addc => c.r[d] = c.addc(c.r[a], c.r[b]),
        Adde => c.r[d] = c.adde(c.r[a], c.r[b]),
        Addme => c.r[d] = c.adde(c.r[a], 0xffff_ffff),
        Addze => c.r[d] = c.adde(c.r[a], 0),
        Addi if a == 0 => c.r[d] = simm_u,
        Addi => c.r[d] = c.r[a].wrapping_add(simm_u),
        Addis if a == 0 => c.r[d] = uimm << 16,
        Addis => c.r[d] = c.r[a].wrapping_add(uimm << 16),
        Addic => c.r[d] = c.addc(c.r[a], simm_u),
        AddicRc => {
            c.r[d] = c.addc(c.r[a], simm_u);
            c.cr0(c.r[d]);
        }
        Subf => c.r[d] = c.r[b].wrapping_sub(c.r[a]),
        Subfc => c.r[d] = c.subfc(c.r[a], c.r[b]),
        Subfe => c.r[d] = c.adde(!c.r[a], c.r[b]),
        Subfic => c.r[d] = c.subfc(c.r[a], simm_u),
        Subfme => c.r[d] = c.adde(!c.r[a], 0xffff_ffff),
        Subfze => c.r[d] = c.adde(!c.r[a], 0),
        Neg => c.r[d] = c.r[a].wrapping_neg(),
        Mulli => c.r[d] = c.r[a].wrapping_mul(simm_u),
        Mullw => c.r[d] = c.r[a].wrapping_mul(c.r[b]),
        Mulhw => c.r[d] = ((c.r[a] as i32 as i64 * c.r[b] as i32 as i64) >> 32) as u32,
        Mulhwu => c.r[d] = ((c.r[a] as u64 * c.r[b] as u64) >> 32) as u32,
        Divw => c.r[d] = Cpu::divw(c.r[a], c.r[b]),
        Divwu => c.r[d] = Cpu::divwu(c.r[a], c.r[b]),

        // ---- compare ------------------------------------------------------------------
        Cmpi => c.cr[ins.crfd()] = c.cmps(c.r[a] as i32, simm),
        Cmpli => c.cr[ins.crfd()] = c.cmpu(c.r[a], uimm),
        Cmp => c.cr[ins.crfd()] = c.cmps(c.r[a] as i32, c.r[b] as i32),
        Cmpl => c.cr[ins.crfd()] = c.cmpu(c.r[a], c.r[b]),

        // ---- logical ------------------------------------------------------------------
        And => c.r[a] = c.r[s] & c.r[b],
        Andc => c.r[a] = c.r[s] & !c.r[b],
        Or => c.r[a] = c.r[s] | c.r[b],
        Orc => c.r[a] = c.r[s] | !c.r[b],
        Xor => c.r[a] = c.r[s] ^ c.r[b],
        Nand => c.r[a] = !(c.r[s] & c.r[b]),
        Nor => c.r[a] = !(c.r[s] | c.r[b]),
        Eqv => c.r[a] = !(c.r[s] ^ c.r[b]),
        AndiRc => {
            c.r[a] = c.r[s] & uimm;
            c.cr0(c.r[a]);
        }
        AndisRc => {
            c.r[a] = c.r[s] & (uimm << 16);
            c.cr0(c.r[a]);
        }
        Ori => c.r[a] = c.r[s] | uimm,
        Oris => c.r[a] = c.r[s] | (uimm << 16),
        Xori => c.r[a] = c.r[s] ^ uimm,
        Xoris => c.r[a] = c.r[s] ^ (uimm << 16),
        Cntlzw => c.r[a] = c.r[s].leading_zeros(),
        Extsb => c.r[a] = c.r[s] as i8 as i32 as u32,
        Extsh => c.r[a] = c.r[s] as i16 as i32 as u32,

        // ---- rotate and shift ---------------------------------------------------------
        Rlwinm => c.r[a] = c.r[s].rotate_left(ins.sh()) & ins.rotate_mask(),
        Rlwimi => {
            let mask = ins.rotate_mask();
            c.r[a] = (c.r[s].rotate_left(ins.sh()) & mask) | (c.r[a] & !mask);
        }
        Rlwnm => c.r[a] = c.r[s].rotate_left(c.r[b] & 31) & ins.rotate_mask(),
        Slw => c.r[a] = Cpu::slw(c.r[s], c.r[b]),
        Srw => c.r[a] = Cpu::srw(c.r[s], c.r[b]),
        Sraw => c.r[a] = c.sraw(c.r[s], c.r[b]),
        Srawi => c.r[a] = c.srawi(c.r[s], ins.sh()),

        // ---- branches -----------------------------------------------------------------
        B => {
            let target = ins.branch_target().unwrap();
            if !ins.lk() {
                return goto(c, program, target, addr);
            }
            call(c, target, addr.wrapping_add(4));
            // (Only `bl`: the recompiled code's conditional calls carry on after any callee.)
            return if program.noreturn.binary_search(&target).is_ok() { Next::Return } else { Next::On };
        }
        Bc | Bclr | Bcctr => return conditional(c, program, ins),

        // ---- condition register -------------------------------------------------------
        Crxor if a == b => c.set_crb(d, false),
        Creqv if a == b => c.set_crb(d, true),
        Crand | Crandc | Creqv | Crnand | Crnor | Cror | Crorc | Crxor => {
            let (x, y) = (c.crb(a), c.crb(b));
            let v = match ins.op {
                Crand => x & y,
                Crandc => x & !y,
                Creqv => x == y,
                Crnand => !(x & y),
                Crnor => !(x | y),
                Cror => x | y,
                Crorc => x | !y,
                _ => x ^ y,
            };
            c.set_crb(d, v);
        }
        Mcrf => c.cr[ins.crfd()] = c.cr[ins.crfs()],
        Mcrfs => c.mcrfs(ins.crfd(), ins.crfs()),
        Mcrxr => c.mcrxr(ins.crfd()),
        Mfcr => c.r[d] = c.get_cr(),
        Mtcrf if ins.crm() == 0xFF => c.set_cr(c.r[s]),
        Mtcrf => c.mtcrf(ins.crm(), c.r[s]),

        // ---- system -------------------------------------------------------------------
        Sc => c.syscall(addr),
        Rfi => {
            c.rfi(addr);
            return Next::Return;
        }
        Tw => c.trap_if(addr, d as u32, c.r[a], c.r[b]),
        Twi => c.trap_if(addr, d as u32, c.r[a], simm_u),
        Mfmsr => c.r[d] = c.msr,
        Mtmsr => c.set_msr(c.r[s]),
        Mfspr => match ins.spr() {
            spr::LR => c.r[d] = c.lr,
            spr::CTR => c.r[d] = c.ctr,
            spr::XER => c.r[d] = c.get_xer(),
            n @ 912..=919 => c.r[d] = c.gqr[(n - 912) as usize],
            n => c.r[d] = c.mfspr(n),
        },
        Mtspr => match ins.spr() {
            spr::LR => c.lr = c.r[s],
            spr::CTR => c.ctr = c.r[s],
            spr::XER => c.set_xer(c.r[s]),
            n @ 912..=919 => c.gqr[(n - 912) as usize] = c.r[s],
            n => c.mtspr(n, c.r[s]),
        },
        Mftb => c.r[d] = c.mftb(ins.spr()),
        Mfsr | Mfsrin => c.r[d] = 0,
        Mtsr | Mtsrin | Tlbie | Tlbsync | Isync | Sync | Eieio => {}
        Eciwx | Ecowx => c.unimplemented(addr, ins.op.mnemonic()),

        // ---- cache --------------------------------------------------------------------
        Dcbf | Dcbi | Dcbst | Dcbt | Dcbtst => {}
        Icbi => c.icbi(ea_x),
        Dcbz | DcbzL => c.mem.zero_block(ea_x),

        // ---- integer loads ------------------------------------------------------------
        Lbz => c.r[d] = c.mem.r8(ea_d) as u32,
        Lbzx => c.r[d] = c.mem.r8(ea_x) as u32,
        Lbzu => {
            c.r[d] = c.mem.r8(ea_d) as u32;
            c.r[a] = ea_d;
        }
        Lbzux => {
            c.r[d] = c.mem.r8(ea_x) as u32;
            c.r[a] = ea_x;
        }
        Lhz => c.r[d] = c.mem.r16(ea_d) as u32,
        Lhzx => c.r[d] = c.mem.r16(ea_x) as u32,
        Lhzu => {
            c.r[d] = c.mem.r16(ea_d) as u32;
            c.r[a] = ea_d;
        }
        Lhzux => {
            c.r[d] = c.mem.r16(ea_x) as u32;
            c.r[a] = ea_x;
        }
        Lha => c.r[d] = c.mem.r16(ea_d) as i16 as i32 as u32,
        Lhax => c.r[d] = c.mem.r16(ea_x) as i16 as i32 as u32,
        Lhau => {
            c.r[d] = c.mem.r16(ea_d) as i16 as i32 as u32;
            c.r[a] = ea_d;
        }
        Lhaux => {
            c.r[d] = c.mem.r16(ea_x) as i16 as i32 as u32;
            c.r[a] = ea_x;
        }
        Lwz => c.r[d] = c.mem.r32(ea_d),
        Lwzx => c.r[d] = c.mem.r32(ea_x),
        Lwzu => {
            c.r[d] = c.mem.r32(ea_d);
            c.r[a] = ea_d;
        }
        Lwzux => {
            c.r[d] = c.mem.r32(ea_x);
            c.r[a] = ea_x;
        }
        Lhbrx => c.r[d] = c.mem.r16le(ea_x) as u32,
        Lwbrx => c.r[d] = c.mem.r32le(ea_x),
        Lmw => c.lmw(d, ea_d),
        Lswi => {
            let base = if a == 0 { 0 } else { c.r[a] };
            c.lsw(d, base, if b == 0 { 32 } else { b as u32 });
        }
        Lswx => {
            let n = c.xer_count as u32;
            c.lsw(d, ea_x, n);
        }
        Lwarx => {
            c.reserve = Some(ea_x);
            c.r[d] = c.mem.r32(ea_x);
        }

        // ---- integer stores -----------------------------------------------------------
        Stb => c.mem.w8(ea_d, c.r[s] as u8),
        Stbx => c.mem.w8(ea_x, c.r[s] as u8),
        Stbu => {
            c.mem.w8(ea_d, c.r[s] as u8);
            c.r[a] = ea_d;
        }
        Stbux => {
            c.mem.w8(ea_x, c.r[s] as u8);
            c.r[a] = ea_x;
        }
        Sth => c.mem.w16(ea_d, c.r[s] as u16),
        Sthx => c.mem.w16(ea_x, c.r[s] as u16),
        Sthu => {
            c.mem.w16(ea_d, c.r[s] as u16);
            c.r[a] = ea_d;
        }
        Sthux => {
            c.mem.w16(ea_x, c.r[s] as u16);
            c.r[a] = ea_x;
        }
        Stw => c.mem.w32(ea_d, c.r[s]),
        Stwx => c.mem.w32(ea_x, c.r[s]),
        Stwu => {
            c.mem.w32(ea_d, c.r[s]);
            c.r[a] = ea_d;
        }
        Stwux => {
            c.mem.w32(ea_x, c.r[s]);
            c.r[a] = ea_x;
        }
        Sthbrx => c.mem.w16le(ea_x, c.r[s] as u16),
        Stwbrx => c.mem.w32le(ea_x, c.r[s]),
        Stmw => c.stmw(s, ea_d),
        Stswi => {
            let base = if a == 0 { 0 } else { c.r[a] };
            c.stsw(s, base, if b == 0 { 32 } else { b as u32 });
        }
        Stswx => {
            let n = c.xer_count as u32;
            c.stsw(s, ea_x, n);
        }
        StwcxRc => c.stwcx(ea_x, c.r[s]),

        // ---- floating-point loads and stores ------------------------------------------
        Lfs => c.f[d] = Ps::s32(c.mem.rf32(ea_d)),
        Lfsx => c.f[d] = Ps::s32(c.mem.rf32(ea_x)),
        Lfsu => {
            c.f[d] = Ps::s32(c.mem.rf32(ea_d));
            c.r[a] = ea_d;
        }
        Lfsux => {
            c.f[d] = Ps::s32(c.mem.rf32(ea_x));
            c.r[a] = ea_x;
        }
        Lfd => c.f[d].0 = c.mem.rf64(ea_d),
        Lfdx => c.f[d].0 = c.mem.rf64(ea_x),
        Lfdu => {
            c.f[d].0 = c.mem.rf64(ea_d);
            c.r[a] = ea_d;
        }
        Lfdux => {
            c.f[d].0 = c.mem.rf64(ea_x);
            c.r[a] = ea_x;
        }
        Stfs => c.mem.wf32(ea_d, c.f[s].0 as f32),
        Stfsx => c.mem.wf32(ea_x, c.f[s].0 as f32),
        Stfsu => {
            c.mem.wf32(ea_d, c.f[s].0 as f32);
            c.r[a] = ea_d;
        }
        Stfsux => {
            c.mem.wf32(ea_x, c.f[s].0 as f32);
            c.r[a] = ea_x;
        }
        Stfd => c.mem.wf64(ea_d, c.f[s].0),
        Stfdx => c.mem.wf64(ea_x, c.f[s].0),
        Stfdu => {
            c.mem.wf64(ea_d, c.f[s].0);
            c.r[a] = ea_d;
        }
        Stfdux => {
            c.mem.wf64(ea_x, c.f[s].0);
            c.r[a] = ea_x;
        }
        Stfiwx => c.mem.w32(ea_x, c.f[s].0.to_bits() as u32),

        // ---- floating-point arithmetic ------------------------------------------------
        Fadd => c.f[d].0 = c.f[a].0 + c.f[b].0,
        Fsub => c.f[d].0 = c.f[a].0 - c.f[b].0,
        Fmul => c.f[d].0 = c.f[a].0 * c.f[cc].0,
        Fdiv => c.f[d].0 = c.f[a].0 / c.f[b].0,
        Fmadd => c.f[d].0 = c.f[a].0.mul_add(c.f[cc].0, c.f[b].0),
        Fmsub => c.f[d].0 = c.f[a].0.mul_add(c.f[cc].0, -c.f[b].0),
        Fnmadd => c.f[d].0 = -c.f[a].0.mul_add(c.f[cc].0, c.f[b].0),
        Fnmsub => c.f[d].0 = -c.f[a].0.mul_add(c.f[cc].0, -c.f[b].0),
        Fadds => c.f[d] = Ps::s(c.f[a].0 + c.f[b].0),
        Fsubs => c.f[d] = Ps::s(c.f[a].0 - c.f[b].0),
        Fmuls => c.f[d] = Ps::s(c.f[a].0 * c.f[cc].0),
        Fdivs => c.f[d] = Ps::s(c.f[a].0 / c.f[b].0),
        Fmadds => c.f[d] = Ps::s(c.f[a].0.mul_add(c.f[cc].0, c.f[b].0)),
        Fmsubs => c.f[d] = Ps::s(c.f[a].0.mul_add(c.f[cc].0, -c.f[b].0)),
        Fnmadds => c.f[d] = Ps::s(-c.f[a].0.mul_add(c.f[cc].0, c.f[b].0)),
        Fnmsubs => c.f[d] = Ps::s(-c.f[a].0.mul_add(c.f[cc].0, -c.f[b].0)),
        Fsel => c.f[d].0 = if c.f[a].0 >= 0.0 { c.f[cc].0 } else { c.f[b].0 },
        Fres => c.f[d] = Ps::s(1.0 / c.f[b].0),
        Frsqrte => c.f[d].0 = 1.0 / c.f[b].0.sqrt(),
        Fabs => c.f[d].0 = c.f[b].0.abs(),
        Fnabs => c.f[d].0 = -c.f[b].0.abs(),
        Fneg => c.f[d].0 = -c.f[b].0,
        Fmr => c.f[d].0 = c.f[b].0,
        Frsp => c.f[d] = Ps::s(c.f[b].0),
        Fctiw => c.f[d].0 = ps::fctiw(c.f[b].0, c.fpscr),
        Fctiwz => c.f[d].0 = ps::fctiwz(c.f[b].0),
        Fcmpo | Fcmpu => c.cr[ins.crfd()] = ps::fcmp(c.f[a].0, c.f[b].0),
        Mffs => c.f[d].0 = f64::from_bits(0xfff8_0000_0000_0000 | c.fpscr as u64),
        Mtfsf => c.mtfsf(ins.fm(), c.f[b].0.to_bits() as u32),
        Mtfsfi => c.mtfsfi(ins.crfd(), ins.fpscr_imm()),
        Mtfsb0 => c.mtfsb(d, false),
        Mtfsb1 => c.mtfsb(d, true),

        // ---- paired singles -----------------------------------------------------------
        PsqL => c.f[d] = c.psq_load(ea_q, ins.psq_w(), ins.psq_gqr()),
        PsqLx => c.f[d] = c.psq_load(ea_x, ins.psq_w(), ins.psq_gqr()),
        PsqLu => {
            c.f[d] = c.psq_load(ea_q, ins.psq_w(), ins.psq_gqr());
            c.r[a] = ea_q;
        }
        PsqLux => {
            c.f[d] = c.psq_load(ea_x, ins.psq_w(), ins.psq_gqr());
            c.r[a] = ea_x;
        }
        PsqSt => c.psq_store(ea_q, c.f[s], ins.psq_w(), ins.psq_gqr()),
        PsqStx => c.psq_store(ea_x, c.f[s], ins.psq_w(), ins.psq_gqr()),
        PsqStu => {
            c.psq_store(ea_q, c.f[s], ins.psq_w(), ins.psq_gqr());
            c.r[a] = ea_q;
        }
        PsqStux => {
            c.psq_store(ea_x, c.f[s], ins.psq_w(), ins.psq_gqr());
            c.r[a] = ea_x;
        }
        PsAdd => c.f[d] = ps::add(c.f[a], c.f[b]),
        PsSub => c.f[d] = ps::sub(c.f[a], c.f[b]),
        PsDiv => c.f[d] = ps::div(c.f[a], c.f[b]),
        PsMul => c.f[d] = ps::mul(c.f[a], c.f[cc]),
        PsMuls0 => c.f[d] = ps::muls0(c.f[a], c.f[cc]),
        PsMuls1 => c.f[d] = ps::muls1(c.f[a], c.f[cc]),
        PsMadd => c.f[d] = ps::madd(c.f[a], c.f[cc], c.f[b]),
        PsMsub => c.f[d] = ps::msub(c.f[a], c.f[cc], c.f[b]),
        PsNmadd => c.f[d] = ps::nmadd(c.f[a], c.f[cc], c.f[b]),
        PsNmsub => c.f[d] = ps::nmsub(c.f[a], c.f[cc], c.f[b]),
        PsSum0 => c.f[d] = ps::sum0(c.f[a], c.f[cc], c.f[b]),
        PsSum1 => c.f[d] = ps::sum1(c.f[a], c.f[cc], c.f[b]),
        PsMadds0 => c.f[d] = ps::madds0(c.f[a], c.f[cc], c.f[b]),
        PsMadds1 => c.f[d] = ps::madds1(c.f[a], c.f[cc], c.f[b]),
        PsSel => c.f[d] = ps::sel(c.f[a], c.f[cc], c.f[b]),
        PsRes => c.f[d] = ps::res(c.f[b]),
        PsRsqrte => c.f[d] = ps::rsqrte(c.f[b]),
        PsNeg => c.f[d] = ps::neg(c.f[b]),
        PsAbs => c.f[d] = ps::abs(c.f[b]),
        PsNabs => c.f[d] = ps::nabs(c.f[b]),
        PsMr => c.f[d] = c.f[b],
        PsMerge00 => c.f[d] = Ps(c.f[a].0, c.f[b].0),
        PsMerge01 => c.f[d] = Ps(c.f[a].0, c.f[b].1),
        PsMerge10 => c.f[d] = Ps(c.f[a].1, c.f[b].0),
        PsMerge11 => c.f[d] = Ps(c.f[a].1, c.f[b].1),
        PsCmpo0 | PsCmpu0 => c.cr[ins.crfd()] = ps::fcmp(c.f[a].0, c.f[b].0),
        PsCmpo1 | PsCmpu1 => c.cr[ins.crfd()] = ps::fcmp(c.f[a].1, c.f[b].1),
    }

    // Record forms and overflow-enabled forms.
    match ins.op {
        Add | Addc | Adde | Addme | Addze | Subf | Subfc | Subfe | Subfme | Subfze | Neg | Mullw | Divw | Divwu => {
            // XER[OV] (and SO) from the operands as they were and the result; before CR0, which
            // takes SO with it.
            if ins.oe() {
                let r = c.r[d];
                let overflowed = match ins.op {
                    Add | Addc | Adde => Cpu::add_overflowed(ova, ovb, r),
                    Addme => Cpu::add_overflowed(ova, 0xffff_ffff, r),
                    Addze => Cpu::add_overflowed(ova, 0, r),
                    Subf | Subfc | Subfe => Cpu::add_overflowed(!ova, ovb, r),
                    Subfme => Cpu::add_overflowed(!ova, 0xffff_ffff, r),
                    Subfze => Cpu::add_overflowed(!ova, 0, r),
                    Neg => ova == 0x8000_0000,
                    Mullw => Cpu::mullw_overflowed(ova, ovb),
                    Divw => Cpu::divw_overflowed(ova, ovb),
                    _ => ovb == 0, // divwu
                };
                c.set_ov(overflowed);
            }
            if ins.rc() {
                c.cr0(c.r[d]);
            }
        }
        Mulhw | Mulhwu if ins.rc() => c.cr0(c.r[d]),
        And | Andc | Or | Orc | Xor | Nand | Nor | Eqv | Cntlzw | Extsb | Extsh | Rlwinm | Rlwimi | Rlwnm | Slw | Srw | Sraw | Srawi
            if ins.rc() =>
        {
            c.cr0(c.r[a])
        }
        Fadd | Fsub | Fmul | Fdiv | Fmadd | Fmsub | Fnmadd | Fnmsub | Fadds | Fsubs | Fmuls | Fdivs | Fmadds | Fmsubs | Fnmadds
        | Fnmsubs | Fsel | Fres | Frsqrte | Fabs | Fnabs | Fneg | Fmr | Frsp | Fctiw | Fctiwz | Mffs | Mtfsf | Mtfsfi | Mtfsb0
        | Mtfsb1
            if ins.rc() =>
        {
            c.cr1_fp()
        }
        _ => {}
    }
    Next::On
}
