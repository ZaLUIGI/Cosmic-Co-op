#include "launcher_settings.hpp"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <string>
#include <string_view>

namespace g2c {

namespace fs = std::filesystem;

// A room server setting that an earlier release saved as its default; it loads as this build's default.
static bool isOldRelayDefault(const std::string& v) {
    const std::string_view def = kDefaultRelayServer;
    return v.empty() || v == kOldRelayServer || v == "wap-loops.tun.ply.gg:32944" || v == "51.170.134.149:27016,wap-loops.tun.ply.gg:32944" ||
           def.ends_with("," + v);  // the default now keeps it as its backup
}

fs::path LauncherSettings::defaultPath() {
    if (const char* t = std::getenv("G2C_SETTINGS")) return t;  // tests: isolated settings file
    if (const char* appdata = std::getenv("APPDATA")) return fs::path(appdata) / "Galaxy2Coop" / "settings.ini";
    if (const char* home = std::getenv("HOME")) return fs::path(home) / ".config" / "Galaxy2Coop" / "settings.ini";
    return "settings.ini";
}

bool LauncherSettings::load(const fs::path& path) {
    std::ifstream in(path);
    if (!in) return false;
    std::string line;
    int defaultsVersion = 0;
    bool sawFrameRate = false;
    bool sawCenter = false;  // the file has the Center pointer bind (written since it came)
    bool sawBar = false;     // and the Power-up bar bind
    while (std::getline(in, line)) {
        const auto eq = line.find('=');
        if (eq == std::string::npos) continue;
        const std::string k = line.substr(0, eq), v = line.substr(eq + 1);
        const bool b = v == "1" || v == "true" || v == "on";
        if (k == "check_updates") checkUpdates = b;
        else if (k == "play_intro") playIntro = b;
        else if (k == "show_logo") showLogo = b;
        else if (k == "smooth_frames") { if (b && !sawFrameRate) frameRate = 0; }  // (older settings: smooth = Monitor)
        else if (k == "frame_rate") {
            sawFrameRate = true;
            const int hz = std::atoi(v.c_str());
            frameRate = v == "monitor" ? 0 : hz > 240 ? 240 : hz == 60 || hz == 120 || hz == 144 || hz == 165 || hz == 180 || hz == 240 ? hz : 60;
        }
        else if (k == "show_fps") showFps = b;
        else if (k == "right_stick") rightStickCamera = v == "camera";
        else if (k == "gpu_backend") gpuBackend = v == "vulkan" || v == "direct3d12" ? v : "auto";
        else if (k == "gpu_clipping") gpuClipping = b;
        else if (k == "vrr") vrr = b;
        else if (k == "gyro_pointer") gyroPointer = b;
        else if (k == "tilt_stick_override") tiltStickOverride = b;
        else if (k == "wiimote") wiimote = b;
        else if (k == "wiimote_pointer") wiimotePointer = v == "bar" ? 1 : v == "gyro" ? 2 : v == "off" ? 3 : 0;
        else if (k == "wiimote_sensitivity") wiimoteSensitivity = std::clamp(static_cast<float>(std::atof(v.c_str())), 0.2f, 5.0f);
        else if (k == "wiimote_bar") wiimoteBarAbove = v != "below";
        else if (k == "wiimote_invert_x") wiimoteInvertX = b;
        else if (k == "wiimote_invert_y") wiimoteInvertY = b;
        else if (k == "wiimote_rumble") wiimoteRumble = b;
        else if (k == "rumble") rumble = b;
        else if (k == "wiimote_tilt") wiimoteTilt = b;
        else if (k == "skip_ride_tutorials") skipRideTutorials = b;
        else if (k == "save_profile") saveProfile = std::clamp(std::atoi(v.c_str()), 1, 99);
        else if (k == "aspect_ratio") aspectRatio = aspectRatioValue(v) > 0 ? v : "auto";
        else if (k == "resolution") {
            resolution = v == "1x" ? "480p" : v == "2x" ? "1080p" : v == "3x" ? "1440p" : v == "4x" ? "4k" : v;  // (older settings' multiples)
            if (resolutionValue(resolution) <= 0) resolution = "auto";
        }
        else if (k == "gyro_sensitivity") gyroSensitivity = std::clamp(static_cast<float>(std::atof(v.c_str())), 0.05f, 20.0f);
        else if (k == "gyro_deadzone") gyroDeadzone = std::clamp(static_cast<float>(std::atof(v.c_str())), 0.0f, 1.0f);
        else if (k == "remember_menu") rememberMenu = b;
        else if (k == "debug_panel") debugPanel = b;
        else if (k == "last_menu_item") lastMenuItem = std::atoi(v.c_str());
        else if (k == "mods_order") modsOrder = v;
        else if (k == "mods_off") modsOff = v;
        else if (k == "coop_name") coopName = v.substr(0, 23);
        else if (k == "coop_address") coopAddress = v == "127.0.0.1:27015" ? std::string() : v.substr(0, 63);
        else if (k == "relay_server") relayServer = isOldRelayDefault(v) ? std::string(kDefaultRelayServer) : v.substr(0, 255);
        else if (k == "room_server_here") roomServerHere = v == "1" || v == "on";
        else if (k == "coop_direct_ip") coopDirectIp = v == "1" || v == "on";
        else if (k == "coop_public") coopPublic = b;
        else if (k == "discord_status") discordStatus = b;
        else if (k == "coop_port") coopPort = std::clamp(std::atoi(v.c_str()), 1, 65535);
        else if (k == "coop_max_players") coopMaxPlayers = std::clamp(std::atoi(v.c_str()), 2, 16);
        else if (k == "coop_stars") coopSharedStars = v != "race";
        else if (k == "coop_interaction") coopInteraction = v == "off" ? 0 : v == "pvp" ? 2 : 1;
        else if (k == "coop_party") coopParty = b;
        else if (k == "party_hide") partyHideSecs = std::clamp(std::atoi(v.c_str()), kPartyHideMin, kPartyHideMax);
        else if (k == "party_next") partyNext = std::clamp(std::atoi(v.c_str()), 0, 2);
        else if (k == "party_seek") partySeekSecs = std::clamp(std::atoi(v.c_str()) * 60, kPartySeekMin, kPartySeekMax);  // (minutes, before)
        else if (k == "party_seek_secs") partySeekSecs = std::clamp(std::atoi(v.c_str()), kPartySeekMin, kPartySeekMax);
        else if (k == "last_profile") lastProfile = v.substr(0, 63);
        else if (k == "classic_file_select") classicFileSelect = b;
        else if (k == "defaults_version") defaultsVersion = std::atoi(v.c_str());
        else if (k == "window_mode") windowMode = v == "fullscreen" ? WindowMode::Fullscreen : v == "borderless" ? WindowMode::Borderless : WindowMode::Windowed;
        else {
            for (int i = 0; i < kQolCount; i++) {
                if (k != kQolTable[i].key) continue;
                const int c = qolParse(kQolTable[i], v.c_str());
                if (c >= 0) qol[i] = c;
            }
            for (int i = 0; i < InputBinds::Count; i++) {
                if (k == std::string("key_") + InputBinds::actionId(i)) binds.key[i] = std::atoi(v.c_str());
                else if (k == std::string("pad_") + InputBinds::actionId(i)) binds.pad[i] = std::atoi(v.c_str());
                else continue;
                if (i == InputBinds::CenterPointer) sawCenter = true;
                if (i == InputBinds::PowerUpBar) sawBar = true;
            }
            for (int m = 0; m < InputBinds::kMouseButtons; m++)
                if (k == std::string("mouse_") + InputBinds::mouseId(m)) {
                    const int a = std::atoi(v.c_str());
                    binds.mouse[m] = InputBinds::isMouseAction(a) ? a : -1;
                }
        }
    }
    // Defaults version 2 turned these on by default (asked for). A settings file written before
    // gets them once; from then on the player's own choices stay.
    // Always on now (asked for): the intro, the logo, remembering the last menu item, and the
    // Gameplay options in kQolAlwaysOn. The settings file can't turn them off any more.
    playIntro = showLogo = rememberMenu = true;
    for (int q = 0; q < kQolCount; q++)
        if (qolAlwaysOn(q)) qol[q] = kQolTable[q].def;
    if (defaultsVersion < 3) binds.moveFastForwardOffTab();  // Tab is the co-op player list now
    if (!sawCenter) binds.dropClashes(InputBinds::CenterPointer);  // (a key or button already in use stays the other's)
    if (!sawBar) binds.dropClashes(InputBinds::PowerUpBar);
    if (defaultsVersion < 2) {
        rememberMenu = true;
        for (Qol q : {Qol::FastText, Qol::BackupOnSave, Qol::LowHpBeep, Qol::SkipIntros, Qol::SkipCutscenes, Qol::AimAssist, Qol::FreeCamera,
                      Qol::PauseRestart, Qol::KeepMedals, Qol::QuickPause})
            qol[static_cast<int>(q)] = kQolTable[static_cast<int>(q)].def;
    }
    if (defaultsVersion < 4) qol[static_cast<int>(Qol::NonStopGreen)] = kQolTable[static_cast<int>(Qol::NonStopGreen)].def;  // on by default now
    return true;
}

bool LauncherSettings::save(const fs::path& path) const {
    std::error_code ec;
    fs::create_directories(path.parent_path(), ec);
    std::ofstream out(path, std::ios::trunc);
    if (!out) return false;
    out << "check_updates=" << (checkUpdates ? 1 : 0) << "\n";
    out << "play_intro=" << (playIntro ? 1 : 0) << "\n";
    out << "frame_rate="; if (frameRate > 0) out << frameRate; else out << "monitor"; out << "\n";
    out << "show_fps=" << (showFps ? 1 : 0) << "\n";
    out << "right_stick=" << (rightStickCamera ? "camera" : "pointer") << "\n";
    out << "gpu_backend=" << gpuBackend << "\n";
    out << "gpu_clipping=" << (gpuClipping ? 1 : 0) << "\n";
    out << "vrr=" << (vrr ? 1 : 0) << "\n";
    out << "aspect_ratio=" << aspectRatio << "\n";
    out << "resolution=" << resolution << "\n";
    out << "gyro_pointer=" << (gyroPointer ? 1 : 0) << "\n";
    out << "tilt_stick_override=" << (tiltStickOverride ? 1 : 0) << "\n";
    out << "wiimote=" << (wiimote ? 1 : 0) << "\n";
    out << "wiimote_pointer=" << (wiimotePointer == 1 ? "bar" : wiimotePointer == 2 ? "gyro" : wiimotePointer == 3 ? "off" : "auto") << "\n";
    out << "wiimote_sensitivity=" << wiimoteSensitivity << "\n";
    out << "wiimote_bar=" << (wiimoteBarAbove ? "above" : "below") << "\n";
    out << "wiimote_invert_x=" << (wiimoteInvertX ? 1 : 0) << "\n";
    out << "wiimote_invert_y=" << (wiimoteInvertY ? 1 : 0) << "\n";
    out << "wiimote_rumble=" << (wiimoteRumble ? 1 : 0) << "\n";
    out << "rumble=" << (rumble ? 1 : 0) << "\n";
    out << "wiimote_tilt=" << (wiimoteTilt ? 1 : 0) << "\n";
    out << "skip_ride_tutorials=" << (skipRideTutorials ? 1 : 0) << "\n";
    out << "save_profile=" << saveProfile << "\n";
    out << "gyro_sensitivity=" << gyroSensitivity << "\n";
    out << "gyro_deadzone=" << gyroDeadzone << "\n";
    out << "show_logo=" << (showLogo ? 1 : 0) << "\n";
    out << "remember_menu=" << (rememberMenu ? 1 : 0) << "\n";
    out << "debug_panel=" << (debugPanel ? 1 : 0) << "\n";
    out << "last_menu_item=" << lastMenuItem << "\n";
    out << "coop_name=" << coopName << "\n";
    out << "mods_order=" << modsOrder << "\n";
    out << "mods_off=" << modsOff << "\n";
    out << "coop_address=" << coopAddress << "\n";
    out << "relay_server=" << relayServer << "\n";
    out << "room_server_here=" << (roomServerHere ? "on" : "off") << "\n";
    out << "coop_direct_ip=" << (coopDirectIp ? 1 : 0) << "\n";
    out << "coop_public=" << (coopPublic ? 1 : 0) << "\n";
    out << "discord_status=" << (discordStatus ? 1 : 0) << "\n";
    out << "coop_port=" << coopPort << "\n";
    out << "coop_max_players=" << coopMaxPlayers << "\n";
    out << "coop_stars=" << (coopSharedStars ? "shared" : "race") << "\n";
    out << "coop_interaction=" << (coopInteraction == 0 ? "off" : coopInteraction == 2 ? "pvp" : "coop") << "\n";
    out << "coop_party=" << (coopParty ? 1 : 0) << "\n";
    out << "party_hide=" << partyHideSecs << "\n";
    out << "party_seek_secs=" << partySeekSecs << "\n";
    out << "party_next=" << partyNext << "\n";
    out << "last_profile=" << lastProfile << "\n";
    out << "classic_file_select=" << (classicFileSelect ? 1 : 0) << "\n";
    out << "defaults_version=" << kDefaultsVersion << "\n";
    out << "window_mode=" << (windowMode == WindowMode::Fullscreen ? "fullscreen" : windowMode == WindowMode::Borderless ? "borderless" : "windowed") << "\n";
    for (int i = 0; i < kQolCount; i++) out << kQolTable[i].key << "=" << kQolTable[i].ids[qol[i]] << "\n";
    for (int i = 0; i < InputBinds::Count; i++) {
        out << "key_" << InputBinds::actionId(i) << "=" << binds.key[i] << "\n";
        out << "pad_" << InputBinds::actionId(i) << "=" << binds.pad[i] << "\n";
    }
    for (int m = 0; m < InputBinds::kMouseButtons; m++) out << "mouse_" << InputBinds::mouseId(m) << "=" << binds.mouse[m] << "\n";
    return static_cast<bool>(out);
}

const char* windowModeName(WindowMode m) {
    return m == WindowMode::Fullscreen ? "Fullscreen" : m == WindowMode::Borderless ? "Borderless" : "Windowed";
}

namespace {
const char* const kAspects[] = {"auto", "4:3", "16:9", "16:10", "21:9", "32:9"};
}

float aspectRatioValue(const std::string& setting) {
    float w = 0, h = 0;
    if (setting != "auto" && std::sscanf(setting.c_str(), "%f:%f", &w, &h) == 2 && w > 0 && h > 0) return w / h;
    return 0.0f;
}

std::string nextAspectRatio(const std::string& setting) {
    const int n = static_cast<int>(sizeof(kAspects) / sizeof(kAspects[0]));
    for (int i = 0; i < n; i++) {
        if (setting == kAspects[i]) return kAspects[(i + 1) % n];
    }
    return "auto";
}

const char* const kResolutions[] = {"auto", "480p", "720p", "1080p", "1440p", "4k"};

float resolutionValue(const std::string& setting) {
    if (setting == "480p") return 1.0f;  // the Wii's own
    const float lines = setting == "720p" ? 720.0f : setting == "1080p" ? 1080.0f : setting == "1440p" ? 1440.0f : setting == "4k" ? 2160.0f : 0.0f;
    return lines / 456.0f;
}

std::string nextResolution(const std::string& setting) {
    const int n = static_cast<int>(sizeof(kResolutions) / sizeof(kResolutions[0]));
    for (int i = 0; i < n; i++) {
        if (setting == kResolutions[i]) return kResolutions[(i + 1) % n];
    }
    return "auto";
}

std::string resolutionLabel(const std::string& setting) {
    return "Resolution: " + (setting == "auto" ? std::string("Match window") : setting == "480p" ? std::string("480p (Wii)") : setting == "4k" ? std::string("4K") : setting);
}

std::string aspectRatioLabel(const std::string& setting) { return "Aspect ratio: " + (setting == "auto" ? std::string("Fill window") : setting); }

}  // namespace g2c
