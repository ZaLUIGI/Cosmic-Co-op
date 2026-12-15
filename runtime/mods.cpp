// Mods: one folder per mod in the mods folder, turned on and off and ordered in the launcher's
// Settings > Mods (mods.hpp, MODDING.md).

#include "mods.hpp"

#include "characters.hpp"
#include "../src/disc_archive.hpp"

#include <algorithm>
#include <array>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <map>
#include <mutex>
#include <set>

namespace g2c {

namespace fs = std::filesystem;

namespace {

std::string lower(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

std::vector<std::string> split(const std::string& list) {
    std::vector<std::string> out;
    for (std::size_t i = 0; i <= list.size();) {
        std::size_t j = list.find('|', i);
        if (j == std::string::npos) j = list.size();
        if (j > i) out.push_back(list.substr(i, j - i));
        i = j + 1;
    }
    return out;
}

std::string trim(const std::string& s) {
    const std::size_t a = s.find_first_not_of(" \t\r\n"), b = s.find_last_not_of(" \t\r\n");
    return a == std::string::npos ? std::string() : s.substr(a, b - a + 1);
}

// character.ini: key=value lines. '#' or ';' starts a comment, at the start of a line or after a
// value and a space (model=Steve ; the model): without the second, a line copied from the guide with
// its comment gave a model name with the comment in it, and the character was never offered. A file
// saved by Notepad as "UTF-8 with BOM" starts with three bytes that aren't part of the first key.
std::vector<std::pair<std::string, std::string>> readIni(const fs::path& p) {
    std::vector<std::pair<std::string, std::string>> out;
    std::ifstream in(p);
    std::string line;
    bool first = true;
    while (std::getline(in, line)) {
        if (first && line.compare(0, 3, "\xEF\xBB\xBF") == 0) line.erase(0, 3);
        first = false;
        line = trim(line);
        if (line.empty() || line[0] == '#' || line[0] == ';') continue;
        for (std::size_t i = 1; i < line.size(); i++)
            if ((line[i] == ';' || line[i] == '#') && (line[i - 1] == ' ' || line[i - 1] == '\t')) {
                line.erase(i);
                break;
            }
        const std::size_t eq = line.find('=');
        if (eq != std::string::npos) out.emplace_back(lower(trim(line.substr(0, eq))), trim(line.substr(eq + 1)));
    }
    return out;
}

// What loading the mods found (modNotes): said on the console and kept for the game's log.
std::vector<std::string>& notes() {
    static std::vector<std::string> n;
    return n;
}
void note(const std::string& line) {
    std::fprintf(stderr, "%s\n", line.c_str());
    notes().push_back(line);
}

// The Custom slots: their info (strings kept here) and the mod folder each came from.
struct Slot {
    CharacterInfo info;
    std::string name, model;
    fs::path dir;
};
std::array<Slot, kCustomCharacters>& slots() {
    static std::array<Slot, kCustomCharacters> s = [] {
        std::array<Slot, kCustomCharacters> a;
        for (int i = 0; i < kCustomCharacters; i++) a[i].info = kCharacters[kFirstCustomCharacter + i];
        return a;
    }();
    return s;
}

// Fills a Custom slot from a mod's character.ini; false (and the reason on stderr) when it can't.
bool loadCharacter(Slot& s, const ModFolder& m) {
    CharacterInfo ch{};
    s.name = m.name, s.model.clear();
    ch.fromMods = true;
    auto num = [](const std::string& v, float lo, float hi) { return std::clamp(static_cast<float>(std::atof(v.c_str())), lo, hi); };
    for (const auto& [k, v] : readIni(m.dir / "character.ini")) {
        if (k == "name" && !v.empty()) s.name = v.substr(0, 23);
        else if (k == "model") s.model = v;
        else if (k == "base") ch.luigiBase = lower(v) == "luigi";
        else if (k == "size") ch.costumeSize = num(v, 0.1f, 5);
        else if (k == "height") ch.height = num(v, 0.3f, 3);
        else if (k == "speed") ch.run = num(v, 0.5f, 2);
        else if (k == "jump") ch.jumpSpeed = num(v, 0.5f, 2);
        else if (k == "turn") ch.turn = num(v, 0.5f, 2);
        else if (k == "voice_pitch") ch.voicePitch = num(v, 0.5f, 2);
        else note("[mods] " + m.name + ": character.ini: \"" + k + "\" isn't a setting (name, model, base, size, height, speed, jump, turn, voice_pitch); line ignored");
    }
    std::error_code ec;
    if (s.model.empty() || !fs::is_regular_file(m.dir / "ObjectData" / (s.model + ".arc"), ec)) {
        note("[mods] " + m.name + ": not offered as a character: " +
             (s.model.empty() ? "character.ini has no model=<name> line" : "ObjectData/" + s.model + ".arc isn't in the mod's folder (model=" + s.model + " in character.ini)"));
        return false;
    }
    if (const std::string bad = costumeArchiveProblem(m.dir / "ObjectData" / (s.model + ".arc"), s.model); !bad.empty()) {
        note("[mods] " + m.name + ": not offered as a character: ObjectData/" + s.model + ".arc " + bad);
        return false;
    }
    ch.name = s.name.c_str();
    ch.costume = s.model.c_str();
    s.info = ch;
    s.dir = m.dir;
    return true;
}

}  // namespace

const CharacterInfo& customCharacter(int c) {
    return slots()[std::clamp(c - kFirstCustomCharacter, 0, kCustomCharacters - 1)].info;
}

fs::path customCharacterFolder(int c) {
    return isCustomCharacter(c) ? slots()[c - kFirstCustomCharacter].dir : fs::path();
}

std::vector<ModFolder> listMods(const fs::path& mods, const fs::path& discFiles, const std::string& order, const std::string& off) {
    static const std::set<std::string> kOwn = {"icons", "voices", "textures", "textures_dump"};
    std::vector<ModFolder> found;
    std::error_code ec;
    for (const auto& e : fs::directory_iterator(mods, ec)) {
        if (!e.is_directory(ec)) continue;
        const std::string name = e.path().filename().string();
        if (name.empty() || name[0] == '.' || kOwn.count(lower(name)) || (!discFiles.empty() && fs::is_directory(discFiles / name, ec))) continue;
        ModFolder m;
        m.name = name, m.dir = e.path();
        if (fs::is_regular_file(m.dir / "character.ini", ec)) {
            m.character = name;
            std::string model;
            for (const auto& [k, v] : readIni(m.dir / "character.ini")) {
                if (k == "name" && !v.empty()) m.character = v;
                if (k == "model") model = v;
            }
            const fs::path arc = m.dir / "ObjectData" / (model + ".arc");
            if (model.empty()) m.problem = "character.ini has no model=<name> line";
            else if (!fs::is_regular_file(arc, ec)) m.problem = "ObjectData/" + model + ".arc isn't in the mod's folder";
            else if (const std::string bad = costumeArchiveProblem(arc, model); !bad.empty()) m.problem = "ObjectData/" + model + ".arc " + bad;
        }
        // Nothing in it the game looks for (a zip unpacked one folder too deep, or a "files" folder
        // around the game's): the mod would do nothing, without a word.
        if (!discFiles.empty() && m.character.empty()) {
            bool any = false;
            std::string has;
            for (const auto& c : fs::directory_iterator(m.dir, ec)) {
                const std::string n = c.path().filename().string();
                any = any || kOwn.count(lower(n)) || fs::exists(discFiles / n, ec);
                if (has.size() < 80) has += (has.empty() ? "" : ", ") + n;
            }
            if (!any) m.unused = has.empty() ? "it is empty" : "it holds " + has;
        }
        found.push_back(std::move(m));
    }
    std::sort(found.begin(), found.end(), [](const ModFolder& a, const ModFolder& b) { return lower(a.name) < lower(b.name); });
    std::vector<ModFolder> out;
    for (const std::string& n : split(order))
        for (ModFolder& m : found)
            if (!m.name.empty() && m.name == n) out.push_back(std::move(m)), m.name.clear();
    for (ModFolder& m : found)
        if (!m.name.empty()) out.push_back(std::move(m));
    const std::vector<std::string> offs = split(off);
    for (ModFolder& m : out) m.on = std::find(offs.begin(), offs.end(), m.name) == offs.end();
    return out;
}

std::vector<fs::path> modRoots(const std::vector<ModFolder>& mods) {
    std::vector<fs::path> roots;
    for (int i = 0; i < kCustomCharacters; i++) slots()[i] = Slot{}, slots()[i].info = kCharacters[kFirstCustomCharacter + i];
    notes().clear();
    int used = 0;
    for (const ModFolder& m : mods) {
        note("[mods] " + m.name + ": " + (m.on ? "on" : "off"));
        if (!m.unused.empty())
            note("[mods] " + m.name + ": nothing in this folder is used (" + m.unused + "). The game looks straight inside it for ObjectData/, LayoutData/ and the game's other folders, "
                 "icons/, voices/, textures/ and character.ini");
        if (!m.on) continue;
        roots.push_back(m.dir);
        if (m.character.empty()) continue;
        if (used == kCustomCharacters) {
            note("[mods] " + m.name + ": only " + std::to_string(kCustomCharacters) + " mod characters can be on at once");
            continue;
        }
        if (loadCharacter(slots()[used], m)) note("[mods] character " + slots()[used].name + " (Custom " + std::to_string(used + 1) + ") from " + m.name), used++;
    }
    return roots;
}

std::string costumeArchiveProblem(const fs::path& arc, const std::string& model) {
    std::error_code ec;
    const auto size = fs::file_size(arc, ec);
    if (ec) return "can't be read";
    const auto time = fs::last_write_time(arc, ec).time_since_epoch().count();
    static std::mutex lock;
    static std::map<std::string, std::pair<std::pair<std::uintmax_t, long long>, std::string>> known;
    const std::string key = lower(arc.string()) + "|" + lower(model);
    {
        std::lock_guard<std::mutex> g(lock);
        if (auto it = known.find(key); it != known.end() && it->second.first == std::make_pair(size, static_cast<long long>(time))) return it->second.second;
    }
    std::string problem;
    DiscArchive a;
    if (!a.load(arc)) {
        problem = "isn't an archive the game can read (a RARC .arc, packed with Yaz0 or not)";
    } else {
        // the models in it (any folder), and the one the game looks for
        std::vector<std::string> models;
        const std::string want = lower(model);
        bool found = false;
        for (const auto& [path, e] : a.files) {
            const std::size_t slash = path.rfind('/');
            const std::string name = path.substr(slash == std::string::npos ? 0 : slash + 1);
            const std::string ext = name.size() > 4 ? lower(name.substr(name.size() - 4)) : "";
            if (ext != ".bdl" && ext != ".bmd") continue;
            models.push_back(name);
            if (lower(name.substr(0, name.size() - 4)) != want) continue;
            found = true;
            if (e.size < 0x20 || std::memcmp(a.data.data() + e.off, "J3D2", 4) != 0) problem = "holds " + name + ", but it isn't a J3D model (J3D2bdl4 / J3D2bmd3)";
        }
        if (models.empty()) {
            problem = "holds no model (no .bdl or .bmd file)";
        } else if (!found) {
            std::string list;
            for (const std::string& n : models) list += (list.empty() ? "" : ", ") + n;
            problem = "holds the model " + list + ", but the game only uses one named like the archive: " + model + ".bdl or " + model +
                      ".bmd (rename the model inside, or rebuild the archive with that name)";
        }
    }
    std::lock_guard<std::mutex> g(lock);
    known[key] = {{size, static_cast<long long>(time)}, problem};
    return problem;
}

std::vector<std::string> modNotes() { return notes(); }

std::string modNames(const std::vector<fs::path>& roots) {
    std::string out;
    for (const fs::path& r : roots)
        if (r.parent_path().filename() == "mods") out += (out.empty() ? "" : "|") + r.filename().string();
    return out;
}

}  // namespace g2c
