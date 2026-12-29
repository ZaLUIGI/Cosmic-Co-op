//! Rust code generation.
//!
//! Each guest function becomes `pub fn fn_<address>(c: &mut Cpu)`. A function with more than one
//! block is a `loop { match bb { … } }` state machine: one arm per block, jumps assign `bb` and
//! `continue`. Simple instructions are emitted as plain expressions on the CPU fields; anything
//! with flags or side effects calls a helper in `sb4-runtime`.
//!
//! Output is split into many small crates so they compile in parallel. Functions call across
//! crates through `extern "Rust"` declarations resolved at link time, so the crates do not depend
//! on each other. A final table crate maps guest addresses to functions for indirect calls.

use crate::analysis::{Analysis, Function};
use crate::config::Config;
use crate::region::RegionMap;
use sb4_ppc::{Ins, Op, spr};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Options {
    /// Number of code crates to split the functions across.
    pub parts: usize,
    /// Path from a generated crate's folder to the `sb4-runtime` crate.
    pub runtime_path: String,
    /// Per-game adjustments: hooks, calls that never return, idle loops.
    pub config: Config,
    /// How this version's addresses lie to the American one's, which functions are named by.
    pub region: RegionMap,
}

impl Default for Options {
    fn default() -> Self {
        Options { parts: 96, runtime_path: "../../../crates/runtime".into(), config: Config::default(), region: RegionMap::default() }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GenStats {
    pub functions: usize,
    pub parts: usize,
    pub instructions: u64,
    pub source_bytes: u64,
    pub files_written: usize,
    pub files_unchanged: usize,
    /// Instructions emitted as a runtime "not implemented" trap, by reason.
    pub unimplemented: BTreeMap<&'static str, u64>,
    /// Direct jumps or calls whose target is not a known function.
    pub unknown_targets: u64,
    /// Functions routed to a runtime hook.
    pub hooked: usize,
}

/// The most functions the runtime keeps a bit for (`sb4_runtime::MOST_FUNCTIONS`).
const MOST_FUNCTIONS: usize = 1 << 16;

macro_rules! w {
    ($out:expr, $($arg:tt)*) => { write!($out, $($arg)*).unwrap() };
}

/// Name of the generated function for an address of the American version (see
/// [`RegionMap::function_name`] for another's).
pub fn fn_name(addr: u32) -> String {
    format!("fn_{addr:08x}")
}

struct FnGen<'a> {
    analysis: &'a Analysis,
    config: &'a Config,
    region: &'a RegionMap,
    /// Runtime hooks this crate routes to.
    hooks_used: &'a mut BTreeSet<String>,
    /// Block start address → `bb` value.
    index: HashMap<u32, usize>,
    /// Functions this crate calls: collected so the crate can declare the external ones.
    callees: &'a mut BTreeSet<u32>,
    stats: &'a mut GenStats,
    uses_blocks: bool,
}

impl FnGen<'_> {
    /// Code that transfers control to `target` and does not come back.
    fn goto(&mut self, target: u32, from: u32) -> String {
        if let Some(&bb) = self.index.get(&target) {
            self.uses_blocks = true;
            // A backward jump closes a loop: give the runtime a chance to interrupt it. A loop
            // marked idle only waits for an interrupt, so it blocks instead of spinning.
            let poll = if self.config.idle.contains(&from) {
                "c.idle(); "
            } else if target <= from {
                "c.poll(); "
            } else {
                ""
            };
            format!("{poll}bb = {bb}; continue;")
        } else if self.analysis.entries.contains_key(&target) {
            self.callees.insert(target);
            format!("{}(c); return;", self.region.function_name(target))
        } else {
            self.stats.unknown_targets += 1;
            format!("c.call_indirect({target:#x}); return;")
        }
    }

    /// Code that calls `target` and continues at `ret`.
    fn call(&mut self, target: u32, ret: u32) -> String {
        if target == ret {
            // `bl` to the next instruction: only loads the program counter into LR.
            format!("c.lr = {ret:#x};")
        } else if self.analysis.entries.contains_key(&target) {
            self.callees.insert(target);
            format!("c.lr = {ret:#x}; {}(c);", self.region.function_name(target))
        } else {
            self.stats.unknown_targets += 1;
            format!("c.lr = {ret:#x}; c.call_indirect({target:#x});")
        }
    }

    fn unimplemented(&mut self, out: &mut String, ins: &Ins, why: &'static str) {
        *self.stats.unimplemented.entry(why).or_default() += 1;
        w!(out, "c.unimplemented({:#x}, \"{}\");", ins.addr, ins.op.mnemonic());
    }

