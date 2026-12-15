#pragma once

// SDL3 GPU backend. XF transform, lighting, texgen and near clipping run on the CPU through the
// shared front end (bit-identical to the software reference); rasterization, the TEV (an
// ubershader driven by per-draw uniforms), alpha test, depth and blending run on the GPU.
//
// Draws are recorded and replayed in one render pass per EFB "segment"; a segment ends at an
// EFB copy, which reads the copied rectangle back and goes through the same encode path as the
// software renderer, so textures made by EFB copies and the frames shown are exact.

#include "backend.hpp"
#include "common.hpp"
#include "tev_specializer.hpp"

#include <SDL3/SDL_gpu.h>

#include <array>
#include <atomic>
#include <condition_variable>
#include <deque>
#include <map>
#include <memory>
#include <mutex>
#include <thread>
#include <unordered_set>
#include <string>
#include <unordered_map>
#include <vector>

struct SDL_GPUDevice;
struct SDL_GPUTexture;
struct SDL_GPUSampler;
struct SDL_GPUBuffer;
struct SDL_GPUTransferBuffer;
struct SDL_GPUGraphicsPipeline;
struct SDL_GPUShader;
struct SDL_GPUFence;

namespace g2c {

// For vectors that are always written right after they grow: resize() leaves new elements
// uninitialised instead of zeroing them first.
template <class T>
struct NoInitAllocator : std::allocator<T> {
    template <class U>
    struct rebind {
        using other = NoInitAllocator<U>;
    };
    NoInitAllocator() = default;
    template <class U>
    NoInitAllocator(const NoInitAllocator<U>&) noexcept {}
    template <class U>
    void construct(U* p) noexcept {
        ::new (static_cast<void*>(p)) U;
    }
    template <class U, class... A>
    void construct(U* p, A&&... a) {
        ::new (static_cast<void*>(p)) U(std::forward<A>(a)...);
    }
};

class GpuRenderer : public GxBackend {
public:
    // Returns nullptr (with a reason in err) when no usable GPU device or shader compiler exists.
    static std::unique_ptr<GpuRenderer> create(WiiMemory& mem, std::string& err);
    // Graphics API for renderers created from now on: "auto", "direct3d12" or "vulkan".
    static void setPreferredDriver(const std::string& driver);
    static void setGpuClip(bool on);  // clipping on the GPU (the gpu_clipping setting; before the first draw)
    // Opens the device the setting asks for (falling back to Direct3D 12 on Windows when Vulkan
    // cannot start); `driver` gets the API used.
    static SDL_GPUDevice* openDevice(std::string& driver, std::string& err);
    // The window's device: renderers created afterwards draw on it and leave it open, and their
    // pictures reach the window without leaving the GPU (null: each renderer opens its own).
    static void setSharedDevice(SDL_GPUDevice* dev, const std::string& driver);
    // A shader from the HLSL (compiled now, Direct3D 12) or its prebuilt SPIR-V (Vulkan).
    static SDL_GPUShader* makeShader(SDL_GPUDevice* dev, bool spirv, SDL_GPUShaderStage stage, const std::string& hlsl, const std::uint32_t* spv,
                                     std::size_t spvBytes, u32 samplers, u32 uniforms, u32 storageBuffers, const char* what, std::string& err);
    bool currentPicture(SDL_GPUTexture*& tex, u32& w, u32& h) override;
    ~GpuRenderer() override;

    const char* name() const override { return mDriver.c_str(); }
    void draw(const GxState& st, GxPrim prim, GxVertices verts) override;
    void drawLinesPoints(const GxState& st, GxPrim prim, GxVertices verts);
    void drawRuns(const GxState& st, const u32* runs, u32 count, GxVertices verts) override;
    void drawBlock(const GxState& st, const std::shared_ptr<const GxVtxBlock>& b) override;
    void setResolutionScale(float sx, float sy) override;
    // Texture replacements: a texture whose bytes hash (hashTextureBytes) to a key is drawn with
    // the key's RGBA8 pixels instead (same size, base level only). Thread-safe; textures already
    // cached under an old or new key are decoded again.
    void setTextureReplacements(std::shared_ptr<const TextureReplacements> r) override;
    void setHdTextures(std::shared_ptr<const HdTextureFiles> files, const std::string& dumpDir) override;
    void bpWritten(const GxState& st, u32 reg) override;
    void submitNativeSprites(u32 serial, std::vector<NativeSprite> sprites) override;
    u32 peek(u32 x, u32 y, bool z) override;
    bool peekCached(u32 x, u32 y, bool z, u32& out) override;
    void poke(u32 x, u32 y, bool z, u32 value) override;
    void setFrameMultiple(u32 multiple) override { mFrameMultiple = multiple ? std::min(multiple, kMaxPictures) : 1; mCapturing = mFrameMultiple > 1; }
    void setFrameRateCap(u32 hz) override { mFrameRateCap = hz; }
    void presentDue(u64 nowNs) override;
    void setVariableRefresh(double maxHz) override { mVrrHz = maxHz; }
    u64 nextDueNs() override;
    bool pollPictures() override {
        if (!mXfbPending) return false;
        pollXfb(false);
        return mXfbPending > 0;
    }

