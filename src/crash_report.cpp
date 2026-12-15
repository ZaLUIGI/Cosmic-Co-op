#include "crash_report.hpp"
#include "critical.hpp"

#include "build_info.hpp"

#include <SDL3/SDL_messagebox.h>

#include <cstdio>
#include <cstring>
#include <ctime>
#include <deque>
#include <fstream>
#include <mutex>
#include <sstream>
#include <string>

#ifdef _WIN32
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <dbghelp.h>
#include <dxgi.h>
#include <intrin.h>
#endif

namespace g2c {

namespace {

constexpr std::size_t kLogLines = 200;

std::mutex gLock;  // the log ring, the game-state hook, the graphics line
std::deque<std::string> gLog;
std::function<std::string()> gGameState;
std::string gGraphics = "not started";
std::filesystem::path gFallbackDir;

std::filesystem::path exeFolder() {
#ifdef _WIN32
    wchar_t path[MAX_PATH] = {};
    GetModuleFileNameW(nullptr, path, MAX_PATH);
    return std::filesystem::path(path).parent_path();
#else
    std::error_code ec;
    return std::filesystem::current_path(ec);
#endif
}

// A new folder for one crash: <exe folder>/crash_reports/crash_YYYYMMDD_HHMMSS (the old crash folder
// when the exe's can't be written).
std::filesystem::path newReportFolder() {
    const std::time_t now = std::time(nullptr);
    std::tm tm{};
#ifdef _WIN32
    localtime_s(&tm, &now);
#else
    localtime_r(&now, &tm);
#endif
    char stem[64];
    std::strftime(stem, sizeof stem, "crash_%Y%m%d_%H%M%S", &tm);
    for (const std::filesystem::path& base : {exeFolder() / "crash_reports", gFallbackDir}) {
        if (base.empty()) continue;
        std::error_code ec;
        std::filesystem::path dir = base / stem;
        for (int k = 2; std::filesystem::exists(dir, ec) && k < 100; k++) dir = base / (std::string(stem) + "_" + std::to_string(k));
        if (std::filesystem::create_directories(dir, ec) || std::filesystem::is_directory(dir, ec)) return dir;
    }
    return {};
}

std::string hardware() {
    std::ostringstream o;
#ifdef _WIN32
    // CPU: its brand string (CPUID 0x80000002..4)
    int regs[4] = {};
    char brand[49] = {};
    __cpuid(regs, 0x80000000);
    if (static_cast<unsigned>(regs[0]) >= 0x80000004u)
        for (int i = 0; i < 3; i++) __cpuid(reinterpret_cast<int*>(brand + 16 * i), 0x80000002 + i);
    SYSTEM_INFO si{};
    GetNativeSystemInfo(&si);
    MEMORYSTATUSEX mem{};
    mem.dwLength = sizeof mem;
    GlobalMemoryStatusEx(&mem);
    const char* b = brand;
    while (*b == ' ') b++;
    o << "CPU: " << (*b ? b : "unknown") << " (" << si.dwNumberOfProcessors << " threads), RAM " << (mem.ullTotalPhys >> 20) << " MB\n";
    // Its maker (CPUID 0: "AuthenticAMD", "GenuineIntel") and the instruction sets it has. The game
    // itself needs none past plain 64-bit; the list is for telling machines apart in a report.
    char vendor[13] = {};
    __cpuid(regs, 0);
    const int top = regs[0];
    std::memcpy(vendor, &regs[1], 4), std::memcpy(vendor + 4, &regs[3], 4), std::memcpy(vendor + 8, &regs[2], 4);
    int f1[4] = {}, f7[4] = {};
    if (top >= 1) __cpuid(f1, 1);
    if (top >= 7) __cpuidex(f7, 7, 0);
    o << "CPU maker: " << vendor << ", family " << (((f1[0] >> 8) & 0xF) + ((f1[0] >> 20) & 0xFF)) << " model " << (((f1[0] >> 4) & 0xF) | ((f1[0] >> 12) & 0xF0)) << "; has:"
      << (f1[2] & (1 << 19) ? " SSE4.1" : "") << (f1[2] & (1 << 20) ? " SSE4.2" : "") << (f1[2] & (1 << 23) ? " POPCNT" : "") << (f1[2] & (1 << 28) ? " AVX" : "")
      << (f1[2] & (1 << 12) ? " FMA" : "") << (f7[1] & (1 << 5) ? " AVX2" : "") << (f7[1] & (1 << 3) ? " BMI1" : "") << (f7[1] & (1 << 8) ? " BMI2" : "") << "\n";
    // Windows: its real version (RtlGetVersion: GetVersionEx answers with the manifest's)
    OSVERSIONINFOW v{};
    v.dwOSVersionInfoSize = sizeof v;
    using RtlGetVersionFn = LONG(WINAPI*)(OSVERSIONINFOW*);
    if (auto fn = reinterpret_cast<RtlGetVersionFn>(GetProcAddress(GetModuleHandleW(L"ntdll.dll"), "RtlGetVersion"))) fn(&v);
    // (Windows 11 still says 10.0: its builds start at 22000)
    o << "OS: Windows " << (v.dwMajorVersion == 10 && v.dwBuildNumber >= 22000 ? std::string("11") : std::to_string(v.dwMajorVersion)) << " (" << v.dwMajorVersion << "."
      << v.dwMinorVersion << " build " << v.dwBuildNumber << ")\n";
    // GPUs: every adapter, with its driver's version (DXGI)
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
            o << "GPU " << i << ": " << name << (d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE ? " (software)" : "") << ", driver " << version << ", "
              << (d.DedicatedVideoMemory >> 20) << " MB\n";
            a->Release();
        }
        factory->Release();
    }
#else
    o << "OS: not Windows\n";
#endif
    return o.str();
}

