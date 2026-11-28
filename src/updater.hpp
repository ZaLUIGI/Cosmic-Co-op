#pragma once

// Auto-update from GitHub Releases. The release's Galaxy2Coop-v<version>.zip (tools/make_zip.py) is
// downloaded over https from GitHub only, checked against the size and SHA-256 GitHub lists for it,
// unpacked with Windows' own tar.exe and moved over the install; the player's game_data, saves and
// crash_reports are never touched. Off without a repository (CMake G2C_UPDATE_REPO) unless
// G2C_UPDATE_URL points a test at its own release listing.

#include <filesystem>
#include <string>

namespace g2c {

struct UpdateStatus {
    enum State { Off, Checking, UpToDate, Available, Downloading, Installing, Restart, Failed, NotWritable } state = Off;
    std::string version;  // the newer release, "0.9.1"
    float progress = 0;   // 0..1 while downloading
};

// Removes what the last update left behind: *.old files (the exe's and the room server's folder) and update_tmp.
void updateCleanup(const std::filesystem::path& exeDir);
// Looks for a newer release on a background thread; does nothing without a repository.
void updateCheck();
// Downloads and installs the release found by updateCheck, on a background thread; only from Available.
void updateInstall(const std::filesystem::path& exeDir);
UpdateStatus updateStatus();
std::string updatePageUrl();  // the releases page, for when the update can't be done in place
bool updateRelaunch();        // starts this program again with the same command line
// Check and install into `dir`, no relaunch, each step printed (--update-selftest). 0: updated.
int updateSelftest(const std::filesystem::path& dir);

}  // namespace g2c
