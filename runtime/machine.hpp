#pragma once

#include "profile.hpp"
#include "gx/worker.hpp"
#include "hle/dsp_mixer.hpp"

#include <SDL3/SDL_audio.h>

#include <cstdio>

// The emulated Wii: memory, CPU (interpreter), hardware registers, boot state and HLE hooks.

#include "coop_net.hpp"
#include "cpu.hpp"
#include "dol.hpp"
#include "gx/backend.hpp"
#include "hle/ios.hpp"
#include "memory.hpp"
#include "mmio.hpp"
#include "ppc/interpreter.hpp"
#include "qol.hpp"
#include "voice_pack.hpp"
#include "symbols.hpp"

#include <atomic>
#include <deque>
#include <filesystem>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <unordered_map>
#include <vector>

namespace g2c {
struct MemoryNand;
class GuestSampler;


// Host controller state for Wii Remote + Nunchuk on channel 0, written by the frontend.
struct PadInput {
    // WPAD button bits: LEFT 0x1, RIGHT 0x2, DOWN 0x4, UP 0x8, PLUS 0x10, TWO 0x100, ONE 0x200,
    // B 0x400, A 0x800, MINUS 0x1000, Z 0x2000, C 0x4000, HOME 0x8000.
    std::atomic<u32> buttons{0};
    std::atomic<f32> stickX{0}, stickY{0};          // Nunchuk stick, -1..1
    std::atomic<f32> pointerX{0}, pointerY{0};      // IR pointer, -1..1 (KPAD pos)
    std::atomic<bool> pointerValid{true};
    std::atomic<bool> shake{false};
    std::atomic<bool> rumble{false};                // guest -> host (WPADControlMotor)
    // The Rolling Ball and Fluzzard steer with the stick (they read Wii Remote tilt otherwise).
    std::atomic<bool> tiltFromStick{true};
    // The Rolling Ball and Fluzzard tutorials (they teach remote tilting) count as already seen.
    std::atomic<bool> skipRideTutorials{true};
    std::atomic<u32> inject{0};                     // launcher-generated presses, OR'ed into buttons
    // The frontend's pause buttons sit right of the game's list, and the game's own stick selection
    // would park a second hand on its buttons: 1 keeps a push right from the game, 2 (the pointer
    // put on one of ours) every direction
    std::atomic<u8> pauseDirectionsHidden{0};
    // A real Wii Remote is connected (src/wii_remote.hpp): its acceleration, and its Nunchuk's, reach
    // the game as they are (g, KPAD's axes: at rest pointing at the screen (0, -1, 0)), so the game
    // finds a shake itself. remoteTilt: the Rolling Ball and Fluzzard read that tilt too, and the
    // stick stand-ins (tiltFromStick) stay out.
    std::atomic<bool> remote{false}, remoteTilt{false}, remoteNunchuk{false};
    std::atomic<f32> accX{0}, accY{-1}, accZ{0};
    std::atomic<f32> nunAccX{0}, nunAccY{-1}, nunAccZ{0};
    std::atomic<f32> horizonX{1}, horizonY{0};      // the sensor bar's direction (the remote's roll)
    std::atomic<f32> dist{1};                       // metres to the sensor bar
    // Free camera (qol_hooks.cpp): the right stick's turn, -1..1 (+x look right, +y look up), and the
    // mouse's turn (middle button held) since the game last took it, in radians.
    std::atomic<f32> camX{0}, camY{0};
    std::atomic<f32> camMouseX{0}, camMouseY{0};
};

// Where the game is, from hooks on its own sequence code (for the launcher's startup flow).
enum class GamePhase : int { Boot = 0, Strap, Intro, TitleReveal, TitleWait, Title, Decide, InGame };
const char* gamePhaseName(GamePhase p);

// Guest functions called one after another from inside a hooked game function, at a point where
// the game itself is running (a frame update, a menu step). The hook on the function at `self` calls
// step(): the first time it saves r3-r10 and LR, then each pass makes the next call with LR = self,
// so that call returns into the same hook, which makes the one after. When the list is done the
// registers come back and the hooked function runs as it would have. Each call's r3 lands in
// `results`. Guest thread only; start a chain from the hook that carries it.
struct GuestChain {
    // An argument that stands for an earlier call's result (its r3): chainResult(k), k from 0.
    static constexpr u32 chainResult(u32 k) { return 0xFFFFFE00u | k; }
    struct Call {
        u32 fn;
        u32 a[7] = {};  // r3..r9
        bool hasF1 = false;  // a float argument (f1)
        double f1 = 0;
        bool hasF2 = false;  // a second float argument (f2)
        double f2 = 0;
    };
    std::vector<Call> calls;
    std::vector<u32> results;
    std::size_t next = 0;
    bool running = false, begun = false;
    u32 saved[8] = {};
    u32 lr = 0;

