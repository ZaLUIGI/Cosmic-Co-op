#include "jit.hpp"

#include "interpreter.hpp"

#include <xbyak/xbyak.h>

#include <algorithm>
#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <initializer_list>
#include <string>
#include <memory>

namespace g2c {

u64 gJitFallbackHist[65536] = {};

namespace {

constexpr u32 kMaxBlock = 64;
constexpr int kHostCallStack = 64 * 1024;  // host stack guest calls may use (16 bytes each)
constexpr u32 kDirectBase = 0x80000000u;
constexpr u32 kDirectSize = 0x00800000u;  // MEM1 code: 0x80000000-0x807FFFFF

u32 jitRead8(CpuContext* c, u32 a) {
    try { return c->mem.read8(a); } catch (const GuestFault&) { c->jitFault = 1; return 0; }
}
u32 jitRead16(CpuContext* c, u32 a) {
    try { return c->mem.read16(a); } catch (const GuestFault&) { c->jitFault = 1; return 0; }
}
u32 jitRead16s(CpuContext* c, u32 a) {
    try { return static_cast<u32>(static_cast<s32>(static_cast<s16>(c->mem.read16(a)))); } catch (const GuestFault&) { c->jitFault = 1; return 0; }
}
u32 jitRead32(CpuContext* c, u32 a) {
    try { return c->mem.read32(a); } catch (const GuestFault&) { c->jitFault = 1; return 0; }
}
u64 jitRead64(CpuContext* c, u32 a) {
    try { return c->mem.read64(a); } catch (const GuestFault&) { c->jitFault = 1; return 0; }
}
void jitWrite64(CpuContext* c, u32 a, u64 v) {
    try { c->mem.write64(a, v); } catch (const GuestFault&) { c->jitFault = 1; }
}
void jitWrite8(CpuContext* c, u32 a, u32 v) {
    try { c->mem.write8(a, static_cast<u8>(v)); } catch (const GuestFault&) { c->jitFault = 1; }
}
void jitWrite16(CpuContext* c, u32 a, u32 v) {
    try { c->mem.write16(a, static_cast<u16>(v)); } catch (const GuestFault&) { c->jitFault = 1; }
}
void jitWrite32(CpuContext* c, u32 a, u32 v) {
    try { c->mem.write32(a, v); } catch (const GuestFault&) { c->jitFault = 1; }
}
u32 jitFallback(Interpreter* in, u32 w, u32 pc) {
    gJitFallbackHist[jitOpKey(w)]++;
    return in->execForJit(w, pc) ? 1u : 0u;
}
u32 jitHook(Interpreter* in, u32 pc) { return in->hookForJit(pc); }
void jitHookDeclined(Interpreter* in, u32 pc) { in->hookDeclined(pc); }

// Quantized psq_l/psq_st: the GQR's 6-bit signed scale s as 2^-s (loads) and 2^s (stores), as
// dequant()/quant() compute it.
struct PsqScales {
    f64 load[64], store[64];
    PsqScales() {
        for (int i = 0; i < 64; i++) {
            const int s = (i & 0x20) ? i - 64 : i;
            load[i] = std::ldexp(1.0, -s);
            store[i] = std::ldexp(1.0, s);
        }
    }
};
const PsqScales kPsqScales;

}  // namespace

// Primary opcode in the high bits, the extended opcode that tells instructions apart below.
u32 jitOpKey(u32 w) {
    const u32 op = w >> 26, xo10 = (w >> 1) & 0x3FF, xo5 = (w >> 1) & 0x1F, x6 = (w >> 1) & 0x3F;
    u32 sub = 0;
    if (op == 31 || op == 19) sub = xo10;
    else if (op == 59) sub = xo5;
    else if (op == 63) sub = xo5 >= 18 ? xo5 : xo10;  // A-form (frC in the xo bits) or X-form
    else if (op == 4) sub = (x6 == 6 || x6 == 7 || x6 == 38 || x6 == 39) ? x6 : xo5 >= 10 ? xo5 : xo10;
    return (op << 10) | sub;
}

std::string jitOpName(u32 key) {
    const u32 op = key >> 10, sub = key & 0x3FF;
    auto pick = [](u32 v, std::initializer_list<std::pair<u32, const char*>> names) -> const char* {
        for (const auto& [k, n] : names) {
            if (k == v) return n;
        }
        return nullptr;
    };
    const char* n = nullptr;
    switch (op) {
    case 3: n = "twi"; break;
    case 7: n = "mulli"; break;
    case 17: n = "sc"; break;
    case 46: n = "lmw"; break;
    case 47: n = "stmw"; break;
    case 56: n = "psq_l (quantized)"; break;
    case 57: n = "psq_lu (quantized)"; break;
    case 60: n = "psq_st (quantized)"; break;
    case 61: n = "psq_stu (quantized)"; break;
    case 4:
        n = pick(sub, {{6, "psq_lx"}, {7, "psq_stx"}, {38, "psq_lux"}, {39, "psq_stux"}, {10, "ps_sum0"}, {11, "ps_sum1"}, {12, "ps_muls0"},
                       {13, "ps_muls1"}, {14, "ps_madds0"}, {15, "ps_madds1"}, {18, "ps_div"}, {20, "ps_sub"}, {21, "ps_add"}, {23, "ps_sel"},
                       {24, "ps_res"}, {25, "ps_mul"}, {26, "ps_rsqrte"}, {28, "ps_msub"}, {29, "ps_madd"}, {30, "ps_nmsub"}, {31, "ps_nmadd"},
                       {0, "ps_cmpu0"}, {32, "ps_cmpo0"}, {64, "ps_cmpu1"}, {96, "ps_cmpo1"}, {40, "ps_neg"}, {72, "ps_mr"}, {136, "ps_nabs"},
                       {264, "ps_abs"}, {528, "ps_merge00"}, {560, "ps_merge01"}, {592, "ps_merge10"}, {624, "ps_merge11"}, {1014, "dcbz_l"}});
        break;
    case 59:
        n = pick(sub, {{18, "fdivs"}, {20, "fsubs"}, {21, "fadds"}, {22, "fsqrts"}, {24, "fres"}, {25, "fmuls"}, {28, "fmsubs"}, {29, "fmadds"},
                       {30, "fnmsubs"}, {31, "fnmadds"}});
        break;
    case 63:
        n = pick(sub, {{18, "fdiv"}, {20, "fsub"}, {21, "fadd"}, {22, "fsqrt"}, {23, "fsel"}, {25, "fmul"}, {26, "frsqrte"}, {28, "fmsub"},
                       {29, "fmadd"}, {30, "fnmsub"}, {31, "fnmadd"}, {0, "fcmpu"}, {32, "fcmpo"}, {12, "frsp"}, {14, "fctiw"}, {15, "fctiwz"},
                       {38, "mtfsb1"}, {40, "fneg"}, {64, "mcrfs"}, {70, "mtfsb0"}, {72, "fmr"}, {134, "mtfsfi"}, {136, "fnabs"}, {264, "fabs"},
                       {583, "mffs"}, {711, "mtfsf"}});
        break;
    case 19:
        n = pick(sub, {{0, "mcrf"}, {16, "bclr"}, {528, "bcctr"}, {50, "rfi"}, {150, "isync"}, {33, "crnor"}, {129, "crandc"}, {193, "crxor"},
                       {225, "crnand"}, {257, "crand"}, {289, "creqv"}, {417, "crorc"}, {449, "cror"}});
        break;
    case 31:
        n = pick(sub, {{0, "cmp"}, {32, "cmpl"}, {4, "tw"}, {20, "lwarx"}, {150, "stwcx."}, {24, "slw"}, {536, "srw"}, {792, "sraw"}, {824, "srawi"},
                       {339, "mfspr (time base / decrementer)"}, {467, "mtspr"}, {371, "mftb"}, {1014, "dcbz"}, {982, "icbi"}, {598, "sync"},
                       {146, "mtmsr"}, {83, "mfmsr"}, {210, "mtsr"}, {242, "mtsrin"}, {595, "mfsr"}, {659, "mfsrin"}, {534, "lwbrx"},
                       {662, "stwbrx"}, {790, "lhbrx"}, {918, "sthbrx"}, {533, "lswx"}, {597, "lswi"}, {661, "stswx"}, {725, "stswi"},
                       {512, "mcrxr"}, {310, "eciwx"}, {438, "ecowx"}, {306, "tlbie"}, {566, "tlbsync"}, {19, "mfcr"}, {144, "mtcrf"}});
        if (!n && (sub & 0x200)) {  // XO-form with OE set
            n = pick(sub & 0x1FF, {{266, "addo"}, {10, "addco"}, {138, "addeo"}, {202, "addzeo"}, {234, "addmeo"}, {40, "subfo"}, {8, "subfco"},
                                   {136, "subfeo"}, {200, "subfzeo"}, {232, "subfmeo"}, {104, "nego"}, {235, "mullwo"}, {459, "divwuo"},
                                   {491, "divwo"}});
        }
        if (!n) n = pick(sub & 0x1FF, {{459, "divwu (by 0 or overflow)"}, {491, "divw (by 0 or overflow)"}});
        break;
    default: break;
    }
    if (n) return n;
    if (op >= 32 && op <= 55) return "load/store op " + std::to_string(op) + " (update form)";
    return "op " + std::to_string(op) + " xo " + std::to_string(sub);
}

namespace {

inline u32 mask32(u32 mb, u32 me) {
    const u32 a = 0xFFFFFFFFu >> mb;
    const u32 b = me == 31 ? 0xFFFFFFFFu : ~(0xFFFFFFFFu >> (me + 1));
    return mb <= me ? (a & b) : (a | b);
}

// Instructions that end a block when run through the interpreter: they may change the PC,
// the MSR, translation or code, or deliver an exception.
bool isTerminator(u32 w) {
    const u32 op = w >> 26;
    if (op == 16 || op == 18 || op == 17 || op == 3) return true;
    if (op == 19) {
        const u32 xo = (w >> 1) & 0x3FF;
        // CR logical ops and mcrf are plain register updates.
        return !(xo == 0 || xo == 257 || xo == 129 || xo == 289 || xo == 225 || xo == 33 || xo == 449 || xo == 417 || xo == 193);
    }
    if (op == 31) {
        const u32 xo = (w >> 1) & 0x3FF;
        if (xo == 467) {  // mtspr: blocks still end at system registers, keeping interrupt points stable
            const u32 spr = ((w >> 16) & 31) | (((w >> 11) & 31) << 5);
            return !(spr == 1 || spr == 8 || spr == 9 || (spr >= 912 && spr <= 919));
        }
        return xo == 146 || xo == 210 || xo == 242 || xo == 982 || xo == 4 || xo == 598;
    }
    return false;
}

}  // namespace

// ------------------------------------------------------------------ emitter
struct JitEmitter : Xbyak::CodeGenerator {
    // The code space: 64 MB, or G2C_JIT_CODE_MB (testing). When it runs out every block is compiled
    // again from wherever the game goes next, so blocks can start at other places than before.
    static std::size_t codeSize() {
        static const std::size_t n = [] {
            const char* e = std::getenv("G2C_JIT_CODE_MB");
            const long mb = e ? std::atol(e) : 0;
            return static_cast<std::size_t>(mb > 0 ? mb : 64) << 20;
        }();
        return n;
    }
    JitEmitter() : Xbyak::CodeGenerator(codeSize()) {}
};

namespace {

using namespace Xbyak::util;

#ifdef _WIN32
const Xbyak::Reg64 ARG0 = rcx, ARG1 = rdx, ARG2 = r8;
const Xbyak::Reg32 ARG1d = edx, ARG2d = r8d;
#else
const Xbyak::Reg64 ARG0 = rdi, ARG1 = rsi, ARG2 = rdx;
const Xbyak::Reg32 ARG1d = esi, ARG2d = edx;
#endif

struct Offsets {
    std::ptrdiff_t gpr, cr, lr, ctr, xer, pc, insns, fault, fpr, gqr, linkUntil, msr, srr0, srr1, spr, jitStackLimit;
};

using Block = Jit::Block;
struct JitExitSite {
    u8* site;
    u32 target;
};

class BlockBuilder {
public:
    BlockBuilder(JitEmitter& e, const Offsets& o, Interpreter& in) : g(e), off(o), interp(in) {}

