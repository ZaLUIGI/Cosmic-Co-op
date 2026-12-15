#include "gpu_renderer.hpp"
#include "profile.hpp"
#include "gpu_shaders.hpp"
#include "gpu_shaders_spirv.hpp"
#include "png.hpp"
#include "../png_read.hpp"
#include "critical.hpp"

#include <SDL3/SDL_gpu.h>
#include <xmmintrin.h>
#include <SDL3/SDL_init.h>
#include <SDL3/SDL_timer.h>

#include <algorithm>
#include <cfloat>
#include <bit>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <unordered_set>
#include <utility>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <d3dcompiler.h>
#include <dxgi.h>
#endif

namespace g2c {

namespace {
// New pipelines and per-material shaders made on the render thread: time inside the calls, and how many.
g2c::u64 gMadeTicks = 0, gMadeCount = 0;
}  // namespace

namespace {
// The SPIR-V header must come from the HLSL as it is now (tools/build_spirv.py hashes it the same way).
constexpr std::uint64_t sourceHash(const char* s, std::uint64_t h) {
    while (*s) h = (h ^ static_cast<unsigned char>(*s++)) * 0x100000001B3ull;
    return h;
}
static_assert(sourceHash(gpu_shaders::kDepthPixel, sourceHash(gpu_shaders::kCanvasPixel, sourceHash(gpu_shaders::kCanvasVertex, sourceHash(gpu_shaders::kUnscalePixel,
                         sourceHash(gpu_shaders::kVertexXf,
                                    sourceHash(gpu_shaders::kCopyPixel,
                                               sourceHash(gpu_shaders::kCopyVertex, sourceHash(gpu_shaders::kPixel, sourceHash(gpu_shaders::kVertex, 0xCBF29CE484222325ull))))))))) ==
                  gpu_spirv::kSourceHash,
              "runtime/gx/gpu_shaders_spirv.hpp is out of date: run tools/build_spirv.py");

std::string gPreferredDriver;  // from the launcher settings: "", "auto", "direct3d12" or "vulkan"
std::string gDriverFallback;   // why the wanted API was not used (the startup log says it)
bool gGpuClip = true;          // from the launcher settings (gpu_clipping)

// Shapes that cross the near or far plane or reach behind the eye are cut by the GPU (the vertex
// shader's clip distances, the same bounds), not on the CPU. G2C_GPU_CLIP=0/1 (tests) overrides the
// setting. Read once, at the first draw.
bool gpuClipOn() {
    static const bool on = [] {
        const char* e = std::getenv("G2C_GPU_CLIP");
        return e && (e[0] == '0' || e[0] == '1') ? e[0] == '1' : gGpuClip;
    }();
    return on;
}

u32 matrixHash(const u32* words) {
    u32 h = 2166136261u;
    for (int i = 0; i < 12; i++) h = (h ^ words[i]) * 16777619u;
    return h;
}
}  // namespace


namespace {

s32 sext11(u32 v) { return static_cast<s32>(v << 21) >> 21; }

std::size_t align512(std::size_t v) { return (v + 511) & ~std::size_t(511); }

#ifdef _WIN32
// HLSL -> DXBC (SM 5.1) with the system shader compiler, so no build-time tool is needed.
bool compileHlsl(const char* src, const char* target, std::vector<u8>& out, std::string& err) {
    using Fn = HRESULT(WINAPI*)(LPCVOID, SIZE_T, LPCSTR, const D3D_SHADER_MACRO*, ID3DInclude*, LPCSTR, LPCSTR, UINT, UINT, ID3DBlob**, ID3DBlob**);
    static Fn compile = [] {
        HMODULE m = LoadLibraryA("d3dcompiler_47.dll");
        return m ? reinterpret_cast<Fn>(GetProcAddress(m, "D3DCompile")) : nullptr;
    }();
    if (!compile) {
        err = "d3dcompiler_47.dll not available";
        return false;
    }
    ID3DBlob* code = nullptr;
    ID3DBlob* msgs = nullptr;
    const HRESULT hr = compile(src, std::strlen(src), "gx_ubershader", nullptr, nullptr, "main", target,
                               D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, &msgs);
    if (FAILED(hr) || !code) {
        err = std::string("shader compile failed (") + target + "): " + (msgs ? static_cast<const char*>(msgs->GetBufferPointer()) : "?");
        if (msgs) msgs->Release();
        return false;
    }
    out.assign(static_cast<const u8*>(code->GetBufferPointer()), static_cast<const u8*>(code->GetBufferPointer()) + code->GetBufferSize());
    code->Release();
    if (msgs) msgs->Release();
    return true;
}
#endif

SDL_GPUBlendFactor blendFactor(u32 gx, bool isSrc, bool forAlpha, bool hasAlpha) {
    switch (gx) {
    case 0: return SDL_GPU_BLENDFACTOR_ZERO;
    case 1: return SDL_GPU_BLENDFACTOR_ONE;
    case 2:
        if (isSrc) return forAlpha ? (hasAlpha ? SDL_GPU_BLENDFACTOR_DST_ALPHA : SDL_GPU_BLENDFACTOR_ONE) : SDL_GPU_BLENDFACTOR_DST_COLOR;
        return forAlpha ? SDL_GPU_BLENDFACTOR_SRC_ALPHA : SDL_GPU_BLENDFACTOR_SRC_COLOR;
    case 3:
        if (isSrc) return forAlpha ? (hasAlpha ? SDL_GPU_BLENDFACTOR_ONE_MINUS_DST_ALPHA : SDL_GPU_BLENDFACTOR_ZERO) : SDL_GPU_BLENDFACTOR_ONE_MINUS_DST_COLOR;
        return forAlpha ? SDL_GPU_BLENDFACTOR_ONE_MINUS_SRC_ALPHA : SDL_GPU_BLENDFACTOR_ONE_MINUS_SRC_COLOR;
    case 4: return SDL_GPU_BLENDFACTOR_SRC_ALPHA;
    case 5: return SDL_GPU_BLENDFACTOR_ONE_MINUS_SRC_ALPHA;
    case 6: return hasAlpha ? SDL_GPU_BLENDFACTOR_DST_ALPHA : SDL_GPU_BLENDFACTOR_ONE;
    default: return hasAlpha ? SDL_GPU_BLENDFACTOR_ONE_MINUS_DST_ALPHA : SDL_GPU_BLENDFACTOR_ZERO;
    }
}

// Pipeline key bits
constexpr u32 kBlend = 1u << 0, kBlendSub = 1u << 1;  // src << 2, dst << 5
constexpr u32 kColorW = 1u << 8, kAlphaW = 1u << 9, kHasAlpha = 1u << 10;
constexpr u32 kZEnable = 1u << 11;                    // func << 12
constexpr u32 kZWrite = 1u << 15;
constexpr u32 kLogicZero = 1u << 16;
constexpr u32 kZTex = 1u << 17;
constexpr u32 kGpuXfKey = 1u << 20;  // tier in bits 21-22
constexpr u32 kDstAlphaConst = 1u << 23;  // blended draw whose EFB alpha is a constant
constexpr u32 kDstAlphaZero = 1u << 24;   // same, constant zero, while the blend reads the source alpha
constexpr u32 kCullBack = 1u << 25, kCullFront = 1u << 26;  // GX face culling

}  // namespace

GpuRenderer::GpuRenderer(WiiMemory& mem) : GxBackend(mem) {}

void GpuRenderer::setPreferredDriver(const std::string& driver) { gPreferredDriver = driver; }
void GpuRenderer::setGpuClip(bool on) { gGpuClip = on; }

namespace {
SDL_GPUDevice* gSharedDevice = nullptr;
std::string gSharedDriver;

std::string wantedDriver() {
    std::string want = gPreferredDriver;
    if (const char* e = std::getenv("G2C_GPU_DRIVER")) want = e;
#ifdef _WIN32
    if (want.empty() || want == "auto") {
        char exe[MAX_PATH] = {};
        GetModuleFileNameA(nullptr, exe, MAX_PATH);
        std::string dll = exe;
        dll = dll.substr(0, dll.find_last_of("\\/") + 1) + "dxcompiler.dll";
        want = GetFileAttributesA(dll.c_str()) != INVALID_FILE_ATTRIBUTES ? "vulkan" : "direct3d12";
    }
#else
    want = "vulkan";
#endif
    return want;
}

SDL_GPUDevice* createDevice(const std::string& driver, std::string& err) {
    if (!SDL_InitSubSystem(SDL_INIT_VIDEO)) {
        err = std::string("SDL_InitSubSystem: ") + SDL_GetError();
        return nullptr;
    }
    const SDL_PropertiesID props = SDL_CreateProperties();
    SDL_SetBooleanProperty(props, SDL_PROP_GPU_DEVICE_CREATE_DEBUGMODE_BOOLEAN, std::getenv("G2C_GPU_DEBUG") != nullptr);
    // G2C_GPU_LOW_POWER=1 (tests): the integrated GPU on a laptop that also has a discrete one.
    SDL_SetBooleanProperty(props, SDL_PROP_GPU_DEVICE_CREATE_PREFERLOWPOWER_BOOLEAN, std::getenv("G2C_GPU_LOW_POWER") != nullptr);
    SDL_SetBooleanProperty(props, driver == "vulkan" ? SDL_PROP_GPU_DEVICE_CREATE_SHADERS_SPIRV_BOOLEAN : SDL_PROP_GPU_DEVICE_CREATE_SHADERS_DXBC_BOOLEAN, true);
    SDL_SetStringProperty(props, SDL_PROP_GPU_DEVICE_CREATE_NAME_STRING, driver.c_str());
    SDL_GPUDevice* dev = SDL_CreateGPUDeviceWithProperties(props);
    SDL_DestroyProperties(props);
    if (!dev) err = "SDL_CreateGPUDevice (" + driver + "): " + SDL_GetError();
    return dev;
}
}  // namespace

SDL_GPUDevice* GpuRenderer::openDevice(std::string& driver, std::string& err) {
    driver = wantedDriver();
    SDL_GPUDevice* dev = createDevice(driver, err);
#ifdef _WIN32
    if (!dev && driver != "direct3d12") {
        gDriverFallback = driver + " could not start (" + err + "), Direct3D 12 used instead";
        err.clear();
        driver = "direct3d12";
        dev = createDevice(driver, err);
    }
#endif
    return dev;
}

void GpuRenderer::setSharedDevice(SDL_GPUDevice* dev, const std::string& driver) { gSharedDevice = dev, gSharedDriver = driver; }

SDL_GPUShader* GpuRenderer::makeShader(SDL_GPUDevice* dev, bool spirv, SDL_GPUShaderStage stage, const std::string& hlsl, const std::uint32_t* spv,
                                       std::size_t spvBytes, u32 samplers, u32 uniforms, u32 storageBuffers, const char* what, std::string& err) {
    SDL_GPUShaderCreateInfo ci{};
    std::vector<u8> code;
    if (spirv) {
        ci.code = reinterpret_cast<const u8*>(spv);
        ci.code_size = spvBytes;
        ci.format = SDL_GPU_SHADERFORMAT_SPIRV;
    } else {
#ifdef _WIN32
        if (!compileHlsl(hlsl.c_str(), stage == SDL_GPU_SHADERSTAGE_VERTEX ? "vs_5_1" : "ps_5_1", code, err)) return nullptr;
        ci.code = code.data();
        ci.code_size = code.size();
        ci.format = SDL_GPU_SHADERFORMAT_DXBC;
#else
        err = "this build only has SPIR-V shaders";
        return nullptr;
#endif
    }
    ci.entrypoint = "main";
    ci.stage = stage;
    ci.num_samplers = samplers;
    ci.num_uniform_buffers = uniforms;
    ci.num_storage_buffers = storageBuffers;
    SDL_GPUShader* s = SDL_CreateGPUShader(dev, &ci);
    if (!s && err.empty()) err = std::string("SDL_CreateGPUShader (") + what + "): " + SDL_GetError();
    return s;
}

// The setting (or G2C_GPU_DRIVER) picks the API. "auto" on Windows is Vulkan when dxcompiler.dll
// is next to the executable (its specialised TEV shaders ran 55% faster than Direct3D 12's on a
// small Intel iGPU, and the same on an RTX 4060), else Direct3D 12; elsewhere it is Vulkan. If
// Vulkan cannot start on Windows, Direct3D 12 is used instead and name() says why.
std::unique_ptr<GpuRenderer> GpuRenderer::create(WiiMemory& mem, std::string& err) {
    const std::string want = gSharedDevice ? gSharedDriver : wantedDriver();
    std::unique_ptr<GpuRenderer> r(new GpuRenderer(mem));
    if (!r->init(want, err)) {
#ifdef _WIN32
        if (want == "direct3d12" || gSharedDevice) return nullptr;
        const std::string why = err;
        gDriverFallback = want + " could not start (" + why + "), Direct3D 12 used instead";
        err.clear();
        r.reset(new GpuRenderer(mem));
        if (!r->init("direct3d12", err)) return nullptr;
        r->mDriver = "SDL GPU (direct3d12; " + want + " unavailable: " + why + ")";
#else
        return nullptr;
#endif
    }
    r->loadPipelineCache();
    // G2C_RES_SCALE=<sx>,<sy> (testing): internal resolution from the start.
    if (const char* e = std::getenv("G2C_RES_SCALE")) {
        float sx = 1, sy = 1;
        if (std::sscanf(e, "%f,%f", &sx, &sy) == 2) r->setResolutionScale(sx, sy);
    }
    return r;
}

// Creates the pipelines earlier runs needed, so the first use in play doesn't hitch.
void GpuRenderer::loadPipelineCache() {
    if (const char* e = std::getenv("G2C_PIPELINE_CACHE")) mPipelineCache = e;
    else if (const char* a = std::getenv("APPDATA")) mPipelineCache = std::string(a) + "/Galaxy2Coop/pipelines.txt";
    if (mPipelineCache.empty()) return;
    std::ifstream f(mPipelineCache);
    u32 key;
    mLoadingPipelines = true;
    while (f >> key) pipeline(key);
    mLoadingPipelines = false;
}

static bool s19On();
static bool vbOnce();
static bool listOn();
static bool heapRecOn();

bool GpuRenderer::init(const std::string& driver, std::string& err) {
    const bool vulkan = driver == "vulkan";
    if (gSharedDevice) {
        mDev = gSharedDevice, mOwnDevice = false;
    } else if (!(mDev = createDevice(driver, err))) {
        return false;
    }
    mSpirv = vulkan && (SDL_GetGPUShaderFormats(mDev) & SDL_GPU_SHADERFORMAT_SPIRV);
    mDriver = std::string("SDL GPU (") + SDL_GetGPUDeviceDriver(mDev) + ")";
    // Pictures go straight to the window when it shares the device; frame dumps (tests) and
    // G2C_XFB_CPU=1 read them back instead.
    mDirect = !mOwnDevice && !std::getenv("G2C_DUMP_FRAMES") && !std::getenv("G2C_XFB_CPU");
    if (const char* e = std::getenv("G2C_GPU_IN_FLIGHT")) mInFlightMax = static_cast<std::size_t>(std::atoi(e)), mInFlightFixed = true;
    if (const char* e = std::getenv("G2C_GPU_HELD_MB")) mHeldMax = static_cast<std::size_t>(std::atoll(e)) << 20;
    // One shader: SPIR-V built ahead of time (tools/build_spirv.py) for Vulkan, the same HLSL
    // compiled now by the system compiler for Direct3D 12.
    const auto shader = [&](SDL_GPUShaderStage stage, const std::string& hlsl, const std::uint32_t* spirv, std::size_t spirvBytes, u32 samplers, u32 uniforms,
                            u32 storageBuffers, const char* what) -> SDL_GPUShader* {
        return makeShader(mDev, mSpirv, stage, hlsl, spirv, spirvBytes, samplers, uniforms, storageBuffers, what, err);
    };
    constexpr SDL_GPUShaderStage VS = SDL_GPU_SHADERSTAGE_VERTEX, PS = SDL_GPU_SHADERSTAGE_FRAGMENT;
    {
        const std::uint32_t* const xf[4] = {gpu_spirv::kVsXf0, gpu_spirv::kVsXf2, gpu_spirv::kVsXf4, gpu_spirv::kVsXf8};
        const std::size_t xfSize[4] = {sizeof(gpu_spirv::kVsXf0), sizeof(gpu_spirv::kVsXf2), sizeof(gpu_spirv::kVsXf4), sizeof(gpu_spirv::kVsXf8)};
        // G2C_XF_DRAWROW=0: each GPU-XF draw pushes its own 32-byte header (the shader below).
        // Only the set in use is made: D3D12 compiles each at start, ~0.8 s apiece with FXC.
        const char* dr = std::getenv("G2C_XF_DRAWROW");
        mDrawRow = s19On() && !(dr && dr[0] == '0');
        for (u32 t = 0; t < 4 && !mDrawRow; t++) {
            const std::string src = std::string("#define NTEX ") + (t == 0 ? "0" : t == 1 ? "2" : t == 2 ? "4" : "8") + "\n" + gpu_shaders::kVertexXf;
            if (!(mVsXf[t] = shader(VS, src, xf[t], xfSize[t], 0, 1, 1, "XF vertex"))) return false;
        }
        const std::uint32_t* const xr[4] = {gpu_spirv::kVsXfR0, gpu_spirv::kVsXfR2, gpu_spirv::kVsXfR4, gpu_spirv::kVsXfR8};
        const std::size_t xrSize[4] = {sizeof(gpu_spirv::kVsXfR0), sizeof(gpu_spirv::kVsXfR2), sizeof(gpu_spirv::kVsXfR4), sizeof(gpu_spirv::kVsXfR8)};
        for (u32 t = 0; t < 4 && mDrawRow; t++) {
            const std::string src = std::string("#define DRAWROW 1\n#define NTEX ") + (t == 0 ? "0" : t == 1 ? "2" : t == 2 ? "4" : "8") + "\n" + gpu_shaders::kVertexXf;
            if (!(mVsXfR[t] = shader(VS, src, xr[t], xrSize[t], 0, 1, 1, "XF vertex (draw row)"))) return false;
        }
        if (mDrawRow) {
            SDL_GPUBufferCreateInfo bi{};
            bi.usage = SDL_GPU_BUFFERUSAGE_VERTEX;
            bi.size = kIotaRows * 4;
            mIota = SDL_CreateGPUBuffer(mDev, &bi);
            SDL_GPUTransferBufferCreateInfo ti{};
            ti.usage = SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD;
            ti.size = bi.size;
            SDL_GPUTransferBuffer* tb = mIota ? SDL_CreateGPUTransferBuffer(mDev, &ti) : nullptr;
            u32* m = tb ? static_cast<u32*>(SDL_MapGPUTransferBuffer(mDev, tb, false)) : nullptr;
            SDL_GPUCommandBuffer* c = m ? SDL_AcquireGPUCommandBuffer(mDev) : nullptr;
            if (!c) {
                if (m) SDL_UnmapGPUTransferBuffer(mDev, tb);
                if (tb) SDL_ReleaseGPUTransferBuffer(mDev, tb);
                err = std::string("the draw row buffer: ") + SDL_GetError();
                return false;
            }
            for (u32 i = 0; i < kIotaRows; i++) m[i] = i;
            SDL_UnmapGPUTransferBuffer(mDev, tb);
            SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(c);
            SDL_GPUTransferBufferLocation src{tb, 0};
            SDL_GPUBufferRegion dst{mIota, 0, bi.size};
            SDL_UploadToGPUBuffer(cp, &src, &dst, false);
            SDL_EndGPUCopyPass(cp);
            SDL_SubmitGPUCommandBuffer(c);
            SDL_ReleaseGPUTransferBuffer(mDev, tb);
        }
    }
    {
        // GPU XF is the default; G2C_GPU_XF=0 keeps the CPU transform path.
        const char* gx = std::getenv("G2C_GPU_XF");
        mGpuXf = !(gx && std::string(gx) == "0") && !std::getenv("G2C_DRAWLOG") && !std::getenv("G2C_DRAWLOG_VI") && !std::getenv("G2C_DRAWLOG_SEC");
    }
    {
        const std::uint32_t* const tier[3] = {gpu_spirv::kVs2, gpu_spirv::kVs4, gpu_spirv::kVs8};
        const std::size_t tierSize[3] = {sizeof(gpu_spirv::kVs2), sizeof(gpu_spirv::kVs4), sizeof(gpu_spirv::kVs8)};
        for (u32 t = 0; t < 3; t++) {
            const std::string src = std::string("#define NTC ") + (t == 0 ? "2" : t == 1 ? "4" : "8") + "\n" + gpu_shaders::kVertex;
            if (!(mVsTier[t] = shader(VS, src, tier[t], tierSize[t], 0, 0, 0, "vertex"))) return false;
        }
    }
    mVs = shader(VS, std::string("#define NTC 8\n") + gpu_shaders::kVertex, gpu_spirv::kVs8, sizeof(gpu_spirv::kVs8), 0, 0, 0, "vertex");
    mPs = mVs ? shader(PS, gpu_shaders::kPixel, gpu_spirv::kPs, sizeof(gpu_spirv::kPs), 8, 1, 0, "pixel") : nullptr;
    mPsZ = mPs ? shader(PS, std::string("#define ZTEX 1\n") + gpu_shaders::kPixel, gpu_spirv::kPsZ, sizeof(gpu_spirv::kPsZ), 8, 1, 0, "pixel with Z") : nullptr;
    if (!mVs || !mPs || !mPsZ) return false;
    mSpec = std::make_unique<TevSpecializer>(mSpirv, gpu_shaders::kPixel, gpu_spirv::kSourceHash);
    if (mSpec->available()) mPipeThread = std::thread([this] { guardedThread("the shader pipeline thread", [this] { pipelineThread(); }); });
    auto makeTex = [&](SDL_GPUTextureFormat fmt, SDL_GPUTextureUsageFlags usage, u32 w, u32 h) {
        SDL_GPUTextureCreateInfo ti{};
        ti.type = SDL_GPU_TEXTURETYPE_2D;
        ti.format = fmt;
        ti.usage = usage;
        ti.width = w;
        ti.height = h;
        ti.layer_count_or_depth = 1;
        ti.num_levels = 1;
        return SDL_CreateGPUTexture(mDev, &ti);
    };
    {
        mCopyVs = shader(VS, gpu_shaders::kCopyVertex, gpu_spirv::kCopyVs, sizeof(gpu_spirv::kCopyVs), 0, 0, 0, "EFB copy vertex");
        mCopyPs = mCopyVs ? shader(PS, gpu_shaders::kCopyPixel, gpu_spirv::kCopyPs, sizeof(gpu_spirv::kCopyPs), 2, 1, 0, "EFB copy pixel") : nullptr;
        SDL_GPUColorTargetDescription ct{};
        ct.format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
        SDL_GPUGraphicsPipelineCreateInfo pi{};
        pi.vertex_shader = mCopyVs;
        pi.fragment_shader = mCopyPs;
        pi.primitive_type = SDL_GPU_PRIMITIVETYPE_TRIANGLELIST;
        pi.rasterizer_state.cull_mode = SDL_GPU_CULLMODE_NONE;
        pi.target_info.color_target_descriptions = &ct;
        pi.target_info.num_color_targets = 1;
        mCopyPipe = mCopyVs && mCopyPs ? SDL_CreateGPUGraphicsPipeline(mDev, &pi) : nullptr;
        mUnscalePs = mCopyVs ? shader(PS, gpu_shaders::kUnscalePixel, gpu_spirv::kUnscalePs, sizeof(gpu_spirv::kUnscalePs), 2, 1, 0, "EFB unscale pixel") : nullptr;
        if (mUnscalePs) {
            SDL_GPUColorTargetDescription ut[2]{};
            ut[0].format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
            ut[1].format = SDL_GPU_TEXTUREFORMAT_R32_FLOAT;
            SDL_GPUGraphicsPipelineCreateInfo up = pi;
            up.fragment_shader = mUnscalePs;
            up.target_info.color_target_descriptions = ut;
            up.target_info.num_color_targets = 2;
            mUnscalePipe = SDL_CreateGPUGraphicsPipeline(mDev, &up);
            mSnapColorTex = makeTex(SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM, SDL_GPU_TEXTUREUSAGE_COLOR_TARGET, EFB_W, EFB_H);
            mSnapDepthTex = makeTex(SDL_GPU_TEXTUREFORMAT_R32_FLOAT, SDL_GPU_TEXTUREUSAGE_COLOR_TARGET, EFB_W, EFB_H);
        }
        mDepthPs = mCopyVs ? shader(PS, gpu_shaders::kDepthPixel, gpu_spirv::kDepthPs, sizeof(gpu_spirv::kDepthPs), 1, 1, 0, "EFB depth read") : nullptr;
        if (mDepthPs) {
            SDL_GPUColorTargetDescription dt{};
            dt.format = SDL_GPU_TEXTUREFORMAT_R32_FLOAT;
            SDL_GPUGraphicsPipelineCreateInfo dp = pi;
            dp.fragment_shader = mDepthPs;
            dp.target_info.color_target_descriptions = &dt;
            mDepthPipe = SDL_CreateGPUGraphicsPipeline(mDev, &dp);
        }
        SDL_GPUSamplerCreateInfo sc{};
        mPointSampler = SDL_CreateGPUSampler(mDev, &sc);
        mXfbTex = makeTex(SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM, SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER, 1024, 1024);
        if (!mCopyPipe || !mPointSampler || !mXfbTex) {
            err = std::string("EFB copy pipeline: ") + SDL_GetError();
            return false;
        }
        for (XfbSlot& x : mXfb) {
            SDL_GPUTransferBufferCreateInfo xb{};
            xb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
            xb.size = 1024 * 1024 * 4;
            x.buf = SDL_CreateGPUTransferBuffer(mDev, &xb);
        }
        const char* ram = std::getenv("G2C_EFB_COPY_RAM");
        mCopyToRam = ram && std::string(ram) == "1";
    }
    // Depth for EFB copies and peeks: read from the depth buffer itself (sampled), so passes draw one
    // colour target; or an R32F copy that every pass writes (mirror mode). The depth buffer is not
    // SAMPLER then: that alone would change what each pass end does.
    const char* zm = std::getenv("G2C_GPU_ZMIRROR");
    const bool canSample = mUnscalePipe && mSnapColorTex && mSnapDepthTex && mDepthPipe &&
                           SDL_GPUTextureSupportsFormat(mDev, SDL_GPU_TEXTUREFORMAT_D32_FLOAT, SDL_GPU_TEXTURETYPE_2D,
                                                        SDL_GPU_TEXTUREUSAGE_DEPTH_STENCIL_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER);
    mZVerify = canSample && std::getenv("G2C_GPU_ZVERIFY") != nullptr;
    mZMirror = !canSample || mZVerify || (zm && std::string(zm) == "1");
    mZWhy = !canSample ? "depth can't be sampled here" : mZVerify ? "G2C_GPU_ZVERIFY" : "G2C_GPU_ZMIRROR=1";
    if (mZVerify) mPeekFrames.store(kPeekKeep);  // snapshots (and so their checks) from the start
    mEfbColor = makeTex(SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM, SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER, EFB_W, EFB_H);
    if (mZMirror) mEfbDepthMirror = makeTex(SDL_GPU_TEXTUREFORMAT_R32_FLOAT, SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER, EFB_W, EFB_H);
    mEfbDepth = makeTex(SDL_GPU_TEXTUREFORMAT_D32_FLOAT, efbDepthUsage(), EFB_W, EFB_H);
    mWhite = makeTex(SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM, SDL_GPU_TEXTUREUSAGE_SAMPLER, 1, 1);
    mPuffTex = makeTex(SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM, SDL_GPU_TEXTUREUSAGE_SAMPLER, 32, 32);
    mSparkTex = makeTex(SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM, SDL_GPU_TEXTUREUSAGE_SAMPLER, 32, 32);
    if (!mEfbColor || !mEfbDepth || (mZMirror && !mEfbDepthMirror) || !mWhite) {
        err = std::string("SDL_CreateGPUTexture: ") + SDL_GetError();
        return false;
    }
    SDL_GPUTransferBufferCreateInfo tb{};
    tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
    tb.size = EFB_W * EFB_H * 8;
    mDown = SDL_CreateGPUTransferBuffer(mDev, &tb);
    if (!mDown) {
        err = std::string("SDL_CreateGPUTransferBuffer: ") + SDL_GetError();
        return false;
    }
    // First flush clears the EFB (colour 0, depth far) and fills the 1x1 white texture.
    mStage.resize(4, 0xFF);
    mUploads.push_back({mWhite, 0, 1, 1, 0});
    // the native sprites' textures, made here: a soft round puff, and a four-pointed sparkle
    // (white, coloured by the vertex colour; alpha the shape)
    for (int which = 0; which < 2; which++) {
        SDL_GPUTexture* t = which ? mSparkTex : mPuffTex;
        if (!t) continue;
        const std::size_t off = align512(mStage.size());
        mStage.resize(off + 32 * 32 * 4, 0);
        for (int y = 0; y < 32; y++)
            for (int x = 0; x < 32; x++) {
                const float dx = (x + 0.5f) / 16.0f - 1.0f, dy = (y + 0.5f) / 16.0f - 1.0f;
                const float r = std::sqrt(dx * dx + dy * dy);
                float a;
                if (!which) {
                    a = std::clamp(1.0f - r, 0.0f, 1.0f);
                    a = a * a * (3.0f - 2.0f * a);  // smooth edge
                } else {
                    const float ax = std::fabs(dx), ay = std::fabs(dy);
                    const float ray = std::max(std::clamp(1.0f - ay * 7.0f, 0.0f, 1.0f) * (1.0f - ax), std::clamp(1.0f - ax * 7.0f, 0.0f, 1.0f) * (1.0f - ay));
                    a = std::clamp(std::max(ray, std::clamp(1.0f - r * 2.5f, 0.0f, 1.0f)), 0.0f, 1.0f);
                }
                u8* px = &mStage[off + (static_cast<std::size_t>(y) * 32 + x) * 4];
                px[0] = px[1] = px[2] = 255;
                px[3] = static_cast<u8>(a * 255.0f + 0.5f);
            }
        mUploads.push_back({t, 0, 32, 32, off});
    }
    return true;
}

GpuRenderer::~GpuRenderer() {
    if (!mDev) return;
    if (mPipeThread.joinable()) {
        {
            std::lock_guard<std::mutex> g(mPipeLock);
            mPipeStop = true;
        }
        mPipeWake.notify_all();
        mPipeThread.join();
        for (auto& [k, p] : mPipeDone) if (p) SDL_ReleaseGPUGraphicsPipeline(mDev, p);
    }
    submitPending();
    SDL_WaitForGPUIdle(mDev);
    for (auto& [f, bytes] : mInFlight) SDL_ReleaseGPUFence(mDev, f);
    for (auto& [k, p] : mPipelines) if (p) SDL_ReleaseGPUGraphicsPipeline(mDev, p);
    for (SpecShader& s : mSpecShaders) if (s.shader) SDL_ReleaseGPUShader(mDev, s.shader);
    for (auto& [k, t] : mTextures) if (t.tex) SDL_ReleaseGPUTexture(mDev, t.tex);
    for (SDL_GPUTexture* t : mRelease) SDL_ReleaseGPUTexture(mDev, t);
    for (auto& [k, s] : mSamplers) if (s) SDL_ReleaseGPUSampler(mDev, s);
    for (SDL_GPUTexture* t : {mEfbColor, mEfbDepthMirror, mEfbDepth, mWhite, mPuffTex, mSparkTex}) if (t) SDL_ReleaseGPUTexture(mDev, t);
    for (auto& [k, e] : mEfbCopies) if (e.tex) SDL_ReleaseGPUTexture(mDev, e.tex);
    for (XfbSlot& x : mXfb) {
        if (x.fence) SDL_ReleaseGPUFence(mDev, x.fence);
        if (x.buf) SDL_ReleaseGPUTransferBuffer(mDev, x.buf);
    }
    if (mXfbTex) SDL_ReleaseGPUTexture(mDev, mXfbTex);
    if (mCopyPipe) SDL_ReleaseGPUGraphicsPipeline(mDev, mCopyPipe);
    if (mUnscalePipe) SDL_ReleaseGPUGraphicsPipeline(mDev, mUnscalePipe);
    if (mUnscalePs) SDL_ReleaseGPUShader(mDev, mUnscalePs);
    if (mDepthPipe) SDL_ReleaseGPUGraphicsPipeline(mDev, mDepthPipe);
    if (mDepthPs) SDL_ReleaseGPUShader(mDev, mDepthPs);
    if (mDepthRead) SDL_ReleaseGPUTexture(mDev, mDepthRead);
    if (mSnapColorTex) SDL_ReleaseGPUTexture(mDev, mSnapColorTex);
    if (mSnapDepthTex) SDL_ReleaseGPUTexture(mDev, mSnapDepthTex);
    if (mPointSampler) SDL_ReleaseGPUSampler(mDev, mPointSampler);
    if (mCopyVs) SDL_ReleaseGPUShader(mDev, mCopyVs);
    if (mCopyPs) SDL_ReleaseGPUShader(mDev, mCopyPs);
    if (mVbo) SDL_ReleaseGPUBuffer(mDev, mVbo);
    if (mVtxHeap) SDL_ReleaseGPUBuffer(mDev, mVtxHeap);
    if (mUp) SDL_ReleaseGPUTransferBuffer(mDev, mUp);
    if (mRawMap) SDL_UnmapGPUTransferBuffer(mDev, mRawUp);
    if (mRawUp) SDL_ReleaseGPUTransferBuffer(mDev, mRawUp);
    if (mRawVbo) SDL_ReleaseGPUBuffer(mDev, mRawVbo);
    if (mReplayUp) SDL_ReleaseGPUTransferBuffer(mDev, mReplayUp);
    if (mReplayVbo) SDL_ReleaseGPUBuffer(mDev, mReplayVbo);
    if (mReplayIbo) SDL_ReleaseGPUBuffer(mDev, mReplayIbo);
    if (mDown) SDL_ReleaseGPUTransferBuffer(mDev, mDown);
    if (mZVerifyDown) SDL_ReleaseGPUTransferBuffer(mDev, mZVerifyDown);
    if (mSnapFence) SDL_ReleaseGPUFence(mDev, mSnapFence);
    unmapSnapshotLocked();
    for (SDL_GPUTransferBuffer* b : mSnapDown) if (b) SDL_ReleaseGPUTransferBuffer(mDev, b);
    if (mVs) SDL_ReleaseGPUShader(mDev, mVs);
    for (SDL_GPUShader* v : mVsTier) if (v) SDL_ReleaseGPUShader(mDev, v);
    for (SDL_GPUShader* v : mVsXf) if (v) SDL_ReleaseGPUShader(mDev, v);
    for (SDL_GPUShader* v : mVsXfR) if (v) SDL_ReleaseGPUShader(mDev, v);
    if (mIota) SDL_ReleaseGPUBuffer(mDev, mIota);
    if (mIbo) SDL_ReleaseGPUBuffer(mDev, mIbo);
    if (mXfBuf) SDL_ReleaseGPUBuffer(mDev, mXfBuf);
    if (mPs) SDL_ReleaseGPUShader(mDev, mPs);
    if (mPsZ) SDL_ReleaseGPUShader(mDev, mPsZ);
    for (Picture& p : mPics) if (p.tex) SDL_ReleaseGPUTexture(mDev, p.tex);
    if (mOwnDevice) SDL_DestroyGPUDevice(mDev);
}

// ------------------------------------------------------------------ resources
void GpuRenderer::logStartupInfo() {
    if (!log) return;
    const char* env = std::getenv("G2C_GPU_DRIVER");
    std::string line = std::string("[gx] graphics API: ") + SDL_GetGPUDeviceDriver(mDev) + " (setting: " + (gPreferredDriver.empty() ? "auto" : gPreferredDriver);
    if (env) line += std::string(", G2C_GPU_DRIVER=") + env;
    line += ")";
    if (!gDriverFallback.empty()) line += "; " + gDriverFallback;
    log(line);
#ifdef _WIN32
    // Every adapter with its driver's version (DXGI), as the crash reports list them.
    IDXGIFactory1* factory = nullptr;
    if (SUCCEEDED(CreateDXGIFactory1(__uuidof(IDXGIFactory1), reinterpret_cast<void**>(&factory))) && factory) {
        IDXGIAdapter1* a = nullptr;
        for (UINT i = 0; factory->EnumAdapters1(i, &a) != DXGI_ERROR_NOT_FOUND; i++) {
            DXGI_ADAPTER_DESC1 d{};
            a->GetDesc1(&d);
            char name[128] = {};
            WideCharToMultiByte(CP_UTF8, 0, d.Description, -1, name, sizeof name - 1, nullptr, nullptr);
            LARGE_INTEGER drv{};
            char version[48] = "unknown";
            if (SUCCEEDED(a->CheckInterfaceSupport(__uuidof(IDXGIDevice), &drv)))
                std::snprintf(version, sizeof version, "%u.%u.%u.%u", HIWORD(drv.HighPart), LOWORD(drv.HighPart), HIWORD(drv.LowPart), LOWORD(drv.LowPart));
            char b[320];
            std::snprintf(b, sizeof b, "[gx] GPU %u: %s%s, driver %s, %llu MB", i, name, d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE ? " (software)" : "", version,
                          static_cast<unsigned long long>(d.DedicatedVideoMemory >> 20));
            log(b);
            a->Release();
        }
        factory->Release();
    }
#endif
    line = std::string("[gx] shaders: ") + (mSpirv ? "SPIR-V, built with the game" : "DXBC, compiled at start by d3dcompiler_47.dll") + "; per-material TEV shaders: ";
    if (mSpec && mSpec->available()) line += mSpirv ? "on (dxcompiler.dll)" : "on (d3dcompiler_47.dll)";
    else line += "off, " + (mSpec && !mSpec->unavailableWhy().empty() ? mSpec->unavailableWhy() : std::string("no compiler")) + ": the one general shader draws everything";
    log(line);
    char b[200];
    std::snprintf(b, sizeof b, "[gx] pictures: %s, internal resolution %ux%u", mDirect ? "straight to the window" : "read back from the GPU", mEfbPW, mEfbPH);
    log(b);
    pictureSelfTest();
}

// A known colour through the copy that makes every picture shown (the EFB -> picture conversion,
// kCopyPixel as RGBA8), read back: some players' GPUs show the game's picture as its red channel
// in grey, and this says in their log whether that copy is where the colour goes.
void GpuRenderer::pictureSelfTest() {
    if (!log || !mCopyPipe || !mEfbColor) return;
    static constexpr u8 kSent[3] = {40, 170, 230};
    SDL_GPUTextureCreateInfo ti{};
    ti.type = SDL_GPU_TEXTURETYPE_2D;
    ti.format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
    ti.usage = SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER;
    ti.width = ti.height = 4;
    ti.layer_count_or_depth = 1, ti.num_levels = 1;
    SDL_GPUTexture* out = SDL_CreateGPUTexture(mDev, &ti);
    SDL_GPUTransferBufferCreateInfo tb{};
    tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
    tb.size = 4 * 4 * 4;
    SDL_GPUTransferBuffer* down = SDL_CreateGPUTransferBuffer(mDev, &tb);
    SDL_GPUCommandBuffer* cmd = out && down ? SDL_AcquireGPUCommandBuffer(mDev) : nullptr;
    std::string result = "could not run";
    if (cmd) {
        // the EFB (nothing is drawn yet) cleared to the colour
        SDL_GPUColorTargetInfo efb{};
        efb.texture = mEfbColor;
        efb.load_op = SDL_GPU_LOADOP_CLEAR;
        efb.store_op = SDL_GPU_STOREOP_STORE;
        efb.clear_color = {kSent[0] / 255.0f, kSent[1] / 255.0f, kSent[2] / 255.0f, 1.0f};
        SDL_EndGPURenderPass(SDL_BeginGPURenderPass(cmd, &efb, 1, nullptr));
        // the copy, as efbCopy() sets it up for a picture
        const struct {
            s32 src[4];
            u32 fmt[4];
        } cu = {{0, 0, 0, 0}, {CF_RGBA8, 1u, mEfbPW - 1, mEfbPH - 1}};
        SDL_GPUColorTargetInfo ct{};
        ct.texture = out;
        ct.load_op = SDL_GPU_LOADOP_DONT_CARE;
        ct.store_op = SDL_GPU_STOREOP_STORE;
        SDL_GPURenderPass* rp = SDL_BeginGPURenderPass(cmd, &ct, 1, nullptr);
        SDL_BindGPUGraphicsPipeline(rp, mCopyPipe);
        // (the colour copy never reads t1; without the R32F mirror, bind the colour target there)
        SDL_GPUTextureSamplerBinding tsb[2] = {{mEfbColor, mPointSampler}, {mZMirror ? mEfbDepthMirror : mEfbColor, mPointSampler}};
        SDL_BindGPUFragmentSamplers(rp, 0, tsb, 2);
        SDL_PushGPUFragmentUniformData(cmd, 0, &cu, sizeof(cu));
        SDL_DrawGPUPrimitives(rp, 3, 1, 0, 0);
        SDL_EndGPURenderPass(rp);
        SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
        SDL_GPUTextureRegion src{};
        src.texture = out;
        src.w = src.h = 4, src.d = 1;
        SDL_GPUTextureTransferInfo dst{down, 0, 4, 4};
        SDL_DownloadFromGPUTexture(cp, &src, &dst);
        SDL_EndGPUCopyPass(cp);
        SDL_GPUFence* f = SDL_SubmitGPUCommandBufferAndAcquireFence(cmd);
        if (f) {
            SDL_WaitForGPUFences(mDev, true, &f, 1);
            SDL_ReleaseGPUFence(mDev, f);
            if (const u8* px = static_cast<const u8*>(SDL_MapGPUTransferBuffer(mDev, down, false))) {
                const u8* c = px + (1 * 4 + 1) * 4;  // a pixel inside
                const bool ok = std::abs(c[0] - kSent[0]) <= 1 && std::abs(c[1] - kSent[1]) <= 1 && std::abs(c[2] - kSent[2]) <= 1;
                char b[200];
                std::snprintf(b, sizeof b, "sent %u %u %u, got %u %u %u (alpha %u): %s", kSent[0], kSent[1], kSent[2], c[0], c[1], c[2], c[3],
                              ok ? "ok" : c[0] == c[1] && c[1] == c[2] ? "WRONG, grey: this GPU or driver turns the game's picture grey here" : "WRONG colours");
                result = b;
                SDL_UnmapGPUTransferBuffer(mDev, down);
            }
        }
    }
    if (down) SDL_ReleaseGPUTransferBuffer(mDev, down);
    if (out) SDL_ReleaseGPUTexture(mDev, out);
    log("[gx] picture copy self-test: " + result);
}

std::string GpuRenderer::specStats() const {
    if (!mSpec || !mSpec->available()) return "TEV shaders: ubershader only (no compiler for specialised ones)";
    u32 ready = 0;
    for (const SpecShader& s : mSpecShaders) ready += s.shader != nullptr;
    char b[160];
    std::snprintf(b, sizeof(b), "TEV shaders: %u structures seen, %u specialised in use (%llu compiled, %llu from disk, %llu failed)", static_cast<u32>(mSpecShaders.size()), ready,
                  static_cast<unsigned long long>(mSpec->compiled), static_cast<unsigned long long>(mSpec->fromDisk), static_cast<unsigned long long>(mSpec->failed));
    return b;
}

// The specialised pixel shader for a draw's TEV structure, or 0 (ubershader) while it is being
// compiled or if it cannot be built. Shader objects are created here, on the render thread.
u32 GpuRenderer::specShader(const TevUniforms& u) {
    if (!mSpec || !mSpec->available()) return 0;
    TevSpecConfig c;
    c.stages = u.gen[0];
    c.alphaFn = u.gen[1] & 0xFF0000u;
    c.mode = u.gen[2] & 0x100FFu;
    c.ind = u.ind[0];
    std::memcpy(c.stage, u.stage, sizeof(c.stage));  // rows past numStages are zero
    std::memcpy(c.swap, u.swap, sizeof(c.swap));
    const u64 key = c.key();
    u32 id;
    if (auto it = mSpecIds.find(key); it != mSpecIds.end()) {
        id = it->second;
    } else {
        mSpecShaders.push_back({c});
        id = static_cast<u32>(mSpecShaders.size());
        mSpecIds.emplace(key, id);
    }
    SpecShader& s = mSpecShaders[id - 1];
    if (s.shader) return id;
    if (s.dead || !(s.cfg == c)) return 0;
    const std::vector<u8>* code = nullptr;
    switch (mSpec->lookup(c, &code)) {
    case TevSpecializer::State::Pending: return 0;
    case TevSpecializer::State::Failed:
        s.dead = true;
        // (the first few: a player's log then shows that the general shader is drawing, and why)
        if (log && mSpecFailLogged < 3) {
            mSpecFailLogged++;
            log("[gx] a per-material TEV shader could not be built, the general shader draws it: " + mSpec->firstError());
        }
        return 0;
    default: break;
    }
    SDL_GPUShaderCreateInfo ci{};
    ci.code = code->data();
    ci.code_size = code->size();
    ci.entrypoint = "main";
    ci.format = mSpirv ? SDL_GPU_SHADERFORMAT_SPIRV : SDL_GPU_SHADERFORMAT_DXBC;
    ci.stage = SDL_GPU_SHADERSTAGE_FRAGMENT;
    ci.num_samplers = 8;
    ci.num_uniform_buffers = 1;
    const u64 madeStart = prof::now();
    s.shader = SDL_CreateGPUShader(mDev, &ci);
    gMadeTicks += prof::now() - madeStart, gMadeCount++;
    if (!s.shader) {
        s.dead = true;
        if (log && mSpecFailLogged < 3) {
            mSpecFailLogged++;
            log(std::string("[gx] the graphics driver refused a per-material TEV shader, the general shader draws it: ") + SDL_GetError());
        }
    }
    return s.shader ? id : 0;
}

void GpuRenderer::pipelineThread() {
    for (;;) {
        PipeJob job;
        {
            std::unique_lock<std::mutex> l(mPipeLock);
            mPipeWake.wait(l, [this] { return mPipeStop || !mPipeJobs.empty(); });
            if (mPipeStop) return;
            job = mPipeJobs.front();
            mPipeJobs.pop_front();
        }
        SDL_GPUGraphicsPipeline* p = buildPipeline(job.key, job.fragment);
        std::lock_guard<std::mutex> g(mPipeLock);
        mPipeDone.push_back({job.key | (u64(job.ps) << 32), p});
    }
}

u8* GpuRenderer::rawAppend(std::size_t bytes) {
    static const bool off = [] {
        const char* e = std::getenv("G2C_RAW_DIRECT");
        return (e && std::string(e) == "0") || std::getenv("G2C_XF_VERIFY") != nullptr;
    }();
    // A new segment starts mapped unless something will read the vertices back.
    if (!mRawMap && !mRawLost && mRaw.empty() && !off && !mCapturing && !mReplaying) {
        // After the segments of the pending command buffer; when one more won't fit it is submitted first.
        const std::size_t est = std::max<std::size_t>(mRawPeak + mRawPeak / 2, 4u << 20);
        std::size_t base = mPendingCmd ? (std::size_t(mRawUpCur) + 15) & ~std::size_t(15) : 0, want = est;
        if (mRawUpCur && base + est > mRawUpSize) {
            want = base + est;
            submitPending();
            base = 0;
        }
        if (want > mRawUpSize) {
            if (mRawUp) SDL_ReleaseGPUTransferBuffer(mDev, mRawUp);
            SDL_GPUTransferBufferCreateInfo tb{};
            tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD;
            tb.size = static_cast<Uint32>(want);
            mRawUp = SDL_CreateGPUTransferBuffer(mDev, &tb);
            mRawUpSize = mRawUp ? static_cast<u32>(want) : 0;
        }
        if (mRawUp) {
            mRawMap = static_cast<u8*>(SDL_MapGPUTransferBuffer(mDev, mRawUp, base == 0));
            if (mRawMap) mRawMap += base;  // (a failed map stays null: the segment goes to mRaw)
        }
        mRawBase = static_cast<u32>(base);
        mRawSize = 0;
    }
    if (mRawLost) {
        mRawSize += bytes;
        mRawDiscard.resize(bytes);
        return mRawDiscard.data();
    }
    if (!mRawMap) {
        const std::size_t at = mRaw.size();
        mRaw.resize(at + bytes);
        return mRaw.data() + at;
    }
    if (mRawSize + bytes > mRawUpSize - mRawBase) {
        // Outgrew the buffer (sizes are still being learned): move to a bigger one, copying once.
        const std::size_t want = (mRawSize + bytes) * 2;
        SDL_GPUTransferBufferCreateInfo tb{};
        tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD;
        tb.size = static_cast<Uint32>(want);
        SDL_GPUTransferBuffer* bigger = SDL_CreateGPUTransferBuffer(mDev, &tb);
        u8* map = bigger ? static_cast<u8*>(SDL_MapGPUTransferBuffer(mDev, bigger, false)) : nullptr;
        if (map) std::memcpy(map, mRawMap, mRawSize);
        SDL_UnmapGPUTransferBuffer(mDev, mRawUp);
        SDL_ReleaseGPUTransferBuffer(mDev, mRawUp);
        mRawUp = bigger, mRawMap = map, mRawUpSize = map ? static_cast<u32>(want) : 0;
        mRawBase = mRawUpCur = 0;  // (the segment moved to the start of the new buffer)
        mRawPeak = std::max(mRawPeak, want / 2);
        if (!map) {  // out of memory: this segment's GPU-XF draws are dropped at flush
            if (bigger) SDL_ReleaseGPUTransferBuffer(mDev, bigger);
            mRawUp = nullptr, mRawUpSize = 0, mRawLost = true;
            mRawSize += bytes;
            mRawDiscard.resize(bytes);
            return mRawDiscard.data();
        }
    }
    u8* p = mRawMap + mRawSize;
    mRawSize += bytes;
    return p;
}

void GpuRenderer::setResolutionScale(float sx, float sy) {
    sx = std::clamp(sx, 1.0f, 8.0f), sy = std::clamp(sy, 1.0f, 8.0f);
    mWantScale.store(static_cast<u64>(std::bit_cast<u32>(sx)) | (static_cast<u64>(std::bit_cast<u32>(sy)) << 32), std::memory_order_relaxed);
}

// Between frames: a new internal resolution means new EFB textures (their contents are lost, so
// the next pass clears), a big enough XFB texture and readback buffers.
void GpuRenderer::applyResolutionScale() {
    const u64 want = mWantScale.load(std::memory_order_relaxed);
    if (!want) return;
    const float sx = std::bit_cast<float>(static_cast<u32>(want)), sy = std::bit_cast<float>(static_cast<u32>(want >> 32));
    const u32 pw = static_cast<u32>(std::lround(EFB_W * sx)), ph = static_cast<u32>(std::lround(EFB_H * sy));
    if (pw == mEfbPW && ph == mEfbPH) return;
    auto makeTex = [&](SDL_GPUTextureFormat fmt, SDL_GPUTextureUsageFlags usage, u32 w, u32 h) {
        SDL_GPUTextureCreateInfo ti{};
        ti.type = SDL_GPU_TEXTURETYPE_2D;
        ti.format = fmt;
        ti.usage = usage;
        ti.width = w;
        ti.height = h;
        ti.layer_count_or_depth = 1;
        ti.num_levels = 1;
        return SDL_CreateGPUTexture(mDev, &ti);
    };
    SDL_GPUTexture* c = makeTex(SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM, SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER, pw, ph);
    SDL_GPUTexture* zm = mZMirror ? makeTex(SDL_GPU_TEXTUREFORMAT_R32_FLOAT, SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER, pw, ph) : nullptr;
    SDL_GPUTexture* z = makeTex(SDL_GPU_TEXTUREFORMAT_D32_FLOAT, efbDepthUsage(), pw, ph);
    if (!c || (mZMirror && !zm) || !z) {  // keep the current size
        for (SDL_GPUTexture* t : {c, zm, z}) if (t) SDL_ReleaseGPUTexture(mDev, t);
        mWantScale.store(0, std::memory_order_relaxed);
        if (log) log(std::string("[gpu] cannot draw at that resolution: ") + SDL_GetError());
        return;
    }
    // The peek snapshot code (guest thread) reads the size and scale below under mSnapLock: hold it
    // from here, and drop a readback still in flight (its pixels are in the old size).
    std::lock_guard<std::mutex> snapGuard(mSnapLock);
    if (mSnapFence) {
        SDL_WaitForGPUFences(mDev, true, &mSnapFence, 1);
        SDL_ReleaseGPUFence(mDev, mSnapFence);
        mSnapFence = nullptr;
    }
    SDL_ReleaseGPUTexture(mDev, mEfbColor), SDL_ReleaseGPUTexture(mDev, mEfbDepth);
    if (mEfbDepthMirror) SDL_ReleaseGPUTexture(mDev, mEfbDepthMirror);
    mEfbColor = c, mEfbDepthMirror = zm, mEfbDepth = z;
    if (mDepthRead) SDL_ReleaseGPUTexture(mDev, mDepthRead), mDepthRead = nullptr;  // made again at the next direct read
    mDepthReadW = mDepthReadH = 0;
    mEfbPW = pw, mEfbPH = ph;
    mScaleX = static_cast<float>(pw) / EFB_W, mScaleY = static_cast<float>(ph) / EFB_H;
    mFirstPass = true;
    if (pw > mXfbTexW || ph > mXfbTexH) {
        pollXfb(true);  // pictures still on their way read the old buffers
        const u32 xw = std::max(pw, mXfbTexW), xh = std::max(ph, mXfbTexH);
        if (SDL_GPUTexture* x = makeTex(SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM, SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER, xw, xh)) {
            SDL_ReleaseGPUTexture(mDev, mXfbTex);
            mXfbTex = x;
            for (XfbSlot& s : mXfb) {
                SDL_GPUTransferBufferCreateInfo xb{};
                xb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
                xb.size = xw * xh * 4;
                if (SDL_GPUTransferBuffer* b = SDL_CreateGPUTransferBuffer(mDev, &xb)) SDL_ReleaseGPUTransferBuffer(mDev, s.buf), s.buf = b;
            }
            mXfbTexW = xw, mXfbTexH = xh;
        }
    }
    {
        SDL_GPUTransferBufferCreateInfo tb{};
        tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
        tb.size = static_cast<Uint32>(align512(static_cast<std::size_t>(pw) * ph * 4) + static_cast<std::size_t>(pw) * ph * 4);
        if (SDL_GPUTransferBuffer* d = SDL_CreateGPUTransferBuffer(mDev, &tb)) SDL_ReleaseGPUTransferBuffer(mDev, mDown), mDown = d;
    }
    if (!mUnscalePipe) {  // made again at the new size
        if (mSnapMapped) unmapSnapshotLocked(), mSnapValid = false;
        for (SDL_GPUTransferBuffer*& b : mSnapDown) if (b) SDL_ReleaseGPUTransferBuffer(mDev, b), b = nullptr;
    }
    if (log) {
        char b[96];
        std::snprintf(b, sizeof(b), "[gpu] drawing at %ux%u (%.2fx%.2f)", pw, ph, mScaleX, mScaleY);
        log(b);
    }
}

template <typename T>
void GpuRenderer::unscale(const T* src, u32 pw, u32 ph, const s32* rect, std::vector<T>& out) const {
    const u32 w = static_cast<u32>(rect[2]), h = static_cast<u32>(rect[3]);
    out.resize(static_cast<std::size_t>(w) * h);
    const s32 px0 = physX(rect[0]), py0 = physY(rect[1]);
    for (u32 y = 0; y < h; y++) {
        // Centre of EFB pixel (x, y) at the internal resolution.
        const u32 sy = std::min(ph - 1, static_cast<u32>(std::max(0, static_cast<s32>((rect[1] + y + 0.5f) * mScaleY) - py0)));
        for (u32 x = 0; x < w; x++) {
            const u32 sx = std::min(pw - 1, static_cast<u32>(std::max(0, static_cast<s32>((rect[0] + x + 0.5f) * mScaleX) - px0)));
            out[static_cast<std::size_t>(y) * w + x] = src[static_cast<std::size_t>(sy) * pw + sx];
        }
    }
}

SDL_GPUGraphicsPipeline* GpuRenderer::pipeline(u32 key, u32 ps) {
    const u64 mapKey = key | (u64(ps) << 32);
    auto it = mPipelines.find(mapKey);
    if (it != mPipelines.end()) return it->second;
    SDL_GPUGraphicsPipeline* p = buildPipeline(key, ps ? mSpecShaders[ps - 1].shader : (key & kZTex) ? mPsZ : mPs);
    if (!p && log) log(std::string("[gpu] pipeline creation failed: ") + SDL_GetError());
    mPipelines[mapKey] = p;
    if (p && !ps && !mLoadingPipelines && !mPipelineCache.empty()) {
        std::ofstream(mPipelineCache, std::ios::app) << key << "\n";
    }
    return p;
}

SDL_GPUGraphicsPipeline* GpuRenderer::buildPipeline(u32 key, SDL_GPUShader* fragment) const {
    const bool gpuXf = key & kGpuXfKey;
    const u32 tier = (key >> 18) & 3, ntc = tier == 0 ? 2 : tier == 1 ? 4 : 8;
    const u32 xtier = (key >> 21) & 3, ntex = xtier == 0 ? 0 : xtier == 1 ? 2 : xtier == 2 ? 4 : 8;
    SDL_GPUVertexBufferDescription vb{};
    vb.slot = 0;
    vb.pitch = gpuXf ? 44 + ntex * 8 : 48 + ntc * 12;
    vb.input_rate = SDL_GPU_VERTEXINPUTRATE_VERTEX;
    SDL_GPUVertexAttribute attrs[16]{};
    u32 numAttrs = 0;
    if (gpuXf) {
        static const SDL_GPUVertexElementFormat kFmt[7] = {SDL_GPU_VERTEXELEMENTFORMAT_FLOAT3, SDL_GPU_VERTEXELEMENTFORMAT_FLOAT3,
                                                           SDL_GPU_VERTEXELEMENTFORMAT_UBYTE4, SDL_GPU_VERTEXELEMENTFORMAT_UBYTE4,
                                                           SDL_GPU_VERTEXELEMENTFORMAT_UBYTE4, SDL_GPU_VERTEXELEMENTFORMAT_UBYTE4,
                                                           SDL_GPU_VERTEXELEMENTFORMAT_UBYTE4};
        static const u32 kOff[7] = {0, 12, 24, 28, 32, 36, 40};
        for (u32 i = 0; i < 7 + ntex; i++) {
            attrs[i].location = i;
            attrs[i].buffer_slot = 0;
            attrs[i].format = i < 7 ? kFmt[i] : SDL_GPU_VERTEXELEMENTFORMAT_FLOAT2;
            attrs[i].offset = i < 7 ? kOff[i] : 44 + (i - 7) * 8;
        }
        numAttrs = 7 + ntex;
    } else {
        for (u32 i = 0; i < 3 + ntc; i++) {
            attrs[i].location = i;
            attrs[i].buffer_slot = 0;
            attrs[i].format = i < 3 ? SDL_GPU_VERTEXELEMENTFORMAT_FLOAT4 : SDL_GPU_VERTEXELEMENTFORMAT_FLOAT3;
            attrs[i].offset = i < 3 ? i * 16 : 48 + (i - 3) * 12;
        }
        numAttrs = 3 + ntc;
    }
    // The draw row (see kVertexXf): an instance-rate input from a second buffer, after the vertex's own.
    SDL_GPUVertexBufferDescription vbs[2] = {vb, {}};
    const bool drawRow = gpuXf && mDrawRow;
    if (drawRow) {
        vbs[1].slot = 1, vbs[1].pitch = 4, vbs[1].input_rate = SDL_GPU_VERTEXINPUTRATE_INSTANCE, vbs[1].instance_step_rate = 0;
        attrs[numAttrs] = {numAttrs, 1, SDL_GPU_VERTEXELEMENTFORMAT_UINT, 0};
        numAttrs++;
    }
    SDL_GPUGraphicsPipelineCreateInfo pi{};
    pi.vertex_shader = gpuXf ? (drawRow ? mVsXfR[xtier] : mVsXf[xtier]) : mVsTier[tier];
    pi.fragment_shader = fragment;
    pi.vertex_input_state.vertex_buffer_descriptions = vbs;
    pi.vertex_input_state.num_vertex_buffers = drawRow ? 2 : 1;
    pi.vertex_input_state.vertex_attributes = attrs;
    pi.vertex_input_state.num_vertex_attributes = numAttrs;
    pi.primitive_type = SDL_GPU_PRIMITIVETYPE_TRIANGLELIST;
    pi.rasterizer_state.fill_mode = SDL_GPU_FILLMODE_FILL;
    // GX culls by the winding in window coordinates, where front faces run clockwise; the vertices
    // reach the GPU in the same orientation (y flipped twice), so its clockwise is GX's.
    pi.rasterizer_state.cull_mode = (key & kCullBack) ? SDL_GPU_CULLMODE_BACK : (key & kCullFront) ? SDL_GPU_CULLMODE_FRONT : SDL_GPU_CULLMODE_NONE;
    pi.rasterizer_state.front_face = SDL_GPU_FRONTFACE_CLOCKWISE;
    pi.rasterizer_state.enable_depth_clip = false;  // GX clamps depth instead of clipping far

    const bool hasAlpha = key & kHasAlpha;
    SDL_GPUColorTargetDescription ct[2]{};
    ct[0].format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
    SDL_GPUColorTargetBlendState& b = ct[0].blend_state;
    b.enable_color_write_mask = true;
    b.color_write_mask = ((key & kColorW) ? (SDL_GPU_COLORCOMPONENT_R | SDL_GPU_COLORCOMPONENT_G | SDL_GPU_COLORCOMPONENT_B) : 0) |
                         ((key & kAlphaW) ? SDL_GPU_COLORCOMPONENT_A : 0);
    if (key & kBlend) {
        b.enable_blend = true;
        if (key & kBlendSub) {
            b.src_color_blendfactor = b.dst_color_blendfactor = SDL_GPU_BLENDFACTOR_ONE;
            b.src_alpha_blendfactor = b.dst_alpha_blendfactor = SDL_GPU_BLENDFACTOR_ONE;
            b.color_blend_op = b.alpha_blend_op = SDL_GPU_BLENDOP_REVERSE_SUBTRACT;
        } else {
            const u32 src = (key >> 2) & 7, dst = (key >> 5) & 7;
            b.src_color_blendfactor = blendFactor(src, true, false, hasAlpha);
            b.dst_color_blendfactor = blendFactor(dst, false, false, hasAlpha);
            b.src_alpha_blendfactor = blendFactor(src, true, true, hasAlpha);
            b.dst_alpha_blendfactor = blendFactor(dst, false, true, hasAlpha);
            b.color_blend_op = b.alpha_blend_op = SDL_GPU_BLENDOP_ADD;
        }
        if (key & kDstAlphaConst) {  // keep the constant the shader wrote
            b.src_alpha_blendfactor = SDL_GPU_BLENDFACTOR_ONE;
            b.dst_alpha_blendfactor = SDL_GPU_BLENDFACTOR_ZERO;
            b.alpha_blend_op = SDL_GPU_BLENDOP_ADD;
        } else if (key & kDstAlphaZero) {
            b.src_alpha_blendfactor = b.dst_alpha_blendfactor = SDL_GPU_BLENDFACTOR_ZERO;
            b.alpha_blend_op = SDL_GPU_BLENDOP_ADD;
        }
    } else if (key & kLogicZero) {
        b.enable_blend = true;
        b.src_color_blendfactor = b.dst_color_blendfactor = SDL_GPU_BLENDFACTOR_ZERO;
        b.src_alpha_blendfactor = b.dst_alpha_blendfactor = SDL_GPU_BLENDFACTOR_ZERO;
        b.color_blend_op = b.alpha_blend_op = SDL_GPU_BLENDOP_ADD;
    }
    if (mZMirror) {  // the R32F copy of depth (without it the pixel shaders' second output is dropped)
        ct[1].format = SDL_GPU_TEXTUREFORMAT_R32_FLOAT;
        ct[1].blend_state.enable_color_write_mask = true;
        ct[1].blend_state.color_write_mask = (key & kZWrite) ? SDL_GPU_COLORCOMPONENT_R : 0;
    }
    pi.target_info.color_target_descriptions = ct;
    pi.target_info.num_color_targets = mZMirror ? 2 : 1;
    pi.target_info.has_depth_stencil_target = true;
    pi.target_info.depth_stencil_format = SDL_GPU_TEXTUREFORMAT_D32_FLOAT;
    pi.depth_stencil_state.enable_depth_test = (key & kZEnable) != 0;
    pi.depth_stencil_state.enable_depth_write = (key & kZWrite) != 0;
    pi.depth_stencil_state.compare_op = static_cast<SDL_GPUCompareOp>(((key >> 12) & 7) + 1);

    const u64 madeStart = prof::now();
    SDL_GPUGraphicsPipeline* made = SDL_CreateGPUGraphicsPipeline(mDev, &pi);
    gMadeTicks += prof::now() - madeStart, gMadeCount++;  // (the frame rate log: a new pipeline can take the driver tens of ms)
    return made;
}

SDL_GPUSampler* GpuRenderer::sampler(u32 mode0, u32 mode1) {
    const u64 key = (u64(mode0 & 0x1FFFFF) << 16) | (mode1 & 0xFFFF);
    auto it = mSamplers.find(key);
    if (it != mSamplers.end()) return it->second;
    static const SDL_GPUSamplerAddressMode kWrap[4] = {SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE, SDL_GPU_SAMPLERADDRESSMODE_REPEAT,
                                                       SDL_GPU_SAMPLERADDRESSMODE_MIRRORED_REPEAT, SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE};
    const u32 minf = (mode0 >> 5) & 7;
    SDL_GPUSamplerCreateInfo sc{};
    sc.address_mode_u = kWrap[mode0 & 3];
    sc.address_mode_v = kWrap[(mode0 >> 2) & 3];
    sc.address_mode_w = SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE;
    sc.mag_filter = ((mode0 >> 4) & 1) ? SDL_GPU_FILTER_LINEAR : SDL_GPU_FILTER_NEAREST;
    sc.min_filter = (minf & 4) ? SDL_GPU_FILTER_LINEAR : SDL_GPU_FILTER_NEAREST;
    sc.mipmap_mode = (minf & 3) == 2 ? SDL_GPU_SAMPLERMIPMAPMODE_LINEAR : SDL_GPU_SAMPLERMIPMAPMODE_NEAREST;
    if ((minf & 3) == 0) {
        sc.min_lod = sc.max_lod = 0.0f;
    } else {
        sc.mip_lod_bias = static_cast<f32>(static_cast<s8>((mode0 >> 9) & 0xFF)) / 32.0f;
        sc.min_lod = static_cast<f32>(mode1 & 0xFF) / 16.0f;
        sc.max_lod = static_cast<f32>((mode1 >> 8) & 0xFF) / 16.0f;
    }
    SDL_GPUSampler* smp = SDL_CreateGPUSampler(mDev, &sc);
    mSamplers[key] = smp;
    return smp;
}

void GpuRenderer::setTextureReplacements(std::shared_ptr<const TextureReplacements> r) {
    std::lock_guard<std::mutex> g(mReplaceLock);
    mReplacePending = std::move(r);
    mReplaceChanged = true;
}

void GpuRenderer::setHdTextures(std::shared_ptr<const HdTextureFiles> files, const std::string& dumpDir) {
    std::lock_guard<std::mutex> g(mReplaceLock);
    mHdPending = files ? std::move(files) : std::make_shared<const HdTextureFiles>();
    mDumpPending = dumpDir;
    mReplaceChanged = true;
}

SDL_GPUTexture* GpuRenderer::texture(const GxState& st, u32 map, u32& w, u32& h) {
    prof::FineScope profScope(prof::GxTexture);
    const GxTexSource src = GxTexSource::of(st, map);
    w = src.w, h = src.h;
    static const bool copyLog = std::getenv("G2C_COPYLOG") != nullptr;
    if (copyLog && log) {
        auto ec = mEfbCopies.find(src.addr);
        static std::unordered_set<u64> seen;
        if (ec != mEfbCopies.end() && seen.insert((u64(src.addr) << 32) ^ (u64(src.w) << 16) ^ src.h ^ (u64(src.fmt) << 60)).second) {
            char b2[200];
            std::snprintf(b2, sizeof(b2), "[copy] used %08X as %ux%u fmt %u (copy %ux%u)", src.addr, src.w, src.h, src.fmt, ec->second.gw, ec->second.gh);
            log(b2);
        }
    }
    if (!mEfbCopies.empty()) {
        auto ec = mEfbCopies.find(src.addr);
        if (ec != mEfbCopies.end() && ec->second.gw == src.w && ec->second.gh == src.h) {
            EfbCopyTex& e = ec->second;
            bool valid = true;
            if (e.checkedFrame != mFrameSerial) {
                // The guest may have reused this memory for something else since the copy.
                const u64 hv = src.hash(mMem);
                texHashes++, texHashBytes += src.levelAddr(src.levels) - src.addr;
                if (e.ramHash == 0) e.ramHash = hv;
                else valid = hv == e.ramHash;
                e.checkedFrame = mFrameSerial;
            }
            if (valid) return e.tex;
            mTexEpoch++;
            mRelease.push_back(e.tex);
            mEfbCopies.erase(ec);
        }
    }
    if (mReplaceChanged.load(std::memory_order_acquire)) {
        std::lock_guard<std::mutex> g(mReplaceLock);
        {
            // Textures cached under a key of the old or the new set are decoded again.
            for (auto& [key, cached] : mTextures) {
                if ((mReplace && mReplace->count(cached.hash)) || (mReplacePending && mReplacePending->count(cached.hash))) cached.hash = 0, cached.validFrame = ~0ull;
            }
            mReplace = mReplacePending;
            if (mHdPending) {
                // A new texture pack: everything is decoded again, so its textures show at once.
                for (auto& [key, cached] : mTextures) cached.hash = 0, cached.validFrame = ~0ull;
                mHd = std::move(mHdPending), mHdLoaded.clear();
                mDump = mDumpPending;
            }
            mReplaceChanged = false;
        }
    }
    Texture& t = mTextures[src.key];
    if (t.tex && t.validFrame == mFrameSerial && t.w == src.w && t.h == src.h) {
        return t.tex;
    }
    const u64 hash = src.hash(mMem);
    texHashes++, texHashBytes += src.levelAddr(src.levels) - src.addr;
    if (!t.tex || t.w != src.w || t.h != src.h || t.hash != hash) {
        if (t.tex) mRelease.push_back(t.tex);  // earlier draws of this segment may still use it
        t.tex = nullptr;
        // A texture pack's picture for this texture: drawn at its own size in place of the game's,
        // which keeps its size for the texture coordinates (they are scaled to 0..1 by it).
        if (mHd && !mHd->empty()) {
            const auto file = mHd->find(hash);
            if (file != mHd->end()) {
                auto [it, fresh] = mHdLoaded.try_emplace(hash);
                HdPixels& hd = it->second;
                if (fresh) {
                    std::string err;
                    if (!readPng(file->second, hd.w, hd.h, hd.px, &err)) hd.px.clear();
                    if (log) log(hd.px.empty() ? "[gx] texture pack: " + file->second + " not used (" + err + ")"
                                      : "[gx] texture pack: " + file->second + " (" + std::to_string(hd.w) + "x" + std::to_string(hd.h) + ") in place of a " +
                                            std::to_string(src.w) + "x" + std::to_string(src.h) + " texture");
                }
                if (!hd.px.empty()) {
                    SDL_GPUTextureCreateInfo ti{};
                    ti.type = SDL_GPU_TEXTURETYPE_2D;
                    ti.format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
                    ti.usage = SDL_GPU_TEXTUREUSAGE_SAMPLER;
                    ti.width = hd.w, ti.height = hd.h;
                    ti.layer_count_or_depth = 1, ti.num_levels = 1;
                    t.tex = SDL_CreateGPUTexture(mDev, &ti);
                    t.w = src.w, t.h = src.h, t.hash = hash;
                    if (t.tex) {
                        const std::size_t off = align512(mStage.size());
                        mStage.resize(off + hd.px.size() * 4);
                        std::memcpy(mStage.data() + off, hd.px.data(), hd.px.size() * 4);
                        mUploads.push_back({t.tex, 0, hd.w, hd.h, off});
                        t.validFrame = mFrameSerial;
                        return t.tex;
                    }
                }
            }
        }
        SDL_GPUTextureCreateInfo ti{};
        ti.type = SDL_GPU_TEXTURETYPE_2D;
        ti.format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
        ti.usage = SDL_GPU_TEXTUREUSAGE_SAMPLER;
        ti.width = src.w;
        ti.height = src.h;
        ti.layer_count_or_depth = 1;
        ti.num_levels = src.levels;
        t.tex = SDL_CreateGPUTexture(mDev, &ti);
        t.w = src.w, t.h = src.h, t.hash = hash;
        if (!t.tex && log && mTexFailLogged < 3) {
            mTexFailLogged++;
            char b[200];
            std::snprintf(b, sizeof(b), "[gx] the graphics driver refused a %ux%u texture (format %u, %u levels): ", src.w, src.h, src.fmt, src.levels);
            log(std::string(b) + SDL_GetError());
        }
        if (t.tex) {
            std::vector<u32> px;
            for (u32 l = 0; l < src.levels; l++) {
                const u32 lw = src.levelW(l), lh = src.levelH(l);
                decodeTexture(mMem, src.levelAddr(l), lw, lh, src.fmt, src.pal, src.tlutFmt, px);
                if (l == 0 && !mDump.empty() && mDumped.insert(hash).second) {
                    // Texture dump for pack makers: <hash>_<w>x<h>.png (the pack is matched by the
                    // 16 hex digits of the hash at the start of the name).
                    char name[64];
                    std::snprintf(name, sizeof(name), "/%016llX_%ux%u.png", static_cast<unsigned long long>(hash), lw, lh);
                    writePng(mDump + name, lw, lh, px);
                }
                if (l == 0 && src.levels == 1 && mReplace && !mReplace->empty()) {
                    auto rep = mReplace->find(hash);
                    if (rep != mReplace->end() && rep->second.size() == px.size()) {
                        px = rep->second;
                        static std::unordered_set<u64> logged;
                        if (logged.insert(hash).second) {
                            char b[96];
                            std::snprintf(b, sizeof(b), "[gx] replacement texture drawn for %08X (%ux%u)", src.addr, lw, lh);
                            log(b);
                        }
                    }
                }
                const std::size_t off = align512(mStage.size());
                mStage.resize(off + px.size() * 4);
                std::memcpy(mStage.data() + off, px.data(), px.size() * 4);
                mUploads.push_back({t.tex, l, lw, lh, off});
            }
        }
    }
    t.validFrame = mFrameSerial;
    return t.tex;
}

// ------------------------------------------------------------------ recording
bool GpuRenderer::prepareDraw(const GxState& st) {
    prof::FineScope psState(prof::GxState);
    DrawCache& C = mCache;
    if (!(C.valid && C.bpVersion == st.bpVersion && C.frame == mFrameSerial && C.texEpoch == mTexEpoch)) {
    C.valid = true;
    C.bpVersion = st.bpVersion, C.frame = mFrameSerial, C.texEpoch = mTexEpoch;
    C.empty = false;
    C.flushes = flushes;
    GxRasterState& rs = C.rs;
    rs.decode(st);
    Draw& d = C.draw;
    d = Draw{};
    const s32 x0 = std::max(rs.scLeft, 0), y0 = std::max(rs.scTop, 0);
    const s32 x1 = std::min(rs.scRight, static_cast<s32>(EFB_W) - 1), y1 = std::min(rs.scBottom, static_cast<s32>(EFB_H) - 1);
    if (x1 < x0 || y1 < y0) {
        C.empty = true;
        return false;
    }
    d.sc[0] = x0, d.sc[1] = y0, d.sc[2] = x1 - x0 + 1, d.sc[3] = y1 - y0 + 1;

    u32 texSize[8][2] = {};
    for (u32 m = 0; m < 8; m++) {
        d.tex[m] = mWhite;
        d.sampler[m] = sampler(rs.texMode0[m], st.bp[gxTexReg(m, 1)]);
        if (rs.texUsed[m]) {
            SDL_GPUTexture* t = texture(st, m, texSize[m][0], texSize[m][1]);
            if (t) d.tex[m] = t;
            else texSize[m][0] = texSize[m][1] = 0;
        }
    }
    rs.fixTexScale(st, texSize);

    TevUniforms u{};
    u.gen[0] = rs.numStages;
    u.gen[1] = st.bp[0xF3];
    u.gen[2] = ((rs.ztexType | (rs.ztexOp << 2)) << 4) | (rs.dstAlphaConst() ? (1u << 16) | (rs.dstAlphaValue << 8) : 0u);
    u.gen[3] = rs.ztexBias;
    std::memcpy(u.reg, mTevReg, sizeof(u.reg));
    std::memcpy(u.konst, mKonst, sizeof(u.konst));
    for (u32 t = 0; t < 4; t++)
        for (u32 c = 0; c < 4; c++) u.swap[t][c] = rs.swap[t][c];
    for (u32 s = 0; s < rs.numStages; s++) {
        const GxTevStage& ts = rs.stage[s];
        u.stage[s][0] = ts.cEnv;
        u.stage[s][1] = ts.aEnv;
        u.stage[s][2] = ts.texmap | (ts.texcoord << 3) | (u32(ts.texEnable) << 6) | (ts.chan << 7) | (ts.ind << 10);
        u.stage[s][3] = ts.kc | (ts.ka << 8);
        if (ts.texEnable && texSize[ts.texmap][0]) {
            u.tcMul[s][0] = rs.tcScale[ts.texcoord][0] / static_cast<f32>(texSize[ts.texmap][0]);
            u.tcMul[s][1] = rs.tcScale[ts.texcoord][1] / static_cast<f32>(texSize[ts.texmap][1]);
            if (ts.ind || rs.anyIndirect()) u.tcMul[s][2] = rs.tcScale[ts.texcoord][0], u.tcMul[s][3] = rs.tcScale[ts.texcoord][1];
        }
    }
    // Indirect texturing (GX indirect stages, the matrices and the lookup scales).
    if (rs.anyIndirect()) {
        const u32 numInd = std::min(rs.numIndStages, 4u);
        u.ind[0] = rs.iref | (numInd << 24);
        u.ind[1] = (st.bp[0x25] & 0xFFFF) | ((st.bp[0x26] & 0xFFFF) << 16);
        u.ind[2] = 1;
        const auto s11 = [](u32 v) { return static_cast<s32>(v << 21) >> 21; };
        for (u32 m = 0; m < 3; m++) {
            const u32 a = st.bp[0x06 + m * 3], b = st.bp[0x07 + m * 3], c = st.bp[0x08 + m * 3];
            const s32 scale = static_cast<s32>(((a >> 22) & 3) | (((b >> 22) & 3) << 2) | (((c >> 22) & 3) << 4));
            const s32 r0[4] = {s11(a & 0x7FF), s11(b & 0x7FF), s11(c & 0x7FF), 17 - scale};
            const s32 r1[4] = {s11((a >> 11) & 0x7FF), s11((b >> 11) & 0x7FF), s11((c >> 11) & 0x7FF), 17 - scale};
            std::memcpy(u.indMtx[m * 2], r0, sizeof(r0));
            std::memcpy(u.indMtx[m * 2 + 1], r1, sizeof(r1));
        }
        for (u32 i = 0; i < numInd; i++) {
            const u32 map = (rs.iref >> (i * 6)) & 7, coord = (rs.iref >> (i * 6 + 3)) & 7;
            if (!texSize[map][0]) continue;
            u.indMul[i][0] = rs.tcScale[coord][0] / static_cast<f32>(texSize[map][0]);
            u.indMul[i][1] = rs.tcScale[coord][1] / static_cast<f32>(texSize[map][1]);
            u.indMul[i][2] = rs.tcScale[coord][0], u.indMul[i][3] = rs.tcScale[coord][1];
        }
    }
    if (mUniforms.empty() || std::memcmp(&mUniforms.back(), &u, sizeof(u)) != 0) {
        mUniforms.push_back(u);
        mLastSpecPs = specShader(u);
    } else if (!mLastSpecPs) {
        mLastSpecPs = specShader(u);  // still being compiled when this block was added
    }
    d.uniform = static_cast<u32>(mUniforms.size() - 1);
    d.ps = mLastSpecPs;
    C.uniform = u;

    // Effective PE state
    u32 key = 0;
    if (rs.blendEnable) {
        key |= kBlend | (rs.blendSub ? kBlendSub : 0) | (rs.blendSrc << 2) | (rs.blendDst << 5);
    }
    bool colorW = rs.colorUpdate, alphaW = rs.alphaUpdate && rs.hasAlpha;
    if (!rs.blendEnable && rs.logicEnable) {
        if (rs.logicOp == 5) colorW = alphaW = false;  // noop
        else if (rs.logicOp == 0) key |= kLogicZero;    // clear
        // other ops approximated as copy
    }
    key |= (colorW ? kColorW : 0) | (alphaW ? kAlphaW : 0) | (rs.hasAlpha ? kHasAlpha : 0);
    if (rs.blendEnable && rs.dstAlphaConst()) key |= kDstAlphaConst;
    if (rs.dstAlphaZero()) key |= kDstAlphaZero;
    if (rs.zEnable) {
        key |= kZEnable | (rs.zFunc << 12) | (rs.zUpdate ? kZWrite : 0);
    }
    if (rs.ztexOp != 0) key |= kZTex;
    // Face culling (GEN_MODE). G2C_CULL=0 turns it off (debugging).
    static const bool cull = !(std::getenv("G2C_CULL") && std::string(std::getenv("G2C_CULL")) == "0");
    if (cull && rs.cullMode == 3) {  // every triangle culled (lines and points are not drawn here)
        C.empty = true;
        return false;
    }
    if (cull) key |= rs.cullMode == 1 ? kCullBack : rs.cullMode == 2 ? kCullFront : 0u;
    {
        u32 maxTc = 0;
        for (u32 s = 0; s < rs.numStages; s++) {
            if (rs.stage[s].texEnable || rs.stage[s].ind) maxTc = std::max(maxTc, rs.stage[s].texcoord + 1);
        }
        if (rs.anyIndirect()) {
            for (u32 i = 0; i < std::min(rs.numIndStages, 4u); i++) maxTc = std::max(maxTc, ((rs.iref >> (i * 6 + 3)) & 7) + 1);
        }
        key |= (maxTc <= 2 ? 0u : maxTc <= 4 ? 1u : 2u) << 18;  // vertex layout tier
    }
    d.pipeKey = key;
    } else if (C.empty) {
        return false;
    } else if (C.flushes != flushes) {
        // The uniform list was submitted since: re-add this draw's block.
        mUniforms.push_back(C.uniform);
        C.draw.uniform = static_cast<u32>(mUniforms.size() - 1);
        C.flushes = flushes;
    }
    return true;
}

namespace {
// G2C_REPLAY_OLD=1 (tests): Monitor mode's replays as before: a recorded frame is drawn while recorded
// too, without batches, every picture uploads its vertices again and checks them all against the
// near/far planes.
// (tests) G2C_PEEK_FORCE=1: the draw-sync snapshot every frame, as if the game read the EFB (frame
// checks run with those reads fixed, and would never draw a recorded frame early otherwise).
// G2C_EARLY_COPY=1: that early draw from copies of the recorded vectors, uploaded again, as before.
bool peekForce() {
    static const bool on = std::getenv("G2C_PEEK_FORCE") != nullptr;
    return on;
}
bool earlyCopy() {
    static const bool on = std::getenv("G2C_EARLY_COPY") != nullptr;
    return on;
}
bool replayOld() {
    static const bool old = std::getenv("G2C_REPLAY_OLD") != nullptr;
    return old;
}
}  // namespace

namespace {
// The regular texgens (their texture matrix slot goes with each vertex) and the texture coordinate
// tier of the raw vertex, for the current texgen setup.
void xfLayout(const GxState& st, u32& type0, u32& xtier) {
    const u32 numGens = std::min<u32>(st.xfReg[0x3F] & 0xF, 8);
    u32 maxRaw = 0;
    type0 = 0;
    for (u32 g = 0; g < numGens; g++) {
        const u32 info = st.xfReg[0x40 + g];
        const u32 type = (info >> 4) & 7, row = (info >> 7) & 31;
        if (type == 0) type0 |= 1u << g;
        if (row >= 5 && row <= 12) maxRaw = std::max(maxRaw, row - 4);
    }
    xtier = maxRaw == 0 ? 0 : maxRaw <= 2 ? 1 : maxRaw <= 4 ? 2 : 3;
}

// A vertex against the near and far planes, with row 2 of its position matrix: 0 inside, else why it
// needs the CPU's clipping (cpuXfWhy): 3 at or behind the eye, 4 past far, 5 before near.
inline u32 depthWhy(const f32* m2, const f32* pos, f32 p4, f32 p5, bool ortho) {
    const f32 vz = m2[0] * pos[0] + m2[1] * pos[1] + m2[2] * pos[2] + m2[3];
    const f32 cz = p4 * vz + p5, cw = ortho ? 1.0f : -vz;
    const f32 z = cz * (1.0f - 1e-7f);
    if (!(cw >= 1e-7f)) return 3;
    if (!(-z >= 0.0f)) return 4;
    if (!(z + cw >= 0.0f)) return 5;
    return 0;
}
}  // namespace

// A batch of back-to-back draws (no state change between them): the state is set up once and the
// runs go through the GPU transform together, splitting only where they must; a run that needs the
// CPU path is drawn on its own, exactly as draw() would.
void GpuRenderer::drawRuns(const GxState& st, const u32* runs, u32 count, GxVertices verts) {
    // (Recorded for interpolation, a batch pairs with the same batch of the frame before: a batch is
    // one shape's strips, between two register writes.)
    if (count == 1 || !mGpuXf || (mCapturing && replayOld())) {
        GxRenderer::drawRuns(st, runs, count, verts);
        return;
    }
    prof::FineScope profScope(prof::GxDraw);
    if (!prepareDraw(st)) return;
    u32 k = 0;
    while (k < count) {
        const u32 done = drawGpuXf(st, runs + k, count - k, verts, mCache.draw);
        if (done == 0) {
            const u32 n = runs[k] & 0xFFFFFF;
            draw(st, static_cast<GxPrim>(runs[k] >> 24), verts.first(n));
            verts = verts.subspan(n);
            k++;
            continue;
        }
        for (u32 j = 0; j < done; j++) verts = verts.subspan(runs[k + j] & 0xFFFFFF);
        k += done;
    }
}

static u64 hashVerts(const u8* v, std::size_t n);

GpuRenderer::PackedVariant& GpuRenderer::packedVariant(const GxState& st, const GxVtxBlock& b) {
    if (mPackedFrame != mFrameSerial) evictPacked();
    u32 type0, xtier;
    xfLayout(st, type0, xtier);
    const auto [it, added] = mPacked.try_emplace((b.id << 16) | (type0 << 8) | xtier);
    PackedVariant& v = it->second;
    v.lastFrame = mFrameSerial;
    if (added) {
        const u32 n = static_cast<u32>(b.runs.size());
        v.fits = planGpuXf(st, b.runs.data(), n, b.verts(), v.plan, false) == n;
        if (v.fits) {
            v.raw.resize(std::size_t(b.count) * v.plan.stride());
            packGpuXf(v.plan, b.verts(), v.raw.data());
            makeBoxes(b, v);
            v.hash = hashVerts(v.raw.data(), v.raw.size());
        }
        mPackedBytes += v.bytes();
    }
    return v;
}

// At a new frame: over budget (G2C_VTXPACK_MB, default 64), the variants not used in the last two
// frames go.
void GpuRenderer::evictPacked() {
    mPackedFrame = mFrameSerial;
    static const std::size_t budget = [] {
        const char* e = std::getenv("G2C_VTXPACK_MB");
        return static_cast<std::size_t>(e ? std::strtoull(e, nullptr, 10) : 64) << 20;
    }();
    if (mPackedBytes <= budget) return;
    for (auto it = mPacked.begin(); it != mPacked.end();) {
        if (it->second.lastFrame + 2 < mFrameSerial && it->second.heapSerial != kUnrecorded) {
            if (it->second.heapOff != kNoHeap) heapRetire(it->second);
            mPackedBytes -= it->second.bytes();
            it = mPacked.erase(it);
        } else {
            ++it;
        }
    }
}

// Whether every vertex of a block lies inside the near and far planes: planGpuXf's test.
bool GpuRenderer::exactFits(const GxState& st, const GxVtxBlock& b) {
    const bool ortho = st.xfReg[0x26] != 0;
    const f32 p4 = st.xfRegF(0x24), p5 = st.xfRegF(0x25);
    u32 lastIdx = ~0u;
    f32 m2[4] = {};
    for (const GxVertex& v : b.verts()) {
        if (v.pnmtx != lastIdx) {
            const u32 at = v.pnmtx * 4u;
            for (u32 k = 0; k < 4; k++) m2[k] = st.xfMemF(at + 8 + k);
            lastIdx = v.pnmtx;
        }
        if (depthWhy(m2, v.pos, p4, p5, ortho)) return false;
    }
    return true;
}

void GpuRenderer::makeBoxes(const GxVtxBlock& b, PackedVariant& v) {
    for (u32 s = 0; s < v.plan.nPos; s++) {
        v.boxOk[s] = true;
        for (u32 k = 0; k < 3; k++) v.box[s][k] = FLT_MAX, v.box[s][3 + k] = -FLT_MAX;
    }
    for (const GxVertex& x : b.verts()) {
        const u32 s = v.plan.posSlot[x.pnmtx & 63];
        if (x.pnmtx >= 64) v.boxOk[s] = false;
        for (u32 k = 0; k < 3; k++) {
            if (!std::isfinite(x.pos[k])) v.boxOk[s] = false;
            v.box[s][k] = std::min(v.box[s][k], x.pos[k]);
            v.box[s][3 + k] = std::max(v.box[s][3 + k], x.pos[k]);
        }
    }
}

// Whether every vertex of a packed block is surely inside the near and far planes, from the box of
// each position matrix's vertices: in double, with margins several times the worst rounding of the
// single-precision test of depthWhy (MSVC x64 emits no FMA without /arch:AVX2; keep /fp:precise if
// that is ever turned on). False: not sure, so the exact test runs.
bool GpuRenderer::boxFits(const GxState& st, const PackedVariant& v) {
    const bool ortho = st.xfReg[0x26] != 0;
    const double p4 = st.xfRegF(0x24), p5 = st.xfRegF(0x25);
    const double k = static_cast<double>(1.0f - 1e-7f);
    constexpr double kEps = 1.0 / (1 << 20), kHuge = 1e30;
    for (u32 s = 0; s < v.plan.nPos; s++) {
        if (!v.boxOk[s]) return false;
        const u32 at = v.plan.posIdx[s] * 4 + 8;  // row 2 of the position matrix
        const double a = st.xfMemF(at), b = st.xfMemF(at + 1), c = st.xfMemF(at + 2), d = st.xfMemF(at + 3);
        const f32* const x = v.box[s];
        const double lo = d + std::min(a * x[0], a * x[3]) + std::min(b * x[1], b * x[4]) + std::min(c * x[2], c * x[5]);
        const double hi = d + std::max(a * x[0], a * x[3]) + std::max(b * x[1], b * x[4]) + std::max(c * x[2], c * x[5]);
        const double m = std::fabs(d) + std::fabs(a) * std::max(std::fabs(x[0]), std::fabs(x[3])) + std::fabs(b) * std::max(std::fabs(x[1]), std::fabs(x[4])) +
                         std::fabs(c) * std::max(std::fabs(x[2]), std::fabs(x[5]));
        const double vlo = lo - m * kEps, vhi = hi + m * kEps;  // every float vz lies in between
        const double vmax = std::max(std::fabs(vlo), std::fabs(vhi));
        const double e = kEps * (std::fabs(p4) * vmax + std::fabs(p5) + vmax + 1.0);
        const double f0 = p4 * vlo + p5, f1 = p4 * vhi + p5;
        const double g0 = k * f0 + (ortho ? 1.0 : -vlo), g1 = k * f1 + (ortho ? 1.0 : -vhi);
        // (a non-finite input fails the bounds; bounded like this, no float step overflows)
        const bool bounded = m < kHuge && std::fabs(p4) * vmax < kHuge && std::fabs(p5) < kHuge;
        if (!(bounded && (ortho || vhi <= -2e-7) && std::max(f0, f1) <= -e && std::min(g0, g1) >= e)) return false;
    }
    return true;
}

u32 GpuRenderer::heapAlloc(u32 size, u32 align) {
    for (auto it = mHeapFree.begin(); it != mHeapFree.end(); ++it) {
        const u32 start = it->first, end = start + it->second, off = (start + align - 1) / align * align;
        if (off + size > end) continue;
        mHeapFree.erase(it);
        if (off > start) mHeapFree.emplace(start, off - start);
        if (end > off + size) mHeapFree.emplace(off + size, end - off - size);
        mHeapLive += size;
        return off;
    }
    return kNoHeap;
}

void GpuRenderer::heapFree(u32 off, u32 size) {
    mHeapLive -= size;
    auto next = mHeapFree.lower_bound(off);
    if (next != mHeapFree.end() && off + size == next->first) size += next->second, next = mHeapFree.erase(next);
    if (next != mHeapFree.begin()) {
        const auto prev = std::prev(next);
        if (prev->first + prev->second == off) {
            prev->second += size;
            return;
        }
    }
    mHeapFree.emplace(off, size);
}

void GpuRenderer::heapRetire(PackedVariant& v) {
    mHeapRetired.push_back({v.heapSerial, v.heapOff, heapRound(v.raw.size())});
    v.heapOff = kNoHeap;
}

// The frame's last picture is recorded: the variants its draws read from the heap are free to go once the
// GPU is done with the command buffers so far (the last picture's is the latest or still pending).
void GpuRenderer::heapFrameEnd() {
    for (PackedVariant* v : mHeapFrameUsed) v->heapSerial = mCmdSerial;
    mHeapFrameUsed.clear();
}

void GpuRenderer::heapReclaim() {
    std::size_t kept = 0;
    for (const HeapRange& r : mHeapRetired) {
        if (r.serial <= mGpuDoneSerial) heapFree(r.off, r.size);
        else mHeapRetired[kept++] = r;
    }
    mHeapRetired.resize(kept);
}

// A bigger vertex heap (from 32 MB up to G2C_VTXHEAP_MB, default 128), empty: what was in it is
// uploaded again when next drawn. Only while no recorded draw points into the old one.
bool GpuRenderer::heapGrow(u32 need) {
    mHeapWantGrow = false;
    static const u64 most = [] {
        const char* e = std::getenv("G2C_VTXHEAP_MB");
        return std::min<u64>(e ? std::strtoull(e, nullptr, 10) : 128, 2048) << 20;
    }();
    u64 want = mHeapSize ? u64(mHeapSize) * 2 : 32u << 20;
    while (want < need) want *= 2;
    want = std::min(want, most);
    if (want <= mHeapSize || want < need) return false;
    SDL_GPUBufferCreateInfo bi{};
    bi.usage = SDL_GPU_BUFFERUSAGE_VERTEX;
    bi.size = static_cast<Uint32>(want);
    SDL_GPUBuffer* const bigger = SDL_CreateGPUBuffer(mDev, &bi);
    if (!bigger) return false;
    if (mVtxHeap) SDL_ReleaseGPUBuffer(mDev, mVtxHeap);  // SDL frees it once the GPU is done with it
    mVtxHeap = bigger, mHeapSize = static_cast<u32>(want);
    mHeapFree.clear();
    mHeapFree.emplace(0, mHeapSize);
    mHeapRetired.clear();
    mHeapUploads.clear();  // (every variant is out of the heap: drawn again, it is placed and queued again)
    mHeapLive = 0;
    for (auto& [k, v] : mPacked) v.heapOff = kNoHeap;
    return true;
}

// Puts a packed variant into the vertex heap (uploaded by the next flush) unless it is there. False
// when there is no room for it: it is copied into the segment's raw bytes this time.
bool GpuRenderer::heapPlace(PackedVariant& v) {
    if (v.heapOff != kNoHeap) return true;
    const u32 size = heapRound(v.raw.size());
    if (mHeapWantGrow && mHeapUsed.empty() && mHeapFrameUsed.empty()) heapGrow(size);
    // With G2C_VB_ONCE the draw's first vertex is a whole number of strides into the heap.
    const u32 align = vbOnce() ? v.plan.stride() : 1;
    u32 off = heapAlloc(size, align);
    if (off == kNoHeap) {
        // Regions the GPU is done with; and, once a frame, those of variants not drawn in the last two.
        if (mHeapSweep != mFrameSerial) {
            mHeapSweep = mFrameSerial;
            for (auto& [k, o] : mPacked) {
                if (o.heapOff != kNoHeap && o.lastFrame + 2 < mFrameSerial && o.heapSerial != kUnrecorded) heapRetire(o);
            }
        }
        heapReclaim();
        off = heapAlloc(size, align);
    }
    if (off == kNoHeap) {
        if (!mHeapUsed.empty() || !mHeapFrameUsed.empty()) mHeapWantGrow = true;  // recorded draws point into it: after the flush (the frame)
        else if (heapGrow(size)) off = heapAlloc(size, align);
    }
    if (off == kNoHeap) return false;
    v.heapOff = off;
    mHeapUploads.push_back(&v);
    return true;
}

// G2C_VTXPACK_VERIFY=1: the packed copy must be what planning and packing the block now give: the
// same answer whether it fits, the same slots and the same raw bytes (the indices come from the same
// runs through the same code).
void GpuRenderer::checkPacked(const GxState& st, const GxVtxBlock& b, const PackedVariant& v, bool fits) {
    const u32 n = static_cast<u32>(b.runs.size());
    GpuXfPlan pl;
    const u64 zero = cpuXfZeroMtx;
    const bool want = planGpuXf(st, b.runs.data(), n, b.verts(), pl, true) == n;
    cpuXfZeroMtx = zero;
    bool bad = want != fits;
    if (!bad && fits) {
        bad = pl.nPos != v.plan.nPos || pl.nTex != v.plan.nTex || pl.type0 != v.plan.type0 || pl.xtier != v.plan.xtier ||
              std::memcmp(pl.posIdx, v.plan.posIdx, pl.nPos * 4) != 0 || std::memcmp(pl.texIdx, v.plan.texIdx, pl.nTex * 4) != 0;
        if (!bad) {
            std::vector<u8> raw(std::size_t(b.count) * pl.stride());
            packGpuXf(pl, b.verts(), raw.data());
            bad = raw.size() != v.raw.size() || std::memcmp(raw.data(), v.raw.data(), raw.size()) != 0;
        }
    }
    if (bad && packMismatches++ < 20 && log) {
        char t[160];
        std::snprintf(t, sizeof(t), "[gpu] packed vertex mismatch: block %llu, %u vertices, fits %d, packed says %d", static_cast<unsigned long long>(b.id),
                      b.count, want ? 1 : 0, fits ? 1 : 0);
        log(t);
    }
}

// A block of the vertex cache (a display list's primitives, decoded once): its raw vertices are
// packed once per texgen layout and copied on every draw after that. Whatever the packed copy does
// not cover goes through drawRuns, exactly as before (G2C_VTXPACK=0: everything).
void GpuRenderer::drawBlock(const GxState& st, const std::shared_ptr<const GxVtxBlock>& b) {
    const u32 n = static_cast<u32>(b->runs.size());
    static const bool off = [] {
        // (the per-draw debug tools count and log draw() calls)
        for (const char* name : {"G2C_XF_RANGE", "G2C_XF_ONLY", "G2C_XF_SET", "G2C_XF_CPU_IF", "G2C_XF_VERIFY", "G2C_XF_LOGFRAME", "G2C_XF_DLOG",
                                 "G2C_DRAWLOG", "G2C_DRAWLOG_VI"}) {
            if (std::getenv(name)) return true;
        }
        const char* e = std::getenv("G2C_VTXPACK");
        return e && std::string(e) == "0";
    }();
    static const bool verify = std::getenv("G2C_VTXPACK_VERIFY") != nullptr;
    static const bool heap = [] {
        const char* e = std::getenv("G2C_VTXHEAP");
        const char* d = std::getenv("G2C_RAW_DIRECT");  // (=0: raw vertices through mRaw, read back by tools)
        return !(e && std::string(e) == "0") && !(d && std::string(d) == "0");
    }();
    static const bool boxes = [] {
        const char* e = std::getenv("G2C_VTXBOX");
        return !(e && std::string(e) == "0");
    }();
    if (off || !mGpuXf || !b->reused || (mCapturing && replayOld())) {
        drawRuns(st, b->runs.data(), n, b->verts());
        return;
    }
    if (!prepareDraw(st)) return;
    {
        prof::FineScope psDraw(prof::GxDraw);
        prof::FineScope psXf(prof::GxXform);
        PackedVariant& v = packedVariant(st, *b);
        bool fits = v.fits;
        if (!fits) {
            packFallSlots++;
        } else if (!gpuClipOn()) {
            bool sure = false;
            if (boxes) boxTests++, sure = boxFits(st, v), boxSure += sure ? 1 : 0;
            if (!sure && !exactFits(st, *b)) fits = false, packFallDepth++;
        }
        if (verify) checkPacked(st, *b, v, fits);
        if (fits) {
            packHits++;
            u32 at = kNoHeap;
            // (recorded for Monitor mode, the vertices go in the pass's raw bytes, unless G2C_REPLAY_HEAP and the
            // match key reads none: they are in the heap, held until the frame's last picture is drawn)
            const bool rec = mCapturing && !mReplaying && heapRecOn() && gpuClipOn() && v.hash != 0;
            if (heap && ((!mCapturing && !mReplaying) || rec) && heapPlace(v)) {
                at = v.heapOff;
                if (v.heapSerial != kUnrecorded) v.heapSerial = kUnrecorded, (rec ? mHeapFrameUsed : mHeapUsed).push_back(&v);
            }
            emitGpuXf(st, v.plan, b->runs.data(), n, b->verts(), v.raw.data(), mCache.draw, mFrameDrawIdx++, at, v.hash);
            return;
        }
    }
    drawRuns(st, b->runs.data(), n, b->verts());
}

void GpuRenderer::draw(const GxState& st, GxPrim prim, GxVertices verts) {
    prof::FineScope profScope(prof::GxDraw);
    if (prim == GxPrim::Lines || prim == GxPrim::LineStrip || prim == GxPrim::Points) {
        drawLinesPoints(st, prim, verts);
        return;
    }
    if (!prepareDraw(st)) return;
    const DrawCache& C = mCache;
    const GxRasterState& rs = C.rs;
    Draw d = C.draw;
    const u32 run = (static_cast<u32>(prim) << 24) | static_cast<u32>(verts.size());
    if (mGpuXf && drawGpuXf(st, &run, 1, verts, d)) {
        return;
    }
    if (mCapturing) {
        // Part of this object can't be interpolated (see matchPass): remember its matrices.
        u32 last = ~0u;
        for (const GxVertex& v : verts) {
            if (v.pnmtx == last) continue;
            last = v.pnmtx;
            mCpuPathMats.push_back(matrixHash(&st.xfMem[v.pnmtx * 4u]));
        }
    }

    // Geometry
    mClip.resize(verts.size());
    {
        prof::FineScope ps(prof::GxXform);
        mXform.setup(st);
        // Denormal inputs (common in lighting/attenuation data) are ~100x slower on x86 and are
        // flushed by the GPU anyway: run the vertex math with FTZ/DAZ, without touching the
        // guest CPU's floating-point mode.
        const unsigned csr = _mm_getcsr();
        _mm_setcsr(csr | 0x8040);
        for (std::size_t i = 0; i < verts.size(); i++) {
            mXform.transform(verts[i], mClip[i]);
        }
        _mm_setcsr(csr);
    }
    prof::FineScope psAsm(prof::GxAssemble);
    d.first = static_cast<u32>(mVerts.size());
    gxForEachTriangle(prim, mClip.size(), [&](std::size_t i0, std::size_t i1, std::size_t i2) {
        GxClipVert poly[9];
        const int n = gxClipNear(mClip[i0], mClip[i1], mClip[i2], poly);
        Vertex pv[9];
        for (int k = 0; k < n; k++) {
            const GxWindowPos wp = gxWindow(st, poly[k], rs.offX, rs.offY);
            Vertex& v = pv[k];
            v.pos[0] = (wp.x / (EFB_W * 0.5f) - 1.0f) * wp.w;
            v.pos[1] = (1.0f - wp.y / (EFB_H * 0.5f)) * wp.w;
            v.pos[2] = (wp.z / 16777215.0f) * wp.w;
            v.pos[3] = wp.w;
            std::memcpy(v.col, poly[k].col, sizeof(v.col));
            std::memcpy(v.tc, poly[k].tc, sizeof(v.tc));
        }
        for (int k = 1; k + 1 < n; k++) {
            mVerts.push_back(pv[0]);
            mVerts.push_back(pv[k]);
            mVerts.push_back(pv[k + 1]);
            trianglesDrawn++;
        }
    });
    d.count = static_cast<u32>(mVerts.size()) - d.first;
    // G2C_DRAWLOG=<frame>: describe every draw of that displayed frame.
    static const long long drawLogEnv = [] { const char* e = std::getenv("G2C_DRAWLOG"); return e ? std::atoll(e) : -1ll; }();
    const long long drawLogAt = drawLogFrame.load() >= 0 ? drawLogFrame.load() : drawLogEnv;
    if (drawLogAt >= 0 && static_cast<long long>(frameCount) == drawLogAt && log) {
        f32 bx0 = 1e9f, by0 = 1e9f, bx1 = -1e9f, by1 = -1e9f;
        for (u32 k = d.first; k < d.first + d.count; k++) {
            const f32 w = mVerts[k].pos[3];
            const f32 x = (mVerts[k].pos[0] / w + 1) * EFB_W * 0.5f, y = (1 - mVerts[k].pos[1] / w) * EFB_H * 0.5f;
            bx0 = std::min(bx0, x), by0 = std::min(by0, y), bx1 = std::max(bx1, x), by1 = std::max(by1, y);
        }
        char buf[512];
        int n = std::snprintf(buf, sizeof(buf), "[draw] prim %u v%zu tri%u bbox %.0f,%.0f-%.0f,%.0f stages %u gens %u ind %u z %06X blend %06X a %06X |",
                              static_cast<u32>(prim), verts.size(), d.count / 3, bx0, by0, bx1, by1, rs.numStages, rs.numTexGens,
                              (st.bp[0x27] & 0xFFFFFF) | (((st.bp[0x00] >> 16) & 7) << 24), st.bp[0x40], st.bp[0x41], st.bp[0xF3]);
        for (u32 s = 0; s < rs.numStages && n < 480; s++) {
            const GxTevStage& ts = rs.stage[s];
            n += std::snprintf(buf + n, sizeof(buf) - n, " %u:%s%u/%u c%06X a%06X k%u,%u", s, ts.texEnable ? "T" : "-", ts.texmap, ts.texcoord, ts.cEnv, ts.aEnv, ts.kc, ts.ka);
        }
        {
            const u32 m0 = verts[0].pnmtx * 4u;
            char tb2[600];
            std::snprintf(tb2, sizeof(tb2), "[draw]    mtx t %g %g %g proj %u p4 %g p5 %g w0 %g", st.xfMemF(m0 + 3), st.xfMemF(m0 + 7), st.xfMemF(m0 + 11),
                          st.xfReg[0x26], st.xfRegF(0x24), st.xfRegF(0x25), mClip.empty() ? 0.0f : mClip[0].c[3]);
            log(buf);
            log(tb2);
            {
                // Lighting: channel controls (color0 color1 alpha0 alpha1), material and ambient
                // colours, the lit lights' colours, the first vertex's colour and normal, and the
                // texture image address of each texture map in use.
                char lb[600];
                int k = std::snprintf(lb, sizeof(lb), "[draw]    chan %X %X %X %X mat %08X %08X amb %08X %08X v0col %.0f,%.0f,%.0f,%.0f nrm %d %.2f %.2f %.2f lights",
                                      st.xfReg[0x0E], st.xfReg[0x0F], st.xfReg[0x10], st.xfReg[0x11], st.xfReg[0x0C], st.xfReg[0x0D], st.xfReg[0x0A], st.xfReg[0x0B],
                                      verts[0].col[0][0], verts[0].col[0][1], verts[0].col[0][2], verts[0].col[0][3], verts[0].hasNormal ? 1 : 0, verts[0].nrm[0], verts[0].nrm[1],
                                      verts[0].nrm[2]);
                for (u32 l = 0; l < 8 && k < 500; l++) k += std::snprintf(lb + k, sizeof(lb) - k, " %08X", st.xfMem[0x600 + l * 0x10 + 3]);
                k += std::snprintf(lb + k, sizeof(lb) - k, " tex");
                for (u32 m = 0; m < 8 && k < 580; m++) {
                    const u32 img = st.bp[(m < 4 ? 0x94 : 0xB4) + (m & 3)];
                    k += std::snprintf(lb + k, sizeof(lb) - k, " %08X", (img & 0xFFFFFF) << 5);
                }
                log(lb);
                u32 mask = 0;  // the lights any channel uses (colour 0/1, alpha 0/1)
                for (u32 ch = 0x0E; ch <= 0x11; ch++) mask |= ((st.xfReg[ch] >> 2) & 0xF) | (((st.xfReg[ch] >> 11) & 0xF) << 4);
                for (u32 l = 0; l < 8; l++) {
                    if (!(mask & (1u << l))) continue;
                    const u32 b = 0x600 + l * 0x10;
                    char lb2[300];
                    std::snprintf(lb2, sizeof(lb2), "[draw]    light%u col %08X cosA %g %g %g distK %g %g %g pos %g %g %g dir %g %g %g", l, st.xfMem[b + 3], st.xfMemF(b + 4), st.xfMemF(b + 5),
                                  st.xfMemF(b + 6), st.xfMemF(b + 7), st.xfMemF(b + 8), st.xfMemF(b + 9), st.xfMemF(b + 10), st.xfMemF(b + 11), st.xfMemF(b + 12), st.xfMemF(b + 13),
                                  st.xfMemF(b + 14), st.xfMemF(b + 15));
                    log(lb2);
                }
            }
            {
                char sb[700];
                int k = std::snprintf(sb, sizeof(sb), "[draw]    gen %06X swap %u%u%u%u/%u%u%u%u regs", st.bp[0x00], rs.swap[0][0], rs.swap[0][1], rs.swap[0][2], rs.swap[0][3],
                                      rs.swap[1][0], rs.swap[1][1], rs.swap[1][2], rs.swap[1][3]);
                for (u32 r = 0; r < 4; r++) k += std::snprintf(sb + k, sizeof(sb) - k, " (%d %d %d %d)", mTevReg[r][0], mTevReg[r][1], mTevReg[r][2], mTevReg[r][3]);
                k += std::snprintf(sb + k, sizeof(sb) - k, " konst");
                for (u32 r = 0; r < 4; r++) k += std::snprintf(sb + k, sizeof(sb) - k, " (%d %d %d %d)", mKonst[r][0], mKonst[r][1], mKonst[r][2], mKonst[r][3]);
                k += std::snprintf(sb + k, sizeof(sb) - k, " indcmd");
                for (u32 s = 0; s < rs.numStages; s++) k += std::snprintf(sb + k, sizeof(sb) - k, " %06X", st.bp[0x10 + s] & 0xFFFFFF);
                k += std::snprintf(sb + k, sizeof(sb) - k, " mtx %06X %06X %06X ss %04X", st.bp[0x06], st.bp[0x07], st.bp[0x08], st.bp[0x25] & 0xFFFF);
                for (u32 t = 0; t < rs.numTexGens && t < 4; t++) k += std::snprintf(sb + k, sizeof(sb) - k, " tc%u %gx%g xf %08X", t, rs.tcScale[t][0], rs.tcScale[t][1], st.xfReg[0x40 + t]);
                log(sb);
                if (d.count) {
                    const Vertex& fv = mVerts[d.first];
                    std::snprintf(sb, sizeof(sb), "[draw]    v0 c0 %g %g %g %g c1 %g %g %g %g t0 %g %g %g t1 %g %g %g t2 %g %g %g", fv.col[0][0], fv.col[0][1], fv.col[0][2], fv.col[0][3],
                                  fv.col[1][0], fv.col[1][1], fv.col[1][2], fv.col[1][3], fv.tc[0][0], fv.tc[0][1], fv.tc[0][2], fv.tc[1][0], fv.tc[1][1], fv.tc[1][2],
                                  fv.tc[2][0], fv.tc[2][1], fv.tc[2][2]);
                    log(sb);
                }
            }
            if (d.count) {
                const Vertex& fv = mVerts[d.first];
                std::snprintf(tb2, sizeof(tb2), "[draw]    zwin %g (vp sz %g oz %g)", fv.pos[2] / fv.pos[3] * 16777215.0f, st.xfRegF(0x1C), st.xfRegF(0x1F));
                log(tb2);
            }
            if (std::getenv("G2C_DRAWLOG_VERTS")) {
                for (std::size_t i = 0; i < std::min<std::size_t>(verts.size(), 6); i++) {
                    const GxVertex& v = verts[i];
                    const u32 mi = v.pnmtx * 4u;
                    std::snprintf(tb2, sizeof(tb2), "[draw]      v%zu pos %g %g %g mtx%u row2 %g %g %g %g clip %g %g %g %g", i, v.pos[0], v.pos[1], v.pos[2], v.pnmtx,
                                  st.xfMemF(mi + 8), st.xfMemF(mi + 9), st.xfMemF(mi + 10), st.xfMemF(mi + 11), mClip[i].c[0], mClip[i].c[1], mClip[i].c[2], mClip[i].c[3]);
                    log(tb2);
                    const u32 nb = 0x400 + (v.pnmtx & 31u) * 3;
                    std::snprintf(tb2, sizeof(tb2), "[draw]        nrm %g %g %g (has %d) nmtx %g %g %g / %g %g %g / %g %g %g pos row0 %g %g %g %g row1 %g %g %g %g", v.nrm[0], v.nrm[1], v.nrm[2],
                                  v.hasNormal ? 1 : 0, st.xfMemF(nb), st.xfMemF(nb + 1), st.xfMemF(nb + 2), st.xfMemF(nb + 3), st.xfMemF(nb + 4), st.xfMemF(nb + 5), st.xfMemF(nb + 6),
                                  st.xfMemF(nb + 7), st.xfMemF(nb + 8), st.xfMemF(mi), st.xfMemF(mi + 1), st.xfMemF(mi + 2), st.xfMemF(mi + 3), st.xfMemF(mi + 4), st.xfMemF(mi + 5),
                                  st.xfMemF(mi + 6), st.xfMemF(mi + 7));
                    log(tb2);
                }
            }
        }
        if (d.count == 0 && !mClip.empty()) {
            char cb[400];
            int k = std::snprintf(cb, sizeof(cb), "[draw]    culled: xf05 %X proj %X p %g %g %g %g %g %g vp %g %g %g %g %g %g |", st.xfReg[0x05], st.xfReg[0x26],
                                  st.xfRegF(0x20), st.xfRegF(0x21), st.xfRegF(0x22), st.xfRegF(0x23), st.xfRegF(0x24), st.xfRegF(0x25),
                                  st.xfRegF(0x1A), st.xfRegF(0x1B), st.xfRegF(0x1C), st.xfRegF(0x1D), st.xfRegF(0x1E), st.xfRegF(0x1F));
            for (std::size_t v = 0; v < std::min<std::size_t>(3, mClip.size()) && k < 380; v++) {
                k += std::snprintf(cb + k, sizeof(cb) - k, " (%g %g %g %g)", mClip[v].c[0], mClip[v].c[1], mClip[v].c[2], mClip[v].c[3]);
            }
            log(cb);
            const GxVertex& v0 = verts[0];
            const u32 m = v0.pnmtx * 4u;
            std::snprintf(cb, sizeof(cb), "[draw]    v0 pos %g %g %g pnmtx %u vcd %08X %08X vat %08X %08X %08X matidx %08X | m %g %g %g %g / %g %g %g %g / %g %g %g %g",
                          v0.pos[0], v0.pos[1], v0.pos[2], v0.pnmtx, st.cp[0x50], st.cp[0x60], st.cp[0x70], st.cp[0x80], st.cp[0x90], st.cp[0x30],
                          st.xfMemF(m), st.xfMemF(m + 1), st.xfMemF(m + 2), st.xfMemF(m + 3), st.xfMemF(m + 4), st.xfMemF(m + 5), st.xfMemF(m + 6),
                          st.xfMemF(m + 7), st.xfMemF(m + 8), st.xfMemF(m + 9), st.xfMemF(m + 10), st.xfMemF(m + 11));
            log(cb);
        }
        for (u32 m = 0; m < 8; m++) {
            if (!rs.texUsed[m]) continue;
            const GxTexSource src = GxTexSource::of(st, m);
            char tb[160];
            std::snprintf(tb, sizeof(tb), "[draw]    tex%u %08X fmt %u %ux%u mode %06X", m, src.addr, src.fmt, src.w, src.h, rs.texMode0[m]);
            log(tb);
            if (const char* dir = std::getenv("G2C_DRAWLOG_TEX")) {
                char fn[256];
                std::snprintf(fn, sizeof(fn), "%s/tex_%08X_f%u_%ux%u.png", dir, src.addr, src.fmt, src.w, src.h);
                static std::unordered_set<std::string> written;  // each texture once: thousands of draws share them
                if (written.insert(fn).second) {
                    std::vector<u32> px;
                    decodeTexture(mMem, src.addr, src.w, src.h, src.fmt, src.pal, src.tlutFmt, px);
                    writePng(fn, src.w, src.h, px);
                }
            }
        }
    }
    if (d.count == 0) return;
    mPeekValid = false;
    if (!mDraws.empty()) {
        Draw& p = mDraws.back();
        if (p.first + p.count == d.first && p.pipeKey == d.pipeKey && p.uniform == d.uniform && std::memcmp(p.sc, d.sc, sizeof(d.sc)) == 0 &&
            std::memcmp(p.tex, d.tex, sizeof(d.tex)) == 0 && std::memcmp(p.sampler, d.sampler, sizeof(d.sampler)) == 0) {
            p.count += d.count;
            return;
        }
    }
    mDraws.push_back(d);
}

// Lines and points, as the GX draws them: a line is widened along x or y (whichever is across
// it, not perpendicular), a point becomes a square, both in EFB pixels from BP 0x22 (sixths of a
// pixel). Coordinates with the line/point offset enabled (SU_SSIZE bits 18/19) spread across the
// widened side by the offset from BP 0x22 (0, 1/16 .. 1 in texture coordinates), so a textured
// point shows its texture. The quads go through the CPU transform; they are never culled.
void GpuRenderer::drawLinesPoints(const GxState& st, GxPrim prim, GxVertices verts) {
    if (!prepareDraw(st)) return;
    const DrawCache& C = mCache;
    const GxRasterState& rs = C.rs;
    Draw d = C.draw;
    d.pipeKey &= ~(kCullBack | kCullFront);
    const bool points = prim == GxPrim::Points;
    const u32 lp = st.bp[0x22];
    const f32 half = static_cast<f32>(points ? (lp >> 8) & 0xFF : lp & 0xFF) / 6.0f * 0.5f;
    static constexpr f32 kTexOff[8] = {0.0f, 1.0f / 16, 1.0f / 8, 1.0f / 4, 1.0f / 2, 1.0f, 1.0f, 1.0f};
    const f32 texOff = kTexOff[points ? (lp >> 19) & 7 : (lp >> 16) & 7];
    u32 offMask = 0;
    for (u32 t = 0; t < 8; t++) {
        if ((st.bp[0x30 + t * 2] >> (points ? 19 : 18)) & 1) offMask |= 1u << t;
    }
    if (log) {  // each kind once, so a run's log shows where lines and points appear
        static std::unordered_set<u64> seen;
        const u64 k = (u64(prim) << 40) ^ (u64(lp & 0x7FFFFF) << 8) ^ offMask;
        if (seen.insert(k).second) {
            char b[160];
            std::snprintf(b, sizeof(b), "[gx] %s, %g px, texture offset %g on coordinates %02X, %zu vertices", points ? "points" : prim == GxPrim::Lines ? "lines" : "line strip",
                          half * 2.0f, texOff, offMask, verts.size());
            log(b);
        }
    }
    if (half <= 0.0f) return;
    if (mCapturing) {
        u32 last = ~0u;
        for (const GxVertex& v : verts) {
            if (v.pnmtx == last) continue;
            last = v.pnmtx;
            mCpuPathMats.push_back(matrixHash(&st.xfMem[v.pnmtx * 4u]));
        }
    }
    mClip.resize(verts.size());
    mXform.setup(st);
    {
        const unsigned csr = _mm_getcsr();
        _mm_setcsr(csr | 0x8040);
        for (std::size_t i = 0; i < verts.size(); i++) mXform.transform(verts[i], mClip[i]);
        _mm_setcsr(csr);
    }
    d.first = static_cast<u32>(mVerts.size());
    // One corner: the vertex's attributes at window position (x, y), its texture coordinates moved
    // by (du, dv) times the offset where enabled.
    auto corner = [&](const GxClipVert& cv, const GxWindowPos& wp, f32 x, f32 y, f32 du, f32 dv) {
        Vertex v;
        v.pos[0] = (x / (EFB_W * 0.5f) - 1.0f) * wp.w;
        v.pos[1] = (1.0f - y / (EFB_H * 0.5f)) * wp.w;
        v.pos[2] = (wp.z / 16777215.0f) * wp.w;
        v.pos[3] = wp.w;
        std::memcpy(v.col, cv.col, sizeof(v.col));
        std::memcpy(v.tc, cv.tc, sizeof(v.tc));
        for (u32 m = offMask; m; m &= m - 1) {
            const u32 t = std::countr_zero(m);
            v.tc[t][0] += du * texOff * v.tc[t][2];
            v.tc[t][1] += dv * texOff * v.tc[t][2];
        }
        return v;
    };
    auto quad = [&](const Vertex& a, const Vertex& b, const Vertex& c, const Vertex& e) {  // a b / c e
        mVerts.push_back(a), mVerts.push_back(b), mVerts.push_back(c);
        mVerts.push_back(b), mVerts.push_back(e), mVerts.push_back(c);
        trianglesDrawn += 2;
    };
    auto visible = [](const GxClipVert& v) { return v.c[3] >= 1e-7f && v.c[2] + v.c[3] >= 0.0f; };
    if (points) {
        for (std::size_t i = 0; i < mClip.size(); i++) {
            if (!visible(mClip[i])) continue;
            const GxWindowPos p = gxWindow(st, mClip[i], rs.offX, rs.offY);
            quad(corner(mClip[i], p, p.x - half, p.y - half, 0, 0), corner(mClip[i], p, p.x + half, p.y - half, 1, 0),
                 corner(mClip[i], p, p.x - half, p.y + half, 0, 1), corner(mClip[i], p, p.x + half, p.y + half, 1, 1));
        }
    } else {
        const std::size_t step = prim == GxPrim::Lines ? 2 : 1;
        for (std::size_t i = 1; i < mClip.size(); i += step) {
            const GxClipVert& v0 = mClip[i - 1];
            const GxClipVert& v1 = mClip[i];
            if (!visible(v0) || !visible(v1)) continue;
            const GxWindowPos p0 = gxWindow(st, v0, rs.offX, rs.offY), p1 = gxWindow(st, v1, rs.offX, rs.offY);
            // Widened across: vertically for a mostly horizontal line, else horizontally.
            const bool horizontal = std::fabs(p1.x - p0.x) >= std::fabs(p1.y - p0.y);
            const f32 ox = horizontal ? 0.0f : half, oy = horizontal ? half : 0.0f;
            const f32 du = horizontal ? 0.0f : 1.0f, dv = horizontal ? 1.0f : 0.0f;
            quad(corner(v0, p0, p0.x - ox, p0.y - oy, 0, 0), corner(v0, p0, p0.x + ox, p0.y + oy, du, dv),
                 corner(v1, p1, p1.x - ox, p1.y - oy, 0, 0), corner(v1, p1, p1.x + ox, p1.y + oy, du, dv));
        }
    }
    d.count = static_cast<u32>(mVerts.size()) - d.first;
    if (d.count == 0) return;
    mPeekValid = false;
    if (!mDraws.empty()) {
        Draw& p = mDraws.back();
        if (p.first + p.count == d.first && p.pipeKey == d.pipeKey && p.uniform == d.uniform && std::memcmp(p.sc, d.sc, sizeof(d.sc)) == 0 &&
            std::memcmp(p.tex, d.tex, sizeof(d.tex)) == 0 && std::memcmp(p.sampler, d.sampler, sizeof(d.sampler)) == 0) {
            p.count += d.count;
            return;
        }
    }
    mDraws.push_back(d);
}

// Matrix slots (in order of first use over the runs; at most 10 position and 10 texture matrices) and
// the raw vertex layout of a GPU-XF draw. Returns the largest k such that runs[0..k) fit, 0 when
// runs[0] needs the CPU path (pl.why). checkDepth: every vertex against the near and far planes too.
u32 GpuRenderer::planGpuXf(const GxState& st, const u32* runs, u32 runCount, GxVertices verts, GpuXfPlan& pl, bool checkDepth) {
    // Matrix slots used by this draw.
    std::memset(pl.posSlot, 0xFF, sizeof(pl.posSlot));
    std::memset(pl.texSlot, 0xFF, sizeof(pl.texSlot));
    xfLayout(st, pl.type0, pl.xtier);
    const u32 type0 = pl.type0;
    u32 nPos = 0, nTex = 0;
    // One pass: matrix slots, and whether any vertex crosses the near/far planes. That geometry needs
    // real clipping before the perspective divide, which the GPU cannot do with depth clipping off,
    // so those draws (like ones with too many matrices) take the CPU path.
    const bool ortho = st.xfReg[0x26] != 0;
    const f32 p4 = st.xfRegF(0x24), p5 = st.xfRegF(0x25);
    u32 lastIdx = ~0u;
    f32 m2[4] = {};
    // Run by run: a run that does not fit ends the batch here, with its slots taken back.
    std::size_t at = 0;
    u32 why = 0;  // why a run doesn't fit (cpuXfWhy): 1 matrices, 2 texture matrices, 3 at or behind the eye, 4 past far, 5 before near
    const bool depth = checkDepth && !gpuClipOn();
    for (u32 r = 0; r < runCount; r++) {
        const std::size_t end = at + (runs[r] & 0xFFFFFF);
        const u32 pos0 = nPos, tex0 = nTex;
        bool fits = true;
        for (std::size_t i = at; i < end && fits; i++) {
            const GxVertex& v = verts[i];
            const u32 p = v.pnmtx & 63;
            if (pl.posSlot[p] == 0xFF) {
                if (nPos == 10) { fits = false, why = 1; break; }
                pl.posSlot[p] = static_cast<u8>(nPos);
                pl.posIdx[nPos++] = p;
            }
            for (u32 m = type0; m; m &= m - 1) {
                const u32 t = v.texmtx[std::countr_zero(m)] & 63;
                if (pl.texSlot[t] == 0xFF) {
                    if (nTex == 10) { fits = false, why = 2; break; }
                    pl.texSlot[t] = static_cast<u8>(nTex);
                    pl.texIdx[nTex++] = t;
                }
            }
            if (!fits) break;
            if (!depth) continue;
            if (v.pnmtx != lastIdx) {
                const u32 b = v.pnmtx * 4u;
                for (u32 k = 0; k < 4; k++) m2[k] = st.xfMemF(b + 8 + k);
                lastIdx = v.pnmtx;
            }
            if (const u32 w = depthWhy(m2, v.pos, p4, p5, ortho)) {
                fits = false, why = w;
                if (w == 3) {  // (stats) a zero position matrix: the whole draw collapsed onto the eye
                    bool zero = true;
                    for (u32 k = 0; k < 12 && zero; k++) zero = st.xfMem[(v.pnmtx * 4u + k) & 0xFFF] == 0;
                    if (zero) cpuXfZeroMtx++;
                }
            }
        }
        if (!fits) {
            for (u32 i = pos0; i < nPos; i++) pl.posSlot[pl.posIdx[i]] = 0xFF;
            for (u32 i = tex0; i < nTex; i++) pl.texSlot[pl.texIdx[i]] = 0xFF;
            nPos = pos0, nTex = tex0;
            runCount = r;
            break;
        }
        at = end;
    }
    pl.nPos = nPos, pl.nTex = nTex, pl.nVerts = static_cast<u32>(at), pl.why = why;
    return runCount;
}

// The raw vertices of a planned GPU-XF draw (pl.stride() bytes each).
void GpuRenderer::packGpuXf(const GpuXfPlan& pl, GxVertices verts, u8* o) {
    const u32 type0 = pl.type0, ntex = pl.ntex(), stride = pl.stride();
    for (const GxVertex& v : verts) {
        std::memcpy(o, v.pos, 12);
        std::memcpy(o + 12, v.nrm, 12);
        std::memcpy(o + 24, v.col[0], 4);
        std::memcpy(o + 28, v.col[1], 4);
        o[32] = pl.posSlot[v.pnmtx & 63];
        o[33] = v.hasNormal ? 1 : 0;
        o[34] = o[35] = 0;
        u8 slots[8] = {};  // type0 only has bits below numGens
        for (u32 m = type0; m; m &= m - 1) {
            const u32 g = std::countr_zero(m);
            slots[g] = pl.texSlot[v.texmtx[g] & 63];
        }
        std::memcpy(o + 36, slots, 8);
        if (ntex) std::memcpy(o + 44, v.tex, ntex * 8);
        o += stride;
    }
}

u32 GpuRenderer::drawGpuXf(const GxState& st, const u32* runs, u32 runCount, GxVertices verts, Draw d) {
    prof::FineScope ps(prof::GxXform);
    // G2C_XF_CPU_IF=dual|lit (debug): send those draws through the CPU transform instead.
    static const int cpuIf = [] {
        const char* e = std::getenv("G2C_XF_CPU_IF");
        return !e ? 0 : std::string(e) == "dual" ? 1 : std::string(e) == "lit" ? 2 : 0;
    }();
    // G2C_XF_RANGE=a,b (debug): per-frame GPU-XF draw indices in [a, b) take the CPU path.
    static const std::pair<u32, u32> range = [] {
        const char* e = std::getenv("G2C_XF_RANGE");
        u32 a = 0, b = 0;
        if (e) std::sscanf(e, "%u,%u", &a, &b);
        return std::make_pair(a, b);
    }();
    // The per-draw debug selections below count draw() calls: batches go through draw() for them.
    static const bool perDrawDebug = range.second > range.first || std::getenv("G2C_XF_ONLY") || std::getenv("G2C_XF_SET") || cpuIf != 0;
    if (runCount > 1 && perDrawDebug) return 0;
    const u32 drawIdx = mFrameDrawIdx++;
    if (drawIdx >= range.first && drawIdx < range.second) return false;
    static const std::pair<long long, long long> only = [] {
        const char* e = std::getenv("G2C_XF_ONLY");
        long long a = -1, b = -1;
        if (e) std::sscanf(e, "%lld,%lld", &a, &b);
        if (b < 0) b = a + 1;
        return std::make_pair(a, b);
    }();
    if (only.first >= 0 && (static_cast<long long>(drawIdx) < only.first || static_cast<long long>(drawIdx) >= only.second)) return false;
    // G2C_XF_SET=a;b;c (debug): only these per-frame indices take the GPU path.
    static const std::vector<u32> onlySet = [] {
        std::vector<u32> v;
        if (const char* e = std::getenv("G2C_XF_SET")) {
            std::string str = e;
            std::size_t p0 = 0;
            while (p0 < str.size()) {
                const std::size_t q = std::min(str.find(';', p0), str.size());
                v.push_back(static_cast<u32>(std::stoul(str.substr(p0, q - p0))));
                p0 = q + 1;
            }
        }
        return v;
    }();
    if (!onlySet.empty() && std::find(onlySet.begin(), onlySet.end(), drawIdx) == onlySet.end()) return false;
    if (cpuIf == 1 && (st.xfReg[0x12] & 1)) return false;
    if (cpuIf == 2 && ((st.xfReg[0x0E] | st.xfReg[0x0F] | st.xfReg[0x10] | st.xfReg[0x11]) & 2)) return false;
    GpuXfPlan pl;
    const u32 done = planGpuXf(st, runs, runCount, verts, pl, true);
    if (done == 0) {
        cpuXfWhy[pl.why]++;
        return 0;
    }
    emitGpuXf(st, pl, runs, done, verts.first(pl.nVerts), nullptr, d, drawIdx);
    return done;
}

// Records a planned GPU-XF draw of runs[0..runCount): the XF blocks, the merge with the previous
// draw, the raw vertices (packed from `verts`, or copied from `packed`) and the indices.
void GpuRenderer::emitGpuXf(const GxState& st, const GpuXfPlan& pl, const u32* runs, u32 runCount, GxVertices verts, const u8* packed, Draw d, u32 drawIdx,
                           u32 heapOff, u64 vtxHash) {
    const GxPrim prim = static_cast<GxPrim>(runs[0] >> 24);  // for the debug logs
    const u32 numGens = std::min<u32>(st.xfReg[0x3F] & 0xF, 8);
    const u32 nPos = pl.nPos, nTex = pl.nTex, xtier = pl.xtier, ntex = pl.ntex(), stride = pl.stride();
    const u32* const posIdx = pl.posIdx;
    const u32* const texIdx = pl.texIdx;
    u32* cursor = nullptr;
    auto pushRow = [&](const u32* w) { std::memcpy(cursor, w, 16), cursor += 4; };
    auto pushF = [&](f32 a, f32 b, f32 c, f32 e) {
        const u32 w[4] = {std::bit_cast<u32>(a), std::bit_cast<u32>(b), std::bit_cast<u32>(c), std::bit_cast<u32>(e)};
        pushRow(w);
    };

    // Regs + lights block: rebuilt only when XF registers, lights or the scissor offset change.
    if (mXfRegsRow == ~0u || mXfRegsXf != st.xfRegsVersion || mXfRegsOff[0] != mCache.rs.offX || mXfRegsOff[1] != mCache.rs.offY) {
        u32 r[58 * 4];
        cursor = r;
        pushF(st.xfRegF(0x20), st.xfRegF(0x21), st.xfRegF(0x22), st.xfRegF(0x23));
        pushF(st.xfRegF(0x24), st.xfRegF(0x25), st.xfReg[0x26] ? 1.0f : 0.0f, 0.0f);
        pushF(st.xfRegF(0x1A), st.xfRegF(0x1B), st.xfRegF(0x1C), st.xfRegF(0x1D));
        pushF(st.xfRegF(0x1E), st.xfRegF(0x1F), mCache.rs.offX, mCache.rs.offY);
        {
            const u32 w[4] = {st.xfReg[0x0E], st.xfReg[0x0F], st.xfReg[0x10], st.xfReg[0x11]};
            pushRow(w);
        }
        auto col = [&](u32 v) { pushF(static_cast<f32>(v >> 24), static_cast<f32>((v >> 16) & 0xFF), static_cast<f32>((v >> 8) & 0xFF), static_cast<f32>(v & 0xFF)); };
        col(st.xfReg[0x0C]);
        col(st.xfReg[0x0D]);
        col(st.xfReg[0x0A]);
        col(st.xfReg[0x0B]);
        {
            const u32 w[4] = {numGens, st.xfReg[0x12] & 1, 0, 0};
            pushRow(w);
        }
        for (u32 g = 0; g < 8; g++) {
            const u32 w[4] = {st.xfReg[0x40 + g], st.xfReg[0x50 + g], 0, 0};
            pushRow(w);
        }
        for (u32 l = 0; l < 8; l++) {
            const u32 b = 0x600 + l * 0x10;
            col(st.xfMem[b + 3]);
            for (u32 k = 0; k < 4; k++) pushF(st.xfMemF(b + 4 + k * 3), st.xfMemF(b + 5 + k * 3), st.xfMemF(b + 6 + k * 3), 0.0f);
        }
        if (mXfRegsRow == ~0u || mXfRegsLast.size() != 58 * 4 || std::memcmp(mXfRegsLast.data(), r, sizeof(r)) != 0) {
            mXfRegsRow = static_cast<u32>(mXfData.size() / 4);
            mXfData.insert(mXfData.end(), r, r + 58 * 4);
            mXfRegsLast.assign(r, r + 58 * 4);
        }
        mXfRegsXf = st.xfRegsVersion, mXfRegsOff[0] = mCache.rs.offX, mXfRegsOff[1] = mCache.rs.offY;
    }

    // Matrix block: reuse the last one when no XF word changed and this draw uses the same slots.
    u32 matRow, matRows, postRel;
    const bool sameMat = mXfMatRow != ~0u && mXfMatVersion == st.xfVersion && mXfMatN[0] == nPos && mXfMatN[1] == nTex &&
                         std::memcmp(mXfMatIdx, posIdx, nPos * sizeof(u32)) == 0 && std::memcmp(mXfMatIdx + 10, texIdx, nTex * sizeof(u32)) == 0;
    if (sameMat) {
        matRow = mXfMatRow, matRows = mXfMatRows, postRel = mXfMatPostRel;
    } else {
        u32 m[(10 + 10 + 10 + 8) * 3 * 4];
        cursor = m;
        auto mtx34 = [&](u32 b) {
            for (u32 rr = 0; rr < 3; rr++) {
                const u32 w[4] = {st.xfMem[(b + rr * 4) & 0xFFF], st.xfMem[(b + rr * 4 + 1) & 0xFFF], st.xfMem[(b + rr * 4 + 2) & 0xFFF], st.xfMem[(b + rr * 4 + 3) & 0xFFF]};
                pushRow(w);
            }
        };
        for (u32 i = 0; i < nPos; i++) mtx34(posIdx[i] * 4);
        for (u32 i = 0; i < nPos; i++) {
            const u32 b = 0x400 + (posIdx[i] & 31) * 3;
            for (u32 rr = 0; rr < 3; rr++) {
                const u32 w[4] = {st.xfMem[b + rr * 3], st.xfMem[b + rr * 3 + 1], st.xfMem[b + rr * 3 + 2], 0};
                pushRow(w);
            }
        }
        for (u32 i = 0; i < nTex; i++) mtx34(texIdx[i] * 4);
        postRel = static_cast<u32>((cursor - m) / 4);
        if (st.xfReg[0x12] & 1) {
            for (u32 g = 0; g < numGens; g++) mtx34(0x500 + (st.xfReg[0x50 + g] & 0x3F) * 4);
        }
        const std::size_t words = static_cast<std::size_t>(cursor - m);
        matRows = static_cast<u32>(words / 4);
        // Reuse the previous draw's matrix block when identical.
        const Draw* prevDraw = mDraws.empty() ? nullptr : &mDraws.back();
        static const bool noMatReuse = std::getenv("G2C_XF_NOREUSE") != nullptr;
        if (!noMatReuse && prevDraw && prevDraw->gpuXf && prevDraw->xfHdr[1] == nPos && prevDraw->xfHdr[2] == nTex && prevDraw->xfHdr[3] == postRel &&
            prevDraw->xfHdr[0] * 4 + words <= mXfData.size() && std::memcmp(&mXfData[prevDraw->xfHdr[0] * 4], m, words * 4) == 0) {
            matRow = prevDraw->xfHdr[0];
        } else {
            matRow = static_cast<u32>(mXfData.size() / 4);
            mXfData.insert(mXfData.end(), m, m + words);
        }
        mXfMatRow = matRow, mXfMatRows = matRows, mXfMatPostRel = postRel, mXfMatVersion = st.xfVersion;
        mXfMatN[0] = nPos, mXfMatN[1] = nTex;
        std::memcpy(mXfMatIdx, posIdx, nPos * sizeof(u32));
        std::memcpy(mXfMatIdx + 10, texIdx, nTex * sizeof(u32));
    }

    d.gpuXf = true;
    d.inHeap = heapOff != kNoHeap;
    d.pipeKey = (d.pipeKey & ~(3u << 18)) | kGpuXfKey | (xtier << 21);
    static const u32 boundsDbg = std::getenv("G2C_XF_BOUNDS") ? 1u : 0u;
    const u32 hdr[8] = {matRow, nPos, nTex, postRel, mXfRegsRow, matRows, boundsDbg, 0};
    std::memcpy(d.xfHdr, hdr, sizeof(hdr));

    // Merge with the previous draw when only the vertices differ.
    Draw* prev = mDraws.empty() ? nullptr : &mDraws.back();
    static const bool noMerge = std::getenv("G2C_XF_NOMERGE") != nullptr;
    const bool merge = !noMerge && prev && prev->gpuXf && !prev->inHeap && !d.inHeap && prev->pipeKey == d.pipeKey && prev->uniform == d.uniform &&
                       std::memcmp(prev->sc, d.sc, sizeof(d.sc)) == 0 &&
                       std::memcmp(prev->tex, d.tex, sizeof(d.tex)) == 0 && std::memcmp(prev->sampler, d.sampler, sizeof(d.sampler)) == 0 &&
                       std::memcmp(prev->xfHdr, d.xfHdr, sizeof(d.xfHdr)) == 0 && prev->rawOff + prev->vtxCount * stride == rawSize();
    const u32 base = merge ? prev->vtxCount : 0;

    // Raw vertices.
    if (!d.inHeap && !merge && vbOnce()) {  // G2C_VB_ONCE: the first vertex is a whole number of strides into the raw bytes
        const std::size_t pad = (stride - rawSize() % stride) % stride;
        if (pad) std::memset(rawAppend(pad), 0, pad);
    }
    const std::size_t rawStart = rawSize();
    if (!d.inHeap) {
        u8* const o = rawAppend(verts.size() * stride);
        if (packed) std::memcpy(o, packed, verts.size() * stride);
        else packGpuXf(pl, verts, o);
    }
    // Indices (triangle lists in the same order as the CPU path); no primitive makes more than one
    // triangle per vertex.
    const std::size_t idxStart = mIdx.size();
    mIdx.resize(idxStart + verts.size() * 3);
    u32* io = mIdx.data() + idxStart;
    u32 runBase = base;
    for (u32 r = 0; r < runCount; r++) {
        const u32 n = runs[r] & 0xFFFFFF;
        gxForEachTriangle(static_cast<GxPrim>(runs[r] >> 24), n, [&](std::size_t i0, std::size_t i1, std::size_t i2) {
            io[0] = runBase + static_cast<u32>(i0);
            io[1] = runBase + static_cast<u32>(i1);
            io[2] = runBase + static_cast<u32>(i2);
            io += 3;
        });
        runBase += n;
    }
    mIdx.resize(static_cast<std::size_t>(io - mIdx.data()));
    const u32 nIdx = static_cast<u32>(mIdx.size() - idxStart);
    trianglesDrawn += nIdx / 3;
    // G2C_XF_LOGFRAME=<frame>: describe lit + dual-tex GPU-XF draws of that frame.
    static const long long xfLogFrame = [] { const char* e = std::getenv("G2C_XF_LOGFRAME"); return e ? std::atoll(e) : -1ll; }();
    if (xfLogFrame >= 0 && static_cast<long long>(frameCount) == xfLogFrame && log) {
        mXform.setup(st);
        f32 bx0 = 1e30f, by0 = 1e30f, bx1 = -1e30f, by1 = -1e30f, wmin = 1e30f, wmax = -1e30f, a0 = 1e30f, a1 = -1e30f;
        u32 front = 0;
        for (const GxVertex& v : verts) {
            GxClipVert cv;
            mXform.transform(v, cv);
            wmin = std::min(wmin, cv.c[3]), wmax = std::max(wmax, cv.c[3]);
            a0 = std::min(a0, cv.col[0][3]), a1 = std::max(a1, cv.col[0][3]);
            if (cv.c[2] + cv.c[3] >= 0 && cv.c[2] <= 0) front++;
            const GxWindowPos wp = gxWindow(st, cv, mCache.rs.offX, mCache.rs.offY);
            bx0 = std::min(bx0, wp.x), by0 = std::min(by0, wp.y), bx1 = std::max(bx1, wp.x), by1 = std::max(by1, wp.y);
        }
        char b2[600];
        std::snprintf(b2, sizeof(b2), "[xflog] prim %u v%zu nPos %u nTex %u gens %u dual %u ctrl %X %X %X %X bbox %.0f,%.0f-%.0f,%.0f w %g..%g inclip %u alpha0 %g..%g blend %06X z %06X acmp %06X stages %u c0 %06X a0 %06X",
                      static_cast<u32>(prim), verts.size(), nPos, nTex, numGens, st.xfReg[0x12] & 1, st.xfReg[0x0E], st.xfReg[0x0F], st.xfReg[0x10], st.xfReg[0x11],
                      bx0, by0, bx1, by1, wmin, wmax, front, a0, a1, st.bp[0x41], st.bp[0x40], st.bp[0xF3], mCache.rs.numStages, st.bp[0xC0], st.bp[0xC1]);
        log(b2);
    }
    // G2C_XF_VERIFY=1: replay the packed data path on the CPU and compare window positions with
    // the CPU transform (catches slot/row plumbing mistakes).
    static const bool verify = std::getenv("G2C_XF_VERIFY") != nullptr;
    if (verify && log) {
        static u32 reported = 0;
        mXform.setup(st);
        auto F = [&](u32 row, u32 k) { return std::bit_cast<f32>(mXfData[row * 4 + k]); };
        const u32 regs = mXfRegsRow;
        for (std::size_t i = 0; i < verts.size() && reported < 40; i++) {
            const u8* rv = mRaw.data() + rawStart + i * stride;
            f32 pos[3];
            std::memcpy(pos, rv, 12);
            const u32 slot = rv[32];
            f32 view[3];
            for (u32 r = 0; r < 3; r++) {
                const u32 row = matRow + slot * 3 + r;
                view[r] = F(row, 0) * pos[0] + F(row, 1) * pos[1] + F(row, 2) * pos[2] + F(row, 3);
            }
            const bool ortho = F(regs + 1, 2) != 0.0f;
            f32 c[4];
            if (!ortho) {
                c[0] = F(regs, 0) * view[0] + F(regs, 1) * view[2];
                c[1] = F(regs, 2) * view[1] + F(regs, 3) * view[2];
                c[2] = F(regs + 1, 0) * view[2] + F(regs + 1, 1);
                c[3] = -view[2];
            } else {
                c[0] = F(regs, 0) * view[0] + F(regs, 1);
                c[1] = F(regs, 2) * view[1] + F(regs, 3);
                c[2] = F(regs + 1, 0) * view[2] + F(regs + 1, 1);
                c[3] = 1.0f;
            }
            GxClipVert cv;
            mXform.transform(verts[i], cv);
            bool bad = false;
            for (int k = 0; k < 4; k++) {
                const f32 tol = 1e-3f * (std::fabs(cv.c[k]) + 1.0f);
                if (!(std::fabs(cv.c[k] - c[k]) <= tol)) bad = true;
            }
            // Lit channels from the packed regs/light rows (needs the view position and normal).
            f32 pnL[3] = {0, 0, 1};
            if (rv[33]) {
                f32 nin[3];
                std::memcpy(nin, rv + 12, 12);
                const u32 nb = matRow + nPos * 3 + slot * 3;
                for (u32 r = 0; r < 3; r++) pnL[r] = F(nb + r, 0) * nin[0] + F(nb + r, 1) * nin[1] + F(nb + r, 2) * nin[2];
                const f32 l = std::sqrt(pnL[0] * pnL[0] + pnL[1] * pnL[1] + pnL[2] * pnL[2]);
                if (l > 1e-20f) pnL[0] /= l, pnL[1] /= l, pnL[2] /= l;
            }
            for (u32 ch = 0; ch < 2 && !bad; ch++) {
                for (u32 part = 0; part < 2 && !bad; part++) {
                    const u32 ctrl = mXfData[(regs + 4) * 4 + ch + part * 2];
                    if (!(ctrl & 2)) continue;
                    f32 res[4], mat[4], lit[4];
                    for (u32 k = 0; k < 4; k++) {
                        mat[k] = (ctrl & 1) ? static_cast<f32>(rv[24 + ch * 4 + k]) : F(regs + 5 + ch, k);
                        lit[k] = (ctrl & 0x40) ? static_cast<f32>(rv[24 + ch * 4 + k]) : F(regs + 7 + ch, k);
                    }
                    const u32 mask = ((ctrl >> 2) & 0xF) | (((ctrl >> 11) & 0xF) << 4), diffFn = (ctrl >> 7) & 3;
                    const bool attnOn = (ctrl >> 9) & 1, spot = (ctrl >> 10) & 1;
                    auto d3 = [](const f32* x, const f32* y) { return x[0] * y[0] + x[1] * y[1] + x[2] * y[2]; };
                    for (u32 l = 0; l < 8; l++) {
                        if (!(mask & (1u << l))) continue;
                        const u32 lr = regs + 18 + l * 5;
                        const f32 cosA[3] = {F(lr + 1, 0), F(lr + 1, 1), F(lr + 1, 2)}, distK[3] = {F(lr + 2, 0), F(lr + 2, 1), F(lr + 2, 2)};
                        const f32 lpos[3] = {F(lr + 3, 0), F(lr + 3, 1), F(lr + 3, 2)}, ldl[3] = {F(lr + 4, 0), F(lr + 4, 1), F(lr + 4, 2)};
                        f32 ld[3] = {lpos[0] - view[0], lpos[1] - view[1], lpos[2] - view[2]};
                        f32 attn = 1.0f;
                        auto nz = [](f32* v) { const f32 q = std::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]); if (q > 1e-20f) v[0] /= q, v[1] /= q, v[2] /= q; };
                        if (attnOn && spot) {
                            const f32 dd2 = d3(ld, ld), dd = std::sqrt(dd2);
                            if (dd > 1e-20f) ld[0] /= dd, ld[1] /= dd, ld[2] /= dd;
                            const f32 cs = std::max(0.0f, d3(ld, ldl));
                            auto poly2 = [](const f32* k, f32 t) { f32 v = k[0]; if (k[1] != 0.0f) v += k[1] * t; if (k[2] != 0.0f) v += k[2] * t * t; return v; };
                            const f32 num = std::max(0.0f, poly2(cosA, cs));
                            const f32 den = poly2(distK, dd);
                            attn = den != 0.0f ? num / den : 0.0f;
                        } else if (attnOn) {
                            std::memcpy(ld, lpos, sizeof(ld));
                            nz(ld);
                            const f32 aa = d3(pnL, ld) >= 0.0f ? std::max(0.0f, d3(pnL, ldl)) : 0.0f;
                            auto poly2 = [](const f32* k, f32 t) { f32 v = k[0]; if (k[1] != 0.0f) v += k[1] * t; if (k[2] != 0.0f) v += k[2] * t * t; return v; };
                            const f32 num = std::max(0.0f, poly2(cosA, aa));
                            const f32 den = poly2(distK, aa);
                            attn = den != 0.0f ? num / den : 0.0f;
                        } else {
                            nz(ld);
                        }
                        f32 diff = 1.0f;
                        if (diffFn == 1) diff = d3(pnL, ld);
                        else if (diffFn == 2) diff = std::max(0.0f, d3(pnL, ld));
                        for (u32 k = 0; k < 4; k++) lit[k] += attn * diff * F(lr, k);
                    }
                    for (u32 k = 0; k < 4; k++) res[k] = mat[k] * std::clamp(lit[k], 0.0f, 255.0f) / 255.0f;
                    for (u32 k = part ? 3 : 0; k < (part ? 4u : 3u); k++) {
                        if (std::fabs(res[k] - cv.col[ch][k]) > 0.5f) {
                            bad = true;
                            char b3[200];
                            std::snprintf(b3, sizeof(b3), "[xfverify]   lit ch%u part%u ctrl %X comp %u: cpu %g packed %g", ch, part, ctrl, k, cv.col[ch][k], res[k]);
                            log(b3);
                        }
                    }
                }
            }
            // Unlit colour channels and matrix texgens from the packed data.
            const u32 ctrlW[4] = {mXfData[(regs + 4) * 4], mXfData[(regs + 4) * 4 + 1], mXfData[(regs + 4) * 4 + 2], mXfData[(regs + 4) * 4 + 3]};
            for (u32 ch = 0; ch < 2 && !bad; ch++) {
                for (u32 part = 0; part < 2; part++) {
                    const u32 ctrl = ctrlW[ch + part * 2];
                    if (ctrl & 2) continue;  // lit: skipped here
                    for (u32 k = part ? 3 : 0; k < (part ? 4u : 3u); k++) {
                        const f32 mat = (ctrl & 1) ? static_cast<f32>(rv[24 + ch * 4 + k]) : F(regs + 5 + ch, k);
                        if (std::fabs(mat - cv.col[ch][k]) > 0.01f) bad = true;
                    }
                }
            }
            const u32 ng = mXfData[(regs + 9) * 4];
            // Normal from the packed normal rows.
            f32 pn[3] = {0, 0, 1};
            if (rv[33]) {
                f32 nin[3];
                std::memcpy(nin, rv + 12, 12);
                const u32 nb = matRow + nPos * 3 + slot * 3;
                for (u32 r = 0; r < 3; r++) pn[r] = F(nb + r, 0) * nin[0] + F(nb + r, 1) * nin[1] + F(nb + r, 2) * nin[2];
                const f32 l = std::sqrt(pn[0] * pn[0] + pn[1] * pn[1] + pn[2] * pn[2]);
                if (l > 1e-20f) pn[0] /= l, pn[1] /= l, pn[2] /= l;
            }
            const bool dualOn = mXfData[(regs + 9) * 4 + 1] != 0;
            for (u32 g = 0; g < ng && !bad; g++) {
                const u32 info = mXfData[(regs + 10 + g) * 4];
                const u32 type = (info >> 4) & 7, row = (info >> 7) & 31;
                if (type != 0) continue;
                f32 src[4] = {0, 0, 1, 1};
                if (row == 0) std::memcpy(src, pos, 12);
                else if (row == 1) std::memcpy(src, pn, 12);
                else if (row >= 5 && row <= 12) { if (row - 5 < ntex) std::memcpy(src, rv + 44 + (row - 5) * 8, 8); }
                if (!((info >> 2) & 1)) src[2] = 1.0f;
                const u32 tb = matRow + nPos * 6 + rv[36 + g] * 3;
                f32 t3[3];
                for (u32 k = 0; k < 3; k++) t3[k] = F(tb + k, 0) * src[0] + F(tb + k, 1) * src[1] + F(tb + k, 2) * src[2] + F(tb + k, 3) * src[3];
                if (!((info >> 1) & 1)) t3[2] = 1.0f;
                if (dualOn) {
                    const u32 post = mXfData[(regs + 10 + g) * 4 + 1];
                    f32 vin[3] = {t3[0], t3[1], t3[2]};
                    if ((post >> 8) & 1) {
                        const f32 l = std::sqrt(vin[0] * vin[0] + vin[1] * vin[1] + vin[2] * vin[2]);
                        if (l > 1e-20f) vin[0] /= l, vin[1] /= l, vin[2] /= l;
                    }
                    const u32 pb = matRow + postRel + g * 3;
                    for (u32 k = 0; k < 3; k++) t3[k] = F(pb + k, 0) * vin[0] + F(pb + k, 1) * vin[1] + F(pb + k, 2) * vin[2] + F(pb + k, 3);
                }
                for (u32 k = 0; k < 3; k++) {
                    if (!(std::fabs(t3[k] - cv.tc[g][k]) <= 1e-3f * (std::fabs(t3[k]) + 1.0f))) {
                        bad = true;
                        char b3[300];
                        std::snprintf(b3, sizeof(b3), "[xfverify]   gen %u info %X post %X row %u dual %d: cpu %g %g %g packed %g %g %g", g, info,
                                      mXfData[(regs + 10 + g) * 4 + 1], row, dualOn ? 1 : 0, cv.tc[g][0], cv.tc[g][1], cv.tc[g][2], t3[0], t3[1], t3[2]);
                        log(b3);
                        break;
                    }
                }
            }
            if (bad) {
                reported++;
                char b2[400];
                std::snprintf(b2, sizeof(b2), "[xfverify] vtx %zu/%zu pnmtx %u slot %u nPos %u matRow %u: cpu %g %g %g %g packed %g %g %g %g (proj ortho %d) col0 %g %g %g %g ctrl %X %X %X %X gens %u",
                              i, verts.size(), verts[i].pnmtx, slot, nPos, matRow, cv.c[0], cv.c[1], cv.c[2], cv.c[3], c[0], c[1], c[2], c[3], ortho ? 1 : 0,
                              cv.col[0][0], cv.col[0][1], cv.col[0][2], cv.col[0][3], ctrlW[0], ctrlW[1], ctrlW[2], ctrlW[3], ng);
                log(b2);
            }
        }
    }
    mPeekValid = false;
    static const long long dlog = [] { const char* e = std::getenv("G2C_XF_DLOG"); return e ? std::atoll(e) : -1ll; }();
    if (dlog >= 0 && static_cast<long long>(frameCount) >= dlog && static_cast<long long>(frameCount) <= dlog + 3 && drawIdx >= 1660 && drawIdx < 1700 && log) {
        char b2[400];
        std::snprintf(b2, sizeof(b2), "[xfd] f%llu i%u prim %u v%zu merge %d hdr %u %u %u %u %u key %X uni %u rawOff %zu idx %zu xfV %llu bpV %llu regsRow %u",
                      static_cast<unsigned long long>(frameCount), drawIdx, static_cast<u32>(prim), verts.size(), merge ? 1 : 0, d.xfHdr[0], d.xfHdr[1],
                      d.xfHdr[2], d.xfHdr[3], d.xfHdr[4], d.pipeKey, d.uniform, rawStart, idxStart, static_cast<unsigned long long>(st.xfVersion),
                      static_cast<unsigned long long>(st.bpVersion), mXfRegsRow);
        log(b2);
    }
    if (merge) {
        prev->vtxHash = 0;  // more vertices than the variant's
        prev->vtxCount += static_cast<u32>(verts.size());
        prev->idxCount += nIdx;
    } else {
        d.rawOff = d.inHeap ? heapOff : static_cast<u32>(rawStart);
        d.vtxHash = packed ? vtxHash : 0;
        if (mDrawRow) {  // the shader reads these two rows (a merged draw shares its first draw's)
            d.hdrRow = static_cast<u32>(mXfData.size() / 4);
            mXfData.insert(mXfData.end(), d.xfHdr, d.xfHdr + 8);
        }
        d.vtxCount = static_cast<u32>(verts.size());
        d.idxFirst = static_cast<u32>(idxStart);
        d.idxCount = nIdx;
        d.first = 0, d.count = 0;
        mDraws.push_back(d);
    }
}

