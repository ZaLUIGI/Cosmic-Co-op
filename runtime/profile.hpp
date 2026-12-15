#pragma once

// Low-overhead profiler: scoped timers accumulate CPU ticks into named buckets (nested buckets
// are counted in both). The buckets are printed by the headless runner, and Machine can sample
// them once per VI frame for the benchmark report (average and worst frames).
//
// Timers that would run for every draw (FineScope) only run with G2C_PROF_FINE=1: tens of
// thousands of them per frame cost more than a millisecond.

#include <chrono>
#include <cstdint>
#include <cstdlib>

#if defined(_M_X64) || defined(__x86_64__)
#if defined(_MSC_VER)
#include <intrin.h>
#else
#include <x86intrin.h>
#endif
#define G2C_PROF_TSC 1
#endif

namespace g2c::prof {

enum Bucket { CpuRun, GxConsume, GxDraw, GxTexture, GpuFlush, EfbCopy, GxDecode, GxXform, GxAssemble, GxState, GpuWait, GxWorker, GxWait,
              WaitSliceCap, WaitSync, WaitFrames, GxVtxCache, Count };
inline const char* kNames[Count] = {"cpu run (JIT)", "GX FIFO parse (incl. draws)", "renderer draw (CPU side)", "texture hash/decode",
                                     "GPU flush/submit/readback", "EFB copy", "vertex decode", "XF transform", "clip+emit", "draw state/uniforms",
                                     "waiting for the GPU", "GX worker thread (busy)", "guest waiting for the GX worker",
                                     // parts of the one above: the guest too far ahead of the GX parser; the guest waiting
                                     // for all GX work (PE/CP reads, idle loop, EFB access); the GX parser (or the guest, when
                                     // parsing is synchronous) waiting at a picture for the render thread, two pictures behind
                                     "  guest: too far ahead of the parser", "  guest: GX sync (PE/CP read, idle, EFB)",
                                     "  parser: render thread two pictures behind", "vertex cache keys and checks"};
// Each bucket has its own cache line: the guest thread and the GX worker update different buckets
// all the time, and a shared line would bounce between their cores.
struct alignas(64) Ticks {
    std::uint64_t v = 0;
};
inline Ticks gTicks[Count] = {};
inline std::uint64_t& ticks(Bucket b) { return gTicks[b].v; }
inline const bool gFine = std::getenv("G2C_PROF_FINE") != nullptr;

inline std::uint64_t now() {
#ifdef G2C_PROF_TSC
    return __rdtsc();
#else
    return static_cast<std::uint64_t>(std::chrono::steady_clock::now().time_since_epoch().count());
#endif
}

// Seconds per tick, calibrated against the steady clock since program start.
inline const std::chrono::steady_clock::time_point gStartClock = std::chrono::steady_clock::now();
inline const std::uint64_t gStartTick = now();
inline double secondsPerTick() {
    const double secs = std::chrono::duration<double>(std::chrono::steady_clock::now() - gStartClock).count();
    const std::uint64_t ticks = now() - gStartTick;
    return ticks ? secs / static_cast<double>(ticks) : 0.0;
}

struct Scope {
    explicit Scope(Bucket b) : bucket(b), start(now()) {}
    ~Scope() { ticks(bucket) += now() - start; }
    Bucket bucket;
    std::uint64_t start;
};

// A timer in a per-draw path: only runs with G2C_PROF_FINE=1.
struct FineScope {
    explicit FineScope(Bucket b) : bucket(b), start(gFine ? now() : 0) {}
    ~FineScope() {
        if (gFine) ticks(bucket) += now() - start;
    }
    Bucket bucket;
    std::uint64_t start;
};

// One VI frame of the benchmark, in ticks.
struct FrameSample {
    std::uint64_t vi, wall, cpu, gx, gpuWait, worker, wait, texture;
};

}  // namespace g2c::prof
