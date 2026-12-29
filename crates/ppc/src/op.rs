//! The Broadway instruction set and its decoder.

macro_rules! ops {
    ($($variant:ident => $name:literal,)*) => {
        /// Every instruction the Broadway CPU implements, without operand detail.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Op {
            $($variant,)*
        }

        impl Op {
            pub const ALL: &'static [Op] = &[$(Op::$variant,)*];

            /// Base mnemonic, without `.`/`o`/`l`/`a` suffixes.
            pub fn mnemonic(self) -> &'static str {
                match self {
                    $(Op::$variant => $name,)*
                }
            }
        }
    };
}

ops! {
    Illegal => ".long",
    // Integer arithmetic
    Add => "add", Addc => "addc", Adde => "adde", Addi => "addi", Addic => "addic",
    AddicRc => "addic.", Addis => "addis", Addme => "addme", Addze => "addze",
    Divw => "divw", Divwu => "divwu", Mulhw => "mulhw", Mulhwu => "mulhwu", Mulli => "mulli",
    Mullw => "mullw", Neg => "neg", Subf => "subf", Subfc => "subfc", Subfe => "subfe",
    Subfic => "subfic", Subfme => "subfme", Subfze => "subfze",
    // Integer compare
    Cmp => "cmp", Cmpi => "cmpi", Cmpl => "cmpl", Cmpli => "cmpli",
    // Integer logical
    And => "and", Andc => "andc", AndiRc => "andi.", AndisRc => "andis.", Cntlzw => "cntlzw",
    Eqv => "eqv", Extsb => "extsb", Extsh => "extsh", Nand => "nand", Nor => "nor", Or => "or",
    Orc => "orc", Ori => "ori", Oris => "oris", Xor => "xor", Xori => "xori", Xoris => "xoris",
    // Rotate and shift
    Rlwimi => "rlwimi", Rlwinm => "rlwinm", Rlwnm => "rlwnm", Slw => "slw", Sraw => "sraw",
    Srawi => "srawi", Srw => "srw",
    // Branch
    B => "b", Bc => "bc", Bcctr => "bcctr", Bclr => "bclr",
    // Condition register
    Crand => "crand", Crandc => "crandc", Creqv => "creqv", Crnand => "crnand", Crnor => "crnor",
    Cror => "cror", Crorc => "crorc", Crxor => "crxor", Mcrf => "mcrf", Mcrfs => "mcrfs",
    Mcrxr => "mcrxr", Mfcr => "mfcr", Mtcrf => "mtcrf",
    // System
    Sc => "sc", Rfi => "rfi", Tw => "tw", Twi => "twi", Mfmsr => "mfmsr", Mtmsr => "mtmsr",
    Mfspr => "mfspr", Mtspr => "mtspr", Mftb => "mftb", Mfsr => "mfsr", Mfsrin => "mfsrin",
    Mtsr => "mtsr", Mtsrin => "mtsrin", Isync => "isync", Sync => "sync", Eieio => "eieio",
    Tlbie => "tlbie", Tlbsync => "tlbsync", Eciwx => "eciwx", Ecowx => "ecowx",
    // Cache
    Dcbf => "dcbf", Dcbi => "dcbi", Dcbst => "dcbst", Dcbt => "dcbt", Dcbtst => "dcbtst",
    Dcbz => "dcbz", DcbzL => "dcbz_l", Icbi => "icbi",
    // Integer load
    Lbz => "lbz", Lbzu => "lbzu", Lbzux => "lbzux", Lbzx => "lbzx", Lha => "lha", Lhau => "lhau",
    Lhaux => "lhaux", Lhax => "lhax", Lhbrx => "lhbrx", Lhz => "lhz", Lhzu => "lhzu",
    Lhzux => "lhzux", Lhzx => "lhzx", Lmw => "lmw", Lswi => "lswi", Lswx => "lswx",
    Lwarx => "lwarx", Lwbrx => "lwbrx", Lwz => "lwz", Lwzu => "lwzu", Lwzux => "lwzux",
    Lwzx => "lwzx",
    // Integer store
    Stb => "stb", Stbu => "stbu", Stbux => "stbux", Stbx => "stbx", Sth => "sth",
    Sthbrx => "sthbrx", Sthu => "sthu", Sthux => "sthux", Sthx => "sthx", Stmw => "stmw",
    Stswi => "stswi", Stswx => "stswx", Stw => "stw", Stwbrx => "stwbrx", StwcxRc => "stwcx.",
    Stwu => "stwu", Stwux => "stwux", Stwx => "stwx",
    // Floating-point load and store
    Lfd => "lfd", Lfdu => "lfdu", Lfdux => "lfdux", Lfdx => "lfdx", Lfs => "lfs", Lfsu => "lfsu",
    Lfsux => "lfsux", Lfsx => "lfsx", Stfd => "stfd", Stfdu => "stfdu", Stfdux => "stfdux",
    Stfdx => "stfdx", Stfiwx => "stfiwx", Stfs => "stfs", Stfsu => "stfsu", Stfsux => "stfsux",
    Stfsx => "stfsx",
    // Floating-point arithmetic
    Fabs => "fabs", Fadd => "fadd", Fadds => "fadds", Fcmpo => "fcmpo", Fcmpu => "fcmpu",
    Fctiw => "fctiw", Fctiwz => "fctiwz", Fdiv => "fdiv", Fdivs => "fdivs", Fmadd => "fmadd",
    Fmadds => "fmadds", Fmr => "fmr", Fmsub => "fmsub", Fmsubs => "fmsubs", Fmul => "fmul",
    Fmuls => "fmuls", Fnabs => "fnabs", Fneg => "fneg", Fnmadd => "fnmadd", Fnmadds => "fnmadds",
    Fnmsub => "fnmsub", Fnmsubs => "fnmsubs", Fres => "fres", Frsp => "frsp",
    Frsqrte => "frsqrte", Fsel => "fsel", Fsub => "fsub", Fsubs => "fsubs",
    // Floating-point status
    Mffs => "mffs", Mtfsb0 => "mtfsb0", Mtfsb1 => "mtfsb1", Mtfsf => "mtfsf", Mtfsfi => "mtfsfi",
    // Paired-single load and store (quantized)
    PsqL => "psq_l", PsqLu => "psq_lu", PsqLux => "psq_lux", PsqLx => "psq_lx", PsqSt => "psq_st",
    PsqStu => "psq_stu", PsqStux => "psq_stux", PsqStx => "psq_stx",
    // Paired-single arithmetic
    PsAbs => "ps_abs", PsAdd => "ps_add", PsCmpo0 => "ps_cmpo0", PsCmpo1 => "ps_cmpo1",
    PsCmpu0 => "ps_cmpu0", PsCmpu1 => "ps_cmpu1", PsDiv => "ps_div", PsMadd => "ps_madd",
    PsMadds0 => "ps_madds0", PsMadds1 => "ps_madds1", PsMerge00 => "ps_merge00",
    PsMerge01 => "ps_merge01", PsMerge10 => "ps_merge10", PsMerge11 => "ps_merge11",
    PsMr => "ps_mr", PsMsub => "ps_msub", PsMul => "ps_mul", PsMuls0 => "ps_muls0",
    PsMuls1 => "ps_muls1", PsNabs => "ps_nabs", PsNeg => "ps_neg", PsNmadd => "ps_nmadd",
    PsNmsub => "ps_nmsub", PsRes => "ps_res", PsRsqrte => "ps_rsqrte", PsSel => "ps_sel",
    PsSub => "ps_sub", PsSum0 => "ps_sum0", PsSum1 => "ps_sum1",
}

