#include "coop_panel.hpp"

#include "characters.hpp"
#include "discord_presence.hpp"
#include "galaxy_names.hpp"
#include "gpu_canvas.hpp"
#include "machine.hpp"
#include "party_board.hpp"
#include "party_clock.hpp"
#include "party_result.hpp"

#include <SDL3/SDL_clipboard.h>

#include <algorithm>
#include <cctype>
#include <cstdarg>
#include <cfloat>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <map>
#include <string>

namespace g2c {

namespace {

// Hide and Seek: who seeks the next round (the host's rule)
constexpr const char* kPartyNextNames[3] = {"Random", "First caught", "Last hider"};
constexpr const char* kPartyNextTips[3] = {"Anyone at random (not the same player twice in a row)", "The first hider caught last round",
                                           "The last hider found last round (the one who stayed free longest)"};

// Hide and Seek's clocks as sliders: the hide time in 5 s steps, the seek time in half minutes
std::string seekText(int secs) { return std::to_string(secs / 60) + " min" + (secs % 60 ? " " + std::to_string(secs % 60) + " s" : std::string()); }
bool hideSlider(const char* id, int& secs, float width) {
    int v = std::clamp(secs, kPartyHideMin, kPartyHideMax) / 5;
    ImGui::SetNextItemWidth(width);
    const std::string text = std::to_string(v * 5) + " s";
    if (!ImGui::SliderInt(id, &v, kPartyHideMin / 5, kPartyHideMax / 5, text.c_str(), ImGuiSliderFlags_NoInput)) return false;
    secs = v * 5;
    return true;
}
bool seekSlider(const char* id, int& secs, float width) {
    int v = std::clamp(secs, kPartySeekMin, kPartySeekMax) / 30;
    ImGui::SetNextItemWidth(width);
    if (!ImGui::SliderInt(id, &v, kPartySeekMin / 30, kPartySeekMax / 30, seekText(v * 30).c_str(), ImGuiSliderFlags_NoInput)) return false;
    secs = v * 30;
    return true;
}
// A tooltip in the panel's text size (a tooltip is a window of its own: the panel's font scale
// doesn't reach it, and it came out at the font's full size, wider than the window)
float gTipScale = 1.0f;
void tip(const char* fmt, ...) {
    ImGui::BeginTooltip();
    ImGui::SetWindowFontScale(gTipScale);
    ImGui::PushTextWrapPos(ImGui::GetFontSize() * 32.0f);
    va_list args;
    va_start(args, fmt);
    ImGui::TextV(fmt, args);
    va_end(args);
    ImGui::PopTextWrapPos();
    ImGui::EndTooltip();
}
// A setting's name at the start of its row (the controls follow at `at`)
void rowLabel(const char* name, float at) {
    ImGui::AlignTextToFramePadding();
    ImGui::TextUnformatted(name);
    ImGui::SameLine(at);
}
// ImGui::BeginCombo with its arrow readable: the panels' buttons are white, and so is the text
bool beginCombo(const char* id, const char* preview) {
    ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(0.30f, 0.50f, 0.85f, 0.75f));
    ImGui::PushStyleColor(ImGuiCol_ButtonHovered, ImVec4(0.40f, 0.62f, 0.95f, 0.90f));
    const bool open = ImGui::BeginCombo(id, preview);
    ImGui::PopStyleColor(2);
    return open;
}
// A dropdown of `n` choices (its width set before), each with a tooltip; true when one was picked
bool pickCombo(const char* id, int& value, const char* const* names, const char* const* tips, int n) {
    value = std::clamp(value, 0, n - 1);
    bool picked = false;
    if (beginCombo(id, names[value])) {
        for (int i = 0; i < n; i++) {
            if (ImGui::Selectable(names[i], value == i)) value = i, picked = true;
            if (value == i) ImGui::SetItemDefaultFocus();
            if (ImGui::IsItemHovered()) tip("%s", tips[i]);
        }
        ImGui::EndCombo();
    } else if (ImGui::IsItemHovered()) {
        tip("%s", tips[value]);
    }
    return picked;
}

// The menus' colours: the pause menu's white buttons with a blue edge over a night-blue veil.
constexpr ImU32 kVeil = IM_COL32(0, 10, 40, 150);
constexpr ImU32 kPanel = IM_COL32(12, 26, 66, 238);
constexpr ImU32 kPanelEdge = IM_COL32(90, 160, 235, 255);
constexpr ImU32 kInk = IM_COL32(235, 242, 255, 255);
constexpr ImU32 kMuted = IM_COL32(160, 185, 225, 255);
constexpr ImU32 kGood = IM_COL32(120, 230, 140, 255);
constexpr ImU32 kBad = IM_COL32(255, 130, 120, 255);

ImFont* gFont = nullptr;  // CoopPanel::setFont

// The tags' head icons by character and colours, made once (a null texture: the disc had none; the tag shows the
// character's initial instead). The bindings are what ImGui's SDL GPU backend takes as a texture id,
// so they stay where they are (std::map).
struct TagIcon {
    Canvas2D::Texture* tex = nullptr;
    SDL_GPUTextureSamplerBinding binding{};
};
std::map<int, TagIcon> gTagIcons;

const TagIcon& tagIcon(Machine& machine, GpuCanvas& canvas, const Machine::CoopTag& tag) {
    const int key = tag.character | (tag.toadColour & 0xFF) << 8 | (tag.yoshiColour & 0xFF) << 16;
    auto it = gTagIcons.find(key);
    if (it != gTagIcons.end()) return it->second;
    TagIcon& t = gTagIcons[key];
    int w = 0, h = 0;
    const std::vector<u32> px = machine.coopCharacterIcon(tag.character, tag.toadColour, tag.yoshiColour, w, h);
    if (w > 0 && h > 0 && px.size() == static_cast<std::size_t>(w) * h) {
        t.tex = canvas.createTexture(w, h, px.data(), Canvas2D::Blend::Alpha);
        if (t.tex) t.binding = {canvas.gpuTexture(t.tex), canvas.linearSampler()};
    }
    return t;
}

const char* modeName(CoopStatus::Mode m) {
    switch (m) {
    case CoopStatus::Mode::Hosting: return "Hosting";
    case CoopStatus::Mode::Joining: return "Joining";
    case CoopStatus::Mode::Joined: return "Connected";
    case CoopStatus::Mode::Failed: return "Not connected";
    default: return "Offline";
    }
}

// A public session's stage as the list shows it.
std::string publicStageText(const std::string& galaxy, int scenario) {
    if (galaxy.empty() || galaxy == "FileSelect") return "in the menus";
    if (galaxy == "MarioFaceShipGalaxy") return "Starship";
    if (galaxy.rfind("WorldMap", 0) == 0) scenario = 0;  // (a world map has no missions)
    // the game's own English names; a stage it doesn't name (unused ones) from its file name
    if (const char* name = galaxyName(galaxy)) return scenario > 0 ? std::string(name) + " (" + std::to_string(scenario) + ")" : std::string(name);
    std::string g = galaxy;
    if (g.size() > 6 && g.compare(g.size() - 6, 6, "Galaxy") == 0) g.resize(g.size() - 6);
    std::string out;
    for (std::size_t i = 0; i < g.size(); i++) {
        if (i > 0 && std::isupper(static_cast<unsigned char>(g[i])) && std::islower(static_cast<unsigned char>(g[i - 1]))) out += ' ';
        out += g[i];
    }
    return scenario > 0 ? out + " (" + std::to_string(scenario) + ")" : out;
}

// Hosting with a room code: "Getting a room code...", the code with Copy, or no answer with
// Retry. The Host page shows it big; the Tab list shows it small.
void roomStatusLine(CoopNet& net, const CoopStatus& st, bool big = false, float fs = 1) {
    if (st.room == CoopStatus::RoomState::Ready || (st.room == CoopStatus::RoomState::None && !st.roomCode.empty())) {
        const ImVec4 yellow(1.0f, 0.86f, 0.25f, 1.0f);
        if (big) ImGui::SetWindowFontScale(fs * 2.2f);
        ImGui::TextColored(yellow, big ? "%s" : "Room code: %s", st.roomCode.c_str());
        if (big) ImGui::SetWindowFontScale(fs);
        ImGui::SameLine();
        ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(0.05f, 0.10f, 0.26f, 1.0f));
        if (ImGui::SmallButton("Copy")) SDL_SetClipboardText(st.roomCode.c_str());
        ImGui::PopStyleColor();
        if (big) ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "Give this code to your friends.");
    } else if (st.room == CoopStatus::RoomState::Connecting) {
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "Getting a room code...");
    } else if (st.room == CoopStatus::RoomState::Unreachable) {
        ImGui::TextColored(ImVec4(1.0f, 0.55f, 0.45f, 1.0f), "Couldn't get a room code. Check your internet and press Retry.");
        ImGui::SameLine();
        ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(0.05f, 0.10f, 0.26f, 1.0f));
        if (ImGui::SmallButton("Retry")) net.retryRoom();
        ImGui::PopStyleColor();
    }
}

}  // namespace

