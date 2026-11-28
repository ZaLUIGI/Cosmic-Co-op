#include "png_read.hpp"

#include <algorithm>
#include <array>
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace g2c {

namespace {

// ---- inflate (RFC 1951): stored, fixed and dynamic Huffman blocks ----

struct BitReader {
    const u8* p;
    std::size_t n, pos = 0;
    u32 bitBuf = 0, bitCount = 0;
    bool bad = false;
    u32 bits(u32 count) {
        while (bitCount < count) {
            if (pos >= n) {
                bad = true;
                return 0;
            }
            bitBuf |= static_cast<u32>(p[pos++]) << bitCount;
            bitCount += 8;
        }
        const u32 v = bitBuf & ((count == 32 ? 0 : (1u << count)) - 1);
        bitBuf >>= count, bitCount -= count;
        return v;
    }
    void alignByte() { bitBuf >>= bitCount % 8, bitCount -= bitCount % 8; }
};

// A canonical Huffman code: counts per length and symbols in code order.
struct Huffman {
    std::array<u16, 16> count{};
    std::vector<u16> symbol;
    bool build(const u8* lengths, u32 n) {
        count.fill(0);
        for (u32 i = 0; i < n; i++) count[lengths[i]]++;
        count[0] = 0;
        std::array<u16, 16> offs{};
        for (u32 l = 1; l < 16; l++) offs[l] = static_cast<u16>(offs[l - 1] + count[l - 1]);
        symbol.assign(n, 0);
        for (u32 i = 0; i < n; i++)
            if (lengths[i]) symbol[offs[lengths[i]]++] = static_cast<u16>(i);
        return true;
    }
    int decode(BitReader& br) const {
        int code = 0, first = 0, index = 0;
        for (u32 l = 1; l < 16; l++) {
            code |= static_cast<int>(br.bits(1));
            if (br.bad) return -1;
            const int c = count[l];
            if (code - c < first) return symbol[index + (code - first)];
            index += c, first += c;
            first <<= 1, code <<= 1;
        }
        return -1;
    }
};

const u16 kLenBase[29] = {3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258};
const u8 kLenExtra[29] = {0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0};
const u16 kDistBase[30] = {1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577};
const u8 kDistExtra[30] = {0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13};

bool inflateBlock(BitReader& br, std::vector<u8>& out, const Huffman& lit, const Huffman& dist) {
    for (;;) {
        const int sym = lit.decode(br);
        if (sym < 0) return false;
        if (sym < 256) {
            out.push_back(static_cast<u8>(sym));
        } else if (sym == 256) {
            return true;
        } else {
            const int li = sym - 257;
            if (li >= 29) return false;
            const u32 len = kLenBase[li] + br.bits(kLenExtra[li]);
            const int ds = dist.decode(br);
            if (ds < 0 || ds >= 30) return false;
            const u32 d = kDistBase[ds] + br.bits(kDistExtra[ds]);
            if (br.bad || d > out.size()) return false;
            const std::size_t from = out.size() - d;
            for (u32 i = 0; i < len; i++) out.push_back(out[from + i]);
        }
    }
}

bool inflate(const u8* data, std::size_t size, std::vector<u8>& out) {
    if (size < 2 || (data[0] & 0x0F) != 8 || ((data[0] << 8) | data[1]) % 31 != 0) return false;  // zlib header
    BitReader br{data + 2, size - 2};
    for (;;) {
        const u32 last = br.bits(1), type = br.bits(2);
        if (br.bad) return false;
        if (type == 0) {
            br.alignByte();
            const u32 len = br.bits(16), nlen = br.bits(16);
            if (br.bad || (len ^ 0xFFFF) != nlen) return false;
            if (br.pos + len > br.n) return false;
            out.insert(out.end(), br.p + br.pos, br.p + br.pos + len);
            br.pos += len;
        } else if (type == 1) {
            static Huffman fixedLit, fixedDist;
            static bool built = false;
            if (!built) {
                u8 l[288];
                for (int i = 0; i < 144; i++) l[i] = 8;
                for (int i = 144; i < 256; i++) l[i] = 9;
                for (int i = 256; i < 280; i++) l[i] = 7;
                for (int i = 280; i < 288; i++) l[i] = 8;
                fixedLit.build(l, 288);
                u8 d[30];
                for (int i = 0; i < 30; i++) d[i] = 5;
                fixedDist.build(d, 30);
                built = true;
            }
            if (!inflateBlock(br, out, fixedLit, fixedDist)) return false;
        } else if (type == 2) {
            const u32 hlit = br.bits(5) + 257, hdist = br.bits(5) + 1, hclen = br.bits(4) + 4;
            static const u8 order[19] = {16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15};
            u8 cl[19] = {};
            for (u32 i = 0; i < hclen; i++) cl[order[i]] = static_cast<u8>(br.bits(3));
            Huffman clh;
            clh.build(cl, 19);
            u8 lens[320] = {};
            for (u32 i = 0; i < hlit + hdist;) {
                const int sym = clh.decode(br);
                if (sym < 0) return false;
                if (sym < 16) {
                    lens[i++] = static_cast<u8>(sym);
                } else {
                    u32 rep = 0;
                    u8 val = 0;
                    if (sym == 16) {
                        if (i == 0) return false;
                        val = lens[i - 1], rep = 3 + br.bits(2);
                    } else if (sym == 17) {
                        rep = 3 + br.bits(3);
                    } else {
                        rep = 11 + br.bits(7);
                    }
                    if (i + rep > hlit + hdist) return false;
                    while (rep--) lens[i++] = val;
                }
            }
            Huffman lit, dist;
            lit.build(lens, hlit);
            dist.build(lens + hlit, hdist);
            if (!inflateBlock(br, out, lit, dist)) return false;
        } else {
            return false;
        }
        if (last) return true;
    }
}

u32 be32(const u8* p) { return (static_cast<u32>(p[0]) << 24) | (p[1] << 16) | (p[2] << 8) | p[3]; }

bool fail(std::string* err, const char* why) {
    if (err) *err = why;
    return false;
}

}  // namespace

bool decodePng(const std::vector<u8>& file, u32& w, u32& h, std::vector<u32>& rgba, std::string* err) {
    static const u8 kSig[8] = {0x89, 'P', 'N', 'G', '\r', '\n', 0x1A, '\n'};
    if (file.size() < 8 + 25 || std::memcmp(file.data(), kSig, 8) != 0) return fail(err, "not a PNG");
    u32 depth = 0, type = 0, interlace = 0;
    std::vector<u8> idat;
    std::array<u32, 256> palette{};
    u32 palCount = 0;
    bool haveTrnsKey = false;
    u32 trnsKey[3] = {};
    w = h = 0;
    for (std::size_t pos = 8; pos + 12 <= file.size();) {
        const u32 len = be32(&file[pos]);
        if (pos + 12 + static_cast<std::size_t>(len) > file.size()) return fail(err, "truncated chunk");
        const u8* type4 = &file[pos + 4];
        const u8* d = &file[pos + 8];
        if (!std::memcmp(type4, "IHDR", 4) && len >= 13) {
            w = be32(d), h = be32(d + 4), depth = d[8], type = d[9], interlace = d[12];
        } else if (!std::memcmp(type4, "PLTE", 4)) {
            palCount = std::min<u32>(len / 3, 256);
            for (u32 i = 0; i < palCount; i++) palette[i] = d[i * 3] | (d[i * 3 + 1] << 8) | (d[i * 3 + 2] << 16) | 0xFF000000u;
        } else if (!std::memcmp(type4, "tRNS", 4)) {
            if (type == 3) {
                for (u32 i = 0; i < len && i < 256; i++) palette[i] = (palette[i] & 0x00FFFFFFu) | (static_cast<u32>(d[i]) << 24);
            } else if (type == 0 && len >= 2) {
                haveTrnsKey = true, trnsKey[0] = (d[0] << 8) | d[1];
            } else if (type == 2 && len >= 6) {
                haveTrnsKey = true;
                for (int c = 0; c < 3; c++) trnsKey[c] = (d[c * 2] << 8) | d[c * 2 + 1];
            }
        } else if (!std::memcmp(type4, "IDAT", 4)) {
            idat.insert(idat.end(), d, d + len);
        } else if (!std::memcmp(type4, "IEND", 4)) {
            break;
        }
        pos += 12 + len;
    }
    if (!w || !h || w > 16384 || h > 16384) return fail(err, "bad size");
    if (interlace) return fail(err, "interlaced PNGs aren't read; save it without interlacing");
    u32 channels = 0;
    switch (type) {
    case 0: channels = 1; break;
    case 2: channels = 3; break;
    case 3: channels = 1; break;
    case 4: channels = 2; break;
    case 6: channels = 4; break;
    default: return fail(err, "unknown colour type");
    }
    const bool okDepth = type == 3 ? (depth == 1 || depth == 2 || depth == 4 || depth == 8) : type == 0 ? (depth == 1 || depth == 2 || depth == 4 || depth == 8 || depth == 16) : (depth == 8 || depth == 16);
    if (!okDepth) return fail(err, "unsupported bit depth");
    std::vector<u8> raw;
    raw.reserve(static_cast<std::size_t>(w) * h * channels * (depth == 16 ? 2 : 1) + h);
    if (!inflate(idat.data(), idat.size(), raw)) return fail(err, "bad compressed data");
    const std::size_t bitsPerPixel = static_cast<std::size_t>(channels) * depth;
    const std::size_t stride = (bitsPerPixel * w + 7) / 8;
    const std::size_t bpp = std::max<std::size_t>(1, bitsPerPixel / 8);  // filter unit
    if (raw.size() < (stride + 1) * h) return fail(err, "too little image data");
    std::vector<u8> prev(stride, 0), cur(stride);
    rgba.assign(static_cast<std::size_t>(w) * h, 0);
    for (u32 y = 0; y < h; y++) {
        const u8* line = &raw[y * (stride + 1)];
        const u8 filter = line[0];
        for (std::size_t i = 0; i < stride; i++) {
            const int a = i >= bpp ? cur[i - bpp] : 0, b = prev[i], c = i >= bpp ? prev[i - bpp] : 0;
            int v = line[1 + i];
            switch (filter) {
            case 0: break;
            case 1: v += a; break;
            case 2: v += b; break;
            case 3: v += (a + b) / 2; break;
            case 4: {
                const int p = a + b - c, pa = std::abs(p - a), pb = std::abs(p - b), pc = std::abs(p - c);
                v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
                break;
            }
            default: return fail(err, "bad filter");
            }
            cur[i] = static_cast<u8>(v);
        }
        for (u32 x = 0; x < w; x++) {
            auto sample = [&](u32 ch) -> u32 {  // channel `ch` of pixel x, at its own depth
                if (depth == 8) return cur[x * channels + ch];
                if (depth == 16) return (cur[(x * channels + ch) * 2] << 8) | cur[(x * channels + ch) * 2 + 1];
                const std::size_t bit = static_cast<std::size_t>(x) * depth;
                return (cur[bit / 8] >> (8 - depth - bit % 8)) & ((1u << depth) - 1);
            };
            auto to8 = [&](u32 v) -> u32 { return depth == 16 ? v >> 8 : depth == 8 ? v : v * 255 / ((1u << depth) - 1); };
            u32 px = 0;
            if (type == 3) {
                const u32 i = sample(0);
                px = i < 256 ? palette[i] : 0;
            } else if (type == 0) {
                const u32 v = sample(0), g = to8(v);
                px = g | (g << 8) | (g << 16) | ((haveTrnsKey && v == trnsKey[0]) ? 0u : 0xFF000000u);
            } else if (type == 4) {
                const u32 g = to8(sample(0));
                px = g | (g << 8) | (g << 16) | (to8(sample(1)) << 24);
            } else if (type == 2) {
                const u32 r = sample(0), g = sample(1), b = sample(2);
                const bool clear = haveTrnsKey && r == trnsKey[0] && g == trnsKey[1] && b == trnsKey[2];
                px = to8(r) | (to8(g) << 8) | (to8(b) << 16) | (clear ? 0u : 0xFF000000u);
            } else {
                px = to8(sample(0)) | (to8(sample(1)) << 8) | (to8(sample(2)) << 16) | (to8(sample(3)) << 24);
            }
            rgba[static_cast<std::size_t>(y) * w + x] = px;
        }
        std::swap(prev, cur);
    }
    return true;
}

bool readPng(const std::string& path, u32& w, u32& h, std::vector<u32>& rgba, std::string* err) {
    std::FILE* f = std::fopen(path.c_str(), "rb");
    if (!f) return fail(err, "can't open the file");
    std::vector<u8> file;
    u8 buf[65536];
    for (std::size_t n; (n = std::fread(buf, 1, sizeof(buf), f)) > 0;) file.insert(file.end(), buf, buf + n);
    std::fclose(f);
    return decodePng(file, w, h, rgba, err);
}

}  // namespace g2c
