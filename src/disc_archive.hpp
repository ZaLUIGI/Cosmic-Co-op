#pragma once

// Disc archive helpers shared by the launcher's resource code: Yaz0 (de)compression and RARC
// archive lookup. They only read the user's own files at runtime.

#include <cstdint>
#include <filesystem>
#include <map>
#include <string>
#include <vector>

namespace g2c {

using Bytes = std::vector<std::uint8_t>;

bool readFileBytes(const std::filesystem::path& p, Bytes& out);

// Returns the input unchanged when it is not Yaz0, and an empty buffer when it is corrupt.
Bytes yaz0Decode(const Bytes& d);
Bytes yaz0Encode(const Bytes& d);

struct ArcEntry {
    std::size_t off = 0, size = 0;  // within the decompressed archive
};
// Files of a decompressed RARC archive by path below its root, e.g. "timg/MyTitleLogo.tpl".
std::map<std::string, ArcEntry> rarcFiles(const Bytes& d);

// A loaded (decompressed) archive.
struct DiscArchive {
    Bytes data;
    std::map<std::string, ArcEntry> files;
    bool load(const std::filesystem::path& p);
    // File by exact path, or by file name in any folder; nullptr if absent.
    const std::uint8_t* find(const std::string& name, std::size_t* size) const;
};

inline std::uint32_t rdBe32(const std::uint8_t* p) { return (std::uint32_t(p[0]) << 24) | (std::uint32_t(p[1]) << 16) | (std::uint32_t(p[2]) << 8) | p[3]; }
inline std::uint16_t rdBe16(const std::uint8_t* p) { return static_cast<std::uint16_t>((p[0] << 8) | p[1]); }

}  // namespace g2c
