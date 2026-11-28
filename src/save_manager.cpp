#include "save_manager.hpp"

#include <algorithm>
#include <cstdlib>
#include <ctime>
#include <fstream>
#include <iterator>

namespace g2c {

namespace fs = std::filesystem;

namespace {

constexpr const char* kSaveRel = "title/00010000/53423445/data/GameData.bin";
constexpr std::uintmax_t kSaveSize = 12448;  // Super Mario Galaxy 2's GameData.bin
constexpr std::size_t kKeepBackups = 5;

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

// The profile's backups, oldest first (the names sort by time).
std::vector<fs::path> backupsOf(const fs::path& dir, const std::string& prefix) {
    std::vector<fs::path> out;
    std::error_code ec;
    for (const auto& e : fs::directory_iterator(dir, ec)) {
        const std::string n = e.path().filename().string();
        if (e.is_regular_file() && n.rfind(prefix, 0) == 0 && n.size() > 4 && n.substr(n.size() - 4) == ".bin") out.push_back(e.path());
    }
    std::sort(out.begin(), out.end());
    return out;
}

}  // namespace

const char* saveFileRelativePath() { return kSaveRel; }

std::string checkGameData(const std::string& b) {
    if (b.size() != kSaveSize) return std::to_string(b.size()) + " bytes, not " + std::to_string(kSaveSize);
    auto be32 = [&](std::size_t o) {
        return (static_cast<std::uint32_t>(static_cast<unsigned char>(b[o])) << 24) | (static_cast<std::uint32_t>(static_cast<unsigned char>(b[o + 1])) << 16) |
               (static_cast<std::uint32_t>(static_cast<unsigned char>(b[o + 2])) << 8) | static_cast<unsigned char>(b[o + 3]);
    };
    if (be32(4) != 3) return "header version " + std::to_string(be32(4)) + ", not 3";
    if (be32(12) != kSaveSize) return "header size field " + std::to_string(be32(12)) + ", not " + std::to_string(kSaveSize);
    std::uint32_t hi = 0, lo = 0;
    for (std::size_t i = 4; i + 1 < b.size(); i += 2) {
        const std::uint32_t w = (static_cast<std::uint32_t>(static_cast<unsigned char>(b[i])) << 8) | static_cast<unsigned char>(b[i + 1]);
        hi += w, lo += ~w & 0xFFFFu;
    }
    if (((hi & 0xFFFFu) << 16 | (lo & 0xFFFFu)) != be32(0)) return "checksum mismatch (damaged or edited file)";
    return "";
}

std::string backupNandSave(const fs::path& savesDir, const fs::path& nandRoot, const std::string& prefix, const std::string& what) {
    const fs::path backups = savesDir / "backups";
    const fs::path save = nandRoot / kSaveRel;
    std::string cur, newest, done;
    if (!readAll(save, cur)) return "";
    std::error_code ec;
    fs::create_directories(backups, ec);
    std::vector<fs::path> have = backupsOf(backups, prefix);
    if (have.empty() || !readAll(have.back(), newest) || newest != cur) {
        fs::path dst = backups / (prefix + stamp() + ".bin");
        for (int k = 2; fs::exists(dst); k++) dst = backups / (prefix + stamp() + "-" + std::to_string(k) + ".bin");
        std::ofstream f(dst, std::ios::binary);
        f.write(cur.data(), static_cast<std::streamsize>(cur.size()));
        done = f ? "[saves] backed up " + what + " to " + dst.filename().string() : "[saves] could not write the backup " + dst.string();
        f.close();
        have = backupsOf(backups, prefix);
    }
    while (have.size() > kKeepBackups) {
        fs::remove(have.front(), ec);  // only our own oldest backups
        have.erase(have.begin());
    }
    return done;
}

std::string backupSave(const fs::path& savesDir, int profile) {
    profile = std::clamp(profile, 1, 99);
    return backupNandSave(savesDir, savesDir / ("profile" + std::to_string(profile)), "profile" + std::to_string(profile) + "-GameData-",
                          "profile " + std::to_string(profile));
}

namespace {

struct Reader {
    const std::string& b;
    bool in(std::size_t o, std::size_t n) const { return o <= b.size() && n <= b.size() - o; }
    unsigned u8(std::size_t o) const { return in(o, 1) ? static_cast<unsigned char>(b[o]) : 0; }
    unsigned u16(std::size_t o) const { return u8(o) << 8 | u8(o + 1); }
    std::uint32_t u32(std::size_t o) const { return static_cast<std::uint32_t>(u16(o)) << 16 | u16(o + 2); }
};

// A BinaryDataContentHeader at o: attribute count, data size, then (name hash, offset) pairs.
// Returns its length; `offset` gets the offset of the attribute named `hash` (or -1).
std::size_t contentHeader(const Reader& r, std::size_t o, unsigned hash, int& offset, unsigned& dataSize) {
    const unsigned n = r.u16(o);
    dataSize = r.u16(o + 2);
    offset = -1;
    for (unsigned i = 0; i < n; i++)
        if (r.u16(o + 4 + i * 4) == hash) offset = static_cast<int>(r.u16(o + 6 + i * 4));
    return 4 + static_cast<std::size_t>(n) * 4;
}

// GALA: the galaxy count, a header for the galaxies' records and one for their scenarios' records,
// then each galaxy's record (its size, name hash, scenario count, ...) followed by its scenarios'.
void readStars(const Reader& r, std::size_t gala, std::size_t end, GameFileInfo& out) {
    constexpr unsigned kGalaxyName = 0x8208, kGalaxyDataSize = 0x0658, kScenarioCount = 0x6729, kScenarioFlags = 0x7579;
    std::size_t q = gala;
    const unsigned galaxies = r.u16(q);
    q += 2;
    int nameAt = -1, sizeAt = -1, countAt = -1, flagsAt = -1;
    unsigned galaxySize = 0, scenarioSize = 0;
    contentHeader(r, q, kGalaxyName, nameAt, galaxySize);
    contentHeader(r, q, kGalaxyDataSize, sizeAt, galaxySize);
    q += contentHeader(r, q, kScenarioCount, countAt, galaxySize);
    q += contentHeader(r, q, kScenarioFlags, flagsAt, scenarioSize);
    if (nameAt < 0 || sizeAt < 0 || countAt < 0 || flagsAt < 0 || !galaxySize || !scenarioSize) return;
    for (unsigned g = 0; g < galaxies && q < end; g++) {
        const unsigned size = r.u16(q + static_cast<std::size_t>(sizeAt)), scenarios = r.u8(q + static_cast<std::size_t>(countAt));
        std::uint32_t mask = 0;
        for (unsigned s = 0; s < scenarios && s < 32; s++)
            if (r.u8(q + galaxySize + s * scenarioSize + static_cast<std::size_t>(flagsAt)) & 1) mask |= 1u << s, out.stars++;
        if (mask) out.starMasks[static_cast<std::uint16_t>(r.u16(q + static_cast<std::size_t>(nameAt)))] = mask;
        if (size < galaxySize) break;
        q += size;
    }
}

// The table of parts: (name, offset) by index, from the header.
struct Part {
    std::string name;
    std::size_t off;
};
std::vector<Part> partsOf(const Reader& r) {
    std::vector<Part> out;
    const std::uint32_t parts = std::min<std::uint32_t>(r.u32(8), 16);
    for (std::uint32_t i = 0; i < parts; i++) {
        const std::size_t e = 16 + static_cast<std::size_t>(i) * 16;
        if (!r.in(e, 16)) break;
        out.push_back({r.b.substr(e, 12).c_str(), r.u32(e + 12)});
    }
    return out;
}

void writeChecksum(std::string& b) {
    std::uint32_t hi = 0, lo = 0;
    for (std::size_t i = 4; i + 1 < b.size(); i += 2) {
        const std::uint32_t w = (static_cast<std::uint32_t>(static_cast<unsigned char>(b[i])) << 8) | static_cast<unsigned char>(b[i + 1]);
        hi += w, lo += ~w & 0xFFFFu;
    }
    const std::uint32_t sum = (hi & 0xFFFFu) << 16 | (lo & 0xFFFFu);
    for (int k = 0; k < 4; k++) b[static_cast<std::size_t>(k)] = static_cast<char>(sum >> (24 - 8 * k));
}

}  // namespace

GameFiles readGameFiles(const std::string& bytes) {
    GameFiles out;
    if (!checkGameData(bytes).empty()) return out;
    const Reader r{bytes};
    const std::uint32_t parts = std::min<std::uint32_t>(r.u32(8), 16);
    for (std::uint32_t i = 0; i < parts; i++) {
        const std::size_t e = 16 + static_cast<std::size_t>(i) * 16;
        const std::string name = bytes.substr(e, 12).c_str();
        const std::size_t off = r.u32(e + 12);
        if (name.size() != 5 && name.size() != 7) continue;
        const int n = name.back() - '1';
        if (n < 0 || n > 2) continue;
        const bool user = name.rfind("user", 0) == 0, config = name.rfind("config", 0) == 0;
        if (!user && !config) continue;
        const unsigned chunks = r.u8(off + 1);
        std::size_t p = off + 4;
        for (unsigned k = 0; k < chunks && r.in(p, 12); k++) {
            const std::string magic = bytes.substr(p, 4);
            const std::uint32_t size = r.u32(p + 8);
            if (size < 12 || !r.in(p, size)) break;
            if (config && magic == "CONF") out.file[n].exists = r.u8(p + 12) != 0;
            if (user && magic == "GALA") readStars(r, p + 12, p + size, out.file[n]);
            p += size;
        }
    }
    for (GameFileInfo& f : out.file)
        if (!f.exists) f = GameFileInfo{};
    return out;
}

std::string gameDataWithOnlyFile(const std::string& bytes, int file) {
    if (file < 1 || file > 3 || !checkGameData(bytes).empty()) return "";
    std::string out = bytes;
    const Reader r{bytes};
    const std::vector<Part> parts = partsOf(r);
    // each file's two parts (user<N>, config<N>) sit together; file 1's place takes file N's bytes
    auto span = [&](const std::string& name, std::size_t& off, std::size_t& len) {
        for (std::size_t i = 0; i < parts.size(); i++) {
            if (parts[i].name != name) continue;
            off = parts[i].off;
            len = (i + 1 < parts.size() ? parts[i + 1].off : bytes.size()) - off;
            return off < bytes.size() && len <= bytes.size() - off;
        }
        return false;
    };
    const std::string n = std::to_string(file);
    std::size_t u1 = 0, u1n = 0, c1 = 0, c1n = 0, un = 0, unn = 0, cn = 0, cnn = 0;
    if (!span("user1", u1, u1n) || !span("config1", c1, c1n) || !span("user" + n, un, unn) || !span("config" + n, cn, cnn) || u1n != unn || c1n != cnn) return "";
    out.replace(u1, u1n, bytes, un, unn);
    out.replace(c1, c1n, bytes, cn, cnn);
    // files 2 and 3: not created (ConfigDataCreateChunk's byte)
    for (const char* other : {"config2", "config3"}) {
        std::size_t off = 0, len = 0;
        if (!span(other, off, len)) continue;
        const Reader o{out};
        const unsigned chunks = o.u8(off + 1);
        std::size_t p = off + 4;
        for (unsigned k = 0; k < chunks && p + 12 < off + len; k++) {
            const std::uint32_t size = o.u32(p + 8);
            if (out.compare(p, 4, "CONF") == 0) out[p + 12] = 0;
            if (size < 12) break;
            p += size;
        }
    }
    writeChecksum(out);
    return checkGameData(out).empty() ? out : "";
}

GameFiles readGameFilesIn(const fs::path& nandRoot) {
    std::string bytes;
    return readAll(nandRoot / kSaveRel, bytes) ? readGameFiles(bytes) : GameFiles{};
}

int bestGameFile(const GameFiles& files) {
    int best = 0;
    for (int i = 0; i < 3; i++)
        if (files.file[i].exists && (!best || files.file[i].stars > files.file[best - 1].stars)) best = i + 1;
    return best;
}

fs::path legacyNandRoot() {
    if (const char* appdata = std::getenv("APPDATA")) return fs::path(appdata) / "Galaxy2Coop" / "nand";
    if (const char* home = std::getenv("HOME")) return fs::path(home) / ".local" / "share" / "Galaxy2Coop" / "nand";
    return {};
}

SaveSetup prepareSaves(const fs::path& savesDir, int profile, const fs::path& legacyNand) {
    SaveSetup r;
    std::error_code ec;
    profile = std::clamp(profile, 1, 99);
    const fs::path profileDir = savesDir / ("profile" + std::to_string(profile));
    const fs::path backups = savesDir / "backups";
    fs::create_directories(backups, ec);
    if (ec) {
        // Not writable next to the executable (an install under Program Files, say): keep the
        // earlier per-user location, without profiles or backups.
        r.log.push_back("[saves] cannot create " + backups.string() + " (" + ec.message() + "): saving in " + legacyNand.string());
        r.nandRoot = legacyNand;
        return r;
    }

    // First use: profile 1 starts as a copy of the earlier save location.
    if (profile == 1 && !fs::exists(profileDir) && !legacyNand.empty() && fs::exists(legacyNand / kSaveRel)) {
        fs::copy(legacyNand, profileDir, fs::copy_options::recursive, ec);
        r.log.push_back(ec ? "[saves] could not copy the earlier saves from " + legacyNand.string() + ": " + ec.message()
                           : "[saves] profile 1 starts from the earlier saves in " + legacyNand.string() + " (left in place)");
        ec.clear();
    }
    fs::create_directories(profileDir, ec);
    ec.clear();
    r.nandRoot = profileDir;
    const fs::path save = profileDir / kSaveRel;

    // Backup of the save as it is now, unless the newest backup already holds it.
    if (std::string done = backupSave(savesDir, profile); !done.empty()) r.log.push_back(done);

    // A GameData.bin dropped into saves/ (from Dolphin or a Wii) replaces the profile's save, if
    // it is a valid save. A file that isn't is renamed so it doesn't block the next start.
    const fs::path dropped = savesDir / "GameData.bin";
    std::string droppedBytes;
    if (fs::is_regular_file(dropped) && readAll(dropped, droppedBytes)) {
        if (const std::string why = checkGameData(droppedBytes); !why.empty()) {
            fs::path bad = savesDir / ("GameData.bin.rejected-" + stamp());
            fs::rename(dropped, bad, ec);
            r.log.push_back("[saves] " + dropped.string() + " is not a valid Super Mario Galaxy 2 save (" + why + "): not imported" +
                            (ec ? std::string() : ", renamed to " + bad.filename().string()));
        } else {
            fs::create_directories(save.parent_path(), ec);
            fs::copy_file(dropped, save, fs::copy_options::overwrite_existing, ec);
            if (ec) {
                r.log.push_back("[saves] could not import " + dropped.string() + ": " + ec.message());
            } else {
                fs::path done = savesDir / ("GameData.bin.imported-" + stamp());
                for (int k = 2; fs::exists(done); k++) done = savesDir / ("GameData.bin.imported-" + stamp() + "-" + std::to_string(k));
                fs::rename(dropped, done, ec);
                r.log.push_back("[saves] imported " + dropped.filename().string() + " into profile " + std::to_string(profile) + " (the file is now " +
                                done.filename().string() + ")");
            }
        }
    }
    return r;
}

}  // namespace g2c
