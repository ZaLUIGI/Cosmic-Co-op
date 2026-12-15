#pragma once

// Online co-op: the network session (ENet over UDP). One player hosts, the others join; the host
// relays everything between them (a star), so a joining player needs only the host's address.
//
// Channels:
//   0 (reliable)              hello / welcome, players joining and leaving, each player's name,
//                             character and the stage they are in (galaxy name and scenario)
//   1 (unreliable, sequenced) PlayerState, 60 times a second: where a player is and the pose of
//                             the model they show (coop_players.cpp)
//   2 (reliable)              the shared world (coop_world.cpp): the host's stage, switches,
//                             stars, defeated actors, late joiners' snapshots. CoopNet carries
//                             these as opaque events (from, to, payload); the host relays them
//   3 (reliable)              bosses (a later phase)
//
// Threads: poll() and everything that reads remote players run on the guest thread (once per VI
// frame from Machine::run and from the hooks in coop_players.cpp). The frontend asks for a host,
// a join or a disconnect through request*(), which only queue the request, and reads status().

#include "cpu.hpp"
#include "qol.hpp"

#include <array>
#include <atomic>
#include <cstdint>
#include <deque>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

typedef struct _ENetHost ENetHost;
typedef struct _ENetPeer ENetPeer;
typedef struct _ENetEvent ENetEvent;

