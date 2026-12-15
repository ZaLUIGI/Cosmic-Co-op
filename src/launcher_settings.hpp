#pragma once

// Launcher preferences, stored as key=value lines in %APPDATA%/Galaxy2Coop/settings.ini.

#include "input_binds.hpp"
#include "qol.hpp"
#include "updater.hpp"

#include <cstdlib>
#include <filesystem>
#include <string>

namespace g2c {

// Developer tools (F1 panel, Debug Warp): a -DG2C_DEV_TOOLS=ON build, or G2C_DEV=1 in the environment.
inline bool devTools() {
#ifdef G2C_DEV_TOOLS
    static const bool on = true;
#else
    static const bool on = std::getenv("G2C_DEV") != nullptr;
#endif
    return on;
}

// The room server (tools/coop_relay; one or more, comma-separated) that hands out room codes and lists public sessions: the
// build's G2C_DEFAULT_RELAY_SERVER (CMake), else one on this PC. "127.0.0.1:27016" was the only
// default before a public one existed; settings files still holding it move to the build's when it
// names a real one (the same value: nothing changes).
#ifdef G2C_DEFAULT_RELAY_SERVER
inline constexpr const char* kDefaultRelayServer = G2C_DEFAULT_RELAY_SERVER;
#else
inline constexpr const char* kDefaultRelayServer = "127.0.0.1:27016";
#endif
inline constexpr const char* kOldRelayServer = "127.0.0.1:27016";
// Hide and Seek's clocks, as the Host page and the player list let them be set (seconds)
inline constexpr int kPartyHideMin = 10, kPartyHideMax = 120, kPartySeekMin = 60, kPartySeekMax = 900;

enum class WindowMode { Windowed = 0, Borderless = 1, Fullscreen = 2 };

struct LauncherSettings {
    static constexpr int kDefaultsVersion = 4;  // see load(): older files get the newer defaults once
    bool checkUpdates = true;     // look for a newer release at startup
    bool playIntro = true;        // play the title fly-in on startup
    bool showLogo = true;         // show the Cosmic Co-op title logo (patched TitleLogo layout)
    bool rememberMenu = true;     // reopen the main menu on the last selected item
    WindowMode windowMode = WindowMode::Windowed;
    int frameRate = 60;           // the cap in Hz: 60, 120, 144, 165, 180 or 240; 0 = the monitor's refresh rate, up to 240 (extra pictures are interpolated)
    // What the menu steps to: 60, 120, 144, 165, 240, Monitor (0), then 60 again. A value not in that list (180) steps to the next higher one.
    static int nextFrameRate(int hz) {
        static constexpr int steps[] = {60, 120, 144, 165, 240};
        if (hz <= 0) return 60;
        for (int s : steps) if (s > hz) return s;
        return 0;
    }
    bool showFps = false;         // a "<N> FPS" counter over the game picture
    bool rightStickCamera = false;  // gamepad right stick: false = the pointer, true = the D-pad camera turns
    std::string gpuBackend = "auto";  // graphics API: "auto", "direct3d12" or "vulkan" (next start)
    // Shapes crossing the camera plane are cut by the GPU (faster; a few pixels differ by a level or two
    // from cutting on the CPU). 0 goes back to the CPU. No menu row: settings.ini only (next start).
    bool gpuClipping = true;
    // Variable refresh (G-Sync / FreeSync): pictures go to the screen at their own moments, at up to 0.97 x its
    // refresh rate, instead of on the desktop's frames. No menu row: settings.ini only (vrr=1); G2C_PACE_VRR=1/0 overrides. Next start.
    bool vrr = false;
    // Picture shape: "auto" fills the window, or "4:3", "16:9", "16:10", "21:9", "32:9".
    // Switching between 4:3 and the wider shapes applies the next time the game starts.
    std::string aspectRatio = "auto";
    // Internal resolution: "auto" draws as many pixels as the picture takes in the window, or
    // the picture's height in lines: "480p" (the Wii's own 640x528), "720p", "1080p", "1440p" or
    // "4k". Wider shapes widen it so pixels stay square. (Older settings' "1x" to "4x" are read as the nearest.)
    std::string resolution = "auto";
    bool gyroPointer = true;      // aim the pointer by turning a gamepad that has a gyroscope
    bool tiltStickOverride = true;  // steer the Rolling Ball and Fluzzard with the stick instead of remote tilt
    bool skipRideTutorials = true;  // skip the Rolling Ball and Fluzzard tutorials (they teach remote tilting)
    int saveProfile = 1;            // saves/profile<N> next to the executable (see save_manager.hpp)
    float gyroSensitivity = 1.0f; // gyro aiming speed (1 = about 35 degrees of turn per half screen)
    float gyroDeadzone = 0.015f;  // turning slower than this (rad/s) is ignored, so a still hand holds the pointer
    // A real Wii Remote (src/wii_remote.hpp), used when one is paired with this computer.
    bool wiimote = true;
    int wiimotePointer = 0;          // 0 auto (sensor bar, else the gyroscope), 1 sensor bar, 2 gyroscope, 3 off (the mouse aims)
    float wiimoteSensitivity = 1.0f; // pointer travel
    bool wiimoteBarAbove = true;     // the sensor bar sits above the screen (else below)
    bool wiimoteInvertX = false, wiimoteInvertY = false;
    bool wiimoteRumble = true;
    bool rumble = true;              // Controls > Rumble: gamepads and the Wii Remote alike
    bool wiimoteTilt = true;         // the Rolling Ball and Fluzzard steer by the remote's real tilt while one is connected
    int lastMenuItem = 0;
    // Settings > Mods (runtime/mods.hpp): the mod folders' order (a later one wins) and the ones
    // turned off, names '|'-separated. Applies the next time the game starts.
    std::string modsOrder, modsOff;
    // Host Co-op / Join Co-op: the name shown above this player, the address joined last, the
    // port hosted on and the player limit when hosting.
    std::string coopName;
    std::string coopAddress;                       // a room code (or IP:Port)
    std::string relayServer = kDefaultRelayServer;  // room codes: the relay/matchmaker (tools/coop_relay)
    bool roomServerHere = false;                   // run a room server inside the game (UDP 27016)
    std::string roomServers() const {              // this PC's own first
        std::string list = relayServer;
        // the repository's list replaces the built-in default (kept last) unless the player set their own
        if (relayServer == kDefaultRelayServer)
            if (const std::string fetched = roomServersFetched(); !fetched.empty()) {
                list = fetched;
                if ((',' + fetched + ',').find(std::string(",") + kDefaultRelayServer + ",") == std::string::npos) list += std::string(",") + kDefaultRelayServer;
            }
        return roomServerHere && relayServer.rfind("127.0.0.1:27016", 0) != 0 ? "127.0.0.1:27016," + list : list;
    }
    bool coopDirectIp = false;                     // hosting: IP:Port only (LAN), no room code
    bool coopPublic = false;                       // hosting with a room code: listed on everyone's Join page
    bool discordStatus = true;                     // Discord shows what this player plays, and friends can join from there
    int coopPort = 27015;
    int coopMaxPlayers = 4;
    // When hosting: stars shared (anyone's star is everyone's) or a race.
    bool coopSharedStars = true;
    int coopInteraction = 1;  // players touching: 0 Off, 1 Co-op (head bounce), 2 PvP
    // Hosting a party (Hide and Seek) instead of plain co-op: its hide time (10 s to 2 min) and seek time (1 to 15 min).
    bool coopParty = false;
    int partyHideSecs = 45, partySeekSecs = 300;
    int partyNext = 0;  // who seeks the next round: 0 at random, 1 the first hider caught, 2 the last hider found
    // The save profile played last (save_profiles.hpp), for Play Solo and Host Co-op; the game
    // boots on it. "" none yet.
    std::string lastProfile;
    // Play Solo goes to the game's own file select (its three files, saves/profile<N>) instead of
    // the save profiles.
    bool classicFileSelect = false;
    bool debugPanel = false;      // F1: the developer panel (log, milestones, renderer)
    InputBinds binds;             // keyboard and gamepad controls
    std::array<int, kQolCount> qol = defaultQol();  // Settings > Gameplay (see runtime/qol.hpp)

    static std::array<int, kQolCount> defaultQol() {
        std::array<int, kQolCount> v{};
        for (int i = 0; i < kQolCount; i++) v[i] = kQolTable[i].def;
        return v;
    }

    static std::filesystem::path defaultPath();
    bool load(const std::filesystem::path& path);
    bool save(const std::filesystem::path& path) const;
};

const char* windowModeName(WindowMode m);
// Width / height for an aspect ratio setting, or 0 for "auto" (the window's own shape).
float aspectRatioValue(const std::string& setting);
std::string nextAspectRatio(const std::string& setting);
std::string aspectRatioLabel(const std::string& setting);
// Scale of the Wii's 640x528 for a resolution setting (its lines over the 456 the Wii shows), or 0 for "auto".
float resolutionValue(const std::string& setting);
std::string nextResolution(const std::string& setting);
std::string resolutionLabel(const std::string& setting);

}  // namespace g2c
