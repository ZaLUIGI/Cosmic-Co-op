// The player's icon on the HUD for each playable character (characters.hpp).
//
// The game shows Mario's (or, playing Luigi, Luigi's) head in three places, all drawn from textures
// in guest memory:
//   - the life counter: PlayerLeft.arc's MyMarios.tpl / MyLuigi.tpl (40x40 RGB5A3; the layout's
//     "Luigi" animation switches to Luigi's);
//   - the Star Bit bank: StarPieceBank.arc's MyBankIconMario.tpl / MyBankIconLuigi.tpl (64x64);
//   - text: PictureFont.brfnt's glyph 19 (Mario) / 29 (Luigi), which messages, the pause menu and
//     the counters' text use (4 sheets of 3 x 7 cells, 36 x 35 each with a 1-pixel gap, RGB5A3).
// For a character other than Mario and Luigi both textures are repainted (only the one for the
// player the game runs is ever shown), and Mario's glyph (Luigi's too for a character played on
// Luigi), with that character's icon, from the game's own art:
//   - Toad, Peach, Rosalina, Yoshi: their Mii-select icons (LayoutData/MiiIcon.arc, 128x128, read
//     from the disc), scaled into the slot; Toad's spots and Yoshi's green in the chosen colour;
//   - Wario: Mario's icon with a yellow cap and a blue W; Waluigi: Luigi's with a purple cap and a
//     purple Γ on yellow; Princess Luigi: Luigi's with a gold crown;
//   - the Chimp: the head mark on his letters (LayoutData/PostLetter.arc, MyScoreAttackLetterMark.tpl,
//     64x64 grey), coloured: grey tuft, purple sunglasses, tan face, white teeth (chimpIcon).
// The co-op name tags show the other players with the same icons (Machine::coopCharacterIcon).
// A picture of the player's own, mods/icons/<character>.tga (tools/icon2tga.py), takes the place of
// any of these.
// Textures are patched as a layout sets them (its LayoutHolder::GetResource names them, then
// nw4r::lyt::TexMap::ReplaceImage takes the TPL); the font, which stays
// loaded, when it is set up (nw4r::ut::ResFontBase::SetResourceBuffer) and again at each scene start.
// The layouts stay loaded too, so the textures already patched are painted again (after checking
// they are still there, untouched) at each scene start, right after a character change and when the
// character or its colour changes: the HUD follows a switch without a reboot.
// The disc's pixels are kept, so Mario and Luigi get them back.

#include "characters.hpp"
#include "gx/texture.hpp"
#include "hle/disc_patch.hpp"
#include "hle/ios.hpp"
#include "machine.hpp"
#include "mods.hpp"
#include "recolor.hpp"

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <functional>
#include <map>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