namespace g2c {

constexpr int kCoopDefaultPort = 27015;
constexpr int kCoopMaxPlayers = 16;
constexpr int kCoopMaxParts = 8;       // models per player (a costume, or Mario's body, face and hands; Yoshi and his hands)
constexpr int kCoopMaxJoints = 160;    // joints per model
constexpr int kCoopNameLen = 24;       // player name, NUL included
constexpr int kCoopModsLen = 240;      // CoopPlayerInfo::mods
constexpr int kCoopArchiveLen = 32;    // model archive name (ObjectData/<name>.arc), NUL included
constexpr int kCoopGalaxyLen = 48;     // stage name, NUL included
// Limits on what a peer can make this copy hold: the biggest packet ENet reassembles (a save is at most
// 1 MiB), a world event's payload, and the bytes of world events waiting to be taken.
constexpr std::size_t kCoopMaxPacket = (1u << 20) + 64 * 1024;
constexpr std::size_t kCoopMaxWorldPayload = 64 * 1024;
constexpr std::size_t kCoopMaxWorldQueueBytes = 4 * 1024 * 1024;
constexpr u32 kCoopProtocol = 27;  // 27: Hide and Seek (kMsgParty, kMsgPartyReq, kMsgPartyEvent) and the text chat (kMsgChat); 26: each player's stars this session (the Race scoreboard); 25: each player's mods in CoopPlayerInfo; 24: flip panels, chests and keys, Bullet Bill drivers; 23: kMsgQol (the host's gameplay options apply to everyone)
                                     // 22: kWorldStarKept (Odyssey mode / non-stop Green Stars in co-op)
                                     // 21: character 5 is Princess Luigi (was Cosmic Mario); suits and costume copies on puppets
constexpr u8 kCoopEveryone = 0xFF;
constexpr float kCoopBubbleRise = 70.0f;  // a player's middle above their feet (a bubble's reach is measured from it)  // a world event's `to`: every other player

enum class CoopChannel : u8 { Session = 0, State = 1, World = 2, Actors = 3, Count = 4 };

// actionFlags in PlayerState
enum CoopAction : u8 { kCoopSpinning = 1, kCoopRidingYoshi = 2, kCoopCrouching = 4, kCoopInAir = 8, kCoopSwimming = 16, kCoopGroundPound = 32, kCoopBubble = 64 };

// One joint of a model, relative to the player's base matrix: rotation (unit quaternion, x y z w
// times 32767), translation (units times 16) and scale per axis (times 4096).
struct CoopJoint {
    s16 q[4];
    s16 t[3];
    u16 s[3];
};
static_assert(sizeof(CoopJoint) == 20);

struct CoopPart {
    std::string archive;            // the model's archive (its skeleton must match the puppet's)
    std::vector<CoopJoint> joints;  // the model's joint matrices, in J3D's order
    u8 select = 0xFF;               // a face or a hand: which of its joints 1..n shows, minus one (0xFF: none)
    u64 hidden = 0;                 // its shapes hidden now (bit i: the i-th, joint by joint, material by material)
};

// A sound Mario (or the Yoshi he rides) started: MR::startSound (one shot) or MR::startLevelSound
// (held: started again every frame it lasts), with the call's other arguments. `tick` is the state
// that first carried it: one-shot sounds ride along in the next two states as well, in case one is
// lost, and the receiver takes each tick's sounds once.
struct CoopSound {
    u32 tick = 0;
    u32 id = 0;       // JAISoundID
    u8 level = 0;     // 1: held (started every frame); 2: a one-shot one still playing (coop_players.cpp)
    s32 arg[3] = {-1, -1, -1};
};
constexpr int kCoopMaxSounds = 24;  // in one state

// A player's state for one frame.
struct PlayerState {
    u8 playerId = 0;
    u32 tick = 0;          // the sender's VI frame
    u8 characterId = 0;    // characters.hpp: Character
    u8 powerUpId = 0;      // MarioActor's player mode (2 Fire, 4 Bee, 5 Spring, 6 Boo, 10 Yoshi, ...)
    u8 actionFlags = 0;    // CoopAction bits
    u8 faceVariant = 0;    // which of the face model's expressions shows (MarioActor +0xF3C)
    float pos[3] = {};     // the base matrix's translation
    float vel[3] = {};     // units per frame
    float rotQuat[4] = {0, 0, 0, 1};  // the base matrix's rotation (x y z w)
    float scale = 1;       // the base matrix's scale
    u32 bckAnimHash = 0;   // Mario's animation playing (coopAnimHash of its name; 0 unknown)
    float bckFrame = 0;    // and its frame
    std::vector<CoopPart> parts;
    std::vector<CoopSound> sounds;  // started this frame (and the last two, see CoopSound)
};

// A player as everyone knows them.
struct CoopPlayerInfo {
    u8 id = 0;
    bool present = false;
    std::string name;
    u8 characterId = 0;
    std::string galaxy;  // the stage they are in ("" on the title screen, the file select, ...)
    s32 scenario = 0;
    // The players (bits by id) this one shows with a spare Mario puppet, as they have no model of
    // their own there yet: each of them adds Mario's body and face to what it sends.
    u32 standIns = 0;
    // Their colour choices (Qol::ToadColor, Qol::YoshiColor), for their puppet and tag icon.
    u8 toadColour = 0, yoshiColour = 0;
    // The character they chose (characterId is the one shown: Luigi is Mario until the game plays
    // him), for their co-op bubble's colour and size: Luigi's is green from the start.
    u8 bubbleCharacter = 0;
    // The mods they have on (mods.hpp modNames: names '|'-separated, in order), once their info came.
    std::string mods;
    bool modsKnown = false;
    // The stars they got since this session began (the Race scoreboard), told with the rest of their
    // info so it reaches everyone wherever they are, and a player who joins later sees it too.
    u16 stars = 0;
};

// An animation name as PlayerState::bckAnimHash carries it (FNV-1a; never 0).
inline u32 coopAnimHash(const std::string& name) {
    u32 h = 2166136261u;
    for (unsigned char c : name) h = (h ^ c) * 16777619u;
    return h ? h : 1;
}

// Yoshi in a player's colour (Qol::YoshiColor order, kYoshiColours) for a co-op puppet: a copy of his model,
// repainted, that the launcher writes to a patch root (src/coop_yoshi_patch.cpp): every model made
// from one archive shares its textures, so each colour needs its own.
inline std::string coopYoshiArchive(int colour) {
    return std::string("CoopYoshi") + static_cast<char>('0' + colour / 10) + static_cast<char>('0' + colour % 10);
}

// Yoshi's hands (YoshiHandL / YoshiHandR, models of their own) in a player's colour, as his body.
inline std::string coopYoshiHandArchive(bool right, int colour) {
    return std::string(right ? "CoopYoshiHandR" : "CoopYoshiHandL") + static_cast<char>('0' + colour / 10) + static_cast<char>('0' + colour % 10);
}

// Mario's and Luigi's models for puppets, in copies of their own (ObjectData/Coop<name>.arc, written
// by the launcher beside the Yoshi copies): sharing the player's own model data, a puppet's face and
// hands were dressed in a body the game later freed (a switch to Luigi and back), and its body came
// out black.
// (and the rides a puppet shows under its player: a Star Ball, a Fluzzard; sharing the stage's own
// model data, the two were drawn at one place, one of them missing)
// (and the water cannon's bubble, WaterBullet: a player in a co-op bubble floats in one)
inline const char* const kCoopBodyArchives[] = {"Mario", "MarioFace", "MarioHandL", "MarioHandR", "Luigi", "LuigiFace", "Tamakoro", "GliBird", "WaterBullet",
                                               "Kinopio", "ScoreAttackMan",  // (Toad and the Chimp: their power-up colours on puppets)
                                               "TeresaMario", "TeresaLuigi",  // (Boo: not in this player's own Boo's colours)
                                               "Teresa",  // (the princesses' Boo: the Boo enemy, in her makeup, not the stage's Boos)
                                               "RockMario", "RockLuigi",  // (a costume's Rock helmet hides the rest of this player's own)
                                               "HopperMario", "HopperLuigi"};  // (a costume's Spring coil hides the rest of it)
// The Boo bodies (painted in their player's character's Boo look, Machine::paintBooLook)...
inline const char* const kCoopBooArchives[] = {"TeresaMario", "TeresaLuigi"};
// ... and the models puppets get a copy of per player slot (coopCostumeArchive: CoopTeresaMario0..3),
// each painted for its own player: Mario's and Luigi's bodies (Fire: two remote Marios sharing one
// copy both showed it when one had it), the Boo bodies, a princess's Boo enemy (her face), Rock's body (a
// costume's helmet without Mario's M), and Toad's and the Chimp's models for their Boo accessory (a
// model of their own: made mid-stage beside the puppet's own one, a second actor of that model data
// wasn't drawn)
inline const char* const kCoopSlotArchives[] = {"Mario", "Luigi", "TeresaMario", "TeresaLuigi", "Teresa", "RockMario", "RockLuigi", "Kinopio", "ScoreAttackMan"};
inline constexpr const char* kCoopBubbleArchive = "WaterBullet";
// ... in a character's colour (coop_yoshi_patch.cpp tints a copy for each: Mario red, Luigi green...)
inline std::string coopBubbleArchive(int character) { return "CoopWaterBullet" + std::to_string(character); }
inline std::string coopBodyArchive(const std::string& name) { return "Coop" + name; }

// A costume for another player's puppet (characters.hpp: the mods costumes and fire outfits), in a copy
// of its own per player slot (src/coop_yoshi_patch.cpp): every model made from one archive shares its
// textures, so a puppet in a power-up's colours (character_looks.cpp, Machine::paintCostumeLook) must
// not share them with this player's own costume or another puppet. Slot: Machine::coopSlotOf (the
// first no other player here holds).
// Each copy's Star.brk (the Rainbow Star's colour animation, tools/model2arc.py) is
// kCoopStarFramesBase + slot frames long, so its colour can be told to follow that player's star.
constexpr int kCoopCostumeSlots = 4;
constexpr unsigned kCoopStarFramesBase = 1235;
inline std::string coopCostumeArchive(const std::string& name, int slot) {
    return "Coop" + name + static_cast<char>('0' + slot % kCoopCostumeSlots);
}
// Mario's and Luigi's whole-body power-up models (MarioAllModel: the animations move to them, with
// Mario's skeleton) and Boo (MarioParts: its own skeleton), sent under their own names so puppets show
// the suit (coop_players.cpp)
inline const char* coopPowerBodyArchive(int playerMode, bool luigi) {
    switch (playerMode) {
    case 4: return luigi ? "BeeLuigi" : "BeeMario";
    case 5: return luigi ? "HopperLuigi" : "HopperMario";
    case 6: return luigi ? "TeresaLuigi" : "TeresaMario";
    case 12: return luigi ? "CloudLuigi" : "CloudMario";
    case 13: return luigi ? "RockLuigi" : "RockMario";
    default: return nullptr;
    }
}

// The session's rules, the host's choice (sent to everyone as they join).
struct CoopRules {
    u8 sharedCampaign = 1;  // 1: everyone follows the host's stage (Shared Campaign); 0: Free Roam
    u8 sharedStars = 1;     // 1: a star anyone gets is everyone's (shared clear); 0: Race
    u8 interaction = 1;     // players touching: 0 Off, 1 Co-op (bounce off a head), 2 PvP (and spins push)
    // The host's own choice, not sent in the welcome (the party's state travels as kMsgParty): a party
    // (Hide and Seek, coop_party.cpp) instead of plain co-op, with its hide and seek times in seconds
    u8 party = 0;
    u16 hideSecs = 45, seekSecs = 300;
    u8 partyNext = 0;  // who seeks the next round: 0 at random, 1 the first hider caught, 2 the last hider found
};

// A shared-world event (coop_world.cpp), as CoopNet carries it: who sent it, to whom, and its bytes.
struct CoopWorldEvent {
    u8 from = 0;
    u8 to = kCoopEveryone;
    std::vector<u8> payload;
};

// A remote player's recent states, newest last, and where their playback is.
struct CoopRemote {
    CoopPlayerInfo info;
    std::deque<PlayerState> states;  // by tick, at most a few
    double playTick = -1;            // the tick being shown (-1: not started)
    std::deque<CoopSound> sounds;    // received, not played yet (by tick)
    u32 soundTick = 0;               // the newest tick whose sounds are in `sounds`
    bool soundStarted = false;
    u64 lastHeardNs = 0;
};

struct CoopStatus {
    enum class Mode { Off, Hosting, Joining, Joined, Failed };
    Mode mode = Mode::Off;
    std::string message;   // "Hosting on port 27015", "Can't reach 1.2.3.4:27015", ...
    u8 localId = 0;
    std::vector<CoopPlayerInfo> players;  // everyone, this player included
    int pingMs = -1;                      // to the host (joined), -1 unknown
    std::array<int, kCoopMaxPlayers> pings;  // by id: hosting, each player's; joined, the host's (-1 unknown)
    std::string roomCode;  // hosting with a room code: it ("" until the relay gives one); joined by code: it
    bool relayed = false;  // joined through the relay (no direct connection)
    // Hosting with a room code asked for: still asking the room server, a code given, or no
    // answer from it (joining by IP:Port still works; CoopNet::retryRoom asks again).
    enum class RoomState { None, Connecting, Ready, Unreachable };
    RoomState room = RoomState::None;
    CoopStatus() { pings.fill(-1); }
};

class CoopNet {
public:
    CoopNet();
    ~CoopNet();
    CoopNet(const CoopNet&) = delete;
    CoopNet& operator=(const CoopNet&) = delete;

