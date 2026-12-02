#pragma once

// Texture repainting for the playable characters (characters.hpp), done on the textures of the
// player's own disc as they sit in guest memory (CMPR, S3TC-like: each 4x4 block has two RGB565 end
// colours and 2-bit picks between them).

#include "memory.hpp"

#include <functional>
#include <vector>

namespace g2c {

// Repaints a w x h CMPR texture pixel by pixel (f(x, y, rgba)) and encodes it again.
void cmprRepaint(u8* data, u32 w, u32 h, const std::function<u32(u32 x, u32 y, u32 rgba)>& f);
// Repaints only each 4x4 block's two end colours (f(x, y, rgba) at the block's centre) and keeps its
// picks: the texture's edges and blends stay as the disc has them (a full re-encode loses them at
// colour borders: jagged, spiky fringes). For per-colour repaints (power-up swaps); a block's mode
// (opaque, or with transparent texels) is kept.
void cmprRepaintEnds(u8* data, u32 w, u32 h, const std::function<u32(u32 x, u32 y, u32 rgba)>& f);

// A new cap emblem: inside the largest white area of the cap texture that isn't most of the texture
// (the oval around the M or the L), the old letter is painted out with the oval's white and `glyph` is drawn in `ink` (with an
// `outline` colour around it when outline's alpha isn't 0). Glyphs are polylines in the oval's
// space (-1..1 on both axes, y down). Returns false if no oval was found.
struct Glyph {
    std::vector<std::vector<std::pair<float, float>>> strokes;
    float width;  // stroke width, in oval half-heights
};
// `oval`: when valid, used as is (the power-up variants of a cap share the normal cap's layout but
// may be white all over); otherwise found and returned.
struct Oval {
    float cx = 0, cy = 0, rx = 0, ry = 0;
    bool valid = false;
};
bool cmprDrawEmblem(u8* data, u32 w, u32 h, const Glyph& glyph, u32 ink, u32 outline, Oval& oval);

// Yoshi's colours (Qol::YoshiColor order; 0 is his own green) and one pixel repainted in one.
extern const u8 kYoshiColours[13][3];
u32 yoshiPaint(u32 px, int colour);

}  // namespace g2c
