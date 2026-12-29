//! Text disassembly (`Display` for [`Ins`]), using the common simplified mnemonics.

use crate::ins::{Ins, spr};
use crate::op::Op;
use std::fmt;

fn spr_name(n: u32) -> Option<&'static str> {
    Some(match n {
        spr::XER => "xer",
        spr::LR => "lr",
        spr::CTR => "ctr",
        _ => return None,
    })
}

impl Ins {
    fn fmt_cond_branch(&self, f: &mut fmt::Formatter<'_>, suffix: &str, target: Option<u32>) -> fmt::Result {
        let (bo, bi) = (self.bo(), self.bi());
        let lk = if self.lk() { "l" } else { "" };
        let aa = if suffix.is_empty() && self.aa() { "a" } else { "" };
        let no_cond = bo & 0x10 != 0;
        let no_ctr = bo & 0x04 != 0;
        let cond_true = bo & 0x08 != 0;
        let ctr = if bo & 0x02 != 0 { "z" } else { "nz" };
        let cond = match (bi & 3, cond_true) {
            (0, true) => "lt",
            (0, false) => "ge",
            (1, true) => "gt",
            (1, false) => "le",
            (2, true) => "eq",
            (2, false) => "ne",
            (_, true) => "so",
            (_, false) => "ns",
        };
        let mut operands: Vec<String> = Vec::new();
        let mnemonic = if no_cond && no_ctr {
            format!("b{suffix}{lk}{aa}")
        } else if no_ctr {
            if bi >> 2 != 0 {
                operands.push(format!("cr{}", bi >> 2));
            }
            format!("b{cond}{suffix}{lk}{aa}")
        } else if no_cond {
            format!("bd{ctr}{suffix}{lk}{aa}")
        } else {
            operands.push(bi.to_string());
            format!("bd{ctr}{}{suffix}{lk}{aa}", if cond_true { "t" } else { "f" })
        };
        if let Some(t) = target {
            operands.push(format!("{t:#010x}"));
        }
        if operands.is_empty() { f.write_str(&mnemonic) } else { write!(f, "{mnemonic} {}", operands.join(", ")) }
    }
}

