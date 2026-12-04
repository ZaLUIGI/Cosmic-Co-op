#include "interpreter.hpp"

#include "dispatch.hpp"
#include "jit.hpp"
#include "recomp_helpers.hpp"

#include <cstdio>
#include <cstdlib>

namespace g2c {

namespace {

inline s32 sx16(u32 v) { return static_cast<s32>(static_cast<s16>(v & 0xFFFF)); }

inline u32 mask32(u32 mb, u32 me) {
    const u32 a = 0xFFFFFFFFu >> mb;
    const u32 b = me == 31 ? 0xFFFFFFFFu : ~(0xFFFFFFFFu >> (me + 1));
    return mb <= me ? (a & b) : (a | b);
}

inline u32 crmMask(u32 crm) {
    u32 m = 0;
    for (u32 i = 0; i < 8; i++) {
        if (crm & (0x80u >> i)) {
            m |= 0xFu << (28 - i * 4);
        }
    }
    return m;
}

inline bool inCode(u32 a) { return a >= kCodeBase && a < kCodeEnd; }

}  // namespace

bool isFpWord(u32 w) {
    const u32 op = w >> 26;
    if ((op >= 48 && op <= 57) || op == 60 || op == 61 || op == 59 || op == 63) return true;
    if (op == 4) return ((w >> 1) & 0x3FF) != 1014;  // all paired-single ops except dcbz_l
    if (op == 31) {
        const u32 xo = (w >> 1) & 0x3FF;
        return xo == 535 || xo == 567 || xo == 599 || xo == 631 || xo == 663 || xo == 695 || xo == 727 || xo == 759 || xo == 983;
    }
    return false;
}

Interpreter::Interpreter(CpuContext& ctx) : c(ctx), mHookFlag((kCodeEnd - kCodeBase) / 4, 0) {
    if (const char* e = std::getenv("G2C_JIT_HOOKS"); e && std::string(e) == "0") mHooksInJit = false;
}

Interpreter::~Interpreter() = default;

void Interpreter::enableJit(bool on) {
    if (on && !mJit) mJit = std::make_unique<Jit>(c, *this);
    if (!on) mJit.reset();
}

bool Interpreter::isHooked(u32 addr) const { return inCode(addr) && mHookFlag[(addr - kCodeBase) / 4]; }

void Interpreter::syncTimeForJit() {
    const u64 ticks = c.insns / kTbDivider - mAccounted / kTbDivider;
    c.tb += ticks;
    c.dec -= static_cast<s64>(ticks);
    mAccounted = c.insns;
}

bool Interpreter::execForJit(u32 w, u32 pc) {
    if ((w >> 26) == 31) {  // the timebase and decrementer are brought up to date before linked code uses them
        const u32 xo = (w >> 1) & 0x3FF, spr = ((w >> 16) & 31) | (((w >> 11) & 31) << 5);
        if (xo == 371 || (xo == 339 && (spr == 22 || spr == 268 || spr == 269)) || (xo == 467 && (spr == 22 || spr == 284 || spr == 285))) syncTimeForJit();
    }
    c.pc = pc + 4;
    try {
        if (!exec(w)) {
            c.pc = pc;
            return false;
        }
    } catch (const GuestFault&) {
        c.pc = pc;
        return false;
    }
    // icbi: drop compiled code for the line.
    if ((w >> 26) == 31 && ((w >> 1) & 0x3FF) == 982 && mJit) {
        const u32 a = (w >> 16) & 31, b = (w >> 11) & 31;
        const u32 ea = ((a ? c.gpr[a] : 0) + c.gpr[b]) & ~31u;
        mJit->invalidateRange(ea, 32);
    }
    return true;
}

u32 Interpreter::hookForJit(u32 pc) {
    auto it = mHookMap.find(pc);
    if (it == mHookMap.end()) return 0;  // cleared since the block was made
    // On the way to a hook the dispatcher brought time up to date and took an interrupt that had
    // become due (one raised by compiled code's MMIO access, say): so does this, and the hook runs
    // when the interrupted code comes back here.
    const u64 before = mAccounted;
    mAccounted = c.insns;
    advanceTime(before);
    if (c.pc != pc || mHalted) return 2;
    if (mStatsOn) it->second.calls++;
    const u64 gen = mJit->generation();
    const bool replaced = it->second.fn(c);
    mAccounted = c.insns;  // time a hook skips it accounts itself (the idle skip)
    // An interrupt the hook raised or let through is due as soon as the dispatcher would take it.
    const u64 tick = c.insns / kTbDivider;
    const u64 until = (mExtIrq || c.dec < 0) ? (tick + 1) * kTbDivider : (tick + static_cast<u64>(c.dec) + 1) * kTbDivider;
    c.linkUntil = std::min(c.linkUntil, until);
    if (replaced) {
        if (c.pc == pc) c.pc = c.lr;  // native replacement returned like blr
        c.insns++;
        return mHalted || mJit->generation() != gen ? 2 : 1;  // changed code: not back into it
    }
    // Declined: the block runs the function's code, unless the dispatcher has work right after its
    // first instruction (an interrupt due there, the end of the run) or compiled code or hooks
    // changed. Then that instruction runs here, as step() runs it after a declined hook, and the
    // dispatcher goes on from the next.
    if (!mHalted && mJit->generation() == gen && c.insns + 1 < c.linkUntil) return 0;
    if (!mHalted && c.mem.isMapped(pc, 4) && execForJit(c.mem.read32(pc), pc)) {
        c.insns++;
        if (mStatsOn) mStats.steps++;
        return 2;
    }
    hookDeclined(pc);  // halted, or the instruction did not complete: step() reports it, hook skipped
    c.pc = pc;
    return 2;
}

void Interpreter::advanceTime(u64 before) {
    const u64 ticks = c.insns / kTbDivider - before / kTbDivider;
    if (ticks) {
        c.tb += ticks;
        c.dec -= static_cast<s64>(ticks);
        if (c.dec < 0 || mExtIrq) {
            checkInterrupts();
        }
    }
}

void Interpreter::setHook(u32 addr, HookFn fn) {
    if (!inCode(addr)) {
        return;
    }
    mHookMap[addr].fn = std::move(fn);
    mHookFlag[(addr - kCodeBase) / 4] = 1;
    if (mJit) mJit->invalidateAll();
}

void Interpreter::clearHook(u32 addr) {
    if (!inCode(addr)) {
        return;
    }
    mHookMap.erase(addr);
    mHookFlag[(addr - kCodeBase) / 4] = 0;
}

void Interpreter::exception(u32 vector, u32 srr0) {
    c.srr0 = srr0;
    c.srr1 = c.msr & 0x87C0FFFFu;
    c.msr &= ~(CpuContext::MSR_EE | 0x4000u /*PR*/ | 0x2000u /*FP*/ | 0x0800u /*FE0*/ | 0x0100u /*FE1*/ | 0x0030u /*IR,DR*/ | 0x0004u /*RI*/);
    c.pc = 0x80000000u | vector;
}

void Interpreter::checkInterrupts() {
    if (mExtIrq && mExtIrqLive && !mExtIrqLive()) {
        mExtIrq = false;  // acknowledged since the line was sampled
    }
    if (!(c.msr & CpuContext::MSR_EE)) {
        return;
    }
    if (mExtIrq) {
        exception(0x500, c.pc);
    } else if (c.dec < 0) {
        c.dec = 0x7FFFFFFF;  // re-armed by the handler via mtdec
        exception(0x900, c.pc);
    }
}

Interpreter::Stop Interpreter::run(u64 maxInsns, u32 stopPc) {
    const u64 end = c.insns + maxInsns;
    while (c.insns < end) {
        if (mHalted) {
            return Stop::Halted;
        }
        if (c.pc == stopPc) {
            return Stop::StopPc;
        }
        if (mJit && c.pc != mHookDeclinedAt && (mHooksInJit || !isHooked(c.pc))) {
            Jit::Block* blk = mJit->lookup(c.pc);
            if (blk && (!blk->usesFp || (c.msr & 0x2000u))) {
                mAccounted = c.insns;
                // Linked blocks may keep going until the next tick that can deliver an
                // interrupt, or the end of this run.
                const u64 tick = c.insns / kTbDivider;
                u64 until = (mExtIrq || c.dec < 0) ? (tick + 1) * kTbDivider : (tick + static_cast<u64>(c.dec) + 1) * kTbDivider;
                static const bool noLink = std::getenv("G2C_JIT_NOLINK") != nullptr;
                c.linkUntil = noLink || stopPc != 0xFFFFFFFF ? 0 : std::min(until, end);
                if (mStatsOn) mJit->noteEntry(blk);
                const u32 r = mJit->enter(blk);
                if (mStatsOn) {
                    const ExitWhy why = r ? ExitInterp : c.insns >= c.linkUntil ? ExitTime : isHooked(c.pc) ? ExitHook : ExitOther;
                    mStats.exits[why]++;
                }
                advanceTime(mAccounted);
                if (r == 0) {
                    continue;
                }
                // The block stopped at an instruction the interpreter must run itself (fault,
                // unimplemented); fall through to step() so it reports exactly as before.
                c.jitFault = 0;
            }
        }
        bool ok;
        const u64 before = c.insns;
        try {
            ok = step();
        } catch (const GuestFault& f) {
            char b[96];
            std::snprintf(b, sizeof(b), "guest memory fault: unmapped address 0x%08X at pc 0x%08X", f.addr, c.pc);
            halt(b);
            return Stop::Halted;
        }
        if (!ok) {
            return mHalted ? Stop::Halted : Stop::Unimplemented;
        }
        // Timebase / decrementer advance with retired instructions (hooks such as the idle
        // skip advance the timebase themselves for the instructions they skip).
        (void)before;
        if ((c.insns % kTbDivider) == 0) {
            c.tb++;
            c.dec--;
            if (c.dec < 0 || mExtIrq) {
                checkInterrupts();
            }
        }
    }
    return Stop::Budget;
}

bool Interpreter::step() {
    const u32 pc = c.pc;
    if (pc == mHookDeclinedAt) {
        mHookDeclinedAt = kNoAddress;  // hookForJit has run it for this call
    } else if (inCode(pc) && mHookFlag[(pc - kCodeBase) / 4]) {
        auto it = mHookMap.find(pc);
        if (it != mHookMap.end() && mStatsOn) it->second.calls++;
        if (it != mHookMap.end() && it->second.fn(c)) {
            if (c.pc == pc) {
                c.pc = c.lr;  // native replacement returned like blr
            }                 // else: the hook redirected (tail call into guest code)
            c.insns++;
            return true;
        }
    }
    if (!c.mem.isMapped(pc, 4)) {
        mBadPc = pc;
        mBadWord = 0;
        halt("instruction fetch from unmapped address");
        return false;
    }
    const u32 w = c.mem.read32(pc);
    c.pc = pc + 4;
    if (mStatsOn) mStats.steps++;
    if (!exec(w)) {
        mBadPc = pc;
        mBadWord = w;
        c.pc = pc;
        return false;
    }
    c.insns++;
    return true;
}

bool Interpreter::exec(u32 w) {
    const u32 pc = c.pc - 4;
    const u32 op = w >> 26;
    const u32 d = (w >> 21) & 31;
    const u32 a = (w >> 16) & 31;
    const u32 b = (w >> 11) & 31;
    const u32 rc5 = (w >> 6) & 31;
    const u32 imm = w & 0xFFFF;
    const s32 simm = sx16(w);
    u32* R = c.gpr;
    PairedSingle* F = c.fpr;
    auto ra0 = [&]() -> u32 { return a ? R[a] : 0u; };
    auto rec = [&](u32 v) {
        if (w & 1) {
            c.recordCr0(v);
        }
    };
    // Floating-point unavailable (vector 0x800): the OS switches FPU state lazily, clearing
    // MSR[FP] when it switches threads and swapping FPRs in this exception handler. Without it,
    // threads silently share (and corrupt) each other's floating-point registers.
    if (!(c.msr & 0x2000u) && isFpWord(w)) {
        exception(0x800, pc);
        return true;
    }
    auto bcOk = [&](u32 bo, u32 bi) {
        if (!(bo & 4)) {
            c.ctr--;
        }
        const bool ctrOk = (bo & 4) || ((c.ctr != 0) != ((bo & 2) != 0));
        const bool condOk = (bo & 16) || (c.crBit(bi) == ((bo >> 3) & 1));
        return ctrOk && condOk;
    };

    switch (op) {
    case 18: {  // b / bl / ba / bla
        s32 li = static_cast<s32>(w & 0x03FFFFFC);
        if (li & 0x02000000) {
            li -= 0x04000000;
        }
        const u32 target = (w & 2) ? static_cast<u32>(li) : pc + static_cast<u32>(li);
        if (w & 1) {
            c.lr = pc + 4;
        }
        c.pc = target;
        return true;
    }
    case 16: {  // bc
        s32 bd = static_cast<s32>(w & 0xFFFC);
        if (bd & 0x8000) {
            bd -= 0x10000;
        }
        if (bcOk(d, a)) {
            if (w & 1) {
                c.lr = pc + 4;
            }
            c.pc = (w & 2) ? static_cast<u32>(bd) : pc + static_cast<u32>(bd);
        }
        return true;
    }
    case 19: {
        const u32 xo = (w >> 1) & 0x3FF;
        switch (xo) {
        case 16: {  // bclr
            const u32 target = c.lr & ~3u;
            if (bcOk(d, a)) {
                if (w & 1) {
                    c.lr = pc + 4;
                }
                c.pc = target;
            }
            return true;
        }
        case 528: {  // bcctr
            const bool condOk = (d & 16) || (c.crBit(a) == ((d >> 3) & 1));
            if (condOk) {
                if (w & 1) {
                    c.lr = pc + 4;
                }
                c.pc = c.ctr & ~3u;
            }
            return true;
        }
        case 0: c.setCrField(d >> 2, c.crField(a >> 2)); return true;  // mcrf
        case 257: c.setCrBit(d, c.crBit(a) & c.crBit(b)); return true;
        case 129: c.setCrBit(d, c.crBit(a) & !c.crBit(b)); return true;
        case 289: c.setCrBit(d, !(c.crBit(a) ^ c.crBit(b))); return true;
        case 225: c.setCrBit(d, !(c.crBit(a) & c.crBit(b))); return true;
        case 33: c.setCrBit(d, !(c.crBit(a) | c.crBit(b))); return true;
        case 449: c.setCrBit(d, c.crBit(a) | c.crBit(b)); return true;
        case 417: c.setCrBit(d, c.crBit(a) | !c.crBit(b)); return true;
        case 193: c.setCrBit(d, c.crBit(a) ^ c.crBit(b)); return true;
        case 150: return true;  // isync
        case 50:                // rfi
            c.msr = c.srr1;
            c.pc = c.srr0 & ~3u;
            return true;
        default: return false;
        }
    }
    case 14: R[d] = ra0() + static_cast<u32>(simm); return true;
    case 15: R[d] = ra0() + (static_cast<u32>(simm) << 16); return true;
    case 12: R[d] = add_carry(c, R[a], static_cast<u32>(simm), 0); return true;
    case 13: R[d] = add_carry(c, R[a], static_cast<u32>(simm), 0); c.recordCr0(R[d]); return true;
    case 8: R[d] = add_carry(c, ~R[a], static_cast<u32>(simm), 1); return true;
    case 7: R[d] = static_cast<u32>(static_cast<s32>(R[a]) * simm); return true;
    case 11: c.cmpSigned(d >> 2, static_cast<s32>(R[a]), simm); return true;
    case 10: c.cmpUnsigned(d >> 2, R[a], imm); return true;
    case 24: R[a] = R[d] | imm; return true;
    case 25: R[a] = R[d] | (imm << 16); return true;
    case 26: R[a] = R[d] ^ imm; return true;
    case 27: R[a] = R[d] ^ (imm << 16); return true;
    case 28: R[a] = R[d] & imm; c.recordCr0(R[a]); return true;
    case 29: R[a] = R[d] & (imm << 16); c.recordCr0(R[a]); return true;
    case 20: {  // rlwimi
        const u32 m = mask32(rc5, (w >> 1) & 31);
        R[a] = (rotl32(R[d], b) & m) | (R[a] & ~m);
        rec(R[a]);
        return true;
    }
    case 21: R[a] = rotl32(R[d], b) & mask32(rc5, (w >> 1) & 31); rec(R[a]); return true;
    case 23: R[a] = rotl32(R[d], R[b] & 31) & mask32(rc5, (w >> 1) & 31); rec(R[a]); return true;
    case 17:  // sc
        exception(0xC00, pc + 4);
        return true;
    case 3:  // twi: retail uses these only as assertion traps
        return true;

    // ---------------- loads / stores
    case 32: R[d] = c.mem.read32(ra0() + simm); return true;
    case 33: { const u32 ea = R[a] + simm; R[d] = c.mem.read32(ea); R[a] = ea; return true; }
    case 34: R[d] = c.mem.read8(ra0() + simm); return true;
    case 35: { const u32 ea = R[a] + simm; R[d] = c.mem.read8(ea); R[a] = ea; return true; }
    case 40: R[d] = c.mem.read16(ra0() + simm); return true;
    case 41: { const u32 ea = R[a] + simm; R[d] = c.mem.read16(ea); R[a] = ea; return true; }
    case 42: R[d] = static_cast<u32>(static_cast<s32>(static_cast<s16>(c.mem.read16(ra0() + simm)))); return true;
    case 43: { const u32 ea = R[a] + simm; R[d] = static_cast<u32>(static_cast<s32>(static_cast<s16>(c.mem.read16(ea)))); R[a] = ea; return true; }
    case 36: c.mem.write32(ra0() + simm, R[d]); return true;
    case 37: { const u32 ea = R[a] + simm; c.mem.write32(ea, R[d]); R[a] = ea; return true; }
    case 38: c.mem.write8(ra0() + simm, static_cast<u8>(R[d])); return true;
    case 39: { const u32 ea = R[a] + simm; c.mem.write8(ea, static_cast<u8>(R[d])); R[a] = ea; return true; }
    case 44: c.mem.write16(ra0() + simm, static_cast<u16>(R[d])); return true;
    case 45: { const u32 ea = R[a] + simm; c.mem.write16(ea, static_cast<u16>(R[d])); R[a] = ea; return true; }
    case 46: { u32 ea = ra0() + simm; for (u32 r = d; r < 32; r++, ea += 4) R[r] = c.mem.read32(ea); return true; }
    case 47: { u32 ea = ra0() + simm; for (u32 r = d; r < 32; r++, ea += 4) c.mem.write32(ea, R[r]); return true; }
    case 48: case 49: {
        const u32 ea = (op == 49 ? R[a] : ra0()) + simm;
        const f64 v = c.mem.read_f32(ea);
        F[d].ps0 = v;
        F[d].ps1 = v;
        if (op == 49) R[a] = ea;
        return true;
    }
    case 50: case 51: {
        const u32 ea = (op == 51 ? R[a] : ra0()) + simm;
        F[d].ps0 = c.mem.read_f64(ea);
        if (op == 51) R[a] = ea;
        return true;
    }
    case 52: case 53: {
        const u32 ea = (op == 53 ? R[a] : ra0()) + simm;
        c.mem.write_f32(ea, static_cast<f32>(F[d].ps0));
        if (op == 53) R[a] = ea;
        return true;
    }
    case 54: case 55: {
        const u32 ea = (op == 55 ? R[a] : ra0()) + simm;
        c.mem.write_f64(ea, F[d].ps0);
        if (op == 55) R[a] = ea;
        return true;
    }
    case 56: case 57: case 60: case 61: {  // psq_l(u) / psq_st(u)
        s32 off = static_cast<s32>(w & 0xFFF);
        if (off & 0x800) off -= 0x1000;
        const bool upd = op == 57 || op == 61;
        const u32 ea = (upd ? R[a] : ra0()) + off;
        const u32 wb = (w >> 15) & 1, gi = (w >> 12) & 7;
        if (op <= 57) psq_load(c, d, ea, wb, gi); else psq_store(c, d, ea, wb, gi);
        if (upd) R[a] = ea;
        return true;
    }
    case 31: break;
    case 59: case 63: break;
    case 4: break;
    default: return false;
    }

    if (op == 31) {
        const u32 xo = (w >> 1) & 0x3FF;
        const u32 xo9 = (w >> 1) & 0x1FF;
        switch (xo9) {
        case 266: R[d] = R[a] + R[b]; rec(R[d]); return true;
        case 40: R[d] = R[b] - R[a]; rec(R[d]); return true;
        case 104: R[d] = 0u - R[a]; rec(R[d]); return true;
        case 235: R[d] = static_cast<u32>(static_cast<s32>(R[a]) * static_cast<s32>(R[b])); rec(R[d]); return true;
        case 75: R[d] = mulhw(R[a], R[b]); rec(R[d]); return true;
        case 11: R[d] = mulhwu(R[a], R[b]); rec(R[d]); return true;
        case 491: R[d] = divw(R[a], R[b]); rec(R[d]); return true;
        case 459: R[d] = divwu(R[a], R[b]); rec(R[d]); return true;
        case 10: R[d] = add_carry(c, R[a], R[b], 0); rec(R[d]); return true;
        case 138: R[d] = add_carry(c, R[a], R[b], c.ca()); rec(R[d]); return true;
        case 202: R[d] = add_carry(c, R[a], 0, c.ca()); rec(R[d]); return true;
        case 234: R[d] = add_carry(c, R[a], 0xFFFFFFFFu, c.ca()); rec(R[d]); return true;
        case 8: R[d] = add_carry(c, ~R[a], R[b], 1); rec(R[d]); return true;
        case 136: R[d] = add_carry(c, ~R[a], R[b], c.ca()); rec(R[d]); return true;
        case 200: R[d] = add_carry(c, ~R[a], 0, c.ca()); rec(R[d]); return true;
        case 232: R[d] = add_carry(c, ~R[a], 0xFFFFFFFFu, c.ca()); rec(R[d]); return true;
        default: break;
        }
        const u32 s = d;
        auto rx = [&]() -> u32 { return ra0() + R[b]; };
        switch (xo) {
        case 28: R[a] = R[s] & R[b]; rec(R[a]); return true;
        case 60: R[a] = R[s] & ~R[b]; rec(R[a]); return true;
        case 444: R[a] = R[s] | R[b]; rec(R[a]); return true;
        case 412: R[a] = R[s] | ~R[b]; rec(R[a]); return true;
        case 316: R[a] = R[s] ^ R[b]; rec(R[a]); return true;
        case 476: R[a] = ~(R[s] & R[b]); rec(R[a]); return true;
        case 124: R[a] = ~(R[s] | R[b]); rec(R[a]); return true;
        case 284: R[a] = ~(R[s] ^ R[b]); rec(R[a]); return true;
        case 24: R[a] = (R[b] & 0x20) ? 0u : (R[s] << (R[b] & 31)); rec(R[a]); return true;
        case 536: R[a] = (R[b] & 0x20) ? 0u : (R[s] >> (R[b] & 31)); rec(R[a]); return true;
        case 26: R[a] = static_cast<u32>(std::countl_zero(R[s])); rec(R[a]); return true;
        case 954: R[a] = static_cast<u32>(static_cast<s32>(static_cast<s8>(R[s]))); rec(R[a]); return true;
        case 922: R[a] = static_cast<u32>(static_cast<s32>(static_cast<s16>(R[s]))); rec(R[a]); return true;
        case 792: R[a] = sraw(c, R[s], R[b] & 63); rec(R[a]); return true;
        case 824: R[a] = sraw(c, R[s], b); rec(R[a]); return true;
        case 0: c.cmpSigned(d >> 2, static_cast<s32>(R[a]), static_cast<s32>(R[b])); return true;
        case 32: c.cmpUnsigned(d >> 2, R[a], R[b]); return true;
        case 19: R[d] = c.crValue(); return true;
        case 144: { const u32 m = crmMask((w >> 12) & 0xFF); c.setCrValue((c.crValue() & ~m) | (R[s] & m)); return true; }
        case 83: R[d] = c.msr; return true;
        case 146: c.msr = R[s]; return true;
        case 595: R[d] = c.sr[a & 15]; return true;           // mfsr
        case 210: c.sr[a & 15] = R[s]; return true;           // mtsr
        case 659: R[d] = c.sr[R[b] >> 28]; return true;       // mfsrin
        case 242: c.sr[R[b] >> 28] = R[s]; return true;       // mtsrin
        case 339: case 467: {
            const u32 spr = ((w >> 16) & 31) | (((w >> 11) & 31) << 5);
            u32* t;
            switch (spr) {
            case 1: t = &c.xer; break;
            case 8: t = &c.lr; break;
            case 9: t = &c.ctr; break;
            case 26: t = &c.srr0; break;
            case 27: t = &c.srr1; break;
            default:
                if (spr >= 912 && spr <= 919) {
                    t = &c.gqr[spr - 912];
                } else if (spr == 22) {  // DEC
                    if (xo == 339) {
                        R[d] = static_cast<u32>(c.dec);
                    } else {
                        c.dec = static_cast<s32>(R[s]);
                    }
                    return true;
                } else if (spr == 268 || spr == 269 || spr == 284 || spr == 285) {  // TBL/TBU
                    if (xo == 339) {
                        R[d] = (spr == 269 || spr == 285) ? static_cast<u32>(c.tb >> 32) : static_cast<u32>(c.tb);
                    } else if (spr == 284) {
                        c.tb = (c.tb & 0xFFFFFFFF00000000ull) | R[s];
                    } else {
                        c.tb = (c.tb & 0xFFFFFFFFull) | (static_cast<u64>(R[s]) << 32);
                    }
                    return true;
                } else {
                    t = &c.spr[spr & 1023];
                }
            }
            if (xo == 339) R[d] = *t; else *t = R[s];
            return true;
        }
        case 371: {  // mftb
            const u32 tbr = ((w >> 16) & 31) | (((w >> 11) & 31) << 5);
            R[d] = tbr == 269 ? static_cast<u32>(c.tb >> 32) : static_cast<u32>(c.tb);
            return true;
        }
        case 23: R[d] = c.mem.read32(rx()); return true;
        case 55: { const u32 ea = R[a] + R[b]; R[d] = c.mem.read32(ea); R[a] = ea; return true; }
        case 87: R[d] = c.mem.read8(rx()); return true;
        case 119: { const u32 ea = R[a] + R[b]; R[d] = c.mem.read8(ea); R[a] = ea; return true; }
        case 279: R[d] = c.mem.read16(rx()); return true;
        case 311: { const u32 ea = R[a] + R[b]; R[d] = c.mem.read16(ea); R[a] = ea; return true; }
        case 343: R[d] = static_cast<u32>(static_cast<s32>(static_cast<s16>(c.mem.read16(rx())))); return true;
        case 375: { const u32 ea = R[a] + R[b]; R[d] = static_cast<u32>(static_cast<s32>(static_cast<s16>(c.mem.read16(ea)))); R[a] = ea; return true; }
        case 534: R[d] = bswap32(c.mem.read32(rx())); return true;
        case 790: R[d] = bswap16(c.mem.read16(rx())); return true;
        case 151: c.mem.write32(rx(), R[s]); return true;
        case 183: { const u32 ea = R[a] + R[b]; c.mem.write32(ea, R[s]); R[a] = ea; return true; }
        case 215: c.mem.write8(rx(), static_cast<u8>(R[s])); return true;
        case 247: { const u32 ea = R[a] + R[b]; c.mem.write8(ea, static_cast<u8>(R[s])); R[a] = ea; return true; }
        case 407: c.mem.write16(rx(), static_cast<u16>(R[s])); return true;
        case 439: { const u32 ea = R[a] + R[b]; c.mem.write16(ea, static_cast<u16>(R[s])); R[a] = ea; return true; }
        case 662: c.mem.write32(rx(), bswap32(R[s])); return true;
        case 918: c.mem.write16(rx(), bswap16(static_cast<u16>(R[s]))); return true;
        case 535: case 567: {
            const u32 ea = (xo == 567 ? R[a] : ra0()) + R[b];
            const f64 v = c.mem.read_f32(ea);
            F[d].ps0 = v; F[d].ps1 = v;
            if (xo == 567) R[a] = ea;
            return true;
        }
        case 599: case 631: { const u32 ea = (xo == 631 ? R[a] : ra0()) + R[b]; F[d].ps0 = c.mem.read_f64(ea); if (xo == 631) R[a] = ea; return true; }
        case 663: case 695: { const u32 ea = (xo == 695 ? R[a] : ra0()) + R[b]; c.mem.write_f32(ea, static_cast<f32>(F[d].ps0)); if (xo == 695) R[a] = ea; return true; }
        case 727: case 759: { const u32 ea = (xo == 759 ? R[a] : ra0()) + R[b]; c.mem.write_f64(ea, F[d].ps0); if (xo == 759) R[a] = ea; return true; }
        case 983: c.mem.write32(rx(), fpr_low_word(F[d].ps0)); return true;
        case 1014: dcbz(c, rx()); return true;
        case 86: case 54: case 278: case 246: case 470: case 982: case 598: case 854: return true;
        case 4: return true;  // tw (assert traps)
        default: break;
        }
        const u32 x6 = (w >> 1) & 0x3F;
        if (x6 == 6 || x6 == 38 || x6 == 7 || x6 == 39) {
            return false;  // psq_lx etc. are encoded under op 4
        }
        return false;
    }

    if (op == 59 || op == 63) {
        const u32 xo5 = (w >> 1) & 31;
        const f64 fa = F[a].ps0, fb = F[b].ps0, fc = F[rc5].ps0;
        const bool single = op == 59;
        auto setS = [&](f64 v) { const f64 r = to_single(v); F[d].ps0 = r; F[d].ps1 = r; };
        switch (xo5) {
        case 21: single ? setS(fa + fb) : void(F[d].ps0 = fa + fb); return true;
        case 20: single ? setS(fa - fb) : void(F[d].ps0 = fa - fb); return true;
        case 25: single ? setS(fa * fc) : void(F[d].ps0 = fa * fc); return true;
        case 18: single ? setS(fa / fb) : void(F[d].ps0 = fa / fb); return true;
        case 29: single ? setS(fa * fc + fb) : void(F[d].ps0 = fa * fc + fb); return true;
        case 28: single ? setS(fa * fc - fb) : void(F[d].ps0 = fa * fc - fb); return true;
        case 31: single ? setS(-(fa * fc + fb)) : void(F[d].ps0 = -(fa * fc + fb)); return true;
        case 30: single ? setS(-(fa * fc - fb)) : void(F[d].ps0 = -(fa * fc - fb)); return true;
        case 23: if (!single) { F[d].ps0 = fa >= 0.0 ? fc : fb; return true; } break;
        case 24: if (single) { const f64 r = fres(fb); F[d].ps0 = r; F[d].ps1 = r; return true; } break;
        case 26: if (!single) { F[d].ps0 = frsqrte(fb); return true; } break;
        default: break;
        }
        if (single) {
            return false;
        }
        const u32 xo = (w >> 1) & 0x3FF;
        switch (xo) {
        case 0: case 32: c.cmpFloat(d >> 2, fa, fb); return true;
        case 12: F[d].ps0 = to_single(fb); return true;
        case 40: F[d].ps0 = -fb; return true;
        case 72: F[d].ps0 = fb; return true;
        case 136: F[d].ps0 = -std::fabs(fb); return true;
        case 264: F[d].ps0 = std::fabs(fb); return true;
        case 14: F[d].ps0 = fctiw(fb, false); return true;
        case 15: F[d].ps0 = fctiw(fb, true); return true;
        case 583: F[d].ps0 = std::bit_cast<f64>(static_cast<u64>(c.fpscr)); return true;
        case 711: { const u32 m = crmMask((w >> 17) & 0xFF); c.fpscr = (c.fpscr & ~m) | (fpr_low_word(fb) & m); return true; }
        case 38: c.fpscr |= 1u << (31 - d); return true;
        case 70: c.fpscr &= ~(1u << (31 - d)); return true;
        case 134: { const u32 sh = 28 - (d >> 2) * 4; c.fpscr = (c.fpscr & ~(0xFu << sh)) | (((w >> 12) & 0xF) << sh); return true; }
        case 64: c.setCrField(d >> 2, (c.fpscr >> (28 - (a >> 2) * 4)) & 0xF); return true;
        default: return false;
        }
    }

    // op 4: paired singles + psq indexed forms
    {
        const u32 xo5 = (w >> 1) & 31;
        const u32 xo = (w >> 1) & 0x3FF;
        const u32 x6 = (w >> 1) & 0x3F;
        const PairedSingle A = F[a], B = F[b], C = F[rc5];
        auto set2 = [&](f64 r0, f64 r1) { F[d].ps0 = r0; F[d].ps1 = r1; };
        if (x6 == 6 || x6 == 38 || x6 == 7 || x6 == 39) {
            const bool upd = x6 == 38 || x6 == 39;
            const u32 ea = (upd ? R[a] : ra0()) + R[b];
            const u32 wb = (w >> 10) & 1, gi = (w >> 7) & 7;
            if (x6 == 6 || x6 == 38) psq_load(c, d, ea, wb, gi); else psq_store(c, d, ea, wb, gi);
            if (upd) R[a] = ea;
            return true;
        }
        switch (xo5) {
        case 21: set2(to_single(A.ps0 + B.ps0), to_single(A.ps1 + B.ps1)); return true;
        case 20: set2(to_single(A.ps0 - B.ps0), to_single(A.ps1 - B.ps1)); return true;
        case 18: set2(to_single(A.ps0 / B.ps0), to_single(A.ps1 / B.ps1)); return true;
        case 25: set2(to_single(A.ps0 * C.ps0), to_single(A.ps1 * C.ps1)); return true;
        case 29: set2(to_single(A.ps0 * C.ps0 + B.ps0), to_single(A.ps1 * C.ps1 + B.ps1)); return true;
        case 28: set2(to_single(A.ps0 * C.ps0 - B.ps0), to_single(A.ps1 * C.ps1 - B.ps1)); return true;
        case 31: set2(to_single(-(A.ps0 * C.ps0 + B.ps0)), to_single(-(A.ps1 * C.ps1 + B.ps1))); return true;
        case 30: set2(to_single(-(A.ps0 * C.ps0 - B.ps0)), to_single(-(A.ps1 * C.ps1 - B.ps1))); return true;
        case 12: set2(to_single(A.ps0 * C.ps0), to_single(A.ps1 * C.ps0)); return true;
        case 13: set2(to_single(A.ps0 * C.ps1), to_single(A.ps1 * C.ps1)); return true;
        case 14: set2(to_single(A.ps0 * C.ps0 + B.ps0), to_single(A.ps1 * C.ps0 + B.ps1)); return true;
        case 15: set2(to_single(A.ps0 * C.ps1 + B.ps0), to_single(A.ps1 * C.ps1 + B.ps1)); return true;
        case 10: set2(to_single(A.ps0 + B.ps1), C.ps1); return true;
        case 11: set2(C.ps0, to_single(A.ps0 + B.ps1)); return true;
        case 23: set2(A.ps0 >= 0.0 ? C.ps0 : B.ps0, A.ps1 >= 0.0 ? C.ps1 : B.ps1); return true;
        case 24: set2(fres(B.ps0), fres(B.ps1)); return true;
        case 26: set2(to_single(frsqrte(B.ps0)), to_single(frsqrte(B.ps1))); return true;
        default: break;
        }
        switch (xo) {
        case 528: set2(A.ps0, B.ps0); return true;
        case 560: set2(A.ps0, B.ps1); return true;
        case 592: set2(A.ps1, B.ps0); return true;
        case 624: set2(A.ps1, B.ps1); return true;
        case 40: set2(-B.ps0, -B.ps1); return true;
        case 72: set2(B.ps0, B.ps1); return true;
        case 136: set2(-std::fabs(B.ps0), -std::fabs(B.ps1)); return true;
        case 264: set2(std::fabs(B.ps0), std::fabs(B.ps1)); return true;
        case 0: case 32: c.cmpFloat(d >> 2, A.ps0, B.ps0); return true;
        case 64: case 96: c.cmpFloat(d >> 2, A.ps1, B.ps1); return true;
        case 1014: dcbz(c, ra0() + R[b]); return true;  // dcbz_l (locked cache)
        default: return false;
        }
    }
}

}  // namespace g2c
