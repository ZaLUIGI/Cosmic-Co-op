#include "button_prompts.hpp"

#include "disc_archive.hpp"
#include "gx/common.hpp"
#include "gx/texture.hpp"
#include "layout/nw4r_layout.hpp"

#include <SDL3/SDL.h>

#include <algorithm>
#include <cmath>
#include <cstring>
#include <functional>

namespace g2c {

namespace fs = std::filesystem;

const char* promptStyleName(PromptStyle s) {
    switch (s) {
    case PromptStyle::Xbox: return "Xbox";
    case PromptStyle::PlayStation: return "PlayStation";
    case PromptStyle::Switch: return "Switch";
    case PromptStyle::Keyboard: return "keyboard";
    default: return "Wii";
    }
}

namespace {

// Picture font glyphs (by glyph index) that show a Wii Remote button, and the Wii button's action.
struct IconGlyph {
    int glyph, action;
};
constexpr IconGlyph kIcons[] = {
    {1, InputBinds::A}, {2, InputBinds::B}, {3, InputBinds::C}, {6, InputBinds::One},
    {7, InputBinds::Two}, {24, InputBinds::Minus}, {25, InputBinds::Plus}, {26, InputBinds::Z},
};
constexpr int kGlyphMinus = 24, kGlyphPlus = 25;

// Layout textures that are a Wii Remote button: the A at the end of a balloon's page and over
// people to talk to (IconAButton), the A beside the pointer (DPDPointer), and Yoshi's B (YoshiTargetMark).
struct IconTexture {
    const char* arc;
    const char* tpl;
    int action;
};
constexpr IconTexture kIconTextures[] = {
    {"LayoutData/IconAButton.arc", "MyIconAButton00.tpl", InputBinds::A},
    {"LayoutData/IconAButton.arc", "MyIconAButton01.tpl", InputBinds::A},
    {"LayoutData/DPDPointer.arc", "MyPointerAButton.tpl", InputBinds::A},
    {"LayoutData/YoshiTargetMark.arc", "MyPointerBButton.tpl", InputBinds::B},
};

struct Rgba {
    float r, g, b, a;
};
Rgba rgb(u32 hex, float a = 1.0f) { return {((hex >> 16) & 255) / 255.0f, ((hex >> 8) & 255) / 255.0f, (hex & 255) / 255.0f, a}; }

// One glyph cell of a sheet, drawn with 4x4 supersampled coverage functions.
struct Cell {
    std::vector<u32>& px;
    int sheetW, x0, y0, w, h;

    void clear() {
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++) px[(y0 + y) * sheetW + x0 + x] = 0;
    }
    void blend(int x, int y, Rgba c, float cover) {
        if (cover <= 0 || x < 0 || y < 0 || x >= w || y >= h) return;
        u32& d = px[(y0 + y) * sheetW + x0 + x];
        const float sa = c.a * std::min(cover, 1.0f), da = chA(d) / 255.0f;
        const float oa = sa + da * (1 - sa);
        if (oa <= 0) return;
        auto ch = [&](float s, u32 dv) { return (s * sa + dv / 255.0f * da * (1 - sa)) / oa; };
        d = packRgba(static_cast<u32>(ch(c.r, chR(d)) * 255 + 0.5f), static_cast<u32>(ch(c.g, chG(d)) * 255 + 0.5f), static_cast<u32>(ch(c.b, chB(d)) * 255 + 0.5f),
                     static_cast<u32>(oa * 255 + 0.5f));
    }
    // Fills where inside(x, y) holds (cell coordinates, pixel centres at +0.5).
    void fill(Rgba c, const std::function<bool(float, float)>& inside) {
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++) {
                int n = 0;
                for (int sy = 0; sy < 4; sy++)
                    for (int sx = 0; sx < 4; sx++) n += inside(x + (sx + 0.5f) / 4, y + (sy + 0.5f) / 4);
                blend(x, y, c, n / 16.0f);
            }
    }
};

float segDist(float px, float py, float ax, float ay, float bx, float by) {
    const float vx = bx - ax, vy = by - ay, wx = px - ax, wy = py - ay;
    const float t = std::clamp((wx * vx + wy * vy) / (vx * vx + vy * vy), 0.0f, 1.0f);
    const float dx = wx - vx * t, dy = wy - vy * t;
    return std::sqrt(dx * dx + dy * dy);
}