    /// Emits one instruction. Returns true if control never continues to the next instruction.
    fn emit(&mut self, ins: &Ins, out: &mut String) -> bool {
        use Op::*;
        let (d, a, b, cc) = (ins.d(), ins.a(), ins.b(), ins.c());
        let s = d; // source register for stores and logical ops
        let addr = ins.addr;
        let ret = addr.wrapping_add(4);
        let simm = ins.simm();
        let simm_u = simm as u32;
        let uimm = ins.uimm();

        // Effective addresses.
        let ea_d = if a == 0 {
            format!("{simm_u:#x}u32")
        } else if simm == 0 {
            format!("c.r[{a}]")
        } else {
            format!("c.r[{a}].wrapping_add({simm_u:#x})")
        };
        let ea_x = if a == 0 { format!("c.r[{b}]") } else { format!("c.r[{a}].wrapping_add(c.r[{b}])") };
        let psq_disp = ins.psq_disp() as u32;
        let ea_q = if a == 0 {
            format!("{psq_disp:#x}u32")
        } else if psq_disp == 0 {
            format!("c.r[{a}]")
        } else {
            format!("c.r[{a}].wrapping_add({psq_disp:#x})")
        };

        // Where this instruction's code starts: an overflow-enabled form keeps its operands
        // from before (the result may overwrite them) in a block around it.
        let start = out.len();
        match ins.op {
            Illegal => {
                w!(out, "c.illegal({addr:#x}, {:#x}); return;", ins.code);
                return true;
            }

            // ---- integer arithmetic -------------------------------------------------------
            Add => w!(out, "c.r[{d}] = c.r[{a}].wrapping_add(c.r[{b}]);"),
            Addc => w!(out, "c.r[{d}] = c.addc(c.r[{a}], c.r[{b}]);"),
            Adde => w!(out, "c.r[{d}] = c.adde(c.r[{a}], c.r[{b}]);"),
            Addme => w!(out, "c.r[{d}] = c.adde(c.r[{a}], 0xffffffff);"),
            Addze => w!(out, "c.r[{d}] = c.adde(c.r[{a}], 0);"),
            Addi if a == 0 => w!(out, "c.r[{d}] = {simm_u:#x};"),
            Addi => w!(out, "c.r[{d}] = c.r[{a}].wrapping_add({simm_u:#x});"),
            Addis if a == 0 => w!(out, "c.r[{d}] = {:#x};", uimm << 16),
            Addis => w!(out, "c.r[{d}] = c.r[{a}].wrapping_add({:#x});", uimm << 16),
            Addic => w!(out, "c.r[{d}] = c.addc(c.r[{a}], {simm_u:#x});"),
            AddicRc => w!(out, "c.r[{d}] = c.addc(c.r[{a}], {simm_u:#x}); c.cr0(c.r[{d}]);"),
            Subf => w!(out, "c.r[{d}] = c.r[{b}].wrapping_sub(c.r[{a}]);"),
            Subfc => w!(out, "c.r[{d}] = c.subfc(c.r[{a}], c.r[{b}]);"),
            Subfe => w!(out, "c.r[{d}] = c.adde(!c.r[{a}], c.r[{b}]);"),
            Subfic => w!(out, "c.r[{d}] = c.subfc(c.r[{a}], {simm_u:#x});"),
            Subfme => w!(out, "c.r[{d}] = c.adde(!c.r[{a}], 0xffffffff);"),
            Subfze => w!(out, "c.r[{d}] = c.adde(!c.r[{a}], 0);"),
            Neg => w!(out, "c.r[{d}] = c.r[{a}].wrapping_neg();"),
            Mulli => w!(out, "c.r[{d}] = c.r[{a}].wrapping_mul({simm_u:#x});"),
            Mullw => w!(out, "c.r[{d}] = c.r[{a}].wrapping_mul(c.r[{b}]);"),
            Mulhw => w!(out, "c.r[{d}] = ((c.r[{a}] as i32 as i64 * c.r[{b}] as i32 as i64) >> 32) as u32;"),
            Mulhwu => w!(out, "c.r[{d}] = ((c.r[{a}] as u64 * c.r[{b}] as u64) >> 32) as u32;"),
            Divw => w!(out, "c.r[{d}] = Cpu::divw(c.r[{a}], c.r[{b}]);"),
            Divwu => w!(out, "c.r[{d}] = Cpu::divwu(c.r[{a}], c.r[{b}]);"),

            // ---- compare ------------------------------------------------------------------
            Cmpi => w!(out, "c.cr[{}] = c.cmps(c.r[{a}] as i32, {simm});", ins.crfd()),
            Cmpli => w!(out, "c.cr[{}] = c.cmpu(c.r[{a}], {uimm:#x});", ins.crfd()),
            Cmp => w!(out, "c.cr[{}] = c.cmps(c.r[{a}] as i32, c.r[{b}] as i32);", ins.crfd()),
            Cmpl => w!(out, "c.cr[{}] = c.cmpu(c.r[{a}], c.r[{b}]);", ins.crfd()),

            // ---- logical ------------------------------------------------------------------
            Or if s == b => {
                if a != s {
                    w!(out, "c.r[{a}] = c.r[{s}];");
                }
            }
            And => w!(out, "c.r[{a}] = c.r[{s}] & c.r[{b}];"),
            Andc => w!(out, "c.r[{a}] = c.r[{s}] & !c.r[{b}];"),
            Or => w!(out, "c.r[{a}] = c.r[{s}] | c.r[{b}];"),
            Orc => w!(out, "c.r[{a}] = c.r[{s}] | !c.r[{b}];"),
            Xor => w!(out, "c.r[{a}] = c.r[{s}] ^ c.r[{b}];"),
            Nand => w!(out, "c.r[{a}] = !(c.r[{s}] & c.r[{b}]);"),
            Nor => w!(out, "c.r[{a}] = !(c.r[{s}] | c.r[{b}]);"),
            Eqv => w!(out, "c.r[{a}] = !(c.r[{s}] ^ c.r[{b}]);"),
            AndiRc => w!(out, "c.r[{a}] = c.r[{s}] & {uimm:#x}; c.cr0(c.r[{a}]);"),
            AndisRc => w!(out, "c.r[{a}] = c.r[{s}] & {:#x}; c.cr0(c.r[{a}]);", uimm << 16),
            Ori => {
                if !(uimm == 0 && a == s) {
                    w!(out, "c.r[{a}] = c.r[{s}] | {uimm:#x};");
                }
            }
            Oris => w!(out, "c.r[{a}] = c.r[{s}] | {:#x};", uimm << 16),
            Xori => w!(out, "c.r[{a}] = c.r[{s}] ^ {uimm:#x};"),
            Xoris => w!(out, "c.r[{a}] = c.r[{s}] ^ {:#x};", uimm << 16),
            Cntlzw => w!(out, "c.r[{a}] = c.r[{s}].leading_zeros();"),
            Extsb => w!(out, "c.r[{a}] = c.r[{s}] as i8 as i32 as u32;"),
            Extsh => w!(out, "c.r[{a}] = c.r[{s}] as i16 as i32 as u32;"),

            // ---- rotate and shift ---------------------------------------------------------
            Rlwinm => {
                let (sh, mask) = (ins.sh(), ins.rotate_mask());
                match (sh, mask) {
                    (0, 0xFFFF_FFFF) => w!(out, "c.r[{a}] = c.r[{s}];"),
                    (0, _) => w!(out, "c.r[{a}] = c.r[{s}] & {mask:#x};"),
                    (_, 0xFFFF_FFFF) => w!(out, "c.r[{a}] = c.r[{s}].rotate_left({sh});"),
                    _ => w!(out, "c.r[{a}] = c.r[{s}].rotate_left({sh}) & {mask:#x};"),
                }
            }
            Rlwimi => {
                let (sh, mask) = (ins.sh(), ins.rotate_mask());
                w!(out, "c.r[{a}] = (c.r[{s}].rotate_left({sh}) & {mask:#x}) | (c.r[{a}] & {:#x});", !mask);
            }
            Rlwnm => {
                w!(out, "c.r[{a}] = c.r[{s}].rotate_left(c.r[{b}] & 31) & {:#x};", ins.rotate_mask())
            }
            Slw => w!(out, "c.r[{a}] = Cpu::slw(c.r[{s}], c.r[{b}]);"),
            Srw => w!(out, "c.r[{a}] = Cpu::srw(c.r[{s}], c.r[{b}]);"),
            Sraw => w!(out, "c.r[{a}] = c.sraw(c.r[{s}], c.r[{b}]);"),
            Srawi => w!(out, "c.r[{a}] = c.srawi(c.r[{s}], {});", ins.sh()),

            // ---- branches -----------------------------------------------------------------
            B => {
                let target = ins.branch_target().unwrap();
                if ins.lk() {
                    let call = self.call(target, ret);
                    out.push_str(&call);
                    if self.config.noreturn.contains(&target) {
                        // The callee hands control elsewhere. If the runtime does come back, the
                        // rest of this function has already run on the resumed path.
                        out.push_str(" return;");
                        return true;
                    }
                } else {
                    let goto = self.goto(target, addr);
                    out.push_str(&goto);
                    return true;
                }
            }
            Bc | Bclr | Bcctr => return self.emit_conditional(ins, out),

            // ---- condition register -------------------------------------------------------
            Crxor if a == b => w!(out, "c.set_crb({d}, false);"),
            Creqv if a == b => w!(out, "c.set_crb({d}, true);"),
            Crand | Crandc | Creqv | Crnand | Crnor | Cror | Crorc | Crxor => {
                let expr = match ins.op {
                    Crand => "x & y",
                    Crandc => "x & !y",
                    Creqv => "x == y",
                    Crnand => "!(x & y)",
                    Crnor => "!(x | y)",
                    Cror => "x | y",
                    Crorc => "x | !y",
                    _ => "x ^ y",
                };
                w!(out, "{{ let (x, y) = (c.crb({a}), c.crb({b})); c.set_crb({d}, {expr}); }}");
            }
            Mcrf => w!(out, "c.cr[{}] = c.cr[{}];", ins.crfd(), ins.crfs()),
            Mcrfs => w!(out, "c.mcrfs({}, {});", ins.crfd(), ins.crfs()),
            Mcrxr => w!(out, "c.mcrxr({});", ins.crfd()),
            Mfcr => w!(out, "c.r[{d}] = c.get_cr();"),
            Mtcrf if ins.crm() == 0xFF => w!(out, "c.set_cr(c.r[{s}]);"),
            Mtcrf => w!(out, "c.mtcrf({:#x}, c.r[{s}]);", ins.crm()),

            // ---- system -------------------------------------------------------------------
            Sc => w!(out, "c.syscall({addr:#x});"),
            Rfi => {
                w!(out, "c.rfi({addr:#x}); return;");
                return true;
            }
            Tw => w!(out, "c.trap_if({addr:#x}, {d}, c.r[{a}], c.r[{b}]);"),
            Twi => w!(out, "c.trap_if({addr:#x}, {d}, c.r[{a}], {simm_u:#x});"),
            Mfmsr => w!(out, "c.r[{d}] = c.msr;"),
            Mtmsr => w!(out, "c.set_msr(c.r[{s}]);"),
            Mfspr => match ins.spr() {
                spr::LR => w!(out, "c.r[{d}] = c.lr;"),
                spr::CTR => w!(out, "c.r[{d}] = c.ctr;"),
                spr::XER => w!(out, "c.r[{d}] = c.get_xer();"),
                n @ 912..=919 => w!(out, "c.r[{d}] = c.gqr[{}];", n - 912),
                n => w!(out, "c.r[{d}] = c.mfspr({n});"),
            },
            Mtspr => match ins.spr() {
                spr::LR => w!(out, "c.lr = c.r[{s}];"),
                spr::CTR => w!(out, "c.ctr = c.r[{s}];"),
                spr::XER => w!(out, "c.set_xer(c.r[{s}]);"),
                n @ 912..=919 => w!(out, "c.gqr[{}] = c.r[{s}];", n - 912),
                n => w!(out, "c.mtspr({n}, c.r[{s}]);"),
            },
            Mftb => w!(out, "c.r[{d}] = c.mftb({});", ins.spr()),
            Mfsr | Mfsrin => w!(out, "c.r[{d}] = 0;"),
            Mtsr | Mtsrin | Tlbie | Tlbsync | Isync | Sync | Eieio => {}
            Eciwx | Ecowx => self.unimplemented(out, ins, "external control"),

            // ---- cache --------------------------------------------------------------------
            Dcbf | Dcbi | Dcbst | Dcbt | Dcbtst => {}
            // Code written over (by a mod that loads code as the game runs) is run from memory
            // from then on: the runtime is told.
            Icbi => w!(out, "c.icbi({ea_x});"),
            Dcbz | DcbzL => w!(out, "c.mem.zero_block({ea_x});"),

            // ---- integer loads ------------------------------------------------------------
            Lbz => w!(out, "c.r[{d}] = c.mem.r8({ea_d}) as u32;"),
            Lbzx => w!(out, "c.r[{d}] = c.mem.r8({ea_x}) as u32;"),
            Lbzu => w!(out, "{{ let ea = {ea_d}; c.r[{d}] = c.mem.r8(ea) as u32; c.r[{a}] = ea; }}"),
            Lbzux => w!(out, "{{ let ea = {ea_x}; c.r[{d}] = c.mem.r8(ea) as u32; c.r[{a}] = ea; }}"),
            Lhz => w!(out, "c.r[{d}] = c.mem.r16({ea_d}) as u32;"),
            Lhzx => w!(out, "c.r[{d}] = c.mem.r16({ea_x}) as u32;"),
            Lhzu => w!(out, "{{ let ea = {ea_d}; c.r[{d}] = c.mem.r16(ea) as u32; c.r[{a}] = ea; }}"),
            Lhzux => w!(out, "{{ let ea = {ea_x}; c.r[{d}] = c.mem.r16(ea) as u32; c.r[{a}] = ea; }}"),
            Lha => w!(out, "c.r[{d}] = c.mem.r16({ea_d}) as i16 as i32 as u32;"),
            Lhax => w!(out, "c.r[{d}] = c.mem.r16({ea_x}) as i16 as i32 as u32;"),
            Lhau => {
                w!(out, "{{ let ea = {ea_d}; c.r[{d}] = c.mem.r16(ea) as i16 as i32 as u32; c.r[{a}] = ea; }}")
            }
            Lhaux => {
                w!(out, "{{ let ea = {ea_x}; c.r[{d}] = c.mem.r16(ea) as i16 as i32 as u32; c.r[{a}] = ea; }}")
            }
            Lwz => w!(out, "c.r[{d}] = c.mem.r32({ea_d});"),
            Lwzx => w!(out, "c.r[{d}] = c.mem.r32({ea_x});"),
            Lwzu => w!(out, "{{ let ea = {ea_d}; c.r[{d}] = c.mem.r32(ea); c.r[{a}] = ea; }}"),
            Lwzux => w!(out, "{{ let ea = {ea_x}; c.r[{d}] = c.mem.r32(ea); c.r[{a}] = ea; }}"),
            Lhbrx => w!(out, "c.r[{d}] = c.mem.r16le({ea_x}) as u32;"),
            Lwbrx => w!(out, "c.r[{d}] = c.mem.r32le({ea_x});"),
            Lmw => w!(out, "c.lmw({d}, {ea_d});"),
            Lswi => {
                let base = if a == 0 { "0u32".to_string() } else { format!("c.r[{a}]") };
                w!(out, "c.lsw({d}, {base}, {});", if b == 0 { 32 } else { b });
            }
            Lswx => w!(out, "{{ let n = c.xer_count as u32; c.lsw({d}, {ea_x}, n); }}"),
            Lwarx => w!(out, "{{ let ea = {ea_x}; c.reserve = Some(ea); c.r[{d}] = c.mem.r32(ea); }}"),

            // ---- integer stores -----------------------------------------------------------
            Stb => w!(out, "c.mem.w8({ea_d}, c.r[{s}] as u8);"),
            Stbx => w!(out, "c.mem.w8({ea_x}, c.r[{s}] as u8);"),
            Stbu => w!(out, "{{ let ea = {ea_d}; c.mem.w8(ea, c.r[{s}] as u8); c.r[{a}] = ea; }}"),
            Stbux => w!(out, "{{ let ea = {ea_x}; c.mem.w8(ea, c.r[{s}] as u8); c.r[{a}] = ea; }}"),
            Sth => w!(out, "c.mem.w16({ea_d}, c.r[{s}] as u16);"),
            Sthx => w!(out, "c.mem.w16({ea_x}, c.r[{s}] as u16);"),
            Sthu => w!(out, "{{ let ea = {ea_d}; c.mem.w16(ea, c.r[{s}] as u16); c.r[{a}] = ea; }}"),
            Sthux => w!(out, "{{ let ea = {ea_x}; c.mem.w16(ea, c.r[{s}] as u16); c.r[{a}] = ea; }}"),
            Stw => w!(out, "c.mem.w32({ea_d}, c.r[{s}]);"),
            Stwx => w!(out, "c.mem.w32({ea_x}, c.r[{s}]);"),
            Stwu => w!(out, "{{ let ea = {ea_d}; c.mem.w32(ea, c.r[{s}]); c.r[{a}] = ea; }}"),
            Stwux => w!(out, "{{ let ea = {ea_x}; c.mem.w32(ea, c.r[{s}]); c.r[{a}] = ea; }}"),
            Sthbrx => w!(out, "c.mem.w16le({ea_x}, c.r[{s}] as u16);"),
            Stwbrx => w!(out, "c.mem.w32le({ea_x}, c.r[{s}]);"),
            Stmw => w!(out, "c.stmw({s}, {ea_d});"),
            Stswi => {
                let base = if a == 0 { "0u32".to_string() } else { format!("c.r[{a}]") };
                w!(out, "c.stsw({s}, {base}, {});", if b == 0 { 32 } else { b });
            }
            Stswx => w!(out, "{{ let n = c.xer_count as u32; c.stsw({s}, {ea_x}, n); }}"),
            StwcxRc => w!(out, "c.stwcx({ea_x}, c.r[{s}]);"),

            // ---- floating-point loads and stores ------------------------------------------
            Lfs => w!(out, "c.f[{d}] = Ps::s32(c.mem.rf32({ea_d}));"),
            Lfsx => w!(out, "c.f[{d}] = Ps::s32(c.mem.rf32({ea_x}));"),
            Lfsu => w!(out, "{{ let ea = {ea_d}; c.f[{d}] = Ps::s32(c.mem.rf32(ea)); c.r[{a}] = ea; }}"),
            Lfsux => w!(out, "{{ let ea = {ea_x}; c.f[{d}] = Ps::s32(c.mem.rf32(ea)); c.r[{a}] = ea; }}"),
            Lfd => w!(out, "c.f[{d}].0 = c.mem.rf64({ea_d});"),
            Lfdx => w!(out, "c.f[{d}].0 = c.mem.rf64({ea_x});"),
            Lfdu => w!(out, "{{ let ea = {ea_d}; c.f[{d}].0 = c.mem.rf64(ea); c.r[{a}] = ea; }}"),
            Lfdux => w!(out, "{{ let ea = {ea_x}; c.f[{d}].0 = c.mem.rf64(ea); c.r[{a}] = ea; }}"),
            Stfs => w!(out, "c.mem.wf32({ea_d}, c.f[{s}].0 as f32);"),
            Stfsx => w!(out, "c.mem.wf32({ea_x}, c.f[{s}].0 as f32);"),
            Stfsu => w!(out, "{{ let ea = {ea_d}; c.mem.wf32(ea, c.f[{s}].0 as f32); c.r[{a}] = ea; }}"),
            Stfsux => w!(out, "{{ let ea = {ea_x}; c.mem.wf32(ea, c.f[{s}].0 as f32); c.r[{a}] = ea; }}"),
            Stfd => w!(out, "c.mem.wf64({ea_d}, c.f[{s}].0);"),
            Stfdx => w!(out, "c.mem.wf64({ea_x}, c.f[{s}].0);"),
            Stfdu => w!(out, "{{ let ea = {ea_d}; c.mem.wf64(ea, c.f[{s}].0); c.r[{a}] = ea; }}"),
            Stfdux => w!(out, "{{ let ea = {ea_x}; c.mem.wf64(ea, c.f[{s}].0); c.r[{a}] = ea; }}"),
            Stfiwx => w!(out, "c.mem.w32({ea_x}, c.f[{s}].0.to_bits() as u32);"),

            // ---- floating-point arithmetic ------------------------------------------------
            Fadd => w!(out, "c.f[{d}].0 = c.f[{a}].0 + c.f[{b}].0;"),
            Fsub => w!(out, "c.f[{d}].0 = c.f[{a}].0 - c.f[{b}].0;"),
            Fmul => w!(out, "c.f[{d}].0 = c.f[{a}].0 * c.f[{cc}].0;"),
            Fdiv => w!(out, "c.f[{d}].0 = c.f[{a}].0 / c.f[{b}].0;"),
            Fmadd => w!(out, "c.f[{d}].0 = c.f[{a}].0.mul_add(c.f[{cc}].0, c.f[{b}].0);"),
            Fmsub => w!(out, "c.f[{d}].0 = c.f[{a}].0.mul_add(c.f[{cc}].0, -c.f[{b}].0);"),
            Fnmadd => w!(out, "c.f[{d}].0 = -c.f[{a}].0.mul_add(c.f[{cc}].0, c.f[{b}].0);"),
            Fnmsub => w!(out, "c.f[{d}].0 = -c.f[{a}].0.mul_add(c.f[{cc}].0, -c.f[{b}].0);"),
            Fadds => w!(out, "c.f[{d}] = Ps::s(c.f[{a}].0 + c.f[{b}].0);"),
            Fsubs => w!(out, "c.f[{d}] = Ps::s(c.f[{a}].0 - c.f[{b}].0);"),
            Fmuls => w!(out, "c.f[{d}] = Ps::s(c.f[{a}].0 * c.f[{cc}].0);"),
            Fdivs => w!(out, "c.f[{d}] = Ps::s(c.f[{a}].0 / c.f[{b}].0);"),
            Fmadds => w!(out, "c.f[{d}] = Ps::s(c.f[{a}].0.mul_add(c.f[{cc}].0, c.f[{b}].0));"),
            Fmsubs => w!(out, "c.f[{d}] = Ps::s(c.f[{a}].0.mul_add(c.f[{cc}].0, -c.f[{b}].0));"),
            Fnmadds => w!(out, "c.f[{d}] = Ps::s(-c.f[{a}].0.mul_add(c.f[{cc}].0, c.f[{b}].0));"),
            Fnmsubs => w!(out, "c.f[{d}] = Ps::s(-c.f[{a}].0.mul_add(c.f[{cc}].0, -c.f[{b}].0));"),
            Fsel => w!(out, "c.f[{d}].0 = if c.f[{a}].0 >= 0.0 {{ c.f[{cc}].0 }} else {{ c.f[{b}].0 }};"),
            Fres => w!(out, "c.f[{d}] = Ps::s(1.0 / c.f[{b}].0);"),
            Frsqrte => w!(out, "c.f[{d}].0 = 1.0 / c.f[{b}].0.sqrt();"),
            Fabs => w!(out, "c.f[{d}].0 = c.f[{b}].0.abs();"),
            Fnabs => w!(out, "c.f[{d}].0 = -c.f[{b}].0.abs();"),
            Fneg => w!(out, "c.f[{d}].0 = -c.f[{b}].0;"),
            Fmr => w!(out, "c.f[{d}].0 = c.f[{b}].0;"),
            Frsp => w!(out, "c.f[{d}] = Ps::s(c.f[{b}].0);"),
            Fctiw => w!(out, "c.f[{d}].0 = ps::fctiw(c.f[{b}].0, c.fpscr);"),
            Fctiwz => w!(out, "c.f[{d}].0 = ps::fctiwz(c.f[{b}].0);"),
            Fcmpo | Fcmpu => w!(out, "c.cr[{}] = ps::fcmp(c.f[{a}].0, c.f[{b}].0);", ins.crfd()),
            Mffs => w!(out, "c.f[{d}].0 = f64::from_bits(0xfff8000000000000 | c.fpscr as u64);"),
            Mtfsf => w!(out, "c.mtfsf({:#x}, c.f[{b}].0.to_bits() as u32);", ins.fm()),
            Mtfsfi => w!(out, "c.mtfsfi({}, {});", ins.crfd(), ins.fpscr_imm()),
            Mtfsb0 => w!(out, "c.mtfsb({d}, false);"),
            Mtfsb1 => w!(out, "c.mtfsb({d}, true);"),

            // ---- paired singles -----------------------------------------------------------
            PsqL => w!(out, "c.f[{d}] = c.psq_load({ea_q}, {}, {});", ins.psq_w(), ins.psq_gqr()),
            PsqLx => w!(out, "c.f[{d}] = c.psq_load({ea_x}, {}, {});", ins.psq_w(), ins.psq_gqr()),
            PsqLu => w!(
                out,
                "{{ let ea = {ea_q}; c.f[{d}] = c.psq_load(ea, {}, {}); c.r[{a}] = ea; }}",
                ins.psq_w(),
                ins.psq_gqr()
            ),
            PsqLux => w!(
                out,
                "{{ let ea = {ea_x}; c.f[{d}] = c.psq_load(ea, {}, {}); c.r[{a}] = ea; }}",
                ins.psq_w(),
                ins.psq_gqr()
            ),
            PsqSt => w!(out, "c.psq_store({ea_q}, c.f[{s}], {}, {});", ins.psq_w(), ins.psq_gqr()),
            PsqStx => w!(out, "c.psq_store({ea_x}, c.f[{s}], {}, {});", ins.psq_w(), ins.psq_gqr()),
            PsqStu => w!(
                out,
                "{{ let ea = {ea_q}; c.psq_store(ea, c.f[{s}], {}, {}); c.r[{a}] = ea; }}",
                ins.psq_w(),
                ins.psq_gqr()
            ),
            PsqStux => w!(
                out,
                "{{ let ea = {ea_x}; c.psq_store(ea, c.f[{s}], {}, {}); c.r[{a}] = ea; }}",
                ins.psq_w(),
                ins.psq_gqr()
            ),
            PsAdd => w!(out, "c.f[{d}] = ps::add(c.f[{a}], c.f[{b}]);"),
            PsSub => w!(out, "c.f[{d}] = ps::sub(c.f[{a}], c.f[{b}]);"),
            PsDiv => w!(out, "c.f[{d}] = ps::div(c.f[{a}], c.f[{b}]);"),
            PsMul => w!(out, "c.f[{d}] = ps::mul(c.f[{a}], c.f[{cc}]);"),
            PsMuls0 => w!(out, "c.f[{d}] = ps::muls0(c.f[{a}], c.f[{cc}]);"),
            PsMuls1 => w!(out, "c.f[{d}] = ps::muls1(c.f[{a}], c.f[{cc}]);"),
            PsMadd | PsMsub | PsNmadd | PsNmsub | PsSum0 | PsSum1 | PsMadds0 | PsMadds1 | PsSel => {
                let name = &ins.op.mnemonic()[3..];
                w!(out, "c.f[{d}] = ps::{name}(c.f[{a}], c.f[{cc}], c.f[{b}]);");
            }
            PsRes | PsRsqrte | PsNeg | PsAbs | PsNabs => {
                let name = &ins.op.mnemonic()[3..];
                w!(out, "c.f[{d}] = ps::{name}(c.f[{b}]);");
            }
            PsMr => w!(out, "c.f[{d}] = c.f[{b}];"),
            PsMerge00 => w!(out, "c.f[{d}] = Ps(c.f[{a}].0, c.f[{b}].0);"),
            PsMerge01 => w!(out, "c.f[{d}] = Ps(c.f[{a}].0, c.f[{b}].1);"),
            PsMerge10 => w!(out, "c.f[{d}] = Ps(c.f[{a}].1, c.f[{b}].0);"),
            PsMerge11 => w!(out, "c.f[{d}] = Ps(c.f[{a}].1, c.f[{b}].1);"),
            PsCmpo0 | PsCmpu0 => w!(out, "c.cr[{}] = ps::fcmp(c.f[{a}].0, c.f[{b}].0);", ins.crfd()),
            PsCmpo1 | PsCmpu1 => w!(out, "c.cr[{}] = ps::fcmp(c.f[{a}].1, c.f[{b}].1);", ins.crfd()),
        }

        // Record forms and overflow-enabled forms.
        match ins.op {
            Add | Addc | Adde | Addme | Addze | Subf | Subfc | Subfe | Subfme | Subfze | Neg | Mullw
            | Divw | Divwu => {
                // XER[OV] (and SO) from the operands as they were and the result; before CR0,
                // which takes SO with it.
                if ins.oe() {
                    let one = matches!(ins.op, Addme | Addze | Subfme | Subfze | Neg);
                    let operands = if one { format!("{{ let ova = c.r[{a}]; ") } else { format!("{{ let (ova, ovb) = (c.r[{a}], c.r[{b}]); ") };
                    out.insert_str(start, &operands);
                    let overflowed = match ins.op {
                        Add | Addc | Adde => format!("Cpu::add_overflowed(ova, ovb, c.r[{d}])"),
                        Addme => format!("Cpu::add_overflowed(ova, 0xffffffff, c.r[{d}])"),
                        Addze => format!("Cpu::add_overflowed(ova, 0, c.r[{d}])"),
                        Subf | Subfc | Subfe => format!("Cpu::add_overflowed(!ova, ovb, c.r[{d}])"),
                        Subfme => format!("Cpu::add_overflowed(!ova, 0xffffffff, c.r[{d}])"),
                        Subfze => format!("Cpu::add_overflowed(!ova, 0, c.r[{d}])"),
                        Neg => "ova == 0x8000_0000".to_string(),
                        Mullw => "Cpu::mullw_overflowed(ova, ovb)".to_string(),
                        Divw => "Cpu::divw_overflowed(ova, ovb)".to_string(),
                        _ => "ovb == 0".to_string(), // divwu
                    };
                    w!(out, " c.set_ov({overflowed});");
                }
                if ins.rc() {
                    w!(out, " c.cr0(c.r[{d}]);");
                }
                if ins.oe() {
                    out.push_str(" }");
                }
            }
            Mulhw | Mulhwu if ins.rc() => w!(out, " c.cr0(c.r[{d}]);"),
            And | Andc | Or | Orc | Xor | Nand | Nor | Eqv | Cntlzw | Extsb | Extsh | Rlwinm | Rlwimi
            | Rlwnm | Slw | Srw | Sraw | Srawi
                if ins.rc() =>
            {
                w!(out, " c.cr0(c.r[{a}]);")
            }
            Fadd | Fsub | Fmul | Fdiv | Fmadd | Fmsub | Fnmadd | Fnmsub | Fadds | Fsubs | Fmuls | Fdivs
            | Fmadds | Fmsubs | Fnmadds | Fnmsubs | Fsel | Fres | Frsqrte | Fabs | Fnabs | Fneg | Fmr
            | Frsp | Fctiw | Fctiwz | Mffs | Mtfsf | Mtfsfi | Mtfsb0 | Mtfsb1
                if ins.rc() =>
            {
                w!(out, " c.cr1_fp();")
            }
            _ => {}
        }
        false
    }