    GatherPipeFast* gather = nullptr;  // the gather pipe's fast path, or none

    // Set by the compiler before emitting: block start, return-to-dispatcher code, direct table.
    u32 blockStart = 0;
    const u8* exit0 = nullptr;
    Block* const* directTable = nullptr;
    std::vector<JitExitSite>* exits = nullptr;
    bool exited = false;

    // Counts the instructions up to and including pc as retired.
    void countTo(u32 pc) { g.sub(rbp, static_cast<int>((pc - blockStart) / 4 + 1)); }
    // Jump (or call) to a guest address known now, patched once its block exists; c.pc is already set.
    void jumpStatic(u32 target, bool call = false) {
        exits->push_back({const_cast<u8*>(g.getCurr()), target});
        if (call) g.call(exit0);  // rel32 like the jump: patching keeps the opcode
        else g.jmp(exit0, Xbyak::CodeGenerator::T_NEAR);
    }
    // Leaves the block for a known guest address.
    void exitStatic(u32 target, u32 pc) {
        countTo(pc);
        g.mov(PC(), target);
        jumpStatic(target);
        exited = true;
    }
    // rax = the block for c.pc from the direct table, or leave for the dispatcher.
    void lookupDynamic() {
        g.mov(eax, PC());
        g.sub(eax, kDirectBase);
        g.cmp(eax, kDirectSize);
        g.jae(exit0);
        g.mov(rdx, reinterpret_cast<std::size_t>(directTable));
        g.mov(rax, g.qword[rdx + rax * 2]);  // eax is 4-aligned; entries are 8 bytes
        g.test(rax, rax);
        g.jz(exit0);
    }
    // Leaves the block for the address in c.pc (bctr, rfi): direct table lookup.
    void exitDynamic(u32 pc) {
        countTo(pc);
        lookupDynamic();
        g.jmp(g.qword[rax]);  // Block::linkEntry
        exited = true;
    }
    // Guest call (bl, bctrl) with c.pc = callee and LR = pc + 4 already set: pushes the guest return
    // address and calls the callee's block, so its blr can return with a host ret, which the CPU predicts.
    void callGuest(u32 pc, bool dynamic, u32 target) {
        countTo(pc);
        Xbyak::Label plain;
        if (dynamic) lookupDynamic();
        g.cmp(rsp, g.qword[rbx + off.jitStackLimit]);
        g.jbe(plain, Xbyak::CodeGenerator::T_NEAR);
        g.push(g.dword, pc + 4);  // sign-extended to 8 bytes; only the low half is compared
        if (dynamic) g.call(g.qword[rax]);
        else jumpStatic(target, true);
        // A host ret lands here: continue at pc + 4.
        g.add(rsp, 8);
        g.mov(PC(), pc + 4);
        jumpStatic(pc + 4);
        g.L(plain);  // host stack used up: a plain jump
        if (dynamic) g.jmp(g.qword[rax]);
        else jumpStatic(target);
        exited = true;
    }
    // blr with c.pc = r15d = LR: a host ret when the innermost guest call pushed that address.
    void returnGuest(u32 pc) {
        countTo(pc);
        returnToR15();
        exited = true;
    }
    void returnToR15() {
        Xbyak::Label table;
        g.cmp(r15d, g.dword[rsp + 8]);
        g.jne(table);
        g.ret();
        g.L(table);
        lookupDynamic();
        g.jmp(g.qword[rax]);
    }
    // A block at a hooked address runs the hook first (Interpreter::hookForJit): when it declines,
    // the function's own code follows; when it replaced the function, on to c.pc like a blr; else
    // back to the dispatcher.
    void hookPrologue(u32 pc) {
        Xbyak::Label body;
        g.mov(ARG0, reinterpret_cast<std::size_t>(&interp));
        g.mov(ARG1d, pc);
        callAbs(reinterpret_cast<const void*>(&jitHook));
        g.test(eax, eax);
        g.jz(body, Xbyak::CodeGenerator::T_NEAR);
        g.cmp(eax, 1);
        g.jne(exit0);
        g.mov(r15d, PC());
        returnToR15();
        g.L(body);
    }

    // Code emitted after the block (slow paths), out of the way of the fast ones.
    std::vector<std::function<void()>> cold;
    std::vector<std::unique_ptr<Xbyak::Label>> labels;
    Xbyak::Label& label() {
        labels.push_back(std::make_unique<Xbyak::Label>());
        return *labels.back();
    }

    Xbyak::Address R(u32 r) { return g.dword[rbx + off.gpr + static_cast<int>(r) * 4]; }
    Xbyak::Address CRF(u32 field) { return g.byte[rbx + off.cr + static_cast<int>(field)]; }
    Xbyak::Address LR() { return g.dword[rbx + off.lr]; }
    Xbyak::Address CTR() { return g.dword[rbx + off.ctr]; }
    Xbyak::Address XER() { return g.dword[rbx + off.xer]; }
    Xbyak::Address PC() { return g.dword[rbx + off.pc]; }

    // Calls fn (absolute address) with the ABI's argument registers already loaded.
    // Guest calls may have pushed onto the host stack, so this makes the callee's shadow space.
    // c.insns is brought up to date for the callee (the interpreter's timers read it), and the budget
    // is recomputed afterwards.
    void callAbs(const void* fn) {
        g.mov(rax, g.qword[rbx + off.linkUntil]);
        g.sub(rax, rbp);
        g.mov(g.qword[rbx + off.insns], rax);
        g.sub(rsp, 32);
        g.mov(rax, reinterpret_cast<std::size_t>(fn));
        g.call(rax);
        g.add(rsp, 32);
        g.mov(rbp, g.qword[rbx + off.linkUntil]);
        g.sub(rbp, g.qword[rbx + off.insns]);
    }

    // A compare sets a CR field in two parts: soFirst() before the cmp/test (r9d = XER[SO]), then
    // crFromFlags() after it, which leaves the host flags alone, so a conditional branch on that
    // field right after can test them directly (liveField).
    void soFirst() {
        g.movzx(r9d, g.byte[rbx + off.xer + 3]);
        g.shr(r9d, 7);
    }
    void crFromFlags(u32 field, bool isSigned) {
        g.lea(r8d, g.ptr[r9 + 4]);
        g.lea(r10d, g.ptr[r9 + 8]);
        if (isSigned) g.cmovl(r8d, r10d);
        else g.cmovb(r8d, r10d);
        g.lea(r10d, g.ptr[r9 + 2]);
        g.cmove(r8d, r10d);
        g.mov(CRF(field), r8b);
        liveField = static_cast<int>(field);
        liveSigned = isSigned;
    }
    void recordEax() {
        soFirst();
        g.test(eax, eax);
        crFromFlags(0, true);
    }
    // The CR field whose compare's host flags are still live (-1: none), for the next instruction.
    int liveField = -1;
    bool liveSigned = false;
    int prevLiveField = -1;  // liveField as the instruction being emitted found it
    // XER[CA] = host CF.
    void caFromCf() {
        g.setc(r8b);
        g.movzx(r8d, r8b);
        g.shl(r8d, 29);
        g.mov(r9d, XER());
        g.and_(r9d, ~(1u << 29));
        g.or_(r9d, r8d);
        g.mov(XER(), r9d);
    }

    // EA into r14d.
    void eaD(u32 a, s32 simm) {
        if (a) {
            g.mov(r14d, R(a));
            if (simm) g.add(r14d, simm);
        } else {
            g.mov(r14d, static_cast<u32>(simm));
        }
    }
    void eaX(u32 a, u32 b) {
        g.mov(r14d, R(b));
        if (a) g.add(r14d, R(a));
    }

    // Load `size` bytes from [r14d] into eax; fault -> fail. MEM1 is checked inline (a lea and a
    // compare); MEM2 and the interpreter's memory path are out of line.
    void load(u32 size, bool sext, Xbyak::Label& fail) {
        Xbyak::Label& slowPaths = label();
        Xbyak::Label& done = label();
        const auto access = [this, size, sext](const Xbyak::Reg64& base) {
            switch (size) {
            case 8:
                g.mov(rax, g.qword[base + rdx]);
                g.bswap(rax);
                break;
            case 4:
                g.mov(eax, g.dword[base + rdx]);
                g.bswap(eax);
                break;
            case 2:
                g.movzx(eax, g.word[base + rdx]);
                g.rol(ax, 8);
                if (sext) g.movsx(eax, ax);
                else g.movzx(eax, ax);
                break;
            default:
                g.movzx(eax, g.byte[base + rdx]);
                break;
            }
        };
        g.lea(edx, g.ptr[r14 - 0x80000000]);
        g.cmp(edx, WiiMemory::MEM1_SIZE - size);
        g.ja(slowPaths, Xbyak::CodeGenerator::T_NEAR);
        access(r12);
        g.L(done);
        Xbyak::Label* const f = &fail;
        cold.push_back([this, &slowPaths, &done, f, size, sext, access] {
            Xbyak::Label slow;
            g.L(slowPaths);
            g.mov(eax, r14d);
            g.shr(eax, 28);
            g.cmp(eax, 9);
            g.jne(slow);
            g.mov(edx, r14d);
            g.and_(edx, 0x0FFFFFFF);
            g.cmp(edx, WiiMemory::MEM2_SIZE - size);
            g.ja(slow);
            access(r13);
            g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
            g.L(slow);
            g.mov(ARG0, rbx);
            g.mov(ARG1d, r14d);
            callAbs(size == 8 ? reinterpret_cast<const void*>(&jitRead64)
                    : size == 4 ? reinterpret_cast<const void*>(&jitRead32)
                    : size == 2 ? (sext ? reinterpret_cast<const void*>(&jitRead16s) : reinterpret_cast<const void*>(&jitRead16))
                                : reinterpret_cast<const void*>(&jitRead8));
            g.cmp(g.dword[rbx + off.fault], 0);
            g.jne(*f, Xbyak::CodeGenerator::T_NEAR);
            g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
        });
    }