void GpuRenderer::pushQuad(const Draw& proto, f32 x0, f32 y0, f32 x1, f32 y1, f32 z) {
    Draw d = proto;
    d.first = static_cast<u32>(mVerts.size());
    d.count = 6;
    auto vtx = [&](f32 x, f32 y) {
        Vertex v{};
        v.pos[0] = x / (EFB_W * 0.5f) - 1.0f;
        v.pos[1] = 1.0f - y / (EFB_H * 0.5f);
        v.pos[2] = z;
        v.pos[3] = 1.0f;
        mVerts.push_back(v);
    };
    vtx(x0, y0), vtx(x1, y0), vtx(x1, y1);
    vtx(x0, y0), vtx(x1, y1), vtx(x0, y1);
    mDraws.push_back(d);
    mPeekValid = false;
}

// ------------------------------------------------------------------ submission
SDL_GPUCommandBuffer* GpuRenderer::takeCmd() {
    if (mPendingCmd) {
        mPendingFlushes = 0;
        return std::exchange(mPendingCmd, nullptr);
    }
    mPendingBytes = 0;
    mUpCur = mVboCur = mIboCur = mXfCur = mRawUpCur = mRawVboCur = 0;  // the only place they reset: a fresh command buffer
    mPendingSerial = ++mCmdSerial;
    return SDL_AcquireGPUCommandBuffer(mDev);
}

