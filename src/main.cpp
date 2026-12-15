// Galaxy2Coop: launcher + boot runtime (Phase 2: the retail DOL boots under the interpreter).

#include "dispatch.hpp"
#include "dol.hpp"
#include "launcher.hpp"
#include "disc_image.hpp"
#include "host_perf.hpp"
#include "machine.hpp"
#include "ppc/jit.hpp"
#include "startup.hpp"
#include "png.hpp"
#include "title_menu.hpp"
#include "crash_report.hpp"
#include "critical.hpp"
#include "coop_panel.hpp"
#include "powerup_bar.hpp"
#include "item_icons.hpp"
#include "first_run.hpp"
#include "join_screen.hpp"
#include "logo_resource.hpp"
#include "layout/nw4r_layout.hpp"
#include "gx/gpu_renderer.hpp"
#include "gx/hash.hpp"
#include "coop_yoshi_patch.hpp"
#include "gpu_canvas.hpp"
#include "profile.hpp"
#include "memory.hpp"
#include "smoke_test.hpp"
#include "save_manager.hpp"
#include "characters.hpp"
#include "mods.hpp"
#include "save_picker.hpp"
#include "save_profiles.hpp"
#include "hle/ios.hpp"
#include "button_prompts.hpp"
#include "party_board.hpp"
#include "party_clock.hpp"
#include "party_result.hpp"
#include "discord_presence.hpp"
#include "galaxy_names.hpp"

#include <SDL3/SDL.h>
#include <imgui.h>
#include <imgui_impl_sdl3.h>
#include <imgui_impl_sdlgpu3.h>

#include <algorithm>
#include <cmath>
#include <xmmintrin.h>
namespace g2c { extern u64 gJitFallbackHist[65536]; extern u64 gXfVerts, gXfLightEvals, gXfDraws; }
#include <atomic>
#include <chrono>
#include <cstdio>
#include <ctime>
#include <filesystem>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <vector>

#include "updater.hpp"
#include "wii_remote.hpp"

#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <dwmapi.h>
#endif

namespace fs = std::filesystem;

namespace {

struct FolderPick {
    std::mutex lock;
    std::optional<std::string> path;
    bool pending = false;
};

void SDLCALL onFolderChosen(void* userdata, const char* const* filelist, int) {
    auto* pick = static_cast<FolderPick*>(userdata);
    std::lock_guard<std::mutex> g(pick->lock);
    pick->pending = false;
    if (filelist != nullptr && filelist[0] != nullptr) {
        pick->path = filelist[0];
    }
}

#ifdef _WIN32
// Dual-GPU laptops: ask the NVIDIA (Optimus) and AMD (PowerXpress) drivers for the dedicated GPU.
// SDL GPU already asks DXGI and Vulkan for the high-performance adapter; these cover drivers that
// decide per executable before that.
extern "C" {
__declspec(dllexport) unsigned long NvOptimusEnablement = 0x00000001;
__declspec(dllexport) int AmdPowerXpressRequestHighPerformance = 1;
}
#endif

fs::path exeDir() {
    const char* base = SDL_GetBasePath();
    return base ? fs::path(base) : fs::current_path();
}

struct BootState {
    bool loaded = false;
    std::string error;
    g2c::DolImage dol;
    std::unique_ptr<g2c::WiiMemory> mem;
    std::vector<g2c::SmokeResult> smoke;
};

void bootGame(BootState& st, const fs::path& gameData) {
    st = BootState{};
    std::vector<g2c::u8> bytes;
    const fs::path dolPath = gameData / "sys" / "main.dol";
    if (!g2c::read_file(dolPath.string(), bytes)) {
        st.error = "Could not read " + dolPath.string();
        return;
    }
    if (!g2c::parse_dol(bytes, st.dol, st.error)) {
        return;
    }
    st.mem = std::make_unique<g2c::WiiMemory>();
    g2c::load_dol(st.dol, *st.mem);
    g2c_register_all();
    st.loaded = true;
}

// Runs the game under the interpreter on a worker thread; the UI polls the log and counters.
// The log goes to log.txt next to the game (this run's; a player with a problem sends that file), or
// to G2C_LOG_FILE=<path> (debugging): every line, not just the last 4000. log.txt stops at 16 MB, so
// hours of play can't fill a disk; critical lines (runtime/critical.hpp) are still written after that.
FILE* gameLogFile() {
    static FILE* const file = [] {
        const char* e = std::getenv("G2C_LOG_FILE");
        FILE* f = e ? std::fopen(e, "w") : std::fopen((exeDir() / "log.txt").string().c_str(), "w");
        if (f && !e) {
            const std::time_t now = std::time(nullptr);
            char when[32] = "";
            std::strftime(when, sizeof when, "%Y-%m-%d %H:%M:%S", std::localtime(&now));
            std::fprintf(f, "Cosmic Co-op %s, started %s\n", g2c::buildLabel(), when);
            std::fputs(g2c::systemInfo().c_str(), f);  // the machine: a log sent in names its CPU and graphics card
        }
        return f;
    }();
    return file;
}
std::mutex gGameLogLock;
long long gGameLogBytes = 0;  // -1 once the cap is reached
void writeGameLog(const std::vector<std::string>& lines) {
    FILE* f = gameLogFile();
    if (!f || lines.empty()) return;
    static const bool capped = std::getenv("G2C_LOG_FILE") == nullptr;
    std::lock_guard<std::mutex> g(gGameLogLock);
    if (gGameLogBytes < 0) return;
    for (const auto& l : lines) gGameLogBytes += std::fprintf(f, "%s\n", l.c_str());
    if (capped && gGameLogBytes > (16ll << 20)) std::fprintf(f, "(the log stops here: 16 MB)\n"), gGameLogBytes = -1;
    std::fflush(f);
}
// A critical line: written at once, past the cap too, and without waiting for a lock a crashed thread
// may hold (the C library keeps one line whole).
void writeCriticalLine(const std::string& line) {
    if (FILE* f = gameLogFile()) {
        std::fprintf(f, "%s\n", line.c_str());
        std::fflush(f);
    }
    g2c::crashLogLine(line, true);
}
// An error that stops the game from starting: in the log, and in a box, since there is no window to
// show it in (G2C_NO_CRASH_BOX=1, tests: no box).
int startupError(const std::string& where, const std::string& what, int code) {
    g2c::logCritical(where, what);
    const char* noBox = std::getenv("G2C_NO_CRASH_BOX");
    if (!(noBox && std::string(noBox) != "0"))
        SDL_ShowSimpleMessageBox(SDL_MESSAGEBOX_ERROR, "Cosmic Co-op can't start", (where + ":\n" + what + "\n\nThe details are in log.txt next to the game.").c_str(), nullptr);
    return code;
}

struct GuestRun {
    std::unique_ptr<g2c::Machine> machine;
    g2c::u64 generation = 0;  // counts start()s: a picture from an earlier run is gone (its renderer with it)
    std::thread worker;
    std::atomic<bool> stop{false};
    std::atomic<bool> running{false};
    std::atomic<bool> held{false};  // the window in the background in solo play (Pause in background): the game waits
    double vrrHz = 0.0;         // the most pictures a second when they are presented at their own times (variable refresh, or a frame rate above the display's); 0 = paced to the display
    g2c::u32 frameRateCap = 0;  // the frame rate setting in Hz for the next start(); 0 = Monitor (no cap beyond the picture multiple)
    std::atomic<g2c::u64> insns{0};
    std::atomic<g2c::u64> frames{0};
    std::mutex lock;
    std::vector<std::string> lines;
    std::vector<std::string> milestones;
    std::string status;
    std::array<int, g2c::kQolCount> qol = g2c::LauncherSettings::defaultQol();  // Settings > Gameplay
    std::function<void(const fs::path&)> nandFileWritten;                       // see Machine::nandFileWritten (only with Backup on save)
    std::function<void(const fs::path&)> nandSaved;                             // every NAND file the game wrote (a profile's write-back)
    std::shared_ptr<g2c::CoopNet> coopNet = std::make_shared<g2c::CoopNet>();  // online co-op: outlives each game run

    void start(const fs::path& gameData, const std::vector<fs::path>& patchRoots = {}, g2c::u32 frameMultiple = 1, float aspect = 4.0f / 3.0f,
               bool tiltFromStick = true, bool skipRideTutorials = true, const fs::path& nandRoot = {}, std::shared_ptr<g2c::MemoryNand> memNand = {}) {
        halt();
        ++generation;
        machine = std::make_unique<g2c::Machine>();
        machine->coopNet = coopNet;
        machine->screenAspect = aspect;
        machine->pad.tiltFromStick = tiltFromStick;
        machine->pad.skipRideTutorials = skipRideTutorials;
        machine->nandRoot = nandRoot;
        machine->memoryNand = std::move(memNand);
        machine->patchRoots = patchRoots;
        machine->limitSpeed = true;
        machine->playAudio = true;
        machine->frameMultiple = frameMultiple;
        machine->renderer().setFrameRateCap(frameRateCap);
        machine->renderer().setVariableRefresh(vrrHz);
        machine->setQol(qol);
        machine->nandFileWritten = [m = machine.get(), cb = nandFileWritten, saved = nandSaved](const fs::path& p) {
            if (saved) saved(p);
            if (cb && m->qolValue(g2c::Qol::BackupOnSave) == 0) cb(p);
        };
        lines.clear();
        milestones.clear();
        std::string err;
        if (!machine->boot(gameData, exeDir() / "data" / "sb4e01_symbols.txt", err)) {
            status = "Boot failed: " + err;
            return;
        }
        // (the chosen character, for the co-op bubble's colour: in the hello when joining)
        coopNet->setBubbleCharacter(static_cast<g2c::u8>(machine->qolValue(g2c::Qol::Character)));
        // what a crash report says about the game and the graphics
        {
            int w = 0, h = 0, n = 0;
            if (SDL_Window** wins = SDL_GetWindows(&n)) {
                if (n > 0) SDL_GetWindowSize(wins[0], &w, &h);
                SDL_free(wins);
            }
            g2c::setCrashGraphics(machine->renderer().name(), w, h);
        }
        g2c::setCrashGameState([m = machine.get(), net = coopNet]() {
            const g2c::CoopPlayerInfo& me = net->localInfo();
            int players = 1;
            if (net->active())
                for (const g2c::CoopRemote& r : net->remotes()) players += r.info.present && r.info.id != net->localId();
            const int chosen = m->qolValue(g2c::Qol::Character);
            char out[512];
            std::snprintf(out, sizeof out, "Stage: %s, mission %d\nCo-op: %s, %d player(s)\nCharacter: %s (shown as %s), power-up %d\nGuest frames: %llu",
                          me.galaxy.empty() ? "menus" : me.galaxy.c_str(), me.scenario, !net->active() ? "solo" : net->hosting() ? "host" : "guest", players,
                          g2c::characterInfo(chosen).name, g2c::characterInfo(m->coopShownCharacter()).name, m->coopPowerUp(),
                          static_cast<unsigned long long>(m->mmio().viFrames()));
            return std::string(out);
        });
        stop = false;
        running = true;
        status = "Running";
        worker = std::thread([this] { g2c::guardedThread("the game thread", [this] {
            auto st = g2c::Interpreter::Stop::Budget;
            while (!stop && st == g2c::Interpreter::Stop::Budget) {
                if (held) {
                    SDL_Delay(20);
                    continue;
                }
                // FPSCR NI (set by OSInit): the Wii rounds would-be tiny (denormal) float results to 0.
                // Without it, e.g. a rock boulder's near-zero spin made its rotation NaN (invisible).
                const unsigned csr = _mm_getcsr() & ~0x8040u;
                _mm_setcsr(machine->cpu().fpscr & 4 ? csr | 0x8040u : csr);
                st = machine->run(5000000);
                insns = machine->cpu().insns;
                frames = machine->mmio().viFrames();
                std::vector<std::string> taken = machine->takeLog();
                writeGameLog(taken);
                for (const auto& l : taken) g2c::crashLogLine(l);  // (the last ones go in a crash report)
                std::lock_guard<std::mutex> g(lock);
                for (auto& l : taken) {
                    lines.push_back(std::move(l));
                }
                if (lines.size() > 4000) {
                    lines.erase(lines.begin(), lines.begin() + (lines.size() - 4000));
                }
                milestones.assign(machine->reached().begin(), machine->reached().end());
            }
            std::lock_guard<std::mutex> g(lock);
            status = st == g2c::Interpreter::Stop::Budget ? "Stopped"
                     : st == g2c::Interpreter::Stop::Halted ? "Halted: " + machine->interp().haltReason() + " at " + machine->where()
                     : "Unimplemented instruction at " + machine->where();
            if (st != g2c::Interpreter::Stop::Budget) {
                const std::string stack = machine->backtrace(16);
                std::fprintf(stderr, "[guest] %s\n[guest] call stack:\n%s", status.c_str(), stack.c_str());
                g2c::logCritical("the game's CPU", status);
                // a report for the tester to send: where the game's CPU stopped, its registers and calls
                for (const auto& l : machine->takeLog()) g2c::crashLogLine(l);
                const g2c::CpuContext& c = machine->cpu();
                std::string details = "The game's CPU stopped: " + status + "\n\nWhere: " + machine->where() + "\n";
                char r[160];
                std::snprintf(r, sizeof r, "PC %08X  LR %08X  CTR %08X  CR %08X\n", c.pc, c.lr, c.ctr, c.crValue());
                details += r;
                for (int i = 0; i < 32; i += 4) {
                    std::snprintf(r, sizeof r, "r%-2d %08X  r%-2d %08X  r%-2d %08X  r%-2d %08X\n", i, c.gpr[i], i + 1, c.gpr[i + 1], i + 2, c.gpr[i + 2], i + 3, c.gpr[i + 3]);
                    details += r;
                }
                details += "\nThe game's call stack:\n" + stack;
                const std::filesystem::path report = g2c::writeCrashReport("The game's CPU stopped (" + machine->interp().haltReason() + ")", details);
                std::fprintf(stderr, "crash report: %s\n", report.string().c_str());
                // (G2C_NO_CRASH_BOX=1, tests: no box waiting for a click)
                const char* noBox = std::getenv("G2C_NO_CRASH_BOX");
                if (!report.empty() && !(noBox && std::string(noBox) != "0")) g2c::showCrashReportMessage("Cosmic Co-op stopped: the game's CPU halted.", report);
            }
            running = false;
        }); });
    }
    void halt() {
        stop = true;
        if (worker.joinable()) {
            worker.join();
        }
    }
    ~GuestRun() { halt(); }
};

// Gyro aiming, on gamepads with a gyroscope: turning the controller moves the pointer the way
// pointing a Wii Remote does. Whichever moved last, the gamepad (gyro or right stick) or the mouse,
// places the pointer. Center pointer (Controls; the right stick's click by default) puts it back in
// the middle.
struct GyroAim {
    bool enabled = false;  // the open gamepad has a gyroscope and it is switched on (gyro aiming)
    bool active = false;   // the gamepad moved the pointer more recently than the mouse
    float x = 0, y = 0;    // pointer from the gamepad, -1..1
    float sensitivity = 1.0f, deadzone = 0.015f;  // settings.ini gyro_sensitivity, gyro_deadzone
    Uint64 lastNs = 0;
    Uint64 gyroMovedNs = 0;  // when the gyro last moved the pointer (aim assist stays off for a second after)
    float biasPitch = 0, biasYaw = 0;  // the gyro's resting drift, learned while the controller is still
    bool accel = false;                // the open gamepad has an accelerometer (shake to spin)
    float lastAcc[3] = {};
    bool haveAcc = false;
    Uint64 shakeUntilNs = 0;           // a shake counts as Spin until then
};

// Free camera (Settings > Gameplay) with the mouse: while the middle button is held over the picture
// in play, moving the mouse turns the camera. The arrow is hidden and held (relative mode), the
// pointer stays where the drag began, and the arrow comes back there.
struct MouseCam {
    bool dragging = false;
    float startX = 0, startY = 0;  // window points where the drag began
    float px = 0, py = 0;          // the pointer (-1..1) then
};
constexpr float kMouseCamRadPerPixel = 0.0045f;

// The free camera takes turns now: on, in 3D play, not in a menu.
bool freeCamTakesTurns(const g2c::Machine* machine) {
    return machine && machine->freeCamLive.load(std::memory_order_relaxed) &&
           g2c::Machine::pointerModeIsPlay(machine->pointerMode.load(std::memory_order_relaxed));
}

// The mouse's turn (pixels, +y down) to the runtime, which takes it once a frame.
void addMouseCamTurn(g2c::PadInput& pad, float dx, float dy) {
    auto add = [](std::atomic<float>& a, float v) {
        float cur = a.load(std::memory_order_relaxed);
        while (!a.compare_exchange_weak(cur, cur + v, std::memory_order_relaxed)) {
        }
    };
    add(pad.camMouseX, dx * kMouseCamRadPerPixel);
    add(pad.camMouseY, -dy * kMouseCamRadPerPixel);  // mouse up looks up
}

// Picture shape for the aspect ratio setting: a fixed one, or the window's own (4:3 to 32:9).
float viewAspect(const g2c::LauncherSettings& settings, int ww, int wh) {
    const float fixed = g2c::aspectRatioValue(settings.aspectRatio);
    const float a = fixed > 0 ? fixed : (ww > 0 && wh > 0 ? static_cast<float>(ww) / wh : 16.0f / 9.0f);
    return std::clamp(a, 4.0f / 3.0f, 32.0f / 9.0f);
}

// The "<N> FPS" counter: pictures put on the window, counted per second.
int gFpsPresented = 0, gFpsShown = 0;
Uint64 gFpsSince = 0;

// Keyboard / gamepad / mouse -> Wii Remote + Nunchuk (channel 0), through the player's binds.
// Mouse over the game view = pointer. In the game's menus (pause, yes/no, file select...) left
// click is A and right click B; in play the mouse buttons press what the binds say (by default
// left click B: Star Bits, Yoshi's tongue; right click A: Pull Stars, and whatever else takes A at
// the pointer). Esc is a second Pause (+) key
// unless an action is bound to it.
// Gamepad left stick = Nunchuk stick, right stick or gyro = pointer (the free camera turns with the D-Pad);
// with rightStickCamera the right stick presses the D-Pad instead.
void updatePad(g2c::PadInput& pad, SDL_Gamepad* gp, GyroAim& aim, bool viewHovered, float mx, float my, const g2c::InputBinds& binds, const bool* keys,
               bool rightStickCamera, bool rumble, g2c::Machine* machine = nullptr) {
    using B = g2c::InputBinds;
    auto held = [&](int action) {
        const int k = binds.key[action];
        if (k > SDL_SCANCODE_UNKNOWN && k < SDL_SCANCODE_COUNT && keys[k]) return true;
        if (!gp) return false;
        const int c = binds.pad[action];
        if (c == B::kPadLeftTrigger) return SDL_GetGamepadAxis(gp, SDL_GAMEPAD_AXIS_LEFT_TRIGGER) > 16384;
        if (c == B::kPadRightTrigger) return SDL_GetGamepadAxis(gp, SDL_GAMEPAD_AXIS_RIGHT_TRIGGER) > 16384;
        return c != B::kNoPad && SDL_GetGamepadButton(gp, static_cast<SDL_GamepadButton>(c));
    };
    g2c::u32 b = 0;
    bool mouseSpin = false;
    auto on = [&](int action, g2c::u32 bit) { if (held(action)) b |= bit; };
    on(B::A, 0x800), on(B::B, 0x400), on(B::Z, 0x2000), on(B::C, 0x4000);
    on(B::Plus, 0x10), on(B::Minus, 0x1000), on(B::Home, 0x8000), on(B::One, 0x200), on(B::Two, 0x100);
    on(B::DpadUp, 0x8), on(B::DpadDown, 0x4), on(B::DpadLeft, 0x1), on(B::DpadRight, 0x2);
    if (viewHovered) {
        const SDL_MouseButtonFlags mouse = SDL_GetMouseState(nullptr, nullptr);
        const bool play = machine && g2c::Machine::pointerModeIsPlay(machine->pointerMode.load(std::memory_order_relaxed));
        if (!play) {
            if (mouse & SDL_BUTTON_LMASK) b |= 0x800;
            if (mouse & SDL_BUTTON_RMASK) b |= 0x400;
        } else {
            const SDL_MouseButtonFlags masks[B::kMouseButtons] = {SDL_BUTTON_LMASK, SDL_BUTTON_RMASK, SDL_BUTTON_MMASK, SDL_BUTTON_X1MASK, SDL_BUTTON_X2MASK};
            for (int i = 0; i < B::kMouseButtons; i++) {
                if (!(mouse & masks[i])) continue;
                switch (binds.mouse[i]) {
                case B::A: b |= 0x800; break;
                case B::B: b |= 0x400; break;
                case B::Z: b |= 0x2000; break;
                case B::C: b |= 0x4000; break;
                case B::Spin: mouseSpin = true; break;
                case B::Plus: b |= 0x10; break;
                case B::Minus: b |= 0x1000; break;
                case B::One: b |= 0x200; break;
                case B::Two: b |= 0x100; break;
                case B::DpadUp: b |= 0x8; break;
                case B::DpadDown: b |= 0x4; break;
                case B::DpadLeft: b |= 0x1; break;
                case B::DpadRight: b |= 0x2; break;
                default: break;
                }
            }
        }
    }
    if (keys[SDL_SCANCODE_ESCAPE] && std::find(std::begin(binds.key), std::end(binds.key), SDL_SCANCODE_ESCAPE) == std::end(binds.key)) b |= 0x10;
    float sx = (held(B::StickRight) ? 1.0f : 0.0f) - (held(B::StickLeft) ? 1.0f : 0.0f);
    float sy = (held(B::StickUp) ? 1.0f : 0.0f) - (held(B::StickDown) ? 1.0f : 0.0f);
    bool shake = held(B::Spin) || mouseSpin;
    float px = viewHovered ? mx : 0.0f, py = viewHovered ? my : 0.0f;
    if (gp) {
        auto axis = [&](SDL_GamepadAxis a) { return SDL_GetGamepadAxis(gp, a) / 32767.0f; };
        const float lx = axis(SDL_GAMEPAD_AXIS_LEFTX), ly = -axis(SDL_GAMEPAD_AXIS_LEFTY);
        if (lx * lx + ly * ly > 0.04f) sx = lx, sy = ly;
        const Uint64 now = SDL_GetTicksNS();
        const float dt = aim.lastNs ? std::min(static_cast<float>(now - aim.lastNs) * 1e-9f, 0.1f) : 0.0f;
        aim.lastNs = now;
        // The gamepad takes the pointer over from where the mouse left it, and keeps it until the
        // mouse moves or clicks again.
        auto takeOver = [&] {
            if (!aim.active) aim.x = std::clamp(px, -1.0f, 1.0f), aim.y = std::clamp(py, -1.0f, 1.0f), aim.active = true;
        };
        if (aim.enabled) {
            float g[3];
            if (SDL_GetGamepadSensorData(gp, SDL_SENSOR_GYRO, g, 3)) {
                // rad/s around the controller's axes (SDL: right-handed, controller held flat):
                // g[0] pitch, positive when the far end tilts up; g[1] yaw, positive when it turns
                // left. So the pointer moves by -yaw horizontally and -pitch vertically (screen y
                // grows downwards). At sensitivity 1, about 0.6 rad (35 degrees) crosses half the screen.
                // A gyro at rest still reads a little: that drift is learned while the readings stay
                // small and taken off, and taking the pointer over from the mouse needs a deliberate
                // turn (0.25 rad/s), so a controller lying on the desk can't steal it.
                const float gain = 1.6f * aim.sensitivity;
                constexpr float kStill = 0.08f, kTakeOver = 0.25f;
                if (std::fabs(g[0] - aim.biasPitch) < kStill && std::fabs(g[1] - aim.biasYaw) < kStill) {
                    const float k = std::min(1.0f, dt * 0.5f);
                    aim.biasPitch += (g[0] - aim.biasPitch) * k, aim.biasYaw += (g[1] - aim.biasYaw) * k;
                }
                const float gp0 = g[0] - aim.biasPitch, gy1 = g[1] - aim.biasYaw;
                const float need = aim.active ? aim.deadzone : std::max(aim.deadzone, kTakeOver);
                const bool moving = std::fabs(gp0) > need || std::fabs(gy1) > need;
                const float yaw = moving && std::fabs(gy1) > aim.deadzone ? gy1 : 0.0f, pitch = moving && std::fabs(gp0) > aim.deadzone ? gp0 : 0.0f;
                if (yaw != 0.0f || pitch != 0.0f) {
                    takeOver();
                    aim.gyroMovedNs = now;
                    aim.x = std::clamp(aim.x - yaw * gain * dt, -1.0f, 1.0f);
                    aim.y = std::clamp(aim.y - pitch * gain * dt, -1.0f, 1.0f);
                }
            }
        }
        // Shaking a controller that has an accelerometer spins, like shaking the Wii Remote: a jolt
        // (the acceleration changing by more than 1.6 g between readings, or more than 2.4 g in
        // all) counts as Spin for 0.15 s.
        if (aim.accel) {
            float a[3];
            if (SDL_GetGamepadSensorData(gp, SDL_SENSOR_ACCEL, a, 3)) {
                constexpr float kG = 9.81f;
                const float mag = std::sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2]);
                float jolt = 0;
                if (aim.haveAcc) {
                    const float dx = a[0] - aim.lastAcc[0], dy = a[1] - aim.lastAcc[1], dz = a[2] - aim.lastAcc[2];
                    jolt = std::sqrt(dx * dx + dy * dy + dz * dz);
                }
                for (int i = 0; i < 3; i++) aim.lastAcc[i] = a[i];
                aim.haveAcc = true;
                if (jolt > 1.6f * kG || mag > 2.4f * kG) aim.shakeUntilNs = now + 150000000ull;
            }
            if (now < aim.shakeUntilNs) shake = true;
        }
        // The right stick moves the pointer like a cursor, and the pointer stays where it is left.
        // Speed rises with the square of the tilt past the deadzone; full tilt crosses the picture
        // in about a second (the pointer spans -1..1).
        const float rx = axis(SDL_GAMEPAD_AXIS_RIGHTX), ry = axis(SDL_GAMEPAD_AXIS_RIGHTY);
        // (the free camera turns with the D-Pad, not this stick: qol_hooks.cpp)
        pad.camX = pad.camY = 0.0f;
        // (as the camera stick it presses the D-Pad instead, past half way, and leaves the pointer alone)
        if (rightStickCamera) {
            if (rx < -0.5f) b |= 0x1;
            if (rx > 0.5f) b |= 0x2;
            if (ry > 0.5f) b |= 0x4;
            if (ry < -0.5f) b |= 0x8;
        }
        const float tilt = rightStickCamera ? 0.0f : std::sqrt(rx * rx + ry * ry);
        constexpr float kStickDeadzone = 0.2f, kStickSpeed = 2.2f;
        if (tilt > kStickDeadzone) {
            takeOver();
            const float t = (std::min(tilt, 1.0f) - kStickDeadzone) / (1.0f - kStickDeadzone);
            const float step = kStickSpeed * t * t * dt / tilt;
            aim.x = std::clamp(aim.x + rx * step, -1.0f, 1.0f);
            aim.y = std::clamp(aim.y + ry * step, -1.0f, 1.0f);
        }
        // Aim assist (Settings > Gameplay), only while the stick aims: not with the mouse, and not
        // within a second of the gyro moving the pointer. The runtime widens the targets' hit
        // radius; here the resting pointer drifts toward the nearest target it reported close by.
        if (machine) {
            const int level = machine->qolValue(g2c::Qol::AimAssist);
            const bool armed = level != 0 && aim.active && (aim.gyroMovedNs == 0 || now - aim.gyroMovedNs > 1000000000ull);
            machine->aimAssistArmed = armed;
            if (armed && tilt <= kStickDeadzone) {
                const float reach = level == 1 ? 0.10f : 0.16f, pull = level == 1 ? 4.0f : 8.0f;  // pointer units; per second
                float best = reach * reach, tx = 0, ty = 0;
                bool found = false;
                for (const auto& t : machine->aimTargets()) {
                    if (std::fabs(t[0]) > 1.0f || std::fabs(t[1]) > 1.0f) continue;  // just off screen
                    const float dx = t[0] - aim.x, dy = t[1] - aim.y, d = dx * dx + dy * dy;
                    if (d < best) best = d, tx = t[0], ty = t[1], found = true;
                }
                if (found) {
                    const float k = std::min(1.0f, pull * dt);
                    aim.x += (tx - aim.x) * k, aim.y += (ty - aim.y) * k;
                }
            }
        }
        if (aim.active) px = aim.x, py = aim.y;
    } else {
        pad.camX = pad.camY = 0.0f;
        if (machine) machine->aimAssistArmed = false;
    }
    if (gp) {
        const Uint16 strength = pad.rumble && rumble ? 0x6000 : 0;
        SDL_RumbleGamepad(gp, strength, strength, 100);
    }
    pad.buttons = b;
    pad.stickX = sx;
    pad.stickY = sy;
    pad.shake = shake;
    pad.pointerX = px;
    pad.pointerY = py;
}