    u64 flushes = 0;
    u64 submits = 0;  // command buffers submitted (flushes and peek snapshots)
    u64 readbacks = 0;
    u64 gpuCopies = 0;
    // (stats) EFB copies: the time inside the copy passes (texture copies, pictures' own copies); the
    // recorded frames' texture copies (count, pixels, by kind), by class (see classifyCopies); the copies
    // the in-between pictures made, left out, and would have left out.
    u64 copyTicks[2] = {}, copyFrames = 0, copyTex = 0, copyPixels = 0, copyDepth = 0, copyByKind[24] = {}, copyByClass[4] = {};
    u64 copiesSkipped[4] = {}, copiesWouldSkip[4] = {};
    static const char* copyKindName(u32 k);
    u64 uploadBytes = 0;
    u64 drawsSubmitted = 0;  // GPU draws after merging
    // Draws drawn with the TEV ubershader because their specialised shader or pipeline was not
    // ready yet, and all draws (read by the window's statistics).
    std::atomic<u64> uberDraws{0}, allDraws{0};
    // Draws the GPU transform turned down, by why (stats): [1] over 10 matrices, [2] over 10 texture
    // matrices, a vertex [3] at or behind the eye, [4] past the far plane, [5] before the near plane
    // (they take the CPU transform).
    u64 cpuXfWhy[6] = {};
    u64 cpuXfZeroMtx = 0;  // of [3]: the vertex's position matrix all zero
    // Cached blocks drawn from their packed copy, and turned down to drawRuns (stats): over the
    // matrix slots, across the near/far planes. G2C_VTXPACK_VERIFY mismatches.
    u64 packHits = 0, packFallSlots = 0, packFallDepth = 0, packMismatches = 0;
    u64 boxTests = 0, boxSure = 0;  // near/far by box per matrix, and how often the boxes were enough
    u64 heapUploadBytes = 0;        // packed vertices uploaded into the vertex heap
    std::size_t heapResident() const { return mHeapLive; }
    u64 uploadVertexBytes = 0, uploadIndexBytes = 0, uploadXfBytes = 0, uploadTextureBytes = 0;  // parts of it
    u64 texHashes = 0, texHashBytes = 0;  // textures hashed (cache and EFB-copy checks) and their bytes
    // Monitor mode (stats): frames recorded and replayed, pictures replayed (of them interpolated), draws
    // replayed, and render-thread ticks (prof::now) spent [0] recording a frame's flushes, in its replays
    // [1] matching its draws with the frame before, [5] uploading its vertices, and for the pictures
    // [6] setting each pass up, [2] interpolating, [3] the near/far check, [4] drawing.
    u64 replayFrames = 0, replayPictures = 0, replayBetween = 0, replayDraws = 0, replayTicks[7] = {};
    // (stats, G2C_REPLAY_TLOG) what the pictures did: [0] passes, [1] draws, [2] pipeline binds, [3] sampler sets,
    // [4] scissors, [5] TEV pushes, [6] vertex binds, [7] same-state runs, [8] XF bytes, [9] texture copies,
    // [10] blended XF rows, [11] XF rows of the in-between pictures. matchTicks: keys, table, pairing, plan.
    u64 replayCnt[12] = {}, matchTicks[4] = {};
    u64 matchKeyed = 0, matchFast = 0, matchMismatch = 0;  // draws keyed, of them from the cached hash; fast and old keys that differ (G2C_MATCH_VERIFY)
    // (stats) depth reads answered from the snapshot: how many, by the snapshot's age (0, 1, 2, 3 or more
    // snapshots behind the newest issued), and the waits for one still on the GPU (how many, timed out, ticks)
    u64 peekReads = 0, peekAge[4] = {}, peekWaits = 0, peekTimeouts = 0, peekWaitTicks = 0;
    // What the window showed (presentDue runs once a window frame, on the window thread): window
    // frames, those that showed a new picture, pictures replaced before any window frame showed them,
    // and how many window frames each picture stayed up (1, 2, 3, 4, 5 or more).
    u64 screenFrames = 0, screenNew = 0, screenSkipped = 0, screenHeld[5] = {};
    // Pictures never shown, by cause: queued after their due time (the render thread was late), two due at
    // one window frame's call (the window was late), dropped because every picture slot was queued.
    u64 screenLateRender = 0, screenLateWindow = 0, screenPoolFull = 0;
    // The time between pictures (ms): when the render thread finished them, and when they were due on
    // screen (its display time; the same in 60 mode, where a picture is due when it is done).
    std::vector<float> takeArrivals(std::vector<float>* due = nullptr);
    std::string specStats() const;  // specialised TEV shaders: in use, compiled, from disk, failed
    // The startup log's graphics lines: the API in use and why (setting, fallback), every GPU with its
    // driver, and which shaders draw. A player's log then says what their PC is drawing with.
    void logStartupInfo();
    void pictureSelfTest();  // its last line

private:
    explicit GpuRenderer(WiiMemory& mem);
    bool init(const std::string& driver, std::string& err);

    // Ubershader inputs; layout matches the HLSL cbuffer (16-byte rows).
    struct TevUniforms {
        u32 gen[4];          // numStages, alpha-test word (BP 0xF3), mode (0 TEV, 1 clear) | ztex type/op << 4, ztex bias
        s32 reg[4][4];       // PREV, REG0..2 at draw time
        s32 konst[4][4];
        u32 swap[4][4];
        u32 stage[16][4];    // cEnv, aEnv, tref bits (map | coord << 3 | en << 6 | chan << 7 | indirect command << 10), kc | ka << 8
        f32 tcMul[16][4];    // per stage: SU scale / texture size, SU scale
        u32 ind[4];          // IREF | indirect stage count << 24, RAS1_SS0 | RAS1_SS1 << 16, any stage indirect
        s32 indMtx[6][4];    // indirect matrices, two rows each: elements (s.10), 17 - scale exponent
        f32 indMul[4][4];    // per indirect stage: SU scale / texture size, SU scale
    };
    struct Vertex {
        f32 pos[4];
        f32 col[2][4];
        f32 tc[8][3];
    };
    struct Draw {
        u32 pipeKey;
        s32 sc[4];  // x, y, w, h
        u32 first, count;
        u32 byteOff;         // packed vertex data offset (assigned at flush)
        // GPU-XF draws: raw vertices + indices, XF data in the storage buffer.
        bool gpuXf;
        bool inHeap;  // the raw vertices are in the vertex heap, not the segment's raw bytes
        u32 rawOff, vtxCount, idxFirst, idxCount;
        u32 xfHdr[8];
        u32 hdrRow = 0;   // GPU-XF draws, G2C_XF_DRAWROW: the row of its two header rows in the pass's XF data
        u64 vtxHash = 0;  // hashVerts of the raw vertices when they are one whole cached variant (0: not known)
        u32 uniform;
        u32 ps = 0;  // specialised pixel shader, 0 = ubershader
        SDL_GPUTexture* tex[8];
        SDL_GPUSampler* sampler[8];
    };
    struct Texture {
        SDL_GPUTexture* tex = nullptr;
        u32 w = 0, h = 0;
        u64 hash = 0;
        u64 validFrame = ~0ull;
    };
    struct Upload {
        SDL_GPUTexture* tex;
        u32 level, w, h;
        std::size_t offset;
    };