bool inRoundRect(float x, float y, float cx, float cy, float hw, float hh, float r) {
    const float dx = std::max(std::fabs(x - cx) - (hw - r), 0.0f), dy = std::max(std::fabs(y - cy) - (hh - r), 0.0f);
    return dx * dx + dy * dy <= r * r;
}

// Text in the game's message font, fitted into a box centred at (cx, cy) of height `size`.
void drawText(Cell& c, const lyt::Font& f, const std::string& text, float cx, float cy, float size, float maxW, Rgba color) {
    if (f.sheets.empty() || f.cellH <= 0) return;
    float total = 0;
    for (char ch : text) {
        const int g = f.glyph(static_cast<unsigned char>(ch));
        total += f.widthOf(g < 0 ? f.alt : g).chr;
    }
    if (total <= 0) return;
    float scale = size / f.cellH;
    if (total * scale > maxW) scale = maxW / total;
    const float top = cy - f.cellH * scale * 0.5f;
    float pen = cx - total * scale * 0.5f;
    const int perSheet = f.sheetRow * f.sheetLine;
    for (char ch : text) {
        int g = f.glyph(static_cast<unsigned char>(ch));
        if (g < 0) g = f.glyph(f.alt);
        const lyt::Font::Width wd = f.widthOf(g);
        if (g >= 0) {
            const lyt::Image& sheet = f.sheets[std::min<int>(g / perSheet, static_cast<int>(f.sheets.size()) - 1)];
            const int idx = g % perSheet, gx = (idx % f.sheetRow) * (f.cellW + 1), gy = (idx / f.sheetRow) * (f.cellH + 1);
            auto alphaAt = [&](float u, float v) {  // glyph-cell coordinates
                const int ix = static_cast<int>(u), iy = static_cast<int>(v);
                if (ix < 0 || iy < 0 || ix >= wd.glyph || iy >= f.cellH) return 0.0f;
                return chA(sheet.px[(gy + iy) * sheet.w + gx + ix]) / 255.0f;
            };
            const float gx0 = pen + wd.left * scale;
            for (int y = 0; y < c.h; y++)
                for (int x = 0; x < c.w; x++) {
                    float a = 0;
                    for (int sy = 0; sy < 4; sy++)
                        for (int sx = 0; sx < 4; sx++) a += alphaAt((x + (sx + 0.5f) / 4 - gx0) / scale, (y + (sy + 0.5f) / 4 - top) / scale);
                    c.blend(x, y, color, a / 16.0f);
                }
        }
        pen += wd.chr * scale;
    }
}

// What a Wii button looks like on the player's device.
struct Icon {
    enum Kind { Keep, CopyGlyph, Face, Shape, Pill, Key } kind = Keep;
    int glyph = 0;     // CopyGlyph
    Rgba fill{}, ink{};
    std::string text;  // Face, Pill, Key
    int shape = 0;     // Shape: 0 cross, 1 circle, 2 square, 3 triangle
};