    bool start(std::vector<Call> list) {
        if (running) return false;
        calls = std::move(list), results.clear(), next = 0, running = true, begun = false;
        return true;
    }
    // True when the hook took over (the next call is set up); false lets the hooked function run.
    bool step(CpuContext& c, u32 self) {
        if (!running) return false;
        if (!begun) {
            for (int i = 0; i < 8; i++) saved[i] = c.gpr[3 + i];
            lr = c.lr, begun = true;
        } else {
            results.push_back(c.gpr[3]);
        }
        if (next == calls.size()) {
            for (int i = 0; i < 8; i++) c.gpr[3 + i] = saved[i];
            c.lr = lr, running = begun = false;
            return false;
        }
        const Call& call = calls[next++];
        for (int i = 0; i < 7; i++) {
            const u32 v = call.a[i];
            c.gpr[3 + i] = (v & 0xFFFFFF00u) == 0xFFFFFE00u && (v & 0xFF) < results.size() ? results[v & 0xFF] : v;
        }
        if (call.hasF1) c.fpr[1].ps0 = c.fpr[1].ps1 = call.f1;
        if (call.hasF2) c.fpr[2].ps0 = c.fpr[2].ps1 = call.f2;
        c.lr = self, c.pc = call.fn;
        return true;
    }
};

class Machine {
public:
    Machine();
    ~Machine();

    // Loads game_data/sys/main.dol and the symbol map, sets up Wii boot state and HLE hooks.
    bool boot(const std::filesystem::path& gameData, const std::filesystem::path& symbolMap, std::string& err);

    // Runs the guest for up to maxInsns instructions in slices, ticking hardware between slices.
    Interpreter::Stop run(u64 maxInsns);

    // Thread-safe log (OSReport output, MMIO notes, HLE events).
    void log(const std::string& line);
    std::vector<std::string> takeLog();

    // Hook by symbol name; returns false if the name is unknown.
    bool hook(const std::string& name, HookFn fn);
    // Runs `after` when the named function returns, with its result in r3 / f1 to read or change.
    // The function itself runs untouched: its entry hook points LR at kReturnTrampoline and keeps
    // the real return address (with the stack pointer, to tell guest threads apart).
    // `active`, if given, is asked at each call; when it says no, the call isn't redirected at all.
    bool hookAfter(const std::string& name, std::function<void(CpuContext&)> after, std::function<bool()> active = {});
    // hook(), but only once an online session has started (coopFrame): for co-op hooks that do
    // nothing outside one and are called often. Every call of a hooked function runs its hook first,
    // so solo play skips that cost. Once in, they stay (as hooks made at boot do).
    // G2C_SESSION_HOOKS_AT_BOOT=1 (testing): installed at boot like the others.
    void sessionHook(const std::string& name, HookFn fn);
    // hook(), but installed only while `wanted` says so: asked once a VI frame, between slices
    // (installing or removing a hook drops compiled code, which a hook itself, run from compiled
    // code, must not do). For a function called often whose hook only matters some of the time.
    // The function must have no other hooks (if it does, this one is simply added, guarded by
    // `wanted`).
    void hookWhile(const std::string& name, HookFn fn, std::function<bool()> wanted);

    WiiMemory& mem() { return *mMem; }
    CpuContext& cpu() { return *mCpu; }
    Interpreter& interp() { return *mInterp; }
    Mmio& mmio() { return mMmio; }
    const SymbolTable& symbols() const { return mSyms; }
    const DolImage& dol() const { return mDol; }

    // Milestones observed so far (function names reached), for the launcher panel.
    const std::set<std::string>& reached() const { return mReached; }
    std::string where() const;
    // Guest call stack from the r1 back chain (PPC EABI: [sp] = caller sp, [caller sp + 4] = LR).
    std::string backtrace(int maxFrames = 16) const;
    // Every guest OS thread (from __OSActiveThreadQueue): state, priority, saved PC and stack.
    std::string threadDump() const;

    std::filesystem::path gameData;
    // Host folder backing the emulated NAND (saves, SYSCONF). Defaults to %APPDATA%/Galaxy2Coop/nand.
    std::filesystem::path nandRoot;
    // When set, the NAND is held in memory (hle/ios.hpp): nandRoot is not used and nothing is written
    // to disk (save profiles and a joining player's copy of the host's save).
    std::shared_ptr<MemoryNand> memoryNand;
    // Disc file overrides, later roots win (see hle/disc_patch.hpp). Also G2C_PATCHES=dir;dir.
    std::vector<std::filesystem::path> patchRoots;