    // Store the low `size` bytes of r15d to [r14d]; fault -> fail. Laid out like load().
    void store(u32 size, Xbyak::Label& fail) {
        Xbyak::Label& slowPaths = label();
        Xbyak::Label& done = label();
        const auto access = [this, size](const Xbyak::Reg64& base) {
            g.mov(rax, r15);
            switch (size) {
            case 8:
                g.bswap(rax);
                g.mov(g.qword[base + rdx], rax);
                break;
            case 4:
                g.bswap(eax);
                g.mov(g.dword[base + rdx], eax);
                break;
            case 2:
                g.rol(ax, 8);
                g.mov(g.word[base + rdx], ax);
                break;
            default:
                g.mov(g.byte[base + rdx], al);
                break;
            }
        };
        g.lea(edx, g.ptr[r14 - 0x80000000]);
        g.cmp(edx, WiiMemory::MEM1_SIZE - size);
        g.ja(slowPaths, Xbyak::CodeGenerator::T_NEAR);
        access(r12);
        g.L(done);
        Xbyak::Label* const f = &fail;
        cold.push_back([this, &slowPaths, &done, f, size, access] {
            Xbyak::Label slow;
            g.L(slowPaths);
            g.mov(eax, r14d);
            g.shr(eax, 28);
            g.cmp(eax, 9);
            g.jne(slow);
            g.mov(edx, r14d);
            g.and_(edx, 0x0FFFFFFF);
            g.cmp(edx, WiiMemory::MEM2_SIZE - size);
            g.ja(slow);
            access(r13);
            g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
            g.L(slow);
            if (gather) {
                // The gather pipe (0xCC008000-0xCC008FFF): the bytes go straight into Mmio's buffer
                // while there is room and the path is on (GatherPipeFast), else the call below.
                Xbyak::Label call;
                g.mov(eax, r14d);
                g.and_(eax, 0xFFFFF000u);
                g.cmp(eax, 0xCC008000u);
                g.jne(call, Xbyak::CodeGenerator::T_NEAR);
                g.mov(rcx, reinterpret_cast<std::size_t>(gather));
                g.mov(rax, g.qword[rcx + offsetof(GatherPipeFast, cur)]);
                g.lea(rdx, g.ptr[rax + size]);
                g.cmp(rdx, g.qword[rcx + offsetof(GatherPipeFast, end)]);
                g.ja(call, Xbyak::CodeGenerator::T_NEAR);
                switch (size) {
                case 8: g.mov(r8, r15); g.bswap(r8); g.mov(g.qword[rax], r8); break;
                case 4: g.mov(r8d, r15d); g.bswap(r8d); g.mov(g.dword[rax], r8d); break;
                case 2: g.mov(r8d, r15d); g.rol(r8w, 8); g.mov(g.word[rax], r8w); break;
                default: g.mov(g.byte[rax], r15b); break;
                }
                g.mov(g.qword[rcx + offsetof(GatherPipeFast, cur)], rdx);
                g.add(g.qword[rcx + offsetof(GatherPipeFast, writes)], size == 8 ? 2 : 1);  // as two 4-byte writes
                g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
                g.L(call);
            }
            g.mov(ARG0, rbx);
            g.mov(ARG1d, r14d);
            g.mov(ARG2, r15);
            callAbs(size == 8 ? reinterpret_cast<const void*>(&jitWrite64)
                    : size == 4 ? reinterpret_cast<const void*>(&jitWrite32)
                    : size == 2 ? reinterpret_cast<const void*>(&jitWrite16)
                                : reinterpret_cast<const void*>(&jitWrite8));
            g.cmp(g.dword[rbx + off.fault], 0);
            g.jne(*f, Xbyak::CodeGenerator::T_NEAR);
            g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
        });
    }

    // Branch condition (BO, BI) with the CTR decrement; jumps to notTaken when it fails.
    void branchCond(u32 bo, u32 bi, bool useCtr, Xbyak::Label& notTaken) {
        if (useCtr && !(bo & 4)) {
            g.sub(CTR(), 1);
            g.cmp(CTR(), 0);
            if (bo & 2) g.jne(notTaken, Xbyak::CodeGenerator::T_NEAR);  // branch if CTR == 0
            else g.je(notTaken, Xbyak::CodeGenerator::T_NEAR);
        }
        if (!(bo & 16)) {
            g.test(CRF(bi >> 2), 8u >> (bi & 3));
            if ((bo >> 3) & 1) g.jz(notTaken, Xbyak::CodeGenerator::T_NEAR);
            else g.jnz(notTaken, Xbyak::CodeGenerator::T_NEAR);
        }
    }
    // The condition alone (no CTR decrement) on LT, GT or EQ of the field the previous instruction
    // compared into: one jump on its host flags. False (nothing emitted) otherwise.
    bool fusedCond(u32 bo, u32 bi, bool useCtr, Xbyak::Label& notTaken) {
        if ((bo & 16) || (useCtr && !(bo & 4)) || static_cast<int>(bi >> 2) != prevLiveField || (bi & 3) == 3) return false;
        const bool want = (bo >> 3) & 1;  // branch when the bit is set
        const auto T = Xbyak::CodeGenerator::T_NEAR;
        const u32 bit = bi & 3;
        if (bit == 2) {  // EQ
            if (want) g.jne(notTaken, T);
            else g.je(notTaken, T);
        } else if (bit == 0 && liveSigned) {  // LT
            if (want) g.jge(notTaken, T);
            else g.jl(notTaken, T);
        } else if (bit == 0) {
            if (want) g.jae(notTaken, T);
            else g.jb(notTaken, T);
        } else if (liveSigned) {  // GT
            if (want) g.jle(notTaken, T);
            else g.jg(notTaken, T);
        } else {
            if (want) g.jbe(notTaken, T);
            else g.ja(notTaken, T);
        }
        return true;
    }

    Xbyak::Address F0(u32 r) { return g.qword[rbx + off.fpr + static_cast<int>(r) * 16]; }
    Xbyak::Address F1(u32 r) { return g.qword[rbx + off.fpr + static_cast<int>(r) * 16 + 8]; }
    Xbyak::Address FP(u32 r) { return g.xword[rbx + off.fpr + static_cast<int>(r) * 16]; }
    Xbyak::Address GQR(u32 i) { return g.dword[rbx + off.gqr + static_cast<int>(i) * 4]; }

    // lmw/stmw: one range check, then plain moves; anything outside MEM1/MEM2 takes the fallback.
    void multiWord(u32 d, u32 a, s32 simm, bool isStore, u32 w, u32 pc, Xbyak::Label& fail) {
        const u32 size = (32 - d) * 4;
        Xbyak::Label m2, slow, go, done;
        eaD(a, simm);
        g.mov(eax, r14d);
        g.shr(eax, 28);
        g.mov(edx, r14d);
        g.and_(edx, 0x0FFFFFFF);
        g.cmp(eax, 8);
        g.jne(m2);
        g.cmp(edx, WiiMemory::MEM1_SIZE - size);
        g.ja(slow, Xbyak::CodeGenerator::T_NEAR);
        g.lea(rcx, g.ptr[r12 + rdx]);
        g.jmp(go);
        g.L(m2);
        g.cmp(eax, 9);
        g.jne(slow, Xbyak::CodeGenerator::T_NEAR);
        g.cmp(edx, WiiMemory::MEM2_SIZE - size);
        g.ja(slow, Xbyak::CodeGenerator::T_NEAR);
        g.lea(rcx, g.ptr[r13 + rdx]);
        g.L(go);
        for (u32 r = d; r < 32; r++) {
            const int at = static_cast<int>((r - d) * 4);
            if (isStore) {
                g.mov(eax, R(r));
                g.bswap(eax);
                g.mov(g.dword[rcx + at], eax);
            } else {
                g.mov(eax, g.dword[rcx + at]);
                g.bswap(eax);
                g.mov(R(r), eax);
            }
        }
        g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
        g.L(slow);
        fallbackCall(w, pc, fail);
        g.L(done);
    }

    // CR bit operation: CR[d] = op(CR[a], CR[b]).
    void crLogic(u32 xo, u32 d, u32 a, u32 b) {
        g.movzx(ecx, CRF(a >> 2));
        g.shr(ecx, static_cast<int>(3 - (a & 3)));
        g.movzx(edx, CRF(b >> 2));
        g.shr(edx, static_cast<int>(3 - (b & 3)));
        switch (xo) {
        case 257: g.and_(ecx, edx); break;                // crand
        case 129: g.not_(edx); g.and_(ecx, edx); break;   // crandc
        case 449: g.or_(ecx, edx); break;                 // cror
        case 417: g.not_(edx); g.or_(ecx, edx); break;    // crorc
        case 193: g.xor_(ecx, edx); break;                // crxor
        case 289: g.xor_(ecx, edx); g.not_(ecx); break;   // creqv
        case 225: g.and_(ecx, edx); g.not_(ecx); break;   // crnand
        default: g.or_(ecx, edx); g.not_(ecx); break;     // crnor
        }
        g.and_(ecx, 1);
        g.shl(ecx, static_cast<int>(3 - (d & 3)));
        g.movzx(eax, CRF(d >> 2));
        g.and_(eax, ~(8u >> (d & 3)));
        g.or_(eax, ecx);
        g.mov(CRF(d >> 2), al);
    }

    // Interpreter call for one instruction (shared with the generic fallback path).
    void fallbackCall(u32 w, u32 pc, Xbyak::Label& fail) {
        g.mov(ARG0, reinterpret_cast<std::size_t>(&interp));
        g.mov(ARG1d, w);
        g.mov(ARG2d, pc);
        callAbs(reinterpret_cast<const void*>(&jitFallback));
        g.test(eax, eax);
        g.jz(fail, Xbyak::CodeGenerator::T_NEAR);
    }
    void signMask(const Xbyak::Xmm& x) {  // sign bit in both lanes
        g.mov(rax, 0x8000000000000000ull);
        g.movq(x, rax);
        g.movddup(x, x);
    }
    // Round both lanes (or the low lane) to single precision and back, like to_single().
    void roundPacked(const Xbyak::Xmm& x) {
        g.cvtpd2ps(x, x);
        g.cvtps2pd(x, x);
    }
    void roundScalar(const Xbyak::Xmm& x) {
        g.cvtsd2ss(x, x);
        g.cvtss2sd(x, x);
    }
    // eax (float bits) -> both lanes of FPR d.
    void loadSingleBoth(u32 d) {
        g.movd(xmm0, eax);
        g.cvtss2sd(xmm0, xmm0);
        g.movsd(F0(d), xmm0);
        g.movsd(F1(d), xmm0);
    }
    // CR field from a ucomisd (unordered -> 1, as cmpFloat).
    void crFromUcomisd(u32 field) {
        g.mov(r8d, 4);  // GT, unless
        g.mov(r9d, 8);
        g.cmovb(r8d, r9d);  // LT (and unordered: CF ZF PF all set)
        g.mov(r9d, 2);
        g.cmove(r8d, r9d);  // EQ
        g.mov(r9d, 1);
        g.cmovp(r8d, r9d);  // unordered
        g.mov(CRF(field), r8b);
    }