    // Testing (--net-lag <ms>, --net-loss <percent>; G2C_NET_LAG, G2C_NET_LOSS): what this player
    // receives is held that long (+-20% jitter), as over the internet (so the round trip is twice
    // that), and that share of it is lost: unreliable packets (states, positions) dropped, reliable ones
    // (ENet resends them) held a round trip longer, still in order on their channel. Off by default:
    // packets go straight through.
    void setNetSim(int lagMs, int lossPercent);

    // From any thread: queued until the next poll().
    void requestHost(int port, int maxPlayers, const CoopRules& rules = {}, bool room = false);
    void requestJoin(const std::string& address, int port);
    void requestDisconnect();
    // Room codes (tools/coop_relay): the relay/matchmaker "host:port" (settings' relay_server), and
    // (testing) never connecting directly. requestHost(..., room = true) registers a room;
    // requestJoin(code) joins one (a 6-character code instead of an address).
    // "host:port[,host:port...]": the room servers, tried in order (the first that answers is used)
    void setRelay(const std::string& hostPort);
    void setForceRelay(bool on);
    // Hosting with a room code: listed by the relay for everyone's Join Co-op page (its heartbeat
    // then carries the host's name, stage and player count). Any thread, any time.
    void setPublic(bool on) { mPublic = on; }
    static bool isRoomCode(const std::string& s);
    // Hosting with a room code the room server never gave: ask it again (DNS looked up again too).
    void retryRoom();
    // What a player typed to join: a room code (6 letters, any case, spaces around ignored), or a
    // host's address: "1.2.3.4" (port 27015), "1.2.3.4:27015", "name.example:27015", or the typo
    // "1.2.3.4.27015" (a fifth number is the port). ok false: neither.
    struct JoinTarget {
        bool ok = false, isCode = false;
        std::string code, host;
        int port = kCoopDefaultPort;
    };
    static JoinTarget parseJoinTarget(const std::string& text);
    void setName(const std::string& name);
    CoopStatus status();
    std::string name();
    // A join asked for (and not ended): the frontend boots a joining player on a session save.
    bool joinRequested();
    // The host's save, sent to each player as they join (kMsgSave, on the Session channel): the
    // GameData.bin the host plays (empty: the host's game has no save yet) and which of its three
    // files (1..3). The host sets it before hosting and after each in-game save; a joining player
    // takes it once it has come (takeHostSave: false until then). Any thread.
    void setHostSave(std::vector<u8> gameData, int file);
    bool takeHostSave(std::vector<u8>& gameData, int& file);
    bool hostSaveArrived();