    /// `bc`, `bclr`, `bcctr`: conditional (or unconditional) branches, returns and indirect jumps.
    fn emit_conditional(&mut self, ins: &Ins, out: &mut String) -> bool {
        let (bo, bi) = (ins.bo(), ins.bi());
        let addr = ins.addr;
        let ret = addr.wrapping_add(4);

        let mut tests: Vec<String> = Vec::new();
        if bo & 4 == 0 {
            // CTR is decremented whether or not the branch is taken.
            out.push_str("c.ctr = c.ctr.wrapping_sub(1); ");
            tests.push(if bo & 2 != 0 { "c.ctr == 0".into() } else { "c.ctr != 0".into() });
        }
        if bo & 16 == 0 {
            let (field, mask) = (bi >> 2, 8 >> (bi & 3));
            let want = if bo & 8 != 0 { "!=" } else { "==" };
            tests.push(format!("c.cr[{field}] & {mask} {want} 0"));
        }
        let always = tests.is_empty();

        // What happens when the branch is taken, and whether that leaves the function.
        let (action, leaves) = match (ins.op, ins.lk()) {
            (Op::Bc, false) => (self.goto(ins.branch_target().unwrap(), addr), true),
            (Op::Bc, true) => (self.call(ins.branch_target().unwrap(), ret), false),
            (Op::Bclr, false) => ("return;".to_string(), true),
            (Op::Bclr, true) => (format!("{{ let t = c.lr; c.lr = {ret:#x}; c.call_indirect(t); }}"), false),
            (Op::Bcctr, true) => (format!("c.lr = {ret:#x}; c.call_indirect(c.ctr);"), false),
            _ => (self.indirect_jump(addr), true),
        };

        if always {
            out.push_str(&action);
            leaves
        } else {
            w!(out, "if {} {{ {action} }}", tests.join(" && "));
            false
        }
    }

