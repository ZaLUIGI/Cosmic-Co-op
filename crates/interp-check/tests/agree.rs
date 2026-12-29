//! The interpreter runs each function of the test program as its recompiled code does: from the
//! same registers and memory, the two leave the same registers and memory. And code changed in
//! memory is run from there, however it was changed.

use sb4_interp_check::*;
use sb4_runtime::{Cpu, Mem, Ps};

/// The memory the functions may touch: where, and how much.
const WINDOWS: [(u32, u32); 3] = [(0x8000_0000, 0x800), (0x8010_0000, 0x1000), (0x8020_0000, 0x1000)];
/// Where the stack of a function with a frame is.
const STACK: u32 = 0x8010_0800;
/// Code that is not the program's, as a mod puts its own in memory.
const MOD_CODE: u32 = 0x8000_1800;
/// A mod's hook: code that a branch written into a function goes to, and that goes back to it.
const MOD_HOOK: u32 = 0x8000_1A00;
/// Runs of each function, each from other registers and memory.
const ROUNDS: u64 = 12;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn int(&mut self) -> u32 {
        const SOME: [u32; 12] = [0, 1, 2, 31, 32, 33, 0x7FFF, 0x8000, 0xFFFF, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF];
        match self.next() % 4 {
            0 => SOME[self.next() as usize % SOME.len()],
            1 => self.next() % 64,
            _ => self.next() << 16 ^ self.next(),
        }
    }
    fn float(&mut self) -> f64 {
        const SOME: [f64; 12] = [0.0, -0.0, 1.0, -1.5, 0.5, f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 1e-310, 1e300, 3.4e38, -2.5e-39];
        match self.next() % 4 {
            0 => SOME[self.next() as usize % SOME.len()],
            1 => (self.next() as i32 as f64) / 65536.0,
            2 => f32::from_bits(self.next() << 16 ^ self.next()) as f64,
            _ => f64::from_bits((self.next() as u64) << 32 | self.next() as u64),
        }
    }
    fn gqr(&mut self) -> u32 {
        const TYPES: [u32; 5] = [0, 4, 5, 6, 7];
        let mut pick = || TYPES[self.next() as usize % TYPES.len()];
        let (store, load) = (pick(), pick());
        store | (self.next() % 64) << 8 | load << 16 | (self.next() % 64) << 24
    }
}

/// Registers to start from, for a function of `kind`.
fn set(c: &mut Cpu, kind: u8, rng: &mut Rng) {
    for r in 0..32 {
        c.r[r] = match kind {
            MEMORY => 0x8010_0000 + (rng.next() & 0x3FF),
            BRANCH => rng.next() % 200,
            _ => rng.int(),
        };
        c.f[r] = Ps(rng.float(), rng.float());
    }
    if kind == BRANCH {
        c.r[1] = STACK;
    }
    for cr in &mut c.cr {
        *cr = (rng.next() % 16) as u8;
    }
    (c.so, c.ov, c.ca) = ((rng.next() % 2) as u8, (rng.next() % 2) as u8, (rng.next() % 2) as u8);
    c.xer_count = (rng.next() % 128) as u8;
    c.lr = rng.int();
    c.ctr = if kind == BRANCH { rng.next() % 4 } else { rng.int() };
    c.fpscr = rng.int();
    c.msr = if rng.next() % 2 == 0 { 0x2000 } else { 0xA000 };
    for gqr in &mut c.gqr {
        *gqr = rng.gqr();
    }
    c.reserve = match rng.next() % 3 {
        0 => None,
        _ => Some(c.r[(rng.next() % 32) as usize].wrapping_add(c.r[(rng.next() % 32) as usize])),
    };
    for n in 272..276 {
        c.spr[n] = rng.int();
    }
}

/// Everything a function can change, NaNs alike whatever they carry: in the order [`named`]
/// names it.
fn state(c: &Cpu, mem: Mem) -> Vec<u64> {
    let float = |x: f64| if x.is_nan() { u64::MAX } else { x.to_bits() };
    let mut out: Vec<u64> = Vec::with_capacity(12_000);
    for r in 0..32 {
        out.extend([c.r[r] as u64, float(c.f[r].0), float(c.f[r].1)]);
    }
    out.extend(c.cr.iter().map(|&cr| cr as u64));
    out.extend([c.lr, c.ctr, c.fpscr, c.msr].map(u64::from));
    out.extend([c.so, c.ov, c.ca, c.xer_count].map(u64::from));
    out.extend(c.gqr.iter().map(|&g| g as u64));
    out.push(c.reserve.map_or(u64::MAX, u64::from));
    out.extend(c.spr.iter().map(|&s| s as u64));
    for (start, len) in WINDOWS {
        out.extend(mem.bytes(start, len).unwrap().iter().map(|&b| b as u64));
    }
    out
}

/// The name of the `i`th value [`state`] gives.
fn named(i: usize) -> String {
    let names: Vec<String> = (0..32)
        .flat_map(|r| [format!("r{r}"), format!("f{r}.0"), format!("f{r}.1")])
        .chain((0..8).map(|i| format!("cr{i}")))
        .chain(["lr", "ctr", "fpscr", "msr", "so", "ov", "ca", "xer count"].map(String::from))
        .chain((0..8).map(|i| format!("gqr{i}")))
        .chain(["reserve".to_string()])
        .chain((0..1024).map(|n| format!("spr{n}")))
        .collect();
    if let Some(name) = names.get(i) {
        return name.clone();
    }
    let mut at = i - names.len();
    for (start, len) in WINDOWS {
        if at < len as usize {
            return format!("memory {:#010x}", start + at as u32);
        }
        at -= len as usize;
    }
    format!("value {i}")
}