g2c::WiiRemoteSettings wiiRemoteSettings(const g2c::LauncherSettings& s) {
    g2c::WiiRemoteSettings w;
    w.enabled = s.wiimote || std::getenv("G2C_WIIMOTE_SIM");
    w.pointer = s.wiimotePointer, w.sensitivity = s.wiimoteSensitivity, w.barAbove = s.wiimoteBarAbove;
    w.invertX = s.wiimoteInvertX, w.invertY = s.wiimoteInvertY, w.rumble = s.wiimoteRumble && s.rumble;
    return w;
}

// A real Wii Remote, on top of what updatePad made from the keyboard, mouse and gamepad: its buttons
// add to theirs, its Nunchuk's stick wins while it is pushed, its pointer wins while it has one (a
// remote pointed away from the sensor bar leaves the mouse's), and its acceleration goes to the game.
void mergeWiiRemote(g2c::PadInput& pad, const g2c::WiiRemoteState& r, bool tilt) {
    pad.remote = r.connected, pad.remoteTilt = r.connected && tilt, pad.remoteNunchuk = r.connected && r.nunchuk;
    if (!r.connected) return;
    pad.buttons = pad.buttons.load() | r.buttons;
    if (r.nunchuk && (r.stickX != 0.0f || r.stickY != 0.0f)) pad.stickX = r.stickX, pad.stickY = r.stickY;
    if (r.pointerValid) pad.pointerX = r.pointerX, pad.pointerY = r.pointerY;
    pad.accX = r.acc[0], pad.accY = r.acc[1], pad.accZ = r.acc[2];
    pad.nunAccX = r.nunchukAcc[0], pad.nunAccY = r.nunchukAcc[1], pad.nunAccZ = r.nunchukAcc[2];
    pad.horizonX = r.horizonX, pad.horizonY = r.horizonY, pad.dist = r.dist;
}

// G2C_VPAD=t:cmd,... (testing): a virtual gamepad, driven at t seconds after gameplay starts.
// Commands: attach, detach, lx/ly/rx/ry/lt/rt=<-1..1> (SDL axes: +y is down), <button>=0|1
// (south east west north back start lstick rstick lshoulder rshoulder up down left right), and
// gyro=<pitch>|<yaw>|<roll> in rad/s and acc=<x>|<y>|<z> in m/s2 (held until changed), and
// mdrag=<dx>|<dy>: a middle-button mouse drag of that many pixels a frame (the free camera; held
// until changed, 0|0 ends it).
struct VirtualPadTest {
    struct Step { double t; std::string cmd; };
    std::vector<Step> steps;
    float drag[2] = {};
    SDL_JoystickID id = 0;
    SDL_Joystick* joy = nullptr;
    float gyro[3] = {};
    float acc[3] = {0, -9.81f, 0};  // m/s2, held flat at rest
    bool sendGyro = false, sendAcc = false;  // only the sensors a script sets are fed (feeding both stalled SDL)

    void parse(const char* e) {
        SDL_SetHint(SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, "1");  // the test window may not have focus
        const std::string v = e;
        for (std::size_t p0 = 0; p0 < v.size();) {
            const std::size_t q = std::min(v.find(',', p0), v.size());
            const std::string item = v.substr(p0, q - p0);
            const std::size_t c = item.find(':');
            if (c != std::string::npos) steps.push_back({std::atof(item.substr(0, c).c_str()), item.substr(c + 1)});
            p0 = q + 1;
        }
    }
    void run(const std::string& cmd) {
        std::printf("[vpad] %s\n", cmd.c_str());
        std::fflush(stdout);
        if (cmd == "attach" && !joy) {
            SDL_VirtualJoystickDesc d;
            SDL_INIT_INTERFACE(&d);
            d.type = SDL_JOYSTICK_TYPE_GAMEPAD;
            d.naxes = SDL_GAMEPAD_AXIS_COUNT;
            d.nbuttons = SDL_GAMEPAD_BUTTON_DPAD_RIGHT + 1;
            d.axis_mask = (1u << SDL_GAMEPAD_AXIS_COUNT) - 1;
            d.button_mask = (1u << SDL_GAMEPAD_BUTTON_DPAD_RIGHT) * 2 - 1;
            static const SDL_VirtualJoystickSensorDesc sensorDescs[] = {{SDL_SENSOR_GYRO, 200.0f}, {SDL_SENSOR_ACCEL, 200.0f}};
            d.nsensors = 2;
            d.sensors = sensorDescs;
            d.name = "Galaxy2Coop test gamepad";
            id = SDL_AttachVirtualJoystick(&d);
            joy = id ? SDL_OpenJoystick(id) : nullptr;
            if (!joy) std::printf("[vpad] attach failed: %s\n", SDL_GetError());
            return;
        }
        if (cmd == "detach" && joy) {
            SDL_CloseJoystick(joy);
            SDL_DetachVirtualJoystick(id);
            joy = nullptr, id = 0;
            return;
        }
        const std::size_t eq = cmd.find('=');
        if (!joy || eq == std::string::npos) return;
        const std::string k = cmd.substr(0, eq), val = cmd.substr(eq + 1);
        const float f = static_cast<float>(std::atof(val.c_str()));
        static const std::pair<const char*, int> axes[] = {{"lx", SDL_GAMEPAD_AXIS_LEFTX}, {"ly", SDL_GAMEPAD_AXIS_LEFTY}, {"rx", SDL_GAMEPAD_AXIS_RIGHTX},
                                                            {"ry", SDL_GAMEPAD_AXIS_RIGHTY}, {"lt", SDL_GAMEPAD_AXIS_LEFT_TRIGGER}, {"rt", SDL_GAMEPAD_AXIS_RIGHT_TRIGGER}};
        static const std::pair<const char*, int> buttons[] = {{"south", SDL_GAMEPAD_BUTTON_SOUTH}, {"east", SDL_GAMEPAD_BUTTON_EAST}, {"west", SDL_GAMEPAD_BUTTON_WEST},
                                                               {"north", SDL_GAMEPAD_BUTTON_NORTH}, {"back", SDL_GAMEPAD_BUTTON_BACK}, {"start", SDL_GAMEPAD_BUTTON_START},
                                                               {"lstick", SDL_GAMEPAD_BUTTON_LEFT_STICK}, {"rstick", SDL_GAMEPAD_BUTTON_RIGHT_STICK},
                                                               {"lshoulder", SDL_GAMEPAD_BUTTON_LEFT_SHOULDER}, {"rshoulder", SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER},
                                                               {"up", SDL_GAMEPAD_BUTTON_DPAD_UP}, {"down", SDL_GAMEPAD_BUTTON_DPAD_DOWN},
                                                               {"left", SDL_GAMEPAD_BUTTON_DPAD_LEFT}, {"right", SDL_GAMEPAD_BUTTON_DPAD_RIGHT}};
        for (const auto& [n, a] : axes) {
            if (k == n) SDL_SetJoystickVirtualAxis(joy, a, static_cast<Sint16>(std::clamp(f, -1.0f, 1.0f) * 32767.0f));
        }
        for (const auto& [n, b] : buttons) {
            if (k == n) SDL_SetJoystickVirtualButton(joy, b, f != 0.0f);
        }
        if (k == "gyro") std::sscanf(val.c_str(), "%f|%f|%f", &gyro[0], &gyro[1], &gyro[2]), sendGyro = true;
        if (k == "acc") std::sscanf(val.c_str(), "%f|%f|%f", &acc[0], &acc[1], &acc[2]), sendAcc = true;
        if (k == "mdrag") std::sscanf(val.c_str(), "%f|%f", &drag[0], &drag[1]);
    }
    // Called every frame with the seconds since gameplay started (negative before).
    void update(double t) {
        while (!steps.empty() && t >= steps.front().t) {
            run(steps.front().cmd);
            steps.erase(steps.begin());
        }
        if (joy && (sendGyro || !sendAcc)) SDL_SendJoystickVirtualSensorData(joy, SDL_SENSOR_GYRO, SDL_GetTicksNS(), gyro, 3);
        if (joy && sendAcc) SDL_SendJoystickVirtualSensorData(joy, SDL_SENSOR_ACCEL, SDL_GetTicksNS(), acc, 3);
    }
};

}  // namespace

// Headless check: Galaxy2Coop --smoke <path to main.dol>  (exit code 0 = all pass)
int runHeadlessSmoke(const char* dolPath) {
    std::vector<g2c::u8> bytes;
    g2c::DolImage dol;
    std::string err;
    if (!g2c::read_file(dolPath, bytes) || !g2c::parse_dol(bytes, dol, err)) {
        g2c::logCritical("loading the game", std::string("cannot load ") + dolPath + " " + err);
        return 2;
    }
    const std::string hash = g2c::sha1_of_file(dolPath);
    std::printf("main.dol SHA-1 %s (%s)\n", hash.c_str(), hash == g2c::kExpectedDolSha1 ? "SB4E01 OK" : "MISMATCH");
    auto mem = std::make_unique<g2c::WiiMemory>();
    g2c::load_dol(dol, *mem);
    g2c_register_all();
    std::printf("registered %zu lifted functions; %s\n", g2c::registered_func_count(), g2c_lift_stats);
    int fails = 0;
    for (const auto& r : g2c::run_smoke_tests(*mem)) {
        std::printf("%s  %s  (%s)\n", r.pass ? "PASS" : "FAIL", r.name.c_str(), r.detail.c_str());
        fails += r.pass ? 0 : 1;
    }
    return fails ? 1 : 0;
}

// Benchmark report from the per-VI-frame samples; G2C_BENCH_FROM=<VI frame> skips loading.
void printBench(const g2c::Machine& m) {
    const char* fromEnv = std::getenv("G2C_BENCH_FROM");
    const g2c::u64 from = fromEnv ? std::strtoull(fromEnv, nullptr, 10) : 0;
    const double ms = g2c::prof::secondsPerTick() * 1000.0;
    std::vector<double> wall, cpu, gx, gpu, worker, waiting;
    for (const auto& f : m.frameSamples) {
        if (f.vi < from) continue;
        wall.push_back(f.wall * ms), cpu.push_back(f.cpu * ms), gx.push_back(f.gx * ms), gpu.push_back(f.gpuWait * ms);
        worker.push_back(f.worker * ms), waiting.push_back(f.wait * ms);
    }
    // G2C_FRAME_LOG=<file> (testing): every VI frame's sample as CSV, in milliseconds.
    if (const char* path = std::getenv("G2C_FRAME_LOG")) {
        if (std::FILE* f = std::fopen(path, "w")) {
            std::fprintf(f, "vi,wall,guest_cpu,gx_parse,gpu_wait,gx_worker,wait_for_gx,texture\n");
            for (const auto& s : m.frameSamples) {
                std::fprintf(f, "%llu,%.3f,%.3f,%.3f,%.3f,%.3f,%.3f,%.3f\n", static_cast<unsigned long long>(s.vi), s.wall * ms, s.cpu * ms, s.gx * ms, s.gpuWait * ms,
                             s.worker * ms, s.wait * ms, s.texture * ms);
            }
            std::fclose(f);
        }
    }
    if (wall.empty()) return;
    double total = 0;
    for (double v : wall) total += v;
    std::printf("[bench] %zu VI frames from %llu: %.1f FPS average (no frame limiter)\n", wall.size(), static_cast<unsigned long long>(from), 1000.0 * wall.size() / total);
    auto report = [](const char* name, std::vector<double>& v) {
        double sum = 0;
        for (double x : v) sum += x;
        std::sort(v.begin(), v.end());
        std::printf("[bench] %-10s avg %7.2f ms  median %7.2f  1%% worst %7.2f  max %7.2f\n", name, sum / v.size(), v[v.size() / 2], v[v.size() * 99 / 100], v.back());
    };
    report("frame", wall), report("guest CPU", cpu), report("GX parse", gx), report("GX worker", worker), report("wait for GX", waiting), report("GPU wait", gpu);
}

// The save the game used before save profiles: a dropped saves/GameData.bin, else profile N's
// NAND, else the older per-user location's.
fs::path oldGameData(const fs::path& saves, int profile) {
    std::error_code ec;
    const fs::path rel = g2c::saveFileRelativePath();
    // (a test's own saves folder, G2C_SAVES_DIR, never takes the per-user one)
    const fs::path legacy = std::getenv("G2C_SAVES_DIR") ? fs::path() : g2c::legacyNandRoot() / rel;
    for (const fs::path& p : {saves / "GameData.bin", saves / ("profile" + std::to_string(profile)) / rel, legacy})
        if (!p.empty() && fs::is_regular_file(p, ec)) return p;
    return {};
}

// Headless boot: Galaxy2Coop --boot <game_data dir> [million instructions]
int runHeadlessBoot(const char* dataDir, double millions) {
    g2c::Machine m;
    m.recordFrames = true;
    std::string err;
    // G2C_LOGO=1: build and use the Cosmic Co-op logo patch, as the launcher does.
    if (const char* logo = std::getenv("G2C_LOGO"); logo && std::string(logo) == "1") {
        const fs::path root = g2c::LogoResourceManager::defaultPatchRoot();
        if (g2c::LogoResourceManager::ensure(dataDir, root, err)) {
            m.patchRoots.push_back(root);
        } else {
            std::printf("[logo] %s; keeping the original logo\n", err.c_str());
        }
    }
    // G2C_MODS=1 (testing): the mods folder beside the executable served over the disc, as the
    // launcher does, so a costume archive (mods/ObjectData/Wario.arc) can be checked headless
    // (every mod in it on, in name order, but those in G2C_MODS_OFF=<name>|<name>)
    if (const char* mods = std::getenv("G2C_MODS"); mods && std::string(mods) == "1") {
        if (std::error_code ec; fs::is_directory(exeDir() / "mods", ec)) {
            m.patchRoots.push_back(exeDir() / "mods");
            const char* off = std::getenv("G2C_MODS_OFF");
            for (const fs::path& r : g2c::modRoots(g2c::listMods(exeDir() / "mods", fs::path(dataDir) / "files", "", off ? off : ""))) m.patchRoots.push_back(r);
        }
    }
    if (!m.boot(dataDir, exeDir() / "data" / "sb4e01_symbols.txt", err)) {
        g2c::logCritical("booting the game", err);
        return 2;
    }
    const auto budget = static_cast<g2c::u64>(millions * 1e6);
    g2c::u64 done = 0;
    auto st = g2c::Interpreter::Stop::Budget;
    // G2C_STARTUP=play|skip (testing): drive the launcher's startup flow headlessly, with the
    // intro played or skipped; G2C_STARTUP_SOLO=1 also picks "Play Solo" at the main menu.
    const char* startupMode = std::getenv("G2C_STARTUP");
    g2c::StartupSequenceManager startup;
    g2c::LauncherSettings startupSettings;
    startupSettings.playIntro = !(startupMode && std::string(startupMode) == "skip");
    g2c::AppState lastApp = g2c::AppState::Initializing;
    bool soloSent = false;
    // G2C_STARTUP_UNTIL=<state name>: stop 120 VI frames after the startup flow reaches it.
    const char* until = std::getenv("G2C_STARTUP_UNTIL");
    g2c::u64 untilVi = 0;
    while (done < budget) {
        if (until && !untilVi && std::string(g2c::appStateName(lastApp)) == until) untilVi = m.mmio().viFrames() + 120;
        if (untilVi && m.mmio().viFrames() >= untilVi) break;
        const g2c::u64 before = m.cpu().insns;
        if (startupMode) {
            startup.update(static_cast<g2c::GamePhase>(m.phase.load()), startupSettings, false, m.pad, m.mmio().viFrames());
            if (startup.state() != lastApp) {
                lastApp = startup.state();
                std::printf("[startup] %s at VI frame %llu\n", g2c::appStateName(lastApp), static_cast<unsigned long long>(m.mmio().viFrames()));
            }
            if (lastApp == g2c::AppState::MainMenu && !soloSent && std::getenv("G2C_STARTUP_SOLO") && startup.stateFrames() > 30) {
                startup.playSolo();
                soloSent = true;
                std::printf("[startup] Play Solo at VI frame %llu\n", static_cast<unsigned long long>(m.mmio().viFrames()));
            }
        }
        st = m.run(std::min<g2c::u64>(startupMode ? 3000000 : 50000000, budget - done));
        done += m.cpu().insns - before;
        for (const auto& line : m.takeLog()) {
            std::printf("%s\n", line.c_str());
        }
        if (st != g2c::Interpreter::Stop::Budget) {
            break;
        }
        const auto& gx = m.mmio().gx();
        std::printf("[run] %.0fM instructions, %llu VI frames, GX %llu draws / %llu DLs, %llu frames shown, at %s\n", m.cpu().insns / 1e6,
                    static_cast<unsigned long long>(m.mmio().viFrames()), static_cast<unsigned long long>(gx.drawCalls),
                    static_cast<unsigned long long>(gx.displayLists), static_cast<unsigned long long>(m.renderer().frameCount), m.where().c_str());
        std::fflush(stdout);
    }
    const char* why = st == g2c::Interpreter::Stop::Budget ? "budget" : st == g2c::Interpreter::Stop::Halted ? "halted" : "unimplemented";
    std::printf("[stop] %s after %llu instructions at %s\n", why, static_cast<unsigned long long>(m.cpu().insns), m.where().c_str());
    if (st == g2c::Interpreter::Stop::Unimplemented) {
        std::printf("[stop] instruction 0x%08X at %s\n", m.interp().lastUnimplementedWord(),
                    m.symbols().describe(m.interp().lastUnimplementedPc()).c_str());
    }
    if (st == g2c::Interpreter::Stop::Halted) {
        std::printf("[stop] %s\n%s", m.interp().haltReason().c_str(), m.backtrace().c_str());
    }
    std::printf("[stop] %s\n", m.mmio().ipcState().c_str());
    {
        const auto& c = m.cpu();
        std::printf("[stop] pc %08X lr %08X cr %08X f0 %a f1 %a f2 %a f3 %a\n", c.pc, c.lr, c.crValue(), c.fpr[0].ps0, c.fpr[1].ps0, c.fpr[2].ps0, c.fpr[3].ps0);
    }
    if (std::getenv("G2C_THREADS")) {
        std::printf("%s", m.threadDump().c_str());
    }
    {
        std::vector<std::pair<g2c::u64, int>> h;
        for (int k = 0; k < 65536; k++) if (g2c::gJitFallbackHist[k]) h.push_back({g2c::gJitFallbackHist[k], k});
        std::sort(h.rbegin(), h.rend());
        for (std::size_t i = 0; i < h.size() && i < 25; i++)
            std::printf("[jit] fallback %s (op %d sub %d): %llu\n", g2c::jitOpName(static_cast<g2c::u32>(h[i].second)).c_str(), h[i].second >> 10, h[i].second & 0x3FF,
                        static_cast<unsigned long long>(h[i].first));
    }
    std::printf("[prof] xf: %llu draws, %llu vertices, %llu light evaluations\n", (unsigned long long)g2c::gXfDraws, (unsigned long long)g2c::gXfVerts, (unsigned long long)g2c::gXfLightEvals);
    if (auto* gr = dynamic_cast<g2c::GpuRenderer*>(&m.renderer())) {
        std::printf("[prof] gpu: %llu flushes, %llu sync readbacks, %llu GPU copies, %.1f MB uploaded\n", (unsigned long long)gr->flushes,
                    (unsigned long long)gr->readbacks, (unsigned long long)gr->gpuCopies, gr->uploadBytes / 1048576.0);
        std::printf("[prof] %s\n", gr->specStats().c_str());
        std::printf("[prof] gpu uploads: %.1f MB vertices, %.1f MB indices, %.1f MB XF data, %.1f MB textures; %llu draws submitted\n",
                    gr->uploadVertexBytes / 1048576.0, gr->uploadIndexBytes / 1048576.0, gr->uploadXfBytes / 1048576.0, gr->uploadTextureBytes / 1048576.0,
                    static_cast<unsigned long long>(gr->drawsSubmitted));
    }
    printBench(m);
    for (int b = 0; b < g2c::prof::Count; b++) {
        std::printf("[prof] %-30s %8.2f s\n", g2c::prof::kNames[b], g2c::prof::ticks(static_cast<g2c::prof::Bucket>(b)) * g2c::prof::secondsPerTick());
    }
    std::printf("[stop] VI frames %llu (%.0f%% of guest time idle-skipped); MMIO accesses:", static_cast<unsigned long long>(m.mmio().viFrames()),
                m.cpu().insns ? 100.0 * m.idleSkipped() / m.cpu().insns : 0.0);
    for (const auto& [k, v] : m.mmio().regionAccesses()) {
        std::printf(" %s=%llu", k.c_str(), static_cast<unsigned long long>(v));
    }
    std::printf("\n");
    return st == g2c::Interpreter::Stop::Budget ? 0 : 1;
}

namespace g2c {
int runJitSelfTest(u32 iterations);
}

// --startup-selftest: walks the startup state machine through a first boot and a return to the
// title after a level (slow to reach in the real game) and checks the launcher's decisions.
int runStartupSelfTest() {
    g2c::StartupSequenceManager m;
    g2c::LauncherSettings s;
    s.playIntro = true;
    g2c::PadInput pad;
    g2c::u64 vi = 1;
    int failures = 0;
    auto step = [&](g2c::GamePhase p, bool skip, g2c::AppState want, bool wantSkipping, const char* what) {
        for (int i = 0; i < 3; i++) m.update(p, s, skip && i == 0, pad, vi += 2);
        const bool ok = m.state() == want && m.skipping() == wantSkipping;
        std::printf("%s %s: state %s, skipping %d\n", ok ? "ok  " : "FAIL", what, g2c::appStateName(m.state()), m.skipping() ? 1 : 0);
        failures += ok ? 0 : 1;
    };
    using P = g2c::GamePhase;
    using A = g2c::AppState;
    step(P::Boot, false, A::Initializing, false, "boot");
    step(P::Strap, false, A::Initializing, false, "strap");
    step(P::Intro, false, A::Intro, false, "first intro plays");
    step(P::Intro, true, A::Intro, true, "skip key hides the intro");
    step(P::TitleReveal, false, A::TitleReveal, false, "title reveal");
    step(P::Title, false, A::MainMenu, false, "main menu");
    step(P::InGame, false, A::Game, false, "in game");
    step(P::Intro, false, A::Intro, true, "no intro replay after a level");
    step(P::Title, false, A::MainMenu, false, "back at the menu");
    g2c::StartupSequenceManager off;
    s.playIntro = false;
    off.update(P::Intro, s, false, pad, vi += 2);
    const bool offOk = off.skipping();
    std::printf("%s intro off: skipping %d\n", offOk ? "ok  " : "FAIL", off.skipping() ? 1 : 0);
    failures += offOk ? 0 : 1;
    std::printf("%d failure(s)\n", failures);
    return failures ? 1 : 0;
}

// --render-layout <game_data> <archive under files/> <out.png> [anim[,anim2]] [frame] [pane]:
// draws one of the game's layouts offscreen (2x, software renderer) to check the layout runtime.
int runRenderLayout(int argc, char** argv) {
    const fs::path data = argv[2];
    const std::string arcRel = argv[3];
    const fs::path out = argv[4];
    const std::string anims = argc > 5 ? argv[5] : "";
    const float frame = argc > 6 ? static_cast<float>(std::atof(argv[6])) : 0.0f;
    const std::string paneName = argc > 7 ? argv[7] : "";
    SDL_Surface* surf = SDL_CreateSurface(1216, 912, SDL_PIXELFORMAT_ABGR8888);
    SDL_Renderer* r = surf ? SDL_CreateSoftwareRenderer(surf) : nullptr;
    if (!r) {
        std::fprintf(stderr, "cannot create a software renderer: %s\n", SDL_GetError());
        return 1;
    }
    SDL_SetRenderDrawColor(r, 40, 60, 110, 255);
    SDL_RenderClear(r);
    g2c::lyt::ResourceCache cache;
    cache.loadFonts(data / "files" / "LocalizeData" / "UsEnglish" / "LayoutData" / "Font.arc");
    auto arc = cache.archive(data / "files" / arcRel);
    g2c::lyt::LayoutInstance inst;
    const std::string base = fs::path(arcRel).stem().string();
    if (!inst.load(arc, base + ".brlyt")) {
        std::fprintf(stderr, "cannot load %s\n", arcRel.c_str());
        return 1;
    }
    for (std::size_t i = 0; i < anims.size();) {
        std::size_t j = anims.find(',', i);
        if (j == std::string::npos) j = anims.size();
        if (const auto* a = inst.anim(anims.substr(i, j - i))) a->apply(inst.layout, frame);
        else std::fprintf(stderr, "no animation %s\n", anims.substr(i, j - i).c_str());
        i = j + 1;
    }
    g2c::SdlRendererCanvas sc(r);
    g2c::lyt::Renderer lr(&sc);
    lr.draw(inst.layout, cache.forArchive(arc), {608.0f, 456.0f, 2.0f}, paneName.empty() ? nullptr : inst.layout.find(paneName));
    SDL_FlushRenderer(r);
    std::vector<g2c::u32> px(static_cast<std::size_t>(surf->w) * surf->h);
    for (int y = 0; y < surf->h; y++) std::memcpy(&px[static_cast<std::size_t>(y) * surf->w], static_cast<const char*>(surf->pixels) + y * surf->pitch, surf->w * 4);
    g2c::writePng(out.string(), static_cast<g2c::u32>(surf->w), static_cast<g2c::u32>(surf->h), px);
    SDL_DestroyRenderer(r);
    SDL_DestroySurface(surf);
    return 0;
}

// --render-party-result <game_data> <out.png> <text> <won 0/1> <ms>: Hide and Seek's round-end words (the
// race's Goal or Lose look) `ms` into the end, offscreen (2x, software renderer)
int runRenderPartyResult(char** argv) {
    SDL_Surface* surf = SDL_CreateSurface(1216, 912, SDL_PIXELFORMAT_ABGR8888);
    SDL_Renderer* r = surf ? SDL_CreateSoftwareRenderer(surf) : nullptr;
    if (!r) {
        std::fprintf(stderr, "cannot create a software renderer: %s\n", SDL_GetError());
        return 1;
    }
    SDL_SetRenderDrawColor(r, 40, 60, 110, 255);
    SDL_RenderClear(r);
    g2c::SdlRendererCanvas sc(r);
    g2c::PartyResult pr;
    if (!pr.init(argv[2], &sc)) {
        std::fprintf(stderr, "cannot load the race layout\n");
        return 1;
    }
    pr.drawAt({608.0f, 456.0f, 2.0f}, argv[4], std::atoi(argv[5]) != 0, static_cast<float>(std::atof(argv[6])));
    SDL_FlushRenderer(r);
    std::vector<g2c::u32> px(static_cast<std::size_t>(surf->w) * surf->h);
    for (int y = 0; y < surf->h; y++) std::memcpy(&px[static_cast<std::size_t>(y) * surf->w], static_cast<const char*>(surf->pixels) + y * surf->pitch, surf->w * 4);
    g2c::writePng(argv[3], static_cast<g2c::u32>(surf->w), static_cast<g2c::u32>(surf->h), px);
    SDL_DestroyRenderer(r);
    SDL_DestroySurface(surf);
    return 0;
}

