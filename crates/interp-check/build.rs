//! Makes a program of many small functions and recompiles it with the recompiler itself, for
//! the tests to run each function both recompiled and interpreted (see `tests/agree.rs`).
//!
//! The functions: every instruction the interpreter runs straight on, many times each, with
//! operands drawn at random (one instruction, then `blr`); branches of every kind, among them
//! conditional ones with their options drawn at random; and a few the tests change in memory.

use sb4_ppc::{Ins, Op};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

/// Where the program starts.
const BASE: u32 = 0x8000_4000;
/// Samples of each instruction, at most.
const SAMPLES: usize = 16;

/// What a test sets the registers to before a function: random values, addresses in the
/// memory it looks at, or small numbers and a stack.
const PLAIN: u8 = 0;
const MEMORY: u8 = 1;
const BRANCH: u8 = 2;
/// A function the tests change in memory, which none runs both ways.
const CHANGED: u8 = 3;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
}

fn addi(d: u32, a: u32, imm: i32) -> u32 {
    14 << 26 | d << 21 | a << 16 | (imm as u32 & 0xFFFF)
}
fn li(d: u32, imm: i32) -> u32 {
    addi(d, 0, imm)
}
fn lis(d: u32, imm: u32) -> u32 {
    15 << 26 | d << 21 | (imm & 0xFFFF)
}
fn ori(a: u32, s: u32, imm: u32) -> u32 {
    24 << 26 | s << 21 | a << 16 | (imm & 0xFFFF)
}
fn mtctr(s: u32) -> u32 {
    0x7C09_03A6 | s << 21
}
fn mtlr(s: u32) -> u32 {
    0x7C08_03A6 | s << 21
}
fn mflr(d: u32) -> u32 {
    0x7C08_02A6 | d << 21
}
fn stw(s: u32, disp: i32, a: u32) -> u32 {
    36 << 26 | s << 21 | a << 16 | (disp as u32 & 0xFFFF)
}
fn stwu(s: u32, disp: i32, a: u32) -> u32 {
    37 << 26 | s << 21 | a << 16 | (disp as u32 & 0xFFFF)
}
fn lwz(d: u32, disp: i32, a: u32) -> u32 {
    32 << 26 | d << 21 | a << 16 | (disp as u32 & 0xFFFF)
}
fn cmpw(crf: u32, a: u32, b: u32) -> u32 {
    31 << 26 | crf << 23 | a << 16 | b << 11
}
fn cmpwi(crf: u32, a: u32, imm: i32) -> u32 {
    11 << 26 | crf << 23 | a << 16 | (imm as u32 & 0xFFFF)
}
fn bc(bo: u32, bi: u32, disp: i32, lk: bool) -> u32 {
    16 << 26 | bo << 21 | bi << 16 | (disp as u32 & 0xFFFC) | lk as u32
}
fn b(disp: i32, lk: bool) -> u32 {
    18 << 26 | (disp as u32 & 0x03FF_FFFC) | lk as u32
}
fn bclr(bo: u32, bi: u32, lk: bool) -> u32 {
    19 << 26 | bo << 21 | bi << 16 | 16 << 1 | lk as u32
}
fn bcctr(bo: u32, bi: u32, lk: bool) -> u32 {
    19 << 26 | bo << 21 | bi << 16 | 528 << 1 | lk as u32
}
const BLR: u32 = 0x4E80_0020;

/// A call through a register to `target` from a function with a frame of its own: the call
/// is `call` (`bctrl` or `blrl`), after `mtctr` or `mtlr` of r12.
fn framed_call(target: u32, set: u32, call: u32) -> Vec<u32> {
    vec![
        mflr(0),
        stw(0, 4, 1),
        stwu(1, -16, 1),
        lis(12, target >> 16),
        ori(12, 12, target & 0xFFFF),
        set,
        call,
        addi(3, 3, 1),
        lwz(0, 20, 1),
        addi(1, 1, 16),
        mtlr(0),
        BLR,
    ]
}