    SDL_GPUTexture* texture(const GxState& st, u32 map, u32& w, u32& h);
    // ps: 0 = the TEV ubershader, else a specialised pixel shader (index + 1 in mSpecShaders).
    SDL_GPUGraphicsPipeline* pipeline(u32 key, u32 ps = 0);
    // Creates the pipeline for a state key and fragment shader; reads only what init() set up, so
    // the pipeline thread may call it.
    SDL_GPUGraphicsPipeline* buildPipeline(u32 key, SDL_GPUShader* fragment) const;
    void pipelineThread();
    u32 specShader(const TevUniforms& u);  // 0 until the draw's specialised shader is ready
    void loadPipelineCache();
    std::string mPipelineCache;     // text file of pipeline keys seen in earlier runs
    bool mLoadingPipelines = false;
    void pushQuad(const Draw& proto, f32 x0, f32 y0, f32 x1, f32 y1, f32 z);
    // Replays recorded draws into the EFB. With a readback rectangle, also copies that part of
    // the EFB (colour and depth) into mReadColor/mReadDepth and waits for it.
    // An EFB copy done on the GPU at the end of a flush: the converted rectangle is rendered
    // into `tex`; display copies are also downloaded asynchronously into an XFB slot.
    struct CopyJob {
        SDL_GPUTexture* tex;
        u32 w, h;            // output size
        s32 sx, sy;
        bool half, depth, xfb;
        u32 fmt;             // CopyFmt
        s32 rect[4];         // the guest's source rectangle: x, y, w, h
    };
    void flush(const s32* readRect = nullptr, const CopyJob* job = nullptr);