namespace {

u32 be32(const std::vector<u8>& d, std::size_t o) { return o + 4 <= d.size() ? (u32(d[o]) << 24) | (u32(d[o + 1]) << 16) | (u32(d[o + 2]) << 8) | d[o + 3] : 0; }
u16 be16(const std::vector<u8>& d, std::size_t o) { return o + 2 <= d.size() ? static_cast<u16>((d[o] << 8) | d[o + 1]) : 0; }

std::vector<u8> yaz0(const std::vector<u8>& in) {
    if (in.size() < 16 || std::memcmp(in.data(), "Yaz0", 4) != 0) return in;
    const u32 size = be32(in, 4);
    std::vector<u8> out;
    out.reserve(size);
    std::size_t i = 16;
    while (out.size() < size && i < in.size()) {
        const u8 code = in[i++];
        for (int b = 0; b < 8 && out.size() < size && i < in.size(); b++) {
            if (code & (0x80 >> b)) {
                out.push_back(in[i++]);
            } else {
                if (i + 1 >= in.size()) return out;
                const u8 b1 = in[i], b2 = in[i + 1];
                i += 2;
                const std::size_t back = ((b1 & 0x0F) << 8 | b2) + 1;
                std::size_t n = b1 >> 4;
                if (n == 0) {
                    if (i >= in.size()) return out;
                    n = in[i++] + 0x12;
                } else {
                    n += 2;
                }
                if (back > out.size()) return out;
                for (std::size_t k = 0; k < n && out.size() < size; k++) out.push_back(out[out.size() - back]);
            }
        }
    }
    return out;
}

// A file of a RARC archive by name (any folder).
std::vector<u8> rarcFile(const std::vector<u8>& d, const std::string& want) {
    if (d.size() < 0x40 || std::memcmp(d.data(), "RARC", 4) != 0) return {};
    const u32 dataOff = be32(d, 12) + 0x20, entries = be32(d, 0x28), entOff = be32(d, 0x2C) + 0x20, strOff = be32(d, 0x34) + 0x20;
    for (u32 e = 0; e < entries; e++) {
        const std::size_t o = entOff + e * 20;
        if (o + 16 > d.size()) break;
        const u16 type = be16(d, o + 4), nameOff = be16(d, o + 6);
        if ((type >> 8) & 2) continue;  // folder
        std::string name;
        for (std::size_t p = strOff + nameOff; p < d.size() && d[p]; p++) name += static_cast<char>(d[p]);
        if (name != want) continue;
        const u32 at = dataOff + be32(d, o + 8), size = be32(d, o + 12);
        if (at + size > d.size()) return {};
        return std::vector<u8>(d.begin() + at, d.begin() + at + size);
    }
    return {};
}

struct Img {
    int w = 0, h = 0;
    std::vector<u32> px;  // packRgba
    u32& at(int x, int y) { return px[y * w + x]; }
    u32 at(int x, int y) const { return px[y * w + x]; }
};

// The first image of a TPL file, decoded.
Img tplImage(const std::vector<u8>& t) {
    Img img;
    if (be32(t, 0) != 0x0020AF30 || be32(t, 4) == 0) return img;
    const u32 ih = be32(t, be32(t, 8));
    const u32 h = be16(t, ih), w = be16(t, ih + 2), fmt = be32(t, ih + 4), data = be32(t, ih + 8);
    if (!w || !h || w > 1024 || h > 1024 || data >= t.size()) return img;
    img.w = static_cast<int>(w), img.h = static_cast<int>(h);
    decodeTextureBytes(t.data() + data, t.size() - data, w, h, fmt, nullptr, 0, img.px);
    if (img.px.size() != w * h) img = {};
    return img;
}

u16 to5a3(u32 p) {
    const u32 r = chR(p), g = chG(p), b = chB(p), a = chA(p);
    if (a >= 0xE0) return static_cast<u16>(0x8000 | (r >> 3) << 10 | (g >> 3) << 5 | (b >> 3));
    return static_cast<u16>((a >> 5) << 12 | (r >> 4) << 8 | (g >> 4) << 4 | (b >> 4));
}
u32 from5a3(u16 v) {
    if (v & 0x8000) {
        const u32 r = (v >> 10) & 31, g = (v >> 5) & 31, b = v & 31;
        return packRgba(r << 3 | r >> 2, g << 3 | g >> 2, b << 3 | b >> 2, 255);
    }
    const u32 a = (v >> 12) & 7, r = (v >> 8) & 15, g = (v >> 4) & 15, b = v & 15;
    return packRgba(r * 17, g * 17, b * 17, a * 255 / 7);
}
// RGB5A3 is stored in 4x4 tiles: the byte offset of pixel (x, y) in a w-wide image.
u32 offset5a3(int x, int y, int w) { return static_cast<u32>(((y / 4) * (w / 4) + x / 4) * 32 + ((y % 4) * 4 + x % 4) * 2); }

// Scaled to fit inside w x h (aspect kept, centred, transparent around), area-averaged with
// premultiplied alpha.
Img fitInto(const Img& src, int w, int h, int margin) {
    Img out;
    out.w = w, out.h = h, out.px.assign(w * h, 0);
    if (!src.w || !src.h) return out;
    const float s = std::min(float(w - 2 * margin) / src.w, float(h - 2 * margin) / src.h);
    const float ox = (w - src.w * s) / 2, oy = (h - src.h * s) / 2;
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w; x++) {
            const float x0 = (x - ox) / s, x1 = (x + 1 - ox) / s, y0 = (y - oy) / s, y1 = (y + 1 - oy) / s;
            float r = 0, g = 0, b = 0, a = 0, n = 0;
            for (int sy = std::max(0, int(std::floor(y0))); sy < std::min(src.h, int(std::ceil(y1))); sy++)
                for (int sx = std::max(0, int(std::floor(x0))); sx < std::min(src.w, int(std::ceil(x1))); sx++) {
                    const float cov = (std::min(x1, sx + 1.0f) - std::max(x0, float(sx))) * (std::min(y1, sy + 1.0f) - std::max(y0, float(sy)));
                    if (cov <= 0) continue;
                    const u32 p = src.at(sx, sy);
                    const float pa = chA(p) / 255.0f * cov;
                    r += chR(p) * pa, g += chG(p) * pa, b += chB(p) * pa, a += pa, n += cov;
                }
            if (n <= 0 || a <= 0) continue;
            out.at(x, y) = packRgba(u32(r / a + 0.5f), u32(g / a + 0.5f), u32(b / a + 0.5f), u32(std::min(255.0f, a / n * 255.0f + 0.5f)));
        }
    return out;
}

void hsv(u32 p, float& h, float& s, float& v) {
    const float r = chR(p) / 255.0f, g = chG(p) / 255.0f, b = chB(p) / 255.0f;
    const float mx = std::max({r, g, b}), mn = std::min({r, g, b}), d = mx - mn;
    v = mx, s = mx > 0 ? d / mx : 0, h = 0;
    if (d <= 0) return;
    if (mx == r) h = 60 * std::fmod((g - b) / d + 6, 6.0f);
    else if (mx == g) h = 60 * ((b - r) / d + 2);
    else h = 60 * ((r - g) / d + 4);
}
// Pixels of one hue range (saturated) repainted in `to`, shaded by their brightness against `ref`.
void repaintHue(Img& img, float lo, float hi, float minSat, const u8 to[3], float ref) {
    for (u32& p : img.px) {
        if (chA(p) < 8) continue;
        float h, s, v;
        hsv(p, h, s, v);
        const bool in = lo <= hi ? h >= lo && h <= hi : h >= lo || h <= hi;
        if (!in || s < minSat) continue;
        const float w = std::clamp((s - minSat) / 0.15f, 0.0f, 1.0f), shade = v / ref;
        auto mix = [&](u32 c, u8 t) { return u32(std::clamp(c + (std::clamp(t * shade, 0.0f, 255.0f) - c) * w, 0.0f, 255.0f)); };
        p = packRgba(mix(chR(p), to[0]), mix(chG(p), to[1]), mix(chB(p), to[2]), chA(p));
    }
}

