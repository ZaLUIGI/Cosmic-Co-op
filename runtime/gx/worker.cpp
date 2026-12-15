#include <chrono>
#include "worker.hpp"

#include "profile.hpp"
#include "critical.hpp"

#include <cstdlib>
#include <cstring>
#include <string>
#include <xmmintrin.h>

namespace g2c {

namespace {

constexpr std::size_t kChunkWords = 1u << 18;  // 1 MiB
constexpr int kMaxFramesQueued = 2;            // recorded XFB copies the worker may be behind by
// Chunks kept for reuse. A busy frame records tens of MiB and two frames may be queued, so a small
// pool would allocate and free chunks every frame.
constexpr std::size_t kMaxFreeChunks = 128;
constexpr u32 kVertexWords = sizeof(GxVertex) / 4;
static_assert(sizeof(GxVertex) % 4 == 0 && alignof(GxVertex) <= alignof(u32), "vertices live in the word stream");

bool isXfbCopy(u32 ctl) { return (ctl >> 14) & 1; }
bool isTriangles(GxPrim p) { return p != GxPrim::Lines && p != GxPrim::LineStrip && p != GxPrim::Points; }

}  // namespace

GxWorker::GxWorker(GxRenderer& target) : mTarget(target), mCurrent(newChunk()) {
    // G2C_GX_RUNS=0: hand every draw over on its own (for comparisons).
    if (const char* e = std::getenv("G2C_GX_RUNS")) mBatching = std::string(e) != "0";
    mThread = std::thread([this] { guardedThread("the GX worker thread", [this] { run(); }); });
}

std::unique_ptr<GxWorker::Chunk> GxWorker::newChunk() {
    auto c = std::make_unique<Chunk>();
    c->words.reset(new u32[kChunkWords]);
    c->size = kChunkWords;
    return c;
}

GxWorker::~GxWorker() {
    drain();
    {
        std::lock_guard<std::mutex> g(mLock);
        mStop = true;
    }
    mWake.notify_all();
    mThread.join();
}

void GxWorker::closeDraw() {
    if (mOpenDraw == kNoDraw) return;
    if (mOpenRunCount > 1) {
        // beginDraw() kept room for the run list behind the vertices.
        u32* const w = mCurrent->words.get();
        w[mOpenDraw] = OpDrawRuns, w[mOpenDraw + 1] = mOpenRunCount;
        std::memcpy(w + mCurrent->used, mOpenRuns, mOpenRunCount * 4);
        mCurrent->used += mOpenRunCount;
    }
    mOpenDraw = kNoDraw;
}

u32* GxWorker::room(std::size_t words) {
    closeDraw();
    if (mCurrent->used + words > kChunkWords && mCurrent->used) submit();
    Chunk& c = *mCurrent;
    if (c.used + words > c.size) {
        std::unique_ptr<u32[]> larger(new u32[c.used + words]);
        std::memcpy(larger.get(), c.words.get(), c.used * 4);
        c.words = std::move(larger);
        c.size = c.used + words;
    }
    return c.words.get() + c.used;
}

u32* GxWorker::put(std::size_t words) {
    u32* const p = room(words);
    mCurrent->used += words;
    return p;
}

void GxWorker::submit() {
    closeDraw();
    if (!mCurrent->used) return;
    std::unique_ptr<Chunk> next;
    {
        std::lock_guard<std::mutex> g(mLock);
        mQueue.push_back(std::move(mCurrent));
        if (!mFree.empty()) {
            next = std::move(mFree.back());
            mFree.pop_back();
        }
    }
    mWake.notify_one();
    if (!next) next = newChunk();
    next->used = 0;
    next->refVerts = 0;
    mCurrent = std::move(next);
}

void GxWorker::drain() {
    submit();
    prof::Scope ps(prof::GxWait);
    prof::Scope pw(prof::WaitSync);
    std::unique_lock<std::mutex> l(mLock);
    mDone.wait(l, [this] { return mQueue.empty() && !mBusy; });
}

void GxWorker::cpWritten(u32 reg, u32 value) {
    u32* const p = put(3);
    p[0] = OpCp, p[1] = reg, p[2] = value;
}

void GxWorker::xfWritten(u32 addr, u32 count, const u32* values) {
    u32* const p = put(3 + count);
    p[0] = OpXf, p[1] = addr, p[2] = count;
    std::memcpy(p + 3, values, count * 4);
}

void GxWorker::tmemWritten(u32 addr, const u8* data, u32 size) {
    const u32 words = (size + 3) / 4;
    u32* const p = put(3 + words);
    p[0] = OpTmem, p[1] = addr, p[2] = size;
    std::memcpy(p + 3, data, size);
}

void GxWorker::bpWritten(const GxState& st, u32 reg) {
    {
        u32* const p = put(3);
        p[0] = OpBp, p[1] = reg, p[2] = st.bp[reg];
    }
    if (reg == 0x52 && isXfbCopy(st.bp[0x52])) {
        submit();
        prof::Scope ps(prof::GxWait);
        prof::Scope pf(prof::WaitFrames);
        std::unique_lock<std::mutex> l(mLock);
        mFramesQueued++;
        mDone.wait(l, [this] { return mFramesQueued < kMaxFramesQueued; });
    }
}

// The vertices of the next draw go right after its three header words, or, when it directly follows
// another triangle draw, right after that draw's vertices (one more run of the same batch).
GxVertex* GxWorker::beginDraw(GxPrim prim, u32 count) {
    Chunk& c = *mCurrent;
    const std::size_t words = std::size_t(count) * kVertexWords;
    if (mOpenDraw != kNoDraw && isTriangles(prim) && mOpenRunCount < kMaxRuns && count < (1u << 24) &&
        c.used + words + mOpenRunCount + 1 <= c.size) {
        mAppending = true;
        return reinterpret_cast<GxVertex*>(c.words.get() + c.used);
    }
    mAppending = false;
    return reinterpret_cast<GxVertex*>(room(3 + words) + 3);
}

void GxWorker::draw(const GxState&, GxPrim prim, GxVertices verts) {
    const u32 count = static_cast<u32>(verts.size());
    if (mAppending && static_cast<const void*>(mCurrent->words.get() + mCurrent->used) == static_cast<const void*>(verts.data())) {
        mAppending = false;
        mOpenRuns[mOpenRunCount++] = (static_cast<u32>(prim) << 24) | count;
        mCurrent->words[mOpenDraw + 2] += count;
        mCurrent->used += std::size_t(count) * kVertexWords;
        return;
    }
    mAppending = false;
    const std::size_t words = 3 + verts.size() * kVertexWords;
    u32* const p = room(words);  // where beginDraw() put them, when the caller used it
    p[0] = OpDraw, p[1] = static_cast<u32>(prim), p[2] = count;
    if (static_cast<const void*>(p + 3) != static_cast<const void*>(verts.data())) std::memcpy(p + 3, verts.data(), verts.size_bytes());
    if (mBatching && isTriangles(prim) && count < (1u << 24)) {
        mOpenDraw = static_cast<std::size_t>(p - mCurrent->words.get());
        mOpenRuns[0] = (static_cast<u32>(prim) << 24) | count;
        mOpenRunCount = 1;
    }
    mCurrent->used += words;
}

void GxWorker::drawBlock(const GxState&, const std::shared_ptr<const GxVtxBlock>& b) {
    u32* const p = put(2);  // may start a new chunk: the reference goes with the record
    p[0] = OpDrawBlock, p[1] = static_cast<u32>(mCurrent->refs.size());
    mCurrent->refs.push_back(b);
    // Handed over as often as a chunk of vertices would be, so rendering keeps up with parsing.
    mCurrent->refVerts += b->count;
    if (mCurrent->refVerts >= kChunkWords / kVertexWords) submit();
}

// Mirrors GxFifo's state updates, so the version counters advance identically.
void GxWorker::replay(const Chunk& chunk) {
    const u32* p = chunk.words.get();
    const u32* const end = p + chunk.used;
    GxState& st = mState;
    while (p < end) {
        switch (*p) {
        case OpCp:
            st.cp[p[1]] = p[2];
            p += 3;
            break;
        case OpXf: {
            const u32 count = p[2];
            for (u32 i = 0; i < count; i++) {
                const u32 addr = p[1] + i, value = p[3 + i];
                if (addr < 0x1000) {
                    if (st.xfMem[addr] != value) {
                        st.xfVersion++;
                        if (addr >= 0x600 && addr < 0x680) st.xfRegsVersion++;
                    }
                    st.xfMem[addr] = value;
                } else if (addr < 0x1100) {
                    if (st.xfReg[addr - 0x1000] != value) st.xfVersion++, st.xfRegsVersion++;
                    st.xfReg[addr - 0x1000] = value;
                }
            }
            p += 3 + count;
            break;
        }
        case OpBp: {
            const u32 reg = p[1], value = p[2];
            if (value != st.bp[reg] || reg == 0x64 || reg == 0x65) st.bpVersion++;
            st.bp[reg] = value;
            mTarget.bpWritten(st, reg);
            if (reg == 0x52 && isXfbCopy(value)) {
                {
                    std::lock_guard<std::mutex> g(mLock);
                    mFramesQueued--;
                }
                mDone.notify_all();
            }
            p += 3;
            break;
        }
        case OpTmem: {
            const u32 addr = p[1], size = p[2];
            std::memcpy(st.tmem.data() + addr, p + 3, size);
            p += 3 + (size + 3) / 4;
            break;
        }
        case OpDrawBlock: {
            const std::shared_ptr<const GxVtxBlock>& b = chunk.refs[p[1]];
            if (mBatching) {
                mTarget.drawBlock(st, b);
            } else {
                GxVertices verts = b->verts();
                for (const u32 run : b->runs) {
                    mTarget.draw(st, static_cast<GxPrim>(run >> 24), verts.first(run & 0xFFFFFF));
                    verts = verts.subspan(run & 0xFFFFFF);
                }
            }
            p += 2;
            break;
        }
        default: {  // OpDraw, OpDrawRuns
            const u32 count = p[2];
            // The parser wrote what follows on another core: start fetching the next kilobyte (the
            // next draw, usually) so it arrives while this one is processed.
            if (const u32* next = p + 3 + count * kVertexWords; next < end) {
                for (u32 k = 0; k < 1024; k += 64) _mm_prefetch(reinterpret_cast<const char*>(next) + k, _MM_HINT_T0);
            }
            if (p[0] == OpDrawRuns) {
                const u32 runs = p[1];
                mTarget.drawRuns(st, p + 3 + count * kVertexWords, runs, GxVertices(reinterpret_cast<const GxVertex*>(p + 3), count));
                p += 3 + count * kVertexWords + runs;
            } else {
                mTarget.draw(st, static_cast<GxPrim>(p[1]), GxVertices(reinterpret_cast<const GxVertex*>(p + 3), count));
                p += 3 + count * kVertexWords;
            }
            break;
        }
        }
    }
}

void GxWorker::run() {
    // This thread only runs renderer code: treat denormals as zero (they cost ~150 cycles each).
    _mm_setcsr(_mm_getcsr() | 0x8040);
    for (;;) {
        std::unique_ptr<Chunk> chunk;
        {
            std::unique_lock<std::mutex> l(mLock);
            mBusy = false;
            mDone.notify_all();
            // A picture only reaches the window once it is collected from the GPU; waiting for the
            // next batch of work to do that would deliver a frame's pictures all at once.
            const auto hasWork = [this] { return mStop || !mQueue.empty(); };
            while (!hasWork()) {
                l.unlock();
                const bool more = mTarget.pollPictures();
                l.lock();
                if (hasWork()) break;
                if (more) mWake.wait_for(l, std::chrono::milliseconds(1), hasWork);
                else mWake.wait(l, hasWork);
            }
            if (mQueue.empty()) return;  // stopping
            chunk = std::move(mQueue.front());
            mQueue.pop_front();
            mBusy = true;
        }
        {
            prof::Scope ps(prof::GxWorker);
            replay(*chunk);
        }
        chunk->refs.clear();  // a block lives while the parser's cache or a queued chunk needs it
        std::lock_guard<std::mutex> g(mLock);
        if (mFree.size() < kMaxFreeChunks) mFree.push_back(std::move(chunk));
    }
}

}  // namespace g2c