std::string coopStageName(const std::string& galaxy) { return publicStageText(galaxy, 0); }

ImU32 coopCharacterColour(int character, int alpha) {
    const unsigned char* c = kCharacterColours[character >= 0 && character < static_cast<int>(std::size(kCharacterColours)) ? character : 0];
    return IM_COL32(c[0], c[1], c[2], std::clamp(alpha, 0, 255));
}

void CoopPanel::setFont(ImFont* font) { gFont = font, setMenuPanelFont(font); }

void CoopPanel::open(int tab) {
    mOpen = true;
    mTab = std::clamp(tab, 0, 1);
    mSelectTab = true;
    mLoaded = false;
}

bool CoopPanel::frame(const MenuInput& in, LauncherSettings& settings, CoopNet& net, SaveProfiles& profiles, ImVec2 g0, ImVec2 g1) {
    if (!mOpen) return false;
    bool changed = false;
    if (!mLoaded) {
        mLoaded = true;
        std::snprintf(mName, sizeof mName, "%s", (settings.coopName.empty() ? net.name() : settings.coopName).c_str());
        std::snprintf(mAddress, sizeof mAddress, "%s", settings.coopAddress.c_str());
        std::snprintf(mRelay, sizeof mRelay, "%s", settings.relayServer.c_str());
        mPort = settings.coopPort, mMax = settings.coopMaxPlayers;
        mFocusName = settings.coopName.empty();
    }
    const CoopStatus st = net.status();
    const float W = g1.x - g0.x, H = g1.y - g0.y;
    const float ui = std::clamp(H / 456.0f, 0.75f, 3.0f);

    // hosting also shows the save profiles
    const ImVec2 size(std::min(W * 0.9f, (mTab == 0 ? 600 : 560) * ui), std::min(H * 0.94f, (mTab == 0 ? 600 : 540) * ui));
    const ImVec2 pos(g0.x + (W - size.x) * 0.5f, g0.y + (H - size.y) * 0.5f);

    // a veil over the menu behind (a window of its own, drawn first)
    ImGui::SetNextWindowPos(g0);
    ImGui::SetNextWindowSize(ImVec2(W, H));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0);
    ImGui::PushStyleColor(ImGuiCol_WindowBg, ImGui::ColorConvertU32ToFloat4(kVeil));
    ImGui::Begin("##coopveil", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoNav);
    ImGui::End();
    ImGui::PopStyleColor();
    ImGui::PopStyleVar();

    ImGui::SetNextWindowPos(pos);
    ImGui::SetNextWindowSize(size);
    // kept on top of the veil, but not while one of its dropdowns is open: focusing the panel
    // closes every popup over it, so a dropdown shut again the frame after it opened
    if (!ImGui::IsPopupOpen(nullptr, ImGuiPopupFlags_AnyPopup)) ImGui::SetNextWindowFocus();
    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 14 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 2 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(18 * ui, 14 * ui));
    ImGui::PushStyleVar(ImGuiStyleVar_FrameRounding, 8 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_FramePadding, ImVec2(10 * ui, 6 * ui));
    ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing, ImVec2(10 * ui, 8 * ui));
    ImGui::PushStyleColor(ImGuiCol_WindowBg, ImGui::ColorConvertU32ToFloat4(kPanel));
    ImGui::PushStyleColor(ImGuiCol_Border, ImGui::ColorConvertU32ToFloat4(kPanelEdge));
    ImGui::PushStyleColor(ImGuiCol_Text, ImGui::ColorConvertU32ToFloat4(kInk));
    ImGui::PushStyleColor(ImGuiCol_FrameBg, ImVec4(1, 1, 1, 0.10f));
    ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(1, 1, 1, 0.92f));
    ImGui::PushStyleColor(ImGuiCol_ButtonHovered, ImVec4(0.80f, 0.92f, 1.0f, 1.0f));
    ImGui::PushStyleColor(ImGuiCol_ButtonActive, ImVec4(0.60f, 0.82f, 1.0f, 1.0f));
    ImGui::Begin("Co-op##coop", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings);
    if (gFont) ImGui::PushFont(gFont);
    const float fs = gFont ? ui * 15.0f / gFont->FontSize : ui;  // body text 15 px at 456 lines
    gTipScale = fs;
    ImGui::SetWindowFontScale(fs * 1.5f);
    ImGui::TextUnformatted(mTab == 0 ? "Host Co-op" : "Join Co-op");
    ImGui::SetWindowFontScale(fs);
    {
        const ImU32 c = st.mode == CoopStatus::Mode::Failed    ? kBad
                        : st.mode == CoopStatus::Mode::Off     ? kMuted
                        : st.mode == CoopStatus::Mode::Joining ? IM_COL32(255, 205, 90, 255)
                                                               : kGood;
        ImGui::SameLine(size.x - 18 * ui - ImGui::CalcTextSize(modeName(st.mode)).x - 16 * ui);
        const ImVec2 p = ImGui::GetCursorScreenPos();
        const float r = 5 * ui;
        ImGui::GetWindowDrawList()->AddCircleFilled(ImVec2(p.x + r, p.y + ImGui::GetTextLineHeight() * 0.5f + 3 * ui), r, c);
        ImGui::SetCursorScreenPos(ImVec2(p.x + 3 * r, p.y + 3 * ui));
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(c), "%s", modeName(st.mode));
    }
    if (!st.message.empty()) ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "%s", st.message.c_str());
    ImGui::Separator();

    // the player's name
    ImGui::AlignTextToFramePadding();
    ImGui::TextUnformatted("Your name");
    ImGui::SameLine(110 * ui);
    ImGui::SetNextItemWidth(size.x - 150 * ui);
    if (mFocusName) ImGui::SetKeyboardFocusHere(), mFocusName = false;
    if (ImGui::InputText("##name", mName, sizeof mName)) {
        settings.coopName = mName;
        net.setName(mName);
        changed = true;
    }
    const bool live = st.mode == CoopStatus::Mode::Hosting || st.mode == CoopStatus::Mode::Joined || st.mode == CoopStatus::Mode::Joining;
    auto button = [&](const char* label, float w) {
        ImGui::PushStyleColor(ImGuiCol_Text, IM_COL32(25, 55, 110, 255));
        const bool r = ImGui::Button(label, ImVec2(w, 0));
        ImGui::PopStyleColor();
        return r;
    };
    // Host Co-op: the port and the player limit; Join Co-op: the host's address. The main button
    // starts the session and the game together (the session keeps going from the file select on);
    // with a session already running it just plays.
    const char* hint = "";
    bool go = false;
    if (mTab == 0) {
        // the save played on (a save profile; the game boots into it with no file select)
        ImGui::BeginDisabled(live);
        ImGui::TextUnformatted("Save");
        if (mSaves.draw(profiles, settings.lastProfile, ui, 150 * ui, true)) changed = true;
        ImGui::EndDisabled();
        // the session's rules in two columns, a name then its box: the mode (plain co-op, or Hide and
        // Seek with its next seeker and its clocks), then bumping and stars
        ImGui::BeginDisabled(live);
        const float x0 = ImGui::GetCursorPosX(), gap = 28 * ui, name = 110 * ui;
        const float col = (ImGui::GetContentRegionAvail().x - gap) * 0.5f, box = col - name;
        auto cell = [&](const char* text, int column) {
            const float x = x0 + column * (col + gap);
            if (column) ImGui::SameLine(x);
            rowLabel(text, x + name);
            ImGui::SetNextItemWidth(box);
        };
        static const char* const kModes[] = {"Co-op", "Hide and Seek"};
        static const char* const kModeTips[] = {"Everyone goes wherever they like, and the World Map shows where each friend is",
                                                "One player seeks, the others hide; a caught hider seeks too. Hold Tab in game to start a round"};
        cell("Mode", 0);
        int mode = settings.coopParty ? 1 : 0;
        if (pickCombo("##mode", mode, kModes, kModeTips, 2)) settings.coopParty = mode == 1, changed = true;
        if (settings.coopParty) {
            cell("Next seeker", 1);
            if (pickCombo("##next", settings.partyNext, kPartyNextNames, kPartyNextTips, 3)) changed = true;
            cell("Hide time", 0);
            if (hideSlider("##hide", settings.partyHideSecs, box)) changed = true;
            if (ImGui::IsItemHovered()) tip("How long the hiders have to hide while the seekers wait");
            cell("Seek time", 1);
            if (seekSlider("##seek", settings.partySeekSecs, box)) changed = true;
            if (ImGui::IsItemHovered()) tip("How long the seekers have to find everyone");
        }
        // players touching each other: off, bouncing off a teammate's head, or also pushing (PvP)
        static const char* const kBumps[] = {"Off", "Bounce", "Push"};
        static const char* const kBumpTips[] = {"Players pass through each other", "Jump on a friend's head to bounce higher",
                                                "Bounce, and spins or ground pounds knock friends away (no damage)"};
        static const char* const kStars[] = {"Shared", "Race"};
        static const char* const kStarTips[] = {"One player gets a star, everyone gets it", "Only the player who grabs a star gets it"};
        cell("Bumping", 0);
        int touch = std::clamp(settings.coopInteraction, 0, 2);
        if (pickCombo("##bump", touch, kBumps, kBumpTips, 3)) settings.coopInteraction = touch, changed = true;
        cell("Stars", 1);
        int stars = settings.coopSharedStars ? 0 : 1;
        if (pickCombo("##stars", stars, kStars, kStarTips, 2)) settings.coopSharedStars = stars == 0, changed = true;
        ImGui::EndDisabled();
        if (live && st.room != CoopStatus::RoomState::None) roomStatusLine(net, st, true, fs);
        const bool host = button(live ? "Play" : "Host", 170 * ui);
        // beside it: listed on everyone's Join page (the relay's public list); can change while hosting
        ImGui::SameLine(0, 24 * ui);
        ImGui::BeginDisabled(settings.coopDirectIp);
        bool pub = settings.coopPublic && !settings.coopDirectIp;
        if (ImGui::Checkbox("Show in public list", &pub)) settings.coopPublic = pub, net.setPublic(pub), changed = true;
        ImGui::EndDisabled();
        if (host) {
            CoopRules rules;
            rules.sharedCampaign = 0, rules.sharedStars = settings.coopSharedStars ? 1 : 0;
            rules.interaction = static_cast<u8>(std::clamp(settings.coopInteraction, 0, 2));
            rules.party = settings.coopParty ? 1 : 0, rules.hideSecs = static_cast<u16>(settings.partyHideSecs), rules.seekSecs = static_cast<u16>(settings.partySeekSecs);
            rules.partyNext = static_cast<u8>(std::clamp(settings.partyNext, 0, 2));
            if (!live) {
                net.setName(mName), net.setRelay(settings.roomServers()), net.setPublic(settings.coopPublic && !settings.coopDirectIp);
                net.requestHost(mPort, mMax, rules, !settings.coopDirectIp);
            }
            go = true, mPlay = 1;
        }
        hint = settings.coopDirectIp ? "Room codes are off (see Advanced)."
               : live                ? ""
                                     : "Hold Tab in game to see your room code and give it to your friends.";
    } else {
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted("Room code");
        ImGui::SameLine(110 * ui);
        ImGui::SetNextItemWidth(size.x - 240 * ui);
        ImGui::BeginDisabled(live);
        if (ImGui::InputTextWithHint("##addr", "Room code", mAddress, sizeof mAddress)) settings.coopAddress = mAddress, changed = true;
        ImGui::SameLine();
        ImGui::PushStyleColor(ImGuiCol_Text, IM_COL32(25, 55, 110, 255));  // dark on the white button
        const bool paste = ImGui::Button("Paste");
        ImGui::PopStyleColor();
        if (paste) {
            // the clipboard's first line (a code or an address someone sent)
            if (char* clip = SDL_GetClipboardText()) {
                std::string v = clip;
                SDL_free(clip);
                v = v.substr(0, v.find_first_of("\r\n"));
                while (!v.empty() && v.back() == ' ') v.pop_back();
                while (!v.empty() && v.front() == ' ') v.erase(v.begin());
                std::snprintf(mAddress, sizeof mAddress, "%s", v.c_str());
                settings.coopAddress = mAddress, changed = true;
            }
        }
        ImGui::EndDisabled();
        // a room code (any case), an IP with or without its port, or IP.port typed with a dot
        const CoopNet::JoinTarget target = CoopNet::parseJoinTarget(mAddress);
        const bool valid = target.ok, isCode = target.ok && target.isCode;
        const std::string code = isCode ? target.code : std::string();
        bool typed = false;
        for (const char* c = mAddress; *c; c++) typed = typed || *c != ' ';
        std::string joinCode;  // a public session's Join
        ImGui::BeginDisabled(!live && !valid);
        if (button(live ? "Play" : "Join", 170 * ui)) {
            if (!live) {
                net.setName(mName), net.setRelay(settings.roomServers());
                if (isCode) net.requestJoin(target.code, 0);
                else net.requestJoin(target.host, target.port);
            }
            go = true, mPlay = 2;
        }
        ImGui::EndDisabled();
        // the relay's public sessions: a click puts the code above, Join (or a double click) joins
        if (!live) {
            mBrowser.refresh(settings.roomServers());  // (once a second at most)
            mBrowser.poll();
            ImGui::Spacing();
            ImGui::TextUnformatted("Public sessions");
            ImGui::BeginChild("##public", ImVec2(0, 132 * ui), ImGuiChildFlags_Borders);
            const std::vector<PublicRoom>& rooms = mBrowser.rooms();
            if (rooms.empty()) {
                const std::string why = mBrowser.problem();
                ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "%s", why.empty() ? "No public sessions right now." : why.c_str());
            }
            const float w = ImGui::GetContentRegionAvail().x;
            for (const PublicRoom& r : rooms) {
                ImGui::PushID(r.code.c_str());
                const bool picked = code == r.code;
                const ImVec2 at = ImGui::GetCursorScreenPos();
                if (ImGui::Selectable("##room", picked, ImGuiSelectableFlags_AllowDoubleClick | ImGuiSelectableFlags_AllowOverlap, ImVec2(w - 80 * ui, 0))) {
                    std::snprintf(mAddress, sizeof mAddress, "%s", r.code.c_str());
                    settings.coopAddress = mAddress, changed = true;
                    if (ImGui::IsMouseDoubleClicked(0) && !r.full) joinCode = r.code;
                }
                ImDrawList* dl = ImGui::GetWindowDrawList();
                const char* hostName = r.host.empty() ? "?" : r.host.c_str();
                dl->AddText(ImVec2(at.x + 6 * ui, at.y), IM_COL32(235, 242, 255, 255), hostName);
                if (!r.mods.empty()) {
                    // the host's mods right after the name, cut short before the galaxy column; all of them when hovered
                    std::string mods;
                    for (char c : r.mods) mods += c == '|' ? std::string(", ") : std::string(1, c);
                    const std::string shown = "[" + mods + "]";
                    const float x = at.x + 6 * ui + ImGui::CalcTextSize(hostName).x + 6 * ui, clipX = at.x + w * 0.36f - 6 * ui;
                    if (x < clipX) {
                        dl->PushClipRect(ImVec2(x, at.y), ImVec2(clipX, at.y + ImGui::GetTextLineHeight()), true);
                        dl->AddText(ImVec2(x, at.y), IM_COL32(255, 200, 90, 255), shown.c_str());
                        dl->PopClipRect();
                    }
                    if (ImGui::IsItemHovered()) ImGui::SetTooltip("Playing with mods: %s\nTurn the same mods on to see the same game.", mods.c_str());
                }
                const std::string where = publicStageText(r.stage, r.scenario);
                dl->AddText(ImVec2(at.x + w * 0.36f, at.y), kMuted, where.c_str());
                char count[32];
                std::snprintf(count, sizeof count, "%d/%d%s", r.players, r.maxPlayers, r.full ? " full" : "");
                dl->AddText(ImVec2(at.x + w - 96 * ui - ImGui::CalcTextSize(count).x, at.y), r.full ? kBad : kGood, count);
                ImGui::SameLine(w - 72 * ui);
                ImGui::BeginDisabled(r.full);
                ImGui::PushStyleColor(ImGuiCol_Text, IM_COL32(25, 55, 110, 255));
                if (ImGui::SmallButton("Join")) joinCode = r.code;
                ImGui::PopStyleColor();
                ImGui::EndDisabled();
                ImGui::PopID();
            }
            ImGui::EndChild();
            if (!joinCode.empty()) {
                std::snprintf(mAddress, sizeof mAddress, "%s", joinCode.c_str());
                settings.coopAddress = mAddress, changed = true;
                net.setName(mName), net.setRelay(settings.roomServers()), net.requestJoin(joinCode, 0);
                go = true, mPlay = 2;
            }
        }
        hint = valid ? "You play in your friend's save, straight in their stage."
               : typed ? "That doesn't look like a room code. Check it with your friend."
                       : "Type the room code your friend gave you.";
    }
    ImGui::PushStyleColor(ImGuiCol_Text, kMuted);
    if (hint[0]) ImGui::TextWrapped("%s", hint);
    ImGui::PopStyleColor();

    // everything technical lives here, closed by default
    static const bool testOpen = std::getenv("G2C_COOP_ADVANCED") != nullptr;  // testing: screenshots
    if (testOpen) ImGui::SetNextItemOpen(true, ImGuiCond_Once);
    if (ImGui::CollapsingHeader("Advanced")) {
        if (mTab == 0) {
            ImGui::BeginDisabled(live);
            ImGui::AlignTextToFramePadding();
            ImGui::TextUnformatted("Players");
            ImGui::SameLine(110 * ui);
            ImGui::SetNextItemWidth(size.x * 0.52f - 110 * ui - 20 * ui);
            if (ImGui::SliderInt("##max", &mMax, 2, kCoopMaxPlayers, "up to %d")) settings.coopMaxPlayers = mMax, changed = true;
            ImGui::SameLine(size.x * 0.52f);
            ImGui::AlignTextToFramePadding();
            ImGui::TextUnformatted("Port");
            ImGui::SameLine(size.x * 0.52f + 80 * ui);
            ImGui::SetNextItemWidth(120 * ui);
            if (ImGui::InputInt("##port", &mPort, 0, 0)) mPort = std::clamp(mPort, 1, 65535), settings.coopPort = mPort, changed = true;
            if (ImGui::Checkbox("Direct IP only (no room code)", &settings.coopDirectIp)) changed = true;
            if (ImGui::IsItemHovered()) tip("For LAN play: friends type your IP address and port %d in their Room code box.", mPort);
            ImGui::EndDisabled();
        }
        // the room server(s), for both pages; empty means the default
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted("Room server");
        ImGui::SameLine(110 * ui);
        ImGui::SetNextItemWidth(size.x - 150 * ui);
        if (ImGui::InputTextWithHint("##relay", "host:port", mRelay, sizeof mRelay)) {
            settings.relayServer = mRelay[0] ? mRelay : kDefaultRelayServer;
            changed = true;
        }
        if (ImGui::IsItemHovered())
            tip("Where room codes and public sessions are looked up. Leave the default unless your group runs its own (see the Room Server folder).");
        if (ImGui::Checkbox("Run a room server on this PC", &settings.roomServerHere)) {
            if (settings.roomServerHere) { if (roomServerStart(27016)) routerOpen(27016); }
            else roomServerStop(), routerClose(27016);
            changed = true;
        }
        if (ImGui::IsItemHovered())
            tip("For a group that wants its own room server: your friends put this PC's address in their Room server box (see the Room Server folder).");
        if (ImGui::Checkbox("Show on Discord", &settings.discordStatus)) discord::setEnabled(settings.discordStatus), changed = true;
        if (ImGui::IsItemHovered())
            tip("Your Discord profile shows the galaxy you're in and your co-op room. Friends can join your room from Discord, or you can invite them from a chat.");
        if (mTab == 1) ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "The Room code box also accepts IP:Port.");
    }
    if (go) mOpen = false;
    mSelectTab = false;

    // who is here
    ImGui::Separator();
    ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), st.players.empty() ? "No one connected yet." : "Players (%d)", static_cast<int>(st.players.size()));
    const float listH = std::max(40 * ui, ImGui::GetContentRegionAvail().y - ImGui::GetFrameHeightWithSpacing() - 6 * ui);
    ImGui::BeginChild("##players", ImVec2(0, listH), ImGuiChildFlags_None);
    for (const CoopPlayerInfo& p : st.players) {
        const ImVec2 at = ImGui::GetCursorScreenPos();
        const float r = 6 * ui;
        ImGui::GetWindowDrawList()->AddCircleFilled(ImVec2(at.x + r, at.y + ImGui::GetTextLineHeight() * 0.5f + 1), r, coopCharacterColour(p.characterId));
        ImGui::SetCursorScreenPos(ImVec2(at.x + 3 * r, at.y));
        const std::string where = p.galaxy.empty() ? "menus" : p.galaxy + (p.scenario > 0 ? " #" + std::to_string(p.scenario) : "");
        ImGui::Text("%s%s", p.name.c_str(), p.id == st.localId ? "  (you)" : "");
        ImGui::SameLine(size.x * 0.45f);
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "%s  -  %s", characterInfo(p.characterId).name, where.c_str());
    }
    ImGui::EndChild();

    // bottom row
    ImGui::BeginDisabled(!live);
    if (button(st.mode == CoopStatus::Mode::Hosting ? "Stop hosting" : "Disconnect", 160 * ui)) net.requestDisconnect();
    ImGui::EndDisabled();
    if (st.pingMs >= 0) {
        ImGui::SameLine();
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "%d ms", st.pingMs);
    }
    ImGui::SameLine(size.x - 18 * ui - 110 * ui);
    if (button("Close", 110 * ui) || (!mSaves.editing() && in.back && !ImGui::GetIO().WantTextInput) || (!mSaves.editing() && ImGui::IsKeyPressed(ImGuiKey_Escape))) mOpen = false;

    if (gFont) ImGui::PopFont();
    ImGui::End();
    ImGui::PopStyleColor(7);
    ImGui::PopStyleVar(6);
    return changed;
}

