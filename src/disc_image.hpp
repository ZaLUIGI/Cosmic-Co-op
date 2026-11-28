#pragma once

// Reads a Wii game out of an RVZ disc image (Dolphin's compressed format) without any
// decryption: RVZ stores the partition's contents already decrypted and with the hash blocks
// removed, so no console key is involved. Output matches Dolphin's "Extract Entire Disc" layout:
// sys/boot.bin, bi2.bin, apploader.img, main.dol, fst.bin, and files/.

#include <cstdint>
#include <filesystem>
#include <fstream>
#include <functional>
#include <string>
#include <vector>

namespace g2c {

// A Wii disc ID (the first 6 bytes of the disc), described for the player: "Super Mario Galaxy 2,
// European version (SB4P01)", or the ID itself for other games.
std::string describeDiscId(const std::string& id);
// When `id` is another version of Super Mario Galaxy 2 than the USA one (SB4E01), the message
// telling the player so; empty otherwise.
std::string wrongVersionMessage(const std::string& id);
// The disc ID of a plain ISO, or of a WBFS file (its disc header is at 0x200); empty for anything else.
std::string encryptedDiscId(const std::filesystem::path& file);

class RvzReader {
public:
    bool open(const std::filesystem::path& file, std::string& err);
    // Selects the game's data partition (the one whose boot.bin starts with `gameId`, or the
    // largest when gameId is empty).
    bool selectPartition(const std::string& gameId, std::string& err);
    // Reads partition data at a logical offset (no hash blocks).
    bool read(std::uint64_t offset, void* dst, std::uint64_t size, std::string& err);
    std::string gameId() const;  // from the disc header

private:
    struct PartData {
        std::uint32_t firstSector = 0, numSectors = 0, groupIndex = 0, numGroups = 0;
    };
    struct Partition {
        PartData data[2];
    };
    struct Group {
        std::uint32_t offsetWords = 0, dataSize = 0, packedSize = 0;
    };

    bool loadGroup(std::uint32_t tableIndex, std::uint32_t outSize, std::uint32_t exceptionLists, std::uint64_t dataOffset, std::string& err);
    bool decompress(const std::uint8_t* src, std::size_t srcSize, std::uint8_t* dst, std::size_t dstCap, std::size_t& outSize, std::string& err) const;

    std::ifstream mFile;
    std::uint32_t mCompression = 0, mChunkSize = 0;
    std::uint8_t mDiscHead[0x80] = {};
    std::vector<Partition> mPartitions;
    std::vector<Group> mGroups;
    int mPartition = -1;

    std::int64_t mCachedGroup = -1;
    std::vector<std::uint8_t> mCached, mInput, mDecoded;
};

// Extracts the game to outRoot. expectedDolSha1 (if not empty) is checked before anything is
// written, and main.dol is written last, so an interrupted extraction doesn't look complete.
// progress(done, total, currentFile) is called after each file.
bool extractRvz(const std::filesystem::path& file, const std::filesystem::path& outRoot, const std::string& gameId, const std::string& expectedDolSha1,
                const std::function<void(std::size_t, std::size_t, const std::string&)>& progress, std::string& err);

}  // namespace g2c