    bool emitFpMem(u32 w, Xbyak::Label& fail) {
        const u32 op = w >> 26;
        const u32 d = (w >> 21) & 31, a = (w >> 16) & 31;
        const s32 simm = static_cast<s16>(w & 0xFFFF);
        const bool upd = op & 1;
        if (upd && a == 0) return false;
        eaD(a, simm);
        switch (op) {
        case 48: case 49: load(4, false, fail); loadSingleBoth(d); break;
        case 50: case 51: load(8, false, fail); g.mov(F0(d), rax); break;
        case 52: case 53:
            g.movsd(xmm0, F0(d));
            g.cvtsd2ss(xmm0, xmm0);
            g.movd(r15d, xmm0);
            store(4, fail);
            break;
        default:
            g.mov(r15, F0(d));
            store(8, fail);
            break;
        }
        if (upd) g.mov(R(a), r14d);
        return true;
    }

    // psq_l/psq_st (D form): inline float fast path, interpreter for quantized GQR types.
    bool emitPsq(u32 w, u32 pc, Xbyak::Label& fail) {
        const u32 op = w >> 26;
        const u32 d = (w >> 21) & 31, a = (w >> 16) & 31;
        const bool upd = op == 57 || op == 61, isLoad = op <= 57;
        if (upd && a == 0) return false;
        s32 offs = static_cast<s32>(w & 0xFFF);
        if (offs & 0x800) offs -= 0x1000;
        const u32 wb = (w >> 15) & 1, gi = (w >> 12) & 7;
        Xbyak::Label quant, done;
        g.test(GQR(gi), isLoad ? 0x00040000u : 0x4u);
        g.jnz(quant, Xbyak::CodeGenerator::T_NEAR);
        eaD(a, offs);
        if (isLoad) {
            load(4, false, fail);
            g.movd(xmm0, eax);
            g.cvtss2sd(xmm0, xmm0);
            g.movsd(xmm3, xmm0);  // ps0 (kept until ps1 is read, like the interpreter writes ps0 first)
            g.movsd(F0(d), xmm3);
            if (wb) {
                g.mov(rax, 0x3FF0000000000000ull);
                g.mov(F1(d), rax);
            } else {
                g.add(r14d, 4);
                load(4, false, fail);
                g.sub(r14d, 4);
                g.movd(xmm0, eax);
                g.cvtss2sd(xmm0, xmm0);
                g.movsd(F1(d), xmm0);
            }
        } else {
            g.movsd(xmm0, F0(d));
            g.cvtsd2ss(xmm0, xmm0);
            g.movd(r15d, xmm0);
            store(4, fail);
            if (!wb) {
                g.movsd(xmm0, F1(d));
                g.cvtsd2ss(xmm0, xmm0);
                g.movd(r15d, xmm0);
                g.add(r14d, 4);
                store(4, fail);
                g.sub(r14d, 4);
            }
        }
        if (upd) g.mov(R(a), r14d);
        g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
        g.L(quant);
        eaD(a, offs);
        if (isLoad) psqLoadQuant(d, gi, wb != 0, fail);
        else psqStoreQuant(d, gi, wb != 0, fail);
        if (upd) g.mov(R(a), r14d);
        g.L(done);
        return true;
    }

    // Quantized psq_l (GQR load type 4 u8, 5 u16, 6 s8, 7 s16), EA in r14d, as psq_load: per value
    // size (type bit 0: 16-bit) the integer is loaded, sign-extended for 6 and 7 (bit 1) and scaled
    // by 2^-scale; ps0 is written before ps1 is read (wb: ps1 = 1.0).
    void psqLoadQuant(u32 d, u32 gi, bool wb, Xbyak::Label& fail) {
        Xbyak::Label half, end;
        g.test(GQR(gi), 0x00010000u);
        g.jnz(half, Xbyak::CodeGenerator::T_NEAR);
        for (u32 size : {1u, 2u}) {
            if (size == 2) g.L(half);
            for (u32 k = 0; k < (wb ? 1u : 2u); k++) {
                if (k) g.add(r14d, size);
                load(size, false, fail);
                if (k) g.sub(r14d, size);
                Xbyak::Label noSign;
                g.test(GQR(gi), 0x00020000u);
                g.jz(noSign);
                if (size == 1) g.movsx(eax, al);
                else g.movsx(eax, ax);
                g.L(noSign);
                g.cvtsi2sd(xmm0, eax);
                g.mov(ecx, GQR(gi));
                g.shr(ecx, 24);
                g.and_(ecx, 63);
                g.mov(rax, reinterpret_cast<std::size_t>(kPsqScales.load));
                g.mulsd(xmm0, g.qword[rax + rcx * 8]);
                g.movsd(k ? F1(d) : F0(d), xmm0);
            }
            if (wb) {
                g.mov(rax, 0x3FF0000000000000ull);
                g.mov(F1(d), rax);
            }
            if (size == 1) g.jmp(end, Xbyak::CodeGenerator::T_NEAR);
        }
        g.L(end);
    }

    // Quantized psq_st (GQR store type 4-7), EA in r14d, as psq_store: each value is scaled by
    // 2^scale, clamped to the type's range (x < lo ? lo : x > hi ? hi : x, so a NaN stays one) and
    // truncated (cvttsd2si, as the C++ cast); ps0 is stored first, then ps1 unless wb.
    void psqStoreQuant(u32 d, u32 gi, bool wb, Xbyak::Label& fail) {
        static constexpr f64 kLo[4] = {0.0, 0.0, -128.0, -32768.0}, kHi[4] = {255.0, 65535.0, 127.0, 32767.0};
        Xbyak::Label type[4], end;
        g.mov(eax, GQR(gi));
        g.and_(eax, 3);
        g.cmp(eax, 1);
        g.je(type[1], Xbyak::CodeGenerator::T_NEAR);
        g.cmp(eax, 2);
        g.je(type[2], Xbyak::CodeGenerator::T_NEAR);
        g.cmp(eax, 3);
        g.je(type[3], Xbyak::CodeGenerator::T_NEAR);
        for (u32 t = 0; t < 4; t++) {
            if (t) g.L(type[t]);
            const u32 size = (t & 1) ? 2 : 1;
            for (u32 k = 0; k < (wb ? 1u : 2u); k++) {
                Xbyak::Label keep, conv;
                g.movsd(xmm0, k ? F1(d) : F0(d));
                g.mov(ecx, GQR(gi));
                g.shr(ecx, 8);
                g.and_(ecx, 63);
                g.mov(rax, reinterpret_cast<std::size_t>(kPsqScales.store));
                g.mulsd(xmm0, g.qword[rax + rcx * 8]);
                g.mov(rax, std::bit_cast<u64>(kLo[t]));
                g.movq(xmm1, rax);
                g.ucomisd(xmm1, xmm0);  // lo > x (ordered): lo
                g.jbe(keep);
                g.movapd(xmm0, xmm1);
                g.jmp(conv);
                g.L(keep);
                g.mov(rax, std::bit_cast<u64>(kHi[t]));
                g.movq(xmm1, rax);
                g.ucomisd(xmm0, xmm1);  // x > hi (ordered): hi
                g.jbe(conv);
                g.movapd(xmm0, xmm1);
                g.L(conv);
                g.cvttsd2si(r15d, xmm0);
                if (k) g.add(r14d, size);
                store(size, fail);
                if (k) g.sub(r14d, size);
            }
            if (t < 3) g.jmp(end, Xbyak::CodeGenerator::T_NEAR);
        }
        g.L(end);
    }

    // op 59 (single) / op 63 (double) arithmetic.
    bool emitFpArith(u32 w, u32 pc, Xbyak::Label& fail) {
        const u32 op = w >> 26;
        const u32 d = (w >> 21) & 31, a = (w >> 16) & 31, b = (w >> 11) & 31, c = (w >> 6) & 31;
        const u32 xo5 = (w >> 1) & 31, xo = (w >> 1) & 0x3FF;
        const bool single = op == 59;
        auto finish = [&] {
            if (single) {
                roundScalar(xmm0);
                g.movsd(F0(d), xmm0);
                g.movsd(F1(d), xmm0);
            } else {
                g.movsd(F0(d), xmm0);
            }
            return true;
        };
        switch (xo5) {
        case 21: g.movsd(xmm0, F0(a)); g.addsd(xmm0, F0(b)); return finish();
        case 20: g.movsd(xmm0, F0(a)); g.subsd(xmm0, F0(b)); return finish();
        case 25: g.movsd(xmm0, F0(a)); g.mulsd(xmm0, F0(c)); return finish();
        case 24:  // fres (single only): 1 / b, rounded to single, into both halves
            if (!single) return false;
            g.mov(rax, 0x3FF0000000000000ull);
            g.movq(xmm0, rax);
            g.divsd(xmm0, F0(b));
            return finish();
        case 18: g.movsd(xmm0, F0(a)); g.divsd(xmm0, F0(b)); return finish();
        case 29: case 28: case 31: case 30:
            g.movsd(xmm0, F0(a));
            g.mulsd(xmm0, F0(c));
            if (xo5 == 29 || xo5 == 31) g.addsd(xmm0, F0(b));
            else g.subsd(xmm0, F0(b));
            if (xo5 >= 30) {
                signMask(xmm1);
                g.xorpd(xmm0, xmm1);
            }
            return finish();
        case 23: {  // fsel (double only)
            if (single) return false;
            Xbyak::Label useB, st;
            g.xorpd(xmm1, xmm1);
            g.movsd(xmm0, F0(a));
            g.ucomisd(xmm0, xmm1);
            g.jp(useB);
            g.jb(useB);
            g.mov(rax, F0(c));
            g.jmp(st);
            g.L(useB);
            g.mov(rax, F0(b));
            g.L(st);
            g.mov(F0(d), rax);
            return true;
        }
        default: break;
        }
        if (single) return false;
        switch (xo) {
        case 15: {  // fctiwz: out-of-range and NaN (x86 returns 0x80000000) take the fallback
            Xbyak::Label slow, done;
            g.cvttsd2si(eax, F0(b));
            g.cmp(eax, 0x80000000u);
            g.je(slow);
            g.mov(rcx, 0xFFF8000000000000ull);
            g.or_(rax, rcx);
            g.mov(F0(d), rax);
            g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
            g.L(slow);
            fallbackCall(w, pc, fail);
            g.L(done);
            return true;
        }
        case 26:  // frsqrte: 1 / sqrt(b), as the interpreter computes it
            g.sqrtsd(xmm1, F0(b));
            g.mov(rax, 0x3FF0000000000000ull);
            g.movq(xmm0, rax);
            g.divsd(xmm0, xmm1);
            g.movsd(F0(d), xmm0);
            return true;
        case 72: g.mov(rax, F0(b)); g.mov(F0(d), rax); return true;  // fmr
        case 40: g.mov(rax, F0(b)); g.btc(rax, 63); g.mov(F0(d), rax); return true;  // fneg
        case 264: g.mov(rax, F0(b)); g.btr(rax, 63); g.mov(F0(d), rax); return true;  // fabs
        case 136: g.mov(rax, F0(b)); g.bts(rax, 63); g.mov(F0(d), rax); return true;  // fnabs
        case 12: g.movsd(xmm0, F0(b)); roundScalar(xmm0); g.movsd(F0(d), xmm0); return true;  // frsp
        case 0: case 32:  // fcmpu/fcmpo
            g.movsd(xmm0, F0(a));
            g.ucomisd(xmm0, F0(b));
            crFromUcomisd(d >> 2);
            return true;
        default: return false;
        }
    }

