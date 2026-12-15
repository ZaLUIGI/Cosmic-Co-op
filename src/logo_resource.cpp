#include "logo_resource.hpp"

#include "disc_archive.hpp"

#include "png.hpp"
#include "sha1.hpp"

#define STB_TRUETYPE_IMPLEMENTATION
#define STBTT_STATIC
#include "imstb_truetype.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <fstream>
#include <functional>
#include <map>
#include <system_error>
#include <vector>

namespace fs = std::filesystem;

namespace g2c {

namespace {

constexpr const char* kGeneratorVersion = "cosmic-logo-2";  // 2: the "2" kept

std::uint32_t be32(const Bytes& b, std::size_t o) {
    return (std::uint32_t(b[o]) << 24) | (std::uint32_t(b[o + 1]) << 16) | (std::uint32_t(b[o + 2]) << 8) | b[o + 3];
}
std::uint16_t be16(const Bytes& b, std::size_t o) { return static_cast<std::uint16_t>((b[o] << 8) | b[o + 1]); }
void put32(Bytes& b, std::size_t o, std::uint32_t v) {
    b[o] = static_cast<std::uint8_t>(v >> 24), b[o + 1] = static_cast<std::uint8_t>(v >> 16);
    b[o + 2] = static_cast<std::uint8_t>(v >> 8), b[o + 3] = static_cast<std::uint8_t>(v);
}
float getf(const Bytes& b, std::size_t o) {
    const std::uint32_t v = be32(b, o);
    float f;
    std::memcpy(&f, &v, 4);
    return f;
}
void putf(Bytes& b, std::size_t o, float f) {
    std::uint32_t v;
    std::memcpy(&v, &f, 4);
    put32(b, o, v);
}


// ---------------------------------------------------------------- images
struct Plane {
    int w = 0, h = 0;
    std::vector<float> v;
    Plane() = default;
    Plane(int w_, int h_) : w(w_), h(h_), v(static_cast<std::size_t>(w_) * h_, 0.0f) {}
    float& at(int x, int y) { return v[static_cast<std::size_t>(y) * w + x]; }
    float get(int x, int y) const { return x < 0 || y < 0 || x >= w || y >= h ? 0.0f : v[static_cast<std::size_t>(y) * w + x]; }
    float bilinear(float x, float y) const {  // pixel-centre coordinates
        const float fx = x - 0.5f, fy = y - 0.5f;
        const int x0 = static_cast<int>(std::floor(fx)), y0 = static_cast<int>(std::floor(fy));
        const float tx = fx - x0, ty = fy - y0;
        return (get(x0, y0) * (1 - tx) + get(x0 + 1, y0) * tx) * (1 - ty) + (get(x0, y0 + 1) * (1 - tx) + get(x0 + 1, y0 + 1) * tx) * ty;
    }
};

struct Rgba {  // premultiplied
    int w = 0, h = 0;
    std::vector<float> p;
    Rgba() = default;
    Rgba(int w_, int h_) : w(w_), h(h_), p(static_cast<std::size_t>(w_) * h_ * 4, 0.0f) {}
    float* at(int x, int y) { return &p[(static_cast<std::size_t>(y) * w + x) * 4]; }
    const float* at(int x, int y) const { return &p[(static_cast<std::size_t>(y) * w + x) * 4]; }
};

struct Tpl {
    std::size_t data = 0;  // absolute offset of image 0's data in the archive buffer
    int w = 0, h = 0, fmt = -1;
};

Tpl tplInfo(const Bytes& d, const ArcEntry& f) {
    Tpl t;
    if (f.size < 0x20 || be32(d, f.off) != 0x0020AF30) return t;
    const std::size_t table = f.off + be32(d, f.off + 8);
    if (table + 4 > d.size()) return t;
    const std::size_t img = f.off + be32(d, table);
    if (img + 12 > d.size()) return t;
    t.h = be16(d, img), t.w = be16(d, img + 2), t.fmt = static_cast<int>(be32(d, img + 4));
    t.data = f.off + be32(d, img + 8);
    return t;
}

// Visits texels of a tiled GX texture in storage order: fn(x, y) for every texel slot.
void forTiles(int w, int h, int bw, int bh, const std::function<void(int, int)>& fn) {
    for (int ty = 0; ty < h; ty += bh)
        for (int tx = 0; tx < w; tx += bw)
            for (int y = 0; y < bh; y++)
                for (int x = 0; x < bw; x++) fn(tx + x, ty + y);
}

Rgba decodeRgb5a3(const Bytes& d, const Tpl& t) {  // straight alpha -> premultiplied
    Rgba im(t.w, t.h);
    std::size_t p = t.data;
    forTiles(t.w, t.h, 4, 4, [&](int x, int y) {
        const std::uint16_t v = be16(d, p);
        p += 2;
        if (x >= t.w || y >= t.h) return;
        float r, g, b, a;
        if (v & 0x8000) {
            r = ((v >> 10) & 31) / 31.0f, g = ((v >> 5) & 31) / 31.0f, b = (v & 31) / 31.0f, a = 1.0f;
        } else {
            r = ((v >> 8) & 15) / 15.0f, g = ((v >> 4) & 15) / 15.0f, b = (v & 15) / 15.0f, a = ((v >> 12) & 7) / 7.0f;
        }
        float* o = im.at(x, y);
        o[0] = r * a, o[1] = g * a, o[2] = b * a, o[3] = a;
    });
    return im;
}

void encodeRgb5a3(Bytes& d, const Tpl& t, const Rgba& im) {
    std::size_t p = t.data;
    forTiles(t.w, t.h, 4, 4, [&](int x, int y) {
        std::uint16_t v = 0;
        if (x < t.w && y < t.h) {
            const float* s = im.at(x, y);
            const float a = std::clamp(s[3], 0.0f, 1.0f);
            auto un = [&](float c) { return a > 0 ? std::clamp(c / a, 0.0f, 1.0f) : 0.0f; };
            const int a3 = static_cast<int>(std::lround(a * 7));
            if (a3 >= 7) {
                v = static_cast<std::uint16_t>(0x8000 | (std::lround(un(s[0]) * 31) << 10) | (std::lround(un(s[1]) * 31) << 5) | std::lround(un(s[2]) * 31));
            } else {
                v = static_cast<std::uint16_t>((a3 << 12) | (std::lround(un(s[0]) * 15) << 8) | (std::lround(un(s[1]) * 15) << 4) | std::lround(un(s[2]) * 15));
            }
        }
        d[p] = static_cast<std::uint8_t>(v >> 8), d[p + 1] = static_cast<std::uint8_t>(v);
        p += 2;
    });
}

Plane decodeI4(const Bytes& d, const Tpl& t) {
    Plane im(t.w, t.h);
    std::size_t p = t.data;
    int n = 0;
    forTiles(t.w, t.h, 8, 8, [&](int x, int y) {
        const std::uint8_t b = d[p + n / 2];
        const int v = (n & 1) ? (b & 15) : (b >> 4);
        n++;
        if (x < t.w && y < t.h) im.at(x, y) = v / 15.0f;
    });
    return im;
}

void encodeI4(Bytes& d, const Tpl& t, const Plane& im) {
    std::size_t p = t.data;
    int n = 0;
    forTiles(t.w, t.h, 8, 8, [&](int x, int y) {
        const int v = static_cast<int>(std::lround(std::clamp(im.get(x, y), 0.0f, 1.0f) * 15));
        std::uint8_t& b = d[p + n / 2];
        b = (n & 1) ? static_cast<std::uint8_t>((b & 0xF0) | v) : static_cast<std::uint8_t>((b & 0x0F) | (v << 4));
        n++;
    });
}

Plane decodeI8(const Bytes& d, const Tpl& t) {
    Plane im(t.w, t.h);
    std::size_t p = t.data;
    forTiles(t.w, t.h, 8, 4, [&](int x, int y) {
        const std::uint8_t v = d[p++];
        if (x < t.w && y < t.h) im.at(x, y) = v / 255.0f;
    });
    return im;
}

void encodeI8(Bytes& d, const Tpl& t, const Plane& im) {
    std::size_t p = t.data;
    forTiles(t.w, t.h, 8, 4, [&](int x, int y) {
        d[p++] = static_cast<std::uint8_t>(std::lround(std::clamp(im.get(x, y), 0.0f, 1.0f) * 255));
    });
}

// ---------------------------------------------------------------- morphology
using Mask = std::vector<std::uint8_t>;

// 4-connected labelling; returns the label image (0 = background) and the component count.
int label4(const Mask& m, int w, int h, std::vector<int>& lab) {
    lab.assign(m.size(), 0);
    int n = 0;
    std::deque<int> q;
    for (int i = 0; i < w * h; i++) {
        if (!m[i] || lab[i]) continue;
        lab[i] = ++n;
        q.push_back(i);
        while (!q.empty()) {
            const int c = q.front();
            q.pop_front();
            const int x = c % w, y = c / w;
            const int nb[4] = {x > 0 ? c - 1 : -1, x + 1 < w ? c + 1 : -1, y > 0 ? c - w : -1, y + 1 < h ? c + w : -1};
            for (int k : nb) {
                if (k >= 0 && m[k] && !lab[k]) lab[k] = n, q.push_back(k);
            }
        }
    }
    return n;
}

Mask dilate4(Mask m, int w, int h, int iterations) {
    for (int it = 0; it < iterations; it++) {
        Mask o = m;
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++) {
                const int i = y * w + x;
                if (m[i]) continue;
                if ((x > 0 && m[i - 1]) || (x + 1 < w && m[i + 1]) || (y > 0 && m[i - w]) || (y + 1 < h && m[i + w])) o[i] = 1;
            }
        m.swap(o);
    }
    return m;
}

Mask fillHoles(const Mask& m, int w, int h) {
    Mask outside(m.size(), 0);
    std::deque<int> q;
    auto seed = [&](int x, int y) {
        const int i = y * w + x;
        if (!m[i] && !outside[i]) outside[i] = 1, q.push_back(i);
    };
    for (int x = 0; x < w; x++) seed(x, 0), seed(x, h - 1);
    for (int y = 0; y < h; y++) seed(0, y), seed(w - 1, y);
    while (!q.empty()) {
        const int c = q.front();
        q.pop_front();
        const int x = c % w, y = c / w;
        if (x > 0) seed(x - 1, y);
        if (x + 1 < w) seed(x + 1, y);
        if (y > 0) seed(x, y - 1);
        if (y + 1 < h) seed(x, y + 1);
    }
    Mask o(m.size());
    for (std::size_t i = 0; i < m.size(); i++) o[i] = outside[i] ? 0 : 1;
    return o;
}

// Square max/min filter of radius r (separable).
Plane rankFilter(const Plane& in, int r, bool isMax) {
    Plane tmp(in.w, in.h), out(in.w, in.h);
    for (int y = 0; y < in.h; y++)
        for (int x = 0; x < in.w; x++) {
            float v = isMax ? 0.0f : 1.0f;
            for (int k = std::max(0, x - r); k <= std::min(in.w - 1, x + r); k++) v = isMax ? std::max(v, in.get(k, y)) : std::min(v, in.get(k, y));
            if (!isMax && (x - r < 0 || x + r >= in.w)) v = 0.0f;
            tmp.at(x, y) = v;
        }
    for (int y = 0; y < in.h; y++)
        for (int x = 0; x < in.w; x++) {
            float v = isMax ? 0.0f : 1.0f;
            for (int k = std::max(0, y - r); k <= std::min(in.h - 1, y + r); k++) v = isMax ? std::max(v, tmp.get(x, k)) : std::min(v, tmp.get(x, k));
            if (!isMax && (y - r < 0 || y + r >= in.h)) v = 0.0f;
            out.at(x, y) = v;
        }
    return out;
}

Plane gaussian(const Plane& in, float sigma) {
    const int r = static_cast<int>(std::ceil(sigma * 3));
    std::vector<float> k(2 * r + 1);
    float sum = 0;
    for (int i = -r; i <= r; i++) sum += k[i + r] = std::exp(-0.5f * i * i / (sigma * sigma));
    for (float& v : k) v /= sum;
    Plane tmp(in.w, in.h), out(in.w, in.h);
    for (int y = 0; y < in.h; y++)
        for (int x = 0; x < in.w; x++) {
            float v = 0;
            for (int i = -r; i <= r; i++) v += k[i + r] * in.get(std::clamp(x + i, 0, in.w - 1), y);
            tmp.at(x, y) = v;
        }
    for (int y = 0; y < in.h; y++)
        for (int x = 0; x < in.w; x++) {
            float v = 0;
            for (int i = -r; i <= r; i++) v += k[i + r] * tmp.get(x, std::clamp(y + i, 0, in.h - 1));
            out.at(x, y) = v;
        }
    return out;
}

// Lanczos-3 resample of a premultiplied image (separable, antialiased when shrinking).
Rgba resample(const Rgba& in, int ow, int oh) {
    auto lanczos = [](float x) {
        x = std::fabs(x);
        if (x < 1e-6f) return 1.0f;
        if (x >= 3.0f) return 0.0f;
        const float px = 3.14159265f * x;
        return 3.0f * std::sin(px) * std::sin(px / 3.0f) / (px * px);
    };
    auto pass = [&](const Rgba& src, int dw, int dh, bool horiz) {
        Rgba dst(dw, dh);
        const int sn = horiz ? src.w : src.h, dn = horiz ? dw : dh;
        const float scale = static_cast<float>(dn) / sn, fs = std::min(1.0f, scale), support = 3.0f / fs;
        for (int o = 0; o < dn; o++) {
            const float c = (o + 0.5f) / scale - 0.5f;
            const int lo = static_cast<int>(std::floor(c - support)), hi = static_cast<int>(std::ceil(c + support));
            std::vector<std::pair<int, float>> wts;
            float sum = 0;
            for (int s = lo; s <= hi; s++) {
                const float wgt = lanczos((s - c) * fs);
                if (wgt != 0) wts.push_back({std::clamp(s, 0, sn - 1), wgt}), sum += wgt;
            }
            const int other = horiz ? dh : dw;
            for (int q = 0; q < other; q++) {
                float acc[4] = {0, 0, 0, 0};
                for (auto [s, wgt] : wts) {
                    const float* px = horiz ? src.at(s, q) : src.at(q, s);
                    for (int ch = 0; ch < 4; ch++) acc[ch] += px[ch] * wgt;
                }
                float* d = horiz ? dst.at(o, q) : dst.at(q, o);
                for (int ch = 0; ch < 4; ch++) d[ch] = std::max(0.0f, acc[ch] / sum);
                d[3] = std::min(d[3], 1.0f);
                for (int ch = 0; ch < 3; ch++) d[ch] = std::min(d[ch], d[3]);
            }
        }
        return dst;
    };
    return pass(pass(in, ow, in.h, true), ow, oh, false);
}

// ---------------------------------------------------------------- font
std::vector<fs::path> fontCandidates() {
    std::vector<fs::path> c;
    if (const char* f = std::getenv("G2C_LOGO_FONT")) c.push_back(f);
    if (const char* w = std::getenv("WINDIR")) {
        for (const char* n : {"ariblk.ttf", "seguibl.ttf", "impact.ttf", "arialbd.ttf"}) c.push_back(fs::path(w) / "Fonts" / n);
    }
    for (const char* p : {"/System/Library/Fonts/Supplemental/Arial Black.ttf", "/Library/Fonts/Arial Black.ttf",
                          "/System/Library/Fonts/Supplemental/Arial Bold.ttf", "/usr/share/fonts/truetype/msttcorefonts/Arial_Black.ttf",
                          "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
                          "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf", "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf"}) {
        c.push_back(p);
    }
    return c;
}

// Renders `text` as one coverage plane (supersampled canvas), each letter rotated and bobbed a
// little like the hand-set letters of the game's logo.
bool renderLettering(const Bytes& ttf, const char* text, float capPx, float top, Plane& out) {
    stbtt_fontinfo font;
    const int fo = stbtt_GetFontOffsetForIndex(ttf.data(), 0);
    if (fo < 0 || !stbtt_InitFont(&font, ttf.data(), fo)) return false;
    int x0, y0, x1, y1;
    if (!stbtt_GetCodepointBox(&font, 'H', &x0, &y0, &x1, &y1) || y1 <= 0) return false;
    const float scale = capPx / y1;  // cap height -> capPx
    static const float kRot[] = {-4, 3, -2, 4, -3, 2, 0, 3, -4, 2, -3, 4};
    static const float kBob[] = {0, -3, 2, -2, 3, -1, 0, -2, 3, 0, -3, 1};
    const float unit = capPx / 128.0f;  // the lettering was tuned at a 128 px (4x 32 px) cap
    const std::size_t n = std::strlen(text);
    std::vector<float> adv(n);
    float total = 0;
    for (std::size_t i = 0; i < n; i++) {
        int a, lsb;
        stbtt_GetCodepointHMetrics(&font, static_cast<unsigned char>(text[i]), &a, &lsb);
        adv[i] = a * scale;
        total += adv[i] * 0.94f;
    }
    float pen = (out.w - total) * 0.5f;
    for (std::size_t i = 0; i < n; i++) {
        const int cp = static_cast<unsigned char>(text[i]);
        if (cp == ' ') {
            pen += adv[i] * 0.6f;
            continue;
        }
        int gw, gh, gx, gy;
        unsigned char* bmp = stbtt_GetCodepointBitmap(&font, scale, scale, cp, &gw, &gh, &gx, &gy);
        if (!bmp) {
            pen += adv[i] * 0.94f;
            continue;
        }
        const float base = top + capPx + kBob[i % 12] * unit * 3.2f;  // 3.2 px per step at a 128 px cap
        const float cx = pen + adv[i] * 0.5f, cy = base - capPx * 0.5f;
        const float th = kRot[i % 12] * 1.5f * 3.14159265f / 180.0f, cs = std::cos(th), sn = std::sin(th);
        const float rad = std::sqrt(float(gw * gw + gh * gh)) + 4;
        for (int y = static_cast<int>(cy - rad); y <= static_cast<int>(cy + rad); y++) {
            for (int x = static_cast<int>(cx - rad); x <= static_cast<int>(cx + rad); x++) {
                if (x < 0 || y < 0 || x >= out.w || y >= out.h) continue;
                const float dx = x + 0.5f - cx, dy = y + 0.5f - cy;
                // inverse of a counter-clockwise (on screen) rotation
                const float sx = cx + dx * cs - dy * sn - (pen + gx), sy = cy + dx * sn + dy * cs - (base + gy);
                const int ix = static_cast<int>(std::floor(sx - 0.5f)), iy = static_cast<int>(std::floor(sy - 0.5f));
                const float tx = sx - 0.5f - ix, ty = sy - 0.5f - iy;
                auto g = [&](int px, int py) { return px < 0 || py < 0 || px >= gw || py >= gh ? 0.0f : bmp[py * gw + px] / 255.0f; };
                const float v = (g(ix, iy) * (1 - tx) + g(ix + 1, iy) * tx) * (1 - ty) + (g(ix, iy + 1) * (1 - tx) + g(ix + 1, iy + 1) * tx) * ty;
                out.at(x, y) = std::max(out.at(x, y), v);
            }
        }
        stbtt_FreeBitmap(bmp, nullptr);
        pen += adv[i] * 0.94f;
    }
    return true;
}

// ---------------------------------------------------------------- the logo
struct Placement {  // old logo pixel -> new logo pixel: x' = ox + s*x, y' = oy + s*y
    float s, ox, oy;
};

constexpr int kLogoW = 440, kLogoH = 216;
constexpr int kMaskDx = 37, kMaskDy = 9;    // MyTitleMask texel = logo pixel + (37, 9)
constexpr int kSpecDx = 89, kSpecDy = 110;  // MyTitleSpeculum texel = logo pixel - (89, 110)

bool buildArchive(Bytes& arc, const Bytes& ttf, std::string& err, Rgba& preview) {
    auto files = rarcFiles(arc);
    auto need = [&](const char* name, int w, int h, int fmt, Tpl& t) {
        auto it = files.find(name);
        if (it == files.end()) return false;
        t = tplInfo(arc, it->second);
        return t.w == w && t.h == h && t.fmt == fmt;
    };
    Tpl tLogo, tMask, tSpec;
    if (!need("timg/MyTitleLogo.tpl", kLogoW, kLogoH, 5, tLogo) || !need("timg/MyTitleMask.tpl", 512, 256, 0, tMask) ||
        !need("timg/MyTitleSpeculum.tpl", 224, 48, 1, tSpec) || !files.count("blyt/TitleLogo.brlyt")) {
        err = "TitleLogo.arc does not have the expected SMG2 (SB4E01) logo textures";
        return false;
    }
    Rgba logo = decodeRgb5a3(arc, tLogo);
    const Plane mask = decodeI4(arc, tMask), spec = decodeI8(arc, tSpec);
    const int W = kLogoW, H = kLogoH;

    // 1. The whole logo, its "2" included ("SUPER MARIO GALAXY 2"), shrunk to the top, centred, to
    //    make room for "COSMIC CO-OP" beneath.
    constexpr float kScale = 0.68f;
    const int sw = static_cast<int>(std::lround(W * kScale)), sh = static_cast<int>(std::lround(H * kScale));
    const Placement pl{kScale, static_cast<float>((W - sw) / 2), 0.0f};
    const Rgba small = resample(logo, sw, sh);
    Rgba canvas(W, H);
    for (int y = 0; y < sh; y++) std::copy_n(small.at(0, y), sw * 4, canvas.at(static_cast<int>(pl.ox), y + static_cast<int>(pl.oy)));

    // 4. "COSMIC CO-OP" in the style of the "2", rendered 4x supersampled.
    constexpr int SS = 4;
    constexpr float kCap = 32, kTop = 153, kDepth = 9;
    Plane G(W * SS, H * SS);
    // G2C_LOGO_TEXT (testing, trailer titles): other words in the same lettering, for --make-logo's preview
    const char* text = std::getenv("G2C_LOGO_TEXT");
    if (!renderLettering(ttf, text && *text ? text : "COSMIC CO-OP", kCap * SS, kTop * SS, G)) {
        err = "could not render the logo lettering with the system font";
        return false;
    }
    const int WW = G.w, HH = G.h;
    const Plane rim = rankFilter(G, static_cast<int>(3.5f * SS), true);
    Plane ext(WW, HH);
    const int E = static_cast<int>(kDepth * SS);
    for (int k = 1; k <= E; k += 2) {
        const int dx = k / 4, dy = k;
        for (int y = dy; y < HH; y++)
            for (int x = dx; x < WW; x++) ext.at(x, y) = std::max(ext.at(x, y), rim.get(x - dx, y - dy));
    }
    Plane both(WW, HH);
    for (std::size_t i = 0; i < both.v.size(); i++) both.v[i] = std::max(rim.v[i], ext.v[i]);
    const Plane outline = rankFilter(both, static_cast<int>(1.5f * SS), true);
    const Plane inner = rankFilter(G, static_cast<int>(0.8f * SS), true);
    const Plane eroded = rankFilter(G, 2 * SS, false);
    Plane edge(WW, HH);
    for (std::size_t i = 0; i < edge.v.size(); i++) edge.v[i] = std::max(0.0f, G.v[i] - eroded.v[i]);
    const Plane edgeB = gaussian(edge, static_cast<float>(SS));
    int t0 = HH, t1 = 0;
    for (int y = 0; y < HH; y++)
        for (int x = 0; x < WW; x++)
            if (G.at(x, y) > 0.01f) t0 = std::min(t0, y), t1 = std::max(t1, y);
    Rgba lay(WW, HH);
    for (int y = 0; y < HH; y++) {
        const float tt = std::clamp((y - t0) / float(std::max(1, t1 - t0)), 0.0f, 1.0f);
        const float shade = 0.75f - 0.45f * std::clamp((y - t0) / float(std::max(1, t1 - t0 + E)), 0.0f, 1.0f);
        for (int x = 0; x < WW; x++) {
            float* o = lay.at(x, y);
            auto over = [&](float r, float g, float b, float a) {
                a = std::clamp(a, 0.0f, 1.0f);
                o[0] = r * a + o[0] * (1 - a), o[1] = g * a + o[1] * (1 - a), o[2] = b * a + o[2] * (1 - a), o[3] = a + o[3] * (1 - a);
            };
            const std::size_t i = static_cast<std::size_t>(y) * WW + x;
            if (outline.v[i] <= 0) continue;
            over(0.35f, 0.02f, 0.02f, outline.v[i]);                                        // dark outline
            over(shade, shade * 1.02f, std::min(1.0f, shade * 1.08f), ext.v[i] * (1 - rim.v[i]));  // grey extrusion
            const float rc = 0.98f - 0.25f * tt;
            over(rc, rc, std::min(1.0f, rc * 1.03f), rim.v[i]);  // silver rim
            over(0.45f, 0.05f, 0.03f, inner.v[i]);               // dark line inside the rim
            const float hl = std::clamp(1 - tt * 2.2f, 0.0f, 1.0f) * 0.35f;
            const float dark = 1 - 0.35f * edgeB.v[i];
            const float fr = std::clamp((0.95f + hl) * dark, 0.0f, 1.0f);
            const float fg = std::clamp((std::clamp(0.05f + 0.95f * std::pow(tt, 1.3f), 0.0f, 1.0f) * 0.85f + hl) * dark, 0.0f, 1.0f);
            const float fb = std::clamp((0.05f + 0.1f * tt + hl) * dark, 0.0f, 1.0f);
            over(fr, fg, fb, G.v[i]);  // red -> orange -> yellow face
        }
    }
    Plane faceSmall(W, H);  // lettering face coverage at logo resolution (for the sparkle mask)
    for (int y = 0; y < H; y++)
        for (int x = 0; x < W; x++) {
            float acc[4] = {0, 0, 0, 0}, g = 0;
            for (int j = 0; j < SS; j++)
                for (int k = 0; k < SS; k++) {
                    const float* s = lay.at(x * SS + k, y * SS + j);
                    for (int c = 0; c < 4; c++) acc[c] += s[c];
                    g += G.at(x * SS + k, y * SS + j);
                }
            float* d = canvas.at(x, y);
            const float a = acc[3] / (SS * SS);
            for (int c = 0; c < 4; c++) d[c] = acc[c] / (SS * SS) + d[c] * (1 - a);
            faceSmall.at(x, y) = g / (SS * SS);
        }
    encodeRgb5a3(arc, tLogo, canvas);
    preview = canvas;

    // 5. Sparkle mask: the logo's faces (the "2" included) moved like the logo, plus the new
    //    lettering's faces.
    const Plane& gal = mask;
    Plane newMask(mask.w, mask.h);
    for (int my = 0; my < mask.h; my++)
        for (int mx = 0; mx < mask.w; mx++) {
            const float lx = mx + 0.5f - kMaskDx, ly = my + 0.5f - kMaskDy;  // new logo coords
            const float ox = (lx - pl.ox) / pl.s, oy = (ly - pl.oy) / pl.s;  // old logo coords
            float v = gal.bilinear(ox + kMaskDx, oy + kMaskDy);
            v = std::max(v, faceSmall.bilinear(lx, ly));
            newMask.at(mx, my) = v;
        }
    encodeI4(arc, tMask, newMask);

    // 6. Highlight strip over GALAXY: moved like the logo.
    Plane newSpec(spec.w, spec.h);
    for (int sy = 0; sy < spec.h; sy++)
        for (int sx = 0; sx < spec.w; sx++) {
            const float lx = sx + 0.5f + kSpecDx, ly = sy + 0.5f + kSpecDy;
            const float ox = (lx - pl.ox) / pl.s, oy = (ly - pl.oy) / pl.s;
            newSpec.at(sx, sy) = spec.bilinear(ox - kSpecDx, oy - kSpecDy);
        }
    encodeI8(arc, tSpec, newSpec);

    // 7. Layout: the sparkle emitters on the logo and the (TM) mark follow the letters.
    const ArcEntry lyt = files["blyt/TitleLogo.brlyt"];
    auto move = [&](float& px, float& py) {  // PicLogo pane coords (centre origin, y up)
        const float lx = px + W * 0.5f, ly = H * 0.5f - py;
        px = pl.ox + pl.s * lx - W * 0.5f, py = H * 0.5f - (pl.oy + pl.s * ly);
    };
    if (lyt.size > 16 && std::memcmp(&arc[lyt.off], "RLYT", 4) == 0) {
        const std::size_t end = lyt.off + lyt.size;
        float tmX = 0, tmY = 0, logoX = 0, logoY = 0, panX = 0, panY = 0;
        bool haveTm = false;
        std::size_t tmPane = 0;
        for (int pass = 0; pass < 2; pass++) {
            std::size_t o = lyt.off + be16(arc, lyt.off + 12);
            for (int s = 0, ns = be16(arc, lyt.off + 14); s < ns && o + 8 <= end; s++) {
                const std::uint32_t size = be32(arc, o + 4);
                if (size < 8 || o + size > end) break;
                const bool pane = !std::memcmp(&arc[o], "pan1", 4) || !std::memcmp(&arc[o], "pic1", 4);
                if (pane && size >= 0x4C) {
                    const std::string name(reinterpret_cast<const char*>(&arc[o + 0x0C]), strnlen(reinterpret_cast<const char*>(&arc[o + 0x0C]), 16));
                    float px = getf(arc, o + 0x24), py = getf(arc, o + 0x28);
                    if (pass == 0) {
                        if (name == "PicLogo") logoX = px, logoY = py;
                        if (name == "PicTM") tmX = px, tmY = py, haveTm = true;
                        if (name == "TM") tmPane = o, panX = px, panY = py;
                    } else if (name.rfind("EffPosition", 0) == 0) {
                        move(px, py);
                        putf(arc, o + 0x24, px), putf(arc, o + 0x28, py);
                    }
                }
                o += size;
            }
        }
        if (haveTm && tmPane) {
            const float relX = tmX + panX - logoX, relY = tmY + panY - logoY;  // (TM) relative to the logo pane
            float px = relX, py = relY;
            move(px, py);
            putf(arc, tmPane + 0x24, panX + (px - relX));
            putf(arc, tmPane + 0x28, panY + (py - relY));
        }
    }
    return true;
}

}  // namespace

