#include "disc_archive.hpp"

#include <cctype>

#include <cstring>
#include <fstream>
#include <functional>

namespace g2c {

namespace {
std::uint32_t be32(const Bytes& b, std::size_t o) { return rdBe32(&b[o]); }
std::uint16_t be16(const Bytes& b, std::size_t o) { return rdBe16(&b[o]); }
void put32(Bytes& b, std::size_t o, std::uint32_t v) {
    b[o] = static_cast<std::uint8_t>(v >> 24), b[o + 1] = static_cast<std::uint8_t>(v >> 16);
    b[o + 2] = static_cast<std::uint8_t>(v >> 8), b[o + 3] = static_cast<std::uint8_t>(v);
}
}  // namespace

bool readFileBytes(const std::filesystem::path& p, Bytes& out) {
    std::ifstream f(p, std::ios::binary);
    if (!f) return false;
    out.assign(std::istreambuf_iterator<char>(f), {});
    return true;
}

Bytes yaz0Decode(const Bytes& d) {
    if (d.size() < 16 || std::memcmp(d.data(), "Yaz0", 4) != 0) return d;
    const std::uint32_t size = be32(d, 4);
    Bytes out;
    out.reserve(size);
    std::size_t p = 16;
    while (out.size() < size && p < d.size()) {
        const std::uint8_t code = d[p++];
        for (int i = 0; i < 8 && out.size() < size && p < d.size(); i++) {
            if (code & (0x80 >> i)) {
                out.push_back(d[p++]);
            } else {
                if (p + 1 >= d.size()) return {};
                const std::uint8_t b1 = d[p], b2 = d[p + 1];
                p += 2;
                const std::size_t dist = (((b1 & 0xF) << 8) | b2) + 1;
                std::size_t n = b1 >> 4;
                if (n == 0) {
                    if (p >= d.size()) return {};
                    n = d[p++] + 0x12;
                } else {
                    n += 2;
                }
                if (dist > out.size()) return {};
                for (std::size_t k = 0; k < n; k++) out.push_back(out[out.size() - dist]);
            }
        }
    }
    return out.size() == size ? out : Bytes{};
}

// Yaz0 with a small hash-chain matcher (the game decompresses it like any disc archive).
Bytes yaz0Encode(const Bytes& d) {
    Bytes out = {'Y', 'a', 'z', '0', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
    put32(out, 4, static_cast<std::uint32_t>(d.size()));
    std::vector<int> head(1 << 15, -1), prev(d.size(), -1);
    auto hash = [&](std::size_t i) { return ((d[i] << 10) ^ (d[i + 1] << 5) ^ d[i + 2]) & 0x7FFF; };
    auto insert = [&](std::size_t i) {
        if (i + 2 < d.size()) {
            const int h = hash(i);
            prev[i] = head[h];
            head[h] = static_cast<int>(i);
        }
    };
    std::size_t i = 0;
    while (i < d.size()) {
        const std::size_t codeAt = out.size();
        out.push_back(0);
        std::uint8_t code = 0;
        for (int bit = 0; bit < 8 && i < d.size(); bit++) {
            std::size_t best = 0, bestDist = 0;
            if (i + 2 < d.size()) {
                int c = head[hash(i)];
                for (int tries = 0; c >= 0 && tries < 64; tries++, c = prev[c]) {
                    const std::size_t dist = i - static_cast<std::size_t>(c);
                    if (dist > 0x1000) break;
                    std::size_t n = 0;
                    const std::size_t maxN = std::min<std::size_t>(0x111, d.size() - i);
                    while (n < maxN && d[c + n] == d[i + n]) n++;
                    if (n > best) best = n, bestDist = dist;
                }
            }
            if (best >= 3) {
                const std::size_t dd = bestDist - 1;
                if (best >= 0x12) {
                    out.push_back(static_cast<std::uint8_t>(dd >> 8));
                    out.push_back(static_cast<std::uint8_t>(dd));
                    out.push_back(static_cast<std::uint8_t>(best - 0x12));
                } else {
                    out.push_back(static_cast<std::uint8_t>(((best - 2) << 4) | (dd >> 8)));
                    out.push_back(static_cast<std::uint8_t>(dd));
                }
                for (std::size_t k = 0; k < best; k++) insert(i + k);
                i += best;
            } else {
                code |= static_cast<std::uint8_t>(0x80 >> bit);
                out.push_back(d[i]);
                insert(i);
                i++;
            }
        }
        out[codeAt] = code;
    }
    return out;
}

std::map<std::string, ArcEntry> rarcFiles(const Bytes& d) {
    std::map<std::string, ArcEntry> files;
    if (d.size() < 0x40 || std::memcmp(d.data(), "RARC", 4) != 0) return files;
    const std::size_t dataOff = be32(d, 12) + 32;
    const std::size_t nodeOff = be32(d, 36) + 32, entOff = be32(d, 44) + 32, strOff = be32(d, 52) + 32;
    std::function<void(std::uint32_t, const std::string&, int)> walk = [&](std::uint32_t ni, const std::string& path, int depth) {
        const std::size_t n = nodeOff + ni * 16;
        if (depth > 16 || n + 16 > d.size()) return;
        const std::uint16_t count = be16(d, n + 10);
        const std::uint32_t first = be32(d, n + 12);
        for (std::uint32_t k = 0; k < count; k++) {
            const std::size_t e = entOff + (first + k) * 20;
            if (e + 20 > d.size()) return;
            const std::uint8_t type = d[e + 4];
            const std::size_t nameAt = strOff + be16(d, e + 6);
            if (nameAt >= d.size()) continue;
            const std::string name(reinterpret_cast<const char*>(&d[nameAt]), strnlen(reinterpret_cast<const char*>(&d[nameAt]), d.size() - nameAt));
            if (name == "." || name == "..") continue;
            if (type & 2) {
                walk(be32(d, e + 8), path + name + "/", depth + 1);
            } else {
                const std::size_t off = dataOff + be32(d, e + 8), size = be32(d, e + 12);
                if (off + size <= d.size()) files[path + name] = {off, size};
            }
        }
    };
    walk(0, "", 0);
    return files;
}

bool DiscArchive::load(const std::filesystem::path& p) {
    Bytes raw;
    if (!readFileBytes(p, raw) || raw.empty()) return false;
    data = yaz0Decode(raw);
    files = rarcFiles(data);
    return !files.empty();
}

const std::uint8_t* DiscArchive::find(const std::string& name, std::size_t* size) const {
    auto it = files.find(name);
    if (it == files.end()) {
        for (auto i = files.begin(); i != files.end(); ++i) {
            const std::size_t slash = i->first.rfind('/');
            if (i->first.compare(slash == std::string::npos ? 0 : slash + 1, std::string::npos, name) == 0) {
                it = i;
                break;
            }
        }
    }
    if (it == files.end()) {  // then by file name, ignoring case
        auto lower = [](std::string v) {
            for (char& c : v) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
            return v;
        };
        const std::string want = lower(name);
        for (auto i = files.begin(); i != files.end(); ++i) {
            const std::size_t slash = i->first.rfind('/');
            if (lower(i->first.substr(slash == std::string::npos ? 0 : slash + 1)) == want) {
                it = i;
                break;
            }
        }
    }
    if (it == files.end()) return nullptr;
    if (size) *size = it->second.size;
    return data.data() + it->second.off;
}

}  // namespace g2c
