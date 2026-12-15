#include "join_screen.hpp"

#include "characters.hpp"
#include "gpu_canvas.hpp"
#include "machine.hpp"
#include "png_read.hpp"

#include <SDL3/SDL.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <map>

namespace g2c {
namespace {

// The palette: indigo, nebula purple, cyan glow, Star Bit gold.
constexpr ImU32 kIndigo = IM_COL32(11, 16, 38, 255);
constexpr ImU32 kNebula = IM_COL32(45, 27, 78, 255);

ImU32 rgba(int r, int g, int b, float a) { return IM_COL32(r, g, b, static_cast<int>(std::clamp(a, 0.0f, 1.0f) * 255)); }
ImU32 cyan(float a) { return rgba(56, 189, 248, a); }
ImU32 gold(float a) { return rgba(250, 204, 21, a); }
ImU32 lavender(float a) { return rgba(196, 181, 253, a); }
ImU32 white(float a) { return rgba(255, 255, 255, a); }

// A picture on the GPU, with the binding ImGui's SDL GPU backend takes as its texture id (kept where
// it is: a std::map node).
struct Tex {
    Canvas2D::Texture* tex = nullptr;
    SDL_GPUTextureSamplerBinding binding{};
    int w = 0, h = 0;
    bool tried = false;
    explicit operator bool() const { return tex != nullptr; }
    ImTextureID id() const { return static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&binding)); }
};
std::map<std::string, Tex> gTex;

Tex& upload(GpuCanvas& canvas, Tex& t, int w, int h, const std::vector<u32>& px) {
    t.tried = true;
    if (w <= 0 || h <= 0 || px.size() != static_cast<std::size_t>(w) * h) return t;
    t.tex = canvas.createTexture(w, h, px.data(), Canvas2D::Blend::Alpha);
    if (t.tex) t.binding = {canvas.gpuTexture(t.tex), canvas.linearSampler()}, t.w = w, t.h = h;
    return t;
}

// A PNG, read once. `glow`: its black becomes see-through (sky and stars light up what is behind).
const Tex& image(GpuCanvas& canvas, const std::filesystem::path& path, bool glow = false) {
    Tex& t = gTex[path.string()];
    if (t.tried) return t;
    u32 w = 0, h = 0;
    std::vector<u32> px;
    if (!readPng(path.string(), w, h, px)) return t.tried = true, t;
    if (glow)
        for (u32& p : px) {
            const int r = p & 0xFF, g = p >> 8 & 0xFF, b = p >> 16 & 0xFF, a = std::max({r, g, b});
            p = a == 0 ? 0 : static_cast<u32>(r * 255 / a) | static_cast<u32>(g * 255 / a) << 8 | static_cast<u32>(b * 255 / a) << 16 | static_cast<u32>(a) << 24;
        }
    return upload(canvas, t, static_cast<int>(w), static_cast<int>(h), px);
}

// A soft round glow, made here (white, fading out from the middle): tinted for every halo.
const Tex& glowDisc(GpuCanvas& canvas) {
    Tex& t = gTex["#glow"];
    if (t.tried) return t;
    constexpr int N = 128;
    std::vector<u32> px(N * N);
    for (int y = 0; y < N; y++)
        for (int x = 0; x < N; x++) {
            const float dx = (x + 0.5f) / N * 2 - 1, dy = (y + 0.5f) / N * 2 - 1, d = std::min(1.0f, std::sqrt(dx * dx + dy * dy));
            const float a = (1 - d) * (1 - d) * (1 - d);
            px[y * N + x] = 0x00FFFFFFu | static_cast<u32>(a * 255) << 24;
        }
    return upload(canvas, t, N, N, px);
}

// A player's head icon (the name tags' icon), made once per character and colours.
const Tex& playerIcon(GpuCanvas& canvas, Machine* machine, const JoinScreenPlayer& p) {
    Tex& t = gTex["#icon" + std::to_string(p.character) + "/" + std::to_string(p.toadColour) + "/" + std::to_string(p.yoshiColour)];
    if (t.tried || !machine) return t;
    int w = 0, h = 0;
    const std::vector<u32> px = machine->coopCharacterIcon(p.character, p.toadColour, p.yoshiColour, w, h);
    return upload(canvas, t, w, h, px);
}