    // Interpolated rendering (above 60 FPS). The guest still runs at 60 Hz: each guest frame is
    // recorded as its flushes ("passes") and, once it is complete, replayed on the GPU with
    // matrices interpolated from the previous frame, ending with an exact replay of the frame
    // itself, so the EFB and the last picture are the real ones. Costs one frame of latency.
    // Recording draws nothing unless the EFB is read before the frame ends (drawRecorded); the
    // replays upload a frame's vertices and indices once (uploadFrame), then each picture sends only
    // its XF data.
    // G2C_REPLAY_LIST: a recorded draw resolved once a frame (pipeline, physical scissor, first vertex) with
    // the state it changes against the draw before it, so each picture makes only those calls.
    struct ListDraw {
        SDL_GPUGraphicsPipeline* pipe;
        SDL_Rect sc;
        u32 draw;         // index in the pass's draws
        s32 firstVertex;  // GPU-XF draws: the draw's first vertex in its buffer, in vertices
        u32 flags;        // kListBind, kListScissor, kListSamplers, kListUniform, kListChanged
    };
    static constexpr u32 kListBind = 1, kListScissor = 2, kListSamplers = 4, kListUniform = 8, kListChanged = 16;
    struct ReplayPass {
        mutable std::vector<ListDraw> list;
        mutable u64 listUber = 0;  // draws of the list that use the ubershader
        mutable bool listBuilt = false;
        std::vector<Draw> draws;
        std::vector<Vertex> verts;
        std::vector<u8, NoInitAllocator<u8>> raw;
        std::vector<u32, NoInitAllocator<u32>> idx;
        std::vector<u32> xf;
        std::vector<TevUniforms> uniforms;
        bool hasJob = false;
        CopyJob job{};
        std::vector<u32> cpuPathMats;  // matrices of draws that went through the CPU clipping path
        std::vector<u64> keys;         // drawKey of each GPU-XF draw (0 for the others), made once
        bool drawn = false;            // drawn while recorded: the EFB was read before the frame ended
        u8 copyClass = 0;              // its texture copy, by classifyCopies: kCopyMade, kCopyUnread, kCopySame or kCopyFeedback
        u32 vboAt = 0, rawAt = 0, iboAt = 0;  // where uploadFrame put its vertices and indices (bytes)
    };
    struct XfMatch {
        u32 curRow, prevPass, prevRow, nPos, nTex;
        u32 draw, prevDraw;  // the pair of draws (index in each pass)
        bool moved = false;  // the two frames' rows differ (what the pictures in between would change)
    };
    // The texture copies of a recorded frame, by what the in-between pictures need of them: made;
    // unread (no draw samples the texture before it is copied again); same inputs as the picture before;
    // feedback (the texture is sampled before the frame's first copy into it).
    static constexpr u8 kCopyMade = 0, kCopyUnread = 1, kCopySame = 2, kCopyFeedback = 3;
    struct QueuedFrame {
        u64 at = 0;
        u32 w = 0, h = 0;
        std::vector<u32> px;
    };
    void capturePass(const CopyJob* job);
    void buildList(const ReplayPass& p);  // G2C_REPLAY_LIST
    void drawRecorded();  // draws this frame's passes recorded so far and not drawn yet
    bool uploadFrame();   // the recorded frame's vertices and indices into mReplayVbo / mReplayIbo
    u64 drawKey(const Draw& d, const std::vector<u8, NoInitAllocator<u8>>& raw);
    // table: drawKey -> (pass, draw) of the previous frame's GPU-XF draws.
    void matchPass(const std::unordered_map<u64, std::vector<std::pair<u32, u32>>>& table, std::unordered_map<u64, std::vector<char>>& used, const ReplayPass& cur, std::vector<XfMatch>& out) const;
    void classifyCopies(const std::vector<std::vector<XfMatch>>& matches, bool lerp);
    bool mSkipCopy = false;  // flush(): leave this pass's texture copy out (an in-between picture, see classifyCopies)
    void replayFrame();
    void updatePictures();
    u64 displayBase();  // this guest frame's place on the steady 60 Hz display schedule
    // The window's frame clock, from presentDue's calls (one a window frame, just after the wait for
    // the compositor): when they come (smoothed) and how often (the median of the last 31 gaps).
    // period 0: unknown (no window frames lately, or not between 1.5 and 34 ms apart).
    void windowClock(u64& phase, u64& period) const;
    static u64 nextWindowMid(u64 at, u64 phase, u64 period);
    u64 snapToWindow(u64 at);
    std::atomic<u64> mWinPhaseNs{0}, mWinPeriodNs{0};
    u64 mWinPhase = 0, mWinLast = 0;   // window thread
    double mSlotAcc = 0.0;             // render thread: window frames not yet worth a picture (the slot accumulator)
    std::atomic<double> mVrrHz{0.0};   // the most pictures a second when presented at their own times (variable refresh, or a frame rate above the display's); 0 = paced to the display
    u64 mVrrNext = 0;                  // render thread: the lattice's next slot (variable refresh)
    u64 mLastSlot = 0;                 // render thread: the middle of the window frame last given a picture
    std::array<u64, 31> mWinGaps{};
    u32 mWinGapCount = 0;
    u32 mFrameMultiple = 1;
    std::atomic<u32> mFrameRateCap{0};  // the frame rate setting in Hz; 0 = Monitor (no cap beyond the picture multiple)
    u32 mSpecFailLogged = 0, mTexFailLogged = 0;  // log lines so far (a few each)
    u32 mPictures = 0, mPictureHold = 0;         // pictures per guest frame right now (adapts to load)
    u32 mPictureDropHold = 0;                    // frames before another picture may be dropped
    u32 mOverBudget = 0;                         // guest frames in a row well over the budget
    u32 mPictureBackoff = 240;                   // frames to wait after falling back to one picture
    bool mCapturing = false;                     // this frame is recorded for interpolation
    u64 mBusyMark = 0;
    double mBusyAvg = 0.0;
    bool mReplaying = false, mHoldXfb = false;
    std::vector<ReplayPass> mCurFrame, mPrevFrame;
    std::vector<ReplayPass> mSparePasses;        // older frames' passes, kept for their vectors' room
    const ReplayPass* mResident = nullptr;       // flush() draws this pass (a replay) from the buffers below
    SDL_GPUBuffer* mReplayVbo = nullptr;
    SDL_GPUBuffer* mReplayIbo = nullptr;
    SDL_GPUTransferBuffer* mReplayUp = nullptr;
    u32 mReplayVboSize = 0, mReplayIboSize = 0, mReplayUpSize = 0;
    // This frame's passes already in them (uploadFrame), the bytes they take, and the last frame's totals.
    std::size_t mResPasses = 0, mResVbo = 0, mResIbo = 0, mResVboLast = 0, mResIboLast = 0;
    std::vector<SDL_GPUTexture*> mFrameRelease;  // replaced textures still used by the recording
    std::vector<u8> mRowSeen;
    std::vector<u32> mCpuPathMats;
    u64 mDisplayBase = 0, mNextDisplayAt = 0;
    f32 mNextT = 1.0f;  // (stats) the t of the picture being replayed
    std::deque<QueuedFrame> mPresent;            // pictures waiting for their time (under frameLock)
    void pollXfb(bool wait);
    void efbCopyRam(const GxState& st);
    void efbCopy(const GxState& st);

