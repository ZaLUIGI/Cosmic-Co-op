#pragma once

// The window, drawn on the game's own SDL GPU device: the game's pictures stay on the GPU from the
// EFB copy to the screen (no readback, no upload). Menus (game layouts) and ImGui draw on top.
// Everything goes to an offscreen image the size of the window, which is then copied to the
// swapchain (SDL GPU's: a Vulkan swapchain or a DXGI flip-model one) and presented with vsync.

#include "canvas2d.hpp"

#include <SDL3/SDL.h>

#include <cstdint>
#include <string>
#include <vector>

struct ImDrawData;

namespace g2c {

class GpuCanvas final : public Canvas2D {
public:
    GpuCanvas() = default;
    ~GpuCanvas() override;

    // Claims `window` for `dev` and builds the pipelines. `spirv`: the device takes SPIR-V (Vulkan).
    bool init(SDL_GPUDevice* dev, SDL_Window* window, bool spirv, std::string& err);
    SDL_GPUTextureFormat targetFormat() const { return SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM; }
    SDL_GPUSampler* linearSampler() const { return mLinear; }

    Texture* createTexture(int w, int h, const std::uint32_t* rgba, Blend blend) override;
    void destroyTexture(Texture* t) override;
    void geometry(Texture* t, const SDL_Vertex* v, int nv, const int* idx, int ni, float colorScale = 1.0f) override;
    // Uploads `rgba` into `t`, (re)made at w x h (pictures that come through the CPU).
    void updateTexture(Texture*& t, int w, int h, const std::uint32_t* rgba);
    SDL_GPUTexture* gpuTexture(const Texture* t) const;

    // One frame. begin() waits for a swapchain image (vsync) and returns false when there is none
    // (minimised window); otherwise draw, then end().
    bool begin(float r, float g, float b);
    // Waits for the compositor's next frame. G2C_TEST_WINDOW_HZ=<rate> (testing): for a timer at that
    // rate instead, as on a display of that refresh rate (frame pacing tests off every screen).
    static void waitForFrame();
    // Variable refresh (call before init): present at once (immediate mode) instead of pacing to the compositor,
    // and wake at least every 1 / refreshHz.
    void setVariableRefresh(bool on, double refreshHz) { mVrr = on, mVrrSliceNs = static_cast<std::uint64_t>(1e9 / (refreshHz >= 24.0 ? refreshHz : 60.0)); }
    bool variableRefresh() const { return mVrr; }
    // Variable refresh: waits until `dueNs` (SDL_GetTicksNS; 0 = nothing queued), at most one display refresh. The next
    // begin() (or the wait for an unchanged frame) then skips its own wait.
    void waitForPicture(std::uint64_t dueNs);
    bool consumeWaited() { const bool w = mWaited; mWaited = false; return w; }
    int width() const { return static_cast<int>(mW); }
    int height() const { return static_cast<int>(mH); }
    // A GPU texture (the game's picture) drawn opaque into `dst`, filtered linearly.
    void image(SDL_GPUTexture* tex, const SDL_FRect& dst);
    // Draws the batch and ImGui, presents. With `shot`, also reads the frame back (tests).
    void end(ImDrawData* imgui, std::vector<std::uint32_t>* shot = nullptr);

const char* presentMode = "vsync";  // how pictures reach the screen (for the log)

private:
    struct Cmd {
        SDL_GPUTexture* tex;
        int pipe;  // 0 alpha, 1 add, 2 opaque
        std::uint32_t first, count;
        float scale;
    };
    SDL_GPUDevice* mDev = nullptr;
    bool mVrr = false, mWaited = false;
    std::uint64_t mVrrSliceNs = 16666667;
    bool mPaceToCompositor = false;  // presents don't wait for vsync: wait for the compositor's frame ourselves
    SDL_Window* mWin = nullptr;
    SDL_GPUGraphicsPipeline* mPipe[3] = {};
    SDL_GPUSampler* mLinear = nullptr;
    SDL_GPUTexture* mWhite = nullptr;
    SDL_GPUTexture* mTarget = nullptr;  // the frame before it goes to the swapchain
    std::uint32_t mTargetW = 0, mTargetH = 0;
    SDL_GPUBuffer* mVbo = nullptr;
    SDL_GPUBuffer* mIbo = nullptr;
    SDL_GPUTransferBuffer* mUp = nullptr;
    std::uint32_t mVboSize = 0, mIboSize = 0, mUpSize = 0;
    SDL_GPUCommandBuffer* mCmd = nullptr;
    SDL_GPUTexture* mSwap = nullptr;
    std::uint32_t mW = 0, mH = 0;
    float mClear[3] = {};
    std::vector<SDL_Vertex> mVerts;
    std::vector<std::uint32_t> mIdx;
    std::vector<Cmd> mCmds;
    struct Upload {
        SDL_GPUTexture* tex;
        std::uint32_t off, w, h;  // w*h*4 bytes at off in mStage
    };
    std::vector<Upload> mUploads;
    std::vector<std::uint8_t> mStage;
    std::vector<SDL_GPUTexture*> mRelease;  // released after this frame is submitted
    void add(SDL_GPUTexture* tex, int pipe, const SDL_Vertex* v, int nv, const int* idx, int ni, float scale);
};

}  // namespace g2c