void GpuRenderer::submitPending() {
    if (mPendingCmd) submit(std::exchange(mPendingCmd, nullptr)), submits++;
    mPendingFlushes = 0;
}

namespace {
u64 gHandTicks = 0, gHandCount = 0;  // command buffers handed to the graphics driver: time inside the call, and how many
}

void GpuRenderer::submit(SDL_GPUCommandBuffer* cmd) {
    const auto retire = [&] {
        SDL_ReleaseGPUFence(mDev, mInFlight.front().first);
        mInFlightBytes -= mInFlight.front().second;
        mInFlight.pop_front();
        mGpuDoneSerial = std::max(mGpuDoneSerial, mInFlightSerial.front());
        mInFlightSerial.pop_front();
    };
    while (!mInFlight.empty() && SDL_QueryGPUFence(mDev, mInFlight.front().first)) retire();
    const std::size_t bytes = std::exchange(mPendingBytes, 0);
    const u64 handStart = prof::now();
    SDL_GPUFence* f = SDL_SubmitGPUCommandBufferAndAcquireFence(cmd);
    gHandTicks += prof::now() - handStart, gHandCount++;  // (the frame rate log: the time inside the graphics driver)
    if (!f) return;
    // A frame is about 6 command buffers, and each extra picture replays them all: with the limit of one
    // frame's worth the render thread waited for the GPU inside every frame of two pictures or more
    // (about 1 ms), and for 5 to 8 ms a frame whenever the GPU was a little slower for a moment (a laptop
    // GPU's clock goes up and down), which took the extra picture away again every few seconds. So the
    // limit is a frame's worth for each picture; the bytes held are limited as before.
    // When pictures are taken away the limit only falls as the queue empties: falling at once made the
    // render thread wait for a dozen command buffers in the frame that was already too slow (6 to 22 ms).
    const std::size_t want = mInFlightFixed ? mInFlightMax : mInFlightMax * std::max<u32>(mPictures, 1);
    mInFlightLimit = want >= mInFlightLimit ? want : std::max(want, std::min(mInFlightLimit, mInFlight.size() + 1));
    const std::size_t most = mInFlightLimit;
    mInFlight.emplace_back(f, bytes);
    mInFlightSerial.push_back(mPendingSerial);
    mInFlightBytes += bytes;
    const std::size_t n = mInFlight.size(), mb = mInFlightBytes >> 20;
    if (n > mInFlightPeak || mb >= mHeldPeak + 128) {
        // (a new high: 4 to 8 command buffers, then powers of two; from 256 MB, every 128 MB more)
        const bool more = (n > mInFlightPeak && n >= 4 && (n <= 8 || (n & (n - 1)) == 0)) || (mb >= mHeldPeak + 128 && mb >= 256);
        mInFlightPeak = std::max(mInFlightPeak, n), mHeldPeak = std::max(mHeldPeak, mb);
        if (log && more) {
            log("[gpu] " + std::to_string(n) + " command buffers in flight holding " + std::to_string(mb) + " MB (the most so far; the render thread waits past " +
                (most ? std::to_string(most) : std::string("any number")) + " or " + (mHeldMax ? std::to_string(mHeldMax >> 20) + " MB)" : "any size)"));
        }
    }
    while (!mInFlight.empty() && ((most && mInFlight.size() > most) || (mHeldMax && mInFlightBytes > mHeldMax))) {
        {
            prof::Scope ps(prof::GpuWait);
            SDL_WaitForGPUFences(mDev, true, &mInFlight.front().first, 1);
        }
        retire();
    }
}