// The cap emblem: the largest white patch in the top half; filled with `disc` and a glyph drawn in
// `ink` (strokes in -1..1 across the patch, y down).
void redrawEmblem(Img& img, const std::vector<std::vector<std::pair<float, float>>>& strokes, float width, u32 disc, u32 ink) {
    const int w = img.w, h = img.h;
    std::vector<int> label(w * h, -1);
    int best = -1, bestCount = 0;
    std::vector<int> count;
    for (int y0 = 0; y0 < h * 55 / 100; y0++)
        for (int x0 = 0; x0 < w; x0++) {
            auto white = [&](int x, int y) {
                const u32 p = img.at(x, y);
                const u32 mn = std::min({chR(p), chG(p), chB(p)}), mx = std::max({chR(p), chG(p), chB(p)});
                return chA(p) > 128 && mn > 165 && mx - mn < 60;
            };
            if (label[y0 * w + x0] >= 0 || !white(x0, y0)) continue;
            const int id = static_cast<int>(count.size());
            count.push_back(0);
            std::vector<std::pair<int, int>> stack{{x0, y0}};
            label[y0 * w + x0] = id;
            while (!stack.empty()) {
                auto [x, y] = stack.back();
                stack.pop_back();
                count[id]++;
                const int nx[4] = {x + 1, x - 1, x, x}, ny[4] = {y, y, y + 1, y - 1};
                for (int k = 0; k < 4; k++)
                    if (nx[k] >= 0 && ny[k] >= 0 && nx[k] < w && ny[k] < h * 55 / 100 && label[ny[k] * w + nx[k]] < 0 && white(nx[k], ny[k]))
                        label[ny[k] * w + nx[k]] = id, stack.push_back({nx[k], ny[k]});
            }
            if (count[id] > bestCount) best = id, bestCount = count[id];
        }
    if (best < 0 || bestCount < 6) return;
    int x0 = w, y0 = h, x1 = -1, y1 = -1;
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w; x++)
            if (label[y * w + x] == best) x0 = std::min(x0, x), x1 = std::max(x1, x), y0 = std::min(y0, y), y1 = std::max(y1, y);
    const float cx = (x0 + x1 + 1) / 2.0f, cy = (y0 + y1 + 1) / 2.0f, rx = (x1 - x0 + 1) / 2.0f, ry = (y1 - y0 + 1) / 2.0f;
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w; x++) {
            if (label[y * w + x] != best) continue;
            // 4x4 samples per pixel against the strokes
            int hit = 0;
            for (int sy = 0; sy < 4; sy++)
                for (int sx = 0; sx < 4; sx++) {
                    const float u = (x + (sx + 0.5f) / 4 - cx) / rx, v = (y + (sy + 0.5f) / 4 - cy) / ry;
                    bool on = false;
                    for (const auto& line : strokes)
                        for (std::size_t k = 0; k + 1 < line.size() && !on; k++) {
                            const float ax = line[k].first, ay = line[k].second, bx = line[k + 1].first, by = line[k + 1].second;
                            const float dx = bx - ax, dy = by - ay, l2 = dx * dx + dy * dy;
                            const float t = l2 > 0 ? std::clamp(((u - ax) * dx + (v - ay) * dy) / l2, 0.0f, 1.0f) : 0;
                            const float ex = u - (ax + t * dx), ey = v - (ay + t * dy);
                            on = ex * ex + ey * ey <= width * width / 4;
                        }
                    hit += on;
                }
            const float c = hit / 16.0f;
            auto mix = [&](u32 a, u32 b) { return u32(a + (float(b) - float(a)) * c); };
            img.at(x, y) = packRgba(mix(chR(disc), chR(ink)), mix(chG(disc), chG(ink)), mix(chB(disc), chB(ink)), chA(img.at(x, y)));
        }
}

