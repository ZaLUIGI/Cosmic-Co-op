#pragma once

// Guest PowerPC (Broadway) register state shared by all lifted functions.

#include "memory.hpp"

#include <cmath>

namespace g2c {

struct PairedSingle {
    f64 ps0 = 0.0;  // also the scalar FPR value
    f64 ps1 = 0.0;
};

struct CpuContext {
    explicit CpuContext(WiiMemory& m) : mem(m) {}

    u32 gpr[32] = {};
    PairedSingle fpr[32] = {};
    alignas(8) u8 crf[8] = {};  // CR by field (crf[0] = CR0), each LT GT EQ SO in bits 3..0; crValue()
    u32 lr = 0;
    u32 ctr = 0;
    u32 xer = 0;   // SO = bit 31, OV = bit 30, CA = bit 29
    u32 fpscr = 0;
    u32 gqr[8] = {};
    u32 msr = 0;
    u32 spr[1024] = {};  // other SPRs (HID*, WPAR, DMA, ...), stored without side effects
    u32 sr[16] = {};     // segment registers (written by OS init, otherwise unused)

    // Interpreter-only state (lifted code keeps control flow in native C++).
    u32 pc = 0;
    u32 srr0 = 0;
    u32 srr1 = 0;
    s64 dec = 0x7FFFFFFF;  // decrementer (counts down at the timebase rate)
    u64 tb = 0;           // timebase
    u64 insns = 0;        // retired instruction count
    u32 jitFault = 0;     // set by JIT memory helpers on an unmapped access
    u64 linkUntil = 0;    // JIT: linked blocks return to the dispatcher once insns reaches this
    u64 jitRsp = 0;       // JIT: host stack pointer at entry (guest calls push above it; exits restore it)
    u64 jitStackLimit = 0;  // JIT: guest calls stop using the host stack below this
    GatherPipeFast* gatherFast = nullptr;  // JIT: the gather pipe's fast path (set before compiling)
    WiiMemory& mem;

    // --- CR helpers (as one register, field 0 is the most significant nibble; bit 0 its MSB) ---
    u32 crValue() const {
        u32 v = 0;
        for (u32 f = 0; f < 8; f++) v |= static_cast<u32>(crf[f]) << (28 - f * 4);
        return v;
    }
    void setCrValue(u32 v) {
        for (u32 f = 0; f < 8; f++) crf[f] = static_cast<u8>((v >> (28 - f * 4)) & 0xF);
    }
    u32 crField(u32 field) const { return crf[field]; }
    u32 crBit(u32 bi) const { return (crf[bi >> 2] >> (3 - (bi & 3))) & 1; }
    void setCrBit(u32 bi, u32 v) {
        const u32 m = 8u >> (bi & 3);
        crf[bi >> 2] = static_cast<u8>(v ? (crf[bi >> 2] | m) : (crf[bi >> 2] & ~m));
    }
    void setCrField(u32 field, u32 nibble) { crf[field] = static_cast<u8>(nibble & 0xF); }
    u32 so() const { return (xer >> 31) & 1; }
    u32 ca() const { return (xer >> 29) & 1; }
    void setCa(u32 v) { xer = v ? (xer | (1u << 29)) : (xer & ~(1u << 29)); }

    // Signed compare -> LT GT EQ SO nibble.
    void cmpSigned(u32 field, s32 a, s32 b) { setCrField(field, (a < b ? 8 : a > b ? 4 : 2) | so()); }
    void cmpUnsigned(u32 field, u32 a, u32 b) { setCrField(field, (a < b ? 8 : a > b ? 4 : 2) | so()); }
    void recordCr0(u32 result) { cmpSigned(0, static_cast<s32>(result), 0); }

    static constexpr u32 MSR_EE = 0x8000;

    void cmpFloat(u32 field, f64 a, f64 b) {
        u32 n;
        if (std::isnan(a) || std::isnan(b)) {
            n = 1;
        } else {
            n = a < b ? 8 : a > b ? 4 : 2;
        }
        setCrField(field, n);
    }
};

}  // namespace g2c
