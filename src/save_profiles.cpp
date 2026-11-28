#include "save_profiles.hpp"

#include "disc_archive.hpp"
#include "save_manager.hpp"

#include <algorithm>
#include <bit>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <fstream>
#include <iterator>
#include <mutex>
#include <sstream>

namespace g2c {

namespace fs = std::filesystem;

namespace {

constexpr std::size_t kKeepBackups = 5;

std::int64_t now() { return static_cast<std::int64_t>(std::time(nullptr)); }

std::string stamp() {
    const std::time_t t = std::time(nullptr);
    std::tm tm{};
#ifdef _WIN32
    localtime_s(&tm, &t);
#else
    localtime_r(&t, &tm);
#endif
    char b[32];
    std::strftime(b, sizeof(b), "%Y%m%d-%H%M%S", &tm);
    return b;
}

bool readAll(const fs::path& p, std::string& out) {
    std::ifstream f(p, std::ios::binary);
    if (!f) return false;
    out.assign(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
    return true;
}

// Written whole or not at all: a temporary file, then renamed over the old one.
bool writeAll(const fs::path& p, const std::string& bytes) {
    const fs::path tmp = p.string() + ".tmp";
    {
        std::ofstream f(tmp, std::ios::binary | std::ios::trunc);
        if (!f) return false;
        f.write(bytes.data(), static_cast<std::streamsize>(bytes.size()));
        if (!f) return false;
    }
    std::error_code ec;
    fs::rename(tmp, p, ec);
    if (ec) fs::remove(tmp, ec);
    return !ec;
}

std::string clean(std::string name) {
    for (char& c : name)
        if (static_cast<unsigned char>(c) < 0x20) c = ' ';
    while (!name.empty() && name.back() == ' ') name.pop_back();
    while (!name.empty() && name.front() == ' ') name.erase(name.begin());
    return name.substr(0, 40);
}

// Galaxy name hash (MR::getHashCode, low 16 bits) -> bit s: scenario s+1 is a Green Star.
std::mutex gGreenLock;
std::map<std::uint16_t, std::uint32_t> gGreen;

int greenOf(const GameFileInfo& f) {
    std::lock_guard<std::mutex> g(gGreenLock);
    int n = 0;
    for (const auto& [galaxy, mask] : f.starMasks)
        if (const auto it = gGreen.find(galaxy); it != gGreen.end()) n += std::popcount(mask & it->second);
    return n;
}

}  // namespace

fs::path savesFolder(const fs::path& exeDir) {
    if (const char* e = std::getenv("G2C_SAVES_DIR"); e && *e) return fs::path(e);
    return exeDir / "saves";
}

SaveProfiles::SaveProfiles(fs::path savesDir) : mSaves(std::move(savesDir)), mDir(mSaves / "profiles") {}

bool SaveProfiles::exists(const std::string& id) const {
    std::error_code ec;
    return !id.empty() && fs::is_regular_file(mDir / (id + ".ini"), ec);
}

bool SaveProfiles::get(const std::string& id, SaveProfile& p) const {
    if (!exists(id)) return false;
    p = SaveProfile{};
    p.id = id;
    std::ifstream in(mDir / (id + ".ini"));
    std::string line;
    while (std::getline(in, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        const std::size_t eq = line.find('=');
        if (eq == std::string::npos) continue;
        const std::string k = line.substr(0, eq), v = line.substr(eq + 1);
        if (k == "name") p.name = v;
        else if (k == "created") p.createdAt = std::atoll(v.c_str());
        else if (k == "last_played") p.lastPlayed = std::atoll(v.c_str());
        else if (k == "stars") p.stars = std::atoi(v.c_str());
        else if (k == "green_stars") p.greenStars = std::atoi(v.c_str());
        else if (k == "skip_prologue") p.skipPrologue = v == "1";
    }
    std::error_code ec;
    p.started = fs::is_regular_file(mDir / (id + ".bin"), ec);
    if (p.name.empty()) p.name = id;
    return true;
}

std::vector<SaveProfile> SaveProfiles::list() const {
    std::vector<SaveProfile> out;
    std::error_code ec;
    for (const fs::directory_entry& e : fs::directory_iterator(mDir, ec)) {
        if (e.path().extension() != ".ini") continue;
        SaveProfile p;
        if (get(e.path().stem().string(), p)) out.push_back(std::move(p));
    }
    std::sort(out.begin(), out.end(), [](const SaveProfile& a, const SaveProfile& b) {
        if (a.lastPlayed != b.lastPlayed) return a.lastPlayed > b.lastPlayed;
        if (a.createdAt != b.createdAt) return a.createdAt > b.createdAt;
        return a.id < b.id;
    });
    return out;
}

bool SaveProfiles::writeMeta(const SaveProfile& p) const {
    std::ostringstream o;
    o << "name=" << p.name << "\n"
      << "created=" << p.createdAt << "\n"
      << "last_played=" << p.lastPlayed << "\n"
      << "stars=" << p.stars << "\n"
      << "green_stars=" << p.greenStars << "\n"
      << "skip_prologue=" << (p.skipPrologue ? 1 : 0) << "\n";
    return writeAll(mDir / (p.id + ".ini"), o.str());
}

std::string SaveProfiles::newId() const {
    int most = 0;
    std::error_code ec;
    for (const fs::directory_entry& e : fs::directory_iterator(mDir, ec)) {
        const std::string n = e.path().stem().string();
        if (n.rfind("save-", 0) == 0) most = std::max(most, std::atoi(n.c_str() + 5));
    }
    char b[32];
    std::snprintf(b, sizeof b, "save-%04d", most + 1);
    return b;
}

std::string SaveProfiles::create(const std::string& name, bool skipPrologue, std::string& err, const std::string* gameData, const std::string& wantId) {
    std::error_code ec;
    fs::create_directories(mDir, ec);
    if (ec) {
        err = "cannot create " + mDir.string() + ": " + ec.message();
        return "";
    }
    SaveProfile p;
    p.id = wantId.empty() ? newId() : wantId;
    if (exists(p.id)) {
        err = "a profile " + p.id + " already exists";
        return "";
    }
    p.name = clean(name);
    if (p.name.empty()) p.name = "Save " + std::to_string(list().size() + 1);
    p.createdAt = now();
    p.skipPrologue = skipPrologue;
    if (gameData) {
        const GameFiles f = readGameFiles(*gameData);
        p.stars = f.file[0].stars, p.greenStars = greenOf(f.file[0]);
        if (!writeAll(mDir / (p.id + ".bin"), *gameData)) {
            err = "cannot write " + (mDir / (p.id + ".bin")).string();
            return "";
        }
    }
    if (!writeMeta(p)) {
        err = "cannot write " + (mDir / (p.id + ".ini")).string();
        return "";
    }
    return p.id;
}

std::string SaveProfiles::duplicate(const std::string& id, std::string& err) {
    SaveProfile p;
    if (!get(id, p)) {
        err = "no profile " + id;
        return "";
    }
    std::string bytes;
    const bool have = loadBin(id, bytes);
    const std::string copy = create(p.name + " (copy)", p.skipPrologue, err, have ? &bytes : nullptr);
    return copy;
}

bool SaveProfiles::rename(const std::string& id, const std::string& name) {
    SaveProfile p;
    if (!get(id, p) || clean(name).empty()) return false;
    p.name = clean(name);
    return writeMeta(p);
}

bool SaveProfiles::remove(const std::string& id, std::string& err) {
    if (!exists(id)) {
        err = "no profile " + id;
        return false;
    }
    const fs::path to = mSaves / "backups" / "deleted";
    std::error_code ec;
    fs::create_directories(to, ec);
    const std::string base = id + "-" + stamp();
    for (const char* ext : {".bin", ".ini"}) {
        const fs::path from = mDir / (id + ext);
        if (!fs::exists(from, ec)) continue;
        fs::rename(from, to / (base + ext), ec);
        if (ec) {
            err = "cannot move " + from.string() + ": " + ec.message();
            return false;
        }
    }
    return true;
}

std::vector<std::string> SaveProfiles::importGameData(const std::string& bytes, const std::string& prefix, std::string& err) {
    std::vector<std::string> ids;
    if (const std::string why = checkGameData(bytes); !why.empty()) {
        err = "not a Super Mario Galaxy 2 save (" + why + ")";
        return ids;
    }
    const GameFiles files = readGameFiles(bytes);
    for (int i = 1; i <= 3; i++) {
        if (!files.file[i - 1].exists) continue;
        const std::string one = gameDataWithOnlyFile(bytes, i);
        if (one.empty()) continue;
        const std::string id = create(prefix + " " + std::to_string(i), false, err, &one);
        if (!id.empty()) ids.push_back(id);
    }
    if (ids.empty() && err.empty()) err = "the save has no game files";
    return ids;
}

void SaveProfiles::migrateOnce(const fs::path& oldGameData, std::vector<std::string>& log) {
    std::error_code ec;
    if (fs::exists(mDir, ec)) return;
    fs::create_directories(mDir, ec);
    std::string bytes, err;
    if (oldGameData.empty() || !readAll(oldGameData, bytes)) {
        log.push_back("[profiles] save profiles start in " + mDir.string());
        return;
    }
    const std::vector<std::string> ids = importGameData(bytes, "Save", err);
    log.push_back(ids.empty() ? "[profiles] nothing to bring over from " + oldGameData.string() + (err.empty() ? "" : " (" + err + ")")
                              : "[profiles] " + std::to_string(ids.size()) + " profile(s) made from the files of " + oldGameData.string() + " (left in place)");
}

bool SaveProfiles::loadBin(const std::string& id, std::string& bytes) const { return !id.empty() && readAll(mDir / (id + ".bin"), bytes); }

std::string SaveProfiles::storeBin(const std::string& id, const std::string& bytes) {
    SaveProfile p;
    if (!get(id, p) || !checkGameData(bytes).empty()) return "";
    std::string old;
    if (loadBin(id, old) && old == bytes) return "";
    if (!writeAll(mDir / (id + ".bin"), bytes)) return "[profiles] could not write " + (mDir / (id + ".bin")).string();
    const GameFiles f = readGameFiles(bytes);
    p.stars = f.file[0].stars, p.greenStars = greenOf(f.file[0]);
    p.lastPlayed = now();
    if (p.started || f.file[0].exists) p.skipPrologue = false;  // only a new game starts on the Starship
    writeMeta(p);
    // the rolling backup
    const fs::path dir = mSaves / "backups" / id;
    std::error_code ec;
    fs::create_directories(dir, ec);
    fs::path dst = dir / (stamp() + ".bin");
    for (int k = 2; fs::exists(dst, ec); k++) dst = dir / (stamp() + "-" + std::to_string(k) + ".bin");
    writeAll(dst, bytes);
    std::vector<fs::path> have;
    for (const fs::directory_entry& e : fs::directory_iterator(dir, ec))
        if (e.path().extension() == ".bin") have.push_back(e.path());
    std::sort(have.begin(), have.end());
    for (std::size_t i = 0; i + kKeepBackups < have.size(); i++) fs::remove(have[i], ec);
    return "[profiles] saved " + p.name + " (" + std::to_string(p.stars) + " stars), backup " + dst.filename().string();
}

void SaveProfiles::touch(const std::string& id) {
    SaveProfile p;
    if (!get(id, p)) return;
    p.lastPlayed = now();
    writeMeta(p);
}

void SaveProfiles::loadGreenStars(const fs::path& gameFiles) {
    {
        std::lock_guard<std::mutex> g(gGreenLock);
        if (!gGreen.empty()) return;
    }
    constexpr std::uint32_t kScenarioNo = 3976770961u, kPowerStarType = 3473135793u;  // BCSV column name hashes
    std::map<std::uint16_t, std::uint32_t> table;
    std::error_code ec;
    for (const fs::directory_entry& e : fs::directory_iterator(gameFiles / "StageData", ec)) {
        const std::string stage = e.path().filename().string();
        DiscArchive arc;
        if (!e.is_directory() || !arc.load(e.path() / (stage + "Scenario.arc"))) continue;
        std::size_t size = 0;
        const std::uint8_t* b = arc.find("ScenarioData.bcsv", &size);
        if (!b) b = arc.find("scenariodata.bcsv", &size);
        if (!b || size < 16) continue;
        const std::size_t rows = rdBe32(b), fields = rdBe32(b + 4), data = rdBe32(b + 8), rowSize = rdBe32(b + 12);
        if (16 + fields * 12 > size || data + rows * rowSize > size) continue;
        std::size_t noOff = size, typeOff = size;
        std::uint32_t noMask = 0;
        int noShift = 0;
        for (std::size_t i = 0; i < fields; i++) {
            const std::uint8_t* f = b + 16 + i * 12;
            const std::size_t off = (static_cast<std::size_t>(f[8]) << 8) | f[9];
            if (rdBe32(f) == kScenarioNo) noOff = off, noMask = rdBe32(f + 4), noShift = f[10];
            if (rdBe32(f) == kPowerStarType) typeOff = off;
        }
        if (noOff + 4 > rowSize || typeOff + 4 > rowSize) continue;
        std::uint32_t mask = 0;
        const std::size_t strings = data + rows * rowSize;
        for (std::size_t r = 0; r < rows; r++) {
            const std::uint8_t* row = b + data + r * rowSize;
            const std::size_t name = strings + rdBe32(row + typeOff);
            const int no = static_cast<int>((rdBe32(row + noOff) & noMask) >> noShift);
            if (name + 6 <= size && std::memcmp(b + name, "Green", 6) == 0 && no >= 1 && no <= 32) mask |= 1u << (no - 1);
        }
        if (!mask) continue;
        std::uint32_t h = 0;  // MR::getHashCode
        for (const char c : stage) h = h * 31 + static_cast<std::uint32_t>(static_cast<signed char>(c));
        table[static_cast<std::uint16_t>(h)] = mask;
    }
    std::lock_guard<std::mutex> g(gGreenLock);
    gGreen = std::move(table);
}

std::string describeLastPlayed(std::int64_t t) {
    if (t <= 0) return "Never";
    const std::time_t tt = static_cast<std::time_t>(t), nowT = std::time(nullptr);
    std::tm a{}, b{};
#ifdef _WIN32
    localtime_s(&a, &tt);
    localtime_s(&b, &nowT);
#else
    localtime_r(&tt, &a);
    localtime_r(&nowT, &b);
#endif
    // days between the two dates (midnight to midnight)
    std::tm da = a, db = b;
    da.tm_hour = db.tm_hour = 12, da.tm_min = db.tm_min = da.tm_sec = db.tm_sec = 0;
    const long days = std::lround(std::difftime(std::mktime(&db), std::mktime(&da)) / 86400.0);
    char buf[64];
    if (days <= 0) std::strftime(buf, sizeof buf, "Today %H:%M", &a);
    else if (days == 1) std::strftime(buf, sizeof buf, "Yesterday %H:%M", &a);
    else if (days < 7) std::snprintf(buf, sizeof buf, "%ld days ago", days);
    else std::strftime(buf, sizeof buf, "%Y-%m-%d", &a);
    return buf;
}

}  // namespace g2c
