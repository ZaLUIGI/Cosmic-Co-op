#pragma once

// Minimal dependency-free PNG writer (RGBA8, stored/uncompressed deflate) for frame dumps.

#include "memory.hpp"

#include <cstdio>
#include <string>
#include <vector>

namespace g2c {

inline bool writePng(const std::string& path, u32 w, u32 h, const std::vector<u32>& rgba) {
    static u32 crcTable[256];
    static bool init = false;
    if (!init) {
        for (u32 n = 0; n < 256; n++) {
            u32 c = n;
            for (int k = 0; k < 8; k++) c = (c & 1) ? 0xEDB88320u ^ (c >> 1) : c >> 1;
            crcTable[n] = c;
        }
        init = true;
    }
    std::vector<u8> raw;
    raw.reserve(static_cast<std::size_t>(h) * (w * 4 + 1));
    for (u32 y = 0; y < h; y++) {
        raw.push_back(0);  // filter: none
        for (u32 x = 0; x < w; x++) {
            const u32 p = rgba[static_cast<std::size_t>(y) * w + x];
            raw.push_back(static_cast<u8>(p)), raw.push_back(static_cast<u8>(p >> 8));
            raw.push_back(static_cast<u8>(p >> 16)), raw.push_back(static_cast<u8>(p >> 24));
        }
    }
    std::vector<u8> z = {0x78, 0x01};
    u32 a = 1, b = 0;
    for (u8 c : raw) a = (a + c) % 65521, b = (b + a) % 65521;
    for (std::size_t pos = 0; pos < raw.size() || raw.empty();) {
        const std::size_t n = std::min<std::size_t>(65535, raw.size() - pos);
        z.push_back(pos + n == raw.size() ? 1 : 0);
        z.push_back(static_cast<u8>(n)), z.push_back(static_cast<u8>(n >> 8));
        z.push_back(static_cast<u8>(~n)), z.push_back(static_cast<u8>(~n >> 8));
        z.insert(z.end(), raw.begin() + pos, raw.begin() + pos + n);
        pos += n;
        if (raw.empty()) break;
    }
    const u32 adler = (b << 16) | a;
    for (int i = 3; i >= 0; i--) z.push_back(static_cast<u8>(adler >> (i * 8)));

    std::FILE* f = std::fopen(path.c_str(), "wb");
    if (!f) return false;
    auto be = [&](std::vector<u8>& v, u32 x) { for (int i = 3; i >= 0; i--) v.push_back(static_cast<u8>(x >> (i * 8))); };
    auto chunk = [&](const char* type, const std::vector<u8>& data) {
        std::vector<u8> c;
        be(c, static_cast<u32>(data.size()));
        c.insert(c.end(), type, type + 4);
        c.insert(c.end(), data.begin(), data.end());
        u32 crc = 0xFFFFFFFFu;
        for (std::size_t i = 4; i < c.size(); i++) crc = crcTable[(crc ^ c[i]) & 0xFF] ^ (crc >> 8);
        be(c, crc ^ 0xFFFFFFFFu);
        std::fwrite(c.data(), 1, c.size(), f);
    };
    static const u8 sig[8] = {0x89, 'P', 'N', 'G', 0x0D, 0x0A, 0x1A, 0x0A};
    std::fwrite(sig, 1, 8, f);
    std::vector<u8> ihdr;
    be(ihdr, w), be(ihdr, h);
    ihdr.insert(ihdr.end(), {8, 6, 0, 0, 0});
    chunk("IHDR", ihdr);
    chunk("IDAT", z);
    chunk("IEND", {});
    std::fclose(f);
    return true;
}

}  // namespace g2c
