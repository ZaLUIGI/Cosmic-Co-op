#pragma once

// GX command processor front end: parses the command stream the game writes through the
// write-gather pipe (and the display lists it calls), maintains CP/XF/BP state, decodes
// vertices and hands primitives to a renderer backend.

#include "memory.hpp"
#include "state.hpp"

#include <cstdint>
#include <functional>
#include <string>
#include <vector>

namespace g2c {

// Backend interface: the software reference rasterizer now, SDL_GPU later.
class GxRenderer {
public:
    // Called while the render thread is idle: true while finished pictures may still be on their way.
    virtual bool pollPictures() { return false; }
    virtual ~GxRenderer() = default;
    virtual void draw(const GxState& st, GxPrim prim, GxVertices verts) = 0;
    // Back-to-back draws with no state change between them: run k is `runs[k] & 0xFFFFFF` vertices
    // of primitive `runs[k] >> 24`, one after the other in `verts`. Same result as one draw() each.
    virtual void drawRuns(const GxState& st, const u32* runs, u32 count, GxVertices verts) {
        for (u32 k = 0; k < count; k++) {
            const u32 n = runs[k] & 0xFFFFFF;
            draw(st, static_cast<GxPrim>(runs[k] >> 24), verts.first(n));
            verts = verts.subspan(n);
        }
    }
    // Optional: storage for the `count` vertices of the draw that follows, so they are decoded in
    // place instead of being copied in draw(). Null lets the caller use its own.
    virtual GxVertex* beginDraw(GxPrim prim, u32 count) {
        (void)prim, (void)count;
        return nullptr;
    }
    // Called after every BP write (EFB copies/clears happen on BP 0x52).
    virtual void bpWritten(const GxState& st, u32 reg) = 0;
};

// Receives the state changes a renderer's draw and BP notifications don't carry (GxWorker).
class GxStateSink {
public:
    virtual ~GxStateSink() = default;
    virtual void cpWritten(u32 reg, u32 value) = 0;
    virtual void xfWritten(u32 addr, u32 count, const u32* values) = 0;
    virtual void tmemWritten(u32 addr, const u8* data, u32 size) = 0;
    virtual void endBatch() = 0;  // everything parsed so far may be handed over
};

class GxFifo {
public:
    // Parses every complete command in `bytes`, keeping an incomplete tail for next time.
    void consume(std::vector<u8>& bytes);

    // Pixel-engine events raised by BP writes.
    std::function<void()> onDrawDone;          // BP 0x45 (PE_DONE)
    std::function<void(u16, bool)> onToken;    // BP 0x47 (no interrupt) / 0x48 (interrupt)
    std::function<void(const std::string&)> log;

    WiiMemory* mem = nullptr;
    GxRenderer* renderer = nullptr;
    GxStateSink* sink = nullptr;
    GxState st;

    // Statistics for the launcher and tests.
    u64 drawCalls = 0;
    u64 vertices = 0;
    u64 displayLists = 0;
    u64 badOpcodes = 0;

private:
    // Returns the length of the command at p (0 if it needs more bytes than `avail`).
    u32 commandLength(const u8* p, u32 avail) const;
    void execute(const u8* p, u32 len, int depth);
    void runDisplayList(u32 addr, u32 size, int depth);
    void writeBp(u32 value);
    void writeXf(u32 addr, u32 value);
    void notifyXf(u32 addr, u32 count);
    void loadIndexed(u32 array, u32 value);
    // How the vertices of one VAT are laid out in the stream under the current VCD: one column per
    // attribute present. Built on first use, dropped when a VCD or VAT register is written.
    struct VtxColumn {
        u8 kind, type, fmt, n, slot, array;  // type: 1 direct, 2 8-bit index, 3 16-bit index
        u16 offset, len;                     // byte offset in the vertex; bytes read from the source
        f32 scale;
    };
    struct VtxPlan {
        u32 stride = 0, numCols = 0;
        bool hasNormal = false, hasColor[2] = {false, false};
        VtxColumn cols[21];
    };
    const VtxPlan& plan(u32 vat) const;
    u32 vertexSize(u32 vat) const { return plan(vat).stride; }
    void decodeVertices(const u8* p, u32 count, u32 vat, GxVertex* out) const;
    mutable VtxPlan mPlan[8];
    mutable u32 mPlanValid = 0;  // bit per VAT
    // Host location of each CP array, looked up on first use after its base register is written.
    mutable const u8* mArrayHost[16] = {};
    mutable u32 mArrayAvail[16] = {};
    mutable u32 mArrayValid = 0;  // bit per array

    std::vector<u8> mPending;
    bool mDesyncLogged = false;
    // Last commands (first bytes only), formatted when something goes wrong.
    struct HistoryEntry {
        u8 bytes[7] = {};
        u32 length = 0;
    };
    std::vector<HistoryEntry> mHistory = std::vector<HistoryEntry>(12);
    std::string historyLine(std::size_t i) const;
    std::size_t mHistoryPos = 0;
    std::vector<GxVertex> mVerts;
};

}  // namespace g2c