    // Guest thread.
    void poll();  // once per VI frame: commands, then every network event waiting (never blocks)
    bool active() const { return mHost != nullptr && (mMode == CoopStatus::Mode::Hosting || mMode == CoopStatus::Mode::Joined); }
    u8 localId() const { return mLocalId; }
    const CoopPlayerInfo& localInfo() const { return mLocal; }
    // This player's stage and mission as setLocalInfo last had them ("" in the menus), from any thread
    // (Discord's status, solo or not).
    std::pair<std::string, s32> localWhere() const {
        std::lock_guard<std::mutex> g(mWhereLock);
        return {mWhere, mWhereScenario};
    }
    // The chosen character (CoopPlayerInfo::bubbleCharacter), known before any session message: a
    // joining player's hello carries it, so the host's puppets have it when they are made
    void setBubbleCharacter(u8 c) { mLocal.bubbleCharacter = c; }  // as last set (setLocalInfo): its stage, character...
    // This player's character and stage; sent to the others when they change.
    void setLocalInfo(u8 characterId, const std::string& galaxy, s32 scenario, u32 standIns, u8 toadColour, u8 yoshiColour, u8 bubbleCharacter);
    // This player's mods (mods.hpp modNames), sent with its info. A player whose mods differ gets a
    // line in takeNotes ("<name> has other mods than you ..."), for the overlay.
    void addLocalStar();  // this player got a star: counted and told to the others
    void setLocalMods(const std::string& mods) { mLocal.mods = mods.substr(0, kCoopModsLen - 1), mLocal.modsKnown = true; }
    void takeNotes(std::vector<std::string>& out) { out.swap(mNotes), mNotes.clear(); }
    int maxPlayers() const { return mMaxPlayers; }  // the session's (hosting: this one's; joined: the host's)
    void sendState(const PlayerState& s);
    // The last state sent, sent again: this player's Mario stopped in a stage still up (the pause menu,
    // a power-up's first-time message), and the others take a player silent for 3 s for gone
    void resendState();
    std::array<CoopRemote, kCoopMaxPlayers>& remotes() { return mRemotes; }
    // The interpolated state of a remote player at its playback point; false if there is none.
    // Advances its playback by one frame: call once per frame per player.
    bool sample(u8 id, PlayerState& out);
    // A remote player's sounds that their playback point (sample) has reached, oldest first.
    void takeSounds(u8 id, std::vector<CoopSound>& out);
    // Changes since the last call: players added or removed (for puppets made at scene start).
    u32 rosterVersion() const { return mRosterVersion; }
    bool hosting() const { return mMode == CoopStatus::Mode::Hosting; }
    const CoopRules& rules() const { return mRules; }  // hosting: this player's choice; joined: the host's
    // The options the host decides (qol.hpp, kQolHost). Hosting: this player's choices, said every
    // frame (guest thread); sent to each player as they join and when one changes. Joined: hostQol(i)
    // is the host's choice, -1 for an option that stays this player's own (and outside a session). Any thread.
    void setHostQol(const std::array<int, kQolCount>& values);
    int hostQol(int i) const { return mHostQol[i].load(std::memory_order_relaxed); }
    // Shared-world events: send one (to kCoopEveryone, or to one player by id; the host relays a
    // joined player's), and take those received (oldest first).
    // actors: on the Actors channel (bosses' state and moves: never held up behind world events)
    void sendWorld(const std::vector<u8>& payload, u8 to = kCoopEveryone, bool actors = false, bool reliable = true);
    void takeWorld(std::vector<CoopWorldEvent>& out);
    // The party's messages (coop_party.cpp, Session channel, so they reach a player wherever they are):
    // kMsgParty (the whole state) and kMsgPartyEvent go host -> everyone, kMsgPartyReq player -> host.
    // Only the host's own copy never sends a request: it decides.
    enum : u8 { kMsgParty = 8, kMsgPartyReq = 9, kMsgPartyEvent = 10 };
    struct PartyMsg {
        u8 type = 0, from = 0;  // from: the sender (a request: the player's id, else the host's 0)
        std::vector<u8> payload;
    };
    void sendParty(u8 type, const std::vector<u8>& payload);
    void takeParty(std::vector<PartyMsg>& out);
    // The text chat (Session channel): sendChat from any thread (a guest's goes to the host, which stamps
    // the sender and passes it on; the sender's own line is the caller's), takeChat the lines received.
    enum : u8 { kMsgChat = 11 };
    static constexpr std::size_t kChatMaxBytes = 160;
    struct ChatMsg {
        u8 from = 0;
        std::string text;
    };
    void sendChat(const std::string& text);
    void takeChat(std::vector<ChatMsg>& out);