// An uncompressed true-colour TGA (24 or 32 bits), as tools/icon2tga.py writes.
Img readTga(const std::filesystem::path& p) {
    Img img;
    std::ifstream f(p, std::ios::binary);
    std::vector<u8> d((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    if (d.size() < 18 || d[2] != 2 || (d[16] != 32 && d[16] != 24)) return img;
    const int w = d[12] | d[13] << 8, h = d[14] | d[15] << 8, bpp = d[16] / 8;
    const std::size_t start = 18 + d[0];
    if (w <= 0 || h <= 0 || w > 1024 || h > 1024 || start + std::size_t(w) * h * bpp > d.size()) return img;
    const bool top = d[17] & 0x20;
    img.w = w, img.h = h, img.px.resize(w * h);
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w; x++) {
            const u8* q = &d[start + (std::size_t(y) * w + x) * bpp];
            img.at(x, top ? y : h - 1 - y) = packRgba(q[2], q[1], q[0], bpp == 4 ? q[3] : 255);
        }
    return img;
}

// The player's own icon for a character: icons/<character's settings.ini name>.tga in the mods folder or
// a mod (a later mod's wins), a mod character's icon.tga in its own folder (tools/icon2tga.py makes one
// from a picture), or G2C_ICONS=<dir> (testing). Empty for none.
Img ownIconFile(int c, const std::vector<std::filesystem::path>& patchRoots, std::filesystem::path* from) {
    const std::string id = qolInfo(Qol::Character).ids[c];
    std::vector<std::filesystem::path> files;
    if (const char* e = std::getenv("G2C_ICONS")) files.push_back(std::filesystem::path(e) / (id + ".tga"));
    if (const std::filesystem::path own = customCharacterFolder(c); !own.empty()) files.push_back(own / "icon.tga");
    for (auto it = patchRoots.rbegin(); it != patchRoots.rend(); ++it)
        if (isModRoot(*it)) files.push_back(*it / "icons" / (id + ".tga"));
    std::error_code ec;
    for (const auto& f : files)
        if (std::filesystem::is_regular_file(f, ec)) {
            if (from) *from = f;
            return readTga(f);
        }
    return {};
}

// What the icons are drawn from: the Mii-select icons by TPL name, the player's own pictures, and the
// Chimp's letter mark.
struct IconArt {
    std::function<Img(const char*)> mii;
    std::function<Img(int)> own;
    std::function<Img()> chimpMark;
};

// The Chimp's head from his letters' grey mark: the white round it see-through (the light region
// touching the edge), the dark outlines kept dark, each light region coloured by where it is: the tuft
// and top of the head grey, the big one round the eyes his purple sunglasses, the middle-sized ones
// (ears, muzzle) his tan face, the small ones (teeth, the lenses' shine) white; shaded by the mark.
Img chimpIcon(const Img& mark) {
    Img out;
    const int w = mark.w, h = mark.h;
    if (!w || !h) return out;
    out.w = w, out.h = h, out.px.assign(w * h, 0);
    auto level = [&](int x, int y) { return std::max({chR(mark.at(x, y)), chG(mark.at(x, y)), chB(mark.at(x, y))}); };
    std::vector<int> label(w * h, 0);
    std::vector<int> size(1, 0);
    std::vector<float> sumY(1, 0.0f);
    std::vector<bool> edge(1, false);
    for (int y0 = 0; y0 < h; y0++)
        for (int x0 = 0; x0 < w; x0++) {
            if (label[y0 * w + x0] || level(x0, y0) < 128) continue;
            const int id = static_cast<int>(size.size());
            size.push_back(0), sumY.push_back(0.0f), edge.push_back(false);
            std::vector<int> todo{y0 * w + x0};
            label[y0 * w + x0] = id;
            while (!todo.empty()) {
                const int i = todo.back();
                todo.pop_back();
                const int x = i % w, y = i / w;
                size[id]++, sumY[id] += static_cast<float>(y);
                if (x == 0 || y == 0 || x == w - 1 || y == h - 1) edge[id] = true;
                for (const auto [dx, dy] : {std::pair{1, 0}, {-1, 0}, {0, 1}, {0, -1}}) {
                    const int nx = x + dx, ny = y + dy;
                    if (nx < 0 || ny < 0 || nx >= w || ny >= h || label[ny * w + nx] || level(nx, ny) < 128) continue;
                    label[ny * w + nx] = id;
                    todo.push_back(ny * w + nx);
                }
            }
        }
    static constexpr u8 kFur[3] = {150, 148, 160}, kGlasses[3] = {140, 90, 210}, kFace[3] = {236, 206, 170}, kWhite[3] = {250, 250, 250}, kLine[3] = {40, 34, 46};
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w; x++) {
            const int id = label[y * w + x];
            if (id && edge[id]) continue;  // the white round it
            const float v = static_cast<float>(level(x, y));
            const u8* c = kLine;
            float k = 0.4f + 0.6f * v / 128.0f;
            if (id) {
                const float cy = sumY[id] / size[id] / h;
                const int scaled = size[id] * 4096 / (w * h);  // (its size in a 64 x 64 mark)
                c = cy < 0.45f ? kFur : scaled > 100 && cy < 0.7f ? kGlasses : scaled >= 20 && cy < 0.85f ? kFace : kWhite;
                k = v / 255.0f;
            }
            out.at(x, y) = packRgba(static_cast<u32>(c[0] * k), static_cast<u32>(c[1] * k), static_cast<u32>(c[2] * k), 255);
        }
    return out;
}