void glow(ImDrawList* dl, const Tex& g, ImVec2 c, float rx, float ry, ImU32 col) {
    if (g) {
        dl->AddImage(g.id(), ImVec2(c.x - rx, c.y - ry), ImVec2(c.x + rx, c.y + ry), ImVec2(0, 0), ImVec2(1, 1), col);
    } else {
        const ImVec4 v = ImGui::ColorConvertU32ToFloat4(col);
        for (int k = 6; k >= 1; k--) dl->AddCircleFilled(c, rx * k / 6, ImGui::ColorConvertFloat4ToU32(ImVec4(v.x, v.y, v.z, v.w * 0.12f)), 48);
    }
}

// Text with a soft glow around it and a shadow under it.
void glowText(ImDrawList* dl, ImFont* f, float px, ImVec2 p, ImU32 col, ImU32 halo, const char* s, float wrap = 0) {
    const float r = px * 0.07f;
    dl->AddText(f, px, ImVec2(p.x + r * 0.6f, p.y + r * 1.4f), IM_COL32(4, 6, 20, 170), s, nullptr, wrap);
    for (int k = 0; k < 8; k++) {
        const float a = k * 0.7854f;
        dl->AddText(f, px, ImVec2(p.x + std::cos(a) * r, p.y + std::sin(a) * r), halo, s, nullptr, wrap);
    }
    dl->AddText(f, px, p, col, s, nullptr, wrap);
}

// A Luma: a round little star with two eyes, in its glow.
void luma(ImDrawList* dl, const Tex& g, ImVec2 c, float r, float t) {
    glow(dl, g, c, r * 2.6f, r * 2.6f, gold(0.55f + 0.2f * std::sin(t * 3)));
    const float spin = std::sin(t * 1.3f) * 0.12f;
    for (int i = 0; i < 10; i++) {
        const float a = -1.5708f + spin + i * 0.6283f, rr = i % 2 ? r * 0.62f : r;
        dl->PathLineTo(ImVec2(c.x + std::cos(a) * rr, c.y + std::sin(a) * rr));
    }
    dl->PathFillConcave(IM_COL32(255, 222, 89, 255));
    dl->AddCircleFilled(ImVec2(c.x, c.y + r * 0.05f), r * 0.55f, IM_COL32(255, 233, 130, 255), 24);
    const bool blink = std::fmod(t, 3.7f) < 0.12f;
    for (int s = -1; s <= 1; s += 2) {
        const ImVec2 e(c.x + s * r * 0.2f, c.y + r * 0.02f);
        if (blink) dl->AddLine(ImVec2(e.x - r * 0.07f, e.y), ImVec2(e.x + r * 0.07f, e.y), IM_COL32(30, 20, 10, 255), r * 0.06f);
        else dl->AddEllipseFilled(e, ImVec2(r * 0.07f, r * 0.12f), IM_COL32(30, 20, 10, 255));
    }
}

const char* const kTips[] = {
    "Work together with your crew to collect Star Bits and power up the Launch Stars!",
    "Lost your friends? Look for their name tags floating above their heads.",
    "Share your room code so friends can jump into your galaxy.",
    "Pick your hero in Settings: Mario, Luigi, Peach, Toad, Yoshi and more.",
    "Everyone sees each other's power-ups, so show off that Cloud Flower!",
};

const char* const kSoloTips[] = {
    "Shake or press the spin button in mid-air for a little extra height.",
    "Pick your hero in Settings: Mario, Luigi, Peach, Toad, Yoshi and more.",
    "Got a fast monitor? Set Frame rate in Settings to go above 60.",
    "Want company? Host Co-op from the main menu and share your room code.",
    "Every button can be changed in Settings > Controls.",
};

// The renders in data/loading, by character (a missing picture: that character isn't shown).
const char* renderName(int c) {
    switch (static_cast<Character>(c)) {
    case Character::Mario: return "mario.png";
    case Character::Luigi: return "luigi.png";
    case Character::Wario: return "wario.png";
    case Character::Waluigi: return "waluigi.png";
    case Character::Toad: return "toad.png";
    case Character::PrincessLuigi: return "princess_luigi.png";
    case Character::Peach: return "peach.png";
    case Character::Rosalina: return "rosalina.png";
    case Character::Chimp: return "chimp.png";
    case Character::Yoshi: return "yoshi.png";
    case Character::Daisy: return "daisy.png";
    default: return nullptr;
    }
}

