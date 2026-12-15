#include "title_menu.hpp"

#include "characters.hpp"
#include "crash_report.hpp"
#include "disc_archive.hpp"
#include "launcher_settings.hpp"
#include "wii_remote.hpp"

#include <cstring>
#include <cstdio>
#include <algorithm>
#include <cctype>
#include <system_error>

#include <imgui.h>

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <filesystem>

namespace g2c {

namespace {

const char* const kMainItems[TitleMenu::kItems] = {"Play Solo", "Host Co-op", "Join Co-op", "Settings", "Exit"};
constexpr int kSettingsItems = 8;  // window mode, frame rate, FPS counter, graphics API, aspect ratio, resolution, gameplay, back
// The layout Settings page's rows are its items from kSettingsFirst on: the first three (intro,
// logo, remember the last menu item) are always on now and have no row.
constexpr int kSettingsFirst = 3;
// Debug Warp (item 12) is a developer tool: without it the page has one row less, and Back (item 13) takes its place.
int settingsRows() { return 14 - kSettingsFirst - (devTools() ? 0 : 1); }
int settingsItem(int row) { return row + kSettingsFirst + (!devTools() && row + kSettingsFirst >= 12 ? 1 : 0); }
std::string frameRateName(int hz) { return hz > 0 ? std::to_string(hz) : "Monitor"; }

// Settings > Gameplay rows: the options in runtime/qol.hpp that aren't always on (kQolShown), less those
// a co-op session takes away (TitleMenu::gameplayRows), then Back.
constexpr int kCharacterCount = kQolTable[static_cast<int>(Qol::Character)].count;
const char* const kCharacterHelp[kCharacterCount] = {
    "Mario, as the game has him.",
    "Luigi, as the game has him: his own model, voice and movement (higher jumps, slippery).",
    "Wario, with your model from mods/ObjectData/Wario.arc. 8% faster, harder ground pound, slightly lower jumps.",
    "Waluigi, with your model from mods/ObjectData/Waluigi.arc (Luigi underneath). 12% higher jumps.",
    "Toad, Mario's moves on Toad's body. 18% faster and quicker turns, slightly lower jumps, high voice. Left / Right: his colour.",
    "Princess Luigi, Luigi in Peach's dress (model by KidpaddleetcieGlin, CC BY 4.0). Luigi's moves and voice; hold A after a jump to float.",
    "Peach, Mario's moves on Peach's body. Hold A after a jump to float, as in Super Mario 3D World.",
    "Rosalina, Mario's moves on Rosalina's body. Spins again at once, as in Super Mario 3D World.",
    "The Chimp, Mario's moves on the Chimp's body. Mario's speed and jumps, high voice.",
    "Yoshi, in every stage: flutter jump, tongue, pipes and Launch Stars. Z + A: backflip. 2: tongue / Star Bits. Left / Right: colour.",
    "Daisy, with your model from mods/ObjectData/PlayerDaisy.arc. Plays as Peach: hold A after a jump to float.",
    "", "", "", "",  // a mod's character (modCharacterHelp)
};
// A mod's character's line: its name and the mod it comes from.
std::string modCharacterHelp(int c) {
    const std::filesystem::path dir = customCharacterFolder(c);
    return std::string(characterInfo(c).name) + ", from the mod \"" + dir.filename().string() + "\" (" + (characterInfo(c).luigiBase ? "Luigi's" : "Mario's") + " moves).";
}
// A Gameplay row's text: option `q` and its choice, or Back (q < 0).
std::string gameplayLabel(const LauncherSettings& s, int q) {
    if (q < 0) return "Back";
    return std::string(kQolTable[q].label) + ":  " + kQolTable[q].names[s.qol[q]];
}
// Steps the choice of option `q` (wrapping).
void stepQol(LauncherSettings& s, int q, int dir) {
    const int n = kQolTable[q].count;
    s.qol[q] = (s.qol[q] + dir + n) % n;
}

std::string gpuBackendLabel(const std::string& b) { return std::string("Graphics API: ") + (b == "vulkan" ? "Vulkan" : b == "direct3d12" ? "Direct3D 12" : "Auto"); }
std::string nextGpuBackend(const std::string& b) { return b == "auto" ? "direct3d12" : b == "direct3d12" ? "vulkan" : "auto"; }

ImU32 rgba(int r, int g, int b, int a) { return IM_COL32(r, g, b, a); }

// Five-pointed star (the menu cursor).
void drawStar(ImDrawList* dl, ImVec2 c, float r, float rot, ImU32 col) {
    ImVec2 pts[10];
    for (int i = 0; i < 10; i++) {
        const float a = rot + i * 3.14159265f / 5.0f - 3.14159265f / 2.0f;
        const float rr = (i & 1) ? r * 0.45f : r;
        pts[i] = ImVec2(c.x + std::cos(a) * rr, c.y + std::sin(a) * rr);
    }
    for (int i = 0; i < 10; i++) dl->AddTriangleFilled(c, pts[i], pts[(i + 1) % 10], col);
}

struct ImButton {
    ImVec2 p0, p1;
};

// A rounded "pill" button in the white/sky-blue style of the SMG2 menus.
void drawButton(ImDrawList* dl, const ImButton& b, const char* label, bool selected, float scale, int anim) {
    const float rr = (b.p1.y - b.p0.y) * 0.5f;
    const float glow = selected ? 0.5f + 0.5f * std::sin(anim * 0.12f) : 0.0f;
    dl->AddRectFilled(ImVec2(b.p0.x + 3 * scale, b.p0.y + 4 * scale), ImVec2(b.p1.x + 3 * scale, b.p1.y + 4 * scale), rgba(0, 20, 60, 90), rr);
    dl->AddRectFilledMultiColor(b.p0, b.p1, rgba(255, 255, 255, 240), rgba(255, 255, 255, 240), rgba(170, 220, 255, 240),
                                rgba(170, 220, 255, 240));
    dl->AddRect(b.p0, b.p1, selected ? rgba(40 + static_cast<int>(80 * glow), 170, 255, 255) : rgba(80, 160, 230, 220), rr, 0,
                (selected ? 4.0f : 2.5f) * scale);
    ImFont* font = ImGui::GetFont();
    const float fs = (b.p1.y - b.p0.y) * 0.5f;
    const ImVec2 ts = font->CalcTextSizeA(fs, 1e9f, 0, label);
    const ImVec2 tp((b.p0.x + b.p1.x - ts.x) * 0.5f, (b.p0.y + b.p1.y - ts.y) * 0.5f);
    dl->AddText(font, fs, ImVec2(tp.x + 1.5f * scale, tp.y + 1.5f * scale), rgba(255, 255, 255, 200), label);
    dl->AddText(font, fs, tp, rgba(30, 60, 110, 255), label);
}

}  // namespace


void TitleMenu::drawCredits(ImDrawList* dl, float x0, float y0, float x1, float y1, bool mainPage) {
    const float s = (y1 - y0) / 456.0f;
    ImFont* font = ImGui::GetFont();
    // the version in the corner ("v0.9.7 Beta")
    {
        const char* label = buildLabel();
        const char* end = std::strstr(label, " (");  // the git hash stays in log.txt and crash reports
        const float fs = 11 * s;
        const ImVec2 ts = font->CalcTextSizeA(fs, 1e9f, 0, label, end);
        const ImVec2 tp(x1 - ts.x - 8 * s, y1 - ts.y - 6 * s);
        dl->AddText(font, fs, ImVec2(tp.x + 1, tp.y + 1), rgba(0, 10, 40, 170), label, end);
        dl->AddText(font, fs, tp, rgba(255, 255, 255, 210), label, end);
    }
    // the credit, at the foot of the title (below the game's own copyright line)
    if (mainPage) {
        const char* credit = "Developed by NG3A Team";
        const float fs = 13 * s;
        const ImVec2 ts = font->CalcTextSizeA(fs, 1e9f, 0, credit);
        const ImVec2 tp((x0 + x1 - ts.x) * 0.5f, y1 - ts.y - 6 * s);
        dl->AddText(font, fs, ImVec2(tp.x + 1.5f * s, tp.y + 1.5f * s), rgba(0, 10, 40, 190), credit);
        dl->AddText(font, fs, tp, rgba(255, 240, 170, 255), credit);
    }
}

MenuAction TitleMenu::frameImGui(const MenuInput& in, LauncherSettings& settings, float x0, float y0, float x1, float y1) {
    mAnimTicks++;
    MenuAction action = MenuAction::None;
    const float W = x1 - x0, H = y1 - y0, s = H / 456.0f;
    ImDrawList* dl = ImGui::GetForegroundDrawList();
    if (mPage == Page::Main) {
        // Two columns of buttons under the logo, where the game's "Press A and B" sits.
        ImButton btn[kItems];
        const float bw = W * 0.30f, bh = 30 * s, gap = 10 * s, top = y0 + H * 0.60f;
        for (int i = 0; i < kItems; i++) {
            const int col = i < 3 ? 0 : 1, row = i < 3 ? i : i - 3;
            const float cx = x0 + W * (col == 0 ? 0.33f : 0.67f);
            const float y = top + row * (bh + gap) + (col == 1 ? (bh + gap) * 0.5f : 0.0f);
            btn[i] = {ImVec2(cx - bw * 0.5f, y), ImVec2(cx + bw * 0.5f, y + bh)};
        }
        if (in.up) mSel = (mSel + kItems - 1) % kItems;
        if (in.down) mSel = (mSel + 1) % kItems;
        bool clicked = false;
        if (in.mouseValid) {
            for (int i = 0; i < kItems; i++) {
                if (in.mouseX >= btn[i].p0.x && in.mouseX <= btn[i].p1.x && in.mouseY >= btn[i].p0.y && in.mouseY <= btn[i].p1.y) {
                    mSel = i;
                    clicked = in.mouseClicked;
                }
            }
        }
        // Dim the game's own prompt band behind the buttons.
        dl->AddRectFilled(ImVec2(x0, top - 14 * s), ImVec2(x1, top + 3 * (bh + gap) + 6 * s), rgba(0, 10, 40, 110));
        for (int i = 0; i < kItems; i++) drawButton(dl, btn[i], kMainItems[i], i == mSel, s, mAnimTicks);
        const ImButton& sb = btn[mSel];
        drawStar(dl, ImVec2(sb.p0.x - 16 * s, (sb.p0.y + sb.p1.y) * 0.5f), 12 * s, mAnimTicks * 0.05f, rgba(255, 220, 40, 255));
        if (in.confirm || clicked) {
            if (mSel != kItems - 1) settings.lastMenuItem = mSel;  // never reopen on "Exit"
            switch (mSel) {
            case 0: action = MenuAction::PlaySolo; break;
            case 1: case 2: mCoopTab = mSel - 1; return MenuAction::OnlineCoop;
            case 3: mPage = Page::Settings; mSettingsSel = 0; break;
            default: action = MenuAction::Exit; break;
            }
            if (action == MenuAction::None) action = MenuAction::SettingsChanged;  // remember the item
        }
        return action;
    }

    // Shared panel for the settings / coming-soon pages.
    const ImVec2 p0(x0 + W * 0.18f, y0 + H * 0.20f), p1(x1 - W * 0.18f, y1 - H * 0.12f);
    dl->AddRectFilled(ImVec2(x0, y0), ImVec2(x1, y1), rgba(0, 10, 40, 120));
    dl->AddRectFilled(p0, p1, rgba(20, 150, 170, 235), 18 * s);
    dl->AddRect(p0, p1, rgba(255, 255, 255, 255), 18 * s, 0, 4 * s);
    ImFont* font = ImGui::GetFont();

    if (mPage == Page::ComingSoon) {
        const std::string t1 = mComingSoon + " is coming soon.";
        const char* t2 = "Online multi-Mario co-op is planned (Phase 8). Not available yet.";
        const float fs = 22 * s;
        ImVec2 ts = font->CalcTextSizeA(fs, 1e9f, 0, t1.c_str());
        dl->AddText(font, fs, ImVec2((p0.x + p1.x - ts.x) * 0.5f, p0.y + 40 * s), rgba(255, 255, 255, 255), t1.c_str());
        ts = font->CalcTextSizeA(14 * s, 1e9f, 0, t2);
        dl->AddText(font, 14 * s, ImVec2((p0.x + p1.x - ts.x) * 0.5f, p0.y + 80 * s), rgba(230, 250, 255, 255), t2);
        const ImButton ok{ImVec2((p0.x + p1.x) * 0.5f - 70 * s, p1.y - 60 * s), ImVec2((p0.x + p1.x) * 0.5f + 70 * s, p1.y - 28 * s)};
        drawButton(dl, ok, "OK", true, s, mAnimTicks);
        const bool hit = in.mouseValid && in.mouseClicked && in.mouseX >= ok.p0.x && in.mouseX <= ok.p1.x && in.mouseY >= ok.p0.y && in.mouseY <= ok.p1.y;
        if (in.confirm || in.back || hit) mPage = Page::Main;
        return action;
    }

    if (mPage == Page::Gameplay) {
        constexpr int kVisible = 8;
        const float rh = 28 * s, rg = 8 * s;
        const char* title = "Gameplay";
        const ImVec2 ts = font->CalcTextSizeA(22 * s, 1e9f, 0, title);
        dl->AddText(font, 22 * s, ImVec2((p0.x + p1.x - ts.x) * 0.5f, p0.y + 12 * s), rgba(255, 255, 255, 255), title);
        const std::vector<int> opts = gameplayRows();
        const int options = static_cast<int>(opts.size()), total = options + 1;
        mGameplaySel = std::min(mGameplaySel, total - 1);
        if (in.up) mGameplaySel = (mGameplaySel + total - 1) % total;
        if (in.down) mGameplaySel = (mGameplaySel + 1) % total;
        mGameplayTop = std::clamp(mGameplayTop, mGameplaySel - kVisible + 1, mGameplaySel);
        bool clicked = false;
        ImButton rows[kVisible];
        for (int i = 0; i < kVisible && mGameplayTop + i < total; i++) {
            const float y = p0.y + 46 * s + i * (rh + rg);
            rows[i] = {ImVec2(p0.x + 30 * s, y), ImVec2(p1.x - 30 * s, y + rh)};
            if (in.mouseValid && in.mouseX >= rows[i].p0.x && in.mouseX <= rows[i].p1.x && in.mouseY >= rows[i].p0.y && in.mouseY <= rows[i].p1.y) {
                mGameplaySel = mGameplayTop + i;
                clicked = in.mouseClicked;
            }
        }
        for (int i = 0; i < kVisible && mGameplayTop + i < total; i++)
            drawButton(dl, rows[i], gameplayLabel(settings, mGameplayTop + i < options ? opts[mGameplayTop + i] : -1).c_str(), mGameplayTop + i == mGameplaySel, s, mAnimTicks);
        if (in.back) {
            mPage = Page::Settings;
            return action;
        }
        if (mGameplaySel < options) {
            if (in.left) return stepQol(settings, opts[mGameplaySel], -1), MenuAction::SettingsChanged;
            if (in.right || in.confirm || clicked) return stepQol(settings, opts[mGameplaySel], 1), MenuAction::SettingsChanged;
        } else if (in.confirm || clicked) {
            mPage = Page::Settings;
        }
        return action;
    }

    // Settings page.
    std::string labels[kSettingsItems] = {
        std::string("Display: ") + windowModeName(settings.windowMode),
        std::string("Frame rate: ") + frameRateName(settings.frameRate),
        std::string("FPS counter: ") + (settings.showFps ? "On" : "Off"),
        gpuBackendLabel(settings.gpuBackend),
        aspectRatioLabel(settings.aspectRatio),
        resolutionLabel(settings.resolution),
        "Gameplay",
        "Back",
    };
    ImButton rows[kSettingsItems];
    const float rh = 28 * s, rg = 8 * s;
    for (int i = 0; i < kSettingsItems; i++) {
        const float y = p0.y + 46 * s + i * (rh + rg);
        rows[i] = {ImVec2(p0.x + 30 * s, y), ImVec2(p1.x - 30 * s, y + rh)};
    }
    const char* title = "Settings";
    const char* note = "Graphics API and 4:3 / wide changes apply the next time the game starts.  F11: display mode";
    const ImVec2 ns = font->CalcTextSizeA(12 * s, 1e9f, 0, note);
    dl->AddText(font, 12 * s, ImVec2((p0.x + p1.x - ns.x) * 0.5f, p1.y - 22 * s), rgba(220, 245, 255, 230), note);
    const ImVec2 ts = font->CalcTextSizeA(22 * s, 1e9f, 0, title);
    dl->AddText(font, 22 * s, ImVec2((p0.x + p1.x - ts.x) * 0.5f, p0.y + 12 * s), rgba(255, 255, 255, 255), title);
    if (in.up) mSettingsSel = (mSettingsSel + kSettingsItems - 1) % kSettingsItems;
    if (in.down) mSettingsSel = (mSettingsSel + 1) % kSettingsItems;
    bool clicked = false;
    if (in.mouseValid) {
        for (int i = 0; i < kSettingsItems; i++) {
            if (in.mouseX >= rows[i].p0.x && in.mouseX <= rows[i].p1.x && in.mouseY >= rows[i].p0.y && in.mouseY <= rows[i].p1.y) {
                mSettingsSel = i;
                clicked = in.mouseClicked;
            }
        }
    }
    for (int i = 0; i < kSettingsItems; i++) drawButton(dl, rows[i], labels[i].c_str(), i == mSettingsSel, s, mAnimTicks);
    drawStar(dl, ImVec2(rows[mSettingsSel].p0.x - 14 * s, (rows[mSettingsSel].p0.y + rows[mSettingsSel].p1.y) * 0.5f), 10 * s, mAnimTicks * 0.05f,
             rgba(255, 220, 40, 255));
    if (in.back) {
        mPage = Page::Main;
        return action;
    }
    if (in.confirm || clicked) {
        switch (mSettingsSel) {
        case 0:
            settings.windowMode = static_cast<WindowMode>((static_cast<int>(settings.windowMode) + 1) % 3);
            return MenuAction::WindowModeChanged;
        case 1: settings.frameRate = LauncherSettings::nextFrameRate(settings.frameRate); return MenuAction::SettingsChanged;
        case 2: settings.showFps = !settings.showFps; return MenuAction::SettingsChanged;
        case 3: settings.gpuBackend = nextGpuBackend(settings.gpuBackend); return MenuAction::SettingsChanged;
        case 4: settings.aspectRatio = nextAspectRatio(settings.aspectRatio); return MenuAction::SettingsChanged;
        case 5: settings.resolution = nextResolution(settings.resolution); return MenuAction::SettingsChanged;
        case 6: mPage = Page::Gameplay, mGameplaySel = mGameplayTop = 0; return action;
        default: mPage = Page::Main; return action;
        }
    }
    return action;
}

// ---------------------------------------------------------------- layout path

namespace {
constexpr float kMainScale = 0.47f, kSettingsScale = 0.28f, kControlsScale = 0.29f;
const float kMainPos[TitleMenu::kItems][2] = {{-196, -80}, {0, -80}, {196, -80}, {-98, -140}, {98, -140}};
// Rows inside the dialog window (552 x 388 around the centre): the title at the top (y 150), the
// explanation line at the bottom (kHelpY), rows between.
constexpr float kSettingsTop = 121, kSettingsStep = 23.4f;
constexpr float kRowsTop = 116, kControlsTop = 102, kRowsStep = 24.6f;
constexpr float kHelpY = -166, kHeaderY = 124;
constexpr float kRowWidth = 486;                        // a row's width on screen, layout units
constexpr float kRowGrow = 1.4f, kHelpGrow = 0.45f, kHeaderGrow = 0.42f;
constexpr int kControlRows = 10;                        // visible at once
// The Developer panel's row is hidden without the developer tools (its bind stays, so settings.ini keys are unchanged).
// So is the power-up bar's (the last action) in a build without the power-up switcher.
int controlActions() { return InputBinds::Count - (devTools() ? 0 : 1) - (kPowerUpSwitcher ? 0 : 1); }
int controlAction(int row) { return row + (!devTools() && row >= InputBinds::DebugOverlay ? 1 : 0); }
// Rows: every action, the right stick's job, rumble, the Wii Remote's two, Reset, Back.
int controlStick() { return controlActions(); }
int controlRumble() { return controlStick() + 1; }
int controlWii() { return controlStick() + 2; }         // a real Wii Remote: on or off
int controlWiiPointer() { return controlStick() + 3; }  // ... and what its pointer follows
int controlReset() { return controlStick() + 4; }
const char* wiiPointerName(int p) { return p == 1 ? "Sensor bar" : p == 2 ? "Gyroscope" : p == 3 ? "Off (mouse)" : "Auto"; }
int controlTotal() { return controlReset() + 2; }

std::u16string u16(const std::string& s) { return std::u16string(s.begin(), s.end()); }

// "Name: value" -> name, value (the settings labels are built that way).
std::pair<std::string, std::string> splitLabel(const std::string& s) {
    const std::size_t c = s.find(':');
    if (c == std::string::npos) return {s, {}};
    std::size_t v = c + 1;
    while (v < s.size() && s[v] == ' ') v++;
    return {s.substr(0, c), s.substr(v)};
}

const char* const kSettingsHelp[14] = {
    "Plays the game's opening logos and intro when Cosmic Co-op starts. Off goes straight to the title.",
    "Shows the Cosmic Co-op logo over the title screen.",
    "Opens this menu on the item you picked last time.",
    "Window, borderless full screen or exclusive full screen. The display mode hotkey (F11) also switches.",
    "Draws extra pictures between the game's own 60 a second for smoother motion: 120, 180, 240, or as many as your monitor shows, up to 240. Applies at the next start.",
    "Shows how many pictures a second reach the window, in the corner of the game.",
    "Auto picks Direct3D 12 or Vulkan. Pick one yourself if the other gives you trouble. Applies at the next start.",
    "Fill window shows more of the scene to fill the window's shape. A fixed ratio keeps that shape with bars.",
    "How sharply the game is drawn. Higher is sharper and asks more of the GPU; Native is the Wii's own.",
    "Optional conveniences: skips, faster text, volume, non-stop stars and more.",
    "Choose which keys and gamepad buttons do what.",
    "Turn your mods on or off and choose their order (folders in mods/, see MODDING.md).",
    "Go straight to any galaxy and mission, then pick a save file (for testing). It can skip story events.",
    "Back to the main menu.",
};
}  // namespace

bool TitleMenu::initLayouts(const std::filesystem::path& gameData, Canvas2D* canvas) {
    if (std::getenv("G2C_MENU_FALLBACK")) return false;  // tests: force the ImGui menu
    const std::filesystem::path files = gameData / "files";
    mFiles = files;
    if (!mRes.loadFonts(files / "LocalizeData" / "UsEnglish" / "LayoutData" / "Font.arc")) return false;
    mPauseArc = mRes.archive(files / "LayoutData" / "PauseMenu.arc");
    mInfoArc = mRes.archive(files / "LayoutData" / "SysInfoWindow.arc");
    if (!mPauseArc || !mInfoArc || !mRes.font("MessageFont26.brfnt")) return false;
    mMain.resize(kItems);
    mSettings.resize(settingsRows());
    mControls.resize(kControlRows);
    if (!mBack.inst.load(mPauseArc, "PauseMenu.brlyt")) return false;
    mBack.scale = 0.38f;
    if (!mPauseBtn.inst.load(mPauseArc, "PauseMenu.brlyt") || !mCharBtn.inst.load(mPauseArc, "PauseMenu.brlyt")) return false;
    mPauseBtn.scale = mCharBtn.scale = 0.38f;
    // The game's pointer layout, for its hand over our pause buttons (optional).
    mPointerArc = mRes.archive(files / "LayoutData" / "DPDPointer.arc");
    mHandOk = mPointerArc && mHand.load(mPointerArc, "DPDPointer.brlyt") && mHand.layout.find("HandPointer");
    // HandType frame 0: the pointing hand with the star (the pause menu's), moved by (8, -20) so its
    // fingertip is on the pointer, as the game draws it
    if (mHandOk) mHandOk = mHand.play("HandType", 0.0f);  // without that pose it would not match the game's hand: draw none
    for (int i = 0; i < kItems; i++) {
        Button& b = mMain[i];
        if (!b.inst.load(mPauseArc, "PauseMenu.brlyt") || !b.inst.layout.find("NBackUp")) return false;
        b.x = kMainPos[i][0], b.y = kMainPos[i][1], b.scale = kMainScale;
    }
    for (int i = 0; i < static_cast<int>(mSettings.size()); i++) {
        Button& b = mSettings[i];
        if (!b.inst.load(mPauseArc, "PauseMenu.brlyt")) return false;
        const int n = static_cast<int>(mSettings.size());
        const float step = kSettingsStep * std::min(1.0f, 9.0f / static_cast<float>(n));  // (past 9 rows, closer together)
        b.x = 0, b.y = kSettingsTop - 5.5f * kSettingsStep - (static_cast<float>(i) - (n - 1) * 0.5f) * step, b.scale = kSettingsScale;  // the rows centred
        makeRow(b, (kRowWidth / kSettingsScale / 2.53f - 35.2f) * 2);
    }
    for (int i = 0; i < kControlRows; i++) {
        Button& b = mControls[i];
        if (!b.inst.load(mPauseArc, "PauseMenu.brlyt")) return false;
        b.x = 0, b.y = kRowsTop - i * kRowsStep, b.scale = kControlsScale;
        makeRow(b, (kRowWidth / kControlsScale / 2.53f - 35.2f) * 2);
    }
    if (!mDialog.load(mInfoArc, "SysInfoWindow.brlyt") || !mOk.inst.load(mInfoArc, "SysInfoWindow.brlyt")) return false;
    lyt::Pane* left = mOk.inst.layout.find("LeftButton");
    if (!left || !mDialog.layout.find("WinInfoWindow") || !mDialog.layout.find("TxtConfirm")) return false;
    left->tx = 0, left->ty = 0;
    mOk.x = 0, mOk.y = -136, mOk.scale = 1;
    // The explanation line and the Controls page's column titles: copies of the dialog's message.
    // (textAlign 0: each line follows textPos, so wrapped lines are centred; the copies start empty,
    // not with the layout's sample message)
    if (lyt::Pane* help = mDialog.layout.clonePane("TxtConfirm", "TxtHelp"))
        help->tx = 0, help->ty = kHelpY, help->w = 512, help->h = 44, help->textPos = 4, help->textAlign = 0, help->text.clear();
    const float col = kRowWidth / 2;  // a Controls row's half width on screen
    const struct {
        const char* name;
        float x0, x1;
        int pos;
    } heads[3] = {{"TxtHeadA", -0.94f * col, -0.3f * col, 3}, {"TxtHeadK", 0.0f, 0.48f * col, 4}, {"TxtHeadP", 0.5f * col, 0.94f * col, 4}};
    for (const auto& h : heads)
        if (lyt::Pane* p = mDialog.layout.clonePane("TxtConfirm", h.name))
            p->tx = (h.x0 + h.x1) / 2, p->ty = kHeaderY, p->w = h.x1 - h.x0, p->h = 20, p->textPos = h.pos, p->textAlign = 0, p->text.clear();
    mLr = std::make_unique<lyt::Renderer>(canvas);
    return true;
}

// Stretches a pause menu button into a wide row: the centre pieces of its 3-slice pictures (frame,
// face, shadow, shine; 240 wide as authored) get `centre`, the end caps move out with them, and the
// label gets copies for a value and a second value (the Controls page's gamepad column). None of
// the button's animations touch these sizes or positions.
void TitleMenu::makeRow(Button& b, float centre) {
    lyt::Layout& l = b.inst.layout;
    for (const char* n : {"ShaCButton1", "PicCFrame1", "PicCButton1", "PicCShine1"})
        if (lyt::Pane* p = l.find(n)) p->w = centre;
    for (const char* n : {"ShaRButton1", "PicRFrame1", "PicRButton1", "PicRShine1"})
        if (lyt::Pane* p = l.find(n)) p->tx = centre / 2;
    for (const char* n : {"ShaLButton1", "PicLFrame1", "PicLButton1", "PicLShine1"})
        if (lyt::Pane* p = l.find(n)) p->tx = -centre / 2;
    // shadows first (each copy lands right after its source), so every shadow is drawn under every text
    l.clonePane("Sha1", "ShaP"), l.clonePane("Sha1", "ShaV");
    l.clonePane("Txt1", "TxtP"), l.clonePane("Txt1", "TxtV");
    // Values in blue: their own copy of the label's material with a blue ink, the darker of its two
    // colours (a glyph's colour is the blend of the two times the pane's vertex colours, so tinting
    // can't lighten the near-black ink). The copy's name keeps the label's material animations off it.
    if (lyt::Pane* txt = l.find("Txt1"); txt && txt->mat >= 0 && txt->mat < static_cast<int>(l.materials.size())) {
        lyt::Material blue = l.materials[txt->mat];
        blue.name = "TxtValue";
        lyt::Color& ink = blue.tev[0].r + blue.tev[0].g + blue.tev[0].b < blue.tev[1].r + blue.tev[1].g + blue.tev[1].b ? blue.tev[0] : blue.tev[1];
        ink = {0.06f, 0.26f, 0.66f, ink.a};
        l.materials.push_back(blue);
        for (const char* n : {"TxtV", "TxtP"})
            if (lyt::Pane* p = l.find(n)) p->mat = static_cast<int>(l.materials.size()) - 1;
    }
    // Button1 (the face, x1.1) sits in BackUp (x1.15) with the label; the caps add 32 x 1.1 x 1.1.
    b.body = centre * 1.1f;
    b.halfW = (centre * 0.55f + 38.7f) * 1.15f;
    b.halfH = 40;
}

// Lays out a row: a name alone is centred (a page or an action); with a value, the name sits on
// the left and the value on the right; with two values (Controls), they share the right part.
void TitleMenu::setRow(Button& b, const std::string& name, const std::string& value, const std::string& value2) {
    if (!mLr || b.body <= 0) return;
    std::string key = name;
    key += '\x1f', key += value, key += '\x1f', key += value2;
    if (b.rowKey == key) return;
    b.rowKey = key;
    const lyt::Resources pr = mRes.forArchive(mPauseArc);
    const float f = b.body, half = f / 2, m = f * 0.03f;
    auto place = [&](const char* txt, const char* sha, float x0, float x1, int pos, const std::string& s) {
        for (const char* n : {txt, sha}) {
            lyt::Pane* p = b.inst.layout.find(n);
            if (!p) continue;
            p->tx = (x0 + x1) / 2, p->w = x1 - x0, p->textPos = pos;
            b.inst.setText(*mLr, pr, n, u16(s), kRowGrow);
        }
    };
    constexpr int kLeft = 3, kCentre = 4, kRight = 5;
    if (value.empty() && value2.empty()) {
        place("Txt1", "Sha1", -half + m, half - m, kCentre, name);
        place("TxtV", "ShaV", 0, 1, kCentre, {});
        place("TxtP", "ShaP", 0, 1, kCentre, {});
    } else if (value2.empty()) {
        place("Txt1", "Sha1", -half + m, -half + m + f * 0.56f, kLeft, name);
        place("TxtV", "ShaV", half - m - f * 0.40f, half - m, kRight, value);
        place("TxtP", "ShaP", 0, 1, kCentre, {});
    } else {
        place("Txt1", "Sha1", -half + m, -f * 0.03f, kLeft, name);
        place("TxtV", "ShaV", 0, f * 0.24f, kCentre, value);
        place("TxtP", "ShaP", f * 0.25f, half - m, kCentre, value2);
    }
    b.label = u16(name);
}

// The scroll bar's track (layout units) beside a list page's rows; false when the list fits.
bool TitleMenu::scrollTrack(int total, float& x, float& yTop, float& yBottom) const {
    if (total <= kControlRows || static_cast<int>(mControls.size()) != kControlRows) return false;
    x = 257;  // between the rows (the selected one grows to about 241) and the window's edge (about 269)
    yTop = mControls.front().y + 11, yBottom = mControls.back().y - 11;
    return true;
}

void TitleMenu::scrollList(const MenuInput& in, float lx, float ly, int total, int& top, int& sel) {
    const int maxTop = std::max(0, total - kControlRows);
    if (in.wheel != 0) top = std::clamp(top - static_cast<int>(std::lround(in.wheel)), 0, maxTop);
    float x = 0, y0 = 0, y1 = 0;
    if (in.mouseValid && in.mouseClicked && scrollTrack(total, x, y0, y1) && std::fabs(lx - x) <= 12 && ly <= y0 + 6 && ly >= y1 - 6)
        top = std::clamp(static_cast<int>(std::lround((y0 - ly) / (y0 - y1) * maxTop)), 0, maxTop);
    sel = std::clamp(sel, top, top + kControlRows - 1);
}

// The explanation line: word-wrapped to the window, two lines at most (longer text shrinks).
void TitleMenu::setHelp(const std::string& text) {
    if (!mLr || text == mHelp) return;
    mHelp = text;
    lyt::Pane* p = mDialog.layout.find("TxtHelp");
    if (!p) return;
    const lyt::Resources ir = mRes.forArchive(mInfoArc);
    mDialog.setText(*mLr, ir, "TxtHelp", u"", kHelpGrow);  // sets the font size used below
    auto width = [&](const std::string& s) { return mLr->textWidth(mDialog.layout, ir, *p, u16(s)); };
    std::string out, line;
    std::size_t i = 0;
    while (i < text.size()) {
        std::size_t j = text.find(' ', i);
        if (j == std::string::npos) j = text.size();
        const std::string word = text.substr(i, j - i);
        const std::string tryLine = line.empty() ? word : line + " " + word;
        if (!line.empty() && width(tryLine) > p->w * 0.96f && std::count(out.begin(), out.end(), '\n') < 1) out += line + "\n", line = word;
        else line = tryLine;
        i = j + 1;
    }
    out += line;
    mDialog.setText(*mLr, ir, "TxtHelp", u16(out), kHelpGrow);
}

void TitleMenu::setHeader(bool show) {
    if (!mLr || show == mHeaderShown) return;
    mHeaderShown = show;
    const lyt::Resources ir = mRes.forArchive(mInfoArc);
    mDialog.setText(*mLr, ir, "TxtHeadA", show ? u"Action" : u"", kHeaderGrow);
    mDialog.setText(*mLr, ir, "TxtHeadK", show ? u"Keys / Mouse" : u"", kHeaderGrow);
    mDialog.setText(*mLr, ir, "TxtHeadP", show ? u"Gamepad" : u"", kHeaderGrow);
}

// What the selected (or hovered) row does, for the line at the bottom of the window.
void TitleMenu::updateHelp(const LauncherSettings& settings) {
    std::string h;
    switch (mPage) {
    case Page::Settings:
        h = mOverlay && settingsItem(mSettingsSel) == 12 ? "Debug Warp starts from the file select: use it from the main menu."
            : mOverlay && settingsItem(mSettingsSel) == 13 ? "Back to the pause menu."
                                              : kSettingsHelp[std::clamp(settingsItem(mSettingsSel), 0, 13)];
        break;
    case Page::Gameplay: {
        const std::vector<int> opts = gameplayRows();
        h = mGameplaySel < static_cast<int>(opts.size()) ? kQolHelp[opts[mGameplaySel]] : "Back to Settings.";
        break;
    }
    case Page::Characters:
        h = mCharacterSel >= static_cast<int>(mCharRows.size()) ? "Back to the pause menu."
            : (isCustomCharacter(mCharRows[mCharacterSel]) ? modCharacterHelp(mCharRows[mCharacterSel]) : std::string(kCharacterHelp[mCharRows[mCharacterSel]])) +
                  " Picking one restarts the stage.";
        break;
    case Page::Mods:
        h = mModSel < static_cast<int>(mModList.size())
                ? std::string(mModList[mModSel].character.empty() ? ""
                              : !mModList[mModSel].problem.empty() ? "Its character " + mModList[mModSel].character + " can't be used: " + mModList[mModSel].problem + ". "
                                                                   : "Adds the character " + mModList[mModSel].character + ". ") +
                      "Enter or a click turns it on or off; Left / Right moves it up or down (a lower mod wins over the ones above)."
            : mModList.empty() ? "No mods yet: put each mod in its own folder in the mods folder next to the game (see MODDING.md)."
                               : "Back to Settings.";
        if (mModsChanged) h += " Restart the game to apply.";
        break;
    case Page::Controls:
        if (mControlSel == controlWii()) {
            h = "A real Wii Remote and Nunchuk: pair the remote with this computer in Windows' Bluetooth settings (or use a DolphinBar in mode 4) and it is picked up by itself. Now: " +
                WiiRemote::statusText() + ". Enter or click to switch.";
        } else if (mControlSel == controlWiiPointer()) {
            h = "What a Wii Remote's pointer follows: a sensor bar, the gyroscope of a remote with MotionPlus (button 1 centres it), or Auto, which uses the sensor bar when it sees one. Off leaves aiming to the mouse.";
        } else if (mControlSel == controlRumble()) {
            h = "Rumble on gamepads (Switch, Xbox, PlayStation...) and on a Wii Remote. Enter or click to switch. Del: back to default.";
        } else if (mControlSel == controlStick()) {
            h = "What the gamepad's right stick does: moves the pointer, or turns and tilts the camera like the D-Pad. Enter or click to switch. Del: back to default.";
        } else if (mControlSel < controlActions()) {
            const bool mouse = InputBinds::isMouseAction(controlAction(mControlSel));
            h = mCapturing ? std::string(mouse ? "Press the new key, mouse button or gamepad button for \"" : "Press the new key or gamepad button for \"") +
                                 InputBinds::actionName(controlAction(mControlSel)) + "\". Esc cancels."
                           : std::string(InputBinds::actionHelp(controlAction(mControlSel))) + " Enter or click to change it. Del: back to default.";
        } else {
            h = mControlSel == controlReset() ? "Puts every control back to its default key and gamepad button." : "Back to Settings.";
        }
        break;
    case Page::Warp:
        h = mWarpSel < static_cast<int>(mWarps.size()) ? "Left / Right picks the mission; Enter or a click goes there, then pick a save file. It can skip story events."
                                                        : "Back to Settings.";
        break;
    default: break;
    }
    (void)settings;
    setHelp(h);
    setHeader(mPage == Page::Controls);
}

void TitleMenu::open(const LauncherSettings& settings) {
    mPage = Page::Main;
    mSel = settings.rememberMenu ? std::clamp(settings.lastMenuItem, 0, kItems - 1) : 0;
    mPending = -1;
    mDialogAlpha = 0;
    if (mLr) {
        for (Button& b : mMain) b.anim = Anim::Appear, b.frame = 0;
        labels(settings);
    }
}

void TitleMenu::labels(const LauncherSettings& settings) {
    if (!mLr) return;
    static const char* const kMain[kItems] = {"Play Solo", "Host Co-op", "Join Co-op", "Settings", "Exit"};
    const lyt::Resources pr = mRes.forArchive(mPauseArc);
    auto set = [&](Button& b, const std::string& text) {
        if (b.label == u16(text)) return;
        b.label = u16(text);
        const float grow = &b >= &mMain.front() && &b <= &mMain.back() ? 1.6f : 1.3f;  // labels read larger than the pause menu's
        b.inst.setText(*mLr, pr, "Txt1", b.label, grow);
        b.inst.setText(*mLr, pr, "Sha1", b.label, grow);
    };
    for (int i = 0; i < kItems; i++) set(mMain[i], kMain[i]);
    auto row = [&](int i, const std::string& label) {  // i: the item (kSettingsFirst on have a row)
        const auto [name, value] = splitLabel(label);
        for (int r = 0; r < static_cast<int>(mSettings.size()); r++)
            if (settingsItem(r) == i) setRow(mSettings[r], name, value);
    };
    row(3, std::string("Display: ") + windowModeName(settings.windowMode));
    row(4, std::string("Frame rate: ") + frameRateName(settings.frameRate));
    row(5, std::string("FPS counter: ") + (settings.showFps ? "On" : "Off"));
    row(6, gpuBackendLabel(settings.gpuBackend));
    row(7, aspectRatioLabel(settings.aspectRatio));
    row(8, resolutionLabel(settings.resolution));
    row(9, "Gameplay");
    row(10, "Controls");
    row(11, "Mods");
    if (devTools()) row(12, mOverlay ? "Debug Warp: main menu only" : "Debug Warp");
    row(13, "Back");
}

void TitleMenu::controlLabels(const LauncherSettings& settings) {
    if (!mLr) return;
    for (int i = 0; i < kControlRows; i++) {
        const int row = mControlTop + i;
        Button& b = mControls[i];
        if (row == controlReset()) setRow(b, "Reset to defaults");
        else if (row == controlReset() + 1) setRow(b, "Back");
        else if (row == controlStick()) setRow(b, "Right stick", settings.rightStickCamera ? "Camera" : "Pointer");
        else if (row == controlRumble()) setRow(b, "Rumble", settings.rumble ? "On" : "Off");
        else if (row == controlWii()) setRow(b, "Wii Remote", settings.wiimote ? "On" : "Off");
        else if (row == controlWiiPointer()) setRow(b, "Wii Remote pointer", wiiPointerName(settings.wiimotePointer));
        else if (mCapturing && row == mControlSel) setRow(b, InputBinds::actionName(controlAction(row)), "Press a key", "or a button");
        else {
            const int a = controlAction(row);
            // the key, and after it the mouse buttons that press the action too
            std::string keys = settings.binds.key[a] != SDL_SCANCODE_UNKNOWN ? InputBinds::keyName(settings.binds.key[a]) : "";
            for (int m = 0; m < InputBinds::kMouseButtons; m++)
                if (settings.binds.mouse[m] == a) keys += (keys.empty() ? "" : ", ") + std::string(InputBinds::mouseName(m));
            setRow(b, InputBinds::actionName(a), keys.empty() ? "None" : keys, InputBinds::padName(settings.binds.pad[a]));
        }
    }
}

MenuAction TitleMenu::updateControls(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames) {
    MenuAction action = MenuAction::None;
    if (mCapturing) {
        if (in.rawKey == SDL_SCANCODE_ESCAPE) {
            mCapturing = false;
        } else if (in.rawKey) {
            settings.binds.setKey(controlAction(mControlSel), in.rawKey);
            mCapturing = false;
            action = MenuAction::SettingsChanged;
        } else if (in.rawPad != InputBinds::kNoPad) {
            settings.binds.setPad(controlAction(mControlSel), in.rawPad);
            mCapturing = false;
            action = MenuAction::SettingsChanged;
        } else if (in.rawMouse >= 0 && in.rawMouse < InputBinds::kMouseButtons && InputBinds::isMouseAction(controlAction(mControlSel))) {
            settings.binds.setMouse(controlAction(mControlSel), in.rawMouse);
            mCapturing = false;
            action = MenuAction::SettingsChanged;
        }
    } else {
        int next = mControlSel;
        if (in.down) next = (next + 1) % controlTotal();
        if (in.up) next = (next + controlTotal() - 1) % controlTotal();
        bool clicked = false;
        if (in.mouseValid) {
            for (int i = 0; i < kControlRows; i++) {
                if (hit(mControls[i], lx, ly)) {
                    if (in.mouseMoved) next = mControlTop + i;
                    if (in.mouseClicked) next = mControlTop + i, clicked = true;
                }
            }
        }
        mControlSel = next;
        mControlTop = std::clamp(mControlTop, mControlSel - kControlRows + 1, mControlSel);
        scrollList(in, lx, ly, controlTotal(), mControlTop, mControlSel);
        // Del, Backspace or the gamepad's Y puts the selected binding back to its default (Backspace is also "back": this wins).
        if (mControlSel < controlReset() && (in.rawKey == SDL_SCANCODE_DELETE || in.rawKey == SDL_SCANCODE_BACKSPACE || in.rawPad == SDL_GAMEPAD_BUTTON_NORTH)) {
            if (mControlSel < controlActions()) settings.binds.resetAction(controlAction(mControlSel));
            else if (mControlSel == controlStick()) settings.rightStickCamera = false;
            else if (mControlSel == controlRumble()) settings.rumble = true;
            else if (mControlSel == controlWii()) settings.wiimote = true;
            else settings.wiimotePointer = 0;
            controlLabels(settings);
            for (int i = 0; i < kControlRows; i++) stepButton(mControls[i], mControlTop + i == mControlSel, frames);
            return MenuAction::SettingsChanged;
        }
        if (in.back) {
            startPage(Page::Settings, settings);
            return action;
        }
        if (in.confirm || clicked) {
            if (mControlSel < controlActions()) {
                mCapturing = true;
            } else if (mControlSel == controlStick()) {
                settings.rightStickCamera = !settings.rightStickCamera;
                action = MenuAction::SettingsChanged;
            } else if (mControlSel == controlRumble()) {
                settings.rumble = !settings.rumble;
                action = MenuAction::SettingsChanged;
            } else if (mControlSel == controlWii()) {
                settings.wiimote = !settings.wiimote;
                action = MenuAction::SettingsChanged;
            } else if (mControlSel == controlWiiPointer()) {
                settings.wiimotePointer = (settings.wiimotePointer + 1) % 4;
                action = MenuAction::SettingsChanged;
            } else if (mControlSel == controlReset()) {
                settings.binds.reset();
                settings.rightStickCamera = false;
                action = MenuAction::SettingsChanged;
            } else {
                startPage(Page::Settings, settings);
                return action;
            }
        }
    }
    controlLabels(settings);
    for (int i = 0; i < kControlRows; i++) stepButton(mControls[i], mControlTop + i == mControlSel, frames);
    return action;
}

// Every galaxy on the disc, with its mission count from the first field of ScenarioData.bcsv.
// The scenario numbers of a galaxy's "Normal" missions. Green and Hidden Star entries are collected
// inside other missions and have no start of their own: the game crashes if asked to begin one.
static std::vector<int> playableMissions(const std::uint8_t* b, std::size_t size) {
    constexpr std::uint32_t kScenarioNo = 3976770961u, kPowerStarType = 3473135793u;  // BCSV column name hashes
    std::vector<int> out;
    if (size < 16) return out;
    const std::size_t rows = rdBe32(b), fields = rdBe32(b + 4), data = rdBe32(b + 8), rowSize = rdBe32(b + 12);
    if (16 + fields * 12 > size || data + rows * rowSize > size) return out;
    std::size_t noOff = size, typeOff = size;
    std::uint32_t noMask = 0;
    int noShift = 0;
    for (std::size_t i = 0; i < fields; i++) {
        const std::uint8_t* f = b + 16 + i * 12;
        const std::size_t off = (static_cast<std::size_t>(f[8]) << 8) | f[9];
        if (rdBe32(f) == kScenarioNo) noOff = off, noMask = rdBe32(f + 4), noShift = f[10];
        if (rdBe32(f) == kPowerStarType) typeOff = off;
    }
    if (noOff + 4 > rowSize || typeOff + 4 > rowSize) return out;
    const std::size_t strings = data + rows * rowSize;
    for (std::size_t r = 0; r < rows; r++) {
        const std::uint8_t* row = b + data + r * rowSize;
        const std::size_t name = strings + rdBe32(row + typeOff);
        static const std::string kNormal = "Normal";
        if (name + kNormal.size() < size && std::memcmp(b + name, kNormal.c_str(), kNormal.size() + 1) == 0)
            out.push_back(static_cast<int>((rdBe32(row + noOff) & noMask) >> noShift));
    }
    std::sort(out.begin(), out.end());
    return out;
}

void TitleMenu::scanWarps() {
    if (!mWarps.empty()) return;
    namespace fs = std::filesystem;
    std::error_code ec;
    for (const fs::directory_entry& e : fs::directory_iterator(mFiles / "StageData", ec)) {
        const std::string stage = e.path().filename().string();
        static const std::string kSuffix = "Galaxy";
        if (!e.is_directory() || stage.size() <= kSuffix.size() || stage.compare(stage.size() - kSuffix.size(), kSuffix.size(), kSuffix) != 0) continue;
        WarpEntry w;
        w.stage = stage;
        for (std::size_t i = 0; i + kSuffix.size() < stage.size(); i++) {
            if (i > 0 && std::isupper(static_cast<unsigned char>(stage[i])) && std::islower(static_cast<unsigned char>(stage[i - 1]))) w.name += ' ';
            w.name += stage[i];
        }
        DiscArchive arc;
        if (arc.load(e.path() / (stage + "Scenario.arc"))) {
            std::size_t size = 0;
            const std::uint8_t* p = arc.find("ScenarioData.bcsv", &size);
            if (!p) p = arc.find("scenariodata.bcsv", &size);
            if (p) w.missions = playableMissions(p, size);
        }
        if (w.missions.empty()) w.missions.push_back(1);
        mWarps.push_back(std::move(w));
    }
    std::sort(mWarps.begin(), mWarps.end(), [](const WarpEntry& a, const WarpEntry& b) { return a.name < b.name; });
}

void TitleMenu::warpLabels() {
    if (!mLr) return;
    for (int i = 0; i < kControlRows; i++) {
        const int row = mWarpTop + i;
        Button& b = mControls[i];
        if (row >= static_cast<int>(mWarps.size())) {
            setRow(b, "Back");
            continue;
        }
        const WarpEntry& w = mWarps[row];
        const std::string n = std::to_string(w.missions.size());
        setRow(b, w.name, row == mWarpSel ? "< Mission " + std::to_string(mWarpPick) + " of " + n + " >" : n + (w.missions.size() == 1 ? " mission" : " missions"));
    }
}

MenuAction TitleMenu::updateWarp(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames) {
    const int total = static_cast<int>(mWarps.size()) + 1;  // every galaxy, Back
    int next = mWarpSel;
    if (in.down) next = (next + 1) % total;
    if (in.up) next = (next + total - 1) % total;
    bool clicked = false;
    if (in.mouseValid) {
        for (int i = 0; i < kControlRows; i++) {
            if (mWarpTop + i < total && hit(mControls[i], lx, ly)) {
                if (in.mouseMoved) next = mWarpTop + i;
                if (in.mouseClicked) next = mWarpTop + i, clicked = true;
            }
        }
    }
    if (next != mWarpSel) mWarpPick = 1;
    mWarpSel = next;
    mWarpTop = std::clamp(mWarpTop, mWarpSel - kControlRows + 1, mWarpSel);
    if (const int before = mWarpSel; scrollList(in, lx, ly, total, mWarpTop, mWarpSel), mWarpSel != before) mWarpPick = 1;
    const bool onGalaxy = mWarpSel < static_cast<int>(mWarps.size());
    if (onGalaxy) {
        const int missions = static_cast<int>(mWarps[mWarpSel].missions.size());
        if (in.right) mWarpPick = mWarpPick % missions + 1;
        if (in.left) mWarpPick = (mWarpPick + missions - 2) % missions + 1;
    }
    if (in.back) {
        startPage(Page::Settings, settings);
        return MenuAction::None;
    }
    if (in.confirm || clicked) {
        if (!onGalaxy) {
            startPage(Page::Settings, settings);
            return MenuAction::None;
        }
        mWarpStage = mWarps[mWarpSel].stage;
        mWarpMission = mWarps[mWarpSel].missions[mWarpPick - 1];
        startPage(Page::Main, settings);
        return MenuAction::Warp;
    }
    warpLabels();
    for (int i = 0; i < kControlRows; i++) stepButton(mControls[i], mWarpTop + i == mWarpSel, frames);
    return MenuAction::None;
}

// In a co-op session the solo-only power-up switcher has no row; joined, neither have the options the
// host decides for everyone (Odyssey mode, comets, cutscenes...: the host's choice applies).
std::vector<int> TitleMenu::gameplayRows() const {
    const bool session = inSession && inSession();
    std::vector<int> rows;
    for (int q : kQolShown)
        if (!(session && q == static_cast<int>(Qol::PowerUps)) && !(hostQol && hostQol(q) >= 0)) rows.push_back(q);
    return rows;
}

void TitleMenu::gameplayLabels(const LauncherSettings& settings) {
    if (!mLr) return;
    const std::vector<int> opts = gameplayRows();
    const int options = static_cast<int>(opts.size());
    for (int i = 0; i < kControlRows; i++) {
        const int row = mGameplayTop + i;
        Button& b = mControls[i];
        if (row > options) setRow(b, "");
        else if (row == options) setRow(b, "Back");
        else setRow(b, kQolTable[opts[row]].label, kQolTable[opts[row]].names[settings.qol[opts[row]]]);
    }
}

// Settings > Gameplay: up/down pick an option, left/right (or a click / confirm) change it.
MenuAction TitleMenu::updateGameplay(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames) {
    MenuAction action = MenuAction::None;
    const std::vector<int> opts = gameplayRows();
    const int options = static_cast<int>(opts.size()), total = options + 1;
    int next = std::min(mGameplaySel, total - 1);
    if (in.down) next = (next + 1) % total;
    if (in.up) next = (next + total - 1) % total;
    bool clicked = false;
    if (in.mouseValid) {
        for (int i = 0; i < kControlRows; i++) {
            if (mGameplayTop + i < total && hit(mControls[i], lx, ly)) {
                if (in.mouseMoved) next = mGameplayTop + i;
                if (in.mouseClicked) next = mGameplayTop + i, clicked = true;
            }
        }
    }
    mGameplaySel = next;
    mGameplayTop = std::clamp(mGameplayTop, mGameplaySel - kControlRows + 1, mGameplaySel);
    scrollList(in, lx, ly, total, mGameplayTop, mGameplaySel);
    if (in.back) {
        startPage(Page::Settings, settings);
        return action;
    }
    if (mGameplaySel < options) {
        if (in.left) stepQol(settings, opts[mGameplaySel], -1), action = MenuAction::SettingsChanged;
        else if (in.right || in.confirm || clicked) stepQol(settings, opts[mGameplaySel], 1), action = MenuAction::SettingsChanged;
    } else if (in.confirm || clicked) {
        startPage(Page::Settings, settings);
        return action;
    }
    gameplayLabels(settings);
    for (int i = 0; i < kControlRows; i++) stepButton(mControls[i], mGameplayTop + i == mGameplaySel, frames);
    return action;
}


// The characters offered: every one whose model is there (Wario's and Waluigi's come from the
// player's mods folder), in table order.
void TitleMenu::listCharacters() {
    mCharRows.clear();
    std::error_code ec;
    for (int c = 0; c < kCharacterCount; c++) {
        const CharacterInfo& ch = characterInfo(c);
        bool there = isCustomCharacter(c) ? ch.costume != nullptr : !ch.costume || !ch.fromMods;  // (a mod character: filled by a mod)
        if (!there && !isCustomCharacter(c)) {
            const std::string arc = std::string(ch.costume) + ".arc";
            there = std::filesystem::is_regular_file(mMods / "ObjectData" / arc, ec) || std::filesystem::is_regular_file(mFiles / "ObjectData" / arc, ec);
        }
        if (there) mCharRows.push_back(c);
    }
}

// The setting a character's row changes with left / right (its colour), or -1.
static int characterVariant(int c) {
    if (c == static_cast<int>(Character::Toad)) return static_cast<int>(Qol::ToadColor);
    if (c == static_cast<int>(Character::Yoshi)) return static_cast<int>(Qol::YoshiColor);
    return -1;
}

void TitleMenu::characterLabels(const LauncherSettings& settings) {
    if (!mLr) return;
    const QolInfo& q = qolInfo(Qol::Character);
    const int current = settings.qol[static_cast<int>(Qol::Character)];
    const int total = static_cast<int>(mCharRows.size()) + 1;
    for (int i = 0; i < kControlRows; i++) {
        Button& b = mControls[i];
        const int row = mCharacterTop + i;
        if (row >= total) setRow(b, "");
        else if (row == total - 1) setRow(b, "Back");
        else {
            const int c = mCharRows[row], v = characterVariant(c);
            std::string value = v >= 0 ? std::string("< ") + kQolTable[v].names[settings.qol[v]] + " >" : "";
            if (c == current) value += value.empty() ? "Playing" : "  Playing";
            setRow(b, characterInfo(c).name, value);
        }
    }
}

// The character list: up/down pick, A / Enter / a click plays as that character (the pause menu
// then asks "Play as ...?"), left / right change a character's colour, B / Esc or Back return to
// the pause menu.
MenuAction TitleMenu::updateCharacters(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames) {
    const int total = static_cast<int>(mCharRows.size()) + 1;
    int next = mCharacterSel;
    if (in.down) next = (next + 1) % total;
    if (in.up) next = (next + total - 1) % total;
    bool clicked = false;
    if (in.mouseValid) {
        for (int i = 0; i < kControlRows && mCharacterTop + i < total; i++) {
            if (hit(mControls[i], lx, ly)) {
                if (in.mouseMoved) next = mCharacterTop + i;
                if (in.mouseClicked) next = mCharacterTop + i, clicked = true;
            }
        }
    }
    mCharacterSel = next;
    mCharacterTop = std::clamp(mCharacterTop, mCharacterSel - kControlRows + 1, mCharacterSel);
    scrollList(in, lx, ly, total, mCharacterTop, mCharacterSel);
    const bool onBack = mCharacterSel == total - 1;
    const int v = onBack ? -1 : characterVariant(mCharRows[mCharacterSel]);
    MenuAction action = MenuAction::None;
    if (v >= 0 && (in.left || in.right)) {
        const int n = kQolTable[v].count;
        settings.qol[v] = (settings.qol[v] + (in.right ? 1 : n - 1)) % n;
        action = MenuAction::SettingsChanged;
    } else if (in.back || ((in.confirm || clicked) && onBack)) {
        startPage(Page::Main, settings);  // the overlay closes
        return MenuAction::None;
    } else if (in.confirm || clicked) {
        mPickedCharacter = mCharRows[mCharacterSel];
        startPage(Page::Main, settings);
        return MenuAction::CharacterPicked;
    }
    characterLabels(settings);
    for (int i = 0; i < kControlRows; i++) stepButton(mControls[i], mCharacterTop + i == mCharacterSel, frames);
    return action;
}

// Settings > Mods: a row per mod folder, On / Off, in load order, then Back.
void TitleMenu::modLabels() {
    if (!mLr) return;
    const int total = static_cast<int>(mModList.size()) + 1;
    for (int i = 0; i < kControlRows; i++) {
        const int row = mModTop + i;
        if (row >= total) setRow(mControls[i], "");
        else if (row == total - 1) setRow(mControls[i], "Back");
        else setRow(mControls[i], mModList[row].name, mModList[row].on ? "On" : "Off");
    }
}

// Up / down pick, Enter or a click turns the mod on or off, left / right move it up or down the order,
// B / Esc or Back return to Settings. The order and the mods turned off go into settings.ini.
MenuAction TitleMenu::updateMods(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames) {
    const int total = static_cast<int>(mModList.size()) + 1;
    int next = mModSel;
    if (in.down) next = (next + 1) % total;
    if (in.up) next = (next + total - 1) % total;
    bool clicked = false;
    if (in.mouseValid) {
        for (int i = 0; i < kControlRows && mModTop + i < total; i++) {
            if (hit(mControls[i], lx, ly)) {
                if (in.mouseMoved) next = mModTop + i;
                if (in.mouseClicked) next = mModTop + i, clicked = true;
            }
        }
    }
    mModSel = next;
    mModTop = std::clamp(mModTop, mModSel - kControlRows + 1, mModSel);
    scrollList(in, lx, ly, total, mModTop, mModSel);
    const bool onBack = mModSel == total - 1;
    bool changed = false;
    if (in.back || ((in.confirm || clicked) && onBack)) {
        startPage(Page::Settings, settings);
        return MenuAction::None;
    } else if (in.confirm || clicked) {
        mModList[mModSel].on = !mModList[mModSel].on;
        changed = true;
    } else if (!onBack && (in.left || in.right)) {
        const int to = mModSel + (in.right ? 1 : -1);
        if (to >= 0 && to < total - 1) {
            std::swap(mModList[mModSel], mModList[to]);
            mModSel = to;
            mModTop = std::clamp(mModTop, mModSel - kControlRows + 1, mModSel);
            changed = true;
        }
    }
    MenuAction action = MenuAction::None;
    if (changed) {
        settings.modsOrder.clear(), settings.modsOff.clear();
        for (const ModFolder& m : mModList) {
            settings.modsOrder += (settings.modsOrder.empty() ? "" : "|") + m.name;
            if (!m.on) settings.modsOff += (settings.modsOff.empty() ? "" : "|") + m.name;
        }
        mModsChanged = true;
        action = MenuAction::SettingsChanged;
    }
    modLabels();
    for (int i = 0; i < kControlRows; i++) stepButton(mControls[i], mModTop + i == mModSel, frames);
    return action;
}

void TitleMenu::openCharacters(const LauncherSettings& settings) {
    if (!mLr) return;
    mOverlay = true;
    mPending = -1;
    mDialogAlpha = 0;
    startPage(Page::Characters, settings);
}

void TitleMenu::startPage(Page p, const LauncherSettings& settings) {
    mPage = p;
    const lyt::Resources ir = mRes.forArchive(mInfoArc);
    lyt::Pane* msg = mDialog.layout.find("TxtConfirm");
    // the shared rows start lower on Controls, under its column titles
    if (static_cast<int>(mControls.size()) == kControlRows)
        for (int i = 0; i < kControlRows; i++) mControls[i].y = (p == Page::Controls ? kControlsTop : kRowsTop) - i * kRowsStep;
    if (p == Page::Settings) {
        mSettingsSel = 0;
        for (Button& b : mSettings) b.anim = Anim::Appear, b.frame = 0;
        labels(settings);
        msg->ty = 150, msg->h = 50;
        mDialog.setText(*mLr, ir, "TxtConfirm", u"Settings");
    } else if (p == Page::Controls) {
        mControlSel = mControlTop = 0;
        mCapturing = false;
        for (Button& b : mControls) b.anim = Anim::Appear, b.frame = 0;
        controlLabels(settings);
        msg->ty = 150, msg->h = 50;
        mDialog.setText(*mLr, ir, "TxtConfirm", u"Controls");
    } else if (p == Page::Gameplay) {
        mGameplaySel = mGameplayTop = 0;
        for (Button& b : mControls) b.anim = Anim::Appear, b.frame = 0;
        gameplayLabels(settings);
        msg->ty = 150, msg->h = 50;
        mDialog.setText(*mLr, ir, "TxtConfirm", u"Gameplay");
    } else if (p == Page::Characters) {
        listCharacters();
        mCharacterSel = mCharacterTop = 0;
        for (int r = 0; r < static_cast<int>(mCharRows.size()); r++)
            if (mCharRows[r] == settings.qol[static_cast<int>(Qol::Character)]) mCharacterSel = r;
        mCharacterTop = std::max(0, mCharacterSel - kControlRows + 1);
        for (Button& b : mControls) b.anim = Anim::Appear, b.frame = 0;
        characterLabels(settings);
        msg->ty = 150, msg->h = 50;
        mDialog.setText(*mLr, ir, "TxtConfirm", u"Character");
    } else if (p == Page::Mods) {
        mModList = listMods(mMods, mFiles, settings.modsOrder, settings.modsOff);
        mModSel = mModTop = 0;
        for (Button& b : mControls) b.anim = Anim::Appear, b.frame = 0;
        modLabels();
        msg->ty = 150, msg->h = 50;
        mDialog.setText(*mLr, ir, "TxtConfirm", u"Mods");
    } else if (p == Page::Warp) {
        scanWarps();
        mWarpSel = mWarpTop = 0;
        mWarpPick = 1;
        for (Button& b : mControls) b.anim = Anim::Appear, b.frame = 0;
        warpLabels();
        msg->ty = 150, msg->h = 50;
        mDialog.setText(*mLr, ir, "TxtConfirm", u"Debug Warp: then pick a save file");
    } else if (p == Page::ComingSoon) {
        msg->ty = 38, msg->h = 258;
        mDialog.setText(*mLr, ir, "TxtConfirm",
                        u16(mComingSoon + " is coming soon!\n\nOnline multi-Mario co-op is planned\nfor a later version of Cosmic Co-op."));
        mOk.anim = Anim::Appear, mOk.frame = 0;
        mOk.inst.setText(*mLr, ir, "TxtLeft", u"OK");
        mOk.inst.setText(*mLr, ir, "ShaLeft", u"OK");
    } else {
        for (Button& b : mMain) b.anim = Anim::Appear, b.frame = 0;
    }
    updateHelp(settings);
}

void TitleMenu::stepButton(Button& b, bool selected, float frames) {
    auto len = [&](const char* name) {
        const lyt::Animation* a = b.inst.anim(name);
        return a ? static_cast<float>(a->frames) : 0.0f;
    };
    // The game's animations grey an unselected label, but a button that has only appeared keeps the
    // layout's dark colour. Every label stays dark here so the buttons match; the glow marks the selection.
    lyt::Material* label = b.inst.layout.material("Txt1");
    if (label && !b.labelSaved) b.labelTev[0] = label->tev[0], b.labelTev[1] = label->tev[1], b.labelSaved = true;
    const bool deciding = b.anim == Anim::Decide;
    b.frame += frames;
    switch (b.anim) {
    case Anim::Appear:
        b.inst.play("ButtonAppear", b.frame);
        if (b.frame >= len("ButtonAppear")) b.anim = selected ? Anim::SelectIn : Anim::Idle, b.frame = 0;
        break;
    case Anim::Decide:
        b.inst.play("ButtonDecide", b.frame);
        break;
    case Anim::SelectIn:  // the selected look is the end of SelectIn, held
        b.inst.play("ButtonSelectIn", b.frame);
        if (!selected) b.anim = Anim::SelectOut, b.frame = 0;
        break;
    case Anim::Wait:  // "ButtonWait" is the game's idle (unselected) state
        b.inst.play("ButtonWait", b.frame);
        if (selected) b.anim = Anim::SelectIn, b.frame = 0;
        break;
    case Anim::SelectOut:
        b.inst.play("ButtonSelectOut", b.frame);
        if (selected) b.anim = Anim::SelectIn, b.frame = 0;
        else if (b.frame >= len("ButtonSelectOut")) b.anim = Anim::Idle, b.frame = 0;
        break;
    case Anim::Idle:
        if (selected) b.anim = Anim::SelectIn, b.frame = 0;
        break;
    }
    if (label && !deciding) label->tev[0] = b.labelTev[0], label->tev[1] = b.labelTev[1];
    // a row's value shadows follow the label shadow's fade (pane animations only reach "Sha1")
    if (b.body > 0) {
        if (const lyt::Pane* sha = b.inst.layout.find("Sha1"))
            for (const char* n : {"ShaV", "ShaP"})
                if (lyt::Pane* p = b.inst.layout.find(n)) p->alpha = sha->alpha;
    }
}

bool TitleMenu::hit(const Button& b, float lx, float ly) const {
    const bool ok = &b == &mOk;
    const float hw = (ok ? 111.0f : b.halfW) * b.scale, hh = (ok ? 37.0f : b.halfH) * b.scale;
    return std::fabs(lx - b.x) <= hw && std::fabs(ly - b.y) <= hh;
}

MenuAction TitleMenu::activate(int index, LauncherSettings& settings) {
    if (mPage == Page::Main) {
        if (index != kItems - 1) settings.lastMenuItem = index;  // never reopen on "Exit"
        switch (index) {
        case 0: return MenuAction::PlaySolo;
        case 1: case 2: mCoopTab = index - 1; return MenuAction::OnlineCoop;
        case 3: startPage(Page::Settings, settings); break;
        default: return MenuAction::Exit;
        }
        return MenuAction::SettingsChanged;  // remember the item
    }
    if (mPage == Page::Settings) {
        MenuAction a = MenuAction::SettingsChanged;
        switch (settingsItem(index)) {  // index: the row
        case 3:
            settings.windowMode = static_cast<WindowMode>((static_cast<int>(settings.windowMode) + 1) % 3);
            a = MenuAction::WindowModeChanged;
            break;
        case 4: settings.frameRate = LauncherSettings::nextFrameRate(settings.frameRate); break;
        case 5: settings.showFps = !settings.showFps; break;
        case 6: settings.gpuBackend = nextGpuBackend(settings.gpuBackend); break;
        case 7: settings.aspectRatio = nextAspectRatio(settings.aspectRatio); break;
        case 8: settings.resolution = nextResolution(settings.resolution); break;
        case 9: startPage(Page::Gameplay, settings); return MenuAction::None;
        case 10: startPage(Page::Controls, settings); return MenuAction::None;
        case 11: startPage(Page::Mods, settings); return MenuAction::None;
        case 12:
            if (!mOverlay) startPage(Page::Warp, settings);  // a warp starts from the file select
            return MenuAction::None;
        default: startPage(Page::Main, settings); return MenuAction::None;
        }
        labels(settings);
        return a;
    }
    startPage(Page::Main, settings);  // "coming soon" OK
    return MenuAction::None;
}

MenuAction TitleMenu::update(const MenuInput& in, LauncherSettings& settings, const SDL_FRect& view, float dt) {
    if (!mLr) return MenuAction::None;
    if (mOverlay && mPage == Page::Main) {  // its pages went back past Settings: back to the pause menu
        mOverlay = false;
        return MenuAction::None;
    }
    mView = {view.x + view.w * 0.5f, view.y + view.h * 0.5f, view.h / 456.0f};
    const float frames = std::clamp(dt * 60.0f, 0.0f, 4.0f);
    const float lx = (in.mouseX - mView.cx) / mView.scale, ly = (mView.cy - in.mouseY) / mView.scale;
    MenuAction action = MenuAction::None;

    // the dialog fades in over the title for the settings / coming-soon pages
    const float target = mPage == Page::Main ? 0.0f : 1.0f;
    mDialogAlpha += std::clamp(target - mDialogAlpha, -frames / 8.0f, frames / 8.0f);

    if (mPending >= 0) {  // a decided button finishes its animation, then acts
        mPendingT += frames;
        std::vector<Button>& set = mPage == Page::Main ? mMain : mSettings;
        if (mPage == Page::ComingSoon) stepButton(mOk, true, frames);
        else
            for (int i = 0; i < static_cast<int>(set.size()); i++) stepButton(set[i], i == mPending, frames);
        const float need = mPage == Page::Settings ? 6.0f : 15.0f;
        if (mPendingT >= need) {
            const int idx = mPending;
            mPending = -1;
            if (mPage == Page::Settings && idx >= 0 && idx < static_cast<int>(mSettings.size())) mSettings[idx].anim = Anim::SelectIn, mSettings[idx].frame = 99;
            action = activate(idx, settings);
        }
        return action;
    }

    auto decide = [&](Button& b, int idx) {
        b.anim = Anim::Decide, b.frame = 0;
        mPending = idx, mPendingT = 0;
    };
    if (mPage == Page::Main) {
        int next = mSel;
        if (in.right) next = (mSel + 1) % kItems;
        if (in.left) next = (mSel + kItems - 1) % kItems;
        if (in.down) next = mSel < 3 ? (mSel == 2 ? 4 : 3) : mSel;
        if (in.up) next = mSel >= 3 ? (mSel == 3 ? 0 : 2) : mSel;
        bool clicked = false;
        if (in.mouseValid) {
            for (int i = 0; i < kItems; i++) {
                if (hit(mMain[i], lx, ly)) {
                    if (in.mouseMoved) next = i;
                    if (in.mouseClicked) next = i, clicked = true;
                }
            }
        }
        mSel = next;
        for (int i = 0; i < kItems; i++) stepButton(mMain[i], i == mSel, frames);
        if (in.confirm || clicked) decide(mMain[mSel], mSel);
    } else if (mPage == Page::Settings) {
        const int n = static_cast<int>(mSettings.size());
        if (in.down) mSettingsSel = (mSettingsSel + 1) % n;
        if (in.up) mSettingsSel = (mSettingsSel + n - 1) % n;
        bool clicked = false;
        if (in.mouseValid) {
            for (int i = 0; i < n; i++) {
                if (hit(mSettings[i], lx, ly)) {
                    if (in.mouseMoved) mSettingsSel = i;
                    if (in.mouseClicked) mSettingsSel = i, clicked = true;
                }
            }
        }
        for (int i = 0; i < n; i++) stepButton(mSettings[i], i == mSettingsSel, frames);
        if (in.back) startPage(Page::Main, settings);
        else if (in.confirm || clicked) decide(mSettings[mSettingsSel], mSettingsSel);
    } else if (mPage == Page::Controls) {
        action = updateControls(in, settings, lx, ly, frames);
    } else if (mPage == Page::Warp) {
        action = updateWarp(in, settings, lx, ly, frames);
    } else if (mPage == Page::Gameplay) {
        action = updateGameplay(in, settings, lx, ly, frames);
    } else if (mPage == Page::Characters) {
        action = updateCharacters(in, settings, lx, ly, frames);
    } else if (mPage == Page::Mods) {
        action = updateMods(in, settings, lx, ly, frames);
    } else {
        stepButton(mOk, true, frames);
        const bool clicked = in.mouseValid && in.mouseClicked && hit(mOk, lx, ly);
        if (in.back) startPage(Page::Main, settings);
        else if (in.confirm || clicked) decide(mOk, 0);
    }
    updateHelp(settings);
    return action;
}

bool TitleMenu::updateBackButton(bool show, const MenuInput& in, const SDL_FRect& view, float dt) {
    if (!mLr || !show) {
        mBackShown = mBackDecided = false;
        return false;
    }
    mBackView = {view.x + view.w * 0.5f, view.y + view.h * 0.5f, view.h / 456.0f};
    if (mBack.label.empty()) {
        const lyt::Resources pr = mRes.forArchive(mPauseArc);
        mBack.label = u"Back";
        mBack.inst.setText(*mLr, pr, "Txt1", mBack.label, 1.6f);
        mBack.inst.setText(*mLr, pr, "Sha1", mBack.label, 1.6f);
    }
    if (!mBackShown) mBack.anim = Anim::Appear, mBack.frame = 0;
    mBackShown = true;
    mBack.x = -view.w * 0.5f / mBackView.scale + 78;
    mBack.y = -210;  // under the game's "Please select a file" banner

    const float frames = std::clamp(dt * 60.0f, 0.0f, 4.0f);
    const float lx = (in.mouseX - mBackView.cx) / mBackView.scale, ly = (mBackView.cy - in.mouseY) / mBackView.scale;
    const bool over = in.mouseValid && hit(mBack, lx, ly);
    if (mBackDecided) {
        stepButton(mBack, true, frames);
        mBackT += frames;
        if (mBackT < 10) return false;
        mBackDecided = false;
        return true;
    }
    stepButton(mBack, over, frames);
    if (over && in.mouseClicked) mBackDecided = true, mBackT = 0, mBack.anim = Anim::Decide, mBack.frame = 0;
    return false;
}

void TitleMenu::openOverlay(const LauncherSettings& settings) {
    if (!mLr) return;
    mOverlay = true;
    mPending = -1;
    mDialogAlpha = 0;
    startPage(Page::Settings, settings);
}

// The pause screen's buttons, at the right between the game's buttons and its counters:
// "Character" above "Settings".
int TitleMenu::updatePauseButtons(bool show, bool withCharacter, const MenuInput& in, const SDL_FRect& view, float dt) {
    if (!mLr || !show) {
        mPauseShown = mHandShown = false;
        mPauseDecided = 0;
        return 0;
    }
    mPauseCharacter = withCharacter;
    mPauseView = {view.x + view.w * 0.5f, view.y + view.h * 0.5f, view.h / 456.0f};
    const lyt::Resources pr = mRes.forArchive(mPauseArc);
    auto label = [&](Button& b, const char16_t* text) {
        if (!b.label.empty()) return;
        b.label = text;
        b.inst.setText(*mLr, pr, "Txt1", b.label, 1.6f);
        b.inst.setText(*mLr, pr, "Sha1", b.label, 1.6f);
    };
    label(mPauseBtn, u"Settings");
    label(mCharBtn, u"Character");
    if (!mPauseShown) mPauseBtn.anim = mCharBtn.anim = Anim::Appear, mPauseBtn.frame = mCharBtn.frame = 0;
    mPauseShown = true;
    mPauseBtn.x = mCharBtn.x = view.w * 0.5f / mPauseView.scale - 92;
    mPauseBtn.y = -112, mCharBtn.y = -74;
    const float frames = std::clamp(dt * 60.0f, 0.0f, 4.0f);
    const float lx = (in.mouseX - mPauseView.cx) / mPauseView.scale, ly = (mPauseView.cy - in.mouseY) / mPauseView.scale;
    // the game's hand, drawn again while it is near the buttons
    mHandX = lx, mHandY = ly;
    const Button& highest = withCharacter ? mCharBtn : mPauseBtn;
    const float reachX = 197 * mPauseBtn.scale + 40, top = highest.y + 43 * highest.scale + 40, bottom = mPauseBtn.y - 43 * mPauseBtn.scale - 40;
    mHandShown = mHandOk && in.mouseValid && std::fabs(lx - mPauseBtn.x) <= reachX && ly <= top && ly >= bottom;
    const bool overS = in.mouseValid && hit(mPauseBtn, lx, ly), overC = withCharacter && in.mouseValid && !overS && hit(mCharBtn, lx, ly);
    if (mPauseDecided) {
        stepButton(mPauseBtn, mPauseDecided == 1, frames), stepButton(mCharBtn, mPauseDecided == 2, frames);
        mPauseT += frames;
        if (mPauseT < 10) return 0;
        const int which = mPauseDecided;
        mPauseDecided = 0;
        return which;
    }
    stepButton(mPauseBtn, overS, frames), stepButton(mCharBtn, overC, frames);
    if (in.mouseClicked && (overS || overC)) {
        Button& b = overS ? mPauseBtn : mCharBtn;
        mPauseDecided = overS ? 1 : 2, mPauseT = 0, b.anim = Anim::Decide, b.frame = 0;
    }
    return 0;
}

SDL_FPoint TitleMenu::pauseButtonAt(int which) const {
    const Button& b = which == 2 ? mCharBtn : mPauseBtn;
    return {mPauseView.cx + b.x * mPauseView.scale, mPauseView.cy - b.y * mPauseView.scale};
}

void TitleMenu::renderPauseButtons() {
    if (!mLr || !mPauseShown) return;
    const lyt::Resources pr = mRes.forArchive(mPauseArc);
    for (Button* b : {&mCharBtn, &mPauseBtn}) {
        if (b == &mCharBtn && !mPauseCharacter) continue;
        if (const lyt::Pane* p = b->inst.layout.find("NBackUp")) mLr->drawAt(b->inst.layout, pr, mPauseView, *p, b->x, b->y, b->scale);
    }
    if (mHandShown) {
        const lyt::Resources hr = mRes.forArchive(mPointerArc);
        if (const lyt::Pane* p = mHand.layout.find("HandPointer")) mLr->drawAt(mHand.layout, hr, mPauseView, *p, mHandX, mHandY, 1.0f);
    }
    mLr->endFrame();
}

void TitleMenu::renderBackButton() {
    if (!mLr || !mBackShown) return;
    const lyt::Resources pr = mRes.forArchive(mPauseArc);
    if (const lyt::Pane* p = mBack.inst.layout.find("NBackUp")) mLr->drawAt(mBack.inst.layout, pr, mBackView, *p, mBack.x, mBack.y, mBack.scale);
    mLr->endFrame();
}

void TitleMenu::render() {
    if (!mLr) return;
    const lyt::Resources pr = mRes.forArchive(mPauseArc), ir = mRes.forArchive(mInfoArc);
    if (mPage == Page::Main && !mOverlay) {
        for (Button& b : mMain) {
            if (const lyt::Pane* p = b.inst.layout.find("NBackUp")) mLr->drawAt(b.inst.layout, pr, mView, *p, b.x, b.y, b.scale);
        }
    }
    if (mDialogAlpha > 0.01f) {
        mLr->draw(mDialog.layout, ir, mView, mDialog.layout.find("WinInfoWindow"), 0, 0, mDialogAlpha);
        mLr->draw(mDialog.layout, ir, mView, mDialog.layout.find("InfoWindow"), 0, 0, mDialogAlpha);
        if (mPage == Page::Settings) {
            for (Button& b : mSettings) {
                if (const lyt::Pane* p = b.inst.layout.find("NBackUp")) mLr->drawAt(b.inst.layout, pr, mView, *p, b.x, b.y, b.scale, mDialogAlpha);
            }
        } else if (mPage == Page::Controls || mPage == Page::Warp || mPage == Page::Gameplay || mPage == Page::Characters || mPage == Page::Mods) {
            const int rows = mPage == Page::Gameplay     ? std::min(kControlRows, static_cast<int>(gameplayRows().size()) + 1 - mGameplayTop)
                             : mPage == Page::Characters ? std::min(kControlRows, static_cast<int>(mCharRows.size()) + 1 - mCharacterTop)
                             : mPage == Page::Mods       ? std::min(kControlRows, static_cast<int>(mModList.size()) + 1 - mModTop)
                                                         : kControlRows;
            for (int i = 0; i < rows; i++) {
                Button& b = mControls[i];
                if (const lyt::Pane* p = b.inst.layout.find("NBackUp")) mLr->drawAt(b.inst.layout, pr, mView, *p, b.x, b.y, b.scale, mDialogAlpha);
            }
            // the scroll bar: a faint track for the whole list, a white thumb for the rows on screen
            const int total = mPage == Page::Controls     ? controlTotal()
                              : mPage == Page::Gameplay   ? static_cast<int>(gameplayRows().size()) + 1
                              : mPage == Page::Characters ? static_cast<int>(mCharRows.size()) + 1
                              : mPage == Page::Mods       ? static_cast<int>(mModList.size()) + 1
                                                          : static_cast<int>(mWarps.size()) + 1;
            const int top = mPage == Page::Controls ? mControlTop : mPage == Page::Gameplay ? mGameplayTop : mPage == Page::Characters ? mCharacterTop : mPage == Page::Mods ? mModTop : mWarpTop;
            float x = 0, y0 = 0, y1 = 0;
            if (scrollTrack(total, x, y0, y1)) {
                const float len = y0 - y1, thumb = std::max(len * kControlRows / total, 14.0f);
                const float t0 = y0 - (len - thumb) * top / std::max(1, total - kControlRows);
                mLr->fillCapsule(mView, x, y0, y1, 3.5f, {0.0f, 0.25f, 0.35f, 0.35f}, mDialogAlpha);
                mLr->fillCapsule(mView, x, t0, t0 - thumb, 4.5f, {1, 1, 1, 0.95f}, mDialogAlpha);
            }
        } else if (mPage == Page::ComingSoon) {
            if (const lyt::Pane* p = mOk.inst.layout.find("LeftButton")) mLr->drawAt(mOk.inst.layout, ir, mView, *p, mOk.x, mOk.y, mOk.scale, mDialogAlpha);
        }
    }
    mLr->endFrame();
}

}  // namespace g2c