namespace {

fs::path appDataBase() {
    const char* appdata = std::getenv("APPDATA");
    const char* home = std::getenv("HOME");
    return appdata ? fs::path(appdata) / "Galaxy2Coop" : home ? fs::path(home) / ".local" / "share" / "Galaxy2Coop" : fs::path("Galaxy2Coop");
}

bool writePatch(const fs::path& out, const Bytes& packed, const std::string& stamp, std::string& err) {
    std::error_code ec;
    fs::create_directories(out.parent_path(), ec);
    const fs::path tmp = out.string() + ".tmp";
    {
        std::ofstream f(tmp, std::ios::binary | std::ios::trunc);
        f.write(reinterpret_cast<const char*>(packed.data()), static_cast<std::streamsize>(packed.size()));
        if (!f) {
            err = "cannot write " + tmp.string();
            return false;
        }
    }
    fs::rename(tmp, out, ec);
    if (ec) {
        err = "cannot write " + out.string() + ": " + ec.message();
        return false;
    }
    std::ofstream(out.string() + ".stamp") << stamp << "\n";
    return true;
}

bool stampMatches(const fs::path& out, const std::string& stamp) {
    std::error_code ec;
    if (!fs::is_regular_file(out, ec)) return false;
    std::ifstream s(out.string() + ".stamp");
    std::string have;
    std::getline(s, have);
    return have == stamp;
}

}  // namespace