Icon padIcon(PromptStyle style, int code) {
    Icon ic;
    const bool xbox = style == PromptStyle::Xbox, ps = style == PromptStyle::PlayStation;
    auto pill = [&](const char* x, const char* p, const char* s) {
        ic.kind = Icon::Pill, ic.fill = rgb(0x3A3A3E), ic.ink = rgb(0xFFFFFF), ic.text = xbox ? x : ps ? p : s;
    };
    if (code == InputBinds::kNoPad) return ic;
    if (code == InputBinds::kPadLeftTrigger) return pill("LT", "L2", "ZL"), ic;
    if (code == InputBinds::kPadRightTrigger) return pill("RT", "R2", "ZR"), ic;
    const SDL_GamepadType type = xbox ? SDL_GAMEPAD_TYPE_XBOXONE : ps ? SDL_GAMEPAD_TYPE_PS5 : SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO;
    const SDL_GamepadButton b = static_cast<SDL_GamepadButton>(code);
    switch (SDL_GetGamepadButtonLabelForType(type, b)) {
    case SDL_GAMEPAD_BUTTON_LABEL_A: ic.kind = Icon::Face, ic.text = "A", ic.fill = rgb(xbox ? 0x56B33A : 0x4A4A50); break;
    case SDL_GAMEPAD_BUTTON_LABEL_B: ic.kind = Icon::Face, ic.text = "B", ic.fill = rgb(xbox ? 0xD9402F : 0x4A4A50); break;
    case SDL_GAMEPAD_BUTTON_LABEL_X: ic.kind = Icon::Face, ic.text = "X", ic.fill = rgb(xbox ? 0x2F74D9 : 0x4A4A50); break;
    case SDL_GAMEPAD_BUTTON_LABEL_Y: ic.kind = Icon::Face, ic.text = "Y", ic.fill = rgb(xbox ? 0xE3B52A : 0x4A4A50); break;
    case SDL_GAMEPAD_BUTTON_LABEL_CROSS: ic.kind = Icon::Shape, ic.shape = 0, ic.ink = rgb(0x7FA8FF); break;
    case SDL_GAMEPAD_BUTTON_LABEL_CIRCLE: ic.kind = Icon::Shape, ic.shape = 1, ic.ink = rgb(0xFF6B6B); break;
    case SDL_GAMEPAD_BUTTON_LABEL_SQUARE: ic.kind = Icon::Shape, ic.shape = 2, ic.ink = rgb(0xF28AD6); break;
    case SDL_GAMEPAD_BUTTON_LABEL_TRIANGLE: ic.kind = Icon::Shape, ic.shape = 3, ic.ink = rgb(0x42D9A0); break;
    default:
        switch (b) {
        case SDL_GAMEPAD_BUTTON_LEFT_SHOULDER: pill("LB", "L1", "L"); break;
        case SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER: pill("RB", "R1", "R"); break;
        case SDL_GAMEPAD_BUTTON_LEFT_STICK: pill("LS", "L3", "LS"); break;
        case SDL_GAMEPAD_BUTTON_RIGHT_STICK: pill("RS", "R3", "RS"); break;
        case SDL_GAMEPAD_BUTTON_BACK:
            if (style == PromptStyle::Switch) ic.kind = Icon::CopyGlyph, ic.glyph = kGlyphMinus;
            else pill("View", "Create", "-");
            break;
        case SDL_GAMEPAD_BUTTON_START:
            if (style == PromptStyle::Switch) ic.kind = Icon::CopyGlyph, ic.glyph = kGlyphPlus;
            else pill("Menu", "Options", "+");
            break;
        case SDL_GAMEPAD_BUTTON_DPAD_UP: pill("Up", "Up", "Up"); break;
        case SDL_GAMEPAD_BUTTON_DPAD_DOWN: pill("Down", "Down", "Down"); break;
        case SDL_GAMEPAD_BUTTON_DPAD_LEFT: pill("Left", "Left", "Left"); break;
        case SDL_GAMEPAD_BUTTON_DPAD_RIGHT: pill("Right", "Right", "Right"); break;
        default: break;  // Guide and the rest: the Wii glyph stays
        }
    }
    if (ic.kind == Icon::Face) ic.ink = rgb(0xFFFFFF);
    return ic;
}

Icon keyIcon(int scancode) {
    Icon ic;
    if (scancode <= SDL_SCANCODE_UNKNOWN || scancode >= SDL_SCANCODE_COUNT) return ic;
    ic.kind = Icon::Key, ic.fill = rgb(0xECECEC), ic.ink = rgb(0x26262A);
    std::string n = InputBinds::keyName(scancode);
    if (n == "Backspace") n = "Bksp";
    else if (n == "Return") n = "Enter";
    else if (n == "Left Shift" || n == "Right Shift") n = "Shift";
    else if (n == "Left Ctrl" || n == "Right Ctrl") n = "Ctrl";
    else if (n == "Left Alt" || n == "Right Alt") n = "Alt";
    ic.text = n;
    return ic;
}

