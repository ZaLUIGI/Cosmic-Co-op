#pragma once

// Hollywood/Flipper hardware registers (0xCC000000-0xCDFFFFFF).
// Phase 2: enough behaviour for the retail OS to boot; unknown registers are stored and logged.

#include "gx/fifo.hpp"
#include "memory.hpp"

#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <deque>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <thread>
#include <vector>

namespace g2c {

class Mmio : public MmioHandler {
public:
    // PI interrupt cause bits (INTSR)
    static constexpr u32 PI_INT_RSW = 1u << 1;
    static constexpr u32 PI_INT_DI = 1u << 2;
    static constexpr u32 PI_INT_SI = 1u << 3;
    static constexpr u32 PI_INT_EXI = 1u << 4;
    static constexpr u32 PI_INT_AI = 1u << 5;
    static constexpr u32 PI_INT_DSP = 1u << 6;
    static constexpr u32 PI_INT_MEM = 1u << 7;
    static constexpr u32 PI_INT_VI = 1u << 8;
    static constexpr u32 PI_INT_PE_TOKEN = 1u << 9;
    static constexpr u32 PI_INT_PE_FINISH = 1u << 10;
    static constexpr u32 PI_INT_CP = 1u << 11;
    static constexpr u32 PI_INT_HSP = 1u << 13;
    static constexpr u32 PI_INT_IPC = 1u << 14;  // Hollywood (Wii) interrupt line

    u32 mmioRead(u32 addr, u32 size) override;
    void mmioWrite(u32 addr, u32 value, u32 size) override;

    // Called by the machine between interpreter slices with the elapsed CPU cycles.
    void tick(u64 cycles);
    // Cycles from now until the next hardware event (retrace or a due IPC reply), given cycles
    // already run but not yet ticked.
    u64 cyclesUntilNextEvent(u64 untickedCycles) const;

    bool externalInterruptPending() const { return (piCause() & mPiMask) != 0; }
    void raise(u32 bits) { mPiCause |= bits; }

    // Bytes written through the write-gather pipe (the GX command FIFO) and their parser.
    std::vector<u8>& gxFifo() {
        flushGather();
        return mFifo;
    }
    bool gxPending() const { return !mFifo.empty() || (mGp.cur && mGp.cur != mGpBuf.get()); }  // GX bytes not parsed yet
    // The JIT's stores to the gather pipe write here directly (CpuContext::gatherFast).
    GatherPipeFast& gatherFast() { return mGp; }
    GxFifo& gx() { return mGx; }
    // Runs the command processor over everything written so far (called between slices). With the
    // GX thread on, the bytes are handed to it instead and parsed while the guest runs on.
    void processGx();
    // GX thread: parsing (vertex decode included) leaves the guest thread. The guest waits for it
    // only where it can see GX progress: PE_INTRCTRL, PE_TOKEN and CP_SR reads, syncGx() calls (idle
    // loop, EFB access), and when the batches waiting hold mGxAhead bytes or more (and are two or more).
    void startGxThread();
    void stopGxThread();
    void syncGx() const;  // returns once everything handed over has been parsed
    ~Mmio() override;
    u64 viFrames() const { return mViFrames; }
    std::string ipcState() const;

    // EFB access window 0xC8000000: x = bits 2-11, y = bits 12-21, bit 22 = Z buffer.
    std::function<u32(u32 x, u32 y, bool z)> efbPeek;
    std::function<void(u32 x, u32 y, bool z, u32 value)> efbPoke;

    // Hollywood IPC: executes the IOS request at the given physical address (set by the machine).
    std::function<s64(u32)> ipcExecute;  // reply delay in cycles, -1: held (no reply yet)

    // Audio. audioOut receives each finished DMA block (big-endian stereo 16-bit samples).
    std::function<void(const u8*, u32)> audioOut;
    // Called for each DSP subframe of a frame started with dspStartFrame.
    std::function<void(u32 index)> dspSubframe;
    void dspStartFrame(u32 subframes);
    void dspAcknowledge() { mDspCr &= ~kDspIntDsp; }

    // Guest CPU clock (instructions retired; one per cycle for now), for cycle-exact counters.
    const u64* clock = nullptr;

    // Guest memory, for DMA-capable devices (EXI, DI, ...).
    WiiMemory* mem = nullptr;

    // Diagnostic log sink (unknown registers, first accesses, ...).
    std::function<void(const std::string&)> log;

