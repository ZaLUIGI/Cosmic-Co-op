#pragma once

// Software reference implementation of the GX pipeline (rasterizer, TEV, PE blend/depth, EFB
// copies) on top of the shared XF front end. It defines correct output for the GPU backend
// and lets frames be inspected headlessly.

#include "backend.hpp"
#include "common.hpp"

#include <unordered_map>
#include <vector>

namespace g2c {

class SoftRenderer : public GxBackend {
public:
    explicit SoftRenderer(WiiMemory& mem);

    const char* name() const override { return "software"; }
    void draw(const GxState& st, GxPrim prim, GxVertices verts) override;
    void bpWritten(const GxState& st, u32 reg) override;
    u32 peek(u32 x, u32 y, bool z) override;
    void poke(u32 x, u32 y, bool z, u32 value) override;

    u64 pixelsShaded = 0;

private:
    struct Texture {
        std::vector<u32> px;
        u32 w = 0, h = 0;
        u64 hash = 0;
        u64 validFrame = ~0ull;
    };
    struct ScreenVert {
        f32 x, y, z, invw;
        f32 col[2][4];
        f32 tc[8][3];     // pre-divided by w
    };
    struct DrawState : GxRasterState {
        const Texture* tex[8];
    };

    void triangle(const GxState& st, const DrawState& ds, const GxClipVert& a, const GxClipVert& b, const GxClipVert& c);
    void rasterize(const DrawState& ds, const ScreenVert& a, const ScreenVert& b, const ScreenVert& c);
    void shadePixel(const DrawState& ds, u32 x, u32 y, const ScreenVert& p);
    const Texture* texture(const GxState& st, u32 map);
    u32 sample(const DrawState& ds, u32 map, f32 s, f32 t) const;
    void efbCopy(const GxState& st);

    std::vector<u32> mColor;  // EFB colour, packRgba
    std::vector<u32> mDepth;  // EFB depth, 24-bit
    s32 mTevReg[4][4] = {};   // PREV, REG0, REG1, REG2 (r,g,b,a), signed 11-bit
    s32 mKonst[4][4] = {};
    std::unordered_map<u64, Texture> mTextures;
    u64 mFrameSerial = 0;
};

}  // namespace g2c