// G2C_GUI_STATS: frame-time lows (G2C_FRAME_TIMES=<file> also writes every VI frame's time, in ms, one
// a line), JIT exits, hook calls, the functions compiled code leaves most often for, and interpreter
// fallbacks by instruction, a frame, since the last call.
static void printPerfStats(g2c::Machine& m) {
    g2c::Machine::PerfStats ps = m.takePerfStats();
    if (ps.frameMs.empty()) return;
    const double frames = static_cast<double>(ps.frameMs.size());
    {
        static FILE* const out = [] { const char* e = std::getenv("G2C_FRAME_TIMES"); return e ? std::fopen(e, "w") : nullptr; }();
        if (out) {
            for (float ms : ps.frameMs) std::fprintf(out, "%.3f\n", ms);
            std::fflush(out);
        }
        std::vector<float> f = ps.frameMs;
        std::sort(f.begin(), f.end());
        double sum = 0;
        for (float v : f) sum += v;
        auto pct = [&](double p) { return f[std::min(f.size() - 1, static_cast<std::size_t>(std::ceil(p * static_cast<double>(f.size()))) - 1)]; };
        std::printf("[gui] frame times: avg %.2f ms, 1%% low %.2f ms, 0.1%% low %.2f ms, worst %.2f ms (%zu frames)\n", sum / frames, pct(0.99), pct(0.999), f.back(), f.size());
    }
    g2c::u64 exits = 0, hooks = 0, fallbacks = 0;
    for (g2c::u64 e : ps.exits) exits += e;
    for (const auto& [a, n] : ps.hookCalls) hooks += n;
    for (const auto& [a, n] : ps.fallbacks) fallbacks += n;
    std::printf("[gui] a frame: %.0f JIT exits (%.0f to a hook, %.0f for timing, %.0f for the interpreter, %.0f other), %.0f hook calls, %.0f interpreter fallbacks, %.0f instructions interpreted, %.0f gather-pipe writes, %.0f KB of GX in %.0f handovers\n",
                exits / frames, ps.exits[g2c::Interpreter::ExitHook] / frames, ps.exits[g2c::Interpreter::ExitTime] / frames, ps.exits[g2c::Interpreter::ExitInterp] / frames,
                ps.exits[g2c::Interpreter::ExitOther] / frames, hooks / frames, fallbacks / frames, ps.steps / frames, ps.gatherWrites / frames, ps.gxBytes / frames / 1024.0, ps.gxBatches / frames);
    // Counts summed per guest function, the largest first.
    auto top = [&](const std::unordered_map<g2c::u32, g2c::u64>& counts, const char* what, std::size_t n, bool byFunction) {
        std::unordered_map<std::string, g2c::u64> by;
        for (const auto& [a, c] : counts) {
            std::string name;
            if (!byFunction) name = g2c::jitOpName(a);
            else if (const g2c::FuncSym* fs = m.symbols().containing(a)) name = fs->name;
            else {
                char b[16];
                std::snprintf(b, sizeof b, "0x%08X", a);
                name = b;
            }
            by[name] += c;
        }
        std::vector<std::pair<g2c::u64, std::string>> v;
        for (auto& [k, c] : by) v.push_back({c, k});
        std::sort(v.rbegin(), v.rend());
        std::string line = std::string("[gui] ") + what + " a frame:";
        for (std::size_t i = 0; i < v.size() && i < n; i++) {
            char b[32];
            std::snprintf(b, sizeof b, " %.0f", v[i].first / frames);
            line += (i ? "," : "") + std::string(" ") + v[i].second + b;
        }
        std::printf("%s\n", line.c_str());
    };
    top(ps.hookCalls, "hook calls by function", 10, true);
    top(ps.blockEntries, "dispatcher entries (after a JIT exit) by function", 10, true);
    top(ps.fallbacks, "interpreter fallbacks by instruction", 12, false);
}

static int runMain(int argc, char** argv) {
    // --net-lag <ms>, --net-loss <percent> (testing): an internet connection simulated in co-op (what this
    // copy receives held, and lost; CoopNet::setNetSim), as G2C_NET_LAG / G2C_NET_LOSS
    for (int i = 1; i + 1 < argc; i++) {
        const std::string a = argv[i];
        if (a == "--net-lag" || a == "--net-loss") {
#ifdef _WIN32
            _putenv_s(a == "--net-lag" ? "G2C_NET_LAG" : "G2C_NET_LOSS", argv[i + 1]);
#else
            setenv(a == "--net-lag" ? "G2C_NET_LAG" : "G2C_NET_LOSS", argv[i + 1], 1);
#endif
        }
    }
    g2c::hostPerfInit();
#ifdef _WIN32
    {
        // Full speed in the background too: Windows 11 otherwise moves a window that isn't in front
        // to the efficiency cores (EcoQoS) and slows its timers, and the game (an emulated Wii, a
        // frame every 16.7 ms) falls far behind. A second copy for co-op on one PC, or a game left
        // behind another window, played at 40 frames a second.
        PROCESS_POWER_THROTTLING_STATE pt{};
        pt.Version = PROCESS_POWER_THROTTLING_CURRENT_VERSION;
        pt.ControlMask = PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
        pt.StateMask = 0;  // off
        SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &pt, sizeof pt);
    }