/// Whether `op` is one the tests run with random operands, and if so how its registers are set.
fn kind(op: Op) -> Option<u8> {
    use Op::*;
    match op {
        // Branches are made below; these leave the function, stop the game, or read the clock.
        Illegal | B | Bc | Bclr | Bcctr | Rfi | Tw | Twi | Mftb | Icbi | Eciwx | Ecowx => None,
        Lbz | Lbzu | Lbzux | Lbzx | Lha | Lhau | Lhaux | Lhax | Lhbrx | Lhz | Lhzu | Lhzux | Lhzx | Lmw | Lswi | Lswx | Lwarx
        | Lwbrx | Lwz | Lwzu | Lwzux | Lwzx | Stb | Stbu | Stbux | Stbx | Sth | Sthbrx | Sthu | Sthux | Sthx | Stmw | Stswi
        | Stswx | Stw | Stwbrx | StwcxRc | Stwu | Stwux | Stwx | Lfd | Lfdu | Lfdux | Lfdx | Lfs | Lfsu | Lfsux | Lfsx | Stfd
        | Stfdu | Stfdux | Stfdx | Stfiwx | Stfs | Stfsu | Stfsux | Stfsx | PsqL | PsqLu | PsqLux | PsqLx | PsqSt | PsqStu
        | PsqStux | PsqStx | Dcbz | DcbzL | Dcbf | Dcbi | Dcbst | Dcbt | Dcbtst => Some(MEMORY),
        _ => Some(PLAIN),
    }
}