std::string header(const std::string& title) {
    std::ostringstream o;
    o << "Galaxy2Coop crash report\n" << title << "\n\nBuild: " << G2C_BUILD_LABEL << "\n" << hardware();
    std::unique_lock<std::mutex> g(gLock, std::try_to_lock);  // (a crash while the lock is held: without it)
    o << "Graphics: " << (g.owns_lock() ? gGraphics : std::string("unknown")) << "\n";
    std::string state = "unknown (the log was being written)";
    if (g.owns_lock() && gGameState) {
        try {
            state = gGameState();
        } catch (...) {
            state = "unknown";
        }
    }
    o << "\nGame:\n" << state << "\n";
    return o.str();
}

std::string logTail() {
    std::ostringstream o;
    std::unique_lock<std::mutex> g(gLock, std::try_to_lock);
    if (!g.owns_lock()) return "\nLog: unavailable (it was being written)\n";
    o << "\nLast " << gLog.size() << " log lines:\n";
    for (const std::string& l : gLog) o << l << "\n";
    return o.str();
}

#ifdef _WIN32
LONG volatile gEntered = 0;

// The module an address is in, and its offset there.
void describe(DWORD64 addr, char* out, std::size_t room) {
    HMODULE mod = nullptr;
    if (GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, reinterpret_cast<LPCSTR>(addr), &mod) && mod) {
        char path[MAX_PATH] = {};
        GetModuleFileNameA(mod, path, MAX_PATH);
        const char* name = path;
        for (const char* p = path; *p; p++)
            if (*p == '\\' || *p == '/') name = p + 1;
        std::snprintf(out, room, "%s+0x%llX", name, static_cast<unsigned long long>(addr - reinterpret_cast<DWORD64>(mod)));
    } else {
        std::snprintf(out, room, "0x%llX", static_cast<unsigned long long>(addr));
    }
}