    // Wire format (tests).
    static std::vector<u8> encodeState(const PlayerState& s);
    static bool decodeState(const u8* data, std::size_t size, PlayerState& s);

private:
    enum class Cmd { Host, Join, Disconnect, RetryRoom };
    struct Command {
        Cmd cmd;
        std::string address;
        int port = 0, maxPlayers = 0;
        CoopRules rules;
        bool room = false;
    };
    void startHost(int port, int maxPlayers, const CoopRules& rules, bool room = false);
    void startJoinRoom(const std::string& code);
    // Room codes: the relay's messages, hole-punch probes ("G2CR" first) are taken off ENet's own
    // socket (ENetHost::intercept) and sent on it, so the relay and the other player see the very
    // address ENet uses.
public:
    struct RoomAddr {
        u32 host = 0;  // IPv4, network order (as ENet keeps it)
        u16 port = 0;
    };

private:
    friend struct CoopNetRelaySend;  // (coop_net.cpp) ENet's sends to guests that came through the relay
    static int intercept(ENetHost* host, ENetEvent* event);
    void roomMessage(const RoomAddr& from, const u8* data, std::size_t size);
    void roomTick();
    void rawSend(const RoomAddr& to, const std::vector<u8>& bytes);
    struct RoomPair {
        RoomAddr guest;       // the joining player's address as the relay saw it (hole punching)
        u16 guestId = 0;      // the relay's id for them: their traffic through it is tagged with it
        int punches = 0;
        u64 nextPunchNs = 0, untilNs = 0;
    };
    struct Room {
        bool wanted = false;  // hosting: a room code asked for (even while the relay doesn't answer)
        bool hosting = false, joining = false;
        RoomAddr relay;
        bool relayKnown = false;
        int relayIx = 0;        // which of mRelayAddr's comma-separated room servers is in use
        bool notFound = false;  // joining: some room server answered "no such room"
        std::string code;
        bool hasSecret = false;  // hosting: the room server gave this room an owner secret (sent in each heartbeat)
        u8 secret[8] = {};
        u64 startNs = 0, nextSendNs = 0;
        std::vector<RoomPair> pairs;  // hosting: players who joined by code
        // joining
        u32 nonce = 0;
        bool gotHost = false, viaRelay = false;
        RoomAddr host;
        u16 guestId = 0;
        int punches = 0;
        u64 nextPunchNs = 0, directUntilNs = 0;
    } mRoom;
    std::string mRelayAddr = "127.0.0.1:27016";
    bool mForceRelay = false;
    int mRouterPort = 0;  // the UDP port a UPnP mapping was asked for (closed on shutdown)
    std::atomic<bool> mPublic{false};
    void startJoin(const std::string& address, int port);
    void connectViaRelay();
    bool nextRelay(const char* why);
    void shutdown(const std::string& why);
    void receive(ENetPeer* from, u8 channel, const u8* data, std::size_t size);
    void sendInfo(ENetPeer* to, const CoopPlayerInfo& p);
    void broadcastExcept(ENetPeer* except, u8 channel, const std::vector<u8>& bytes, bool reliable);
    void sendTo(ENetPeer* to, u8 channel, const std::vector<u8>& bytes, bool reliable);
    void setPlayer(const CoopPlayerInfo& p);
    void removePlayer(u8 id);
    void publish();