fs::path LogoResourceManager::menuPatchRoot() { return appDataBase() / "patches" / "launcher-menu"; }

bool LogoResourceManager::ensurePromptHidden(const fs::path& gameData, const fs::path& patchRoot, std::string& err, const std::vector<fs::path>& mods) {
    fs::path src = gameData / "files" / "LayoutData" / "PressStart.arc";
    for (auto it = mods.rbegin(); it != mods.rend(); ++it)  // (the last mod's wins, as discHostPath serves them)
        if (std::error_code ec; fs::is_regular_file(*it / "LayoutData" / "PressStart.arc", ec)) {
            src = *it / "LayoutData" / "PressStart.arc";
            break;
        }
    const fs::path out = patchRoot / "LayoutData" / "PressStart.arc";
    Bytes raw;
    if (!readFileBytes(src, raw) || raw.empty()) {
        err = "cannot read " + src.string();
        return false;
    }
    const std::string stamp = std::string("hide-prompt-1 ") + sha1_hex(raw.data(), raw.size());
    if (stampMatches(out, stamp)) return true;
    Bytes arc = yaz0Decode(raw);
    const auto files = rarcFiles(arc);
    auto it = files.find("blyt/PressStart.brlyt");
    if (it == files.end() || it->second.size < 16 || std::memcmp(&arc[it->second.off], "RLYT", 4) != 0) {
        err = "PressStart.arc does not have the expected layout";
        return false;
    }
    const std::size_t base = it->second.off, end = base + it->second.size;
    bool hidden = false;
    std::size_t o = base + be16(arc, base + 12);
    for (int s = 0, ns = be16(arc, base + 14); s < ns && o + 8 <= end; s++) {
        const std::uint32_t size = be32(arc, o + 4);
        if (size < 8 || o + size > end) break;
        if (!std::memcmp(&arc[o], "pan1", 4) && size >= 0x1C && strnlen(reinterpret_cast<const char*>(&arc[o + 0x0C]), 16) == 10 &&
            !std::memcmp(&arc[o + 0x0C], "PressStart", 10)) {
            arc[o + 8] &= static_cast<std::uint8_t>(~1u);  // not visible
            hidden = true;
        }
        o += size;
    }
    if (!hidden) {
        err = "PressStart pane not found";
        return false;
    }
    return writePatch(out, yaz0Encode(arc), stamp, err);
}

