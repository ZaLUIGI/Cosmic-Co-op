#pragma once

// The save folder next to the executable (saves/):
//   saves/profile<N>/      the emulated NAND of save profile N (settings.ini save_profile=N);
//                          the game's save is title/00010000/53423445/data/GameData.bin in it
//   saves/backups/         the last 5 copies of each profile's GameData.bin, made at each start
//                          and after each in-game save (skipped when the save has not changed
//                          since the newest copy)
//   saves/GameData.bin     dropped in by the user (for example from Dolphin's
//                          Wii/title/00010000/53423445/data/): checked (size, header, checksum),
//                          then imported into the current profile at the next start, after that
//                          profile's save is backed up; the dropped file is then renamed to
//                          GameData.bin.imported-<time> (or .rejected-<time>, with the reason
//                          logged, if it isn't a valid save)
// On first use, profile 1 starts as a copy of the earlier save location
// (%APPDATA%/Galaxy2Coop/nand), which is left in place. If saves/ cannot be created (the
// executable's folder is read-only), saving stays in that earlier location.

#include <cstdint>
#include <filesystem>
#include <map>
#include <string>
#include <vector>

namespace g2c {

struct SaveSetup {
    std::filesystem::path nandRoot;  // pass to Machine::nandRoot
    std::vector<std::string> log;    // what was done, for the console
};

SaveSetup prepareSaves(const std::filesystem::path& savesDir, int profile, const std::filesystem::path& legacyNand);

// Where saves lived before the saves/ folder (%APPDATA%/Galaxy2Coop/nand, or ~/.local/share/...).
std::filesystem::path legacyNandRoot();

// Copies the profile's GameData.bin to saves/backups/ unless the newest backup already holds it,
// and keeps the last 5. Returns what was done ("" when nothing was).
std::string backupSave(const std::filesystem::path& savesDir, int profile);

// Why `bytes` can't be Super Mario Galaxy 2's GameData.bin, or "" if it is one: 12,448 bytes, a
// header of version 3 whose size field matches, and the checksum the game itself checks
// (MR::calcCheckSum over everything after the first word: the sum of the big-endian 16-bit words
// in the high half, the sum of their complements in the low half).
std::string checkGameData(const std::string& bytes);

// The relative path of the save inside a profile's NAND folder.
const char* saveFileRelativePath();

// The three save files in a GameData.bin, as the file select shows them. The file is a table of
// named parts ("user1", "config1", ... "sysconf"). config<N>'s CONF chunk holds whether file N
// was created (ConfigDataCreateChunk); user<N>'s GALA chunk holds every galaxy (by the low 16 bits
// of MR::getHashCode of its name) with its scenarios, each with a flags byte whose bit 0 is its
// Power Star (GameDataSomeScenarioAccessor::testFlag(1)). The chunks' fields are found by their
// name hashes, as the game's BinaryDataContentAccessor does.
struct GameFileInfo {
    bool exists = false;
    int stars = 0;
    std::map<std::uint16_t, std::uint32_t> starMasks;  // galaxy name hash -> bit s: scenario s+1's star
};
struct GameFiles {
    GameFileInfo file[3];
};
GameFiles readGameFiles(const std::string& gameDataBytes);
// The same for the GameData.bin in a NAND folder (all empty if it has none).
GameFiles readGameFilesIn(const std::filesystem::path& nandRoot);
// The existing file with the most Power Stars (1..3), or 0 if there is none.
int bestGameFile(const GameFiles& files);
// A copy of a GameData.bin with file `file` (1..3) moved to file 1 and the other two files marked
// as not created (their CONF byte), with the checksum made again. "" if `bytes` isn't a valid save.
std::string gameDataWithOnlyFile(const std::string& bytes, int file);

// Copies GameData.bin from a NAND folder to saves/backups/<prefix><time>.bin unless the newest
// such backup already holds it, and keeps the last 5 (backupSave is this for a profile).
std::string backupNandSave(const std::filesystem::path& savesDir, const std::filesystem::path& nandRoot, const std::string& prefix, const std::string& what);

}  // namespace g2c
