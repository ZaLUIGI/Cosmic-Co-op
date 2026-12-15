#pragma once

// Specialised TEV pixel shaders. The ubershader (gpu_shaders.hpp, kPixel) reads the draw's TEV
// setup from a cbuffer and interprets up to 16 stages per pixel, which a small GPU cannot afford
// (a 16-EU Intel iGPU spent ~30 ms per frame in it). A specialised shader is the same HLSL with
// SPEC defined and the setup's structure compiled in, so the stage loop unrolls and every
// selection folds to a constant. Colours, constants and texture scales stay uniforms, so one
// shader serves every draw with the same structure.
//
// Compiles run on a background thread; until a shader is ready its draws use the ubershader
// (same output). Results are kept under %APPDATA%/Galaxy2Coop/shaders so later runs start with
// them. Direct3D 12 uses the system's d3dcompiler_47.dll; Vulkan needs dxcompiler.dll next to the
// executable (copied there by the build when tools/dxc holds it), otherwise Vulkan keeps the
// ubershader. G2C_TEV_SPEC=0 turns this off.

#include "memory.hpp"

#include <condition_variable>
#include <deque>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

namespace g2c {

// The parts of the TEV uniforms that decide the shader's code (see the SPEC block in kPixel).
struct TevSpecConfig {
    u32 stages = 0;      // gen.x
    u32 alphaFn = 0;     // gen.y bits 16..23: the alpha test's compare functions and logic
    u32 mode = 0;        // gen.z bits 0..7 and 16: mode, Z texture type/op, constant destination alpha
    u32 ind = 0;         // gInd.x: IREF | indirect stage count << 24
    u32 stage[16][4] = {};
    u32 swap[4][4] = {};

    bool zTexture() const { return ((mode >> 6) & 3) != 0; }
    u64 key() const;
    bool operator==(const TevSpecConfig& o) const;
};

class TevSpecializer {
public:
    enum class State { Pending, Ready, Failed };

    // spirv: compile for Vulkan; pixelSource: the HLSL (kPixel); sourceHash keys the disk cache.
    TevSpecializer(bool spirv, const char* pixelSource, u64 sourceHash);
    ~TevSpecializer();

    // False when no compiler could be loaded (then every lookup reports Failed).
    bool available() const { return mAvailable; }
    // Why not (for the startup log), or empty.
    const std::string& unavailableWhy() const { return mWhy; }
    // The compiler's message for the first setup that failed, or empty.
    std::string firstError();
    // Non-blocking: Ready with the bytecode in `code` (valid for the specializer's lifetime), or
    // Pending (queued on first sight), or Failed.
    State lookup(const TevSpecConfig& cfg, const std::vector<u8>** code);

    u64 compiled = 0, fromDisk = 0, failed = 0;  // statistics

private:
    struct Entry {
        TevSpecConfig cfg;
        State state = State::Pending;
        std::vector<u8> code;
    };
    void run();
    bool compile(const TevSpecConfig& cfg, std::vector<u8>& out, std::string& err);
    std::string cachePath(u64 key) const;

    bool mSpirv;
    std::string mSource;
    std::string mCacheDir;
    std::string mWhy, mFirstError;
    bool mAvailable = false;
    void* mDxc = nullptr;  // IDxcCompiler3 (Vulkan)
    void* mDxcUtils = nullptr;

    std::mutex mLock;
    std::condition_variable mWake;
    std::unordered_map<u64, std::unique_ptr<Entry>> mEntries;
    std::deque<Entry*> mQueue;
    bool mStop = false;
    std::thread mThread;
};

}  // namespace g2c
