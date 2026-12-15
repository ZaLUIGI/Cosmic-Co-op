#pragma once

// GX command processor front end: parses the command stream the game writes through the
// write-gather pipe (and the display lists it calls), maintains CP/XF/BP state, decodes
// vertices and hands primitives to a renderer backend.

#include "memory.hpp"
#include "state.hpp"

#include <cstdint>
#include <cstdlib>
#include <functional>
#include <string>
#include <type_traits>
#include <unordered_map>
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
    // A display list's primitive sequence, decoded once by the vertex cache: the same as drawRuns on
    // its runs and vertices. A renderer may keep what it derives from them, by the block's id.
    virtual void drawBlock(const GxState& st, const std::shared_ptr<const GxVtxBlock>& b) {
        drawRuns(st, b->runs.data(), static_cast<u32>(b->runs.size()), b->verts());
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

    // The vertex cache (docs/DEVELOPMENT.md): what it did, for the G2C_GUI_STATS line. A "sequence"
    // is a run of primitive commands in a display list.
    struct VtxCacheStats {
        u64 sequences = 0, hits = 0, hitVerts = 0, misses = 0, missVerts = 0, notKept = 0, immediateVerts = 0, hashedBytes = 0, mismatches = 0;
    } vtxStats;
    std::size_t vtxCacheBytes() const { return mSeqBytes; }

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
        u16 arrayMask = 0;  // arrays the indexed columns read
        bool hasNormal = false, hasColor[2] = {false, false};
        VtxColumn cols[21];
    };
    const VtxPlan& plan(u32 vat) const;
    u32 vertexSize(u32 vat) const { return plan(vat).stride; }
    void decodeVertices(const u8* p, u32 count, u32 vat, GxVertex* out) const;
    // The host bytes of CP array `a` and how many are mapped.
    const u8* arrayHost(u32 a, u32& avail) const;

    // The vertex cache: display-list primitive sequences keyed by everything their decoded vertices
    // depend on besides the array contents, which are checked by hash at every use.
    static constexpr u32 kMaxSeqRuns = 256;  // as many as the worker batches
    struct Sequence {
        u32 runs[kMaxSeqRuns];  // prim << 24 | vertices, as GxRenderer::drawRuns takes them
        u32 nRuns = 0, primitives = 0, verts = 0;
        u8 vatMask = 0;
        bool cacheable = true;  // no lines or points
    };
    struct SeqKey {
        u64 streamHash;  // of the sequence's bytes (opcodes, counts, stream data)
        u32 streamLen;
        u16 vatMask, arrayMask;
        u32 vcd[2], matIdx[2];   // CP 0x50, 0x60; 0x30, 0x40 (default matrix indices)
        u32 vat[8][3];           // CP 0x70+v, 0x80+v, 0x90+v of each VAT used
        u32 base[12], stride[12];  // CP 0xA0+a, 0xB0+a of each array an indexed column reads
        bool operator==(const SeqKey&) const = default;
    };
    static_assert(std::has_unique_object_representations_v<SeqKey>, "hashed as bytes: no padding");
    struct ArraySpan {
        u32 lo, hi;  // bytes [lo, hi) after the array's base, as last decoded
        u64 hash;
        u8 array;
    };
    struct SeqEntry {
        SeqKey key;
        std::shared_ptr<const GxVtxBlock> block;  // null while skipped (and always with G2C_VTXCACHE=stats)
        ArraySpan spans[12];
        u8 nSpans = 0;
        bool kept = false;   // false while skipped
        u32 failStreak = 0;  // checks failed in a row (contents that change every frame)
        u64 skipUntil = 0;   // decode without checking or keeping until this frame
        u64 lastFrame = 0;   // when last used (eviction)
        std::size_t bytes = 0;
    };
    u32 sequenceEnd(const u8* dl, u32 pos, u32 size, Sequence& s) const;
    SeqKey makeKey(const u8* seq, u32 len, u8 vatMask);
    bool arraySpans(const u8* seq, u32 len, u32 verts, SeqEntry& e);
    bool spansMatch(const SeqEntry& e);
    bool drawSequence(const u8* seq, u32 len, const Sequence& s);
    void decodeSequence(const u8* seq, u32 len, GxVertex* out) const;
    std::shared_ptr<const GxVtxBlock> decodeBlock(const u8* seq, u32 len, const Sequence& s, bool reused);
    void checkHit(const u8* seq, u32 len, const Sequence& s, const GxVtxBlock& b);
    void evictSequences();
    enum { kCacheOff, kCacheStats, kCacheOn };
    static int vtxCacheMode();
    const int mVtxCache = vtxCacheMode();     // G2C_VTXCACHE: 0 off, stats: keys and checks counted only
    const bool mVtxVerify = std::getenv("G2C_VTXCACHE_VERIFY") != nullptr;  // every hit decoded again and compared
    const std::size_t mSeqBudget = vtxCacheBudget();
    static std::size_t vtxCacheBudget();      // G2C_VTXCACHE_MB (default 96)
    std::unordered_map<u64, SeqEntry> mSeq;   // by hash of SeqKey
    std::size_t mSeqBytes = 0;
    u64 mSeqFrame = 0;  // XFB copies parsed
    u64 mNextBlockId = 1;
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