void drawCoopTags(ImDrawList* dl, Machine& machine, GpuCanvas& canvas, ImVec2 g0, ImVec2 g1) {
    const std::vector<Machine::CoopTag> tags = machine.coopTags();
    if (tags.empty()) return;
    const float W = g1.x - g0.x, H = g1.y - g0.y;
    const float ui = H / 456.0f;
    ImFont* font = gFont ? gFont : ImGui::GetFont();
    // a bubble (coop_bubble.cpp): the game draws it (a water cannon's bubble, WaterBullet, round the
    // character in their WaterBulletWait); here only its size on screen, for the tag over it (the
    // game's camera sees about 45 degrees up and down; the bubble is some 110 units round)
    auto drawBubble = [&](const Machine::CoopTag& t, ImVec2) {
        const float depth = std::max(t.depth, 60.0f);
        const float r = std::clamp(110.0f * bubbleScaleOf(t.character) / (depth * 0.4142f) * (H * 0.5f), 8.0f, H * 0.45f);
        return r;
    };
    // a player off the picture: their head icon at its edge, with a point their way
    auto drawArrow = [&](const Machine::CoopTag& t) {
        const float r = 15 * ui, margin = r + 14 * ui;
        const float dx = t.x * W * 0.5f, dy = t.y * H * 0.5f, len = std::hypot(dx, dy);
        const float s = std::min((W * 0.5f - margin) / std::max(std::fabs(dx), 1e-3f), (H * 0.5f - margin) / std::max(std::fabs(dy), 1e-3f));
        const ImVec2 n(dx / len, dy / len), side(-n.y, n.x);
        const ImVec2 c((g0.x + g1.x) * 0.5f + dx * s, (g0.y + g1.y) * 0.5f + dy * s);
        const int alpha = static_cast<int>(255 * std::clamp(1.0f - (t.distance - 3000.0f) / 3000.0f, 0.5f, 1.0f));
        const ImU32 colour = coopCharacterColour(t.character, alpha);
        dl->AddTriangleFilled(ImVec2(c.x + n.x * (r + 10 * ui), c.y + n.y * (r + 10 * ui)), ImVec2(c.x + n.x * r * 0.5f + side.x * r * 0.75f, c.y + n.y * r * 0.5f + side.y * r * 0.75f),
                              ImVec2(c.x + n.x * r * 0.5f - side.x * r * 0.75f, c.y + n.y * r * 0.5f - side.y * r * 0.75f), colour);
        dl->AddCircleFilled(c, r, IM_COL32(10, 22, 60, alpha * 200 / 255));
        dl->AddCircle(c, r, colour, 0, 2 * ui);
        const TagIcon& icon = tagIcon(machine, canvas, t);
        if (icon.tex) {
            const ImTextureID id = static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&icon.binding));
            dl->AddImage(id, ImVec2(c.x - r * 0.9f, c.y - r * 0.9f), ImVec2(c.x + r * 0.9f, c.y + r * 0.9f), ImVec2(0, 0), ImVec2(1, 1), IM_COL32(255, 255, 255, alpha));
        } else {
            const char initial[2] = {characterInfo(t.character).name[0], 0};
            const ImVec2 is = font->CalcTextSizeA(r * 1.1f, 1e9f, 0, initial);
            dl->AddText(font, r * 1.1f, ImVec2(c.x - is.x * 0.5f, c.y - is.y * 0.5f), IM_COL32(255, 255, 255, alpha), initial);
        }
    };
    for (const Machine::CoopTag& t : tags) {
        if (!t.mapIcon && !t.self && (std::fabs(t.x) > 1.0f || std::fabs(t.y) > 1.0f)) {
            if (!t.role) drawArrow(t);  // (not in a Hide and Seek round: that would be a radar for either side)
            continue;
        }
        if (t.x < -1.2f || t.x > 1.2f || t.y < -1.2f || t.y > 1.2f) continue;
        if (t.mapIcon) {
            // the World Map: just their head icon, over the galaxy they're in
            const TagIcon& icon = tagIcon(machine, canvas, t);
            const float side = 34 * ui;
            const ImVec2 c(g0.x + (t.x + 1) * 0.5f * W, g0.y + (t.y + 1) * 0.5f * H - 30 * ui);
            const ImVec2 i0(c.x - side * 0.5f, c.y - side * 0.5f), i1(c.x + side * 0.5f, c.y + side * 0.5f);
            dl->AddCircleFilled(c, side * 0.56f, IM_COL32(10, 22, 60, 200));
            dl->AddCircle(c, side * 0.56f, coopCharacterColour(t.character, 255), 0, 2 * ui);
            if (icon.tex) {
                const ImTextureID id = static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&icon.binding));
                dl->AddImage(id, i0, i1);
            } else {
                const char initial[2] = {characterInfo(t.character).name[0], 0};
                const ImVec2 is = font->CalcTextSizeA(side * 0.6f, 1e9f, 0, initial);
                dl->AddText(font, side * 0.6f, ImVec2(c.x - is.x * 0.5f, c.y - is.y * 0.5f), IM_COL32(255, 255, 255, 255), initial);
            }
            continue;
        }
        float above = 0;  // a bubble's tag sits over the bubble
        if (t.bubble) {
            above = drawBubble(t, ImVec2(g0.x + (t.x + 1) * 0.5f * W, g0.y + (t.y + 1) * 0.5f * H));
            if (t.self) continue;
        }
        // closer reads larger; far away fades to a small tag
        const float k = std::clamp(1.0f - (t.distance - 600.0f) / 4000.0f, 0.55f, 1.0f);
        const int alpha = static_cast<int>(255 * std::clamp(1.0f - (t.distance - 3000.0f) / 3000.0f, 0.35f, 1.0f));
        const float size = 17 * ui * k;
        const ImVec2 ts = font->CalcTextSizeA(size, 1e9f, 0, t.name.c_str());
        const float padX = size * 0.5f, padY = size * 0.22f, h = ts.y + padY * 2;
        const TagIcon& icon = tagIcon(machine, canvas, t);
        // the head icon sits on the pill's left end, a little larger than it (as the HUD's beside
        // the life count); without one, a disc in the character's colour with their initial
        const float iconSide = h * 1.45f, dot = size * 0.42f;
        const float lead = icon.tex ? iconSide * 0.78f : dot * 2 + padX * 0.7f;
        const float w = lead + padX * 1.7f + ts.x;
        const ImVec2 c(g0.x + (t.x + 1) * 0.5f * W, g0.y + (t.y + 1) * 0.5f * H - above);
        const ImVec2 p0(c.x - w * 0.5f, c.y - h - 6 * ui * k), p1(c.x + w * 0.5f, c.y - 6 * ui * k);
        const ImU32 ink = IM_COL32(255, 255, 255, alpha);
        dl->AddRectFilled(ImVec2(p0.x + 1.5f * ui, p0.y + 2 * ui), ImVec2(p1.x + 1.5f * ui, p1.y + 2 * ui), IM_COL32(0, 10, 30, alpha / 3), h * 0.5f);
        dl->AddRectFilled(p0, p1, IM_COL32(10, 22, 60, alpha * 200 / 255), h * 0.5f);
        // Hide and Seek: a seeker's tag is red, with SEEKER over it; a hider's green
        const ImU32 edge = t.role == 2 ? IM_COL32(235, 50, 45, alpha) : t.role == 1 ? IM_COL32(90, 220, 110, alpha) : coopCharacterColour(t.character, alpha);
        if (t.role == 2) {
            const ImVec2 ls = font->CalcTextSizeA(size * 0.7f, 1e9f, 0, "SEEKER");
            dl->AddText(font, size * 0.7f, ImVec2(c.x - ls.x * 0.5f, p0.y - ls.y - 1 * ui), IM_COL32(255, 70, 60, alpha), "SEEKER");
        }
        dl->AddRect(p0, p1, edge, h * 0.5f, 0, 2 * ui * k);
        const float midY = (p0.y + p1.y) * 0.5f;
        if (icon.tex) {
            const ImVec2 i0(p0.x - iconSide * 0.12f, midY - iconSide * 0.5f), i1(i0.x + iconSide, i0.y + iconSide);
            const ImTextureID id = static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&icon.binding));
            dl->AddImage(id, ImVec2(i0.x + 1.5f * ui, i0.y + 2 * ui), ImVec2(i1.x + 1.5f * ui, i1.y + 2 * ui), ImVec2(0, 0), ImVec2(1, 1), IM_COL32(0, 10, 30, alpha / 3));
            dl->AddImage(id, i0, i1, ImVec2(0, 0), ImVec2(1, 1), ink);
        } else {
            const ImVec2 dc(p0.x + padX + dot, midY);
            dl->AddCircleFilled(dc, dot, coopCharacterColour(t.character, alpha));
            const char initial[2] = {characterInfo(t.character).name[0], 0};
            const ImVec2 is = font->CalcTextSizeA(size * 0.75f, 1e9f, 0, initial);
            dl->AddText(font, size * 0.75f, ImVec2(dc.x - is.x * 0.5f, dc.y - is.y * 0.5f), ink, initial);
        }
        dl->AddText(font, size, ImVec2(p0.x + lead + padX * 0.7f, p0.y + padY), ink, t.name.c_str());
        // a small pointer down to the player
        dl->AddTriangleFilled(ImVec2(c.x - 5 * ui * k, p1.y - 0.5f), ImVec2(c.x + 5 * ui * k, p1.y - 0.5f), ImVec2(c.x, p1.y + 6 * ui * k), IM_COL32(10, 22, 60, alpha * 200 / 255));
    }
}