    // Per-region access counters for the launcher's diagnostics panel.
    std::map<std::string, u64> regionAccesses() const;
    u64 gatherWrites() const;                     // writes to the gather pipe so far
    u64 gxBytes() const { return mGxBytes; }      // GX bytes handed to the parser so far
    u64 gxBatches() const { return mGxBatchCount; }  // handovers (or synchronous parses) so far

private:
    u32 readReg(u32 addr, u32 size);
    void writeReg(u32 addr, u32 value, u32 size);
    void note(u32 addr, bool write, u32 value);
    void ipcControl(u32 value);
    void writeGatherPipe(u32 value, u32 size);
    // The fast path's bytes into mFifo, and the PI write pointer moved on by them, as if each had
    // come through writeGatherPipe. Called before any other access can see the FIFO or the registers.
    void flushGather();
    // The fast path is on only while the bytes go to the GP's FIFO and the PI write pointer sits
    // inside a sane FIFO, so moving it on for many writes at once matches moving it per write.
    void updateGatherFast();
    void postIpcReplies();
    void updateIpcIrq();
    struct PendingReply {
        u64 due;
        u32 addr;
    };
    std::vector<PendingReply> mReplies;  // IOS replies waiting for their time / for ARMMSG
    // The IPC cause bit is level-triggered from the Hollywood IRQ flag/mask pair.
    u32 piCause() const { return mPiCause | viCause() | peCause() | dspCause() | ((mHwIrqFlag & mHwIrqMask) ? PI_INT_IPC : 0u); }
    u32 viCause() const;
    u32 dspCause() const;
    void aiDmaControl(u32 control);
    void aiDmaFinished();
    void tickAudio(u64 cycles);
    u32 peCause() const;
    u32 readWord(u32 alignedAddr) const;

    std::map<u32, u32> mRegs;   // stored register values keyed by 0xCC/0xCD address
    // Registers the write-gather pipe touches on every write (map nodes never move).
    u32& mPiFifoBase = mRegs[0xCC00300C];
    u32& mPiFifoEnd = mRegs[0xCC003010];
    u32& mPiFifoWptr = mRegs[0xCC003014];
    u32& mCpFifoBase = mRegs[0xCC000020];
    static constexpr int kRegionCount = 13;
    u64 mRegionCount[kRegionCount] = {};
    u64 mGxBytes = 0, mGxBatchCount = 0;
    std::set<u32> mSeen;        // addresses already logged
    std::vector<u8> mFifo;
    static constexpr std::size_t kGpCapacity = 256 * 1024;
    std::unique_ptr<u8[]> mGpBuf;
    GatherPipeFast mGp;
    GxFifo mGx;
    bool mGxWired = false;
    // Pixel engine: interrupt control (enables bits 0-1, w1c status bits 2-3) and token. Set by the
    // parser, which may run on the GX thread.
    std::atomic<u16> mPeCtrl{0};
    std::atomic<u16> mPeToken{0};
    // Draw-sync tokens with an interrupt (BP 0x48) that arrived while the previous one was still
    // unacknowledged. The parser runs a whole batch of FIFO ahead of the guest, so without this queue
    // only the LAST token of a batch was ever seen and the game's callbacks for the others (the star
    // pointer's depth peek, for one) ran on a few frames only. Each is presented in turn, as the
    // GPU's one-interrupt-per-token behaviour does.
    std::mutex mPeTokLock;
    std::deque<u16> mPeTokQueue;
    u16 mPeTokPlain = 0;       // latest token without an interrupt (BP 0x47), shown when the queue drains
    bool mPeTokPlainNew = false;
    static constexpr std::size_t kPeTokQueueMax = 16;

    void gxThreadMain();
    bool mGxAsync = false;
    std::thread mGxThread;
    mutable std::mutex mGxLock;
    mutable std::condition_variable mGxDone;  // a batch finished
    std::condition_variable mGxWake;          // a batch arrived, or stop
    std::deque<std::vector<u8>> mGxBatches;
    std::size_t mGxQueued = 0;            // bytes in mGxBatches
    // How far the guest may get ahead of the parser: about one frame's GX bytes, so a burst of draws
    // does not stop the guest. G2C_GX_AHEAD=<KB> (0: two batches, as before).
    std::size_t mGxAhead = 256 * 1024;
    std::vector<std::vector<u8>> mGxSpare;
    bool mGxBusy = false, mGxStop = false;

    u32 mPiCause = 0;
    u32 mPiMask = 0;

    // Hollywood IPC (PPC side): PPCMSG, PPCCTRL, ARMMSG and the PPC IRQ flag/mask.
    u32 mPpcMsg = 0;
    u32 mPpcCtrl = 0;
    u32 mArmMsg = 0;
    u32 mHwIrqFlag = 0;
    u32 mHwIrqMask = 0;

    // Audio interface: AICR and the sample counter derived from the guest clock.
    u32 aiSampleCount() const;
    // DSP interface: status/control register (0xCC00500A), mail from the DSP, audio DMA.
    static constexpr u16 kDspIntAi = 0x08, kDspMaskAi = 0x10, kDspIntAram = 0x20, kDspIntDsp = 0x80, kDspMaskDsp = 0x100;
    u16 mDspCr = 0;
    std::deque<u32> mDspMail;
    bool mAiDmaOn = false;
    u32 mAiDmaAddr = 0, mAiDmaBytes = 0;
    s64 mAiDmaLeft = 0;       // cycles until the current block finishes
    u32 mDspSubframes = 0, mDspNext = 0;
    s64 mDspLeft = 0;         // cycles until the next subframe
    u32 mAiCr = 0;
    u64 mAiStart = 0;  // clock when the counter was last reset/started
    u32 mAiBase = 0;   // counter value at mAiStart

    // Video interface: line counter and display interrupt 0 (retrace).
    u64 mViCycle = 0;
    u64 mViFrames = 0;
    u32 mViLine = 0;
};

}  // namespace g2c
