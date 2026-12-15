#include "tev_specializer.hpp"
#include "critical.hpp"

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <string>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <d3dcompiler.h>
#include <dxcapi.h>
#else
#include <unistd.h>
#endif

namespace g2c {

namespace {

u64 fnv(const void* p, std::size_t n, u64 h) {
    const u8* b = static_cast<const u8*>(p);
    for (std::size_t i = 0; i < n; i++) h = (h ^ b[i]) * 0x100000001B3ull;
    return h;
}

// The defines and constants that turn kPixel into the shader for one TEV structure.
std::string specPrefix(const TevSpecConfig& c) {
    std::string s = "#define SPEC 1\n";
    char b[160];
    std::snprintf(b, sizeof(b), "#define SPEC_STAGES %uu\n#define SPEC_AFN 0x%Xu\n#define SPEC_MODE 0x%Xu\n#define SPEC_IND 0x%Xu\n", c.stages, c.alphaFn, c.mode, c.ind);
    s += b;
    if (c.zTexture()) s += "#define ZTEX 1\n";
    s += "static const uint4 kSpecStage[16] = {";
    for (u32 i = 0; i < 16; i++) {
        std::snprintf(b, sizeof(b), "%suint4(0x%Xu, 0x%Xu, 0x%Xu, 0x%Xu)", i ? ", " : "", c.stage[i][0], c.stage[i][1], c.stage[i][2], c.stage[i][3]);
        s += b;
    }
    s += "};\nstatic const uint4 kSpecSwap[4] = {";
    for (u32 i = 0; i < 4; i++) {
        std::snprintf(b, sizeof(b), "%suint4(%uu, %uu, %uu, %uu)", i ? ", " : "", c.swap[i][0], c.swap[i][1], c.swap[i][2], c.swap[i][3]);
        s += b;
    }
    s += "};\n";
    return s;
}

}  // namespace

u64 TevSpecConfig::key() const {
    // Word at a time over what is in use (rows past `stages` are zero by construction).
    u64 h = 0xCBF29CE484222325ull;
    const auto mix = [&h](u64 w) { h = (h ^ w) * 0x100000001B3ull, h ^= h >> 29; };
    mix(stages | (u64(alphaFn) << 32));
    mix(mode | (u64(ind) << 32));
    const u32 rows = stages < 16 ? stages : 16;
    for (u32 r = 0; r < rows; r++) {
        mix(stage[r][0] | (u64(stage[r][1]) << 32));
        mix(stage[r][2] | (u64(stage[r][3]) << 32));
    }
    for (u32 r = 0; r < 4; r++) mix(swap[r][0] | (u64(swap[r][1]) << 16) | (u64(swap[r][2]) << 32) | (u64(swap[r][3]) << 48));
    return h;
}

bool TevSpecConfig::operator==(const TevSpecConfig& o) const {
    return stages == o.stages && alphaFn == o.alphaFn && mode == o.mode && ind == o.ind && std::memcmp(stage, o.stage, sizeof(stage)) == 0 &&
           std::memcmp(swap, o.swap, sizeof(swap)) == 0;
}

namespace {
unsigned long processId() {
#ifdef _WIN32
    return GetCurrentProcessId();
#else
    return static_cast<unsigned long>(getpid());
#endif
}
}  // namespace

TevSpecializer::TevSpecializer(bool spirv, const char* pixelSource, u64 sourceHash) : mSpirv(spirv), mSource(pixelSource) {
    if (const char* e = std::getenv("G2C_TEV_SPEC"); e && std::string(e) == "0") {
        mWhy = "turned off (G2C_TEV_SPEC=0)";
        return;
    }
#ifdef _WIN32
    if (spirv) {
        // Next to the executable only: a different dxcompiler.dll elsewhere on PATH is not ours to use.
        char exe[MAX_PATH] = {};
        GetModuleFileNameA(nullptr, exe, MAX_PATH);
        const std::filesystem::path dll = std::filesystem::path(exe).parent_path() / "dxcompiler.dll";
        HMODULE m = LoadLibraryExA(dll.string().c_str(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH);
        auto create = m ? reinterpret_cast<DxcCreateInstanceProc>(GetProcAddress(m, "DxcCreateInstance")) : nullptr;
        IDxcCompiler3* compiler = nullptr;
        IDxcUtils* utils = nullptr;
        if (create && SUCCEEDED(create(CLSID_DxcCompiler, IID_PPV_ARGS(&compiler))) && SUCCEEDED(create(CLSID_DxcUtils, IID_PPV_ARGS(&utils)))) {
            mDxc = compiler, mDxcUtils = utils;
            mAvailable = true;
        } else {
            if (compiler) compiler->Release();
            if (utils) utils->Release();
            mWhy = !m ? "dxcompiler.dll next to the game could not be loaded (Windows error " + std::to_string(GetLastError()) + ")"
                      : "dxcompiler.dll next to the game did not give a compiler";
        }
    } else {
        mAvailable = LoadLibraryA("d3dcompiler_47.dll") != nullptr;
        if (!mAvailable) mWhy = "d3dcompiler_47.dll could not be loaded";
    }
    if (const char* a = std::getenv("APPDATA")) {
        char dir[64];
        std::snprintf(dir, sizeof(dir), "%s-%016llX", spirv ? "spirv10" : "dxbc", static_cast<unsigned long long>(sourceHash));
        mCacheDir = (std::filesystem::path(a) / "Galaxy2Coop" / "shaders" / dir).string();
        std::error_code ec;
        std::filesystem::create_directories(mCacheDir, ec);
        if (ec) mCacheDir.clear();
    }
#endif
    if (mAvailable) mThread = std::thread([this] { guarded("the shader compiler thread", [this] { run(); }); });
}

TevSpecializer::~TevSpecializer() {
    {
        std::lock_guard<std::mutex> g(mLock);
        mStop = true;
    }
    mWake.notify_all();
    if (mThread.joinable()) mThread.join();
#ifdef _WIN32
    if (mDxc) static_cast<IDxcCompiler3*>(mDxc)->Release();
    if (mDxcUtils) static_cast<IDxcUtils*>(mDxcUtils)->Release();
#endif
}

TevSpecializer::State TevSpecializer::lookup(const TevSpecConfig& cfg, const std::vector<u8>** code) {
    if (!mAvailable) return State::Failed;
    const u64 key = cfg.key();
    std::lock_guard<std::mutex> g(mLock);
    auto it = mEntries.find(key);
    if (it == mEntries.end()) {
        auto e = std::make_unique<Entry>();
        e->cfg = cfg;
        mQueue.push_back(e.get());
        mEntries.emplace(key, std::move(e));
        mWake.notify_one();
        return State::Pending;
    }
    Entry& e = *it->second;
    if (!(e.cfg == cfg)) return State::Failed;  // a different setup with the same hash keeps the ubershader
    if (e.state == State::Ready) *code = &e.code;
    return e.state;
}

std::string TevSpecializer::firstError() {
    std::lock_guard<std::mutex> g(mLock);
    return mFirstError;
}

std::string TevSpecializer::cachePath(u64 key) const {
    if (mCacheDir.empty()) return {};
    char name[32];
    std::snprintf(name, sizeof(name), "%016llX.bin", static_cast<unsigned long long>(key));
    return (std::filesystem::path(mCacheDir) / name).string();
}

void TevSpecializer::run() {
    for (;;) {
        Entry* e = nullptr;
        {
            std::unique_lock<std::mutex> l(mLock);
            mWake.wait(l, [this] { return mStop || !mQueue.empty(); });
            if (mStop) return;
            e = mQueue.front();
            mQueue.pop_front();
        }
        const u64 key = e->cfg.key();
        std::vector<u8> code;
        bool ok = false, disk = false;
        const std::string path = cachePath(key);
        if (!path.empty()) {
            std::ifstream in(path, std::ios::binary);
            if (in) {
                code.assign(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
                // Only a whole shader is used: SPIR-V starts with its magic number, a D3D blob with
                // "DXBC". (Two copies of the game once wrote the same file together, and the driver
                // crashed on the mix.) Anything else is compiled again and rewritten.
                const bool whole = mSpirv ? code.size() >= 20 && code.size() % 4 == 0 && code[0] == 0x03 && code[1] == 0x02 && code[2] == 0x23 && code[3] == 0x07
                                          : code.size() >= 32 && std::memcmp(code.data(), "DXBC", 4) == 0;
                ok = disk = whole;
                if (!whole) code.clear();
            }
        }
        std::string err;
        if (!ok) {
            ok = compile(e->cfg, code, err);
            if (ok && !path.empty()) {
                // a temporary name of this process's own: another copy of the game may be writing
                // the same shader at the same moment
                const std::string tmp = path + "." + std::to_string(processId()) + ".tmp";
                {
                    std::ofstream out(tmp, std::ios::binary | std::ios::trunc);
                    out.write(reinterpret_cast<const char*>(code.data()), static_cast<std::streamsize>(code.size()));
                }
                std::error_code ec;
                std::filesystem::rename(tmp, path, ec);
            }
        }
        std::lock_guard<std::mutex> g(mLock);
        if (ok) {
            e->code = std::move(code);
            e->state = State::Ready;
            (disk ? fromDisk : compiled)++;
        } else {
            e->state = State::Failed;
            failed++;
            if (mFirstError.empty()) mFirstError = err.empty() ? "unknown error" : err;
            if (failed <= 3) std::fprintf(stderr, "[gx] TEV shader specialisation failed: %s\n", err.c_str());
        }
    }
}

bool TevSpecializer::compile(const TevSpecConfig& cfg, std::vector<u8>& out, std::string& err) {
#ifdef _WIN32
    const std::string src = specPrefix(cfg) + mSource;
    if (!mSpirv) {
        using Fn = HRESULT(WINAPI*)(LPCVOID, SIZE_T, LPCSTR, const D3D_SHADER_MACRO*, ID3DInclude*, LPCSTR, LPCSTR, UINT, UINT, ID3DBlob**, ID3DBlob**);
        static Fn d3dCompile = [] {
            HMODULE m = LoadLibraryA("d3dcompiler_47.dll");
            return m ? reinterpret_cast<Fn>(GetProcAddress(m, "D3DCompile")) : nullptr;
        }();
        if (!d3dCompile) {
            err = "d3dcompiler_47.dll not available";
            return false;
        }
        ID3DBlob* code = nullptr;
        ID3DBlob* msgs = nullptr;
        const HRESULT hr = d3dCompile(src.data(), src.size(), "tev_spec", nullptr, nullptr, "main", "ps_5_1", D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, &msgs);
        if (FAILED(hr) || !code) {
            err = msgs ? static_cast<const char*>(msgs->GetBufferPointer()) : "D3DCompile failed";
            if (msgs) msgs->Release();
            return false;
        }
        out.assign(static_cast<const u8*>(code->GetBufferPointer()), static_cast<const u8*>(code->GetBufferPointer()) + code->GetBufferSize());
        code->Release();
        if (msgs) msgs->Release();
        return true;
    }
    auto* compiler = static_cast<IDxcCompiler3*>(mDxc);
    const DxcBuffer buf{src.data(), src.size(), DXC_CP_UTF8};
    // The same options tools/build_spirv.py uses for the prebuilt shaders.
    LPCWSTR args[] = {L"-T", L"ps_6_0", L"-E", L"main", L"-spirv", L"-fvk-use-dx-layout", L"-fspv-target-env=vulkan1.0", L"-O3"};
    IDxcResult* res = nullptr;
    if (FAILED(compiler->Compile(&buf, args, static_cast<UINT32>(std::size(args)), nullptr, IID_PPV_ARGS(&res))) || !res) {
        err = "IDxcCompiler3::Compile failed";
        return false;
    }
    HRESULT status = E_FAIL;
    res->GetStatus(&status);
    if (FAILED(status)) {
        IDxcBlobUtf8* msgs = nullptr;
        res->GetOutput(DXC_OUT_ERRORS, IID_PPV_ARGS(&msgs), nullptr);
        err = msgs && msgs->GetStringLength() ? msgs->GetStringPointer() : "dxc failed";
        if (msgs) msgs->Release();
        res->Release();
        return false;
    }
    IDxcBlob* obj = nullptr;
    res->GetOutput(DXC_OUT_OBJECT, IID_PPV_ARGS(&obj), nullptr);
    const bool ok = obj && obj->GetBufferSize();
    if (ok) out.assign(static_cast<const u8*>(obj->GetBufferPointer()), static_cast<const u8*>(obj->GetBufferPointer()) + obj->GetBufferSize());
    if (obj) obj->Release();
    res->Release();
    if (!ok) err = "dxc produced no SPIR-V";
    return ok;
#else
    (void)cfg, (void)out;
    err = "no shader compiler on this platform";
    return false;
#endif
}

}  // namespace g2c