float hash(int i) {
    std::uint32_t x = static_cast<std::uint32_t>(i) * 2654435761u + 0x9E3779B9u;
    x ^= x >> 15, x *= 2246822519u, x ^= x >> 13, x *= 3266489917u, x ^= x >> 16;
    return (x & 0xFFFFFF) / 16777216.0f;
}

// A picture repeated over the area, moved by `off` (the sampler clamps: one quad per tile). Every
// other tile is mirrored, so each edge meets itself: no seam.
void tiled(ImDrawList* dl, const Tex& t, ImVec2 a0, ImVec2 a1, float size, ImVec2 off, ImU32 col) {
    if (!t || size < 8) return;
    const int kx0 = static_cast<int>(std::floor(-off.x / size)), ky0 = static_cast<int>(std::floor(-off.y / size));
    for (int ky = ky0; a0.y + off.y + ky * size < a1.y; ky++)
        for (int kx = kx0; a0.x + off.x + kx * size < a1.x; kx++) {
            const float x = a0.x + off.x + kx * size, y = a0.y + off.y + ky * size;
            const bool fx = kx & 1, fy = ky & 1;
            dl->AddImage(t.id(), ImVec2(x, y), ImVec2(x + size, y + size), ImVec2(fx ? 1.0f : 0.0f, fy ? 1.0f : 0.0f), ImVec2(fx ? 0.0f : 1.0f, fy ? 0.0f : 1.0f), col);
        }
}

// A character's soft white outline (its picture's shape, blurred, at a quarter of its size, with
// kHaloPad of room around it), for the rim light that sets it into the sky.
constexpr int kHaloPad = 12;
const Tex& halo(GpuCanvas& canvas, const std::filesystem::path& path) {
    Tex& t = gTex["#halo" + path.string()];
    if (t.tried) return t;
    u32 w = 0, h = 0;
    std::vector<u32> px;
    if (!readPng(path.string(), w, h, px)) return t.tried = true, t;
    const int qw = static_cast<int>(w + 3) / 4, qh = static_cast<int>(h + 3) / 4, W = qw + 2 * kHaloPad, H = qh + 2 * kHaloPad;
    std::vector<float> a(static_cast<std::size_t>(W) * H, 0.0f), b(a.size());
    for (u32 y = 0; y < h; y++)
        for (u32 x = 0; x < w; x++) a[(y / 4 + kHaloPad) * W + x / 4 + kHaloPad] += (px[y * w + x] >> 24) / (255.0f * 16);
    for (int pass = 0; pass < 3; pass++) {  // a box blur three times over: nearly a gaussian
        constexpr int r = 3;
        for (int y = 0; y < H; y++)
            for (int x = 0; x < W; x++) {
                float s = 0;
                for (int k = -r; k <= r; k++) s += a[y * W + std::clamp(x + k, 0, W - 1)];
                b[y * W + x] = s / (2 * r + 1);
            }
        for (int y = 0; y < H; y++)
            for (int x = 0; x < W; x++) {
                float s = 0;
                for (int k = -r; k <= r; k++) s += b[std::clamp(y + k, 0, H - 1) * W + x];
                a[y * W + x] = s / (2 * r + 1);
            }
    }
    std::vector<u32> out(a.size());
    for (std::size_t i = 0; i < a.size(); i++) out[i] = 0x00FFFFFFu | static_cast<u32>(std::min(1.0f, a[i] * 1.6f) * 255) << 24;
    return upload(canvas, t, W, H, out);
}

// A Star Bit: a little five-pointed crystal in its colour, in a glow.
void starBit(ImDrawList* dl, const Tex& g, ImVec2 c, float r, float spin, ImU32 col, float alpha) {
    const ImVec4 v = ImGui::ColorConvertU32ToFloat4(col);
    glow(dl, g, c, r * 3, r * 3, ImGui::ColorConvertFloat4ToU32(ImVec4(v.x, v.y, v.z, 0.45f * alpha)));
    for (int i = 0; i < 10; i++) {
        const float a = spin + i * 0.6283f, rr = i % 2 ? r * 0.5f : r;
        dl->PathLineTo(ImVec2(c.x + std::cos(a) * rr, c.y + std::sin(a) * rr));
    }
    dl->PathFillConcave(ImGui::ColorConvertFloat4ToU32(ImVec4(v.x, v.y, v.z, alpha)));
    dl->AddCircleFilled(ImVec2(c.x - r * 0.15f, c.y - r * 0.15f), r * 0.22f, white(0.8f * alpha), 8);  // its shine
}

}  // namespace

