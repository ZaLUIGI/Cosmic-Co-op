#pragma once

// GX front end shared by the renderers: XF transform, lighting and texgen; near clipping and
// viewport mapping; primitive assembly; decoded raster (TEV/PE) state; texture source lookup.

#include "state.hpp"
#include "texture.hpp"

#include <algorithm>
#include <cstddef>

namespace g2c {

// A vertex after XF: clip-space position, lit channel colours (0..255), texgen outputs (s,t,q).
struct GxClipVert {
    f32 c[4];
    f32 col[2][4];
    f32 tc[8][3];
};

void gxTransform(const GxState& st, const GxVertex& v, GxClipVert& out);

// XF state decoded once per draw (projection, lighting channels, lights, texgens) with matrix
// caches; transform() gives bit-identical results to gxTransform() at a fraction of the cost.
class GxXform {
public:
    void setup(const GxState& st);
    void transform(const GxVertex& v, GxClipVert& out);

private:
    struct Part {
        u32 ctrl;
        bool matVtx, lit, ambVtx, attn, spot;
        u32 mask, diffFn;
        f32 mat[4], amb[4];
    };
    struct Light {
        f32 col[4], cosA[3], distK[3], pos[3], dir[3];
    };
    struct Gen {
        u32 type, row, srcGen;
        bool stq, ab11, postNorm;
        f32 post[12];
    };
    void light(u32 chan, const f32* vp, const f32* vn, const u8* vcol, f32* out) const;
    const f32* matrix(u32 idx, u32* cacheIdx, f32* cache);  // 3x4 rows at XF index*4

