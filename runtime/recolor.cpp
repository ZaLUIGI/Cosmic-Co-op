#include "recolor.hpp"

#include "gx/texture.hpp"

#include <algorithm>
#include <cmath>

namespace g2c {

// Yoshi's colours (Qol::YoshiColor, in its order; green is the disc's). His green body and hands
// (CMPR textures YoshiGreen, YoshiHand, and the green edge of YoshiEtc) are repainted: each pixel's
// share of Yoshi green (hue 70-170 degrees, saturated) takes the new colour, shaded by the pixel's
// brightness against his usual green's; white, the red saddle, the orange shoes and the eyes stay.
const u8 kYoshiColours[13][3] = {
    {51, 171, 45}, {232, 44, 40}, {44, 96, 236}, {250, 214, 34}, {250, 124, 184},
    {96, 202, 250}, {150, 74, 214}, {250, 142, 32}, {54, 54, 62}, {246, 246, 246},
    {238, 83, 22}, {37, 245, 245},  // fire and cyan: the bright colours of the game's own Dash Yoshi and Blimp Yoshi
    {130, 138, 42},                 // olive
};
u32 yoshiPaint(u32 px, int colour) {
    const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
    const float mx = std::max({r, g, b}), mn = std::min({r, g, b}), d = mx - mn;
    if (mx <= 0.02f || d <= 0.0f || g < mx) return px;  // green must be the strongest channel
    const float sat = d / mx;
    float hue = 60.0f * (2.0f + (b - r) / d);  // green is the largest channel
    const float hw = hue < 70 ? 0 : hue < 85 ? (hue - 70) / 15 : hue <= 150 ? 1 : hue < 170 ? (170 - hue) / 20 : 0;
    const float sw = std::clamp((sat - 0.15f) / 0.2f, 0.0f, 1.0f);
    const float w = hw * sw;
    if (w <= 0) return px;
    const float shade = mx / (171.0f / 255.0f);
    const u8* t = kYoshiColours[colour];
    auto mix = [&](float orig, float target) {
        const float v = std::clamp(target / 255.0f * shade, 0.0f, 1.0f);
        return static_cast<u32>(std::lround((orig + (v - orig) * w) * 255.0f));
    };
    return packRgba(mix(r, t[0]), mix(g, t[1]), mix(b, t[2]), chA(px));
}


namespace {

u16 be16(const u8* p) { return static_cast<u16>((p[0] << 8) | p[1]); }
void put16(u8* p, u16 v) { p[0] = static_cast<u8>(v >> 8), p[1] = static_cast<u8>(v); }

u32 from565(u16 v) {
    const u32 r = (v >> 11) & 31, g = (v >> 5) & 63, b = v & 31;
    return packRgba((r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2), 255);
}
u16 to565(u32 c) {
    return static_cast<u16>(((chR(c) * 31 + 127) / 255) << 11 | ((chG(c) * 63 + 127) / 255) << 5 | ((chB(c) * 31 + 127) / 255));
}

// The byte offset of the 4x4 block at block column bx, block row by (CMPR: 8x8 tiles in rows, each
// holding four 4x4 blocks: top left, top right, bottom left, bottom right).
u32 blockOffset(u32 w, u32 bx, u32 by) {
    const u32 tilesPerRow = (w + 7) / 8;
    return (((by / 2) * tilesPerRow + bx / 2) * 4 + (by % 2) * 2 + (bx % 2)) * 8;
}

// Makes two equal RGB565 end colours differ by one step of blue with c0 > c1, without wrapping
// into the green bits.
void separate(u16& c0, u16& c1) {
    if ((c0 & 31) < 31) c0++;
    else c1--;
}

int dist2(u32 a, u32 b) {
    const int dr = static_cast<int>(chR(a)) - static_cast<int>(chR(b)), dg = static_cast<int>(chG(a)) - static_cast<int>(chG(b)),
              db = static_cast<int>(chB(a)) - static_cast<int>(chB(b));
    return dr * dr + dg * dg + db * db;
}

// Encodes 16 pixels (row-major) as one CMPR block.
void encodeBlock(const u32 px[16], u8 out[8]) {
    bool transparent = false;
    for (int k = 0; k < 16; k++) transparent |= chA(px[k]) < 128;
    int best = -1, ia = 0, ib = 0;
    for (int i = 0; i < 16; i++) {
        if (chA(px[i]) < 128) continue;
        for (int j = i; j < 16; j++) {
            if (chA(px[j]) < 128) continue;
            const int d = dist2(px[i], px[j]);
            if (d > best) best = d, ia = i, ib = j;
        }
    }
    u16 c0 = best < 0 ? 0 : to565(px[ia]), c1 = best < 0 ? 0 : to565(px[ib]);
    if (transparent) {
        if (c0 > c1) std::swap(c0, c1);
    } else {
        if (c0 < c1) std::swap(c0, c1);
        if (c0 == c1) separate(c0, c1);
    }
    const u32 a = from565(c0), b = from565(c1);
    u32 pal[4] = {a, b, 0, 0};
    if (!transparent) {
        pal[2] = packRgba((2 * chR(a) + chR(b)) / 3, (2 * chG(a) + chG(b)) / 3, (2 * chB(a) + chB(b)) / 3, 255);
        pal[3] = packRgba((chR(a) + 2 * chR(b)) / 3, (chG(a) + 2 * chG(b)) / 3, (chB(a) + 2 * chB(b)) / 3, 255);
    } else {
        pal[2] = packRgba((chR(a) + chR(b)) / 2, (chG(a) + chG(b)) / 2, (chB(a) + chB(b)) / 2, 255);
    }
    u32 bits = 0;
    for (int k = 0; k < 16; k++) {
        u32 pick = 3;
        if (!transparent || chA(px[k]) >= 128) {
            int bd = 1 << 30;
            for (u32 q = 0; q < (transparent ? 3u : 4u); q++) {
                const int d = dist2(px[k], pal[q]);
                if (d < bd) bd = d, pick = q;
            }
        }
        bits |= pick << (30 - 2 * k);
    }
    put16(out, c0), put16(out + 2, c1);
    out[4] = static_cast<u8>(bits >> 24), out[5] = static_cast<u8>(bits >> 16), out[6] = static_cast<u8>(bits >> 8), out[7] = static_cast<u8>(bits);
}

float segDist(float px, float py, float ax, float ay, float bx, float by) {
    const float vx = bx - ax, vy = by - ay, wx = px - ax, wy = py - ay;
    const float l2 = vx * vx + vy * vy;
    const float t = l2 > 0 ? std::clamp((wx * vx + wy * vy) / l2, 0.0f, 1.0f) : 0.0f;
    const float dx = wx - t * vx, dy = wy - t * vy;
    return std::sqrt(dx * dx + dy * dy);
}

u32 mix(u32 a, u32 b, float t) {
    auto l = [t](u32 x, u32 y) { return static_cast<u32>(std::lround(x + (static_cast<float>(y) - static_cast<float>(x)) * t)); };
    return packRgba(l(chR(a), chR(b)), l(chG(a), chG(b)), l(chB(a), chB(b)), chA(a));
}

}  // namespace

void cmprRepaint(u8* data, u32 w, u32 h, const std::function<u32(u32, u32, u32)>& f) {
    std::vector<u32> px;
    decodeTextureBytes(data, textureByteSize(w, h, CMPR), w, h, CMPR, nullptr, 0, px);
    if (px.size() < w * h) return;
    for (u32 by = 0; by < h / 4; by++) {
        for (u32 bx = 0; bx < w / 4; bx++) {
            u32 block[16];
            bool same = true;
            for (int k = 0; k < 16; k++) {
                const u32 x = bx * 4 + k % 4, y = by * 4 + k / 4;
                block[k] = f(x, y, px[y * w + x]);
                same &= block[k] == px[y * w + x];
            }
            if (same) continue;  // untouched blocks keep the disc's bytes (no re-encode loss)
            encodeBlock(block, data + blockOffset(w, bx, by));
        }
    }
}

void cmprRepaintEnds(u8* data, u32 w, u32 h, const std::function<u32(u32, u32, u32)>& f) {
    for (u32 by = 0; by < h / 4; by++) {
        for (u32 bx = 0; bx < w / 4; bx++) {
            u8* b = data + blockOffset(w, bx, by);
            const u16 c0 = be16(b), c1 = be16(b + 2);
            const bool opaque = c0 > c1;  // (c0 <= c1: three colours and transparent)
            const u32 x = bx * 4 + 2, y = by * 4 + 2;
            const u32 e0 = from565(c0), e1 = from565(c1);
            u16 n0 = to565(f(x, y, e0)), n1 = to565(f(x, y, e1));
            if (n0 == c0 && n1 == c1) continue;
            u32 bits = static_cast<u32>(b[4]) << 24 | static_cast<u32>(b[5]) << 16 | static_cast<u32>(b[6]) << 8 | b[7];
            // keep the block's mode: its end colours in the order that mode needs, the picks with them
            const bool swap = opaque ? n0 < n1 : n0 > n1;
            if (swap) {
                std::swap(n0, n1);
                u32 out = 0;
                for (int k = 0; k < 16; k++) {
                    u32 q = (bits >> (30 - 2 * k)) & 3;
                    if (opaque) q ^= 1;              // 0<->1, 2<->3 (the two thirds trade places)
                    else if (q < 2) q ^= 1;          // 0<->1; the half and transparent stay
                    out |= q << (30 - 2 * k);
                }
                bits = out;
            }
            if (opaque && n0 == n1) separate(n0, n1);
            put16(b, n0), put16(b + 2, n1);
            b[4] = static_cast<u8>(bits >> 24), b[5] = static_cast<u8>(bits >> 16), b[6] = static_cast<u8>(bits >> 8), b[7] = static_cast<u8>(bits);
        }
    }
}

bool cmprDrawEmblem(u8* data, u32 w, u32 h, const Glyph& glyph, u32 ink, u32 outline, Oval& oval) {
    std::vector<u32> px;
    decodeTextureBytes(data, textureByteSize(w, h, CMPR), w, h, CMPR, nullptr, 0, px);
    if (px.size() < w * h) return false;
    auto whiteish = [](u32 c) {
        const u32 lo = std::min({chR(c), chG(c), chB(c)}), hi = std::max({chR(c), chG(c), chB(c)});
        return lo > 180 && hi - lo < 45;
    };
    if (!oval.valid) {
        // The largest 4-connected white area that isn't most of the texture.
        std::vector<int> label(w * h, -1);
        std::vector<u32> x0s, y0s, x1s, y1s;
        std::vector<int> sizes;
        std::vector<u32> stack;
        for (u32 s = 0; s < w * h; s++) {
            if (label[s] >= 0 || !whiteish(px[s])) continue;
            const int id = static_cast<int>(sizes.size());
            int size = 0;
            u32 bx0 = w, by0 = h, bx1 = 0, by1 = 0;
            stack.assign(1, s);
            label[s] = id;
            while (!stack.empty()) {
                const u32 q = stack.back();
                stack.pop_back();
                size++;
                const u32 x = q % w, y = q / w;
                bx0 = std::min(bx0, x), bx1 = std::max(bx1, x), by0 = std::min(by0, y), by1 = std::max(by1, y);
                const u32 nb[4] = {x > 0 ? q - 1 : q, x + 1 < w ? q + 1 : q, y > 0 ? q - w : q, y + 1 < h ? q + w : q};
                for (u32 n : nb) {
                    if (label[n] < 0 && whiteish(px[n])) label[n] = id, stack.push_back(n);
                }
            }
            sizes.push_back(size), x0s.push_back(bx0), y0s.push_back(by0), x1s.push_back(bx1), y1s.push_back(by1);
        }
        int best = -1;
        for (int i = 0; i < static_cast<int>(sizes.size()); i++) {
            const bool small = (x1s[i] - x0s[i] + 1) * 2 <= w && (y1s[i] - y0s[i] + 1) * 4 <= h * 3;
            if (small && sizes[i] >= 64 && (best < 0 || sizes[i] > sizes[best])) best = i;
        }
        if (best < 0) return false;
        oval.cx = (x0s[best] + x1s[best] + 1) * 0.5f, oval.cy = (y0s[best] + y1s[best] + 1) * 0.5f;
        oval.rx = (x1s[best] - x0s[best] + 1) * 0.5f, oval.ry = (y1s[best] - y0s[best] + 1) * 0.5f;
        if (oval.rx < 6 || oval.ry < 6) return false;
        oval.valid = true;
    }
    const float cx = oval.cx, cy = oval.cy, rx = oval.rx, ry = oval.ry;
    const u32 x0 = static_cast<u32>(std::max(0.0f, cx - rx)), x1 = std::min(w - 1, static_cast<u32>(cx + rx));
    const u32 y0 = static_cast<u32>(std::max(0.0f, cy - ry)), y1 = std::min(h - 1, static_cast<u32>(cy + ry));
    // The oval's white, from its white pixels.
    u64 sr = 0, sg = 0, sb = 0, sn = 0;
    for (u32 y = y0; y <= y1; y++) {
        for (u32 x = x0; x <= x1; x++) {
            const float ex = (x + 0.5f - cx) / rx, ey = (y + 0.5f - cy) / ry;
            const u32 c = px[y * w + x];
            if (ex * ex + ey * ey <= 0.8f && whiteish(c)) sr += chR(c), sg += chG(c), sb += chB(c), sn++;
        }
    }
    if (!sn) return false;
    const u32 white = packRgba(static_cast<u32>(sr / sn), static_cast<u32>(sg / sn), static_cast<u32>(sb / sn), 255);
    const float half = glyph.width * ry * 0.5f, edge = half + std::max(1.2f, ry * 0.06f);
    for (u32 y = y0; y <= y1; y++) {
        for (u32 x = x0; x <= x1; x++) {
            const float fx = x + 0.5f, fy = y + 0.5f;
            const float ex = (fx - cx) / rx, ey = (fy - cy) / ry;
            if (ex * ex + ey * ey > 0.80f) continue;  // keep the oval's rim
            u32& c = px[y * w + x];
            if (!whiteish(c)) c = white;              // paint the old letter out
            float d = 1e9f;
            for (const auto& s : glyph.strokes) {
                for (std::size_t k = 0; k + 1 < s.size(); k++)
                    d = std::min(d, segDist(fx, fy, cx + s[k].first * rx, cy + s[k].second * ry, cx + s[k + 1].first * rx, cy + s[k + 1].second * ry));
            }
            if (chA(outline)) c = mix(c, outline, std::clamp(edge - d + 0.5f, 0.0f, 1.0f));
            c = mix(c, ink, std::clamp(half - d + 0.5f, 0.0f, 1.0f));
        }
    }
    // Encode the blocks under the oval again.
    for (u32 by = y0 / 4; by <= y1 / 4 && by < h / 4; by++) {
        for (u32 bx = x0 / 4; bx <= x1 / 4 && bx < w / 4; bx++) {
            u32 block[16];
            for (int k = 0; k < 16; k++) block[k] = px[(by * 4 + k / 4) * w + bx * 4 + k % 4];
            encodeBlock(block, data + blockOffset(w, bx, by));
        }
    }
    return true;
}

}  // namespace g2c