    // op 4 paired-single arithmetic and moves.
    bool emitPs(u32 w) {
        const u32 d = (w >> 21) & 31, a = (w >> 16) & 31, b = (w >> 11) & 31, c = (w >> 6) & 31;
        const u32 xo5 = (w >> 1) & 31, xo = (w >> 1) & 0x3FF, x6 = (w >> 1) & 0x3F;
        if (x6 == 6 || x6 == 38 || x6 == 7 || x6 == 39) return false;  // psq_lx etc.
        auto out = [&] {
            roundPacked(xmm0);
            g.movupd(FP(d), xmm0);
            return true;
        };
        switch (xo5) {
        case 21: g.movupd(xmm0, FP(a)); g.movupd(xmm1, FP(b)); g.addpd(xmm0, xmm1); return out();
        case 20: g.movupd(xmm0, FP(a)); g.movupd(xmm1, FP(b)); g.subpd(xmm0, xmm1); return out();
        case 18: g.movupd(xmm0, FP(a)); g.movupd(xmm1, FP(b)); g.divpd(xmm0, xmm1); return out();
        case 25: g.movupd(xmm0, FP(a)); g.movupd(xmm1, FP(c)); g.mulpd(xmm0, xmm1); return out();
        case 29: case 28: case 31: case 30:
            g.movupd(xmm0, FP(a));
            g.movupd(xmm1, FP(c));
            g.mulpd(xmm0, xmm1);
            g.movupd(xmm1, FP(b));
            if (xo5 == 29 || xo5 == 31) g.addpd(xmm0, xmm1);
            else g.subpd(xmm0, xmm1);
            if (xo5 >= 30) {
                signMask(xmm1);
                g.xorpd(xmm0, xmm1);
            }
            return out();
        case 12: case 13: case 14: case 15:  // muls0/muls1/madds0/madds1
            g.movupd(xmm0, FP(a));
            g.movddup(xmm1, (xo5 & 1) ? F1(c) : F0(c));
            g.mulpd(xmm0, xmm1);
            if (xo5 >= 14) {
                g.movupd(xmm1, FP(b));
                g.addpd(xmm0, xmm1);
            }
            return out();
        case 10: case 11: {  // ps_sum0 / ps_sum1
            g.movsd(xmm0, F0(a));
            g.addsd(xmm0, F1(b));
            roundScalar(xmm0);
            g.mov(rax, xo5 == 10 ? F1(c) : F0(c));
            if (xo5 == 10) {
                g.movsd(F0(d), xmm0);
                g.mov(F1(d), rax);
            } else {
                g.mov(F0(d), rax);
                g.movsd(F1(d), xmm0);
            }
            return true;
        }
        default: break;
        }
        switch (xo) {
        case 528: case 560: case 592: case 624:  // ps_merge00/01/10/11
            g.mov(rax, (xo == 528 || xo == 560) ? F0(a) : F1(a));
            g.mov(rcx, (xo == 528 || xo == 592) ? F0(b) : F1(b));
            g.mov(F0(d), rax);
            g.mov(F1(d), rcx);
            return true;
        case 72: g.movupd(xmm0, FP(b)); g.movupd(FP(d), xmm0); return true;  // ps_mr
        case 0: case 32: case 64: case 96:  // ps_cmpu0, ps_cmpo0, ps_cmpu1, ps_cmpo1
            g.movsd(xmm0, xo >= 64 ? F1(a) : F0(a));
            g.ucomisd(xmm0, xo >= 64 ? F1(b) : F0(b));
            crFromUcomisd(d >> 2);
            return true;
        case 40: case 264: case 136:  // ps_neg, ps_abs, ps_nabs
            g.movupd(xmm0, FP(b));
            signMask(xmm1);
            if (xo == 40) g.xorpd(xmm0, xmm1);
            else if (xo == 136) g.orpd(xmm0, xmm1);
            else g.andnpd(xmm1, xmm0), g.movapd(xmm0, xmm1);
            g.movupd(FP(d), xmm0);
            return true;
        default: return false;
        }
    }

    // Emits instruction w at pc natively. Returns false (emitting nothing) when unsupported.
    // `ends` is set for native control flow (which writes c.pc itself).
    bool emit(u32 w, u32 pc, Xbyak::Label& fail, bool& ends) {
        prevLiveField = liveField;  // only this instruction may use the flags of the one before
        liveField = -1;
        const u32 op = w >> 26;
        const u32 d = (w >> 21) & 31, a = (w >> 16) & 31, b = (w >> 11) & 31;
        const u32 rc5 = (w >> 6) & 31, me = (w >> 1) & 31;
        const u32 imm = w & 0xFFFF;
        const s32 simm = static_cast<s16>(imm);
        const bool rc = w & 1;
        ends = false;
        switch (op) {
        case 14:  // addi
            if (a) { g.mov(eax, R(a)); g.add(eax, simm); } else { g.mov(eax, static_cast<u32>(simm)); }
            g.mov(R(d), eax);
            return true;
        case 15:  // addis
            if (a) { g.mov(eax, R(a)); g.add(eax, static_cast<u32>(simm) << 16); } else { g.mov(eax, static_cast<u32>(simm) << 16); }
            g.mov(R(d), eax);
            return true;
        case 12: case 13:  // addic(.)
            g.mov(eax, R(a));
            g.add(eax, simm);
            caFromCf();
            g.mov(R(d), eax);
            if (op == 13) recordEax();
            return true;
        case 8:  // subfic: simm - rA, CA = no borrow
            g.mov(eax, static_cast<u32>(simm));
            g.sub(eax, R(a));
            g.cmc();
            caFromCf();
            g.mov(R(d), eax);
            return true;
        case 7:  // mulli
            g.mov(eax, R(a));
            g.imul(eax, eax, simm);
            g.mov(R(d), eax);
            return true;
        case 11:  // cmpi
            soFirst();
            g.mov(eax, R(a));
            g.cmp(eax, simm);
            crFromFlags(d >> 2, true);
            return true;
        case 10:  // cmpli
            soFirst();
            g.mov(eax, R(a));
            g.cmp(eax, imm);
            crFromFlags(d >> 2, false);
            return true;
        case 24: case 25: case 26: case 27: case 28: case 29: {
            const u32 v = (op & 1) ? imm << 16 : imm;
            g.mov(eax, R(d));
            if (op <= 25) g.or_(eax, v);
            else if (op <= 27) g.xor_(eax, v);
            else g.and_(eax, v);
            g.mov(R(a), eax);
            if (op >= 28) recordEax();
            return true;
        }
        case 21: case 20: case 23: {  // rlwinm, rlwimi, rlwnm
            const u32 m = mask32(rc5, me);
            g.mov(eax, R(d));
            if (op == 23) {
                g.mov(ecx, R(b));
                g.rol(eax, cl);
            } else if (b) {
                g.rol(eax, static_cast<int>(b));
            }
            g.and_(eax, m);
            if (op == 20) {
                g.mov(ecx, R(a));
                g.and_(ecx, ~m);
                g.or_(eax, ecx);
            }
            g.mov(R(a), eax);
            if (rc) recordEax();
            return true;
        }
        case 32: case 33: case 34: case 35: case 40: case 41: case 42: case 43: {  // loads
            if ((op & 1) && (a == 0 || a == d)) return false;
            eaD(a, simm);
            load(op <= 33 ? 4 : op <= 35 ? 1 : 2, op >= 42, fail);
            g.mov(R(d), eax);
            if (op & 1) g.mov(R(a), r14d);
            return true;
        }
        case 36: case 37: case 38: case 39: case 44: case 45: {  // stores
            if ((op & 1) && a == 0) return false;
            eaD(a, simm);
            g.mov(r15d, R(d));
            store(op <= 37 ? 4 : op <= 39 ? 1 : 2, fail);
            if (op & 1) g.mov(R(a), r14d);
            return true;
        }
        case 17:  // sc: the system call exception as Interpreter::exception takes it, then on to its handler
            // (DCFlushRange and friends end with one, hundreds of times a frame). Before, the
            // interpreter took it and the dispatcher went on to the handler; with the time still to
            // run (rbp) unchanged, the dispatcher had nothing else to do there, so a linked jump is
            // the same.
            g.mov(eax, g.dword[rbx + off.msr]);
            g.mov(ecx, eax);
            g.and_(ecx, 0x87C0FFFFu);
            g.mov(g.dword[rbx + off.srr1], ecx);
            g.and_(eax, ~(CpuContext::MSR_EE | 0x4000u | 0x2000u | 0x0800u | 0x0100u | 0x0030u | 0x0004u));
            g.mov(g.dword[rbx + off.msr], eax);
            g.mov(g.dword[rbx + off.srr0], pc + 4);
            exitStatic(0x80000C00u, pc);
            ends = true;
            return true;
        case 18: {  // b
            s32 li = static_cast<s32>(w & 0x03FFFFFC);
            if (li & 0x02000000) li -= 0x04000000;
            const u32 target = (w & 2) ? static_cast<u32>(li) : pc + static_cast<u32>(li);
            if (w & 1) {  // bl
                g.mov(LR(), pc + 4);
                g.mov(PC(), target);
                callGuest(pc, false, target);
            } else {
                exitStatic(target, pc);
            }
            ends = true;
            return true;
        }
        case 16: {  // bc
            s32 bd = static_cast<s32>(w & 0xFFFC);
            if (bd & 0x8000) bd -= 0x10000;
            const u32 target = (w & 2) ? static_cast<u32>(bd) : pc + static_cast<u32>(bd);
            Xbyak::Label notTaken;
            if (!fusedCond(d, a, true, notTaken)) branchCond(d, a, true, notTaken);
            if (w & 1) g.mov(LR(), pc + 4);
            exitStatic(target, pc);
            g.L(notTaken);
            exitStatic(pc + 4, pc);
            ends = true;
            return true;
        }
        case 19: {
            const u32 xo = (w >> 1) & 0x3FF;
            switch (xo) {
            case 257: case 129: case 449: case 417: case 193: case 289: case 225: case 33:
                crLogic(xo, d, a, b);
                return true;
            case 150:  // isync
                exitStatic(pc + 4, pc);
                ends = true;
                return true;
            case 50:  // rfi
                g.mov(eax, g.dword[rbx + off.srr1]);
                g.mov(g.dword[rbx + off.msr], eax);
                g.mov(eax, g.dword[rbx + off.srr0]);
                g.and_(eax, ~3u);
                g.mov(PC(), eax);
                exitDynamic(pc);
                ends = true;
                return true;
            default:
                break;
            }
            if (xo != 16 && xo != 528) return false;
            Xbyak::Label notTaken;
            const bool fused = fusedCond(d, a, xo == 16, notTaken);  // before the and below changes the flags
            g.mov(r8d, xo == 16 ? LR() : CTR());  // target read before LR/CTR change
            g.and_(r8d, ~3u);
            g.mov(r15d, r8d);
            if (!fused) branchCond(d, a, xo == 16, notTaken);
            if (w & 1) g.mov(LR(), pc + 4);
            g.mov(PC(), r15d);
            if (xo == 16 && !(w & 1)) returnGuest(pc);             // blr
            else if (xo == 528 && (w & 1)) callGuest(pc, true, 0);  // bctrl
            else exitDynamic(pc);
            g.L(notTaken);
            exitStatic(pc + 4, pc);
            ends = true;
            return true;
        }
        case 31:
            return emit31(w, pc, fail, ends);
        case 46: multiWord(d, a, simm, false, w, pc, fail); return true;  // lmw
        case 47: multiWord(d, a, simm, true, w, pc, fail); return true;   // stmw
        case 48: case 49: case 50: case 51: case 52: case 53: case 54: case 55:
            return emitFpMem(w, fail);
        case 56: case 57: case 60: case 61:
            return emitPsq(w, pc, fail);
        case 59: case 63:
            return emitFpArith(w, pc, fail);
        case 4:
            return emitPs(w);
        default:
            return false;
        }
    }

