#pragma once

// 64-bit hash of guest bytes, for the vertex cache's checks (XXH64's rounds and avalanche; its exact
// output is not required). Every input bit reaches every output bit: unlike hashTextureBytes' rounds
// ((lane ^ w) * P), flipping the top bit of two words of one lane cannot cancel out.

#include "memory.hpp"

#include <bit>
#include <cstring>

namespace g2c {

namespace hashdetail {
constexpr u64 kP1 = 0x9E3779B185EBCA87ull, kP2 = 0xC2B2AE3D27D4EB4Full, kP3 = 0x165667B19E3779F9ull, kP4 = 0x85EBCA77C2B2AE63ull,
              kP5 = 0x27D4EB2F165667C5ull;
inline u64 round(u64 acc, u64 w) { return std::rotl(acc + w * kP2, 31) * kP1; }
inline u64 read64(const u8* p) {
    u64 w;
    std::memcpy(&w, p, 8);
    return w;
}
}  // namespace hashdetail

inline u64 hashBytes64(const u8* p, std::size_t n) {
    using namespace hashdetail;
    const u8* const end = p + n;
    u64 h = kP5;
    if (n >= 32) {
        u64 a = kP1 + kP2, b = kP2, c = 0, d = 0 - kP1;
        for (; end - p >= 32; p += 32) a = round(a, read64(p)), b = round(b, read64(p + 8)), c = round(c, read64(p + 16)), d = round(d, read64(p + 24));
        h = std::rotl(a, 1) + std::rotl(b, 7) + std::rotl(c, 12) + std::rotl(d, 18);
        for (const u64 v : {a, b, c, d}) h = (h ^ round(0, v)) * kP1 + kP4;
    }
    h += n;
    for (; end - p >= 8; p += 8) h = std::rotl(h ^ round(0, read64(p)), 27) * kP1 + kP4;
    if (end - p >= 4) {
        u32 w;
        std::memcpy(&w, p, 4);
        h = std::rotl(h ^ (w * kP1), 23) * kP2 + kP3;
        p += 4;
    }
    for (; p < end; p++) h = std::rotl(h ^ (*p * kP5), 11) * kP1;
    h ^= h >> 33;
    h *= kP2;
    h ^= h >> 29;
    h *= kP3;
    return h ^ (h >> 32);
}

// Part of --jit-selftest: every single-bit change of a buffer changes its hash, and so does flipping
// the top bit of any two of its words (what cancels out in a weaker round).
inline bool hashSelfCheck() {
    u8 b[104];
    for (u32 i = 0; i < sizeof(b); i++) b[i] = static_cast<u8>(i * 31 + 7);
    for (const std::size_t n : {std::size_t(1), std::size_t(7), std::size_t(12), std::size_t(33), sizeof(b)}) {
        const u64 h = hashBytes64(b, n);
        for (std::size_t bit = 0; bit < n * 8; bit++) {
            b[bit / 8] ^= static_cast<u8>(1u << (bit % 8));
            const bool same = hashBytes64(b, n) == h;
            b[bit / 8] ^= static_cast<u8>(1u << (bit % 8));
            if (same) return false;
        }
    }
    const u64 h = hashBytes64(b, sizeof(b));
    for (std::size_t i = 7; i < sizeof(b); i += 8) {
        for (std::size_t j = i + 8; j < sizeof(b); j += 8) {
            b[i] ^= 0x80, b[j] ^= 0x80;
            const bool same = hashBytes64(b, sizeof(b)) == h;
            b[i] ^= 0x80, b[j] ^= 0x80;
            if (same) return false;
        }
    }
    return true;
}

}  // namespace g2c
