#pragma once

// x86-64 block JIT for the Broadway CPU (Phase 5).
//
// A block is a straight run of guest instructions starting at some PC and ending at the first
// control-flow or state-changing instruction (branch, rfi, sc, mtmsr, mtspr to a system
// register, icbi, ...), before a hooked address, or at a length cap. Guest registers stay in
// CpuContext (no register allocation yet); integer, branch, load/store, FP and most paired-single
// instructions are emitted natively, memory accesses with an inline MEM1 fast path (MEM2 and
// everything else out of line), and the rest calls back into the interpreter for that one
// instruction, so the JIT's coverage can grow without ever being incomplete. Blocks jump straight
// to each other until CpuContext::linkUntil, which the dispatcher in Interpreter::run sets to the
// next point where timing, interrupts or the end of the slice need attention. A block that starts
// at a hooked address runs the hook first (Interpreter::hookForJit), so blocks link and call to
// hooked functions like to any other.
//
// Guest calls (bl, bctrl) are host calls: each pushes the guest return address and calls the
// target block, and a blr whose LR matches the top entry returns with a host ret. This lets the
// CPU predict returns. Any mismatch takes the ordinary table lookup, and every exit to the
// dispatcher drops the host stack back to where it was on entry.

#include "cpu.hpp"

#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

namespace g2c {

// Interpreter fallbacks by instruction: gJitFallbackHist[jitOpKey(w)] counts each one the JIT ran
// through the interpreter; jitOpName names a key.
extern u64 gJitFallbackHist[65536];
u32 jitOpKey(u32 w);
std::string jitOpName(u32 key);

class Interpreter;
struct JitEmitter;

class Jit {
public:
    struct Block {
        const void* linkEntry = nullptr;  // entry for jumps from other blocks (checks linkUntil, FP)
        const void* body = nullptr;       // entry from the dispatcher
        std::vector<u8*> incoming;        // jump sites linked to this block
        u32 start = 0, end = 0;  // [start, end) guest addresses
        u32 count = 0;
        bool usesFp = false;     // contains FP instructions: needs MSR[FP] set to run
        u64 entries = 0;         // entries from the dispatcher (G2C_GUI_STATS)
        std::vector<std::pair<u32, u32>> inlined;  // [start, end) of leaf functions compiled into it
    };

    Jit(CpuContext& c, Interpreter& interp);
    ~Jit();

    // Block starting at pc (compiled on first use); nullptr if nothing can be compiled there.
    Block* lookup(u32 pc);
    // Runs from `blk` (and any blocks linked after it). Returns 0 when execution reached a block
    // boundary (c.pc = next PC, c.insns advanced), 1 when it stopped before an instruction the
    // interpreter must handle itself (c.pc = that PC, c.insns counts what ran).
    u32 enter(const Block* blk) { return mEnter(&c, blk->body); }
    void invalidateAll();
    void invalidateRange(u32 addr, u32 len);
    // Counts the invalidations: a hook run from compiled code that changed it hands over to the
    // dispatcher.
    u64 generation() const { return mGeneration; }

    // Compiles a block of exactly the instruction words given (self-test entry point).
    Block* compileWords(u32 pc, const u32* words, u32 count);

    // Calls f(block start, entries) for each block the dispatcher entered since the last drain, and
    // resets its count (G2C_GUI_STATS).
    void noteEntry(Block* b) {
        if (b->entries++ == 0) mEntered.push_back(b);
    }
    template <class F>
    void drainEntries(F&& f) {
        for (Block* b : mEntered) f(b->start, b->entries), b->entries = 0;
        mEntered.clear();
    }

    // The block whose code holds host address p (G2C_PROF_SAMPLE): its guest start address, 1 for the
    // shared entry and exit code, 0 when p is not compiled code. Guest thread only.
    u32 guestAt(const void* p) const;

    u64 blocksCompiled = 0;
    u64 nativeInsns = 0;    // compiled natively
    u64 fallbackInsns = 0;  // compiled as interpreter calls

private:
    using EnterFn = u32 (*)(CpuContext*, const void*);
    Block* compile(u32 pc, const u32* words, u32 count);
    void emitThunks();
    void link(u8* site, Block& target);
    void unlink(Block& blk);
    void linkNewBlock(Block& blk);
    Block* existing(u32 pc) const;

    struct ExitSite {
        u8* site;
        u32 target;
    };
    EnterFn mEnter = nullptr;
    const u8* mExit0 = nullptr;   // back to the dispatcher, returning 0
    const u8* mExit1 = nullptr;   // back to the dispatcher, returning 1
    const u8* mRetBottom = nullptr;  // host return address under the first guest call: to the dispatcher
    std::vector<ExitSite> mNewExits;                        // static exits of the block being compiled
    std::unordered_map<u32, std::vector<u8*>> mPendingLinks;  // jump sites waiting for a target block

    CpuContext& c;
    Interpreter& mInterp;
    std::unique_ptr<JitEmitter> mEmit;
    std::vector<Block*> mDirect;                // pc -> block for the main code region
    std::unordered_map<u32, Block*> mOther;     // everything else
    std::vector<std::unique_ptr<Block>> mBlocks;
    std::vector<Block*> mEntered;  // blocks with entries counted since the last drain
    u64 mGeneration = 0;
    // Calls to tiny leaf functions compiled into the caller's block (see compile); off until timed.
    // G2C_JIT_INLINE=1: the callee and the code after the call, up to 4 calls a block (much more
    // code: every point after a call becomes a block start of its own too); 2: only the callee, then
    // on to the code after the call as its own block. compileWords (the self-test) never inlines.
    int mInline = 0;
    std::vector<std::pair<const u8*, u32>> mCodeMap;  // each block's first code byte and guest start, in code order
};

}  // namespace g2c
