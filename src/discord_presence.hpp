#pragma once

// Discord Rich Presence: the player's Discord profile shows what they play ("Cosmic Co-op",
// the galaxy, hosting or in co-op, 2/4 players), and a co-op room with a room code can be joined
// from Discord: the Join / Ask to Join button on the profile, or "Invite to play" in a chat.
//
// It talks to the Discord app on this PC through its local pipe (\\.\pipe\discord-ipc-N), on a
// thread of its own: nothing waits for Discord, and nothing happens when Discord isn't running.
// The room code is the join secret (Discord only hands it to people who may join); the party id
// is a hash of it.

#include <string>

namespace g2c {

struct DiscordActivity {
    std::string details;    // first line: "World 1 · Yoshi Star Galaxy", "In the menus"
    std::string state;      // second line: the star, "Playing solo", "Hosting co-op", ...
    std::string hover;      // the picture's tooltip ("": "Cosmic Co-op")
    int partySize = 0;      // 0: no party shown
    int partyMax = 0;
    std::string roomCode;   // "": no Join button
    long long startUnix = 0;  // "elapsed" since then (seconds since 1970), 0 none
    long long endUnix = 0;    // a countdown to then instead (0 none)
    bool operator==(const DiscordActivity&) const = default;
};

namespace discord {

// The Discord application's id (CMake G2C_DISCORD_APP_ID, or G2C_DISCORD_APP_ID in the
// environment for testing). "" turns it all off.
std::string appId();

// Starts the thread (once). Registers this executable as the game Discord starts for a Join.
void start();
void stop();
// Off: the status is cleared and joins are ignored (Settings: "Show on Discord").
void setEnabled(bool on);
// What the profile shows; sent when it changes (Discord allows a few updates a minute).
void setActivity(const DiscordActivity& a);
// A room code someone joined from Discord, once ("" none).
std::string takeJoin();

}  // namespace discord
}  // namespace g2c