    /// `bctr`: a switch dispatch if its table was recovered, otherwise an indirect tail call.
    fn indirect_jump(&mut self, addr: u32) -> String {
        let Some(table) = self.analysis.jump_tables.get(&addr) else {
            return "c.call_indirect(c.ctr); return;".to_string();
        };
        let targets: BTreeSet<u32> = table.targets.iter().copied().collect();
        let mut code = String::from("match c.ctr { ");
        for target in targets {
            let goto = self.goto(target, addr);
            w!(code, "{target:#x} => {{ {goto} }} ");
        }
        code.push_str("_ => { c.call_indirect(c.ctr); return; } }");
        code
    }

    /// `f`, the `number`th function of the table.
    fn function(&mut self, f: &Function, number: usize, out: &mut String) {
        self.index = f.blocks.iter().enumerate().map(|(i, b)| (b.start, i)).collect();
        self.uses_blocks = false;

        let mut arms: Vec<String> = Vec::with_capacity(f.blocks.len());
        for block in &f.blocks {
            let mut body = String::new();
            let mut ended = false;
            for addr in (block.start..block.end).step_by(4) {
                let ins = self.analysis.code.ins(addr).expect("block instruction is code");
                body.push_str("\n            ");
                let before = body.len();
                ended = self.emit(&ins, &mut body);
                if body.len() == before {
                    body.truncate(before - "\n            ".len());
                }
                self.stats.instructions += 1;
            }
            if !ended {
                // Running on into the next block closes no loop: nothing polls there. (Every loop
                // has a branch back, or to itself, and that one does.)
                let on = match self.index.get(&block.end) {
                    Some(&bb) => {
                        self.uses_blocks = true;
                        format!("bb = {bb}; continue;")
                    }
                    None => self.goto(block.end, block.end),
                };
                w!(body, "\n            {on}");
            }
            arms.push(body);
        }

        let mut name = self.region.function_name(f.entry);
        if let Some(hook) = self.config.hooks.get(&f.entry) {
            // Callers reach the hook; the translated original stays available to it.
            w!(out, "\n#[unsafe(no_mangle)]\npub fn {name}(c: &mut Cpu) {{\n    hle_{hook}(c);\n}}\n");
            self.hooks_used.insert(hook.clone());
            self.stats.hooked += 1;
            name = format!("orig_{name}");
        }
        w!(out, "\n#[unsafe(no_mangle)]\npub fn {name}(c: &mut Cpu) {{");
        if !self.config.hooks.contains_key(&f.entry) {
            // A function whose code a mod changed runs from memory (a hooked one stays the hook).
            w!(out, "\n    if sb4_runtime::patched({number}) && sb4_runtime::interp_redirect(c, {:#x}) {{ return; }}", f.entry);
        }
        if f.blocks.len() == 1 && !self.uses_blocks {
            // Straight-line function: no dispatch loop needed.
            out.push_str(&arms[0].replace("\n            ", "\n    "));
            out.push_str("\n}\n");
        } else {
            let entry = self.index[&f.entry];
            w!(out, "\n    let mut bb: u32 = {entry};\n    loop {{\n        match bb {{");
            for (i, (block, body)) in f.blocks.iter().zip(&arms).enumerate() {
                w!(out, "\n        {i} => {{ // {:08x}{body}\n        }}", block.start);
            }
            out.push_str("\n        _ => unreachable!(),\n        }\n    }\n}\n");
        }
    }
}