    bool emit31(u32 w, u32 pc, Xbyak::Label& fail, bool& ends) {
        const u32 d = (w >> 21) & 31, a = (w >> 16) & 31, b = (w >> 11) & 31;
        const u32 xo = (w >> 1) & 0x3FF, xo9 = (w >> 1) & 0x1FF;
        const bool rc = w & 1;
        // XO-form arithmetic (OE ignored, as in the interpreter).
        auto addCarry = [&](bool notA, int src2 /*0 rB, 1 zero, 2 all ones*/, int cin /*0, 1, 2 = CA*/) {
            g.mov(eax, R(a));
            if (notA) g.not_(eax);
            if (src2 == 0) g.mov(ecx, R(b));
            else g.mov(ecx, src2 == 1 ? 0u : 0xFFFFFFFFu);
            if (cin == 2) g.bt(XER(), 29);
            else if (cin == 1) g.stc();
            else g.clc();
            g.adc(eax, ecx);
            caFromCf();
            g.mov(R(d), eax);
            if (rc) recordEax();
        };
        switch (xo9) {
        case 266: g.mov(eax, R(a)); g.add(eax, R(b)); g.mov(R(d), eax); if (rc) recordEax(); return true;
        case 40: g.mov(eax, R(b)); g.sub(eax, R(a)); g.mov(R(d), eax); if (rc) recordEax(); return true;
        case 104: g.mov(eax, R(a)); g.neg(eax); g.mov(R(d), eax); if (rc) recordEax(); return true;
        case 235: g.mov(eax, R(a)); g.imul(eax, R(b)); g.mov(R(d), eax); if (rc) recordEax(); return true;
        case 75:
            g.movsxd(rax, R(a));
            g.movsxd(rcx, R(b));
            g.imul(rax, rcx);
            g.shr(rax, 32);
            g.mov(R(d), eax);
            if (rc) recordEax();
            return true;
        case 11:
            g.mov(eax, R(a));
            g.mov(ecx, R(b));
            g.mul(ecx);
            g.mov(eax, edx);
            g.mov(R(d), eax);
            if (rc) recordEax();
            return true;
        case 10: addCarry(false, 0, 0); return true;
        case 138: addCarry(false, 0, 2); return true;
        case 202: addCarry(false, 1, 2); return true;
        case 234: addCarry(false, 2, 2); return true;
        case 8: addCarry(true, 0, 1); return true;
        case 136: addCarry(true, 0, 2); return true;
        case 200: addCarry(true, 1, 2); return true;
        case 232: addCarry(true, 2, 2); return true;
        case 459: case 491: {  // divwu/divw: x86 traps on /0 and overflow; those take the fallback
            Xbyak::Label slow, done;
            g.mov(ecx, R(b));
            g.test(ecx, ecx);
            g.jz(slow, Xbyak::CodeGenerator::T_NEAR);
            g.mov(eax, R(a));
            if (xo9 == 491) {
                g.cmp(ecx, 0xFFFFFFFFu);
                g.je(slow, Xbyak::CodeGenerator::T_NEAR);
                g.cdq();
                g.idiv(ecx);
            } else {
                g.xor_(edx, edx);
                g.div(ecx);
            }
            g.mov(R(d), eax);
            if (rc) recordEax();
            g.jmp(done, Xbyak::CodeGenerator::T_NEAR);
            g.L(slow);
            fallbackCall(w, pc, fail);
            g.L(done);
            liveField = -1;  // the fallback leaves other flags
            return true;
        }
        default: break;
        }
        const u32 s = d;
        auto logic = [&](auto&& fn) {
            g.mov(eax, R(s));
            g.mov(ecx, R(b));
            fn();
            g.mov(R(a), eax);
            if (rc) recordEax();
            return true;
        };
        switch (xo) {
        case 28: return logic([&] { g.and_(eax, ecx); });
        case 60: return logic([&] { g.not_(ecx); g.and_(eax, ecx); });
        case 444: return logic([&] { g.or_(eax, ecx); });
        case 412: return logic([&] { g.not_(ecx); g.or_(eax, ecx); });
        case 316: return logic([&] { g.xor_(eax, ecx); });
        case 476: return logic([&] { g.and_(eax, ecx); g.not_(eax); });
        case 124: return logic([&] { g.or_(eax, ecx); g.not_(eax); });
        case 284: return logic([&] { g.xor_(eax, ecx); g.not_(eax); });
        case 24: case 536: {  // slw, srw
            Xbyak::Label zero, out;
            g.mov(eax, R(s));
            g.mov(ecx, R(b));
            g.test(ecx, 0x20);
            g.jnz(zero);
            if (xo == 24) g.shl(eax, cl);
            else g.shr(eax, cl);
            g.jmp(out);
            g.L(zero);
            g.xor_(eax, eax);
            g.L(out);
            g.mov(R(a), eax);
            if (rc) recordEax();
            return true;
        }
        case 26: {  // cntlzw
            Xbyak::Label zero, out;
            g.mov(ecx, R(s));
            g.bsr(eax, ecx);
            g.jz(zero);
            g.xor_(eax, 31);
            g.jmp(out);
            g.L(zero);
            g.mov(eax, 32);
            g.L(out);
            g.mov(R(a), eax);
            if (rc) recordEax();
            return true;
        }
        case 954: g.movsx(eax, g.byte[rbx + off.gpr + static_cast<int>(s) * 4]); g.mov(R(a), eax); if (rc) recordEax(); return true;
        case 922: g.movsx(eax, g.word[rbx + off.gpr + static_cast<int>(s) * 4]); g.mov(R(a), eax); if (rc) recordEax(); return true;
        case 824: {  // srawi
            const u32 sh = b;
            g.mov(eax, R(s));
            if (sh == 0) {
                g.clc();
                caFromCf();
            } else {
                // CA = negative && any 1 bits shifted out
                g.mov(ecx, eax);
                g.and_(ecx, (1u << sh) - 1);
                g.setnz(r10b);
                g.test(eax, eax);
                g.sets(r11b);
                g.and_(r10b, r11b);
                g.sar(eax, static_cast<int>(sh));
                g.bt(r10d, 0);
                caFromCf();
            }
            g.mov(R(a), eax);
            if (rc) recordEax();
            return true;
        }
        case 792: {  // sraw: by rB & 63; 32 and more fill with the sign
            Xbyak::Label small, out;
            g.mov(eax, R(s));
            g.mov(ecx, R(b));
            g.and_(ecx, 63);
            g.cmp(ecx, 31);
            g.jbe(small);
            g.sar(eax, 31);
            g.bt(eax, 0);  // CA = negative
            caFromCf();
            g.jmp(out);
            g.L(small);
            // CA = negative && any 1 bits shifted out
            g.mov(edx, 1);
            g.shl(edx, cl);
            g.sub(edx, 1);
            g.and_(edx, eax);
            g.setnz(r10b);
            g.test(eax, eax);
            g.sets(r11b);
            g.and_(r10b, r11b);
            g.sar(eax, cl);
            g.bt(r10d, 0);
            caFromCf();
            g.L(out);
            g.mov(R(a), eax);
            if (rc) recordEax();
            return true;
        }
        case 0: case 32:  // cmp, cmpl
            soFirst();
            g.mov(eax, R(a));
            g.cmp(eax, R(b));
            crFromFlags(d >> 2, xo == 0);
            return true;
        case 19: {  // mfcr: the fields' low nibbles packed, field 0 on top
            g.mov(rax, g.qword[rbx + off.cr]);
            g.bswap(rax);  // field 0 in the top byte
            g.mov(rcx, rax);
            g.shr(rcx, 4);
            g.or_(rax, rcx);  // each even byte: its field and the next one's above it
            g.mov(rcx, 0x00FF00FF00FF00FFull);
            g.and_(rax, rcx);
            g.mov(rcx, rax);
            g.shr(rcx, 8);
            g.or_(rax, rcx);
            g.mov(rcx, 0x0000FFFF0000FFFFull);
            g.and_(rax, rcx);
            g.mov(rcx, rax);
            g.shr(rcx, 16);
            g.or_(eax, ecx);
            g.mov(R(d), eax);
            return true;
        }
        case 83: g.mov(eax, g.dword[rbx + off.msr]); g.mov(R(d), eax); return true;  // mfmsr
        case 146:  // mtmsr: leaves the block so the next block's FP check sees the new value
            g.mov(eax, R(s));
            g.mov(g.dword[rbx + off.msr], eax);
            exitStatic(pc + 4, pc);
            ends = true;
            return true;
        case 144: {  // mtcrf
            const u32 crm = (w >> 12) & 0xFF;
            g.mov(eax, R(s));
            for (u32 i = 0; i < 8; i++) {
                if (!(crm & (0x80u >> i))) continue;
                g.mov(ecx, eax);
                if (i < 7) g.shr(ecx, static_cast<int>(28 - i * 4));
                g.and_(ecx, 0xF);
                g.mov(CRF(i), cl);
            }
            return true;
        }
        case 86: case 54: case 278: case 246: case 470: case 854: case 598:  // dcbf, dcbst, dcbt, dcbtst, dcbi, eieio, sync
            return true;
        case 339: case 467: {  // mfspr/mtspr
            const u32 spr = ((w >> 16) & 31) | (((w >> 11) & 31) << 5);
            if (spr == 22 || spr == 268 || spr == 269 || spr == 284 || spr == 285) return false;  // decrementer, timebase
            Xbyak::Address t = spr == 8 ? LR() : spr == 9 ? CTR() : spr == 1 ? XER() : (spr >= 912 && spr <= 919) ? GQR(spr - 912)
                               : spr == 26 ? g.dword[rbx + off.srr0] : spr == 27 ? g.dword[rbx + off.srr1] : g.dword[rbx + off.spr + static_cast<int>(spr & 1023) * 4];
            if (xo == 339) {
                g.mov(eax, t);
                g.mov(R(d), eax);
            } else {
                g.mov(eax, R(s));
                g.mov(t, eax);
            }
            return true;
        }
        case 23: case 55: case 87: case 119: case 279: case 311: case 343: case 375: {  // indexed loads
            const bool upd = xo & 32;
            if (upd && (a == 0 || a == d)) return false;
            eaX(a, b);
            load(xo <= 55 ? 4 : xo <= 119 ? 1 : 2, xo >= 343, fail);
            g.mov(R(d), eax);
            if (upd) g.mov(R(a), r14d);
            return true;
        }
        case 535: case 567: case 599: case 631: case 663: case 695: case 727: case 759: case 983: {  // FP indexed
            const bool upd = (xo & 32) && xo != 983;
            if (upd && a == 0) return false;
            eaX(a, b);
            if (xo == 535 || xo == 567) { load(4, false, fail); loadSingleBoth(d); }
            else if (xo == 599 || xo == 631) { load(8, false, fail); g.mov(F0(d), rax); }
            else if (xo == 663 || xo == 695) { g.movsd(xmm0, F0(d)); g.cvtsd2ss(xmm0, xmm0); g.movd(r15d, xmm0); store(4, fail); }
            else if (xo == 983) { g.mov(r15d, g.dword[rbx + off.fpr + static_cast<int>(d) * 16]); store(4, fail); }
            else { g.mov(r15, F0(d)); store(8, fail); }
            if (upd) g.mov(R(a), r14d);
            return true;
        }
        case 151: case 183: case 215: case 247: case 407: case 439: {  // indexed stores
            const bool upd = xo & 32;
            if (upd && a == 0) return false;
            eaX(a, b);
            g.mov(r15d, R(s));
            store(xo <= 183 ? 4 : xo <= 247 ? 1 : 2, fail);
            if (upd) g.mov(R(a), r14d);
            return true;
        }
        default:
            return false;
        }
    }