#endif
    if (argc == 2 && std::string(argv[1]) == "--startup-selftest") {
        return runStartupSelfTest();
    }
    if (argc >= 5 && std::string(argv[1]) == "--render-layout") {
        return runRenderLayout(argc, argv);
    }
    if (argc >= 7 && std::string(argv[1]) == "--render-party-result") {
        return runRenderPartyResult(argv);
    }
    if (argc >= 6 && std::string(argv[1]) == "--render-party-board") {
        return g2c::runRenderPartyBoard(argv);
    }
    // --make-logo <game_data dir> <patch root> [preview.png]: build the Cosmic Co-op logo patch.
    if ((argc == 4 || argc == 5) && std::string(argv[1]) == "--make-logo") {
        std::string err;
        if (!g2c::LogoResourceManager::ensure(argv[2], argv[3], err, argc == 5 ? fs::path(argv[4]) : fs::path())) {
            std::fprintf(stderr, "make-logo failed: %s\n", err.c_str());
            return 1;
        }
        std::printf("logo written to %s\n", (fs::path(argv[3]) / "LayoutData" / "TitleLogo.arc").string().c_str());
        return 0;
    }
    if ((argc == 3 || argc == 4) && std::string(argv[1]) == "--boot") {
        return runHeadlessBoot(argv[2], argc == 4 ? std::atof(argv[3]) : 200.0);
    }
    // --diagnose (Diagnose.bat): writes diagnose.txt next to the game, for a player whose game
    // misbehaves on their machine: the machine, the CPU code check (the game's translated code
    // against its reference, on this CPU) and whether each graphics mode starts here. No game data needed.
    if (argc == 2 && std::string(argv[1]) == "--diagnose") {
        const fs::path out = exeDir() / "diagnose.txt";
        if (!std::freopen(out.string().c_str(), "w", stdout)) return 1;
        std::printf("Cosmic Co-op %s diagnosis\n%s\n", g2c::buildLabel(), g2c::systemInfo().c_str());
        int problems = 0;
        std::printf("CPU code check:\n");
        std::fflush(stdout);
        const int jit = g2c::runJitSelfTest(20000);
        std::printf("CPU code check: %s\n\n", jit ? "PROBLEM (the lines above say where)" : "OK");
        problems += jit ? 1 : 0;
        if (!SDL_Init(SDL_INIT_VIDEO)) {
            std::printf("Graphics: PROBLEM, the video system didn't start (%s)\n", SDL_GetError());
            problems++;
        } else {
            int started = 0;
            for (const char* want : {"vulkan", "direct3d12"}) {
                g2c::GpuRenderer::setPreferredDriver(want);
                std::string got, err;
                SDL_GPUDevice* dev = g2c::GpuRenderer::openDevice(got, err);
                const bool ok = dev && got == want;
                std::printf("Graphics mode %s: %s%s%s\n", want, ok ? "OK" : "did not start", !ok && !err.empty() ? ": " : "", !ok ? err.c_str() : "");
                started += ok ? 1 : 0;
                if (dev) SDL_DestroyGPUDevice(dev);
            }
            if (!started) std::printf("Graphics: PROBLEM, no graphics mode starts on this machine (update the graphics driver)\n"), problems++;
            SDL_Quit();
        }
        std::printf("\nResult: %s\n", problems ? "PROBLEMS FOUND. Please send this file to the developers." : "no problem found. If the game still misbehaves, send this file and log.txt.");
        std::fflush(stdout);
        return problems ? 1 : 0;
    }
    if (argc >= 2 && std::string(argv[1]) == "--jit-selftest") {
        if (!g2c::hashSelfCheck()) {
            std::fprintf(stderr, "hashBytes64 self-check failed\n");
            return 1;
        }
        return g2c::runJitSelfTest(argc >= 3 ? static_cast<g2c::u32>(std::atoi(argv[2])) : 200000);
    }
    if (argc == 3 && std::string(argv[1]) == "--smoke") {
        return runHeadlessSmoke(argv[2]);
    }
    // --extract-rvz <file.rvz> <output folder> [game id]: extract a disc image (any Wii game).
    if ((argc == 4 || argc == 5) && std::string(argv[1]) == "--extract-rvz") {
        std::string err;
        std::size_t files = 0;
        if (!g2c::extractRvz(argv[2], argv[3], argc == 5 ? argv[4] : "", "", [&](std::size_t done, std::size_t, const std::string&) { files = done; }, err)) {
            std::fprintf(stderr, "extract failed: %s\n", err.c_str());
            return 1;
        }
        std::printf("extracted %zu files\n", files);
        return 0;
    }
    // --dump-item-icons <folder> (testing): the power-up bar's item pictures, rendered from the disc, as PNGs.
    if (argc >= 3 && std::string(argv[1]) == "--dump-item-icons") {
        for (const auto& [name, tint] : g2c::kItemIconModels) {
            std::string log;
            const g2c::ItemIcon icon = g2c::renderItemIcon(exeDir() / "game_data" / "files", name, 128, tint, &log);
            std::printf("%s\n", log.c_str());
            if (!icon.rgba.empty()) g2c::writePng((fs::path(argv[2]) / (std::string(name) + std::to_string(tint) + ".png")).string(), icon.w, icon.h, icon.rgba);
        }
        return 0;
    }
    // Save profiles from the command line (scripts, tests): --new-profile <name> [--skip-prologue]
    // [--id <id>], --import-gamedata <GameData.bin>, --list-profiles. G2C_SAVES_DIR picks the saves folder.
    if (argc >= 2 && (std::string(argv[1]) == "--new-profile" || std::string(argv[1]) == "--import-gamedata" || std::string(argv[1]) == "--list-profiles")) {
        const fs::path saves = g2c::savesFolder(exeDir());
        g2c::SaveProfiles profiles(saves);
        g2c::SaveProfiles::loadGreenStars(exeDir() / "game_data" / "files");
        std::vector<std::string> log;
        profiles.migrateOnce(oldGameData(saves, 1), log);
        for (const std::string& l : log) std::printf("%s\n", l.c_str());
        const std::string cmd = argv[1];
        std::string err;
        if (cmd == "--new-profile" && argc >= 3) {
            bool skip = false;
            std::string id;
            for (int i = 3; i < argc; i++) {
                if (std::string(argv[i]) == "--skip-prologue") skip = true;
                if (std::string(argv[i]) == "--id" && i + 1 < argc) id = argv[++i];
            }
            const std::string made = profiles.create(argv[2], skip, err, nullptr, id);
            if (made.empty()) return std::fprintf(stderr, "%s\n", err.c_str()), 1;
            std::printf("%s\n", made.c_str());
            return 0;
        }
        if (cmd == "--import-gamedata" && argc >= 3) {
            std::ifstream f(argv[2], std::ios::binary);
            const std::string bytes((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
            const std::vector<std::string> ids = profiles.importGameData(bytes, "Imported", err);
            if (ids.empty()) return std::fprintf(stderr, "%s\n", err.c_str()), 1;
            for (const std::string& id : ids) std::printf("%s\n", id.c_str());
            return 0;
        }
        for (const g2c::SaveProfile& pr : profiles.list())
            std::printf("%s\t%s\t%d stars\t%d green\t%s\t%s\n", pr.id.c_str(), pr.name.c_str(), pr.stars, pr.greenStars, pr.started ? "started" : "new",
                        g2c::describeLastPlayed(pr.lastPlayed).c_str());
        return 0;
    }
    if (argc == 2 && std::string(argv[1]) == "--room-servers-selftest") {  // fetch the room-server list, print the one in use; no window
        const fs::path settingsFile = g2c::LauncherSettings::defaultPath();
        g2c::LauncherSettings st;
        st.load(settingsFile);
        g2c::roomServersInit(settingsFile.parent_path() / "room_servers.txt", true);
        std::printf("room servers: %s\n", st.roomServers().c_str());
        return 0;
    }
    if (argc == 3 && std::string(argv[1]) == "--update-selftest") return g2c::updateSelftest(argv[2]);  // check + install into a folder, no relaunch
    if (argc == 3 && std::string(argv[1]) == "--import") {
        // Headless first-boot import (same path as the launcher's folder picker).
        g2c::GameDataImporter importer(exeDir() / "game_data");
        importer.start(argv[2]);
        while (importer.busy()) {
            SDL_Delay(20);
        }
        std::printf("%s\n", importer.message().c_str());
        return importer.state() == g2c::GameDataImporter::State::Done && importer.hasValidGameData() ? 0 : 1;
    }
    // A paired Wii Remote is read by wii_remote.cpp: SDL's own driver would set its reporting mode too
    SDL_SetHint(SDL_HINT_JOYSTICK_HIDAPI_WII, "0");
    if (!SDL_Init(SDL_INIT_VIDEO | SDL_INIT_GAMEPAD)) {
        return startupError("starting SDL", SDL_GetError(), 1);
    }
    int winW = 1280, winH = 720;
    if (const char* e = std::getenv("G2C_WINDOW_SIZE")) std::sscanf(e, "%dx%d", &winW, &winH);  // testing
    // G2C_WINDOW_POS=x,y (testing: copies side by side, or off the screen): the window is made hidden,
    // placed, and shown without taking the focus, so test copies don't jump over what the user is doing
    const char* winPos = std::getenv("G2C_WINDOW_POS");
    if (winPos) SDL_SetHint(SDL_HINT_WINDOW_ACTIVATE_WHEN_SHOWN, "0");
    SDL_Window* window = SDL_CreateWindow("Cosmic Co-op", winW, winH, SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY | (winPos ? SDL_WINDOW_HIDDEN : 0));
    if (window == nullptr) {
        return startupError("making the window", SDL_GetError(), 1);
    }
    if (winPos) {
        int x = 0, y = 0;
        if (std::sscanf(winPos, "%d,%d", &x, &y) == 2) SDL_SetWindowPosition(window, x, y);
        SDL_ShowWindow(window);
    }

    g2c::GameDataImporter importer(exeDir() / "game_data");
    FolderPick pick;
    // G2C_FIRSTRUN_PICK=<file or folder> (testing): as if it were dropped on the first-run screen.
    if (const char* e = std::getenv("G2C_FIRSTRUN_PICK")) pick.path = std::string(e);
    BootState boot;
    GuestRun guest;
    g2c::Canvas2D::Texture* cpuPicture = nullptr;  // pictures that come through the CPU (frame dumps, software renderer)
    g2c::u64 gameTexFrame = ~0ull;
    SDL_Gamepad* gamepad = nullptr;
    // Button icons: the last kind of device used (Settings > Gameplay "Button icons: Auto").
    bool lastUsedKeyboard = true;
    GyroAim aim;
    bool viewHovered = false;
    // Online co-op: the player list, while its key (Tab) is held (G2C_SHOW_PLAYERS=1, testing: always)
    bool playerListHeld = false;
    // The co-op chat box: while it is open the keyboard goes to the box and nothing else (chatAllowed: last frame's
    // "in a session, in the game"); chatSwallow is the key that opened or closed it, ignored until it comes up.
    bool chatOpen = false, chatAllowed = false;
    int chatSwallow = SDL_SCANCODE_UNKNOWN;
    // The power-up bar (the solo switcher's picker): Plus opens it, and it takes A, B and Plus while open.
    bool powerBar = false, powerBarPlusDown = false, powerBarBDown = false, powerBarClick = false;  // (the click kept for the next drawn frame)
    bool powerBarToggle = false;  // the Power-up bar control was pressed (key, gamepad button or mouse button)
    static const bool showPlayers = std::getenv("G2C_SHOW_PLAYERS") != nullptr;
    float pointerX = 0, pointerY = 0;
    MouseCam mouseCam;  // the free camera's middle-button drag
    auto endMouseCam = [&] {
        if (!mouseCam.dragging) return;
        mouseCam.dragging = false;
        SDL_SetWindowRelativeMouseMode(window, false);
        SDL_WarpMouseInWindow(window, mouseCam.startX, mouseCam.startY);  // the arrow back where the drag began
    };
    bool haveData = importer.hasValidGameData();
    if (haveData) {
        bootGame(boot, importer.gameDataDir());
    }
    // Launcher settings (window mode, intro, logo, menu memory).
    g2c::LauncherSettings settings;
    const fs::path settingsPath = g2c::LauncherSettings::defaultPath();
    g2c::installCrashReport(settingsPath.parent_path() / "crashes");  // crash-<time>.txt and .dmp
    // Critical errors (runtime/critical.hpp) go to log.txt and the crash report's last lines. An exception
    // nothing caught, or one that ends a thread the game needs, gets a crash report naming it.
    g2c::setCriticalSink(writeCriticalLine);
    g2c::setFatalHandler([](const std::string& where, const std::string& what) {
        const fs::path report = g2c::writeCrashReport("Cosmic Co-op stopped: an error in " + where, "An exception ended " + where + ":\n" + what + "\n");
        const char* noBox = std::getenv("G2C_NO_CRASH_BOX");
        if (!report.empty() && !(noBox && std::string(noBox) != "0")) g2c::showCrashReportMessage("Cosmic Co-op stopped: an error in " + where + ".", report);
    });
    g2c::installTerminateHandler();
    if (std::getenv("G2C_CRASH_TEST")) *static_cast<volatile int*>(nullptr) = 1;  // testing the crash report
    // G2C_THROW_TEST=main|thread|job (testing): an exception on the main thread, on a thread the game
    // needs, or in an optional job
    if (const char* e = std::getenv("G2C_THROW_TEST")) {
        const std::string k = e;
        if (k == "main") throw std::runtime_error("G2C_THROW_TEST on the main thread");
        if (k == "thread") std::thread([] { g2c::guardedThread("a test thread", [] { throw std::out_of_range("G2C_THROW_TEST on a needed thread"); }); }).join();
        if (k == "job") std::thread([] { g2c::guarded("a test job", [] { throw std::runtime_error("G2C_THROW_TEST in an optional job"); }); }).join();
    }
    // G2C_WIIMOTE_SELFTEST=1 (testing): the Wii Remote's report parsing and pointer, on made-up reports
    if (std::getenv("G2C_WIIMOTE_SELFTEST")) {
        std::string report;
        const bool ok = g2c::WiiRemote::selfTest(report);
        std::printf("%s%s\n", report.c_str(), ok ? "Wii Remote self-test: all passed" : "Wii Remote self-test: FAILED");
        std::fflush(stdout);
        return ok ? 0 : 1;
    }
    settings.load(settingsPath);
    g2c::WiiRemote wiiRemote;
    g2c::WiiRemoteSettings wiiSettings = wiiRemoteSettings(settings);
    bool rumbleWas = settings.rumble;
    Uint64 rumbleTestUntil = 0;
    wiiRemote.start(wiiSettings, [](const std::string& line) {
        std::printf("%s\n", line.c_str());
        std::fflush(stdout);
    });
    g2c::updateCleanup(exeDir());  // what the last update left behind
    if (settings.checkUpdates) g2c::updateCheck();
    // the repository's room-server list, unless the player set their own server
    if (settings.relayServer == g2c::kDefaultRelayServer) g2c::roomServersInit(settingsPath.parent_path() / "room_servers.txt");
    if (!g2c::devTools()) settings.debugPanel = false;  // an old settings.ini can not leave a player in the panel
    // Save profiles (save_profiles.hpp). The game's own file select with its three files instead
    // ("classic"): the setting, --classic, or a test's own NAND folder (G2C_NAND).
    const fs::path savesDir = g2c::savesFolder(exeDir());
    g2c::SaveProfiles profiles(savesDir);
    bool classic = settings.classicFileSelect || std::getenv("G2C_NAND") != nullptr;
    std::string cliProfile;  // --profile <id>: boot on it and play straight away
    for (int i = 1; i < argc; i++) {
        if (std::string(argv[i]) == "--classic") classic = true;
        if (std::string(argv[i]) == "--profile" && i + 1 < argc) cliProfile = argv[++i];
    }
    {
        std::error_code ec;
        const bool firstTime = !fs::exists(profiles.folder(), ec);
        // Green Stars from the disc's ScenarioData: before the first start's migration, else in the background
        const fs::path files = importer.gameDataDir() / "files";
        if (haveData && firstTime) g2c::SaveProfiles::loadGreenStars(files);
        else if (haveData) std::thread([files] { g2c::guarded("reading the Green Stars", [&] { g2c::SaveProfiles::loadGreenStars(files); }); }).detach();
        std::vector<std::string> log;
        const fs::path old = oldGameData(savesDir, settings.saveProfile);
        profiles.migrateOnce(old, log);
        // a GameData.bin dropped into saves/ (from Dolphin or a Wii): its files become profiles
        const fs::path dropped = savesDir / "GameData.bin";
        if (!classic && fs::is_regular_file(dropped, ec)) {
            std::string bytes, err;
            if (std::ifstream f(dropped, std::ios::binary); f) bytes.assign(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
            const bool migrated = firstTime && old == dropped;
            const std::vector<std::string> ids = migrated ? std::vector<std::string>{} : profiles.importGameData(bytes, "Imported", err);
            if (!migrated) log.push_back(ids.empty() ? "[profiles] " + dropped.string() + " not imported: " + err : "[profiles] imported " + std::to_string(ids.size()) + " profile(s) from " + dropped.string());
            if (migrated || !ids.empty()) {
                const std::time_t t = std::time(nullptr);
                fs::rename(dropped, savesDir / ("GameData.bin.imported-" + std::to_string(static_cast<long long>(t))), ec);
            }
        }
        for (const std::string& l : log) std::printf("%s\n", l.c_str());
        if (!classic) {
            if (!cliProfile.empty()) {
                if (profiles.exists(cliProfile)) settings.lastProfile = cliProfile;
                else std::fprintf(stderr, "[profiles] no profile %s\n", cliProfile.c_str()), cliProfile.clear();
            }
            if (!profiles.exists(settings.lastProfile) && !profiles.list().empty()) settings.lastProfile = profiles.list().front().id;
        }
    }
    g2c::SavePicker savePicker;
    FolderPick importPick;  // Import Dolphin GameData.bin (the save lists' button)
    int cliCoop = 0;  // the command line's session: 1 host, 2 join
    bool joinPublic = false;     // --join-public (testing): join the first public session the relay lists
    std::string relayForBrowse;  // the relay for it
    // Online co-op from the command line: --host [port], --join <ip>:<port>, --name <name>
    // (--max-players <n>). The session starts as soon as the game runs.
    {
        g2c::CoopLaunch launch;
        std::string err;
        if (!g2c::parseCoopArgs(argc, argv, launch, err)) std::fprintf(stderr, "%s\n", err.c_str());
        guest.coopNet->setName(!launch.name.empty() ? launch.name : settings.coopName);
        // room codes: the relay (--relay, else relay_server), --force-relay (testing)
        guest.coopNet->setRelay(!launch.relay.empty() ? launch.relay : settings.roomServers());
        guest.coopNet->setForceRelay(launch.forceRelay);
        guest.coopNet->setPublic(launch.publicRoom || (settings.coopPublic && !settings.coopDirectIp && launch.room));
        joinPublic = launch.joinPublic;
        relayForBrowse = !launch.relay.empty() ? launch.relay : settings.roomServers();
        // a room server inside the game (--room-server [port], or the Advanced switch): UDP, forwarded by UPnP
        if (const int rsPort = launch.roomServerPort ? launch.roomServerPort : settings.roomServerHere ? 27016 : 0)
            if (g2c::roomServerStart(rsPort)) g2c::routerOpen(rsPort);
        if (launch.mode == g2c::CoopLaunch::Mode::Host) {
            g2c::CoopRules rules;
            rules.sharedCampaign = 0, rules.sharedStars = settings.coopSharedStars ? 1 : 0;
            rules.interaction = static_cast<unsigned char>(std::clamp(settings.coopInteraction, 0, 2));
            rules.party = settings.coopParty ? 1 : 0, rules.hideSecs = static_cast<unsigned short>(settings.partyHideSecs), rules.seekSecs = static_cast<unsigned short>(settings.partySeekSecs);
            guest.coopNet->requestHost(launch.port, launch.maxPlayers, rules, launch.room);
        }
        if (launch.mode == g2c::CoopLaunch::Mode::Join) guest.coopNet->requestJoin(launch.address, launch.port);
        cliCoop = launch.mode == g2c::CoopLaunch::Mode::Host ? 1 : launch.mode == g2c::CoopLaunch::Mode::Join ? 2 : 0;
        if (launch.mode != g2c::CoopLaunch::Mode::None && !launch.name.empty())
            SDL_SetWindowTitle(window, ("Cosmic Co-op - " + guest.coopNet->name()).c_str());
    }
    // Discord: what this player plays on their profile, and co-op rooms joined from there
    // (src/discord_presence.cpp; nothing without the Discord app or an application id)
    g2c::discord::setEnabled(settings.discordStatus);
    g2c::discord::start();
    g2c::CoopPanel coopPanel;
    g2c::GpuRenderer::setPreferredDriver(settings.gpuBackend);
    g2c::GpuRenderer::setGpuClip(settings.gpuClipping);
    // One GPU device for the window and the game: pictures go from the EFB copy to the screen
    // without leaving the GPU.
    std::string gpuDriver, gpuErr;
    SDL_GPUDevice* gpuDev = g2c::GpuRenderer::openDevice(gpuDriver, gpuErr);
    auto canvas = std::make_unique<g2c::GpuCanvas>();
    // Variable refresh (vrr=1 in settings.ini, G2C_PACE_VRR=1/0 overrides): at most 0.97 x the screen's refresh rate, so presents stay
    // inside a VRR range. G2C_TEST_VRR_HZ=<Hz> (tests): as if the display ran at that rate.
    const bool vrrOn = std::getenv("G2C_PACE_VRR") ? std::atoi(std::getenv("G2C_PACE_VRR")) != 0 : settings.vrr;
    double vrrRefresh = 60.0;
    if (const SDL_DisplayMode* dm = SDL_GetCurrentDisplayMode(SDL_GetDisplayForWindow(window))) vrrRefresh = dm->refresh_rate > 0.0f ? dm->refresh_rate : 60.0;
    if (const char* e = std::getenv("G2C_TEST_VRR_HZ")) vrrRefresh = std::max(24.0, std::atof(e));
    const double vrrMaxHz = vrrOn ? std::floor(vrrRefresh * 0.97) : 0.0;
    canvas->setVariableRefresh(vrrOn, vrrRefresh);
    if (!gpuDev || !canvas->init(gpuDev, window, gpuDriver == "vulkan" && (SDL_GetGPUShaderFormats(gpuDev) & SDL_GPU_SHADERFORMAT_SPIRV), gpuErr)) {
        return startupError("setting up the graphics card (" + gpuDriver + ")", gpuErr, 1);
    }
    g2c::GpuRenderer::setSharedDevice(gpuDev, gpuDriver);
    IMGUI_CHECKVERSION();
    ImGui::CreateContext();
    ImGui::GetIO().IniFilename = nullptr;
    ImGui::StyleColorsDark();
    g2c::FirstRunScreen firstRun;
    firstRun.loadFonts();
    g2c::CoopPanel::setFont(firstRun.bodyFont());  // the Host / Join Co-op pages and name tags
    ImGui_ImplSDL3_InitForSDLGPU(window);
    {
        ImGui_ImplSDLGPU3_InitInfo ii{};
        ii.Device = gpuDev;
        ii.ColorTargetFormat = canvas->targetFormat();
        ii.MSAASamples = SDL_GPU_SAMPLECOUNT_1;
        ImGui_ImplSDLGPU3_Init(&ii);
    }
    auto applyWindowMode = [&](g2c::WindowMode m) {
        if (m == g2c::WindowMode::Windowed) {
            SDL_SetWindowFullscreen(window, false);
            SDL_SetWindowBordered(window, true);
        } else {
            // Borderless = desktop-resolution fullscreen; Fullscreen = exclusive at the desktop mode.
            const SDL_DisplayMode* dm = m == g2c::WindowMode::Fullscreen ? SDL_GetDesktopDisplayMode(SDL_GetDisplayForWindow(window)) : nullptr;
            SDL_SetWindowFullscreenMode(window, dm);
            SDL_SetWindowFullscreen(window, true);
        }
    };
    applyWindowMode(settings.windowMode);
    g2c::StartupSequenceManager startup;
    g2c::TitleMenu menu;
    g2c::PartyClock partyClock;  // Hide and Seek's clock, in the game's comet-timer look
    g2c::PartyResult partyResult;  // ... and its round's end, in a race's
    g2c::PartyBoard partyBoard;    // ... and the scoreboard under it
    menu.hostQol = [net = guest.coopNet](int i) { return net->hostQol(i); };
    menu.inSession = [net = guest.coopNet] { return net->active(); };
    {
        // The menu is drawn with the game's own layouts (from the user's disc) when available.
        const fs::path menuData = argc == 3 && std::string(argv[1]) == "--play" ? fs::path(argv[2]) : importer.gameDataDir();
        if (!menu.initLayouts(menuData, canvas.get())) std::fprintf(stderr, "[menu] game layouts unavailable; using the fallback menu\n");
        if (!partyClock.init(menuData, canvas.get())) std::fprintf(stderr, "[party] the game's timer layout unavailable: the clock is drawn plainly\n");
        if (!partyResult.init(menuData, canvas.get())) std::fprintf(stderr, "[party] the game's race layout unavailable: the round's end is drawn plainly\n");
        if (!partyBoard.init(menuData, canvas.get())) std::fprintf(stderr, "[party] the game's window layout unavailable: the scoreboard is drawn plainly\n");
    }
    bool menuOpen = false;
    // In play: Settings opened from the pause screen (its button, Y or F2) over the paused game, and
    // the buttons held when it closes, hidden from the game until released (Esc or Start must not
    // also reach the pause menu).
    bool settingsOverlay = false;
    // On the pause screen a stick or D-pad push puts the pointer on Settings (1) or Character (2) until
    // the pointer itself moves: `from` is where the pointer was then, `src` where it is now
    struct PauseSnap {
        int button = 0, lastDir = 0;
        float x = 0, y = 0, fromX = 0, fromY = 0, srcX = 0, srcY = 0;
    } pauseSnap;
    g2c::u32 suppressButtons = 0;
    g2c::u64 guiLoops = 0;  // window frames (G2C_GUI_STATS)
    bool keysDown[SDL_SCANCODE_COUNT] = {};  // updated from key events
    bool triggerDown[2] = {false, false};
    g2c::u64 lastTicks = SDL_GetTicksNS();
    double menuOpenedAt = -1;  // seconds since SDL init when the main menu first opened (tests)
    bool skipFade = false;
    float skipBlack = 0;  // black overlay opacity of a skipped intro
    // Start the game straight away (the cinematic startup); --play <dir> uses another folder,
    // --no-autoboot keeps the developer launcher idle.
    const bool noAutoboot = argc >= 2 && std::string(argv[1]) == "--no-autoboot";
    // Starts the game; with "Show Cosmic Co-op logo" on, the logo patch is built (once, from the
    // user's own disc file) and served over the original. Failure keeps the original logo.
    std::string logoStatus;
    // What the game boots on: the classic NAND folder (saves/profile<N>, three files, the file
    // select shown), a save profile (its .bin alone in an in-memory NAND, file 1 picked by itself),
    // or a joined player's copy of the host's save (in memory only, gone with the session).
    struct Mount {
        enum class Kind { Classic, Profile, Guest } kind = Kind::Classic;
        std::string profile;
        std::shared_ptr<g2c::MemoryNand> nand;
        int file = 1;              // the file the file select picks
        bool startOnShip = false;  // a new profile that skips the prologue
        std::string label;         // the profile's name, or the host's
    };
    const std::string saveRel = g2c::saveFileRelativePath();
    // The save's banner (banner.bin, beside GameData.bin): without it the game calls the save
    // corrupted and offers to delete it. The game writes one with each new save; the last one
    // written in a profile is kept as saves/profiles/banner.bin. Else one from the classic save
    // folders, else a blank one of the same size (the game checks only that it is there).
    const std::string bannerRel = (fs::path(saveRel).parent_path() / "banner.bin").generic_string();
    auto banner = [&] {
        std::error_code ec;
        std::vector<fs::path> from = {profiles.folder() / "banner.bin"};
        for (const fs::directory_entry& e : fs::directory_iterator(savesDir, ec))
            if (e.path().filename().string().rfind("profile", 0) == 0) from.push_back(e.path() / bannerRel);
        if (!std::getenv("G2C_SAVES_DIR")) from.push_back(g2c::legacyNandRoot() / bannerRel);
        for (const fs::path& p : from) {
            std::ifstream f(p, std::ios::binary);
            std::vector<g2c::u8> b((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
            if (b.size() > 64 && b[0] == 'W' && b[1] == 'I' && b[2] == 'B' && b[3] == 'N') return b;
        }
        return std::vector<g2c::u8>(29344, 0);
    };
    auto profileMount = [&](const std::string& id) {
        Mount m;
        m.kind = Mount::Kind::Profile, m.profile = id, m.nand = std::make_shared<g2c::MemoryNand>();
        std::string bytes;
        if (profiles.loadBin(id, bytes)) m.nand->write(saveRel, std::vector<g2c::u8>(bytes.begin(), bytes.end())), m.nand->write(bannerRel, banner());
        g2c::SaveProfile pr;
        if (profiles.get(id, pr)) m.startOnShip = !pr.started && pr.skipPrologue, m.label = pr.name;
        return m;
    };
    auto defaultMount = [&] { return classic ? Mount{} : profileMount(settings.lastProfile); };
    Mount nextMount = defaultMount(), mounted;
    // A new file's icon: the character played (Mario, Luigi, Yoshi, Toad; Mario for the others)
    auto fileIcon = [&] {
        const auto c = static_cast<g2c::Character>(settings.qol[static_cast<int>(g2c::Qol::Character)]);
        return c == g2c::Character::Luigi ? 1 : c == g2c::Character::Yoshi ? 2 : c == g2c::Character::Toad ? 3 : 0;
    };
    // The join screen's logo picture, made once from the player's disc like the logo itself.
    const fs::path joinLogo = g2c::LogoResourceManager::defaultPatchRoot() / "logo_preview.png";
    auto startGame = [&](const fs::path& dir) {
        std::vector<fs::path> roots;
        if (std::error_code ec; !fs::is_regular_file(joinLogo, ec)) {
            std::string e;
            g2c::LogoResourceManager::ensure(dir, g2c::LogoResourceManager::defaultPatchRoot(), e, joinLogo);
        }
        if (settings.showLogo) {
            const fs::path root = g2c::LogoResourceManager::defaultPatchRoot();
            if (g2c::LogoResourceManager::ensure(dir, root, logoStatus)) {
                roots.push_back(root);
                logoStatus = "Cosmic Co-op logo: on";
            } else {
                logoStatus = "Cosmic Co-op logo unavailable: " + logoStatus;
            }
        }
        // Online co-op: Yoshi in each colour, for other players' Yoshi puppets.
        std::string yoshiErr;
        const fs::path yoshiRoot = g2c::coopYoshiPatchRoot();
        if (g2c::ensureCoopYoshis(dir, yoshiRoot, yoshiErr)) roots.push_back(yoshiRoot);
        else std::fprintf(stderr, "[coop] Yoshi colours unavailable: %s\n", yoshiErr.c_str());
        // The player's own additions and replacements, laid out like the disc's files/ folder (for
        // example mods/ObjectData/Wario.arc for the Wario character), then each mod that is on
        // (mods/<Name>/, Settings > Mods, in its order); served over everything else.
        std::vector<fs::path> mods;
        if (std::error_code ec; fs::is_directory(exeDir() / "mods", ec)) {
            mods.push_back(exeDir() / "mods");
            for (const fs::path& r : g2c::modRoots(g2c::listMods(exeDir() / "mods", dir / "files", settings.modsOrder, settings.modsOff))) mods.push_back(r);
        }
        // ... the mods costumes, one copy per player slot, for other players' power-up colours
        if (!mods.empty() && !g2c::ensureCoopCostumes(mods, yoshiRoot, yoshiErr))
            std::fprintf(stderr, "[coop] costume copies unavailable: %s\n", yoshiErr.c_str());
        roots.insert(roots.end(), mods.begin(), mods.end());
        // The main menu replaces the title's "Press (A) and (B)." prompt: hidden in the PressStart.arc that would be
        // served (a mod's own too: it showed behind Settings and Exit), and served over the mods.
        std::string promptErr;
        const fs::path menuRoot = g2c::LogoResourceManager::menuPatchRoot();
        if (g2c::LogoResourceManager::ensurePromptHidden(dir, menuRoot, promptErr, mods)) roots.push_back(menuRoot);
        else std::printf("[title] Press A prompt left showing: %s\n", promptErr.c_str());
        menu.setModsFolder(exeDir() / "mods");
        // The frame rate setting is a cap in Hz: at most ceil(cap / 60) pictures per guest frame (the renderer also holds the rate to the cap).
        // "Monitor": pictures per guest frame from the display's refresh rate, up to 240 Hz (a picture for each window frame: 3 at 144 or 165 Hz,
        // 2 at 75 or 120 Hz).
        g2c::u32 multiple = static_cast<g2c::u32>(std::clamp(static_cast<int>(std::ceil(settings.frameRate / 60.0 - 0.05)), 1, 8));
        if (settings.frameRate == 0) {
            if (const SDL_DisplayMode* dm = SDL_GetCurrentDisplayMode(SDL_GetDisplayForWindow(window))) {
                const float perFrame = dm->refresh_rate / 60.0f;
                const bool before = std::getenv("G2C_PRESENT_ASAP") || std::getenv("G2C_DUMP_FRAMES");  // as before (tests)
                const int m = before ? static_cast<int>(std::lround(perFrame)) : static_cast<int>(std::ceil(perFrame - 0.05f));
                multiple = static_cast<g2c::u32>(std::clamp(m, 1, 4));
            }
        }
        if (const char* e = std::getenv("G2C_SMOOTH_MULTIPLE")) multiple = static_cast<g2c::u32>(std::clamp(std::atoi(e), 1, 8));  // tests
        // A rate set above the display's: pictures are presented at their own times, as with variable refresh, and the
        // display shows what it can of them. Mailbox only (it never tears); not when tests fix the picture count.
        const bool aboveDisplay = !vrrOn && settings.frameRate > vrrRefresh * 1.03 && canvas && std::string(canvas->presentMode) == "mailbox" &&
                                  !std::getenv("G2C_SMOOTH_MULTIPLE") && !std::getenv("G2C_DUMP_FRAMES") && !std::getenv("G2C_INTERP") &&
                                  !std::getenv("G2C_XFB_SYNC") && !std::getenv("G2C_PRESENT_ASAP");
        {
            const SDL_DisplayMode* dm = SDL_GetCurrentDisplayMode(SDL_GetDisplayForWindow(window));
            const std::string name = settings.frameRate > 0 ? std::to_string(settings.frameRate) : "Monitor";
            char b[240];
            std::snprintf(b, sizeof b, "[gx] Frame rate setting %s: up to %u pictures a frame (%u FPS); the display is %dx%d at %.0f Hz, window mode %s, present mode %s",
                          name.c_str(), multiple, multiple * 60, dm ? dm->w : 0, dm ? dm->h : 0, dm ? dm->refresh_rate : 0.0f,
                          (SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN) ? "fullscreen" : "windowed", canvas ? canvas->presentMode : "none");
            std::puts(b);
            writeGameLog({b});  // log.txt gets the game's own lines only, so this one is written to it here
            if (vrrOn) {
                const double limit = settings.frameRate > 0 && !std::getenv("G2C_SMOOTH_MULTIPLE") ? std::min<double>(multiple * 60.0, settings.frameRate) : multiple * 60.0;
                std::snprintf(b, sizeof b, "[gx] variable refresh: on, up to %.0f pictures a second", std::min(vrrMaxHz, limit));
            } else if (aboveDisplay) {
                std::snprintf(b, sizeof b, "[gx] variable refresh: off; %d pictures a second, above the display's %.0f Hz, each presented at its own time",
                              settings.frameRate, vrrRefresh);
            } else {
                std::snprintf(b, sizeof b, "[gx] variable refresh: off");
            }
            std::puts(b);
            writeGameLog({b});
        }
        {
            int ww = 0, wh = 0;
            SDL_GetWindowSizeInPixels(window, &ww, &wh);
            // Saves: a save profile in memory, or (classic) saves/profile<N> next to the executable, with
            // backups and the Dolphin import (G2C_NAND, for tests, keeps its own folder).
            const Mount m = nextMount;
            fs::path nand;
            guest.nandFileWritten = {}, guest.nandSaved = {};
            if (m.kind == Mount::Kind::Classic) {
                if (!std::getenv("G2C_NAND")) {
                    g2c::SaveSetup saves = g2c::prepareSaves(savesDir, settings.saveProfile, g2c::legacyNandRoot());
                    for (const std::string& l : saves.log) std::printf("%s\n", l.c_str());
                    nand = saves.nandRoot;
                }
                // After each in-game save, the same backup as at start (Settings > Gameplay).
                if (!nand.empty()) {
                    guest.nandFileWritten = [profile = settings.saveProfile, savesDir](const fs::path& p) {
                        if (p.filename() != "GameData.bin") return;
                        const std::string done = g2c::backupSave(savesDir, profile);
                        if (!done.empty()) std::printf("%s (after an in-game save)\n", done.c_str());
                    };
                }
                // hosting: the save sent to joining players (the whole GameData.bin, its best file)
                std::ifstream f((nand.empty() && std::getenv("G2C_NAND") ? fs::path(std::getenv("G2C_NAND")) : nand) / saveRel, std::ios::binary);
                const std::string bytes((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
                const int best = g2c::bestGameFile(g2c::readGameFiles(bytes));
                guest.coopNet->setHostSave(std::vector<g2c::u8>(bytes.begin(), bytes.end()), best ? best : 1);
            } else if (m.kind == Mount::Kind::Profile) {
                // each in-game save goes back to the profile's .bin (with its backup), and to the
                // save joining players get
                std::vector<g2c::u8> now;
                m.nand->read(saveRel, now);
                guest.coopNet->setHostSave(now, 1);
                guest.nandSaved = [nandMem = m.nand, id = m.profile, &profiles, net = guest.coopNet, saveRel, bannerRel](const fs::path& p) {
                    if (p.filename() == "banner.bin") {  // kept for the next profiles' boots
                        std::vector<g2c::u8> b;
                        if (nandMem->read(bannerRel, b) && b.size() > 64) {
                            std::ofstream f(profiles.folder() / "banner.bin", std::ios::binary | std::ios::trunc);
                            f.write(reinterpret_cast<const char*>(b.data()), static_cast<std::streamsize>(b.size()));
                        }
                        return;
                    }
                    if (p.filename() != "GameData.bin") return;
                    std::vector<g2c::u8> b;
                    if (!nandMem->read(saveRel, b)) return;
                    const std::string line = profiles.storeBin(id, std::string(b.begin(), b.end()));
                    if (!line.empty()) std::printf("%s\n", line.c_str()), std::fflush(stdout);
                    net->setHostSave(std::move(b), 1);
                };
            }
            guest.qol = settings.qol;
            guest.vrrHz = vrrOn ? vrrMaxHz : aboveDisplay ? settings.frameRate : 0.0;
            guest.frameRateCap = std::getenv("G2C_SMOOTH_MULTIPLE") ? 0 : static_cast<g2c::u32>(settings.frameRate);  // (tests set the multiple themselves: no cap)
            guest.start(dir, roots, multiple, viewAspect(settings, ww, wh), settings.tiltStickOverride, settings.skipRideTutorials, nand,
                        m.kind == Mount::Kind::Classic ? std::shared_ptr<g2c::MemoryNand>() : m.nand);
            mounted = m;
            if (guest.machine && m.kind != Mount::Kind::Classic) {
                guest.machine->autoFile = m.file, guest.machine->autoFileStarted = false;
                guest.machine->autoFileIcon = fileIcon();
                guest.machine->autoFileFollowHost = m.kind == Mount::Kind::Guest;
                if (m.startOnShip) guest.machine->requestWarp("Starship", -1);
                const std::string what = m.kind == Mount::Kind::Guest ? "the host's save (" + m.label + "), in memory"
                                         : m.profile.empty()          ? std::string("no profile yet")
                                                                      : "profile " + m.profile + " (" + m.label + ")";
                std::printf("[profiles] the game boots on %s, file %d picked by itself\n", what.c_str(), m.file);
            }
            // G2C_AUTO_FILE=<1..3> (testing): the file select picks that file by itself
            if (const char* e = std::getenv("G2C_AUTO_FILE"); e && guest.machine) guest.machine->autoFile = std::atoi(e);
        }
    };
    if (argc >= 2 && std::string(argv[1]) == "--play" && (haveData || argc == 3)) {
        startGame(argc == 3 ? fs::path(argv[2]) : importer.gameDataDir());
    } else if (haveData && boot.loaded && !noAutoboot) {
        startGame(importer.gameDataDir());
    }

    // Back to the main menu from the file select: the game has no way back, so it restarts,
    // fast-forwarding silently until the title screen.
    bool backToMenu = false, fastBoot = false;
    // A start of the game for a save, out of sight: the screen covered and the game muted (and
    // unthrottled until its title), then straight on to play with no file select (ToGame), to the
    // game's own file select (ToFileSelect, classic), or back to the main menu (ToMenu).
    struct Cover {
        enum class To { Game, FileSelect, Menu } to = To::Game;
        bool on = false, booting = false, pendingPlay = false;
        std::string title;
        double since = 0, inGameAt = 0;  // inGameAt: the last moment before the stage change (8 s after it at most)
    } cover;
    // Join Co-op: connected and given the host's save before the game starts in it.
    struct JoinWait {
        bool on = false;
        std::string error;
    } joinWait;
    std::string menuNotice;  // shown on the main menu for a few seconds (a session that ended)
    double menuNoticeAt = -100;
    bool guestWasJoined = false;
    auto setCover = [&](Cover::To to, bool booting, const std::string& title) {
        cover = Cover{};
        cover.to = to, cover.on = true, cover.booting = booting, cover.pendingPlay = to != Cover::To::Menu, cover.title = title;
        cover.since = SDL_GetTicks() / 1000.0;
        std::printf("[cover] %s (%s)\n", title.c_str(), to == Cover::To::Game ? "to the game" : to == Cover::To::FileSelect ? "to the file select" : "to the main menu");
        if (guest.machine) {
            guest.machine->playAudio = false;
            if (booting) guest.machine->limitSpeed = false;
        }
    };
    // The game again, on another save (it reads its save once, at boot).
    auto relaunch = [&](const Mount& m, Cover::To to, const std::string& title) {
        nextMount = m;
        startGame(importer.gameDataDir());
        setCover(to, true, title);
    };
    // Play Solo / Host Co-op with a save profile: straight into it (the game restarts on it first
    // unless it already runs on it and waits at its title).
    auto playProfile = [&](const std::string& id, const std::string& what) {
        g2c::SaveProfile pr;
        if (!profiles.get(id, pr)) return;
        settings.lastProfile = id;
        settings.save(settingsPath);
        profiles.touch(id);
        const std::string title = what + pr.name;
        if (mounted.kind == Mount::Kind::Profile && mounted.profile == id && guest.machine && startup.state() == g2c::AppState::MainMenu) {
            guest.machine->autoFile = 1, guest.machine->autoFileStarted = false, guest.machine->autoFileIcon = fileIcon(), guest.machine->autoFileFollowHost = false;
            setCover(Cover::To::Game, false, title);
        } else {
            relaunch(profileMount(id), Cover::To::Game, title);
        }
    };
    // Classic: the game's own file select, on saves/profile<N>.
    auto playClassic = [&] {
        if (mounted.kind == Mount::Kind::Classic && startup.state() == g2c::AppState::MainMenu) startup.playSolo();
        else relaunch(Mount{}, Cover::To::FileSelect, "Classic file select");
    };
    // The command line's start: --profile or --host (save profiles): straight into the game; --join:
    // connect first.
    if (cliCoop == 2) joinWait.on = true;
    else if (!classic && (!cliProfile.empty() || cliCoop == 1)) setCover(Cover::To::Game, true, (cliCoop == 1 ? "Hosting " : "") + nextMount.label);
    const auto onFileSelect = [&] {
        return guest.machine && startup.state() == g2c::AppState::Game &&
               static_cast<g2c::GamePhase>(guest.machine->phase.load()) == g2c::GamePhase::Decide;
    };
    // Normally the game itself goes back to its title; a restart covers the moment before that is ready.
    const auto goBack = [&] {
        if (!guest.machine->fileListActive.load()) return;
        if (!guest.machine->requestTitleFromFileList()) backToMenu = true;
    };
    bool running = true;
    bool restartAfterExit = false;  // an update was installed: start the new build once this one is closed
    while (running) {
        const g2c::u64 nowTicks = SDL_GetTicksNS();
        const float frameDt = static_cast<float>((nowTicks - lastTicks) / 1e9);
        lastTicks = nowTicks;
        // G2C_TEST_UPDATE (tools/update_restart_test.sh): take the update with no menu, then quit when it is done.
        {
            static const bool testUpdate = std::getenv("G2C_TEST_UPDATE") != nullptr;
            using US = g2c::UpdateStatus;
            const US::State st = testUpdate ? g2c::updateStatus().state : US::Off;
            if (st == US::Available) g2c::updateInstall(exeDir());
            else if (st == US::Restart) restartAfterExit = true, running = false;
            else if (st == US::UpToDate || st == US::Failed || st == US::NotWritable) running = false;
        }
        // G2C_INPUT_SCRIPT=t:key,t:key,... (testing): key presses t seconds after the main menu
        // first opens (keys: up down left right return escape space f11 f2, or one character).
        {
            static std::vector<std::pair<double, SDL_Keycode>> script;  // t < 0: -t seconds after start
            struct Click { double t; float x, y; };
            static std::vector<Click> clicks;
            static const double startSec = SDL_GetTicks() / 1000.0;
            static bool parsed = false;
            if (!parsed) {
                parsed = true;
                if (const char* e = std::getenv("G2C_INPUT_SCRIPT")) {
                    const std::string v = e;
                    for (std::size_t p0 = 0; p0 < v.size();) {
                        const std::size_t q = std::min(v.find(',', p0), v.size());
                        const std::string item = v.substr(p0, q - p0);
                        const std::size_t c = item.find(':');
                        float cx = 0, cy = 0;
                        if (c != std::string::npos && std::sscanf(item.c_str() + c + 1, "click@%f;%f", &cx, &cy) == 2) {
                            // "t:click@x;y": a left click at that window point
                            const bool abs = item[0] == 'a';
                            const double t = std::atof(item.substr(abs ? 1 : 0, c - (abs ? 1 : 0)).c_str());
                            clicks.push_back({abs ? -t - 1e-6 : t, cx, cy});
                        } else if (c != std::string::npos) {
                            std::string k = item.substr(c + 1);
                            const bool releaseNamed = k.size() > 2 && k[0] == '^';  // ^return: key up
                            if (releaseNamed) k = k.substr(1);
                            SDL_Keycode code = k == "up" ? SDLK_UP : k == "down" ? SDLK_DOWN : k == "left" ? SDLK_LEFT : k == "right" ? SDLK_RIGHT
                                                   : k == "return" ? SDLK_RETURN : k == "escape" ? SDLK_ESCAPE : k == "space" ? SDLK_SPACE : k == "f11" ? SDLK_F11
                                                   : k == "f2" ? SDLK_F2 : 0;
                            if (code && releaseNamed) code |= 0x80000000u;
                            SDL_Keycode ch = 0;
                            bool release = false;
                            {
                                std::string nm = k;
                                if (!nm.empty() && nm[0] == '^') release = true, nm = nm.substr(1);
                                if (nm.size() == 1) ch = SDL_GetKeyFromName(nm.c_str());
                            }
                            const bool abs = item[0] == 'a';
                            const double t = std::atof(item.substr(abs ? 1 : 0, c - (abs ? 1 : 0)).c_str());
                            const SDL_Keycode use = code ? code : (ch | (release ? 0x80000000u : 0u));
                            if (use) script.push_back({abs ? -t - 1e-6 : t, use});
                        }
                        p0 = q + 1;
                    }
                }
            }
            auto due = [&](double t) {
                const double now = SDL_GetTicks() / 1000.0;
                return t < 0 ? now - startSec >= -t : menuOpenedAt >= 0 && now >= menuOpenedAt + t;
            };
            while (!script.empty() && due(script.front().first)) {
                SDL_Event ev{};
                const bool isRelease = (script.front().second & 0x80000000u) != 0;
                ev.type = isRelease ? SDL_EVENT_KEY_UP : SDL_EVENT_KEY_DOWN;
                ev.key.windowID = SDL_GetWindowID(window);  // (ImGui drops events of no window)
                ev.key.key = script.front().second & 0x7FFFFFFFu;
                ev.key.scancode = SDL_GetScancodeFromKey(ev.key.key, nullptr);
                ev.key.down = !isRelease;
                SDL_PushEvent(&ev);
                std::printf("[test] key %d at menu+%.1fs\n", static_cast<int>(script.front().second), script.front().first);
                std::fflush(stdout);
                script.erase(script.begin());
            }
            while (!clicks.empty() && due(clicks.front().t)) {
                const Click k = clicks.front();
                clicks.erase(clicks.begin());
                SDL_Event ev{};
                ev.type = SDL_EVENT_MOUSE_MOTION;
                ev.motion.windowID = SDL_GetWindowID(window);
                ev.motion.x = k.x, ev.motion.y = k.y;
                SDL_PushEvent(&ev);
                for (const bool down : {true, false}) {
                    ev = {};
                    ev.type = down ? SDL_EVENT_MOUSE_BUTTON_DOWN : SDL_EVENT_MOUSE_BUTTON_UP;
                    ev.button.windowID = SDL_GetWindowID(window);
                    ev.button.button = SDL_BUTTON_LEFT, ev.button.down = down, ev.button.clicks = 1;
                    ev.button.x = k.x, ev.button.y = k.y;
                    SDL_PushEvent(&ev);
                }
                std::printf("[test] click %.0f,%.0f\n", k.x, k.y);
                std::fflush(stdout);
            }
        }
        if (static const char* vpadScript = std::getenv("G2C_VPAD"); vpadScript) {
            static VirtualPadTest vpad;
            static bool parsedVpad = false;
            static double gameAt = -1;
            if (!parsedVpad) parsedVpad = true, vpad.parse(vpadScript);
            // G2C_VPAD_VI=1: t counts the game's own frames (VI / 60), not wall-clock seconds, so a
            // script lands on the same moment however fast the game runs (recording slows it).
            static const bool viClock = std::getenv("G2C_VPAD_VI") != nullptr;
            const double now = viClock && guest.machine ? guest.machine->mmio().viFrames() / 60.0 : SDL_GetTicks() / 1000.0;
            if (gameAt < 0 && guest.running && startup.state() == g2c::AppState::Game) gameAt = now;
            vpad.update(gameAt < 0 ? -1.0 : now - gameAt);
            if ((vpad.drag[0] != 0 || vpad.drag[1] != 0) && freeCamTakesTurns(guest.machine.get())) addMouseCamTurn(guest.machine->pad, vpad.drag[0], vpad.drag[1]);
        }
        SDL_Event e;
        g2c::MenuInput mi;
        bool skipPressed = false;
        bool settingsKey = false;  // F2 or gamepad Y: Settings from the pause screen
        int centerPointer = 0;     // Center pointer was pressed: 1 its key, 2 its gamepad button
        bool aPress = false;       // the Jump (A) key or button went down: a click for the pause screen's buttons
        // A Wii Remote works the menus as a gamepad does: the D-pad moves, A or + picks, B goes back
        {
            static g2c::u32 remoteWas = 0;
            const g2c::WiiRemoteState remote = wiiRemote.state();
            const g2c::u32 now = remote.connected ? remote.buttons : 0, pressed = now & ~remoteWas;
            remoteWas = now;
            mi.up = pressed & 0x8, mi.down = pressed & 0x4, mi.left = pressed & 0x1, mi.right = pressed & 0x2;
            if (pressed & (0x800 | 0x10)) mi.confirm = true, skipPressed = true;
            if (pressed & 0x400) mi.back = true;
            if (pressed & 0x800) aPress = true;
        }
        // G2C_CHAT_TEST="<seconds after start, as the key script's a<s>>:<text>;..." (testing): text typed into the chat box (as text input events)
        {
            static std::vector<std::pair<double, std::string>> typed;
            static bool parsedChat = false;
            static const double chatStart = SDL_GetTicks() / 1000.0;  // (the script's clock: seconds after the first loop)
            if (!parsedChat) {
                parsedChat = true;
                if (const char* c = std::getenv("G2C_CHAT_TEST")) {
                    const std::string v = c;
                    for (std::size_t p0 = 0; p0 < v.size();) {
                        const std::size_t q = std::min(v.find(';', p0), v.size()), colon = v.find(':', p0);
                        if (colon < q) typed.push_back({std::atof(v.c_str() + p0), v.substr(colon + 1, q - colon - 1)});
                        p0 = q + 1;
                    }
                }
            }
            while (!typed.empty() && SDL_GetTicks() / 1000.0 - chatStart >= typed.front().first) {
                SDL_Event te{};
                te.type = SDL_EVENT_TEXT_INPUT, te.text.windowID = SDL_GetWindowID(window), te.text.text = typed.front().second.c_str();
                ImGui_ImplSDL3_ProcessEvent(&te);  // (not queued: the string is ours)
                typed.erase(typed.begin());
            }
        }
        while (SDL_PollEvent(&e)) {
            // The chat key opens the box (not passed on: the game and the hotkeys never see it); a key held from
            // before comes off the game's pad.
            const bool keyEvent = e.type == SDL_EVENT_KEY_DOWN || e.type == SDL_EVENT_KEY_UP;
            if (keyEvent && !chatOpen && static_cast<int>(e.key.scancode) == chatSwallow) {
                // (its release still reaches ImGui: the Enter that sent a message stayed held there, and the
                // next box took it as Enter at once and closed, until a focus change let go of the keys)
                if (e.type == SDL_EVENT_KEY_UP) chatSwallow = SDL_SCANCODE_UNKNOWN, ImGui_ImplSDL3_ProcessEvent(&e);
                keysDown[e.key.scancode] = false;
                continue;
            }
            if (e.type == SDL_EVENT_KEY_DOWN && !e.key.repeat && !chatOpen && chatAllowed && !ImGui::GetIO().WantTextInput && !menu.capturing() &&
                static_cast<int>(e.key.scancode) == settings.binds.key[g2c::InputBinds::Chat]) {
                chatOpen = true, chatSwallow = e.key.scancode, playerListHeld = false;
                std::fill(std::begin(keysDown), std::end(keysDown), false);
                continue;
            }
            ImGui_ImplSDL3_ProcessEvent(&e);
            if (keyEvent && chatOpen) {  // the box has it: not the game, not a hotkey
                if (e.type == SDL_EVENT_KEY_UP && e.key.scancode < SDL_SCANCODE_COUNT) keysDown[e.key.scancode] = false;
                if (e.type == SDL_EVENT_KEY_UP && static_cast<int>(e.key.scancode) == chatSwallow) chatSwallow = SDL_SCANCODE_UNKNOWN;
                continue;
            }
            // A disc image or game folder dropped on the window before the game is imported.
            if (e.type == SDL_EVENT_DROP_FILE && e.drop.data && !haveData && !importer.busy()) {
                std::lock_guard<std::mutex> g(pick.lock);
                pick.path = e.drop.data;
            }
            using Bind = g2c::InputBinds;
            const g2c::InputBinds& binds = settings.binds;
            if (e.type == SDL_EVENT_KEY_DOWN && !e.key.repeat && e.key.scancode != binds.key[Bind::DebugOverlay] && e.key.scancode != binds.key[Bind::Fullscreen])
                lastUsedKeyboard = true;
            if (e.type == SDL_EVENT_GAMEPAD_BUTTON_DOWN ||
                (e.type == SDL_EVENT_GAMEPAD_AXIS_MOTION && (e.gaxis.value > 20000 || e.gaxis.value < -20000)))
                lastUsedKeyboard = false;
            if ((e.type == SDL_EVENT_KEY_DOWN || e.type == SDL_EVENT_KEY_UP) && e.key.scancode > SDL_SCANCODE_UNKNOWN && e.key.scancode < SDL_SCANCODE_COUNT) {
                keysDown[e.key.scancode] = e.type == SDL_EVENT_KEY_DOWN;
                if (e.type == SDL_EVENT_KEY_DOWN && !e.key.repeat) mi.rawKey = e.key.scancode;
            }
            if (e.type == SDL_EVENT_GAMEPAD_BUTTON_DOWN) mi.rawPad = e.gbutton.button;
            // The port's hotkeys, through the binds (Controls page): the pressed key or gamepad code,
            // and whether it went down or up. Quiet while the Controls page waits for a new binding.
            int hotCode = Bind::kNoPad;
            bool hotKey = false, hotDown = false;
            if ((e.type == SDL_EVENT_KEY_DOWN || e.type == SDL_EVENT_KEY_UP) && !e.key.repeat)
                hotKey = true, hotCode = e.key.scancode, hotDown = e.type == SDL_EVENT_KEY_DOWN;
            if (e.type == SDL_EVENT_GAMEPAD_BUTTON_DOWN || e.type == SDL_EVENT_GAMEPAD_BUTTON_UP)
                hotCode = e.gbutton.button, hotDown = e.type == SDL_EVENT_GAMEPAD_BUTTON_DOWN;
            if (e.type == SDL_EVENT_GAMEPAD_AXIS_MOTION && (e.gaxis.axis == SDL_GAMEPAD_AXIS_LEFT_TRIGGER || e.gaxis.axis == SDL_GAMEPAD_AXIS_RIGHT_TRIGGER)) {
                const int t = e.gaxis.axis == SDL_GAMEPAD_AXIS_RIGHT_TRIGGER;
                const bool down = e.gaxis.value > 16384;
                if (down && !triggerDown[t]) mi.rawPad = t ? g2c::InputBinds::kPadRightTrigger : g2c::InputBinds::kPadLeftTrigger;
                if (down != triggerDown[t]) hotCode = t ? Bind::kPadRightTrigger : Bind::kPadLeftTrigger, hotDown = down;
                triggerDown[t] = down;
            }
            if (e.type == SDL_EVENT_QUIT) {
                running = false;
            }
            auto hot = [&](int action) {
                return hotCode != Bind::kNoPad && !menu.capturing() && (hotKey ? binds.key[action] == hotCode : binds.pad[action] == hotCode);
            };
            // held: fast-forward (not in co-op: one player would run the shared world fast)
            if (hot(Bind::FastForward) && guest.machine && !guest.coopNet->active()) guest.machine->limitSpeed = !hotDown;
            if (hot(Bind::CenterPointer) && hotDown) centerPointer = hotKey ? 1 : 2;
            if (hot(Bind::PowerUpBar) && hotDown) powerBarToggle = true;
            if (hot(Bind::PlayerList)) {
                playerListHeld = hotDown;  // held: the co-op player list
                // pressed while watching a teammate: back to this player's Mario
                if (hotDown && guest.machine && guest.machine->coopSpectating.load() >= 0) guest.machine->coopSpectate = -1;
            }
            if (hot(Bind::DebugOverlay) && hotDown && g2c::devTools()) {
                settings.debugPanel = !settings.debugPanel;
                settings.save(settingsPath);
            } else if (hot(Bind::Fullscreen) && hotDown) {
                settings.windowMode = static_cast<g2c::WindowMode>((static_cast<int>(settings.windowMode) + 1) % 3);
                applyWindowMode(settings.windowMode);
                settings.save(settingsPath);
            }
            if (e.type == SDL_EVENT_KEY_DOWN && !e.key.repeat) {
                const SDL_Keycode k = e.key.key;
                if (k == SDLK_UP || k == SDLK_W) mi.up = true;
                if (k == SDLK_DOWN || k == SDLK_S) mi.down = true;
                if (k == SDLK_LEFT || k == SDLK_A) mi.left = true;
                if (k == SDLK_RIGHT || k == SDLK_D) mi.right = true;
                if (k == SDLK_RETURN || k == SDLK_SPACE) mi.confirm = true;
                if (k == SDLK_ESCAPE || k == SDLK_BACKSPACE) {
                    mi.back = true;
                    if (onFileSelect()) goBack();
                }
                if (k == SDLK_RETURN || k == SDLK_ESCAPE || k == SDLK_SPACE) skipPressed = true;
                if (k == SDLK_F2) settingsKey = true;
                if (e.key.scancode == settings.binds.key[g2c::InputBinds::A]) aPress = true;
            }
            if (e.type == SDL_EVENT_GAMEPAD_BUTTON_DOWN) {
                const int b = e.gbutton.button;
                if (b == SDL_GAMEPAD_BUTTON_DPAD_UP) mi.up = true;
                if (b == SDL_GAMEPAD_BUTTON_DPAD_DOWN) mi.down = true;
                if (b == SDL_GAMEPAD_BUTTON_DPAD_LEFT) mi.left = true;
                if (b == SDL_GAMEPAD_BUTTON_DPAD_RIGHT) mi.right = true;
                if (b == SDL_GAMEPAD_BUTTON_SOUTH || b == SDL_GAMEPAD_BUTTON_START) mi.confirm = true;
                if (b == SDL_GAMEPAD_BUTTON_EAST) mi.back = true;
                if (b == SDL_GAMEPAD_BUTTON_BACK && onFileSelect()) goBack();
                if (b == SDL_GAMEPAD_BUTTON_SOUTH || b == SDL_GAMEPAD_BUTTON_START) skipPressed = true;
                if (b == SDL_GAMEPAD_BUTTON_NORTH) settingsKey = true;
                if (b == settings.binds.pad[g2c::InputBinds::A]) aPress = true;
            }
            if (e.type == SDL_EVENT_MOUSE_BUTTON_DOWN) {
                const int mb = e.button.button == SDL_BUTTON_LEFT ? 0 : e.button.button == SDL_BUTTON_RIGHT ? 1 : e.button.button == SDL_BUTTON_MIDDLE ? 2
                             : e.button.button == SDL_BUTTON_X1 ? 3 : e.button.button == SDL_BUTTON_X2 ? 4 : -1;
                mi.rawMouse = mb;  // (the Controls page: a mouse button for an action)
                if (mb >= 0 && settings.binds.mouse[mb] == g2c::InputBinds::PowerUpBar && viewHovered && !menu.capturing()) powerBarToggle = true;
            }
            if (e.type == SDL_EVENT_MOUSE_BUTTON_DOWN && e.button.button == SDL_BUTTON_LEFT) {
                mi.mouseClicked = true;
                aim.active = false;  // a click aims with the mouse again
            }
            if (e.type == SDL_EVENT_MOUSE_WHEEL) mi.wheel += e.wheel.direction == SDL_MOUSEWHEEL_FLIPPED ? -e.wheel.y : e.wheel.y;
            // the free camera: a middle-button drag over the picture turns it
            if (e.type == SDL_EVENT_MOUSE_BUTTON_DOWN && e.button.button == SDL_BUTTON_MIDDLE && viewHovered && !mouseCam.dragging &&
                settings.binds.mouse[2] < 0 && freeCamTakesTurns(guest.machine.get())) {
                mouseCam.dragging = true, mouseCam.startX = e.button.x, mouseCam.startY = e.button.y;
                mouseCam.px = pointerX, mouseCam.py = pointerY;
                SDL_SetWindowRelativeMouseMode(window, true);
            } else if (e.type == SDL_EVENT_MOUSE_BUTTON_UP && e.button.button == SDL_BUTTON_MIDDLE && mouseCam.dragging) {
                endMouseCam();
            } else if (e.type == SDL_EVENT_MOUSE_MOTION && mouseCam.dragging) {
                if (guest.machine) addMouseCamTurn(guest.machine->pad, e.motion.xrel, e.motion.yrel);
                continue;  // not a pointer move
            }
            if (e.type == SDL_EVENT_MOUSE_MOTION) {
                mi.mouseMoved = true;
                aim.active = false;
            }
            // One gamepad drives the game: the first one connected. When it goes away the next one
            // still connected takes over, and a controller plugged in later is picked up.
            bool switched = false;  // the open gamepad went away and another one took over
            if (e.type == SDL_EVENT_GAMEPAD_REMOVED && gamepad && e.gdevice.which == SDL_GetGamepadID(gamepad)) {
                std::printf("[pad] disconnected: %s\n", SDL_GetGamepadName(gamepad));
                SDL_CloseGamepad(gamepad);
                gamepad = nullptr;
                aim = GyroAim{};
                int n = 0;
                if (SDL_JoystickID* ids = SDL_GetGamepads(&n)) {
                    for (int i = 0; i < n && !gamepad; i++) {
                        if (ids[i] != e.gdevice.which) gamepad = SDL_OpenGamepad(ids[i]);
                    }
                    SDL_free(ids);
                }
                switched = gamepad != nullptr;
            }
            // Test runs with G2C_VPAD use only the virtual gamepad: a real controller on the desk
            // (its stick or gyro drifting) would otherwise drive the game instead.
            static const bool vpadOnly = std::getenv("G2C_VPAD") != nullptr;
            if (vpadOnly && e.type == SDL_EVENT_GAMEPAD_ADDED && !SDL_IsJoystickVirtual(e.gdevice.which)) continue;
            if ((e.type == SDL_EVENT_GAMEPAD_ADDED && !gamepad) || switched) {
                if (!gamepad) gamepad = SDL_OpenGamepad(e.gdevice.which);
                aim = GyroAim{};
                aim.sensitivity = settings.gyroSensitivity, aim.deadzone = settings.gyroDeadzone;
                if (gamepad && settings.gyroPointer && SDL_GamepadHasSensor(gamepad, SDL_SENSOR_GYRO)) {
                    aim.enabled = SDL_SetGamepadSensorEnabled(gamepad, SDL_SENSOR_GYRO, true);
                }
                if (gamepad && SDL_GamepadHasSensor(gamepad, SDL_SENSOR_ACCEL)) aim.accel = SDL_SetGamepadSensorEnabled(gamepad, SDL_SENSOR_ACCEL, true);
                if (gamepad) std::printf("[pad] connected: %s%s%s\n", SDL_GetGamepadName(gamepad), aim.enabled ? " (gyro aiming on)" : "",
                                         aim.accel ? " (shake to spin)" : "");
                std::fflush(stdout);
            }
        }

        if (savePicker.list.takeImport() || coopPanel.saveList().takeImport()) {
            bool start = false;
            {
                std::lock_guard<std::mutex> g(importPick.lock);
                if (!importPick.pending) importPick.pending = start = true;
            }
            static const SDL_DialogFileFilter kSave[] = {{"Super Mario Galaxy 2 save (GameData.bin)", "bin"}};
            if (start) SDL_ShowOpenFileDialog(onFolderChosen, &importPick, window, kSave, 1, nullptr, false);
        }
        {
            std::optional<std::string> chosen;
            {
                std::lock_guard<std::mutex> g(importPick.lock);
                chosen.swap(importPick.path);
            }
            if (chosen) {
                std::ifstream f(fs::u8path(*chosen), std::ios::binary);
                const std::string bytes((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
                std::string err;
                const std::vector<std::string> ids = profiles.importGameData(bytes, "Imported", err);
                std::printf("[profiles] import of %s: %s\n", chosen->c_str(), ids.empty() ? err.c_str() : (std::to_string(ids.size()) + " profile(s)").c_str());
                savePicker.list.imported(ids, err, settings.lastProfile);
                coopPanel.saveList().imported(ids, err, settings.lastProfile);
                settings.save(settingsPath);
            }
        }
        {
            std::lock_guard<std::mutex> g(pick.lock);
            if (pick.path) {
                importer.start(*pick.path);
                pick.path.reset();
            }
        }
        if (!haveData && importer.state() == g2c::GameDataImporter::State::Done) {
            // Just imported: as a normal start with the game already there, the menu takes the
            // game's own layouts and the game starts (the first run used to stop at the
            // developer panel's "Boot game" here).
            haveData = true;
            bootGame(boot, importer.gameDataDir());
            if (!menu.initLayouts(importer.gameDataDir(), canvas.get())) std::fprintf(stderr, "[menu] game layouts unavailable; using the fallback menu\n");
            if (!partyClock.ready()) partyClock.init(importer.gameDataDir(), canvas.get());
            if (!partyResult.ready()) partyResult.init(importer.gameDataDir(), canvas.get());
            if (!partyBoard.ready()) partyBoard.init(importer.gameDataDir(), canvas.get());
            if (boot.loaded && !noAutoboot) startGame(importer.gameDataDir());
        }

        // Startup flow (game phase -> launcher state) and input routing: at the title the menu
        // owns the controls; afterwards (and with the developer panel open) the game does.
        const bool gameView = guest.running && guest.machine && !settings.debugPanel;
        if (backToMenu) {
            backToMenu = false;
            startGame(importer.gameDataDir());
            if (guest.machine) guest.machine->limitSpeed = false, guest.machine->playAudio = false;
            fastBoot = true;
        }
        if (fastBoot && guest.machine && static_cast<g2c::GamePhase>(guest.machine->phase.load()) == g2c::GamePhase::Title) {
            fastBoot = false;
            guest.machine->limitSpeed = true, guest.machine->playAudio = true;
        }
        g2c::AppState appState = g2c::AppState::Initializing;
        if (guest.running && guest.machine) {
            startup.update(static_cast<g2c::GamePhase>(guest.machine->phase.load()), settings, skipPressed || (cover.on && cover.booting), guest.machine->pad,
                           guest.machine->mmio().viFrames());
            appState = startup.state();
            {
                const auto ph = static_cast<g2c::GamePhase>(guest.machine->phase.load());
                const double nowSec = SDL_GetTicks() / 1000.0;
                // The host leaving the game for the main menu ends the session, as Stop hosting does
                // (a start that passes the menu on its way into the game is covered: not this)
                // (the game's Save and Quit goes back through its intro and title first)
                static bool wasInGame = false;
                if (appState == g2c::AppState::Game) wasInGame = true;
                if (appState == g2c::AppState::MainMenu && wasInGame) {
                    wasInGame = false;
                    if (!cover.on && guest.coopNet->hosting()) {
                        guest.coopNet->requestDisconnect();
                        menuNotice = "Stopped hosting: you left the game.", menuNoticeAt = nowSec;
                        std::printf("[coop] the host left the game: hosting stopped\n");
                        std::fflush(stdout);
                    }
                }
                if (cover.on) {
                    if (cover.booting && ph >= g2c::GamePhase::Title) guest.machine->limitSpeed = true, cover.booting = false;
                    if (!cover.booting && cover.pendingPlay && appState == g2c::AppState::MainMenu) startup.playSolo(), cover.pendingPlay = false;
                    const bool done = cover.to == Cover::To::Menu         ? ph >= g2c::GamePhase::Title
                                      : cover.to == Cover::To::FileSelect ? ph >= g2c::GamePhase::Decide
                                                                          : ph == g2c::GamePhase::InGame && guest.machine->autoFile.load() == 0 &&
                                                                                (guest.machine->autoFileStarted.load() || nowSec - cover.inGameAt > 8);
                    if (ph != g2c::GamePhase::InGame || guest.machine->autoFile.load() != 0) cover.inGameAt = nowSec;
                    // (a minute at most: never a covered screen for good)
                    if ((done && !cover.booting && !cover.pendingPlay) || nowSec - cover.since > 60) {
                        cover.on = false;
                        guest.machine->limitSpeed = true, guest.machine->playAudio = true;
                        std::printf("[cover] off after %.1f s (phase %d, auto file %d)\n", nowSec - cover.since, static_cast<int>(ph), guest.machine->autoFile.load());
                        std::fflush(stdout);
                    }
                }
                // --join-public (testing): the first public session the relay lists, joined by its code
                if (joinPublic) {
                    static g2c::RoomBrowser browser;
                    browser.refresh(relayForBrowse);
                    browser.poll();
                    if (!browser.rooms().empty() && !browser.rooms().front().full) {
                        const g2c::PublicRoom& r = browser.rooms().front();
                        std::printf("[coop] joining the public session of %s (room %s, %s, %d/%d players)\n", r.host.c_str(), r.code.c_str(), r.stage.c_str(), r.players, r.maxPlayers);
                        std::fflush(stdout);
                        guest.coopNet->setRelay(relayForBrowse);
                        guest.coopNet->requestJoin(r.code, 0);
                        joinWait = JoinWait{}, joinWait.on = true, joinPublic = false;
                    }
                }
                // Discord: what this player plays (twice a second), and a room joined from Discord (its
                // Join button, an invite): taken at the main menu, so one taken while playing waits there
                {
                    static double discordAt = 0;
                    static std::string discordJoin, discordKind;
                    static long long discordSince = 0, discordEnd = 0;
                    if (nowSec >= discordAt) {
                        discordAt = nowSec + 0.5;
                        const bool session = guest.coopNet->active();
                        const g2c::CoopStatus st = guest.coopNet->status();
                        const auto [where, scen] = guest.coopNet->localWhere();
                        const g2c::Machine::CoopPartyView pv = guest.machine->coopPartyView();
                        const std::string mode = !session ? "Playing solo" : guest.coopNet->hosting() ? "Hosting co-op" : "In co-op";
                        g2c::DiscordActivity a;
                        a.hover = mode + " as " + g2c::characterInfo(guest.machine->qolValue(g2c::Qol::Character)).name;
                        if (session && pv.phase) {
                            // Hide and Seek: the map, the round, this player's part, and the time left
                            const std::string round = "Round " + std::to_string(pv.round);
                            const std::string left = std::to_string(pv.hidersLeft) + " of " + std::to_string(pv.hiders) + " hiders left";
                            const bool seeker = pv.myRole == 2;
                            a.details = "Hide and Seek" + (pv.mapName.empty() ? std::string() : ": " + pv.mapName);
                            a.state = pv.phase == 1 ? "In the lobby"
                                    : pv.phase != 5 && pv.myRole == 0 && pv.round > 0 ? round + " · Watching, plays the next one"
                                    : pv.phase == 2 ? round + " is starting"
                                    : pv.phase == 3 ? round + (seeker ? " · Seeker, about to seek" : " · Hiding")
                                    : pv.phase == 4 ? (seeker ? "Seeking · " : "Hiding · ") + left
                                                    : round + (pv.winner == 1 ? " · The seekers won" : " · The hiders won");
                            if ((pv.phase == 3 || pv.phase == 4) && pv.endMs) {
                                // (the phase's end on the system clock; kept when it only wobbles by a second)
                                const long long steadyMs = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
                                const long long unixMs = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::system_clock::now().time_since_epoch()).count();
                                const long long end = (unixMs + static_cast<long long>(pv.endMs) - steadyMs + 500) / 1000;
                                if (end > discordEnd + 1 || end < discordEnd - 1) discordEnd = end;
                                a.endUnix = discordEnd;
                            }
                        } else if (appState != g2c::AppState::Game || where.empty() || where == "FileSelect") {
                            a.details = "In the menus", a.state = mode;
                        } else if (where == "MarioFaceShipGalaxy") {
                            a.details = "On the Starship", a.state = mode;
                        } else if (where.rfind("WorldMap", 0) == 0) {
                            a.details = g2c::coopStageName(where) + " map", a.state = mode;
                        } else {
                            // in a galaxy: its world and name, and the star (the party size shows co-op)
                            const char* world = g2c::galaxyWorld(where);
                            const char* star = g2c::starName(where, scen);
                            a.details = (world ? std::string(world) + " · " : std::string()) + g2c::coopStageName(where);
                            a.state = star ? star : mode;
                        }
                        if (session) a.partySize = static_cast<int>(st.players.size()), a.partyMax = guest.coopNet->maxPlayers(), a.roomCode = st.roomCode;
                        // (the time shown counts from when this began: solo, or this session)
                        if (const std::string kind = mode + (session ? st.roomCode : ""); kind != discordKind)
                            discordKind = kind, discordSince = static_cast<long long>(std::time(nullptr));
                        a.startUnix = discordSince;
                        g2c::discord::setActivity(a);
                    }
                    if (const std::string code = g2c::discord::takeJoin(); !code.empty()) {
                        discordJoin = code;
                        if (appState == g2c::AppState::Game) guest.machine->coopNotice("Discord: joining that room once you're back at the main menu");
                    }
                    if (!discordJoin.empty() && appState == g2c::AppState::MainMenu && !cover.on && !joinWait.on && !guest.coopNet->active()) {
                        std::printf("[discord] joining a room from Discord\n");
                        std::fflush(stdout);
                        coopPanel.close();
                        guest.coopNet->setName(settings.coopName);
                        guest.coopNet->setRelay(settings.roomServers());
                        guest.coopNet->requestJoin(discordJoin, 0);
                        joinWait = JoinWait{}, joinWait.on = true;
                        discordJoin.clear();
                    }
                }
                // Join Co-op: once connected with the host's save, the game starts in it
                if (joinWait.on) {
                    const g2c::CoopStatus st = guest.coopNet->status();
                    std::vector<g2c::u8> hostSave;
                    int hostFile = 1;
                    if (st.mode == g2c::CoopStatus::Mode::Joined && guest.coopNet->takeHostSave(hostSave, hostFile)) {
                        Mount m;
                        m.kind = Mount::Kind::Guest, m.nand = std::make_shared<g2c::MemoryNand>(), m.file = hostFile;
                        if (!hostSave.empty()) m.nand->write(saveRel, std::move(hostSave)), m.nand->write(bannerRel, banner());
                        for (const g2c::CoopPlayerInfo& pl : st.players)
                            if (pl.id == 0) m.label = pl.name;
                        joinWait = JoinWait{};
                        guestWasJoined = false;
                        relaunch(m, Cover::To::Game, "Joining " + (m.label.empty() ? std::string("the host") : m.label));
                    } else if ((st.mode == g2c::CoopStatus::Mode::Failed || st.mode == g2c::CoopStatus::Mode::Off) && !guest.coopNet->joinRequested()) {
                        if (joinWait.error.empty()) joinWait.error = st.message.empty() ? "Could not connect." : st.message;
                    }
                }
                // A joined player whose session ended: the host's save goes, back to the main menu
                if (mounted.kind == Mount::Kind::Guest && !cover.on) {
                    const g2c::CoopStatus st = guest.coopNet->status();
                    if (st.mode == g2c::CoopStatus::Mode::Joined) guestWasJoined = true;
                    if (guestWasJoined && (st.mode == g2c::CoopStatus::Mode::Off || st.mode == g2c::CoopStatus::Mode::Failed)) {
                        menuNotice = "Left the session" + (st.message.empty() ? std::string(".") : ": " + st.message), menuNoticeAt = nowSec;
                        std::printf("[coop] the session ended (%s): back to the main menu\n", st.message.c_str());
                        guestWasJoined = false;
                        relaunch(defaultMount(), Cover::To::Menu, "Leaving the session");
                    }
                }
            }
            if (startup.skipping()) skipFade = true;
            // The fly-by and white flash can still be on screen in early TITLE_REVEAL, so a skipped
            // intro stays black until the logo is fully up (exeLogoWait), then fades in quickly.
            if (guest.machine->phase.load() >= static_cast<int>(g2c::GamePhase::TitleWait)) skipFade = false;
            skipBlack = skipFade ? 1.0f : std::max(0.0f, skipBlack - frameDt / 0.35f);
            // G2C_INPUT_SCRIPT runs are tests: log the startup flow with wall-clock times.
            static g2c::AppState loggedState = g2c::AppState::Initializing;
            static bool loggedFade = false;
            static const bool logFlow = std::getenv("G2C_INPUT_SCRIPT") != nullptr;
            if (logFlow && (appState != loggedState || skipFade != loggedFade)) {
                loggedState = appState, loggedFade = skipFade;
                std::printf("[test] %.2fs state %s skipFade %d phase %d vi %llu\n", SDL_GetTicks() / 1000.0, g2c::appStateName(appState), skipFade ? 1 : 0,
                            guest.machine->phase.load(), static_cast<unsigned long long>(guest.machine->mmio().viFrames()));
                std::fflush(stdout);
            }
            if (settingsOverlay && appState != g2c::AppState::Game) settingsOverlay = false;
            const bool menuActive = gameView && (appState == g2c::AppState::MainMenu || settingsOverlay) && !cover.on && !joinWait.on;
            if (menuActive && !menuOpen && !settingsOverlay) {
                menu.open(settings);
                if (menuOpenedAt < 0) menuOpenedAt = SDL_GetTicks() / 1000.0;
            }
            menuOpen = menuActive;
            // Pause in background (Settings > Gameplay): another window in front mutes the game, and in
            // solo play stops it too (in co-op the others keep playing)
            {
                const bool background = !(SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS) &&
                                        settings.qol[static_cast<int>(g2c::Qol::PauseUnfocused)] != 0;
                guest.held = background && !guest.coopNet->active();
                if (guest.machine) guest.machine->silenced = background;
            }
            // Button icons (Settings > Gameplay): the game's Wii button glyphs redrawn for the device
            // in use, rebuilt when the style or the binds change.
            if (guest.machine) {
                static g2c::Machine* builtFor = nullptr;
                static std::string builtKey;
                const int choice = settings.qol[static_cast<int>(g2c::Qol::ButtonPrompts)];
                g2c::PromptStyle style = g2c::PromptStyle::Wii;
                if (choice == 2) style = g2c::PromptStyle::Xbox;
                else if (choice == 3) style = g2c::PromptStyle::PlayStation;
                else if (choice == 4) style = g2c::PromptStyle::Switch;
                else if (choice == 5) style = g2c::PromptStyle::Keyboard;
                else if (choice == 0) {
                    if (lastUsedKeyboard || !gamepad) {
                        style = g2c::PromptStyle::Keyboard;
                    } else {
                        switch (SDL_GetGamepadType(gamepad)) {
                        case SDL_GAMEPAD_TYPE_PS3: case SDL_GAMEPAD_TYPE_PS4: case SDL_GAMEPAD_TYPE_PS5: style = g2c::PromptStyle::PlayStation; break;
                        case SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO: case SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT:
                        case SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT: case SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR: style = g2c::PromptStyle::Switch; break;
                        default: style = g2c::PromptStyle::Xbox; break;
                        }
                    }
                }
                std::string key(reinterpret_cast<const char*>(&settings.binds), sizeof(settings.binds));
                key += static_cast<char>(style);
                if (guest.machine.get() != builtFor || key != builtKey) {
                    builtFor = guest.machine.get(), builtKey = key;
                    // With a gamepad and the keyboard or mouse used in turn the style goes back and forth:
                    // each style's sheets are built once and kept (until the binds change)
                    static std::map<std::string, std::shared_ptr<const g2c::GxBackend::TextureReplacements>> built;
                    static std::string builtBinds;
                    const std::string bindsKey = key.substr(0, sizeof(settings.binds));
                    if (bindsKey != builtBinds) built.clear(), builtBinds = bindsKey;
                    std::vector<std::string> log;
                    auto& sheets = built[key];
                    if (!sheets)
                        sheets = std::make_shared<const g2c::GxBackend::TextureReplacements>(
                            g2c::buildPromptSheets(guest.machine->gameData / "files", style, settings.binds, &log));
                    guest.machine->renderer().setTextureReplacements(sheets);
                    if (const char* dumpDir = std::getenv("G2C_PROMPT_DUMP")) {  // tests: the built sheets as PNGs
                        int n = 0;
                        for (const auto& [hash, px] : *sheets) {
                            const fs::path out = fs::path(dumpDir) / (std::string(g2c::promptStyleName(style)) + "_" + std::to_string(n++) + ".png");
                            const g2c::u32 w = px.size() == 128 * 256 ? 128 : static_cast<g2c::u32>(std::lround(std::sqrt(static_cast<double>(px.size()))));
                            g2c::writePng(out.string(), w, static_cast<g2c::u32>(px.size() / w), px);
                        }
                    }
                    // (said when the style changes, not at every rebind: each one builds the sheets again)
                    // (and each style once: a gamepad and the keyboard taking turns filled the console)
                    static std::set<int> loggedStyles;
                    if (loggedStyles.insert(static_cast<int>(style)).second) {
                        for (const std::string& l : log) std::printf("%s\n", l.c_str());
                    }
                }
            }
            {
                // While the gamepad owns the pointer in play, the mouse arrow over the picture would
                // only be a second, idle pointer: hide it until the mouse moves.
                static bool cursorHidden = false;
                const bool hide = aim.active && viewHovered && !menuActive && appState == g2c::AppState::Game;
                if (hide != cursorHidden) (hide ? SDL_HideCursor() : SDL_ShowCursor()), cursorHidden = hide;
            }
            menuOpen = menuActive;
            // a middle-button drag ends with play (a menu, a scene, a 2D section) or the window's focus
            if (mouseCam.dragging && (menuActive || appState != g2c::AppState::Game || !freeCamTakesTurns(guest.machine.get()) ||
                                      !(SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS)))
                endMouseCam();
            if (const g2c::WiiRemoteSettings w = wiiRemoteSettings(settings); w != wiiSettings) wiiSettings = w, wiiRemote.setSettings(w);
            // switching Rumble on buzzes once, so the setting can be tried from the menu (which never rumbles)
            if (settings.rumble != rumbleWas) {
                rumbleWas = settings.rumble;
                if (settings.rumble) {
                    rumbleTestUntil = SDL_GetTicks() + 300;
                    if (gamepad) SDL_RumbleGamepad(gamepad, 0x6000, 0x6000, 300);
                }
            }
            if (menuActive) wiiRemote.setRumble(SDL_GetTicks() < rumbleTestUntil);
            if (!menuActive && (appState == g2c::AppState::Game || settings.debugPanel)) {
                // (while the mouse turns the camera, the pointer stays where the drag began)
                updatePad(guest.machine->pad, gamepad, aim, viewHovered || mouseCam.dragging, mouseCam.dragging ? mouseCam.px : pointerX,
                          mouseCam.dragging ? mouseCam.py : pointerY, settings.binds, keysDown, settings.rightStickCamera, settings.rumble, guest.machine.get());
                mergeWiiRemote(guest.machine->pad, wiiRemote.state(), settings.wiimoteTilt);
                pauseSnap.srcX = guest.machine->pad.pointerX.load(), pauseSnap.srcY = guest.machine->pad.pointerY.load();
                if (pauseSnap.button) guest.machine->pad.pointerX = pauseSnap.x, guest.machine->pad.pointerY = pauseSnap.y;
                wiiRemote.setRumble(guest.machine->pad.rumble.load());
                if (guest.machine->coopSpectating.load() >= 0) {
                    // watching a teammate: this player's Mario stands still (the camera isn't his)
                    guest.machine->pad.buttons.store(0), guest.machine->pad.stickX.store(0), guest.machine->pad.stickY.store(0);
                    guest.machine->pad.shake.store(false);
                }
                {
                    const bool usable = g2c::kPowerUpSwitcher && appState == g2c::AppState::Game && g2c::gPowerUpModes.load() != 0 &&
                                        guest.machine->mmio().viFrames() <= g2c::gPowerUpTick.load() + 10;
                    if (usable) g2c::preparePowerUpBar(importer.gameDataDir() / "files");  // (the items' pictures, ready before the bar opens)
                    g2c::u32 held = guest.machine->pad.buttons.load();
                    const bool plusDown = (held & 0x10) != 0;
                    if (!usable) powerBar = false;
                    else if (powerBarToggle) powerBar = !powerBar;  // the Power-up bar control (Controls page) opens and closes it
                    else if (powerBar && plusDown && !powerBarPlusDown) powerBar = false;  // (Pause closes it and goes on to pause)
                    else if (powerBar && (held & 0x400) && !(powerBarBDown)) powerBar = false, suppressButtons |= 0x400;
                    powerBarToggle = false;
                    powerBarPlusDown = plusDown, powerBarBDown = (held & 0x400) != 0;
                    powerBarClick = powerBar && (powerBarClick || aPress || mi.mouseClicked);
                    if (powerBar) held &= ~0xC10u, guest.machine->pad.buttons.store(held);  // (A, B and Plus: Mario doesn't jump or shoot)
                }
                if (suppressButtons) {
                    const g2c::u32 held = guest.machine->pad.buttons.load();
                    suppressButtons &= held;  // released buttons come back
                    guest.machine->pad.buttons.store(held & ~suppressButtons);
                }
                static const bool logPad = std::getenv("G2C_INPUT_SCRIPT") != nullptr || std::getenv("G2C_VPAD") != nullptr;
                static g2c::u32 lastPad = 0;
                static bool lastShake = false;
                static float lastS[4] = {};
                const g2c::PadInput& pi = guest.machine->pad;
                const float s4[4] = {pi.stickX.load(), pi.stickY.load(), pi.pointerX.load(), pi.pointerY.load()};
                bool moved = false;
                for (int k = 0; k < 4; k++) moved |= std::fabs(s4[k] - lastS[k]) > 0.05f;
                if (logPad && (pi.buttons.load() != lastPad || pi.shake.load() != lastShake || moved)) {
                    lastPad = pi.buttons.load(), lastShake = pi.shake.load();
                    std::memcpy(lastS, s4, sizeof(lastS));
                    std::printf("[test] %.2fs pad buttons %04X shake %d stick %.2f %.2f pointer %.2f %.2f\n", SDL_GetTicks() / 1000.0, lastPad, lastShake ? 1 : 0,
                                s4[0], s4[1], s4[2], s4[3]);
                    std::fflush(stdout);
                }
            } else {
                guest.machine->pad.buttons.store(0);
                guest.machine->pad.stickX.store(0), guest.machine->pad.stickY.store(0);
                guest.machine->pad.camX.store(0), guest.machine->pad.camY.store(0);
            }
        }

        guiLoops++;
        ImGui_ImplSDLGPU3_NewFrame();
        ImGui_ImplSDL3_NewFrame();
        ImGui::NewFrame();

        // G2C_GUI_STATS=1 (testing): VI frames per second of the running game, every 3 seconds.
        if (static const bool stats = std::getenv("G2C_GUI_STATS") != nullptr; stats && guest.machine) {
            static g2c::u64 lastVi = 0, lastT = SDL_GetTicksNS(), lastFrames = 0;
            const g2c::u64 t = SDL_GetTicksNS();
            if (t - lastT > 3000000000ull) {
                const g2c::u64 vi = guest.machine->mmio().viFrames();
                const g2c::u64 pictures = guest.machine->renderer().frameCount;
                const double secs = static_cast<double>(t - lastT) / 1e9;
                static g2c::u64 lastLoops = 0;
                std::printf("[gui] %.1f VI frames/s, %.1f pictures/s, %llu VI frames, %.0f window frames/s\n", static_cast<double>(vi - lastVi) / secs,
                            static_cast<double>(pictures - lastFrames) / secs, static_cast<unsigned long long>(vi), static_cast<double>(guiLoops - lastLoops) / secs);
                lastLoops = guiLoops;
                if (auto* gr = dynamic_cast<g2c::GpuRenderer*>(&guest.machine->renderer())) {
                    // Frame pacing as the window saw it: pictures that went up, how many window frames
                    // each stayed, pictures never shown; and how evenly they came from the render thread
                    // and were due (ms between pictures: average, 1% and 0.1% longest, longest).
                    static g2c::u64 lastS[11] = {};
                    const g2c::u64 s[11] = {gr->screenFrames, gr->screenNew, gr->screenSkipped, gr->screenHeld[0], gr->screenHeld[1], gr->screenHeld[2], gr->screenHeld[3], gr->screenHeld[4],
                                            gr->screenLateRender, gr->screenLateWindow, gr->screenPoolFull};
                    std::vector<float> due, arrived = gr->takeArrivals(&due);
                    auto spread = [](std::vector<float>& v, char* out, std::size_t n) {
                        if (v.empty()) return void(std::snprintf(out, n, "-"));
                        std::sort(v.begin(), v.end());
                        double sum = 0;
                        for (float x : v) sum += x;
                        auto pct = [&](double p) { return v[std::min(v.size() - 1, static_cast<std::size_t>(p * static_cast<double>(v.size())))]; };
                        std::snprintf(out, n, "avg %.1f, 1%% %.1f, 0.1%% %.1f, longest %.1f", sum / static_cast<double>(v.size()), pct(0.99), pct(0.999), v.back());
                    };
                    char a[96], d[96];
                    spread(arrived, a, sizeof(a)), spread(due, d, sizeof(d));
                    std::printf("[gui] screen: %.1f new pictures/s in %.0f window frames/s; up for 1/2/3/4/5+ window frames: %llu %llu %llu %llu %llu; %llu never shown (late at the render thread %llu, late at the window %llu, pool full %llu); "
                                "pictures done every %s ms; due every %s ms\n",
                                static_cast<double>(s[1] - lastS[1]) / secs, static_cast<double>(s[0] - lastS[0]) / secs, static_cast<unsigned long long>(s[3] - lastS[3]),
                                static_cast<unsigned long long>(s[4] - lastS[4]), static_cast<unsigned long long>(s[5] - lastS[5]), static_cast<unsigned long long>(s[6] - lastS[6]),
                                static_cast<unsigned long long>(s[7] - lastS[7]), static_cast<unsigned long long>(s[8] - lastS[8] + s[9] - lastS[9] + s[10] - lastS[10]),
                                static_cast<unsigned long long>(s[8] - lastS[8]), static_cast<unsigned long long>(s[9] - lastS[9]), static_cast<unsigned long long>(s[10] - lastS[10]), a, d);
                    std::copy(s, s + 11, lastS);
                }
                {
                    // Where each thread's time went in this window, in ms per second.
                    static g2c::u64 lastB[5] = {};
                    const g2c::u64 b[5] = {g2c::prof::ticks(g2c::prof::CpuRun), g2c::prof::ticks(g2c::prof::GxWait), g2c::prof::ticks(g2c::prof::GxConsume),
                                           g2c::prof::ticks(g2c::prof::GxWorker), g2c::prof::ticks(g2c::prof::GpuWait)};
                    const double k = g2c::prof::secondsPerTick() * 1000.0 / secs;
                    std::printf("[gui] per second: guest %.0f ms, waiting for the render thread (two frames ahead) %.0f ms, GX parse %.0f ms, render thread %.0f ms, GPU wait %.0f ms\n",
                                (b[0] - lastB[0]) * k, (b[1] - lastB[1]) * k, (b[2] - lastB[2]) * k, (b[3] - lastB[3]) * k, (b[4] - lastB[4]) * k);
                    std::copy(b, b + 5, lastB);
                    {
                        // The waits above, by cause (the guest's two kinds; the parser's, or the guest's when parsing is synchronous).
                        static g2c::u64 lastWt[3] = {};
                        const g2c::u64 wt[3] = {g2c::prof::ticks(g2c::prof::WaitSliceCap), g2c::prof::ticks(g2c::prof::WaitSync), g2c::prof::ticks(g2c::prof::WaitFrames)};
                        std::printf("[gui] waits, ms a second: guest ahead of the parser %.0f, guest for all GX work (PE/CP reads, idle, EFB) %.0f, parser for the render thread (two pictures behind) %.0f\n",
                                    (wt[0] - lastWt[0]) * k, (wt[1] - lastWt[1]) * k, (wt[2] - lastWt[2]) * k);
                        std::copy(wt, wt + 3, lastWt);
                    }
                    printPerfStats(*guest.machine);
                    if (auto* gr = dynamic_cast<g2c::GpuRenderer*>(&guest.machine->renderer())) {
                        static g2c::u64 lastU = 0, lastA = 0;
                        const g2c::u64 u = gr->uberDraws.load(), all = gr->allDraws.load();
                        std::printf("[gui] %.0f%% of GPU draws on the TEV ubershader (shader or pipeline not ready)\n", all > lastA ? 100.0 * (u - lastU) / (all - lastA) : 0.0);
                        lastU = u, lastA = all;
                        // What the GX work was, a frame: the draws the CPU transformed (XF; the GPU
                        // transforms the rest) and their vertices and light evaluations, the GPU's
                        // draws, what was uploaded; why the GPU transform turned draws down (each
                        // is tried twice: in its batch, then alone); with G2C_PROF_FINE=1, where
                        // the parse time went too.
                        static g2c::u64 lastX[12] = {};
                        const g2c::u64 x[12] = {g2c::gXfDraws, g2c::gXfVerts, g2c::gXfLightEvals, gr->drawsSubmitted, gr->uploadTextureBytes, gr->uploadVertexBytes, gr->uploadXfBytes, guest.machine->mmio().viFrames(),
                                                gr->flushes, gr->submits, gr->texHashes, gr->texHashBytes};
                        const double frames = x[7] > lastX[7] ? static_cast<double>(x[7] - lastX[7]) : 1.0;
                        std::printf("[gui] a frame: %.0f draws transformed by the CPU, %.0f vertices, %.0f light evaluations, %.0f GPU draws in %.0f flushes, %.0f GPU submits; uploads %.0f KB textures, %.0f KB vertices, %.0f KB XF; %.0f textures hashed (%.0f KB)\n",
                                    (x[0] - lastX[0]) / frames, (x[1] - lastX[1]) / frames, (x[2] - lastX[2]) / frames, (x[3] - lastX[3]) / frames, (x[8] - lastX[8]) / frames,
                                    (x[9] - lastX[9]) / frames, (x[4] - lastX[4]) / frames / 1024.0, (x[5] - lastX[5]) / frames / 1024.0, (x[6] - lastX[6]) / frames / 1024.0,
                                    (x[10] - lastX[10]) / frames, (x[11] - lastX[11]) / frames / 1024.0);
                        std::copy(x, x + 12, lastX);
                        {
                            // The display-list vertex cache, a frame (its own line: scripts read the others).
                            static g2c::GxFifo::VtxCacheStats lastV{};
                            static g2c::u64 lastK[6] = {};
                            const g2c::u64 pk[6] = {gr->packHits, gr->packFallSlots, gr->packFallDepth, gr->boxSure, gr->boxTests, gr->heapUploadBytes};
                            const g2c::GxFifo& gx = guest.machine->mmio().gx();
                            const g2c::GxFifo::VtxCacheStats v = gx.vtxStats;
                            std::printf("[gui] a frame, vertex cache: %.0f sequences, %.0f hits (%.0f vertices), %.0f misses (%.0f vertices), %.0f not kept, "
                                        "%.0f vertices drawn outside display lists, %.0f KB hashed, %.1f MB held; packed: %.0f hits, %.0f fallbacks "
                                        "(%.0f slots, %.0f near/far), %.0f of %.0f box tests sure; heap %.0f KB uploaded, %.1f MB resident; verify mismatches %llu\n",
                                        (v.sequences - lastV.sequences) / frames, (v.hits - lastV.hits) / frames, (v.hitVerts - lastV.hitVerts) / frames,
                                        (v.misses - lastV.misses) / frames, (v.missVerts - lastV.missVerts) / frames, (v.notKept - lastV.notKept) / frames,
                                        (v.immediateVerts - lastV.immediateVerts) / frames, (v.hashedBytes - lastV.hashedBytes) / frames / 1024.0,
                                        gx.vtxCacheBytes() / 1048576.0, (pk[0] - lastK[0]) / frames, (pk[1] + pk[2] - lastK[1] - lastK[2]) / frames,
                                        (pk[1] - lastK[1]) / frames, (pk[2] - lastK[2]) / frames, (pk[3] - lastK[3]) / frames, (pk[4] - lastK[4]) / frames,
                                        (pk[5] - lastK[5]) / frames / 1024.0, gr->heapResident() / 1048576.0,
                                        static_cast<unsigned long long>(v.mismatches + gr->packMismatches));
                            std::copy(pk, pk + 6, lastK);
                            lastV = v;
                        }
                        static g2c::u64 lastW[6] = {}, lastZ = 0;
                        std::printf("[gui] a frame, turned down by the GPU transform: %.0f over 10 matrices, %.0f over 10 texture matrices, %.0f at or behind the eye (%.0f of them a zero matrix), %.0f past far, %.0f before near\n",
                                    (gr->cpuXfWhy[1] - lastW[1]) / frames, (gr->cpuXfWhy[2] - lastW[2]) / frames, (gr->cpuXfWhy[3] - lastW[3]) / frames,
                                    (gr->cpuXfZeroMtx - lastZ) / frames, (gr->cpuXfWhy[4] - lastW[4]) / frames, (gr->cpuXfWhy[5] - lastW[5]) / frames);
                        std::copy(gr->cpuXfWhy, gr->cpuXfWhy + 6, lastW);
                        lastZ = gr->cpuXfZeroMtx;
                        // Monitor mode: pictures a recorded frame, and the render thread's time a
                        // frame recording it and a picture replaying it (and where that went).
                        static g2c::u64 lastR[11] = {};
                        const g2c::u64 r[11] = {gr->replayFrames, gr->replayPictures, gr->replayBetween, gr->replayDraws, gr->replayTicks[0], gr->replayTicks[1],
                                                gr->replayTicks[5], gr->replayTicks[6], gr->replayTicks[2], gr->replayTicks[3], gr->replayTicks[4]};
                        if (r[0] > lastR[0]) {
                            const double rf = static_cast<double>(r[0] - lastR[0]), rp = std::max(1.0, static_cast<double>(r[1] - lastR[1]));
                            const double ms = g2c::prof::secondsPerTick() * 1000.0;
                            auto d = [&](int i) { return static_cast<double>(r[i] - lastR[i]) * ms; };
                            std::printf("[gui] replays: %.2f pictures a frame (%.2f interpolated); a frame: recording %.2f ms, matching %.2f, uploading %.2f; a picture %.2f ms: "
                                        "set-up %.2f, interpolate %.2f, near/far %.2f, draw %.2f (%.0f draws)\n",
                                        (r[1] - lastR[1]) / rf, (r[2] - lastR[2]) / rf, d(4) / rf, d(5) / rf, d(6) / rf, (d(7) + d(8) + d(9) + d(10)) / rp, d(7) / rp,
                                        d(8) / rp, d(9) / rp, d(10) / rp, (r[3] - lastR[3]) / rp);
                            // The EFB copies (its own line, so scripts reading the others still work): the recorded
                            // frames' texture copies by kind and class, what the pictures made and left out, the time.
                            static g2c::u64 lastCp[42] = {};
                            g2c::u64 cp[42];
                            std::copy(gr->copyByKind, gr->copyByKind + 24, cp);
                            std::copy(gr->copyByClass, gr->copyByClass + 4, cp + 24);
                            std::copy(gr->copiesSkipped, gr->copiesSkipped + 4, cp + 28);
                            std::copy(gr->copiesWouldSkip, gr->copiesWouldSkip + 4, cp + 32);
                            const g2c::u64 more[6] = {gr->copyTex, gr->copyPixels, gr->copyDepth, gr->copyTicks[0], gr->copyTicks[1], gr->replayCnt[9]};
                            std::copy(more, more + 6, cp + 36);
                            auto c = [&](int i) { return static_cast<double>(cp[i] - lastCp[i]); };
                            std::string kinds;
                            for (int k = 0; k < 24; k++) {
                                if (cp[k] == lastCp[k]) continue;
                                char t[48];
                                std::snprintf(t, sizeof t, "%s%s %.1f", kinds.empty() ? "" : ", ", g2c::GpuRenderer::copyKindName(k), c(k) / rf);
                                kinds += t;
                            }
                            std::printf("[gui] copies, a frame: %.1f texture copies (%.2f Mpx, %.1f depth; %s), by class: %.1f read, %.1f unread, %.1f same inputs, %.1f feedback; "
                                        "a picture makes %.1f copies (its own included); in-between pictures, a frame: %.1f copies would be left out (unread %.1f, same inputs %.1f), %.1f were; "
                                        "copy time a frame %.3f ms (texture copies %.3f, the picture's own %.3f)\n",
                                        c(36) / rf, c(37) / rf / 1e6, c(38) / rf, kinds.c_str(), c(24) / rf, c(25) / rf, c(26) / rf, c(27) / rf, c(41) / rp,
                                        (c(33) + c(34)) / rf, c(33) / rf, c(34) / rf, (c(28) + c(29) + c(30) + c(31)) / rf, (c(39) + c(40)) * ms / rf, c(39) * ms / rf, c(40) * ms / rf);
                            std::copy(cp, cp + 42, lastCp);
                        }
                        static const bool tlog = std::getenv("G2C_REPLAY_TLOG") != nullptr;
                        static g2c::u64 lastC[12] = {}, lastM[4] = {}, lastKey[2] = {}, lastRP = 0, lastRF = 0;
                        if (tlog && r[1] > lastRP) {
                            const double rp = static_cast<double>(r[1] - lastRP), rf = std::max(1.0, static_cast<double>(r[0] - lastRF));
                            const double ms = g2c::prof::secondsPerTick() * 1000.0;
                            double c[12];
                            for (int i = 0; i < 12; i++) c[i] = static_cast<double>(gr->replayCnt[i] - lastC[i]);
                            std::printf("[gui] replay counts, a picture: %.1f passes, %.1f EFB copies, %.0f draws, %.0f pipeline binds, %.0f sampler sets, %.0f scissors, %.0f TEV pushes, "
                                        "%.0f vertex binds, mean same-state run %.2f, XF %.0f KB; blended XF rows %.0f%% of the in-between pictures' image\n",
                                        c[0] / rp, c[9] / rp, c[1] / rp, c[2] / rp, c[3] / rp, c[4] / rp, c[5] / rp, c[6] / rp, c[7] > 0 ? c[1] / c[7] : 0.0, c[8] / rp / 1024.0,
                                        c[11] > 0 ? 100.0 * c[10] / c[11] : 0.0);
                            const double keyed = static_cast<double>(gr->matchKeyed - lastKey[0]);
                            std::printf("[gui] matching, a frame: keys %.3f ms, table %.3f, pairing %.3f, plan %.3f; %.0f draws keyed (%.0f%% from the vertex cache), %llu key mismatches in all\n",
                                        (gr->matchTicks[0] - lastM[0]) * ms / rf, (gr->matchTicks[1] - lastM[1]) * ms / rf, (gr->matchTicks[2] - lastM[2]) * ms / rf,
                                        (gr->matchTicks[3] - lastM[3]) * ms / rf, keyed / rf, keyed > 0 ? 100.0 * (gr->matchFast - lastKey[1]) / keyed : 0.0,
                                        static_cast<unsigned long long>(gr->matchMismatch));
                            std::copy(gr->replayCnt, gr->replayCnt + 12, lastC);
                            std::copy(gr->matchTicks, gr->matchTicks + 4, lastM);
                            lastKey[0] = gr->matchKeyed, lastKey[1] = gr->matchFast, lastRP = r[1], lastRF = r[0];
                        }
                        std::copy(r, r + 11, lastR);
                        static g2c::u64 lastP[8] = {};
                        const g2c::u64 pk[8] = {gr->peekReads, gr->peekAge[0], gr->peekAge[1], gr->peekAge[2], gr->peekAge[3], gr->peekWaits, gr->peekTimeouts, gr->peekWaitTicks};
                        if (pk[0] > lastP[0]) {
                            const double n = static_cast<double>(pk[0] - lastP[0]);
                            std::printf("[gui] depth reads: %.1f a frame; snapshot age 0: %.0f%%, 1: %.0f%%, 2: %.0f%%, 3+: %.0f%%; waits %.2f a frame (%.2f timed out), %.0f ms a second\n",
                                        n / frames, 100.0 * (pk[1] - lastP[1]) / n, 100.0 * (pk[2] - lastP[2]) / n, 100.0 * (pk[3] - lastP[3]) / n, 100.0 * (pk[4] - lastP[4]) / n,
                                        (pk[5] - lastP[5]) / frames, (pk[6] - lastP[6]) / frames, (pk[7] - lastP[7]) * k);
                        }
                        std::copy(pk, pk + 8, lastP);
                        if (g2c::prof::gFine) {
                            static g2c::u64 lastF[7] = {};
                            const g2c::prof::Bucket fb[7] = {g2c::prof::GxTexture, g2c::prof::GxDecode, g2c::prof::GxXform, g2c::prof::GxAssemble, g2c::prof::GxState, g2c::prof::GxDraw,
                                                             g2c::prof::GxVtxCache};
                            std::string line = "[gui] parse, ms a second:";
                            for (int i = 0; i < 7; i++) {
                                const g2c::u64 v = g2c::prof::ticks(fb[i]);
                                char t[64];
                                std::snprintf(t, sizeof t, " %s %.0f;", g2c::prof::kNames[fb[i]], (v - lastF[i]) * k);
                                line += t;
                                lastF[i] = v;
                            }
                            std::printf("%s\n", line.c_str());
                        }
                    }
                }
                const g2c::Machine::AudioStats a = guest.machine->takeAudioStats();
                if (a.open) {
                    std::printf("[audio] underruns %u (%.1f ms of silence), dropped %.0f ms, queued %.0f-%.0f ms, rate x%.4f-%.4f\n", a.dry, a.shortMs, a.droppedMs,
                                a.minQueuedMs, a.maxQueuedMs, a.minRatio, a.maxRatio);
                }
                std::fflush(stdout);
                lastVi = vi, lastT = t, lastFrames = pictures;
            }
        }
        // Latest guest frame -> SDL texture.
        // Pictures with their own times (variable refresh, or a frame rate above the display's): wait for the earliest queued one (at most one refresh) instead of the compositor's frame.
        if (guest.machine && guest.vrrHz > 0.0) canvas->waitForPicture(guest.machine->renderer().nextDueNs());
        if (guest.machine) guest.machine->renderer().presentDue(SDL_GetTicksNS());
        // The game's current picture: on the GPU already, or uploaded from `frame`.
        SDL_GPUTexture* picture = nullptr;
        const g2c::u64 pictureGen = guest.generation;
        // A button later in this frame (Host and play, Play on another save) can restart the game:
        // the old renderer and its pictures are freed then, so a picture of an earlier run is dropped.
        auto pictureCurrent = [&] {
            if (guest.generation != pictureGen) picture = nullptr;
        };
        if (guest.machine) {
            g2c::GxBackend& r = guest.machine->renderer();
            g2c::u32 pw = 0, ph = 0;
            if (!r.currentPicture(picture, pw, ph)) {
                std::lock_guard<std::mutex> fl(r.frameLock);
                if (r.frameW && r.frameCount != gameTexFrame) {
                    canvas->updateTexture(cpuPicture, static_cast<int>(r.frameW), static_cast<int>(r.frameH), r.frame.data());
                    gameTexFrame = r.frameCount;
                }
                picture = canvas->gpuTexture(cpuPicture);
            }
        }
        SDL_FRect gameRect{0, 0, 0, 0};
        if (gameView) {
            // Full-window game view in the chosen shape (letterboxed or pillarboxed), with the
            // launcher's overlays on top. A game started in 4:3 stays 4:3 until it restarts.
            int ww = 0, wh = 0;
            SDL_GetWindowSizeInPixels(window, &ww, &wh);
            const float shape = guest.machine->wideScreen() ? viewAspect(settings, ww, wh) : 4.0f / 3.0f;
            if (guest.machine->wideScreen()) guest.machine->screenAspect = shape;
            float h = static_cast<float>(wh), w = h * shape;
            if (w > ww) w = static_cast<float>(ww), h = w / shape;
            // Internal resolution: enough pixels for the picture's size in the window (the Wii shows
            // 456 of its 528 lines), or a fixed multiple; wider than 4:3 widens it so pixels stay
            // square (the Wii's 640 columns always span the whole width).
            {
                const float fixed = g2c::resolutionValue(settings.resolution);
                // "Match window" adapts: when the game cannot hold 60 VI frames per second it draws
                // fewer pixels (down to the Wii's own), and after 10 steady seconds it tries more.
                static float autoCap = 1.0f;
                static g2c::u64 capVi = 0, capT = 0;
                static int steady = 0;
                const g2c::u64 now = SDL_GetTicksNS(), vi = guest.machine->mmio().viFrames();
                const float target = std::clamp(h / 456.0f, 1.0f, 4.0f);
                if (now - capT >= 1000000000ull) {
                    const double rate = capT && vi >= capVi ? static_cast<double>(vi - capVi) * 1e9 / static_cast<double>(now - capT) : 60.0;
                    if (fixed <= 0 && rate < 56.0 && guest.machine->limitSpeed.load() && target * autoCap > 1.01f) {
                        autoCap = std::max(autoCap * 0.8f, 1.0f / target), steady = 0;
                    } else if (rate >= 59.0 && autoCap < 1.0f && ++steady >= 10) {
                        autoCap = std::min(1.0f, autoCap * 1.15f), steady = 0;
                    } else if (rate < 59.0) {
                        steady = 0;
                    }
                    capVi = vi, capT = now;
                }
                const float s = fixed > 0 ? fixed : std::max(1.0f, target * autoCap);
                guest.machine->renderer().setResolutionScale(s * shape / (4.0f / 3.0f), s);
            }
            gameRect = {(ww - w) * 0.5f, (wh - h) * 0.5f, w, h};
            float mx = 0, my = 0;
            SDL_GetMouseState(&mx, &my);
            const float dpi = SDL_GetWindowPixelDensity(window);
            // Center pointer: the gamepad's pointer to the picture's middle (its button, or the key while the
            // gamepad has the pointer), else the mouse arrow (only while it is over this window)
            if (centerPointer && !menuOpen && !mouseCam.dragging) {
                if (centerPointer == 2 || (aim.active && gamepad)) {
                    aim.x = aim.y = 0.0f, aim.active = true;
                } else if (SDL_GetMouseFocus() == window) {
                    mx = (gameRect.x + gameRect.w * 0.5f) / dpi, my = (gameRect.y + gameRect.h * 0.5f) / dpi;
                    SDL_WarpMouseInWindow(window, mx, my);
                }
            }
            mx *= dpi, my *= dpi;
            static const bool ignoreMousePointer = std::getenv("G2C_IGNORE_MOUSE") != nullptr;  // tests
            viewHovered = !ignoreMousePointer && !playerListHeld && mx >= gameRect.x && mx < gameRect.x + gameRect.w && my >= gameRect.y && my < gameRect.y + gameRect.h;
            pointerX = (mx - gameRect.x) / gameRect.w * 2.0f - 1.0f;
            pointerY = (my - gameRect.y) / gameRect.h * 2.0f - 1.0f;
            ImDrawList* fg = ImGui::GetForegroundDrawList();
            const float sc = 1.0f / dpi;  // ImGui works in window points
            const ImVec2 g0(gameRect.x * sc, gameRect.y * sc), g1((gameRect.x + gameRect.w) * sc, (gameRect.y + gameRect.h) * sc);
            if ((appState == g2c::AppState::Initializing || skipBlack > 0 || !picture) && !cover.on && !joinWait.on) {  // (the covers below fill it themselves)
                const bool opaque = appState == g2c::AppState::Initializing || !picture;
                fg->AddRectFilled(g0, g1, IM_COL32(0, 0, 0, opaque ? 255 : static_cast<int>(skipBlack * 255)));
                const char* t = appState == g2c::AppState::Initializing ? "Cosmic Co-op  -  loading..." : "";
                fg->AddText(ImVec2(g1.x - 220 * (g1.y - g0.y) / 600.0f, g1.y - 30), IM_COL32(170, 190, 255, 200), t);
            }
            const bool showBack = onFileSelect() && guest.machine->fileListActive.load();
            if (menu.usingLayouts()) {
                static const bool ignoreBackMouse = std::getenv("G2C_IGNORE_MOUSE") != nullptr;  // tests
                mi.mouseValid = viewHovered && !ignoreBackMouse;
                mi.mouseX = mx, mi.mouseY = my;  // render pixels
                if (menu.updateBackButton(showBack, mi, gameRect, frameDt)) goBack();
                const g2c::u64 pauseVi = guest.machine ? guest.machine->pauseMenuVi.load() : 0;
                const bool pauseUp = guest.machine && appState == g2c::AppState::Game && !settingsOverlay && pauseVi != 0 &&
                                     guest.machine->mmio().viFrames() <= pauseVi + 3;
                // The pause screen's buttons follow the game's own pointer (the mouse, the gamepad's
                // aim or a Wii Remote), and Jump (A) clicks them as well as the mouse button.
                const g2c::u8 partyPhase = guest.machine ? guest.machine->coopPartyView().phase : 0;
                const bool withCharacter = !(partyPhase >= 2 && partyPhase <= 4);
                // Right puts the pointer on Character (Settings when it isn't there), down and up go
                // between the two, left lets the pointer go, as moving the pointer itself does
                if (guest.machine) {
                    auto& p = guest.machine->pad;
                    const g2c::u32 b = p.buttons.load();
                    const float sx = p.stickX.load(), sy = p.stickY.load();
                    const int stickDir = std::max(std::fabs(sx), std::fabs(sy)) < 0.6f ? 0 : std::fabs(sx) > std::fabs(sy) ? (sx > 0 ? 4 : 3) : (sy > 0 ? 1 : 2);
                    const int dir = (b & 0x2) ? 4 : (b & 0x1) ? 3 : (b & 0x4) ? 2 : (b & 0x8) ? 1 : stickDir;
                    if (!pauseUp) {
                        pauseSnap.button = 0;
                    } else if (dir && dir != pauseSnap.lastDir) {
                        int to = pauseSnap.button;
                        if (dir == 4 && !to) to = withCharacter ? 2 : 1;
                        else if (dir == 2 && to == 2) to = 1;
                        else if (dir == 1 && to == 1 && withCharacter) to = 2;
                        else if (dir == 3) to = 0;
                        if (to && !pauseSnap.button) pauseSnap.fromX = pauseSnap.srcX, pauseSnap.fromY = pauseSnap.srcY;
                        pauseSnap.button = to;
                    }
                    pauseSnap.lastDir = dir;
                    if (pauseSnap.button && std::hypot(pauseSnap.srcX - pauseSnap.fromX, pauseSnap.srcY - pauseSnap.fromY) > 0.15f) pauseSnap.button = 0;
                    if (pauseSnap.button) {
                        const SDL_FPoint at = menu.pauseButtonAt(pauseSnap.button);
                        pauseSnap.x = (at.x - gameRect.x) / gameRect.w * 2.0f - 1.0f, pauseSnap.y = (at.y - gameRect.y) / gameRect.h * 2.0f - 1.0f;
                        p.pointerX = pauseSnap.x, p.pointerY = pauseSnap.y;
                    }
                    p.pauseDirectionsHidden = !pauseUp ? 0 : pauseSnap.button ? 2 : 1;
                }
                g2c::MenuInput pmi = mi;
                if (guest.machine) {
                    const float gx = guest.machine->pad.pointerX.load(), gy = guest.machine->pad.pointerY.load();
                    pmi.mouseValid = (aim.active || pauseSnap.button || !ignoreBackMouse) && gx >= -1.0f && gx <= 1.0f && gy >= -1.0f && gy <= 1.0f;
                    pmi.mouseX = gameRect.x + (gx + 1.0f) * 0.5f * gameRect.w;
                    pmi.mouseY = gameRect.y + (gy + 1.0f) * 0.5f * gameRect.h;
                    pmi.mouseClicked = mi.mouseClicked || aPress;
                }
                const int pick = menu.updatePauseButtons(pauseUp, withCharacter, pmi, gameRect, frameDt);
                if (pick == 1 || (pauseUp && settingsKey)) {
                    settingsOverlay = true;
                    menu.openOverlay(settings);
                    guest.machine->pad.buttons.store(0), guest.machine->pad.stickX.store(0), guest.machine->pad.stickY.store(0);
                } else if (pick == 2 && guest.machine) {
                    settingsOverlay = true;  // the character list; picking one asks the pause menu "Play as ...?"
                    menu.openCharacters(settings);
                    guest.machine->pad.buttons.store(0), guest.machine->pad.stickX.store(0), guest.machine->pad.stickY.store(0);
                }
                // "Play as ...?" answered yes: the runtime already plays that character; keep it.
                if (guest.machine) {
                    const int now = guest.machine->characterSwitched.exchange(-1);
                    if (now >= 0) {
                        settings.qol[static_cast<int>(g2c::Qol::Character)] = now;
                        guest.qol = settings.qol;
                        settings.save(settingsPath);
                    }
                }
            } else if (showBack) {
                const float ui = (g1.y - g0.y) / 456.0f;
                const ImVec2 p0(g0.x + 16 * ui, g1.y - 52 * ui), p1(g0.x + 136 * ui, g1.y - 16 * ui);
                const ImVec2 m = ImGui::GetIO().MousePos;
                const bool over = m.x >= p0.x && m.x < p1.x && m.y >= p0.y && m.y < p1.y;
                const float round = (p1.y - p0.y) * 0.5f;
                fg->AddRectFilled(ImVec2(p0.x + 2 * ui, p0.y + 3 * ui), ImVec2(p1.x + 2 * ui, p1.y + 3 * ui), IM_COL32(0, 20, 60, 90), round);
                fg->AddRectFilled(p0, p1, over ? IM_COL32(205, 235, 255, 245) : IM_COL32(255, 255, 255, 240), round);
                fg->AddRect(p0, p1, over ? IM_COL32(40, 170, 255, 255) : IM_COL32(80, 160, 230, 230), round, 0, (over ? 3.5f : 2.5f) * ui);
                {
                    const char* label = "< Back";
                    ImFont* font = ImGui::GetFont();
                    const float size = 20 * ui;
                    const ImVec2 ts = font->CalcTextSizeA(size, 1e9f, 0, label);
                    fg->AddText(font, size, ImVec2((p0.x + p1.x - ts.x) * 0.5f, (p0.y + p1.y - ts.y) * 0.5f), IM_COL32(30, 60, 110, 255), label);
                }
                if (over && ImGui::IsMouseClicked(ImGuiMouseButton_Left)) goBack();
            }
            if (!menuOpen) coopPanel.close(), savePicker.close();
            if (menuOpen) {
                // A stick (a gamepad's left one, or the Nunchuk's) moves through the menus as the D-pad does, repeating while held
                {
                    float sx = 0, sy = 0;  // +y up
                    if (gamepad) sx = SDL_GetGamepadAxis(gamepad, SDL_GAMEPAD_AXIS_LEFTX) / 32767.0f, sy = -SDL_GetGamepadAxis(gamepad, SDL_GAMEPAD_AXIS_LEFTY) / 32767.0f;
                    const g2c::WiiRemoteState remote = wiiRemote.state();
                    if (remote.connected && remote.nunchuk && std::max(std::fabs(remote.stickX), std::fabs(remote.stickY)) > std::max(std::fabs(sx), std::fabs(sy)))
                        sx = remote.stickX, sy = remote.stickY;
                    const int dir = std::max(std::fabs(sx), std::fabs(sy)) < 0.5f ? 0 : std::fabs(sx) > std::fabs(sy) ? (sx > 0 ? 4 : 3) : (sy > 0 ? 1 : 2);
                    static int stickDir = 0;
                    static Uint64 stickNext = 0;
                    const Uint64 now = SDL_GetTicks();
                    const bool step = dir != 0 && (dir != stickDir || now >= stickNext);
                    if (dir != stickDir) stickNext = now + 400;
                    else if (step) stickNext = now + 120;
                    stickDir = dir;
                    if (step) (dir == 1 ? mi.up : dir == 2 ? mi.down : dir == 3 ? mi.left : mi.right) = true;
                }
                static const bool ignoreMouse = std::getenv("G2C_IGNORE_MOUSE") != nullptr;  // tests
                mi.mouseValid = viewHovered && !ignoreMouse;
                g2c::MenuAction act;
                // The Host Co-op / Join Co-op page is up: it takes the input; the menu behind it waits.
                const g2c::MenuInput menuIn = coopPanel.isOpen() || savePicker.isOpen() ? g2c::MenuInput{} : mi;
                if (coopPanel.isOpen() && coopPanel.frame(mi, settings, *guest.coopNet, profiles, g0, g1)) settings.save(settingsPath);
                // Play Solo's save profiles
                if (savePicker.isOpen()) {
                    const auto r = savePicker.frame(mi, profiles, settings.lastProfile, g0, g1);
                    if (r == g2c::SavePicker::Result::Play) playProfile(settings.lastProfile, "");
                    if (r != g2c::SavePicker::Result::None) settings.save(settingsPath);
                }
                if (menu.usingLayouts()) {
                    g2c::MenuInput li = menuIn;
                    li.mouseX = mx, li.mouseY = my;  // render pixels
                    act = menu.update(li, settings, gameRect, frameDt);
                } else {
                    g2c::MenuInput li = menuIn;
                    li.mouseX = mx * sc, li.mouseY = my * sc;
                    act = menu.frameImGui(li, settings, g0.x, g0.y, g1.x, g1.y);
                }
                g2c::TitleMenu::drawCredits(ImGui::GetForegroundDrawList(), g0.x, g0.y, g1.x, g1.y, menu.onMainPage() && !coopPanel.isOpen() && !savePicker.isOpen());
                if (act == g2c::MenuAction::OnlineCoop) coopPanel.open(menu.coopTab());
                if (const int play = coopPanel.takePlay(); play == 1) {  // Host and play: in the save profile picked
                    settings.save(settingsPath);
                    if (classic) startup.playSolo();
                    else playProfile(settings.lastProfile, "Hosting ");
                } else if (play == 2) {  // Join and play: connect, get the host's save, then start in it
                    settings.save(settingsPath);
                    joinWait = JoinWait{}, joinWait.on = true;
                }
                if (act == g2c::MenuAction::PlaySolo) {
                    if (classic) playClassic();
                    else savePicker.open();
                    settings.save(settingsPath);
                } else if (act == g2c::MenuAction::Warp) {
                    // (save profiles: in the profile the game runs on, its file picked by itself)
                    if (guest.machine) guest.machine->requestWarp(menu.warpStage(), menu.warpMission());
                    if (!classic && mounted.kind == Mount::Kind::Profile && !mounted.profile.empty() && guest.machine) {
                        guest.machine->autoFile = 1, guest.machine->autoFileStarted = false, guest.machine->autoFileIcon = fileIcon(), guest.machine->autoFileFollowHost = false;
                        setCover(Cover::To::Game, false, "Debug Warp: " + menu.warpStage());
                    } else {
                        startup.playSolo();
                    }
                    settings.save(settingsPath);
                } else if (act == g2c::MenuAction::Exit) {
                    running = false;
                } else if (act == g2c::MenuAction::SettingsChanged) {
                    guest.qol = settings.qol;
                    if (guest.machine) guest.machine->setQol(settings.qol);
                    settings.save(settingsPath);
                } else if (act == g2c::MenuAction::CharacterPicked) {
                    if (guest.machine) guest.machine->requestCharacter = menu.pickedCharacter();
                } else if (act == g2c::MenuAction::WindowModeChanged) {
                    applyWindowMode(settings.windowMode);
                    settings.save(settingsPath);
                }
                if (settingsOverlay && !menu.overlayOpen()) {
                    settingsOverlay = false;
                    suppressButtons = ~0u;  // whatever is still held when it closes waits for a release
                }
            }
            // The other players' name tags (online co-op), over the game picture in play.
            chatAllowed = appState == g2c::AppState::Game && !menuOpen && picture && !cover.on && !joinWait.on && !settings.debugPanel && guest.coopNet->active();
            if (!chatAllowed) chatOpen = false;
            if (appState == g2c::AppState::Game && !menuOpen && picture) {
                if (settings.showFps) {
                    const Uint64 nowNs = SDL_GetTicksNS();
                    if (nowNs - gFpsSince >= 1000000000ull) {
                        gFpsShown = static_cast<int>(std::lround(gFpsPresented * 1e9 / static_cast<double>(nowNs - gFpsSince)));
                        gFpsPresented = 0, gFpsSince = nowNs;
                    }
                    const std::string txt = std::to_string(gFpsShown) + " FPS";
                    const float ui = std::clamp((g1.y - g0.y) / 456.0f, 0.75f, 3.0f);
                    ImDrawList* fl = ImGui::GetForegroundDrawList();
                    const ImVec2 pos(g0.x + 8 * ui, g0.y + 6 * ui);
                    // A translucent dark box so the counter stays readable over bright ground.
                    const ImVec2 textSize = ImGui::GetFont()->CalcTextSizeA(16 * ui, FLT_MAX, 0.0f, txt.c_str());
                    const ImVec2 pad(4 * ui, 2 * ui);
                    fl->AddRectFilled(ImVec2(pos.x - pad.x, pos.y - pad.y), ImVec2(pos.x + textSize.x + pad.x, pos.y + textSize.y + pad.y), IM_COL32(0, 0, 0, 110), 4 * ui);
                    fl->AddText(ImGui::GetFont(), 16 * ui, ImVec2(pos.x + 1, pos.y + 1), IM_COL32(0, 0, 0, 200), txt.c_str());
                    fl->AddText(ImGui::GetFont(), 16 * ui, pos, IM_COL32(255, 255, 255, 235), txt.c_str());
                }
                if (guest.held) {
                    const float ui = std::clamp((g1.y - g0.y) / 456.0f, 0.75f, 3.0f);
                    const char* txt = "Paused";
                    const ImVec2 ts = ImGui::GetFont()->CalcTextSizeA(28 * ui, FLT_MAX, 0.0f, txt);
                    const ImVec2 pos((g0.x + g1.x - ts.x) * 0.5f, (g0.y + g1.y - ts.y) * 0.5f);
                    ImDrawList* fl = ImGui::GetForegroundDrawList();
                    fl->AddRectFilled(ImVec2(pos.x - 14 * ui, pos.y - 6 * ui), ImVec2(pos.x + ts.x + 14 * ui, pos.y + ts.y + 6 * ui), IM_COL32(0, 0, 0, 140), 6 * ui);
                    fl->AddText(ImGui::GetFont(), 28 * ui, pos, IM_COL32(255, 255, 255, 240), txt);
                }
                // (a seeker blinded in Hide sees no name tags: their black screen is on the canvas, under ImGui)
                const g2c::Machine::CoopPartyView pv = guest.machine->coopPartyView();
                const bool blind = pv.phase == 3 && pv.myRole == 2;
                if (!blind) g2c::drawCoopTags(ImGui::GetBackgroundDrawList(), *guest.machine, *canvas, g0, g1);
                g2c::drawCoopNotices(ImGui::GetBackgroundDrawList(), *guest.machine, g0, g1);
                if (!blind) g2c::drawCoopRaceScoreboard(ImGui::GetBackgroundDrawList(), *guest.machine, *canvas, g0, g1);
                g2c::drawCoopPartyHud(ImGui::GetBackgroundDrawList(), *guest.machine, g0, g1);
                {
                    const bool wasOpen = chatOpen;
                    g2c::drawCoopChat(ImGui::GetBackgroundDrawList(), *guest.machine, g0, g1, chatOpen);
                    if (wasOpen && !chatOpen) chatSwallow = ImGui::IsKeyPressed(ImGuiKey_Escape, false) ? SDL_SCANCODE_ESCAPE : SDL_SCANCODE_RETURN;
                }
                if (playerListHeld || showPlayers) g2c::drawCoopPlayerList(*guest.machine, *canvas, g0, g1);
                if (powerBar) {
                    const int m = g2c::drawPowerUpBar(ImGui::GetForegroundDrawList(), *canvas, importer.gameDataDir() / "files", g0, g1, guest.machine->pad.pointerX.load(),
                                                      guest.machine->pad.pointerY.load(), powerBarClick, g2c::gPowerUpModes.load(), g2c::gPowerUpNow.load(),
                                                      lastUsedKeyboard || !gamepad ? g2c::InputBinds::keyName(settings.binds.key[g2c::InputBinds::PowerUpBar])
                                                                                   : g2c::InputBinds::padName(settings.binds.pad[g2c::InputBinds::PowerUpBar]));
                    powerBarClick = false;
                    if (m >= 0) g2c::gPowerUpPick = m, powerBar = false;
                }
            } else if (appState == g2c::AppState::Game && menuOpen && picture) {
                // (under a menu too: the game runs on behind Settings, and a blinded seeker must not see it)
                g2c::drawCoopPartyHud(ImGui::GetBackgroundDrawList(), *guest.machine, g0, g1);
            }
            // The cover while the game starts on a save, and Join Co-op's wait
            if (cover.on || joinWait.on) {
                const float H = g1.y - g0.y, ui = std::clamp(H / 456.0f, 0.75f, 3.0f);
                const g2c::CoopStatus st = guest.coopNet->status();
                // Joining a session (the wait, then the game starting on the host's save): the join screen
                const bool joining = joinWait.on || (cover.to == Cover::To::Game && mounted.kind == Mount::Kind::Guest);
                // and hosting one (the game starting on the host's save): the same screen, as the host
                const bool hosting = !joining && cover.to == Cover::To::Game && (st.mode == g2c::CoopStatus::Mode::Hosting || cover.title.rfind("Hosting ", 0) == 0);
                const ImVec2 d1 = ImGui::GetIO().DisplaySize;
                {
                    g2c::JoinScreenState js;
                    std::string host = "the host";
                    for (const g2c::CoopPlayerInfo& pl : st.players) {
                        if (pl.id == 0 && !pl.name.empty()) host = pl.name;
                        if (pl.present) js.players.push_back({pl.name, pl.bubbleCharacter, pl.toadColour, pl.yoshiColour, true});
                    }
                    const bool joined = st.mode == g2c::CoopStatus::Mode::Joined;
                    js.maxPlayers = joined || st.mode == g2c::CoopStatus::Mode::Hosting ? guest.coopNet->maxPlayers() : 0;
                    js.heroCharacter = guest.machine ? guest.machine->qolValue(g2c::Qol::Character) : settings.qol[static_cast<int>(g2c::Qol::Character)];
                    if (!joining && !hosting) {  // solo: the same screen, with what is loading
                        js.solo = true, js.title = cover.title;
                        js.status = cover.to == Cover::To::Menu ? "Back to the main menu..." : cover.booting ? "Starting the game..." : cover.pendingPlay ? "Opening the save file..." : "Getting your galaxy ready...";
                        js.progress = cover.to == Cover::To::Menu ? -1.0f : cover.booting ? 0.4f : cover.pendingPlay ? 0.65f : 0.85f;
                    } else if (hosting) {
                        js.status = cover.booting ? "Hosting: starting the game on your save..." : cover.pendingPlay ? "Hosting: opening your save file..." : "Hosting: getting your galaxy ready...";
                        if (!st.roomCode.empty()) js.status += "  Room code " + st.roomCode;
                        js.progress = cover.booting ? 0.4f : cover.pendingPlay ? 0.65f : 0.85f;
                    } else if (joinWait.on) {
                        js.error = !joinWait.error.empty();
                        js.status = js.error ? joinWait.error : joined ? "Syncing " + host + "'s save..." : "Connecting to the Galactic Lobby...";
                        js.progress = js.error ? -1.0f : joined ? 0.35f : 0.12f;
                    } else {
                        js.status = cover.booting ? "Starting the game on " + host + "'s save..." : cover.pendingPlay ? "Opening " + host + "'s save file..." : "Traveling to " + host + "'s galaxy...";
                        js.progress = cover.booting ? 0.5f : cover.pendingPlay ? 0.7f : 0.88f;
                    }
                    // in a window at the back, so its Cancel button shows over it
                    ImGui::SetNextWindowPos(ImVec2(0, 0));
                    ImGui::SetNextWindowSize(d1);
                    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
                    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0);
                    ImGui::Begin("##joinscreen", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoInputs | ImGuiWindowFlags_NoBackground | ImGuiWindowFlags_NoSavedSettings |
                                                              ImGuiWindowFlags_NoBringToFrontOnFocus | ImGuiWindowFlags_NoFocusOnAppearing);
                    g2c::drawJoinScreen(ImGui::GetWindowDrawList(), *canvas, guest.machine.get(), firstRun.titleFont(), firstRun.bodyFont(), exeDir() / "data", joinLogo, ImVec2(0, 0), d1, js);
                    ImGui::End();
                    ImGui::PopStyleVar(2);
                }
                if (joinWait.on) {  // its Cancel / Back button, at the top right, in the join screen's glass look
                    const float u = std::min(d1.y, d1.x * 9 / 16) / 1080, bw = 220 * u, bh = 60 * u;
                    ImGui::SetNextWindowPos(ImVec2(d1.x - 48 * u - bw, 36 * u));
                    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
                    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0);
                    ImGui::PushStyleVar(ImGuiStyleVar_FrameRounding, bh / 2);
                    ImGui::PushStyleVar(ImGuiStyleVar_FrameBorderSize, 2 * u);
                    ImGui::PushStyleColor(ImGuiCol_Button, IM_COL32(14, 22, 60, 200));
                    ImGui::PushStyleColor(ImGuiCol_ButtonHovered, IM_COL32(45, 27, 78, 235));
                    ImGui::PushStyleColor(ImGuiCol_ButtonActive, IM_COL32(56, 189, 248, 200));
                    ImGui::PushStyleColor(ImGuiCol_Border, IM_COL32(140, 200, 255, 220));
                    ImGui::PushStyleColor(ImGuiCol_Text, IM_COL32(225, 240, 255, 255));
                    ImGui::Begin("##joinwait", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoBackground | ImGuiWindowFlags_AlwaysAutoResize);
                    if (ImFont* f = firstRun.titleFont()) ImGui::PushFont(f), ImGui::SetWindowFontScale(28 * u / f->FontSize);
                    const bool pressed = ImGui::Button(joinWait.error.empty() ? "Cancel" : "Back", ImVec2(bw, bh));
                    if (firstRun.titleFont()) ImGui::PopFont();
                    ImGui::End();
                    ImGui::PopStyleColor(5);
                    ImGui::PopStyleVar(4);
                    if (pressed || ImGui::IsKeyPressed(ImGuiKey_Escape)) {
                        if (joinWait.error.empty()) guest.coopNet->requestDisconnect();
                        joinWait = JoinWait{};
                    }
                }
            }
            if (!menuNotice.empty() && menuOpen && SDL_GetTicks() / 1000.0 - menuNoticeAt < 6) {
                const ImVec2 ns = ImGui::CalcTextSize(menuNotice.c_str());
                fg->AddText(ImVec2((g0.x + g1.x - ns.x) * 0.5f, g0.y + 12), IM_COL32(255, 205, 120, 255), menuNotice.c_str());
            }
            // A newer release (updater.hpp): a small card at the top right of the plain main menu
            if (menuOpen && menu.onMainPage() && !coopPanel.isOpen() && !savePicker.isOpen() && !cover.on && !joinWait.on) {
                using US = g2c::UpdateStatus;
                const US us = g2c::updateStatus();
                if (us.state == US::Restart) {
                    restartAfterExit = true;
                    running = false;
                } else if (us.state == US::Available || us.state == US::Downloading || us.state == US::Installing || us.state == US::NotWritable || us.state == US::Failed) {
                    const float ui = std::clamp((g1.y - g0.y) / 456.0f, 0.75f, 3.0f);
                    // the co-op pages' look: navy rounded panel, UI font, white text, star-yellow accent, light buttons
                    const ImVec4 accent(1.0f, 0.86f, 0.25f, 1.0f);
                    ImFont* uiFont = g2c::menuPanelFont();
                    const float fsc = uiFont ? ui * 15.0f / uiFont->FontSize : ui;
                    ImGui::SetNextWindowPos(ImVec2(g1.x - 12 * ui, g0.y + 12 * ui), ImGuiCond_Always, ImVec2(1, 0));
                    ImGui::SetNextWindowSize(ImVec2(230 * ui, 0));
                    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 14 * ui);
                    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 2 * ui);
                    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(16 * ui, 12 * ui));
                    ImGui::PushStyleVar(ImGuiStyleVar_FrameRounding, 8 * ui);
                    ImGui::PushStyleVar(ImGuiStyleVar_FramePadding, ImVec2(10 * ui, 6 * ui));
                    ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing, ImVec2(10 * ui, 8 * ui));
                    ImGui::PushStyleColor(ImGuiCol_WindowBg, IM_COL32(12, 26, 66, 238));
                    ImGui::PushStyleColor(ImGuiCol_Border, IM_COL32(90, 160, 235, 255));
                    ImGui::PushStyleColor(ImGuiCol_Text, IM_COL32(235, 242, 255, 255));
                    ImGui::PushStyleColor(ImGuiCol_FrameBg, ImVec4(1, 1, 1, 0.10f));
                    ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(1, 1, 1, 0.92f));
                    ImGui::PushStyleColor(ImGuiCol_ButtonHovered, ImVec4(0.80f, 0.92f, 1.0f, 1.0f));
                    ImGui::PushStyleColor(ImGuiCol_ButtonActive, ImVec4(0.60f, 0.82f, 1.0f, 1.0f));
                    ImGui::PushStyleColor(ImGuiCol_PlotHistogram, accent);
                    ImGui::Begin("##update", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings);
                    if (uiFont) ImGui::PushFont(uiFont);
                    ImGui::SetWindowFontScale(fsc);
                    const float cw = ImGui::GetContentRegionAvail().x;
                    if (us.state == US::Available) {
                        ImGui::TextUnformatted("Update available");
                        ImGui::SameLine();
                        ImGui::TextColored(accent, "v%s", us.version.c_str());
                        if (g2c::menuPanelButton("Update", cw)) g2c::updateInstall(exeDir());
                    } else if (us.state == US::Downloading || us.state == US::Installing) {
                        ImGui::TextUnformatted("Updating to ");
                        ImGui::SameLine(0, 0);
                        ImGui::TextColored(accent, "v%s", us.version.c_str());
                        ImGui::SameLine(0, 0);
                        ImGui::TextUnformatted("...");  // (the menu font has no ellipsis glyph: it drew "?")
                        ImGui::ProgressBar(us.state == US::Installing ? 1.0f : us.progress, ImVec2(-1, 8 * ui), "");
                    } else {
                        ImGui::PushStyleColor(ImGuiCol_Text, g2c::menuMutedColour());
                        ImGui::TextWrapped("%s", us.state == US::NotWritable ? "Move the game out of Program Files to update." : "Update failed.");
                        ImGui::PopStyleColor();
                        if (!g2c::updatePageUrl().empty() && g2c::menuPanelButton("Download page", cw)) SDL_OpenURL(g2c::updatePageUrl().c_str());
                    }
                    if (uiFont) ImGui::PopFont();
                    ImGui::End();
                    ImGui::PopStyleColor(8);
                    ImGui::PopStyleVar(6);
                }
            }
        }

        if (!gameView && !haveData) {
            // First run: the player's own game hasn't been imported yet (first_run.hpp).
            const auto st = importer.state();
            g2c::FirstRunStatus fs;
            fs.kind = importer.busy() ? g2c::FirstRunStatus::Kind::Working
                      : st == g2c::GameDataImporter::State::Failed                                                  ? g2c::FirstRunStatus::Kind::Failed
                      : st == g2c::GameDataImporter::State::Done                                                    ? g2c::FirstRunStatus::Kind::Done
                                                                                                                     : g2c::FirstRunStatus::Kind::Waiting;
            fs.converting = st == g2c::GameDataImporter::State::Converting;
            fs.progress = importer.progress();
            fs.message = importer.message();
            {
                std::lock_guard<std::mutex> g(pick.lock);
                fs.pickerOpen = pick.pending;
            }
            const g2c::FirstRunAction a = firstRun.frame(mi, fs);
            if (a == g2c::FirstRunAction::PickFolder) {
                {
                    std::lock_guard<std::mutex> g(pick.lock);
                    pick.pending = true;
                }
                SDL_ShowOpenFolderDialog(onFolderChosen, &pick, window, nullptr, false);
            } else if (a == g2c::FirstRunAction::PickImage) {
                {
                    std::lock_guard<std::mutex> g(pick.lock);
                    pick.pending = true;
                }
                // ISO and WBFS go through the player's Dolphin (launcher.cpp)
                static const SDL_DialogFileFilter kRvz[] = {{"Disc image (RVZ, ISO, WBFS)", "rvz;iso;wbfs"}};
                SDL_ShowOpenFileDialog(onFolderChosen, &pick, window, kRvz, 1, nullptr, false);
            }
        } else if (!gameView) {
        const ImGuiViewport* vp = ImGui::GetMainViewport();
        ImGui::SetNextWindowPos(vp->WorkPos);
        ImGui::SetNextWindowSize(vp->WorkSize);
        ImGui::Begin("Galaxy2Coop", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove);
        ImGui::Text("Galaxy2Coop developer panel");
        ImGui::Separator();

        if (!boot.loaded) {
            ImGui::TextColored(ImVec4(1, 0.4f, 0.4f, 1), "Boot failed: %s", boot.error.c_str());
        } else {
            ImGui::Text("Game data: %s", importer.gameDataDir().string().c_str());
            ImGui::Text("main.dol verified (SHA-1 %s), entry point 0x%08X", g2c::kExpectedDolSha1, boot.dol.entryPoint);
            if (ImGui::BeginTable("sections", 4, ImGuiTableFlags_Borders | ImGuiTableFlags_RowBg)) {
                ImGui::TableSetupColumn("Section");
                ImGui::TableSetupColumn("Address");
                ImGui::TableSetupColumn("Size");
                ImGui::TableSetupColumn("File offset");
                ImGui::TableHeadersRow();
                int ti = 0, di = 0;
                for (const auto& s : boot.dol.sections) {
                    ImGui::TableNextRow();
                    ImGui::TableNextColumn();
                    ImGui::Text("%s%d", s.isText ? "text" : "data", s.isText ? ti++ : di++);
                    ImGui::TableNextColumn();
                    ImGui::Text("0x%08X", s.address);
                    ImGui::TableNextColumn();
                    ImGui::Text("0x%X", s.size);
                    ImGui::TableNextColumn();
                    ImGui::Text("0x%X", s.fileOffset);
                }
                ImGui::EndTable();
            }
            ImGui::Text("BSS 0x%08X (+0x%X)  |  MEM1 24 MiB, MEM2 64 MiB mapped", boot.dol.bssAddress, boot.dol.bssSize);
            ImGui::Text("Lifted functions registered: %zu", g2c::registered_func_count());
            ImGui::TextWrapped("Lifter: %s", g2c_lift_stats);
            if (ImGui::Button("Run smoke test")) {
                boot.smoke = g2c::run_smoke_tests(*boot.mem);
            }
            for (const auto& r : boot.smoke) {
                ImGui::TextColored(r.pass ? ImVec4(0.4f, 1, 0.4f, 1) : ImVec4(1, 0.4f, 0.4f, 1), "%s  %s  (%s)",
                                   r.pass ? "PASS" : "FAIL", r.name.c_str(), r.detail.c_str());
            }
            ImGui::SeparatorText("Boot (interpreter)");
            if (!guest.running) {
                if (ImGui::Button("Boot game")) {
                    startGame(importer.gameDataDir());
                }
            } else if (ImGui::Button("Stop")) {
                guest.halt();
            }
            ImGui::SameLine();
            {
                std::lock_guard<std::mutex> g(guest.lock);
                ImGui::Text("%s  |  %.1fM instructions  |  %llu VI frames", guest.status.c_str(), guest.insns / 1e6,
                            static_cast<unsigned long long>(guest.frames.load()));
                std::string ms;
                for (const auto& m : guest.milestones) {
                    ms += (ms.empty() ? "" : ", ") + m;
                }
                ImGui::TextWrapped("Reached: %s", ms.empty() ? "-" : ms.c_str());
                ImGui::TextDisabled("Keys: WASD stick, Space A, Shift B, E shake, Q Z, F C, Enter +, mouse = pointer");
                viewHovered = false;
                if (guest.machine) {
                    ImGui::TextDisabled("Renderer: %s", guest.machine->renderer().name());
                }
                pictureCurrent();
                if (picture) {
                    // The game's picture shape, as large as fits above a short log.
                    const ImVec2 avail = ImGui::GetContentRegionAvail();
                    const float shape = guest.machine && guest.machine->wideScreen() ? guest.machine->screenAspect.load() : 4.0f / 3.0f;
                    float h = std::max(120.0f, avail.y - 140.0f), w = h * shape;
                    if (w > avail.x) w = avail.x, h = w / shape;
                    const ImVec2 p0 = ImGui::GetCursorScreenPos();
                    static SDL_GPUTextureSamplerBinding pictureBinding{};
                    pictureBinding = {picture, canvas->linearSampler()};
                    ImGui::Image(static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&pictureBinding)), ImVec2(w, h));
                    viewHovered = ImGui::IsItemHovered();
                    const ImVec2 mp = ImGui::GetMousePos();
                    pointerX = (mp.x - p0.x) / w * 2.0f - 1.0f;
                    pointerY = (mp.y - p0.y) / h * 2.0f - 1.0f;
                }
                ImGui::BeginChild("log", ImVec2(0, 0), ImGuiChildFlags_Borders);
                for (const auto& l : guest.lines) {
                    ImGui::TextUnformatted(l.c_str());
                }
                if (guest.running && ImGui::GetScrollY() >= ImGui::GetScrollMaxY()) {
                    ImGui::SetScrollHereY(1.0f);
                }
                ImGui::EndChild();
            }
        }
        ImGui::End();
        }  // !gameView

        ImGui::Render();
        bool shotDue = false;
        // G2C_SCREENSHOTS=dir;t1,t2,... (testing): save the launcher window at those seconds.
        {
            static std::string shotDir;
            static std::vector<double> shotTimes;
            static bool parsed = false;
            static const Uint64 t0 = SDL_GetTicks();
            if (!parsed) {
                parsed = true;
                if (const char* e = std::getenv("G2C_SCREENSHOTS")) {
                    std::string v = e;
                    const auto semi = v.find(';');
                    shotDir = v.substr(0, semi);
                    std::string rest = semi == std::string::npos ? "" : v.substr(semi + 1);
                    std::size_t p0 = 0;
                    while (p0 < rest.size()) {
                        const std::size_t q = std::min(rest.find(',', p0), rest.size());
                        shotTimes.push_back(std::atof(rest.substr(p0, q - p0).c_str()));
                        p0 = q + 1;
                    }
                }
            }
            static const bool relMenu = std::getenv("G2C_SHOT_REL") && std::string(std::getenv("G2C_SHOT_REL")) == "menu";
            const double now = relMenu ? (menuOpenedAt < 0 ? -1.0 : SDL_GetTicks() / 1000.0 - menuOpenedAt) : (SDL_GetTicks() - t0) / 1000.0;
            // G2C_PARTY_SHOTS=1 (testing, with G2C_SCREENSHOTS' folder): a shot a moment into each Hide and Seek phase
            // (=<s>,<s>,...: those seconds into Hide instead of 1 and 6)
            if (static const char* partyShots = std::getenv("G2C_PARTY_SHOTS"); partyShots && guest.machine && !shotDir.empty()) {
                static const std::vector<double> hideAt = [] {
                    std::vector<double> v;
                    for (const char* p = partyShots; *p;) {
                        char* e = nullptr;
                        v.push_back(std::strtod(p, &e));
                        if (e == p) break;
                        p = *e == ',' ? e + 1 : e;
                    }
                    return v.size() > 1 ? v : std::vector<double>{1.0, 6.0};
                }();
                static int lastPhase = 0;
                const int ph = guest.machine->coopPartyView().phase;
                if (ph != lastPhase && ph >= 3) {  // hide, seek, round over
                    for (const double d : ph == 3 ? hideAt : ph == 5 ? std::vector<double>{0.5, 1.5, 3.0} : std::vector<double>{3.0}) {
                        const double at = now + d;
                        shotTimes.insert(std::upper_bound(shotTimes.begin(), shotTimes.end(), at), at);
                    }
                }
                lastPhase = ph;
            }
            shotDue = !shotTimes.empty() && now >= shotTimes.front();
            // Draw: the game's picture, the layout menus, ImGui; then present.
            // G2C_TEST_WARP=<stage>:<mission>@<seconds>[;...] (tests): the Debug Warp at those times
            if (static const char* tw = std::getenv("G2C_TEST_WARP"); tw && guest.machine) {
                static std::string left = tw;
                const std::size_t at = left.find('@');
                if (at != std::string::npos && SDL_GetTicks() >= static_cast<Uint64>(std::atof(left.c_str() + at + 1) * 1000.0)) {
                    const std::string what = left.substr(0, at);
                    const std::size_t colon = what.rfind(':');
                    const std::string stage = colon == std::string::npos ? what : what.substr(0, colon);
                    const int mission = colon == std::string::npos ? 1 : std::atoi(what.c_str() + colon + 1);
                    std::printf("[test] warp to %s %d\n", stage.c_str(), mission);
                    guest.machine->requestWarp(stage, mission);
                    const std::size_t semi = left.find(';');
                    left = semi == std::string::npos ? std::string() : left.substr(semi + 1);
                }
            }
            // G2C_TEST_PLAY_PROFILE=<id>@<seconds> (tests): what Host and play does on another save,
            // at the same point of a frame (after the picture was taken), once.
            if (static const char* tp = std::getenv("G2C_TEST_PLAY_PROFILE"); tp) {
                static bool done = false;
                const char* at = std::strrchr(tp, '@');
                if (!done && at && SDL_GetTicks() >= static_cast<Uint64>(std::atof(at + 1) * 1000.0)) {
                    done = true;
                    std::printf("[test] playing profile %s mid-frame\n", std::string(tp, at).c_str());
                    playProfile(std::string(tp, at), "Hosting ");
                }
            }
            std::vector<g2c::u32> shot;
            pictureCurrent();
            // In plain play the window changes only with a new picture: other refreshes are skipped
            // (the last frame stays up), which leaves the GPU and its locks to the game.
            static SDL_GPUTexture* lastPicture = nullptr;
            static g2c::u64 lastPictureCount = ~0ull;
            static int lastW = 0, lastH = 0;
            int curW = 0, curH = 0;
            SDL_GetWindowSizeInPixels(window, &curW, &curH);
            const g2c::u64 pictureCount = guest.machine ? guest.machine->renderer().frameCount : 0;
            const bool unchanged = gameView && appState == g2c::AppState::Game && !menuOpen && skipBlack <= 0.0f && !guest.machine->fileListActive.load() &&
                                   picture == lastPicture && pictureCount == lastPictureCount && curW == lastW && curH == lastH && !shotDue &&
                                   !ImGui::GetIO().WantCaptureMouse;
            // G2C_DUMP_WINDOW=<file>.mkv (testing, trailer footage): the whole window (the game with the
            // name tags, World Map heads and menus over it) into ffmpeg at 60 fps of game time, each new
            // picture written once per VI frame since the last; G2C_AUDIO_WAV starts with it.
            static const char* dumpWindow = std::getenv("G2C_DUMP_WINDOW");
            static FILE* windowPipe = nullptr;
            static int windowW = 0, windowH = 0;
            static g2c::u64 windowVi = 0;
            const bool windowDue = dumpWindow && guest.machine && (appState == g2c::AppState::Game || appState == g2c::AppState::Intro || appState == g2c::AppState::TitleReveal || appState == g2c::AppState::MainMenu) &&
                                   pictureCount != lastPictureCount;
            std::vector<g2c::u32> windowShot;
            if (!unchanged && canvas->begin(0.06f, 0.06f, 0.10f)) {
                if (gameView && picture) canvas->image(picture, gameRect);
                if (gameView && picture && appState == g2c::AppState::Game && guest.machine) {
                    const g2c::u64 pauseVi = guest.machine->pauseMenuVi.load();
                    partyClock.render(*guest.machine, gameRect, pauseVi != 0 && guest.machine->mmio().viFrames() <= pauseVi + 3);
                    partyBoard.render(*guest.machine, *canvas, gameRect);
                    partyResult.render(*guest.machine, gameRect);
                }
                static const bool hideMenu = std::getenv("G2C_HIDE_MENU") != nullptr;  // testing: the title screen without the buttons
                if (gameView && menuOpen && menu.usingLayouts() && !hideMenu) menu.render();
                if (gameView) menu.renderBackButton();
                if (gameView) menu.renderPauseButtons();
                canvas->end(ImGui::GetDrawData(), shotDue ? &shot : windowDue ? &windowShot : nullptr);
                if (windowDue && shotDue) windowShot = shot;
                if (windowDue && !windowShot.empty()) {
                    const g2c::u64 vi = guest.machine->mmio().viFrames();
                    if (!windowPipe) {
                        windowW = canvas->width(), windowH = canvas->height();
                        const char* ff = std::getenv("G2C_FFMPEG");
                        const std::string cmd = std::string("\"") + (ff ? ff : "ffmpeg") + "\" -y -loglevel error -f rawvideo -pix_fmt rgba -s " +
                            std::to_string(windowW) + "x" + std::to_string(windowH) + " -r 60 -i - -vf scale=1920:1080:flags=lanczos" +
                            " -c:v libx264 -preset veryfast -crf 14 -pix_fmt yuv420p \"" + dumpWindow + "\"";
                        windowPipe = _popen(("\"" + cmd + "\"").c_str(), "wb");
                        windowVi = vi - 1;
                        guest.machine->markRecordStart(vi);
                    }
                    if (windowPipe && canvas->width() == windowW && canvas->height() == windowH) {
                        for (g2c::u64 k = std::min<g2c::u64>(vi - windowVi, 600); k > 0; k--) std::fwrite(windowShot.data(), 4, windowShot.size(), windowPipe);
                        windowVi = std::max(windowVi, vi);
                    }
                }
                lastPicture = picture, lastPictureCount = pictureCount, lastW = curW, lastH = curH;
                gFpsPresented++;
                // In the log every ten seconds of play above 60 FPS asked for: the pictures really shown a
                // second next to the display's refresh rate (a 60 Hz display, or one Windows runs at 60 Hz,
                // shows 60 whatever the game makes).
                if (settings.frameRate != 60 && appState == g2c::AppState::Game) {
                    static int shown = 0;
                    static Uint64 since = 0;
                    const Uint64 nowNs = SDL_GetTicksNS();
                    shown++;
                    if (since == 0 || nowNs - since > 20000000000ull) since = nowNs, shown = 0;
                    else if (nowNs - since >= 10000000000ull) {
                        const SDL_DisplayMode* dm = SDL_GetCurrentDisplayMode(SDL_GetDisplayForWindow(window));
                        char b[160];
                        std::snprintf(b, sizeof b, "[gx] shown: %.0f pictures a second; the display runs at %.0f Hz", shown * 1e9 / static_cast<double>(nowNs - since), dm ? dm->refresh_rate : 0.0f);
                        std::puts(b), std::fflush(stdout);
                        writeGameLog({b});
                        since = nowNs, shown = 0;
                    }
                }
            } else if (unchanged && !canvas->consumeWaited()) {
                g2c::GpuCanvas::waitForFrame();  // keep the loop at the display's pace
            }
            if (shotDue) {
                if (!shot.empty()) {
                    char fn[64];
                    std::snprintf(fn, sizeof(fn), "/shot_%06.1f.png", shotTimes.front());
                    g2c::writePng(shotDir + fn, static_cast<g2c::u32>(canvas->width()), static_cast<g2c::u32>(canvas->height()), shot);
                    std::printf("[shot] %s cover %d gameView %d phase %d\n", fn, cover.on ? 1 : 0, gameView ? 1 : 0, guest.machine ? guest.machine->phase.load() : -1);
                }
                shotTimes.erase(shotTimes.begin());
            }
        }
    }

    guest.halt();
    guest.machine.reset();  // its renderer draws on the window's device
    canvas->destroyTexture(cpuPicture);
    g2c::releaseCoopTagIcons(*canvas);
    ImGui_ImplSDLGPU3_Shutdown();
    ImGui_ImplSDL3_Shutdown();
    ImGui::DestroyContext();
    canvas.reset();
    SDL_DestroyGPUDevice(gpuDev);
    SDL_DestroyWindow(window);
    g2c::roomServerStop();
    g2c::discord::stop();
    SDL_Quit();
    if (restartAfterExit) g2c::updateRelaunch();
    return 0;
}

// The program: an exception that reaches here names itself in log.txt and a crash report
// (runtime/critical.hpp) instead of ending the program as an unnamed crash.
int main(int argc, char** argv) {
    try {
        return runMain(argc, argv);
    } catch (...) {
        g2c::fatal("the main thread", g2c::describeCurrentException());
    }
}