// Character c's icon in a slot whose disc art is `orig` (Mario's or Luigi's), with Toad's and
// Yoshi's colours `toadColour` / `yoshiColour`; empty for none (the disc's stays: Mario, Luigi).
Img paintIcon(Character c, const Img& orig, int margin, int toadColour, int yoshiColour, const IconArt& art) {
    Img out;
    if (c != Character::Mario && c != Character::Luigi) {
        if (const Img own = art.own(static_cast<int>(c)); own.w) return fitInto(own, orig.w, orig.h, margin);
    }
    switch (c) {
    case Character::Toad: {
        out = fitInto(art.mii("MyMiiKinopio.tpl"), orig.w, orig.h, margin);
        static const u8 kToad[5][3] = {{220, 30, 30}, {40, 90, 230}, {245, 205, 30}, {50, 175, 60}, {140, 60, 200}};
        if (toadColour > 0 && toadColour < 5) repaintHue(out, 340, 20, 0.45f, kToad[toadColour], 0.86f);
        break;
    }
    case Character::Peach: out = fitInto(art.mii("MyMiiPeach.tpl"), orig.w, orig.h, margin); break;
    case Character::Chimp: if (art.chimpMark) out = fitInto(chimpIcon(art.chimpMark()), orig.w, orig.h, margin); break;
    case Character::Rosalina: out = fitInto(art.mii("MyMiiRosetta.tpl"), orig.w, orig.h, margin); break;
    case Character::Daisy: {  // Peach's icon in Daisy's orange (dress and crown jewels stay where they are)
        out = fitInto(art.mii("MyMiiPeach.tpl"), orig.w, orig.h, margin);
        static const u8 orange[3] = {250, 160, 30};
        repaintHue(out, 290, 355, 0.25f, orange, 0.85f);
        break;
    }
    case Character::Yoshi: {
        out = fitInto(art.mii("MyMiiYoshi.tpl"), orig.w, orig.h, margin);
        if (yoshiColour > 0 && yoshiColour < static_cast<int>(std::size(kYoshiColours)))
            for (u32& p : out.px) p = yoshiPaint(p, yoshiColour);
        break;
    }
    case Character::Wario: {
        out = orig;
        static const u8 yellow[3] = {255, 214, 20};
        repaintHue(out, 340, 18, 0.5f, yellow, 0.85f);  // Mario's red cap
        repaintHue(out, 75, 170, 0.35f, yellow, 0.75f); // or Luigi's green one
        redrawEmblem(out, {{{-0.62f, -0.48f}, {-0.32f, 0.5f}, {0.0f, -0.12f}, {0.32f, 0.5f}, {0.62f, -0.48f}}}, 0.30f, packRgba(250, 250, 250, 255), packRgba(40, 70, 210, 255));
        break;
    }
    case Character::Waluigi: {
        out = orig;
        static const u8 purple[3] = {120, 45, 185};
        repaintHue(out, 75, 170, 0.35f, purple, 0.75f); // Luigi's green cap
        repaintHue(out, 340, 18, 0.5f, purple, 0.85f);  // or Mario's red one
        redrawEmblem(out, {{{-0.38f, 0.58f}, {-0.38f, -0.48f}, {0.48f, -0.48f}}}, 0.32f, packRgba(255, 212, 30, 255), packRgba(95, 30, 150, 255));
        break;
    }
    case Character::PrincessLuigi: {  // Luigi's own icon with a gold crown on his cap
        out = orig;
        // the crown's outline in the icon's space (0..1, y down): a band with three points
        static const float kCrown[][2] = {{0.30f, 0.30f}, {0.27f, 0.08f}, {0.39f, 0.19f}, {0.50f, 0.02f}, {0.61f, 0.19f},
                                          {0.73f, 0.08f}, {0.70f, 0.30f}};
        constexpr int n = static_cast<int>(std::size(kCrown));
        auto inside = [&](float u, float v) {
            bool in = false;
            for (int i = 0, j = n - 1; i < n; j = i++)
                if ((kCrown[i][1] > v) != (kCrown[j][1] > v) &&
                    u < (kCrown[j][0] - kCrown[i][0]) * (v - kCrown[i][1]) / (kCrown[j][1] - kCrown[i][1]) + kCrown[i][0])
                    in = !in;
            return in;
        };
        const float px = 1.0f / std::max(out.w, 1);
        for (int y = 0; y < out.h; y++)
            for (int x = 0; x < out.w; x++) {
                const float u = (x + 0.5f) / out.w, v = (y + 0.5f) / out.h;
                if (inside(u, v)) {
                    const bool jewel = std::hypot(u - 0.5f, v - 0.22f) < 0.045f;
                    const float shade = 0.85f + 0.3f * (0.30f - v);
                    out.at(x, y) = jewel ? packRgba(40, 120, 235, 255)
                                         : packRgba(static_cast<u32>(std::min(255.0f, 250 * shade)), static_cast<u32>(std::min(255.0f, 196 * shade)), 40, 255);
                } else if (inside(u - px * 1.5f, v) || inside(u + px * 1.5f, v) || inside(u, v - px * 1.5f) || inside(u, v + px * 1.5f)) {
                    out.at(x, y) = packRgba(110, 70, 10, 255);  // outline
                }
            }
        break;
    }
    default: break;
    }
    return out;
}