void GpuRenderer::flush(const s32* rr, const CopyJob* job) {
    prof::Scope profScope(prof::GpuFlush);
    // A replay draws a recorded pass from its own vectors and the frame's uploaded vertices (uploadFrame).
    const ReplayPass* const res = mResident;
    const std::vector<Draw>& draws = res ? res->draws : mDraws;
    const std::vector<TevUniforms>& uniforms = res ? res->uniforms : mUniforms;
    if (draws.empty() && mUploads.empty() && !rr && !job) {
        return;
    }
    flushes++;
    const u64 flushStart = prof::now();
    struct FlushTimer {  // (stats) the recording's flushes
        u64& total;
        u64 start;
        bool on;
        ~FlushTimer() {
            if (on) total += prof::now() - start;
        }
    } flushTimer{replayTicks[0], flushStart, mCapturing && !mReplaying};
    if (mCapturing && !mReplaying) {
        // Recording a frame for the replays, which draw it: only reading the EFB back now needs the
        // frame so far on the GPU. Texture uploads wait for the next flush that draws.
        if (!mDraws.empty() || job) capturePass(job);
        if (!rr && !replayOld()) {
            mFrameRelease.insert(mFrameRelease.end(), mRelease.begin(), mRelease.end());
            mRelease.clear();
            mXfRegsRow = ~0u, mXfMatRow = ~0u;
            return;
        }
        drawRecorded();
        job = nullptr;  // done with its pass
    }
    std::size_t heapBytes = 0;
    for (const PackedVariant* v : mHeapUploads) heapBytes += v->raw.size();
    // A segment recorded straight into mRawUp: unmap it; it is copied to mRawVbo below.
    const std::size_t directBytes = mRawMap ? mRawSize : 0, rawUpBase = mRawBase;
    const bool rawLost = mRawLost;
    if (rawLost) mRawLost = false, mRawSize = 0;
    if (mRawMap) {
        SDL_UnmapGPUTransferBuffer(mDev, mRawUp);
        mRawMap = nullptr;
        mRawPeak = std::max(mRawPeak, mRawSize);
        mRawSize = 0;
    }
    const std::size_t vOff = align512(mStage.size());
    std::size_t vBytes = 0;
    for (Draw& d : mDraws) {
        if (d.gpuXf) continue;
        const u32 tier = (d.pipeKey >> 18) & 3, stride = 48 + (tier == 0 ? 2 : tier == 1 ? 4 : 8) * 12;
        d.byteOff = static_cast<u32>(vBytes);
        vBytes += static_cast<std::size_t>(d.count) * stride;
    }
    static const std::size_t rawPad = [] { const char* e = std::getenv("G2C_XF_PAD"); return e ? static_cast<std::size_t>(std::atoll(e)) : 0; }();
    const std::size_t rawOff = ((vBytes + 15) & ~std::size_t(15)) + rawPad;
    const std::size_t vboBytes = rawOff + mRaw.size();
    const std::size_t iOff = align512(vOff + vboBytes), iBytes = mIdx.size() * 4;
    const std::size_t xOff = align512(iOff + iBytes), xBytes = mXfData.size() * 4;
    const std::size_t segment = xBytes ? xOff + xBytes : iBytes ? iOff + iBytes : vOff + vboBytes;
    const std::size_t hOff = align512(segment), total = heapBytes ? hOff + heapBytes : segment;
    // This flush's bytes go after the earlier flushes' in the pending command buffer's copy of each
    // buffer; when they do not fit, that one is submitted and the buffers grow to hold a whole command
    // buffer's worth (what the earlier flushes used and this one needs).
    const auto alignTo = [](std::size_t v, std::size_t a) { return (v + a - 1) & ~(a - 1); };
    const std::size_t upCum = alignTo(mPendingCmd ? mUpCur : 0, 512) + total, vboCum = alignTo(mPendingCmd ? mVboCur : 0, 16) + vboBytes,
                      iboCum = alignTo(mPendingCmd ? mIboCur : 0, 4) + iBytes, xfCum = alignTo(mPendingCmd ? mXfCur : 0, 16) + xBytes,
                      rawVboCum = alignTo(mPendingCmd ? mRawVboCur : 0, 16) + directBytes;
    const bool spill = mPendingCmd && ((mUpCur && total && upCum > mUpSize) || (mVboCur && vboBytes && vboCum > mVboSize) ||
                                       (mIboCur && iBytes && iboCum > mIboSize) || (mXfCur && xBytes && xfCum > mXfBufSize) ||
                                       (mRawVboCur && directBytes && rawVboCum > mRawVboSize));
    if (spill) submitPending();
    const u32 carried = mPendingFlushes;
    SDL_GPUCommandBuffer* cmd = takeCmd();
    if (!cmd) {
        if (log) log(std::string("[gpu] SDL_AcquireGPUCommandBuffer: ") + SDL_GetError());
        return;
    }
    // The heap draws recorded since the last flush are in this command buffer.
    for (PackedVariant* v : mHeapUsed) v->heapSerial = mPendingSerial;
    mHeapUsed.clear();
    const std::size_t upBase = alignTo(mUpCur, 512), vboBase = alignTo(mVboCur, 16), iboBase = alignTo(mIboCur, 4), xfBase = alignTo(mXfCur, 16);
    const u32 xfRow = static_cast<u32>(xfBase / 16);
    const std::size_t rawVboBase = alignTo(mRawVboCur, 16);
    if (std::max(directBytes, spill ? rawVboCum : 0) > mRawVboSize) {
        if (mRawVbo) SDL_ReleaseGPUBuffer(mDev, mRawVbo);
        mRawVboSize = static_cast<u32>(std::max<std::size_t>(std::max(directBytes, spill ? rawVboCum : 0) * 2, 4u << 20));
        SDL_GPUBufferCreateInfo bi{};
        bi.usage = SDL_GPU_BUFFERUSAGE_VERTEX;
        bi.size = mRawVboSize;
        mRawVbo = SDL_CreateGPUBuffer(mDev, &bi);
    }
    uploadBytes += total;
    heapUploadBytes += heapBytes, uploadVertexBytes += heapBytes;
    drawsSubmitted += draws.size();
    uploadVertexBytes += vboBytes + directBytes, uploadIndexBytes += iBytes, uploadXfBytes += xBytes, uploadTextureBytes += mStage.size();
    if (total) {
        if (std::max(total, spill ? upCum : 0) > mUpSize) {
            if (mUp) SDL_ReleaseGPUTransferBuffer(mDev, mUp);
            mUpSize = static_cast<u32>(std::max<std::size_t>(std::max(total, spill ? upCum : 0) * 2, 8u << 20));
            SDL_GPUTransferBufferCreateInfo tb{};
            tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD;
            tb.size = mUpSize;
            mUp = SDL_CreateGPUTransferBuffer(mDev, &tb);
        }
        if (std::max(vboBytes, spill ? vboCum : 0) > mVboSize) {
            if (mVbo) SDL_ReleaseGPUBuffer(mDev, mVbo);
            mVboSize = static_cast<u32>(std::max<std::size_t>(std::max(vboBytes, spill ? vboCum : 0) * 2, 4u << 20));
            SDL_GPUBufferCreateInfo bi{};
            bi.usage = SDL_GPU_BUFFERUSAGE_VERTEX;
            bi.size = mVboSize;
            mVbo = SDL_CreateGPUBuffer(mDev, &bi);
        }
        auto growBuffer = [&](SDL_GPUBuffer*& buf, u32& size, std::size_t need, SDL_GPUBufferUsageFlags usage) {
            if (need <= size) return;  // (a buffer in use by the pending command buffer is never grown: see spill)
            if (buf) SDL_ReleaseGPUBuffer(mDev, buf);
            static const bool big = std::getenv("G2C_XF_BIGBUF") != nullptr;
            size = static_cast<u32>(std::max<std::size_t>(need * 2, big ? (64u << 20) : (1u << 20)));
            SDL_GPUBufferCreateInfo bi{};
            bi.usage = usage;
            bi.size = size;
            buf = SDL_CreateGPUBuffer(mDev, &bi);
        };
        growBuffer(mIbo, mIboSize, std::max(iBytes, spill ? iboCum : 0), SDL_GPU_BUFFERUSAGE_INDEX);
        growBuffer(mXfBuf, mXfBufSize, std::max(xBytes, spill ? xfCum : 0), SDL_GPU_BUFFERUSAGE_GRAPHICS_STORAGE_READ);
        u8* p = static_cast<u8*>(SDL_MapGPUTransferBuffer(mDev, mUp, upBase == 0)) + upBase;
        if (!mRaw.empty()) std::memcpy(p + vOff + rawOff, mRaw.data(), mRaw.size());
        if (iBytes) std::memcpy(p + iOff, mIdx.data(), iBytes);
        if (xBytes) std::memcpy(p + xOff, mXfData.data(), xBytes);
        if (!mStage.empty()) std::memcpy(p, mStage.data(), mStage.size());
        std::size_t hAt = hOff;
        for (const PackedVariant* v : mHeapUploads) std::memcpy(p + hAt, v->raw.data(), v->raw.size()), hAt += v->raw.size();
        for (const Draw& d : mDraws) {
            if (d.gpuXf) continue;
            const u32 tier = (d.pipeKey >> 18) & 3, stride = 48 + (tier == 0 ? 2 : tier == 1 ? 4 : 8) * 12;
            u8* o = p + vOff + d.byteOff;
            if (stride == sizeof(Vertex)) {
                std::memcpy(o, &mVerts[d.first], static_cast<std::size_t>(d.count) * stride);
            } else {
                for (u32 k = 0; k < d.count; k++, o += stride) std::memcpy(o, &mVerts[d.first + k], stride);
            }
        }
        SDL_UnmapGPUTransferBuffer(mDev, mUp);
        SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
        for (const Upload& up : mUploads) {
            SDL_GPUTextureTransferInfo src{mUp, static_cast<Uint32>(upBase + up.offset), up.w, up.h};
            SDL_GPUTextureRegion dst{};
            dst.texture = up.tex;
            dst.mip_level = up.level;
            dst.w = up.w, dst.h = up.h, dst.d = 1;
            SDL_UploadToGPUTexture(cp, &src, &dst, false);
        }
        if (vboBytes) {
            SDL_GPUTransferBufferLocation src{mUp, static_cast<Uint32>(upBase + vOff)};
            SDL_GPUBufferRegion dst{mVbo, static_cast<Uint32>(vboBase), static_cast<Uint32>(vboBytes)};
            SDL_UploadToGPUBuffer(cp, &src, &dst, vboBase == 0);
        }
        if (directBytes && mRawVbo) {
            SDL_GPUTransferBufferLocation src{mRawUp, static_cast<Uint32>(rawUpBase)};
            SDL_GPUBufferRegion dst{mRawVbo, static_cast<Uint32>(rawVboBase), static_cast<Uint32>(directBytes)};
            SDL_UploadToGPUBuffer(cp, &src, &dst, rawVboBase == 0);
        }
        if (iBytes) {
            SDL_GPUTransferBufferLocation src{mUp, static_cast<Uint32>(upBase + iOff)};
            SDL_GPUBufferRegion dst{mIbo, static_cast<Uint32>(iboBase), static_cast<Uint32>(iBytes)};
            SDL_UploadToGPUBuffer(cp, &src, &dst, iboBase == 0);
        }
        if (xBytes) {
            SDL_GPUTransferBufferLocation src{mUp, static_cast<Uint32>(upBase + xOff)};
            SDL_GPUBufferRegion dst{mXfBuf, static_cast<Uint32>(xfBase), static_cast<Uint32>(xBytes)};
            SDL_UploadToGPUBuffer(cp, &src, &dst, xfBase == 0);
        }
        hAt = hOff;
        for (const PackedVariant* v : mHeapUploads) {
            SDL_GPUTransferBufferLocation src{mUp, static_cast<Uint32>(upBase + hAt)};
            SDL_GPUBufferRegion dst{mVtxHeap, v->heapOff, static_cast<Uint32>(v->raw.size())};
            SDL_UploadToGPUBuffer(cp, &src, &dst, false);  // not cycled: a fresh buffer would lose every other block in it
            hAt += v->raw.size();
        }
        mHeapUploads.clear();
        SDL_EndGPUCopyPass(cp);
        // What the command buffer keeps until the GPU is done with it: a whole copy of each cycled buffer
        // (see submit), counted at the first write to it.
        mPendingBytes += (upBase == 0 ? mUpSize : 0) + (vboBytes && vboBase == 0 ? mVboSize : 0) + (directBytes && mRawVbo ? (mRawUpCur == 0 ? mRawUpSize : 0) + (rawVboBase == 0 ? mRawVboSize : 0) : 0) +
                         (iBytes && iboBase == 0 ? mIboSize : 0) + (xBytes && xfBase == 0 ? mXfBufSize : 0);
        mUpCur = static_cast<u32>(upBase + total);
        if (vboBytes) mVboCur = static_cast<u32>(vboBase + vboBytes);
        if (iBytes) mIboCur = static_cast<u32>(iboBase + iBytes);
        if (xBytes) mXfCur = static_cast<u32>(xfBase + xBytes);
        if (directBytes && mRawVbo) mRawUpCur = static_cast<u32>(rawUpBase + directBytes), mRawVboCur = static_cast<u32>(rawVboBase + directBytes);
    }
    if (!draws.empty() || mFirstPass) {
        SDL_GPUColorTargetInfo ct[2]{};
        ct[0].texture = mEfbColor;
        ct[0].load_op = mFirstPass ? SDL_GPU_LOADOP_CLEAR : SDL_GPU_LOADOP_LOAD;
        ct[0].store_op = SDL_GPU_STOREOP_STORE;
        ct[0].clear_color = {0, 0, 0, 0};
        if (mZMirror) {
            ct[1].texture = mEfbDepthMirror;
            ct[1].load_op = ct[0].load_op;
            ct[1].store_op = SDL_GPU_STOREOP_STORE;
            ct[1].clear_color = {1, 1, 1, 1};
        }
        if (!mZLogged && log) {  // (the log callback is set only after create)
            mZLogged = true;
            log(mZMirror ? std::string("[gpu] depth: R32F copy in every pass (") + mZWhy + ")" : std::string("[gpu] depth: read from the depth buffer"));
        }
        SDL_GPUDepthStencilTargetInfo dt{};
        dt.texture = mEfbDepth;
        dt.load_op = ct[0].load_op;
        dt.store_op = SDL_GPU_STOREOP_STORE;
        dt.clear_depth = 1.0f;
        dt.stencil_load_op = SDL_GPU_LOADOP_DONT_CARE;
        dt.stencil_store_op = SDL_GPU_STOREOP_DONT_CARE;
        SDL_GPURenderPass* rp = SDL_BeginGPURenderPass(cmd, ct, mZMirror ? 2 : 1, &dt);
        mFirstPass = false;
        SDL_GPUViewport vp{0, 0, static_cast<float>(mEfbPW), static_cast<float>(mEfbPH), 0.0f, 1.0f};
        SDL_SetGPUViewport(rp, &vp);
        // The vertex buffer binding last made: GPU-XF and CPU-path draws may use different buffers.
        u32 boundOff = ~0u;
        SDL_GPUBuffer* boundBuf = nullptr;
        if (iBytes || (res && mReplayIbo)) {
            SDL_GPUBufferBinding ib{res ? mReplayIbo : mIbo, res ? res->iboAt : static_cast<u32>(iboBase)};
            SDL_BindGPUIndexBuffer(rp, &ib, SDL_GPU_INDEXELEMENTSIZE_32BIT);
        }
        if (xBytes) {
            SDL_BindGPUVertexStorageBuffers(rp, 0, &mXfBuf, 1);
            if (mDrawRow) {
                const u32 pass[4] = {xfRow, 0, 0, 0};  // this flush's first row in the buffer
                SDL_PushGPUVertexUniformData(cmd, 0, pass, sizeof(pass));
            }
        }
        const u32* curHdr = nullptr;
        SDL_GPUGraphicsPipeline* curPipe = nullptr;
        u32 curUniform = ~0u;
        // Scissor and samplers are set only when they differ from the previous draw's.
        s32 curSc[4] = {-1, -1, -1, -1};
        SDL_GPUTexture* curTex[8] = {};
        SDL_GPUSampler* curSampler[8] = {};
        if (mPipeThread.joinable()) {
            std::lock_guard<std::mutex> g(mPipeLock);
            for (auto& [k, pipe] : mPipeDone) mPipelines[k] = pipe;
            mPipeDone.clear();
        }
        u64 uberCount = 0;
        u64 cnt[8] = {};  // (stats) replay counters: pipelines, sampler sets, scissors, TEV pushes, vertex binds, same-state runs
        // G2C_REPLAY_LIST: the pass's draws resolved once a frame; a picture makes only the calls that differ.
        const bool useList = res && mDrawRow && vbOnce() && listOn();
        if (useList) {
            if (!res->listBuilt) buildList(*res);
            uberCount = res->listUber;
            for (const ListDraw& e : res->list) {
                const Draw& d = draws[e.draw];
                if (e.flags & kListBind) SDL_BindGPUGraphicsPipeline(rp, e.pipe), cnt[0]++;
                if (e.flags & kListScissor) SDL_SetGPUScissor(rp, &e.sc), cnt[2]++;
                if (e.flags & kListSamplers) {
                    SDL_GPUTextureSamplerBinding tsb[8];
                    for (u32 m = 0; m < 8; m++) {
                        tsb[m].texture = d.tex[m];
                        tsb[m].sampler = d.sampler[m];
                    }
                    SDL_BindGPUFragmentSamplers(rp, 0, tsb, 8);
                    cnt[1]++;
                }
                if (e.flags & kListUniform) SDL_PushGPUFragmentUniformData(cmd, 0, &uniforms[d.uniform], sizeof(TevUniforms)), cnt[3]++;
                cnt[5] += (e.flags & kListChanged) != 0;
                if (d.gpuXf) {
                    if (rawLost && !d.inHeap) continue;
                    const u32 bindAt = d.inHeap ? 0 : res->rawAt;
                    SDL_GPUBuffer* const buf = d.inHeap ? mVtxHeap : mReplayVbo;
                    if (bindAt != boundOff || buf != boundBuf) {
                        SDL_GPUBufferBinding vbb[2] = {{buf, bindAt}, {mIota, 0}};
                        SDL_BindGPUVertexBuffers(rp, 0, vbb, 2);
                        boundOff = bindAt, boundBuf = buf;
                        cnt[4]++;
                    }
                    if (d.hdrRow < kIotaRows) SDL_DrawGPUIndexedPrimitives(rp, d.idxCount, 1, d.idxFirst, e.firstVertex, d.hdrRow);
                    continue;
                }
                const u32 off = res->vboAt + d.byteOff;
                if (off != boundOff || mReplayVbo != boundBuf) {
                    SDL_GPUBufferBinding vbb{mReplayVbo, off};
                    SDL_BindGPUVertexBuffers(rp, 0, &vbb, 1);
                    boundOff = off, boundBuf = mReplayVbo;
                }
                SDL_DrawGPUPrimitives(rp, d.count, 1, 0, 0);
            }
        }
        for (const Draw& d : draws) {
            if (useList) break;
            SDL_GPUGraphicsPipeline* p = nullptr;
            if (d.ps) {
                const u64 mapKey = d.pipeKey | (u64(d.ps) << 32);
                auto known = mPipelines.find(mapKey);
                if (known != mPipelines.end()) {
                    p = known->second;
                } else if (mPipeQueued.insert(mapKey).second) {
                    {
                        std::lock_guard<std::mutex> g(mPipeLock);
                        mPipeJobs.push_back({d.pipeKey, d.ps, mSpecShaders[d.ps - 1].shader});
                    }
                    mPipeWake.notify_one();
                }
            }
            if (!p) p = pipeline(d.pipeKey), uberCount++;
            if (!p) continue;
            bool changed = p != curPipe;
            if (p != curPipe) {
                cnt[0]++;
                SDL_BindGPUGraphicsPipeline(rp, p);
                curPipe = p;
            }
            if (std::memcmp(curSc, d.sc, sizeof(curSc)) != 0) {
                const s32 x0 = physX(d.sc[0]), y0 = physY(d.sc[1]);
                SDL_Rect sc{x0, y0, physX(d.sc[0] + d.sc[2]) - x0, physY(d.sc[1] + d.sc[3]) - y0};
                SDL_SetGPUScissor(rp, &sc);
                cnt[2]++, changed = true;
                std::memcpy(curSc, d.sc, sizeof(curSc));
            }
            if (std::memcmp(curTex, d.tex, sizeof(curTex)) != 0 || std::memcmp(curSampler, d.sampler, sizeof(curSampler)) != 0) {
                SDL_GPUTextureSamplerBinding tsb[8];
                for (u32 m = 0; m < 8; m++) {
                    tsb[m].texture = d.tex[m];
                    tsb[m].sampler = d.sampler[m];
                }
                SDL_BindGPUFragmentSamplers(rp, 0, tsb, 8);
                cnt[1]++, changed = true;
                std::memcpy(curTex, d.tex, sizeof(curTex));
                std::memcpy(curSampler, d.sampler, sizeof(curSampler));
            }
            if (d.uniform != curUniform) {
                SDL_PushGPUFragmentUniformData(cmd, 0, &uniforms[d.uniform], sizeof(TevUniforms));
                curUniform = d.uniform;
                cnt[3]++, changed = true;
            }
            cnt[5] += changed || &d == draws.data();
            if (d.gpuXf && rawLost && !d.inHeap) continue;
            if (d.gpuXf) {
                const u32 off = d.inHeap ? d.rawOff : res ? res->rawAt + d.rawOff : directBytes ? static_cast<u32>(rawVboBase) + d.rawOff : static_cast<u32>(vboBase + rawOff) + d.rawOff;
                SDL_GPUBuffer* const buf = d.inHeap ? mVtxHeap : res ? mReplayVbo : directBytes ? mRawVbo : mVbo;
                // G2C_VB_ONCE: the buffer is bound where the segment starts and the draw starts at its own
                // vertex (offsets are whole strides), so draws of one segment share one bind.
                u32 bindAt = off;
                s32 firstVertex = 0;
                if (vbOnce()) {
                    const u32 xt = (d.pipeKey >> 21) & 3, stride = 44 + (xt == 0 ? 0 : xt == 1 ? 2 : xt == 2 ? 4 : 8) * 8;
                    bindAt = d.inHeap ? 0 : off - d.rawOff;
                    firstVertex = static_cast<s32>(d.rawOff / stride);
                }
                if (bindAt != boundOff || buf != boundBuf) {
                    SDL_GPUBufferBinding vbb[2] = {{buf, bindAt}, {mIota, 0}};
                    SDL_BindGPUVertexBuffers(rp, 0, vbb, mDrawRow ? 2 : 1);
                    boundOff = bindAt, boundBuf = buf;
                    cnt[4]++;
                }
                if (mDrawRow) {
                    if (d.hdrRow < kIotaRows) SDL_DrawGPUIndexedPrimitives(rp, d.idxCount, 1, d.idxFirst, firstVertex, d.hdrRow);
                    continue;
                }
                // Re-bind the XF storage buffer for every draw: SDL's D3D12 backend can move to
                // a new descriptor heap between draws (sampler heaps fill quickly) without
                // re-setting this table, leaving the vertex shader reading a stale descriptor.
                SDL_BindGPUVertexStorageBuffers(rp, 0, &mXfBuf, 1);
                // Push the 32-byte header for every draw rather than relying on the previous
                // push staying bound across pipeline changes.
                // (the header's rows are relative to this flush's XF data; the buffer holds earlier flushes' first)
                u32 hdr[8];
                std::memcpy(hdr, d.xfHdr, sizeof(hdr));
                hdr[0] += xfRow, hdr[4] += xfRow;
                SDL_PushGPUVertexUniformData(cmd, 0, hdr, sizeof(hdr));
                curHdr = d.xfHdr;
                SDL_DrawGPUIndexedPrimitives(rp, d.idxCount, 1, d.idxFirst, firstVertex, 0);
                continue;
            }
            const u32 off = (res ? res->vboAt : static_cast<u32>(vboBase)) + d.byteOff;
            SDL_GPUBuffer* const buf = res ? mReplayVbo : mVbo;
            if (off != boundOff || buf != boundBuf) {
                SDL_GPUBufferBinding vbb{buf, off};
                SDL_BindGPUVertexBuffers(rp, 0, &vbb, 1);
                boundOff = off, boundBuf = buf;
            }
            SDL_DrawGPUPrimitives(rp, d.count, 1, 0, 0);
        }
        SDL_EndGPURenderPass(rp);
        if (mReplaying) {
            replayCnt[0]++, replayCnt[1] += draws.size(), replayCnt[8] += xBytes;
            for (u32 i = 0; i < 6; i++) replayCnt[2 + i] += cnt[i];
        }
        uberDraws.fetch_add(uberCount, std::memory_order_relaxed);
        allDraws.fetch_add(draws.size(), std::memory_order_relaxed);
    }
    XfbSlot* xfbSlot = nullptr;
    int directPic = -1;
    // An in-between picture may leave out a texture copy nothing reads (replayFrame decides).
    const bool doCopy = job && !(mSkipCopy && !job->xfb);
    const u64 copyStart = doCopy ? prof::now() : 0;
    if (doCopy) {
        struct {
            s32 src[4];
            u32 fmt[4];
        } cu = {{job->sx, job->sy, job->half ? 1 : 0, job->depth ? 1 : 0}, {job->fmt, job->xfb ? 1u : 0u, mEfbPW - 1, mEfbPH - 1}};
        SDL_GPUColorTargetInfo ct{};
        // Direct presentation: a shown picture goes into its own texture, which the window draws.
        directPic = mDirect && job->xfb && !mHoldXfb ? acquirePicture(job->w, job->h) : -1;
        ct.texture = directPic >= 0 ? mPics[directPic].tex : job->tex;
        ct.load_op = SDL_GPU_LOADOP_DONT_CARE;
        ct.store_op = SDL_GPU_STOREOP_STORE;
        SDL_GPURenderPass* rp = SDL_BeginGPURenderPass(cmd, &ct, 1, nullptr);
        SDL_GPUViewport vp{0, 0, static_cast<float>(job->w), static_cast<float>(job->h), 0.0f, 1.0f};
        SDL_SetGPUViewport(rp, &vp);
        SDL_Rect sc{0, 0, static_cast<int>(job->w), static_cast<int>(job->h)};
        SDL_SetGPUScissor(rp, &sc);
        SDL_BindGPUGraphicsPipeline(rp, mCopyPipe);
        SDL_GPUTextureSamplerBinding tsb[2] = {{mEfbColor, mPointSampler}, {zSource(), mPointSampler}};
        SDL_BindGPUFragmentSamplers(rp, 0, tsb, 2);
        SDL_PushGPUFragmentUniformData(cmd, 0, &cu, sizeof(cu));
        SDL_DrawGPUPrimitives(rp, 3, 1, 0, 0);
        SDL_EndGPURenderPass(rp);
        gpuCopies++;
        if (job->xfb && !mHoldXfb && directPic < 0) {
            if (mXfbPending == 3) pollXfb(true);
            xfbSlot = &mXfb[(mXfbHead + mXfbPending) % 3];
            xfbSlot->w = job->w, xfbSlot->h = job->h;
            xfbSlot->displayAt = mNextDisplayAt;
            SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
            SDL_GPUTextureRegion src{};
            src.texture = job->tex;
            src.w = job->w, src.h = job->h, src.d = 1;
            SDL_GPUTextureTransferInfo dst{xfbSlot->buf, 0, job->w, job->h};
            SDL_DownloadFromGPUTexture(cp, &src, &dst);
            SDL_EndGPUCopyPass(cp);
        }
    }
    if (doCopy) copyTicks[job->xfb ? 1 : 0] += prof::now() - copyStart;
    static const bool batch = [] { const char* e = std::getenv("G2C_GPU_BATCH"); return !e || *e != '0'; }();
    static const bool batchRaw = [] { const char* e = std::getenv("G2C_GPU_BATCH_RAW"); return !e || *e != '0'; }();
    // G2C_XF_READBACK=1 (debug): read the XF storage buffer back after this flush and compare.
    static const bool xfReadback = std::getenv("G2C_XF_READBACK") != nullptr;
    SDL_GPUTransferBuffer* xfDown = nullptr;
    if (xfReadback && xBytes && !rr) {
        SDL_GPUTransferBufferCreateInfo tb{};
        tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
        tb.size = static_cast<Uint32>(xBytes);
        xfDown = SDL_CreateGPUTransferBuffer(mDev, &tb);
        SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
        SDL_GPUBufferRegion src{mXfBuf, static_cast<Uint32>(xfBase), static_cast<Uint32>(xBytes)};
        SDL_GPUTransferBufferLocation dst{xfDown, 0};
        SDL_DownloadFromGPUBuffer(cp, &src, &dst);
        SDL_EndGPUCopyPass(cp);
    }
    if (xfDown) {
        SDL_GPUFence* f = SDL_SubmitGPUCommandBufferAndAcquireFence(cmd);
        SDL_WaitForGPUFences(mDev, true, &f, 1);
        mGpuDoneSerial = std::max(mGpuDoneSerial, mPendingSerial);
        if (xfbSlot) {
            xfbSlot->fence = f;  // already signalled
            mXfbPending++;
        } else {
            SDL_ReleaseGPUFence(mDev, f);
        }
        const u32* p2 = static_cast<const u32*>(SDL_MapGPUTransferBuffer(mDev, xfDown, false));  // (this flush's rows)
        std::size_t bad = 0, firstBad = ~std::size_t(0);
        for (std::size_t k = 0; k < mXfData.size(); k++) {
            if (p2[k] != mXfData[k]) { if (!bad) firstBad = k; bad++; }
        }
        SDL_UnmapGPUTransferBuffer(mDev, xfDown);
        SDL_ReleaseGPUTransferBuffer(mDev, xfDown);
        if (bad && log) {
            char b2[160];
            std::snprintf(b2, sizeof(b2), "[xfreadback] %zu of %zu words differ (first at word %zu)", bad, mXfData.size(), firstBad);
            log(b2);
        }
    } else if (xfbSlot) {
        xfbSlot->fence = SDL_SubmitGPUCommandBufferAndAcquireFence(cmd);
        xfbSlot->serial = mPendingSerial;
        xfbSlot->bytes = std::exchange(mPendingBytes, 0);  // (with the batched flushes before it)
        mInFlightBytes += xfbSlot->bytes;
        mXfbPending++;
    } else if (rr) {
        const s32 px0 = physX(rr[0]), py0 = physY(rr[1]);
        const u32 w = static_cast<u32>(physX(rr[0] + rr[2]) - px0), h = static_cast<u32>(physY(rr[1] + rr[3]) - py0);
        SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
        SDL_GPUTextureRegion src{};
        src.texture = mEfbColor;
        src.x = static_cast<Uint32>(px0), src.y = static_cast<Uint32>(py0);
        src.w = w, src.h = h, src.d = 1;
        SDL_GPUTextureTransferInfo dst{mDown, 0, w, h};
        SDL_DownloadFromGPUTexture(cp, &src, &dst);
        dst.offset = static_cast<Uint32>(align512(w * h * 4));  // depth
        if (mZMirror) {
            src.texture = mEfbDepthMirror;
            SDL_DownloadFromGPUTexture(cp, &src, &dst);
        }
        SDL_EndGPUCopyPass(cp);
        const bool haveDepth = mZMirror || readDepth(cmd, px0, py0, w, h, mDown, dst.offset);
        SDL_GPUFence* fence = SDL_SubmitGPUCommandBufferAndAcquireFence(cmd);
        if (fence) {
            SDL_WaitForGPUFences(mDev, true, &fence, 1);
            SDL_ReleaseGPUFence(mDev, fence);
            mGpuDoneSerial = std::max(mGpuDoneSerial, mPendingSerial);
        }
        const u8* p = static_cast<const u8*>(SDL_MapGPUTransferBuffer(mDev, mDown, false));
        if (p) {
            if (w == static_cast<u32>(rr[2]) && h == static_cast<u32>(rr[3])) {
                mReadColor.resize(static_cast<std::size_t>(w) * h);
                mReadDepth.resize(static_cast<std::size_t>(w) * h);
                std::memcpy(mReadColor.data(), p, mReadColor.size() * 4);
                std::memcpy(mReadDepth.data(), p + align512(w * h * 4), mReadDepth.size() * 4);
            } else {
                unscale(reinterpret_cast<const u32*>(p), w, h, rr, mReadColor);
                unscale(reinterpret_cast<const f32*>(p + align512(w * h * 4)), w, h, rr, mReadDepth);
            }
            if (!haveDepth) std::fill(mReadDepth.begin(), mReadDepth.end(), 1.0f);  // far
            SDL_UnmapGPUTransferBuffer(mDev, mDown);
        }
        std::memcpy(mReadRect, rr, sizeof(mReadRect));
        readbacks++;
    } else if (directPic < 0 && (!directBytes || batchRaw) && batch && carried < 8 && (!mHeldMax || mPendingBytes < mHeldMax / 4)) {
        mPendingCmd = cmd;  // goes with the picture (or the next readback)
        mPendingFlushes = carried + 1;
    } else {
        submit(cmd);
    }
    if (mPendingCmd != cmd) submits++;
    if (directPic >= 0) {
        // Submitted: the window's later command buffers see it (one queue, in order).
        std::lock_guard<std::mutex> g(frameLock);
        mPicQueue.push_back({mNextDisplayAt, directPic});
        const u64 arrived = SDL_GetTicksNS(), due = mNextDisplayAt ? mNextDisplayAt : arrived;
        mPics[directPic].frame = mFrameSerial, mPics[directPic].due = mNextDisplayAt, mPics[directPic].queuedAt = arrived, mPics[directPic].t = mNextT;
        if (mLastArrival && mArrivals.size() < 8192) mArrivals.push_back(static_cast<float>(arrived - mLastArrival) / 1e6f);
        if (mLastDue && mDues.size() < 8192) mDues.push_back(static_cast<float>(static_cast<s64>(due - mLastDue)) / 1e6f);
        mLastArrival = arrived, mLastDue = due;
    }
    if (mCapturing) {
        mFrameRelease.insert(mFrameRelease.end(), mRelease.begin(), mRelease.end());
    } else {
        for (SDL_GPUTexture* t : mRelease) SDL_ReleaseGPUTexture(mDev, t);
    }
    mRelease.clear();
    mVerts.clear();
    mRaw.clear();
    mIdx.clear();
    mXfData.clear();
    mXfRegsRow = ~0u;
    mXfMatRow = ~0u;
    mDraws.clear();
    mUniforms.clear();
    mUploads.clear();
    mStage.clear();
}

