#include "jit.hpp"

#include "interpreter.hpp"

#include <xbyak/xbyak.h>

#include <cstddef>
#include <functional>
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
    u32 key = (w >> 26) << 10;
    const u32 op = w >> 26;
    if (op == 31 || op == 19 || op == 63) key |= (w >> 1) & 0x3FF;
    else if (op == 4 || op == 59) key |= (w >> 1) & 0x1F;
    gJitFallbackHist[key & 0xFFFF]++;
    return in->execForJit(w, pc) ? 1u : 0u;
}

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
    static constexpr std::size_t kCodeSize = 64u << 20;
    JitEmitter() : Xbyak::CodeGenerator(kCodeSize) {}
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
        Xbyak::Label table;
        g.cmp(r15d, g.dword[rsp + 8]);
        g.jne(table);
        g.ret();
        g.L(table);
        lookupDynamic();
        g.jmp(g.qword[rax]);
        exited = true;
    }

    // Code emitted after the block (slow paths), out of the way of the fast ones.
    std::vector<std::function<void()>> cold;
    std::vector<std::unique_ptr<Xbyak::Label>> labels;
    Xbyak::Label& label() {
        labels.push_back(std::make_unique<Xbyak::Label>());
        return *labels.back();
    }

    Xbyak::Address R(u32 r) { return g.dword[rbx + off.gpr + static_cast<int>(r) * 4]; }
    Xbyak::Address CR() { return g.dword[rbx + off.cr]; }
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

    // CR field `field` from the flags of a preceding cmp/test (signed or unsigned).
    void crFromFlags(u32 field, bool isSigned) {
        if (isSigned) {
            g.setl(r8b);
            g.setg(r9b);
        } else {
            g.setb(r8b);
            g.seta(r9b);
        }
        g.sete(r10b);
        g.movzx(r8d, r8b);
        g.movzx(r9d, r9b);
        g.movzx(r10d, r10b);
        g.shl(r8d, 3);
        g.shl(r9d, 2);
        g.shl(r10d, 1);
        g.or_(r8d, r9d);
        g.or_(r8d, r10d);
        g.mov(r9d, XER());
        g.shr(r9d, 31);
        g.or_(r8d, r9d);
        const u32 sh = 28 - field * 4;
        if (sh) g.shl(r8d, static_cast<int>(sh));
        g.mov(r9d, CR());
        g.and_(r9d, ~(0xFu << sh));
        g.or_(r9d, r8d);
        g.mov(CR(), r9d);
    }
    void recordEax() {
        g.test(eax, eax);
        crFromFlags(0, true);
    }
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
            g.bt(CR(), static_cast<int>(31 - bi));
            if ((bo >> 3) & 1) g.jnc(notTaken, Xbyak::CodeGenerator::T_NEAR);
            else g.jc(notTaken, Xbyak::CodeGenerator::T_NEAR);
        }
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
        g.mov(eax, CR());
        g.mov(ecx, eax);
        g.shr(ecx, static_cast<int>(31 - a));
        g.mov(edx, eax);
        g.shr(edx, static_cast<int>(31 - b));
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
        g.shl(ecx, static_cast<int>(31 - d));
        g.btr(eax, static_cast<int>(31 - d));
        g.or_(eax, ecx);
        g.mov(CR(), eax);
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
        Xbyak::Label un, lt, eq, done;
        g.jp(un);
        g.jb(lt);
        g.je(eq);
        g.mov(r8d, 4);
        g.jmp(done);
        g.L(lt);
        g.mov(r8d, 8);
        g.jmp(done);
        g.L(eq);
        g.mov(r8d, 2);
        g.jmp(done);
        g.L(un);
        g.mov(r8d, 1);
        g.L(done);
        const u32 sh = 28 - field * 4;
        if (sh) g.shl(r8d, static_cast<int>(sh));
        g.mov(r9d, CR());
        g.and_(r9d, ~(0xFu << sh));
        g.or_(r9d, r8d);
        g.mov(CR(), r9d);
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
        fallbackCall(w, pc, fail);
        g.L(done);
        return true;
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
            g.mov(eax, R(a));
            g.cmp(eax, simm);
            crFromFlags(d >> 2, true);
            return true;
        case 10:  // cmpli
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
            branchCond(d, a, true, notTaken);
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
            g.mov(r8d, xo == 16 ? LR() : CTR());  // target read before LR/CTR change
            g.and_(r8d, ~3u);
            g.mov(r15d, r8d);
            branchCond(d, a, xo == 16, notTaken);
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
        case 0: case 32:  // cmp, cmpl
            g.mov(eax, R(a));
            g.cmp(eax, R(b));
            crFromFlags(d >> 2, xo == 0);
            return true;
        case 19: g.mov(eax, CR()); g.mov(R(d), eax); return true;  // mfcr
        case 83: g.mov(eax, g.dword[rbx + off.msr]); g.mov(R(d), eax); return true;  // mfmsr
        case 146:  // mtmsr: leaves the block so the next block's FP check sees the new value
            g.mov(eax, R(s));
            g.mov(g.dword[rbx + off.msr], eax);
            exitStatic(pc + 4, pc);
            ends = true;
            return true;
        case 144: {  // mtcrf
            const u32 crm = (w >> 12) & 0xFF;
            u32 m = 0;
            for (u32 i = 0; i < 8; i++) {
                if (crm & (0x80u >> i)) m |= 0xF0000000u >> (i * 4);
            }
            g.mov(eax, R(s));
            g.and_(eax, m);
            g.mov(ecx, CR());
            g.and_(ecx, ~m);
            g.or_(eax, ecx);
            g.mov(CR(), eax);
            return true;
        }
        case 86: case 54: case 278: case 246: case 470: case 854:  // dcbf, dcbst, dcbt, dcbtst, dcbi, eieio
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
Jit::Jit(CpuContext& ctx, Interpreter& interp) : c(ctx), mInterp(interp), mEmit(std::make_unique<JitEmitter>()), mDirect(kDirectSize / 4, nullptr) { emitThunks(); }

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
    for (auto& blk : mBlocks) unlink(*blk);
    std::fill(mDirect.begin(), mDirect.end(), nullptr);
    mOther.clear();
    // Code memory is reset only between runs of the dispatcher (never from inside a block).
}

