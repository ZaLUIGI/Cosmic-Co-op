#pragma once

// GX texture formats: tiled big-endian decode to RGBA8 (for sampling) and encode (EFB copies).

#include "memory.hpp"

#include <functional>
#include <vector>

namespace g2c {

// RGBA8 pixel packed little-endian (byte 0 = R): matches SDL_PIXELFORMAT_ABGR8888 and PNG order.
inline u32 packRgba(u32 r, u32 g, u32 b, u32 a) { return r | (g << 8) | (b << 16) | (a << 24); }
inline u32 chR(u32 p) { return p & 0xFF; }
inline u32 chG(u32 p) { return (p >> 8) & 0xFF; }
inline u32 chB(u32 p) { return (p >> 16) & 0xFF; }
inline u32 chA(u32 p) { return p >> 24; }

enum TexFmt : u32 { I4 = 0, I8 = 1, IA4 = 2, IA8 = 3, RGB565 = 4, RGB5A3 = 5, RGBA8 = 6, C4 = 8, C8 = 9, C14X2 = 10, CMPR = 14 };

// Size in bytes of a w x h texture of the given format (padded to whole blocks).
u32 textureByteSize(u32 w, u32 h, u32 fmt);

// Decodes a texture from guest memory (virtual address) into w*h RGBA8 pixels.
// tlut points at big-endian 16-bit palette entries (C4/C8/C14X2), tlutFmt 0 IA8, 1 RGB565, 2 RGB5A3.
void decodeTexture(const WiiMemory& mem, u32 addr, u32 w, u32 h, u32 fmt, const u8* tlut, u32 tlutFmt,
                   std::vector<u32>& out);
// Same, from a host buffer holding the tiled texture (srcSize bytes).
void decodeTextureBytes(const u8* src, std::size_t srcSize, u32 w, u32 h, u32 fmt, const u8* tlut, u32 tlutFmt,
                        std::vector<u32>& out);

// EFB copy target formats (BP 0x52 "real" format; intensity variants pre-mapped by the caller).
enum CopyFmt : u32 {
    CF_R4 = 0, CF_R8_1 = 1, CF_RA4 = 2, CF_RA8 = 3, CF_RGB565 = 4, CF_RGB5A3 = 5, CF_RGBA8 = 6,
    CF_A8 = 7, CF_R8 = 8, CF_G8 = 9, CF_B8 = 10, CF_RG8 = 11, CF_GB8 = 12,
    CF_I4 = 0x100, CF_I8, CF_IA4, CF_IA8,
};

// Writes a w x h texture to guest memory, fetching source pixels with px(x, y).
// strideBytes is the distance between block rows (BP 0x4D * 32).
void encodeTexture(WiiMemory& mem, u32 addr, u32 w, u32 h, u32 copyFmt, u32 strideBytes,
                   const std::function<u32(u32, u32)>& px);

}  // namespace g2c