// Depth of the EFB rectangle (px0, py0, w, h) at the internal resolution, as R32F floats at `offset`
// in `dst`, pixel for pixel as the depth buffer holds it: a small pass copies it to mDepthRead, which
// is then downloaded. Recorded into cmd, not submitted. False if mDepthRead can't be made.
bool GpuRenderer::readDepth(SDL_GPUCommandBuffer* cmd, s32 px0, s32 py0, u32 w, u32 h, SDL_GPUTransferBuffer* dst, u32 offset) {
    if (w > mDepthReadW || h > mDepthReadH) {
        if (mDepthRead) mRelease.push_back(mDepthRead);
        SDL_GPUTextureCreateInfo ti{};
        ti.type = SDL_GPU_TEXTURETYPE_2D;
        ti.format = SDL_GPU_TEXTUREFORMAT_R32_FLOAT;
        ti.usage = SDL_GPU_TEXTUREUSAGE_COLOR_TARGET;
        ti.width = std::max(w, mDepthReadW);
        ti.height = std::max(h, mDepthReadH);
        ti.layer_count_or_depth = 1;
        ti.num_levels = 1;
        mDepthRead = SDL_CreateGPUTexture(mDev, &ti);
        mDepthReadW = mDepthRead ? ti.width : 0, mDepthReadH = mDepthRead ? ti.height : 0;
        if (!mDepthRead) {
            if (log) log(std::string("[gpu] depth read texture: ") + SDL_GetError());
            return false;
        }
    }
    SDL_GPUColorTargetInfo ct{};
    ct.texture = mDepthRead;
    ct.load_op = SDL_GPU_LOADOP_DONT_CARE;
    ct.store_op = SDL_GPU_STOREOP_STORE;
    ct.cycle = true;
    SDL_GPURenderPass* rp = SDL_BeginGPURenderPass(cmd, &ct, 1, nullptr);
    SDL_GPUViewport vp{0, 0, static_cast<float>(w), static_cast<float>(h), 0.0f, 1.0f};
    SDL_SetGPUViewport(rp, &vp);
    SDL_Rect sc{0, 0, static_cast<int>(w), static_cast<int>(h)};
    SDL_SetGPUScissor(rp, &sc);
    SDL_BindGPUGraphicsPipeline(rp, mDepthPipe);
    const SDL_GPUTextureSamplerBinding tsb{mEfbDepth, mPointSampler};
    SDL_BindGPUFragmentSamplers(rp, 0, &tsb, 1);
    const s32 off[4] = {px0, py0, 0, 0};
    SDL_PushGPUFragmentUniformData(cmd, 0, off, sizeof(off));
    SDL_DrawGPUPrimitives(rp, 3, 1, 0, 0);
    SDL_EndGPURenderPass(rp);
    SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
    SDL_GPUTextureRegion src{};
    src.texture = mDepthRead;
    src.w = w, src.h = h, src.d = 1;
    SDL_GPUTextureTransferInfo to{dst, offset, w, h};
    SDL_DownloadFromGPUTexture(cp, &src, &to);
    SDL_EndGPUCopyPass(cp);
    return true;
}

