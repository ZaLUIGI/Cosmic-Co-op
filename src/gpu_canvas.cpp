#include "gpu_canvas.hpp"

#include "gx/gpu_renderer.hpp"
#include "gx/gpu_shaders.hpp"
#include "gx/gpu_shaders_spirv.hpp"

#include <imgui_impl_sdlgpu3.h>

#include <algorithm>
#include <cstdlib>
#include <cstring>

#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <dwmapi.h>
#endif

namespace g2c {

struct Canvas2D::Texture {
    SDL_GPUTexture* tex = nullptr;
    int w = 0, h = 0;
    Blend blend = Blend::Alpha;
};

GpuCanvas::~GpuCanvas() {
    if (!mDev) return;
    SDL_WaitForGPUIdle(mDev);
    for (SDL_GPUGraphicsPipeline* p : mPipe) if (p) SDL_ReleaseGPUGraphicsPipeline(mDev, p);
    for (SDL_GPUTexture* t : {mWhite, mTarget}) if (t) SDL_ReleaseGPUTexture(mDev, t);
    for (SDL_GPUTexture* t : mRelease) SDL_ReleaseGPUTexture(mDev, t);
    if (mLinear) SDL_ReleaseGPUSampler(mDev, mLinear);
    if (mVbo) SDL_ReleaseGPUBuffer(mDev, mVbo);
    if (mIbo) SDL_ReleaseGPUBuffer(mDev, mIbo);
    if (mUp) SDL_ReleaseGPUTransferBuffer(mDev, mUp);
    if (mWin) SDL_ReleaseWindowFromGPUDevice(mDev, mWin);
}

bool GpuCanvas::init(SDL_GPUDevice* dev, SDL_Window* window, bool spirv, std::string& err) {
    mDev = dev;
    if (!SDL_ClaimWindowForGPUDevice(dev, window)) {
        err = std::string("SDL_ClaimWindowForGPUDevice: ") + SDL_GetError();
        mDev = nullptr;
        return false;
    }
    mWin = window;
    // SDL presents while holding the lock every submission takes, and a vsync present can block
    // for a whole refresh: the game's render thread would wait on it. Mailbox presents never
    // block; the window thread then paces itself to the compositor's frames (DwmFlush), which is
    // tear-free in a window. Without mailbox, plain vsync.
#ifdef _WIN32
    if (mVrr && !std::getenv("G2C_PRESENT_VSYNC") && SDL_WindowSupportsGPUPresentMode(dev, window, SDL_GPU_PRESENTMODE_IMMEDIATE) &&
        SDL_SetGPUSwapchainParameters(dev, window, SDL_GPU_SWAPCHAINCOMPOSITION_SDR, SDL_GPU_PRESENTMODE_IMMEDIATE)) {
        mPaceToCompositor = true;  // (begin() then waits for the picture's time, see waitForPicture)
        presentMode = "immediate";
        std::printf("[gx] present mode: immediate, variable refresh: each picture is presented at its own time\n");
    } else if (!std::getenv("G2C_PRESENT_VSYNC") && SDL_WindowSupportsGPUPresentMode(dev, window, SDL_GPU_PRESENTMODE_MAILBOX) &&
        SDL_SetGPUSwapchainParameters(dev, window, SDL_GPU_SWAPCHAINCOMPOSITION_SDR, SDL_GPU_PRESENTMODE_MAILBOX)) {
        mPaceToCompositor = true;
    } else if (!std::getenv("G2C_PRESENT_VSYNC") && SDL_WindowSupportsGPUPresentMode(dev, window, SDL_GPU_PRESENTMODE_IMMEDIATE) &&
               SDL_SetGPUSwapchainParameters(dev, window, SDL_GPU_SWAPCHAINCOMPOSITION_SDR, SDL_GPU_PRESENTMODE_IMMEDIATE)) {
        mPaceToCompositor = true;  // composited windows don't tear; exclusive fullscreen may
    } else
#endif
    {
        SDL_SetGPUSwapchainParameters(dev, window, SDL_GPU_SWAPCHAINCOMPOSITION_SDR, SDL_GPU_PRESENTMODE_VSYNC);
        std::printf("[gx] present mode: vsync (no mailbox or immediate mode here): pictures wait for the display\n");
    }
    const bool vrrImmediate = mVrr && mPaceToCompositor && std::string(presentMode) == "immediate";  // chosen above
    if (mPaceToCompositor && !vrrImmediate) presentMode = SDL_WindowSupportsGPUPresentMode(dev, window, SDL_GPU_PRESENTMODE_MAILBOX) ? "mailbox" : "immediate";
    if (mVrr && !vrrImmediate) std::printf("[gx] variable refresh: immediate mode is not available here, presenting in %s mode\n", presentMode);
    if (mPaceToCompositor && !vrrImmediate) std::printf("[gx] present mode: %s, paced to the desktop's frames\n", SDL_WindowSupportsGPUPresentMode(dev, window, SDL_GPU_PRESENTMODE_MAILBOX) ? "mailbox" : "immediate");
    SDL_GPUShader* vs = GpuRenderer::makeShader(dev, spirv, SDL_GPU_SHADERSTAGE_VERTEX, gpu_shaders::kCanvasVertex, gpu_spirv::kCanvasVs,
                                                sizeof(gpu_spirv::kCanvasVs), 0, 1, 0, "canvas vertex", err);
    SDL_GPUShader* ps = vs ? GpuRenderer::makeShader(dev, spirv, SDL_GPU_SHADERSTAGE_FRAGMENT, gpu_shaders::kCanvasPixel, gpu_spirv::kCanvasPs,
                                                     sizeof(gpu_spirv::kCanvasPs), 1, 1, 0, "canvas pixel", err)
                           : nullptr;
    if (!vs || !ps) {
        if (vs) SDL_ReleaseGPUShader(dev, vs);
        return false;
    }
    SDL_GPUVertexBufferDescription vb{};
    vb.slot = 0;
    vb.pitch = sizeof(SDL_Vertex);
    vb.input_rate = SDL_GPU_VERTEXINPUTRATE_VERTEX;
    SDL_GPUVertexAttribute va[3] = {{0, 0, SDL_GPU_VERTEXELEMENTFORMAT_FLOAT2, 0},
                                    {1, 0, SDL_GPU_VERTEXELEMENTFORMAT_FLOAT4, 8},
                                    {2, 0, SDL_GPU_VERTEXELEMENTFORMAT_FLOAT2, 24}};
    for (int k = 0; k < 3; k++) {
        SDL_GPUColorTargetDescription ct{};
        ct.format = targetFormat();
        if (k < 2) {
            // SDL_Renderer's BLEND and ADD modes.
            ct.blend_state.enable_blend = true;
            ct.blend_state.color_blend_op = ct.blend_state.alpha_blend_op = SDL_GPU_BLENDOP_ADD;
            ct.blend_state.src_color_blendfactor = SDL_GPU_BLENDFACTOR_SRC_ALPHA;
            ct.blend_state.dst_color_blendfactor = k == 0 ? SDL_GPU_BLENDFACTOR_ONE_MINUS_SRC_ALPHA : SDL_GPU_BLENDFACTOR_ONE;
            ct.blend_state.src_alpha_blendfactor = k == 0 ? SDL_GPU_BLENDFACTOR_ONE : SDL_GPU_BLENDFACTOR_ZERO;
            ct.blend_state.dst_alpha_blendfactor = k == 0 ? SDL_GPU_BLENDFACTOR_ONE_MINUS_SRC_ALPHA : SDL_GPU_BLENDFACTOR_ONE;
        }
        SDL_GPUGraphicsPipelineCreateInfo pi{};
        pi.vertex_shader = vs;
        pi.fragment_shader = ps;
        pi.vertex_input_state.vertex_buffer_descriptions = &vb;
        pi.vertex_input_state.num_vertex_buffers = 1;
        pi.vertex_input_state.vertex_attributes = va;
        pi.vertex_input_state.num_vertex_attributes = 3;
        pi.primitive_type = SDL_GPU_PRIMITIVETYPE_TRIANGLELIST;
        pi.rasterizer_state.cull_mode = SDL_GPU_CULLMODE_NONE;
        pi.target_info.color_target_descriptions = &ct;
        pi.target_info.num_color_targets = 1;
        mPipe[k] = SDL_CreateGPUGraphicsPipeline(dev, &pi);
    }
    SDL_ReleaseGPUShader(dev, vs);
    SDL_ReleaseGPUShader(dev, ps);
    SDL_GPUSamplerCreateInfo si{};
    si.min_filter = si.mag_filter = SDL_GPU_FILTER_LINEAR;
    si.address_mode_u = si.address_mode_v = si.address_mode_w = SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE;
    mLinear = SDL_CreateGPUSampler(dev, &si);
    const std::uint32_t white = 0xFFFFFFFFu;
    Texture* w = createTexture(1, 1, &white, Blend::Alpha);
    mWhite = w ? w->tex : nullptr;
    delete w;
    if (!mPipe[0] || !mPipe[1] || !mPipe[2] || !mLinear || !mWhite) {
        err = std::string("canvas pipelines: ") + SDL_GetError();
        return false;
    }
    return true;
}

Canvas2D::Texture* GpuCanvas::createTexture(int w, int h, const std::uint32_t* rgba, Blend blend) {
    SDL_GPUTextureCreateInfo ti{};
    ti.type = SDL_GPU_TEXTURETYPE_2D;
    ti.format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
    ti.usage = SDL_GPU_TEXTUREUSAGE_SAMPLER;
    ti.width = static_cast<Uint32>(std::max(w, 1));
    ti.height = static_cast<Uint32>(std::max(h, 1));
    ti.layer_count_or_depth = 1;
    ti.num_levels = 1;
    SDL_GPUTexture* tex = SDL_CreateGPUTexture(mDev, &ti);
    if (!tex) return nullptr;
    // Uploaded with the next frame, before anything draws with it.
    const std::uint32_t off = static_cast<std::uint32_t>(mStage.size());
    mStage.resize(off + static_cast<std::size_t>(ti.width) * ti.height * 4);
    std::memcpy(mStage.data() + off, rgba, static_cast<std::size_t>(ti.width) * ti.height * 4);
    mUploads.push_back({tex, off, ti.width, ti.height});
    return new Texture{tex, static_cast<int>(ti.width), static_cast<int>(ti.height), blend};
}

void GpuCanvas::destroyTexture(Texture* t) {
    if (!t) return;
    mUploads.erase(std::remove_if(mUploads.begin(), mUploads.end(), [&](const Upload& u) { return u.tex == t->tex; }), mUploads.end());
    mRelease.push_back(t->tex);  // this frame may still draw with it
    delete t;
}

void GpuCanvas::updateTexture(Texture*& t, int w, int h, const std::uint32_t* rgba) {
    if (!t || t->w != w || t->h != h) {
        destroyTexture(t);
        t = createTexture(w, h, rgba, Blend::Alpha);
        return;
    }
    const std::uint32_t off = static_cast<std::uint32_t>(mStage.size());
    mStage.resize(off + static_cast<std::size_t>(w) * h * 4);
    std::memcpy(mStage.data() + off, rgba, static_cast<std::size_t>(w) * h * 4);
    mUploads.push_back({t->tex, off, static_cast<std::uint32_t>(w), static_cast<std::uint32_t>(h)});
}

SDL_GPUTexture* GpuCanvas::gpuTexture(const Texture* t) const { return t ? t->tex : nullptr; }

void GpuCanvas::add(SDL_GPUTexture* tex, int pipe, const SDL_Vertex* v, int nv, const int* idx, int ni, float scale) {
    const std::uint32_t base = static_cast<std::uint32_t>(mVerts.size()), first = static_cast<std::uint32_t>(mIdx.size());
    mVerts.insert(mVerts.end(), v, v + nv);
    for (int i = 0; i < ni; i++) mIdx.push_back(base + static_cast<std::uint32_t>(idx[i]));
    if (!mCmds.empty()) {
        Cmd& c = mCmds.back();
        if (c.tex == tex && c.pipe == pipe && c.scale == scale && c.first + c.count == first) {
            c.count += static_cast<std::uint32_t>(ni);
            return;
        }
    }
    mCmds.push_back({tex, pipe, first, static_cast<std::uint32_t>(ni), scale});
}

void GpuCanvas::geometry(Texture* t, const SDL_Vertex* v, int nv, const int* idx, int ni, float colorScale) {
    add(t ? t->tex : mWhite, t && t->blend == Blend::Add ? 1 : 0, v, nv, idx, ni, colorScale);
}

void GpuCanvas::image(SDL_GPUTexture* tex, const SDL_FRect& dst) {
    SDL_Vertex v[4];
    for (int i = 0; i < 4; i++) {
        v[i].position = {dst.x + ((i & 1) ? dst.w : 0.0f), dst.y + ((i & 2) ? dst.h : 0.0f)};
        v[i].color = {1, 1, 1, 1};
        v[i].tex_coord = {(i & 1) ? 1.0f : 0.0f, (i & 2) ? 1.0f : 0.0f};
    }
    const int idx[6] = {0, 1, 2, 2, 1, 3};
    add(tex, 2, v, 4, idx, 6, 1.0f);
}

void GpuCanvas::waitForFrame() {
    static const double hz = [] {
        const char* e = std::getenv("G2C_TEST_WINDOW_HZ");
        return e ? std::atof(e) : 0.0;
    }();
    if (hz > 0.0) {
        static Uint64 next = 0;
        const Uint64 period = static_cast<Uint64>(1e9 / hz), now = SDL_GetTicksNS();
        next = next + period < now ? now : next + period;
        if (next > now) SDL_DelayPrecise(next - now);
        return;
    }
#ifdef _WIN32
    DwmFlush();
#endif
}

void GpuCanvas::waitForPicture(std::uint64_t dueNs) {
    const Uint64 now = SDL_GetTicksNS();
    Uint64 target = now + mVrrSliceNs;
    if (dueNs && dueNs < target) target = dueNs;
    // One timer wait to just short of the time (the frame limiter's kind: SDL_DelayNS is a high-resolution waitable timer
    // on Windows), then a short spin for the rest.
    if (target > now + 400000) SDL_DelayNS(target - now - 400000);
    while (SDL_GetTicksNS() < target) SDL_CPUPauseInstruction();
    mWaited = true;
}

bool GpuCanvas::begin(float r, float g, float b) {
    mClear[0] = r, mClear[1] = g, mClear[2] = b;
    if (mPaceToCompositor && !consumeWaited()) waitForFrame();
    mCmd = SDL_AcquireGPUCommandBuffer(mDev);
    if (!mCmd) return false;
    mSwap = nullptr;
    if (!SDL_WaitAndAcquireGPUSwapchainTexture(mCmd, mWin, &mSwap, &mW, &mH) || !mSwap) {
        SDL_SubmitGPUCommandBuffer(mCmd);  // nothing to draw into (minimised)
        mCmd = nullptr;
        return false;
    }
    return true;
}

void GpuCanvas::end(ImDrawData* imgui, std::vector<std::uint32_t>* shot) {
    if (!mCmd) {
        mVerts.clear(), mIdx.clear(), mCmds.clear();
        return;
    }
    if (!mTarget || mTargetW != mW || mTargetH != mH) {
        if (mTarget) SDL_ReleaseGPUTexture(mDev, mTarget);
        SDL_GPUTextureCreateInfo ti{};
        ti.type = SDL_GPU_TEXTURETYPE_2D;
        ti.format = targetFormat();
        ti.usage = SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER;
        ti.width = mW, ti.height = mH;
        ti.layer_count_or_depth = 1;
        ti.num_levels = 1;
        mTarget = SDL_CreateGPUTexture(mDev, &ti);
        mTargetW = mTarget ? mW : 0, mTargetH = mTarget ? mH : 0;
    }
    // Vertices, indices and texture pixels go up in one copy pass.
    const std::uint32_t vBytes = static_cast<std::uint32_t>(mVerts.size() * sizeof(SDL_Vertex));
    const std::uint32_t iBytes = static_cast<std::uint32_t>(mIdx.size() * 4);
    const std::uint32_t total = vBytes + iBytes + static_cast<std::uint32_t>(mStage.size());
    auto grow = [&](SDL_GPUBuffer*& b, std::uint32_t& size, std::uint32_t need, SDL_GPUBufferUsageFlags usage) {
        if (need <= size) return;
        if (b) SDL_ReleaseGPUBuffer(mDev, b);
        size = std::max(need * 2, 64u * 1024);
        SDL_GPUBufferCreateInfo bi{};
        bi.usage = usage;
        bi.size = size;
        b = SDL_CreateGPUBuffer(mDev, &bi);
    };
    grow(mVbo, mVboSize, vBytes, SDL_GPU_BUFFERUSAGE_VERTEX);
    grow(mIbo, mIboSize, iBytes, SDL_GPU_BUFFERUSAGE_INDEX);
    if (total > mUpSize) {
        if (mUp) SDL_ReleaseGPUTransferBuffer(mDev, mUp);
        mUpSize = std::max(total * 2, 256u * 1024);
        SDL_GPUTransferBufferCreateInfo tb{};
        tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD;
        tb.size = mUpSize;
        mUp = SDL_CreateGPUTransferBuffer(mDev, &tb);
    }
    if (total && mUp) {
        if (auto* p = static_cast<std::uint8_t*>(SDL_MapGPUTransferBuffer(mDev, mUp, true))) {
            std::memcpy(p, mVerts.data(), vBytes);
            std::memcpy(p + vBytes, mIdx.data(), iBytes);
            if (!mStage.empty()) std::memcpy(p + vBytes + iBytes, mStage.data(), mStage.size());
            SDL_UnmapGPUTransferBuffer(mDev, mUp);
            SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(mCmd);
            if (vBytes) {
                SDL_GPUTransferBufferLocation src{mUp, 0};
                SDL_GPUBufferRegion dst{mVbo, 0, vBytes};
                SDL_UploadToGPUBuffer(cp, &src, &dst, true);
            }
            if (iBytes) {
                SDL_GPUTransferBufferLocation src{mUp, vBytes};
                SDL_GPUBufferRegion dst{mIbo, 0, iBytes};
                SDL_UploadToGPUBuffer(cp, &src, &dst, true);
            }
            for (const Upload& u : mUploads) {
                SDL_GPUTextureTransferInfo src{mUp, vBytes + iBytes + u.off, u.w, u.h};
                SDL_GPUTextureRegion dst{};
                dst.texture = u.tex;
                dst.w = u.w, dst.h = u.h, dst.d = 1;
                SDL_UploadToGPUTexture(cp, &src, &dst, false);
            }
            SDL_EndGPUCopyPass(cp);
        }
    }
    mUploads.clear();
    mStage.clear();
    if (imgui) Imgui_ImplSDLGPU3_PrepareDrawData(imgui, mCmd);
    if (mTarget) {
        SDL_GPUColorTargetInfo ct{};
        ct.texture = mTarget;
        ct.load_op = SDL_GPU_LOADOP_CLEAR;
        ct.store_op = SDL_GPU_STOREOP_STORE;
        ct.clear_color = {mClear[0], mClear[1], mClear[2], 1.0f};
        SDL_GPURenderPass* rp = SDL_BeginGPURenderPass(mCmd, &ct, 1, nullptr);
        if (!mCmds.empty()) {
            const float view[4] = {2.0f / static_cast<float>(mW), -2.0f / static_cast<float>(mH), 0, 0};
            SDL_PushGPUVertexUniformData(mCmd, 0, view, sizeof(view));
            SDL_GPUBufferBinding vbb{mVbo, 0};
            SDL_BindGPUVertexBuffers(rp, 0, &vbb, 1);
            SDL_GPUBufferBinding ibb{mIbo, 0};
            SDL_BindGPUIndexBuffer(rp, &ibb, SDL_GPU_INDEXELEMENTSIZE_32BIT);
            int curPipe = -1;
            for (const Cmd& c : mCmds) {
                if (c.pipe != curPipe) SDL_BindGPUGraphicsPipeline(rp, mPipe[c.pipe]), curPipe = c.pipe;
                SDL_GPUTextureSamplerBinding tsb{c.tex, mLinear};
                SDL_BindGPUFragmentSamplers(rp, 0, &tsb, 1);
                const float scale[4] = {c.scale, 0, 0, 0};
                SDL_PushGPUFragmentUniformData(mCmd, 0, scale, sizeof(scale));
                SDL_DrawGPUIndexedPrimitives(rp, c.count, 1, c.first, 0, 0);
            }
        }
        if (imgui) ImGui_ImplSDLGPU3_RenderDrawData(imgui, mCmd, rp);
        SDL_EndGPURenderPass(rp);
        SDL_GPUBlitInfo bi{};
        bi.source.texture = mTarget;
        bi.source.w = mW, bi.source.h = mH;
        bi.destination.texture = mSwap;
        bi.destination.w = mW, bi.destination.h = mH;
        bi.load_op = SDL_GPU_LOADOP_DONT_CARE;
        bi.filter = SDL_GPU_FILTER_NEAREST;
        SDL_BlitGPUTexture(mCmd, &bi);
    }
    SDL_GPUTransferBuffer* down = nullptr;
    if (shot && mTarget) {
        SDL_GPUTransferBufferCreateInfo tb{};
        tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
        tb.size = mW * mH * 4;
        down = SDL_CreateGPUTransferBuffer(mDev, &tb);
        if (down) {
            SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(mCmd);
            SDL_GPUTextureRegion src{};
            src.texture = mTarget;
            src.w = mW, src.h = mH, src.d = 1;
            SDL_GPUTextureTransferInfo dst{down, 0, mW, mH};
            SDL_DownloadFromGPUTexture(cp, &src, &dst);
            SDL_EndGPUCopyPass(cp);
        }
    }
    if (down) {
        SDL_GPUFence* f = SDL_SubmitGPUCommandBufferAndAcquireFence(mCmd);
        if (f) {
            SDL_WaitForGPUFences(mDev, true, &f, 1);
            SDL_ReleaseGPUFence(mDev, f);
        }
        if (const auto* p = static_cast<const std::uint32_t*>(SDL_MapGPUTransferBuffer(mDev, down, false))) {
            shot->assign(p, p + static_cast<std::size_t>(mW) * mH);
            SDL_UnmapGPUTransferBuffer(mDev, down);
        }
        SDL_ReleaseGPUTransferBuffer(mDev, down);
    } else {
        SDL_SubmitGPUCommandBuffer(mCmd);
    }
    mCmd = nullptr;
    for (SDL_GPUTexture* t : mRelease) SDL_ReleaseGPUTexture(mDev, t);
    mRelease.clear();
    mVerts.clear(), mIdx.clear(), mCmds.clear();
}

}  // namespace g2c