namespace {
// A stage as the player list shows it.
std::string stageText(const CoopPlayerInfo& p) {
    if (p.galaxy.empty()) return "in the menus";
    if (p.galaxy == "MarioFaceShipGalaxy") return "Starship";
    std::string g = p.galaxy;
    if (g.size() > 6 && g.compare(g.size() - 6, 6, "Galaxy") == 0) g.resize(g.size() - 6);
    return g + " (" + std::to_string(p.scenario) + ")";
}
}  // namespace

void drawCoopPlayerList(Machine& machine, GpuCanvas& canvas, ImVec2 g0, ImVec2 g1) {
    CoopNet& net = *machine.coopNet;
    const CoopStatus st = net.status();
    const float W = g1.x - g0.x, H = g1.y - g0.y;
    const float ui = std::clamp(H / 456.0f, 0.75f, 3.0f);
    ImGui::SetNextWindowPos(ImVec2(g0.x + W * 0.5f, g0.y + 36 * ui), ImGuiCond_Always, ImVec2(0.5f, 0.0f));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 12 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 2 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(16 * ui, 12 * ui));
    ImGui::PushStyleVar(ImGuiStyleVar_FrameRounding, 8 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_FramePadding, ImVec2(10 * ui, 4 * ui));
    ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing, ImVec2(12 * ui, 6 * ui));
    ImGui::PushStyleVar(ImGuiStyleVar_CellPadding, ImVec2(8 * ui, 4 * ui));
    ImGui::PushStyleColor(ImGuiCol_WindowBg, ImGui::ColorConvertU32ToFloat4(kPanel));
    ImGui::PushStyleColor(ImGuiCol_Border, ImGui::ColorConvertU32ToFloat4(kPanelEdge));
    ImGui::PushStyleColor(ImGuiCol_Text, ImGui::ColorConvertU32ToFloat4(kInk));
    ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(1, 1, 1, 0.92f));
    ImGui::PushStyleColor(ImGuiCol_ButtonHovered, ImVec4(0.80f, 0.92f, 1.0f, 1.0f));
    ImGui::PushStyleColor(ImGuiCol_ButtonActive, ImVec4(0.60f, 0.82f, 1.0f, 1.0f));
    ImGui::Begin("##coopplayers", nullptr,
                 ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoNav);
    if (gFont) ImGui::PushFont(gFont);
    const float fs = gFont ? ui * 15.0f / gFont->FontSize : ui;
    gTipScale = fs;
    ImGui::SetWindowFontScale(fs * 1.25f);
    ImGui::TextUnformatted("Players");
    ImGui::SetWindowFontScale(fs);
    if (st.players.empty()) {
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "Not in an online session (Host Co-op / Join Co-op on the main menu).");
    } else {
        const CoopRules& rules = net.rules();
        ImGui::SameLine();
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "%s, stars %s, bumping %s", machine.coopPartyView().phase ? "Hide and Seek" : "Co-op", rules.sharedStars ? "shared" : "race",
                           rules.interaction == 2 ? "push" : rules.interaction ? "bounce" : "off");
        if (!st.roomCode.empty() || st.room != CoopStatus::RoomState::None) {
            // the room code to send to friends, or where the room server stands
            if (st.room == CoopStatus::RoomState::Ready || st.room == CoopStatus::RoomState::None) ImGui::SameLine();
            roomStatusLine(net, st);
        }
        const Machine::CoopPartyView party = machine.coopPartyView();
        if (party.host) {
            // the host's mode, live: plain co-op or Hide and Seek (and its times), no one leaves
            // (one setting to a row, its name on the left)
            ImGui::PushStyleColor(ImGuiCol_Text, ImGui::ColorConvertU32ToFloat4(kInk));
            const float label = 100 * ui, wide = 220 * ui;
            rowLabel("Mode", label);
            if (ImGui::RadioButton("Co-op", party.phase == 0)) machine.coopPartyWant = 0;
            ImGui::SameLine();
            if (ImGui::RadioButton("Hide and Seek", party.phase != 0)) machine.coopPartyWant = 1;
            if (party.phase != 0) {
                rowLabel("Hide time", label);
                if (int secs = party.hideSecs; hideSlider("##hide", secs, wide)) machine.coopPartyHideSet = secs;
                if (ImGui::IsItemHovered()) tip("How long the hiders have to hide (from the next round)");
                rowLabel("Seek time", label);
                if (int secs = party.seekSecs; seekSlider("##seek", secs, wide)) machine.coopPartySeekSet = secs;
                if (ImGui::IsItemHovered()) tip("How long the seekers have to find everyone (from the next round)");
                // the map of the next round: Random (never the same twice in a row) or one, unlocked or not
                rowLabel("Map", label);
                ImGui::SetNextItemWidth(wide);
                if (beginCombo("##partymap", party.nextName.c_str())) {
                    for (int i = 0; i <= Machine::coopPartyMapCount(); i++)
                        if (ImGui::Selectable(i == 0 ? "Random" : Machine::coopPartyMapName(i - 1), party.map == i)) machine.coopPartyMapSet = i;
                    ImGui::EndCombo();
                }
                // the next round's seeker: a player the host picks, or a rule (at random, the first caught, the last hider)
                rowLabel("Seeker", label);
                std::string who = kPartyNextNames[std::clamp(party.nextRule, 0, 2)];
                for (const CoopPlayerInfo& p : st.players)
                    if (p.id == party.nextSeeker) who = p.name;
                ImGui::SetNextItemWidth(wide);
                if (beginCombo("##partyseeker", who.c_str())) {
                    for (int i = 0; i < 3; i++) {
                        if (ImGui::Selectable(kPartyNextNames[i], party.nextSeeker < 0 && party.nextRule == i)) machine.coopPartyNextSet = i, machine.coopPartySeekerSet = -1;
                        if (ImGui::IsItemHovered()) tip("%s", kPartyNextTips[i]);
                    }
                    ImGui::Separator();
                    for (const CoopPlayerInfo& p : st.players)
                        if (ImGui::Selectable((p.name + "##s" + std::to_string(p.id)).c_str(), party.nextSeeker == p.id)) machine.coopPartySeekerSet = p.id;
                    ImGui::EndCombo();
                }
                if (ImGui::IsItemHovered()) tip("Who seeks the next round: a player, or a rule");
            }
            ImGui::PopStyleColor();
        }
        if (party.phase) {
            static const char* phases[] = {"", "lobby", "loading the stage", "hiding", "seeking", "round over"};
            const std::string where = party.phase >= 2 ? party.mapName : party.host ? "next map: " + party.nextName : std::string();
            ImGui::TextColored(ImVec4(1.0f, 0.86f, 0.25f, 1.0f), "Hide and Seek: round %d, %s%s%s", party.round + (party.phase == 1 ? 1 : 0), phases[party.phase % 6],
                               where.empty() ? "" : ", ", where.c_str());
            if (party.host && party.phase == 1) {
                ImGui::SameLine();
                ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(0.05f, 0.10f, 0.26f, 1.0f));
                if (ImGui::Button("Start round")) machine.coopPartyStart = true;
                ImGui::PopStyleColor();
            }
        }
        if (ImGui::BeginTable("##players", 5, ImGuiTableFlags_SizingFixedFit)) {
            const float icon = 26 * ui;
            for (const CoopPlayerInfo& p : st.players) {
                ImGui::TableNextRow();
                ImGui::TableNextColumn();
                Machine::CoopTag t;
                t.character = p.characterId, t.toadColour = p.toadColour, t.yoshiColour = p.yoshiColour;
                const TagIcon& ic = tagIcon(machine, canvas, t);
                if (ic.tex) {
                    ImGui::Image(static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&ic.binding)), ImVec2(icon, icon));
                    ImGui::SameLine();
                }
                ImGui::AlignTextToFramePadding();
                const u8 role = party.phase >= 2 && p.id < kCoopMaxPlayers ? party.role[p.id] : 0;
                ImGui::TextUnformatted((p.name + (p.id == st.localId ? " (you)" : p.id == 0 ? " (host)" : "") + (role == 2 ? " [seeker]" : role == 1 ? " [hider]" : "") +
                                        (party.phase && p.id < kCoopMaxPlayers ? "  " + std::to_string(party.score[p.id]) + " pts" : ""))
                                           .c_str());
                ImGui::TableNextColumn();
                ImGui::AlignTextToFramePadding();
                ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "%s", characterInfo(p.characterId).name);
                ImGui::TableNextColumn();
                ImGui::AlignTextToFramePadding();
                ImGui::TextUnformatted(stageText(p).c_str());
                ImGui::TableNextColumn();
                ImGui::AlignTextToFramePadding();
                const int ping = p.id < kCoopMaxPlayers ? st.pings[p.id] : -1;
                if (p.id == st.localId) ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "-");
                else if (ping >= 0) ImGui::Text("%d ms", ping);
                else ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "?");
                ImGui::TableNextColumn();
                if (p.id != st.localId) {
                    ImGui::PushID(p.id);
                    ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(0.05f, 0.10f, 0.26f, 1.0f));
                    ImGui::BeginDisabled(p.galaxy.empty() || party.blocksWarp(p.id));  // (no warp to a hider for a seeker, to a seeker for a hider)
                    if (ImGui::Button("Warp")) machine.coopWarpTo = p.id;
                    ImGui::EndDisabled();
                    ImGui::BeginDisabled(p.galaxy.empty() || party.blocks(p.id));
                    // watch them (the camera follows their puppet; Tab or Stop comes back)
                    ImGui::SameLine();
                    const bool watching = machine.coopSpectate.load() == p.id || machine.coopSpectating.load() == p.id;
                    if (ImGui::Button(watching ? "Stop" : "Spectate")) machine.coopSpectate = watching ? -1 : p.id;
                    ImGui::PopStyleColor();
                    ImGui::EndDisabled();
                    ImGui::PopID();
                }
            }
            ImGui::EndTable();
        }
        if ((party.phase == 3 || party.phase == 4) && party.myRole) {
            // back to where this player started the round or touched a flag (a seeker once Seek begins, any time after a wait)
            const u64 now = static_cast<u64>(std::chrono::steady_clock::now().time_since_epoch() / std::chrono::milliseconds(1));
            std::string label = "Return";
            if (party.myRole == 1) label += " (" + std::to_string(party.returnsLeft) + " left)";
            else if (party.phase == 4 && now < party.returnReadyMs) label += " (" + std::to_string((party.returnReadyMs - now + 999) / 1000) + " s)";
            ImGui::AlignTextToFramePadding();
            ImGui::TextUnformatted(label.c_str());
            ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(0.05f, 0.10f, 0.26f, 1.0f));
            for (int to = 0; to <= party.flags; to++) {
                ImGui::SameLine();
                ImGui::PushID(to);
                if (ImGui::Button(to == 0 ? "Start" : ("Checkpoint " + std::to_string(to)).c_str())) machine.coopReturnTo = to;
                ImGui::PopID();
            }
            ImGui::PopStyleColor();
        }
    }
    if (gFont) ImGui::PopFont();
    ImGui::End();
    ImGui::PopStyleColor(6);
    ImGui::PopStyleVar(7);
}