// G2C_GPU_ZVERIFY=1 (testing): the depth of the EFB rectangle (at the internal resolution) read from
// the depth buffer, as depth-buffer mode reads it, and from the R32F copy, compared bit for bit and
// as the 24-bit values peeks and copies make of them. Waits for the GPU.
void GpuRenderer::verifyDepth(int kind, s32 px0, s32 py0, u32 w, u32 h) {
    if (mFirstPass) return;  // nothing drawn into them yet
    SDL_GPUCommandBuffer* cmd = takeCmd();  // after the passes so far
    if (!cmd) return;
    const u32 half = static_cast<u32>(align512(static_cast<std::size_t>(w) * h * 4));
    if (2 * half > mZVerifySize) {
        if (mZVerifyDown) SDL_ReleaseGPUTransferBuffer(mDev, mZVerifyDown);
        SDL_GPUTransferBufferCreateInfo tb{};
        tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
        tb.size = 2 * half;
        mZVerifyDown = SDL_CreateGPUTransferBuffer(mDev, &tb);
        mZVerifySize = mZVerifyDown ? 2 * half : 0;
    }
    const bool read = mZVerifyDown && readDepth(cmd, px0, py0, w, h, mZVerifyDown, 0);
    if (read) {
        SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
        SDL_GPUTextureRegion src{};
        src.texture = mEfbDepthMirror;
        src.x = static_cast<Uint32>(px0), src.y = static_cast<Uint32>(py0);
        src.w = w, src.h = h, src.d = 1;
        SDL_GPUTextureTransferInfo dst{mZVerifyDown, half, w, h};
        SDL_DownloadFromGPUTexture(cp, &src, &dst);
        SDL_EndGPUCopyPass(cp);
    }
    SDL_GPUFence* f = SDL_SubmitGPUCommandBufferAndAcquireFence(cmd);
    submits++;
    if (!f) return;
    SDL_WaitForGPUFences(mDev, true, &f, 1);
    SDL_ReleaseGPUFence(mDev, f);
    const u8* p = read ? static_cast<const u8*>(SDL_MapGPUTransferBuffer(mDev, mZVerifyDown, false)) : nullptr;
    if (!p) {
        if (log) log("[zverify] could not read the depth back");
        return;
    }
    const auto z24 = [](u32 bits) { return static_cast<u32>(std::clamp(std::lround(std::bit_cast<f32>(bits) * 16777215.0f), 0l, 16777215l)); };
    for (u32 y = 0; y < h; y++) {
        for (u32 x = 0; x < w; x++) {
            const std::size_t at = (static_cast<std::size_t>(y) * w + x) * 4;
            u32 a, b;  // depth buffer, R32F copy
            std::memcpy(&a, p + at, 4);
            std::memcpy(&b, p + half + at, 4);
            if (a == b) continue;
            mZVerifyRaw[kind]++;
            const u32 za = z24(a), zb = z24(b);
            mZVerifyZ24[kind] += za != zb;
            // The first differences that are not 24-bit zero on both sides (a denormal or -0.0 may be
            // flushed in one).
            if ((za || zb) && mZVerifyListed < 20 && log) {
                mZVerifyListed++;
                char s[160];
                std::snprintf(s, sizeof(s), "[zverify] %s %u,%u: depth buffer %08X (%06X), copy %08X (%06X)", kind ? "copy" : "snapshot",
                              px0 + x, py0 + y, a, za, b, zb);
                log(s);
            }
        }
    }
    SDL_UnmapGPUTransferBuffer(mDev, mZVerifyDown);
    mZVerifyChecks[kind]++;
    mZVerifyPixels[kind] += static_cast<u64>(w) * h;
    if (log && (mZVerifyChecks[kind] == 1 || mZVerifyChecks[kind] % 100 == 0)) {
        char s[200];
        std::snprintf(s, sizeof(s), "[zverify] %s: %llu checks, %llu pixels, %llu differ in bits, %llu as 24-bit depth", kind ? "copy" : "snapshot",
                      static_cast<unsigned long long>(mZVerifyChecks[kind]), static_cast<unsigned long long>(mZVerifyPixels[kind]),
                      static_cast<unsigned long long>(mZVerifyRaw[kind]), static_cast<unsigned long long>(mZVerifyZ24[kind]));
        log(s);
    }
}

// ------------------------------------------------------------------ EFB access and copies
// Pointer depth peeks (StarPointerPeekZ and friends). Design:
//  * The guest thread (or the GX parse thread when it is on) parses the FIFO and answers the draw-sync
//    token itself, so by the time the game peeks, the render worker is up to a frame behind and the scene's depth (cleared again before the
//    frame ends) is not on the GPU yet. A synchronous read would stall the guest and, after the
//    clear, return "far".
//  * So the worker snapshots the EFB (colour+depth, any pixel can be asked for) at each draw-sync
//    token and starts an async readback with a fence.
//  * The readback used to be completed only by the NEXT token on the worker, costing a whole extra
//    frame, or more when the fence was late (the aim lagged the pointer by 3-43 VI). Now the peeking
//    thread completes it too (peekCached -> completeSnapshotLocked): it polls the pending fence and,
//    if the readback is still running, waits for it for a few ms at most (the GPU is at most one frame
//    behind, so this is short). A peek therefore sees the newest snapshot the GPU can deliver.
//  * Snapshots keep being taken for a long time after the last peek (kPeekKeep snapshot attempts, one per draw-sync token or frame), so that a peek
//    after a quiet spell finds a valid one instead of falling back to a direct read (= cleared depth).
// All fence/snapshot state is guarded by mSnapLock (worker thread and guest thread both touch it).
void GpuRenderer::completeSnapshotLocked(bool wait) {
    if (!mSnapFence) return;
    if (!SDL_QueryGPUFence(mDev, mSnapFence)) {
        // Wait at most once per readback: after a timeout the other peeks of the frame (several per
        // frame) must not each wait again.
        if (!wait || mSnapWaitedSeq == mSnapSeqPending) return;
        mSnapWaitedSeq = mSnapSeqPending;
        static const Uint64 waitNs = [] {
            const char* e = std::getenv("G2C_PEEK_WAIT_MS");
            return static_cast<Uint64>(std::max(0.0, e ? std::atof(e) : 4.0) * 1e6);
        }();
        // Bounded wait: SDL has no timed fence wait, so poll.
        const Uint64 t0 = SDL_GetTicksNS();
        const u64 tick0 = prof::now();
        peekWaits++;
        while (!SDL_QueryGPUFence(mDev, mSnapFence)) {
            if (SDL_GetTicksNS() - t0 > waitNs) {
                peekTimeouts++, peekWaitTicks += prof::now() - tick0;
                return;
            }
            SDL_DelayNS(100000);
        }
        peekWaitTicks += prof::now() - tick0;
    }
    SDL_ReleaseGPUFence(mDev, mSnapFence);
    mSnapFence = nullptr;
    const u32 w = mSnapW, h = mSnapH;
    const std::size_t colorBytes = align512(static_cast<std::size_t>(w) * h * 4);
    SDL_GPUTransferBuffer* buf = mSnapDown[mSnapPendBuf];
    if (const u8* p = static_cast<const u8*>(SDL_MapGPUTransferBuffer(mDev, buf, false))) {
        unmapSnapshotLocked();  // the one before
        if (w == EFB_W && h == EFB_H) {
            mSnapMapped = p, mSnapMappedBuf = mSnapPendBuf, mSnapDepthAt = colorBytes;  // peeks read it there
        } else {
            static constexpr s32 whole[4] = {0, 0, static_cast<s32>(EFB_W), static_cast<s32>(EFB_H)};
            if (mSnapPendingColor) unscale(reinterpret_cast<const u32*>(p), w, h, whole, mSnapColor);
            unscale(reinterpret_cast<const f32*>(p + colorBytes), w, h, whole, mSnapDepth);
            SDL_UnmapGPUTransferBuffer(mDev, buf);
        }
        mSnapValid = true;
        mSnapSeqDone = mSnapSeqPending;
        mSnapHasColor = mSnapPendingColor;
    }
}

void GpuRenderer::unmapSnapshotLocked() {
    if (!mSnapMapped) return;
    SDL_UnmapGPUTransferBuffer(mDev, mSnapDown[mSnapMappedBuf]);
    mSnapMapped = nullptr, mSnapMappedBuf = -1;
}

void GpuRenderer::snapshotForPeeks() {
    std::lock_guard<std::mutex> g(mSnapLock);
    if (mPeekFrames.load(std::memory_order_relaxed) <= 0 && !peekForce()) {
        mSnapValid = false;  // too old to answer the next peek
        return;
    }
    if (mZVerify) {
        verifyDepth(0, 0, 0, mEfbPW, mEfbPH);  // (no count down: snapshots all along)
    } else {
        mPeekFrames.fetch_sub(1, std::memory_order_relaxed);
    }
    // At a scaled internal resolution the EFB is point-sampled down to 640x528 first (on the GPU); and
    // always when depth comes from the depth buffer, which can't be downloaded (at 1x an exact copy).
    const bool onGpu = mUnscalePipe && mSnapColorTex && mSnapDepthTex && (!mZMirror || mEfbPW != EFB_W || mEfbPH != EFB_H);
    const u32 w = onGpu ? EFB_W : mEfbPW, h = onGpu ? EFB_H : mEfbPH;
    const std::size_t colorBytes = align512(static_cast<std::size_t>(w) * h * 4);
    completeSnapshotLocked(false);
    if (mSnapFence) return;  // the last one is still on its way
    const int b = mSnapMappedBuf == 0 ? 1 : 0;  // not the one peeks are reading
    if (!mSnapDown[b]) {
        SDL_GPUTransferBufferCreateInfo tb{};
        tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD;
        tb.size = static_cast<Uint32>(colorBytes + static_cast<std::size_t>(w) * h * 4);
        mSnapDown[b] = SDL_CreateGPUTransferBuffer(mDev, &tb);
        if (!mSnapDown[b]) return;
    }
    mSnapPendBuf = b;
    SDL_GPUCommandBuffer* cmd = takeCmd();  // after the passes so far
    if (!cmd) return;
    if (onGpu) {
        SDL_GPUColorTargetInfo ct[2]{};
        ct[0].texture = mSnapColorTex, ct[1].texture = mSnapDepthTex;
        ct[0].load_op = ct[1].load_op = SDL_GPU_LOADOP_DONT_CARE;
        ct[0].store_op = ct[1].store_op = SDL_GPU_STOREOP_STORE;
        SDL_GPURenderPass* rp = SDL_BeginGPURenderPass(cmd, ct, 2, nullptr);
        SDL_GPUViewport vp{0, 0, static_cast<float>(EFB_W), static_cast<float>(EFB_H), 0.0f, 1.0f};
        SDL_SetGPUViewport(rp, &vp);
        SDL_BindGPUGraphicsPipeline(rp, mUnscalePipe);
        SDL_GPUTextureSamplerBinding tsb[2] = {{mEfbColor, mPointSampler}, {zSource(), mPointSampler}};
        SDL_BindGPUFragmentSamplers(rp, 0, tsb, 2);
        const f32 u[4] = {mScaleX, mScaleY, static_cast<f32>(mEfbPW - 1), static_cast<f32>(mEfbPH - 1)};
        SDL_PushGPUFragmentUniformData(cmd, 0, u, sizeof(u));
        SDL_DrawGPUPrimitives(rp, 3, 1, 0, 0);
        SDL_EndGPURenderPass(rp);
    }
    SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
    SDL_GPUTextureRegion src{};
    src.texture = onGpu ? mSnapColorTex : mEfbColor;
    src.w = w, src.h = h, src.d = 1;
    SDL_GPUTextureTransferInfo dst{mSnapDown[b], 0, w, h};
    // The game's pointer only reads depth: the colour half (half of the readback) is skipped until
    // something asks for a colour peek.
    mSnapPendingColor = mPeekWantColor.load(std::memory_order_relaxed);
    if (mSnapPendingColor) SDL_DownloadFromGPUTexture(cp, &src, &dst);
    src.texture = onGpu ? mSnapDepthTex : mEfbDepthMirror;  // (not on the GPU: mirror mode only)
    dst.offset = static_cast<Uint32>(colorBytes);
    SDL_DownloadFromGPUTexture(cp, &src, &dst);
    SDL_EndGPUCopyPass(cp);
    mSnapW = w, mSnapH = h;
    mSnapSeqPending = ++mSnapSeqIssued;
    mSnapFence = SDL_SubmitGPUCommandBufferAndAcquireFence(cmd);
    submits++;
}

bool GpuRenderer::peekCached(u32 x, u32 y, bool z, u32& out) {
    if (x >= EFB_W || y >= EFB_H) return false;
    mPeekFrames.store(kPeekKeep, std::memory_order_relaxed);
    std::lock_guard<std::mutex> g(mSnapLock);
    // Take in a finished readback; wait briefly for one still running (see the design note above).
    completeSnapshotLocked(true);
    static const bool peekLog = std::getenv("G2C_PEEK_LOG") != nullptr;
    if (peekLog && z) {
        static u32 n = 0;
        if (n++ < 4000 && log) {
            char b[160];
            std::snprintf(b, sizeof(b), "[peekz] %u,%u valid=%d issued=%u done=%u pendingFence=%d", x, y, mSnapValid ? 1 : 0, mSnapSeqIssued, mSnapSeqDone, mSnapFence ? 1 : 0);
            log(b);
        }
    }
    if (!z) {
        mPeekWantColor.store(true, std::memory_order_relaxed);
        if (!mSnapHasColor) return false;
    }
    if (!mSnapValid) return false;
    const std::size_t i = static_cast<std::size_t>(y) * EFB_W + x;
    if (z) {
        peekReads++, peekAge[std::min<u32>(mSnapSeqIssued - mSnapSeqDone, 3)]++;
        f32 d;
        if (mSnapMapped) std::memcpy(&d, mSnapMapped + mSnapDepthAt + i * 4, 4);
        else d = mSnapDepth[i];
        out = static_cast<u32>(std::clamp(std::lround(d * 16777215.0f), 0l, 16777215l));
    } else {
        u32 c;
        if (mSnapMapped) std::memcpy(&c, mSnapMapped + i * 4, 4);
        else c = mSnapColor[i];
        out = (chA(c) << 24) | (chR(c) << 16) | (chG(c) << 8) | chB(c);
    }
    return true;
}

u32 GpuRenderer::peek(u32 x, u32 y, bool z) {
    if (x >= EFB_W || y >= EFB_H) return 0;
    const s32 sx = static_cast<s32>(x), sy = static_cast<s32>(y);
    if (!mPeekValid || sx < mReadRect[0] || sy < mReadRect[1] || sx >= mReadRect[0] + mReadRect[2] || sy >= mReadRect[1] + mReadRect[3]) {
        // Read back only a 64x64 tile around the pixel (peeks come in small clusters).
        const s32 tx = sx & ~63, ty = sy & ~63;
        const s32 tile[4] = {tx, ty, std::min(64, static_cast<s32>(EFB_W) - tx), std::min(64, static_cast<s32>(EFB_H) - ty)};
        flush(tile);
        mPeekValid = true;
    }
    const std::size_t i = static_cast<std::size_t>(sy - mReadRect[1]) * static_cast<std::size_t>(mReadRect[2]) + static_cast<std::size_t>(sx - mReadRect[0]);
    if (z) return static_cast<u32>(std::clamp(std::lround(mReadDepth[i] * 16777215.0f), 0l, 16777215l));
    const u32 c = mReadColor[i];
    return (chA(c) << 24) | (chR(c) << 16) | (chG(c) << 8) | chB(c);
}

void GpuRenderer::poke(u32, u32, bool, u32) {
    // TODO: CPU EFB writes (unused by SMG2 so far).
}

void GpuRenderer::submitNativeSprites(u32 serial, std::vector<NativeSprite> sprites) {
    std::lock_guard<std::mutex> g(mSpriteLock);
    mSpriteFrames.emplace_back(serial & 0xFFFFFF, std::move(sprites));
    while (mSpriteFrames.size() > 8) mSpriteFrames.pop_front();
}

// A frame's native sprites, where its GX stream marked them (after the 3D world and the game's
// own effects, before bloom and the HUD): camera-facing quads around each view-space centre,
// projected with the game's current projection and viewport exactly as its own vertices are,
// depth-tested against the scene (no depth write), puffs blended, sparkles added. One TEV stage:
// texture times vertex colour.
void GpuRenderer::drawNativeSprites(const GxState& st, u32 serial) {
    std::vector<NativeSprite> sprites;
    {
        std::lock_guard<std::mutex> g(mSpriteLock);
        for (const auto& f : mSpriteFrames)
            if (f.first == serial) sprites = f.second;
    }
    if (sprites.empty() || st.xfReg[0x26] != 0 || !mPuffTex || !mSparkTex) return;  // (a perspective camera only)
    f32 p[6];
    for (int i = 0; i < 6; i++) p[i] = st.xfRegF(0x20 + i);
    const u32 off = st.bp[0x59];
    const f32 offX = static_cast<f32>((off & 0x3FF) * 2), offY = static_cast<f32>(((off >> 10) & 0x3FF) * 2);
    // farthest first (blending)
    std::sort(sprites.begin(), sprites.end(), [](const NativeSprite& a, const NativeSprite& b) { return a.view[2] < b.view[2]; });
    TevUniforms u{};
    u.gen[0] = 1;
    u.gen[1] = (7u << 16) | (7u << 19);  // alpha test: always
    for (auto& sw : u.swap) sw[0] = 0, sw[1] = 1, sw[2] = 2, sw[3] = 3;
    u.stage[0][0] = 15u | (10u << 4) | (8u << 8) | (15u << 12) | (1u << 19);           // colour: TEXC * RASC
    u.stage[0][1] = (7u << 4) | (5u << 7) | (4u << 10) | (7u << 13) | (1u << 19);      // alpha: TEXA * RASA
    u.stage[0][2] = 1u << 6;                                                            // map 0, coord 0, colour 0
    u.tcMul[0][0] = u.tcMul[0][1] = 1.0f;
    mUniforms.push_back(u);
    const u32 uniform = static_cast<u32>(mUniforms.size() - 1);
    const bool hasAlpha = (st.bp[0x43] & 7) == 1;
    for (int kind = 0; kind < 2; kind++) {
        Draw d{};
        d.pipeKey = kColorW | (hasAlpha ? kHasAlpha : 0) | kBlend | (4u << 2) | ((kind ? 1u : 5u) << 5) | kZEnable | (3u << 12);
        d.sc[0] = 0, d.sc[1] = 0, d.sc[2] = static_cast<s32>(EFB_W), d.sc[3] = static_cast<s32>(EFB_H);
        d.uniform = uniform;
        for (u32 m = 0; m < 8; m++) d.tex[m] = mWhite, d.sampler[m] = sampler(0, 0);
        d.tex[0] = kind ? mSparkTex : mPuffTex;
        d.sampler[0] = sampler(0x10 | (4u << 5), 0);  // clamped, linear
        d.first = static_cast<u32>(mVerts.size());
        for (const NativeSprite& s : sprites) {
            if (s.kind != kind || s.view[2] > -10.0f) continue;  // behind or at the camera
            Vertex q[4]{};
            const f32 cx[4] = {-1, 1, 1, -1}, cy[4] = {1, 1, -1, -1}, tu[4] = {0, 1, 1, 0}, tv[4] = {0, 0, 1, 1};
            for (int k = 0; k < 4; k++) {
                const f32 x = s.view[0] + cx[k] * s.size, y = s.view[1] + cy[k] * s.size, z = s.view[2];
                GxClipVert c{};
                c.c[0] = p[0] * x + p[1] * z, c.c[1] = p[2] * y + p[3] * z, c.c[2] = p[4] * z + p[5], c.c[3] = -z;
                const GxWindowPos wp = gxWindow(st, c, offX, offY);
                Vertex& v = q[k];
                v.pos[0] = (wp.x / (EFB_W * 0.5f) - 1.0f) * wp.w;
                v.pos[1] = (1.0f - wp.y / (EFB_H * 0.5f)) * wp.w;
                v.pos[2] = (wp.z / 16777215.0f) * wp.w;
                v.pos[3] = wp.w;
                for (int ch = 0; ch < 2; ch++)
                    for (int i = 0; i < 4; i++) v.col[ch][i] = static_cast<f32>(s.rgba[i]);
                v.tc[0][0] = tu[k], v.tc[0][1] = tv[k], v.tc[0][2] = 1.0f;
            }
            for (int k : {0, 1, 2, 0, 2, 3}) mVerts.push_back(q[k]);
        }
        d.count = static_cast<u32>(mVerts.size()) - d.first;
        if (d.count) mDraws.push_back(d), mPeekValid = false;
    }
}

void GpuRenderer::bpWritten(const GxState& st, u32 reg) {
    if (reg >= 0xE0 && reg <= 0xE7) {
        const u32 v = st.bp[reg];
        const u32 i = (reg - 0xE0) / 2;
        const bool konst = (v >> 23) & 1;
        s32 (*dst)[4] = konst ? mKonst : mTevReg;
        if ((reg & 1) == 0) {  // lo: R, A
            dst[i][0] = konst ? static_cast<s32>(v & 0xFF) : sext11(v & 0x7FF);
            dst[i][3] = konst ? static_cast<s32>((v >> 12) & 0xFF) : sext11((v >> 12) & 0x7FF);
        } else {  // hi: B, G
            dst[i][2] = konst ? static_cast<s32>(v & 0xFF) : sext11(v & 0x7FF);
            dst[i][1] = konst ? static_cast<s32>((v >> 12) & 0xFF) : sext11((v >> 12) & 0x7FF);
        }
    } else if (reg == 0x52) {
        efbCopy(st);
    } else if (reg == kNativeSpriteBp) {
        drawNativeSprites(st, st.bp[kNativeSpriteBp] & 0xFFFFFF);
    } else if (reg == 0x48 && (mPeekFrames.load(std::memory_order_relaxed) > 0 || peekForce()) && !mReplaying) {
        // A draw-sync token with an interrupt (GXSetDrawSync): the game's CPU reads of the EFB
        // follow one (StarPointerPeekZ reads the depth under the pointer right after the 3D scene,
        // before the frame is copied to a texture with a clear and composited). The snapshot that
        // answers those reads is taken here, at the same point of the frame; by the end of the frame
        // the depth there is cleared, and every pointer read came back "far".
        flush();
        drawRecorded();  // a frame being recorded for the replays: what it has so far
        snapshotForPeeks();
        mTokenSnapshot = true;
    }
}

// ------------------------------------------------------------------ interpolated rendering
// G2C_REPLAY_LIST: resolves a pass's draws once (as flush's draw loop does for each one) and notes which of
// pipeline, scissor, samplers and TEV constants each draw changes against the draw before it. A draw
// with no pipeline is left out.
void GpuRenderer::buildList(const ReplayPass& pass) {
    pass.list.clear();
    pass.list.reserve(pass.draws.size());
    pass.listUber = 0;
    SDL_GPUGraphicsPipeline* curPipe = nullptr;
    u32 curUniform = ~0u;
    s32 curSc[4] = {-1, -1, -1, -1};
    SDL_GPUTexture* curTex[8] = {};
    SDL_GPUSampler* curSampler[8] = {};
    for (u32 i = 0; i < pass.draws.size(); i++) {
        const Draw& d = pass.draws[i];
        SDL_GPUGraphicsPipeline* p = nullptr;
        if (d.ps) {
            const u64 mapKey = d.pipeKey | (u64(d.ps) << 32);
            auto known = mPipelines.find(mapKey);
            if (known != mPipelines.end()) {
                p = known->second;
            } else if (mPipeQueued.insert(mapKey).second) {
                {
                    std::lock_guard<std::mutex> g(mPipeLock);
                    mPipeJobs.push_back({d.pipeKey, d.ps, mSpecShaders[d.ps - 1].shader});
                }
                mPipeWake.notify_one();
            }
        }
        if (!p) p = pipeline(d.pipeKey), pass.listUber++;
        if (!p) continue;
        ListDraw e{};
        e.pipe = p, e.draw = i;
        if (p != curPipe) e.flags |= kListBind | kListChanged, curPipe = p;
        if (std::memcmp(curSc, d.sc, sizeof(curSc)) != 0) {
            const s32 x0 = physX(d.sc[0]), y0 = physY(d.sc[1]);
            e.sc = SDL_Rect{x0, y0, physX(d.sc[0] + d.sc[2]) - x0, physY(d.sc[1] + d.sc[3]) - y0};
            e.flags |= kListScissor | kListChanged;
            std::memcpy(curSc, d.sc, sizeof(curSc));
        }
        if (std::memcmp(curTex, d.tex, sizeof(curTex)) != 0 || std::memcmp(curSampler, d.sampler, sizeof(curSampler)) != 0) {
            e.flags |= kListSamplers | kListChanged;
            std::memcpy(curTex, d.tex, sizeof(curTex));
            std::memcpy(curSampler, d.sampler, sizeof(curSampler));
        }
        if (d.uniform != curUniform) e.flags |= kListUniform | kListChanged, curUniform = d.uniform;
        if (d.gpuXf) {
            const u32 xt = (d.pipeKey >> 21) & 3, stride = 44 + (xt == 0 ? 0 : xt == 1 ? 2 : xt == 2 ? 4 : 8) * 8;
            e.firstVertex = static_cast<s32>(d.rawOff / stride);
        }
        pass.list.push_back(e);
    }
    pass.listBuilt = true;
}

void GpuRenderer::capturePass(const CopyJob* job) {
    // The recorded vectors move into the pass, and recording goes on in a spare pass's (emptied, their
    // room kept) instead of growing new ones every frame.
    ReplayPass p;
    if (!mSparePasses.empty()) {
        p = std::move(mSparePasses.back());
        mSparePasses.pop_back();
    }
    p.draws.swap(mDraws), p.verts.swap(mVerts), p.raw.swap(mRaw), p.idx.swap(mIdx), p.xf.swap(mXfData), p.uniforms.swap(mUniforms);
    p.cpuPathMats.swap(mCpuPathMats);
    mDraws.clear(), mVerts.clear(), mRaw.clear(), mIdx.clear(), mXfData.clear(), mUniforms.clear(), mCpuPathMats.clear();
    p.keys.clear();
    p.list.clear(), p.listBuilt = false;
    p.drawn = false;
    p.copyClass = kCopyMade;
    p.hasJob = job != nullptr;
    if (job) p.job = *job;
    mCurFrame.push_back(std::move(p));
}

