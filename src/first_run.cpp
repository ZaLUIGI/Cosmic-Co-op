#include "first_run.hpp"

#include <imgui.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <filesystem>

namespace g2c {

namespace {

// ---------------------------------------------------------------- design tokens
// One accent (star yellow) on deep navy; text in white at three strengths. A 1.333 type scale
// (display 64, title 26, body 19, caption 15 at 1280x720) in two weights; spacing on an 8 px grid.
constexpr int kInk = 255;                     // text base (white)
constexpr int kTextStrong = 255, kTextBody = 210, kTextMuted = 165;
ImU32 rgba(int r, int g, int b, int a) { return IM_COL32(r, g, b, a); }
ImU32 text(int alpha) { return rgba(kInk, kInk, kInk, alpha); }
const ImU32 kAccent = IM_COL32(255, 205, 64, 255);      // star yellow
const ImU32 kAccentInk = IM_COL32(28, 22, 48, 255);     // text on the accent
const ImU32 kDanger = IM_COL32(255, 112, 112, 255);
constexpr float kDisplay = 64, kTitle = 26, kBody = 19, kCaption = 16;
constexpr float kGrid = 8;

// A font file the system has, in order of preference (none of them ships with the app).
std::string systemFont(bool bold) {
    static const char* const kRegular[] = {
        "C:/Windows/Fonts/segoeui.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/Library/Fonts/Arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    };
    static const char* const kBold[] = {
        "C:/Windows/Fonts/segoeuib.ttf",
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "/Library/Fonts/Arial Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    };
    std::error_code ec;
    for (const char* p : bold ? kBold : kRegular)
        if (std::filesystem::is_regular_file(p, ec)) return p;
    return {};
}

struct Rect {
    ImVec2 p0, p1;
    bool contains(ImVec2 p) const { return p.x >= p0.x && p.x <= p1.x && p.y >= p0.y && p.y <= p1.y; }
    float w() const { return p1.x - p0.x; }
    float h() const { return p1.y - p0.y; }
    float cx() const { return (p0.x + p1.x) * 0.5f; }
};

ImVec2 measure(ImFont* f, float size, const char* t, float wrap = 0) { return f->CalcTextSizeA(size, 1e9f, wrap, t); }

// Text centred on x.
void centred(ImDrawList* dl, ImFont* f, float size, float cx, float y, ImU32 col, const char* t) {
    const ImVec2 sz = measure(f, size, t);
    dl->AddText(f, size, ImVec2(std::round(cx - sz.x * 0.5f), std::round(y)), col, t);
}

// A dashed rounded rectangle: dashes along the straight edges, dots around the corners.
void dashedRoundRect(ImDrawList* dl, const Rect& r, float radius, ImU32 col, float thick, float dash, float gap) {
    auto edge = [&](ImVec2 a, ImVec2 b) {
        const float len = std::hypot(b.x - a.x, b.y - a.y);
        const ImVec2 d((b.x - a.x) / len, (b.y - a.y) / len);
        for (float t = 0; t < len; t += dash + gap) {
            const float e = std::min(t + dash, len);
            dl->AddLine(ImVec2(a.x + d.x * t, a.y + d.y * t), ImVec2(a.x + d.x * e, a.y + d.y * e), col, thick);
        }
    };
    edge(ImVec2(r.p0.x + radius, r.p0.y), ImVec2(r.p1.x - radius, r.p0.y));
    edge(ImVec2(r.p1.x, r.p0.y + radius), ImVec2(r.p1.x, r.p1.y - radius));
    edge(ImVec2(r.p1.x - radius, r.p1.y), ImVec2(r.p0.x + radius, r.p1.y));
    edge(ImVec2(r.p0.x, r.p1.y - radius), ImVec2(r.p0.x, r.p0.y + radius));
    const ImVec2 cs[4] = {ImVec2(r.p0.x + radius, r.p0.y + radius), ImVec2(r.p1.x - radius, r.p0.y + radius), ImVec2(r.p1.x - radius, r.p1.y - radius),
                          ImVec2(r.p0.x + radius, r.p1.y - radius)};
    const float a0[4] = {3.14159265f, 4.71238898f, 0.0f, 1.57079633f};
    for (int c = 0; c < 4; c++) dl->PathArcTo(cs[c], radius, a0[c], a0[c] + 1.57079633f, 10), dl->PathStroke(col, 0, thick);
}

// A disc: the drop zone's picture.
void disc(ImDrawList* dl, ImVec2 c, float r, int alpha) {
    dl->AddCircleFilled(c, r, rgba(255, 255, 255, alpha * 22 / 255), 48);
    dl->AddCircle(c, r, text(alpha * 200 / 255), 48, 2.0f);
    dl->AddCircle(c, r * 0.62f, text(alpha * 60 / 255), 40, 1.5f);
    dl->AddCircleFilled(c, r * 0.17f, rgba(10, 12, 40, 255), 24);
    dl->AddCircle(c, r * 0.17f, text(alpha * 200 / 255), 24, 2.0f);
    dl->PathArcTo(c, r * 0.80f, -2.6f, -1.75f, 12);
    dl->PathStroke(rgba(255, 205, 64, alpha), 0, 3.0f);  // a glint of the accent
}

// Shortens a path to its last parts so it fits.
std::string tail(const std::string& s, std::size_t max) {
    if (s.size() <= max) return s;
    return "..." + s.substr(s.size() - (max - 3));
}

}  // namespace

void FirstRunScreen::loadFonts() {
    ImGuiIO& io = ImGui::GetIO();
    if (io.Fonts->Fonts.empty()) io.Fonts->AddFontDefault();  // stays ImGui's default font for everything else
    const std::string bold = systemFont(true), regular = systemFont(false);
    if (!bold.empty()) mTitle = io.Fonts->AddFontFromFileTTF(bold.c_str(), 72.0f);
    if (!regular.empty()) mBody = io.Fonts->AddFontFromFileTTF(regular.c_str(), 36.0f);
}

FirstRunAction FirstRunScreen::frame(const MenuInput& in, const FirstRunStatus& st) {
    mTicks++;
    FirstRunAction action = FirstRunAction::None;
    const ImGuiIO& io = ImGui::GetIO();
    const float W = io.DisplaySize.x, H = io.DisplaySize.y;
    if (W <= 0 || H <= 0) return action;
    const float s = std::min(W / 1280.0f, H / 720.0f);
    const float g = kGrid * s;
    ImDrawList* dl = ImGui::GetBackgroundDrawList();
    ImFont* bold = mTitle ? mTitle : ImGui::GetFont();
    ImFont* body = mBody ? mBody : ImGui::GetFont();

    // ---- the scene: deep space, stars, and a planet's horizon glowing along the bottom
    dl->AddRectFilledMultiColor(ImVec2(0, 0), ImVec2(W, H), rgba(5, 7, 24, 255), rgba(9, 9, 32, 255), rgba(22, 14, 52, 255), rgba(14, 10, 40, 255));
    if (mStars.empty()) {
        unsigned seed = 2024u;
        auto rnd = [&seed] {
            seed = seed * 1664525u + 1013904223u;
            return (seed >> 8) / 16777216.0f;
        };
        for (int i = 0; i < 260; i++) mStars.push_back({rnd(), rnd() * 0.85f, 0.5f + 1.6f * rnd() * rnd() * rnd(), rnd() * 6.28f});
    }
    for (const Star& p : mStars) {
        const float tw = 0.45f + 0.55f * (0.5f + 0.5f * std::sin(mTicks * 0.03f + p.phase));
        dl->AddCircleFilled(ImVec2(p.x * W, p.y * H), p.size * s * 1.3f, text(static_cast<int>(170 * tw * std::min(1.0f, p.size))));
    }
    {
        const float r = W * 1.32f;
        const ImVec2 c(W * 0.5f, H * 0.90f + r);  // the horizon's top at 90% of the height, under the drop zone
        for (int k = 6; k >= 1; k--)  // the atmosphere's glow, soft rings outward
            dl->AddCircle(c, r + k * 7 * s, rgba(120, 140, 255, 9 * (7 - k)), 160, 14 * s);
        dl->AddCircleFilled(c, r, rgba(16, 14, 44, 255), 200);
        dl->AddCircle(c, r, rgba(150, 170, 255, 120), 200, 2.0f * s);
    }

    const Rect zone{ImVec2(std::round(W * 0.53f), std::round(H * 0.17f)), ImVec2(std::round(W * 0.925f), std::round(H * 0.80f))};

    // ---- left: what this is, centred on the drop zone
    const float lx = std::round(W * 0.075f);
    const float colW = std::min(W * 0.38f, 500 * s);
    const char* lead = "Bring your own copy of the game to start.\nYou only do this once.";
    const char* help1 = "Have an .iso or .wbfs?";
    const char* help2 = "Drop it too. Cosmic Co-op asks your Dolphin emulator to read it (free, dolphin-emu.org).";
    const float blockH = kCaption * s + 2 * g + kDisplay * s * 1.15f + 2 * g + measure(body, kBody * 1.15f * s, lead, colW).y + 4 * g + kCaption * s * 1.5f +
                         measure(body, kCaption * s, help2, colW).y;
    float y = std::round((zone.p0.y + zone.p1.y) * 0.5f - blockH * 0.5f);
    const char* kicker = "SUPER MARIO GALAXY 2  \xc2\xb7  PC";
    {
        // letter-spaced caption
        float x = lx;
        for (const char* c = kicker; *c;) {
            const char* next = c + 1;
            while (*next && (*next & 0xC0) == 0x80) next++;
            const std::string ch(c, next);
            dl->AddText(bold, kCaption * s, ImVec2(x, y), kAccent, ch.c_str());
            x += measure(bold, kCaption * s, ch.c_str()).x + 2.2f * s;
            c = next;
        }
    }
    y += kCaption * s + 2 * g;
    dl->AddText(bold, kDisplay * s, ImVec2(lx - 2 * s, y), text(kTextStrong), "Cosmic Co-op");
    y += kDisplay * s * 1.15f + 2 * g;
    dl->AddText(body, kBody * 1.15f * s, ImVec2(lx, y), text(kTextBody), lead, nullptr, colW);
    y += measure(body, kBody * 1.15f * s, lead, colW).y + 4 * g;
    dl->AddText(bold, kCaption * s, ImVec2(lx, y), text(kTextBody), help1);
    y += kCaption * s * 1.5f;
    dl->AddText(body, kCaption * s, ImVec2(lx, y), text(kTextMuted), help2, nullptr, colW);

    // ---- right: the drop zone, the screen's one focal point
    const bool working = st.kind == FirstRunStatus::Kind::Working || st.kind == FirstRunStatus::Kind::Done;
    const bool busy = working || st.pickerOpen;
    if (mTicks > 2 && (io.MouseDelta.x != 0 || io.MouseDelta.y != 0)) mMouseUsed = true;
    const bool zoneHover = mMouseUsed && zone.contains(io.MousePos);
    dl->AddRectFilled(zone.p0, zone.p1, rgba(255, 255, 255, zoneHover && !busy ? 16 : 9), 20 * s);
    dashedRoundRect(dl, zone, 20 * s, text(zoneHover && !busy ? 150 : 90), 1.6f * s, 10 * s, 7 * s);

    if (working) {
        // the copy, in place of the choices
        const bool done = st.kind == FirstRunStatus::Kind::Done;
        const float pct = std::clamp(st.progress, 0.0f, 1.0f);
        float zy = zone.p0.y + zone.h() * 0.24f;
        const bool conv = st.converting && !done;
        centred(dl, body, kBody * s, zone.cx(), zy, text(kTextBody), done ? "Your game is ready" : conv ? "Reading your disc with Dolphin" : "Copying your game");
        zy += kBody * s * 1.6f;
        if (conv) {
            // Dolphin reports no progress: three pulsing dots, and a segment sliding along the bar
            for (int k = 0; k < 3; k++) {
                const float pulse = 0.5f + 0.5f * std::sin(mTicks * 0.09f - k * 0.9f);
                dl->AddCircleFilled(ImVec2(zone.cx() + (k - 1) * 22 * s, zy + kDisplay * s * 0.55f), (4.0f + 3.0f * pulse) * s, text(static_cast<int>(110 + 145 * pulse)));
            }
        } else {
            char num[16];
            std::snprintf(num, sizeof(num), "%d%%", static_cast<int>(std::round((done ? 1.0f : pct) * 100)));
            centred(dl, bold, kDisplay * s, zone.cx(), zy, text(kTextStrong), num);
        }
        zy += kDisplay * s * 1.25f + g;
        const float bw = zone.w() * 0.62f, bx = zone.cx() - bw * 0.5f, bh = 6 * s;
        dl->AddRectFilled(ImVec2(bx, zy), ImVec2(bx + bw, zy + bh), text(30), bh);
        if (conv) {
            const float seg = bw * 0.25f, at = std::fmod(mTicks * 0.012f, 1.0f) * (bw - seg);
            dl->AddRectFilled(ImVec2(bx + at, zy), ImVec2(bx + at + seg, zy + bh), kAccent, bh);
        } else {
            dl->AddRectFilled(ImVec2(bx, zy), ImVec2(bx + std::max(bh, bw * (done ? 1.0f : pct)), zy + bh), kAccent, bh);
        }
        zy += bh + 2 * g;
        const std::string what = done ? std::string("Starting...") : conv ? std::string("This takes a minute or two. Keep this window open.")
                                                                        : tail(st.message.rfind("Copying ", 0) == 0 ? st.message.substr(8) : st.message, 58);
        centred(dl, body, kCaption * s, zone.cx(), zy, text(kTextMuted), what.c_str());
        return action;
    }

    // the choices
    float zy = zone.p0.y + zone.h() * 0.14f;
    disc(dl, ImVec2(zone.cx(), zy + 34 * s), 34 * s, busy ? 120 : 255);
    zy += 68 * s + 3 * g;
    centred(dl, bold, kTitle * s, zone.cx(), zy, text(kTextStrong), "Drop your game here");
    zy += kTitle * s * 1.35f;
    centred(dl, body, kCaption * s, zone.cx(), zy, text(kTextMuted), "an .rvz, .iso or .wbfs file, or an extracted folder");
    zy += kCaption * s * 1.5f + 3 * g;

    if (!busy) {
        if (in.up || in.left) mSel = (mSel + 1) % 2;
        if (in.down || in.right) mSel = (mSel + 1) % 2;
    }
    // primary: a file
    const float pw = std::min(zone.w() * 0.62f, 320 * s), ph = 6 * g;
    const Rect primary{ImVec2(zone.cx() - pw * 0.5f, zy), ImVec2(zone.cx() + pw * 0.5f, zy + ph)};
    const bool pHover = !busy && mMouseUsed && primary.contains(io.MousePos);
    if (pHover && (io.MouseDelta.x != 0 || io.MouseDelta.y != 0)) mSel = 0;
    const bool pFocus = !busy && mSel == 0;
    const int pa = busy ? 110 : 255;
    if (pFocus) dl->AddRect(ImVec2(primary.p0.x - 4 * s, primary.p0.y - 4 * s), ImVec2(primary.p1.x + 4 * s, primary.p1.y + 4 * s), rgba(255, 205, 64, 120), ph * 0.5f + 4 * s, 0, 2 * s);
    dl->AddRectFilled(primary.p0, primary.p1, pHover ? rgba(255, 220, 110, pa) : rgba(255, 205, 64, pa), ph * 0.5f);
    centred(dl, bold, kBody * s, primary.cx(), primary.p0.y + (ph - kBody * s * 1.3f) * 0.5f, busy ? rgba(28, 22, 48, 160) : kAccentInk, "Choose a file");
    zy += ph + 2 * g;
    // secondary: a folder (a quieter text button)
    const char* sec = "Choose a folder instead";
    const ImVec2 sz = measure(body, kBody * 0.9f * s, sec);
    const Rect secondary{ImVec2(zone.cx() - sz.x * 0.5f - g, zy - g * 0.5f), ImVec2(zone.cx() + sz.x * 0.5f + g, zy + sz.y + g * 0.5f)};
    const bool sHover = !busy && mMouseUsed && secondary.contains(io.MousePos);
    if (sHover && (io.MouseDelta.x != 0 || io.MouseDelta.y != 0)) mSel = 1;
    const bool sFocus = !busy && mSel == 1;
    centred(dl, body, kBody * 0.9f * s, zone.cx(), zy, text(sFocus || sHover ? kTextStrong : kTextBody), sec);
    if (sFocus || sHover) dl->AddLine(ImVec2(zone.cx() - sz.x * 0.5f, zy + sz.y + 1 * s), ImVec2(zone.cx() + sz.x * 0.5f, zy + sz.y + 1 * s), kAccent, 1.5f * s);

    if (!busy) {
        if ((pHover && io.MouseClicked[0]) || (pFocus && in.confirm)) action = FirstRunAction::PickImage;
        else if ((sHover && io.MouseClicked[0]) || (sFocus && in.confirm)) action = FirstRunAction::PickFolder;
    }

    // the zone's footnote, or what went wrong
    const float fy = zone.p1.y - 4 * g;
    if (st.kind == FirstRunStatus::Kind::Failed && !st.message.empty()) {
        // what went wrong, in place of the footnote (without the checksum, which helps no player)
        std::string msg = st.message;
        if (const std::size_t h = msg.find(" SHA-1"); h != std::string::npos) msg = msg.substr(0, h);
        while (!msg.empty() && (msg.back() == '.' || msg.back() == ' ')) msg.pop_back();
        msg += ".";
        const float ew = zone.w() - 8 * g;
        const float mh = measure(body, kCaption * s, msg.c_str(), ew).y;
        float ey = zone.p1.y - 3 * g - mh - kCaption * s * 1.5f;
        dl->AddCircleFilled(ImVec2(zone.p0.x + 4 * g + 4 * s, ey + kCaption * s * 0.62f), 4 * s, kDanger);
        dl->AddText(bold, kCaption * s, ImVec2(zone.p0.x + 4 * g + 14 * s, ey), kDanger, "That didn't work");
        ey += kCaption * s * 1.5f;
        dl->AddText(body, kCaption * s, ImVec2(zone.p0.x + 4 * g, ey), rgba(255, 190, 190, 255), msg.c_str(), nullptr, ew);
    } else if (st.pickerOpen) {
        centred(dl, body, kCaption * s, zone.cx(), fy, text(kTextMuted), "Waiting for your choice...");
    } else {
        centred(dl, body, kCaption * s, zone.cx(), fy, text(kTextMuted - 30), "USA version (SB4E01)  \xc2\xb7  about 1.3 GB, copied next to the app");
    }
    return action;
}

}  // namespace g2c
