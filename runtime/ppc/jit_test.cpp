// Differential self-test: random instructions run through the interpreter and through the JIT
// from identical states; registers, PC and a scratch memory window must match.

#include "interpreter.hpp"
#include "jit.hpp"

#include <cstdio>
#include <bit>
#include <cstring>
#include <random>
#include <vector>

namespace g2c {

int runJitSelfTest(u32 iterations) {
    WiiMemory mem;
    CpuContext ca(mem), cb(mem);
    Interpreter ia(ca), ib(cb);
    Jit jit(cb, ib);
    std::mt19937 rng(12345);
    auto r32 = [&] { return static_cast<u32>(rng()); };

    constexpr u32 kScratch = 0x800F0000, kScratchLen = 0x30000, kPc = 0x80200000;
    std::vector<u8> init(kScratchLen), afterA(kScratchLen), afterB(kScratchLen);

    static const u32 kOps[] = {14, 15, 12, 13, 8, 7, 11, 10, 24, 25, 26, 27, 28, 29, 20, 21, 23, 32, 33, 34, 35, 40, 41, 42, 43,
                               36, 37, 38, 39, 44, 45, 46, 47, 18, 16, 19, 19, 31, 31, 31, 31, 31, 31,
                               48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 60, 61, 59, 59, 59, 63, 63, 63, 4, 4, 4, 4};
    static const u32 kXo31[] = {266, 40, 104, 235, 75, 11, 10, 138, 202, 234, 8, 136, 200, 232, 491, 459, 28, 60, 444, 412, 316, 476,
                                124, 284, 24, 536, 26, 954, 922, 824, 0, 32, 19, 339, 467, 23, 55, 87, 119, 279, 311, 343, 375,
                                83, 144, 146, 86, 54, 278, 246, 470, 854,
                                151, 183, 215, 247, 407, 439, 792, 535, 567, 599, 631, 663, 695, 727, 759, 983};
    u32 fails = 0, nativeBefore = 0, compared = 0;
    for (u32 it = 0; it < iterations && fails < 20; it++) {
        const u32 op = kOps[rng() % (sizeof(kOps) / sizeof(kOps[0]))];
        u32 w = (op << 26) | (r32() & 0x03FFFFFF);
        if (op == 19) {
            static const u32 kXo19[] = {16, 528, 16, 528, 257, 129, 449, 417, 193, 289, 225, 33, 150, 50};
            w = (w & ~(0x3FFu << 1)) | (kXo19[rng() % 14] << 1);
        }
        if (op == 31) {
            const u32 xo = kXo31[rng() % (sizeof(kXo31) / sizeof(kXo31[0]))];
            w = (w & ~(0x3FFu << 1)) | (xo << 1);
            if (xo == 339 || xo == 467) {
                static const u32 kSpr[] = {8, 9, 1, 912, 915, 919, 26, 27, 272, 275, 1008};
                const u32 spr = kSpr[rng() % 11];
                w = (w & ~(0x3FFu << 11)) | ((spr & 31) << 16) | ((spr >> 5) << 11);
            }
        }
        if (op == 63 && (rng() & 1)) {
            static const u32 kXo63[] = {72, 40, 264, 136, 12, 0, 32, 15, 15, 26};
            w = (w & ~(0x3FFu << 1)) | (kXo63[rng() % 10] << 1);
        }
        if (op == 4 && (rng() & 1)) {
            static const u32 kXo4[] = {528, 560, 592, 624, 72, 40, 264, 136};
            w = (w & ~(0x3FFu << 1)) | (kXo4[rng() % 8] << 1);
        }
        if (op == 16 || (op == 19)) {
            // keep BO sane-ish: random but valid encodings are all handled identically
        }
        // Random state; base registers point into the scratch window for memory ops.
        for (u32 i = 0; i < 32; i++) {
            ca.gpr[i] = (rng() & 1) ? r32() : (kScratch + 0x10000 + (r32() & 0xFFFC)) ;
            if (rng() % 4 == 0) ca.gpr[i] = r32() & 0xFF;
        }
        for (u32 i = 0; i < 32; i++) {
            const u32 k = rng() % 6;
            f64 v;
            if (k == 0) v = static_cast<f64>(std::bit_cast<f32>(r32()));
            else if (k == 1) v = std::bit_cast<f64>((static_cast<u64>(r32()) << 32) | r32());
            else if (k == 2) v = static_cast<f64>(static_cast<s32>(r32() % 2001) - 1000) / 8.0;
            else if (k == 3) { static const f64 kSp[] = {0.0, -0.0, 1.0, -1.0, 1e300, -1e-300, 3.4e38, 1e-45}; v = kSp[rng() % 8]; }
            else v = static_cast<f64>(static_cast<f32>((static_cast<s32>(r32() % 20001) - 10000) / 77.0));
            ca.fpr[i].ps0 = v;
            ca.fpr[i].ps1 = (rng() & 1) ? v * 0.5 : static_cast<f64>(std::bit_cast<f32>(r32()));
        }
        for (u32 i = 0; i < 8; i++) ca.gqr[i] = (rng() & 1) ? 0 : (r32() & 0x3F073F07);
        std::memcpy(cb.fpr, ca.fpr, sizeof(ca.fpr));
        std::memcpy(cb.gqr, ca.gqr, sizeof(ca.gqr));
        ca.cr = r32();
        ca.xer = r32() & 0xE0000000u;
        ca.lr = r32();
        ca.ctr = (rng() & 1) ? (r32() & 3) : r32();
        ca.msr = 0x2032;
        ca.srr0 = r32(), ca.srr1 = r32() | 0x2000u;
        cb.srr0 = ca.srr0, cb.srr1 = ca.srr1;
        std::memset(ca.spr, 0, sizeof(ca.spr));
        ca.spr[272] = r32(), ca.spr[275] = r32(), ca.spr[1008] = r32();
        std::memcpy(cb.spr, ca.spr, sizeof(ca.spr));
        ca.pc = kPc;
        ca.insns = 0;
        std::memcpy(cb.gpr, ca.gpr, sizeof(ca.gpr));
        cb.cr = ca.cr, cb.xer = ca.xer, cb.lr = ca.lr, cb.ctr = ca.ctr, cb.msr = ca.msr, cb.pc = ca.pc, cb.insns = 0;
        for (auto& b : init) b = static_cast<u8>(rng());
        mem.copy_in(kScratch, init.data(), kScratchLen);
        mem.write32(kPc, w);

        ia.clearHalt();
        ib.clearHalt();
        const Interpreter::Stop st = ia.run(1);
        mem.copy_out(afterA.data(), kScratch, kScratchLen);
        mem.copy_in(kScratch, init.data(), kScratchLen);
        jit.invalidateAll();
        Jit::Block* blk = jit.compileWords(kPc, &w, 1);
        const u32 res = jit.enter(blk);
        if (res != 0) {  // handed back: let the interpreter finish it like the dispatcher does
            cb.jitFault = 0;
            ib.run(1);
        }
        mem.copy_out(afterB.data(), kScratch, kScratchLen);
        if (st != Interpreter::Stop::Budget) continue;  // faulting cases are covered by the hand-back path
        compared++;

        bool ok = std::memcmp(ca.gpr, cb.gpr, sizeof(ca.gpr)) == 0 && ca.cr == cb.cr && ca.xer == cb.xer && ca.lr == cb.lr && ca.msr == cb.msr && ca.srr0 == cb.srr0 && ca.srr1 == cb.srr1 &&
                  std::memcmp(ca.spr, cb.spr, sizeof(ca.spr)) == 0 &&
                  ca.ctr == cb.ctr && ca.pc == cb.pc && std::memcmp(ca.fpr, cb.fpr, sizeof(ca.fpr)) == 0 && std::memcmp(ca.gqr, cb.gqr, sizeof(ca.gqr)) == 0 && ca.insns == cb.insns && afterA == afterB;
        if (!ok) {
            fails++;
            std::printf("[jit-test] MISMATCH insn %08X (op %u xo %u)\n", w, op, (w >> 1) & 0x3FF);
            for (u32 i = 0; i < 32; i++)
                if (ca.gpr[i] != cb.gpr[i]) std::printf("    r%u interp %08X jit %08X\n", i, ca.gpr[i], cb.gpr[i]);
            if (ca.cr != cb.cr) std::printf("    cr interp %08X jit %08X\n", ca.cr, cb.cr);
            if (ca.xer != cb.xer) std::printf("    xer interp %08X jit %08X\n", ca.xer, cb.xer);
            if (ca.lr != cb.lr) std::printf("    lr interp %08X jit %08X\n", ca.lr, cb.lr);
            if (ca.ctr != cb.ctr) std::printf("    ctr interp %08X jit %08X\n", ca.ctr, cb.ctr);
            if (ca.pc != cb.pc) std::printf("    pc interp %08X jit %08X\n", ca.pc, cb.pc);
            if (ca.insns != cb.insns) std::printf("    insns interp %llu jit %llu\n", (unsigned long long)ca.insns, (unsigned long long)cb.insns);
            if (afterA != afterB) std::printf("    memory differs\n");
            for (u32 i = 0; i < 32; i++)
                if (std::memcmp(&ca.fpr[i], &cb.fpr[i], sizeof(PairedSingle)))
                    std::printf("    f%u interp %a/%a jit %a/%a\n", i, ca.fpr[i].ps0, ca.fpr[i].ps1, cb.fpr[i].ps0, cb.fpr[i].ps1);
        }
    }
    (void)nativeBefore;
    std::printf("[jit-test] %u compared, %u mismatches (%llu native, %llu fallback compiles)\n", compared, fails,
                static_cast<unsigned long long>(jit.nativeInsns), static_cast<unsigned long long>(jit.fallbackInsns));
    return fails ? 1 : 0;
}

}  // namespace g2c