void drawCoopNotices(ImDrawList* dl, Machine& machine, ImVec2 g0, ImVec2 g1) {
    const std::vector<std::string> notes = machine.coopNotices();
    if (notes.empty()) return;
    const float H = g1.y - g0.y, W = g1.x - g0.x;
    const float ui = H / 456.0f;
    ImFont* font = gFont ? gFont : ImGui::GetFont();
    const float size = 15 * ui;
    float y = g0.y + 54 * ui;
    for (const std::string& n : notes) {
        const ImVec2 ts = font->CalcTextSizeA(size, 1e9f, 0, n.c_str());
        const ImVec2 p0(g0.x + (W - ts.x) * 0.5f - 12 * ui, y), p1(g0.x + (W + ts.x) * 0.5f + 12 * ui, y + ts.y + 8 * ui);
        dl->AddRectFilled(p0, p1, IM_COL32(10, 22, 60, 210), (p1.y - p0.y) * 0.5f);
        dl->AddText(font, size, ImVec2(p0.x + 12 * ui, y + 4 * ui), IM_COL32(255, 255, 255, 255), n.c_str());
        y = p1.y + 6 * ui;
    }
}

void drawCoopChat(ImDrawList* dl, Machine& machine, ImVec2 g0, ImVec2 g1, bool& open) {
    struct Line {
        std::string name, text;
        int character;
        double at;
    };
    static std::deque<Line> lines;
    static char buf[CoopNet::kChatMaxBytes + 1];
    CoopNet& net = *machine.coopNet;
    const double now = ImGui::GetTime();
    const CoopStatus st = net.status();
    auto add = [&](u8 id, const std::string& text) {
        Line l{"?", text, 0, now};
        for (const CoopPlayerInfo& p : st.players)
            if (p.id == id) l.name = p.name, l.character = p.characterId;
        lines.push_back(std::move(l));
        while (lines.size() > 12) lines.pop_front();
    };
    std::vector<CoopNet::ChatMsg> in;
    net.takeChat(in);
    for (const CoopNet::ChatMsg& m : in) add(m.from, m.text);
    if (open && !net.active()) open = false;  // the session ended
    const float W = g1.x - g0.x, H = g1.y - g0.y;
    const float ui = H / 456.0f;
    ImFont* font = gFont ? gFont : ImGui::GetFont();
    const float size = 15 * ui, wrap = W * 0.45f;
    float y = g1.y - 14 * ui - (open ? 30 * ui : 0);
    // the newest at the bottom: the last 6 still shown, or every one while the box is open
    int shown = 0;
    for (auto it = lines.rbegin(); it != lines.rend() && (open || shown < 6); ++it) {
        const double age = now - it->at;
        if (!open && age > 10) continue;
        const float a = open || age < 8 ? 1.0f : static_cast<float>((10 - age) / 2);
        const std::string who = it->name + ": ";
        const float nameW = font->CalcTextSizeA(size, 1e9f, 0, who.c_str()).x;
        const ImVec2 ts = font->CalcTextSizeA(size, 1e9f, wrap, it->text.c_str());
        y -= ts.y + 6 * ui;
        shown++;
        dl->AddRectFilled(ImVec2(g0.x + 10 * ui, y), ImVec2(g0.x + 10 * ui + nameW + ts.x + 14 * ui, y + ts.y + 4 * ui), IM_COL32(10, 22, 60, static_cast<int>(170 * a)), 6 * ui);
        dl->AddText(font, size, ImVec2(g0.x + 17 * ui, y + 2 * ui), coopCharacterColour(it->character, static_cast<int>(255 * a)), who.c_str());
        dl->AddText(font, size, ImVec2(g0.x + 17 * ui + nameW, y + 2 * ui), IM_COL32(255, 255, 255, static_cast<int>(255 * a)), it->text.c_str(), nullptr, wrap);
        y -= 2 * ui;
    }
    if (!open) {
        buf[0] = 0;
        return;
    }
    ImGui::SetNextWindowPos(ImVec2(g0.x + 10 * ui, g1.y - 12 * ui), ImGuiCond_Always, ImVec2(0.0f, 1.0f));
    ImGui::SetNextWindowSize(ImVec2(W * 0.45f, 0));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(4 * ui, 4 * ui));
    ImGui::PushStyleVar(ImGuiStyleVar_FrameRounding, 6 * ui);
    ImGui::PushStyleColor(ImGuiCol_WindowBg, ImGui::ColorConvertU32ToFloat4(kPanel));
    ImGui::PushStyleColor(ImGuiCol_FrameBg, ImVec4(1, 1, 1, 0.16f));
    ImGui::PushStyleColor(ImGuiCol_Text, ImGui::ColorConvertU32ToFloat4(kInk));
    ImGui::Begin("##coopchat", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoNav);
    if (gFont) ImGui::PushFont(gFont);
    ImGui::SetWindowFontScale(gFont ? ui * 15.0f / gFont->FontSize : ui);
    ImGui::SetNextItemWidth(-FLT_MIN);
    ImGui::SetKeyboardFocusHere();
    const bool enter = ImGui::InputText("##chat", buf, sizeof(buf), ImGuiInputTextFlags_EnterReturnsTrue);
    if (gFont) ImGui::PopFont();
    ImGui::End();
    ImGui::PopStyleColor(3);
    ImGui::PopStyleVar(2);
    if (enter || ImGui::IsKeyPressed(ImGuiKey_Escape, false)) {
        const std::string text = enter ? buf : "";
        buf[0] = 0, open = false;
        if (!text.empty() && text.find_first_not_of(' ') != std::string::npos) {
            net.sendChat(text);
            add(st.localId, text);
        }
    }
}