    const GxState* mSt = nullptr;
    u64 mVersion = 0;
    f32 mProj[6];
    bool mOrtho;
    Part mPart[2][2];  // [channel][0 colour, 1 alpha]
    Light mLight[8];
    u32 mNumGens;
    bool mDual, mNeedNormal;
    Gen mGen[8];
    u32 mPosIdx = ~0u;
    f32 mPos[12];
    f32 mNrm[9];
    u32 mTexIdx[8];
    f32 mTex[8][12];
};

// Clips triangle (a, b, c) against the near plane (z >= -w). Writes the resulting convex
// polygon (0 or 3..9 vertices) to out and returns its vertex count.
int gxClipNear(const GxClipVert& a, const GxClipVert& b, const GxClipVert& c, GxClipVert out[9]);

// EFB-space position of a clipped vertex: x, y in pixels (scissor offset applied), z in
// 24-bit depth units (unclamped) and the clip w used for the divide.
struct GxWindowPos {
    f32 x, y, z, w;
};
GxWindowPos gxWindow(const GxState& st, const GxClipVert& v, f32 offX, f32 offY);

// Calls tri(i0, i1, i2) for every triangle of a primitive with n vertices.
template <class F>
void gxForEachTriangle(GxPrim prim, std::size_t n, F&& tri) {
    switch (prim) {
    case GxPrim::Quads:
    case GxPrim::Quads2:
        for (std::size_t i = 0; i + 3 < n; i += 4) {
            tri(i, i + 1, i + 2);
            tri(i, i + 2, i + 3);
        }
        break;
    case GxPrim::Triangles:
        for (std::size_t i = 0; i + 2 < n; i += 3) tri(i, i + 1, i + 2);
        break;
    case GxPrim::TriStrip:  // every other triangle swaps two corners, so all keep the strip's winding
        for (std::size_t i = 2; i < n; i++) {
            if (i & 1) tri(i - 1, i - 2, i);
            else tri(i - 2, i - 1, i);
        }
        break;
    case GxPrim::TriFan:
        for (std::size_t i = 2; i < n; i++) tri(0, i - 1, i);
        break;
    default:
        break;
    }
}

// BP register of texture map `map` in group 0 MODE0, 1 MODE1, 2 IMAGE0, 3 IMAGE1, 4 IMAGE2,
// 5 IMAGE3, 6 TLUT.
inline u32 gxTexReg(u32 map, u32 group) { return (map < 4 ? 0x80u : 0xA0u) + group * 4 + (map & 3); }

struct GxTevStage {
    u32 texmap, texcoord, chan;
    bool texEnable;
    u32 cEnv, aEnv;
    u32 kc, ka;
    u32 ind;  // indirect command (BP 0x10 + stage), 21 bits; 0 = a plain stage
};

// Raster/TEV/PE state of a draw, decoded from BP registers.
struct GxRasterState {
    u32 numStages;
    GxTevStage stage[16];
    u32 swap[4][4];
    u32 alphaRef[2], alphaComp[2], alphaLogic;
    bool zEnable, zUpdate;
    u32 zFunc;
    bool blendEnable, blendSub, colorUpdate, alphaUpdate, logicEnable;
    u32 blendSrc, blendDst, logicOp;
    bool hasAlpha;  // EFB pixel format RGBA6_Z24
    bool dstAlphaEnable;  // BP 0x42: the EFB's alpha gets this constant instead of the blended result
    u32 dstAlphaValue;
    bool blendUsesSrcAlpha() const { return blendEnable && !blendSub && (blendSrc == 4 || blendSrc == 5 || blendDst == 4 || blendDst == 5); }
    // The GPU backend replaces the shader's alpha, unless the blend still needs it; then only a
    // constant of zero can be done (with blend factors). Other constants stay unsupported there.
    bool dstAlphaConst() const { return dstAlphaEnable && alphaUpdate && hasAlpha && !blendUsesSrcAlpha(); }
    bool dstAlphaZero() const { return dstAlphaEnable && alphaUpdate && hasAlpha && blendUsesSrcAlpha() && dstAlphaValue == 0; }
    // Z textures (BP 0xF4/0xF5): the last texture sampled replaces (op 2) or offsets (op 1)
    // the pixel's depth. Type 0 U8, 1 U16, 2 U24.
    u32 ztexOp, ztexType, ztexBias;
    s32 scLeft, scTop, scRight, scBottom;  // inclusive, EFB pixels
    f32 offX, offY;
    u32 numTexGens;
    u32 cullMode;      // GEN_MODE bits 14-15 as the hardware has them: 0 none, 1 back faces, 2 front faces, 3 all
    u32 numIndStages;  // GEN_MODE: indirect texture lookups (0..4)
    u32 iref;          // BP 0x27: per indirect stage, texture map | coordinate << 3 (6 bits each)
    bool anyIndirect() const;  // some active stage has an indirect command
    bool texUsed[8];
    u32 texMode0[8];
    f32 tcScale[8][2];  // SU_SSIZE/SU_TSIZE: normalized coordinate -> texels

    void decode(const GxState& st);
    // When the SU scale of a stage's coordinate was never set, use the texture's size
    // (texSize[map] = {w, h}).
    void fixTexScale(const GxState& st, const u32 texSize[8][2]);
};

// Where a texture map's image lives and how to recognise it.
struct GxTexSource {
    u32 addr, w, h, fmt, tlut;
    bool ci;
    u64 key;           // identity (address, format, size, palette slot)
    const u8* pal;     // TLUT in TMEM for CI formats
    u32 tlutFmt;
    u32 levels;        // mip levels stored after the base image (1 = no mipmaps)

    // Guest address of mip level `lvl` and its size.
    u32 levelAddr(u32 lvl) const;
    u32 levelW(u32 lvl) const { return std::max(1u, w >> lvl); }
    u32 levelH(u32 lvl) const { return std::max(1u, h >> lvl); }

    static GxTexSource of(const GxState& st, u32 map);
    // Content hash of the image (and palette); changes whenever it must be decoded again.
    u64 hash(const WiiMemory& mem) const;
};

// GxTexSource::hash of a texture's bytes held on the host (a palette-less texture whose bytes are
// all in one host range hashes the same), for matching textures from disc files.
u64 hashTextureBytes(const u8* p, u32 size);

}  // namespace g2c
