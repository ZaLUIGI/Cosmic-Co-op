#include "texture.hpp"

namespace g2c {

namespace {

struct Block {
    u32 w, h, bytes;
};

Block blockOf(u32 fmt) {
    switch (fmt) {
    case I4: case C4: case CMPR: return {8, 8, 32};
    case I8: case IA4: case C8: return {8, 4, 32};
    case RGBA8: return {4, 4, 64};
    default: return {4, 4, 32};  // IA8, RGB565, RGB5A3, C14X2
    }
}

u32 x4(u32 v) { return (v << 4) | v; }
u32 x5(u32 v) { return (v << 3) | (v >> 2); }
u32 x6(u32 v) { return (v << 2) | (v >> 4); }
u32 x3(u32 v) { return (v << 5) | (v << 2) | (v >> 1); }

u32 fromRgb565(u16 v) { return packRgba(x5(v >> 11), x6((v >> 5) & 0x3F), x5(v & 0x1F), 255); }
u32 fromRgb5a3(u16 v) {
    if (v & 0x8000) {
        return packRgba(x5((v >> 10) & 0x1F), x5((v >> 5) & 0x1F), x5(v & 0x1F), 255);
    }
    return packRgba(x4((v >> 8) & 0xF), x4((v >> 4) & 0xF), x4(v & 0xF), x3((v >> 12) & 7));
}
u32 fromIa8(u16 v) {
    const u32 i = v & 0xFF;
    return packRgba(i, i, i, v >> 8);
}
u32 fromTlut(const u8* tlut, u32 fmt, u32 index) {
    if (!tlut) {
        return packRgba(index, index, index, 255);
    }
    const u16 v = static_cast<u16>((tlut[index * 2] << 8) | tlut[index * 2 + 1]);
    return fmt == 0 ? fromIa8(v) : fmt == 1 ? fromRgb565(v) : fromRgb5a3(v);
}

u32 lerpPx(u32 a, u32 b, u32 wa, u32 wb, u32 div) {
    return packRgba((chR(a) * wa + chR(b) * wb) / div, (chG(a) * wa + chG(b) * wb) / div, (chB(a) * wa + chB(b) * wb) / div, 255);
}

}  // namespace

u32 textureByteSize(u32 w, u32 h, u32 fmt) {
    const Block b = blockOf(fmt);
    return ((w + b.w - 1) / b.w) * ((h + b.h - 1) / b.h) * b.bytes;
}

void decodeTexture(const WiiMemory& mem, u32 addr, u32 w, u32 h, u32 fmt, const u8* tlut, u32 tlutFmt, std::vector<u32>& out) {
    const u32 size = textureByteSize(w, h, fmt);
    if (!mem.isMapped(addr, size)) {
        out.assign(static_cast<std::size_t>(w) * h, 0);
        return;
    }
    std::vector<u8> src(size);
    mem.copy_out(src.data(), addr, size);
    decodeTextureBytes(src.data(), src.size(), w, h, fmt, tlut, tlutFmt, out);
}

void decodeTextureBytes(const u8* srcData, std::size_t srcSize, u32 w, u32 h, u32 fmt, const u8* tlut, u32 tlutFmt, std::vector<u32>& out) {
    out.assign(static_cast<std::size_t>(w) * h, 0);
    const Block b = blockOf(fmt);
    const u32 bw = (w + b.w - 1) / b.w, bh = (h + b.h - 1) / b.h;
    const u32 size = bw * bh * b.bytes;
    if (srcSize < size) {
        return;
    }
    const std::vector<u8> src(srcData, srcData + size);
    auto put = [&](u32 x, u32 y, u32 px) {
        if (x < w && y < h) {
            out[static_cast<std::size_t>(y) * w + x] = px;
        }
    };
    const u8* p = src.data();
    for (u32 by = 0; by < bh; by++) {
        for (u32 bx = 0; bx < bw; bx++, p += b.bytes) {
            const u32 x0 = bx * b.w, y0 = by * b.h;
            switch (fmt) {
            case I4:
            case C4:
                for (u32 i = 0; i < 64; i++) {
                    const u32 v = (p[i / 2] >> ((i & 1) ? 0 : 4)) & 0xF;
                    put(x0 + i % 8, y0 + i / 8, fmt == I4 ? packRgba(x4(v), x4(v), x4(v), x4(v)) : fromTlut(tlut, tlutFmt, v));
                }
                break;
            case I8:
            case C8:
                for (u32 i = 0; i < 32; i++) {
                    put(x0 + i % 8, y0 + i / 8, fmt == I8 ? packRgba(p[i], p[i], p[i], p[i]) : fromTlut(tlut, tlutFmt, p[i]));
                }
                break;
            case IA4:
                for (u32 i = 0; i < 32; i++) {
                    const u32 in = x4(p[i] & 0xF);
                    put(x0 + i % 8, y0 + i / 8, packRgba(in, in, in, x4(p[i] >> 4)));
                }
                break;
            case IA8:
            case RGB565:
            case RGB5A3:
            case C14X2:
                for (u32 i = 0; i < 16; i++) {
                    const u16 v = static_cast<u16>((p[i * 2] << 8) | p[i * 2 + 1]);
                    const u32 px = fmt == IA8 ? fromIa8(v) : fmt == RGB565 ? fromRgb565(v) : fmt == RGB5A3 ? fromRgb5a3(v) : fromTlut(tlut, tlutFmt, v & 0x3FFF);
                    put(x0 + i % 4, y0 + i / 4, px);
                }
                break;
            case RGBA8:
                for (u32 i = 0; i < 16; i++) {
                    put(x0 + i % 4, y0 + i / 4, packRgba(p[i * 2 + 1], p[32 + i * 2], p[32 + i * 2 + 1], p[i * 2]));
                }
                break;
            case CMPR:
                for (u32 s = 0; s < 4; s++) {
                    const u8* q = p + s * 8;
                    const u16 c0 = static_cast<u16>((q[0] << 8) | q[1]), c1 = static_cast<u16>((q[2] << 8) | q[3]);
                    u32 pal[4];
                    pal[0] = fromRgb565(c0);
                    pal[1] = fromRgb565(c1);
                    if (c0 > c1) {
                        pal[2] = lerpPx(pal[0], pal[1], 2, 1, 3);
                        pal[3] = lerpPx(pal[0], pal[1], 1, 2, 3);
                    } else {
                        pal[2] = lerpPx(pal[0], pal[1], 1, 1, 2);
                        // Transparent, but with the average colour (unlike DXT1's transparent black):
                        // materials that ignore alpha show it, and black there drew black seams
                        // along the edges of tiled textures (Clockwork Ruins, World Map planets).
                        pal[3] = pal[2] & 0x00FFFFFFu;
                    }
                    const u32 bits = (u32(q[4]) << 24) | (u32(q[5]) << 16) | (u32(q[6]) << 8) | q[7];
                    const u32 sx = x0 + (s & 1) * 4, sy = y0 + (s >> 1) * 4;
                    for (u32 i = 0; i < 16; i++) {
                        put(sx + i % 4, sy + i / 4, pal[(bits >> (30 - i * 2)) & 3]);
                    }
                }
                break;
            default:
                break;
            }
        }
    }
}

void encodeTexture(WiiMemory& mem, u32 addr, u32 w, u32 h, u32 cf, u32 stride, const std::function<u32(u32, u32)>& px) {
    auto luma = [](u32 p) {
        const u32 y = (66 * chR(p) + 129 * chG(p) + 25 * chB(p) + 128) / 256 + 16;
        return y > 255 ? 255u : y;
    };
    u32 texFmt = RGBA8;
    switch (cf) {
    case CF_R4: case CF_I4: texFmt = I4; break;
    case CF_RA4: case CF_IA4: texFmt = IA4; break;
    case CF_RA8: case CF_IA8: case CF_RG8: case CF_GB8: texFmt = IA8; break;
    case CF_RGB565: texFmt = RGB565; break;
    case CF_RGB5A3: texFmt = RGB5A3; break;
    case CF_RGBA8: texFmt = RGBA8; break;
    default: texFmt = I8; break;  // R8, A8, G8, B8, I8
    }
    const Block b = blockOf(texFmt);
    const u32 bw = (w + b.w - 1) / b.w, bh = (h + b.h - 1) / b.h;
    if (stride == 0) {
        stride = bw * b.bytes;
    }
    std::vector<u8> blk(b.bytes);
    auto get = [&](u32 x, u32 y) { return px(x < w ? x : w - 1, y < h ? y : h - 1); };
    auto chan8 = [&](u32 p) -> u32 {
        switch (cf) {
        case CF_A8: return chA(p);
        case CF_G8: return chG(p);
        case CF_B8: return chB(p);
        case CF_I8: return luma(p);
        default: return chR(p);
        }
    };
    for (u32 by = 0; by < bh; by++) {
        for (u32 bx = 0; bx < bw; bx++) {
            const u32 x0 = bx * b.w, y0 = by * b.h;
            for (u32 i = 0; i < b.w * b.h; i++) {
                const u32 p = get(x0 + i % b.w, y0 + i / b.w);
                switch (texFmt) {
                case I4: {
                    const u32 v = (cf == CF_I4 ? luma(p) : chR(p)) >> 4;
                    if (i & 1) blk[i / 2] = static_cast<u8>((blk[i / 2] & 0xF0) | v);
                    else blk[i / 2] = static_cast<u8>(v << 4);
                    break;
                }
                case I8: blk[i] = static_cast<u8>(chan8(p)); break;
                case IA4: blk[i] = static_cast<u8>(((chA(p) >> 4) << 4) | ((cf == CF_IA4 ? luma(p) : chR(p)) >> 4)); break;
                case IA8: {
                    u32 hi = chA(p), lo = cf == CF_IA8 ? luma(p) : chR(p);
                    if (cf == CF_RG8) { hi = chG(p); lo = chR(p); }
                    if (cf == CF_GB8) { hi = chB(p); lo = chG(p); }
                    blk[i * 2] = static_cast<u8>(hi);
                    blk[i * 2 + 1] = static_cast<u8>(lo);
                    break;
                }
                case RGB565: {
                    const u32 v = ((chR(p) >> 3) << 11) | ((chG(p) >> 2) << 5) | (chB(p) >> 3);
                    blk[i * 2] = static_cast<u8>(v >> 8);
                    blk[i * 2 + 1] = static_cast<u8>(v);
                    break;
                }
                case RGB5A3: {
                    u32 v;
                    if (chA(p) >= 0xE0) {
                        v = 0x8000 | ((chR(p) >> 3) << 10) | ((chG(p) >> 3) << 5) | (chB(p) >> 3);
                    } else {
                        v = ((chA(p) >> 5) << 12) | ((chR(p) >> 4) << 8) | ((chG(p) >> 4) << 4) | (chB(p) >> 4);
                    }
                    blk[i * 2] = static_cast<u8>(v >> 8);
                    blk[i * 2 + 1] = static_cast<u8>(v);
                    break;
                }
                default:  // RGBA8: AR pairs then GB pairs
                    blk[i * 2] = static_cast<u8>(chA(p));
                    blk[i * 2 + 1] = static_cast<u8>(chR(p));
                    blk[32 + i * 2] = static_cast<u8>(chG(p));
                    blk[32 + i * 2 + 1] = static_cast<u8>(chB(p));
                    break;
                }
            }
            const u32 dst = addr + by * stride + bx * b.bytes;
            if (mem.isMapped(dst, b.bytes)) {
                mem.copy_in(dst, blk.data(), b.bytes);
            }
        }
    }
}

}  // namespace g2c