void drawCoopRaceScoreboard(ImDrawList* dl, Machine& machine, GpuCanvas& canvas, ImVec2 g0, ImVec2 g1) {
    const CoopStatus st = machine.coopNet->status();
    if (machine.coopNet->rules().sharedStars || st.players.size() < 2) return;
    std::vector<CoopPlayerInfo> rows = st.players;
    // in the menus (no stage) there is nothing to race for
    for (const CoopPlayerInfo& p : rows)
        if (p.id == st.localId && p.galaxy.empty()) return;
    std::stable_sort(rows.begin(), rows.end(), [](const CoopPlayerInfo& a, const CoopPlayerInfo& b) { return a.stars > b.stars; });
    const float W = g1.x - g0.x, H = g1.y - g0.y;
    const float ui = H / 456.0f;
    ImFont* font = gFont ? gFont : ImGui::GetFont();
    const float size = 15 * ui, rowH = 26 * ui, pad = 8 * ui, icon = 22 * ui, starR = 7 * ui;
    float nameW = 0;
    for (const CoopPlayerInfo& p : rows) nameW = std::max(nameW, font->CalcTextSizeA(size, 1e9f, 0, p.name.c_str()).x);
    const float w = pad * 4 + icon + nameW + starR * 2 + 6 * ui + font->CalcTextSizeA(size, 1e9f, 0, "000").x;
    const ImVec2 p0(g1.x - w - 10 * ui, g0.y + H * 0.5f - rows.size() * rowH * 0.5f - pad), p1(g1.x - 10 * ui, p0.y + rows.size() * rowH + pad * 2);
    dl->AddRectFilled(p0, p1, IM_COL32(10, 22, 60, 200), 10 * ui);
    float y = p0.y + pad;
    for (const CoopPlayerInfo& p : rows) {
        if (p.id == st.localId) dl->AddRectFilled(ImVec2(p0.x + 3 * ui, y), ImVec2(p1.x - 3 * ui, y + rowH), IM_COL32(255, 255, 255, 40), 7 * ui);
        Machine::CoopTag t;
        t.character = p.characterId, t.toadColour = p.toadColour, t.yoshiColour = p.yoshiColour;
        const TagIcon& ic = tagIcon(machine, canvas, t);
        const float midY = y + rowH * 0.5f;
        if (ic.tex)
            dl->AddImage(static_cast<ImTextureID>(reinterpret_cast<std::intptr_t>(&ic.binding)), ImVec2(p0.x + pad, midY - icon * 0.5f), ImVec2(p0.x + pad + icon, midY + icon * 0.5f));
        else
            dl->AddCircleFilled(ImVec2(p0.x + pad + icon * 0.5f, midY), icon * 0.4f, coopCharacterColour(p.characterId));
        dl->AddText(font, size, ImVec2(p0.x + pad * 2 + icon, midY - size * 0.5f), IM_COL32(255, 255, 255, 255), p.name.c_str());
        // a star (five points) and the count
        const float sx = p1.x - pad - font->CalcTextSizeA(size, 1e9f, 0, "000").x - 6 * ui - starR;
        ImVec2 pts[10];
        for (int i = 0; i < 10; i++) {
            const float a = -1.5708f + i * 0.62832f, r = i % 2 ? starR * 0.45f : starR;
            pts[i] = ImVec2(sx + std::cos(a) * r, midY + std::sin(a) * r);
        }
        dl->AddConvexPolyFilled(pts, 10, IM_COL32(255, 214, 40, 255));
        dl->AddText(font, size, ImVec2(sx + starR + 6 * ui, midY - size * 0.5f), IM_COL32(255, 255, 255, 255), std::to_string(p.stars).c_str());
        y += rowH;
    }
}