impl fmt::Display for Ins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Op::*;
        let (d, a, b, c) = (self.d(), self.a(), self.b(), self.c());
        let name = self.op.mnemonic();
        let dot = if self.rc() { "." } else { "" };
        let o = if self.oe() { "o" } else { "" };
        let simm = self.simm();
        let uimm = self.uimm();
        match self.op {
            Illegal => write!(f, ".long {:#010x}", self.code),

            Add | Addc | Adde | Divw | Divwu | Mullw | Subf | Subfc | Subfe => {
                write!(f, "{name}{o}{dot} r{d}, r{a}, r{b}")
            }
            Mulhw | Mulhwu => write!(f, "{name}{dot} r{d}, r{a}, r{b}"),
            Addme | Addze | Neg | Subfme | Subfze => write!(f, "{name}{o}{dot} r{d}, r{a}"),
            Addi if a == 0 => write!(f, "li r{d}, {simm}"),
            Addis if a == 0 => write!(f, "lis r{d}, {uimm:#x}"),
            Addi | Addis | Addic | AddicRc | Mulli | Subfic => write!(f, "{name} r{d}, r{a}, {simm}"),

            Cmpi | Cmpli | Cmp | Cmpl => {
                let crf = self.crfd();
                let cr = if crf != 0 { format!("cr{crf}, ") } else { String::new() };
                match self.op {
                    Cmpi => write!(f, "cmpwi {cr}r{a}, {simm}"),
                    Cmpli => write!(f, "cmplwi {cr}r{a}, {uimm:#x}"),
                    Cmp => write!(f, "cmpw {cr}r{a}, r{b}"),
                    _ => write!(f, "cmplw {cr}r{a}, r{b}"),
                }
            }

            Or if d == b => write!(f, "mr{dot} r{a}, r{d}"),
            Nor if d == b => write!(f, "not{dot} r{a}, r{d}"),
            And | Andc | Eqv | Nand | Nor | Or | Orc | Xor | Slw | Sraw | Srw => {
                write!(f, "{name}{dot} r{a}, r{d}, r{b}")
            }
            Ori if self.code == 0x6000_0000 => f.write_str("nop"),
            AndiRc | AndisRc | Ori | Oris | Xori | Xoris => write!(f, "{name} r{a}, r{d}, {uimm:#x}"),
            Cntlzw | Extsb | Extsh => write!(f, "{name}{dot} r{a}, r{d}"),
            Srawi => write!(f, "srawi{dot} r{a}, r{d}, {}", self.sh()),
            Rlwinm => {
                let (sh, mb, me) = (self.sh(), self.mb(), self.me());
                if sh == 0 && me == 31 {
                    write!(f, "clrlwi{dot} r{a}, r{d}, {mb}")
                } else if me == 31 && mb != 0 && sh == 32 - mb {
                    write!(f, "srwi{dot} r{a}, r{d}, {mb}")
                } else if mb == 0 && me == 31 - sh {
                    write!(f, "slwi{dot} r{a}, r{d}, {sh}")
                } else if mb == 0 && me == 31 {
                    write!(f, "rotlwi{dot} r{a}, r{d}, {sh}")
                } else {
                    write!(f, "rlwinm{dot} r{a}, r{d}, {sh}, {mb}, {me}")
                }
            }
            Rlwimi => write!(f, "rlwimi{dot} r{a}, r{d}, {}, {}, {}", self.sh(), self.mb(), self.me()),
            Rlwnm => write!(f, "rlwnm{dot} r{a}, r{d}, r{b}, {}, {}", self.mb(), self.me()),

            B => {
                let lk = if self.lk() { "l" } else { "" };
                let aa = if self.aa() { "a" } else { "" };
                write!(f, "b{lk}{aa} {:#010x}", self.branch_target().unwrap())
            }
            Bc => self.fmt_cond_branch(f, "", self.branch_target()),
            Bclr => self.fmt_cond_branch(f, "lr", None),
            Bcctr => self.fmt_cond_branch(f, "ctr", None),

            Crand | Crandc | Creqv | Crnand | Crnor | Cror | Crorc | Crxor => {
                write!(f, "{name} {d}, {a}, {b}")
            }
            Mcrf | Mcrfs => write!(f, "{name} cr{}, cr{}", self.crfd(), self.crfs()),
            Mcrxr => write!(f, "mcrxr cr{}", self.crfd()),
            Mfcr | Mfmsr => write!(f, "{name} r{d}"),
            Mtcrf => write!(f, "mtcrf {:#x}, r{d}", self.crm()),
            Mtmsr => write!(f, "mtmsr r{d}"),

            Sc | Rfi | Isync | Sync | Eieio | Tlbsync => f.write_str(name),
            Tw => write!(f, "tw {d}, r{a}, r{b}"),
            Twi => write!(f, "twi {d}, r{a}, {simm}"),
            Mfspr => match spr_name(self.spr()) {
                Some(s) => write!(f, "mf{s} r{d}"),
                None => write!(f, "mfspr r{d}, {}", self.spr()),
            },
            Mtspr => match spr_name(self.spr()) {
                Some(s) => write!(f, "mt{s} r{d}"),
                None => write!(f, "mtspr {}, r{d}", self.spr()),
            },
            Mftb => write!(f, "mftb r{d}, {}", self.spr()),
            Mfsr => write!(f, "mfsr r{d}, {}", self.sr()),
            Mtsr => write!(f, "mtsr {}, r{d}", self.sr()),
            Mfsrin | Mtsrin => write!(f, "{name} r{d}, r{b}"),
            Tlbie => write!(f, "tlbie r{b}"),

            Dcbf | Dcbi | Dcbst | Dcbt | Dcbtst | Dcbz | DcbzL | Icbi => write!(f, "{name} r{a}, r{b}"),

            Lbz | Lbzu | Lha | Lhau | Lhz | Lhzu | Lmw | Lwz | Lwzu | Stb | Stbu | Sth | Sthu
            | Stmw | Stw | Stwu => write!(f, "{name} r{d}, {simm}(r{a})"),
            Lbzux | Lbzx | Lhaux | Lhax | Lhbrx | Lhzux | Lhzx | Lswx | Lwarx | Lwbrx | Lwzux
            | Lwzx | Stbux | Stbx | Sthbrx | Sthux | Sthx | Stswx | Stwbrx | StwcxRc | Stwux
            | Stwx | Eciwx | Ecowx => write!(f, "{name} r{d}, r{a}, r{b}"),
            Lswi | Stswi => write!(f, "{name} r{d}, r{a}, {b}"),

            Lfd | Lfdu | Lfs | Lfsu | Stfd | Stfdu | Stfs | Stfsu => {
                write!(f, "{name} f{d}, {simm}(r{a})")
            }
            Lfdux | Lfdx | Lfsux | Lfsx | Stfdux | Stfdx | Stfiwx | Stfsux | Stfsx => {
                write!(f, "{name} f{d}, r{a}, r{b}")
            }

            Fadd | Fadds | Fsub | Fsubs | Fdiv | Fdivs => write!(f, "{name}{dot} f{d}, f{a}, f{b}"),
            Fmul | Fmuls => write!(f, "{name}{dot} f{d}, f{a}, f{c}"),
            Fmadd | Fmadds | Fmsub | Fmsubs | Fnmadd | Fnmadds | Fnmsub | Fnmsubs | Fsel => {
                write!(f, "{name}{dot} f{d}, f{a}, f{c}, f{b}")
            }
            Fabs | Fmr | Fnabs | Fneg | Frsp | Fctiw | Fctiwz | Fres | Frsqrte => {
                write!(f, "{name}{dot} f{d}, f{b}")
            }
            Fcmpo | Fcmpu => write!(f, "{name} cr{}, f{a}, f{b}", self.crfd()),
            Mffs => write!(f, "mffs{dot} f{d}"),
            Mtfsb0 | Mtfsb1 => write!(f, "{name}{dot} {d}"),
            Mtfsf => write!(f, "mtfsf{dot} {:#x}, f{b}", self.fm()),
            Mtfsfi => write!(f, "mtfsfi{dot} cr{}, {}", self.crfd(), self.fpscr_imm()),

            PsqL | PsqLu | PsqSt | PsqStu => write!(
                f,
                "{name} f{d}, {}(r{a}), {}, qr{}",
                self.psq_disp(),
                self.psq_w() as u32,
                self.psq_gqr()
            ),
            PsqLx | PsqLux | PsqStx | PsqStux => write!(
                f,
                "{name} f{d}, r{a}, r{b}, {}, qr{}",
                self.psq_w() as u32,
                self.psq_gqr()
            ),
            PsAdd | PsSub | PsDiv | PsMerge00 | PsMerge01 | PsMerge10 | PsMerge11 => {
                write!(f, "{name}{dot} f{d}, f{a}, f{b}")
            }
            PsMul | PsMuls0 | PsMuls1 => write!(f, "{name}{dot} f{d}, f{a}, f{c}"),
            PsMadd | PsMsub | PsNmadd | PsNmsub | PsSel | PsSum0 | PsSum1 | PsMadds0 | PsMadds1 => {
                write!(f, "{name}{dot} f{d}, f{a}, f{c}, f{b}")
            }
            PsAbs | PsMr | PsNabs | PsNeg | PsRes | PsRsqrte => write!(f, "{name}{dot} f{d}, f{b}"),
            PsCmpo0 | PsCmpo1 | PsCmpu0 | PsCmpu1 => write!(f, "{name} cr{}, f{a}, f{b}", self.crfd()),
        }
    }
}