// The frame being recorded is drawn only by its replays, once it is complete. Before that only an EFB
// read (a readback, a peek snapshot) needs it on the GPU: the passes so far are drawn then, as recorded.
void GpuRenderer::drawRecorded() {
    if (!mCapturing || mReplaying) return;
    bool any = false;
    for (const ReplayPass& p : mCurFrame) any = any || !p.drawn;
    if (!any) return;
    const bool hold = mHoldXfb;
    mReplaying = mHoldXfb = true;  // flush() draws the pass, and shows no picture
    // From the buffers the replays will draw from (uploadFrame), so its vertices go to the GPU once.
    const bool resident = !replayOld() && !earlyCopy() && uploadFrame();
    for (ReplayPass& p : mCurFrame) {
        if (p.drawn) continue;
        p.drawn = true;
        if (resident) mXfData = p.xf, mResident = &p;
        else mDraws = p.draws, mVerts = p.verts, mRaw = p.raw, mIdx = p.idx, mUniforms = p.uniforms, mXfData = p.xf;
        flush(nullptr, p.hasJob ? &p.job : nullptr);
        mResident = nullptr;
    }
    mReplaying = false, mHoldXfb = hold;
}

// The recorded frame's vertices (CPU-path and raw GPU-XF ones) and indices, uploaded once for all its
// replays: each picture then sends only its XF data. False when the buffers could not be made.
// Called again in the same frame it uploads only the passes recorded since, after the others': the
// passes an EFB read needs drawn early (drawRecorded) are drawn from the same buffers as the replays,
// instead of going to the GPU twice.
bool GpuRenderer::uploadFrame() {
    auto align = [](std::size_t v, std::size_t a) { return (v + a - 1) & ~(a - 1); };
    if (mResPasses > mCurFrame.size()) mResPasses = 0;
    if (mResPasses == 0) mResVbo = mResIbo = 0;
    for (int attempt = 0;; attempt++) {
        std::size_t vbo = mResVbo, ibo = mResIbo;
        for (std::size_t i = mResPasses; i < mCurFrame.size(); i++) {
            ReplayPass& p = mCurFrame[i];
            std::size_t v = 0;
            for (Draw& d : p.draws) {
                if (d.gpuXf) continue;
                const u32 tier = (d.pipeKey >> 18) & 3, stride = 48 + (tier == 0 ? 2 : tier == 1 ? 4 : 8) * 12;
                d.byteOff = static_cast<u32>(v);
                v += static_cast<std::size_t>(d.count) * stride;
            }
            p.vboAt = static_cast<u32>(vbo);
            p.rawAt = static_cast<u32>(vbo + align(v, 16));
            vbo = align(p.rawAt + p.raw.size(), 256);
            p.iboAt = static_cast<u32>(ibo);
            ibo = align(ibo + p.idx.size() * 4, 256);
        }
        if (vbo + ibo > 0xFFFFFFFFull) return false;
        const std::size_t newVbo = vbo - mResVbo, newIbo = ibo - mResIbo;
        if (newVbo + newIbo == 0) {
            mResPasses = mCurFrame.size();
            return true;
        }
        // A buffer too small for the rest, with passes already in it: everything again, into a bigger one.
        if (mResPasses > 0 && attempt == 0 && ((newVbo && vbo > mReplayVboSize) || (newIbo && ibo > mReplayIboSize))) {
            mResPasses = 0, mResVbo = mResIbo = 0;
            continue;
        }
        auto grow = [&](SDL_GPUBuffer*& buf, u32& size, std::size_t need, std::size_t last, SDL_GPUBufferUsageFlags usage) {
            if (!need || (buf && need <= size)) return;
            if (buf) SDL_ReleaseGPUBuffer(mDev, buf);
            // (room for a whole frame like the last, when this is only the frame's first part)
            need = std::max(need, last);
            size = static_cast<u32>(std::min<std::size_t>(std::max<std::size_t>(need + need / 2, 4u << 20), 0xFFFFFFFFull));
            SDL_GPUBufferCreateInfo bi{};
            bi.usage = usage;
            bi.size = size;
            buf = SDL_CreateGPUBuffer(mDev, &bi);
            if (!buf) size = 0;
        };
        grow(mReplayVbo, mReplayVboSize, newVbo ? vbo : 0, mResVboLast, SDL_GPU_BUFFERUSAGE_VERTEX);
        grow(mReplayIbo, mReplayIboSize, newIbo ? ibo : 0, mResIboLast, SDL_GPU_BUFFERUSAGE_INDEX);
        if (newVbo + newIbo > mReplayUpSize || !mReplayUp) {
            if (mReplayUp) SDL_ReleaseGPUTransferBuffer(mDev, mReplayUp);
            const std::size_t want = std::max(newVbo + newIbo, mResVboLast + mResIboLast);
            mReplayUpSize = static_cast<u32>(std::min<std::size_t>(std::max<std::size_t>(want * 3 / 2, 8u << 20), 0xFFFFFFFFull));
            SDL_GPUTransferBufferCreateInfo tb{};
            tb.usage = SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD;
            tb.size = mReplayUpSize;
            mReplayUp = SDL_CreateGPUTransferBuffer(mDev, &tb);
            if (!mReplayUp) mReplayUpSize = 0;
        }
        if ((newVbo && !mReplayVbo) || (newIbo && !mReplayIbo) || !mReplayUp) return false;
        u8* const m = static_cast<u8*>(SDL_MapGPUTransferBuffer(mDev, mReplayUp, true));
        if (!m) return false;
        // In the transfer buffer: the new vertices, then the new indices.
        for (std::size_t i = mResPasses; i < mCurFrame.size(); i++) {
            const ReplayPass& p = mCurFrame[i];
            for (const Draw& d : p.draws) {
                if (d.gpuXf) continue;
                const u32 tier = (d.pipeKey >> 18) & 3, stride = 48 + (tier == 0 ? 2 : tier == 1 ? 4 : 8) * 12;
                u8* o = m + (p.vboAt - mResVbo) + d.byteOff;
                if (stride == sizeof(Vertex)) {
                    std::memcpy(o, &p.verts[d.first], static_cast<std::size_t>(d.count) * stride);
                } else {
                    for (u32 k = 0; k < d.count; k++, o += stride) std::memcpy(o, &p.verts[d.first + k], stride);
                }
            }
            if (!p.raw.empty()) std::memcpy(m + (p.rawAt - mResVbo), p.raw.data(), p.raw.size());
            if (!p.idx.empty()) std::memcpy(m + newVbo + (p.iboAt - mResIbo), p.idx.data(), p.idx.size() * 4);
        }
        SDL_UnmapGPUTransferBuffer(mDev, mReplayUp);
        const u32 carried = mPendingFlushes;
        SDL_GPUCommandBuffer* cmd = takeCmd();
        if (!cmd) return false;
        // The frame's first part gets a buffer nothing on the GPU still reads (cycled); the rest goes
        // after it in the same one, which draws already recorded read the first part of.
        SDL_GPUCopyPass* cp = SDL_BeginGPUCopyPass(cmd);
        if (newVbo) {
            SDL_GPUTransferBufferLocation src{mReplayUp, 0};
            SDL_GPUBufferRegion dst{mReplayVbo, static_cast<Uint32>(mResVbo), static_cast<Uint32>(newVbo)};
            SDL_UploadToGPUBuffer(cp, &src, &dst, mResVbo == 0);
        }
        if (newIbo) {
            SDL_GPUTransferBufferLocation src{mReplayUp, static_cast<Uint32>(newVbo)};
            SDL_GPUBufferRegion dst{mReplayIbo, static_cast<Uint32>(mResIbo), static_cast<Uint32>(newIbo)};
            SDL_UploadToGPUBuffer(cp, &src, &dst, mResIbo == 0);
        }
        SDL_EndGPUCopyPass(cp);
        mPendingBytes += mReplayUpSize + (newVbo ? mReplayVboSize : 0) + (newIbo ? mReplayIboSize : 0);  // held until the GPU is done (see submit)
        mPendingCmd = cmd;  // goes with the next draws
        mPendingFlushes = carried;
        uploadBytes += newVbo + newIbo, uploadVertexBytes += newVbo, uploadIndexBytes += newIbo;
        mResPasses = mCurFrame.size(), mResVbo = vbo, mResIbo = ibo;
        return true;
    }
}

// G2C_S19=0 turns every step 19 switch off at once (for the tests).
static bool vbOnce() {
    static const bool on = [] {
        const char* e = std::getenv("G2C_VB_ONCE");
        return s19On() && !(e && e[0] == '0');
    }();
    return on;
}

// G2C_REPLAY_LIST=0: every picture resolves and compares each draw's state itself, as before.
static bool listOn() {
    static const bool on = [] {
        const char* e = std::getenv("G2C_REPLAY_LIST");
        return s19On() && !(e && e[0] == '0');
    }();
    return on;
}

// G2C_REPLAY_HEAP=0: the vertices of a recorded frame's draws are copied into its passes' raw bytes (as the
// match key's G2C_MATCH_FAST needs, since the key then reads no vertices; G2C_MATCH_VERIFY reads them).
static bool heapRecOn() {
    static const bool on = [] {
        const char* e = std::getenv("G2C_REPLAY_HEAP");
        const char* f = std::getenv("G2C_MATCH_FAST");
        return s19On() && !(e && e[0] == '0') && !(f && f[0] == '0') && !std::getenv("G2C_MATCH_VERIFY");
    }();
    return on;
}

static bool s19On() {
    static const bool on = [] {
        const char* e = std::getenv("G2C_S19");
        return !(e && e[0] == '0');
    }();
    return on;
}

// The hash of a draw's packed vertices. The vertices in four lanes: one chain of multiplies waits for
// each one in turn.
static u64 hashVerts(const u8* v, std::size_t n) {
    const u64 seed = 1469598103934665603ull;
    u64 lane[4] = {seed, seed + 1, seed + 2, seed + 3};
    std::size_t i = 0;
    for (; i + 32 <= n; i += 32) {
        u64 w[4];
        std::memcpy(w, v + i, 32);
        for (int k = 0; k < 4; k++) lane[k] = (lane[k] ^ w[k]) * 1099511628211ull;
    }
    for (; i + 8 <= n; i += 8) {
        u64 w;
        std::memcpy(&w, v + i, 8);
        lane[0] = (lane[0] ^ w) * 1099511628211ull;
    }
    u64 h = seed ^ n;
    for (u64 l : lane) h = (h ^ l) * 1099511628211ull;
    return h;
}

u64 GpuRenderer::drawKey(const Draw& d, const std::vector<u8, NoInitAllocator<u8>>& raw) {
    static const bool fast = s19On() && !(std::getenv("G2C_MATCH_FAST") && std::getenv("G2C_MATCH_FAST")[0] == '0');
    static const bool verify = std::getenv("G2C_MATCH_VERIFY") != nullptr;
    const u32 xtier = (d.pipeKey >> 21) & 3, ntex = xtier == 0 ? 0 : xtier == 1 ? 2 : xtier == 2 ? 4 : 8;
    u64 h = 1469598103934665603ull;
    auto mix = [&](u64 v) { h = (h ^ v) * 1099511628211ull; };
    const std::size_t n = (44 + ntex * 8) * static_cast<std::size_t>(d.vtxCount);
    u64 vh;
    if (fast && d.vtxHash) {
        vh = d.vtxHash, matchFast++;
        if (verify && hashVerts(raw.data() + d.rawOff, n) != vh) matchMismatch++;
    } else {
        vh = hashVerts(raw.data() + d.rawOff, n);
    }
    mix(d.vtxCount), mix(d.idxCount), mix(d.pipeKey), mix(d.xfHdr[1]), mix(d.xfHdr[2]), mix(vh);
    return h;
}

// Pairs each GPU-XF draw with the same draw of the previous frame: same shape, same material
// layout, same model-space vertices. Copies of one model pair with the nearest copy left over, since
// blending two different copies would shear the mesh; anything unmatched
// (particles, new objects) simply keeps its latest matrices.
// Whether the pictures in between would change this pair's matrices: any word the interpolation writes
// differs between the two frames (a texture matrix that wrapped keeps the newest, so it never moves).
static bool xfMoved(u32 curRow, u32 prevRow, u32 nPos, u32 nTex, const std::vector<u32>& cur, const std::vector<u32>& old) {
    for (u32 w = 0; w < nPos * 6 * 4; w++) {
        if (cur[curRow * 4 + w] != old[prevRow * 4 + w]) return true;
    }
    const u32 tb = curRow * 4 + nPos * 6 * 4, ta = prevRow * 4 + nPos * 6 * 4;
    for (u32 j = 0; j < nTex; j++) {
        const u32 tj = tb + j * 12, aj = ta + j * 12;
        bool wrapped = false, differs = false;
        for (u32 w = 0; w < 12 && !wrapped; w++) {
            wrapped = std::fabs(asFloat(cur[tj + w]) - asFloat(old[aj + w])) >= 0.25f;
            differs = differs || cur[tj + w] != old[aj + w];
        }
        if (!wrapped && differs) return true;
    }
    return false;
}

const char* GpuRenderer::copyKindName(u32 k) {
    static const char* const names[24] = {"R4", "R8a", "RA4", "RA8", "RGB565", "RGB5A3", "RGBA8", "A8", "R8", "G8", "B8", "RG8", "GB8", "", "", "",
                                          "I4", "I8", "IA4", "IA8", "", "", "", "Z"};
    return k < 24 ? names[k] : "";
}

// Which of the frame's texture copies an in-between picture needs. A copy's texture is seen only by
// draws that sample it before it is copied again; for the frame's last copy into a texture, also by
// those before the frame's first copy into it (they show what the last picture left). A copy no draw
// sees is unread: leaving it out changes no picture. Textures are told apart by the pointer in
// Draw::tex (a texture replaced during the frame lives until its replays end: mFrameRelease).
// kCopySame (stats only for now): the copy's window, from the last full clear covering its rectangle,
// holds no pair of matrices that moves and samples no copy texture, so the picture before made the same.
void GpuRenderer::classifyCopies(const std::vector<std::vector<XfMatch>>& matches, bool lerp) {
    copyFrames++;
    const u32 n = static_cast<u32>(mCurFrame.size());
    std::unordered_map<SDL_GPUTexture*, u32> id;
    for (const ReplayPass& p : mCurFrame) {
        if (p.hasJob && !p.job.xfb && p.job.tex) id.emplace(p.job.tex, static_cast<u32>(id.size()));
    }
    if (id.empty()) return;
    std::vector<std::vector<u32>> copyAt(id.size()), readAt(id.size());  // per texture: the passes that copy into it / draw with it
    std::vector<std::vector<std::array<s32, 4>>> clears(n);              // per pass: its full clears (colour, alpha and depth)
    std::vector<char> moved(n, 0), samples(n, 0);                        // per pass: a pair of matrices moves / a draw samples a copy
    for (u32 i = 0; i < n; i++) {
        const ReplayPass& p = mCurFrame[i];
        for (const Draw& d : p.draws) {
            for (u32 m = 0; m < 8; m++) {
                const auto it = id.find(d.tex[m]);
                if (it == id.end()) continue;
                samples[i] = 1;
                if (readAt[it->second].empty() || readAt[it->second].back() != i) readAt[it->second].push_back(i);
            }
            constexpr u32 kFull = kColorW | kAlphaW | kZWrite;
            if ((d.pipeKey & kFull) == kFull && d.uniform < p.uniforms.size() && p.uniforms[d.uniform].gen[2] == 1) {
                clears[i].push_back({d.sc[0], d.sc[1], d.sc[2], d.sc[3]});
            }
        }
        if (p.hasJob && !p.job.xfb && p.job.tex) copyAt[id[p.job.tex]].push_back(i);
        if (lerp) {
            for (const XfMatch& m : matches[i]) moved[i] = moved[i] || m.moved;
        }
    }
    for (u32 i = 0; i < n; i++) {
        ReplayPass& p = mCurFrame[i];
        if (!p.hasJob || p.job.xfb || !p.job.tex) continue;
        const CopyJob& job = p.job;
        const u32 t = id[job.tex];
        const std::vector<u32>&cp = copyAt[t], &rd = readAt[t];
        auto readIn = [&](u32 from, u32 to) {
            const auto it = std::lower_bound(rd.begin(), rd.end(), from);
            return it != rd.end() && *it <= to;
        };
        const auto next = std::upper_bound(cp.begin(), cp.end(), i);
        const bool feedback = readIn(0, cp.front());
        const bool seen = next != cp.end() ? readIn(i + 1, *next) : readIn(i + 1, n - 1) || feedback;
        u8 cls = kCopyMade;
        if (!seen) {
            cls = kCopyUnread;
        } else if (feedback) {
            cls = kCopyFeedback;
        } else if (lerp && cp.size() == 1) {
            u32 c0 = ~0u;
            for (u32 k = i + 1; k-- > 0 && c0 == ~0u;) {
                for (const auto& c : clears[k]) {
                    if (c[0] <= job.rect[0] && c[1] <= job.rect[1] && c[0] + c[2] >= job.rect[0] + job.rect[2] && c[1] + c[3] >= job.rect[1] + job.rect[3]) c0 = k;
                }
            }
            bool same = c0 != ~0u;
            for (u32 k = same ? c0 : 0; same && k <= i; k++) same = !moved[k] && !samples[k];
            if (same) cls = kCopySame;
        }
        p.copyClass = cls;
        copyTex++, copyPixels += static_cast<u64>(job.w) * job.h, copyDepth += job.depth ? 1 : 0, copyByClass[cls]++;
        copyByKind[job.depth ? 23 : job.fmt >= 0x100 ? 16 + (job.fmt & 0xFF) : std::min(job.fmt, 15u)]++;
    }
}

void GpuRenderer::matchPass(const std::unordered_map<u64, std::vector<std::pair<u32, u32>>>& table, std::unordered_map<u64, std::vector<char>>& used, const ReplayPass& cur, std::vector<XfMatch>& out) const {
    const std::unordered_set<u32> cpuPath(cur.cpuPathMats.begin(), cur.cpuPathMats.end());
    for (u32 di = 0; di < cur.draws.size(); di++) {
        const Draw& d = cur.draws[di];
        if (!d.gpuXf) continue;
        // A mesh is often split into draws that share a matrix. If any part needed CPU clipping it
        // can't move, and the parts around it must not either, or the seam between them opens.
        bool heldBack = false;
        for (u32 m = 0; m < d.xfHdr[1] && !heldBack; m++) {
            heldBack = cpuPath.count(matrixHash(&cur.xf[(d.xfHdr[0] + m * 3) * 4])) != 0;
        }
        if (heldBack) continue;
        const u64 k = cur.keys[di];
        auto it = table.find(k);
        if (it == table.end()) continue;
        const u32 curRow = d.xfHdr[0], nPos = d.xfHdr[1];
        static constexpr u32 kMaxScan = 64;  // candidates compared per draw
        std::vector<char>& taken = used[k];
        taken.resize(it->second.size(), 0);
        u32 best = ~0u, scanned = 0;
        f32 bestDist = 400.0f * 400.0f;  // farther than this it is not the same object
        for (u32 c = 0; c < it->second.size() && scanned < kMaxScan; c++) {
            if (taken[c]) continue;
            scanned++;
            const auto [pass, pd] = it->second[c];
            const u32 row = mPrevFrame[pass].draws[pd].xfHdr[0];
            const std::vector<u32>& px = mPrevFrame[pass].xf;
            if (row * 4 + (nPos * 6 + d.xfHdr[2] * 3) * 4 > px.size()) continue;
            f32 dist = 0;
            for (u32 r = 0; r < 3; r++) {
                const f32 dv = asFloat(cur.xf[(curRow + r) * 4 + 3]) - asFloat(px[(row + r) * 4 + 3]);
                dist += dv * dv;
            }
            if (dist < bestDist) bestDist = dist, best = c;
        }
        if (best == ~0u) continue;
        taken[best] = 1;
        const auto [prevPass, prevDraw] = it->second[best];
        const ReplayPass& prev = mPrevFrame[prevPass];
        const u32 prevRow = prev.draws[prevDraw].xfHdr[0];
        // An object that jumped (a respawn, a camera cut) is not interpolated.
        bool jumped = false;
        for (u32 i = 0; i < nPos && !jumped; i++) {
            f32 dist = 0;
            for (u32 r = 0; r < 3; r++) {
                const f32 dv = asFloat(cur.xf[(curRow + i * 3 + r) * 4 + 3]) - asFloat(prev.xf[(prevRow + i * 3 + r) * 4 + 3]);
                dist += dv * dv;
            }
            jumped = dist > 400.0f * 400.0f;
        }
        if (!jumped) out.push_back({curRow, prevPass, prevRow, nPos, d.xfHdr[2], di, prevDraw});
    }
}

// Extra pictures must not push the render thread past the 60 Hz budget: the whole game, and with it
// the audio, would slow down. Drop them when it runs over and add them back when there is room. At
// one picture the recording is switched off too, since in heavy scenes it costs more than a picture.
void GpuRenderer::updatePictures() {
    static const bool fixedPictures = std::getenv("G2C_DUMP_FRAMES") != nullptr;
    if (mPictures == 0 || fixedPictures) mPictures = mFrameMultiple;
    if (fixedPictures || mFrameMultiple <= 1) return;
    // No more pictures a frame than window frames in 1/60 s (a 60 Hz screen: one, nothing recorded).
    // Not when the count is fixed (dumps, G2C_INTERP, G2C_XFB_SYNC, G2C_PRESENT_ASAP). G2C_PACE_CAP=0: off.
    static const bool capOn = (!std::getenv("G2C_PACE_CAP") || std::atoi(std::getenv("G2C_PACE_CAP")) != 0) && !std::getenv("G2C_INTERP") &&
                              !std::getenv("G2C_XFB_SYNC") && !std::getenv("G2C_PRESENT_ASAP");
    u32 maxPictures = mFrameMultiple;
    if (capOn) {
        u64 phase = 0, period = 0;
        windowClock(phase, period);
        // Variable refresh: the rate is the screen's (0.97 x), held to the setting's cap.
        if (const double vrr = mVrrHz.load()) {
            const u32 cap = mFrameRateCap;
            maxPictures = std::clamp(static_cast<u32>(std::ceil((cap ? std::min(vrr, static_cast<double>(cap)) : vrr) / 60.0 - 0.05)), 1u, maxPictures);
        }
        if (period) maxPictures = std::clamp(static_cast<u32>(std::ceil(1e9 / 60.0 / static_cast<double>(period) - 0.05)), 1u, mFrameMultiple);
        // The setting's cap in Hz is a bound on the count too (144: 3 a frame, 120: 2).
        if (const u32 cap = mFrameRateCap) maxPictures = std::clamp(static_cast<u32>(std::ceil(cap / 60.0 - 0.05)), 1u, maxPictures);
    }
    mPictures = std::min(mPictures, maxPictures);
    static constexpr double kBudgetMs = 14.5, kRoomMs = 13.0;
    const u64 busy = prof::ticks(prof::GxWorker);
    double busyMs = static_cast<double>(busy - mBusyMark) * prof::secondsPerTick() * 1000.0;
    mBusyMark = busy;
    // (tests) G2C_TEST_PICTURE_COST_MS=<ms>: as if every picture cost the render thread that much more
    static const double testCost = std::getenv("G2C_TEST_PICTURE_COST_MS") ? std::atof(std::getenv("G2C_TEST_PICTURE_COST_MS")) : 0.0;
    busyMs += testCost * mPictures;
    mBusyAvg = mBusyAvg == 0.0 ? busyMs : mBusyAvg * 0.9 + busyMs * 0.1;
    mBusyBefore = mBusyAvg;  // before a change below rescales it (the log)
    if (mPictureHold > 0) mPictureHold--;
    if (mPictureDropHold > 0) mPictureDropHold--;
    // mPictureHold only delays adding pictures. Dropping waits just mPictureDropHold, so a picture
    // added back that turns out too expensive (recording the frame costs more than the estimate
    // below) is taken away within a few frames instead of slowing the game for seconds.
    // A scene that suddenly gets heavier (a stage entrance) shows up in single frames long before
    // the average: two frames in a row 20% over the budget go straight to one picture, which also
    // stops recording frames for interpolation (the costly part). Pictures come back as usual.
    // Not in the first frames after a picture was added, though: starting to record frames again costs
    // 20 to 25 ms for a frame or two by itself, which took the picture straight back every time (the
    // game stayed at 60 with room to spare). A picture that really is too much still goes by the average.
    static u32 addedGrace = 0;
    if (addedGrace > 0) addedGrace--;
    // A picture count that was added and taken away again within ten seconds didn't fit: the estimate
    // below was too low for this scene on this machine (a player's log: one picture 7 ms, two 14.5, so
    // 120, 60, 120, 60 every few seconds, which looks worse than a steady 60). It isn't tried again
    // until the scene costs 15% less than when it failed, or a while has passed (a minute, then two,
    // up to five). A count that holds for thirty seconds is forgiven.
    // Only a drop by the average counts as that. A pair of slow frames says nothing about the estimate:
    // a player's log had 17 to 37 ms frames every few seconds in a scene averaging 5 to 8 ms, and each
    // one that came within ten seconds of an added picture barred that count for one to five minutes
    // ("2 pictures didn't fit, tried at 5.0 ms for 1"), so the game sat at 60 with room to spare.
    const u32 before = mPictures;
    bool spiked = false;
    if (mAddAt != 0 && mFrameSerial - mAddAt == 1800 && mPictures >= mAddCount) mFailBase[mAddCount] = 0.0, mFailWait[mAddCount] = 1800;
    static u64 last[6] = {};
    // [2] is the whole efbCopy call (the picture policy's input); [5] is the copy passes alone, which the log names
    const u64 cur[6] = {prof::ticks(prof::GpuWait), prof::ticks(prof::GpuFlush), prof::ticks(prof::EfbCopy), replayTicks[0], replayTicks[4], copyTicks[0] + copyTicks[1]};
    const double ms = prof::secondsPerTick() * 1000.0;
    // A slow frame only counts when at least half of it went into drawing (sending and picture copies,
    // which overlap, and waiting for the graphics card): that is what fewer pictures make shorter. A
    // player's log had a slow frame every 13 seconds with most of the time in none of those (45 of
    // 72: 29 ms with 3 ms of sending), and each one took a picture away for nothing.
    const double drawMs = static_cast<double>(std::max(cur[1] - last[1], cur[2] - last[2]) + (cur[0] - last[0])) * ms + testCost * mPictures;
    const bool slowFrame = busyMs > kBudgetMs * 1.2;
    mOverBudget = addedGrace == 0 && slowFrame && drawMs * 2.0 >= busyMs ? mOverBudget + 1 : 0;
    // (said in the log, at most once every five seconds, so the next log shows what such frames were doing)
    static u64 saidElse = 0;
    const bool elsewhere = addedGrace == 0 && slowFrame && drawMs * 2.0 < busyMs && mPictures > 1 && mFrameSerial - saidElse > 300;
    if (elsewhere) saidElse = mFrameSerial;
    if (mOverBudget >= 2 && mPictures > 1) {
        mOverBudget = 0;
        // The first time one picture goes, and only a second pair of slow frames within two seconds
        // goes to one picture: a short hitch in a scene with room (a player's log: 240, one pair of
        // slow frames, 60, then twelve seconds climbing back, over and over) costs one step, and a
        // scene that really got heavier is still at one picture four frames in.
        static u64 lastSpike = 0;
        const bool again = lastSpike != 0 && mFrameSerial - lastSpike < 120;
        lastSpike = mFrameSerial;
        const u32 to = again || mPictures == 2 ? 1 : mPictures - 1;
        mBusyAvg = std::min(mBusyAvg, busyMs) * to / mPictures;
        // A fixed wait before trying again: these spikes come with loading and scene changes, and
        // doubling the back-off for each would keep the pictures away for minutes.
        mPictures = to, mPictureDropHold = 15, mPictureHold = 240;
        mDropWhy = "two slow frames in a row";
        spiked = true;
    } else if (mPictureDropHold == 0 && mBusyAvg > kBudgetMs && mPictures > 1) {
        mBusyAvg *= static_cast<double>(mPictures - 1) / mPictures;
        mPictures--, mPictureHold = 15, mPictureDropHold = 15;
        mDropWhy = "the average is over the budget";
        if (mPictures == 1) {  // each time it falls back this far, wait longer before trying again
            mPictureHold = mPictureBackoff;
            mPictureBackoff = std::min(mPictureBackoff * 2, 3600u);
        }
    } else if (mPictureHold == 0 && mPictures < maxPictures && mBusyAvg * (1.0 + 0.6 / mPictures) < kRoomMs &&
               !(mFailBase[mPictures + 1] > 0.0 && mFrameSerial - mFailAt[mPictures + 1] < mFailWait[mPictures + 1] && mBusyAvg > mFailBase[mPictures + 1] * 0.85)) {
        mAddBase = mBusyAvg, mAddAt = mFrameSerial, mAddCount = mPictures + 1;
        mPictures++, mPictureHold = 240, mPictureDropHold = 0, addedGrace = 12;
        mDropWhy = "";
    }
    if (mPictures < before && !spiked && mAddAt != 0 && before == mAddCount && mFrameSerial - mAddAt < 600) {
        mFailBase[before] = mAddBase, mFailAt[before] = mFrameSerial;
        mFailWait[before] = std::min(mFailWait[before] * 2, 18000u);
        mAddAt = 0;
        char b[200];
        std::snprintf(b, sizeof b, "[gx] frame rate: %u pictures a frame didn't fit here (tried at %.1f ms a frame for %u); not tried again for %u s unless the scene gets lighter",
                      before, mAddBase, before - 1, mFailWait[before] / 60);
        if (log) log(b);
    }
    // (tests) G2C_PICTURE_TRACE=1: every frame's render-thread time and where it went.
    static const bool trace = std::getenv("G2C_PICTURE_TRACE") != nullptr;
    // Where the time goes, averaged like the busy time: a player's log names it with each change.
    static double part[6] = {};
    for (int i = 0; i < 6; i++) part[i] = part[i] * 0.9 + static_cast<double>(cur[i] - last[i]) * ms * 0.1;
    if (trace && log) {
        char b[200];
        std::snprintf(b, sizeof b, "[trace] f%llu pictures %u busy %.1f avg %.1f: gpuwait %.1f flush %.1f efb %.1f record %.1f replaydraw %.1f copies %.1f grace %u over %u",
                      static_cast<unsigned long long>(mFrameSerial), mPictures, busyMs, mBusyAvg, (cur[0] - last[0]) * ms, (cur[1] - last[1]) * ms,
                      (cur[2] - last[2]) * ms, (cur[3] - last[3]) * ms, (cur[4] - last[4]) * ms, (cur[5] - last[5]) * ms, addedGrace, mOverBudget);
        log(b);
    }
    // Of "sending": the part spent inside the graphics driver taking the command buffers, and how many
    // there were (a player's log: sending cost three times what it does elsewhere, with no wait for the
    // graphics card; this tells a slow driver call, an overlay or recorder hooked into it included,
    // from the renderer's own work).
    static u64 lastHand[2] = {};
    static double hand[2] = {};
    hand[0] = hand[0] * 0.9 + static_cast<double>(gHandTicks - lastHand[0]) * ms * 0.1;
    hand[1] = hand[1] * 0.9 + static_cast<double>(gHandCount - lastHand[1]) * 0.1;
    // A pair of slow frames that took pictures away: where the second one's time went, not averaged
    // (the line further down can come two seconds later, with that moment's numbers).
    // (and the work that is in none of those: new pipelines and shaders, reading the game's draw
    // commands, decoding textures. A player's log had most slow frames with little time in the rest.)
    static u64 lastOther[4] = {};
    const u64 other[4] = {gMadeTicks, gMadeCount, prof::ticks(prof::GxConsume), prof::ticks(prof::GxTexture)};
    if ((spiked || elsewhere) && log) {
        char b[560];
        std::snprintf(b, sizeof b, "[gx] frame rate: a slow frame%s, %.1f ms at %u pictures: waiting for the graphics card %.1f, sending %.1f (%.1f inside the graphics driver for %llu command buffers), EFB copies (own) %.1f, recording %.1f, extra pictures %.1f; %llu new pipelines or shaders %.1f, reading draw commands %.1f, of that textures %.1f; per-material shaders so far: %llu compiled, %llu from disk",
                      elsewhere ? " (not from drawing: the pictures stay)" : "", busyMs, before, (cur[0] - last[0]) * ms, (cur[1] - last[1]) * ms, static_cast<double>(gHandTicks - lastHand[0]) * ms,
                      static_cast<unsigned long long>(gHandCount - lastHand[1]), (cur[5] - last[5]) * ms, (cur[3] - last[3]) * ms, (cur[4] - last[4]) * ms,
                      static_cast<unsigned long long>(other[1] - lastOther[1]), static_cast<double>(other[0] - lastOther[0]) * ms,
                      static_cast<double>(other[2] - lastOther[2]) * ms, static_cast<double>(other[3] - lastOther[3]) * ms,
                      static_cast<unsigned long long>(mSpec ? mSpec->compiled : 0), static_cast<unsigned long long>(mSpec ? mSpec->fromDisk : 0));
        log(b);
    }
    std::copy(other, other + 4, lastOther);
    lastHand[0] = gHandTicks, lastHand[1] = gHandCount;
    std::copy(cur, cur + 6, last);
    // Said in the log (at most every two seconds), so a player's log shows why the frame rate fell to 60.
    static u32 said = 0;
    static u64 saidAt = 0;
    if (mPictures != said && (saidAt == 0 || busy - saidAt > static_cast<u64>(2.0 / prof::secondsPerTick()))) {
        char b[520];
        std::snprintf(b, sizeof b, "[gx] frame rate, %llu s in: %u of %u pictures a frame (%u FPS); the render thread is busy %.1f ms a frame, average %.1f (room for more under %.1f)%s%s; before this, of %.1f ms: waiting for the graphics card %.1f, sending %.1f, EFB copies (own) %.1f, recording %.1f, extra pictures %.1f; of the sending, %.1f ms inside the graphics driver for %.0f command buffers",
                      static_cast<unsigned long long>(mFrameSerial / 60), mPictures, mFrameMultiple, mPictures * 60, busyMs, mBusyAvg, kRoomMs,
                      mPictures < said && *mDropWhy ? "; dropped: " : "", mPictures < said ? mDropWhy : "", mBusyBefore, part[0], part[1], part[5], part[3], part[4], hand[0], hand[1]);
        if (log) log(b);
        said = mPictures, saidAt = busy;
    }
}

namespace {
// When pictures go on screen. G2C_PRESENT_ASAP=1 (testing): as before, a 60 Hz picture is shown as
// soon as it is done and Monitor mode's pictures are spaced evenly, whatever the window's frames.
// G2C_PACE_SLACK_US, G2C_PACE_SLEW_US, G2C_PACE_AHEAD_US (testing) set the times below.
struct PaceKnobs {
    bool asap = std::getenv("G2C_PRESENT_ASAP") != nullptr;
    u64 slackNs = 0, slewNs = 0, aheadNs = 0;
    PaceKnobs() {
        auto us = [](const char* name, u64 ns) {
            const char* e = std::getenv(name);
            return e ? std::strtoull(e, nullptr, 10) * 1000 : ns;
        };
        slackNs = us("G2C_PACE_SLACK_US", asap ? 3000000 : 5000000);
        slewNs = us("G2C_PACE_SLEW_US", asap ? 2000000 : 50000);
        aheadNs = us("G2C_PACE_AHEAD_US", 4000000);
    }
};
const PaceKnobs& paceKnobs() {
    static const PaceKnobs k;
    return k;
}
}  // namespace

// Pictures go on screen on a steady 60 Hz schedule, not when the render thread happens to finish
// them: when it finishes a frame varies by several ms (the game's own work per frame varies), and
// pictures shown as they came would miss a window frame now and then and be doubled up on the next,
// in both frame-rate modes. The schedule follows the frames arriving: a frame that comes later than
// its place moves it at once (shown as soon as it is done); while they come early it keeps up to
// 5 ms of slack and eases back by only 0.05 ms a frame (3 ms a second), so it stays near the latest
// of the recent frames and the next late one rarely moves it. Frames coming faster than 60 a second
// (loading, the guest catching up after a stall) would run it ahead of the clock: more than half a
// frame past its slack, it goes straight back. In Haunty Halls at 165 Hz this took pictures shown for
// other than 2 or 3 window frames from 4.5 a second to 0.1.
u64 GpuRenderer::displayBase() {
    const PaceKnobs& k = paceKnobs();
    const u64 now = SDL_GetTicksNS();
    if (mDisplayBase < now) mDisplayBase = now;
    else if (mDisplayBase > now + k.slackNs + 1000000000ull / 120) mDisplayBase = now + k.slackNs;
    else if (mDisplayBase > now + k.slackNs) mDisplayBase -= std::min(mDisplayBase - now - k.slackNs, k.slewNs);
    return mDisplayBase;
}

void GpuRenderer::windowClock(u64& phase, u64& period) const {
    phase = mWinPhaseNs.load(std::memory_order_relaxed), period = mWinPeriodNs.load(std::memory_order_relaxed);
    if (mVrrHz.load(std::memory_order_relaxed) > 0.0) period = 0;  // variable refresh: no window clock
    if (period < 1500000 || period > 34000000 || SDL_GetTicksNS() > phase + 200000000) period = 0;
}

// The first middle of a window frame at or after `at`. A picture due there is shown by the call that
// ends that window frame, with half a window frame to spare either way.
u64 GpuRenderer::nextWindowMid(u64 at, u64 phase, u64 period) {
    const u64 mid = phase + period / 2;
    return at > mid ? mid + (at - mid + period - 1) / period * period : mid - (mid - at) / period * period;
}

// A single picture's due time: the middle of the window frame it falls in, so it is neither shown a
// window frame early nor late by a ms of difference in when the render thread finishes it. One that
// falls in the same window frame as the last picture replaces it (the display is slower than 60 Hz).
u64 GpuRenderer::snapToWindow(u64 at) {
    u64 phase = 0, period = 0;
    windowClock(phase, period);
    if (!period) return mLastSlot = 0, at;
    return mLastSlot = std::max(nextWindowMid(at, phase, period), mLastSlot);
}