    JitEmitter& g;
    const Offsets& off;
    Interpreter& interp;
};

}  // namespace

// ------------------------------------------------------------------ Jit
Jit::Jit(CpuContext& ctx, Interpreter& interp) : c(ctx), mInterp(interp), mEmit(std::make_unique<JitEmitter>()), mDirect(kDirectSize / 4, nullptr) {
    if (const char* e = std::getenv("G2C_JIT_INLINE"); e && e[0] >= '0' && e[0] <= '2') mInline = e[0] - '0';
    emitThunks();
}

Jit::~Jit() = default;

// One entry/exit pair shared by every block.
// rbx = CpuContext*, rbp = instruction budget, r12 = MEM1, r13 = MEM2, r14 = EA, r15 = store value.
void Jit::emitThunks() {
    JitEmitter& g = *mEmit;
    g.reset();
    Xbyak::Label common, exit0;
    // A blr that matches the bottom entry (guest address 0) returns here; c.pc is already set.
    g.align(16);
    mRetBottom = g.getCurr();
    g.jmp(exit0, Xbyak::CodeGenerator::T_NEAR);
    g.align(16);
    mEnter = reinterpret_cast<EnterFn>(const_cast<u8*>(g.getCurr()));
    g.push(rbx);
    g.push(r12);
    g.push(r13);
    g.push(r14);
    g.push(r15);
    g.push(rbp);
    g.sub(rsp, 40);
    g.mov(rbx, ARG0);
    g.mov(r12, reinterpret_cast<std::size_t>(c.mem.translate(0x80000000u)));
    g.mov(r13, reinterpret_cast<std::size_t>(c.mem.translate(0x90000000u)));
    // Host stack for guest calls: the outer values (kept in case of re-entry), then a bottom entry.
    const auto* ctx = reinterpret_cast<const u8*>(&c);
    const int rspAt = static_cast<int>(reinterpret_cast<const u8*>(&c.jitRsp) - ctx);
    const int limitAt = static_cast<int>(reinterpret_cast<const u8*>(&c.jitStackLimit) - ctx);
    const int insnsAt = static_cast<int>(reinterpret_cast<const u8*>(&c.insns) - ctx);
    const int untilAt = static_cast<int>(reinterpret_cast<const u8*>(&c.linkUntil) - ctx);
    g.push(g.qword[rbx + rspAt]);
    g.push(g.qword[rbx + limitAt]);
    g.push(0);
    g.mov(rax, reinterpret_cast<std::size_t>(mRetBottom));
    g.push(rax);
    g.mov(g.qword[rbx + rspAt], rsp);
    g.lea(rax, g.ptr[rsp - kHostCallStack]);
    g.mov(g.qword[rbx + limitAt], rax);
    // rbp = instructions left before linked blocks must return (linkUntil - insns).
    g.mov(rbp, g.qword[rbx + untilAt]);
    g.sub(rbp, g.qword[rbx + insnsAt]);
    g.jmp(ARG1);
    g.align(16);
    mExit0 = g.getCurr();
    g.L(exit0);
    g.xor_(eax, eax);
    g.L(common);
    g.mov(rcx, g.qword[rbx + untilAt]);
    g.sub(rcx, rbp);
    g.mov(g.qword[rbx + insnsAt], rcx);
    g.mov(rsp, g.qword[rbx + rspAt]);
    g.add(rsp, 16);
    g.pop(g.qword[rbx + limitAt]);
    g.pop(g.qword[rbx + rspAt]);
    g.add(rsp, 40);
    g.pop(rbp);
    g.pop(r15);
    g.pop(r14);
    g.pop(r13);
    g.pop(r12);
    g.pop(rbx);
    g.ret();
    g.align(16);
    mExit1 = g.getCurr();
    g.mov(eax, 1);
    g.jmp(common, Xbyak::CodeGenerator::T_NEAR);
}

namespace {
// Retargets a rel32 jmp or call (the opcode stays).
void patchJump(u8* site, const void* target) {
    const s32 rel = static_cast<s32>(static_cast<const u8*>(target) - (site + 5));
    std::memcpy(site + 1, &rel, 4);
}
}  // namespace

void Jit::link(u8* site, Block& target) {
    patchJump(site, target.linkEntry);
    target.incoming.push_back(site);
}

// Sends every jump into this block back to the dispatcher (they re-link if it is recompiled).
void Jit::unlink(Block& blk) {
    if (blk.incoming.empty()) return;
    auto& pending = mPendingLinks[blk.start];
    for (u8* site : blk.incoming) {
        patchJump(site, mExit0);
        pending.push_back(site);
    }
    blk.incoming.clear();
}

void Jit::invalidateAll() {
    mGeneration++;
    for (auto& blk : mBlocks) unlink(*blk);
    std::fill(mDirect.begin(), mDirect.end(), nullptr);
    mOther.clear();
    // Code memory is reset only between runs of the dispatcher (never from inside a block).
}

void Jit::invalidateRange(u32 addr, u32 len) {
    mGeneration++;
    for (auto& blk : mBlocks) {
        bool hit = blk && blk->start < addr + len && addr < blk->end;
        if (blk && !hit)
            for (const auto& [s, e] : blk->inlined) hit = hit || (s < addr + len && addr < e);
        if (hit) {
            unlink(*blk);
            const u32 s = blk->start;
            if (s - kDirectBase < kDirectSize) mDirect[(s - kDirectBase) / 4] = nullptr;
            else mOther.erase(s);
        }
    }
}

Jit::Block* Jit::existing(u32 pc) const {
    if (pc - kDirectBase < kDirectSize) return mDirect[(pc - kDirectBase) / 4];
    auto it = mOther.find(pc);
    return it == mOther.end() ? nullptr : it->second;
}

// Connects a block just added to the lookup tables with its neighbours.
void Jit::linkNewBlock(Block& blk) {
    auto waiting = mPendingLinks.find(blk.start);
    if (waiting != mPendingLinks.end()) {
        for (u8* site : waiting->second) link(site, blk);
        mPendingLinks.erase(waiting);
    }
    for (const ExitSite& e : mNewExits) {
        if (!mInterp.hooksInJit() && mInterp.isHooked(e.target)) continue;
        if (Block* t = existing(e.target)) link(e.site, *t);
        else mPendingLinks[e.target].push_back(e.site);
    }
    mNewExits.clear();
}

Jit::Block* Jit::lookup(u32 pc) {
    Block** slot = nullptr;
    if (pc - kDirectBase < kDirectSize) {
        slot = &mDirect[(pc - kDirectBase) / 4];
        if (*slot) return *slot;
    } else {
        auto it = mOther.find(pc);
        if (it != mOther.end()) return it->second;
    }
    u32 words[kMaxBlock];
    u32 n = 0;
    for (u32 a = pc; n < kMaxBlock; a += 4) {
        if ((a & 3) || !c.mem.isMapped(a, 4) || WiiMemory::isMmio(a) || (n > 0 && mInterp.isHooked(a))) break;
        words[n++] = c.mem.read32(a);
        if (isTerminator(words[n - 1])) break;
    }
    if (n == 0) return nullptr;
    Block* blk = compile(pc, words, n);
    if (!blk) return nullptr;
    if (slot) *slot = blk;
    else mOther[pc] = blk;
    linkNewBlock(*blk);
    return blk;
}

Jit::Block* Jit::compileWords(u32 pc, const u32* words, u32 count) {
    const int inl = mInline;
    mInline = 0;  // the self-test compares single instructions: a call stays a call
    Block* b = compile(pc, words, count);
    mInline = inl;
    return b;
}

u32 Jit::guestAt(const void* p) const {
    const u8* a = static_cast<const u8*>(p);
    const u8* top = mEmit->getCode();
    if (a < top || a >= top + mEmit->getSize()) return 0;
    auto it = std::upper_bound(mCodeMap.begin(), mCodeMap.end(), a, [](const u8* x, const std::pair<const u8*, u32>& e) { return x < e.first; });
    return it == mCodeMap.begin() ? 1 : std::prev(it)->second;
}

Jit::Block* Jit::compile(u32 pc, const u32* words, u32 count) {
    JitEmitter& g = *mEmit;
    if (g.getSize() + 256 * 1024 > JitEmitter::codeSize()) {  // (room for the biggest block, inlined calls included)
        // Out of code space: start over (no block is running while we compile).
        std::fprintf(stderr, "[jit] code space full after %llu blocks: compiling again\n", static_cast<unsigned long long>(blocksCompiled));
        invalidateAll();
        mEntered.clear();
        mBlocks.clear();
        mPendingLinks.clear();
        mCodeMap.clear();
        emitThunks();
    }
    Offsets off{};
    auto base = reinterpret_cast<const u8*>(&c);
    off.gpr = reinterpret_cast<const u8*>(&c.gpr[0]) - base;
    off.cr = reinterpret_cast<const u8*>(&c.crf[0]) - base;
    off.lr = reinterpret_cast<const u8*>(&c.lr) - base;
    off.ctr = reinterpret_cast<const u8*>(&c.ctr) - base;
    off.xer = reinterpret_cast<const u8*>(&c.xer) - base;
    off.pc = reinterpret_cast<const u8*>(&c.pc) - base;
    off.insns = reinterpret_cast<const u8*>(&c.insns) - base;
    off.fault = reinterpret_cast<const u8*>(&c.jitFault) - base;
    off.fpr = reinterpret_cast<const u8*>(&c.fpr[0]) - base;
    off.gqr = reinterpret_cast<const u8*>(&c.gqr[0]) - base;
    off.linkUntil = reinterpret_cast<const u8*>(&c.linkUntil) - base;
    off.msr = reinterpret_cast<const u8*>(&c.msr) - base;
    off.srr0 = reinterpret_cast<const u8*>(&c.srr0) - base;
    off.srr1 = reinterpret_cast<const u8*>(&c.srr1) - base;
    off.spr = reinterpret_cast<const u8*>(&c.spr[0]) - base;
    off.jitStackLimit = reinterpret_cast<const u8*>(&c.jitStackLimit) - base;

    auto blk = std::make_unique<Block>();
    blk->start = pc;
    blk->count = count;
    blk->end = pc + count * 4;
    for (u32 i = 0; i < count; i++) {
        if (isFpWord(words[i])) blk->usesFp = true;
    }

    // Entry for linked jumps: stop when the dispatcher has work to do, or FP is unavailable.
    g.align(16);
    blk->linkEntry = g.getCurr();
    mCodeMap.emplace_back(g.getCurr(), pc);
    g.test(rbp, rbp);
    g.jle(mExit0);
    if (blk->usesFp) {
        g.test(g.dword[rbx + off.msr], 0x2000);
        g.jz(mExit0);
    }
    blk->body = g.getCurr();

    std::vector<JitExitSite> sites;
    BlockBuilder bb(g, off, mInterp);
    bb.blockStart = pc;
    bb.exit0 = mExit0;
    bb.directTable = mDirect.data();
    bb.gather = c.gatherFast;
    bb.exits = &sites;
    // Failure stubs: an instruction did not complete; resume the interpreter at it (`before`:
    // instructions of its segment before it, not yet counted).
    struct Fail {
        std::unique_ptr<Xbyak::Label> label;
        u32 pc, before;
    };
    std::vector<Fail> fails;
    const bool hooked = mInterp.hooksInJit() && mInterp.isHooked(pc);
    if (hooked) bb.hookPrologue(pc);
    // A call to a tiny leaf function (straight-line code ending in blr) is compiled in place: its
    // body, then the code after the call as the block that would start there. The block is cut into
    // segments (caller, callee, continuation, ...), each counted from its own start, and where the
    // separate blocks would have checked on entry (the callee's and the continuation's linkEntry:
    // the budget, FP), the same checks leave for the dispatcher at the same instruction, so timing
    // and interrupts are exactly as before. Saved: the host call and return, the return-address
    // push and the jumps between the blocks.
    // Words of the block that would start at `a`, as lookup() gathers them.
    auto gather = [this](u32 a, std::vector<u32>& out) {
        out.clear();
        for (; out.size() < kMaxBlock; a += 4) {
            if ((a & 3) || !c.mem.isMapped(a, 4) || WiiMemory::isMmio(a) || (!out.empty() && mInterp.isHooked(a))) break;
            out.push_back(c.mem.read32(a));
            if (isTerminator(out.back())) break;
        }
    };
    // A leaf it can take: up to 16 words, no hooks, every word before the blr a plain instruction
    // that neither ends a block nor sets LR.
    auto leaf = [this, &gather](u32 target, std::vector<u32>& body) {
        if (mInterp.isHooked(target)) return false;
        gather(target, body);
        if (body.empty() || body.size() > 16 || body.back() != 0x4E800020u) return false;
        for (std::size_t k = 0; k + 1 < body.size(); k++) {
            const u32 w = body[k];
            if (isTerminator(w) || (w >> 26) == 19) return false;
            if ((w >> 26) == 31 && ((w >> 1) & 0x3FF) == 467 && (((w >> 16) & 31) | (((w >> 11) & 31) << 5)) == 8) return false;  // mtlr
        }
        return true;
    };
    std::vector<u32> seg(words, words + count), callee, cont;
    u32 segStart = pc, inlines = 0;
    bool ended = false;
    // The check a block makes on entry, here: leave for the dispatcher at `at` (c.pc), as its
    // linkEntry would.
    auto entryCheck = [&](u32 at, const std::vector<u32>& ws) {
        // The sub before it and its test overwrite the host flags: the next instruction must not
        // branch on a compare's flags from before (an inlined callee's last word may be one).
        bb.liveField = -1;
        Xbyak::Label& out = bb.label();
        g.test(rbp, rbp);
        g.jle(out, Xbyak::CodeGenerator::T_NEAR);
        bool fp = false;
        for (const u32 w : ws) fp = fp || isFpWord(w);
        if (fp) {
            g.test(g.dword[rbx + off.msr], 0x2000);
            g.jz(out, Xbyak::CodeGenerator::T_NEAR);
        }
        bb.cold.push_back([this, &g, &bb, &out, at] {
            g.L(out);
            g.mov(bb.PC(), at);
            g.jmp(mExit0, Xbyak::CodeGenerator::T_NEAR);
        });
    };
    auto emitOne = [&](u32 w, u32 ipc, u32 before) {
        fails.push_back({std::make_unique<Xbyak::Label>(), ipc, before});
        Xbyak::Label& fail = *fails.back().label;
        bool ends = false;
        if (bb.emit(w, ipc, fail, ends)) {
            nativeInsns++;
            return ends;
        }
        fallbackInsns++;
        bb.fallbackCall(w, ipc, fail);
        return isTerminator(w);  // the interpreter already set c.pc
    };
    u32 segCount = 0;
    for (u32 i = 0; i < seg.size() && !ended; i++) {
        const u32 w = seg[i];
        const u32 ipc = segStart + i * 4;
        if (mInline && inlines < (mInline == 1 ? 4u : 1u) && (w >> 26) == 18 && (w & 1) && !(hooked && ipc == pc)) {  // bl (not a hooked block's first)
            s32 li = static_cast<s32>(w & 0x03FFFFFC);
            if (li & 0x02000000) li -= 0x04000000;
            const u32 target = (w & 2) ? static_cast<u32>(li) : ipc + static_cast<u32>(li);
            if (target != ipc + 4 && !mInterp.isHooked(ipc + 4) && leaf(target, callee) && (gather(ipc + 4, cont), !cont.empty())) {
                inlines++;
                g.mov(bb.LR(), ipc + 4);
                g.sub(rbp, static_cast<int>(i + 1));  // the caller's segment, the bl included
                entryCheck(target, callee);
                mCodeMap.emplace_back(g.getCurr(), target);
                bb.blockStart = target;
                for (u32 k = 0; k + 1 < callee.size(); k++) emitOne(callee[k], target + k * 4, k);
                blk->inlined.push_back({target, target + static_cast<u32>(callee.size()) * 4});
                if (mInline == 2) {  // on to the continuation's own block, as the callee's blr would
                    bb.countTo(target + static_cast<u32>(callee.size() - 1) * 4);
                    g.mov(bb.PC(), ipc + 4);
                    bb.jumpStatic(ipc + 4);
                    bb.exited = true;
                    ended = true;
                    segStart = pc, segCount = i + 1;
                    break;
                }
                g.sub(rbp, static_cast<int>(callee.size()));  // the callee, its blr included
                entryCheck(ipc + 4, cont);
                mCodeMap.emplace_back(g.getCurr(), ipc + 4);
                segStart = ipc + 4;
                bb.blockStart = segStart;
                seg = cont;
                i = ~0u;  // the loop's i++ makes it 0
                continue;
            }
        }
        if (emitOne(w, ipc, i)) {
            ended = true;
            segCount = i + 1;
        }
    }
    if (!ended) {
        segCount = static_cast<u32>(seg.size());
        bb.exitStatic(segStart + segCount * 4, segStart + (segCount - 1) * 4);
    } else if (!bb.exited) {
        g.sub(rbp, static_cast<int>(segCount));
        g.jmp(mExit0, Xbyak::CodeGenerator::T_NEAR);
    }
    if (inlines) {
        blk->inlined.push_back({pc, blk->end});  // (the caller's own words, already [start, end))
        blk->end = segStart + segCount * 4;      // and the last segment's
        blk->inlined.push_back({segStart, blk->end});
    } else {
        blk->count = segCount;
        blk->end = pc + segCount * 4;
    }
    for (auto& slow : bb.cold) slow();
    for (std::size_t k = 0; k < fails.size(); k++) {
        g.L(*fails[k].label);
        if (k == 0 && hooked) {  // the hook has declined: the interpreter runs the function without it
            g.mov(ARG0, reinterpret_cast<std::size_t>(&mInterp));
            g.mov(ARG1d, pc);
            bb.callAbs(reinterpret_cast<const void*>(&jitHookDeclined));
        }
        g.mov(bb.PC(), fails[k].pc);
        if (fails[k].before) g.sub(rbp, static_cast<int>(fails[k].before));
        g.jmp(mExit1, Xbyak::CodeGenerator::T_NEAR);
    }
    mNewExits.clear();
    for (const JitExitSite& e : sites) mNewExits.push_back({e.site, e.target});
    blocksCompiled++;
    mBlocks.push_back(std::move(blk));
    return mBlocks.back().get();
}

}  // namespace g2c