fn fill_windows(mem: Mem, rng: &mut Rng) {
    for (start, len) in WINDOWS {
        let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        mem.write_bytes(start, &bytes);
    }
}

fn words(mem: Mem, at: u32, words: &[u32]) {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    mem.write_bytes(at, &bytes);
}

fn snippet(name: &str) -> &'static Snippet {
    SNIPPETS.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no function {name}"))
}

fn native(entry: u32) -> sb4_runtime::GuestFn {
    FUNCTIONS.iter().find(|f| f.0 == entry).unwrap().1
}

const fn li(d: u32, imm: u32) -> u32 {
    14 << 26 | d << 21 | imm
}
const fn addi(d: u32, a: u32, imm: u32) -> u32 {
    14 << 26 | d << 21 | a << 16 | imm
}
const fn b(from: u32, to: u32) -> u32 {
    18 << 26 | (to.wrapping_sub(from) & 0x03FF_FFFC)
}
const BLR: u32 = 0x4E80_0020;

/// Runs `entry` recompiled, with r3 at `r3`: r3 after it.
fn r3_after(mem: Mem, entry: u32, r3: u32) -> u32 {
    let mut c = Cpu::new(mem);
    c.r[3] = r3;
    c.r[1] = STACK;
    native(entry)(&mut c);
    c.r[3]
}

#[test]
fn the_interpreter_runs_each_function_as_its_recompiled_code_does() {
    assert!(MISSING.is_empty(), "instructions with no function to check them: {MISSING:?}");
    let mem = Mem::new();
    mem.write_bytes(BASE, TEXT);
    words(mem, MOD_CODE, &[addi(3, 3, 5), BLR]);

    // A mod's changes, made before the game starts (as Riivolution makes them).
    let before = snippet("changed before");
    words(mem, before.entry, &[li(3, 42), BLR]);
    let hooked = snippet("hooked");
    words(mem, hooked.entry + 4, &[b(hooked.entry + 4, MOD_HOOK)]);
    words(mem, MOD_HOOK, &[addi(3, 3, 10), b(MOD_HOOK + 4, hooked.entry + 8)]);

    sb4_runtime::install_functions(&FUNCTIONS);
    let program = sb4_interp::Program { functions: &FUNCTIONS, code: &CODE, noreturn: &[], idle: &[], text: vec![(BASE, TEXT.to_vec())] };
    let changed = sb4_interp::install(mem, program);
    assert_eq!(changed, vec![before.entry, hooked.entry], "the functions found changed");

    // Each function both ways, from the same registers and memory.
    let mut wrong = Vec::new();
    let mut runs = 0;
    for (i, s) in SNIPPETS.iter().enumerate().filter(|(_, s)| s.kind != CHANGED) {
        for round in 0..ROUNDS {
            let seed = (i as u64) << 8 | round;
            let mut ran = [Vec::new(), Vec::new()];
            for (way, out) in ran.iter_mut().enumerate() {
                let mut rng = Rng::new(seed);
                let mut c = Cpu::new(mem);
                set(&mut c, s.kind, &mut rng);
                fill_windows(mem, &mut rng);
                if way == 0 {
                    native(s.entry)(&mut c);
                } else {
                    sb4_interp::run(&mut c, s.entry);
                }
                *out = state(&c, mem);
            }
            runs += 1;
            let differ: Vec<String> = ran[0]
                .iter()
                .zip(&ran[1])
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .take(6)
                .map(|(i, (a, b))| format!("{}: recompiled {a:#x}, interpreted {b:#x}", named(i)))
                .collect();
            if !differ.is_empty() {
                wrong.push(format!("{} {:08x?} (round {round}): {}", s.name, s.words, differ.join("; ")));
                break;
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {} functions differ:\n{}", wrong.len(), SNIPPETS.len(), wrong.join("\n"));
    assert!(runs > 3000 * ROUNDS as usize, "only {runs} runs");
    eprintln!("{runs} runs of {} functions agree", SNIPPETS.len());

    // Changed before the game started: run from memory, the hook too.
    assert_eq!(r3_after(mem, before.entry, 0), 42);
    assert_eq!(r3_after(mem, hooked.entry, 0), 12);
    // A call to code that is no function of the program: run from memory.
    let mut c = Cpu::new(mem);
    c.r[3] = 1;
    c.call_indirect(MOD_CODE);
    assert_eq!(c.r[3], 6);

    // Changed as the game runs, then told to the instruction cache: run from memory from then.
    let icbi = snippet("changed with icbi");
    words(mem, icbi.entry, &[li(3, 7), BLR]);
    assert_eq!(r3_after(mem, icbi.entry, 0), 1, "before icbi");
    let mut c = Cpu::new(mem);
    c.icbi(icbi.entry);
    assert_eq!(r3_after(mem, icbi.entry, 0), 7, "after icbi");

    // Marked by hand.
    let marked = snippet("marked");
    words(mem, marked.entry, &[li(3, 9), BLR]);
    assert_eq!(r3_after(mem, marked.entry, 0), 1);
    sb4_runtime::mark_patched(FUNCTIONS.iter().position(|f| f.0 == marked.entry).unwrap());
    assert_eq!(r3_after(mem, marked.entry, 0), 9);
}