void Jit::invalidateRange(u32 addr, u32 len) {
    for (auto& blk : mBlocks) {
        if (blk && blk->start < addr + len && addr < blk->end) {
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
        if (mInterp.isHooked(e.target)) continue;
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

Jit::Block* Jit::compileWords(u32 pc, const u32* words, u32 count) { return compile(pc, words, count); }

Jit::Block* Jit::compile(u32 pc, const u32* words, u32 count) {
    JitEmitter& g = *mEmit;
    if (g.getSize() + 64 * 1024 > JitEmitter::kCodeSize) {
        // Out of code space: start over (no block is running while we compile).
        invalidateAll();
        mBlocks.clear();
        mPendingLinks.clear();
        emitThunks();
    }
    Offsets off{};
    auto base = reinterpret_cast<const u8*>(&c);
    off.gpr = reinterpret_cast<const u8*>(&c.gpr[0]) - base;
    off.cr = reinterpret_cast<const u8*>(&c.cr) - base;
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
    bb.exits = &sites;
    std::vector<std::unique_ptr<Xbyak::Label>> fails;
    bool ended = false;
    for (u32 i = 0; i < count && !ended; i++) {
        const u32 w = words[i];
        const u32 ipc = pc + i * 4;
        fails.push_back(std::make_unique<Xbyak::Label>());
        Xbyak::Label& fail = *fails.back();
        bool ends = false;
        if (bb.emit(w, ipc, fail, ends)) {
            nativeInsns++;
            if (ends) ended = true;
        } else {
            fallbackInsns++;
            bb.fallbackCall(w, ipc, fail);
            if (isTerminator(w)) ended = true;  // the interpreter already set c.pc
        }
        if (ended) {
            blk->count = i + 1;
            blk->end = ipc + 4;
        }
    }
    if (!ended) {
        bb.exitStatic(pc + blk->count * 4, pc + (blk->count - 1) * 4);
    } else if (!bb.exited) {
        g.sub(rbp, static_cast<int>(blk->count));
        g.jmp(mExit0, Xbyak::CodeGenerator::T_NEAR);
    }
    for (auto& slow : bb.cold) slow();
    // Failure stubs: instruction i did not complete; resume the interpreter at it.
    for (u32 i = 0; i < fails.size(); i++) {
        g.L(*fails[i]);
        g.mov(bb.PC(), pc + i * 4);
        if (i) g.sub(rbp, static_cast<int>(i));
        g.jmp(mExit1, Xbyak::CodeGenerator::T_NEAR);
    }
    mNewExits.clear();
    for (const JitExitSite& e : sites) mNewExits.push_back({e.site, e.target});
    blocksCompiled++;
    mBlocks.push_back(std::move(blk));
    return mBlocks.back().get();
}

}  // namespace g2c