LONG WINAPI onCrash(EXCEPTION_POINTERS* ep) {
    if (InterlockedExchange(&gEntered, 1) != 0) return EXCEPTION_CONTINUE_SEARCH;  // one report
    const std::filesystem::path dir = newReportFolder();
    const EXCEPTION_RECORD* er = ep->ExceptionRecord;
    char where[MAX_PATH + 32];
    describe(reinterpret_cast<DWORD64>(er->ExceptionAddress), where, sizeof where);
    char head[512];
    std::snprintf(head, sizeof head, "Cosmic Co-op crashed: exception 0x%08lX at %s, thread %lu", er->ExceptionCode, where, GetCurrentThreadId());
    if (er->ExceptionCode == EXCEPTION_ACCESS_VIOLATION && er->NumberParameters >= 2)
        std::snprintf(head + std::strlen(head), sizeof head - std::strlen(head), " (%s 0x%llX)", er->ExceptionInformation[0] == 0 ? "reading" : er->ExceptionInformation[0] == 1 ? "writing" : "executing",
                      static_cast<unsigned long long>(er->ExceptionInformation[1]));
    logCritical("a crash", head);  // (stderr, and log.txt at once: the report below may not get written)
    std::ostringstream stack;
    stack << "\nNative stack (module+offset; tools/symbolize_crash.py names them):\n";
    // the crashing thread's stack, from the exception's context
    CONTEXT ctx = *ep->ContextRecord;
    STACKFRAME64 sf{};
    sf.AddrPC.Offset = ctx.Rip, sf.AddrPC.Mode = AddrModeFlat;
    sf.AddrFrame.Offset = ctx.Rbp, sf.AddrFrame.Mode = AddrModeFlat;
    sf.AddrStack.Offset = ctx.Rsp, sf.AddrStack.Mode = AddrModeFlat;
    HANDLE proc = GetCurrentProcess(), thread = GetCurrentThread();
    SymInitialize(proc, nullptr, TRUE);
    for (int i = 0; i < 48 && StackWalk64(IMAGE_FILE_MACHINE_AMD64, proc, thread, &sf, &ctx, nullptr, SymFunctionTableAccess64, SymGetModuleBase64, nullptr); i++) {
        if (!sf.AddrPC.Offset) break;
        describe(sf.AddrPC.Offset, where, sizeof where);
        char line[MAX_PATH + 48];
        std::snprintf(line, sizeof line, "  %2d  %s\n", i, where);
        stack << line;
    }
    if (dir.empty()) return EXCEPTION_CONTINUE_SEARCH;
    {
        std::ofstream f(dir / "report.txt");
        f << header(head) << stack.str() << logTail();
    }
    HANDLE h = CreateFileW((dir / "crash.dmp").c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (h != INVALID_HANDLE_VALUE) {
        MINIDUMP_EXCEPTION_INFORMATION mei{GetCurrentThreadId(), ep, FALSE};
        MiniDumpWriteDump(proc, GetCurrentProcessId(), h, static_cast<MINIDUMP_TYPE>(MiniDumpWithThreadInfo | MiniDumpWithIndirectlyReferencedMemory), &mei, nullptr, nullptr);
        CloseHandle(h);
    }
    std::fprintf(stderr, "crash report: %ls\n", (dir / "report.txt").c_str());
    std::fflush(stderr);
    // (not through SDL: the crash may be inside it)
    const std::wstring msg = L"Cosmic Co-op crashed. A report was saved here:\n\n" + dir.wstring() +
                             L"\n\nPlease send this folder (report.txt and crash.dmp) to the developers.";
    MessageBoxW(nullptr, msg.c_str(), L"Cosmic Co-op crashed", MB_OK | MB_ICONERROR | MB_TOPMOST);
    return EXCEPTION_CONTINUE_SEARCH;
}
#endif

}  // namespace

void installCrashReport(const std::filesystem::path& dir) {
    gFallbackDir = dir;
#ifdef _WIN32
    SetUnhandledExceptionFilter(onCrash);
#endif
}

void setCrashGameState(std::function<std::string()> describe) {
    std::lock_guard<std::mutex> g(gLock);
    gGameState = std::move(describe);
}

void setCrashGraphics(const std::string& backend, int width, int height) {
    std::lock_guard<std::mutex> g(gLock);
    gGraphics = backend + ", window " + std::to_string(width) + "x" + std::to_string(height);
}

void crashLogLine(const std::string& line, bool noWait) {
    std::unique_lock<std::mutex> g(gLock, std::defer_lock);
    if (noWait) {
        if (!g.try_lock()) return;
    } else {
        g.lock();
    }
    gLog.push_back(line);
    while (gLog.size() > kLogLines) gLog.pop_front();
}

std::filesystem::path writeCrashReport(const std::string& title, const std::string& details) {
    const std::filesystem::path dir = newReportFolder();
    if (dir.empty()) return {};
    const std::filesystem::path report = dir / "report.txt";
    std::ofstream f(report);
    f << header(title) << "\n" << details << "\n" << logTail();
    return f ? report : std::filesystem::path{};
}

void showCrashReportMessage(const std::string& title, const std::filesystem::path& report) {
    const std::string msg = title + "\n\nA report was saved here:\n\n" + report.parent_path().string() +
                            "\n\nPlease send this folder to the developers.";
    SDL_ShowSimpleMessageBox(SDL_MESSAGEBOX_ERROR, "Cosmic Co-op stopped", msg.c_str(), nullptr);
}

const char* buildLabel() { return G2C_BUILD_LABEL; }
std::string systemInfo() { return hardware(); }
const char* buildHash() { return G2C_BUILD_HASH; }

}  // namespace g2c