    Ios* ios() { return mIos.get(); }
    // True if the disc as the game sees it (patch roots included) has this file (path under files/).
    bool discHasFile(const std::string& rel) const;
    // The memory a disc file takes once loaded (a Yaz0 archive: its unpacked size), 0 if it isn't there.
    u32 discFileLoadedSize(const std::string& rel) const;
    GxBackend& renderer() { return *mRenderer; }
    PadInput pad;
    std::atomic<int> phase{0};  // GamePhase
    // Pictures per guest frame (interpolated rendering; 1 = off). Set before boot. G2C_INTERP overrides.
    u32 frameMultiple = 1;
    // Run at real speed (60 VI frames per second) instead of as fast as possible.
    std::atomic<bool> limitSpeed{false};
    // Play the game's audio on the default output device (off for headless runs).
    std::atomic<bool> playAudio{false};
    std::atomic<bool> silenced{false};  // the window is in the background (Pause in background)
    void markRecordStart(u64 vi) { mRecordStartVi.store(vi); }  // a video recording began (G2C_AUDIO_WAV starts with it)
    // Audio output since the last call: underruns (times the device asked for more than was
    // queued, and the milliseconds of silence that filled the shortfall: gaps you can hear),
    // milliseconds dropped because the queue was full, queue depth range (ms) and the playback
    // rate correction range. Read from another thread; for tests.
    struct AudioStats { u32 dry = 0; double shortMs = 0, droppedMs = 0, minQueuedMs = 0, maxQueuedMs = 0, minRatio = 1, maxRatio = 1; bool open = false; };
    AudioStats takeAudioStats();
    // Settings > Gameplay choices (runtime/qol.hpp), updated live by the frontend.
    struct QolValues {
        std::atomic<int> v[kQolCount];
        QolValues() {
            for (int i = 0; i < kQolCount; i++) v[i] = kQolTable[i].def;
        }
    } qol;
    int qolValue(Qol q) const {
        const int h = coopNet->hostQol(static_cast<int>(q));  // joined: the host's choice, for the options it decides
        return h >= 0 ? h : qol.v[static_cast<int>(q)].load(std::memory_order_relaxed);
    }
    int coopShownCharacter() const { return mCoopShownCharacter; }  // (crash reports)
    int coopPowerUp() const { return mCoopPowerUp; }
    void setQol(const std::array<int, kQolCount>& values) {
        for (int i = 0; i < kQolCount; i++) qol.v[i] = values[i];
    }
    // Set by the frontend before boot: called on the guest thread when the game has written a
    // NAND file and closed it (the save backup after each in-game save).
    std::function<void(const std::filesystem::path&)> nandFileWritten;
    // Pointer aim assist (Settings > Gameplay). The frontend arms it while the right stick aims
    // (no gyro, no mouse); the runtime then widens the targets' hit radius and publishes, once a
    // frame, where on screen the targets it checked are (pointer coordinates, -1..1).
    std::atomic<bool> aimAssistArmed{false};
    // The star pointer's mode now (StarPointerOnOffController, qol_hooks.cpp; -1 before the game
    // sets one): the frontend makes the left mouse button B in play (Star Bits, Yoshi's tongue) and
    // A in the game's menus. Play: game 0x18, launch star 0x10, blue star 0x11 / 0x12, Star Bit
    // target 0x13; everything else (pause 0x07, yes/no 0x08, scenario select, cutscenes, Home,
    // title and file select...) is a menu.
    std::atomic<int> pointerMode{-1};
    // The free camera takes turns now (Settings > Gameplay on, 3D play): the frontend gives it the
    // right stick instead of the pointer.
    std::atomic<bool> freeCamLive{false};
    static bool pointerModeIsPlay(int mode) { return mode == 0x18 || (mode >= 0x10 && mode <= 0x13); }
    std::vector<std::array<float, 2>> aimTargets() {
        std::lock_guard<std::mutex> g(mAimLock);
        return mAimTargets;
    }
    // Shape of the picture, width / height: 4:3, the game's own 16:9, or wider (the 3D view and
    // the 2D layouts widen). Whether it is wider than 4:3 is read once at boot; the width past
    // 16:9 may change while running. G2C_ASPECT overrides it (testing).
    std::atomic<float> screenAspect{4.0f / 3.0f};
    bool wideScreen() const { return mWide == 1; }  // the game runs in its widescreen mode
    std::atomic<bool> fileListActive{false};  // the file select is showing the list of save files
    // The file select picks save file `autoFile` (1..3) by itself; 0: the player picks. An existing
    // file starts at once (the selector's own start, FileSelector's Demo state); an empty one is
    // created first (its Create state), with the icon `autoFileIcon` (a FileSelectIconID fellow:
    // 0 Mario, 1 Luigi, 2 Yoshi, 3 Toad) instead of the icon choice, then starts. The list of files
    // is never shown. Set before the game reaches the file select; cleared once the file starts.
    std::atomic<int> autoFile{0};
    std::atomic<int> autoFileIcon{0};
    // With autoFile: a joined player in a Shared Campaign session starts in the host's stage (a
    // Debug Warp to it, or to the Starship while the host's stage isn't known), not the file's.
    std::atomic<bool> autoFileFollowHost{false};
    // The stage the auto file went to has started (GameScene::start after the stage change); set
    // false with autoFile.
    std::atomic<bool> autoFileStarted{false};
    // The last VI frame the pause menu's own buttons were up (PauseMenu::exeSelecting runs each frame
    // then), for the launcher's Settings button over it; 0: not yet.
    std::atomic<u64> pauseMenuVi{0};
    // The launcher's "Mario / Luigi" button on the pause screen: asks the pause menu for the switch
    // (its "Switch to Luigi?" box), as 1 does with the pause shortcut option on.
    std::atomic<bool> requestCharacterSwitch{false};
    // The pause screen's character list (characters.hpp): the character asked for (the pause
    // menu's "Play as ...?" box follows), -1 for none; and, once "yes" was answered, the character
    // now played (Qol::Character already holds it), for the launcher to save; -1 until then.
    std::atomic<int> requestCharacter{-1};
    std::atomic<int> characterSwitched{-1};
    // The player mode whose tint Yoshi wears while he keeps a power-up (set by character_yoshi.cpp):
    // 0 none, 2 Fire (red and white), 1 Rainbow Star (a hue cycle). character_looks.cpp repaints his
    // textures when it changes.
    int yoshiTint = 0;
    std::function<void()> repaintIcons;  // set by installCharacterIcons: repaints the HUD icons for the character now chosen
    // The characters' voice clips (voice_pack.hpp), from <patch root named "mods">/voices or
    // G2C_VOICES; mixed into the audio output.
    VoicePack voices;
    // From the list of save files, back to the title screen. False if it isn't possible right now.
    bool requestTitleFromFileList();
    // Debug Warp: the next stage change after the file select goes to this galaxy and mission.
    void requestWarp(const std::string& stage, int mission);
    // Online co-op (coop_net.hpp, coop_players.cpp): the session (the frontend's, so that it
    // outlives a restart of the game), and where the other players' name tags go on screen this
    // frame (pointer coordinates, -1..1, as aimTargets).
    std::shared_ptr<CoopNet> coopNet = std::make_shared<CoopNet>();
    struct CoopTag {
        std::string name;
        int character = 0;
        int toadColour = 0, yoshiColour = 0;  // their colour choices (Qol order)
        float x = 0, y = 0;  // the point above the player's head (behind the camera: far off the picture, their way)
        float distance = 0;  // from this player, in game units
        bool bubble = false;  // in a bubble (coop_bubble.cpp): x, y its centre
        bool self = false;    // this player's own bubble (no tag)
        bool mapIcon = false; // on the World Map: their head icon over the galaxy they're in (no tag)
        float depth = 0;      // how far in front of the camera (the bubble's size on screen)
        u8 role = 0;          // in a party round (coop_party.cpp): 1 hider, 2 seeker, else 0
    };
    std::vector<CoopTag> coopTags() {
        std::lock_guard<std::mutex> g(mCoopTagLock);
        return mCoopTags;
    }
    // Hide and Seek (coop_party.cpp): what the frontend draws, and its Start round
    struct CoopPartyView {                  // what the frontend draws (a copy, any thread)
        u8 phase = 0;                       // 0 off, 1 lobby, 2 loading, 3 hide, 4 seek, 5 round over
        u8 round = 0, winner = 0, myRole = 0;  // winner: 1 seekers, 2 hiders
        u8 flags = 0, returnsLeft = 0;      // this player's checkpoints this round (Return's buttons), a hider's returns left
        u64 returnReadyMs = 0;              // a seeker's next return (steady_clock, ms)
        bool host = false;
        int hideSecs = 45, seekSecs = 300;  // the host's times
        u64 endMs = 0;                      // when the phase ends (std::chrono::steady_clock, ms)
        int hidersLeft = 0, hiders = 0;
        std::array<u8, kCoopMaxPlayers> role{};
        std::array<u16, kCoopMaxPlayers> score{};          // the party's points
        std::array<u8, kCoopMaxPlayers> gain{}, catches{};  // this round's points and catches
        std::array<u16, kCoopMaxPlayers> freeSecs{};       // this round: 0 a seeker all round, n caught after n - 1 s of Seek, 0xFFFF never caught
        int map = 0;                                       // the host's pick: 0 Random, i + 1 the i-th map
        int nextRule = 0;                                  // who seeks next: 0 at random, 1 the first caught, 2 the last hider
        int nextSeeker = -1;                               // ... unless the host picked them for the next round (-1: by the rule)
        std::string mapName, nextName;                     // the round's map; the host's pick ("Random")
        // the round's end, as a race's: who won ("SEEKERS WIN!", "HIDERS WIN!", or the one hider left:
        // "<NAME> WINS!"), and whether this player is on that side (a watcher is: it sees the winners' look)
        std::string result;
        bool won = false;
        bool blocks(int id) const { return (phase == 3 || phase == 4) && myRole == 2 && id >= 0 && id < kCoopMaxPlayers && role[id] == 1; }
        bool blocksWarp(int id) const { return blocks(id) || ((phase == 3 || phase == 4) && myRole == 1 && id >= 0 && id < kCoopMaxPlayers && role[id] == 2); }
    };
    CoopPartyView coopPartyView() {
        std::lock_guard<std::mutex> g(mCoopPartyLock);
        return mCoopPartyView;
    }
    // the host's live choices from the player list: the mode (0 co-op, 1 Hide and Seek; -1 none) and the times in seconds (0: unchanged)
    std::atomic<int> coopPartyWant{-1}, coopPartyHideSet{0}, coopPartySeekSet{0};
    std::atomic<int> coopPartyMapSet{-1};  // the host's map pick from the player list: 0 Random, i + 1 the i-th (-1: none)
    std::atomic<int> coopPartyNextSet{-1};    // ... the next-seeker rule (0..2; -1: none)
    std::atomic<int> coopPartySeekerSet{-2};  // ... the next round's seeker (a player id, -1 by the rule; -2: none)
    static int coopPartyMapCount();
    static const char* coopPartyMapName(int i);
    std::atomic<bool> coopPartyStart{false};  // the host's Start round (the player list)
    // A character's head icon for the tags (character_icons.cpp) in the given Toad and Yoshi colours
    // (Qol order), w x h RGBA (packRgba), from the disc; empty when the disc's files aren't there.
    std::vector<u32> coopCharacterIcon(int character, int toadColour, int yoshiColour, int& w, int& h);
    // A checkpoint flag's emblem picture, data/flags/<name>.tga (empty when there is none)
    std::vector<u32> flagEmblem(const std::string& name, int& w, int& h);
    // Shared world (coop_world.cpp): a warp to another player (their id; the frontend sets it,
    // -1 none), and short notices for the overlay ("<name> got the star!"), the ones still showing.
    std::atomic<int> coopWarpTo{-1};
    std::atomic<int> coopReturnTo{-1};  // the Tab list's Return in a round: 0 the start, n the n-th checkpoint (-1 none)
    // Spectate (coop_world.cpp): the player whose puppet the camera follows (the frontend sets it,
    // -1 none), and who it follows now (-1: this player's Mario).
    std::atomic<int> coopSpectate{-1}, coopSpectating{-1};
    std::vector<std::string> coopNotices();
    void coopNotice(const std::string& text);  // one more of them (any thread)
    // Set by character_looks.cpp: the costume model drawn now and its archive (false: none).
    std::function<bool(u32& model, std::string& archive)> coopCostume;
    // Set by character_looks.cpp: the other models this player's costume look draws now, each with its
    // archive, sent to puppets with the body: as Boo the crown or Wario's / Waluigi's face, a princess's
    // Boo enemy body (Teresa), Toad's mushroom or the Chimp's glasses (the costume, only those shapes
    // shown); in Spring the coil (HopperMario, only its coil shown); in Rock the helmet (RockMario, only
    // its cap shown).
    std::function<void(std::vector<std::pair<u32, std::string>>& out)> coopExtraParts;
    // G2C_GUI_STATS: what the guest thread did since the last take: each VI frame's wall time (the
    // time between VI frames, pacing included), hook calls per hooked address, dispatcher entries per
    // compiled block, interpreter fallbacks per instruction (jitOpKey), why compiled code went back to
    // the dispatcher, instructions the dispatcher interpreted, gather-pipe writes and GX handovers.
    // The guest thread publishes twice a second; nothing is counted with stats off.
    struct PerfStats {
        std::vector<float> frameMs;
        std::unordered_map<u32, u64> hookCalls, blockEntries, fallbacks;
        u64 exits[Interpreter::ExitCount] = {};
        u64 steps = 0, gatherWrites = 0, gxBytes = 0, gxBatches = 0;
    };
    bool perfStatsOn() const { return mPerfOn; }
    PerfStats takePerfStats();
    // Benchmark: when set, one sample per VI frame is appended to frameSamples.
    bool recordFrames = false;
    std::vector<prof::FrameSample> frameSamples;

private:
    void setupLowMemory();
    void paceFrame();
    void installAudio();
    void installMoreMemory();
    void installDebugWarp();
    void installSaveGuard();
    void installFileSelectBack();
    void installAutoFile();
    void installQol();  // qol_hooks.cpp
    void loadTexturePack();
    void installCharacters();  // characters.cpp
    struct VoiceSound {
        u32 se, id;  // a JAISe playing one of Mario's voice clips, replaced by a voice pack clip
        u64 seen;
    };
    std::vector<VoiceSound> mVoiceSounds;
    u32 mVoiceListener = 0;  // this player's MarioActor (MarioActor::control): a puppet's voice clip fades with its distance
    // Online co-op sounds (coop_players.cpp): where each puppet's sounds come from (the guest
    // address of the position its sound object follows) and whose character it shows, and the sound
    // effects started there (JAISe*, found as JAISeMgr::startSound starts them), so that the other
    // players' voices take their own character's pitch, or their character's voice pack clips.
    struct CoopSoundSource {
        u32 pos;
        int character;
    };
    std::vector<CoopSoundSource> mCoopSoundSources;
    struct CoopSe {
        u32 se, id;
        int character;
        u64 seen;
        u32 source = 0;  // its puppet's sound position (CoopSoundSource::pos): its voice pack speaker
        bool cross = false;  // a Mario or Luigi voice from the wave set this player hasn't loaded (played from the disc)
    };
    std::vector<CoopSe> mCoopSes;
    // the ride carrying this player now (a Star Ball, a Fluzzard: coop_players.cpp), for touching
    // other players' (coop_interact.cpp); 0 none
    u32 mCoopRide = 0;
    std::string mCoopRideName;
    // The World Map this player is on (its stage name) and where each of its galaxies is on it
    // (ObjectData/WorldMapNN.arc: Galaxy.bcsv puts each on a point of PointPos.bcsv, its model
    // PosOffset above): the other players' head icons go over theirs (coop_players.cpp)
    std::string mMapWorld;
    std::unordered_map<std::string, std::array<float, 3>> mMapPoints;
    // A file of a (Yaz0) archive on the disc (or a mod's copy of it); empty if not there
    std::vector<u8> discArchive(const char* arc, const std::string& name);
    // Another player's puppet costume (a copy of its own, coopCostumeArchive) in that player's power-up
    // look, as this player's own costume wears it (character_looks.cpp); its textures are kept as they
    // came and painted from those each time. Returns the textures changed.
    int paintCostumeLook(u32 model, int character, int playerMode, int toadColour);
    // A puppet's Boo body (its slot's copy of TeresaMario / TeresaLuigi) in its player's character's Boo
    // look: the cap's colours, no tooth, the nose (character_looks.cpp booTexture, as this player's own).
    int paintBooLook(u32 model, int character);
    // A puppet's Rock body (its slot's copy of RockMario / RockLuigi): a costume's helmet (helmet) without
    // Mario's M and its oval (stone, as this player's own), or as it came.
    int paintRockHelmet(u32 model, bool helmet);
    // A puppet model's textures, each from its colours as they came (mPuppetTex), through edit; returns
    // the textures changed.
    int paintPuppetTextures(u32 model, const std::function<void(const std::string& name, u32 w, u32 h, std::vector<u8>& data)>& edit);
    // Mario's or Luigi's body on a puppet (its slot's copy, CoopMario / CoopLuigi) in a suit or back
    // (suit: 0 his own, 1 Flying's black, 2 Fire's): the game shows a suit by a texture animation
    // (MarioBody.N and MarioCap.N for .0), which a puppet doesn't play, so the .N textures' bytes are
    // put in .0's place.
    int paintMarioSuit(u32 model, int suit);
    // A model as clear ice (Ice: a costume, or a puppet's copy), or back as it came (character_looks.cpp).
    // True when it is so now (not yet when its draw buffer isn't made). clearIceModel(0, false): every
    // model back (the scene ends).
    bool clearIceModel(u32 model, bool on);
    void loadMapPoints(const std::string& world);  // coop_players.cpp
    // Teammates' Mario/Luigi voices of the other wave set (qol_hooks.cpp): started, waiting for the
    // wave the game then asks for and doesn't have; that wave's .aw files read from the disc
    struct CrossVoice {
        u32 speaker;
        float gain;
        u64 vi;
    };
    std::deque<CrossVoice> mCrossVoices;
    u32 mWaveAskBank = 0, mWaveAskId = 0;
    std::map<u32, std::vector<u8>> mAwFiles;
    void installCharacterLooks();  // character_looks.cpp
    void installYoshi();           // character_yoshi.cpp
    void installYoshiProbe();      // yoshi_probe.cpp (log-only, G2C_YOSHI_PROBE2)
    void installCharacterIcons();  // character_icons.cpp
    void installCoop();            // coop_players.cpp
    void coopFrame();              // coop_players.cpp: once per VI frame, from run()
    void installCoopWorld();       // coop_world.cpp
    // coop_world.cpp: the shared world's part of the per-frame chain (coop_players.cpp's hook on
    // MarioActor::updateBehavior): events applied, the host's stage followed, a warp. True when it
    // added calls that apply other players' events (mCoopApplying is set while they run).
    bool coopWorldFrame(u32 actor, const std::string& galaxy, s32 scenario, u32 r13, std::vector<GuestChain::Call>& calls);
    // coop_world.cpp: a nerve address from the network is accepted only if it is a real Nerve (see there)
    bool realNerve(u32 addr) const;
    std::shared_ptr<struct CoopWorldState> mCoopWorld;
    // players touching each other and their puppets' dust (coop_interact.cpp): calls added to the frame's chain
    bool coopInteractFrame(u32 actor, const std::string& galaxy, s32 scenario, std::vector<GuestChain::Call>& calls);
    std::shared_ptr<struct CoopInteractState> mCoopInteract;
    void coopParticlesDraw();  // the 3D scene's draw: the co-op particles to the renderer (coop_interact.cpp)
    // a burst of sparkles and puffs there (coop_interact.cpp: a bubble popped)
    void coopParticleBurst(const float at[3], const float up[3]);
    // The bubble (coop_bubble.cpp): a player who would die while a teammate is up floats in a
    // bubble a teammate's touch pops. Its part of the per-frame chain, and where this player's is.
    void installCoopBubble();
    void coopBubbleFrame(u32 actor, const std::string& galaxy, s32 scenario, std::vector<GuestChain::Call>& calls);
    bool coopBubbleSelf(float center[3]) const;
    std::shared_ptr<struct CoopBubbleState> mCoopBubble;
    // Hide and Seek (coop_party.cpp): the host's round (lobby, loading, hide, seek, end), told to everyone
    // as kMsgParty. coopPartyTick runs once per VI frame (messages, the host's clock), coopPartyChain
    // in the frame chain (travel, the seekers' freeze, catches); goTo is coopWorldFrame's stage change.
    void installCoopParty();
    void coopPartyTick();
    void coopPartyChain(u32 actor, const std::string& galaxy, s32 scenario, std::vector<GuestChain::Call>& calls, const std::function<void(const std::string&, s32)>& goTo);
    bool coopPartyRound() const;            // hide or seek is on
    bool coopPartyOn() const;               // a Hide and Seek party is on (any phase): a death takes no life and is no bubble
    void coopPartyDied();                   // this player died (coop_bubble.cpp's death hooks): a hider in Seek is out, a seeker now
    bool coopPartyWatching() const;         // this player joined mid-round and watches it
    bool coopPartySkipping() const;         // loading, hide or seek: intros skipped, cutscenes and talk fast-forwarded by themselves
    int coopPartyRole(int id) const;        // 1 hider, 2 seeker, 0 neither
    bool coopPartyBlocks(int target) const; // a seeker may not warp to or watch a hider in a round
    bool coopPartyBlocksWarp(int target) const;  // ... and a hider may not warp to a seeker (it only gets them caught)
    bool coopPlayerStanding(u32 actor) const;  // on the ground and not carried (a MarioActor)
    void coopPartyFlag(u32 actor, s32 id, s32 zone);  // this player touched a checkpoint flag: a place to return to
    bool coopPartyReturn(int which, u32 actor, float pos[3], float up[3]);  // Return's place (0 the start, n a checkpoint), or false and why told
    void coopPartyClaim(int other);         // testing (hs:claim): this player claims a catch with that player
    bool coopPartyUnfreeze();               // a seeker frozen when the session ended: true once (the caller gives the controls back)
    std::shared_ptr<struct CoopPartyState> mCoopParty;
    std::mutex mCoopPartyLock;
    CoopPartyView mCoopPartyView;
    std::atomic<bool> mBubblePopped{false};   // a teammate popped this player's bubble (their message)
    std::atomic<bool> mBubbleRestart{false};  // a teammate died for good: this player's bubble too
    // a shared-world event of this stage (coop_world.cpp): a bubble popped (the player's id), the
    // stage started again by everyone
    static constexpr u8 kWorldBubblePopKind = 14, kWorldBubbleRestartKind = 15;
    static constexpr u8 kWorldStarKeptKind = 21;  // a star kept without a stage clear (Odyssey mode, non-stop Green Stars)
    void coopWorldSend(u8 kind, u32 a);
    // The view matrix the 3D scene last drew with (j3dSys's, copied as the scene draws): puppets
    // wholly behind the camera aren't drawn (coop_players.cpp)
    float mCoopView[12] = {};
    bool mCoopViewSet = false;
    int mCoopShownCharacter = 0;
    // Puppet costume textures (paintCostumeLook): their bytes as they came and as last written, by address
    std::map<u32, std::pair<std::vector<u8>, std::vector<u8>>> mPuppetTex;
    // clearIceModel: this scene's draw buffers by their model data, and each model data made clear (the
    // display-list bytes changed, as they were; its draw buffer and how many it drew opaque)
    struct ClearIce {
        std::vector<std::pair<u32, u8>> bytes;
        u32 buffer = 0, opaque = 0;
    };
    std::map<u32, u32> mDrawBuffers;
    std::map<u32, ClearIce> mClearIce;
    // Each costume slot's player's power-up now (coopCostumeArchive's slot; -1 none): their copy's
    // Star.brk follows it (the Rainbow Star, character_looks.cpp)
    int mCoopSlotMode[4] = {-1, -1, -1, -1};
    // The player each costume slot's copies are for (-1 none): coopSlotOf gives a player the slot they
    // hold, or the first no other player still in the session holds (by id modulo 4, players 4 apart
    // shared one copy's colours)
    int mCoopSlotPlayer[4] = {-1, -1, -1, -1};
    int coopSlotOf(int playerId);
    int mCoopPowerUp = 0;  // this player's power-up as last sent (MarioActor +0x6F8: 2 Fire, 4 Bee, 10 Yoshi...)  // the character the others see this player as (coop_players.cpp: Luigi only once the game plays him)
    std::filesystem::path mDataDir;  // the symbol map's folder (data/: coop_sync_actors.txt)
    bool mCoopApplying = false;    // the chain applying other players' events runs: don't send what it sets off
    std::mutex mCoopNoticeLock;
    std::vector<std::pair<std::string, u64>> mCoopNotices;
    std::mutex mCoopTagLock;
    std::vector<CoopTag> mCoopTags;
    u64 mCoopBehaviorVi = 0;       // the last VI frame the local player's MarioActor ran
    // A stage's scene is up and its Mario has run: while it stays up, a Mario that stops (the pause
    // menu, a power-up's first-time message) is still in the stage for the others, not gone
    bool mCoopInStage = false;
    std::atomic<bool> mTitleBackReady{false}, mTitleBackPending{false};
    std::mutex mWarpLock;
    std::string mWarpStage;
    int mWarpMission = 1;
    int mWarpSelected = 0;  // the mission picked, when its layers come from another (0: the same)
    void outputAudio(const u8* bigEndianStereo, u32 bytes);
    std::unique_ptr<DspMixer> mDsp;
    u32 mDspCallback = 0;
    SDL_AudioStream* mAudioStream = nullptr;
    bool mAudioOpenFailed = false;
    bool mAudioPlaying = false;
    bool mAudioSilenced = false;  // `silenced`, as last given to the stream
    std::FILE* mAudioWav = nullptr;
    std::atomic<u64> mRecordStartVi{~0ull};  // VI frame the video recording (G2C_DUMP_FRAMES=*.mkv) began
    std::mutex mAudioStatLock;
    AudioStats mAudioStats;
    std::atomic<u32> mAudioShortEvents{0};
    std::atomic<bool> mAudioStarved{false};  // the device ran short since the last check
    int mWide = -1;  // widescreen mode chosen when the game first asked (-1: not asked yet)
    u64 mGlideVi = ~0ull;  // last VI frame the Fluzzard's flight control ran
    u64 mBallVi = ~0ull;   // last VI frame the Rolling Ball read the tilt
    // Copies of the 16:9 screen width (812) built into the game's code and data; see setScreenWidth.
    std::vector<u32> mWidthCode;  // 'li rD, 812' instructions
    u32 mWidthClip = 0;           // the culling volume's 812.0f
    u32 mWidthNow = 812;          // the width they hold now
    bool mWidthSitesFound = false;
    void setScreenWidth(CpuContext& c, u32 width);
    std::atomic<u64> mAudioShortBytes{0};
    bool mAudioStatsFresh = true;
    u64 mAudioWavBytes = 0;
    u64 mPaceNext = 0;  // host time (ns) the next VI frame is due
    void installHle();
    void markReached(const std::string& name);
    void installIdleSkip();
    void installInput();
    // Guest callbacks delivered later from a safe point (see deliverDeferred).
    struct GuestCall {
        u32 fn;
        u32 args[4];
    };
    std::deque<GuestCall> mDeferred;
    std::vector<std::pair<u32, u32>> mCallStack;  // (return LR, return r3) per trampoline call
    static constexpr u32 kReturnTrampoline = 0x807FFFE0;  // hookAfter's return point, never executed either
    struct PendingReturn {
        u32 lr, sp, after;
    };
    std::vector<PendingReturn> mReturns;                    // hookAfter calls in progress
    std::vector<std::function<void(CpuContext&)>> mAfters;  // hookAfter callbacks, by index
    struct HookWhile {
        std::string name;
        u32 addr = 0;
        HookFn fn;
        std::function<bool()> wanted;
        bool in = false;  // installed
    };
    std::vector<HookWhile> mHooksWhile;
    void updateHooksWhile();  // run(): once a VI frame
    static constexpr u32 kTrampoline = 0x807FFFF0;  // inside the heap arena: never executed
    // From inside a replacing hook whose result is in r3: if a deferred call is pending, run it
    // and resume the hook's caller afterwards. Returns true if a call was started.
    bool deliverDeferred(CpuContext& c);
    u32 mPrevButtons = 0;
    u64 mShakeVi = ~0ull;  // the last VI frame the Wii Remote was shaken (a spin), ~0 for never
    // Hold Start to fast-forward a cutscene or a talk (Settings > Gameplay > Skip cutscenes; see
    // qol_hooks.cpp): what the game was doing last frame, and whether the fast-forward is on.
    u32 mDemoDirector = 0;                    // the DemoDirector (its movement's this)
    u64 mDemoDirVi = 0, mTalkVi = 0, mSelectVi = 0;  // VI frame of its last movement / TalkDirector::exeTalk / exeSlct
    std::atomic<bool> mCutsceneTurbo{false};  // frames unpaced, like holding Tab
    bool mCutsceneStartHeld = false;          // Start still held after a fast-forward ended
    u64 mPlusSinceVi = 0;                     // when + was last pressed (0: not held)
    void cutsceneFastForward(u32& buttons);   // from KPADReadEx: may add A to this frame's buttons
    std::mutex mAimLock;
    std::vector<std::array<float, 2>> mAimTargets, mAimBuild;  // published / being gathered
    std::vector<u32> mAimOut;                                  // calcScreenPositionFromView outputs in flight
    float mScreenW = 640.0f, mScreenH = 456.0f;                // MR::getScreenWidth / getScreenHeight
    struct ScriptStep {
        u64 frame;
        u32 buttons;
        bool hasPointer;
        f32 px, py;
        bool hasStick = false;  // "#x;y": the Nunchuk stick (-1..1, y up) from this step on
        bool shake = false;     // "S": shaking the remote (a spin) during this step
        f32 sx = 0, sy = 0;
    };
    std::vector<ScriptStep> mInputScript;  // from G2C_INPUT