void drawJoinScreen(ImDrawList* dl, GpuCanvas& canvas, Machine* machine, ImFont* bold, ImFont* body,
                    const std::filesystem::path& dataDir, const std::filesystem::path& logoPng,
                    ImVec2 p0, ImVec2 p1, const JoinScreenState& s) {
    if (!bold) bold = ImGui::GetFont();
    if (!body) body = bold;
    const float t = static_cast<float>(SDL_GetTicks() / 1000.0);
    const float W = p1.x - p0.x, H = p1.y - p0.y;
    // The layout is a 16:9 box in the middle (the sky fills the rest): u is a 1080p pixel.
    const float bw = std::min(W, H * 16 / 9), bh = bw * 9 / 16, u = bh / 1080;
    const ImVec2 b0(p0.x + (W - bw) / 2, p0.y + (H - bh) / 2), b1(b0.x + bw, b0.y + bh);
    const std::filesystem::path dir = dataDir / "loading";
    const Tex& g = glowDisc(canvas);
    dl->PushClipRect(p0, p1, true);

    // 1. The sky: indigo to nebula purple, the nebula slowly zooming and drifting.
    dl->AddRectFilledMultiColor(p0, p1, kIndigo, kIndigo, kNebula, kNebula);
    const ImVec2 mid((p0.x + p1.x) / 2, (p0.y + p1.y) / 2);
    if (const Tex& neb = image(canvas, dir / "nebula.png", true)) {
        const float side = std::max(W, H) * (1.35f + 0.08f * std::sin(t * 0.05f));
        const ImVec2 c(mid.x + std::sin(t * 0.031f) * W * 0.05f, mid.y - H * 0.06f + std::cos(t * 0.023f) * H * 0.04f);
        dl->AddImage(neb.id(), ImVec2(c.x - side / 2, c.y - side / 2), ImVec2(c.x + side / 2, c.y + side / 2), ImVec2(0, 0), ImVec2(1, 1), rgba(230, 210, 255, 0.85f));
    } else {
        glow(dl, g, ImVec2(mid.x - W * 0.2f, mid.y - H * 0.15f), W * 0.45f, H * 0.35f, rgba(110, 60, 190, 0.45f));
        glow(dl, g, ImVec2(mid.x + W * 0.25f, mid.y - H * 0.05f), W * 0.4f, H * 0.3f, rgba(40, 150, 220, 0.3f));
    }
    // 2. Stars: two layers drifting at their own speeds, then twinkling ones and the odd shooting star.
    tiled(dl, image(canvas, dir / "stars_far.png", true), p0, p1, 1024 * u, ImVec2(t * 6 * u, t * 2 * u), white(0.8f));
    tiled(dl, image(canvas, dir / "stars_near.png", true), p0, p1, 700 * u, ImVec2(-t * 14 * u, t * 5 * u), white(0.55f + 0.25f * std::sin(t * 0.7f)));
    for (int i = 0; i < 90; i++) {
        const ImVec2 p(p0.x + hash(i) * W, p0.y + hash(i + 1000) * H);
        const float tw = 0.5f + 0.5f * std::sin(t * (1.0f + hash(i + 2000) * 2.5f) + hash(i + 3000) * 6.28f);
        const float r = (0.8f + hash(i + 4000) * 1.8f) * u * 1.4f;
        const ImU32 col = hash(i + 5000) < 0.3f ? gold(0.3f + 0.7f * tw) : hash(i + 5000) < 0.6f ? cyan(0.3f + 0.7f * tw) : white(0.25f + 0.75f * tw);
        dl->AddCircleFilled(p, r, col, 8);
        if (hash(i + 6000) < 0.15f) {  // a sparkle's cross
            const float l = r * (3 + 4 * tw);
            dl->AddLine(ImVec2(p.x - l, p.y), ImVec2(p.x + l, p.y), col, u);
            dl->AddLine(ImVec2(p.x, p.y - l), ImVec2(p.x, p.y + l), col, u);
        }
    }
    {
        const float period = 5.5f, k = std::floor(t / period), f = (t - k * period) / 1.1f;  // 1.1 s across, then a wait
        if (f < 1) {
            const int n = static_cast<int>(k);
            const ImVec2 a(p0.x + (0.15f + hash(n + 7000) * 0.8f) * W, p0.y + hash(n + 8000) * 0.35f * H);
            const ImVec2 d(-0.55f * W * 0.6f, 0.3f * H * 0.6f), head(a.x + d.x * f, a.y + d.y * f);
            const float fade = std::sin(f * 3.1416f);
            for (int j = 0; j < 12; j++) {
                const float s0 = std::max(0.0f, f - 0.02f * (j + 1)), s1 = std::max(0.0f, f - 0.02f * j);
                dl->AddLine(ImVec2(a.x + d.x * s0, a.y + d.y * s0), ImVec2(a.x + d.x * s1, a.y + d.y * s1), white(fade * (1 - j / 12.0f)), 2.5f * u * (1 - j / 14.0f));
            }
            glow(dl, g, head, 14 * u, 14 * u, white(fade));
        }
    }

    // 3. The logo, floating, in a soft glow; the characters, the player's own in the middle.
    const float bob = std::sin(t * 1.4f) * 8 * u;
    const ImVec2 logoC((b0.x + b1.x) / 2, b0.y + 150 * u + bob);
    glow(dl, g, logoC, 420 * u, 190 * u, rgba(120, 170, 255, 0.35f + 0.08f * std::sin(t * 2)));
    if (const Tex& logo = image(canvas, logoPng); logo) {
        const float lh = 230 * u, lw = lh * logo.w / logo.h;
        dl->AddImage(logo.id(), ImVec2(logoC.x - lw / 2, logoC.y - lh / 2), ImVec2(logoC.x + lw / 2, logoC.y + lh / 2));
    } else {
        const char* l1 = "COSMIC CO-OP";
        const float px = 96 * u;
        const ImVec2 ts = bold->CalcTextSizeA(px, 1e9f, 0, l1);
        glowText(dl, bold, px, ImVec2(logoC.x - ts.x / 2, logoC.y - ts.y / 2), gold(1), rgba(255, 120, 40, 0.35f), l1);
    }
    auto has = [&](int c) { return renderName(c) && image(canvas, dir / renderName(c)); };
    const int hero = has(s.heroCharacter) ? s.heroCharacter : static_cast<int>(Character::Mario);
    // The four around the hero: the classic crew first, then whoever else has a picture. With more
    // than four to choose from, the pick changes with the hero, so everyone gets shown.
    std::vector<int> pool;
    for (Character c : {Character::Mario, Character::Luigi, Character::Peach, Character::Toad, Character::Yoshi, Character::Rosalina, Character::Daisy, Character::Wario,
                        Character::Waluigi, Character::PrincessLuigi, Character::Chimp})
        if (static_cast<int>(c) != hero && has(static_cast<int>(c))) pool.push_back(static_cast<int>(c));
    std::vector<int> others;
    for (std::size_t i = 0; i < 4; i++) others.push_back(pool.empty() ? -1 : pool[(i + (pool.size() > 4 ? static_cast<std::size_t>(hero) * 3 : 0)) % pool.size()]);
    struct Spot {
        int character;
        float dx, height, shade;
    };
    const Spot spots[5] = {{others[2], -560, 290, 0.62f}, {others[3], 560, 290, 0.62f}, {others[0], -300, 350, 0.8f}, {others[1], 300, 350, 0.8f}, {hero, 0, 460, 1.0f}};
    const float floor = b0.y + 790 * u;
    const ImVec2 heroC((b0.x + b1.x) / 2, floor - 230 * u);
    glow(dl, g, ImVec2(heroC.x, floor - 170 * u), 900 * u, 300 * u, rgba(150, 110, 230, 0.3f));  // the whole group's glow
    glow(dl, g, heroC, 520 * u, 420 * u, rgba(56, 189, 248, 0.22f + 0.06f * std::sin(t * 1.7f)));
    glow(dl, g, heroC, 300 * u, 300 * u, rgba(200, 180, 255, 0.35f));
    // Star Bits circling the group, behind it on the far side of their round and in front on the near side
    constexpr int kBits = 14;
    static const ImU32 kBitColours[] = {IM_COL32(250, 204, 21, 255), IM_COL32(56, 189, 248, 255), IM_COL32(244, 114, 182, 255), IM_COL32(74, 222, 128, 255), IM_COL32(167, 139, 250, 255)};
    auto bits = [&](bool front) {
        for (int i = 0; i < kBits; i++) {
            const float a = t * (0.25f + 0.1f * hash(i + 9000)) + i * 6.2832f / kBits, z = std::sin(a);
            if ((z > 0) != front) continue;
            const ImVec2 c(heroC.x + std::cos(a) * (560 + 160 * hash(i + 9100)) * u, heroC.y + 60 * u + z * 70 * u + std::sin(t * 1.3f + i) * 40 * u - 120 * u * hash(i + 9200));
            starBit(dl, g, c, (11 + 4 * z) * u, t * 1.5f + i, kBitColours[i % 5], 0.6f + 0.4f * z);
        }
    };
    bits(false);
    for (int i = 0; i < 5; i++) {
        const Spot& sp = spots[i];
        if (!renderName(sp.character)) continue;
        const std::filesystem::path path = dir / renderName(sp.character);
        const Tex& r = image(canvas, path);
        const float y = floor - std::sin(t * 1.6f + i * 1.3f) * 10 * u - (i == 4 ? 0 : 20 * u);
        const ImVec2 c((b0.x + b1.x) / 2 + sp.dx * u, y);
        if (!r) {
            glow(dl, g, ImVec2(c.x, y - sp.height * u / 2), sp.height * u * 0.3f, sp.height * u * 0.4f, white(0.15f * sp.shade));
            continue;
        }
        const float h = sp.height * u, w = h * r.w / r.h;
        // the rim light: cyan from the upper left, purple from the right, just around the edges
        if (const Tex& hl = halo(canvas, path)) {
            const float s = h / r.h, pad = kHaloPad * 4 * s, hw = hl.w * 4 * s, hh = hl.h * 4 * s;
            const ImVec2 o(c.x - w / 2 - pad, y - h - pad);
            dl->AddImage(hl.id(), ImVec2(o.x - 7 * u, o.y - 6 * u), ImVec2(o.x - 7 * u + hw, o.y - 6 * u + hh), ImVec2(0, 0), ImVec2(1, 1), cyan(0.75f * sp.shade));
            dl->AddImage(hl.id(), ImVec2(o.x + 7 * u, o.y + 2 * u), ImVec2(o.x + 7 * u + hw, o.y + 2 * u + hh), ImVec2(0, 0), ImVec2(1, 1), rgba(190, 120, 255, 0.6f * sp.shade));
        }
        const int v = static_cast<int>(sp.shade * 255);
        dl->AddImage(r.id(), ImVec2(c.x - w / 2, y - h), ImVec2(c.x + w / 2, y), ImVec2(0, 0), ImVec2(1, 1), IM_COL32(v, v, std::min(255, v + 25), 255));
    }
    bits(true);

    // 4. The bar: rounded glass, navy to purple, a thin glowing edge.
    const float loaderW = 300 * u;
    const ImVec2 r0(b0.x + 48 * u, b0.y + 850 * u), r1(b1.x - 48 * u - loaderW, b0.y + 1030 * u);
    const float round = 28 * u;
    for (int k = 4; k >= 1; k--) dl->AddRect(ImVec2(r0.x - k * 2 * u, r0.y - k * 2 * u), ImVec2(r1.x + k * 2 * u, r1.y + k * 2 * u), cyan(0.06f), round + k * 2 * u, 0, 3 * u);
    // navy to purple: the rounded ends in each colour, a smooth gradient between them
    const ImU32 navy = IM_COL32(14, 22, 60, 205), purple = IM_COL32(50, 28, 86, 205);
    const float xa = std::round(r0.x + round), xb = std::round(r1.x - round);
    dl->PushClipRect(ImVec2(r0.x - 1, r0.y - 1), ImVec2(xa, r1.y + 1), true);
    dl->AddRectFilled(r0, r1, navy, round);
    dl->PopClipRect();
    dl->PushClipRect(ImVec2(xb, r0.y - 1), ImVec2(r1.x + 1, r1.y + 1), true);
    dl->AddRectFilled(r0, r1, purple, round);
    dl->PopClipRect();
    dl->AddRectFilledMultiColor(ImVec2(xa, r0.y), ImVec2(xb, r1.y), navy, purple, purple, navy);
    dl->AddRectFilledMultiColor(ImVec2(r0.x + round, r0.y + 2 * u), ImVec2(r1.x - round, r0.y + 40 * u), white(0.07f), white(0.07f), white(0), white(0));
    dl->AddRect(r0, r1, rgba(140, 200, 255, 0.85f), round, 0, 2 * u);
    dl->AddRect(ImVec2(r0.x + 3 * u, r0.y + 3 * u), ImVec2(r1.x - 3 * u, r1.y - 3 * u), lavender(0.25f), round - 3 * u, 0, u);

    // left: a Luma and the tips, one after another, cross-fading
    const float split = r0.x + (r1.x - r0.x) * 0.55f;
    luma(dl, g, ImVec2(r0.x + 80 * u, (r0.y + r1.y) / 2 + std::sin(t * 2.2f) * 4 * u), 30 * u, t);
    {
        std::vector<std::string> tips = s.tips;
        if (tips.empty())
            for (const char* tip : s.solo ? kSoloTips : kTips) tips.push_back(tip);
        const float each = 6.5f, k = std::floor(t / each), f = t - k * each;
        const float a = std::min({1.0f, f / 0.6f, (each - f) / 0.6f});
        const std::string& tip = tips[static_cast<std::size_t>(k) % tips.size()];
        const float x = r0.x + 140 * u, wrap = split - 30 * u - x, px = 30 * u;
        const ImVec2 lab = bold->CalcTextSizeA(px, 1e9f, 0, "TIP:  ");
        const ImVec2 ts = body->CalcTextSizeA(px, 1e9f, wrap - lab.x, tip.c_str());
        const float y = (r0.y + r1.y) / 2 - std::max(ts.y, lab.y) / 2;
        glowText(dl, bold, px, ImVec2(x, y), gold(a), gold(0.12f * a), "TIP:");
        glowText(dl, body, px, ImVec2(x + lab.x, y), white(a), cyan(0.08f * a), tip.c_str(), wrap - lab.x);
    }
    // the divider
    dl->AddRectFilledMultiColor(ImVec2(split - u, r0.y + 24 * u), ImVec2(split + u, (r0.y + r1.y) / 2), cyan(0), cyan(0), cyan(0.8f), cyan(0.8f));
    dl->AddRectFilledMultiColor(ImVec2(split - u, (r0.y + r1.y) / 2), ImVec2(split + u, r1.y - 24 * u), cyan(0.8f), cyan(0.8f), cyan(0), cyan(0));

    // right: solo, what is loading and how far; in a session, the connection state, the players count and their slots
    if (s.solo) {
        const float x = split + 36 * u, right = r1.x - 36 * u;
        const ImVec2 ts = bold->CalcTextSizeA(34 * u, 1e9f, right - x, s.title.c_str()), st = bold->CalcTextSizeA(24 * u, 1e9f, right - x, s.status.c_str());
        const float titleH = std::min(ts.y, 80 * u), sy = (r0.y + r1.y) / 2 - (titleH + 8 * u + st.y) / 2;
        glowText(dl, bold, 34 * u, ImVec2(x, sy), gold(1), gold(0.12f), s.title.c_str(), right - x);
        glowText(dl, bold, 24 * u, ImVec2(x, sy + titleH + 8 * u), IM_COL32(225, 240, 255, 255), cyan(0.14f), s.status.c_str(), right - x);
    } else {
        const float x = split + 36 * u, right = r1.x - 36 * u;
        const ImU32 sc = s.error ? IM_COL32(255, 140, 130, 255) : IM_COL32(225, 240, 255, 255);
        const ImVec2 st = bold->CalcTextSizeA(30 * u, right - x, right - x, s.status.c_str());
        int ready = 0;
        for (const JoinScreenPlayer& p : s.players) ready += p.ready;
        const int slots = std::max(s.maxPlayers, static_cast<int>(s.players.size()));
        const std::string count = slots > 0 ? "[ " + std::to_string(ready) + " / " + std::to_string(slots) + " Players Ready ]" : "[ Waiting for the host ]";
        // the slots: as many as fit in one row, getting smaller for a big session
        const float gap = 10 * u;
        const float d = std::clamp((right - x - gap * (slots - 1)) / std::max(slots, 1), 18 * u, 54 * u);
        // status, count and slots as one block, in the middle of the bar's height
        const float statusH = std::min(st.y, 72 * u), countH = bold->CalcTextSizeA(24 * u, 1e9f, 0, count.c_str()).y;
        const float total = statusH + 4 * u + countH + (slots > 0 ? 12 * u + d : 0);
        const float sy = std::max(r0.y + 14 * u, (r0.y + r1.y) / 2 - total / 2);
        glowText(dl, bold, 30 * u, ImVec2(x, sy), sc, s.error ? rgba(255, 80, 80, 0.12f) : cyan(0.14f), s.status.c_str(), right - x);
        const float cy = sy + statusH + 4 * u;
        glowText(dl, bold, 24 * u, ImVec2(x, cy), gold(1), gold(0.12f), count.c_str());
        const float top = cy + countH + 12 * u;
        for (int i = 0; i < slots; i++) {
            const ImVec2 c(x + d / 2 + i * (d + gap), top + d / 2);
            if (c.x + d / 2 > right + 1) break;
            if (i < static_cast<int>(s.players.size())) {
                const JoinScreenPlayer& p = s.players[static_cast<std::size_t>(i)];
                glow(dl, g, c, d * 0.95f, d * 0.95f, (p.ready ? cyan(0.55f) : lavender(0.3f)));
                dl->AddCircleFilled(c, d / 2, IM_COL32(20, 30, 70, 255), 32);
                if (const Tex& ic = playerIcon(canvas, machine, p)) {
                    const float r = d / 2 - 3 * u;
                    dl->AddImageRounded(ic.id(), ImVec2(c.x - r, c.y - r), ImVec2(c.x + r, c.y + r), ImVec2(0, 0), ImVec2(1, 1), IM_COL32_WHITE, r);
                } else {
                    const std::string in(1, p.name.empty() ? '?' : p.name[0]);
                    const ImVec2 is = bold->CalcTextSizeA(d * 0.55f, 1e9f, 0, in.c_str());
                    dl->AddText(bold, d * 0.55f, ImVec2(c.x - is.x / 2, c.y - is.y / 2), IM_COL32_WHITE, in.c_str());
                }
                dl->AddCircle(c, d / 2, p.ready ? cyan(1) : lavender(0.8f), 32, 2.5f * u);
            } else {
                dl->AddCircleFilled(c, d / 2, IM_COL32(10, 14, 36, 140), 32);
                dl->AddCircle(c, d / 2, lavender(0.3f + 0.1f * std::sin(t * 2 + i)), 32, 1.5f * u);
            }
        }
    }
    // the progress: the bar's bottom edge filling up with cyan
    if (s.progress >= 0) {
        static float shown = 0;
        shown += (std::clamp(s.progress, 0.0f, 1.0f) - shown) * 0.06f;
        const float x0 = r0.x + round, x1 = r1.x - round, y = r1.y;
        dl->AddLine(ImVec2(x0, y), ImVec2(x0 + (x1 - x0) * shown, y), cyan(1), 4 * u);
        glow(dl, g, ImVec2(x0 + (x1 - x0) * shown, y), 16 * u, 10 * u, cyan(0.9f));
    }

    // 5. Bottom right: the spinning golden ring around a bouncing Luma, and LOADING...
    if (!s.error) {
        const ImVec2 c(b1.x - 48 * u - loaderW / 2, b0.y + 905 * u);
        const float R = 62 * u, a0 = t * 4.0f, a1 = a0 + 4.4f;
        glow(dl, g, c, R * 1.8f, R * 1.8f, gold(0.25f));
        dl->AddCircle(c, R, gold(0.18f), 64, 4 * u);
        dl->PathArcTo(c, R, a0, a1, 48);
        dl->PathStroke(gold(1), 0, 7 * u);
        const ImVec2 tip(c.x + std::cos(a1) * R, c.y + std::sin(a1) * R), dir(-std::sin(a1), std::cos(a1)), out(std::cos(a1), std::sin(a1));
        const float ah = 18 * u;
        dl->AddTriangleFilled(ImVec2(tip.x + dir.x * ah, tip.y + dir.y * ah), ImVec2(tip.x + out.x * ah * 0.8f, tip.y + out.y * ah * 0.8f),
                              ImVec2(tip.x - out.x * ah * 0.8f, tip.y - out.y * ah * 0.8f), gold(1));
        luma(dl, g, ImVec2(c.x, c.y + 8 * u - std::fabs(std::sin(t * 3.2f)) * 22 * u), 26 * u, t + 1.1f);
        const float px = 38 * u;
        const ImVec2 full = bold->CalcTextSizeA(px, 1e9f, 0, "LOADING...");
        std::string text = "LOADING";
        text.append(static_cast<std::size_t>(t * 2.5f) % 4, '.');
        glowText(dl, bold, px, ImVec2(c.x - full.x / 2, c.y + R + 16 * u), IM_COL32(255, 244, 200, 255), gold(0.2f), text.c_str());
    }
    dl->PopClipRect();
}

}  // namespace g2c
