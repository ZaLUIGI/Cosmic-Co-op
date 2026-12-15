#include "sampler.hpp"
#include "critical.hpp"

#include <cstdio>
#include <cstring>

#ifdef _WIN32
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#endif

namespace g2c {

GuestSampler::~GuestSampler() {
    mStop = true;
    if (mWorker.joinable()) mWorker.join();
#ifdef _WIN32
    if (mThread) CloseHandle(mThread);
#endif
}

void GuestSampler::start() {
#ifdef _WIN32
    if (mWorker.joinable()) return;
    HANDLE h = nullptr;
    if (!DuplicateHandle(GetCurrentProcess(), GetCurrentThread(), GetCurrentProcess(), &h,
                         THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, FALSE, 0)) {
        return;
    }
    mThread = h;
    mWorker = std::thread([this] { guarded("the sampler thread", [this] { run(); }); });
#endif
}

void GuestSampler::run() {
#ifdef _WIN32
    HANDLE timer = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
    std::vector<Sample> batch;
    batch.reserve(64);
    // The caller: the first of the top stack slots that is a return address into the executable (a
    // call right before it). Functions that save registers first (memcpy) have those on top.
    const auto exeBase = reinterpret_cast<std::uint64_t>(GetModuleHandleW(nullptr));
    const auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS*>(exeBase + reinterpret_cast<const IMAGE_DOS_HEADER*>(exeBase)->e_lfanew);
    const std::uint64_t exeEnd = exeBase + nt->OptionalHeader.SizeOfImage;
    const auto returnAddress = [exeBase, exeEnd](std::uint64_t a) {
        if (a < exeBase + 4096 || a >= exeEnd) return false;
        const auto* p = reinterpret_cast<const unsigned char*>(a);
        return p[-5] == 0xE8 || (p[-6] == 0xFF && p[-5] == 0x15) || (p[-2] == 0xFF && (p[-1] & 0x38) == 0x10) ||
               (p[-3] == 0xFF && (p[-2] & 0x38) == 0x10);  // call rel32, call [rip+x], call reg / [reg+x]
    };
    std::uint64_t stack[16];
    while (!mStop) {
        if (timer) {
            LARGE_INTEGER due{};
            due.QuadPart = -10000;  // 1 ms
            SetWaitableTimer(timer, &due, 0, nullptr, nullptr, FALSE);
            WaitForSingleObject(timer, 100);
        } else {
            Sleep(1);
        }
        // Nothing is allocated while the guest thread is stopped: it may hold the heap's lock.
        if (SuspendThread(static_cast<HANDLE>(mThread)) == static_cast<DWORD>(-1)) continue;
        CONTEXT ctx{};
        ctx.ContextFlags = CONTEXT_CONTROL;
        const bool got = GetThreadContext(static_cast<HANDLE>(mThread), &ctx) != 0;
        if (got) std::memcpy(stack, reinterpret_cast<const void*>(ctx.Rsp), sizeof(stack));  // its stack, in this process
        ResumeThread(static_cast<HANDLE>(mThread));
        std::uint64_t top = 0;
        for (std::size_t i = 0; got && i < 16 && !top; i++) top = returnAddress(stack[i]) ? stack[i] : 0;
        if (got) batch.push_back({ctx.Rip, top});
        if (batch.size() >= 64) {
            std::lock_guard<std::mutex> g(mLock);
            mSamples.insert(mSamples.end(), batch.begin(), batch.end());
            batch.clear();
        }
    }
    if (timer) CloseHandle(timer);
#endif
}

std::vector<GuestSampler::Sample> GuestSampler::take() {
    std::lock_guard<std::mutex> g(mLock);
    std::vector<Sample> out;
    out.swap(mSamples);
    return out;
}

std::string GuestSampler::callerKey(const Sample& s) {
#ifdef _WIN32
    static const auto exe = reinterpret_cast<std::uint64_t>(GetModuleHandleW(nullptr));
    HMODULE a = nullptr, b = nullptr;
    const DWORD flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if (!GetModuleHandleExW(flags, reinterpret_cast<LPCWSTR>(s.ip), &a) || reinterpret_cast<std::uint64_t>(a) != exe ||
        !GetModuleHandleExW(flags, reinterpret_cast<LPCWSTR>(s.top), &b) || reinterpret_cast<std::uint64_t>(b) != exe) {
        return {};
    }
    char buf[64];
    std::snprintf(buf, sizeof(buf), "C\t+0x%llX\t+0x%llX", static_cast<unsigned long long>((s.ip - exe) & ~0xFull),
                  static_cast<unsigned long long>((s.top - exe) & ~0xFull));
    return buf;
#else
    (void)s;
    return {};
#endif
}

std::string GuestSampler::nativeKey(std::uint64_t ip) {
#ifdef _WIN32
    static const auto exe = reinterpret_cast<std::uint64_t>(GetModuleHandleW(nullptr));
    HMODULE m = nullptr;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            reinterpret_cast<LPCWSTR>(ip), &m) || !m) {
        return "?\t?";
    }
    char buf[MAX_PATH];
    if (reinterpret_cast<std::uint64_t>(m) == exe) {
        std::snprintf(buf, sizeof(buf), "N\t+0x%llX", static_cast<unsigned long long>((ip - exe) & ~0xFull));
        return buf;
    }
    const DWORD n = GetModuleFileNameA(m, buf, sizeof(buf));
    std::string name(buf, n);
    const std::size_t slash = name.find_last_of("\\/");
    return "M\t" + (slash == std::string::npos ? name : name.substr(slash + 1));
#else
    (void)ip;
    return "?\t?";
#endif
}

}  // namespace g2c
