//! A decoded instruction with operand field accessors.
//!
//! Field positions use the PowerPC convention where bit 0 is the most significant bit.

use crate::op::{Op, decode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ins {
    pub addr: u32,
    pub code: u32,
    pub op: Op,
}

/// Special-purpose register numbers used by `mfspr`/`mtspr`.
pub mod spr {
    pub const XER: u32 = 1;
    pub const LR: u32 = 8;
    pub const CTR: u32 = 9;
    pub const GQR0: u32 = 912;
}

impl Ins {
    pub fn new(code: u32, addr: u32) -> Ins {
        Ins { addr, code, op: decode(code) }
    }

    /// Bits 6–10: rD, rS, frD, frS, crbD, BO, or TO.
    #[inline]
    pub fn d(&self) -> usize {
        ((self.code >> 21) & 31) as usize
    }
    /// Bits 11–15: rA, frA, crbA, or BI.
    #[inline]
    pub fn a(&self) -> usize {
        ((self.code >> 16) & 31) as usize
    }
    /// Bits 16–20: rB, frB, crbB, SH, or NB.
    #[inline]
    pub fn b(&self) -> usize {
        ((self.code >> 11) & 31) as usize
    }
    /// Bits 21–25: frC or MB.
    #[inline]
    pub fn c(&self) -> usize {
        ((self.code >> 6) & 31) as usize
    }
    #[inline]
    pub fn simm(&self) -> i32 {
        self.code as i16 as i32
    }
    #[inline]
    pub fn uimm(&self) -> u32 {
        self.code & 0xFFFF
    }
    /// Record bit: update CR0 (integer) or CR1 (floating point).
    #[inline]
    pub fn rc(&self) -> bool {
        self.code & 1 != 0
    }
    /// Overflow-enable bit of XO-form arithmetic.
    #[inline]
    pub fn oe(&self) -> bool {
        self.code & 0x400 != 0
    }
    #[inline]
    pub fn lk(&self) -> bool {
        self.code & 1 != 0
    }
    #[inline]
    pub fn aa(&self) -> bool {
        self.code & 2 != 0
    }
    #[inline]
    pub fn sh(&self) -> u32 {
        (self.code >> 11) & 31
    }
    #[inline]
    pub fn mb(&self) -> u32 {
        (self.code >> 6) & 31
    }
    #[inline]
    pub fn me(&self) -> u32 {
        (self.code >> 1) & 31
    }
    /// Destination condition-register field (bits 6–8).
    #[inline]
    pub fn crfd(&self) -> usize {
        ((self.code >> 23) & 7) as usize
    }
    /// Source condition-register field (bits 11–13).
    #[inline]
    pub fn crfs(&self) -> usize {
        ((self.code >> 18) & 7) as usize
    }
    #[inline]
    pub fn bo(&self) -> u32 {
        (self.code >> 21) & 31
    }
    #[inline]
    pub fn bi(&self) -> u32 {
        (self.code >> 16) & 31
    }
    /// SPR/TBR number, with its two five-bit halves swapped back into order.
    #[inline]
    pub fn spr(&self) -> u32 {
        ((self.code >> 16) & 0x1F) | ((self.code >> 6) & 0x3E0)
    }
    /// `mtcrf` field mask.
    #[inline]
    pub fn crm(&self) -> u32 {
        (self.code >> 12) & 0xFF
    }
    /// `mtfsf` field mask.
    #[inline]
    pub fn fm(&self) -> u32 {
        (self.code >> 17) & 0xFF
    }
    /// `mtfsfi` immediate.
    #[inline]
    pub fn fpscr_imm(&self) -> u32 {
        (self.code >> 12) & 0xF
    }
    /// Segment register number.
    #[inline]
    pub fn sr(&self) -> u32 {
        (self.code >> 16) & 0xF
    }

    /// Mask for `rlwinm`/`rlwimi`/`rlwnm`: ones from bit MB through bit ME, wrapping if MB > ME.
    pub fn rotate_mask(&self) -> u32 {
        let (mb, me) = (self.mb(), self.me());
        let begin = 0xFFFF_FFFFu32 >> mb;
        let end = 0xFFFF_FFFFu32 << (31 - me);
        if mb <= me { begin & end } else { begin | end }
    }

    /// Displacement of `psq_l`/`psq_st` (12 bits, signed).
    #[inline]
    pub fn psq_disp(&self) -> i32 {
        ((self.code & 0xFFF) as i32) << 20 >> 20
    }
    /// W bit of a quantized load/store: true = one value, false = a pair.
    pub fn psq_w(&self) -> bool {
        match self.op {
            Op::PsqLx | Op::PsqLux | Op::PsqStx | Op::PsqStux => self.code & 0x400 != 0,
            _ => self.code & 0x8000 != 0,
        }
    }
    /// Graphics quantization register index of a quantized load/store.
    pub fn psq_gqr(&self) -> usize {
        match self.op {
            Op::PsqLx | Op::PsqLux | Op::PsqStx | Op::PsqStux => ((self.code >> 7) & 7) as usize,
            _ => ((self.code >> 12) & 7) as usize,
        }
    }

    /// Target of a direct branch (`b`, `bc`), or `None` for anything else.
    pub fn branch_target(&self) -> Option<u32> {
        let disp = match self.op {
            Op::B => ((self.code & 0x03FF_FFFC) as i32) << 6 >> 6,
            Op::Bc => (self.code & 0xFFFC) as i16 as i32,
            _ => return None,
        };
        Some(if self.aa() { disp as u32 } else { self.addr.wrapping_add(disp as u32) })
    }

    /// True if this is a branch (`b`, `bc`, `bclr`, `bcctr`) of any kind.
    pub fn is_branch(&self) -> bool {
        matches!(self.op, Op::B | Op::Bc | Op::Bclr | Op::Bcctr)
    }

    /// For branches: true if the branch is always taken (no CR or CTR test).
    pub fn branch_always(&self) -> bool {
        match self.op {
            Op::B => true,
            Op::Bc | Op::Bclr | Op::Bcctr => self.bo() & 0x14 == 0x14,
            _ => false,
        }
    }

    /// `blr`: unconditional return without link.
    pub fn is_blr(&self) -> bool {
        self.op == Op::Bclr && self.branch_always() && !self.lk()
    }
}