/// The end of the table crate's ranges, and the look-up in them. It is done as the game is
/// compiled: an address with no counterpart stops that.
const AT: &str = "\
];

/// Where what is at `address` of the American version is in this one.
pub const fn at(address: u32) -> u32 {
    match here(address) {
        Some(moved) => moved,
        None => panic!(\"this version of the game has no counterpart of that address\"),
    }
}

/// [`at`], for an address that may have no counterpart.
pub const fn here(address: u32) -> Option<u32> {
    let mut i = 0;
    while i < RANGES.len() {
        let (low, high, moved) = RANGES[i];
        if low <= address && address < high {
            return Some(address.wrapping_add(moved));
        }
        i += 1;
    }
    None
}

/// Where what is at `address` of this version is in the American one.
pub const fn american(address: u32) -> Option<u32> {
    let mut i = 0;
    while i < RANGES.len() {
        let (low, high, moved) = RANGES[i];
        let there = address.wrapping_sub(moved);
        if low <= there && there < high {
            return Some(there);
        }
        i += 1;
    }
    None
}

";

const PART_HEADER: &str = "\
//! Generated by `sb4 recompile`. Do not edit; regenerate instead.
#![allow(unused_mut, unused_variables, unused_assignments, unused_parens, unused_imports, unreachable_code)]
#![allow(clippy::all)]

use sb4_runtime::{Cpu, Ps, ps};
";

fn write_if_changed(path: &Path, content: &str, stats: &mut GenStats) -> io::Result<()> {
    stats.source_bytes += content.len() as u64;
    if fs::read(path).is_ok_and(|old| old == content.as_bytes()) {
        stats.files_unchanged += 1;
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    stats.files_written += 1;
    Ok(())
}

fn part_name(i: usize) -> String {
    format!("p{i:03}")
}

/// Generates the code crates and the function-table crate under `out_dir`.
pub fn generate(analysis: &Analysis, entry_point: u32, out_dir: &Path, options: &Options) -> io::Result<GenStats> {
    let mut stats = GenStats { functions: analysis.functions.len(), ..GenStats::default() };
    // (The runtime keeps one bit for each, `sb4_runtime::MOST_FUNCTIONS`.)
    if analysis.functions.len() > MOST_FUNCTIONS {
        return Err(io::Error::other(format!("{} functions, more than the runtime's {MOST_FUNCTIONS}", analysis.functions.len())));
    }
    let number: HashMap<u32, usize> = analysis.functions.iter().enumerate().map(|(i, f)| (f.entry, i)).collect();

    // Split functions (already in address order) into parts of roughly equal instruction count.
    let total: u64 = analysis.functions.iter().map(|f| f.instruction_count() as u64).sum();
    let per_part = (total / options.parts.max(1) as u64).max(1);
    let mut parts: Vec<Vec<&Function>> = vec![Vec::new()];
    let mut filled = 0u64;
    for f in &analysis.functions {
        if filled >= per_part && parts.len() < options.parts {
            parts.push(Vec::new());
            filled = 0;
        }
        filled += f.instruction_count() as u64;
        parts.last_mut().unwrap().push(f);
    }
    stats.parts = parts.len();

    let mut owner: HashMap<u32, usize> = HashMap::new();
    for (i, part) in parts.iter().enumerate() {
        for f in part {
            owner.insert(f.entry, i);
        }
    }

    for (i, part) in parts.iter().enumerate() {
        let mut callees = BTreeSet::new();
        let mut hooks_used = BTreeSet::new();
        let mut body = String::new();
        for f in part {
            let mut generator = FnGen {
                analysis,
                config: &options.config,
                region: &options.region,
                hooks_used: &mut hooks_used,
                index: HashMap::new(),
                callees: &mut callees,
                stats: &mut stats,
                uses_blocks: false,
            };
            generator.function(f, number[&f.entry], &mut body);
        }

        let mut source = String::with_capacity(body.len() + 4096);
        source.push_str(PART_HEADER);
        let external: Vec<u32> = callees.into_iter().filter(|addr| owner[addr] != i).collect();
        if !external.is_empty() || !hooks_used.is_empty() {
            source.push_str("\nunsafe extern \"Rust\" {\n");
            for addr in external {
                w!(source, "    safe fn {}(c: &mut Cpu);\n", options.region.function_name(addr));
            }
            for hook in &hooks_used {
                w!(source, "    safe fn hle_{hook}(c: &mut Cpu);\n");
            }
            source.push_str("}\n");
        }
        source.push_str(&body);

        let dir = out_dir.join(part_name(i));
        let manifest = format!(
            "[package]\nname = \"sb4-code-{}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\ndoctest = false\ntest = false\n\n[dependencies]\nsb4-runtime = {{ path = \"{}\" }}\n",
            part_name(i),
            options.runtime_path
        );
        write_if_changed(&dir.join("Cargo.toml"), &manifest, &mut stats)?;
        write_if_changed(&dir.join("src").join("lib.rs"), &source, &mut stats)?;
    }

    // Remove part crates left over from a run with more parts.
    if let Ok(read) = fs::read_dir(out_dir) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let stale = name.len() == 4
                && name.starts_with('p')
                && name[1..].parse::<usize>().is_ok_and(|n| n >= parts.len());
            if stale {
                fs::remove_dir_all(entry.path())?;
            }
        }
    }

    // The table crate: every function by guest address.
    let mut table = String::from(
        "//! Generated by `sb4 recompile`. Do not edit; regenerate instead.\n\nuse sb4_runtime::GuestFn;\n\n",
    );
    w!(table, "/// Guest address of the program entry point.\npub const ENTRY_POINT: u32 = {entry_point:#x};\n\n");
    w!(table, "/// The game ID of the version this was made from.\npub const GAME_ID: &str = {:?};\n\n", options.region.game);
    w!(table, "/// From, up to and how much further on: where the American version's addresses are in this one.\nconst RANGES: &[(u32, u32, u32)] = &[\n");
    for (low, high, moved) in options.region.ranges() {
        w!(table, "    ({low:#x}, {high:#x}, {moved:#x}),\n");
    }
    table.push_str(AT);
    w!(
        table,
        "/// Every recompiled function with its guest address, in address order.\npub static FUNCTIONS: [(u32, GuestFn); {}] = [\n",
        analysis.functions.len()
    );
    for f in &analysis.functions {
        w!(table, "    ({:#x}, sb4_code_{}::{}),\n", f.entry, part_name(owner[&f.entry]), options.region.function_name(f.entry));
    }
    table.push_str("];\n");

    // For the interpreter, which runs code a mod changed: where each function's code is, and
    // the branches the recompiled code treats as more than branches.
    let mut code: Vec<(u32, u32, usize)> = Vec::new();
    for (i, f) in analysis.functions.iter().enumerate() {
        // A hooked function is always the hook, however it is reached: never run from memory.
        if options.config.hooks.contains_key(&f.entry) {
            continue;
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for block in &f.blocks {
            match ranges.last_mut() {
                Some(last) if last.1 == block.start => last.1 = block.end,
                _ => ranges.push((block.start, block.end)),
            }
        }
        code.extend(ranges.into_iter().map(|(start, end)| (start, end, i)));
    }
    code.sort_unstable();
    w!(
        table,
        "\n/// Where each function's code is: from, up to, and its place in `FUNCTIONS`, by where it starts.\n/// (Code may be more than one function's.)\npub static CODE: [(u32, u32, u32); {}] = [\n",
        code.len()
    );
    for (start, end, i) in &code {
        w!(table, "    ({start:#x}, {end:#x}, {i}),\n");
    }
    table.push_str("];\n");
    let list = |table: &mut String, doc: &str, name: &str, set: &BTreeSet<u32>| {
        w!(table, "\n/// {doc}\npub static {name}: [u32; {}] = [", set.len());
        for addr in set {
            w!(table, "{addr:#x}, ");
        }
        table.push_str("];\n");
    };
    list(&mut table, "Calls after which the recompiled code returns: their callee does not come back.", "NORETURN", &options.config.noreturn);
    list(&mut table, "Branches of loops that only wait for an interrupt.", "IDLE", &options.config.idle);

    let mut manifest = format!(
        "[package]\nname = \"sb4-code\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\ndoctest = false\ntest = false\n\n[dependencies]\nsb4-runtime = {{ path = \"{}\" }}\n",
        options.runtime_path
    );
    for i in 0..parts.len() {
        w!(manifest, "sb4-code-{0} = {{ path = \"../{0}\" }}\n", part_name(i));
    }
    let dir = out_dir.join("table");
    write_if_changed(&dir.join("Cargo.toml"), &manifest, &mut stats)?;
    write_if_changed(&dir.join("src").join("lib.rs"), &table, &mut stats)?;

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `addo.`, `subfo`, `nego` and `divwuo` and their plain forms.
    fn xo(d: u32, a: u32, b: u32, xo: u32, oe: bool, rc: bool) -> u32 {
        31 << 26 | d << 21 | a << 16 | b << 11 | (oe as u32) << 10 | xo << 1 | rc as u32
    }

    /// `make` with a generator for a program of one function: `code`, then `blr`.
    fn generated(code: &[u32], make: impl FnOnce(&mut FnGen, &Analysis, u32)) -> GenStats {
        let base = 0x8000_4000u32;
        let mut d = vec![0u8; 0x100];
        let put = |d: &mut Vec<u8>, off: usize, v: u32| d[off..off + 4].copy_from_slice(&v.to_be_bytes());
        put(&mut d, 0x00, 0x100);
        put(&mut d, 0x48, base);
        put(&mut d, 0x90, 4 * code.len() as u32 + 4);
        put(&mut d, 0xE0, base);
        d.extend(code.iter().flat_map(|ins| ins.to_be_bytes()));
        d.extend(0x4E80_0020u32.to_be_bytes());
        let analysis = Analysis::run(&sb4_dol::Dol::parse(d).unwrap());
        let (config, region) = (Config::default(), RegionMap::default());
        let (mut hooks, mut callees, mut stats) = (BTreeSet::new(), BTreeSet::new(), GenStats::default());
        let mut generator = FnGen {
            analysis: &analysis,
            config: &config,
            region: &region,
            hooks_used: &mut hooks,
            index: HashMap::new(),
            callees: &mut callees,
            stats: &mut stats,
            uses_blocks: false,
        };
        make(&mut generator, &analysis, base);
        stats
    }

    fn emitted(code: u32) -> (String, GenStats) {
        let mut out = String::new();
        let stats = generated(&[code], |generator, _, base| {
            generator.emit(&Ins::new(code, base), &mut out);
        });
        (out, stats)
    }

    #[test]
    fn a_loop_polls_where_it_goes_back_and_nowhere_else() {
        // li r3, 4; then addi r3, r3, -1; cmpwi r3, 0; bne back to the addi; and blr.
        let mut out = String::new();
        generated(&[0x3860_0004, 0x3863_FFFF, 0x2C03_0000, 0x4082_FFF8], |generator, analysis, _| {
            generator.function(&analysis.functions[0], 0, &mut out);
        });
        assert_eq!(out.matches("bb = 1; continue;").count(), 2, "from above and from its end: {out}");
        assert_eq!(out.matches("c.poll(); bb = 1; continue;").count(), 1, "{out}");
        assert_eq!(out.matches("c.poll()").count(), 1, "{out}");
        // A branch to itself waits in a loop too.
        let mut out = String::new();
        generated(&[0x4182_0000], |generator, analysis, _| generator.function(&analysis.functions[0], 0, &mut out));
        assert_eq!(out.matches("c.poll()").count(), 1, "{out}");
    }

    #[test]
    fn overflow_enabled_arithmetic_keeps_its_operands_and_sets_ov_before_cr0() {
        // addo. r3, r3, r4: the operands are read before r3 is overwritten.
        let (code, stats) = emitted(xo(3, 3, 4, 266, true, true));
        assert_eq!(
            code,
            "{ let (ova, ovb) = (c.r[3], c.r[4]); c.r[3] = c.r[3].wrapping_add(c.r[4]); c.set_ov(Cpu::add_overflowed(ova, ovb, c.r[3])); c.cr0(c.r[3]); }"
        );
        assert!(stats.unimplemented.is_empty());
        // subfo r5, r6, r7: r7 - r6, the complement of r6 added.
        assert!(emitted(xo(5, 6, 7, 40, true, false)).0.ends_with("c.set_ov(Cpu::add_overflowed(!ova, ovb, c.r[5])); }"));
        // nego r3, r3: one operand.
        assert!(emitted(xo(3, 3, 0, 104, true, false)).0.starts_with("{ let ova = c.r[3]; "));
        // divwuo r3, r4, r5.
        assert!(emitted(xo(3, 4, 5, 459, true, false)).0.contains("c.set_ov(ovb == 0)"));
        // Without OE, nothing is added.
        assert_eq!(emitted(xo(3, 3, 4, 266, false, true)).0, "c.r[3] = c.r[3].wrapping_add(c.r[4]); c.cr0(c.r[3]);");
    }
}
