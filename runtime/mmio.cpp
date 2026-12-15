#include "mmio.hpp"
#include "profile.hpp"
#include "critical.hpp"

#include <algorithm>
#include <cstdio>
#include <cstdlib>

namespace g2c {

namespace {

// Broadway core clock and NTSC 60 Hz field timing (525 lines).
constexpr u64 kCpuHz = 729000000ull;
constexpr u64 kCyclesPerFrame = kCpuHz / 60;
constexpr u32 kLinesPerFrame = 525;
// Audio DMA drains at 32 kHz (the console's real rate is a little above that); the DSP renders
// each subframe faster than real time, as the real one does.
constexpr u64 kAiSamplesPerSecond = 32028;
constexpr s64 kDspSubframeCycles = 450000;

enum Region { kCP, kPE, kVI, kPI, kMI, kDSP, kDI, kSI, kEXI, kAI, kWGP, kHW, kUnknown };
const char* const kRegionNames[] = {"CP", "PE", "VI", "PI", "MI", "DSP", "DI", "SI", "EXI", "AI", "WGP", "HW", "?"};

int regionOf(u32 a) {
    if ((a & 0xFF000000u) == 0xCD000000u) return kHW;
    switch (a & 0xFFFFF000u) {
    case 0xCC000000u: return kCP;
    case 0xCC001000u: return kPE;
    case 0xCC002000u: return kVI;
    case 0xCC003000u: return kPI;
    case 0xCC004000u: return kMI;
    case 0xCC005000u: return kDSP;
    case 0xCC008000u: return kWGP;
    case 0xCC006000u:
        switch (a & 0xC00u) {
        case 0x000u: return kDI;
        case 0x400u: return kSI;
        case 0x800u: return kEXI;
        default: return kAI;
        }
    default: return kUnknown;
    }
}

}  // namespace

std::map<std::string, u64> Mmio::regionAccesses() const {
    std::map<std::string, u64> out;
    for (int i = 0; i < kRegionCount; i++) {
        const u64 n = mRegionCount[i] + (i == kWGP ? mGp.writes : 0);
        if (n) out[kRegionNames[i]] = n;
    }
    return out;
}

u64 Mmio::gatherWrites() const { return mRegionCount[kWGP] + mGp.writes; }

void Mmio::note(u32 addr, bool write, u32 value) {
    const int region = regionOf(addr);
    mRegionCount[region]++;
    const u32 key = addr | (write ? 1u : 0u);
    if (log && mSeen.insert(key).second) {
        char buf[96];
        std::snprintf(buf, sizeof(buf), "mmio %s %-3s 0x%08X = 0x%08X", write ? "W" : "R", kRegionNames[region], addr, value);
        log(buf);
    }
}

// Write-gather pipe: bytes go to the CPU FIFO described by the PI FIFO registers (base
// 0xCC00300C, end 0xCC003010, write pointer 0xCC003014, bit 29 = wrapped). When that FIFO is the
// one the GP reads (CP FIFO base 0xCC000020/22), they are commands; otherwise the game is
// recording a display list (GXBeginDisplayList) and they land in guest memory.
void Mmio::flushGather() {
    if (!mGpBuf || mGp.cur == mGpBuf.get()) return;
    const u32 n = static_cast<u32>(mGp.cur - mGpBuf.get());
    mFifo.insert(mFifo.end(), mGpBuf.get(), mGp.cur);
    mGp.cur = mGpBuf.get();
    if (mGp.end) mGp.end = mGpBuf.get() + kGpCapacity;
    // The write pointer as writeGatherPipe moves it, n bytes at once: updateGatherFast only turns the
    // path on with it inside [base, end) of a FIFO of at least 64 bytes (or with no end), where one
    // write of up to 8 bytes wraps at most once, so wrapping the sum is the same.
    const u32 piBase = mPiFifoBase & 0x1FFFFFE0u;
    const u32 piEnd = mPiFifoEnd & 0x1FFFFFE0u;
    if (piBase || piEnd) {
        u32 wptr = (mPiFifoWptr & 0x1FFFFFFFu) + n;
        u32 wrapped = mPiFifoWptr & 0x20000000u;
        while (piEnd && wptr >= piEnd) wptr = piBase + (wptr - piEnd), wrapped = 0x20000000u;
        mPiFifoWptr = wrapped | wptr;
    }
}

void Mmio::updateGatherFast() {
    if (!mGpBuf) {
        mGpBuf = std::make_unique<u8[]>(kGpCapacity);
        mGp.cur = mGpBuf.get();
    }
    const u32 piBase = mPiFifoBase & 0x1FFFFFE0u;
    const u32 piEnd = mPiFifoEnd & 0x1FFFFFE0u;
    const u32 wptr = mPiFifoWptr & 0x1FFFFFFFu;
    const u32 cpBase = (((mCpFifoBase & 0xFFFF) << 16) | (mCpFifoBase >> 16)) & 0x1FFFFFE0u;
    const bool toGp = cpBase == 0 || piBase == 0 || cpBase == piBase;
    const bool ptrOk = piEnd == 0 || (piEnd > piBase && piEnd - piBase >= 64 && wptr >= piBase && wptr < piEnd);
    mGp.end = toGp && ptrOk ? mGpBuf.get() + kGpCapacity : nullptr;
}

void Mmio::writeGatherPipe(u32 value, u32 size) {
    flushGather();  // the fast path's bytes first, in order
    mRegionCount[kWGP]++;
    const u32 piBase = mPiFifoBase & 0x1FFFFFE0u;
    const u32 piEnd = mPiFifoEnd & 0x1FFFFFE0u;
    u32 wptr = mPiFifoWptr & 0x1FFFFFFFu;
    const u32 cpBase = (((mCpFifoBase & 0xFFFF) << 16) | (mCpFifoBase >> 16)) & 0x1FFFFFE0u;
    const bool toGp = cpBase == 0 || piBase == 0 || cpBase == piBase;
    u32 wrapped = mPiFifoWptr & 0x20000000u;
    if (toGp) {
        const u8 be[4] = {static_cast<u8>(value >> 24), static_cast<u8>(value >> 16), static_cast<u8>(value >> 8), static_cast<u8>(value)};
        mFifo.insert(mFifo.end(), be + 4 - size, be + 4);
        if (piBase || piEnd) {
            wptr += size;
            if (piEnd && wptr >= piEnd) {
                wptr = piBase + (wptr - piEnd);
                wrapped = 0x20000000u;
            }
        }
    } else {
        for (u32 i = size; i-- > 0;) {
            if (mem && mem->isMapped(0x80000000u | wptr, 1)) {
                mem->write8(0x80000000u | wptr, static_cast<u8>(value >> (i * 8)));
            }
            if (piBase || piEnd) {
                wptr++;
                if (piEnd && wptr >= piEnd) {
                    wptr = piBase;
                    wrapped = 0x20000000u;
                }
            }
        }
    }
    mPiFifoWptr = wrapped | wptr;
    updateGatherFast();
}

u32 Mmio::mmioRead(u32 addr, u32 size) {
    flushGather();
    if ((addr & 0xFF000000u) == 0xC8000000u) {
        return efbPeek ? efbPeek((addr >> 2) & 0x3FF, (addr >> 12) & 0x3FF, (addr >> 22) & 1) : 0u;
    }
    const u32 v = readReg(addr, size);
    note(addr, false, v);
    return v;
}

void Mmio::mmioWrite(u32 addr, u32 value, u32 size) {
    if ((addr & 0xFFFFF000u) == 0xCC008000u) {
        writeGatherPipe(value, size);
        return;
    }
    flushGather();
    if ((addr & 0xFF000000u) == 0xC8000000u) {
        if (efbPoke) efbPoke((addr >> 2) & 0x3FF, (addr >> 12) & 0x3FF, (addr >> 22) & 1, value);
        return;
    }
    note(addr, true, value);
    writeReg(addr, value, size);
    if (mGpBuf) updateGatherFast();  // the PI or CP FIFO may have moved
}

namespace {

// Registers are stored as aligned big-endian 32-bit words; 8/16-bit accesses select a lane.
u32 laneShift(u32 addr, u32 size) { return (4 - (addr & 3) - size) * 8; }
u32 laneMask(u32 size) { return size >= 4 ? 0xFFFFFFFFu : ((1u << (size * 8)) - 1); }
u32 mirror(u32 addr) { return (addr & 0xFF800000u) == 0xCD800000u ? (addr & ~0x00800000u) : addr; }

}  // namespace

u32 Mmio::viCause() const {
    // DI0..DI3: bit 31 status, bit 28 enable.
    for (u32 i = 0; i < 4; i++) {
        const auto it = mRegs.find(0xCC002030u + i * 4);
        if (it != mRegs.end() && (it->second & 0x90000000u) == 0x90000000u) {
            return PI_INT_VI;
        }
    }
    return 0;
}

// AICR: bit 0 PSTAT (playing), bit 1 AFR (1 = 48 kHz), bit 3 AIINT (w1c), bit 5 SCRESET.
u32 Mmio::aiSampleCount() const {
    if (!(mAiCr & 1) || !clock) {
        return mAiBase;
    }
    const u64 rate = (mAiCr & 2) ? 48000 : 32000;
    return mAiBase + static_cast<u32>((*clock - mAiStart) * rate / kCpuHz);
}

// PE_INTRCTRL: bit 0 token enable, bit 1 finish enable, bit 2 token status, bit 3 finish status.
u32 Mmio::peCause() const {
    return ((mPeCtrl & 5) == 5 ? PI_INT_PE_TOKEN : 0u) | ((mPeCtrl & 0xA) == 0xA ? PI_INT_PE_FINISH : 0u);
}

void Mmio::processGx() {
    if (!mGxWired) {
        mGxWired = true;
        mGx.mem = mem;
        mGx.log = log;
        mGx.onDrawDone = [this] { mPeCtrl |= 8; };
        mGx.onToken = [this](u16 token, bool irq) {
            std::lock_guard<std::mutex> g(mPeTokLock);
            if (irq) {
                if (mPeCtrl.load() & 4) {
                    // The guest has not acknowledged the last one yet. Bounded: if it never does (masked,
                    // reset) the oldest are dropped instead of building a burst of stale callbacks.
                    if (mPeTokQueue.size() >= kPeTokQueueMax) mPeTokQueue.pop_front();
                    mPeTokQueue.push_back(token);
                } else {
                    mPeToken = token;
                    mPeCtrl |= 4;
                }
            } else if (!(mPeCtrl.load() & 4) && mPeTokQueue.empty()) {
                mPeToken = token;
            } else {
                mPeTokPlain = token, mPeTokPlainNew = true;  // shown once the queued ones are done
            }
        };
    }
    flushGather();
    if (!mFifo.empty()) mGxBytes += mFifo.size(), mGxBatchCount++;
    if (!mGxAsync) {
        mGx.consume(mFifo);
        return;
    }
    if (mFifo.empty()) return;
    std::vector<u8> next;
    {
        prof::Scope ps(prof::GxWait);
        prof::Scope pc(prof::WaitSliceCap);
        std::unique_lock<std::mutex> l(mGxLock);
        mGxDone.wait(l, [this] { return mGxBatches.size() < 2 || mGxQueued < mGxAhead; });
        mGxQueued += mFifo.size();
        mGxBatches.push_back(std::move(mFifo));
        if (!mGxSpare.empty()) {
            next = std::move(mGxSpare.back());
            mGxSpare.pop_back();
        }
    }
    mGxWake.notify_one();
    next.clear();
    mFifo = std::move(next);
}

void Mmio::gxThreadMain() {
    for (;;) {
        std::vector<u8> batch;
        {
            std::unique_lock<std::mutex> l(mGxLock);
            mGxWake.wait(l, [this] { return mGxStop || !mGxBatches.empty(); });
            if (mGxBatches.empty()) return;  // stopping, and everything handed over is parsed
            batch = std::move(mGxBatches.front());
            mGxBatches.pop_front();
            mGxQueued -= batch.size();
            mGxBusy = true;
        }
        mGx.consume(batch);
        {
            std::lock_guard<std::mutex> g(mGxLock);
            mGxBusy = false;
            mGxSpare.push_back(std::move(batch));
        }
        mGxDone.notify_all();
    }
}

void Mmio::startGxThread() {
    if (mGxThread.joinable()) return;
    if (const char* e = std::getenv("G2C_GX_AHEAD")) mGxAhead = static_cast<std::size_t>(std::strtoull(e, nullptr, 10)) * 1024;
    processGx();  // wires the parser's callbacks and parses anything already written, on this thread
    mGxAsync = true;
    mGxThread = std::thread([this] { guardedThread("the GX command thread", [this] { gxThreadMain(); }); });
}

void Mmio::stopGxThread() {
    if (!mGxThread.joinable()) return;
    {
        std::lock_guard<std::mutex> g(mGxLock);
        mGxStop = true;
    }
    mGxWake.notify_all();
    mGxThread.join();
    mGxAsync = false;
}

void Mmio::syncGx() const {
    if (!mGxAsync) return;
    prof::Scope ps(prof::GxWait);
    prof::Scope pw(prof::WaitSync);
    std::unique_lock<std::mutex> l(mGxLock);
    mGxDone.wait(l, [this] { return mGxBatches.empty() && !mGxBusy; });
}

Mmio::~Mmio() { stopGxThread(); }

u32 Mmio::readWord(u32 w) const {
    if ((w & 0xFEFFFFF0u) == 0xCC006C00u) {  // AI at 0xCD006C00 (Wii) / 0xCC006C00
        switch (w & 0xF) {
        case 0x0: return mAiCr;
        case 0x8: return aiSampleCount();
        default: break;
        }
    }
    const auto stored = [&](u32 k) { const auto it = mRegs.find(k); return it == mRegs.end() ? 0u : it->second; };
    switch (w) {
    // GX progress: everything written before this read is parsed first.
    case 0xCC000000: syncGx(); return (0x000Cu << 16) | (stored(w) & 0xFFFF);        // CP SR: read/command idle
    // PE_INTRCTRL (0x100A): the status bits are write-only flags (the SDK's handlers read-modify-write
    // the register, so reading them back would acknowledge a pending finish from the token handler and
    // vice versa); only the enables read back. The status still drives the interrupt cause.
    case 0xCC001008: syncGx(); return (stored(w) & 0xFFFF0000u) | (mPeCtrl.load() & 3u);
    case 0xCC00100C: syncGx(); return (stored(w) & 0xFFFF0000u) | mPeToken.load();   // PE_TOKEN (0x100E)
    case 0xCC005004: return mDspMail.empty() ? 0u : mDspMail.front() | 0x80000000u;  // mail from the DSP (top bit: valid)
    case 0xCC005008: return (stored(w) & 0xFFFF0000u) | mDspCr;                      // DSP control/status (0x500A)
    case 0xCC003000: return piCause();          // PI INTSR
    case 0xCC003004: return mPiMask;            // PI INTMR
    case 0xCC00302C: return 0x46500000 | 0x2;   // PI flipper revision (Hollywood)
    case 0xCC00202C: return ((mViLine + 1) << 16) | 1u;  // VI VCT/HCT (1-based)
    case 0xCD000000: return mPpcMsg;
    case 0xCD000004: return mPpcCtrl;
    case 0xCD000008: return mArmMsg;
    case 0xCD000030: return mHwIrqFlag;
    case 0xCD000034: return mHwIrqMask;
    case 0xCD000214: return 0x00000000;         // Hollywood revision checks
    default: break;
    }
    const auto it = mRegs.find(w);
    return it == mRegs.end() ? 0u : it->second;
}

u32 Mmio::readReg(u32 addr, u32 size) {
    const u32 a = mirror(addr);
    const u32 v = (readWord(a & ~3u) >> laneShift(a, size)) & laneMask(size);
    // Reading the low half of the mailbox takes the mail.
    if ((a == 0xCC005006 || (a == 0xCC005004 && size == 4)) && !mDspMail.empty()) {
        mDspMail.pop_front();
        if (!mDspMail.empty()) mDspCr |= kDspIntDsp;  // the next mail interrupts in turn
    }
    return v;
}

void Mmio::writeReg(u32 addr, u32 value, u32 size) {
    const u32 a = mirror(addr);
    const u32 w = a & ~3u;
    const u32 shift = laneShift(a, size);
    const u32 mask = laneMask(size) << shift;
    const u32 bits = (value << shift) & mask;            // the bits this access wrote
    const u32 merged = (readWord(w) & ~mask) | bits;     // the full word after the write
    // EXI (Wii maps it at 0xCD006800; the GameCube location 0xCC006800 is accepted too):
    // three channels of {CSR, MAR, LENGTH, CR, DATA}. Transfers complete instantly.
    const u32 exiBase = (w & 0xFFFFFF00u) == 0xCD006800u ? 0xCD006800u : (w & 0xFFFFFF00u) == 0xCC006800u ? 0xCC006800u : 0;
    if (exiBase && w < exiBase + 0x3C) {
        const u32 off = w - exiBase;
        const u32 ch = off / 0x14;
        const u32 reg = off % 0x14;
        if (reg == 0x00) {  // CSR: write-1-to-clear interrupt status bits (1=EXIINT, 3=TCINT, 11=EXTINT)
            constexpr u32 kStatus = (1u << 1) | (1u << 3) | (1u << 11);
            mRegs[w] = (mRegs[w] & kStatus & ~bits) | (merged & ~kStatus);
            return;
        }
        if (reg == 0x0C && (merged & 1)) {  // CR.TSTART
            const u32 csrA = exiBase + ch * 0x14;
            const bool dma = (merged & 2) != 0;
            const u32 rw = (merged >> 2) & 3;  // 0 read, 1 write
            if (dma && rw == 0 && mem) {
                const u32 mar = mRegs[csrA + 4] & 0x03FFFFE0u;
                const u32 len = mRegs[csrA + 8] & 0x03FFFFE0u;
                if (len && mem->isMapped(0x80000000u | mar, len)) {
                    mem->fill(0x80000000u | mar, 0, len);
                }
            }
            if (!dma && rw == 0) {
                mRegs[csrA + 0x10] = 0;  // immediate read: no device answers
            }
            mRegs[w] = merged & ~1u;               // transfer done
            mRegs[csrA] |= 1u << 3;                // TCINT
            if (mRegs[csrA] & (1u << 2)) {         // TCINTMASK
                mPiCause |= PI_INT_EXI;
            }
            return;
        }
        mRegs[w] = merged;
        return;
    }
    if ((w & 0xFEFFFFF0u) == 0xCC006C00u && (w & 0xF) == 0) {  // AICR
        const u32 now = aiSampleCount();
        const u64 t = clock ? *clock : 0;
        mAiCr = (merged & ~0x28u) | (mAiCr & 0x8u & ~bits);
        mAiBase = (merged & 0x20u) ? 0 : now;  // SCRESET clears the counter
        mAiStart = t;
        return;
    }
    if (w == 0xCC005008 && (mask & 0xFFFF)) {  // the interrupt status bits are write-one-to-clear
        const u16 status = kDspIntAi | kDspIntAram | kDspIntDsp;
        mDspCr = static_cast<u16>((merged & ~status & 0xFFFF) | (mDspCr & status & ~bits));
        mRegs[w] = merged & 0xFFFF0000u;
        return;
    }
    if (w == 0xCC005034 && (mask & 0xFFFF)) {  // audio DMA control (0x5036)
        mRegs[w] = merged;
        aiDmaControl(merged & 0xFFFF);
        return;
    }
    if (w == 0xCC001008 && (mask & 0xFFFF)) {
        u16 cur = mPeCtrl.load();
        std::lock_guard<std::mutex> g(mPeTokLock);
        while (!mPeCtrl.compare_exchange_weak(cur, static_cast<u16>((merged & 3) | (cur & 0xC & ~(bits & 0xC))))) {
        }
        if ((bits & 0xF) == 0xF) mPeTokQueue.clear();  // __GXPEInit: a fresh start drops stale tokens
        if (!(mPeCtrl.load() & 4) && !mPeTokQueue.empty()) {  // acknowledged: raise the next queued token
            mPeToken = mPeTokQueue.front();
            mPeTokQueue.pop_front();
            mPeCtrl |= 4;
        } else if (mPeTokQueue.empty() && mPeTokPlainNew && !(mPeCtrl.load() & 4)) {
            mPeToken = mPeTokPlain;
            mPeTokPlainNew = false;
        }
        mRegs[w] = merged & 0xFFFF0000u;
        return;
    }
    switch (w) {
    case 0xCC003000: mPiCause &= ~bits; return;    // PI INTSR: writing 1s acknowledges latched causes
    case 0xCC003004: mPiMask = merged; return;
    case 0xCD000000: mPpcMsg = merged; return;
    case 0xCD000004: ipcControl(bits >> 0); return;
    case 0xCD000008: mArmMsg = merged; return;
    case 0xCD000030: mHwIrqFlag &= ~bits; updateIpcIrq(); return;  // write-1-to-clear, re-asserted while pending
    case 0xCD000034: mHwIrqMask = merged; return;
    default: break;
    }
    // Everything else (VI DI0..3 included: writing status bit 31 as 0 acknowledges) is plain storage.
    mRegs[w] = merged;
}

// PPCCTRL bits: X1 (PPC sends), Y2 (ARM acked), Y1 (ARM replied), X2 (PPC read reply),
// IY1/IY2 (interrupt enables for Y1/Y2). Y1/Y2 are cleared by writing 1.
void Mmio::ipcControl(u32 value) {
    constexpr u32 X1 = 1, Y2 = 2, Y1 = 4, IY2 = 0x20;
    mPpcCtrl = (mPpcCtrl & (Y1 | Y2) & ~value) | (value & (0x10 | IY2));
    if (value & X1) {
        // IOS accepts the request at once (Y2) and replies when the work is done.
        const s64 delay = ipcExecute ? ipcExecute(mPpcMsg) : 0;
        mPpcCtrl |= Y2;
        if (mPpcCtrl & IY2) {
            mHwIrqFlag |= 1u << 30;
        }
        if (delay >= 0) {
            mReplies.push_back({(clock ? *clock : 0) + static_cast<u64>(delay), mPpcMsg});
        }
    }
    postIpcReplies();
    updateIpcIrq();
}

// The Broadway IPC interrupt stays asserted while an enabled Y1/Y2 condition is pending.
void Mmio::updateIpcIrq() {
    if (((mPpcCtrl & 4) && (mPpcCtrl & 0x10)) || ((mPpcCtrl & 2) && (mPpcCtrl & 0x20))) {
        mHwIrqFlag |= 1u << 30;
    }
}

// One reply at a time through ARMMSG: the next is posted once the PPC has acked Y1.
void Mmio::postIpcReplies() {
    constexpr u32 Y1 = 4, IY1 = 0x10;
    if ((mPpcCtrl & Y1) || mReplies.empty()) {
        return;
    }
    const u64 now = clock ? *clock : 0;
    std::size_t best = mReplies.size();
    for (std::size_t i = 0; i < mReplies.size(); i++) {
        if (mReplies[i].due <= now && (best == mReplies.size() || mReplies[i].due < mReplies[best].due)) {
            best = i;
        }
    }
    if (best == mReplies.size()) {
        return;
    }
    mArmMsg = mReplies[best].addr;
    mReplies.erase(mReplies.begin() + static_cast<std::ptrdiff_t>(best));
    mPpcCtrl |= Y1;
    if (mPpcCtrl & IY1) {
        mHwIrqFlag |= 1u << 30;
    }
}

std::string Mmio::ipcState() const {
    char b[160];
    std::snprintf(b, sizeof(b), "IPC ctrl %02X armmsg %08X irqflag %08X mask %08X picause %08X pimask %08X, %zu replies pending", mPpcCtrl, mArmMsg,
                  mHwIrqFlag, mHwIrqMask, piCause(), mPiMask, mReplies.size());
    std::string s = b;
    for (const auto& r : mReplies) {
        std::snprintf(b, sizeof(b), " [%08X due %+lld]", r.addr, static_cast<long long>(r.due) - static_cast<long long>(clock ? *clock : 0));
        s += b;
    }
    return s;
}

u32 Mmio::dspCause() const {
    return ((mDspCr & kDspIntAi) && (mDspCr & kDspMaskAi)) || ((mDspCr & kDspIntDsp) && (mDspCr & kDspMaskDsp)) ? PI_INT_DSP : 0u;
}

void Mmio::aiDmaControl(u32 control) {
    const bool on = (control & 0x8000) != 0;
    if (on && !mAiDmaOn) {
        mAiDmaOn = true;
        aiDmaFinished();  // latches the first block; nothing has played yet
        mDspCr &= ~kDspIntAi;
    } else if (!on) {
        mAiDmaOn = false;
    }
}

// The block in progress ended: hand it to the host, start the block the registers now describe,
// and raise the interrupt that asks the game for the one after.
void Mmio::aiDmaFinished() {
    if (mAiDmaBytes && audioOut && mem && mem->isMapped(mAiDmaAddr, mAiDmaBytes)) {
        audioOut(mem->translate(mAiDmaAddr), mAiDmaBytes);
    }
    const auto reg = [&](u32 k) { const auto it = mRegs.find(k); return it == mRegs.end() ? 0u : it->second; };
    const u32 start = reg(0xCC005030);
    mAiDmaAddr = ((((start >> 16) & 0x1FFF) << 16) | (start & 0xFFE0)) | 0x80000000u;
    mAiDmaBytes = (reg(0xCC005034) & 0x7FFF) * 32;
    mAiDmaLeft += std::max<s64>(1, static_cast<s64>(u64(mAiDmaBytes) / 4 * kCpuHz / kAiSamplesPerSecond));
    mDspCr |= kDspIntAi;
}

void Mmio::dspStartFrame(u32 subframes) {
    mDspSubframes = subframes;
    mDspNext = 0;
    mDspLeft = kDspSubframeCycles;
}

void Mmio::tickAudio(u64 cycles) {
    if (mAiDmaOn) {
        mAiDmaLeft -= static_cast<s64>(cycles);
        while (mAiDmaOn && mAiDmaLeft <= 0) aiDmaFinished();
    }
    if (mDspNext < mDspSubframes) {
        mDspLeft -= static_cast<s64>(cycles);
        while (mDspNext < mDspSubframes && mDspLeft <= 0) {
            if (dspSubframe) dspSubframe(mDspNext);
            mDspNext++;
            mDspLeft += kDspSubframeCycles;
            mDspMail.push_back(0xF355FF00u);  // subframe done
            mDspCr |= kDspIntDsp;
        }
    }
}

u64 Mmio::cyclesUntilNextEvent(u64 unticked) const {
    const u64 at = mViCycle + unticked;
    u64 next = at >= kCyclesPerFrame ? 0 : kCyclesPerFrame - at;
    if (mAiDmaOn) next = std::min<u64>(next, mAiDmaLeft > static_cast<s64>(unticked) ? mAiDmaLeft - unticked : 0);
    if (mDspNext < mDspSubframes) next = std::min<u64>(next, mDspLeft > static_cast<s64>(unticked) ? mDspLeft - unticked : 0);
    const u64 now = clock ? *clock : 0;
    for (const auto& r : mReplies) {
        next = std::min(next, r.due > now ? r.due - now : 0);
    }
    return next;
}

void Mmio::tick(u64 cycles) {
    postIpcReplies();
    tickAudio(cycles);
    mViCycle += cycles;
    while (mViCycle >= kCyclesPerFrame) {
        mViCycle -= kCyclesPerFrame;
        mViFrames++;
        // Retrace: latch the status bit of each enabled display interrupt (DI0..DI3).
        for (u32 i = 0; i < 4; i++) {
            u32& di = mRegs[0xCC002030u + i * 4];
            if (di & 0x10000000u) {
                di |= 0x80000000u;
            }
        }
    }
    mViLine = static_cast<u32>(mViCycle * kLinesPerFrame / kCyclesPerFrame);
}

}  // namespace g2c