// A file of a (Yaz0) archive on the disc (or a mod's copy of it).
std::vector<u8> discArchiveFile(const std::filesystem::path& gameData, const std::vector<std::filesystem::path>& patchRoots, const char* arc, const std::string& name) {
    std::ifstream f(discHostPath(gameData, patchRoots, arc), std::ios::binary);
    const std::vector<u8> d((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    return rarcFile(yaz0(d), name);
}

struct Saved {
    std::vector<u16> orig, written;  // the slot's pixels (RGB5A3) as the disc has them / as last written
};

}  // namespace

std::vector<u8> Machine::discArchive(const char* arc, const std::string& name) {
    if (!mIos) return {};
    return discArchiveFile(mIos->gameData, mIos->patchRoots, arc, name);
}

// A character's head icon for the co-op name tags: the Star Bit bank's 64 x 64 Mario (or Luigi, for
// a character played on Luigi), painted as the HUD paints it, in that player's Toad and Yoshi colours.
std::vector<u32> Machine::coopCharacterIcon(int character, int toadColour, int yoshiColour, int& w, int& h) {
    w = h = 0;
    const std::filesystem::path gameData = mIos ? mIos->gameData : std::filesystem::path();
    const CharacterInfo& info = characterInfo(character);
    const Img orig = tplImage(discArchiveFile(gameData, patchRoots, "LayoutData/StarPieceBank.arc", info.luigiBase ? "MyBankIconLuigi.tpl" : "MyBankIconMario.tpl"));
    if (!orig.w) return {};
    std::vector<u8> miiArc;
    IconArt art;
    art.mii = [&](const char* n) {
        if (miiArc.empty()) {
            std::ifstream f(discHostPath(gameData, patchRoots, "LayoutData/MiiIcon.arc"), std::ios::binary);
            miiArc = yaz0(std::vector<u8>((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>()));
        }
        return tplImage(rarcFile(miiArc, n));
    };
    art.own = [this](int c) { return ownIconFile(c, patchRoots, nullptr); };
    art.chimpMark = [&] { return tplImage(discArchiveFile(gameData, patchRoots, "LayoutData/PostLetter.arc", "MyScoreAttackLetterMark.tpl")); };
    const Character c = static_cast<Character>(std::clamp(character, 0, static_cast<int>(Character::Count) - 1));
    Img icon = std::getenv("G2C_NO_ICONS") ? Img{} : paintIcon(c, orig, 2, toadColour, yoshiColour, art);
    if (icon.w != orig.w || icon.h != orig.h) icon = orig;
    w = icon.w, h = icon.h;
    return icon.px;
}

std::vector<u32> Machine::flagEmblem(const std::string& name, int& w, int& h) {
    const Img img = readTga(mDataDir / "flags" / (name + ".tga"));
    w = img.w, h = img.h;
    return img.px;
}

void Machine::installCharacterIcons() {
    if (std::getenv("G2C_NO_ICONS")) return;  // testing: the disc's icons, untouched
    struct State {
        std::map<std::string, Img> mii;  // MiiIcon.arc images by name, read once
        bool miiRead = false;
        std::map<u32, Saved> saved;      // by the slot's first byte
        struct Slot {
            u32 tpl = 0, data = 0;       // the TPL and its image data, as the layout was given them
            int w = 0, h = 0;
        };
        std::map<std::string, Slot> slots;  // the layouts' icon textures by name, to repaint after a switch
        int lookKey = -1;                // character and colours the icons were last painted for
        u32 fontSheets = 0;              // PictureFont's sheet image (first sheet)
        u32 fontGlyph = 0;               // its glyph info (to check it is still there)
        std::string tplName;             // the name asked of GetResource
        std::map<std::string, Img> modIcons;  // mods/icons/<character>.tga, by character, read once
        Img chimp;                       // the Chimp's letter mark (PostLetter.arc), read once
        bool chimpRead = false;
    };
    auto st = std::make_shared<State>();

    auto miiIcon = [this, st](const char* name) -> Img {
        if (!st->miiRead) {
            st->miiRead = true;
            const std::filesystem::path p = discHostPath(mIos ? mIos->gameData : std::filesystem::path(), patchRoots, "LayoutData/MiiIcon.arc");
            std::ifstream f(p, std::ios::binary);
            std::vector<u8> arc((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
            arc = yaz0(arc);
            for (const char* n : {"MyMiiKinopio.tpl", "MyMiiPeach.tpl", "MyMiiRosetta.tpl", "MyMiiYoshi.tpl"}) st->mii[n] = tplImage(rarcFile(arc, n));
            log(std::string("[icons] Mii icons ") + (st->mii["MyMiiPeach.tpl"].w ? "read" : "not found") + " from " + p.string());
        }
        auto it = st->mii.find(name);
        return it == st->mii.end() ? Img{} : it->second;
    };

    // The player's own icon for a character: <mods folder>/icons/<character's settings.ini name>.tga
    // (tools/icon2tga.py makes one from a picture), or G2C_ICONS=<dir> (testing).
    auto modIcon = [this, st](int c) -> Img {
        const std::string id = qolInfo(Qol::Character).ids[c];
        auto it = st->modIcons.find(id);
        if (it != st->modIcons.end()) return it->second;
        std::filesystem::path from;
        const Img img = ownIconFile(c, patchRoots, &from);
        if (!from.empty()) log("[icons] " + id + ": " + (img.w ? "own icon from " : "unreadable icon ") + from.string());
        st->modIcons[id] = img;
        return img;
    };

    // The icon for the current character in a slot whose disc art is `orig` (Mario's or Luigi's);
    // empty for none (the disc's stays).
    // the Chimp's letter mark, read once
    auto chimpMark = [this, st]() -> Img {
        if (!st->chimpRead) {
            st->chimpRead = true;
            st->chimp = tplImage(discArchiveFile(mIos ? mIos->gameData : std::filesystem::path(), patchRoots, "LayoutData/PostLetter.arc", "MyScoreAttackLetterMark.tpl"));
            log(std::string("[icons] the Chimp's letter mark ") + (st->chimp.w ? "read" : "not found"));
        }
        return st->chimp;
    };
    auto iconFor = [this, miiIcon, modIcon, chimpMark](const Img& orig, int margin) -> Img {
        IconArt art{miiIcon, modIcon, chimpMark};
        return paintIcon(static_cast<Character>(qolValue(Qol::Character)), orig, margin, qolValue(Qol::ToadColor), qolValue(Qol::YoshiColor), art);
    };

    // A slot of w x h RGB5A3 pixels: read through `get`, written through `put` (pixel index order).
    // Its disc pixels are kept by `key`; a character without an icon gets them back.
    auto apply = [this, st, iconFor](u32 key, int w, int h, int margin, const std::function<u16(int, int)>& get, const std::function<void(int, int, u16)>& put) {
        std::vector<u16> now(w * h);
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++) now[y * w + x] = get(x, y);
        Saved& s = st->saved[key];
        if (s.written.empty() || now != s.written) s.orig = now, s.written.clear();
        Img orig;
        orig.w = w, orig.h = h, orig.px.resize(w * h);
        for (int i = 0; i < w * h; i++) orig.px[i] = from5a3(s.orig[i]);
        const Img icon = iconFor(orig, margin);
        const std::vector<u16>* want = &s.orig;
        std::vector<u16> mine;
        if (icon.w == w && icon.h == h) {
            mine.resize(w * h);
            for (int i = 0; i < w * h; i++) mine[i] = to5a3(icon.px[i]);
            want = &mine;
        }
        if (*want == now) {
            if (!mine.empty()) s.written = mine;
            return;
        }
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++) put(x, y, (*want)[y * w + x]);
        s.written = mine.empty() ? std::vector<u16>{} : mine;
    };

    auto onLuigi = [this] { return characterInfo(qolValue(Qol::Character)).luigiBase; };

    // Life counter and bank icons, as a layout fetches them.
    hook("GetResource__12LayoutHolderFUlPCcPUl", [this, st](CpuContext& c) {
        st->tplName.clear();
        for (u32 q = 0; q < 40 && mMem->isMapped(c.gpr[5] + q, 1); q++) {
            const char ch = static_cast<char>(mMem->read8(c.gpr[5] + q));
            if (!ch) break;
            st->tplName += ch;
        }
        return false;
    });
    // ... and patched as it goes to a TexMap (nw4r::lyt::TexMap::ReplaceImage(TPLPalette*, id), right
    // after; the layout asks for each texture by name, then sets it). (A return hook on GetResource
    // itself broke the layouts' material setup.)
    auto takeTpl = [this, st, apply](const std::string& n, u32 t) {
        if (n != "MyMarios.tpl" && n != "MyLuigi.tpl" && n != "MyBankIconMario.tpl" && n != "MyBankIconLuigi.tpl") return;
        if (!mMem->isMapped(t, 0x40) || mMem->read32(t) != 0x0020AF30) return;
        // (TPLBind turns the offsets into addresses once the layout has it: either form)
        auto at = [t](u32 v) { return v >= 0x80000000u ? v : t + v; };
        if (!mMem->isMapped(at(mMem->read32(t + 8)), 4)) return;
        const u32 ih = at(mMem->read32(at(mMem->read32(t + 8))));
        if (!mMem->isMapped(ih, 12)) return;
        const int h = mMem->read16(ih), w = mMem->read16(ih + 2);
        const u32 fmt = mMem->read32(ih + 4), data = at(mMem->read32(ih + 8));
        if (fmt != RGB5A3 || w % 4 || h % 4 || w > 256 || h > 256 || !mMem->isMapped(data, w * h * 2)) return;
        // Both Mario's and Luigi's get it: only the one for the player the game runs (which the
        // save decides) is ever shown.
        apply(data, w, h, 0, [this, data, w](int x, int y) { return mMem->read16(data + offset5a3(x, y, w)); },
              [this, data, w](int x, int y, u16 v) { mMem->write16(data + offset5a3(x, y, w), v); });
        st->slots[n] = {t, data, w, h};
    };
    hook("ReplaceImage__Q34nw4r3lyt6TexMapFP10TPLPaletteUl", [st, takeTpl](CpuContext& c) {
        const std::string n = st->tplName;
        st->tplName.clear();
        takeTpl(n, c.gpr[4]);
        return false;
    });
    // A layout animation that changes a picture (the life counter's "Luigi" switches it to
    // MyLuigi.tpl) loads its textures once, as the animation is set up
    // (nw4r::lyt::AnimTransformBasic::SetResource: the AnimationBlock's file names, at +0x14 offsets
    // from there, become TPLPalette* in the animation's +0x14 array), and applies them later, so the
    // ReplaceImage hook above never sees them by name. They are taken here, right after the setup.
    auto anim = std::make_shared<std::pair<u32, u32>>(0, 0);
    hook("SetResource__Q34nw4r3lyt18AnimTransformBasicFPCQ44nw4r3lyt3res14AnimationBlockPQ34nw4r3lyt16ResourceAccessorUs",
         [anim](CpuContext& c) {
             *anim = {c.gpr[3], c.gpr[4]};
             return false;
         });
    hookAfter("SetResource__Q34nw4r3lyt18AnimTransformBasicFPCQ44nw4r3lyt3res14AnimationBlockPQ34nw4r3lyt16ResourceAccessorUs",
              [this, anim, takeTpl](CpuContext&) {
                  const auto [self, block] = *anim;
                  *anim = {0, 0};
                  if (!mMem->isMapped(self + 0x14, 4) || !mMem->isMapped(block + 0x14, 4)) return;
                  const u32 tex = mMem->read32(self + 0x14), n = mMem->read16(block + 0xC), table = block + 0x14;
                  for (u32 i = 0; i < n && i < 64 && tex && mMem->isMapped(tex + i * 4, 4) && mMem->isMapped(table + i * 4, 4); i++) {
                      std::string name;
                      for (u32 at = table + mMem->read32(table + i * 4), q = 0; q < 40 && mMem->isMapped(at + q, 1); q++) {
                          const char ch = static_cast<char>(mMem->read8(at + q));
                          if (!ch) break;
                          name += ch;
                      }
                      takeTpl(name, mMem->read32(tex + i * 4));
                  }
              });

    // PictureFont: found as it is set up (cell 36 x 35, 4 sheets of 128 x 256 RGB5A3, 3 x 7 cells).
    // FontInformation: the glyph info pointer at +8; FontTextureGlyph: cell width, height (+0, +1),
    // sheet size (+4), count, format, columns, rows, width, height (+8..+12), sheet image (+0x14).
    auto paintFont = [this, st, apply, onLuigi]() {
        const u32 g = st->fontGlyph;
        if (!g || !mMem->isMapped(g, 0x18) || mMem->read8(g) != 36 || mMem->read8(g + 1) != 35 || mMem->read32(g + 0x14) != st->fontSheets) return;
        const u32 sheetSize = mMem->read32(g + 4);
        const int cols = mMem->read16(g + 0xC), rows = mMem->read16(g + 0xE), sw = mMem->read16(g + 0x10);
        auto cellOf = [&](int index, int& sheet, int& x0, int& y0) {
            sheet = index / (cols * rows);
            const int cell = index % (cols * rows);
            x0 = (cell % cols) * 37, y0 = (cell / cols) * 36;
        };
        // Mario's glyph (19) always; Luigi's (29) too for a character played on Luigi, else it
        // keeps (or gets back) the disc's, for text that means Luigi himself.
        for (const int glyph : {19, 29}) {
            int s, x0, y0;
            cellOf(glyph, s, x0, y0);
            const u32 base = st->fontSheets + s * sheetSize, key = base + offset5a3(x0, y0, sw);
            if (!mMem->isMapped(base, sheetSize)) continue;
            if (glyph == 19 || onLuigi()) {
                apply(key, 36, 35, 1, [this, base, x0, y0, sw](int x, int y) { return mMem->read16(base + offset5a3(x0 + x, y0 + y, sw)); },
                      [this, base, x0, y0, sw](int x, int y, u16 v) { mMem->write16(base + offset5a3(x0 + x, y0 + y, sw), v); });
            } else if (auto it = st->saved.find(key); it != st->saved.end() && !it->second.written.empty()) {
                for (int y = 0; y < 35; y++)
                    for (int x = 0; x < 36; x++) mMem->write16(base + offset5a3(x0 + x, y0 + y, sw), it->second.orig[y * 36 + x]);
                it->second.written.clear();
            }
        }
    };
    hook("SetResourceBuffer__Q44nw4r2ut6detail11ResFontBaseFPvPQ34nw4r2ut15FontInformation", [this, st](CpuContext& c) {
        const u32 finf = c.gpr[5];
        if (!mMem->isMapped(finf + 8, 4)) return false;
        const u32 g = mMem->read32(finf + 8);
        if (!mMem->isMapped(g, 0x18)) return false;
        if (mMem->read8(g) == 36 && mMem->read8(g + 1) == 35 && mMem->read16(g + 8) == 4 && mMem->read16(g + 0xA) == RGB5A3 && mMem->read16(g + 0x10) == 128 &&
            mMem->read16(g + 0x12) == 256) {
            st->fontGlyph = g, st->fontSheets = mMem->read32(g + 0x14);
            log("[icons] PictureFont found");
        }
        return false;
    });
    // The layouts are stationed and fetch their textures once, so after a character switch the
    // recorded ones are painted again. The memory may have been freed and reused since (a scene
    // change), so a slot is only touched if its TPL still has the same header and its pixels are
    // still the ones kept for it; else it is forgotten (reused memory would be taken for disc art).
    auto repaintAll = [this, st, apply, paintFont] {
        for (auto it = st->slots.begin(); it != st->slots.end();) {
            const auto [t, data, w, h] = it->second;
            // TPLBind turns the TPL's offsets into addresses once the layout has it, so either form
            auto at = [t = t](u32 v) { return v >= 0x80000000u ? v : t + v; };
            bool ok = mMem->isMapped(t, 0x40) && mMem->read32(t) == 0x0020AF30 && mMem->isMapped(at(mMem->read32(t + 8)), 4);
            if (ok) {
                const u32 ih = at(mMem->read32(at(mMem->read32(t + 8))));
                ok = mMem->isMapped(ih, 12) && mMem->read16(ih) == h && mMem->read16(ih + 2) == w && mMem->read32(ih + 4) == RGB5A3 &&
                     at(mMem->read32(ih + 8)) == data && mMem->isMapped(data, w * h * 2);
            }
            const auto s = st->saved.find(data);
            if (ok && s != st->saved.end()) {
                std::vector<u16> now(w * h);
                for (int y = 0; y < h; y++)
                    for (int x = 0; x < w; x++) now[y * w + x] = mMem->read16(data + offset5a3(x, y, w));
                ok = now == s->second.written || now == s->second.orig;
            } else {
                ok = false;
            }
            static const bool probe = std::getenv("G2C_CHAR_PROBE") != nullptr;
            if (probe) std::printf("[icons] repaint %s: %s\n", it->first.c_str(), ok ? "ok" : "dropped");
            if (!ok) {  // forgotten, not its saved pixels: another icon may have been loaded at that address since
                it = st->slots.erase(it);
                continue;
            }
            apply(data, w, h, 0, [this, data = data, w = w](int x, int y) { return mMem->read16(data + offset5a3(x, y, w)); },
                  [this, data = data, w = w](int x, int y, u16 v) { mMem->write16(data + offset5a3(x, y, w), v); });
            ++it;
        }
        paintFont();
    };
    repaintIcons = repaintAll;
    // Each scene start (MarioHolder is made with it), with the character chosen then.
    hookAfter("__ct__11MarioHolderFv", [repaintAll](CpuContext&) { repaintAll(); });
    // A colour changed live (the settings) repaints too: a key of the look, compared every frame
    // on a hook the game runs each frame anyway.
    hook("updateMode__26StarPointerOnOffControllerFv", [this, st, repaintAll](CpuContext&) {
        const int key = qolValue(Qol::Character) | qolValue(Qol::ToadColor) << 8 | qolValue(Qol::YoshiColor) << 16;
        if (key != st->lookKey) {
            st->lookKey = key;
            repaintAll();
        }
        return false;
    });
}

}  // namespace g2c
