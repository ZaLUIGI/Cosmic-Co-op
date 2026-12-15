#include "powerup_bar.hpp"
#include "critical.hpp"

#include "disc_archive.hpp"
#include "gx/texture.hpp"
#include "item_icons.hpp"
#include "png_read.hpp"

#include <SDL3/SDL.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <thread>
#include <vector>

namespace g2c {

namespace {

namespace fs = std::filesystem;

// The buttons left to right: the player mode, and the picture font glyph that shows it (-1: drawn).
struct Slot {
    int mode, glyph;
};
constexpr Slot kSlots[] = {{0, 19}, {12, 55}, {13, -1}, {4, -1}, {6, -1}, {2, -1}, {5, -1}, {1, 40}, {3, -1}, {7, 70}, {-1, 38}};  // (the last: the pointer hand, not a button)
constexpr int kSlotCount = static_cast<int>(sizeof(kSlots) / sizeof(kSlots[0])), kButtons = kSlotCount - 1;

// A glyph's texture, made once (a null texture: the disc had none, the drawn icon shows instead). The binding is what
// ImGui's SDL GPU backend takes as a texture id, so it stays where it is.
struct GlyphTex {
    Canvas2D::Texture* tex = nullptr;
    SDL_GPUTextureSamplerBinding binding{};
};
GlyphTex gGlyphs[kSlotCount];
bool gGlyphsRead = false;

// The items' pictures, rendered from the disc's models (item_icons.hpp) on a thread of their own, then made
// textures on the first frame after (until then the drawn icons show).
static_assert(std::size(kItemIconModels) == kButtons);
ItemIcon gItemPics[kButtons];
std::atomic<int> gItemPicsState{0};  // 0 not started, 1 rendering, 2 rendered, 3 made textures
GlyphTex gItems[kButtons];

void makeItemTextures(GpuCanvas& canvas) {
    gItemPicsState = 3;
    for (int i = 0; i < kButtons; i++) {
        if (gItemPics[i].rgba.empty()) continue;
        gItems[i].tex = canvas.createTexture(gItemPics[i].w, gItemPics[i].h, gItemPics[i].rgba.data(), Canvas2D::Blend::Alpha);
        if (gItems[i].tex) gItems[i].binding = {canvas.gpuTexture(gItems[i].tex), canvas.linearSampler()};
        gItemPics[i] = {};
    }
}

// Cuts the glyphs of kSlots out of the picture font's sheets, as button_prompts.cpp finds them.
void readGlyphs(GpuCanvas& canvas, const fs::path& discFiles) {
    gGlyphsRead = true;
    std::error_code ec;
    for (const fs::directory_entry& lang : fs::directory_iterator(discFiles / "LocalizeData", ec)) {
        DiscArchive arc;
        if (!arc.load(lang.path() / "LayoutData" / "Font.arc")) continue;
        std::size_t size = 0;
        const u8* pf = arc.find("PictureFont.brfnt", &size);
        if (!pf) pf = arc.find("picturefont.brfnt", &size);
        if (!pf || size < 0x20 || std::memcmp(pf, "RFNT", 4) != 0) continue;
        std::size_t off = rdBe16(pf + 12);
        const int blocks = rdBe16(pf + 14);
        for (int bi = 0; bi < blocks && off + 8 <= size; bi++) {
            const u32 magic = rdBe32(pf + off), len = rdBe32(pf + off + 4);
            if (len < 8) break;
            if (magic == 0x54474C50u && off + 32 <= size) {  // "TGLP"
                const u8* t = pf + off;
                const int cw = t[8], ch = t[9];
                const u32 sheetSize = rdBe32(t + 12);
                const int sheets = rdBe16(t + 16), fmt = rdBe16(t + 18), cols = rdBe16(t + 20), rows = rdBe16(t + 22);
                const int sw = rdBe16(t + 24), sh = rdBe16(t + 26);
                const u32 data = rdBe32(t + 28);
                if (cols <= 0 || rows <= 0 || data + static_cast<std::size_t>(sheets) * sheetSize > size) return;
                for (int s = 0; s < sheets; s++) {
                    std::vector<u32> px;
                    decodeTextureBytes(pf + data + s * sheetSize, sheetSize, static_cast<u32>(sw), static_cast<u32>(sh), static_cast<u32>(fmt), nullptr, 0, px);
                    for (int i = 0; i < kSlotCount; i++) {
                        const int g = kSlots[i].glyph;
                        if (g < 0 || g / (cols * rows) != s) continue;
                        const int idx = g % (cols * rows), x0 = (idx % cols) * (cw + 1), y0 = (idx / cols) * (ch + 1);
                        std::vector<u32> cell(static_cast<std::size_t>(cw) * ch);
                        for (int y = 0; y < ch; y++)
                            for (int x = 0; x < cw; x++) cell[y * cw + x] = px[(y0 + y) * sw + x0 + x];
                        gGlyphs[i].tex = canvas.createTexture(cw, ch, cell.data(), Canvas2D::Blend::Alpha);
                        if (gGlyphs[i].tex) gGlyphs[i].binding = {canvas.gpuTexture(gGlyphs[i].tex), canvas.linearSampler()};
                    }
                }
                return;
            }
            off += len;
        }
    }
}

ImVec2 at(ImVec2 c, float r, float x, float y) { return ImVec2(c.x + x * r, c.y + y * r); }

void star(ImDrawList* dl, ImVec2 c, float r, ImU32 col) {
    ImVec2 p[10];
    for (int i = 0; i < 10; i++) {
        const float a = -1.5708f + i * 0.62832f, d = i % 2 ? r * 0.45f : r;
        p[i] = ImVec2(c.x + std::cos(a) * d, c.y + std::sin(a) * d);
    }
    for (int i = 0; i < 10; i++) dl->AddTriangleFilled(c, p[i], p[(i + 1) % 10], col);  // (a fan from the centre: the star isn't convex)
}

void mushroom(ImDrawList* dl, ImVec2 c, float r, ImU32 cap, ImU32 stem) {
    dl->AddRectFilled(at(c, r, -0.25f, 0.1f), at(c, r, 0.25f, 0.65f), stem, r * 0.1f);
    dl->PathArcTo(at(c, r, 0, 0.15f), r * 0.65f, 3.14159f, 6.28318f, 16);
    dl->PathFillConvex(cap);
}

void flower(ImDrawList* dl, ImVec2 c, float r, ImU32 outer, ImU32 mid) {
    dl->AddRectFilled(at(c, r, -0.08f, 0.2f), at(c, r, 0.08f, 0.7f), IM_COL32(60, 170, 70, 255));
    dl->AddCircleFilled(at(c, r, 0, -0.2f), r * 0.5f, outer);
    dl->AddCircleFilled(at(c, r, 0, -0.2f), r * 0.28f, mid);
}

// The drawn icon of a mode, in a circle of radius r around c.
void drawIcon(ImDrawList* dl, int mode, ImVec2 c, float r) {
    const ImU32 white = IM_COL32(255, 255, 255, 255), dark = IM_COL32(40, 40, 50, 255), beige = IM_COL32(240, 220, 170, 255);
    switch (mode) {
    case 0:  // red cap
        dl->PathArcTo(at(c, r, 0, 0.1f), r * 0.65f, 3.14159f, 6.28318f, 16), dl->PathFillConvex(IM_COL32(225, 40, 40, 255));
        dl->AddRectFilled(at(c, r, -0.65f, 0.1f), at(c, r, 0.65f, 0.3f), IM_COL32(225, 40, 40, 255), r * 0.1f);
        dl->AddCircleFilled(at(c, r, 0, -0.3f), r * 0.2f, white);
        break;
    case 12:  // white flower
        for (int i = 0; i < 5; i++) {
            const float a = i * 1.2566f;
            dl->AddCircleFilled(at(c, r, std::cos(a) * 0.4f, std::sin(a) * 0.4f), r * 0.3f, white);
        }
        dl->AddCircleFilled(c, r * 0.2f, IM_COL32(250, 220, 90, 255));
        break;
    case 13:  // grey mushroom
        mushroom(dl, c, r, IM_COL32(150, 150, 160, 255), beige);
        dl->AddCircleFilled(at(c, r, -0.25f, -0.15f), r * 0.1f, IM_COL32(90, 90, 100, 255)), dl->AddCircleFilled(at(c, r, 0.25f, -0.2f), r * 0.1f, IM_COL32(90, 90, 100, 255));
        break;
    case 4:  // yellow cap, two black stripes
        mushroom(dl, c, r, IM_COL32(250, 210, 40, 255), beige);
        dl->AddRectFilled(at(c, r, -0.4f, -0.3f), at(c, r, 0.4f, -0.18f), dark), dl->AddRectFilled(at(c, r, -0.55f, -0.05f), at(c, r, 0.55f, 0.07f), dark);
        break;
    case 6:  // white cap, two eyes
        mushroom(dl, c, r, white, IM_COL32(220, 220, 235, 255));
        dl->AddCircleFilled(at(c, r, -0.2f, -0.2f), r * 0.08f, dark), dl->AddCircleFilled(at(c, r, 0.2f, -0.2f), r * 0.08f, dark);
        break;
    case 2: flower(dl, c, r, IM_COL32(240, 90, 30, 255), IM_COL32(255, 220, 60, 255)); break;
    case 3: flower(dl, c, r, IM_COL32(150, 235, 250, 255), white); break;
    case 5:  // coil
        for (int i = 0; i < 3; i++) dl->AddRectFilled(at(c, r, -0.4f, -0.55f + i * 0.4f), at(c, r, 0.4f, -0.3f + i * 0.4f), IM_COL32(170, 170, 180, 255), r * 0.12f);
        break;
    case 1:  // rainbow star
        star(dl, c, r * 0.7f, IM_COL32(250, 190, 40, 255));
        dl->AddCircleFilled(c, r * 0.25f, IM_COL32(80, 200, 120, 255));
        dl->AddCircleFilled(c, r * 0.12f, IM_COL32(90, 140, 255, 255));
        break;
    case 7: star(dl, c, r * 0.7f, IM_COL32(230, 50, 50, 255)); break;
    default: break;
    }
}

}  // namespace

void preparePowerUpBar(const fs::path& discFiles) {
    int expected = 0;
    if (!gItemPicsState.compare_exchange_strong(expected, 1)) return;
    std::thread([discFiles] {
        g2c::guarded("the power-up icons", [&] {
        for (int i = 0; i < kButtons; i++) gItemPics[i] = renderItemIcon(discFiles, kItemIconModels[i].first, 128, kItemIconModels[i].second);
        // SMG2's disc has no Red Star model (the item is SMG1's): a picture of it, when shipped in
        // data/icons, takes the place of the red Power Star drawn above.
        if (const char* base = SDL_GetBasePath()) {
            u32 w = 0, h = 0;
            std::vector<u32> px;
            if (readPng((fs::path(base) / "data" / "icons" / "red_star.png").string(), w, h, px) && w && h)
                gItemPics[kButtons - 1] = {static_cast<int>(w), static_cast<int>(h), std::move(px)};
        }
        });
        gItemPicsState = 2;  // (also when a picture could not be made: the bar draws without it)
    }).detach();
}

int drawPowerUpBar(ImDrawList* dl, GpuCanvas& canvas, const fs::path& discFiles, ImVec2 g0, ImVec2 g1, float pointerX, float pointerY, bool click, u32 modes, int now, const char* hint) {
    if (!gGlyphsRead) readGlyphs(canvas, discFiles);
    preparePowerUpBar(discFiles);
    if (gItemPicsState == 2) makeItemTextures(canvas);
    const float W = g1.x - g0.x, H = g1.y - g0.y, barH = H * 0.17f;
    const ImVec2 b0(g0.x, g1.y - barH);
    dl->AddRectFilled(b0, g1, IM_COL32(12, 30, 80, 235));
    dl->AddLine(b0, ImVec2(g1.x, b0.y), IM_COL32(90, 160, 235, 255), 2.0f);
    // the tab on the bar's top edge
    const ImVec2 tab0(g0.x + W * 0.5f - W * 0.12f, b0.y - barH * 0.26f), tab1(g0.x + W * 0.5f + W * 0.12f, b0.y + 2);
    dl->AddRectFilled(tab0, tab1, IM_COL32(12, 30, 80, 235), barH * 0.26f, ImDrawFlags_RoundCornersTop);
    if (hint && hint[0]) {  // on it, the key or button that closes the bar
        const float size = barH * 0.26f;
        const ImVec2 ts = ImGui::GetFont()->CalcTextSizeA(size, 1e6f, 0, hint);
        dl->AddText(ImGui::GetFont(), size, ImVec2((tab0.x + tab1.x - ts.x) * 0.5f, (tab0.y + tab1.y - ts.y) * 0.5f), IM_COL32(235, 245, 255, 255), hint);
    }
    const ImVec2 pointer(g0.x + (pointerX + 1) * 0.5f * W, g0.y + (pointerY + 1) * 0.5f * H);
    const float radius = std::min(barH * 0.38f, W / kButtons * 0.42f), cy = b0.y + barH * 0.5f;
    int hit = -1;
    for (int i = 0; i < kButtons; i++) {
        const int mode = kSlots[i].mode;
        const bool ok = (modes >> mode & 1u) != 0;
        const ImVec2 c(g0.x + W * (i + 0.5f) / kButtons, cy);
        const float dx = pointer.x - c.x, dy = pointer.y - c.y;
        const bool hover = ok && dx * dx + dy * dy <= radius * radius * 1.2f;
        if (hover && click) hit = mode;
        const float r = hover ? radius * 1.15f : radius;
        const float a = ok ? 1.0f : 0.35f;
        const ImU32 rim = mode == now ? IM_COL32(255, 205, 60, 255) : hover ? IM_COL32(255, 255, 255, 255) : IM_COL32(150, 205, 255, 255);
        auto fade = [&](ImU32 col) { return (col & 0x00FFFFFFu) | (static_cast<ImU32>(((col >> 24) & 255) * a) << 24); };
        // a glass bubble: darker at the rim, lighter towards the middle, a shine at the top left
        for (int k = 0; k < 8; k++) {
            const float f = k / 7.0f;
            const int cr = static_cast<int>(25 + 70 * f), cg = static_cast<int>(60 + 95 * f), cb = static_cast<int>(140 + 90 * f);
            dl->AddCircleFilled(ImVec2(c.x - r * 0.12f * f, c.y - r * 0.12f * f), r * (1.0f - 0.55f * f), fade(IM_COL32(cr, cg, cb, 255)));
        }
        dl->AddCircle(c, r, fade(rim), 0, r * 0.1f);
        const GlyphTex& item = gItems[i];
        const GlyphTex& g = item.tex ? item : gGlyphs[i];
        if (g.tex) {
            const ImTextureID id = static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&g.binding));
            const float s = item.tex ? r * 1.9f : r * 1.3f;
            dl->AddImage(id, ImVec2(c.x - s * 0.5f, c.y - s * 0.5f), ImVec2(c.x + s * 0.5f, c.y + s * 0.5f), ImVec2(0, 0), ImVec2(1, 1), fade(IM_COL32_WHITE));
        } else if (ok) {
            drawIcon(dl, mode, c, r);
        } else {
            // dimmed: draw into the same list at lower alpha by drawing the icon, then veiling it
            drawIcon(dl, mode, c, r);
            dl->AddCircleFilled(c, r * 0.9f, IM_COL32(20, 50, 130, 165));
        }
        dl->PathArcTo(c, r * 0.82f, 3.6f, 4.5f, 12);  // the bubble's shine, over the item
        dl->PathStroke(fade(IM_COL32(255, 255, 255, 120)), 0, r * 0.1f);
    }
    // the pointer, as the game's hand (the game hides its own pointer in play); its fingertip at the point
    if (const GlyphTex& g = gGlyphs[kButtons]; g.tex) {
        const float s = radius * 1.3f;
        dl->AddImage(static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&g.binding)), ImVec2(pointer.x - s * 0.45f, pointer.y - s * 0.1f), ImVec2(pointer.x + s * 0.55f, pointer.y + s * 0.9f));
    } else {
        dl->AddCircleFilled(pointer, radius * 0.18f, IM_COL32_WHITE);
    }
    return hit;
}

}  // namespace g2c