void drawIcon(Cell& c, const Icon& ic, const lyt::Font& font, const std::vector<u32>& sheetCopy) {
    const float cx = c.w * 0.5f, cy = c.h * 0.5f;
    switch (ic.kind) {
    case Icon::Keep: return;
    case Icon::CopyGlyph: return;  // handled by the caller (needs the source cell)
    case Icon::Face: {
        const float r = std::min(c.w, c.h) * 0.5f - 1.5f;
        c.clear();
        c.fill(rgb(0x000000, 0.45f), [&](float x, float y) { return (x - cx) * (x - cx) + (y - cy - 1.2f) * (y - cy - 1.2f) <= (r + 1.0f) * (r + 1.0f); });
        c.fill(ic.fill, [&](float x, float y) { return (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r; });
        c.fill(rgb(0xFFFFFF, 0.18f), [&](float x, float y) { return (x - cx) * (x - cx) + (y - cy + r * 0.45f) * (y - cy + r * 0.45f) <= (r * 0.6f) * (r * 0.6f) && y < cy; });
        drawText(c, font, ic.text, cx, cy + 0.5f, r * 1.35f, r * 1.5f, ic.ink);
        return;
    }
    case Icon::Shape: {
        const float r = std::min(c.w, c.h) * 0.5f - 1.5f, s = r * 0.48f, t = 2.6f;
        c.clear();
        c.fill(rgb(0x000000, 0.45f), [&](float x, float y) { return (x - cx) * (x - cx) + (y - cy - 1.2f) * (y - cy - 1.2f) <= (r + 1.0f) * (r + 1.0f); });
        c.fill(rgb(0x2C2C30), [&](float x, float y) { return (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r; });
        c.fill(ic.ink, [&](float x, float y) {
            switch (ic.shape) {
            case 0: return segDist(x, y, cx - s, cy - s, cx + s, cy + s) <= t * 0.5f || segDist(x, y, cx - s, cy + s, cx + s, cy - s) <= t * 0.5f;
            case 1: {
                const float d = std::sqrt((x - cx) * (x - cx) + (y - cy) * (y - cy));
                return std::fabs(d - s) <= t * 0.5f;
            }
            case 2: return std::fabs(std::max(std::fabs(x - cx), std::fabs(y - cy)) - s * 0.9f) <= t * 0.5f;
            default: {
                const float ax = cx, ay = cy - s * 1.05f, bx = cx + s * 1.1f, by = cy + s * 0.75f, qx = cx - s * 1.1f, qy = by;
                return segDist(x, y, ax, ay, bx, by) <= t * 0.5f || segDist(x, y, bx, by, qx, qy) <= t * 0.5f || segDist(x, y, qx, qy, ax, ay) <= t * 0.5f;
            }
            }
        });
        return;
    }
    case Icon::Pill: {
        const float hw = c.w * 0.5f - 1.0f, hh = c.h * 0.30f;
        c.clear();
        c.fill(rgb(0x000000, 0.45f), [&](float x, float y) { return inRoundRect(x, y, cx, cy + 1.2f, hw + 0.8f, hh + 0.8f, hh + 0.8f); });
        c.fill(ic.fill, [&](float x, float y) { return inRoundRect(x, y, cx, cy, hw, hh, hh); });
        drawText(c, font, ic.text, cx, cy + 0.5f, hh * 1.7f, hw * 1.7f, ic.ink);
        return;
    }
    case Icon::Key: {
        const float hw = c.w * 0.5f - 1.0f, hh = c.h * 0.36f;
        c.clear();
        c.fill(rgb(0x6E6E74), [&](float x, float y) { return inRoundRect(x, y, cx, cy + 2.0f, hw, hh, 4.0f); });
        c.fill(ic.fill, [&](float x, float y) { return inRoundRect(x, y, cx, cy - 0.5f, hw, hh, 4.0f); });
        drawText(c, font, ic.text, cx, cy, hh * 1.25f, hw * 1.75f, ic.ink);
        return;
    }
    }
    (void)sheetCopy;
}

}  // namespace

std::unordered_map<u64, std::vector<u32>> buildPromptSheets(const fs::path& discFiles, PromptStyle style, const InputBinds& binds, std::vector<std::string>* log) {
    std::unordered_map<u64, std::vector<u32>> out;
    if (style == PromptStyle::Wii) return out;
    std::error_code ec;
    auto iconFor = [&](int action) { return style == PromptStyle::Keyboard ? keyIcon(binds.key[action]) : padIcon(style, binds.pad[action]); };
    // The message font for letters, from the first language that has one.
    lyt::Font letters;
    for (const fs::directory_entry& lang : fs::directory_iterator(discFiles / "LocalizeData", ec)) {
        DiscArchive arc;
        std::size_t n = 0;
        const u8* mf = arc.load(lang.path() / "LayoutData" / "Font.arc") ? arc.find("MessageFont26.brfnt", &n) : nullptr;
        if (!mf && !arc.files.empty()) mf = arc.find("messagefont26.brfnt", &n);
        if (mf && letters.load(mf, n)) break;
    }
    // Layout textures: one image per TPL (header: image count, table offset; image header: height,
    // width, format, data offset).
    for (const IconTexture& it : kIconTextures) {
        DiscArchive arc;
        std::size_t size = 0;
        const u8* tpl = arc.load(discFiles / it.arc) ? arc.find(it.tpl, &size) : nullptr;
        if (!tpl || size < 12 || rdBe32(tpl + 4) < 1) continue;
        const u32 table = rdBe32(tpl + 8);
        if (table + 4 > size) continue;
        const u32 head = rdBe32(tpl + table);
        if (head + 12 > size) continue;
        const u32 h = rdBe16(tpl + head), w = rdBe16(tpl + head + 2), fmt = rdBe32(tpl + head + 4), data = rdBe32(tpl + head + 8);
        const u32 bytes = textureByteSize(w, h, fmt);
        if (data + bytes > size || w == 0 || h == 0) continue;
        const Icon icon = iconFor(it.action);
        if (icon.kind == Icon::Keep || icon.kind == Icon::CopyGlyph) continue;
        std::vector<u32> px;
        decodeTextureBytes(tpl + data, bytes, w, h, fmt, nullptr, 0, px);
        Cell cell{px, static_cast<int>(w), 0, 0, static_cast<int>(w), static_cast<int>(h)};
        drawIcon(cell, icon, letters, px);
        out[hashTextureBytes(tpl + data, bytes)] = std::move(px);
    }
    for (const fs::directory_entry& lang : fs::directory_iterator(discFiles / "LocalizeData", ec)) {
        DiscArchive arc;
        if (!arc.load(lang.path() / "LayoutData" / "Font.arc")) continue;
        std::size_t pfSize = 0, mfSize = 0;
        const u8* pf = arc.find("PictureFont.brfnt", &pfSize);
        if (!pf) pf = arc.find("picturefont.brfnt", &pfSize);
        const u8* mf = arc.find("MessageFont26.brfnt", &mfSize);
        if (!mf) mf = arc.find("messagefont26.brfnt", &mfSize);
        lyt::Font font;
        if (!pf || !mf || !font.load(mf, mfSize)) continue;
        // TGLP: cell size, sheet size and count, format, cells per row / column, sheet image size.
        if (pfSize < 0x20 || std::memcmp(pf, "RFNT", 4) != 0) continue;
        std::size_t off = rdBe16(pf + 12);
        const int blocks = rdBe16(pf + 14);
        for (int bi = 0; bi < blocks && off + 8 <= pfSize; bi++) {
            const u32 magic = rdBe32(pf + off), size = rdBe32(pf + off + 4);
            if (size < 8) break;
            if (magic == 0x54474C50u && off + 32 <= pfSize) {  // "TGLP"
                const u8* t = pf + off;
                const int cw = t[8], ch = t[9];
                const u32 sheetSize = rdBe32(t + 12);
                const int sheets = rdBe16(t + 16), fmt = rdBe16(t + 18), cols = rdBe16(t + 20), rows = rdBe16(t + 22);
                const int sw = rdBe16(t + 24), sh = rdBe16(t + 26);
                const u32 data = rdBe32(t + 28);
                if (cols <= 0 || rows <= 0 || data + static_cast<std::size_t>(sheets) * sheetSize > pfSize) break;
                for (int s = 0; s < sheets; s++) {
                    const u8* src = pf + data + s * sheetSize;
                    std::vector<u32> px;
                    decodeTextureBytes(src, sheetSize, static_cast<u32>(sw), static_cast<u32>(sh), static_cast<u32>(fmt), nullptr, 0, px);
                    const std::vector<u32> original = px;
                    int changed = 0;
                    for (const IconGlyph& ig : kIcons) {
                        if (ig.glyph / (cols * rows) != s) continue;
                        const int idx = ig.glyph % (cols * rows);
                        Cell cell{px, sw, (idx % cols) * (cw + 1), (idx / cols) * (ch + 1), cw, ch};
                        const Icon icon = iconFor(ig.action);
                        if (icon.kind == Icon::Keep) continue;
                        if (icon.kind == Icon::CopyGlyph) {
                            if (icon.glyph / (cols * rows) != s) continue;  // the source glyph is on another sheet
                            const int si = icon.glyph % (cols * rows), sx = (si % cols) * (cw + 1), sy = (si / cols) * (ch + 1);
                            for (int y = 0; y < ch; y++)
                                for (int x = 0; x < cw; x++) px[(cell.y0 + y) * sw + cell.x0 + x] = original[(sy + y) * sw + sx + x];
                        } else {
                            drawIcon(cell, icon, font, original);
                        }
                        changed++;
                    }
                    if (changed) out[hashTextureBytes(src, sheetSize)] = std::move(px);
                }
                if (log) log->push_back("[prompts] " + std::string(promptStyleName(style)) + " icons for " + lang.path().filename().string());
                break;
            }
            off += size;
        }
    }
    return out;
}

}  // namespace g2c