    std::string mDriver;
    bool mSpirv = false;  // Vulkan: shaders are the prebuilt SPIR-V
    SDL_GPUDevice* mDev = nullptr;
    bool mOwnDevice = true;
    // Direct presentation (shared device, no frame dumps): each picture is copied into one of
    // these textures, queued with its display time, and drawn by the window from there.
    struct Picture {
        SDL_GPUTexture* tex = nullptr;
        u32 w = 0, h = 0;
        bool busy = false;  // queued or on screen
        u64 frame = 0, due = 0, queuedAt = 0;  // (stats) guest frame, display time, when it was queued
        f32 t = 1.0f;                          // (stats) where it falls between the last frame and this one
    };
    bool mDirect = false;
    std::vector<Picture> mPics;                  // frameLock
    std::deque<std::pair<u64, int>> mPicQueue;   // (display time, picture), frameLock
    int mPicCurrent = -1;                        // frameLock
    u32 mPicHeld = 0;                            // window frames the current picture has been up
    u64 mLastArrival = 0, mLastDue = 0;          // frameLock: the last picture's times (screen stats)
    std::vector<float> mArrivals, mDues;         // frameLock
    u32 mPicNext = 0;
    static void tracePicture(const char* what, const Picture& p, u64 now);  // G2C_PICTURE_TIMES=1
    int acquirePicture(u32 w, u32 h);            // render thread
    SDL_GPUShader* mVs = nullptr;     // unused (kept for the destructor)
    SDL_GPUShader* mVsTier[3] = {};   // vertex layouts with 2 / 4 / 8 texture coordinates
    SDL_GPUShader* mVsXf[4] = {};     // GPU XF, raw vertices with 0 / 2 / 4 / 8 texture coordinates
    SDL_GPUShader* mVsXfR[4] = {};    // the same reading its header from the XF data (G2C_XF_DRAWROW)
    SDL_GPUBuffer* mIota = nullptr;   // 0, 1, 2 ...: the draw row input (instance rate, one u32 per row)
    bool mDrawRow = false;
    static constexpr u32 kIotaRows = 1u << 20;
    bool mGpuXf = true;
    u32 mFrameDrawIdx = 0;               // G2C_GPU_XF=0 keeps the CPU transform path
    // Records a draw for GPU XF; false if it must take the CPU path (too many matrices).
    // Raster state of the draw about to be made, in mCache; false when nothing can be drawn.
    bool prepareDraw(const GxState& st);
    // Draws runs[0..k) through the GPU transform for the largest k it can (the runs that fit the
    // matrix slots and need no CPU clipping) and returns k; 0 means runs[0] needs the CPU path.
    u32 drawGpuXf(const GxState& st, const u32* runs, u32 count, GxVertices verts, Draw d);
    // What the raw vertices of a GPU-XF draw depend on besides the vertices: the matrix slots (XF
    // matrix index -> slot, 0xFF unused) and the layout (regular texgens, texture coordinate tier).
    struct GpuXfPlan {
        u8 posSlot[64], texSlot[64];
        u32 posIdx[10], texIdx[10], nPos, nTex;
        u32 type0, xtier;
        u32 nVerts, why;  // of the runs that fit; when none does, why (cpuXfWhy)
        u32 ntex() const { return xtier == 0 ? 0u : xtier == 1 ? 2u : xtier == 2 ? 4u : 8u; }
        u32 stride() const { return 44 + ntex() * 8; }
    };
    u32 planGpuXf(const GxState& st, const u32* runs, u32 count, GxVertices verts, GpuXfPlan& pl, bool checkDepth);
    static void packGpuXf(const GpuXfPlan& pl, GxVertices verts, u8* out);
    static constexpr u32 kNoHeap = ~0u;
    static constexpr u64 kUnrecorded = ~0ull;  // drawn, its flush's command buffer not taken yet
    // heapOff: the packed vertices are there in the vertex heap, and no raw bytes are appended.
    void emitGpuXf(const GxState& st, const GpuXfPlan& pl, const u32* runs, u32 count, GxVertices verts, const u8* packed, Draw d, u32 drawIdx,
                   u32 heapOff = kNoHeap, u64 vtxHash = 0);
    // A block of the vertex cache planned and packed once per texgen layout (all its runs in one
    // draw), kept while it is used: what drawGpuXf makes of it, whatever the matrices hold.
    struct PackedVariant {
        bool fits = false;  // the matrices of all runs fit the slots
        GpuXfPlan plan;
        std::vector<u8, NoInitAllocator<u8>> raw;
        f32 box[10][6];  // per position matrix slot: its vertices' min and max x, y, z in model space
        bool boxOk[10];  // all finite, and the slot's matrix is the vertices' (indices below 64)
        u64 hash = 0;  // hashVerts of raw (drawKey's, made once)
        u64 lastFrame = 0;
        u32 heapOff = kNoHeap;  // where its raw vertices are in the vertex heap
        u64 heapSerial = 0;     // the command buffer that last drew them from there
        std::size_t bytes() const { return raw.size() + sizeof(PackedVariant); }
    };
    std::unordered_map<u64, PackedVariant> mPacked;  // key: block id << 16 | type0 << 8 | tier
    std::size_t mPackedBytes = 0;
    u64 mPackedFrame = 0;  // the frame eviction last looked
    PackedVariant& packedVariant(const GxState& st, const GxVtxBlock& b);
    void evictPacked();
    static bool exactFits(const GxState& st, const GxVtxBlock& b);
    static void makeBoxes(const GxVtxBlock& b, PackedVariant& v);
    static bool boxFits(const GxState& st, const PackedVariant& v);
    void checkPacked(const GxState& st, const GxVtxBlock& b, const PackedVariant& v, bool fits);
    // Packed variants stay in one GPU vertex buffer between frames, uploaded once (G2C_VTXHEAP=0:
    // copied into each segment's raw bytes). A region is reused only once the GPU is done with the
    // last command buffer that drew from it.
    SDL_GPUBuffer* mVtxHeap = nullptr;
    u32 mHeapSize = 0;
    std::size_t mHeapLive = 0;             // bytes allocated
    std::map<u32, u32> mHeapFree;          // offset -> bytes
    struct HeapRange {
        u64 serial;
        u32 off, size;
    };
    std::vector<HeapRange> mHeapRetired;   // freed once the GPU is done with command buffer `serial`
    std::vector<PackedVariant*> mHeapUploads;  // uploaded by the next flush
    std::vector<PackedVariant*> mHeapUsed;     // drawn from the heap since the last flush
    std::vector<PackedVariant*> mHeapFrameUsed;  // G2C_REPLAY_HEAP: drawn from the heap by the frame being recorded (see heapFrameEnd)
    bool mHeapWantGrow = false;
    u64 mHeapSweep = ~0ull;                // the frame whose unused variants were last taken out
    u64 mCmdSerial = 0, mPendingSerial = 0, mGpuDoneSerial = 0;  // command buffers: made, being recorded, done
    bool heapPlace(PackedVariant& v);
    u32 heapAlloc(u32 size, u32 align = 1);  // align: the draw's vertex stride (G2C_VB_ONCE)
    void heapFree(u32 off, u32 size);
    void heapRetire(PackedVariant& v);
    void heapReclaim();
    void heapFrameEnd();
    bool heapGrow(u32 need);
    static u32 heapRound(std::size_t bytes) { return static_cast<u32>((bytes + 255) & ~std::size_t(255)); }
    std::vector<u8, NoInitAllocator<u8>> mRaw;    // raw vertices of GPU-XF draws
    std::vector<u32, NoInitAllocator<u32>> mIdx;  // their indices
    std::vector<u32> mXfData;         // storage buffer contents (float4 rows as raw words)
    std::vector<u32> mXfRegsLast;     // last regs block (for dedupe) and its row
    u32 mXfRegsRow = ~0u;
    u64 mXfRegsXf = 0;
    f32 mXfRegsOff[2] = {};
    // Last matrix block: reused while no XF word changed and the draw uses the same matrices.
    u64 mXfMatVersion = 0;
    u32 mXfMatRow = ~0u, mXfMatRows = 0, mXfMatPostRel = 0, mXfMatN[2] = {};
    u32 mXfMatIdx[20] = {};
    std::vector<u32> mXfMatScratch;
    SDL_GPUBuffer* mIbo = nullptr;
    u32 mIboSize = 0;
    SDL_GPUBuffer* mXfBuf = nullptr;
    u32 mXfBufSize = 0;
    SDL_GPUShader* mPs = nullptr;
    SDL_GPUShader* mPsZ = nullptr;  // variant writing SV_Depth for Z textures
    SDL_GPUTexture* mEfbColor = nullptr;
    SDL_GPUTexture* mEfbDepthMirror = nullptr;  // R32F copy of depth (mirror mode only)
    SDL_GPUTexture* mEfbDepth = nullptr;
    // EFB copies and peeks read depth from the depth buffer, unless mZMirror: every pass also writes an
    // R32F copy (G2C_GPU_ZMIRROR=1, G2C_GPU_ZVERIFY, or depth can't be sampled). Set in init, read-only after.
    bool mZMirror = false;
    bool mZLogged = false;
    const char* mZWhy = "";  // why mirror mode (logged)
    SDL_GPUTexture* zSource() const { return mZMirror ? mEfbDepthMirror : mEfbDepth; }
    SDL_GPUTextureUsageFlags efbDepthUsage() const {
        return SDL_GPU_TEXTUREUSAGE_DEPTH_STENCIL_TARGET | (!mZMirror || mZVerify ? SDL_GPU_TEXTUREUSAGE_SAMPLER : 0u);
    }
    bool readDepth(SDL_GPUCommandBuffer* cmd, s32 px0, s32 py0, u32 w, u32 h, SDL_GPUTransferBuffer* dst, u32 offset);
    // G2C_GPU_ZVERIFY=1 (testing): mirror mode, and each snapshot and depth copy also reads the depth
    // buffer and compares. kind: 0 peek snapshot, 1 EFB copy.
    void verifyDepth(int kind, s32 px0, s32 py0, u32 w, u32 h);
    bool mZVerify = false;
    SDL_GPUTransferBuffer* mZVerifyDown = nullptr;
    u32 mZVerifySize = 0, mZVerifyListed = 0;
    u64 mZVerifyChecks[2] = {}, mZVerifyPixels[2] = {}, mZVerifyRaw[2] = {}, mZVerifyZ24[2] = {};
    SDL_GPUTexture* mWhite = nullptr;
    // Native sprites (co-op dust and sparkles): their textures, and the frames' sprites by serial.
    SDL_GPUTexture* mPuffTex = nullptr;
    SDL_GPUTexture* mSparkTex = nullptr;
    std::mutex mSpriteLock;
    std::deque<std::pair<u32, std::vector<NativeSprite>>> mSpriteFrames;
    void drawNativeSprites(const GxState& st, u32 serial);
    // Samplers by GX TEX_MODE0/MODE1 state (wrap, filters, LOD bias and clamps).
    SDL_GPUSampler* sampler(u32 mode0, u32 mode1);
    std::unordered_map<u64, SDL_GPUSampler*> mSamplers;
    SDL_GPUBuffer* mVbo = nullptr;
    u32 mVboSize = 0;
    SDL_GPUTransferBuffer* mUp = nullptr;
    // GPU-XF vertices are packed straight into this mapped upload buffer and copied to mRawVbo at
    // flush, instead of going through mRaw and a second copy. Recording for smooth mode, replays and
    // G2C_XF_VERIFY keep mRaw, since they read the vertices back (upload memory is slow to read).
    SDL_GPUTransferBuffer* mRawUp = nullptr;
    SDL_GPUBuffer* mRawVbo = nullptr;
    u32 mRawUpSize = 0, mRawVboSize = 0;
    u8* mRawMap = nullptr;          // mapped while a segment is being recorded this way
    std::size_t mRawSize = 0;       // bytes written there in this segment
    std::size_t mRawPeak = 0;       // largest segment so far, to size the buffer
    bool mRawLost = false;          // could not grow it: this segment's GPU-XF draws are dropped
    std::vector<u8> mRawDiscard;
    std::size_t rawSize() const { return (mRawMap || mRawLost) ? mRawSize : mRaw.size(); }
    u8* rawAppend(std::size_t bytes);  // room for the next GPU-XF vertices
    u32 mUpSize = 0;
    SDL_GPUTransferBuffer* mDown = nullptr;
    // GPU-resident EFB copies by destination address (used instead of decoding guest RAM while
    // that RAM is unchanged). G2C_EFB_COPY_RAM=1 keeps the exact read-back-and-encode path.
    struct EfbCopyTex {
        SDL_GPUTexture* tex = nullptr;
        u32 w = 0, h = 0;
        u64 ramHash = 0;      // guest RAM at the destination when first sampled (0 = unknown)
        u64 checkedFrame = ~0ull;
        u32 gw = 0, gh = 0;   // the copy's size for the guest (w, h are the texture's, scaled)
    };
    std::unordered_map<u32, EfbCopyTex> mEfbCopies;
    bool mCopyToRam = false;
    SDL_GPUShader* mCopyVs = nullptr;
    SDL_GPUShader* mCopyPs = nullptr;
    SDL_GPUGraphicsPipeline* mCopyPipe = nullptr;
    SDL_GPUShader* mUnscalePs = nullptr;
    SDL_GPUGraphicsPipeline* mUnscalePipe = nullptr;
    SDL_GPUShader* mDepthPs = nullptr;  // depth buffer -> R32F, for CPU reads of depth
    SDL_GPUGraphicsPipeline* mDepthPipe = nullptr;
    SDL_GPUTexture* mDepthRead = nullptr;  // R32F, grown to the largest direct read
    u32 mDepthReadW = 0, mDepthReadH = 0;
    SDL_GPUTexture* mSnapColorTex = nullptr;  // peek snapshot at 640x528 (scaled internal resolution)
    SDL_GPUTexture* mSnapDepthTex = nullptr;
    SDL_GPUSampler* mPointSampler = nullptr;
    SDL_GPUTexture* mXfbTex = nullptr;
    struct XfbSlot {
        SDL_GPUTransferBuffer* buf = nullptr;
        SDL_GPUFence* fence = nullptr;
        u32 w = 0, h = 0;
        u64 displayAt = 0;  // interpolated rendering: when to show it (0 = at once)
        u64 serial = 0;     // its command buffer's
        std::size_t bytes = 0;  // held until its fence is done
    };
    XfbSlot mXfb[3];
    u32 mXfbHead = 0, mXfbPending = 0;
    std::unordered_map<u64, SDL_GPUGraphicsPipeline*> mPipelines;  // key | ps << 32
    std::unique_ptr<TevSpecializer> mSpec;
    struct SpecShader {
        TevSpecConfig cfg;
        SDL_GPUShader* shader = nullptr;
        bool dead = false;  // could not be built: the ubershader stays
    };
    std::vector<SpecShader> mSpecShaders;
    std::unordered_map<u64, u32> mSpecIds;  // TevSpecConfig::key() -> index + 1
    u32 mLastSpecPs = 0;                    // specShader() of mUniforms.back()
    // Specialised pipelines are built on their own thread (each is a driver shader compile, tens of
    // ms on a small iGPU); draws use the ubershader's pipeline until theirs arrives.
    struct PipeJob {
        u32 key, ps;
        SDL_GPUShader* fragment;
    };
    std::thread mPipeThread;
    std::mutex mPipeLock;
    std::condition_variable mPipeWake;
    std::deque<PipeJob> mPipeJobs;
    std::vector<std::pair<u64, SDL_GPUGraphicsPipeline*>> mPipeDone;
    std::unordered_set<u64> mPipeQueued;  // render thread only
    bool mPipeStop = false;
    std::unordered_map<u64, Texture> mTextures;
    std::vector<SDL_GPUTexture*> mRelease;  // replaced textures, freed after the next submit
    std::mutex mReplaceLock;
    std::shared_ptr<const TextureReplacements> mReplacePending, mReplace;  // pending: set by any thread
    std::atomic<bool> mReplaceChanged{false};
    // Texture packs (render thread, apart from the pending pair set under mReplaceLock).
    struct HdPixels {
        u32 w = 0, h = 0;
        std::vector<u32> px;  // empty: the file couldn't be read
    };
    std::shared_ptr<const HdTextureFiles> mHdPending, mHd;
    std::string mDumpPending, mDump;
    std::unordered_map<u64, HdPixels> mHdLoaded;
    std::unordered_set<u64> mDumped;

