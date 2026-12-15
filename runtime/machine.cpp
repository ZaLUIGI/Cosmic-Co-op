#include "machine.hpp"

#include <chrono>
#include "coop_net.hpp"
#include "profile.hpp"
#include "gx/gpu_renderer.hpp"
#include "gx/soft_renderer.hpp"
#include "gx/worker.hpp"
#include "hle/disc_patch.hpp"
#include "mods.hpp"
#include "ppc/jit.hpp"
#include "sampler.hpp"

#include "png.hpp"

#include <SDL3/SDL_init.h>
#include <SDL3/SDL_timer.h>

#include <cctype>
#include <cstdio>
#include <fstream>
#include <algorithm>
#include <bit>
#include <map>
#include <memory>
#include <cstdlib>
#include <cstring>

namespace fs = std::filesystem;

namespace g2c {

// The end of MEM2 (cached address)
constexpr u32 kMem2End = 0x90000000u + WiiMemory::MEM2_SIZE;

// Which way a sideways stick turns the Fluzzard (sign of the reported acc.x).
constexpr f32 kGlideTurnSign = 1.0f;

namespace {

constexpr u64 kSlice = 20000;  // instructions between hardware ticks

}  // namespace

std::string guest_string(WiiMemory& mem, u32 addr, std::size_t max) {
    std::string s;
    for (std::size_t i = 0; i < max && mem.isMapped(addr + static_cast<u32>(i)); i++) {
        const char ch = static_cast<char>(mem.read8(addr + static_cast<u32>(i)));
        if (ch == 0) {
            break;
        }
        s.push_back(ch);
    }
    return s;
}

std::string guest_format(CpuContext& c, u32 fmtReg) {
    const std::string fmt = guest_string(c.mem, c.gpr[fmtReg], 4096);
    std::string out;
    u32 gi = fmtReg + 1;  // next integer vararg register
    u32 fi = 1;           // next float vararg register
    auto nextInt = [&]() -> u32 { return gi <= 10 ? c.gpr[gi++] : 0u; };
    auto nextF = [&]() -> f64 { return fi <= 8 ? c.fpr[fi++].ps0 : 0.0; };
    for (std::size_t i = 0; i < fmt.size(); i++) {
        if (fmt[i] != '%') {
            out.push_back(fmt[i]);
            continue;
        }
        std::size_t j = i + 1;
        std::string spec = "%";
        while (j < fmt.size() && std::strchr("-+ #0123456789.*", fmt[j])) {
            spec.push_back(fmt[j] == '*' ? '*' : fmt[j]);
            j++;
        }
        while (j < fmt.size() && std::strchr("hlLqjzt", fmt[j])) {
            j++;  // length modifiers: guest ints are 32-bit
        }
        if (j >= fmt.size()) {
            break;
        }
        const char conv = fmt[j];
        char buf[512];
        buf[0] = 0;
        if (spec.find('*') != std::string::npos) {
            spec.erase(spec.find('*'), 1);
            nextInt();
        }
        switch (conv) {
        case '%': std::snprintf(buf, sizeof(buf), "%%"); break;
        case 'd': case 'i': std::snprintf(buf, sizeof(buf), (spec + "d").c_str(), static_cast<s32>(nextInt())); break;
        case 'u': case 'x': case 'X': case 'o': std::snprintf(buf, sizeof(buf), (spec + conv).c_str(), nextInt()); break;
        case 'c': std::snprintf(buf, sizeof(buf), (spec + "c").c_str(), static_cast<int>(nextInt() & 0xFF)); break;
        case 'p': std::snprintf(buf, sizeof(buf), "0x%08X", nextInt()); break;
        case 's': std::snprintf(buf, sizeof(buf), (spec + "s").c_str(), guest_string(c.mem, nextInt(), 400).c_str()); break;
        case 'f': case 'F': case 'e': case 'E': case 'g': case 'G': std::snprintf(buf, sizeof(buf), (spec + conv).c_str(), nextF()); break;
        default: buf[0] = conv; buf[1] = 0; break;
        }
        out += buf;
        i = j;
    }
    while (!out.empty() && (out.back() == '\n' || out.back() == '\r')) {
        out.pop_back();
    }
    return out;
}

// The GX thread feeds the worker and renderer, which are destroyed before mMmio: stop it first.
Machine::~Machine() {
    mMmio.stopGxThread();
    // The audio stream (and its device thread, which calls back into this Machine) goes with it:
    // left open, the device thread kept calling the stream's callback after the Machine was freed
    // (a crash when a copy of the game was closed or restarted).
    if (mAudioStream) {
        SDL_SetAudioStreamGetCallback(mAudioStream, nullptr, nullptr);
        SDL_DestroyAudioStream(mAudioStream);
        mAudioStream = nullptr;
    }
    if (mAudioWav) std::fclose(mAudioWav), mAudioWav = nullptr;
}

Machine::Machine() : mMem(std::make_unique<WiiMemory>()) {
    mCpu = std::make_unique<CpuContext>(*mMem);
    mInterp = std::make_unique<Interpreter>(*mCpu);
    mInterp->setExternalInterruptLine([this] { return mMmio.externalInterruptPending(); });
    // Phase 5 JIT (x86-64), on by default; G2C_JIT=0 runs the pure interpreter.
    {
        const char* j = std::getenv("G2C_JIT");
        mInterp->enableJit(!(j && std::string(j) == "0"));
    }
    // The JIT's stores to the gather pipe skip the MMIO call (G2C_JIT_GATHER=0: every one calls it).
    if (const char* gp = std::getenv("G2C_JIT_GATHER"); !(gp && std::string(gp) == "0")) mCpu->gatherFast = &mMmio.gatherFast();
    mPerfOn = std::getenv("G2C_GUI_STATS") != nullptr;
    mInterp->enableStats(mPerfOn);
    mMem->setMmio(&mMmio);
    mMmio.mem = mMem.get();
    mMmio.clock = &mCpu->insns;
    // GX backend: SDL3 GPU by default, falling back to software; G2C_RENDERER=soft forces the
    // software reference renderer.
    const char* want = std::getenv("G2C_RENDERER");
    if (!want || std::string(want) != "soft") {
        std::string err;
        mRenderer = GpuRenderer::create(*mMem, err);
        if (!mRenderer) log("[gx] GPU renderer unavailable (" + err + "), using the software renderer");
    }
    if (!mRenderer) mRenderer = std::make_unique<SoftRenderer>(*mMem);
    log(std::string("[gx] renderer: ") + mRenderer->name());
    mRenderer->log = [this](const std::string& s) { log(s); };
    if (auto* gpu = dynamic_cast<GpuRenderer*>(mRenderer.get())) gpu->logStartupInfo();
    mMmio.gx().renderer = mRenderer.get();
    // Rendering runs on its own thread unless disabled, or a mode needs results in guest memory.
    {
        const char* t = std::getenv("G2C_GX_THREAD");
        const bool off = (t && std::string(t) == "0") || std::getenv("G2C_EFB_COPY_RAM") || !dynamic_cast<GpuRenderer*>(mRenderer.get());
        if (!off) {
            mGxWorker = std::make_unique<GxWorker>(*mRenderer);
            mMmio.gx().renderer = mGxWorker.get();
            mMmio.gx().sink = mGxWorker.get();
            // Parsing gets its own thread too (G2C_GX_ASYNC=0 keeps it on the guest thread). Frame
            // dumps keep it synchronous so their frames stay comparable between runs, unless
            // G2C_GX_ASYNC=1 asks for it anyway (benchmarks).
            const char* a = std::getenv("G2C_GX_ASYNC");
            const bool async = a ? std::string(a) != "0" : std::getenv("G2C_DUMP_FRAMES") == nullptr;
            if (async) mMmio.startGxThread();
        }
    }
    // G2C_PEEK_CONST=1 (testing): CPU EFB reads return far depth / black, so runs with different
    // renderers stay on the same guest timeline and their frames can be compared.
    if (std::getenv("G2C_PEEK_CONST")) {
        mMmio.efbPeek = [](u32, u32, bool z) { return z ? 0xFFFFFFu : 0u; };
    } else {
        mMmio.efbPeek = [this](u32 x, u32 y, bool z) {
            static const bool peekCheck = std::getenv("G2C_PEEK_CHECK") != nullptr;  // debugging: cached vs direct
            static const bool peekLog = std::getenv("G2C_PEEK_LOG") != nullptr;      // debugging: every depth peek with the VI
            static u32 peekLogged = 0;
            if (u32 cached = 0; mRenderer->peekCached(x, y, z, cached)) {
                if (peekCheck && z) {
                    mMmio.syncGx();
                    if (mGxWorker) mGxWorker->drain();
                    const u32 direct = mRenderer->peek(x, y, z);
                    static u64 n = 0, bad = 0;
                    n++;
                    const s64 d = static_cast<s64>(direct) - static_cast<s64>(cached);
                    if (d > 0x8000 || d < -0x8000) {
                        bad++;
                        if (bad < 200) log("[peek] vi " + std::to_string(mMmio.viFrames()) + " at " + std::to_string(x) + "," + std::to_string(y) + " cached " + std::to_string(cached) + " direct " + std::to_string(direct));
                    }
                    if (n % 600 == 0) log("[peek] " + std::to_string(bad) + " of " + std::to_string(n) + " depth reads differ");
                }
                if (peekLog && z && peekLogged++ < 6000) log("[peek] vi " + std::to_string(mMmio.viFrames()) + " " + std::to_string(x) + "," + std::to_string(y) + " cached " + std::to_string(cached));
                return cached;
            }
            mMmio.syncGx();
            if (mGxWorker) mGxWorker->drain();
            const u32 direct = mRenderer->peek(x, y, z);
            if (peekLog && z && peekLogged++ < 6000) log("[peek] vi " + std::to_string(mMmio.viFrames()) + " " + std::to_string(x) + "," + std::to_string(y) + " DIRECT " + std::to_string(direct));
            return direct;
        };
    }
    mMmio.efbPoke = [this](u32 x, u32 y, bool z, u32 v) {
        mMmio.syncGx();
        if (mGxWorker) mGxWorker->drain();
        mRenderer->poke(x, y, z, v);
    };
    // G2C_DUMP_FRAMES=<dir> [G2C_DUMP_EVERY=n]: write displayed frames as PNGs.
    // G2C_DUMP_FRAMES=<file>.mkv: every frame into ffmpeg (G2C_FFMPEG, default "ffmpeg"), scaled to
    // 1920x1080 at 60 fps of game time: a picture is written once per VI frame since the last one
    // (repeated over frames the game drew nothing new), frames of another size than the first full
    // one (loading screens) as black. G2C_AUDIO_WAV starts with it (outputAudio), so the two line up.
    if (const char* dir = std::getenv("G2C_DUMP_FRAMES")) {
        const char* every = std::getenv("G2C_DUMP_EVERY");
        const u64 n = every ? std::max<u64>(1, std::strtoull(every, nullptr, 10)) : 30;
        const std::string out = dir;
        const bool video = out.size() > 4 && out.compare(out.size() - 4, 4, ".mkv") == 0;
        mRenderer->onFrame = [this, out, n, video] {
            GxBackend& r = *mRenderer;
            std::lock_guard<std::mutex> g(r.frameLock);
            if (video) {
                static FILE* pipe = nullptr;
                static u32 pw = 0, ph = 0;
                static u64 lastVi = 0;
                static std::vector<u32> black;
                const u64 vi = mMmio.viFrames();
                if (!pipe && r.frameW >= 1000) {
                    const char* ff = std::getenv("G2C_FFMPEG");
                    const std::string cmd = std::string("\"") + (ff ? ff : "ffmpeg") + "\" -y -loglevel error -f rawvideo -pix_fmt rgba -s " +
                        std::to_string(r.frameW) + "x" + std::to_string(r.frameH) + " -r 60 -i - -vf scale=1920:1080:flags=lanczos" +
                        " -c:v libx264 -preset veryfast -crf 14 -pix_fmt yuv420p \"" + out + "\"";
                    pipe = _popen(("\"" + cmd + "\"").c_str(), "wb");  // cmd /c drops the outer quotes
                    pw = r.frameW, ph = r.frameH;
                    black.assign(static_cast<std::size_t>(pw) * ph, 0xFF000000u);
                    lastVi = vi - 1;
                    mRecordStartVi.store(vi);
                }
                if (!pipe) return;
                const bool fits = r.frameW == pw && r.frameH == ph;
                const u32* px = fits ? r.frame.data() : black.data();
                for (u64 k = std::min<u64>(vi - lastVi, 600); k > 0; k--) std::fwrite(px, 4, black.size(), pipe);
                lastVi = std::max(lastVi, vi);
                return;
            }
            if (r.frameCount % n == 0) {
                char name[64];
                std::snprintf(name, sizeof(name), "/frame_%05llu.png", static_cast<unsigned long long>(r.frameCount));
                writePng(out + name, r.frameW, r.frameH, r.frame);
            }
        };
    }
    mMmio.log = [this](const std::string& s) { log(s); };
}

void Machine::log(const std::string& line) {
    std::lock_guard<std::mutex> g(mLogLock);
    mLog.push_back(line);
    if (mLog.size() > 2000000) {
        mLog.pop_front();
    }
}

std::vector<std::string> Machine::takeLog() {
    std::lock_guard<std::mutex> g(mLogLock);
    std::vector<std::string> out(mLog.begin(), mLog.end());
    mLog.clear();
    return out;
}

bool Machine::hook(const std::string& name, HookFn fn) {
    const u32 addr = mSyms.addressOf(name);
    if (addr == 0) {
        return false;
    }
    // Several hooks may share a function: they run in the order they were added, and the first that
    // takes over (returns true) ends the chain.
    auto& chain = mHookChains[addr];
    chain.push_back(std::move(fn));
    if (chain.size() == 1) {
        mInterp->setHook(addr, chain.front());
    } else {
        auto* hooks = &chain;
        mInterp->setHook(addr, [hooks](CpuContext& c) {
            for (const HookFn& h : *hooks)
                if (h(c)) return true;
            return false;
        });
    }
    return true;
}

void Machine::sessionHook(const std::string& name, HookFn fn) {
    static const bool atBoot = std::getenv("G2C_SESSION_HOOKS_AT_BOOT") != nullptr;
    if (mSessionHooksOn || atBoot) hook(name, std::move(fn));
    else mSessionHooks.emplace_back(name, std::move(fn));
}

void Machine::hookWhile(const std::string& name, HookFn fn, std::function<bool()> wanted) {
    const u32 addr = mSyms.addressOf(name);
    if (addr) mHooksWhile.push_back({name, addr, std::move(fn), std::move(wanted)});
}

void Machine::updateHooksWhile() {
    for (std::size_t i = 0; i < mHooksWhile.size();) {
        HookWhile& h = mHooksWhile[i];
        if (mHookChains.count(h.addr)) {  // hooked otherwise too: join that chain, for good
            hook(h.name, [fn = std::move(h.fn), wanted = std::move(h.wanted)](CpuContext& c) { return wanted() && fn(c); });
            mHooksWhile.erase(mHooksWhile.begin() + static_cast<std::ptrdiff_t>(i));
            continue;
        }
        i++;
        const bool want = h.wanted();
        if (want == h.in) continue;
        h.in = want;
        if (want) {
            mInterp->setHook(h.addr, h.fn);
        } else {
            mInterp->clearHook(h.addr);
            if (Jit* j = mInterp->jit()) j->invalidateAll();  // compiled code would still call it
        }
    }
}

bool Machine::hookAfter(const std::string& name, std::function<void(CpuContext&)> after, std::function<bool()> active) {
    if (mAfters.empty()) {
        mInterp->setHook(kReturnTrampoline, [this](CpuContext& c) {
            // The newest pending return made on this stack (another guest thread's may sit above it).
            for (std::size_t i = mReturns.size(); i-- > 0;) {
                if (mReturns[i].sp != c.gpr[1]) continue;
                const PendingReturn r = mReturns[i];
                mReturns.erase(mReturns.begin() + static_cast<std::ptrdiff_t>(i));
                // The callback may tail-call another function by setting pc (LR already holds the
                // real return address).
                c.lr = r.lr, c.pc = r.lr;
                mAfters[r.after](c);
                return true;
            }
            mInterp->halt("guest returned to the hookAfter trampoline with no pending call");
            return true;
        });
    }
    const u32 index = static_cast<u32>(mAfters.size());
    mAfters.push_back(std::move(after));
    return hook(name, [this, index, active](CpuContext& c) {
        if ((!active || active()) && mReturns.size() < 4096) {  // a thread that never returns must not grow it forever
            mReturns.push_back({c.lr, c.gpr[1], index});
            c.lr = kReturnTrampoline;
        }
        return false;
    });
}

const char* gamePhaseName(GamePhase p) {
    switch (p) {
    case GamePhase::Strap: return "strap";
    case GamePhase::Intro: return "intro";
    case GamePhase::TitleReveal: return "title-reveal";
    case GamePhase::TitleWait: return "title-wait";
    case GamePhase::Title: return "title";
    case GamePhase::Decide: return "decide";
    case GamePhase::InGame: return "in-game";
    default: return "boot";
    }
}

void Machine::markReached(const std::string& name) {
    if (mReached.insert(name).second) {
        log("[boot] reached " + name + " after " + std::to_string(mCpu->insns) + " instructions");
    }
}

std::string Machine::where() const {
    return mSyms.describe(mCpu->pc) + " (lr " + mSyms.describe(mCpu->lr) + ")";
}

std::string Machine::backtrace(int maxFrames) const {
    std::string out = "  " + mSyms.describe(mCpu->pc) + "\n  " + mSyms.describe(mCpu->lr) + " (lr)\n";
    u32 sp = mCpu->gpr[1];
    for (int i = 0; i < maxFrames && mMem->isMapped(sp, 8); i++) {
        const u32 next = mMem->read32(sp);
        if (!mMem->isMapped(next, 8) || next <= sp) break;
        out += "  " + mSyms.describe(mMem->read32(next + 4)) + "\n";
        sp = next;
    }
    return out;
}

std::string Machine::threadDump() const {
    // OSThread: OSContext (gpr[0..31] @0, lr @0x84, srr0 @0x198) then state u16 @0x2C8,
    // priority @0x2D0, queue @0x2DC, linkActive.next @0x2FC. Active queue head at 0x800000DC.
    std::string out;
    const WiiMemory& m = *mMem;
    u32 t = m.isMapped(0x800000DC, 4) ? m.read32(0x800000DC) : 0;
    const u32 current = m.isMapped(0x800000E4, 4) ? m.read32(0x800000E4) : 0;
    for (int n = 0; t && n < 64 && m.isMapped(t, 0x310); n++) {
        const u16 state = m.read16(t + 0x2C8);
        const char* sname = state == 1 ? "ready" : state == 2 ? "running" : state == 4 ? "waiting" : state == 8 ? "moribund" : "?";
        char head[160];
        std::snprintf(head, sizeof(head), "thread 0x%08X %s%s prio %d queue 0x%08X" "\n", t, sname, t == current ? " (current)" : "",
                      static_cast<s32>(m.read32(t + 0x2D0)), m.read32(t + 0x2DC));
        out += head;
        out += "    pc " + mSyms.describe(m.read32(t + 0x198)) + "  lr " + mSyms.describe(m.read32(t + 0x84)) + "\n";
        u32 sp = m.read32(t + 4);
        for (int i = 0; i < 10 && m.isMapped(sp, 8); i++) {
            const u32 next = m.read32(sp);
            if (!m.isMapped(next, 8) || next <= sp) break;
            out += "      " + mSyms.describe(m.read32(next + 4)) + "\n";
            sp = next;
        }
        t = m.read32(t + 0x2FC);
    }
    return out;
}

void Machine::setupLowMemory() {
    WiiMemory& m = *mMem;
    // Disc header copy: game ID SB4E, maker 01.
    const char id[] = "SB4E01";
    m.copy_in(0x80000000, id, 6);
    m.write32(0x80000018, 0x5D1C9EA3);  // Wii disc magic
    m.write32(0x80000020, 0x0D15EA5E);  // boot magic
    m.write32(0x80000024, 0x00000001);
    m.write32(0x80000028, WiiMemory::MEM1_SIZE);
    m.write32(0x8000002C, 0x00000023);  // console type: retail Wii
    m.write32(0x800000F0, WiiMemory::MEM1_SIZE);
    m.write32(0x800000F8, 243000000);   // bus clock
    m.write32(0x800000FC, 729000000);   // CPU clock
    // MEM1/MEM2 layout as left by the system menu / IOS.
    m.write32(0x80003100, WiiMemory::MEM1_SIZE);
    m.write32(0x80003104, WiiMemory::MEM1_SIZE);
    m.write32(0x80003118, WiiMemory::MEM2_SIZE);
    m.write32(0x8000311C, WiiMemory::MEM2_SIZE);
    // MEM2 layout: on a Wii, IOS56 (the IOS SB4E01's TMD asks for) keeps the top 10 MiB of its 64
    // for itself (usable MEM2 ends at 0x93600000, the arena at 0x935E0000, then the 128 KiB IPC
    // buffer). IOS is emulated here and needs none of it, and MEM2 is a kit's 128 MiB, so the arena
    // runs up to the IPC buffer at the very top, and installMoreMemory hands the extra (74 MiB) to
    // the stages.
    m.write32(0x80003120, kMem2End);           // MEM2 end
    m.write32(0x80003124, 0x90000800);         // MEM2 arena lo
    m.write32(0x80003128, kMem2End - 0x20000);  // MEM2 arena hi
    m.write32(0x80003130, kMem2End - 0x20000);  // IPC buffer begin
    m.write32(0x80003134, kMem2End);           // IPC buffer end
    m.write32(0x80003138, 0x00000011);  // Hollywood version
    m.write32(0x80003140, 0x00380000);  // IOS version
    m.write32(0x80003144, 0x00062507);  // IOS build date
    m.write32(0x80003158, 0x0000FF16);  // GDDR vendor
    m.copy_in(0x80003180, id, 4);
    m.write32(0x80003188, 0x00380000);  // IOS the title's TMD asks for (set by the apploader)

    // The apploader copies the disc FST to the top of MEM1; arena-hi sits just below it.
    u32 arenaHi = 0x817FE000;
    std::vector<u8> fst;
    if (read_file((gameData / "sys" / "fst.bin").string(), fst) && !fst.empty()) {
        if (const char* env = std::getenv("G2C_PATCHES")) {
            std::string list = env;
            for (std::size_t i = 0; i <= list.size();) {
                std::size_t j = list.find(';', i);
                if (j == std::string::npos) j = list.size();
                if (j > i) patchRoots.push_back(list.substr(i, j - i));
                i = j + 1;
            }
        }
        for (const std::string& line : modNotes()) log(line);  // (each mod on or off, its character or what is wrong with it)
        for (const std::string& rel : addFstFiles(fst, patchRoots)) log("[boot] disc file added: " + rel);
        for (const std::string& rel : patchFst(fst, patchRoots)) log("[boot] disc override: " + rel);
        mIos->fst = fst;
        mIos->patchRoots = patchRoots;
        const u32 size = static_cast<u32>(fst.size());
        const u32 at = (0x81800000u - size - 0x2000u) & ~0x1Fu;
        m.copy_in(at, fst.data(), size);
        m.write32(0x80000038, at);
        m.write32(0x8000003C, size);
        arenaHi = at;
        log("[boot] FST " + std::to_string(size) + " bytes at 0x" + [&] { char b[16]; std::snprintf(b, 16, "%08X", at); return std::string(b); }());
    } else {
        log("[boot] warning: no sys/fst.bin; DVD file lookups will fail");
    }
    m.write32(0x80000030, 0);  // arena lo: OS uses the linker value
    m.write32(0x80000034, arenaHi);
}

// The game has the 16:9 width (812) built in beyond MR::getScreenWidth: the three safety-frame
// functions and the two frame buffer <-> screen conversions pick 608 or 812 inline, and the actor
// culling volume (ClippingJudge::calcViewingVolume, through a CameraContext helper) always uses an
// 812.0f constant, even at 4:3. For other widths they would place the HUD margins wrongly, read the
// wrong EFB pixels under the Star Pointer and cull actors still on screen at the sides. So their
// 812s are rewritten to the current width (guest thread, from the getScreenWidth hook).
void Machine::setScreenWidth(CpuContext& c, u32 width) {
    if (!mWidthSitesFound) {
        mWidthSitesFound = true;
        static const char* const kInline[] = {
            "getSafetyFrameWidth__2MRFv", "getSafetyFrameLeft__2MRFv", "getSafetyFrameRight__2MRFv",
            "convertFrameBufferPosToScreenPos__2MRFPQ29JGeometry8TVec2<f>RCQ29JGeometry8TVec2<f>",
            "convertScreenPosToFrameBufferPos__2MRFPQ29JGeometry8TVec2<f>RCQ29JGeometry8TVec2<f>"};
        for (const char* name : kInline) {
            const u32 fn = mSyms.addressOf(name);
            for (u32 a = fn; fn && a < fn + 0x100; a += 4) {
                const u32 w = mMem->read32(a);
                if (w == 0x4E800020u) break;                                    // blr
                if ((w & 0xFC1FFFFFu) == 0x3800032Cu) mWidthCode.push_back(a);  // li rD, 812
            }
        }
        // The helper loads 812.0f from .sdata2 (lfs fD, d(r2)).
        const u32 fn = mSyms.addressOf("fn_801117D0");
        for (u32 a = fn; fn && a < fn + 0x60; a += 4) {
            const u32 w = mMem->read32(a);
            if (w == 0x4E800020u) break;
            if ((w >> 26) == 48 && ((w >> 16) & 31) == 2) {
                const u32 at = c.gpr[2] + static_cast<u32>(static_cast<s32>(static_cast<s16>(w & 0xFFFF)));
                if (std::bit_cast<f32>(mMem->read32(at)) == 812.0f) mWidthClip = at;
            }
        }
        log("[widescreen] " + std::to_string(mWidthCode.size()) + " built-in screen widths, culling width " + (mWidthClip ? "found" : "not found"));
    }
    for (u32 a : mWidthCode) {
        mMem->write32(a, (mMem->read32(a) & 0xFFFF0000u) | (width & 0x7FFFu));
        if (Jit* j = mInterp->jit()) j->invalidateRange(a, 4);
    }
    if (mWidthClip) mMem->write32(mWidthClip, std::bit_cast<u32>(static_cast<f32>(width)));
    mWidthNow = width;
}

// Texture packs: every PNG under <mods folder>/textures (or G2C_TEXTURES=<dir>), in subfolders too,
// whose name starts with a texture's 16-hex-digit hash replaces that texture, at any size (an HD
// version is usually 2x or 4x). The hashes come from a texture dump: with a folder named
// textures_dump in the mods folder (or G2C_DUMP_TEXTURES=<dir>), every texture the game draws is
// written there once as <hash>_<width>x<height>.png. Packs are read when the game starts.
void Machine::loadTexturePack() {
    namespace fs = std::filesystem;
    std::vector<fs::path> dirs;
    fs::path dump;
    if (const char* e = std::getenv("G2C_TEXTURES")) dirs.push_back(e);
    if (const char* e = std::getenv("G2C_DUMP_TEXTURES")) dump = e;
    std::error_code ec;
    for (auto it = patchRoots.rbegin(); it != patchRoots.rend(); ++it) {  // a later mod's picture wins
        const fs::path& r = *it;
        if (!isModRoot(r)) continue;
        dirs.push_back(r / "textures");
        if (dump.empty() && fs::is_directory(r / "textures_dump", ec)) dump = r / "textures_dump";
    }
    auto files = std::make_shared<GxBackend::HdTextureFiles>();
    for (const fs::path& d : dirs) {
        if (!fs::is_directory(d, ec)) continue;
        for (auto it = fs::recursive_directory_iterator(d, ec); !ec && it != fs::recursive_directory_iterator(); it.increment(ec)) {
            if (!it->is_regular_file(ec)) continue;
            const fs::path& p = it->path();
            std::string ext = p.extension().string();
            for (char& ch : ext) ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
            const std::string stem = p.stem().string();
            if (ext != ".png" || stem.size() < 16) continue;
            u64 hash = 0;
            bool hex = true;
            for (int i = 0; i < 16 && hex; i++) {
                const char ch = stem[i];
                const int v = ch >= '0' && ch <= '9' ? ch - '0' : ch >= 'a' && ch <= 'f' ? ch - 'a' + 10 : ch >= 'A' && ch <= 'F' ? ch - 'A' + 10 : -1;
                if (v < 0) hex = false;
                else hash = hash << 4 | static_cast<u64>(v);
            }
            if (hex) files->try_emplace(hash, p.string());
        }
    }
    if (!dump.empty()) fs::create_directories(dump, ec);
    if (!files->empty() || !dump.empty()) {
        log("[textures] " + std::to_string(files->size()) + " texture pack picture(s)" + (dump.empty() ? "" : "; dumping textures to " + dump.string()));
        mRenderer->setHdTextures(files, dump.string());
    }
}

void Machine::installHle() {
    // Motion steering from the stick. The Rolling Ball turns remote tilt into two axes in
    // SphereAccelSensorController::clacXY (x right, y forward, about -1..1 past a dead zone): give
    // it the stick, as the game's own stick variant (SpherePadController::clacXY) does. The
    // Fluzzard reads the acceleration itself: while its flight control runs, KPADReadEx reports a
    // tilt made from the stick (see there).
    hook("clacXY__27SphereAccelSensorControllerFPfPf", [this](CpuContext& c) {
        if (!pad.tiltFromStick.load() || pad.remoteTilt.load()) return false;  // (a real remote's tilt: the game works it out)
        c.mem.write32(c.gpr[4], std::bit_cast<u32>(std::clamp(pad.stickX.load(), -1.0f, 1.0f)));
        c.mem.write32(c.gpr[5], std::bit_cast<u32>(std::clamp(pad.stickY.load(), -1.0f, 1.0f)));
        mBallVi = mMmio.viFrames();
        return true;
    });
    // Their tutorials teach holding and tilting the remote: with skipRideTutorials the game is told
    // they were seen already (the flags themselves, in the save, are left alone).
    for (const char* flag : {"isOnGameEventFlagTamakoroTutorialAtFirst__2MRFv", "isOnGameEventFlagGliBirdTutorialAtFirst__2MRFv"}) {
        hook(flag, [this](CpuContext& c) {
            if (!pad.skipRideTutorials.load()) return false;
            c.gpr[3] = 1;
            return true;
        });
    }
    hook("control__16TamakoroTutorialFv", [this](CpuContext&) {  // the ball tutorial checks the tilt
        mBallVi = mMmio.viFrames();
        return false;
    });
    hook("movement__15GliBirdTutorialFv", [this](CpuContext&) {  // the flight tutorial reads the tilt too
        mGlideVi = mMmio.viFrames();
        return false;
    });
    hook("fn_80430690", [this](CpuContext&) {
        mGlideVi = mMmio.viFrames();
        return false;  // the flight control itself runs as usual
    });
    // Widescreen. The game has a 16:9 mode of its own, chosen by the Wii's aspect setting; with it
    // MR::getScreenWidth, the virtual screen width behind both the camera's aspect and the 2D
    // layouts, is 812 instead of 608 (the height is 456). Past 16:9 that width grows to match.
    if (const char* e = std::getenv("G2C_ASPECT")) {
        float w = 0, h = 0;
        if (std::sscanf(e, "%f:%f", &w, &h) == 2 && w > 0 && h > 0) screenAspect = w / h;
        else if (std::atof(e) > 0) screenAspect = static_cast<float>(std::atof(e));
    }
    // A game started in 4:3 runs the game's own code untouched (replacing these two functions
    // changes how many instructions run, and with it the timing of everything after).
    mWide = screenAspect.load() > 1.34f ? 1 : 0;
    if (mWide) {
        hook("SCGetAspectRatio", [this](CpuContext& c) {
            c.gpr[3] = mWide ? 1u : 0u;  // SC_ASPECT_RATIO_16x9 : _4x3
            return true;
        });
        hook("getScreenWidth__2MRFv", [this](CpuContext& c) {
            // G2C_ASPECT_AT=<VI frame>:<w>:<h> (testing): switch to that shape at that VI frame.
            static const std::pair<u64, float> later = [] {
                unsigned long long vi = 0;
                float w = 0, h = 0;
                const char* e = std::getenv("G2C_ASPECT_AT");
                return e && std::sscanf(e, "%llu:%f:%f", &vi, &w, &h) == 3 && h > 0 ? std::make_pair(static_cast<u64>(vi), w / h) : std::make_pair(~0ull, 0.0f);
            }();
            if (mMmio.viFrames() >= later.first) screenAspect = later.second;
            const float a = std::clamp(screenAspect.load(), 4.0f / 3.0f, 4.0f);
            c.gpr[3] = !mWide ? 608u : static_cast<u32>(std::lround(456.0f * a));
            if (mWide && c.gpr[3] != mWidthNow) setScreenWidth(c, c.gpr[3]);
            return true;
        });
    }
    hook("OSReport", [this](CpuContext& c) {
        log("[OSReport] " + guest_format(c, 3));
        return true;
    });
    hook("OSPanic", [this](CpuContext& c) {
        const std::string file = guest_string(c.mem, c.gpr[3]);
        const std::string msg = guest_format(c, 5);
        log("[OSPanic] " + file + ":" + std::to_string(c.gpr[4]) + " " + msg);
        mInterp->halt("OSPanic: " + msg);
        return true;
    });
    hook("OSFatal", [this](CpuContext& c) {
        log("[OSFatal] " + guest_string(c.mem, c.gpr[5]));
        mInterp->halt("OSFatal");
        return true;
    });
    // The DSP is never booted: JAudio2's DSP layer runs on a native mixer (installAudio).
    for (const char* name : {"__OSInitAudioSystem", "__OSStopAudioSystem"}) {
        const std::string n = name;
        hook(n, [this, n](CpuContext&) {
            log("[hle] " + n + " skipped");
            return true;
        });
    }
    // JAudio2 talks to its DSP ucode only through DSPSendCommands2 (unnamed in the decomp's
    // symbols.txt: fn_80592D00, declared in JAudio2/dsptask.hpp). Commands are accepted and
    // dropped for now; the completion callback runs at once, as if the ucode acked instantly.
    hook("fn_80592D00", [](CpuContext& c) {
        const u32 callback = c.gpr[5];
        c.gpr[3] = 0;
        if (callback) {
            c.pc = callback;  // tail call: callback(u16 id) returns to our caller
        }
        return true;
    });

    installAudio();
    installMoreMemory();
    installAutoFile();  // before the Debug Warp, which takes over the stage change after the file select
    installDebugWarp();
    installSaveGuard();
    installFileSelectBack();
    installQol();
    loadTexturePack();
    installCharacters();

    // Wii Remotes are replaced at the WPAD/KPAD API (Phase 4 maps host gamepads/keyboard here).
    // Skipping WPADInit keeps the SDK's Bluetooth stack (BTA/HCI over /dev/usb/oh1) from starting.
    auto ret = [this](const char* name, u32 value) {
        hook(name, [value](CpuContext& c) {
            c.gpr[3] = value;
            return true;
        });
    };
    ret("WPADInit", 0);
    ret("WPADGetStatus", 3);                 // WPAD_STATE_SETUP: the library is ready
    ret("WPADStartFastSimpleSync", 0);
    ret("WPADStopSimpleSync", 0);

    // Debug: G2C_BIGALLOC=<bytes> logs JKRExpHeap allocations at least that large, with callers.
    if (const char* big = std::getenv("G2C_BIGALLOC")) {
        const u32 limit = static_cast<u32>(std::strtoul(big, nullptr, 0));
        hook("do_alloc__10JKRExpHeapFUli", [this, limit](CpuContext& c) {
            if (c.gpr[4] >= limit) {
                char b[96];
                std::snprintf(b, sizeof(b), "[alloc] heap %08X size 0x%X", c.gpr[3], c.gpr[4]);
                std::string chain;
                u32 sp = c.gpr[1];
                chain += " <- " + mSyms.describe(c.lr);
                for (int i = 0; i < 5 && mMem->isMapped(sp, 8); i++) {
                    const u32 next = mMem->read32(sp);
                    if (!mMem->isMapped(next, 8) || next <= sp) break;
                    chain += " <- " + mSyms.describe(mMem->read32(next + 4));
                    sp = next;
                }
                log(b + chain);
            }
            return false;
        });
    }
    // Debug: G2C_ALLOCHIST=<heap address> tallies bytes per allocation call chain on that heap
    // and prints the top entries when an allocation fails (memoryErrorCallback).
    if (const char* hh = std::getenv("G2C_ALLOCHIST")) {
        const u32 heap = static_cast<u32>(std::strtoul(hh, nullptr, 0));
        auto hist = std::make_shared<std::map<std::string, std::pair<u64, u64>>>();
        hook("do_alloc__10JKRExpHeapFUli", [this, heap, hist](CpuContext& c) {
            if (c.gpr[3] != heap) return false;
            std::string chain;
            u32 sp = c.gpr[1];
            for (int i = 0; i < 4 && mMem->isMapped(sp, 8); i++) {
                const u32 next = mMem->read32(sp);
                if (!mMem->isMapped(next, 8) || next <= sp) break;
                if (i) chain += " <- " + mSyms.describe(mMem->read32(next + 4));
                sp = next;
            }
            auto& e = (*hist)[chain];
            e.first += c.gpr[4];
            e.second++;
            return false;
        });
        hook("memoryErrorCallback__17HeapMemoryWatcherFPvUli", [this, hist](CpuContext&) {
            std::vector<std::pair<u64, std::string>> v;
            for (auto& [k, e] : *hist) v.push_back({e.first, k + "  (" + std::to_string(e.second) + " allocs)"});
            std::sort(v.rbegin(), v.rend());
            for (std::size_t i = 0; i < v.size() && i < 25; i++) {
                char b[32];
                std::snprintf(b, sizeof(b), "[hist] %8llu KiB ", static_cast<unsigned long long>(v[i].first / 1024));
                log(b + v[i].second);
            }
            return false;
        });
    }
    // Debug: G2C_HEAPDUMP=1 summarises the failing JKRExpHeap (used blocks grouped by the first
    // four bytes of their contents, free list totals) when an allocation fails.
    if (std::getenv("G2C_HEAPDUMP")) {
        hook("memoryErrorCallback__17HeapMemoryWatcherFPvUli", [this](CpuContext& c) {
            const WiiMemory& m = *mMem;
            const u32 heap = c.gpr[3];
            std::map<std::string, std::pair<u64, u64>> used;
            u64 usedTotal = 0, freeTotal = 0, freeMax = 0, freeCount = 0;
            for (u32 b = m.read32(heap + 0x80), n = 0; b && n < 200000 && m.isMapped(b, 16); b = m.read32(b + 0xC), n++) {
                const u32 size = m.read32(b + 4);
                usedTotal += size;
                std::string tag;
                for (int i = 0; i < 4; i++) {
                    const char ch = static_cast<char>(m.read8(b + 0x10 + i));
                    tag += (ch >= 0x20 && ch < 0x7F) ? ch : '.';
                }
                if (size < 0x10000) tag = "<64K";
                auto& e = used[tag];
                e.first += size;
                e.second++;
            }
            for (u32 b = m.read32(heap + 0x78), n = 0; b && n < 200000 && m.isMapped(b, 16); b = m.read32(b + 0xC), n++) {
                const u32 size = m.read32(b + 4);
                freeTotal += size;
                freeMax = std::max<u64>(freeMax, size);
                freeCount++;
            }
            char b[160];
            std::snprintf(b, sizeof(b), "[heap] %08X failed alloc 0x%X: used %llu KiB, free %llu KiB in %llu blocks (largest %llu KiB)", heap, c.gpr[4],
                          static_cast<unsigned long long>(usedTotal / 1024), static_cast<unsigned long long>(freeTotal / 1024),
                          static_cast<unsigned long long>(freeCount), static_cast<unsigned long long>(freeMax / 1024));
            log(b);
            std::vector<std::pair<u64, std::string>> v;
            for (auto& [k, e] : used) v.push_back({e.first, k + " x" + std::to_string(e.second)});
            std::sort(v.rbegin(), v.rend());
            for (std::size_t i = 0; i < v.size() && i < 15; i++) {
                std::snprintf(b, sizeof(b), "[heap]   %8llu KiB  ", static_cast<unsigned long long>(v[i].first / 1024));
                log(b + v[i].second);
            }
            return false;
        });
    }
    // Debug: G2C_TRACE=name1,name2 logs every call (caller and r3-r6) to those functions.
    if (const char* t = std::getenv("G2C_TRACE")) {
        std::string list = t;
        std::size_t p = 0;
        while (p <= list.size()) {
            const std::size_t q = std::min(list.find(',', p), list.size());
            const std::string n = list.substr(p, q - p);
            p = q + 1;
            if (n.empty()) {
                continue;
            }
            if (!hook(n, [this, n](CpuContext& c) {
                    char b[96];
                    std::snprintf(b, sizeof(b), " r3=%08X r4=%08X r5=%08X r6=%08X", c.gpr[3], c.gpr[4], c.gpr[5], c.gpr[6]);
                    std::string str;
                    for (int r = 3; r <= 5; r++) {  // show r3-r5 as a string when it looks like one
                        if (!c.mem.isMapped(c.gpr[r], 4)) continue;
                        const std::string g = guest_string(c.mem, c.gpr[r], 120);
                        bool printable = g.size() >= 3;
                        for (char ch : g) printable = printable && ch >= 0x20 && ch < 0x7F;
                        if (printable) str += " \"" + g + "\"";
                        else if (g.size() >= 4 && static_cast<unsigned char>(g[0]) >= 0x80) {  // a Shift-JIS name: as hex
                            str += " sjis:";
                            char h[4];
                            for (std::size_t i = 0; i < g.size() && i < 40; i++) std::snprintf(h, sizeof(h), "%02X", static_cast<unsigned char>(g[i])), str += h;
                        }
                    }
                    // G2C_TRACE_VEC=1: also show f1-f3 and three floats at r4, r5, r6.
                    static const bool vec = std::getenv("G2C_TRACE_VEC") != nullptr;
                    if (vec) {
                        char v[1024];
                        int k = std::snprintf(v, sizeof(v), " f1-3 %g %g %g", c.fpr[1].ps0, c.fpr[2].ps0, c.fpr[3].ps0);
                        for (int r = 4; r <= 6; r++) {
                            if (c.mem.isMapped(c.gpr[r], 48)) {
                                k += std::snprintf(v + k, sizeof(v) - k, " [r%d", r);
                                for (u32 i = 0; i < 12 && k < 900; i++) k += std::snprintf(v + k, sizeof(v) - k, " %g", c.mem.read_f32(c.gpr[r] + i * 4));
                                k += std::snprintf(v + k, sizeof(v) - k, "]");
                            }
                        }
                        str += v;
                    }
                    log("[trace] " + n + " from " + mSyms.describe(c.lr) + b + str);
                    return false;
                })) {
                log("[trace] unknown symbol " + n);
            }
        }
    }
    // Game phase observers for the launcher (return false: the guest code still runs).
    {
        const std::pair<const char*, GamePhase> phases[] = {
            {"exeStrapFadein__9LogoSceneFv", GamePhase::Strap},
            {"__ct__13DemoTitleAnimFPCc", GamePhase::Intro},
            {"exeLogoFadein__20TitleSequenceProductFv", GamePhase::TitleReveal},
            {"exeLogoWait__20TitleSequenceProductFv", GamePhase::TitleWait},
            {"exeLogoDisplay__20TitleSequenceProductFv", GamePhase::Title},
            {"exeDecide__20TitleSequenceProductFv", GamePhase::Decide},
            {"setInGame__12GameSequenceFv", GamePhase::InGame},
        };
        for (const auto& [name, ph] : phases) {
            const GamePhase p2 = ph;
            const std::string n = name;
            hook(n, [this, p2](CpuContext&) {
                if (phase.exchange(static_cast<int>(p2)) != static_cast<int>(p2)) {
                    log(std::string("[phase] ") + gamePhaseName(p2));
                }
                return false;
            });
        }
    }
    // Milestone observers: return false so the guest code still runs.
    for (const char* name : {"__init_hardware", "__init_user", "OSInit", "main", "VIInit", "GXInit", "DVDInit", "VIWaitForRetrace"}) {
        const std::string n = name;
        hook(n, [this, n](CpuContext&) {
            markReached(n);
            return false;
        });
    }
}

// The OS idle loop (SelectThread: "while (RunQueueBits == 0) {}" with interrupts on) only
// waits for an interrupt, so jump the clock instead of spinning. Device events and GX commands
// are handled when the slice ends, so nothing can happen before then: the jump goes to the end of
// the slice, or on to the next event when that is later and no GX commands are waiting (what the
// guest waits for, such as draw done or a token, may be among them). The decrementer still stops
// it, and an interrupt that is already pending is taken first.
void Machine::installIdleSkip() {
    const u32 fn = mSyms.addressOf("SelectThread");
    if (!fn) {
        return;
    }
    // Locate the spin: lwz r0,d(r13); cmpwi r0,0; beq -8
    u32 spin = 0;
    for (u32 a = fn; a < fn + 0x22C; a += 4) {
        const u32 w = mMem->read32(a);
        if ((w & 0xFFFF0000u) == 0x800D0000u && mMem->read32(a + 4) == 0x2C000000u && mMem->read32(a + 8) == 0x4182FFF8u) {
            spin = a;
            break;
        }
    }
    if (!spin) {
        log("[boot] idle loop not found; idle skip disabled");
        return;
    }
    const s32 disp = static_cast<s16>(mMem->read32(spin) & 0xFFFF);
    mInterp->setHook(spin, [this, disp](CpuContext& c) {
        if (!(c.msr & CpuContext::MSR_EE) || c.mem.read32(c.gpr[13] + disp) != 0) {
            return false;
        }
        mMmio.syncGx();  // what the guest waits for may still be in the GX thread's hands
        if (mMmio.externalInterruptPending()) {
            mInterp->setExternalInterrupt(true);  // otherwise only seen at the end of the slice
            return false;
        }
        const u64 sliceEnd = mSliceStart + kSlice;
        const u64 toSliceEnd = sliceEnd > c.insns ? sliceEnd - c.insns : 0;
        u64 skip = mMmio.gxPending() ? toSliceEnd : std::max(mMmio.cyclesUntilNextEvent(c.insns - mSliceStart), toSliceEnd);
        if (c.dec > 0) {
            skip = std::min<u64>(skip, static_cast<u64>(c.dec) * Interpreter::kTbDivider);
        }
        skip -= skip % Interpreter::kTbDivider;
        if (skip > Interpreter::kTbDivider) {
            const u64 ticks = skip / Interpreter::kTbDivider;
            c.insns += skip;
            c.tb += ticks;
            c.dec -= static_cast<s64>(ticks);
            mIdleSkipped += skip;
        }
        return false;
    });
}

// Wii Remote + Nunchuk on channel 0, fed from PadInput (keyboard/gamepad/mouse in the frontend).
void Machine::installInput() {
    auto ret = [this](const char* name, u32 value) {
        hook(name, [value](CpuContext& c) {
            c.gpr[3] = value;
            return true;
        });
    };
    if (const char* script = std::getenv("G2C_INPUT")) {
        // "frame:BUTTONS[@x;y][#sx;sy],..." with BUTTONS from A B 1 2 + - H Z C U D L R and S (a shake) ("" =
        // release), an optional IR pointer position in -1..1 (KPAD pos) and an optional Nunchuk
        // stick (-1..1, y up; without one the stick comes from the frontend).
        std::string sc = script;
        std::size_t p = 0;
        while (p < sc.size()) {
            const std::size_t q = std::min(sc.find(',', p), sc.size());
            const std::string item = sc.substr(p, q - p);
            p = q + 1;
            const std::size_t colon = item.find(':');
            if (colon == std::string::npos) continue;
            u32 b = 0;
            std::string keys = item.substr(colon + 1);
            ScriptStep step{std::strtoull(item.c_str(), nullptr, 10), 0, false, 0, 0};
            if (const std::size_t hashAt = keys.find('#'); hashAt != std::string::npos) {  // "#sx;sy" stick
                step.hasStick = true;
                step.sx = static_cast<f32>(std::atof(keys.c_str() + hashAt + 1));
                const std::size_t semi = keys.find(';', hashAt);
                step.sy = semi == std::string::npos ? 0.0f : static_cast<f32>(std::atof(keys.c_str() + semi + 1));
                keys = keys.substr(0, hashAt);
            }
            if (const std::size_t at = keys.find('@'); at != std::string::npos) {  // "@x;y" pointer (-1..1)
                step.hasPointer = true;
                step.px = static_cast<f32>(std::atof(keys.c_str() + at + 1));
                const std::size_t semi = keys.find(';', at);
                step.py = semi == std::string::npos ? 0.0f : static_cast<f32>(std::atof(keys.c_str() + semi + 1));
                keys = keys.substr(0, at);
            }
            for (char ch : keys) {
                switch (ch) {
                case 'A': b |= 0x800; break;
                case 'B': b |= 0x400; break;
                case '1': b |= 0x200; break;
                case '2': b |= 0x100; break;
                case '+': b |= 0x10; break;
                case '-': b |= 0x1000; break;
                case 'H': b |= 0x8000; break;
                case 'Z': b |= 0x2000; break;
                case 'C': b |= 0x4000; break;
                case 'U': b |= 0x8; break;
                case 'D': b |= 0x4; break;
                case 'L': b |= 0x1; break;
                case 'R': b |= 0x2; break;
                case 'S': step.shake = true; break;
                default: break;
                }
            }
            step.buttons = b;
            mInputScript.push_back(step);
        }
    }
    // WPAD's per-channel control blocks are never initialised (WPADInit is skipped), so every
    // entry point that would touch them is native. Async requests complete at once by
    // tail-calling their WPADCallback(chan, WPAD_ERR_NONE).
    auto completeAsync = [](CpuContext& c, u32 cbReg) {
        const u32 cb = c.gpr[cbReg];
        if (cb) {
            c.gpr[4] = 0;      // result (r3 = chan already)
            c.pc = cb;
        } else {
            c.gpr[3] = 0;
        }
        return true;
    };
    for (const char* n : {"WPADControlSpeaker", "WPADControlDpd", "WPADControlLed"}) {
        hook(n, [completeAsync](CpuContext& c) { return completeAsync(c, 5); });
    }
    hook("WPADGetInfoAsync", [completeAsync](CpuContext& c) {
        if (c.gpr[4]) {
            c.mem.fill(c.gpr[4], 0, 24);
            c.mem.write32(c.gpr[4] + 0, 1);   // dpd on
            c.mem.write32(c.gpr[4] + 4, 1);   // speaker on
            c.mem.write32(c.gpr[4] + 8, 1);   // extension attached
            c.mem.write8(c.gpr[4] + 20, 4);   // battery: full
            c.mem.write8(c.gpr[4] + 21, 1);   // LED 1
        }
        return completeAsync(c, 5);
    });
    hook("WPADControlMotor", [this](CpuContext& c) {
        pad.rumble = c.gpr[3] == 0 && c.gpr[4] == 1;
        return true;
    });
    ret("WPADIsSpeakerEnabled", 1);
    ret("WPADCanSendStreamData", 1);
    ret("WPADSendStreamData", 0);
    ret("WPADGetSpeakerVolume", 0);
    ret("WPADIsDpdEnabled", 1);
    ret("WPADGetDpdSensitivity", 3);
    ret("WPADSetDataFormat", 0);
    ret("WPADDisconnect", 0);
    ret("WPADEnableMotor", 0);
    ret("WPADIsMotorEnabled", 1);
    ret("WPADSetAutoSamplingBuf", 0);
    // Channel 0 is connected from the start with a Nunchuk attached: the game's connect and
    // extension callbacks are queued at registration and delivered from KPADReadEx.
    auto queueOnRegister = [this](u32 result) {
        return [this, result](CpuContext& c) {
            const u32 chan = c.gpr[3], cb = c.gpr[4];
            if (chan == 0 && cb) {
                mDeferred.push_back({cb, {0, result, 0, 0}});
            }
            c.gpr[3] = 0;
            return true;
        };
    };
    hook("KPADSetConnectCallback", queueOnRegister(0));        // WPAD_ERR_NONE
    hook("WPADSetConnectCallback", queueOnRegister(0));
    hook("WPADSetExtensionCallback", queueOnRegister(1));      // WPAD_DEV_FREESTYLE
    mInterp->setHook(kTrampoline, [this](CpuContext& c) {
        if (mCallStack.empty()) {
            mInterp->halt("guest returned to the callback trampoline with no pending call");
            return true;
        }
        const auto [lr, r3] = mCallStack.back();
        mCallStack.pop_back();
        c.gpr[3] = r3;
        c.lr = lr;
        c.pc = lr;
        return true;
    });
    ret("WPADSetSamplingCallback", 0);
    ret("WPADSetSpeakerVolume", 0);
    hook("WPADRead", [](CpuContext& c) {
        if (c.gpr[4]) c.mem.fill(c.gpr[4], 0, 0x2A);
        return true;
    });

    // s32 WPADProbe(s32 chan, u32* type): channel 0 has a Wii Remote with a Nunchuk.
    hook("WPADProbe", [](CpuContext& c) {
        const s32 chan = static_cast<s32>(c.gpr[3]);
        if (chan != 0) {
            c.gpr[3] = static_cast<u32>(-1);  // WPAD_ERR_NO_CONTROLLER
            return true;
        }
        if (c.gpr[4]) c.mem.write32(c.gpr[4], 1);  // WPAD_DEV_FREESTYLE
        c.gpr[3] = 0;
        return true;
    });
    // s32 KPADReadEx(s32 chan, KPADStatus* samples, u32 length, s32* err)
    hook("KPADReadEx", [this](CpuContext& c) {
        const s32 chan = static_cast<s32>(c.gpr[3]);
        const u32 out = c.gpr[4], len = c.gpr[5], err = c.gpr[6];
        if (chan == 0) {  // a new frame's pad read: publish the aim assist targets gathered since the last
            std::lock_guard<std::mutex> g(mAimLock);
            mAimTargets.swap(mAimBuild);
            mAimBuild.clear();
        }
        if (chan != 0 || !out || len == 0) {
            if (err) c.mem.write32(err, static_cast<u32>(-1));
            c.gpr[3] = 0;
            return true;
        }
        u32 buttons = pad.buttons.load() | pad.inject.load();
        f32 px = pad.pointerX.load(), py = pad.pointerY.load();
        bool pointerValid = pad.pointerValid.load();
        bool scriptStick = false, scriptShake = false;
        f32 scriptSx = 0, scriptSy = 0;
        for (const auto& st : mInputScript) {
            if (mMmio.viFrames() >= st.frame) {
                buttons = st.buttons;
                pointerValid = st.hasPointer;
                if (st.hasPointer) px = st.px, py = st.py;
                scriptStick = st.hasStick, scriptSx = st.sx, scriptSy = st.sy, scriptShake = st.shake;
            }
        }
        f32 stickX = scriptStick ? scriptSx : pad.stickX.load(), stickY = scriptStick ? scriptSy : pad.stickY.load();
        if (const u8 hidden = pad.pauseDirectionsHidden.load()) {
            if (hidden == 2 || (buttons & 0x2)) buttons &= ~0xFu;
            if (hidden == 2 || stickX > std::fabs(stickY)) stickX = stickY = 0;
        }
        cutsceneFastForward(buttons);
        const u32 prev = mPrevButtons;
        mPrevButtons = buttons;
        WiiMemory& m = c.mem;
        m.fill(out, 0, 0xF0);
        auto f = [&](u32 off, f32 v) { m.write32(out + off, std::bit_cast<u32>(v)); };
        m.write32(out + 0x00, buttons);                 // hold
        m.write32(out + 0x04, buttons & ~prev);         // trig
        m.write32(out + 0x08, prev & ~buttons);         // release
        const bool shake = pad.shake.load() || scriptShake;
        bool realAcc = false;
        if (shake) mShakeVi = mMmio.viFrames();
        const bool standIn = pad.tiltFromStick.load() && !pad.remoteTilt.load();
        const bool gliding = standIn && mGlideVi != ~0ull && mMmio.viFrames() <= mGlideVi + 2;
        if (gliding && !shake) {
            // Flying the Fluzzard: the remote pointed at the screen and tilted. The game reads the
            // acceleration as (-acc.x, acc.z, -acc.y) (WPadAcceleration); in those axes its flight
            // control (fn_80430690) holds level at y = -0.42, dives toward 0.6 and climbs toward
            // -0.75, and turns on x; the flight tutorial wants |x| < 0.25 and |y| < 0.45 to call it
            // level, x past 0.65 to call it a turn, y > 0.05 to call it a dive.
            // Stick up dives, stick down climbs, sideways turns.
            const f32 sx = std::clamp(pad.stickX.load(), -1.0f, 1.0f), sy = std::clamp(pad.stickY.load(), -1.0f, 1.0f);
            const f32 gx = sx * kGlideTurnSign * 0.8f;
            const f32 gy = -0.42f + (sy > 0 ? sy * 1.02f : sy * 0.33f);
            const f32 gz = -std::sqrt(std::max(0.0f, 1.0f - gx * gx - gy * gy));
            f(0x0C, -gx), f(0x10, -gz), f(0x14, gy);
            f(0x18, 1.0f);
        } else if (standIn && !shake && mBallVi != ~0ull && mMmio.viFrames() <= mBallVi + 2) {
            // On the Rolling Ball: the remote held straight up ((0, -1, 0) in the game's axes, which
            // its tutorial asks for) and tilted up to 25 degrees by the stick.
            const f32 tx = std::clamp(pad.stickX.load(), -1.0f, 1.0f) * 0.436f, ty = std::clamp(pad.stickY.load(), -1.0f, 1.0f) * 0.436f;
            const f32 gx = std::sin(tx), gz = std::sin(ty), gy = -std::sqrt(std::max(0.0f, 1.0f - gx * gx - gz * gz));
            f(0x0C, -gx), f(0x10, -gz), f(0x14, gy);
            f(0x18, 1.0f);
        } else if (pad.remote.load() && !shake) {
            // A real Wii Remote: what its accelerometer reads (a shake bound to a key still goes below)
            const f32 ax = pad.accX.load(), ay = pad.accY.load(), az = pad.accZ.load();
            f(0x0C, ax), f(0x10, ay), f(0x14, az);
            f(0x18, std::sqrt(ax * ax + ay * ay + az * az));
            realAcc = true;
            f(0x54, std::sqrt(ax * ax + az * az)), f(0x58, ay);  // acc_vertical
        } else {
            f(0x0C, 0.0f), f(0x10, shake ? -3.0f : -1.0f), f(0x14, 0.0f);  // acc (remote held upright)
            f(0x18, shake ? 3.0f : 1.0f);                   // acc_value
        }
        f(0x20, px), f(0x24, py);                       // pos
        if (pad.remote.load()) {
            f(0x34, pad.horizonX.load()), f(0x38, pad.horizonY.load());
            f(0x48, pad.dist.load());
        } else {
            f(0x34, 1.0f);                              // horizon
            f(0x48, 1.0f);                              // dist
        }
        if (!realAcc) f(0x54, 0.0f), f(0x58, -1.0f);    // acc_vertical
        m.write8(out + 0x5C, 1);                        // dev_type: Nunchuk attached
        m.write8(out + 0x5D, 0);                        // wpad_err: OK
        m.write8(out + 0x5E, pointerValid ? 2 : 0);     // dpd_valid_fg: both sensor-bar points seen
        m.write8(out + 0x5F, 5);                        // data_format: FREESTYLE_ACC_DPD
        f(0x60, stickX), f(0x64, stickY);  // ex_status.fs.stick
        if (pad.remoteNunchuk.load()) {
            const f32 nx = pad.nunAccX.load(), ny = pad.nunAccY.load(), nz = pad.nunAccZ.load();
            f(0x68, nx), f(0x6C, ny), f(0x70, nz);
            f(0x74, std::sqrt(nx * nx + ny * ny + nz * nz));
        } else {
            f(0x68, 0.0f), f(0x6C, -1.0f), f(0x70, 0.0f);   // nunchuk acc
            f(0x74, 1.0f);
        }
        if (err) m.write32(err, 0);
        c.gpr[3] = 1;
        deliverDeferred(c);
        return true;
    });
}

bool Machine::deliverDeferred(CpuContext& c) {
    if (mDeferred.empty() || !mCallStack.empty()) {
        return false;
    }
    const GuestCall call = mDeferred.front();
    mDeferred.pop_front();
    mCallStack.push_back({c.lr, c.gpr[3]});
    for (int i = 0; i < 4; i++) c.gpr[3 + i] = call.args[i];
    c.lr = kTrampoline;
    c.pc = call.fn;
    return true;
}

bool Machine::boot(const fs::path& data, const fs::path& symbolMap, std::string& err) {
    gameData = data;
    if (const char* e = std::getenv("G2C_INTERP")) frameMultiple = static_cast<u32>(std::clamp(std::atoi(e), 1, 8));
    mRenderer->setFrameMultiple(frameMultiple);
    // G2C_QOL=key=value,... (testing): Settings > Gameplay choices, by their settings.ini names.
    if (const char* e = std::getenv("G2C_QOL")) {
        const std::string v = e;
        for (std::size_t p0 = 0; p0 < v.size();) {
            const std::size_t q = std::min(v.find(',', p0), v.size());
            const std::string item = v.substr(p0, q - p0);
            const std::size_t eq = item.find('=');
            for (int i = 0; eq != std::string::npos && i < kQolCount; i++) {
                if (item.compare(0, eq, kQolTable[i].key) != 0 || std::strlen(kQolTable[i].key) != eq) continue;
                const int c = qolParse(kQolTable[i], item.c_str() + eq + 1);
                if (c >= 0) qol.v[i] = c;
                std::printf("[qol] %s = %s\n", kQolTable[i].key, c >= 0 ? kQolTable[i].ids[c] : "(invalid)");
            }
            p0 = q + 1;
        }
    }
    std::vector<u8> bytes;
    if (!read_file((data / "sys" / "main.dol").string(), bytes)) {
        err = "cannot read " + (data / "sys" / "main.dol").string();
        return false;
    }
    if (!parse_dol(bytes, mDol, err)) {
        return false;
    }
    if (!mSyms.load(symbolMap.string())) {
        err = "cannot read symbol map " + symbolMap.string();
        return false;
    }
    mDataDir = symbolMap.parent_path();
    if (nandRoot.empty() && std::getenv("G2C_NAND")) {
        nandRoot = std::getenv("G2C_NAND");  // tests: isolated save folder
    }
    if (nandRoot.empty()) {
        // Per-user save location; never next to the user's game folder.
        const char* appdata = std::getenv("APPDATA");
        const char* home = std::getenv("HOME");
        nandRoot = appdata ? fs::path(appdata) / "Galaxy2Coop" / "nand"
                   : home  ? fs::path(home) / ".local" / "share" / "Galaxy2Coop" / "nand"
                           : fs::absolute(data).parent_path() / "nand";
    }
    std::error_code ec;
    if (!memoryNand) fs::create_directories(nandRoot, ec);
    mIos = std::make_unique<Ios>(*mMem, data, nandRoot);
    mIos->memNand = memoryNand;
    mIos->log = [this](const std::string& s) { log(s); };
    mIos->fileWritten = [this](const std::filesystem::path& p) {
        if (nandFileWritten) nandFileWritten(p);
    };
    if (const char* r = std::getenv("G2C_DVD_MBPS")) {
        mIos->discBytesPerSecond = std::atof(r) * 1.0e6;
    }
    mMmio.ipcExecute = [this](u32 addr) { return mIos->execute(addr); };
    load_dol(mDol, *mMem);
    setupLowMemory();
    installHle();
    installIdleSkip();
    installInput();
    CpuContext& c = *mCpu;
    c.pc = mDol.entryPoint;
    c.msr = 0x00002032;  // FP, IR, DR, RI (interrupts off until the OS enables them)
    c.gpr[1] = 0x816FFFF0;
    log("[boot] entry " + mSyms.describe(c.pc) + ", " + std::to_string(mSyms.size()) + " symbols");
    return true;
}

// JAudio2's DSP program is replaced by DspMixer. The interface stays the hardware one: the game's
// own AI code feeds audio DMA, and DSP interrupts reach its handlers through the OS as usual.
bool Machine::requestTitleFromFileList() {
    if (!fileListActive.load() || !mTitleBackReady.load()) return false;
    mTitleBackPending = true;
    return true;
}

// The game can't go from the file select back to the title, but the way there is two states of
// FileSelector (Title, then TitleEnd). This undoes TitleEnd from the selector's own per-frame
// update, and the Title state then brings the logo and music back as it did the first time. The
// objects and states involved are noted as the game passes through them.
void Machine::installFileSelectBack() {
    struct Call {
        u32 fn, a0, a1;
    };
    struct State {
        u32 selector = 0, camera = 0, titleNerve = 0, cameraNerve = 0;
        std::vector<u32> items;
        std::vector<Call> calls;
        std::size_t next = 0;
        bool running = false, keepMusic = false;
        struct Turned {
            u32 actor, rotation[3];
        };
        std::vector<Turned> turned;  // actors TitleEnd turned, and how they stood before
        u32 saved[8] = {}, lr = 0;
    };
    auto st = std::make_shared<State>();
    const u32 self = mSyms.addressOf("control__12FileSelectorFv"), setNerve = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve");
    const u32 hideIndex = mSyms.addressOf("disappearAllIndex__12FileSelectorFv"), lockSelect = mSyms.addressOf("invalidateSelectAll__12FileSelectorFv");
    const u32 killModels = mSyms.addressOf("killAllModels__14FileSelectItemFv"), killActor = mSyms.addressOf("kill__9LiveActorFv");
    if (!self || !setNerve || !hideIndex || !lockSelect || !killModels || !killActor) return;
    // LiveActor::setNerve is "lwz r3, mSpine(r3); b Spine::setNerve"; a Spine holds its nerve at +4, a queued one at +8.
    auto currentNerve = [this, setNerve](u32 actor) {
        const u32 spine = mMem->read32(actor + (mMem->read32(setNerve) & 0xFFFF));
        const u32 next = mMem->read32(spine + 8);
        return next ? next : mMem->read32(spine + 4);
    };
    auto checkReady = [this, st] {
        mTitleBackReady = st->selector && st->camera && st->titleNerve && st->cameraNerve && !st->items.empty();
    };
    hook("exeTitle__12FileSelectorFv", [st, currentNerve, checkReady](CpuContext& c) {
        st->selector = c.gpr[3], st->titleNerve = currentNerve(c.gpr[3]);
        checkReady();
        return false;
    });
    hook("goToFarPoint__26FileSelectCameraControllerFv", [st, currentNerve, checkReady](CpuContext& c) {
        st->camera = c.gpr[3], st->cameraNerve = currentNerve(c.gpr[3]);
        checkReady();
        return false;
    });
    hook("appear__14FileSelectItemFv", [st, checkReady](CpuContext& c) {
        if (std::find(st->items.begin(), st->items.end(), c.gpr[3]) == st->items.end()) st->items.push_back(c.gpr[3]);
        checkReady();
        return false;
    });
    // TitleEnd turns a list of the selector's actors once, relative to how they stand, so going back must undo it.
    hook("fn_80250A70", [this, st](CpuContext& c) {
        constexpr u32 kList = 240, kCount = 244, kRotation = 32;
        const u32 list = mMem->read32(c.gpr[3] + kList), count = mMem->read32(c.gpr[3] + kCount);
        st->turned.clear();
        for (u32 i = 0; i < count; i++) {
            const u32 actor = mMem->read32(list + i * 4);
            st->turned.push_back({actor, {mMem->read32(actor + kRotation), mMem->read32(actor + kRotation + 4), mMem->read32(actor + kRotation + 8)}});
        }
        return false;
    });
    hook("validateSelectAll__12FileSelectorFv", [this](CpuContext&) { fileListActive = true; return false; });
    hook("invalidateSelectAll__12FileSelectorFv", [this](CpuContext&) { fileListActive = false; return false; });
    hook("control__12FileSelectorFv", [=, this](CpuContext& c) {
        if (!st->running) {
            // updateBgm requests the music every frame, gated by this flag, which entering Title clears.
            constexpr u32 kMusicOn = 248;
            if (st->keepMusic && phase.load() != static_cast<int>(GamePhase::InGame)) mMem->write8(c.gpr[3] + kMusicOn, 1);
            if (!mTitleBackPending.exchange(false)) return false;
            for (const auto& t : st->turned)
                for (u32 i = 0; i < 3; i++) mMem->write32(t.actor + 32 + i * 4, t.rotation[i]);
            st->calls = {{hideIndex, st->selector, 0}, {lockSelect, st->selector, 0}};
            for (const u32 item : st->items) st->calls.push_back({killModels, item, 0}), st->calls.push_back({killActor, item, 0});
            st->calls.push_back({setNerve, st->camera, st->cameraNerve});
            st->calls.push_back({setNerve, st->selector, st->titleNerve});
            st->next = 0;
            st->running = true;
            st->keepMusic = true;
            for (int i = 0; i < 8; i++) st->saved[i] = c.gpr[3 + i];
            st->lr = c.lr;
        }
        if (st->next == st->calls.size()) {
            for (int i = 0; i < 8; i++) c.gpr[3 + i] = st->saved[i];
            c.lr = st->lr;
            st->running = false;
            return false;
        }
        const Call call = st->calls[st->next++];
        c.gpr[3] = call.a0, c.gpr[4] = call.a1;
        c.lr = self, c.pc = call.fn;
        return true;
    });
}

// The file select without the player (autoFile): the selector's own states do the work, as its
// buttons would. Once the list is up (the FileSelect state), the file's UserFile says whether it
// exists (UserFile::isCreated). An existing file is marked as the selected item (+0xB0, what
// onSelect stores) and the selector goes to DemoStartWait, the state its Start button leads to:
// the layouts go, then Demo loads the file and asks for the stage change. An empty file goes to
// Create (startCreateUserFileSequence, the state after "Would you like to create a new game
// file?" OK), and where the game would then show the icon choice (MiiSelectStart, not run), the
// icon is stored as MiiCreateWait would store the chosen one (storeSetMiiIdUserFile, which saves
// all files); when that save is done, DemoStartWait as above. A failed create (the selector goes
// back to its list) leaves the file select to the player.
void Machine::installAutoFile() {
    // FileSelector's nerves (their sInstance objects, in .sbss)
    constexpr u32 kNrvFileSelectStart = 0x807D3574u, kNrvFileSelect = 0x807D3578u, kNrvDemoStartWait = 0x807D3590u;
    constexpr u32 kNrvCreate = 0x807D35A0u, kNrvMiiSelectStart = 0x807D35A8u;
    // FileSelector: the items (a LiveActorGroup: count +0x18, array +0x1C), the selected item, the
    // UserFile array (0x10 each); FileSelectItem: its file number (1..3)
    constexpr u32 kItems = 0x98, kSelected = 0xB0, kUserFiles = 0xC4, kItemFile = 0x144;
    constexpr u32 kIcon = 0x80002300u;  // free low memory (after the save guard's record): a FileSelectIconID
    const u32 self = mSyms.addressOf("control__12FileSelectorFv"), setNerve = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve");
    const u32 isCreated = mSyms.addressOf("isCreated__8UserFileCFv"), invalidate = mSyms.addressOf("invalidateSelectAll__12FileSelectorFv");
    const u32 storeIcon = mSyms.addressOf("storeSetMiiIdUserFile__12FileSelectorFlRC16FileSelectIconID");
    const u32 saveActive = mSyms.addressOf("isActiveSaveDataHandleSequence__20GameSequenceFunctionFv");
    if (!self || !setNerve || !isCreated || !invalidate || !storeIcon || !saveActive) return;
    enum class Step { Wait, Decide, Creating, IconSaving, IconPoll, Starting };
    struct State {
        Step step = Step::Wait;
        int frames = 0;
        bool sceneAwaited = false;
        GuestChain chain;
    };
    auto st = std::make_shared<State>();
    auto currentNerve = [this, setNerve](u32 actor) {
        const u32 spine = mMem->read32(actor + (mMem->read32(setNerve) & 0xFFFF));
        const u32 next = mMem->read32(spine + 8);
        return next ? next : mMem->read32(spine + 4);
    };
    // A joined player (Shared Campaign) starts in the host's stage: the Debug Warp redirects the
    // stage change after the file select (the Starship while the host is in no stage).
    auto followHost = [this] {
        if (!autoFileFollowHost.load() || !coopNet || !coopNet->active() || coopNet->hosting() || !coopNet->rules().sharedCampaign) return;
        const CoopPlayerInfo& h = coopNet->remotes()[0].info;
        if (h.present && !h.galaxy.empty() && h.galaxy != "FileSelect" && h.galaxy != "MarioFaceShipGalaxy") {
            requestWarp(h.galaxy, h.scenario > 0 ? h.scenario : 1);
            log("[autofile] joining: straight to the host's stage, " + h.galaxy + " #" + std::to_string(h.scenario));
        } else {
            requestWarp("Starship", -1);
            log(std::string("[autofile] joining: to the Starship (the host is ") + (h.galaxy.empty() ? "in no stage yet)" : "on the Starship)"));
        }
    };
    hook("control__12FileSelectorFv", [=, this](CpuContext& c) {
        if (st->chain.running) return st->chain.step(c, self);
        const int file = autoFile.load();
        if (file < 1 || file > 3) {
            st->step = Step::Wait, st->frames = 0;
            return false;
        }
        const u32 sel = c.gpr[3];
        const u32 nerve = currentNerve(sel);
        switch (st->step) {
        case Step::Wait:
            // the list is up (its first step ran); a joining player also waits (up to 15 s) for the session
            if (nerve != kNrvFileSelect || ++st->frames < 2) return false;
            if (autoFileFollowHost.load() && coopNet && !coopNet->active() && st->frames < 900) return false;
            // ... and (up to 30 s more) for the host to be in a stage, to start right there
            if (autoFileFollowHost.load() && coopNet && coopNet->active() && st->frames < 2700) {
                const CoopPlayerInfo& h = coopNet->remotes()[0].info;
                if (!h.present || h.galaxy.empty() || h.galaxy == "FileSelect") return false;
            }
            st->chain.start({{isCreated, {mMem->read32(sel + kUserFiles) + static_cast<u32>(file - 1) * 0x10}}});
            st->step = Step::Decide;
            return st->chain.step(c, self);
        case Step::Decide: {
            const bool created = !st->chain.results.empty() && (st->chain.results[0] & 0xFF) != 0;
            const u32 group = mMem->read32(sel + kItems);
            const u32 count = std::min<u32>(mMem->read32(group + 0x18), 8), array = mMem->read32(group + 0x1C);
            u32 item = 0;
            for (u32 i = 0; i < count && !item; i++)
                if (const u32 it = mMem->read32(array + i * 4); it && mMem->read32(it + kItemFile) == static_cast<u32>(file)) item = it;
            if (!item) {
                log("[autofile] no item for file " + std::to_string(file) + ": the player picks");
                autoFile = 0;
                return false;
            }
            mMem->write32(sel + kSelected, item);
            if (created) {
                followHost();
                log("[autofile] file " + std::to_string(file) + " starts");
                st->chain.start({{invalidate, {sel}}, {setNerve, {sel, kNrvDemoStartWait}}});
                st->step = Step::Starting;
            } else {
                log("[autofile] file " + std::to_string(file) + " is new: creating it");
                st->chain.start({{invalidate, {sel}}, {setNerve, {sel, kNrvCreate}}});
                st->step = Step::Creating;
            }
            return st->chain.step(c, self);
        }
        case Step::Creating:
            if (nerve == kNrvMiiSelectStart) {  // created; the icon, as the icon choice would store it
                mMem->write8(kIcon, 0);          // not a Mii: a fellow
                mMem->write16(kIcon + 2, static_cast<u16>(std::clamp(autoFileIcon.load(), 0, 3)));
                st->chain.start({{storeIcon, {sel, static_cast<u32>(file), kIcon}}});
                st->step = Step::IconSaving;
                return st->chain.step(c, self);
            }
            if (nerve == kNrvFileSelectStart || nerve == kNrvFileSelect) {
                log("[autofile] creating file " + std::to_string(file) + " failed: the player picks");
                autoFile = 0;
            }
            return false;
        case Step::IconSaving:  // the save that stores the icon, until it is done
            st->chain.start({{saveActive, {}}});
            st->step = Step::IconPoll;
            return st->chain.step(c, self);
        case Step::IconPoll:
            if (!st->chain.results.empty() && st->chain.results[0] != 0) {
                st->step = Step::IconSaving;
                return false;
            }
            followHost();
            log("[autofile] file " + std::to_string(file) + " created, starts");
            st->chain.start({{setNerve, {sel, kNrvDemoStartWait}}});
            st->step = Step::Starting;
            return st->chain.step(c, self);
        case Step::Starting:
            return false;
        }
        return false;
    });
    // The icon choice is not shown while the auto file stores its icon.
    hook("exeMiiSelectStart__12FileSelectorFv", [st, this](CpuContext& c) {
        if (autoFile.load() == 0 || (st->step != Step::IconSaving && st->step != Step::IconPoll)) return false;
        c.pc = c.lr;
        return true;
    });
    hook("requestChangeStageAfterFileSelect__20GameSequenceFunctionFv", [st, this](CpuContext&) {
        if (autoFile.load() != 0 && st->step == Step::Starting) {
            autoFile = 0, st->sceneAwaited = true;
            st->step = Step::Wait, st->frames = 0;
            log("[autofile] the stage after the file select is asked for");
        }
        return false;
    });
    // ... and once it starts (the file select's own scene stays on screen through the wipe)
    hook("start__9GameSceneFv", [st, this](CpuContext&) {
        if (st->sceneAwaited) st->sceneAwaited = false, autoFileStarted = true, log("[autofile] the stage has started");
        return false;
    });
}

// GameDataAllGalaxyStorage::makeAccessor indexes the save file's galaxy list with findIndex()
// unchecked. In normal play it is only asked for galaxies on that list, but a Debug Warp can start
// one that has no record (PeachCastleGalaxy): the stage start then marks the scenario visited
// through list[-1], which follows two heap block headers and sets a bit in a neighbouring list
// entry, and the next save faults on it. For a galaxy missing from the list this returns a scratch
// record instead, so the flags land somewhere harmless and nothing is saved for it.
void Machine::installSaveGuard() {
    constexpr u32 kRecord = 0x80002200u, kScenarios = 0x80002210u, kMaxScenarios = 8;  // free low memory, after the warp's
    hook("makeAccessor__24GameDataAllGalaxyStorageCFPCc", [this](CpuContext& c) {
        const u32 self = c.gpr[3], want = c.gpr[4];
        const u32 list = mMem->read32(self + 8), count = mMem->read32(self + 0x10);
        const auto sameName = [this](u32 a, u32 b) {
            for (u32 k = 0; k < 256; k++) {
                if (!mMem->isMapped(a + k, 1) || !mMem->isMapped(b + k, 1)) return false;
                const u8 x = mMem->read8(a + k);
                if (x != mMem->read8(b + k)) return false;
                if (!x) return true;
            }
            return false;
        };
        for (u32 i = 0; i < count && i < 512; i++) {
            const u32 record = mMem->read32(list + i * 4);
            if (mMem->isMapped(record, 4) && sameName(mMem->read32(record), want)) return false;  // on the list: the original runs
        }
        mMem->write32(kRecord + 0x0, want);
        mMem->write8(kRecord + 0x4, kMaxScenarios);
        mMem->write8(kRecord + 0x5, 0);
        mMem->write8(kRecord + 0x6, 0);
        mMem->write32(kRecord + 0x8, kScenarios);
        mMem->write32(kRecord + 0xC, kMaxScenarios);
        for (u32 a = kScenarios; a < kScenarios + kMaxScenarios * 12; a += 4) mMem->write32(a, 0);
        c.gpr[3] = kRecord;
        return true;
    });
}

// The MEM2 the emulated IOS leaves free and the kit's extra 64 MiB (boot globals: the arena ends
// 74 MiB higher than on a Wii) go to the stages. HeapMemoryWatcher::createHeaps gives its stationed
// MEM2 heap all of MEM2 but 13.5 MiB, which would take the extra, so that heap keeps its Wii size
// and the game heap after it grows instead. On the game heap each stage then gets a bigger file cache (the stage's archives,
// models and textures, sized per galaxy by getFileCacheSizeForGalaxy: 11 MiB for the Starship) and
// a bigger MEM2 scene heap (the rest). Character models from mods are far bigger than Mario's and
// are loaded with the stage, so a full stage such as the Starship after a star has room for them.
void Machine::installMoreMemory() {
    constexpr u32 kExtra = (kMem2End - 0x20000u) - 0x935E0000u;  // 74 MiB
    constexpr u32 kExtraFileCache = 0x1800000u;                    // 24 MiB of it; the scene heap gets the rest
    // G2C_MEM2_HIGH=1 (testing): the stationed heap 40 MiB bigger instead, so the game heap, and the
    // stages' archives, models and textures on it, sit above the Wii's 64 MiB (0x94000000)
    static const bool high = std::getenv("G2C_MEM2_HIGH") != nullptr;
    const u32 heaps = mSyms.addressOf("createHeaps__17HeapMemoryWatcherFv");
    if (!heaps) return;
    // createHeaps+0xC8: createExpHeap(getMaxAllocatableSize(sRootHeapGDDR3) - 0xD80000, sRootHeapGDDR3)
    // is the stationed MEM2 heap (stored to +4); the game heap after it takes what is left.
    hook("createExpHeap__31@unnamed@HeapMemoryWatcher_cpp@FUlP7JKRHeapb", [this, heaps](CpuContext& c) {
        if (c.lr == heaps + 0xCC && c.gpr[3] > kExtra && c.gpr[3] != 0xFFFFFFFFu) {
            c.gpr[3] -= high ? kExtra - 0x2800000u : kExtra;
            log("[mem] stationed MEM2 heap kept at " + std::to_string(c.gpr[3] / 1024) + " KiB, " + std::to_string((kExtra - (high ? 0x2800000u : 0)) >> 20) +
                " MiB more for stages" + (high ? " (G2C_MEM2_HIGH: the stages above 0x94000000)" : ""));
        }
        return false;
    });
    // (the stationed heap is cut to what it holds once the game starts, adjustStationedHeapGDDR3,
    // and the game heap made again after it: with the test, it keeps its size)
    if (high)
        hook("adjustStationedHeapGDDR3__17HeapMemoryWatcherFv", [](CpuContext& c) {
            c.pc = c.lr;
            return true;
        });
    // each stage's file cache (HeapMemoryWatcher +0x14, a solid heap: its start +0x30, end +0x34) and
    // the game heap it's made on (+0x0C), logged as they're made
    auto watcher = std::make_shared<u32>(0);
    hook("createFileCacheHeapOnGameHeap__17HeapMemoryWatcherFUl", [watcher](CpuContext& c) {
        c.gpr[4] += kExtraFileCache;
        *watcher = c.gpr[3];
        return false;
    });
    hookAfter("createFileCacheHeapOnGameHeap__17HeapMemoryWatcherFUl", [this, watcher](CpuContext&) {
        const u32 w = *watcher, cache = mMem->read32(w + 0x14), game = mMem->read32(w + 0x0C);
        char b[160];
        std::snprintf(b, sizeof b, "[mem] stage file cache %08X-%08X (%u KiB), game heap %08X-%08X", mMem->read32(cache + 0x30), mMem->read32(cache + 0x34),
                      mMem->read32(cache + 0x38) / 1024, mMem->read32(game + 0x30), mMem->read32(game + 0x34));
        log(b);
    }, [watcher] { return *watcher != 0; });
}

void Machine::requestWarp(const std::string& stage, int mission) {
    std::lock_guard<std::mutex> g(mWarpLock);
    mWarpStage = stage, mWarpMission = mission, mWarpSelected = 0;
}

// The stage change after the file select happens at a safe point in the game's flow, so a Debug
// Warp redirects that one call. G2C_WARP=<stage>:<mission> sets one up from the start (tests).
// Two names are not stages: "WorldMap" goes to the current world's map through the game's own
// requestChangeStageWorldMap, and "Starship" to the Starship's plain visit
// (requestChangeStageMarioFaceShip(0, -1), the game's fallback after a stage); "Starship:<n>"
// passes scenario n instead (1: back with a star, 4: back with a Grand Star).
// "<stage>:<placed>/<picked>" enters mission <picked> with the layers of mission <placed>, as the
// star select does for a Green Star (ScenarioSelectScene::trySetCurrentScenarioNo: its mission has no
// layers of its own; getPlacedHiddenStarScenarioNo gives the one its star sits in).
void Machine::installDebugWarp() {
    const u32 change = mSyms.addressOf("requestChangeStage__20GameSequenceFunctionFPCcllRC10JMapIdInfo");
    if (!change) return;
    if (const char* e = std::getenv("G2C_WARP")) {
        const std::string v = e;
        const std::size_t c = v.find(':');
        const bool ship = v.compare(0, c, "Starship") == 0;  // "Starship:<n>" enters with scenario n (a plain visit: -1)
        requestWarp(v.substr(0, c), c == std::string::npos ? (ship ? -1 : 1) : std::atoi(v.c_str() + c + 1));
        if (const std::size_t slash = v.find('/', c == std::string::npos ? v.size() : c); slash != std::string::npos) mWarpSelected = std::atoi(v.c_str() + slash + 1);
    }
    // The original sets up the game sequence around its stage change, so a warp does too: without
    // setInStage the game believes Mario is on the Starship and returns there after a death.
    const u32 self = mSyms.addressOf("requestChangeStageAfterFileSelect__20GameSequenceFunctionFv");
    const u32 setInGame = mSyms.addressOf("setInGame__12GameSequenceFv"), resetResults = mSyms.addressOf("resetPlayResultHolders__20GameSequenceFunctionFv");
    const u32 setInStage = mSyms.addressOf("setInStage__18GameSequenceInGameFPCc");
    const u32 worldMap = mSyms.addressOf("requestChangeStageWorldMap__20GameSequenceFunctionFv");
    const u32 starship = mSyms.addressOf("requestChangeStageMarioFaceShip__20GameSequenceFunctionFll");
    if (!self || !setInGame || !resetResults || !setInStage) return;
    struct State {
        int step = -1, mission = 1, selected = 1;
        bool starship = false;
        u32 lr = 0;
    };
    auto st = std::make_shared<State>();
    hook("requestChangeStageAfterFileSelect__20GameSequenceFunctionFv", [=, this](CpuContext& c) {
        constexpr u32 kName = 0x80002000u, kIdInfo = 0x80002100u;  // free low memory
        if (st->step < 0) {
            std::lock_guard<std::mutex> g(mWarpLock);
            if (mWarpStage.empty()) return false;
            if (mWarpStage == "WorldMap" && worldMap) {
                log("[warp] World Map");
                mWarpStage.clear();
                c.pc = worldMap;  // sets the game sequence up itself; returns to the caller
                return true;
            }
            st->starship = mWarpStage == "Starship" && starship;
            for (std::size_t i = 0; i <= mWarpStage.size(); i++) mMem->write8(kName + static_cast<u32>(i), i < mWarpStage.size() ? static_cast<u8>(mWarpStage[i]) : 0);
            mMem->write32(kIdInfo, 0), mMem->write32(kIdInfo + 4, 0);
            log("[warp] " + mWarpStage + " mission " + std::to_string(mWarpMission) + (mWarpSelected ? " as mission " + std::to_string(mWarpSelected) : std::string()));
            st->lr = c.lr, st->step = 0;
            st->mission = mWarpMission, st->selected = mWarpSelected ? mWarpSelected : mWarpMission;
            mWarpStage.clear();
        }
        // GameSequenceFunction reaches the sequence through "lwz r3,-25980(r13); lwz r3,12(r3); lwz r3,0(r3)".
        const u32 sequence = mMem->read32(mMem->read32(mMem->read32(c.gpr[13] - 25980) + 12));
        constexpr u32 kInGame = 16;
        switch (st->step++) {
        case 0: c.gpr[3] = sequence, c.pc = setInGame; break;
        case 1: c.pc = resetResults; break;
        case 2:
            if (st->starship) {
                c.gpr[3] = 0, c.gpr[4] = static_cast<u32>(st->mission), c.pc = starship;
                st->step = 4;  // done after this call
                break;
            }
            c.gpr[3] = kName, c.gpr[4] = static_cast<u32>(st->mission), c.gpr[5] = static_cast<u32>(st->selected), c.gpr[6] = kIdInfo, c.pc = change;
            break;
        case 3: c.gpr[3] = mMem->read32(sequence + kInGame), c.gpr[4] = kName, c.pc = setInStage; break;
        default:
            c.lr = st->lr, st->step = -1;
            return true;
        }
        c.lr = self;
        return true;
    });
}

void Machine::installAudio() {
    mDsp = std::make_unique<DspMixer>(*mMem);
    const u32 setHandler = mSyms.addressOf("__OSSetInterruptHandler"), unmask = mSyms.addressOf("__OSUnmaskInterrupts"), handler = mSyms.addressOf("__DSPHandler");
    if (!setHandler || !unmask || !handler) {
        log("[audio] interrupt symbols not found; audio disabled");
        return;
    }
    constexpr u32 kInterruptDspDsp = 7;
    hook("DspBoot__FPFPv_v", [this, setHandler, handler](CpuContext& c) {
        mDspCallback = c.gpr[3];
        c.gpr[3] = kInterruptDspDsp, c.gpr[4] = handler;
        c.pc = setHandler;  // returns to DspBoot's caller
        return true;
    });
    // Called right after boot: remember the audio RAM base, then unmask the DSP interrupt.
    hook("DsetVARAM__FUl", [this, unmask](CpuContext& c) {
        mDsp->setVaram(c.gpr[3]);
        c.gpr[3] = 0x80000000u >> kInterruptDspDsp;
        c.pc = unmask;
        return true;
    });
    hook("__DSPHandler", [this](CpuContext& c) {
        mMmio.dspAcknowledge();
        c.gpr[3] = 0;
        c.pc = mDspCallback;
        return true;
    });
    hook("DsetupTable__FUlUlUlUlUl", [this](CpuContext& c) {
        mDsp->setupTable(c.gpr[3], c.gpr[4], c.gpr[6], c.gpr[7]);  // channels, channel table, (resampling filter,) ADPCM filter, FX lines
        return true;
    });
    hook("DsetMixerLevel__Ff", [this](CpuContext& c) {
        mDsp->setLevel(static_cast<float>(c.fpr[1].ps0));
        return true;
    });
    // JAudio kills voices when subframes seem to arrive too slowly. That measures guest thread
    // timing here, not mixing load; a killed voice ends its sequence and the game restarts the sound.
    hook("killActiveChannel__13JASDSPChannelFv", [](CpuContext& c) {
        c.gpr[3] = 0;
        return true;
    });
    hook("DsyncFrame2__FUlUlUl", [this](CpuContext& c) {
        mDsp->setEffects(qolValue(Qol::AudioEffects) == 0);
        mDsp->startFrame(c.gpr[4], c.gpr[5]);
        mMmio.dspStartFrame(c.gpr[3]);
        return true;
    });
    mMmio.dspSubframe = [this](u32 index) { mDsp->renderSubframe(index); };
    mMmio.audioOut = [this](const u8* p, u32 n) { outputAudio(p, n); };
}

void Machine::outputAudio(const u8* be, u32 bytes) {
    std::vector<s16> pcm(bytes / 2);
    for (std::size_t i = 0; i < pcm.size(); i++) pcm[i] = static_cast<s16>((be[i * 2] << 8) | be[i * 2 + 1]);
    // The characters' voice clips, at the effects volume (voice_pack.hpp).
    voices.mix(pcm.data(), pcm.size() / 2, static_cast<float>(qolValue(Qol::SfxVolume)) * 0.05f);
    // Players found it too quiet, the music most (the stages' peaks some 10 dB under the effects): everything
    // x2, with the effects and voices halved first (qol_hooks.cpp), so the music gains 6 dB and the effects
    // stay as they were; a soft knee keeps the loudest (the title's music) from clipping.
    for (s16& v : pcm) {
        float x = v * 2.0f / 32768.0f;
        const float m = std::fabs(x);
        if (m > 0.8f) x = std::copysign(0.8f + 0.2f * std::tanh((m - 0.8f) / 0.2f), x);
        v = static_cast<s16>(std::lround(x * 32767.0f));
    }
    // G2C_AUDIO_WAV=<file> (testing): raw little-endian PCM, 32 kHz stereo.
    // With a video recording (G2C_DUMP_FRAMES=<file>.mkv) it starts when the video does, led by
    // silence for any VI frames the video has already written, so both are in game time.
    static u64 recSamples = 0, recNextLog = 0;  // frames written to the file (lead included)
    if (!mAudioWav) {
        static const char* wav = std::getenv("G2C_AUDIO_WAV");
        static const char* dump = std::getenv("G2C_DUMP_FRAMES");
        static const bool withVideo = std::getenv("G2C_DUMP_WINDOW") || (dump && std::strlen(dump) > 4 && std::strcmp(dump + std::strlen(dump) - 4, ".mkv") == 0);
        const u64 start = mRecordStartVi.load();
        if (wav && (!withVideo || start != ~0ull)) {
            mAudioWav = std::fopen(wav, "wb");
            if (mAudioWav && withVideo) {
                const std::vector<s16> lead(static_cast<std::size_t>((mMmio.viFrames() - start) * 32028 / 60) * 2, 0);
                std::fwrite(lead.data(), 2, lead.size(), mAudioWav);
                recSamples = lead.size() / 2;
            }
        }
    }
    if (mAudioWav) {
        std::fwrite(pcm.data(), 2, pcm.size(), mAudioWav);
        std::fflush(mAudioWav);
        static u64 samples = 0, nextLog = 0;
        samples += pcm.size() / 2;
        if (const u64 start = mRecordStartVi.load(); start != ~0ull && samples >= nextLog) {
            std::fprintf(stderr, "[rec] audio %.3f s, game %.3f s since the video began\n", samples / 32028.0, (mMmio.viFrames() - start) / 60.0);
            nextLog = samples + 32028 * 10;
        }
    }
    static const bool muted = std::getenv("G2C_MUTE") != nullptr;  // testing: nothing to the speakers (G2C_AUDIO_WAV still writes)
    if (muted || !playAudio.load(std::memory_order_relaxed) || mAudioOpenFailed) return;
    if (!mAudioStream) {
        if (!SDL_InitSubSystem(SDL_INIT_AUDIO)) {
            mAudioOpenFailed = true;
            std::fprintf(stderr, "[audio] cannot start: %s\n", SDL_GetError());
            coopNotice("No sound: the audio system didn't start (details in log.txt)");
            return;
        }
        const SDL_AudioSpec spec{SDL_AUDIO_S16, 2, 32028};
        // Testing: G2C_AUDIO_DEVICE=<part of a device name> plays into that device instead of the
        // default one (e.g. a virtual device nobody listens to, while OBS captures the process).
        SDL_AudioDeviceID dev = SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK;
        if (const char* want = std::getenv("G2C_AUDIO_DEVICE")) {
            int n = 0;
            if (SDL_AudioDeviceID* ids = SDL_GetAudioPlaybackDevices(&n)) {
                for (int i = 0; i < n; i++) {
                    const char* name = SDL_GetAudioDeviceName(ids[i]);
                    if (name && std::strstr(name, want)) { dev = ids[i]; std::fprintf(stderr, "[audio] device: %s\n", name); break; }
                }
                SDL_free(ids);
            }
            if (dev == SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK) {
                mAudioOpenFailed = true;  // stay silent rather than fall back to the speakers
                std::fprintf(stderr, "[audio] no device matches \"%s\", no sound\n", want);
                return;
            }
        }
        mAudioStream = SDL_OpenAudioDeviceStream(dev, &spec, nullptr, nullptr);
        if (!mAudioStream) {
            mAudioOpenFailed = true;
            std::fprintf(stderr, "[audio] no output device: %s\n", SDL_GetError());
            coopNotice("No sound: no speaker or headphones found (details in log.txt)");
            return;
        }
        std::fprintf(stderr, "[audio] output open, 32 kHz stereo\n");
        // The device thread asks the stream for data; whatever it asks for beyond what is queued
        // is played as silence. Count that (only while playing: a paused stream is not asked).
        SDL_SetAudioStreamGetCallback(mAudioStream, [](void* self, SDL_AudioStream*, int additional, int) {
            if (additional <= 0) return;
            Machine& m = *static_cast<Machine*>(self);
            m.mAudioShortEvents.fetch_add(1, std::memory_order_relaxed);
            m.mAudioStarved.store(true, std::memory_order_relaxed);
            m.mAudioShortBytes.fetch_add(static_cast<u64>(additional), std::memory_order_relaxed);
        }, this);
    }
    // Keep a cushion queued so guest timing jitter doesn't reach the speakers.
    constexpr int kBytesPerSecond = 32028 * 4;
    constexpr int kCushion = kBytesPerSecond * 70 / 1000;
    constexpr int kLimit = kBytesPerSecond / 4;
    const int queued = SDL_GetAudioStreamQueued(mAudioStream);
    std::lock_guard<std::mutex> statGuard(mAudioStatLock);
    AudioStats& as = mAudioStats;
    const double queuedMs = queued * 1000.0 / kBytesPerSecond;
    if (mAudioStatsFresh) {
        as.minQueuedMs = as.maxQueuedMs = queuedMs;
        as.minRatio = as.maxRatio = 1.0;
        mAudioStatsFresh = false;
    }
    as.open = true;
    if (mAudioPlaying) as.minQueuedMs = std::min(as.minQueuedMs, queuedMs), as.maxQueuedMs = std::max(as.maxQueuedMs, queuedMs);
    // Ran dry, or the device already ran short: stop and refill the whole cushion before playing on.
    // One clean gap beats a string of tiny ones (crackling) while the game catches up.
    if (mAudioPlaying && (queued == 0 || mAudioStarved.exchange(false, std::memory_order_relaxed))) {
        SDL_PauseAudioStreamDevice(mAudioStream);
        mAudioPlaying = false;
        as.dry++;
    }
    if (queued >= kLimit) {  // fast-forward produces audio faster than it plays
        as.droppedMs += bytes * 1000.0 / kBytesPerSecond;
        return;
    }
    if (const bool s = silenced.load(std::memory_order_relaxed); s != mAudioSilenced) SDL_SetAudioStreamGain(mAudioStream, s ? 0.0f : 1.0f), mAudioSilenced = s;
    SDL_PutAudioStreamData(mAudioStream, pcm.data(), static_cast<int>(bytes));
    if (!mAudioPlaying && queued + static_cast<int>(bytes) >= kCushion) {
        mAudioStarved.store(false, std::memory_order_relaxed);
        SDL_ResumeAudioStreamDevice(mAudioStream);
        mAudioPlaying = true;
    }
    // Steer the playback speed slightly to hold the cushion against clock drift: up to 0.5% faster
    // above it, up to 1% slower below it, so a cushion drained by a slow stretch rebuilds in seconds.
    const float error = std::clamp(static_cast<float>(queued - kCushion) / kCushion, -1.0f, 1.0f);
    const float ratio = 1.0f + error * (error < 0.0f ? 0.01f : 0.005f);
    SDL_SetAudioStreamFrequencyRatio(mAudioStream, ratio);
    as.minRatio = std::min(as.minRatio, static_cast<double>(ratio)), as.maxRatio = std::max(as.maxRatio, static_cast<double>(ratio));
}

Machine::AudioStats Machine::takeAudioStats() {
    std::lock_guard<std::mutex> g(mAudioStatLock);
    AudioStats s = mAudioStats;
    s.dry = mAudioShortEvents.exchange(0, std::memory_order_relaxed);
    s.shortMs = mAudioShortBytes.exchange(0, std::memory_order_relaxed) * 1000.0 / (32028 * 4);
    mAudioStats = AudioStats{};
    mAudioStatsFresh = true;
    return s;
}

// Holds the guest to 60 VI frames per second. When it falls behind by more than a few frames it
// starts over from now rather than racing to catch up.
void Machine::paceFrame() {
    constexpr u64 kFrameNs = 1000000000ull / 60;
    if (!limitSpeed.load(std::memory_order_relaxed) || mCutsceneTurbo.load(std::memory_order_relaxed)) {
        mPaceNext = 0;
        return;
    }
    const u64 now = SDL_GetTicksNS();
    if (mPaceNext == 0 || now > mPaceNext + 4 * kFrameNs) {
        mPaceNext = now + kFrameNs;
        return;
    }
    // One high-resolution timer wait (SDL_DelayPrecise would spin through the last millisecond,
    // taking that time from the render and GX threads on a 4-core machine). The schedule is
    // absolute, so oversleeping a little shortens the next wait instead of drifting.
    if (now < mPaceNext) SDL_DelayNS(mPaceNext - now);
    mPaceNext += kFrameNs;
}

// G2C_GUI_STATS: one VI frame (or a few, when a tick passed more than one) on the guest thread.
void Machine::perfFrame(u64 frames) {
    const u64 now = SDL_GetTicksNS();
    if (mPerfLastNs) {
        const float ms = static_cast<float>(static_cast<double>(now - mPerfLastNs) / 1e6 / static_cast<double>(frames));
        for (u64 i = 0; i < frames; i++) mPerfFrameMs.push_back(ms);
    }
    mPerfLastNs = now;
    if (mSampler && (mSampleFrames += frames) >= 600) sampleReport();
    if (mPerfFrameMs.size() < 30) return;
    // Publish: the counts since the last time, added to what the main thread has not taken yet.
    std::lock_guard<std::mutex> g(mPerfLock);
    mPerf.frameMs.insert(mPerf.frameMs.end(), mPerfFrameMs.begin(), mPerfFrameMs.end());
    mPerfFrameMs.clear();
    mInterp->drainHookCalls([this](u32 a, u64 n) { mPerf.hookCalls[a] += n; });
    if (Jit* j = mInterp->jit()) j->drainEntries([this](u32 a, u64 n) { mPerf.blockEntries[a] += n; });
    if (mPerfLastFallbacks.empty()) mPerfLastFallbacks.assign(65536, 0);
    for (u32 k = 0; k < 65536; k++) {
        if (gJitFallbackHist[k] != mPerfLastFallbacks[k]) mPerf.fallbacks[k] += gJitFallbackHist[k] - mPerfLastFallbacks[k], mPerfLastFallbacks[k] = gJitFallbackHist[k];
    }
    const Interpreter::Stats& st = mInterp->stats();
    for (int i = 0; i < Interpreter::ExitCount; i++) mPerf.exits[i] += st.exits[i] - mPerfLastInterp.exits[i];
    mPerf.steps += st.steps - mPerfLastInterp.steps;
    mPerfLastInterp = st;
    const u64 gw = mMmio.gatherWrites(), gb = mMmio.gxBytes(), gn = mMmio.gxBatches();
    mPerf.gatherWrites += gw - mPerfLastGather, mPerf.gxBytes += gb - mPerfLastGxBytes, mPerf.gxBatches += gn - mPerfLastGxBatches;
    mPerfLastGather = gw, mPerfLastGxBytes = gb, mPerfLastGxBatches = gn;
}

Machine::PerfStats Machine::takePerfStats() {
    std::lock_guard<std::mutex> g(mPerfLock);
    PerfStats out = std::move(mPerf);
    mPerf = PerfStats{};
    return out;
}

void Machine::sampleReport() {
    static const u64 skip = std::getenv("G2C_PROF_SAMPLE_SKIP") ? std::strtoull(std::getenv("G2C_PROF_SAMPLE_SKIP"), nullptr, 10) : 0;
    mSampleSeen += mSampleFrames;
    mSampleFrames = 0;
    const std::vector<GuestSampler::Sample> samples = mSampler->take();
    if (mSampleSeen <= skip) return;  // still in the frames left out
    Jit* j = mInterp->jit();
    for (const GuestSampler::Sample& s : samples) {
        const u64 ip = s.ip;
        const u32 g = j ? j->guestAt(reinterpret_cast<const void*>(ip)) : 0;
        if (g == 1) {
            mSampleCounts["J\tcompiled code's entry and exit"]++;
        } else if (g) {
            const FuncSym* f = mSyms.containing(g);
            char hex[16];
            std::snprintf(hex, sizeof(hex), "%08X", g);
            mSampleCounts[std::string("G\t") + (f ? f->name : hex)]++;
        } else {
            mSampleCounts[GuestSampler::nativeKey(ip)]++;
            if (std::string c = GuestSampler::callerKey(s); !c.empty()) mSampleCounts[c]++;  // not in the total
        }
    }
    static const char* path = std::getenv("G2C_PROF_SAMPLE");
    std::vector<std::pair<u64, std::string>> rows;
    u64 total = 0;
    for (const auto& [k, n] : mSampleCounts) rows.push_back({n, k}), total += k[0] == 'C' ? 0 : n;
    std::sort(rows.rbegin(), rows.rend());
    if (FILE* f = std::fopen(path, "w")) {
        std::fprintf(f, "%llu\tsamples\n", static_cast<unsigned long long>(total));
        for (const auto& [n, k] : rows) std::fprintf(f, "%llu\t%s\n", static_cast<unsigned long long>(n), k.c_str());
        std::fclose(f);
    }
}

Interpreter::Stop Machine::run(u64 maxInsns) {
    if (!mSampler && mPerfOn && std::getenv("G2C_PROF_SAMPLE")) {
        mSampler = std::make_unique<GuestSampler>();
        mSampler->start();
        std::fprintf(stderr, "[prof] sampling the guest thread into %s\n", std::getenv("G2C_PROF_SAMPLE"));
    }
    u64 done = 0;
    while (done < maxInsns) {
        const u64 before = mCpu->insns;
        mSliceStart = before;
        Interpreter::Stop st;
        {
            prof::Scope profScope(prof::CpuRun);
            st = mInterp->run(std::min(kSlice, maxInsns - done));
        }
        const u64 ran = mCpu->insns - before;
        done += ran;
        mMmio.processGx();
        const u64 viBefore = mMmio.viFrames();
        mMmio.tick(ran);
        if (mMmio.viFrames() != viBefore) {
            paceFrame(), coopFrame(), updateHooksWhile();
            if (mPerfOn) perfFrame(mMmio.viFrames() - viBefore);
            // G2C_DRAWLOG_VI=<VI frame> (debugging): every draw of the next picture after it, logged
            // (G2C_DRAWLOG_SEC=<seconds>: the same, that many seconds after the first VI frame)
            static const long long logVi = [] { const char* e = std::getenv("G2C_DRAWLOG_VI"); return e ? std::atoll(e) : -1ll; }();
            static const double logSec = [] { const char* e = std::getenv("G2C_DRAWLOG_SEC"); return e ? std::atof(e) : -1.0; }();
            static const auto started = std::chrono::steady_clock::now();
            const bool secPast = logSec >= 0 && std::chrono::duration<double>(std::chrono::steady_clock::now() - started).count() >= logSec;
            // (once, at the first VI past it: a tick can pass more than one)
            static bool logged = false;
            if ((secPast || (logVi >= 0 && static_cast<long long>(mMmio.viFrames()) >= logVi)) && !logged && mRenderer) {
                logged = true;
                mRenderer->drawLogFrame = static_cast<long long>(mRenderer->frameCount) + 1;
            }
        }
        if (recordFrames && mMmio.viFrames() != viBefore) {
            static u64 last[7] = {prof::now(), 0, 0, 0, 0, 0, 0};
            const u64 cur[7] = {prof::now(), prof::ticks(prof::CpuRun), prof::ticks(prof::GxConsume), prof::ticks(prof::GpuWait),
                                prof::ticks(prof::GxWorker), prof::ticks(prof::GxWait), prof::ticks(prof::GxTexture)};
            frameSamples.push_back({mMmio.viFrames(), cur[0] - last[0], cur[1] - last[1], cur[2] - last[2], cur[3] - last[3], cur[4] - last[4], cur[5] - last[5], cur[6] - last[6]});
            std::copy(cur, cur + 7, last);
        }
        mInterp->setExternalInterrupt(mMmio.externalInterruptPending());
        if (st != Interpreter::Stop::Budget) {
            return st;
        }
    }
    return Interpreter::Stop::Budget;
}

}  // namespace g2c

namespace g2c {

bool Machine::discHasFile(const std::string& rel) const {
    if (!mIos) return false;
    bool found = false;
    walkFst(mIos->fst, [&](u32, const std::string& path, u32, u32) { found = found || path == rel; });
    return found;
}

u32 Machine::discFileLoadedSize(const std::string& rel) const {
    if (!mIos || !discHasFile(rel)) return 0;
    std::ifstream f(discHostPath(mIos->gameData, mIos->patchRoots, rel), std::ios::binary | std::ios::ate);
    if (!f) return 0;
    const auto size = static_cast<u32>(f.tellg());
    unsigned char h[8] = {};
    f.seekg(0);
    if (size < 8 || !f.read(reinterpret_cast<char*>(h), 8)) return size;
    if (h[0] == 'Y' && h[1] == 'a' && h[2] == 'z' && h[3] == '0') return (u32(h[4]) << 24) | (u32(h[5]) << 16) | (u32(h[6]) << 8) | u32(h[7]);
    return size;
}

}  // namespace g2c
