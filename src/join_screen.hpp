#pragma once

// The screen shown while joining a co-op session (Join Co-op's wait, then the game starting on the
// host's save): a moving galaxy sky, the logo, the characters, and a bar with tips, the connection
// state and the session's player slots, and a loading ring at the bottom right.
// Pictures come from data/loading (sky and character renders) and the Cosmic Co-op logo built from
// the player's own disc (LogoResourceManager); without them it draws gradients and shapes instead.

#include <imgui.h>

#include <filesystem>
#include <string>
#include <vector>

namespace g2c {

class GpuCanvas;
class Machine;

struct JoinScreenPlayer {
    std::string name;
    int character = 0, toadColour = 0, yoshiColour = 0;
    bool ready = true;
};

struct JoinScreenState {
    std::string status;                    // "Connecting to the Galactic Lobby...", or what went wrong
    bool error = false;                    // status is an error: no loading ring
    std::vector<JoinScreenPlayer> players;  // the session's players, this one included
    int maxPlayers = 0;                     // slots shown (0: unknown yet)
    int heroCharacter = 0;                  // this player's character, in the middle
    float progress = -1;                    // 0..1, or < 0 for none
    std::vector<std::string> tips;          // empty: the built-in tips
};

// Draws the whole screen into `dl` over p0..p1. `machine` (may be null) gives the players' icons;
// `bold` and `body` are the fonts (null: ImGui's).
void drawJoinScreen(ImDrawList* dl, GpuCanvas& canvas, Machine* machine, ImFont* bold, ImFont* body,
                    const std::filesystem::path& dataDir, const std::filesystem::path& logoPng,
                    ImVec2 p0, ImVec2 p1, const JoinScreenState& s);

}  // namespace g2c
