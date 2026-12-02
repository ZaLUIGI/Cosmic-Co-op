#include "coop_panel.hpp"

#include "characters.hpp"
#include "gpu_canvas.hpp"
#include "machine.hpp"

#include <SDL3/SDL_clipboard.h>

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <map>
#include <string>

namespace g2c {

namespace {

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
    ImGui::SetNextWindowFocus();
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
        const float half = size.x * 0.52f;  // the second setting of a line
        // the session's rules: whose stage everyone plays, and whose stars count
        ImGui::BeginDisabled(live);
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted("Mode");
        ImGui::SameLine(110 * ui);
        ImGui::TextUnformatted("Co-op");
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Everyone goes wherever they like, and the World Map shows where each friend is");
        // players touching each other: off, bouncing off a teammate's head, or also pushing (PvP)
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted("Bumping");
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("What happens when players run into each other");
        ImGui::SameLine(110 * ui);
        int touch = std::clamp(settings.coopInteraction, 0, 2);
        if (ImGui::RadioButton("Off", &touch, 0)) settings.coopInteraction = 0, changed = true;
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Players pass through each other");
        ImGui::SameLine();
        if (ImGui::RadioButton("Bounce", &touch, 1)) settings.coopInteraction = 1, changed = true;
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Jump on a friend's head to bounce higher");
        ImGui::SameLine();
        if (ImGui::RadioButton("Push", &touch, 2)) settings.coopInteraction = 2, changed = true;
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Bounce, and spins or ground pounds knock friends away (no damage)");
        ImGui::SameLine(half);
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted("Stars");
        ImGui::SameLine(half + 80 * ui);
        int stars = settings.coopSharedStars ? 0 : 1;
        if (ImGui::RadioButton("Shared", &stars, 0)) settings.coopSharedStars = true, changed = true;
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("One player gets a star, everyone gets it");
        ImGui::SameLine();
        if (ImGui::RadioButton("Race", &stars, 1)) settings.coopSharedStars = false, changed = true;
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Only the player who grabs a star gets it");
        ImGui::EndDisabled();
        // listed on everyone's Join page (the relay's public list); can change while hosting
        ImGui::BeginDisabled(settings.coopDirectIp);
        bool pub = settings.coopPublic && !settings.coopDirectIp;
        if (ImGui::Checkbox("Show in public list", &pub)) settings.coopPublic = pub, net.setPublic(pub), changed = true;
        ImGui::EndDisabled();
        if (live && st.room != CoopStatus::RoomState::None) roomStatusLine(net, st, true, fs);
        if (button(live ? "Play" : "Host", 170 * ui)) {
            CoopRules rules;
            rules.sharedCampaign = 0, rules.sharedStars = settings.coopSharedStars ? 1 : 0;
            rules.interaction = static_cast<u8>(std::clamp(settings.coopInteraction, 0, 2));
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
                dl->AddText(ImVec2(at.x + 6 * ui, at.y), IM_COL32(235, 242, 255, 255), r.host.empty() ? "?" : r.host.c_str());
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
            if (ImGui::IsItemHovered()) ImGui::SetTooltip("For LAN play: friends type your IP address and port %d in their Room code box.", mPort);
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
            ImGui::SetTooltip("Where room codes and public sessions are looked up. Leave the default unless your group runs its own (see the Room Server folder).");
        if (ImGui::Checkbox("Run a room server on this PC", &settings.roomServerHere)) {
            if (settings.roomServerHere) { if (roomServerStart(27016)) routerOpen(27016); }
            else roomServerStop(), routerClose(27016);
            changed = true;
        }
        if (ImGui::IsItemHovered())
            ImGui::SetTooltip("For a group that wants its own room server: your friends put this PC's address in their Room server box (see the Room Server folder).");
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
    for (const Machine::CoopTag& t : tags) {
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
        dl->AddRect(p0, p1, coopCharacterColour(t.character, alpha), h * 0.5f, 0, 2 * ui * k);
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
    ImGui::SetWindowFontScale(fs * 1.25f);
    ImGui::TextUnformatted("Players");
    ImGui::SetWindowFontScale(fs);
    if (st.players.empty()) {
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "Not in an online session (Host Co-op / Join Co-op on the main menu).");
    } else {
        const CoopRules& rules = net.rules();
        ImGui::SameLine();
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "%s, stars %s, bumping %s", "Co-op", rules.sharedStars ? "shared" : "race",
                           rules.interaction == 2 ? "push" : rules.interaction ? "bounce" : "off");
        if (!st.roomCode.empty() || st.room != CoopStatus::RoomState::None) {
            // the room code to send to friends, or where the room server stands
            if (st.room == CoopStatus::RoomState::Ready || st.room == CoopStatus::RoomState::None) ImGui::SameLine();
            roomStatusLine(net, st);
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
                ImGui::TextUnformatted((p.name + (p.id == st.localId ? " (you)" : p.id == 0 ? " (host)" : "")).c_str());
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
                    ImGui::BeginDisabled(p.galaxy.empty());
                    ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(0.05f, 0.10f, 0.26f, 1.0f));
                    if (ImGui::Button("Warp")) machine.coopWarpTo = p.id;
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

void releaseCoopTagIcons(GpuCanvas& canvas) {
    for (auto& [c, t] : gTagIcons) canvas.destroyTexture(t.tex);
    gTagIcons.clear();
}

}  // namespace g2c
