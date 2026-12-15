#pragma once

// GX hardware state as written through the command stream: CP (vertex loader), XF (transform
// unit memory and registers) and BP (raster/TEV/PE registers), plus texture memory for TLUTs.

#include "memory.hpp"

#include <array>
#include <bit>
#include <memory>
#include <span>
#include <vector>

namespace g2c {

inline f32 asFloat(u32 v) { return std::bit_cast<f32>(v); }

struct GxState {
    std::array<u32, 0x100> cp{};       // CP registers by address (0x30 MATINDEX_A ... 0xBF strides)
    std::array<u32, 0x1000> xfMem{};   // XF memory words 0x0000-0x0FFF (matrices, lights)
    std::array<u32, 0x100> xfReg{};    // XF registers 0x1000-0x10FF
    std::array<u32, 0x100> bp{};       // BP registers (24-bit values)
    std::vector<u8> tmem = std::vector<u8>(0x100000);  // texture memory (TLUTs)
    u32 bpMask = 0xFFFFFF;
    // Bumped whenever XF / BP state actually changes, so renderers can reuse per-draw setup.
    u64 xfVersion = 1;
    u64 xfRegsVersion = 1;  // bumped only for XF registers and light memory, not matrices
    u64 bpVersion = 1;

    // CP helpers
    u32 vcdLo() const { return cp[0x50]; }
    u32 vcdHi() const { return cp[0x60]; }
    u32 arrayBase(u32 i) const { return cp[0xA0 + i] & 0x3FFFFFFFu; }
    u32 arrayStride(u32 i) const { return cp[0xB0 + i] & 0xFF; }

    f32 xfRegF(u32 i) const { return asFloat(xfReg[i]); }
    f32 xfMemF(u32 i) const { return asFloat(xfMem[i & 0xFFF]); }
};

// One vertex as produced by the vertex loader (model space, before XF).
struct GxVertex {
    f32 pos[3] = {0, 0, 0};
    f32 nrm[3] = {0, 0, 1};
    u8 col[2][4] = {{255, 255, 255, 255}, {255, 255, 255, 255}};
    f32 tex[8][2] = {};
    u8 pnmtx = 0;
    u8 texmtx[8] = {};
    bool hasNormal = false;
    bool hasColor[2] = {false, false};
};

// The vertices of one draw. They belong to the caller and are only valid during the call.
using GxVertices = std::span<const GxVertex>;

enum class GxPrim : u8 { Quads = 0, Quads2 = 1, Triangles = 2, TriStrip = 3, TriFan = 4, Lines = 5, LineStrip = 6, Points = 7 };

// The decoded vertices of one primitive sequence of a display list (the vertex cache): shared by the
// parser's cache, the worker's queue and the renderer. Immutable once made; ids are never reused.
struct GxVtxBlock {
    u64 id = 0;
    u32 count = 0;                   // vertices
    bool reused = false;             // kept by the parser: it may come again
    std::vector<u32> runs;           // prim << 24 | vertices, as GxRenderer::drawRuns takes them
    std::unique_ptr<u32[]> words;    // count GxVertex, as decodeVertices writes them (not cleared first)
    GxVertex* data() const { return reinterpret_cast<GxVertex*>(words.get()); }
    GxVertices verts() const { return GxVertices(data(), count); }
};

}  // namespace g2c