    std::vector<Vertex> mVerts;
    std::vector<Draw> mDraws;
    std::vector<TevUniforms> mUniforms;
    std::vector<Upload> mUploads;
    std::vector<u8> mStage;
    bool mFirstPass = true;  // first render pass clears the EFB
    // Internal resolution. Everything the CPU side handles (scissor, copy rectangles, peeks) stays
    // in EFB units (640x528); only the GPU's EFB, copies and pictures are mScaleX x mScaleY larger.
    float mScaleX = 1.0f, mScaleY = 1.0f;
    u32 mEfbPW = EFB_W, mEfbPH = EFB_H;       // EFB size on the GPU
    u32 mXfbTexW = 1024, mXfbTexH = 1024;     // size of mXfbTex and of each XFB slot's buffer
    std::atomic<u64> mWantScale{0};           // requested scale (float bits: x | y << 32), 0 = none
    s32 physX(s32 x) const { return mScaleX == 1.0f ? x : static_cast<s32>(std::lround(x * mScaleX)); }
    s32 physY(s32 y) const { return mScaleY == 1.0f ? y : static_cast<s32>(std::lround(y * mScaleY)); }
    void applyResolutionScale();              // at a frame boundary, on the render thread
    // Point-samples a readback of the EFB-unit rectangle `rect` (read at GPU scale, pw x ph) back
    // into EFB units.
    template <typename T> void unscale(const T* src, u32 pw, u32 ph, const s32* rect, std::vector<T>& out) const;