impl Op {
    /// True for the paired-single extension (including quantized loads and stores).
    pub fn is_paired_single(self) -> bool {
        self >= Op::PsqL || self == Op::DcbzL
    }
}

/// Decodes one instruction word.
pub fn decode(code: u32) -> Op {
    use Op::*;
    match code >> 26 {
        3 => Twi,
        4 => decode_4(code),
        7 => Mulli,
        8 => Subfic,
        10 => Cmpli,
        11 => Cmpi,
        12 => Addic,
        13 => AddicRc,
        14 => Addi,
        15 => Addis,
        16 => Bc,
        17 => Sc,
        18 => B,
        19 => decode_19(code),
        20 => Rlwimi,
        21 => Rlwinm,
        23 => Rlwnm,
        24 => Ori,
        25 => Oris,
        26 => Xori,
        27 => Xoris,
        28 => AndiRc,
        29 => AndisRc,
        31 => decode_31(code),
        32 => Lwz,
        33 => Lwzu,
        34 => Lbz,
        35 => Lbzu,
        36 => Stw,
        37 => Stwu,
        38 => Stb,
        39 => Stbu,
        40 => Lhz,
        41 => Lhzu,
        42 => Lha,
        43 => Lhau,
        44 => Sth,
        45 => Sthu,
        46 => Lmw,
        47 => Stmw,
        48 => Lfs,
        49 => Lfsu,
        50 => Lfd,
        51 => Lfdu,
        52 => Stfs,
        53 => Stfsu,
        54 => Stfd,
        55 => Stfdu,
        56 => PsqL,
        57 => PsqLu,
        59 => decode_59(code),
        60 => PsqSt,
        61 => PsqStu,
        63 => decode_63(code),
        _ => Illegal,
    }
}

fn decode_4(code: u32) -> Op {
    use Op::*;
    let xo10 = (code >> 1) & 0x3FF;
    match xo10 & 0x1F {
        // A-form: the low five bits select the operation, frC occupies the rest.
        10 => PsSum0,
        11 => PsSum1,
        12 => PsMuls0,
        13 => PsMuls1,
        14 => PsMadds0,
        15 => PsMadds1,
        18 => PsDiv,
        20 => PsSub,
        21 => PsAdd,
        23 => PsSel,
        24 => PsRes,
        25 => PsMul,
        26 => PsRsqrte,
        28 => PsMsub,
        29 => PsMadd,
        30 => PsNmsub,
        31 => PsNmadd,
        // Indexed quantized load/store: six-bit opcode, W and I above it.
        6 | 7 => match xo10 & 0x3F {
            6 => PsqLx,
            7 => PsqStx,
            38 => PsqLux,
            39 => PsqStux,
            _ => Illegal,
        },
        _ => match xo10 {
            0 => PsCmpu0,
            32 => PsCmpo0,
            40 => PsNeg,
            64 => PsCmpu1,
            72 => PsMr,
            96 => PsCmpo1,
            136 => PsNabs,
            264 => PsAbs,
            528 => PsMerge00,
            560 => PsMerge01,
            592 => PsMerge10,
            624 => PsMerge11,
            1014 => DcbzL,
            _ => Illegal,
        },
    }
}