void drawCoopPartyHud(ImDrawList* dl, Machine& machine, ImVec2 g0, ImVec2 g1) {
    const Machine::CoopPartyView v = machine.coopPartyView();
    if (v.phase < 1) return;
    const CoopStatus st = machine.coopNet->status();
    const float W = g1.x - g0.x, H = g1.y - g0.y;
    const float ui = H / 456.0f;
    ImFont* font = gFont ? gFont : ImGui::GetFont();
    const u64 now = static_cast<u64>(std::chrono::steady_clock::now().time_since_epoch() / std::chrono::milliseconds(1));
    const int secs = v.endMs > now ? static_cast<int>((v.endMs - now + 999) / 1000) : 0;
    char clock[16];
    std::snprintf(clock, sizeof clock, "%d:%02d", secs / 60, secs % 60);
    static u64 endSeen = 0;  // when this round's end came (its scoreboard waits for the race's words)
    if (v.phase != 5) endSeen = 0;
    else if (!endSeen) endSeen = now;
    auto centred = [&](const std::string& text, float size, float y, ImU32 col) {
        const ImVec2 ts = font->CalcTextSizeA(size, 1e9f, 0, text.c_str());
        dl->AddText(font, size, ImVec2(g0.x + (W - ts.x) * 0.5f + 1.5f * ui, y + 1.5f * ui), IM_COL32(0, 0, 0, 200), text.c_str());
        dl->AddText(font, size, ImVec2(g0.x + (W - ts.x) * 0.5f, y), col, text.c_str());
    };
    if (v.phase == 1) {
        centred(v.host ? "Hide and Seek (" + v.nextName + "): hold Tab and press Start round" : std::string("Hide and Seek: waiting for the host to start a round"), 16 * ui, g0.y + 10 * ui,
                IM_COL32(255, 235, 120, 255));
        return;
    }
    if (v.phase == 2) {
        centred("Loading " + (v.mapName.empty() ? std::string("the round") : v.mapName) + "...", 22 * ui, g0.y + 10 * ui, IM_COL32(255, 255, 255, 255));
        return;
    }
    if (v.phase == 5) {
        // the round is over: who won, then each player's round (catches, or how long they stayed free), the
        // points it gave and the party's total, best first; how points come under it. Who won is PartyResult's
        // (the race's words, up the middle) when it draws: the board then comes a moment later, under them
        const bool race = partyResultDrawn();
        if (partyBoardDrawn() || (race && now < endSeen + 1300)) return;
        const float size = 17 * ui, small = 13 * ui, rowH = 23 * ui, pad = 16 * ui, gap = 18 * ui;
        std::vector<CoopPlayerInfo> rows = st.players;
        std::stable_sort(rows.begin(), rows.end(), [&](const CoopPlayerInfo& a, const CoopPlayerInfo& b) { return v.score[a.id % kCoopMaxPlayers] > v.score[b.id % kCoopMaxPlayers]; });
        auto result = [&](int id) {
            const u16 f = v.freeSecs[id];
            const int n = v.catches[id];
            const std::string got = n == 1 ? "1 catch" : std::to_string(n) + " catches";
            if (f == 0xFFFF) return std::string("never caught!");
            if (f == 0) return n ? got : std::string("no catches");
            char b[48];
            std::snprintf(b, sizeof b, "caught at %d:%02d", (f - 1) / 60, (f - 1) % 60);
            return std::string(b) + (n ? ", " + got : "");
        };
        auto textW = [&](const std::string& t, float sz) { return font->CalcTextSizeA(sz, 1e9f, 0, t.c_str()).x; };
        float nameW = 0, resW = 0;
        for (const CoopPlayerInfo& p : rows) nameW = std::max(nameW, textW(p.name, size)), resW = std::max(resW, textW(result(p.id % kCoopMaxPlayers), size));
        const std::string legend = "Catch +3     Every 30 s free +1     Never caught +5";
        const float numW = textW("+000", size), totW = textW("000", size);
        const float w = std::max({300 * ui, pad * 2 + nameW + gap + resW + gap + numW + gap + totW, textW(legend, small) + pad * 2});
        const float head = race ? 22 * ui : 64 * ui, h = head + rows.size() * rowH + 30 * ui;
        const float top = race ? std::min(g0.y + H * 0.58f, g1.y - 8 * ui - h) : g0.y + H * 0.5f - h * 0.5f;
        const ImVec2 p0(g0.x + (W - w) * 0.5f, top), p1(p0.x + w, p0.y + h);
        dl->AddRectFilled(p0, p1, v.winner == 1 ? IM_COL32(90, 12, 12, 225) : IM_COL32(12, 70, 30, 225), 14 * ui);
        if (!race) {
            const float ts = 30 * ui;
            const std::string title = !v.result.empty() ? v.result : v.winner == 1 ? "SEEKERS WIN!" : "HIDERS WIN!";
            dl->AddText(font, ts, ImVec2(p0.x + (w - textW(title, ts)) * 0.5f, p0.y + 10 * ui), IM_COL32(255, 235, 120, 255), title.c_str());
        }
        float y = p0.y + head - 10 * ui;
        const u16 best = rows.empty() ? 0 : v.score[rows.front().id % kCoopMaxPlayers];
        for (const CoopPlayerInfo& p : rows) {
            const int id = p.id % kCoopMaxPlayers;
            const ImU32 col = v.role[id] == 2 ? IM_COL32(255, 120, 110, 255) : IM_COL32(150, 240, 160, 255);
            float x = p0.x + pad;
            dl->AddText(font, size, ImVec2(x, y), col, p.name.c_str());
            x += nameW + gap;
            const std::string res = result(id);
            dl->AddText(font, size, ImVec2(x, y), IM_COL32(230, 230, 230, 255), res.c_str());
            const std::string plus = "+" + std::to_string(v.gain[id]), tot = std::to_string(v.score[id]);
            dl->AddText(font, size, ImVec2(p1.x - pad - totW - gap - textW(plus, size), y), IM_COL32(255, 235, 120, 255), plus.c_str());
            dl->AddText(font, size, ImVec2(p1.x - pad - textW(tot, size), y), v.score[id] == best && best > 0 ? IM_COL32(255, 215, 60, 255) : IM_COL32(255, 255, 255, 255), tot.c_str());
            y += rowH;
        }
        dl->AddText(font, small, ImVec2(p0.x + (w - textW(legend, small)) * 0.5f, p1.y - 24 * ui), IM_COL32(210, 210, 210, 230), legend.c_str());
        return;
    }
    if (partyClockDrawn()) {
        // the clock (and a blinded seeker's black screen) in the game's look: PartyClock, on the canvas. Here
        // only what is on and who is left, at the top
        if (v.phase == 3 && v.myRole == 2) return;
        centred(std::string(v.phase == 3 ? "HIDE" : "SEEK") + "   " + (v.myRole == 2 ? "You seek" : v.myRole == 1 ? "You hide" : "Watching") + "   Hiders left: " + std::to_string(v.hidersLeft),
                15 * ui, g0.y + 8 * ui, v.phase == 3 ? IM_COL32(120, 240, 150, 255) : IM_COL32(255, 150, 140, 255));
        return;
    }
    if (v.phase == 3 && v.myRole == 2) {
        // a seeker waits blind while the hiders hide
        dl->AddRectFilled(g0, g1, IM_COL32(0, 0, 8, 250));
        centred(clock, 110 * ui, g0.y + H * 0.5f - 90 * ui, IM_COL32(255, 255, 255, 255));
        centred("Hiders are hiding...", 26 * ui, g0.y + H * 0.5f + 40 * ui, IM_COL32(255, 120, 110, 255));
        return;
    }
    // the top centre: a clock in the look of the game's comet timer (a clock and mm:ss, white, yellow in the
    // last minute, red and pulsing in the last ten seconds), what is on, and who is left
    const bool hide = v.phase == 3;
    const float pulse = secs <= 10 ? 1.0f + 0.12f * std::sin(static_cast<float>(now % 1000) * 0.0062832f) : 1.0f;
    const ImU32 col = secs <= 10 ? IM_COL32(255, 70, 60, 255) : secs <= 60 ? IM_COL32(255, 220, 60, 255) : IM_COL32(255, 255, 255, 255);
    const float size = 30 * ui * pulse;
    const ImVec2 ts = font->CalcTextSizeA(size, 1e9f, 0, clock);
    const float iconR = size * 0.45f, gap = 8 * ui, w = iconR * 2 + gap + ts.x + 24 * ui, h = size + 10 * ui;
    const ImVec2 p0(g0.x + (W - w) * 0.5f, g0.y + 8 * ui), p1(p0.x + w, p0.y + h);
    dl->AddRectFilled(p0, p1, IM_COL32(10, 22, 60, 215), h * 0.5f);
    dl->AddRect(p0, p1, col, h * 0.5f, 0, 2 * ui);
    const ImVec2 ic(p0.x + 12 * ui + iconR, (p0.y + p1.y) * 0.5f);
    dl->AddCircle(ic, iconR, col, 0, 2.5f * ui);
    dl->AddLine(ic, ImVec2(ic.x, ic.y - iconR * 0.65f), col, 2.5f * ui);
    dl->AddLine(ic, ImVec2(ic.x + iconR * 0.5f, ic.y), col, 2.5f * ui);
    dl->AddText(font, size, ImVec2(ic.x + iconR + gap, p0.y + (h - ts.y) * 0.5f), col, clock);
    centred(std::string(hide ? "HIDE" : "SEEK") + "   " + (v.myRole == 2 ? "You seek" : v.myRole == 1 ? "You hide" : "Watching") + "   Hiders left: " + std::to_string(v.hidersLeft), 15 * ui, p1.y + 4 * ui,
            hide ? IM_COL32(120, 240, 150, 255) : IM_COL32(255, 150, 140, 255));
}

Canvas2D::Texture* coopPlayerIconTexture(Machine& machine, GpuCanvas& canvas, const CoopPlayerInfo& player) {
    Machine::CoopTag t;
    t.character = player.characterId, t.toadColour = player.toadColour, t.yoshiColour = player.yoshiColour;
    return tagIcon(machine, canvas, t).tex;
}

void releaseCoopTagIcons(GpuCanvas& canvas) {
    for (auto& [c, t] : gTagIcons) canvas.destroyTexture(t.tex);
    gTagIcons.clear();
}

}  // namespace g2c