    std::mutex mLock;  // the queued commands, the name and the published status
    std::deque<Command> mCommands;
    std::string mName = "Player";
    CoopStatus mStatus;

    ENetHost* mHost = nullptr;
    ENetPeer* mServer = nullptr;              // joined: the host
    std::array<ENetPeer*, kCoopMaxPlayers> mPeers{};  // hosting: each player's connection, by id
    CoopStatus::Mode mMode = CoopStatus::Mode::Off;
    std::string mMessage;
    u8 mLocalId = 0;
    int mMaxPlayers = kCoopMaxPlayers;
    CoopPlayerInfo mLocal;
    mutable std::mutex mWhereLock;  // mLocal's stage, for localWhere() (any thread)
    std::string mWhere;
    s32 mWhereScenario = 0;
    std::vector<std::string> mNotes;  // takeNotes
    // setNetSim: packets received, held until their time (by time, in arrival order on a tie)
    struct HeldPacket {
        ENetPeer* peer;
        u8 channel;
        std::vector<u8> data;
    };
    int mSimLagMs = 0, mSimLossPercent = 0;
    std::multimap<u64, HeldPacket> mHeld;
    std::array<u64, 8> mHeldReliableUntil{};  // per channel: a reliable packet never overtakes the one before
    std::array<CoopRemote, kCoopMaxPlayers> mRemotes{};
    std::vector<u8> mLastState;  // (resendState)
    u32 mRosterVersion = 0;
    u64 mJoinStartNs = 0;
    CoopRules mRules;
    std::array<std::atomic<int>, kQolCount> mHostQol;  // joined: the host's choices (-1: mine)
    std::array<std::atomic<int>, kQolCount> mSentQol;  // hosting: as last sent (written by the guest thread, read by the network thread on a join)
    std::vector<u8> encodeQol() const;
    std::deque<PartyMsg> mParty;        // received, not taken yet (takeParty)
    std::vector<std::string> mChatOut;  // sendChat's, sent by the next poll (under mLock)
    std::vector<ChatMsg> mChatIn;       // received, not taken yet (under mLock)
    std::array<std::deque<u64>, kCoopMaxPlayers> mChatTimes;  // hosting: when each player's last lines came (the rate limit)
    std::deque<CoopWorldEvent> mWorld;  // received, not taken yet
    std::size_t mWorldBytes = 0;        // the payloads in mWorld
    // kMsgSave: hosting, what is sent (under mLock); joined, what came and whether it has
    std::vector<u8> mSaveBytes;
    int mSaveFile = 1;
    bool mSaveArrived = false;
};

// A public room, as the relay lists it (Join Co-op's public sessions).
struct PublicRoom {
    std::string code, host, stage;  // stage: the host's galaxy ("" in the menus)
    std::string mods;               // the host's mods (mods.hpp modNames, '|'-separated; "" none, or an older room server)
    int scenario = 0, players = 0, maxPlayers = 0;
    bool full = false;
};

// The relay's list of public rooms, on a UDP socket of its own (not a session): refresh() asks
// (at most once a second; the relay answers one request per half second), poll() takes the
// answer. The frontend's thread.
class RoomBrowser {
public:
    RoomBrowser();
    ~RoomBrowser();
    void refresh(const std::string& relayHostPort);
    void poll();
    const std::vector<PublicRoom>& rooms() const { return mRooms; }
    bool answered() const { return mAnswered; }  // a list has come since the first refresh
    // Why the list is empty or old ("" when fine): no answer yet, the relay unknown or silent.
    std::string problem() const;

private:
    struct Impl;
    std::unique_ptr<Impl> mImpl;
    std::vector<PublicRoom> mRooms;
    bool mAnswered = false;
};

// UPnP port forwarding (coop_router.cpp): asynchronous, never blocks; a stub off Windows.
void routerOpen(int udpPort);
void routerClose(int udpPort);
// A room server inside the game (tools/coop_relay/coop_relay.cpp built in with COOP_RELAY_EMBED).
bool roomServerStart(int udpPort);  // false: the port is taken (another copy has it)
void roomServerStop();

// The command line: a session to start with.
struct CoopLaunch {
    enum class Mode { None, Host, Join } mode = Mode::None;
    std::string address;
    int port = kCoopDefaultPort;
    int maxPlayers = kCoopMaxPlayers;
    std::string name;
    bool room = false;        // hosting: register a room code with the relay
    std::string relay;        // the relay/matchmaker (host:port), "" the settings'
    bool forceRelay = false;  // joining by code: never directly (testing)
    bool publicRoom = false;  // hosting with a room code: listed by the relay (--public)
    bool joinPublic = false;  // join the first public room the relay lists (--join-public, testing)
    int roomServerPort = 0;   // --room-server [port]: run one here
};
// Reads --host [port], --join <ip>[:port] or <room code>, --room [<code>] (hosting: with a room
// code; else join that room), --relay <host:port>, --room-server [port], --force-relay (testing), --name <name> (and
// --max-players <n>); unknown arguments are left alone. Returns false and sets err on a malformed
// value.
bool parseCoopArgs(int argc, char** argv, CoopLaunch& out, std::string& err);

}  // namespace g2c
