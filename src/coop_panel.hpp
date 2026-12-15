#pragma once

// The main menu's Host Co-op and Join Co-op: a page over the title for the player's name and the
// port and player limit (host) or the host's address (join), with who is connected. Its button
// starts the session and the game together.
// Drawn with ImGui, since it takes typed text (names and addresses). Also the name tags drawn above
// the other players in play.

#include "canvas2d.hpp"
#include "coop_net.hpp"
#include "launcher_settings.hpp"
#include "save_picker.hpp"
#include "title_menu.hpp"

#include <imgui.h>

#include <vector>

namespace g2c {

class Machine;
class GpuCanvas;

class CoopPanel {
public:
    void open(int tab);  // 0 Host, 1 Join
    // The font for the page and the name tags (the system UI font); nullptr keeps ImGui's own.
    static void setFont(ImFont* font);
    void close() { mOpen = false; }
    bool isOpen() const { return mOpen; }
    // Once after "Host and play" / "Join and play" (or "Play"): 1 host (in settings.lastProfile),
    // 2 join; 0 otherwise.
    int takePlay() { const int p = mPlay; mPlay = 0; return p; }
    // Draws the panel inside the game view [g0, g1] (ImGui points). Returns true when the settings
    // changed (to be saved). Starting or ending a session goes straight to `net`. Hosting picks a
    // save profile (settings.lastProfile) from `profiles`.
    bool frame(const MenuInput& in, LauncherSettings& settings, CoopNet& net, SaveProfiles& profiles, ImVec2 g0, ImVec2 g1);
    SaveList& saveList() { return mSaves; }

private:
    bool mOpen = false;
    int mPlay = 0;
    SaveList mSaves;
    RoomBrowser mBrowser;  // Join Co-op's public sessions
    bool mFocusName = false;
    int mTab = 0;
    bool mSelectTab = false;  // select mTab's tab on the next frame
    char mName[kCoopNameLen] = {};
    char mAddress[64] = {};
    char mRelay[256] = {};  // the room server(s): LauncherSettings::relayServer
    int mPort = kCoopDefaultPort;
    int mMax = 4;
    bool mLoaded = false;
};

// The other players' name tags over the game picture [g0, g1] (ImGui points), each with their
// character's head icon (made on `canvas` the first time it is needed).
void drawCoopTags(ImDrawList* dl, Machine& machine, GpuCanvas& canvas, ImVec2 g0, ImVec2 g1);
// Hide and Seek (coop_party.cpp): the timer and who is left at the top, the seekers' dark screen in the hide
// time, and the scoreboard when a round is over
void drawCoopPartyHud(ImDrawList* dl, Machine& machine, ImVec2 g0, ImVec2 g1);
// A player's head icon as a canvas texture (made the first time; null: none)
Canvas2D::Texture* coopPlayerIconTexture(Machine& machine, GpuCanvas& canvas, const CoopPlayerInfo& player);
// The co-op player list (shown while its key, Tab, is held): everyone in the session, their
// character, where they are and their ping, with a warp to each (Machine::coopWarpTo).
void drawCoopPlayerList(Machine& machine, GpuCanvas& canvas, ImVec2 g0, ImVec2 g1);
// The shared world's notices ("<name> got the star!"), at the top of the game picture.
void drawCoopNotices(ImDrawList* dl, Machine& machine, ImVec2 g0, ImVec2 g1);
// The text chat: the last lines at the bottom left of the picture (each fades after 10 s; all show while `open`), and
// while `open` a one-line box that takes the keyboard. Enter sends and closes it, Esc closes; `open` is cleared then.
// Also takes in the lines received. The game must not see the keyboard while it is open (main.cpp).
void drawCoopChat(ImDrawList* dl, Machine& machine, ImVec2 g0, ImVec2 g1, bool& open);
// In Stars = Race, the right edge of the picture lists every player's stars of this session, most first.
void drawCoopRaceScoreboard(ImDrawList* dl, Machine& machine, GpuCanvas& canvas, ImVec2 g0, ImVec2 g1);
// Frees the tags' icons (before the canvas goes).
void releaseCoopTagIcons(GpuCanvas& canvas);

// A character's tag colour (characters.hpp order).
ImU32 coopCharacterColour(int character, int alpha = 255);
// A galaxy as the public room list shows it ("Starship", "Yosshi Home"; "in the menus" for none).
std::string coopStageName(const std::string& galaxy);

}  // namespace g2c