fs::path LogoResourceManager::defaultPatchRoot() { return appDataBase() / "patches" / "cosmic-logo"; }

bool LogoResourceManager::ensure(const fs::path& gameData, const fs::path& patchRoot, std::string& err, const fs::path& previewPng) {
    const fs::path src = gameData / "files" / "LayoutData" / "TitleLogo.arc";
    const fs::path out = patchRoot / "LayoutData" / "TitleLogo.arc", stampPath = patchRoot / "LayoutData" / "TitleLogo.arc.stamp";
    Bytes raw;
    if (!readFileBytes(src, raw) || raw.empty()) {
        err = "cannot read " + src.string();
        return false;
    }
    fs::path fontPath;
    Bytes ttf;
    for (const fs::path& c : fontCandidates()) {
        if (readFileBytes(c, ttf) && ttf.size() > 1024) {
            fontPath = c;
            break;
        }
        ttf.clear();
    }
    if (ttf.empty()) {
        err = "no bold system font found for the logo lettering (set G2C_LOGO_FONT)";
        return false;
    }
    const std::string stamp = std::string(kGeneratorVersion) + " " + sha1_hex(raw.data(), raw.size()) + " " + fontPath.generic_string();
    std::error_code ec;
    if (previewPng.empty() && fs::is_regular_file(out, ec)) {
        std::ifstream s(stampPath);
        std::string have;
        std::getline(s, have);
        if (have == stamp) return true;
    }
    Bytes arc = yaz0Decode(raw);
    if (arc.empty()) {
        err = "cannot decompress " + src.string();
        return false;
    }
    Rgba preview;
    if (!buildArchive(arc, ttf, err, preview)) return false;
    if (!previewPng.empty()) {
        std::vector<u32> px(static_cast<std::size_t>(preview.w) * preview.h);
        for (int i = 0; i < preview.w * preview.h; i++) {
            const float* s = &preview.p[static_cast<std::size_t>(i) * 4];
            const float a = s[3];
            auto c = [&](float v) { return static_cast<u32>(std::lround(std::clamp(a > 0 ? v / a : 0.0f, 0.0f, 1.0f) * 255)); };
            px[i] = c(s[0]) | (c(s[1]) << 8) | (c(s[2]) << 16) | (static_cast<u32>(std::lround(std::clamp(a, 0.0f, 1.0f) * 255)) << 24);
        }
        writePng(previewPng.string(), static_cast<u32>(preview.w), static_cast<u32>(preview.h), px);
    }
    const Bytes packed = yaz0Encode(arc);
    fs::create_directories(out.parent_path(), ec);
    const fs::path tmp = out.string() + ".tmp";
    {
        std::ofstream f(tmp, std::ios::binary | std::ios::trunc);
        f.write(reinterpret_cast<const char*>(packed.data()), static_cast<std::streamsize>(packed.size()));
        if (!f) {
            err = "cannot write " + tmp.string();
            return false;
        }
    }
    fs::rename(tmp, out, ec);
    if (ec) {
        err = "cannot write " + out.string() + ": " + ec.message();
        return false;
    }
    std::ofstream(stampPath) << stamp << "\n";
    return true;
}

}  // namespace g2c
