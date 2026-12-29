//! Broadway (Wii) PowerPC instruction decoder and disassembler.
//!
//! Covers the 32-bit integer, branch, floating-point, system, and paired-single instruction sets
//! of the Gekko/Broadway family. [`Ins`] pairs a raw word with its [`Op`] and exposes operand
//! fields; its `Display` impl prints assembly.
#![forbid(unsafe_code)]

mod disasm;
mod ins;
mod op;

pub use ins::{Ins, spr};
pub use op::{Op, decode};

#[cfg(test)]
mod tests {
    use super::*;

    fn dis(code: u32) -> String {
        Ins::new(code, 0x8000_4000).to_string()
    }

    #[test]
    fn common_integer_forms() {
        assert_eq!(dis(0x7C08_02A6), "mflr r0");
        assert_eq!(dis(0x7C08_03A6), "mtlr r0");
        assert_eq!(dis(0x7C09_03A6), "mtctr r0");
        assert_eq!(dis(0x9421_FFF0), "stwu r1, -16(r1)");
        assert_eq!(dis(0x9001_0014), "stw r0, 20(r1)");
        assert_eq!(dis(0x8001_0014), "lwz r0, 20(r1)");
        assert_eq!(dis(0x3860_0001), "li r3, 1");
        assert_eq!(dis(0x3C60_8000), "lis r3, 0x8000");
        assert_eq!(dis(0x3821_0010), "addi r1, r1, 16");
        assert_eq!(dis(0x6000_0000), "nop");
        assert_eq!(dis(0x7C7F_1B78), "mr r31, r3");
        assert_eq!(dis(0x7C64_2A14), "add r3, r4, r5");
        assert_eq!(dis(0x7C64_2A15), "add. r3, r4, r5");
        assert_eq!(dis(0x7C64_2E14), "addo r3, r4, r5");
        assert_eq!(dis(0x7C64_2850), "subf r3, r4, r5");
        assert_eq!(dis(0x2C03_0000), "cmpwi r3, 0");
        assert_eq!(dis(0x2883_00FF), "cmplwi cr1, r3, 0xff");
        assert_eq!(dis(0x5463_063E), "clrlwi r3, r3, 24");
        assert_eq!(dis(0x5463_103A), "slwi r3, r3, 2");
        assert_eq!(dis(0x5463_F0BE), "srwi r3, r3, 2");
        assert_eq!(dis(0x7C63_0034), "cntlzw r3, r3");
        assert_eq!(dis(0x7C63_0734), "extsh r3, r3");
        assert_eq!(dis(0xBF61_000C), "stmw r27, 12(r1)");
    }

    #[test]
    fn branches() {
        assert_eq!(dis(0x4E80_0020), "blr");
        assert_eq!(dis(0x4E80_0420), "bctr");
        assert_eq!(dis(0x4E80_0421), "bctrl");
        assert_eq!(dis(0x4800_0010), "b 0x80004010");
        assert_eq!(dis(0x4BFF_FFFD), "bl 0x80003ffc");
        assert_eq!(dis(0x4182_000C), "beq 0x8000400c");
        assert_eq!(dis(0x4082_FFF8), "bne 0x80003ff8");
        assert_eq!(dis(0x4186_0008), "beq cr1, 0x80004008");
        assert_eq!(dis(0x4200_FFFC), "bdnz 0x80003ffc");
        assert_eq!(dis(0x4D82_0020), "beqlr");
        assert!(Ins::new(0x4E80_0020, 0).is_blr());
        assert!(!Ins::new(0x4D82_0020, 0).is_blr());
        assert_eq!(Ins::new(0x4BFF_FFFD, 0x8000_4000).branch_target(), Some(0x8000_3FFC));
    }

    #[test]
    fn floating_point() {
        assert_eq!(dis(0xFC20_F890), "fmr f1, f31");
        assert_eq!(dis(0xEC22_182A), "fadds f1, f2, f3");
        assert_eq!(dis(0xFC22_182A), "fadd f1, f2, f3");
        assert_eq!(dis(0xEC22_00F2), "fmuls f1, f2, f3");
        assert_eq!(dis(0xEC22_20FA), "fmadds f1, f2, f3, f4");
        assert_eq!(dis(0xFC01_1040), "fcmpo cr0, f1, f2");
        assert_eq!(dis(0xC022_0008), "lfs f1, 8(r2)");
        assert_eq!(dis(0xD821_0010), "stfd f1, 16(r1)");
        assert_eq!(dis(0xFC20_101E), "fctiwz f1, f2");
    }

    #[test]
    fn paired_singles() {
        assert_eq!(dis(0x1022_182A), "ps_add f1, f2, f3");
        assert_eq!(dis(0x1022_00F2), "ps_mul f1, f2, f3");
        assert_eq!(dis(0x1022_20FA), "ps_madd f1, f2, f3, f4");
        assert_eq!(dis(0x1022_1C20), "ps_merge00 f1, f2, f3");
        assert_eq!(dis(0x1020_1090), "ps_mr f1, f2");
        assert_eq!(dis(0xE023_0000), "psq_l f1, 0(r3), 0, qr0");
        assert_eq!(dis(0xF023_8008), "psq_st f1, 8(r3), 1, qr0");
        assert_eq!(dis(0xE023_7FF8), "psq_l f1, -8(r3), 0, qr7");
        assert_eq!(dis(0x1023_200C), "psq_lx f1, r3, r4, 0, qr0");
        assert!(Op::PsAdd.is_paired_single());
        assert!(Op::PsqL.is_paired_single());
        assert!(!Op::Fadd.is_paired_single());
    }

    #[test]
    fn rotate_masks() {
        // rlwinm r3, r3, 0, 24, 31
        assert_eq!(Ins::new(0x5463_063E, 0).rotate_mask(), 0x0000_00FF);
        // rlwinm r3, r3, 2, 0, 29
        assert_eq!(Ins::new(0x5463_103A, 0).rotate_mask(), 0xFFFF_FFFC);
        // wrapping mask: mb = 30, me = 1 → bits 30, 31, 0, 1
        let wrap = (21u32 << 26) | (30 << 6) | (1 << 1);
        assert_eq!(Ins::new(wrap, 0).rotate_mask(), 0xC000_0003);
    }

    #[test]
    fn spr_field_is_unswapped() {
        // mfspr r3, 912 (GQR0): 912 = 0b11100_10000
        let code = (31u32 << 26) | (3 << 21) | (0b10000 << 16) | (0b11100 << 11) | (339 << 1);
        let ins = Ins::new(code, 0);
        assert_eq!(ins.op, Op::Mfspr);
        assert_eq!(ins.spr(), spr::GQR0);
    }

    #[test]
    fn zero_and_garbage_are_illegal() {
        assert_eq!(decode(0), Op::Illegal);
        assert_eq!(decode(0x0000_0001), Op::Illegal);
        assert_eq!(decode(0x0400_0000), Op::Illegal);
    }

    #[test]
    fn every_op_has_a_distinct_mnemonic() {
        let mut names: Vec<_> = Op::ALL.iter().map(|o| o.mnemonic()).collect();
        names.sort();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len());
    }
}