    std::unique_ptr<WiiMemory> mMem;
    std::unique_ptr<CpuContext> mCpu;
    std::unique_ptr<Interpreter> mInterp;
    std::map<u32, std::vector<HookFn>> mHookChains;  // hook(): every hook added per function
    void perfFrame(u64 frames);
    bool mPerfOn = false;
    std::mutex mPerfLock;
    PerfStats mPerf;                 // published, waiting for takePerfStats()
    std::vector<float> mPerfFrameMs;  // guest thread: not published yet
    Interpreter::Stats mPerfLastInterp;
    std::vector<std::pair<std::string, HookFn>> mSessionHooks;  // sessionHook(): waiting for a session
    bool mSessionHooksOn = false;                              // ... and they are in
    u64 mPerfLastNs = 0, mPerfLastGather = 0, mPerfLastGxBytes = 0, mPerfLastGxBatches = 0;
    std::vector<u64> mPerfLastFallbacks;
    // G2C_PROF_SAMPLE (see sampler.hpp): the sampler, counts by place since the start, VI frames to
    // the next report and up to the last one.
    void sampleReport();
    std::unique_ptr<GuestSampler> mSampler;
    std::map<std::string, u64> mSampleCounts;
    u64 mSampleFrames = 0, mSampleSeen = 0;
    Mmio mMmio;
    std::unique_ptr<Ios> mIos;
    std::unique_ptr<GxBackend> mRenderer;
    std::unique_ptr<GxWorker> mGxWorker;  // after mRenderer: stops before the renderer goes away
    SymbolTable mSyms;
    DolImage mDol;
    std::set<std::string> mReached;
    u64 mSliceStart = 0;   // cpu insns when the current slice began (for un-ticked time)
    u64 mIdleSkipped = 0;  // cycles fast-forwarded in the OS idle loop

public:
    u64 idleSkipped() const { return mIdleSkipped; }

private:

    std::mutex mLogLock;
    std::deque<std::string> mLog;
};

// Reads a NUL-terminated guest string (bounded).
std::string guest_string(WiiMemory& mem, u32 addr, std::size_t max = 1024);

// Formats a guest printf call: format in r[fmtReg], integer varargs from the following GPRs,
// floating varargs from f1..f8 (PPC EABI).
std::string guest_format(CpuContext& c, u32 fmtReg);

}  // namespace g2c
