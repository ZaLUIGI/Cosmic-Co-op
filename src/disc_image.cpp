#include "disc_image.hpp"

#include "sha1.hpp"

#include <zstd.h>

#include <algorithm>
#include <cstring>
#include <system_error>

namespace fs = std::filesystem;

namespace g2c {

namespace {

using u8 = std::uint8_t;
using u32 = std::uint32_t;
using u64 = std::uint64_t;

constexpr u32 kCompressionNone = 0, kCompressionZstd = 5;
constexpr u32 kSectorData = 0x7C00;    // user data in a Wii sector (0x400 of hashes removed)
constexpr u32 kSectorTotal = 0x8000;
constexpr u32 kWiiGroupTotal = 0x200000;  // a Wii hash group: 64 sectors
constexpr u32 kExceptionSize = 22;

u32 be32(const u8* p) { return (u32(p[0]) << 24) | (u32(p[1]) << 16) | (u32(p[2]) << 8) | p[3]; }
u64 be64(const u8* p) { return (u64(be32(p)) << 32) | be32(p + 4); }

// The lagged Fibonacci generator Nintendo's mastering tools filled unused disc space with; RVZ
// stores only its seed.
class JunkGenerator {
public:
    explicit JunkGenerator(const u8* seed) {
        for (int i = 0; i < kSeedWords; i++) mBuf[i] = be32(seed + i * 4);
        for (int i = kSeedWords; i < kK; i++) mBuf[i] = (mBuf[i - 17] << 23) ^ (mBuf[i - 16] >> 9) ^ mBuf[i - 1];
        for (u32& x : mBuf) {
            const u32 v = (x & 0xFF00FFFF) | ((x >> 2) & 0x00FF0000);
            x = (v >> 24) | ((v >> 8) & 0xFF00) | ((v << 8) & 0xFF0000) | (v << 24);
        }
        for (int i = 0; i < 4; i++) advance();
    }
    void skip(u64 count) {
        mPos += count;
        while (mPos >= kBytes) {
            advance();
            mPos -= kBytes;
        }
    }
    void generate(u8* out, u64 count) {
        while (count) {
            const u64 n = std::min<u64>(count, kBytes - mPos);
            std::memcpy(out, reinterpret_cast<const u8*>(mBuf) + mPos, n);
            out += n, count -= n, mPos += n;
            if (mPos == kBytes) {
                advance();
                mPos = 0;
            }
        }
    }

private:
    static constexpr int kK = 521, kJ = 32, kSeedWords = 17;
    static constexpr u64 kBytes = kK * 4;
    void advance() {
        for (int i = 0; i < kJ; i++) mBuf[i] ^= mBuf[i + kK - kJ];
        for (int i = kJ; i < kK; i++) mBuf[i] ^= mBuf[i - kJ];
    }
    u32 mBuf[kK];
    u64 mPos = 0;
};

bool readAt(std::ifstream& f, u64 off, void* dst, u64 size) {
    f.clear();
    f.seekg(static_cast<std::streamoff>(off));
    f.read(static_cast<char*>(dst), static_cast<std::streamsize>(size));
    return f.good() || static_cast<u64>(f.gcount()) == size;
}

}  // namespace

bool RvzReader::decompress(const u8* src, std::size_t srcSize, u8* dst, std::size_t dstCap, std::size_t& outSize, std::string& err) const {
    const std::size_t n = ZSTD_decompress(dst, dstCap, src, srcSize);
    if (ZSTD_isError(n)) {
        err = std::string("RVZ decompression failed: ") + ZSTD_getErrorName(n);
        return false;
    }
    outSize = n;
    return true;
}

std::string describeDiscId(const std::string& id) {
    if (id.size() < 6 || id.compare(0, 3, "SB4") != 0) return "disc ID " + id;
    const char region = id[3];
    const char* name = region == 'E' ? "USA" : region == 'P' ? "European/Australian" : region == 'J' ? "Japanese" : region == 'K' ? "Korean"
                     : region == 'W' ? "Taiwanese" : "regional";
    return std::string("Super Mario Galaxy 2, ") + name + " version (" + id + ")";
}

std::string wrongVersionMessage(const std::string& id) {
    if (id.size() < 6 || id.compare(0, 3, "SB4") != 0 || id == "SB4E01") return {};
    return "This is " + describeDiscId(id) + ". Cosmic Co-op is built on the USA version (SB4E01) and needs that disc.";
}

std::string encryptedDiscId(const fs::path& file) {
    std::ifstream f(file, std::ios::binary);
    u8 h[0x220] = {};
    if (!f || !readAt(f, 0, h, sizeof(h))) return {};
    if (be32(h + 0x18) == 0x5D1C9EA3) return std::string(reinterpret_cast<const char*>(h), 6);
    if (std::memcmp(h, "WBFS", 4) == 0 && be32(h + 0x218) == 0x5D1C9EA3) return std::string(reinterpret_cast<const char*>(h + 0x200), 6);
    return {};
}

bool RvzReader::open(const fs::path& file, std::string& err) {
    mFile.open(file, std::ios::binary);
    if (!mFile) {
        err = "Cannot open " + file.string();
        return false;
    }
    u8 head[0x48];
    if (!readAt(mFile, 0, head, sizeof(head)) || std::memcmp(head, "RVZ\x01", 4) != 0) {
        // A plain ISO (disc ID at 0, Wii magic at 0x18) or a WBFS file (disc header at 0x200):
        // encrypted, which Galaxy2Coop does not read. Say which game and version it is, and how
        // to get a usable copy.
        const std::string id = encryptedDiscId(file);
        if (id.empty()) {
            err = "Not an RVZ file: " + file.filename().string();
        } else if (std::string wrong = wrongVersionMessage(id); !wrong.empty()) {
            err = wrong;
        } else if (id.compare(0, 3, "SB4") != 0) {
            err = file.filename().string() + " is not Super Mario Galaxy 2 (" + describeDiscId(id) + "). Cosmic Co-op needs the USA disc (SB4E01).";
        } else {
            err = file.filename().string() + " is a Wii disc image (" + describeDiscId(id) +
                  ") in a format Cosmic Co-op does not read. In Dolphin, right-click the game > Convert File... > RVZ (Zstandard), or "
                  "Properties > Filesystem > Extract Entire Disc, and select the result.";
        }
        return false;
    }
    const u32 discSize = be32(head + 0x0C);
    std::vector<u8> disc(std::max<u32>(discSize, 0xDC));
    if (discSize < 0xDC || !readAt(mFile, 0x48, disc.data(), discSize)) {
        err = "Damaged RVZ header";
        return false;
    }
    if (be32(disc.data()) != 2) {
        err = "This RVZ is not a Wii disc";
        return false;
    }
    mCompression = be32(disc.data() + 0x04);
    mChunkSize = be32(disc.data() + 0x0C);
    if (mCompression != kCompressionNone && mCompression != kCompressionZstd) {
        err = "This RVZ uses a compression method Cosmic Co-op can't read. Convert it in Dolphin with Zstandard compression.";
        return false;
    }
    if (mChunkSize < kSectorTotal || mChunkSize % kSectorTotal) {
        err = "Unsupported RVZ block size";
        return false;
    }
    std::memcpy(mDiscHead, disc.data() + 0x10, sizeof(mDiscHead));

    // Partition table (never compressed).
    const u32 numParts = be32(disc.data() + 0x90), partEntry = be32(disc.data() + 0x94);
    const u64 partOff = be64(disc.data() + 0x98);
    if (partEntry < 48 || numParts > 64) {
        err = "Damaged RVZ partition table";
        return false;
    }
    std::vector<u8> parts(u64(numParts) * partEntry);
    if (!readAt(mFile, partOff, parts.data(), parts.size())) {
        err = "Cannot read the RVZ partition table";
        return false;
    }
    mPartitions.resize(numParts);
    for (u32 i = 0; i < numParts; i++) {
        const u8* e = parts.data() + u64(i) * partEntry + 16;  // past the partition key
        for (int d = 0; d < 2; d++) {
            PartData& pd = mPartitions[i].data[d];
            pd.firstSector = be32(e + d * 16), pd.numSectors = be32(e + d * 16 + 4);
            pd.groupIndex = be32(e + d * 16 + 8), pd.numGroups = be32(e + d * 16 + 12);
        }
    }

    // Group table (compressed with the disc's method).
    const u32 numGroups = be32(disc.data() + 0xC4), groupTableSize = be32(disc.data() + 0xD0);
    const u64 groupOff = be64(disc.data() + 0xC8);
    std::vector<u8> in(groupTableSize), table(u64(numGroups) * 12);
    if (!readAt(mFile, groupOff, in.data(), in.size())) {
        err = "Cannot read the RVZ group table";
        return false;
    }
    if (mCompression == kCompressionNone) {
        if (in.size() < table.size()) {
            err = "Damaged RVZ group table";
            return false;
        }
        std::memcpy(table.data(), in.data(), table.size());
    } else {
        std::size_t n = 0;
        if (!decompress(in.data(), in.size(), table.data(), table.size(), n, err)) return false;
        if (n != table.size()) {
            err = "Damaged RVZ group table";
            return false;
        }
    }
    mGroups.resize(numGroups);
    for (u32 i = 0; i < numGroups; i++) {
        const u8* e = table.data() + u64(i) * 12;
        mGroups[i] = {be32(e), be32(e + 4), be32(e + 8)};
    }
    return true;
}

std::string RvzReader::gameId() const { return std::string(reinterpret_cast<const char*>(mDiscHead), 6); }

bool RvzReader::selectPartition(const std::string& gameId, std::string& err) {
    if (mPartitions.empty()) {
        err = "This RVZ has no readable game partition, which usually means it was made from an NKit image. Use an RVZ made from a full disc dump, or an extracted folder.";
        return false;
    }
    int best = -1;
    u64 bestSectors = 0;
    for (std::size_t i = 0; i < mPartitions.size(); i++) {
        const u64 sectors = u64(mPartitions[i].data[0].numSectors) + mPartitions[i].data[1].numSectors;
        if (sectors == 0) continue;
        if (!gameId.empty()) {
            mPartition = static_cast<int>(i);
            mCachedGroup = -1;
            char id[6] = {};
            std::string readErr;
            const bool okRead = read(0, id, sizeof(id), readErr);
            if (okRead && std::memcmp(id, gameId.data(), std::min<std::size_t>(gameId.size(), 6)) == 0) {
                best = static_cast<int>(i);
                break;
            }
        } else if (sectors > bestSectors) {
            best = static_cast<int>(i), bestSectors = sectors;
        }
    }
    mPartition = best;
    mCachedGroup = -1;
    if (best < 0) {
        const std::string wrong = wrongVersionMessage(this->gameId());
        err = gameId.empty() ? "No game partition in this RVZ"
              : !wrong.empty() ? wrong
                               : "This disc image is " + describeDiscId(this->gameId()) + ", not Super Mario Galaxy 2 (" + gameId + ")";
        return false;
    }
    return true;
}

bool RvzReader::loadGroup(u32 tableIndex, u32 outSize, u32 exceptionLists, u64 dataOffset, std::string& err) {
    if (tableIndex >= mGroups.size()) {
        err = "RVZ group out of range";
        return false;
    }
    mCached.assign(outSize, 0);
    const Group& g = mGroups[tableIndex];
    const u32 stored = g.dataSize & 0x7FFFFFFF;
    const bool compressed = (g.dataSize >> 31) != 0;
    if (stored == 0) {
        mCachedGroup = tableIndex;
        return true;  // an all-zero group
    }
    mInput.resize(stored);
    if (!readAt(mFile, u64(g.offsetWords) << 2, mInput.data(), stored)) {
        err = "Cannot read RVZ data (truncated file?)";
        return false;
    }
    const u8* data = mInput.data();
    std::size_t size = stored;
    if (compressed) {
        mDecoded.resize(std::size_t(mChunkSize) * 2 + g.packedSize + (1u << 20));
        if (!decompress(mInput.data(), stored, mDecoded.data(), mDecoded.size(), size, err)) return false;
        data = mDecoded.data();
    }
    // Hash exception lists: not needed, since the hashes aren't rebuilt.
    std::size_t pos = 0;
    for (u32 i = 0; i < exceptionLists; i++) {
        if (pos + 2 > size) {
            err = "Damaged RVZ exception list";
            return false;
        }
        pos += 2 + std::size_t((u32(data[pos]) << 8) | data[pos + 1]) * kExceptionSize;
    }
    if (exceptionLists && !compressed) pos = (pos + 3) & ~std::size_t(3);  // aligned when stored uncompressed
    if (pos > size) {
        err = "Damaged RVZ exception list";
        return false;
    }
    if (g.packedSize == 0) {
        if (size - pos < outSize) {
            err = "RVZ group is shorter than expected";
            return false;
        }
        std::memcpy(mCached.data(), data + pos, outSize);
    } else {
        // Packed runs: a big-endian length (top bit: generated junk, followed by its seed).
        u64 at = 0;
        const std::size_t packedEnd = std::min<std::size_t>(size, pos + g.packedSize);
        while (pos + 4 <= packedEnd && at < outSize) {
            const u32 word = be32(data + pos);
            pos += 4;
            const u32 len = word & 0x7FFFFFFF;
            if (word >> 31) {
                if (pos + 68 > size || at + len > outSize) {
                    err = "Damaged RVZ packed data";
                    return false;
                }
                JunkGenerator junk(data + pos);
                pos += 68;
                junk.skip((dataOffset + at) % kSectorTotal);
                junk.generate(mCached.data() + at, len);
            } else {
                if (pos + len > size || at + len > outSize) {
                    err = "Damaged RVZ packed data";
                    return false;
                }
                std::memcpy(mCached.data() + at, data + pos, len);
                pos += len;
            }
            at += len;
        }
    }
    mCachedGroup = tableIndex;
    return true;
}

bool RvzReader::read(u64 offset, void* dst, u64 size, std::string& err) {
    if (mPartition < 0) {
        err = "No RVZ partition selected";
        return false;
    }
    const Partition& part = mPartitions[mPartition];
    const u32 sectorsPerChunk = mChunkSize / kSectorTotal;
    const u32 listsPerChunk = std::max<u32>(1, mChunkSize / kWiiGroupTotal);
    u8* out = static_cast<u8*>(dst);
    while (size) {
        const u64 sector = offset / kSectorData;
        int d = 0;
        u64 relative = sector;
        if (relative >= part.data[0].numSectors) {
            relative -= part.data[0].numSectors;
            d = 1;
        }
        const PartData& pd = part.data[d];
        if (relative >= pd.numSectors) {
            err = "Read past the end of the RVZ partition";
            return false;
        }
        const u32 chunk = static_cast<u32>(relative / sectorsPerChunk);
        const u32 table = pd.groupIndex + chunk;
        if (mCachedGroup != table) {
            const u32 sectors = std::min<u32>(sectorsPerChunk, pd.numSectors - chunk * sectorsPerChunk);
            const u64 firstSector = (d ? part.data[0].numSectors : 0) + u64(chunk) * sectorsPerChunk;
            if (!loadGroup(table, sectors * kSectorData, listsPerChunk, firstSector * kSectorData, err)) return false;
        }
        const u64 inChunk = (relative - u64(chunk) * sectorsPerChunk) * kSectorData + offset % kSectorData;
        const u64 n = std::min<u64>(size, mCached.size() - inChunk);
        std::memcpy(out, mCached.data() + inChunk, n);
        out += n, offset += n, size -= n;
    }
    return true;
}

bool extractRvz(const fs::path& file, const fs::path& outRoot, const std::string& gameId, const std::string& expectedDolSha1,
                const std::function<void(std::size_t, std::size_t, const std::string&)>& progress, std::string& err) {
    RvzReader r;
    if (!r.open(file, err) || !r.selectPartition(gameId, err)) return false;

    u8 boot[0x440];
    if (!r.read(0, boot, sizeof(boot), err)) return false;
    const u64 dolOff = u64(be32(boot + 0x420)) << 2, fstOff = u64(be32(boot + 0x424)) << 2, fstSize = u64(be32(boot + 0x428)) << 2;

    // main.dol: its size comes from its section table.
    u8 dolHead[0x100];
    if (!r.read(dolOff, dolHead, sizeof(dolHead), err)) return false;
    u64 dolSize = 0x100;
    for (int i = 0; i < 18; i++) dolSize = std::max<u64>(dolSize, u64(be32(dolHead + i * 4)) + be32(dolHead + 0x90 + i * 4));
    std::vector<u8> dol(dolSize);
    if (!r.read(dolOff, dol.data(), dol.size(), err)) return false;
    if (!expectedDolSha1.empty()) {
        const std::string hash = sha1_hex(dol.data(), dol.size());
        if (hash != expectedDolSha1) {
            err = "main.dol does not match Super Mario Galaxy 2 (SB4E01, USA). SHA-1: " + hash;
            return false;
        }
    }

    std::vector<u8> fst(fstSize);
    if (fstSize < 12 || !r.read(fstOff, fst.data(), fst.size(), err)) {
        if (err.empty()) err = "Damaged file table";
        return false;
    }
    u8 bi2[0x2000];
    u8 appHead[0x20];
    if (!r.read(0x440, bi2, sizeof(bi2), err) || !r.read(0x2440, appHead, sizeof(appHead), err)) return false;
    std::vector<u8> apploader(0x20 + u64(be32(appHead + 0x14)) + be32(appHead + 0x18));
    if (!r.read(0x2440, apploader.data(), apploader.size(), err)) return false;

    std::error_code ec;
    auto write = [&](const fs::path& p, const void* data, std::size_t n) {
        fs::create_directories(p.parent_path(), ec);
        std::ofstream f(p, std::ios::binary | std::ios::trunc);
        f.write(static_cast<const char*>(data), static_cast<std::streamsize>(n));
        if (!f) {
            err = "Cannot write " + p.string();
            return false;
        }
        return true;
    };
    const fs::path sys = outRoot / "sys";
    fs::remove(sys / "main.dol", ec);  // stays absent until everything else is in place
    if (!write(sys / "boot.bin", boot, sizeof(boot)) || !write(sys / "bi2.bin", bi2, sizeof(bi2)) || !write(sys / "apploader.img", apploader.data(), apploader.size()) ||
        !write(sys / "fst.bin", fst.data(), fst.size())) {
        return false;
    }

    // Walk the FST: 12-byte entries, then the name table.
    const u32 count = be32(fst.data() + 8);
    const std::size_t names = u64(count) * 12;
    if (names > fst.size()) {
        err = "Damaged file table";
        return false;
    }
    std::size_t total = 0, done = 0;
    for (u32 i = 1; i < count; i++) total += fst[i * 12] == 0;
    std::vector<std::pair<u32, fs::path>> dirs{{count, outRoot / "files"}};
    std::vector<u8> buf;
    fs::create_directories(outRoot / "files", ec);
    for (u32 i = 1; i < count; i++) {
        while (dirs.size() > 1 && i >= dirs.back().first) dirs.pop_back();
        const u8* e = fst.data() + std::size_t(i) * 12;
        const std::size_t nameAt = names + (be32(e) & 0xFFFFFF);
        if (nameAt >= fst.size()) {
            err = "Damaged file table";
            return false;
        }
        const std::string name(reinterpret_cast<const char*>(&fst[nameAt]), strnlen(reinterpret_cast<const char*>(&fst[nameAt]), fst.size() - nameAt));
        if (name.empty() || name == "." || name == ".." || name.find_first_of("/\\:") != std::string::npos) {
            err = "Unsafe file name in the disc's file table";
            return false;
        }
        if (e[0]) {
            dirs.push_back({be32(e + 8), dirs.back().second / name});
            fs::create_directories(dirs.back().second, ec);
            continue;
        }
        const u64 off = u64(be32(e + 4)) << 2;
        const u32 size = be32(e + 8);
        buf.resize(size);
        if (size && !r.read(off, buf.data(), size, err)) {
            err = name + ": " + err;
            return false;
        }
        if (!write(dirs.back().second / name, buf.data(), size)) return false;
        done++;
        if (progress) progress(done, total, name);
    }
    return write(sys / "main.dol", dol.data(), dol.size());
}

}  // namespace g2c