fn decode_19(code: u32) -> Op {
    use Op::*;
    match (code >> 1) & 0x3FF {
        0 => Mcrf,
        16 => Bclr,
        33 => Crnor,
        50 => Rfi,
        129 => Crandc,
        150 => Isync,
        193 => Crxor,
        225 => Crnand,
        257 => Crand,
        289 => Creqv,
        417 => Crorc,
        449 => Cror,
        528 => Bcctr,
        _ => Illegal,
    }
}

fn decode_31(code: u32) -> Op {
    use Op::*;
    let xo = (code >> 1) & 0x3FF;
    match xo {
        0 => Cmp,
        4 => Tw,
        11 => Mulhwu,
        19 => Mfcr,
        20 => Lwarx,
        23 => Lwzx,
        24 => Slw,
        26 => Cntlzw,
        28 => And,
        32 => Cmpl,
        54 => Dcbst,
        55 => Lwzux,
        60 => Andc,
        75 => Mulhw,
        83 => Mfmsr,
        86 => Dcbf,
        87 => Lbzx,
        119 => Lbzux,
        124 => Nor,
        144 => Mtcrf,
        146 => Mtmsr,
        150 => StwcxRc,
        151 => Stwx,
        183 => Stwux,
        210 => Mtsr,
        215 => Stbx,
        242 => Mtsrin,
        246 => Dcbtst,
        247 => Stbux,
        278 => Dcbt,
        279 => Lhzx,
        284 => Eqv,
        306 => Tlbie,
        310 => Eciwx,
        311 => Lhzux,
        316 => Xor,
        339 => Mfspr,
        343 => Lhax,
        371 => Mftb,
        375 => Lhaux,
        407 => Sthx,
        412 => Orc,
        438 => Ecowx,
        439 => Sthux,
        444 => Or,
        467 => Mtspr,
        470 => Dcbi,
        476 => Nand,
        512 => Mcrxr,
        533 => Lswx,
        534 => Lwbrx,
        535 => Lfsx,
        536 => Srw,
        566 => Tlbsync,
        567 => Lfsux,
        595 => Mfsr,
        597 => Lswi,
        598 => Sync,
        599 => Lfdx,
        631 => Lfdux,
        659 => Mfsrin,
        661 => Stswx,
        662 => Stwbrx,
        663 => Stfsx,
        695 => Stfsux,
        725 => Stswi,
        727 => Stfdx,
        759 => Stfdux,
        790 => Lhbrx,
        792 => Sraw,
        824 => Srawi,
        854 => Eieio,
        918 => Sthbrx,
        922 => Extsh,
        954 => Extsb,
        982 => Icbi,
        983 => Stfiwx,
        1014 => Dcbz,
        // XO-form arithmetic: bit 21 is OE, the low nine bits select the operation.
        _ => match xo & 0x1FF {
            8 => Subfc,
            10 => Addc,
            40 => Subf,
            104 => Neg,
            136 => Subfe,
            138 => Adde,
            200 => Subfze,
            202 => Addze,
            232 => Subfme,
            234 => Addme,
            235 => Mullw,
            266 => Add,
            459 => Divwu,
            491 => Divw,
            _ => Illegal,
        },
    }
}

fn decode_59(code: u32) -> Op {
    use Op::*;
    match (code >> 1) & 0x1F {
        18 => Fdivs,
        20 => Fsubs,
        21 => Fadds,
        24 => Fres,
        25 => Fmuls,
        28 => Fmsubs,
        29 => Fmadds,
        30 => Fnmsubs,
        31 => Fnmadds,
        _ => Illegal,
    }
}

fn decode_63(code: u32) -> Op {
    use Op::*;
    let xo10 = (code >> 1) & 0x3FF;
    match xo10 & 0x1F {
        18 => Fdiv,
        20 => Fsub,
        21 => Fadd,
        23 => Fsel,
        25 => Fmul,
        26 => Frsqrte,
        28 => Fmsub,
        29 => Fmadd,
        30 => Fnmsub,
        31 => Fnmadd,
        _ => match xo10 {
            0 => Fcmpu,
            12 => Frsp,
            14 => Fctiw,
            15 => Fctiwz,
            32 => Fcmpo,
            38 => Mtfsb1,
            40 => Fneg,
            64 => Mcrfs,
            70 => Mtfsb0,
            72 => Fmr,
            134 => Mtfsfi,
            136 => Fnabs,
            264 => Fabs,
            583 => Mffs,
            711 => Mtfsf,
            _ => Illegal,
        },
    }
}