void GpuRenderer::replayFrame() {
    static constexpr u64 kPeriodNs = 1000000000ull / 60;
    static const bool tlog = std::getenv("G2C_REPLAY_TLOG") != nullptr;
    const u64 copies0 = gpuCopies;
    u64 mtick = prof::now();
    auto mlap = [&](u32 part) {  // (stats) matching's parts: keys, table, pairing
        const u64 t = prof::now();
        matchTicks[part] += t - mtick;
        mtick = t;
    };
    static const bool immediate = std::getenv("G2C_DUMP_FRAMES") != nullptr || std::getenv("G2C_XFB_SYNC") != nullptr || std::getenv("G2C_INTERP") != nullptr;
    // (tests) G2C_COPY_SKIP_ALL=1: in-between pictures leave out every texture copy, wrong pictures and
    // all: the most that skipping copies could save.
    static const bool copySkipAll = [] { const char* e = std::getenv("G2C_COPY_SKIP_ALL"); return e && *e == '1'; }();
    // G2C_COPY_SKIP=0: in-between pictures make every texture copy again (otherwise they leave out the
    // ones no draw reads, classifyCopies' kCopyUnread: no picture can tell).
    static const bool copySkipUnread = [] { const char* e = std::getenv("G2C_COPY_SKIP"); return !e || *e != '0'; }();
    const bool lerp = !mPrevFrame.empty();
    u64 tick = prof::now();
    auto lap = [&](u32 bucket) {  // (stats) the time since the last lap goes to replayTicks[bucket]
        const u64 t = prof::now();
        replayTicks[bucket] += t - tick;
        tick = t;
    };
    replayFrames++;
    // This frame's draw keys, made once: they are looked up again as the previous frame's.
    for (ReplayPass& p : mCurFrame) {
        p.keys.resize(p.draws.size());
        for (std::size_t k = 0; k < p.draws.size(); k++) {
            p.keys[k] = p.draws[k].gpuXf ? drawKey(p.draws[k], p.raw) : 0;
            matchKeyed += p.draws[k].gpuXf;
        }
    }
    mlap(0);
    std::vector<std::vector<XfMatch>> matches(mCurFrame.size());
    std::vector<std::vector<char>> inside(mCurFrame.size());  // per draw: needs no near/far check (below)
    if (lerp) {
        // Keys are looked up across the whole previous frame: EFB peeks split frames into a
        // varying number of passes.
        std::unordered_map<u64, std::vector<std::pair<u32, u32>>> table;
        for (u32 i = 0; i < mPrevFrame.size(); i++) {
            const ReplayPass& pp = mPrevFrame[i];
            for (u32 k = 0; k < pp.draws.size(); k++) {
                if (pp.draws[k].gpuXf) table[pp.keys[k]].push_back({i, k});
            }
        }
        mlap(1);
        std::unordered_map<u64, std::vector<char>> used;
        std::vector<u32> rowFirst;
        for (std::size_t i = 0; i < mCurFrame.size(); i++) {
            const ReplayPass& p = mCurFrame[i];
            matchPass(table, used, p, matches[i]);
            for (XfMatch& m : matches[i]) m.moved = xfMoved(m.curRow, m.prevRow, m.nPos, m.nTex, p.xf, mPrevFrame[m.prevPass].xf);
            // Every vertex of a GPU-XF draw was between the near and far planes in both frames (or it
            // would have taken the CPU path), and a vertex's depth in a pose between two is between its
            // depths in those two. So a matched draw stays inside when its matrices are blended from its
            // own pair (several draws may share one matrix block: the first match of a block sets it)
            // under the same projection; the others are checked vertex by vertex.
            std::vector<char>& in = inside[i];
            in.assign(p.draws.size(), 0);
            rowFirst.assign(p.xf.size() / 4, ~0u);
            for (u32 j = 0; j < matches[i].size(); j++) {
                const XfMatch& m = matches[i][j];
                u32& first = rowFirst[m.curRow];
                if (first == ~0u) first = j;
                const XfMatch& f = matches[i][first];
                if (f.prevPass != m.prevPass || f.prevRow != m.prevRow) continue;
                const ReplayPass& pp = mPrevFrame[m.prevPass];
                const u32 cr = (p.draws[m.draw].xfHdr[4] + 1) * 4, pr = (pp.draws[m.prevDraw].xfHdr[4] + 1) * 4;
                in[m.draw] = cr + 3 <= p.xf.size() && pr + 3 <= pp.xf.size() && std::equal(p.xf.begin() + cr, p.xf.begin() + cr + 3, pp.xf.begin() + pr);
            }
        }
    }
    classifyCopies(matches, lerp);
    mlap(2);
    const u32 pictures = mPictures;
    const PaceKnobs& pace = paceKnobs();
    // The pictures: when each is due and where it falls between the last frame (0) and this one (1).
    struct Shot {
        u64 at;
        f32 t;
    };
    std::array<Shot, 9> plan{};
    u32 shots = 0;
    displayBase();
    u64 phase = 0, period = 0;
    if (!immediate && !pace.asap) windowClock(phase, period);
    // (tests) G2C_TEST_VCLOCK=<Hz>: under frame dumps, a virtual window (phase 0, period 1/Hz) and the
    // frame's place = its number x 1/60 s, so dumps plan on the window branch with repeatable t values.
    static const double vHz = std::getenv("G2C_TEST_VCLOCK") ? std::atof(std::getenv("G2C_TEST_VCLOCK")) : 0.0;
    const bool vclock = immediate && vHz > 0.0;
    if (vclock) phase = 0, period = static_cast<u64>(1e9 / vHz);
    const double vrrHz = mVrrHz.load();
    if (vrrHz > 0.0 && !vclock && !immediate && !pace.asap) {
        // Variable refresh: the slots are a lattice of 1e9 / rate, kept across guest frames (reset when it is a frame away from
        // this one's), and the window thread shows each picture at its own time: no window clock. The same t formula.
        const u64 from = mDisplayBase + pace.aheadNs, to = from + kPeriodNs;
        const u32 cap = mFrameRateCap.load();
        const double rate = std::min({60.0 * pictures, cap ? static_cast<double>(cap) : 1e9, vrrHz});
        const u64 step = static_cast<u64>(1e9 / rate);
        if (mVrrNext == 0 || mVrrNext + kPeriodNs < from || mVrrNext > from + kPeriodNs + step) mVrrNext = from + step;
        while (mVrrNext <= from) mVrrNext += step;
        for (; mVrrNext <= to && shots < plan.size(); mVrrNext += step) {
            plan[shots++] = {mVrrNext, static_cast<f32>(static_cast<double>(mVrrNext - from) / static_cast<double>(kPeriodNs))};
        }
        if (shots == 0) plan[shots++] = {to, 1.0f};
        if (!lerp) plan[0] = {plan[shots - 1].at, 1.0f}, shots = 1;
        mLastSlot = 0;
    } else if (period && period < kPeriodNs) {
        // One picture for each window frame whose middle falls in this frame's 1/60 s on the schedule
        // (which starts a little after its place, so the first has time to be drawn), showing that
        // moment: the motion is even on screen at any refresh rate, with no picture drawn and never
        // shown. The real frame is the last 1/60 s later, the next frame is needed to interpolate.
        const u64 from = (vclock ? replayFrames * kPeriodNs : mDisplayBase) + pace.aheadNs, to = from + kPeriodNs;
        u64 mid = nextWindowMid(from + 1, phase, period);
        if (mLastSlot && mid < mLastSlot + period / 2) mid += ((mLastSlot + period / 2 - mid) / period + 1) * period;
        // Which window frames get a picture: an accumulator over the window-frame sequence (kept across
        // guest frames), so at a rate under the screen's the frames left out are spread evenly. Each
        // picture shows the moment of its own window frame.
        // The rate is the policy's pictures a frame, held to the setting's cap in Hz (144 with 3 pictures a frame: 144 of the screen's 165).
        const u32 cap = immediate ? 0 : mFrameRateCap.load();
        const double screenHz = 1e9 / static_cast<double>(period), rate = cap ? std::min(60.0 * pictures, static_cast<double>(cap)) : 60.0 * pictures;
        const bool every = rate >= screenHz * 0.995;
        if (every) mSlotAcc = 0.0;
        for (; mid <= to && shots < plan.size(); mid += period) {
            if (!every) {
                mSlotAcc += rate / screenHz;
                if (mSlotAcc < 1.0 - 1e-9) continue;
                mSlotAcc -= 1.0;
            }
            plan[shots++] = {mid, static_cast<f32>(static_cast<double>(mid - from) / static_cast<double>(kPeriodNs))};
        }
        // At a whole multiple of 60 Hz (120, 180, 240) with a picture for every window frame, the window
        // frames keep their place against the guest's: the last picture is the real frame (no
        // interpolating to pay for), and t is exactly the evenly spaced plan's k / n.
        const double perFrame = static_cast<double>(kPeriodNs) / static_cast<double>(period);
        if (every && shots && shots == static_cast<u32>(std::lround(perFrame)) && std::fabs(perFrame - std::round(perFrame)) < 0.01) {
            for (u32 k = 0; k < shots; k++) plan[k].t = static_cast<f32>(k + 1) / static_cast<f32>(shots);
        }
        if (shots == 0) plan[shots++] = {std::max(to, mLastSlot), 1.0f};
        if (!lerp) plan[0] = {plan[shots - 1].at, 1.0f}, shots = 1;
        mLastSlot = plan[shots - 1].at;
    } else {
        // Spaced evenly from the schedule's place, the real frame last.
        for (u32 k = 1; k <= pictures; k++) {
            if (k < pictures && !lerp) continue;
            plan[shots++] = {immediate ? 0 : mDisplayBase + kPeriodNs * k / pictures, static_cast<f32>(k) / static_cast<f32>(pictures)};
        }
        mLastSlot = 0;
    }
    lap(1);
    matchTicks[3] += prof::now() - mtick;
    const bool resident = !replayOld() && uploadFrame();
    lap(5);
    mReplaying = true;
    for (u32 s = 0; s < shots; s++) {
        mNextDisplayAt = vclock ? 0 : plan[s].at;
        const f32 t = plan[s].t;
        mNextT = t;
        if (vclock && std::getenv("G2C_PICTURE_TIMES")) std::printf("[pic] frame %llu shot %u/%u t %.7f\n", static_cast<unsigned long long>(mFrameSerial), s + 1, shots, static_cast<double>(t));
        const bool between = lerp && t < 0.9999f;
        replayPictures++, replayBetween += between ? 1 : 0;
        if (tlog) std::printf("[replay] frame %llu picture %u of %u t %.3f\n", static_cast<unsigned long long>(replayFrames), s + 1, shots, t);
        for (std::size_t i = 0; i < mCurFrame.size(); i++) {
            const ReplayPass& p = mCurFrame[i];
            if (resident) mXfData = p.xf, mResident = &p;
            else mDraws = p.draws, mVerts = p.verts, mRaw = p.raw, mIdx = p.idx, mUniforms = p.uniforms, mXfData = p.xf;
            replayDraws += p.draws.size();
            lap(6);
            if (between) {
                replayCnt[11] += mXfData.size() / 4;
                mRowSeen.assign(mXfData.size() / 4, 0);
                for (const XfMatch& m : matches[i]) {
                    if (mRowSeen[m.curRow]) continue;
                    mRowSeen[m.curRow] = 1;
                    replayCnt[10] += m.nPos * 6 + m.nTex * 3;
                    const std::vector<u32>& old = mPrevFrame[m.prevPass].xf;
                    // position + normal matrices
                    for (u32 w = 0; w < m.nPos * 6 * 4; w++) {
                        const f32 a = asFloat(old[m.prevRow * 4 + w]), b = asFloat(p.xf[m.curRow * 4 + w]);
                        mXfData[m.curRow * 4 + w] = std::bit_cast<u32>(a + (b - a) * t);
                    }
                    // texture matrices, unless a value jumped (a scrolling texture wrapping)
                    const u32 tb = m.curRow * 4 + m.nPos * 6 * 4, ta = m.prevRow * 4 + m.nPos * 6 * 4;
                    for (u32 j = 0; j < m.nTex; j++) {
                        const u32 tj = tb + j * 12, aj = ta + j * 12;
                        bool wrapped = false;
                        for (u32 w = 0; w < 12 && !wrapped; w++) wrapped = std::fabs(asFloat(p.xf[tj + w]) - asFloat(old[aj + w])) >= 0.25f;
                        if (wrapped) continue;  // keep the newest matrix
                        for (u32 w = 0; w < 12; w++) {
                            const f32 a = asFloat(old[aj + w]), b = asFloat(p.xf[tj + w]);
                            mXfData[tj + w] = std::bit_cast<u32>(a + (b - a) * t);
                        }
                    }
                }
                lap(2);
                // Real draws that cross the near/far planes take the CPU clipping path. An
                // interpolated pose may cross them where neither real frame does: such a draw
                // keeps its real matrices.
                // (With clipping on the GPU there is no such path: it cuts the pose between as well.)
                for (std::size_t k = 0; k < p.draws.size() && !gpuClipOn(); k++) {
                    const Draw& d = p.draws[k];
                    if (!d.gpuXf || !mRowSeen[d.xfHdr[0]] || (inside[i][k] && !replayOld())) continue;
                    const u32 xtier = (d.pipeKey >> 21) & 3, stride = 44 + (xtier == 0 ? 0 : xtier == 1 ? 2 : xtier == 2 ? 4 : 8) * 8;
                    const u32 regs = d.xfHdr[4], matRow = d.xfHdr[0];
                    const f32 p4 = asFloat(mXfData[(regs + 1) * 4]), p5 = asFloat(mXfData[(regs + 1) * 4 + 1]);
                    const bool ortho = asFloat(mXfData[(regs + 1) * 4 + 2]) != 0.0f;
                    bool bad = false;
                    for (u32 v = 0; v < d.vtxCount && !bad; v++) {
                        const u8* o = p.raw.data() + d.rawOff + static_cast<std::size_t>(v) * stride;
                        f32 pos[3];
                        std::memcpy(pos, o, 12);
                        const u32 row = (matRow + o[32] * 3 + 2) * 4;
                        const f32 vz = asFloat(mXfData[row]) * pos[0] + asFloat(mXfData[row + 1]) * pos[1] + asFloat(mXfData[row + 2]) * pos[2] + asFloat(mXfData[row + 3]);
                        const f32 cz = p4 * vz + p5, cw = ortho ? 1.0f : -vz, z = cz * (1.0f - 1e-7f);
                        bad = !(z + cw >= 0.0f) || !(-z >= 0.0f) || !(cw >= 1e-7f);
                    }
                    if (bad) {
                        std::copy_n(p.xf.begin() + matRow * 4, (d.xfHdr[1] * 6 + d.xfHdr[2] * 3) * 4, mXfData.begin() + matRow * 4);
                    }
                }
                lap(3);
            }
            // The frame's last picture makes every copy, so the next frame starts from the real textures.
            if (between && s + 1 < shots && p.hasJob && !p.job.xfb) {
                copiesWouldSkip[p.copyClass]++;
                mSkipCopy = copySkipAll || (copySkipUnread && p.copyClass == kCopyUnread);
                if (mSkipCopy) copiesSkipped[p.copyClass]++;
            }
            flush(nullptr, p.hasJob ? &p.job : nullptr);
            mSkipCopy = false;
            mResident = nullptr;
            lap(4);
        }
        pollXfb(false);
        lap(4);
    }
    replayCnt[9] += gpuCopies - copies0;
    mReplaying = false;
    mNextDisplayAt = 0, mNextT = 1.0f;
    mDisplayBase += kPeriodNs;
    for (SDL_GPUTexture* t : mFrameRelease) SDL_ReleaseGPUTexture(mDev, t);
    mFrameRelease.clear();
    // The frame before this one is done with: its passes keep their room for the next recording.
    for (ReplayPass& p : mPrevFrame) {
        if (mSparePasses.size() < 64) mSparePasses.push_back(std::move(p));
    }
    mPrevFrame.clear();
    mPrevFrame.swap(mCurFrame);
    mResVboLast = mResVbo, mResIboLast = mResIbo;
    mResPasses = 0, mResVbo = mResIbo = 0;
}

void GpuRenderer::tracePicture(const char* what, const Picture& p, u64 now) {
    static const bool on = std::getenv("G2C_PICTURE_TIMES") != nullptr;
    if (on) {
        std::printf("[pic] frame %llu due %.3f t %.5f queued %.3f %s %.3f\n", static_cast<unsigned long long>(p.frame), static_cast<double>(p.due) / 1e6,
                    static_cast<double>(p.t), static_cast<double>(p.queuedAt) / 1e6, what, static_cast<double>(now) / 1e6);
    }
}

int GpuRenderer::acquirePicture(u32 w, u32 h) {
    // On screen, queued (up to a guest frame ahead) and in flight: 12, more only when the multiple needs it
    // (each is a full-size texture: 8 MB at 1080p).
    const u32 kPictures = std::max<u32>(12, 2 * mFrameMultiple + 3);
    std::lock_guard<std::mutex> g(frameLock);
    if (mPics.size() < kPictures) mPics.resize(kPictures);
    int pick = -1;
    for (u32 k = 0; k < kPictures && pick < 0; k++) {
        const u32 i = (mPicNext + k) % kPictures;
        if (!mPics[i].busy) pick = static_cast<int>(i);
    }
    if (pick < 0) {  // all queued: the oldest waiting one is dropped
        pick = mPicQueue.front().second;
        mPicQueue.pop_front();
        screenPoolFull++;
        tracePicture("dropped", mPics[pick], SDL_GetTicksNS());
    }
    mPicNext = (static_cast<u32>(pick) + 1) % kPictures;
    Picture& p = mPics[pick];
    if (!p.tex || p.w != w || p.h != h) {
        if (p.tex) SDL_ReleaseGPUTexture(mDev, p.tex);
        SDL_GPUTextureCreateInfo ti{};
        ti.type = SDL_GPU_TEXTURETYPE_2D;
        ti.format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
        ti.usage = SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER;
        ti.width = w, ti.height = h;
        ti.layer_count_or_depth = 1;
        ti.num_levels = 1;
        p.tex = SDL_CreateGPUTexture(mDev, &ti);
        p.w = w, p.h = h;
    }
    p.busy = true;
    return pick;
}

bool GpuRenderer::currentPicture(SDL_GPUTexture*& tex, u32& w, u32& h) {
    if (!mDirect) return false;
    std::lock_guard<std::mutex> g(frameLock);
    if (mPicCurrent < 0 || !mPics[mPicCurrent].tex) return false;
    const Picture& p = mPics[mPicCurrent];
    tex = p.tex, w = p.w, h = p.h;
    return true;
}

std::vector<float> GpuRenderer::takeArrivals(std::vector<float>* due) {
    std::lock_guard<std::mutex> g(frameLock);
    if (due) due->swap(mDues);
    mDues.clear();
    return std::exchange(mArrivals, {});
}

u64 GpuRenderer::nextDueNs() {
    std::lock_guard<std::mutex> g(frameLock);
    u64 due = mPicQueue.empty() ? 0 : mPicQueue.front().first;
    if (!mPresent.empty() && (due == 0 || mPresent.front().at < due)) due = mPresent.front().at;
    return due;
}

void GpuRenderer::presentDue(u64 nowNs) {
    std::lock_guard<std::mutex> g(frameLock);
    u32 shown = 0;
    int lastPic = -1;
    screenFrames++;
    // The window's frame clock (see windowClock). The calls come a little after the compositor's
    // frames, later when the window thread was held up: the phase follows them slowly, so one late
    // call moves it little.
    if (mWinLast && nowNs > mWinLast && nowNs - mWinLast < 40000000) {
        mWinGaps[mWinGapCount++ % mWinGaps.size()] = nowNs - mWinLast;
        if (mWinGapCount >= mWinGaps.size()) {
            std::array<u64, 31> gaps = mWinGaps;
            std::nth_element(gaps.begin(), gaps.begin() + 15, gaps.end());
            mWinPeriodNs.store(gaps[15], std::memory_order_relaxed);
        }
        const u64 period = mWinPeriodNs.load(std::memory_order_relaxed);
        if (period && mWinPhase && nowNs > mWinPhase) {
            const u64 predicted = mWinPhase + (nowNs - mWinPhase + period / 2) / period * period;
            mWinPhase = static_cast<u64>(static_cast<s64>(predicted) + static_cast<s64>(nowNs - predicted) / 8);
        } else {
            mWinPhase = nowNs;
        }
    } else {
        mWinPhase = nowNs;
    }
    mWinLast = nowNs;
    mWinPhaseNs.store(mWinPhase, std::memory_order_relaxed);
    while (!mPicQueue.empty() && mPicQueue.front().first <= nowNs) {
        shown++;
        if (shown > 1) {  // another picture was due in this call: the one it replaces was never shown
            const Picture& r = mPics[mPicCurrent];
            (r.due && r.queuedAt > r.due ? screenLateRender : screenLateWindow)++;
            tracePicture("replaced", r, nowNs);
        }
        // The one shown until now is free once the window's next frame no longer draws it; its
        // command buffers were submitted before the render thread can submit a new copy into it.
        if (mPicCurrent >= 0) mPics[mPicCurrent].busy = false;
        mPicCurrent = lastPic = mPicQueue.front().second;
        mPicQueue.pop_front();
        frameCount++;
    }
    while (!mPresent.empty() && mPresent.front().at <= nowNs) {
        QueuedFrame& q = mPresent.front();
        frame.swap(q.px);
        frameW = q.w, frameH = q.h;
        frameCount++;
        mPresent.pop_front();
        shown++;
    }
    if (shown) {
        if (lastPic >= 0) tracePicture("shown", mPics[lastPic], nowNs);
        if (mPicHeld) screenHeld[std::min(mPicHeld, 5u) - 1]++;
        mPicHeld = 1, screenNew++, screenSkipped += shown - 1;
    } else if (mPicHeld) {
        mPicHeld++;
    }
}

void GpuRenderer::pollXfb(bool wait) {
    while (mXfbPending) {
        XfbSlot& x = mXfb[mXfbHead];
        if (x.fence) {
            if (!wait && !SDL_QueryGPUFence(mDev, x.fence)) return;
            {
                prof::Scope ps(prof::GpuWait);
                SDL_WaitForGPUFences(mDev, true, &x.fence, 1);
            }
            SDL_ReleaseGPUFence(mDev, x.fence);
            x.fence = nullptr;
            mInFlightBytes -= std::exchange(x.bytes, 0);
            mGpuDoneSerial = std::max(mGpuDoneSerial, x.serial);  // (one queue: everything before it too)
        }
        const u8* p = static_cast<const u8*>(SDL_MapGPUTransferBuffer(mDev, x.buf, false));
        if (p) {
            bool published = true;
            {
                std::lock_guard<std::mutex> g(frameLock);
                if (x.displayAt) {  // shown at its time by presentDue
                    QueuedFrame q;
                    q.at = x.displayAt, q.w = x.w, q.h = x.h;
                    q.px.resize(static_cast<std::size_t>(x.w) * x.h);
                    std::memcpy(q.px.data(), p, q.px.size() * 4);
                    mPresent.push_back(std::move(q));
                    published = false;
                } else {
                    frame.resize(static_cast<std::size_t>(x.w) * x.h);
                    std::memcpy(frame.data(), p, frame.size() * 4);
                    frameW = x.w, frameH = x.h;
                    frameCount++;
                }
            }
            SDL_UnmapGPUTransferBuffer(mDev, x.buf);
            if (published && onFrame) onFrame();
        }
        mXfbHead = (mXfbHead + 1) % 3;
        mXfbPending--;
        wait = false;
    }
}

void GpuRenderer::efbCopy(const GxState& st) {
    mTexEpoch++;
    if (mCopyToRam) {
        efbCopyRam(st);
        return;
    }
    prof::Scope profScope(prof::EfbCopy);
    const u32 ctl = st.bp[0x52];
    const u32 src0 = st.bp[0x49], size = st.bp[0x4A];
    const u32 sx = std::min(src0 & 0x3FF, EFB_W - 1), sy = std::min((src0 >> 10) & 0x3FF, EFB_H - 1);
    const u32 w = (size & 0x3FF) + 1, h = ((size >> 10) & 0x3FF) + 1;
    const s32 rect[4] = {static_cast<s32>(sx), static_cast<s32>(sy), static_cast<s32>(std::min(w, EFB_W - sx)),
                         static_cast<s32>(std::min(h, EFB_H - sy))};
    const bool xfb = (ctl >> 14) & 1;
    CopyJob job{};
    // On the GPU the copy reads (and, for textures and pictures, writes) at the internal resolution.
    job.sx = physX(rect[0]), job.sy = physY(rect[1]);
    const u32 pw = static_cast<u32>(physX(rect[0] + rect[2]) - job.sx), ph = static_cast<u32>(physY(rect[1] + rect[3]) - job.sy);
    job.depth = (st.bp[0x43] & 7) == 3;
    job.xfb = xfb;
    std::copy(rect, rect + 4, job.rect);
    if (xfb) {
        job.w = mScaleX == 1.0f ? std::min(w, 1024u) : std::min(pw, mXfbTexW);
        job.h = mScaleY == 1.0f ? std::min(h, 1024u) : std::min(ph, mXfbTexH);
        job.fmt = CF_RGBA8;
        job.tex = mXfbTex;
        mFrameDrawIdx = 0;
        updatePictures();
        const bool captured = mCapturing;
        mHoldXfb = captured;  // the pictures come from replayFrame
        // One picture this frame: due at the schedule's place, in the middle of a window frame (in
        // Monitor mode where replayFrame puts the real frame, so falling back to one picture and back
        // moves nothing).
        static const bool asap = paceKnobs().asap || std::getenv("G2C_DUMP_FRAMES") != nullptr ||
                                 std::getenv("G2C_XFB_SYNC") != nullptr || std::getenv("G2C_INTERP") != nullptr;
        if (!captured && !asap) {
            const u64 base = displayBase();
            u64 phase = 0, period = 0;
            windowClock(phase, period);
            mNextDisplayAt = mFrameMultiple > 1 ? (period ? snapToWindow(base + paceKnobs().aheadNs + 1000000000ull / 60 - period + 1)
                                                         : base + 1000000000ull / 60)
                                                : snapToWindow(base);
        }
        flush(nullptr, &job);
        if (!captured && !asap) mNextDisplayAt = 0, mDisplayBase += 1000000000ull / 60;
        mHoldXfb = false;
        if (captured) replayFrame();
        heapFrameEnd();
        mCapturing = mFrameMultiple > 1 && mPictures > 1;
        if (!mCapturing && !mPrevFrame.empty()) {
            // Recording again later must not blend from this frame, seconds old by then.
            mPrevFrame.clear();
            mSparePasses.clear();
        }
        if (!mTokenSnapshot) snapshotForPeeks();  // frames without a draw-sync token: the finished frame
        mTokenSnapshot = false;
        applyResolutionScale();
        mFrameSerial++;
        // Frame dumps need frame numbers that follow the guest exactly, not GPU timing.
        static const bool syncFrames = std::getenv("G2C_DUMP_FRAMES") != nullptr || std::getenv("G2C_XFB_SYNC") != nullptr;
        pollXfb(syncFrames);
        if (mFrameSerial % 120 == 0) {  // drop textures unused for a while
            for (auto it = mTextures.begin(); it != mTextures.end();) {
                if (it->second.validFrame != ~0ull && it->second.validFrame + 300 < mFrameSerial) {
                    if (it->second.tex) mRelease.push_back(it->second.tex);
                    it = mTextures.erase(it);
                } else {
                    ++it;
                }
            }
        }
    } else {
        const u32 tpf = (ctl >> 3) & 0xF;
        u32 fmt = tpf / 2 + (tpf & 1) * 8;
        if ((ctl >> 15) & 1) {  // intensity formats
            if (fmt == CF_R4) fmt = CF_I4;
            else if (fmt == CF_R8 || fmt == CF_R8_1) fmt = CF_I8;
            else if (fmt == CF_RA4) fmt = CF_IA4;
            else if (fmt == CF_RA8) fmt = CF_IA8;
        }
        job.half = (ctl >> 9) & 1;
        const u32 gw = job.half ? std::max(1u, w / 2) : w, gh = job.half ? std::max(1u, h / 2) : h;  // the guest's texture size
        const bool scaled = mScaleX != 1.0f || mScaleY != 1.0f;
        job.w = !scaled ? gw : job.half ? std::max(1u, pw / 2) : std::max(1u, pw);
        job.h = !scaled ? gh : job.half ? std::max(1u, ph / 2) : std::max(1u, ph);
        job.fmt = fmt;
        const u32 dst = ((st.bp[0x4B] & 0xFFFFFF) << 5) | 0x80000000u;
        {  // (the frame the draw log describes: each texture copy, between its draws)
            static const long long drawLogEnv = [] { const char* e = std::getenv("G2C_DRAWLOG"); return e ? std::atoll(e) : -1ll; }();
            const long long drawLogAt = drawLogFrame.load() >= 0 ? drawLogFrame.load() : drawLogEnv;
            if (drawLogAt >= 0 && static_cast<long long>(frameCount) == drawLogAt && log) {
                char b2[200];
                std::snprintf(b2, sizeof(b2), "[draw] ---- texture copy %08X %ux%u fmt %u from %d,%d %dx%d depth %u clear %u", dst, gw, gh, fmt, rect[0], rect[1], rect[2], rect[3],
                              job.depth ? 1 : 0, (ctl >> 11) & 1);
                log(b2);
            }
        }
        EfbCopyTex& e = mEfbCopies[dst];
        e.gw = gw, e.gh = gh;
        if (!e.tex || e.w != job.w || e.h != job.h) {
            if (e.tex) mRelease.push_back(e.tex);
            SDL_GPUTextureCreateInfo ti{};
            ti.type = SDL_GPU_TEXTURETYPE_2D;
            ti.format = SDL_GPU_TEXTUREFORMAT_R8G8B8A8_UNORM;
            ti.usage = SDL_GPU_TEXTUREUSAGE_COLOR_TARGET | SDL_GPU_TEXTUREUSAGE_SAMPLER;
            ti.width = job.w;
            ti.height = job.h;
            ti.layer_count_or_depth = 1;
            ti.num_levels = 1;
            e.tex = SDL_CreateGPUTexture(mDev, &ti);
            e.w = job.w, e.h = job.h;
        }
        e.ramHash = 0;
        e.checkedFrame = ~0ull;
        job.tex = e.tex;
        // G2C_COPYLOG=1 (debugging): each new texture copy destination, once.
        static const bool copyLog = std::getenv("G2C_COPYLOG") != nullptr;
        if (copyLog && log) {
            static std::unordered_set<u64> seen;
            if (seen.insert((u64(dst) << 32) ^ (u64(gw) << 16) ^ gh ^ (u64(fmt) << 60)).second) {
                char b2[200];
                std::snprintf(b2, sizeof(b2), "[copy] dst %08X %ux%u fmt %u half %u src %u,%u depth %u frame %llu", dst, gw, gh, fmt, job.half ? 1 : 0, sx, sy,
                              job.depth ? 1 : 0, static_cast<unsigned long long>(frameCount));
                log(b2);
            }
        }
        if (job.tex) flush(nullptr, &job);
        if (mZVerify && job.depth && !mCapturing) verifyDepth(1, job.sx, job.sy, pw, ph);  // (not while recording for replays)
    }
    if ((ctl >> 11) & 1) {  // clear the source rectangle
        const u32 ar = st.bp[0x4F], gb = st.bp[0x50];
        const u32 bm = st.bp[0x41];
        const bool cu = (bm >> 3) & 1, au = (bm >> 4) & 1, zu = (st.bp[0x40] >> 4) & 1;
        TevUniforms u{};
        u.gen[2] = 1;
        u.reg[0][0] = static_cast<s32>(ar & 0xFF);
        u.reg[0][1] = static_cast<s32>((gb >> 8) & 0xFF);
        u.reg[0][2] = static_cast<s32>(gb & 0xFF);
        u.reg[0][3] = static_cast<s32>((ar >> 8) & 0xFF);
        mUniforms.push_back(u);
        Draw d{};
        d.pipeKey = (cu ? kColorW : 0) | (au ? kAlphaW : 0) | kHasAlpha | kZEnable | (7u << 12) | (zu ? kZWrite : 0);
        d.sc[0] = rect[0], d.sc[1] = rect[1], d.sc[2] = rect[2], d.sc[3] = rect[3];
        d.uniform = static_cast<u32>(mUniforms.size() - 1);
        for (u32 m = 0; m < 8; m++) d.tex[m] = mWhite, d.sampler[m] = sampler(0, 0);
        const f32 z = static_cast<f32>(st.bp[0x51] & 0xFFFFFF) / 16777215.0f;
        pushQuad(d, static_cast<f32>(rect[0]), static_cast<f32>(rect[1]), static_cast<f32>(rect[0] + rect[2]), static_cast<f32>(rect[1] + rect[3]), z);
    }
}

void GpuRenderer::efbCopyRam(const GxState& st) {
    prof::Scope profScope(prof::EfbCopy);
    const u32 ctl = st.bp[0x52];
    const u32 src0 = st.bp[0x49], size = st.bp[0x4A];
    const u32 sx = std::min(src0 & 0x3FF, EFB_W - 1), sy = std::min((src0 >> 10) & 0x3FF, EFB_H - 1);
    const u32 w = (size & 0x3FF) + 1, h = ((size >> 10) & 0x3FF) + 1;
    const s32 rect[4] = {static_cast<s32>(sx), static_cast<s32>(sy), static_cast<s32>(std::min(w, EFB_W - sx)),
                         static_cast<s32>(std::min(h, EFB_H - sy))};
    flush(rect);
    // G2C_DRAWLOG=<frame> with G2C_DRAWLOG_TEX=<dir>: also save every EFB copy source of that frame.
    {
        static const long long drawLogEnv = [] { const char* e = std::getenv("G2C_DRAWLOG"); return e ? std::atoll(e) : -1ll; }();
        const long long drawLogAt = drawLogFrame.load() >= 0 ? drawLogFrame.load() : drawLogEnv;  // (G2C_DRAWLOG_VI too)
        static int copyNo = 0;
        const char* dir = std::getenv("G2C_DRAWLOG_TEX");
        if (dir && static_cast<long long>(frameCount) == drawLogAt) {
            char fn[256];
            std::snprintf(fn, sizeof(fn), "%s/copy_%02d_%s_%08X_%dx%d.png", dir, copyNo++, ((ctl >> 14) & 1) ? "xfb" : "tex",
                          ((st.bp[0x4B] & 0xFFFFFF) << 5) | 0x80000000u, rect[2], rect[3]);
            std::vector<u32> px(mReadColor);
            for (u32& p : px) p |= 0xFF000000u;
            writePng(fn, static_cast<u32>(rect[2]), static_cast<u32>(rect[3]), px);
            char info[160];
            std::snprintf(info, sizeof(info), " ctl %06X clear z %06X zmode %06X blend %06X", ctl, st.bp[0x51], st.bp[0x40], st.bp[0x41]);
            if (log) log(std::string("[draw] ---- EFB copy -> ") + fn + info);
        }
    }
    const bool depthFmt = (st.bp[0x43] & 7) == 3;
    const u32 rw = static_cast<u32>(rect[2]);
    const u32 dst = finishCopy(st, [&](u32 x, u32 y) -> u32 {
        x = std::min(sx + x, EFB_W - 1) - sx, y = std::min(sy + y, EFB_H - 1) - sy;
        x = std::min(x, rw - 1), y = std::min(y, static_cast<u32>(rect[3]) - 1);
        const std::size_t i = static_cast<std::size_t>(y) * rw + x;
        if (depthFmt) {
            const u32 z = static_cast<u32>(std::clamp(std::lround(mReadDepth[i] * 16777215.0f), 0l, 16777215l));
            return packRgba(z >> 16, (z >> 8) & 0xFF, z & 0xFF, 255);
        }
        return mReadColor[i];
    });
    if (dst == 0) {
        mFrameSerial++;
        // Drop textures unused for a while.
        if (mFrameSerial % 120 == 0) {
            for (auto it = mTextures.begin(); it != mTextures.end();) {
                if (it->second.validFrame != ~0ull && it->second.validFrame + 300 < mFrameSerial) {
                    if (it->second.tex) mRelease.push_back(it->second.tex);
                    it = mTextures.erase(it);
                } else {
                    ++it;
                }
            }
        }
    } else {
        for (auto& [k, t] : mTextures) {
            if (static_cast<u32>(k >> 32) == dst) t.validFrame = ~0ull;
        }
    }
    if ((ctl >> 11) & 1) {  // clear the source rectangle
        const u32 ar = st.bp[0x4F], gb = st.bp[0x50];
        const u32 bm = st.bp[0x41];
        const bool cu = (bm >> 3) & 1, au = (bm >> 4) & 1, zu = (st.bp[0x40] >> 4) & 1;
        TevUniforms u{};
        u.gen[2] = 1;
        u.reg[0][0] = static_cast<s32>(ar & 0xFF);
        u.reg[0][1] = static_cast<s32>((gb >> 8) & 0xFF);
        u.reg[0][2] = static_cast<s32>(gb & 0xFF);
        u.reg[0][3] = static_cast<s32>((ar >> 8) & 0xFF);
        mUniforms.push_back(u);
        Draw d{};
        d.pipeKey = (cu ? kColorW : 0) | (au ? kAlphaW : 0) | kHasAlpha | kZEnable | (7u << 12) | (zu ? kZWrite : 0);
        d.sc[0] = rect[0], d.sc[1] = rect[1], d.sc[2] = rect[2], d.sc[3] = rect[3];
        d.uniform = static_cast<u32>(mUniforms.size() - 1);
        for (u32 m = 0; m < 8; m++) d.tex[m] = mWhite, d.sampler[m] = sampler(0, 0);
        const f32 z = static_cast<f32>(st.bp[0x51] & 0xFFFFFF) / 16777215.0f;
        pushQuad(d, static_cast<f32>(rect[0]), static_cast<f32>(rect[1]), static_cast<f32>(rect[0] + rect[2]), static_cast<f32>(rect[1] + rect[3]), z);
    }
}

}  // namespace g2c
