// Mods: one folder per mod in the mods folder, turned on and off and ordered in the launcher's
// Settings > Mods (mods.hpp, MODDING.md).

#include "mods.hpp"

#include "characters.hpp"

#include <algorithm>
#include <array>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <fstream>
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

// character.ini: key=value lines ('#' or ';' starts a comment)
std::vector<std::pair<std::string, std::string>> readIni(const fs::path& p) {
    std::vector<std::pair<std::string, std::string>> out;
    std::ifstream in(p);
    std::string line;
    while (std::getline(in, line)) {
        line = trim(line);
        if (line.empty() || line[0] == '#' || line[0] == ';') continue;
        const std::size_t eq = line.find('=');
        if (eq != std::string::npos) out.emplace_back(lower(trim(line.substr(0, eq))), trim(line.substr(eq + 1)));
    }
    return out;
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
    }
    std::error_code ec;
    if (s.model.empty() || !fs::is_regular_file(m.dir / "ObjectData" / (s.model + ".arc"), ec)) {
        std::fprintf(stderr, "[mods] %s: character.ini needs model=<name> with ObjectData/<name>.arc in the mod's folder\n", m.name.c_str());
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
            for (const auto& [k, v] : readIni(m.dir / "character.ini"))
                if (k == "name" && !v.empty()) m.character = v;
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
    int used = 0;
    for (const ModFolder& m : mods) {
        if (!m.on) continue;
        roots.push_back(m.dir);
        if (m.character.empty()) continue;
        if (used == kCustomCharacters) {
            std::fprintf(stderr, "[mods] %s: only %d mod characters can be on at once\n", m.name.c_str(), kCustomCharacters);
            continue;
        }
        if (loadCharacter(slots()[used], m)) std::printf("[mods] character %s (Custom %d) from %s\n", slots()[used].name.c_str(), used + 1, m.name.c_str()), used++;
    }
    return roots;
}

std::string modNames(const std::vector<fs::path>& roots) {
    std::string out;
    for (const fs::path& r : roots)
        if (r.parent_path().filename() == "mods") out += (out.empty() ? "" : "|") + r.filename().string();
    return out;
}

}  // namespace g2c
