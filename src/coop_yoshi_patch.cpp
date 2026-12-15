#include "coop_yoshi_patch.hpp"

#include "characters.hpp"
#include "coop_net.hpp"
#include "disc_archive.hpp"
#include "mods.hpp"
#include "gx/texture.hpp"
#include "recolor.hpp"
#include "sha1.hpp"

#include <algorithm>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <map>
#include <set>
#include <vector>

namespace g2c {

namespace fs = std::filesystem;

namespace {

constexpr const char* kStampVersion = "coop-models-16";
constexpr int kColours = static_cast<int>(std::size(kYoshiColours));

std::uint32_t be32(const Bytes& d, std::size_t o) { return o + 4 <= d.size() ? rdBe32(&d[o]) : 0; }
std::uint16_t be16(const Bytes& d, std::size_t o) { return o + 2 <= d.size() ? rdBe16(&d[o]) : 0; }
void put32(Bytes& d, std::size_t o, std::uint32_t v) {
    for (int i = 0; i < 4; i++) d[o + i] = static_cast<std::uint8_t>(v >> (24 - 8 * i));
}
void put16(Bytes& d, std::size_t o, std::uint16_t v) { d[o] = static_cast<std::uint8_t>(v >> 8), d[o + 1] = static_cast<std::uint8_t>(v); }

// The name hash of JUTNameTab and of RARC entries.
std::uint16_t nameHash(const std::string& s) {
    std::uint16_t h = 0;
    for (unsigned char c : s) h = static_cast<std::uint16_t>(h * 3 + c);
    return h;
}

std::string cstr(const Bytes& d, std::size_t at) {
    return at < d.size() ? std::string(reinterpret_cast<const char*>(&d[at]), strnlen(reinterpret_cast<const char*>(&d[at]), d.size() - at)) : std::string();
}

// A J3D model's TEX1 section, or 0.
std::size_t tex1Of(const Bytes& bdl) {
    if (bdl.size() < 0x20 || std::memcmp(bdl.data(), "J3D2bdl4", 8) != 0) return 0;
    std::size_t p = 0x20;
    for (std::uint32_t s = 0, n = be32(bdl, 0x0C); s < n && p + 8 <= bdl.size(); s++) {
        const std::uint32_t size = be32(bdl, p + 4);
        if (size < 8 || p + size > bdl.size()) return 0;
        if (std::memcmp(&bdl[p], "TEX1", 4) == 0) return p;
        p += size;
    }
    return 0;
}

// The water cannon's bubble (WaterBullet.bdl) in a character's colour: its look is a grey
// environment texture times the materials' TEV colours (MAT3 table 17, s16 RGBA): the white and grey
// ones are taken toward the colour, the one below zero (the water's blue cast, subtracted) toward it
// too. False if the model isn't the expected J3D file.
// A colour channel tinted: a value below zero (subtracted: the water's blue cast) becomes a cast
// toward the colour, others are taken toward it.
int tintChannel(int v, unsigned char c, bool cast) { return cast ? static_cast<int>((c - 255) * 0.45f) : static_cast<int>(v * (0.3f + 0.7f * c / 255.0f)); }

// The model's material display lists (MDL3: what the game draws with; MAT3 only describes them):
// each TEV colour register load (BP 0xE0..0xE7: red and alpha, then blue and green, 11-bit signed)
// tinted. Returns how many were.
int tintBubbleLists(Bytes& bdl, std::size_t p, std::uint32_t size, const unsigned char rgb[3]) {
    const std::uint16_t n = be16(bdl, p + 8);
    const std::uint32_t table = be32(bdl, p + 0x0C);
    int done = 0;
    for (std::uint16_t i = 0; i < n; i++) {
        const std::size_t entry = p + table + i * 8u;
        if (entry + 8 > p + size) break;
        std::size_t at = entry + be32(bdl, entry);
        const std::size_t end = std::min<std::size_t>(at + be32(bdl, entry + 4), p + size);
        // the colour register pair being written (RA first, then BG): whether it is a cast
        bool cast = false;
        while (at < end) {
            const std::uint8_t cmd = bdl[at];
            if (cmd == 0x61 && at + 5 <= end) {  // BP: register, 24-bit value
                const std::uint8_t reg = bdl[at + 1];
                std::uint32_t v = static_cast<std::uint32_t>(bdl[at + 2]) << 16 | static_cast<std::uint32_t>(bdl[at + 3]) << 8 | bdl[at + 4];
                if (reg >= 0xE0 && reg <= 0xE7 && !(v & 0x800000u)) {  // a colour register (not a konst one)
                    auto s11 = [](std::uint32_t x) { x &= 0x7FF; return static_cast<int>(x & 0x400 ? x - 0x800 : x); };
                    auto u11 = [](int x) { return static_cast<std::uint32_t>(std::clamp(x, -1024, 1023)) & 0x7FF; };
                    int lo = s11(v), hi = s11(v >> 12);
                    if (!(reg & 1)) {  // red (low) and alpha: red's sign says whether this register is a cast
                        cast = lo < 0;
                        lo = tintChannel(lo, rgb[0], cast);
                    } else {  // blue (low) and green (high)
                        lo = tintChannel(lo, rgb[2], cast || lo < 0);
                        hi = tintChannel(hi, rgb[1], cast || hi < 0);
                    }
                    v = (v & 0xFF800000u) | u11(hi) << 12 | u11(lo);
                    bdl[at + 2] = static_cast<std::uint8_t>(v >> 16), bdl[at + 3] = static_cast<std::uint8_t>(v >> 8), bdl[at + 4] = static_cast<std::uint8_t>(v);
                    done++;
                }
                at += 5;
            } else if (cmd == 0x10 && at + 5 <= end) {  // XF: count-1, address, values
                at += 5 + (static_cast<std::size_t>(be16(bdl, at + 1)) + 1) * 4;
            } else if (cmd == 0x08 && at + 6 <= end) {  // CP
                at += 6;
            } else if (cmd == 0x20 || cmd == 0x28 || cmd == 0x30 || cmd == 0x38) {  // indexed XF loads
                at += 5;
            } else if (cmd == 0x00) {
                at += 1;
            } else {
                break;
            }
        }
    }
    return done;
}

bool tintBubble(Bytes& bdl, const unsigned char rgb[3]) {
    if (bdl.size() < 0x20 || std::memcmp(bdl.data(), "J3D2bdl4", 8) != 0) return false;
    {
        std::size_t q = 0x20;
        int lists = 0;
        for (std::uint32_t s = 0, n = be32(bdl, 0x0C); s < n && q + 8 <= bdl.size(); s++) {
            const std::uint32_t size = be32(bdl, q + 4);
            if (size < 8 || q + size > bdl.size()) return false;
            if (std::memcmp(&bdl[q], "MDL3", 4) == 0 && size >= 0x24) lists = tintBubbleLists(bdl, q, size, rgb);
            q += size;
        }
        if (!lists) return false;
    }
    std::size_t p = 0x20;
    for (std::uint32_t s = 0, n = be32(bdl, 0x0C); s < n && p + 8 <= bdl.size(); s++) {
        const std::uint32_t size = be32(bdl, p + 4);
        if (size < 8 || p + size > bdl.size()) return false;
        if (std::memcmp(&bdl[p], "MAT3", 4) == 0) {
            if (size < 0x0C + 4 * 30) return false;
            std::uint32_t offs[30];
            for (int k = 0; k < 30; k++) offs[k] = be32(bdl, p + 0x0C + 4 * k);
            if (!offs[17]) return false;
            std::uint32_t end = size;
            for (std::uint32_t o : offs)
                if (o > offs[17] && o < end) end = o;
            for (std::uint32_t at = offs[17]; at + 8 <= end; at += 8) {
                std::int16_t v[3];
                for (int c = 0; c < 3; c++) v[c] = static_cast<std::int16_t>(be16(bdl, p + at + 2 * c));
                const bool bias = v[0] < 0 || v[1] < 0 || v[2] < 0;
                for (int c = 0; c < 3; c++) {
                    const float k = rgb[c] / 255.0f;
                    const float out = bias ? (rgb[c] - 255) * 0.45f : v[c] * (0.3f + 0.7f * k);
                    put16(bdl, p + at + 2 * c, static_cast<std::uint16_t>(static_cast<std::int16_t>(out)));
                }
            }
            return true;
        }
        p += size;
    }
    return false;
}

// Yoshi's model in colour k: his green textures (the ones character_looks.cpp paints) repainted,
// and renamed so that the player's own Yoshi colour passes them by. False if the model isn't the
// expected J3D file.
bool paintModel(Bytes& bdl, int k) {
    const std::size_t p = tex1Of(bdl);
    if (!p) return false;
    static const char* const kNames[] = {"YoshiGreen", "YoshiHand", "YoshiEtc", "YoshiShoes", "YoshiWhite", "YoshiEgg"};
    const std::size_t headers = p + be32(bdl, p + 0x0C), names = p + be32(bdl, p + 0x10);
    const std::uint16_t count = be16(bdl, p + 8), named = be16(bdl, names);
    std::set<std::size_t> painted, renamed;
    for (std::uint16_t i = 0; i < count && i < named; i++) {
        const std::size_t entry = names + 4 + i * 4u, at = names + be16(bdl, entry + 2);
        if (at >= bdl.size()) return false;
        const std::string name = cstr(bdl, at);
        bool yoshi = false;
        for (const char* y : kNames) yoshi |= name == y || (renamed.count(at) && name.size() > 1 && name.substr(1) == std::string(y).substr(1));
        if (!yoshi) continue;
        const std::size_t hdr = headers + i * 0x20u;
        if (hdr + 0x20 > bdl.size()) return false;
        const std::uint32_t w = be16(bdl, hdr + 2), h = be16(bdl, hdr + 4);
        const std::size_t image = hdr + be32(bdl, hdr + 0x1C);
        if (k > 0 && bdl[hdr] == 14 && w && h && image + std::size_t(w) * h / 2 <= bdl.size() && painted.insert(image).second)  // CMPR: 4 bits a pixel
            cmprRepaint(&bdl[image], w, h, [k](u32, u32, u32 px) { return yoshiPaint(px, k); });
        if (renamed.insert(at).second) bdl[at] = static_cast<std::uint8_t>(std::tolower(bdl[at]));
    }
    // every entry's hash from its (possibly renamed) name
    for (std::uint16_t i = 0; i < named; i++) {
        const std::size_t entry = names + 4 + i * 4u, at = names + be16(bdl, entry + 2);
        if (at < bdl.size()) put16(bdl, entry, nameHash(cstr(bdl, at)));
    }
    return !renamed.empty();
}

// A RARC archive holding these files at its root (with the usual "." and ".." entries).
struct ArcFile {
    std::string name;
    Bytes data;
    std::uint8_t attr = 0x11;  // a file, loaded to main memory
};
Bytes filesArchive(const std::string& root, const std::vector<ArcFile>& files) {
    auto pad = [](std::size_t v) { return (v + 0x1F) & ~std::size_t(0x1F); };
    const std::size_t count = files.size() + 2;
    std::string strings = std::string(".\0..\0", 5) + root;
    strings += '\0';
    std::vector<std::uint16_t> nameAt;
    for (const ArcFile& f : files) {
        nameAt.push_back(static_cast<std::uint16_t>(strings.size()));
        strings += f.name;
        strings += '\0';
    }
    std::vector<std::size_t> dataOff;
    std::size_t dataLen = 0;
    for (const ArcFile& f : files) dataOff.push_back(dataLen), dataLen += pad(f.data.size());
    const std::size_t nodes = 0x40, entries = 0x60, strAt = entries + pad(count * 20), strSize = pad(strings.size()), dataAt = strAt + strSize;
    Bytes a(dataAt + dataLen, 0);
    std::memcpy(a.data(), "RARC", 4);
    put32(a, 0x04, static_cast<std::uint32_t>(a.size()));
    put32(a, 0x08, 0x20);
    put32(a, 0x0C, static_cast<std::uint32_t>(dataAt - 0x20));
    put32(a, 0x10, static_cast<std::uint32_t>(dataLen));
    put32(a, 0x14, static_cast<std::uint32_t>(dataLen));
    // info block
    put32(a, 0x20, 1), put32(a, 0x24, static_cast<std::uint32_t>(nodes - 0x20));
    put32(a, 0x28, static_cast<std::uint32_t>(count)), put32(a, 0x2C, static_cast<std::uint32_t>(entries - 0x20));
    put32(a, 0x30, static_cast<std::uint32_t>(strSize)), put32(a, 0x34, static_cast<std::uint32_t>(strAt - 0x20));
    put16(a, 0x38, static_cast<std::uint16_t>(count)), a[0x3A] = 1;  // ids are entry indices
    // the root folder
    std::memcpy(&a[nodes], "ROOT", 4);
    put32(a, nodes + 4, 5), put16(a, nodes + 8, nameHash(root)), put16(a, nodes + 10, static_cast<std::uint16_t>(count)), put32(a, nodes + 12, 0);
    // the files, ".", ".."
    auto entry = [&](std::size_t i, std::uint16_t id, const std::string& name, std::uint8_t type, std::uint16_t at, std::uint32_t off, std::uint32_t size) {
        const std::size_t e = entries + i * 20u;
        put16(a, e, id), put16(a, e + 2, nameHash(name)), a[e + 4] = type, put16(a, e + 6, at), put32(a, e + 8, off), put32(a, e + 12, size);
    };
    for (std::size_t i = 0; i < files.size(); i++) {
        entry(i, static_cast<std::uint16_t>(i), files[i].name, files[i].attr, nameAt[i], static_cast<std::uint32_t>(dataOff[i]), static_cast<std::uint32_t>(files[i].data.size()));
        std::memcpy(&a[dataAt + dataOff[i]], files[i].data.data(), files[i].data.size());
    }
    entry(files.size(), 0xFFFF, ".", 0x02, 0, 0, 0x10);
    entry(files.size() + 1, 0xFFFF, "..", 0x02, 2, 0xFFFFFFFFu, 0x10);
    std::memcpy(&a[strAt], strings.data(), strings.size());
    return a;
}

bool writeFile(const fs::path& path, const Bytes& out, std::string& err) {
    std::error_code ec;
    const fs::path tmp = path.string() + ".tmp";
    {
        std::ofstream f(tmp, std::ios::binary | std::ios::trunc);
        f.write(reinterpret_cast<const char*>(out.data()), static_cast<std::streamsize>(out.size()));
        if (!f) {
            err = "cannot write " + tmp.string();
            return false;
        }
    }
    fs::rename(tmp, path, ec);
    if (ec) {
        err = "cannot write " + path.string() + ": " + ec.message();
        return false;
    }
    return true;
}

// A disc archive's files at its root, decoded, with their entries' attributes (empty when it can't
// be read); `sha`: the file's SHA-1.
std::map<std::string, ArcFile> rootFiles(const fs::path& path, std::string& sha) {
    std::map<std::string, ArcFile> out;
    Bytes raw;
    if (!readFileBytes(path, raw) || raw.empty()) return out;
    sha = sha1_hex(raw.data(), raw.size());
    const Bytes arc = yaz0Decode(raw);
    for (const auto& [name, at] : rarcFiles(arc)) {
        if (name.find('/') != std::string::npos) continue;
        ArcFile f{name, Bytes(arc.begin() + static_cast<std::ptrdiff_t>(at.off), arc.begin() + static_cast<std::ptrdiff_t>(at.off + at.size))};
        for (std::size_t e = be32(arc, 0x2C) + 0x20, n = be32(arc, 0x28), i = 0; i < n && e + 20 <= arc.size(); i++, e += 20)
            if (be32(arc, e + 8) + be32(arc, 0x0C) + 0x20 == at.off && be32(arc, e + 12) == at.size && !(arc[e + 4] & 2)) f.attr = arc[e + 4];
        out[name] = std::move(f);
    }
    return out;
}

fs::path appDataBase() {
    const char* appdata = std::getenv("APPDATA");
    const char* home = std::getenv("HOME");
    return appdata ? fs::path(appdata) / "Galaxy2Coop" : home ? fs::path(home) / ".local" / "share" / "Galaxy2Coop" : fs::path("Galaxy2Coop");
}

}  // namespace

fs::path coopYoshiPatchRoot() { return appDataBase() / "patches" / "coop-yoshi"; }

bool ensureCoopYoshis(const fs::path& gameData, const fs::path& patchRoot, std::string& err) {
    const fs::path objects = gameData / "files" / "ObjectData";
    std::string yoshiSha, handLSha, handRSha;
    const auto yoshi = rootFiles(objects / "Yoshi.arc", yoshiSha);
    const auto handL = rootFiles(objects / "YoshiHandL.arc", handLSha), handR = rootFiles(objects / "YoshiHandR.arc", handRSha);
    if (yoshi.empty()) {
        err = "cannot read " + (objects / "Yoshi.arc").string();
        return false;
    }
    const fs::path dir = patchRoot / "ObjectData", stampPath = dir / "coop-yoshi.stamp";
    const std::string stamp = std::string(kStampVersion) + " " + yoshiSha + " " + handLSha + " " + handRSha;
    std::error_code ec;
    {
        std::ifstream s(stampPath);
        std::string have;
        std::getline(s, have);
        bool all = have == stamp;
        for (int k = 0; k < kColours && all; k++) all = fs::is_regular_file(dir / (coopYoshiArchive(k) + ".arc"), ec);
        for (int k = 0; k < kColours && all && !handL.empty() && !handR.empty(); k++)
            all = fs::is_regular_file(dir / (coopYoshiHandArchive(false, k) + ".arc"), ec) && fs::is_regular_file(dir / (coopYoshiHandArchive(true, k) + ".arc"), ec);
        for (const char* b : kCoopBodyArchives)
            if (all && fs::is_regular_file(objects / (std::string(b) + ".arc"), ec)) all = fs::is_regular_file(dir / (coopBodyArchive(b) + ".arc"), ec);
        for (const char* b : kCoopSlotArchives)
            for (int k = 0; k < kCoopCostumeSlots && all; k++)
                if (fs::is_regular_file(objects / (std::string(b) + ".arc"), ec)) all = fs::is_regular_file(dir / (coopCostumeArchive(b, k) + ".arc"), ec);
        for (int k = 0; k < static_cast<int>(Character::Count) && all; k++)
            if (fs::is_regular_file(objects / (std::string(kCoopBubbleArchive) + ".arc"), ec)) all = fs::is_regular_file(dir / (coopBubbleArchive(k) + ".arc"), ec);
        if (all) return true;
    }
    auto it = yoshi.find("Yoshi.bdl");
    if (it == yoshi.end()) {
        err = "Yoshi.arc has no Yoshi.bdl";
        return false;
    }
    fs::create_directories(dir, ec);
    for (int k = 0; k < kColours; k++) {
        ArcFile bdl = it->second;
        if (!paintModel(bdl.data, k)) {
            err = "Yoshi.bdl has no textures where they were expected";
            return false;
        }
        const std::string name = coopYoshiArchive(k);
        bdl.name = name + ".bdl";
        // with his eyes' texture animations (Normal.btp opens them: without one playing, the eye
        // material showed no eye at all)
        std::vector<ArcFile> files{bdl};
        for (const auto& [n, f] : yoshi)
            if (n.size() > 4 && (n.compare(n.size() - 4, 4, ".btp") == 0 || n.compare(n.size() - 4, 4, ".brk") == 0 || n.compare(n.size() - 4, 4, ".bva") == 0)) files.push_back(f);
        if (!writeFile(dir / (name + ".arc"), filesArchive(name, files), err)) return false;
    }
    // his hands (their own models), the same way
    for (const bool right : {false, true}) {
        const auto& files = right ? handR : handL;
        auto h = files.find(right ? "YoshiHandR.bdl" : "YoshiHandL.bdl");
        if (h == files.end()) continue;
        for (int k = 0; k < kColours; k++) {
            ArcFile bdl = h->second;
            if (!paintModel(bdl.data, k)) break;
            const std::string name = coopYoshiHandArchive(right, k);
            bdl.name = name + ".bdl";
            std::vector<ArcFile> out{bdl};
            for (const auto& [n, f] : files)
                if (n.size() > 4 && n.compare(n.size() - 4, 4, ".brk") == 0) out.push_back(f);
            if (!writeFile(dir / (name + ".arc"), filesArchive(name, out), err)) return false;
        }
    }
    // Mario's and Luigi's models for puppets: each archive's model renamed (and its other files), so
    // a puppet never shares model data with the player's own Mario or Luigi
    for (const char* b : kCoopBodyArchives) {
        std::string sha;
        const auto files = rootFiles(objects / (std::string(b) + ".arc"), sha);
        const auto model = files.find(std::string(b) + ".bdl");
        if (model == files.end()) continue;
        const std::string name = coopBodyArchive(b);
        std::vector<ArcFile> out;
        for (const auto& [n, f] : files) {
            ArcFile c = f;
            if (n == model->first) c.name = name + ".bdl";
            out.push_back(std::move(c));
        }
        if (!writeFile(dir / (name + ".arc"), filesArchive(name, out), err)) return false;
    }
    // the Boo bodies, the Boo enemy and Rock's body once more per player slot: each puppet's painted for its own player
    for (const char* b : kCoopSlotArchives) {
        std::string sha;
        const auto files = rootFiles(objects / (std::string(b) + ".arc"), sha);
        const auto model = files.find(std::string(b) + ".bdl");
        if (model == files.end()) continue;
        for (int k = 0; k < kCoopCostumeSlots; k++) {
            const std::string name = coopCostumeArchive(b, k);
            std::vector<ArcFile> out;
            for (const auto& [n, f] : files) {
                ArcFile c = f;
                if (n == model->first) c.name = name + ".bdl";
                out.push_back(std::move(c));
            }
            if (!writeFile(dir / (name + ".arc"), filesArchive(name, out), err)) return false;
        }
    }
    // the co-op bubble in each character's colour (a copy of the water cannon's bubble, tinted)
    {
        std::string sha;
        const auto files = rootFiles(objects / (std::string(kCoopBubbleArchive) + ".arc"), sha);
        const auto model = files.find(std::string(kCoopBubbleArchive) + ".bdl");
        for (int k = 0; model != files.end() && k < static_cast<int>(Character::Count); k++) {
            ArcFile bdl = model->second;
            if (!tintBubble(bdl.data, kCharacterColours[k])) break;
            const std::string name = coopBubbleArchive(k);
            bdl.name = name + ".bdl";
            std::vector<ArcFile> out{bdl};
            for (const auto& [n, f] : files)
                if (n != model->first) out.push_back(f);
            if (!writeFile(dir / (name + ".arc"), filesArchive(name, out), err)) return false;
        }
    }
    std::ofstream(stampPath) << stamp << "\n";
    return true;
}

static bool sameNoCase(const std::string& a, const std::string& b) {
    return a.size() == b.size() && std::equal(a.begin(), a.end(), b.begin(), [](char x, char y) { return std::tolower(static_cast<unsigned char>(x)) == std::tolower(static_cast<unsigned char>(y)); });
}

bool ensureCoopCostumes(const std::vector<fs::path>& modRoots, const fs::path& patchRoot, std::string& err) {
    // the costume archives the characters use from the mods folder or a mod (their own outfit and fire
    // outfit; a later mod's wins)
    std::vector<std::string> names;
    for (int k = 0; k < static_cast<int>(Character::Count); k++) {
        const CharacterInfo& ch = characterInfo(k);
        for (const char* n : {ch.fromMods ? ch.costume : nullptr, ch.modCostume, ch.modFire})
            if (n && std::find(names.begin(), names.end(), n) == names.end()) names.push_back(n);
    }
    std::error_code ec;
    std::map<std::string, std::map<std::string, ArcFile>> sources;
    std::string stamp = std::string(kStampVersion) + "-costumes2";  // (2: the model found in any case)
    for (const std::string& n : names) {
        std::string sha;
        fs::path arc;
        for (const fs::path& r : modRoots)
            if (fs::is_regular_file(r / "ObjectData" / (n + ".arc"), ec)) arc = r / "ObjectData" / (n + ".arc");
        if (arc.empty()) continue;
        // (one the game can't make a model from gets no copies: puppets then use the disc's model)
        if (const std::string bad = costumeArchiveProblem(arc, n); !bad.empty()) {
            std::fprintf(stderr, "[coop] %s: no co-op copies: it %s\n", arc.string().c_str(), bad.c_str());
            for (int k = 0; k < kCoopCostumeSlots; k++) fs::remove(patchRoot / "ObjectData" / (coopCostumeArchive(n, k) + ".arc"), ec);  // (made before)
            continue;
        }
        auto files = rootFiles(arc, sha);
        if (files.empty()) continue;
        stamp += " " + n + "=" + sha;
        sources[n] = std::move(files);
    }
    const fs::path dir = patchRoot / "ObjectData", stampPath = dir / "coop-costumes.stamp";
    {
        std::ifstream st(stampPath);
        std::string have;
        std::getline(st, have);
        bool all = have == stamp;
        for (const auto& [n, f] : sources)
            for (int k = 0; k < kCoopCostumeSlots && all; k++) all = fs::is_regular_file(dir / (coopCostumeArchive(n, k) + ".arc"), ec);
        if (all) return true;
    }
    fs::create_directories(dir, ec);
    for (const auto& [n, files] : sources) {
        for (int k = 0; k < kCoopCostumeSlots; k++) {
            const std::string name = coopCostumeArchive(n, k);
            std::vector<ArcFile> out;
            for (const auto& [fn, f] : files) {
                ArcFile c = f;
                // (the model: named like the archive, in any case, as the game finds it)
                if (fn.size() == n.size() + 4 && sameNoCase(fn.substr(0, n.size()), n) && (sameNoCase(fn.substr(n.size()), ".bmd") || sameNoCase(fn.substr(n.size()), ".bdl")))
                    c.name = name + fn.substr(fn.size() - 4);
                // its Rainbow Star animation, one length per slot (kCoopStarFramesBase + slot)
                if (fn == "Star.brk" && c.data.size() > 0x2C && be16(c.data, 0x2A) == 1234) {
                    const unsigned frames = kCoopStarFramesBase + static_cast<unsigned>(k);
                    c.data[0x2A] = static_cast<unsigned char>(frames >> 8), c.data[0x2B] = static_cast<unsigned char>(frames & 0xFF);
                }
                out.push_back(std::move(c));
            }
            if (!writeFile(dir / (name + ".arc"), filesArchive(name, out), err)) return false;
        }
    }
    std::ofstream(stampPath) << stamp << "\n";
    return true;
}

}  // namespace g2c
