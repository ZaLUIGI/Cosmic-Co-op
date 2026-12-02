#include "launcher_settings.hpp"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <string>

namespace g2c {

namespace fs = std::filesystem;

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
    while (std::getline(in, line)) {
        const auto eq = line.find('=');
        if (eq == std::string::npos) continue;
        const std::string k = line.substr(0, eq), v = line.substr(eq + 1);
        const bool b = v == "1" || v == "true" || v == "on";
        if (k == "check_updates") checkUpdates = b;
        else if (k == "play_intro") playIntro = b;
        else if (k == "show_logo") showLogo = b;
        else if (k == "smooth_frames") smoothFrames = b;
        else if (k == "gpu_backend") gpuBackend = v == "vulkan" || v == "direct3d12" ? v : "auto";
        else if (k == "gyro_pointer") gyroPointer = b;
        else if (k == "tilt_stick_override") tiltStickOverride = b;
        else if (k == "skip_ride_tutorials") skipRideTutorials = b;
        else if (k == "save_profile") saveProfile = std::clamp(std::atoi(v.c_str()), 1, 99);
        else if (k == "aspect_ratio") aspectRatio = aspectRatioValue(v) > 0 ? v : "auto";
        else if (k == "resolution") resolution = resolutionValue(v) > 0 ? v : "auto";
        else if (k == "gyro_sensitivity") gyroSensitivity = std::clamp(static_cast<float>(std::atof(v.c_str())), 0.05f, 20.0f);
        else if (k == "gyro_deadzone") gyroDeadzone = std::clamp(static_cast<float>(std::atof(v.c_str())), 0.0f, 1.0f);
        else if (k == "remember_menu") rememberMenu = b;
        else if (k == "debug_panel") debugPanel = b;
        else if (k == "last_menu_item") lastMenuItem = std::atoi(v.c_str());
        else if (k == "mods_order") modsOrder = v;
        else if (k == "mods_off") modsOff = v;
        else if (k == "coop_name") coopName = v.substr(0, 23);
        else if (k == "coop_address") coopAddress = v == "127.0.0.1:27015" ? std::string() : v.substr(0, 63);
        else if (k == "relay_server") relayServer = v.empty() || v == kOldRelayServer || v == "wap-loops.tun.ply.gg:32944" || v == "51.170.134.149:27016,wap-loops.tun.ply.gg:32944" ? std::string(kDefaultRelayServer) : v.substr(0, 255); // old defaults, now loaded as the current one
        else if (k == "room_server_here") roomServerHere = v == "1" || v == "on";
        else if (k == "coop_direct_ip") coopDirectIp = v == "1" || v == "on";
        else if (k == "coop_public") coopPublic = b;
        else if (k == "coop_port") coopPort = std::clamp(std::atoi(v.c_str()), 1, 65535);
        else if (k == "coop_max_players") coopMaxPlayers = std::clamp(std::atoi(v.c_str()), 2, 16);
        else if (k == "coop_mode") coopSharedCampaign = v != "free_roam";
        else if (k == "coop_stars") coopSharedStars = v != "race";
        else if (k == "coop_interaction") coopInteraction = v == "off" ? 0 : v == "pvp" ? 2 : 1;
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
    out << "smooth_frames=" << (smoothFrames ? 1 : 0) << "\n";
    out << "gpu_backend=" << gpuBackend << "\n";
    out << "aspect_ratio=" << aspectRatio << "\n";
    out << "resolution=" << resolution << "\n";
    out << "gyro_pointer=" << (gyroPointer ? 1 : 0) << "\n";
    out << "tilt_stick_override=" << (tiltStickOverride ? 1 : 0) << "\n";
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
    out << "coop_port=" << coopPort << "\n";
    out << "coop_max_players=" << coopMaxPlayers << "\n";
    out << "coop_mode=" << (coopSharedCampaign ? "shared_campaign" : "free_roam") << "\n";
    out << "coop_stars=" << (coopSharedStars ? "shared" : "race") << "\n";
    out << "coop_interaction=" << (coopInteraction == 0 ? "off" : coopInteraction == 2 ? "pvp" : "coop") << "\n";
    out << "last_profile=" << lastProfile << "\n";
    out << "classic_file_select=" << (classicFileSelect ? 1 : 0) << "\n";
    out << "defaults_version=" << kDefaultsVersion << "\n";
    out << "window_mode=" << (windowMode == WindowMode::Fullscreen ? "fullscreen" : windowMode == WindowMode::Borderless ? "borderless" : "windowed") << "\n";
    for (int i = 0; i < kQolCount; i++) out << kQolTable[i].key << "=" << kQolTable[i].ids[qol[i]] << "\n";
    for (int i = 0; i < InputBinds::Count; i++) {
        out << "key_" << InputBinds::actionId(i) << "=" << binds.key[i] << "\n";
        out << "pad_" << InputBinds::actionId(i) << "=" << binds.pad[i] << "\n";
    }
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

float resolutionValue(const std::string& setting) {
    if (setting == "1x" || setting == "2x" || setting == "3x" || setting == "4x") return static_cast<float>(setting[0] - '0');
    return 0.0f;
}

std::string nextResolution(const std::string& setting) {
    return setting == "auto" ? "1x" : setting == "1x" ? "2x" : setting == "2x" ? "3x" : setting == "3x" ? "4x" : "auto";
}

std::string resolutionLabel(const std::string& setting) {
    return "Resolution: " + (setting == "auto" ? std::string("Match window") : setting == "1x" ? std::string("Native (Wii)") : setting);
}

std::string aspectRatioLabel(const std::string& setting) { return "Aspect ratio: " + (setting == "auto" ? std::string("Fill window") : setting); }

}  // namespace g2c
