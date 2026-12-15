#pragma once

// Second half of the GX pipeline on its own thread.
//
// The guest thread keeps doing everything the guest can observe: it parses the FIFO, follows
// display lists, resolves CP/XF arrays and decodes vertices out of guest memory, and answers
// draw-done and PE tokens, so the guest's timeline is exactly the same as without this class.
// It records the result as a compact stream (register writes, decoded draws; vertices are decoded
// straight into it and drawn from it, never copied), and the worker
// replays that stream on its own copy of the GX state, driving the real renderer. The worker may
// trail by up to about one frame; the guest waits only when it gets further ahead than that, and
// before CPU access to the EFB.

#include "fifo.hpp"

#include <atomic>
#include <condition_variable>
#include <deque>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>

namespace g2c {

class GxWorker final : public GxRenderer, public GxStateSink {
public:
    explicit GxWorker(GxRenderer& target);
    ~GxWorker() override;

    // Guest-thread side (GxRenderer / GxStateSink).
    GxVertex* beginDraw(GxPrim prim, u32 count) override;
    void draw(const GxState& st, GxPrim prim, GxVertices verts) override;
    void drawBlock(const GxState& st, const std::shared_ptr<const GxVtxBlock>& b) override;
    void bpWritten(const GxState& st, u32 reg) override;
    void cpWritten(u32 reg, u32 value) override;
    void xfWritten(u32 addr, u32 count, const u32* values) override;
    void tmemWritten(u32 addr, const u8* data, u32 size) override;
    void endBatch() override { submit(); }

    // Waits until everything recorded so far has been rendered.
    void drain();

private:
    struct Chunk {
        std::unique_ptr<u32[]> words;  // storage, not cleared; only grows for a draw larger than a whole chunk
        std::size_t size = 0, used = 0;
        std::vector<std::shared_ptr<const GxVtxBlock>> refs;  // the blocks its OpDrawBlock records draw
        std::size_t refVerts = 0;                             // and their vertices
    };
    // OpDraw: prim, count, vertices. OpDrawRuns: run count, vertex count, vertices, then the runs.
    // OpDrawBlock: its index in refs.
    enum Op : u32 { OpCp, OpXf, OpBp, OpTmem, OpDraw, OpDrawRuns, OpDrawBlock };
    static constexpr u32 kMaxRuns = 256;

    static std::unique_ptr<Chunk> newChunk();
    u32* room(std::size_t words);  // space at the end of the current chunk, not yet taken
    u32* put(std::size_t words);   // the same, taken
    void submit();
    void closeDraw();  // ends the open batch: anything else recorded comes after it
    void run();
    void replay(const Chunk& c);

    GxRenderer& mTarget;
    GxState mState;  // the worker's copy of the GX state

    std::unique_ptr<Chunk> mCurrent;  // being recorded by the guest thread
    // The last draw recorded, while nothing has followed it: the next triangle draw is appended to
    // it as one more run. Its header is at mOpenDraw in mCurrent (kNoDraw when there is none).
    static constexpr std::size_t kNoDraw = ~std::size_t(0);
    std::size_t mOpenDraw = kNoDraw;
    u32 mOpenRuns[kMaxRuns];
    u32 mOpenRunCount = 0;
    bool mAppending = false;  // beginDraw() put the next draw's vertices at the end of the open one
    bool mBatching = true;

    std::mutex mLock;
    std::condition_variable mWake, mDone;
    std::deque<std::unique_ptr<Chunk>> mQueue, mFree;
    bool mBusy = false, mStop = false;
    int mFramesQueued = 0;  // XFB copies recorded but not rendered yet
    std::thread mThread;
};

}  // namespace g2c