    s32 mTevReg[4][4] = {};
    s32 mKonst[4][4] = {};
    u64 mFrameSerial = 0;

    // CPU view of the EFB for peeks, valid until the next draw.
    std::vector<u32> mReadColor;
    std::vector<f32> mReadDepth;
    s32 mReadRect[4] = {};
    bool mPeekValid = false;
    // Peeks read a whole-EFB snapshot taken each frame without waiting: a synchronous GPU readback
    // per peek stalls the guest for several milliseconds.
    void snapshotForPeeks();
    void completeSnapshotLocked(bool wait);  // mSnapLock held
    static constexpr int kPeekKeep = 1200;   // frames snapshots go on after the last peek
    std::atomic<bool> mPeekWantColor{false};  // colour peeks seen: snapshots then include the colour half
    bool mSnapHasColor = false, mSnapPendingColor = false;
    u32 mSnapW = 0, mSnapH = 0, mSnapSeqIssued = 0, mSnapSeqPending = 0, mSnapSeqDone = 0, mSnapWaitedSeq = 0;
    bool mTokenSnapshot = false;  // this frame's peek snapshot was taken at a draw-sync token
    // Two readback buffers used in turn. The finished one stays mapped (mSnapMapped) and peeks read
    // their pixels straight from it: copying all 1.3 MB of it out cost the guest thread 6-7% of its
    // time. The next readback goes into the other one. (Keeping it mapped is safe: SDL's Vulkan
    // defragmentation, which could move a buffer, is off in our SDL build; see CMakeLists.txt.)
    SDL_GPUTransferBuffer* mSnapDown[2] = {};
    int mSnapPendBuf = 0;           // the buffer the readback in flight writes
    int mSnapMappedBuf = -1;        // the finished one, mapped at mSnapMapped (-1: none)
    const u8* mSnapMapped = nullptr;
    std::size_t mSnapDepthAt = 0;   // where depth starts in it (colour comes first)
    void unmapSnapshotLocked();
    SDL_GPUFence* mSnapFence = nullptr;
    // Flushes record into one command buffer (G2C_GPU_BATCH=0: one each) and only those that need the
    // GPU's result (a picture, a readback) or fill it submit it. Inside one command buffer each flush writes
    // mUp, mVbo, mIbo and mXfBuf after the previous flush's bytes (the cursors below, reset when a fresh
    // command buffer is taken); only the first write to a buffer cycles it, so a command buffer holds one
    // copy of each, as a flush alone did. takeCmd(): the pending one, or a new one; submitPending(): it, now.
    SDL_GPUCommandBuffer* mPendingCmd = nullptr;
    u32 mPendingFlushes = 0;  // flushes recorded into it (submitted after 8 without a picture)
    u32 mUpCur = 0, mVboCur = 0, mIboCur = 0, mXfCur = 0;  // bytes of each used by the flushes in it
    u32 mRawUpCur = 0, mRawVboCur = 0;  // the same for the direct raw buffers
    u32 mRawBase = 0;  // where the segment being recorded starts in mRawUp
    SDL_GPUCommandBuffer* takeCmd();
    void submitPending();
    // Command buffers submitted with no wait for their result (pictures, flushes), oldest first, by
    // their fences, with the bytes of buffers their flushes hold. Each flush maps mUp and uploads to
    // mVbo, mIbo, mXfBuf and mRawVbo with SDL's cycling: while an earlier flush that used one is not
    // done on the GPU (submitted, or still in mPendingCmd), SDL makes a whole new copy, kept until the
    // GPU finishes. Nothing held the render thread back when the GPU fell behind (other game copies on
    // it, a GPU reset): copies grew past 15 GB, Windows ran out of commit and SDL's next uniform buffer
    // failed to allocate (it writes through the NULL: "writing 0x38"). submit() waits for the oldest
    // while more than mInFlightMax command buffers a picture or mHeldMax bytes are out, and mPendingCmd is
    // submitted once it holds a quarter of mHeldMax. G2C_GPU_IN_FLIGHT=<n>, G2C_GPU_HELD_MB=<n>
    // (tests; 0: no limit, as before).
    void submit(SDL_GPUCommandBuffer* cmd);
    std::deque<std::pair<SDL_GPUFence*, std::size_t>> mInFlight;
    std::deque<u64> mInFlightSerial;  // their command buffers' serials
    std::size_t mPendingBytes = 0;  // held by the command buffer being recorded (counted at full size)
    std::size_t mInFlightBytes = 0, mInFlightMax = 6, mHeldMax = std::size_t(1) << 30;
    std::size_t mInFlightLimit = 0;  // the limit in force (it follows the pictures a frame, see submit)
    double mBusyBefore = 0.0;
    // A picture count that didn't fit (updatePictures): the cost one count lower when it was tried,
    // when it failed and how long it stays untried; the last count added, at which cost and when.
    // (indexed by the picture count, and by the count + 1 when adding: kMaxPictures + 2 entries)
    static constexpr u32 kMaxPictures = 8;
    double mFailBase[kMaxPictures + 2] = {}, mAddBase = 0.0;
    u64 mFailAt[kMaxPictures + 2] = {}, mAddAt = 0;
    u32 mFailWait[kMaxPictures + 2] = {1800, 1800, 1800, 1800, 1800, 1800, 1800, 1800, 1800, 1800}, mAddCount = 0;
    const char* mDropWhy = "";    // why the last picture was dropped (the log says it)
    bool mInFlightFixed = false;  // G2C_GPU_IN_FLIGHT: that many, whatever the pictures a frame
    std::size_t mInFlightPeak = 0, mHeldPeak = 0;  // (the most seen, logged)
    std::mutex mSnapLock;
    std::vector<u32> mSnapColor;  // the snapshot in EFB units when it had to be scaled on the CPU
    std::vector<f32> mSnapDepth;  // (no unscale pipeline); otherwise it is read from mSnapMapped
    bool mSnapValid = false;
    std::atomic<int> mPeekFrames{0};  // frames to keep taking snapshots after the last peek
    std::vector<GxClipVert> mClip;
    // Per-draw state reused while BP state, the frame and EFB-copy textures are unchanged.
    struct DrawCache {
        bool valid = false, empty = false;
        u64 bpVersion = 0, frame = 0, texEpoch = 0, flushes = ~0ull;
        GxRasterState rs;
        Draw draw;
        TevUniforms uniform;
    } mCache;
    u64 mTexEpoch = 0;
    GxXform mXform;
};

}  // namespace g2c
