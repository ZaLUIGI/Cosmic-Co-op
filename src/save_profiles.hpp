#pragma once

// Save profiles: as many named saves as the player wants, instead of the game's three files.
//   saves/profiles/<id>.bin   the profile's GameData.bin, its game in file 1 (absent until the
//                             first in-game save of a new profile)
//   saves/profiles/<id>.ini   name=, created=, last_played= (Unix seconds), stars=, green_stars=
//                             (read from the .bin at each save), skip_prologue= (a new game starts
//                             on Starship Mario)
//   saves/backups/<id>/       the last 5 copies of the .bin, one after each in-game save
//   saves/backups/deleted/    deleted profiles (<id>-<time>.bin / .ini: move them back to restore)
// The game boots on a profile with its .bin as the only file of an in-memory NAND (MemoryNand),
// and its file select picks file 1 by itself (Machine::autoFile), creating it for a new profile;
// each in-game save is written back to the .bin.
// The first start of this version (no saves/profiles yet) turns every file of the save it used
// before (a dropped saves/GameData.bin, else saves/profile<N>'s, else the older per-user one) into
// a profile of its own ("Save 1" ... "Save 3"); those files stay where they are.

#include <cstdint>
#include <filesystem>
#include <map>
#include <string>
#include <vector>

namespace g2c {

struct SaveProfile {
    std::string id;
    std::string name;
    bool started = false;  // its .bin holds a game (false: a new game starts)
    int stars = 0, greenStars = 0;
    std::int64_t createdAt = 0, lastPlayed = 0;
    bool skipPrologue = false;  // a new game starts on Starship Mario (until its first save)
};

class SaveProfiles {
public:
    explicit SaveProfiles(std::filesystem::path savesDir);
    const std::filesystem::path& folder() const { return mDir; }  // saves/profiles
    const std::filesystem::path& savesDir() const { return mSaves; }

    std::vector<SaveProfile> list() const;  // the most recently played first
    bool get(const std::string& id, SaveProfile& out) const;
    bool exists(const std::string& id) const;
    // A new profile ("" name: "Save <n>"); `gameData`, when given, is its save (its game in file 1).
    // Returns its id, or "" with `err`. `wantId` asks for that id (testing).
    std::string create(const std::string& name, bool skipPrologue, std::string& err, const std::string* gameData = nullptr, const std::string& wantId = {});
    std::string duplicate(const std::string& id, std::string& err);
    bool rename(const std::string& id, const std::string& name);
    bool remove(const std::string& id, std::string& err);  // to saves/backups/deleted
    // Every existing file of a GameData.bin (from Dolphin or a Wii) as a profile of its own,
    // "<prefix> <n>". Returns the new ids ("" err when none could be made).
    std::vector<std::string> importGameData(const std::string& bytes, const std::string& prefix, std::string& err);
    // The first start with profiles: see the top of this file. Lines for the console in `log`.
    void migrateOnce(const std::filesystem::path& oldGameData, std::vector<std::string>& log);

    bool loadBin(const std::string& id, std::string& bytes) const;  // false: none yet (a new game)
    // After an in-game save: the .bin, its counts and last_played, and a backup. Returns a line for
    // the console ("" when nothing changed).
    std::string storeBin(const std::string& id, const std::string& bytes);
    void touch(const std::string& id);  // last_played = now

    // Green Stars are told apart by the disc's ScenarioData (PowerStarType "Green"): read once
    // from the game's files/ folder. Without it green_stars stays 0.
    static void loadGreenStars(const std::filesystem::path& gameFiles);

private:
    std::filesystem::path mSaves, mDir;
    std::string newId() const;
    bool writeMeta(const SaveProfile& p) const;
};

// "Today 21:40", "Yesterday 09:12", "3 days ago", "2026-11-02", or "Never".
std::string describeLastPlayed(std::int64_t unixSeconds);

// The saves folder: G2C_SAVES_DIR (testing) or saves/ next to the executable.
std::filesystem::path savesFolder(const std::filesystem::path& exeDir);

}  // namespace g2c
