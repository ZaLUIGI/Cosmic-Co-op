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

#include <atomic>
#include <condition_variable>
#include <deque>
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
    void setFrameMultiple(u32 multiple) override { mFrameMultiple = multiple ? multiple : 1; mCapturing = mFrameMultiple > 1; }
    void presentDue(u64 nowNs) override;
    bool pollPictures() override {
        if (!mXfbPending) return false;
        pollXfb(false);
        return mXfbPending > 0;
    }

    u64 flushes = 0;
    u64 readbacks = 0;
    u64 gpuCopies = 0;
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
    u64 uploadVertexBytes = 0, uploadIndexBytes = 0, uploadXfBytes = 0, uploadTextureBytes = 0;  // parts of it
    std::string specStats() const;  // specialised TEV shaders: in use, compiled, from disk, failed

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
        u32 rawOff, vtxCount, idxFirst, idxCount;
        u32 xfHdr[8];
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
    };
    void flush(const s32* readRect = nullptr, const CopyJob* job = nullptr);

    // Interpolated rendering (above 60 FPS). The guest still runs at 60 Hz: each guest frame is
    // recorded as its flushes ("passes") and, once it is complete, replayed on the GPU with
    // matrices interpolated from the previous frame, ending with an exact replay of the frame
    // itself, so the EFB and the last picture are the real ones. Costs one frame of latency.
    struct ReplayPass {
        std::vector<Draw> draws;
        std::vector<Vertex> verts;
        std::vector<u8, NoInitAllocator<u8>> raw;
        std::vector<u32, NoInitAllocator<u32>> idx;
        std::vector<u32> xf;
        std::vector<TevUniforms> uniforms;
        bool hasJob = false;
        CopyJob job{};
        std::vector<u32> cpuPathMats;  // matrices of draws that went through the CPU clipping path
    };
    struct XfMatch {
        u32 curRow, prevPass, prevRow, nPos, nTex;
    };
    struct QueuedFrame {
        u64 at = 0;
        u32 w = 0, h = 0;
        std::vector<u32> px;
    };
    void capturePass(const CopyJob* job);
    static u64 drawKey(const Draw& d, const std::vector<u8, NoInitAllocator<u8>>& raw);
    void matchPass(const std::unordered_map<u64, std::vector<std::pair<u32, u32>>>& table, std::unordered_map<u64, std::vector<char>>& used, const ReplayPass& cur, std::vector<XfMatch>& out) const;
    void replayFrame();
    void updatePictures();
    u32 mFrameMultiple = 1;
    u32 mPictures = 0, mPictureHold = 0;         // pictures per guest frame right now (adapts to load)
    u32 mPictureDropHold = 0;                    // frames before another picture may be dropped
    u32 mOverBudget = 0;                         // guest frames in a row well over the budget
    u32 mPictureBackoff = 240;                   // frames to wait after falling back to one picture
    bool mCapturing = false;                     // this frame is recorded for interpolation
    u64 mBusyMark = 0;
    double mBusyAvg = 0.0;
    bool mReplaying = false, mHoldXfb = false;
    std::vector<ReplayPass> mCurFrame, mPrevFrame;
    std::vector<SDL_GPUTexture*> mFrameRelease;  // replaced textures still used by the recording
    std::vector<u8> mRowSeen;
    std::vector<u32> mCpuPathMats;
    u64 mDisplayBase = 0, mNextDisplayAt = 0;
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
    };
    bool mDirect = false;
    std::vector<Picture> mPics;                  // frameLock
    std::deque<std::pair<u64, int>> mPicQueue;   // (display time, picture), frameLock
    int mPicCurrent = -1;                        // frameLock
    u32 mPicNext = 0;
    int acquirePicture(u32 w, u32 h);            // render thread
    SDL_GPUShader* mVs = nullptr;     // unused (kept for the destructor)
    SDL_GPUShader* mVsTier[3] = {};   // vertex layouts with 2 / 4 / 8 texture coordinates
    SDL_GPUShader* mVsXf[4] = {};     // GPU XF, raw vertices with 0 / 2 / 4 / 8 texture coordinates
    bool mGpuXf = true;
    u32 mFrameDrawIdx = 0;               // G2C_GPU_XF=0 keeps the CPU transform path
    // Records a draw for GPU XF; false if it must take the CPU path (too many matrices).
    // Raster state of the draw about to be made, in mCache; false when nothing can be drawn.
    bool prepareDraw(const GxState& st);
    // Draws runs[0..k) through the GPU transform for the largest k it can (the runs that fit the
    // matrix slots and need no CPU clipping) and returns k; 0 means runs[0] needs the CPU path.
    u32 drawGpuXf(const GxState& st, const u32* runs, u32 count, GxVertices verts, Draw d);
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
    SDL_GPUTexture* mEfbDepthMirror = nullptr;  // R32F copy of depth, readable on every backend
    SDL_GPUTexture* mEfbDepth = nullptr;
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
    SDL_GPUTexture* mSnapColorTex = nullptr;  // peek snapshot at 640x528 (scaled internal resolution)
    SDL_GPUTexture* mSnapDepthTex = nullptr;
    SDL_GPUSampler* mPointSampler = nullptr;
    SDL_GPUTexture* mXfbTex = nullptr;
    struct XfbSlot {
        SDL_GPUTransferBuffer* buf = nullptr;
        SDL_GPUFence* fence = nullptr;
        u32 w = 0, h = 0;
        u64 displayAt = 0;  // interpolated rendering: when to show it (0 = at once)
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
    SDL_GPUTransferBuffer* mSnapDown = nullptr;
    SDL_GPUFence* mSnapFence = nullptr;
    std::mutex mSnapLock;
    std::vector<u32> mSnapColor;
    std::vector<f32> mSnapDepth;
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