/// `code` with what makes it safe to run in a test: a displacement that keeps the address in
/// the memory the test looks at, and a special-purpose register the runtime keeps plainly.
fn tamed(code: u32, op: Op, rng: &mut Rng) -> u32 {
    use Op::*;
    match op {
        Lbz | Lbzu | Lha | Lhau | Lhz | Lhzu | Lwz | Lwzu | Lmw | Stb | Stbu | Sth | Sthu | Stw | Stwu | Stmw | Lfd | Lfdu | Lfs
        | Lfsu | Stfd | Stfdu | Stfs | Stfsu => (code & !0xFFFF) | (rng.next() % 0x400),
        PsqL | PsqLu | PsqSt | PsqStu => (code & !0xFFF) | (rng.next() % 0x400),
        Mfspr | Mtspr => {
            const SPRS: [u32; 15] = [1, 8, 9, 912, 913, 914, 915, 916, 917, 918, 919, 272, 273, 274, 275];
            let n = SPRS[rng.next() as usize % SPRS.len()];
            (code & !(0x3FF << 11)) | ((n & 0x1F) << 16 | (n >> 5) << 11)
        }
        _ => code,
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut functions: Vec<(Vec<u32>, u8, String)> = Vec::new();
    let mut next = BASE;

    // ---- what the tests change in memory, and their helper ------------------------------
    let helper = push(&mut functions, &mut next, vec![addi(3, 3, 100), BLR], BRANCH, "helper");
    push(&mut functions, &mut next, vec![li(3, 1), BLR], CHANGED, "changed before");
    push(&mut functions, &mut next, vec![li(3, 1), BLR], CHANGED, "changed with icbi");
    push(&mut functions, &mut next, vec![li(3, 0), addi(3, 3, 1), addi(3, 3, 2), BLR], CHANGED, "hooked");
    push(&mut functions, &mut next, vec![li(3, 1), BLR], CHANGED, "marked");

    // ---- branches -----------------------------------------------------------------------
    push(&mut functions, &mut next, vec![li(3, 0), li(4, 7), mtctr(4), addi(3, 3, 1), bc(16, 0, -4, false), BLR], BRANCH, "bdnz loop");
    push(&mut functions, &mut next, vec![addi(5, 5, 1), cmpw(0, 5, 6), bc(12, 0, -8, false), BLR], BRANCH, "blt loop");
    push(&mut functions, &mut next, vec![cmpwi(0, 3, 50), bclr(12, 0, false), li(3, 0), BLR], BRANCH, "bltlr");
    let at = next;
    push(
        &mut functions,
        &mut next,
        vec![mflr(0), stw(0, 4, 1), stwu(1, -16, 1), b(helper as i32 - (at + 12) as i32, true), addi(3, 3, 1), lwz(0, 20, 1), addi(1, 1, 16), mtlr(0), BLR],
        BRANCH,
        "bl",
    );
    let at = next;
    push(&mut functions, &mut next, vec![addi(3, 3, 7), b(helper as i32 - (at + 4) as i32, false)], BRANCH, "b to a function");
    push(&mut functions, &mut next, framed_call(helper, mtctr(12), bcctr(20, 0, true)), BRANCH, "bctrl");
    push(&mut functions, &mut next, framed_call(helper, mtlr(12), bclr(20, 0, true)), BRANCH, "blrl");
    // (Code the program does not have: the tests put it in memory, as a mod puts its own.)
    push(&mut functions, &mut next, framed_call(0x8000_1800, mtctr(12), bcctr(20, 0, true)), BRANCH, "bctrl to code not recompiled");
    push(&mut functions, &mut next, vec![lis(12, helper >> 16), ori(12, 12, helper & 0xFFFF), mtctr(12), bcctr(20, 0, false)], BRANCH, "bctr");
    push(&mut functions, &mut next, vec![b(8, false), addi(3, 3, 1), addi(4, 4, 1), BLR], BRANCH, "b forward");
    let mut rng = Rng(0x5EED_1234_ABCD_9876);
    for _ in 0..48 {
        let (bo, bi) = (rng.next() % 32, rng.next() % 32);
        push(&mut functions, &mut next, vec![bc(bo, bi, 12, false), addi(3, 3, 1), addi(4, 4, 1), addi(5, 5, 1), BLR], BRANCH, "bc");
        let (bo, bi) = (rng.next() % 32, rng.next() % 32);
        push(&mut functions, &mut next, vec![bclr(bo, bi, false), addi(3, 3, 1), BLR], BRANCH, "bclr");
        let (bo, bi) = (rng.next() % 32, rng.next() % 32);
        push(&mut functions, &mut next, vec![bc(bo, bi, 12, true), addi(3, 3, 1), BLR, addi(4, 4, 1), BLR], BRANCH, "bcl");
        // (No CTR decrement: CTR holds where it goes.)
        let (bo, bi) = (rng.next() % 32 | 4, rng.next() % 32);
        push(&mut functions, &mut next, vec![lis(12, helper >> 16), ori(12, 12, helper & 0xFFFF), mtctr(12), bcctr(bo, bi, false), addi(3, 3, 1), BLR], BRANCH, "bcctr");
        let (bo, bi) = (rng.next() % 32 | 4, rng.next() % 32);
        push(&mut functions, &mut next, framed_call(helper, mtctr(12), bcctr(bo, bi, true)), BRANCH, "bcctrl");
    }

    // ---- every other instruction, with random operands ----------------------------------
    let mut samples: HashMap<Op, usize> = HashMap::new();
    let wanted = Op::ALL.iter().filter(|&&op| kind(op).is_some()).count();
    for _ in 0..8_000_000 {
        let code = rng.next() << 16 ^ rng.next();
        let op = Ins::new(code, 0).op;
        let Some(kind) = kind(op) else { continue };
        let count = samples.entry(op).or_default();
        if *count >= SAMPLES {
            if samples.len() == wanted && samples.values().all(|&n| n >= SAMPLES) {
                break;
            }
            continue;
        }
        *count += 1;
        let code = tamed(code, op, &mut rng);
        // (Taming must not make it another instruction.)
        if Ins::new(code, 0).op != op {
            continue;
        }
        push(&mut functions, &mut next, vec![code, BLR], kind, op.mnemonic());
    }
    let missing: Vec<&str> = Op::ALL.iter().filter(|&&op| kind(op).is_some() && !samples.contains_key(&op)).map(|op| op.mnemonic()).collect();

    // ---- the program, recompiled --------------------------------------------------------
    let entries: Vec<u32> = {
        let mut at = BASE;
        functions
            .iter()
            .map(|(words, _, _)| {
                let entry = at;
                at += 4 * words.len() as u32;
                entry
            })
            .collect()
    };
    let text: Vec<u8> = functions.iter().flat_map(|(words, _, _)| words.iter().flat_map(|w| w.to_be_bytes())).collect();
    let mut dol = vec![0u8; 0x100];
    let put = |d: &mut Vec<u8>, off: usize, v: u32| d[off..off + 4].copy_from_slice(&v.to_be_bytes());
    put(&mut dol, 0x00, 0x100);
    put(&mut dol, 0x48, BASE);
    put(&mut dol, 0x90, text.len() as u32);
    put(&mut dol, 0xE0, BASE);
    dol.extend(&text);
    let dol = sb4_dol::Dol::parse(dol).expect("the test program is a DOL");
    let analysis = sb4_recomp::Analysis::run_with(&dol, &entries);
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let options = sb4_recomp::Options { parts: 1, runtime_path: "unused".into(), ..sb4_recomp::Options::default() };
    sb4_recomp::generate(&analysis, BASE, &out.join("gen"), &options).expect("the test program is recompiled");
    let source = std::fs::read_to_string(out.join("gen").join("p000").join("src").join("lib.rs")).unwrap();
    let source: String = source.lines().filter(|line| !line.starts_with("//!") && !line.starts_with("#![")).map(|line| format!("{line}\n")).collect();
    write(&out.join("code.rs"), &source);

    // ---- what the tests need to know of it ----------------------------------------------
    let mut table = String::new();
    let region = sb4_recomp::RegionMap::default();
    let found: Vec<u32> = analysis.functions.iter().map(|f| f.entry).collect();
    for entry in &entries {
        assert!(found.binary_search(entry).is_ok(), "{entry:#x} is no function of the recompiled program");
    }
    writeln!(table, "pub static FUNCTIONS: [(u32, GuestFn); {}] = [", found.len()).unwrap();
    for entry in &found {
        writeln!(table, "    ({entry:#x}, generated::{}),", region.function_name(*entry)).unwrap();
    }
    table.push_str("];\n");
    let mut code: Vec<(u32, u32, usize)> = Vec::new();
    for (i, f) in analysis.functions.iter().enumerate() {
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
    writeln!(table, "pub static CODE: [(u32, u32, u32); {}] = [", code.len()).unwrap();
    for (start, end, i) in &code {
        writeln!(table, "    ({start:#x}, {end:#x}, {i}),").unwrap();
    }
    table.push_str("];\n");
    writeln!(table, "pub static SNIPPETS: [Snippet; {}] = [", functions.len()).unwrap();
    for ((words, kind, name), entry) in functions.iter().zip(&entries) {
        writeln!(table, "    Snippet {{ entry: {entry:#x}, words: &{words:#x?}, kind: {kind}, name: {name:?} }},").unwrap();
    }
    table.push_str("];\n");
    writeln!(table, "pub const TEXT: &[u8] = &{text:?};").unwrap();
    writeln!(table, "pub const BASE: u32 = {BASE:#x};").unwrap();
    writeln!(table, "pub const MISSING: &[&str] = &{missing:?};").unwrap();
    write(&out.join("table.rs"), &table);
}

/// Adds a function of `words` at `next`: where it is.
fn push(functions: &mut Vec<(Vec<u32>, u8, String)>, next: &mut u32, words: Vec<u32>, kind: u8, name: &str) -> u32 {
    let at = *next;
    *next += 4 * words.len() as u32;
    functions.push((words, kind, name.to_string()));
    at
}

fn write(path: &Path, text: &str) {
    if std::fs::read_to_string(path).ok().as_deref() != Some(text) {
        std::fs::write(path, text).unwrap();
    }
}
