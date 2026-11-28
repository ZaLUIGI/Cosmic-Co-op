#pragma once

// Broadway (Gekko-family PowerPC 750CL) interpreter.
// Semantics shared with the static lifter via runtime/recomp_helpers.hpp.

#include "cpu.hpp"

#include <functional>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

namespace g2c {

// Native replacement for a guest function: runs instead of the guest code at a hooked
// address, then returns to LR like a blr. Return false to fall through to the guest code.
// Returning true replaces the guest function: execution resumes at LR, or at c.pc if the hook
// changed it (a tail call into guest code that will itself return to LR).
using HookFn = std::function<bool(CpuContext&)>;

class Jit;

// True for instructions that need MSR[FP] (FP/paired-single arithmetic, loads and stores).
bool isFpWord(u32 w);

class Interpreter {
public:
    explicit Interpreter(CpuContext& c);
    ~Interpreter();

    // Execute until maxInsns retire, the PC reaches stopPc, or the CPU halts.
    enum class Stop { Budget, StopPc, Halted, Unimplemented };
    Stop run(u64 maxInsns, u32 stopPc = 0xFFFFFFFF);

    void setHook(u32 addr, HookFn fn);
    bool isHooked(u32 addr) const;

    // Phase 5 JIT: when enabled, run() executes compiled blocks and uses the interpreter only
    // for hooked addresses and instructions the JIT hands back.
    void enableJit(bool on);
    Jit* jit() { return mJit.get(); }
    // One instruction for the JIT's fallback path: like step() without the hook check, the
    // retired-instruction count or fault propagation. False (c.pc = pc) if it did not complete.
    bool execForJit(u32 w, u32 pc);
    void clearHook(u32 addr);

    // External interrupt line (Processor Interface); raised by MMIO devices. The machine samples
    // it between slices; `live` reads it now, and is asked before an interrupt is taken, so one
    // the guest has acknowledged since the last sample is not taken again.
    void setExternalInterrupt(bool asserted) { mExtIrq = asserted; }
    void setExternalInterruptLine(std::function<bool()> live) { mExtIrqLive = std::move(live); }

    // Timebase ticks per retired instruction (Broadway: core 729 MHz, timebase 60.75 MHz).
    static constexpr u64 kTbDivider = 12;
    void syncTimeForJit();

    u32 lastUnimplementedPc() const { return mBadPc; }
    u32 lastUnimplementedWord() const { return mBadWord; }
    const std::string& haltReason() const { return mHaltReason; }

    // Halt from a hook or device (e.g. OSFatal); run() returns Stop::Halted.
    void clearHalt() { mHalted = false; }
    void halt(std::string reason) {
        mHalted = true;
        mHaltReason = std::move(reason);
    }

private:
    bool step();  // executes one instruction; false on unimplemented
    bool exec(u32 w);
    void exception(u32 vector, u32 srr0);
    void checkInterrupts();

    CpuContext& c;
    bool mExtIrq = false;
    std::function<bool()> mExtIrqLive;
    bool mHalted = false;
    std::string mHaltReason;
    u32 mBadPc = 0;
    u32 mBadWord = 0;
    std::vector<u8> mHookFlag;  // one byte per guest code word, set when hooked
    u64 mAccounted = 0;         // c.insns value the timebase and decrementer are up to date with
    std::unordered_map<u32, HookFn> mHookMap;
    std::unique_ptr<Jit> mJit;
    void advanceTime(u64 before);
};

}  // namespace g2c
