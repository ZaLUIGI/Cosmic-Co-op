#pragma once

// Common base of the GX renderers (software reference, SDL3 GPU): the frame shown on the TV,
// CPU EFB access and the EFB-copy encode path shared by both.

#include "fifo.hpp"
#include "texture.hpp"

#include <functional>
#include <memory>
#include <unordered_map>
#include <mutex>
#include <string>
#include <vector>

struct SDL_GPUTexture;

namespace g2c {

// A sprite the port draws in the game's 3D scene (co-op puppets' dust and sparkles): its centre
// in view space (the game camera's), its half-size in world units, its colour, and its kind
// (0 a soft puff, alpha-blended; 1 a sparkle, added).
struct NativeSprite {
    f32 view[3];
    f32 size;
    u8 rgba[4];
    u8 kind;
};
// The BP register whose write marks where a frame's sprites are drawn (its value: their serial);
// nothing in GX uses it.
constexpr u32 kNativeSpriteBp = 0x5E;

class GxBackend : public GxRenderer {
public:
    static constexpr u32 EFB_W = 640;
    static constexpr u32 EFB_H = 528;

    explicit GxBackend(WiiMemory& mem) : mMem(mem) {}

    virtual const char* name() const = 0;

    // Latest frame shown on the TV (snapshot of each EFB -> XFB copy). Lock frameLock to read.
    std::mutex frameLock;
    std::vector<u32> frame;
    u32 frameW = 0, frameH = 0;
    u64 frameCount = 0;
    // G2C_DRAWLOG_VI=<VI frame> (debugging): the picture to log every draw of (G2C_DRAWLOG's), set
    // once the game reaches that VI frame (-1: G2C_DRAWLOG's own number, or none)
    std::atomic<long long> drawLogFrame{-1};
    std::function<void()> onFrame;  // called (without the lock) after each new frame

    // CPU EFB access (GXPeekARGB/GXPeekZ/GXPoke*): colour as ARGB8888, Z as 24-bit.
    virtual u32 peek(u32 x, u32 y, bool z) = 0;
    // Answers a peek from a recent frame without touching the GPU; false if none is available.
    virtual bool peekCached(u32 x, u32 y, bool z, u32& out) { (void)x, (void)y, (void)z, (void)out; return false; }
    virtual void poke(u32 x, u32 y, bool z, u32 value) = 0;

    // Interpolated rendering: `multiple` pictures per guest frame (1 = off). Only the GPU renderer
    // implements it; set before the first frame.
    virtual void setFrameMultiple(u32 multiple) { (void)multiple; }
    // The frame rate setting in Hz (0 = Monitor: no cap beyond the screen and the picture multiple).
    virtual void setFrameRateCap(u32 hz) { (void)hz; }
    // Variable refresh: the pictures are paced by their own times, at up to `maxHz` a second (0 = off: the window's clock).
    virtual void setVariableRefresh(double maxHz) { (void)maxHz; }
    // Window thread: when the earliest queued picture is due (SDL_GetTicksNS), 0 if none is queued.
    virtual u64 nextDueNs() { return 0; }
    // Internal resolution: draw the EFB at sx x sy times its 640x528 (any thread; applied at the
    // next frame). Only the GPU renderer implements it.
    virtual void setResolutionScale(float sx, float sy) { (void)sx, (void)sy; }
    // Textures drawn with other pixels: texture-bytes hash (hashTextureBytes) -> RGBA8 of the same
    // size. Only the GPU renderer uses it (button prompts).
    using TextureReplacements = std::unordered_map<u64, std::vector<u32>>;
    virtual void setTextureReplacements(std::shared_ptr<const TextureReplacements> r) { (void)r; }
    // Texture packs: texture hash (GxTexSource::hash) -> a PNG of any size drawn in its place
    // (read on first use), and an optional folder every texture is written to under its hash, for
    // making packs. Only the GPU renderer uses them.
    using HdTextureFiles = std::unordered_map<u64, std::string>;
    virtual void setHdTextures(std::shared_ptr<const HdTextureFiles> files, const std::string& dumpDir) { (void)files, (void)dumpDir; }
    // Window thread: makes the newest picture due by `nowNs` (SDL_GetTicksNS) the current frame.
    virtual void presentDue(u64 nowNs) { (void)nowNs; }
    // The sprites to draw where the GX stream writes kNativeSpriteBp with this serial (any thread).
    virtual void submitNativeSprites(u32 serial, std::vector<NativeSprite> sprites) { (void)serial, (void)sprites; }
    // Window thread, after presentDue: the current picture as a GPU texture (w x h of it used),
    // when pictures stay on the GPU; false when they come through `frame`.
    virtual bool currentPicture(SDL_GPUTexture*& tex, u32& w, u32& h) { (void)tex, (void)w, (void)h; return false; }

    u64 trianglesDrawn = 0;
    std::function<void(const std::string&)> log;

protected:
    // BP 0x52 copy (without the optional clear): px(x, y) returns source pixel (x, y) of the
    // copy rectangle as packRgba (depth formats pre-packed as R=Z[23:16], G, B). Publishes the
    // frame for XFB copies; encodes into guest memory for texture copies and returns the
    // destination address (0 for XFB copies).
    u32 finishCopy(const GxState& st, const std::function<u32(u32, u32)>& px);

    WiiMemory& mMem;
};

}  // namespace g2c
