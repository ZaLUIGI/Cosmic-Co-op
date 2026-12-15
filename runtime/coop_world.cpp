// Online co-op, phase 2: the shared world. The players play the same stage, not copies of it:
//   - Shared Campaign (the host's choice, CoopRules): everyone goes where the host goes. A joined
//     player whose stage (galaxy and scenario) differs from the host's, while both are in a stage,
//     changes stage to the host's (GameSequenceFunction::requestChangeStage, or the Starship's).
//   - Stage switches: every switch turned on or off by StageSwitchFunction (doors, bridges, launch
//     stars, gates, and the Flip-Swap panels: a spin area's SW_A) is turned for everyone in that
//     stage.
//   - Power Stars: one appearing appears for everyone; one taken is everyone's (shared stars) or
//     only announced (a race).
//   - Warp to a player (the frontend's player list, Machine::coopWarpTo): to just above them, on
//     their planet, gravity worked out at once.
//   - Placed actors (step 2): coins, Comet Medals, 1-Ups, Silver Stars and common enemies (by
//     their placement name, data/coop_sync_actors.txt) get an id each player works out alike, from
//     the placement entry that made them (MR::initialize). One defeated or taken (LiveActor's dead
//     flag goes up) is killed for everyone in that stage; a player who arrives later gets the
//     stage's switches and defeated actors from the host (a snapshot).
//   - Bosses (step 4, data/coop_sync_bosses.txt): the host's. The host sends each boss's nerves (its
//     own, its states' and its sub-actors') and its parts' dead flags when they change, and where it
//     is 20 times a second; the others' boss can't change nerve by itself, takes the host's, and
//     follows. A guest's hit on the boss goes to the host: replayed there (the message), or, for a
//     boss with hits=local, decided by the guest's own game (its own fireball, rock, Spiny, its own
//     position) and its outcome sent: the nerves the boss asked for, its counters' changes, the
//     parts it lost. The host applies them if its boss is still where the guest's was.
// Events go through CoopNet on the World channel (reliable; the host relays them), each tagged
// with the stage it happened in: a player elsewhere leaves it. They are applied by game calls added
// to the per-frame chain in coop_players.cpp, with mCoopApplying set while that chain runs: the
// hooks that catch this player's own events leave alone what an applied event sets off, so nothing
// is sent back.

#include "coop_net.hpp"
#include "machine.hpp"

#include <algorithm>
#include <array>
#include <bit>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <fstream>
#include <map>
#include <set>
#include <sstream>
#include <unordered_map>
#include <unordered_set>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

namespace {

enum WorldKind : u8 {
    kWorldSwitch = 1,        // zone, id, global, on
    kWorldGlobalSwitch = 2,  // bit
    kWorldStarAppear = 3,    // star id
    kWorldStarGot = 4,       // star id
    kWorldActorDead = 5,     // actor id
    kWorldSnapshot = 6,      // switches, defeated ids, then coins, purple coins, appeared stars, rescued Silver Stars
    kWorldCounter = 7,       // coins (+/-), purple coins, lives (+)
    kWorldActorAppear = 8,   // actor id (an enemy back)
    kWorldStray = 9,         // a Silver Star's id (rescued)
    kWorldBossState = 10,    // boss id, nerve count, nerves (its own, then its states'), parts' dead bits, dead
    kWorldBossMove = 11,     // boss id, then its position, rotation and listed fields (floats)
    kWorldBossHit = 12,      // boss id, message, receiving sensor's name, the hitting player's position (to the host)
    kWorldBossLocal = 13,    // boss id, nerves asked (index, from, to), counters' changes, parts killed (to the host)
    kWorldBubblePop = 14,    // the player whose bubble was popped (coop_bubble.cpp; Machine::kWorldBubblePopKind)
    kWorldBubbleRestart = 15,  // no one left up: everyone in the stage starts it again
    kWorldChestOpen = 16,    // actor id (a TreasureBoxCracked opened: it stays, open)
    kWorldPoses = 17,        // unreliable: sender's frame, count, then each moving enemy's id, position, rotation, nerve
    kWorldCageBreak = 18,    // actor id (a CrystalCage broken: its pieces stay, so the dead flag can't carry it)
    kWorldFed = 19,          // actor id, star bits (a Gourmet Luma fed: one counter for everyone)
    kWorldRaceGoal = 20,     // frames (a player reached a race's goal: Fluzzard, Jibberjay races)
    kWorldStarKept = 21,     // star id (kept by Odyssey mode / non-stop Green Stars: no stage clear; Machine::kWorldStarKeptKind)
    kWorldPanelFlip = 22,    // actor id, side (a FlipPanel turned: 1 yellow, 0 back)
    kWorldBossLead = 23,     // stage key (the sender's own arena switch started the bosses here: they run on its game)
    kWorldStarBits = 24,     // star bits (+/-: picked up, shot, fed, dropped): one counter for everyone
    kWorldScore = 25,        // points (the Chimp's score attacks), besides those a coin or star bit gives
    kWorldCheckpoint = 26,   // restart id, zone (a checkpoint flag touched: everyone restarts there)
    kWorldLumaDone = 27,     // actor id (a hungry Luma that ate its fill and became a planet: done for everyone)
    kWorldFedSave = 28,      // fed record index, star bits (a Gourmet Luma fed: added to every player's save, whatever stage they're in)
    kWorldBossHitBack = 29,  // boss id, message, its hit reaction's name (a static string), the boss's sensor's name (the lead to the hitter: their hit was taken)
};

// Spine (LiveActor +0x58; a state's NerveExecutor +0x04): its current and next nerve
constexpr u32 kActorSpine = 0x58, kSpineNerve = 0x04, kSpineNext = 0x08, kStateSpine = 0x04;
// LiveActor +0x5C: its HitSensorKeeper {count, ?, HitSensorInfo** {name, hash, HitSensor*}}
constexpr u32 kActorSensors = 0x5C;
// free low memory: the hitting player's position (MR::getPlayerPos while a hit is replayed)
constexpr u32 kHitPos = 0x80002FE0, kSensorName = 0x80002FF0;
// free low memory: the teammate a boss goes for (MR::getPlayerPos, +0x10 getPlayerCenterPos, +0x20
// getPlayerGravity, +0x30 getPlayerBaseMtx: 0x30 bytes, to 0x80002460)
constexpr u32 kAimPos = 0x80002400;
constexpr int kWarpWaitFrames = 1200;  // how long a warp request waits for its target's stage and for this player to land

// A boss as data/coop_sync_bosses.txt describes it. Objects are reached by paths from the boss:
// "9C>18" is the pointer at (the pointer at boss+0x9C)+0x18; "D0>18*6" six pointers in an array
// there. A field is a path to an object, then the field's offset in it ("9C>18>20:4").
using BossPath = std::vector<u32>;
struct BossField {
    BossPath via;
    u32 off = 0, bytes = 4;
};
struct BossCfg {
    std::string name;
    std::vector<BossPath> states;    // its state objects (NerveExecutors: their spine at +4)
    std::vector<BossPath> actors;    // its sub-actors with spines of their own (LiveActors): followed as states are
    std::vector<BossPath> parts;     // its part actors (dead flags shared)
    std::vector<BossPath> hitparts;  // actors that take hits for it (hits=local: a message to one is a hit on it)
    std::vector<BossPath> scenes;    // state objects whose nerve, besides its top nerve, is checked against demos=
    std::vector<BossPath> liveScenes;  // the same, only while the state runs (an ActorStateBase: its byte at
                                       // +8 is 0; a finished one keeps its last nerve: the Dino Piranhas' damage)
    std::vector<BossField> sync;     // more fields sent with its moves
    std::vector<BossField> hp;       // its counters (hits=local: a guest's hit's change to them goes to the host)
    std::vector<u32> calls;          // functions in which it is hit other than by a message (hits=local)
    std::vector<u32> own;            // functions in its code where the player is this player's own (its camera)
    u32 codeLo = 0, codeHi = 0;      // its code (MR::getPlayerPos is the hitter's there)
    std::vector<u32> demos;          // its nerves that play a scene: each player plays it out
    std::vector<u32> follow;         // of those, the ones a guest's boss is taken into by the host's
                                     // (its power-ups and defeat: a hit somewhere else may start them)
    bool local = false;              // hits=local
    // active=<index>:<array>: its running state is the actor at (boss+array)[*(boss+index)] (Major
    // Burrows: his states are actors, one running at a time); its nerve is the top nerve
    u32 activeIndex = 0, activeArray = 0;
};

// A shared actor's kind (data/coop_sync_actors.txt's sections): what its being defeated or taken
// does for the others.
enum ActorKind : u8 {
    kKindEnemy = 0,  // killed; comes back (respawns) for everyone
    kKindItem = 1,   // killed (the counters travel on their own: kWorldCounter)
    kKindChip = 2,   // a star chip (ChipBase): got, so its group counts it (5 make a star)
    kKindStray = 3,  // a Silver Star (StrayTico, CollectTico's child): rescued
    kKindLauncher = 4,  // a launcher ([projectiles]): not shared itself, its shots are
    kKindShot = 5,      // a launcher's shot (a LiveActor made in its init): fired by the host only
    kKindFed = 6,       // a Gourmet Luma ([fed]): what it's fed counts for everyone; never killed
    kKindPanel = 7,     // a FlipPanel ([panels]): which side is up is shared; never killed
    kKindLuma = 9,      // a coin Luma ([coin lumas]): when one player's has eaten its fill, it's done for everyone; never killed
    kKindMarker = 8,    // [markers]: known by id only (checkpoint flags: what they set is shared, not the flag)
};
// LiveActor: clipped (MR::isClipped, LiveActorFlag +7); its velocity
constexpr u32 kActorClipped = 0x77, kActorVelocity = 0x38;
constexpr u32 kActorSwitchCtrl = 0x84;  // LiveActor: its StageSwitchCtrl (its first word: the SW_A SwitchIdInfo, or 0)
constexpr u32 kDirectorResetCamera = 0x1B8;  // CameraDirector: the camera resets onto its target next frame (a byte)
// ModelManager (LiveActor +0x54) -> J3DModel (+0x1C) -> its base matrix (+0x24, 3x4)
constexpr u32 kActorModelManager = 0x54, kMmModel = 0x1C, kModelBaseMtx = 0x24;
// A moving enemy's pose as another player sent it (kWorldPoses)
struct EnemyPose {
    double t = 0;  // when it's shown here (the sender's frame on this player's clock)
    float pos[3] = {};
    float q[4] = {0, 0, 0, 1};  // rotation (x, y, z, w)
    u32 nerve = 0;
};

// LiveActor: its dead flag (MR::isDead), its position; the vtable's kill (virtual: a coin's or an
// enemy's own kill runs)
constexpr u32 kActorNoDraw = 0x74;  // LiveActor: its model not in the draw buffer (MR::hideModel sets it, showModel clears it)
constexpr u32 kActorDead = 0x70, kActorPos = 0x14, kVtKill = 0x34, kVtAppear = 0x2C;
// ChipBase: its host (an actor holding it, told when it's got; 0 for a placed chip)
constexpr u32 kChipHost = 0xA0;

// The object a path leads to from a boss (each offset read as a pointer in turn); 0 if not there.
u32 bossObj(WiiMemory& m, u32 obj, const BossPath& path) {
    u32 at = obj;
    for (const u32 off : path) {
        if (!at || !m.isMapped(at + off, 4)) return 0;
        at = m.read32(at + off);
    }
    return at;
}
u32 bossField(WiiMemory& m, u32 obj, const BossField& f) {
    const u32 at = bossObj(m, obj, f.via);
    return at && m.isMapped(at + f.off, f.bytes) ? at + f.off : 0;
}
s64 readSized(WiiMemory& m, u32 at, u32 bytes) {
    if (bytes == 1) return static_cast<s8>(m.read8(at));
    if (bytes == 2) return static_cast<s16>(m.read16(at));
    return static_cast<s32>(m.read32(at));
}
void writeSized(WiiMemory& m, u32 at, u32 bytes, s64 v) {
    if (bytes == 1) m.write8(at, static_cast<u8>(v));
    else if (bytes == 2) m.write16(at, static_cast<u16>(v));
    else m.write32(at, static_cast<u32>(v));
}
// A FlipPanel's side from its nerve (NrvFlipPanel: FrontLand, BackLand, Front, Back, EndPrepare, End): 1 yellow, 0 front, 0xFF other
constexpr u32 kPanelFrontLand = 0x807D3B08, kPanelBackLand = 0x807D3B0C, kPanelFront = 0x807D3B10, kPanelBack = 0x807D3B14;
constexpr u32 kPanelPressed = 0xD8;  // set while its flip is held (a player standing on it doesn't flip it again until they step off)
// A Bullet Bill (HomingKiller) chasing: ChaseStart, Chase
constexpr u32 kKillerChaseStart = 0x807D2634, kKillerChase = 0x807D2638;
bool killerChasing(u32 nerve) { return nerve == kKillerChaseStart || nerve == kKillerChase; }
// ... and in a Yoshi's tongue, mouth, or flying out of it (spat): that player's game alone runs it
constexpr u32 kKillerTongue = 0x807D2648, kKillerEaten = 0x807D264C, kKillerSpat = 0x807D2650;
bool killerYoshi(u32 nerve) { return nerve == kKillerTongue || nerve == kKillerEaten || nerve == kKillerSpat; }
u8 panelSide(u32 nerve) { return nerve == kPanelBackLand || nerve == kPanelBack ? 1 : nerve == kPanelFrontLand || nerve == kPanelFront ? 0 : 0xFF; }
// A spine's nerve: the one it goes to next, else the one it runs.
u32 spineNerve(WiiMemory& m, u32 spine) {
    if (!spine || !m.isMapped(spine, 12)) return 0;
    const u32 next = m.read32(spine + kSpineNext);
    return next ? next : m.read32(spine + kSpineNerve);
}
// A boss's spines, in the order its nerves are sent: its own (0), its states', its sub-actors'.
std::size_t bossSpineCount(const BossCfg& cfg) { return 1 + cfg.states.size() + cfg.actors.size(); }
// The object holding spine i: the boss, a state, a sub-actor (0 if not there now).
u32 bossSpineObj(WiiMemory& m, u32 obj, const BossCfg& cfg, std::size_t i) {
    if (i == 0) return obj;
    if (i <= cfg.states.size()) return bossObj(m, obj, cfg.states[i - 1]);
    return i - 1 - cfg.states.size() < cfg.actors.size() ? bossObj(m, obj, cfg.actors[i - 1 - cfg.states.size()]) : 0;
}
bool bossSpineIsState(const BossCfg& cfg, std::size_t i) { return i > 0 && i <= cfg.states.size(); }
u32 bossSpine(WiiMemory& m, u32 obj, const BossCfg& cfg, std::size_t i) {
    const u32 o = bossSpineObj(m, obj, cfg, i);
    const u32 at = o + (bossSpineIsState(cfg, i) ? kStateSpine : kActorSpine);
    return o && m.isMapped(at, 4) ? m.read32(at) : 0;
}
std::vector<u32> bossNerves(WiiMemory& m, u32 obj, const BossCfg& cfg) {
    std::vector<u32> n;
    for (std::size_t i = 0; i < bossSpineCount(cfg); i++) n.push_back(spineNerve(m, bossSpine(m, obj, cfg, i)));
    return n;
}
// The boss's top nerve (its scenes are among them): its own spine's, or, for a boss with none (its
// logic all in a sequencer: Bouldergeist, Bugaboom), its first listed state's; active=: its running
// state's
u32 bossTopNerve(WiiMemory& m, u32 obj, const BossCfg& cfg) {
    if (cfg.activeArray && m.isMapped(obj + cfg.activeIndex, 4)) {
        const u32 i = m.read32(obj + cfg.activeIndex);
        const u32 a = i < 32 && m.isMapped(obj + cfg.activeArray + i * 4, 4) ? m.read32(obj + cfg.activeArray + i * 4) : 0;
        return a && m.isMapped(a + kActorSpine, 4) ? spineNerve(m, m.read32(a + kActorSpine)) : 0u;
    }
    const u32 own = spineNerve(m, bossSpine(m, obj, cfg, 0));
    return own || cfg.states.empty() ? own : spineNerve(m, bossSpine(m, obj, cfg, 1));
}
// In one of its scenes: its top nerve, or a scenes= state's (a scene inside a level sequence or a
// state: Bowser's, Boomsday's power-up), is among demos= (only those listed: a state not running
// keeps its last nerve); a livescenes= state's only while it runs (its byte +8 still 0)
// A LiveActor with a nerve of its own (a moving enemy or a shot, not a model part): its spine's
// nerve is an object with a vtable
bool hasNerve(WiiMemory& m, u32 obj) {
    const u32 spine = m.isMapped(obj + kActorSpine, 4) ? m.read32(obj + kActorSpine) : 0;
    const u32 nerve = spine && m.isMapped(spine + kSpineNerve, 4) ? m.read32(spine + kSpineNerve) : 0;
    return nerve && m.isMapped(nerve, 4) && m.isMapped(m.read32(nerve), 4);
}

bool bossInScene(WiiMemory& m, u32 obj, const BossCfg& cfg) {
    if (cfg.demos.empty()) return false;
    auto listed = [&](u32 n) { return n && std::find(cfg.demos.begin(), cfg.demos.end(), n) != cfg.demos.end(); };
    if (listed(bossTopNerve(m, obj, cfg))) return true;
    for (const BossPath& sp : cfg.scenes) {
        const u32 o = bossObj(m, obj, sp);
        if (o && m.isMapped(o + kStateSpine, 4) && listed(spineNerve(m, m.read32(o + kStateSpine)))) return true;
    }
    for (const BossPath& sp : cfg.liveScenes) {
        const u32 o = bossObj(m, obj, sp);
        if (o && m.isMapped(o + 8, 1) && !m.read8(o + 8) && listed(spineNerve(m, m.read32(o + kStateSpine)))) return true;
    }
    return false;
}
// Its parts that are down (dead flags), bit by bit.
u32 bossPartsDown(WiiMemory& m, u32 obj, const BossCfg& cfg) {
    u32 bits = 0;
    for (std::size_t i = 0; i < cfg.parts.size() && i < 32; i++) {
        const u32 p = bossObj(m, obj, cfg.parts[i]);
        if (p && m.isMapped(p + kActorDead, 1) && m.read8(p + kActorDead)) bits |= 1u << i;
    }
    return bits;
}

// A JMap (BCSV) field name's hash, as JMapInfo looks fields up.
u32 jmapHash(const char* s) {
    u32 h = 0;
    while (*s) h = h * 31 + static_cast<u8>(*s++);
    return h;
}

// Free low memory for the applied calls' arguments: a stage name, its JMapIdInfo, a position, and
// switch slots (JMapIdInfo {id, zone} then SwitchIdInfo {JMapIdInfo*, bool global}, 16 bytes each).
constexpr u32 kStageName = 0x80002F00, kStageIdInfo = 0x80002F40, kWarpPos = 0x80002F48, kRestartIdInfo = 0x80002F54;
constexpr u32 kSwitchSlots = 0x80002F60, kSwitchSlotCount = 8;

struct Bytes {
    std::vector<u8> b;
    void u8_(u8 v) { b.push_back(v); }
    void u32_(u32 v) {
        for (int i = 3; i >= 0; i--) b.push_back(static_cast<u8>(v >> (i * 8)));
    }
};
struct Read {
    const std::vector<u8>& b;
    std::size_t at = 0;
    bool ok = true;
    u8 u8_() { return at < b.size() ? b[at++] : (ok = false, 0); }
    u32 u32_() {
        u32 v = 0;
        for (int i = 0; i < 4; i++) v = v << 8 | u8_();
        return v;
    }
};

// A stage as world events name it: its galaxy name and scenario.
u32 stageKey(const std::string& galaxy, s32 scenario) { return coopAnimHash(galaxy) ^ (static_cast<u32>(scenario) * 0x9E3779B1u); }

}  // namespace

// What one world event asks for, waiting to be applied.
struct CoopWorldApply {
    u8 kind = 0, from = 0;
    s32 a = 0, b = 0;
    u8 c = 0, d = 0;
    s32 e = 0;
};

struct CoopWorldState {
    std::map<u64, u8> switches;           // each switch as last known here (sent or applied): no repeats
    std::set<s32> cloneSwitches;          // the Cosmic Clone generators' SW_APPEAR here (a SwitchArea turning one on is shared)
    std::deque<CoopWorldApply> pending;    // received for this stage, not applied yet
    std::deque<std::pair<u32, u32>> fedSaves;  // (record index, star bits) fed to a Gourmet Luma in another stage: not added to this save yet
    u32 stage = 0;                         // this player's stage (stageKey), 0 between stages
    std::string galaxy;
    s32 scenario = 0;
    int followWait = 0;                    // frames before following the host again
    int warpTo = -1, warpWait = 0;         // a warp to that player under way (waiting for their stage)
    bool landed = false;                   // this player has stood on the ground since the scene began
    float warpHeight = 120.0f;             // above them (dropon test: higher)
    bool resetCamera = false;              // a return just put this player down: the camera follows
    u32 playerActor = 0;                   // this player's MarioActor, as the frame chain last had it
    std::deque<std::string> tests;         // G2C_WORLD_TEST (testing): "<kind>:<args>@<seconds>", in order
    std::vector<u32> stars;                // (testing, nearstar) this stage's Power Stars
    u64 testAtVi = 0;
    // placed actors (step 2): those of the names in data/coop_sync_actors.txt, by address and id
    struct Tracked {
        u32 id = 0;
        std::string name;
        u8 dead = 0xFF;  // as last seen (0xFF: not looked at yet)
        u8 kind = kKindEnemy;
        u8 side = 0xFF;  // a panel's side as last seen or applied (0xFF: not looked at yet)
        u16 quiet = 0;  // frames its flag's changes stay here (one applied from another player settles)
        // moving enemies and shots: the player whose poses it follows (the nearest to the host
        // with it in view), until when, and the poses; what this player last sent of it
        u8 driver = 0xFF;                    // (this player's own id while it sends)
        float driverDist = 0;                // the driver's distance to it, as it last said
        u64 driverUntil = 0, holdUntil = 0;  // (hold: hit here, its own game decides for a while)
        std::deque<EnemyPose> poses;
        u32 nerveIn = 0;                     // the driver's nerve as last received
        bool yoshiOwn = false;               // a Bullet Bill this player's Yoshi has (his tongue's message reached it here)
        u32 driverNerve = 0;                 // the nerve in the driver's last accepted pose (a Bullet Bill chasing: no one takes it over)
        bool shown = false;                  // a pose put on it this frame (calcAnim puts its rotation on the model)
        u64 shownAt = 0;                     // (the last frame one was)
        EnemyPose now;
        float sentPos[3] = {};
        float sentQ[4] = {0, 0, 0, 1};
        u32 sentNerve = 0;
        u64 sentAt = 0;
    };
    std::unordered_map<std::string, u8> syncNames;  // placement name -> kind
    std::unordered_map<u32, Tracked> actors;    // this scene's, by address
    std::unordered_map<u32, u32> actorById;     // id -> address
    std::unordered_map<u32, u32> entrySeen;     // a placement entry's hash -> times seen this scene
    std::unordered_map<u32, u32> byModel;       // a moving one's ModelManager -> it (calcAnim)
    bool hostHere = false;                      // a guest: the host is in this stage (shots fire as the host's)
    std::unordered_map<u32, u32> drivenSpines;  // a followed enemy's spine -> it (its own nerve changes wait)
    u64 poseBytes = 0, poseBytesAt = 0;         // poses sent (G2C_COOP_LOG: bytes a second)
    u32 launcher = 0, launcherId = 0;           // a launcher in its init: the LiveActors made there are its shots
    std::vector<u32> shots;                     // (those, in order)
    std::array<double, kCoopMaxPlayers> clockOff{};  // each player's frames -> this player's (kWorldPoses)
    std::array<bool, kCoopMaxPlayers> clockSet{};
    std::set<u32> deadIds;                      // this stage's defeated / taken (sent or applied)
    std::array<u32, kCoopMaxPlayers> remoteStage{};  // each other player's stage, as last seen (snapshots)
    // this stage's counters as everyone made them (sent or applied: what a late joiner is given)
    s32 coinSum = 0;
    s32 bitsSum = 0;  // star bits here, everyone's (for a player arriving)
    u32 purpleSum = 0;
    std::set<s32> starsAppeared;  // Power Stars appeared here (each sent and applied once)
    std::set<u32> cagesBroken;    // CrystalCages broken here (each sent and applied once)
    std::set<u32> chestsOpened;   // treasure chests opened here (each sent and applied once)
    std::set<u32> lumaDone;       // coin Lumas done here (each sent and applied once)
    u32 owner = 0;                // the placed actor being set up (its id): a KeySwitch it makes is its key
    int ownSwitches = 0;          // > 0: switches set now stay this player's (a star bit crystal breaking)
    u64 raceStart = 0;                // this player's race started (VI frame); 0 none
    std::vector<std::string> raceFinished;  // who reached the goal, in order (this race)
    std::set<u32> rescued;        // Silver Stars rescued here (ids)
    // bosses (step 4)
    struct Boss {
        u32 id = 0;
        const BossCfg* cfg = nullptr;
        std::vector<u32> sent;          // the host: nerves as last sent
        u32 sentParts = 0xFFFFFFFFu;
        u8 sentDead = 0xFF;
        std::vector<u32> want;          // the others: the host's nerves
        u32 wantParts = 0;
        bool wantSet = false;
        u8 wantHidden = 0xFF;           // the others: the host's boss's model hidden (1) or shown (0); 0xFF: not known
        u8 sentHidden = 0xFF;           // the host: as last sent
        u64 sceneSince = 0;  // in one of its scenes since (isActionEnd's watch; 0: not in one), its animation moving
        bool unclipped = false;  // the lead: its clipping turned off (a teammate is by it, this player far away)
        std::vector<u32> firstNerves;  // its spines' nerves when first seen here (not started while the lead's are these)
        u32 sceneFrame = 0;  // (its animation's frame, as last seen there)
        u8 afterScene = 0;   // the others: game frames left in which its own code may still run as in a scene
        int aim = -1;        // the player it goes for, the nearest (a teammate's id; -1: this player)
        u32 aimSince = 0;    // (bossTick when it last changed)
        std::vector<u8> target;         // the others: where the host's is (kWorldBossMove's floats)
        float targetVel[3] = {};        // ... how fast it moved between the last two (units a frame)
        u64 targetAt = 0;               // ... when the last came (VI frame)
        // the lead: each spine's nerve, the one before it and when it changed (a hit decided on
        // the one before, within the lag, still lands)
        std::vector<u32> nerveNow, nerveBefore;
        std::vector<u64> nerveSince;
        std::vector<std::array<std::pair<u32, u64>, 4>> nerveLeft;  // its last 4 nerves left, and when
        float shown[3] = {};            // where it is shown here, eased toward that (its own AI's moves aside)
        bool shownSet = false;
        u8 lastMoveDead = 0;            // the host: its moves sent once more after it died (its counters)
        std::vector<u32> learned;       // the others: scenes a hit of theirs asked for (followed from the host's)
        std::vector<u32> seen;          // the others: each state's nerve as it was last frame
        std::vector<u32> left;          // ... the nerve one moved on from by itself (the host's, not taken back)
        std::vector<u64> leftUntil;     // ... until that VI frame
    };
    std::vector<BossCfg> bossCfgs;
    std::unordered_map<u32, Boss> bosses;      // this scene's, by address
    std::unordered_map<u32, u32> bossById;
    std::unordered_set<u32> bossSpines;        // the others: spines that change nerve only as the host's do
    bool followBoss = false;                   // this player's bosses are the lead's (bossLead, not this player)
    // who runs this stage's bosses: the player who was first here among those still here, else the
    // lowest id here (the host when it's here); the others follow it and send it their hits
    u8 bossLead = 0xFF;
    u8 leadClaim = 0xFF;                       // the player whose arena switch started the bosses here (they lead)
    u64 stageSince = 0;                        // (when this player came into this stage: VI frame)
    struct Hit {
        u32 boss = 0, msg = 0;
        std::string sensor;
        float pos[3] = {};
        u8 from = 0;
        u32 reaction = 0;                      // (a hit sent back: the boss's hit reaction's name)
    };
    std::deque<Hit> hits;                      // the host: guests' hits to apply
    std::vector<std::pair<u32, Hit>> replayed; // the lead: this frame's replayed hits, by the boss's sensor
    std::deque<Hit> hitsBack;                  // the hitter: its hits the lead's boss took (their feedback)
    u32 hitSender = 0;                         // the hitter: the sensor its last hit came from
    // hits=local, a guest: a hit being decided (inside the boss's receiveMessage, or a calls=
    // function), what it asks for, and the boss as it was before
    u32 hitBoss = 0;
    int hitDepth = 0;
    std::vector<std::array<u32, 3>> hitReqs;   // spine index, nerve then, nerve asked for
    std::vector<s64> hitBefore;                // its hp= fields
    u32 hitPartsBefore = 0;
    std::unordered_map<u32, u32> hitActors;    // the boss, its hit parts and sub-actors -> the boss
    std::unordered_map<u32, std::pair<u32, u32>> spineIdx;  // a followed spine -> the boss, its index
    struct LocalHit {
        u32 boss = 0;
        std::vector<std::array<u32, 3>> reqs;
        std::vector<s32> deltas;
        u32 kills = 0;
        u8 from = 0;
    };
    std::deque<LocalHit> localHits;            // the host: guests' hits=local outcomes to apply
    std::string testBoss;                      // testing (bossname:): the boss the boss verbs act on
    u32 hitLo = 0, hitHi = 0;                  // the host: a hit replayed this frame (its boss's code)
    u32 mario = 0;                             // this player's MarioActor
    std::unordered_map<u32, u8> aimFrames;     // a return address -> what it is to a boss's aim (aimAt)
    bool testBehind = false;                   // testing (bosshit:...:behind)
    bool spectateStarted = false;              // a teammate's watching just began (camera eases there)
    void resetStage() {
        switches.clear(), pending.clear(), deadIds.clear();
        coinSum = 0, bitsSum = 0, purpleSum = 0, starsAppeared.clear(), rescued.clear(), cagesBroken.clear(), chestsOpened.clear(), lumaDone.clear(), owner = 0, raceStart = 0, raceFinished.clear();
    }
};

void Machine::coopWorldSend(u8 kind, u32 a) {
    if (!mCoopWorld || !mCoopWorld->stage || !coopNet || !coopNet->active()) return;
    Bytes b;
    b.u8_(kind), b.u32_(mCoopWorld->stage), b.u32_(a);
    coopNet->sendWorld(b.b);
    if (kind == kWorldStarKeptKind) coopNet->addLocalStar();  // (a star kept without a clear counts for the Race scoreboard too)
}

void Machine::coopNotice(const std::string& text) {
    log("[world] " + text);
    std::lock_guard<std::mutex> g(mCoopNoticeLock);
    mCoopNotices.push_back({text, static_cast<u64>(std::chrono::steady_clock::now().time_since_epoch() / std::chrono::milliseconds(1))});
    while (mCoopNotices.size() > 6) mCoopNotices.erase(mCoopNotices.begin());
}

std::vector<std::string> Machine::coopNotices() {
    const u64 now = static_cast<u64>(std::chrono::steady_clock::now().time_since_epoch() / std::chrono::milliseconds(1));
    std::lock_guard<std::mutex> g(mCoopNoticeLock);
    std::erase_if(mCoopNotices, [now](const auto& n) { return now > n.second + 5000; });
    std::vector<std::string> out;
    for (const auto& n : mCoopNotices) out.push_back(n.first);
    return out;
}

void Machine::installCoopWorld() {
    mCoopWorld = std::make_shared<CoopWorldState>();
    auto w = mCoopWorld;
    // G2C_WORLD_TEST (testing): this player does these, as the game would, each sent like any other:
    // "switch:<zone>:<id>@<s>", "starappear:<id>@<s>", "stargot:<id>@<s>", "medal@<s>", separated by ';';
    // "<test>@<from>~<to>/<step>" repeats one (an environment variable holds 32 KB at most)
    if (const char* e = std::getenv("G2C_WORLD_TEST")) {
        std::string v = e;
        std::vector<std::pair<double, std::string>> all;
        for (std::size_t i = 0; i < v.size();) {
            const std::size_t j = std::min(v.find(';', i), v.size());
            const std::string t = v.substr(i, j - i);
            i = j + 1;
            const std::size_t at = t.rfind('@');
            if (t.empty() || at == std::string::npos) continue;
            double from = std::atof(t.c_str() + at + 1), to = from, step = 1;
            if (std::sscanf(t.c_str() + at + 1, "%lf~%lf/%lf", &from, &to, &step) != 3 || step <= 0) to = from, step = 1;
            for (double s = from; s <= to + 1e-6 && all.size() < 100000; s += step) {
                char when[32];
                std::snprintf(when, sizeof when, "@%.2f", s);
                all.push_back({s, t.substr(0, at) + when});
            }
        }
        std::stable_sort(all.begin(), all.end(), [](const auto& a, const auto& b) { return a.first < b.first; });
        for (auto& [s, t] : all) w->tests.push_back(std::move(t));
        // (nearstar: the Power Stars made in this stage)
        if (v.find("nearstar") != std::string::npos) {
            hook("init__9PowerStarFRC12JMapInfoIter", [w](CpuContext& c) {
                w->stars.push_back(c.gpr[3]);
                return false;
            });
            hook("__ct__9GameSceneFv", [w](CpuContext&) {
                w->stars.clear();
                return false;
            });
        }
    }
    static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
    {
        // the placement names whose actors are shared: one a line under its section ([enemies],
        // [items], [chips], [silver stars]), '#' starts a comment
        std::ifstream f(mDataDir / "coop_sync_actors.txt");
        u8 kind = kKindEnemy;
        for (std::string line; std::getline(f, line);) {
            line = line.substr(0, line.find('#'));
            const std::size_t a = line.find_first_not_of(" \t\r"), b = line.find_last_not_of(" \t\r");
            if (a == std::string::npos) continue;
            const std::string v = line.substr(a, b - a + 1);
            if (v == "[enemies]") kind = kKindEnemy;
            else if (v == "[items]") kind = kKindItem;
            else if (v == "[chips]") kind = kKindChip;
            else if (v == "[fed]") kind = kKindFed;
            else if (v == "[coin lumas]") kind = kKindLuma;
            else if (v == "[panels]") kind = kKindPanel;
            else if (v == "[markers]") kind = kKindMarker;
            else if (v == "[silver stars]") kind = kKindStray;
            else if (v == "[projectiles]") kind = kKindLauncher;
            else if (v == "[thrown]") kind = kKindShot;
            else if (v[0] != '[') w->syncNames[v] = kind;
        }
        log("[world] " + std::to_string(w->syncNames.size()) + " placed actor kinds shared (coop_sync_actors.txt)");
        // bosses: "<placement name> states=<hex,...> parts=<hex,...> sync=<hex>:<bytes>,... code=<lo>-<hi>"
        std::ifstream fb(mDataDir / "coop_sync_bosses.txt");
        for (std::string line; std::getline(fb, line);) {
            line = line.substr(0, line.find('#'));
            std::istringstream in(line);
            BossCfg cfg;
            if (!(in >> cfg.name)) continue;
            auto items = [](const std::string& v) {
                std::vector<std::string> out;
                for (std::size_t i = 0; i < v.size();) {
                    const std::size_t j = std::min(v.find(',', i), v.size());
                    if (j > i) out.push_back(v.substr(i, j - i));
                    i = j + 1;
                }
                return out;
            };
            auto hexList = [&](const std::string& v) {
                std::vector<u32> out;
                for (const std::string& one : items(v)) out.push_back(static_cast<u32>(std::stoul(one, nullptr, 16)));
                return out;
            };
            auto path = [](const std::string& v) {
                BossPath out;
                for (std::size_t i = 0; i < v.size();) {
                    const std::size_t j = std::min(v.find('>', i), v.size());
                    if (j > i) out.push_back(static_cast<u32>(std::stoul(v.substr(i, j - i), nullptr, 16)));
                    i = j + 1;
                }
                return out;
            };
            auto paths = [&](const std::string& v) {
                std::vector<BossPath> out;
                for (const std::string& one : items(v)) {
                    const std::size_t star = one.find('*');
                    if (star == std::string::npos) {
                        out.push_back(path(one));
                        continue;
                    }
                    const BossPath base = path(one.substr(0, star));
                    const u32 n = static_cast<u32>(std::stoul(one.substr(star + 1)));
                    for (u32 k = 0; k < n && k < 32; k++) {
                        BossPath e = base;
                        e.push_back(k * 4);
                        out.push_back(e);
                    }
                }
                return out;
            };
            auto fields = [&](const std::string& v) {
                std::vector<BossField> out;
                for (const std::string& one : items(v)) {
                    const std::size_t colon = one.find(':');
                    if (colon == std::string::npos) continue;
                    BossField f;
                    f.via = path(one.substr(0, colon));
                    if (f.via.empty()) continue;
                    f.off = f.via.back(), f.via.pop_back();
                    f.bytes = static_cast<u32>(std::stoul(one.substr(colon + 1)));
                    out.push_back(f);
                }
                return out;
            };
            try {
            for (std::string kv; in >> kv;) {
                const std::size_t eq = kv.find('=');
                if (eq == std::string::npos) continue;
                const std::string k = kv.substr(0, eq), v = kv.substr(eq + 1);
                if (k == "states") cfg.states = paths(v);
                else if (k == "actors") cfg.actors = paths(v);
                else if (k == "parts") cfg.parts = paths(v);
                else if (k == "hitparts") cfg.hitparts = paths(v);
                else if (k == "scenes") cfg.scenes = paths(v);
                else if (k == "livescenes") cfg.liveScenes = paths(v);
                else if (k == "demos") cfg.demos = hexList(v);
                else if (k == "calls") cfg.calls = hexList(v);
                else if (k == "own") cfg.own = hexList(v);
                else if (k == "follow") cfg.follow = hexList(v);
                else if (k == "active" && v.find(':') != std::string::npos)
                    cfg.activeIndex = static_cast<u32>(std::stoul(v.substr(0, v.find(':')), nullptr, 16)), cfg.activeArray = static_cast<u32>(std::stoul(v.substr(v.find(':') + 1), nullptr, 16));
                else if (k == "sync") cfg.sync = fields(v);
                else if (k == "hp") cfg.hp = fields(v);
                else if (k == "hits") cfg.local = v == "local";
                else if (k == "code" && v.find('-') != std::string::npos) cfg.codeLo = static_cast<u32>(std::stoul(v.substr(0, v.find('-')), nullptr, 16)), cfg.codeHi = static_cast<u32>(std::stoul(v.substr(v.find('-') + 1), nullptr, 16));
            }
            } catch (const std::exception&) {
                log("[world] coop_sync_bosses.txt: a line not understood, left out: " + line);
                continue;
            }
            w->bossCfgs.push_back(cfg);
        }
        log("[world] " + std::to_string(w->bossCfgs.size()) + " boss(es) shared (coop_sync_bosses.txt)");
    }

    // An event of this player's, for everyone in this stage (none while an applied one runs, or
    // between stages).
    auto send = [this, w](u8 kind, const std::vector<u32>& args, const std::string& what) {
        if (mCoopApplying || !coopNet->active() || !w->stage) return;
        Bytes b;
        b.u8_(kind);
        b.u32_(w->stage);
        for (u32 a : args) b.u32_(a);
        coopNet->sendWorld(b.b);
        if (trace) log("[world] sent " + what);
    };
    auto switchKey = [](s32 zone, s32 id, u8 global) { return static_cast<u64>(static_cast<u32>(zone)) << 32 | static_cast<u32>(id) << 1 | global; };
    // Whether a SwitchIdInfo (guest address) is the start switch (SW_A) of a boss here. Switch ids repeat from zone to zone, so
    // it is matched by zone and id: the boss's own is its stage switch control's first switch (LiveActor +0x84, then +0).
    auto isBossStartSwitch = [this, w](u32 info) {
        if (!mMem->isMapped(info, 8) || !mMem->isMapped(mMem->read32(info), 8)) return false;
        const u32 id = mMem->read32(mMem->read32(info)), zone = mMem->read32(mMem->read32(info) + 4);
        for (const auto& [boss, b] : w->bosses) {
            const u32 ctrl = mMem->isMapped(boss + kActorSwitchCtrl, 4) ? mMem->read32(boss + kActorSwitchCtrl) : 0;
            const u32 own = ctrl && mMem->isMapped(ctrl, 4) ? mMem->read32(ctrl) : 0;
            if (!own || !mMem->isMapped(own, 8) || !mMem->isMapped(mMem->read32(own), 8)) continue;
            const bool global = mMem->read8(own + 4) || mMem->read8(info + 4);
            if (mMem->read32(mMem->read32(own)) == id && (global || mMem->read32(mMem->read32(own) + 4) == zone)) return true;
        }
        return false;
    };

    // A new scene: no stage until its first frame names it (switches set while it loads are each
    // player's own setting up; events received meanwhile are another stage's).
    hook("__ct__9GameSceneFv", [this, w](CpuContext&) {
        w->stage = 0, w->galaxy.clear();
        w->switches.clear(), w->pending.clear();
        w->actors.clear(), w->actorById.clear(), w->entrySeen.clear(), w->byModel.clear(), w->hostHere = false, w->drivenSpines.clear();
        w->cloneSwitches.clear(), w->bosses.clear(), w->bossById.clear(), w->bossSpines.clear(), w->hits.clear(), w->hitsBack.clear(), w->followBoss = false, w->bossLead = 0xFF, w->leadClaim = 0xFF;
        w->localHits.clear(), w->hitActors.clear(), w->spineIdx.clear(), w->hitDepth = 0, w->hitBoss = 0, w->hitReqs.clear();
        w->resetStage();
        w->landed = false;
        if (w->warpTo >= 0) w->warpWait = kWarpWaitFrames;
        return false;
    });

    // Placed actors: MR::initialize(NameObj*, const JMapInfoIter&) inits each object placed in the
    // stage's files (before its init: r3 the object, r4 the iterator {JMapInfo* {JMapData*}, index}).
    // Its id is the hash of its placement entry's bytes (name, position, arguments, switches: the
    // same on every player's copy of the stage), and the times that entry came up before in this
    // scene (a zone placed twice).
    // A placement entry (iter: {JMapInfo* {JMapData*}, index}): its name and the hash of its bytes.
    auto entryOf = [this](u32 iter, std::string& name, u32& hash) {
        name.clear(), hash = 0;
        if (!mMem->isMapped(iter, 8)) return false;
        const u32 info = mMem->read32(iter);
        const s32 index = static_cast<s32>(mMem->read32(iter + 4));
        const u32 data = mMem->isMapped(info, 4) ? mMem->read32(info) : 0;
        if (!mMem->isMapped(data, 16) || index < 0) return false;
        const u32 entries = mMem->read32(data), fields = mMem->read32(data + 4), dataOff = mMem->read32(data + 8), entrySize = mMem->read32(data + 12);
        if (static_cast<u32>(index) >= entries || fields > 256 || entrySize > 0x1000) return false;
        const u32 entry = data + dataOff + static_cast<u32>(index) * entrySize;
        // its "name" (a string field: an offset into the strings after the entries)
        static const u32 nameHash = jmapHash("name");
        for (u32 i = 0; i < fields; i++) {
            const u32 f = data + 16 + i * 12;
            if (mMem->read32(f) != nameHash) continue;
            const u32 off = mMem->read16(f + 8);
            const u8 type = mMem->read8(f + 11);
            if (type == 6) name = guest_string(*mMem, data + dataOff + entries * entrySize + mMem->read32(entry + off), 47);
            else if (type == 0) name = guest_string(*mMem, entry + off, 31);  // inline string
            break;
        }
        // G2C_WORLD_NAMES=1 (testing): each placement name used, the first time
        static const bool names = std::getenv("G2C_WORLD_NAMES") != nullptr;
        static std::unordered_set<std::string> named;
        if (names && !name.empty() && named.insert(name).second) log("[world] placed: " + name);
        if (name.empty() || !mMem->isMapped(entry, entrySize)) return false;
        u32 h = 2166136261u;
        for (u32 i = 0; i < entrySize; i++) h = (h ^ mMem->read8(entry + i)) * 16777619u;
        hash = h;
        return true;
    };
    auto track = [this, w](u32 obj, u32 id, const std::string& name, u8 kind) {
        if (w->actorById.count(id)) {
            log("[world] two placed actors with one id (" + name + "): the second isn't shared");
            return;
        }
        CoopWorldState::Tracked t;
        t.id = id, t.name = name, t.kind = kind;
        w->actors[obj] = t;
        w->actorById[id] = obj;
    };
    // (some actors' init doesn't go through MR::initialize: Lakitu, Jugem::init, the same way)
    auto placedInit = [this, w, entryOf, track](CpuContext& c) {
        if (w->syncNames.empty() && w->bossCfgs.empty()) return false;
        std::string name;
        u32 h = 0;
        w->owner = 0;
        if (!entryOf(c.gpr[4], name, h)) return false;
        for (const BossCfg& cfg : w->bossCfgs) {
            if (cfg.name != name) continue;
            const u32 id = (h ^ w->entrySeen[h]++ * 0x9E3779B1u) | 1;
            CoopWorldState::Boss b;
            b.id = id, b.cfg = &cfg;
            {
                // its switches, from its placement entry: SW_A starts its fight. Most are turned on by
                // a SwitchArea round the arena, which is each player's own; the boss runs on the
                // lead's game, so its SW_A from anyone's SwitchArea is shared (the stage switch hook)
                // and the boss starts for whoever gets there first
                const u32 data = mMem->read32(mMem->read32(c.gpr[4]));
                const u32 fields = mMem->read32(data + 4), dataOff = mMem->read32(data + 8), entrySize = mMem->read32(data + 12);
                const u32 entry = data + dataOff + mMem->read32(c.gpr[4] + 4) * entrySize;
                std::string sw;
                for (const char* f : {"SW_A", "SW_B", "SW_APPEAR", "l_id"})
                    for (u32 i = 0; i < fields; i++)
                        if (mMem->read32(data + 16 + i * 12) == jmapHash(f)) {
                            const s32 v = static_cast<s32>(mMem->read32(entry + mMem->read16(data + 16 + i * 12 + 8)));
                            sw += std::string(" ") + f + "=" + std::to_string(v);
                        }
                if (trace) log("[world] boss " + name + " placed:" + sw);
            }
            w->bosses[c.gpr[3]] = b, w->bossById[id] = c.gpr[3];
            return false;
        }
        const auto k = w->syncNames.find(name);
        if (k == w->syncNames.end() || w->actors.count(c.gpr[3])) return false;
        const u32 seen = w->entrySeen[h]++;
        if (k->second != kKindStray) track(c.gpr[3], w->owner = (h ^ seen * 0x9E3779B1u) | 1, name, k->second);  // never 0
        if (k->second == kKindLauncher) w->launcher = c.gpr[3], w->launcherId = (h ^ seen * 0x9E3779B1u) | 1, w->shots.clear();
        return false;
    };
    hook("initialize__2MRFP7NameObjRC12JMapInfoIter", placedInit);
    // A Cosmic Clone generator (InstantInferno: its init doesn't go through MR::initialize): its SW_APPEAR
    // is turned on by a SwitchArea, which is each player's own as a rule; here it's shared, so the
    // clones start on everyone's game (each game's clones go for its own player)
    hook("init__21InfernoMarioGeneratorFRC12JMapInfoIter", [this, w](CpuContext& c) {
        if (!mMem->isMapped(c.gpr[4], 8)) return false;
        const u32 data = mMem->read32(mMem->read32(c.gpr[4]));
        if (!mMem->isMapped(data, 16)) return false;
        const u32 fields = mMem->read32(data + 4), dataOff = mMem->read32(data + 8), entrySize = mMem->read32(data + 12);
        const u32 entry = data + dataOff + mMem->read32(c.gpr[4] + 4) * entrySize;
        for (u32 i = 0; i < fields && fields <= 256; i++)
            if (mMem->read32(data + 16 + i * 12) == jmapHash("SW_APPEAR")) {
                const s32 v = static_cast<s32>(mMem->read32(entry + mMem->read16(data + 16 + i * 12 + 8)));
                if (v >= 0) w->cloneSwitches.insert(v);
            }
        return false;
    });
    hook("init__5JugemFRC12JMapInfoIter", [placedInit](CpuContext& c) {
        const u32 r4 = c.gpr[4];
        const bool r = placedInit(c);
        c.gpr[4] = r4;
        return r;
    });
    // A key an enemy makes in its init (KuriboChief, Teresa, Wanwan...: a KeySwitch that never passes
    // MR::initialize): shared, its id from the enemy's (not when the stage's factory makes it)
    hook("__ct__9KeySwitchFPCc", [this, w, track](CpuContext& c) {
        static const u32 factory = mSyms.addressOf("createNameObj<9KeySwitch>__14NameObjFactoryFPCc_P7NameObj");
        if (w->owner && !(c.lr >= factory && c.lr < factory + 0x40)) track(c.gpr[3], (w->owner ^ 0x4B657953u) | 1, "KeySwitch", kKindItem);
        return false;
    });
    // A launcher's shots: the LiveActors its init makes (HomingKillerLauncher: its HomingKiller), each
    // id from the launcher's and its order. Those without a nerve (parts, lights) are never moved.
    hook("__ct__9LiveActorFPCc", [w](CpuContext& c) {
        if (w->launcher && c.gpr[3] != w->launcher) w->shots.push_back(c.gpr[3]);
        return false;
    });
    hookAfter("initialize__2MRFP7NameObjRC12JMapInfoIter", [w, track](CpuContext&) {
        const auto it = w->actors.find(w->launcher);
        const std::string name = it != w->actors.end() ? it->second.name : std::string("shot");
        for (std::size_t i = 0; i < w->shots.size(); i++)
            track(w->shots[i], (w->launcherId ^ static_cast<u32>(i + 1) * 0x85EBCA6Bu) | 1, name + " shot " + std::to_string(i), kKindShot);
        w->launcher = 0, w->shots.clear();
        w->owner = 0;  // (a key made later, a defeated enemy's drop, isn't this actor's)
    }, [w] { return w->launcher != 0 || w->owner != 0; });
    // On a guest, a shot fires only as the host's does (kWorldActorAppear) while the host is in this
    // stage: its own launcher's firing stops short of making it appear
    hook("makeActorAppeared__9LiveActorFv", [this, w](CpuContext& c) {
        if (!w->hostHere || mCoopApplying) return false;
        const auto it = w->actors.find(c.gpr[3]);
        // (a shot is one with a nerve of its own: a launcher's model parts made in its init appear with it)
        if (it == w->actors.end() || it->second.kind != kKindShot || !hasNerve(*mMem, c.gpr[3])) return false;
        c.pc = c.lr;
        return true;
    });
    // A Bullet Bill Yoshi's tongue takes (it's in his tongue, mouth, then flying out) is this game's to run
    hook("receiveOtherMsg__12HomingKillerFUlP9HitSensorP9HitSensor", [this, w](CpuContext& c) {
        if (mCoopApplying || c.gpr[4] < 0xF8 || c.gpr[4] > 0xFC) return false;
        const auto it = w->actors.find(c.gpr[3]);
        if (it != w->actors.end() && it->second.kind == kKindShot) it->second.yoshiOwn = true;
        return false;
    });
    // A followed boss is drawn where it's shown (its eased place toward the lead's), whatever its own
    // AI did with it this frame. (This and the others made with sessionHook only act in a session,
    // and the game calls them often: they are put in when one starts.)
    sessionHook("calcAnim__9LiveActorFv", [this, w](CpuContext& c) {
        if (!w->followBoss || w->bosses.empty()) return false;
        const auto it = w->bosses.find(c.gpr[3]);
        if (it == w->bosses.end() || !it->second.shownSet || it->second.target.size() < 24 || mMem->read8(c.gpr[3] + kActorDead)) return false;
        // (in one of its scenes it stays where that scene put it, as the lead's does: the scene's
        // camera is set from its place, as in Peewee Piranha's defeat; the easing starts again from there)
        if (bossInScene(*mMem, c.gpr[3], *it->second.cfg)) {
            it->second.shownSet = false;
            return false;
        }
        static const bool track = std::getenv("G2C_BOSS_TRACK") != nullptr;
        if (track) {  // (testing: where its own AI put it, and where it's drawn)
            char m[160];
            std::snprintf(m, sizeof m, "[bossown] %llu %.1f %.1f %.1f", static_cast<unsigned long long>(mMmio.viFrames()), mMem->read_f32(c.gpr[3] + kActorPos),
                          mMem->read_f32(c.gpr[3] + kActorPos + 4), mMem->read_f32(c.gpr[3] + kActorPos + 8));
            log(m);
            std::snprintf(m, sizeof m, "[bosstrack] %llu %.1f %.1f %.1f", static_cast<unsigned long long>(mMmio.viFrames()), it->second.shown[0], it->second.shown[1], it->second.shown[2]);
            log(m);
        }
        for (u32 i = 0; i < 3; i++) mMem->write32(c.gpr[3] + kActorPos + i * 4, std::bit_cast<u32>(it->second.shown[i]));
        return false;
    });
    // A moving enemy hit by this player: its own game here decides for a while (a stomp, a kick),
    // without the driver's poses
    hook("receiveMessage__9LiveActorFUlP9HitSensorP9HitSensor", [this, w](CpuContext& c) {
        const u32 msg = c.gpr[4];
        const bool yoshi = msg >= 0xF8 && msg <= 0xFC;  // (Yoshi's tongue, eating, holding, releasing)
        if (mCoopApplying || !(msg == 1 || msg == 2 || msg == 3 || msg == 4 || msg == 0xF || msg == 0x13 || yoshi)) return false;
        const auto it = w->actors.find(c.gpr[3]);
        if (it != w->actors.end() && (it->second.kind == kKindEnemy || it->second.kind == kKindShot)) {
            it->second.holdUntil = mMmio.viFrames() + (yoshi ? 240 : 90);
            if (yoshi && coopNet) it->second.driver = coopNet->localId(), it->second.driverDist = 0, it->second.driverUntil = mMmio.viFrames() + 240, it->second.poses.clear();
        }
        return false;
    });
    // A followed enemy's nerve is the driver's: its own AI's changes here wait (but for a while after
    // a hit of this player's on it)
    sessionHook("setNerve__5SpineFPC5Nerve", [this, w](CpuContext& c) {
        if (w->drivenSpines.empty() || mCoopApplying) return false;
        const auto d = w->drivenSpines.find(c.gpr[3]);
        if (d == w->drivenSpines.end()) return false;
        const auto it = w->actors.find(d->second);
        const u64 now = mMmio.viFrames();
        if (it == w->actors.end() || now > it->second.shownAt + 2 || now < it->second.holdUntil) return false;
        c.pc = c.lr;
        return true;
    });
    // A followed Kamek put into its Attack nerve by the driver's never made a beam of its own
    // (Kameck::tryAttackWait does, before AttackWait): exeAttack fires a null mBeam (+0x90), which
    // read low memory as a beam and crashed in EffectKeeper. No beam: no shot.
    hook("requestShootToPlayerCenter__10KameckBeamFf", [](CpuContext& c) {
        if (c.gpr[3]) return false;
        c.pc = c.lr;
        return true;
    });
    // ... and the pose it follows put on its model: ModelManager::calcAnim, after its own
    // calcAndSetBaseMtx made the base matrix (rotation from the pose, its place moved with it)
    sessionHook("calcAnim__12ModelManagerFv", [this, w](CpuContext& c) {
        if (w->byModel.empty()) return false;
        const auto m = w->byModel.find(c.gpr[3]);
        if (m == w->byModel.end()) return false;
        const auto it = w->actors.find(m->second);
        if (it == w->actors.end() || !it->second.shown) return false;
        const u32 obj = m->second, model = mMem->read32(c.gpr[3] + kMmModel);
        if (!mMem->isMapped(model + kModelBaseMtx, 0x30)) return false;
        const EnemyPose& p = it->second.now;
        const float x = p.q[0], y = p.q[1], z = p.q[2], q = p.q[3];
        const float r[3][3] = {{1 - 2 * (y * y + z * z), 2 * (x * y - z * q), 2 * (x * z + y * q)},
                               {2 * (x * y + z * q), 1 - 2 * (x * x + z * z), 2 * (y * z - x * q)},
                               {2 * (x * z - y * q), 2 * (y * z + x * q), 1 - 2 * (x * x + y * y)}};
        const u32 mtx = model + kModelBaseMtx;
        for (u32 i = 0; i < 3; i++) {
            for (u32 j = 0; j < 3; j++) mMem->write32(mtx + (i * 4 + j) * 4, std::bit_cast<u32>(r[i][j]));
            const float have = std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4));
            const float t = std::bit_cast<float>(mMem->read32(mtx + (i * 4 + 3) * 4));
            mMem->write32(mtx + (i * 4 + 3) * 4, std::bit_cast<u32>(t + p.pos[i] - have));
            mMem->write32(obj + kActorPos + i * 4, std::bit_cast<u32>(p.pos[i]));
        }
        return false;
    });
    // Silver Stars: a CollectTico's children (MR::initChildObj(obj, its iter, child index)), each
    // id from its parent's entry and its index.
    hook("initChildObj__2MRFP7NameObjRC12JMapInfoIteri", [w, entryOf, track](CpuContext& c) {
        std::string name;
        u32 h = 0;
        if (w->syncNames.empty() || !entryOf(c.gpr[4], name, h)) return false;
        const auto k = w->syncNames.find(name);
        if (k == w->syncNames.end() || k->second != kKindStray) return false;
        const u32 seen = w->entrySeen.count(h) ? w->entrySeen[h] : 0;
        track(c.gpr[3], (h ^ seen * 0x9E3779B1u ^ (c.gpr[5] + 1) * 0x85EBCA6Bu) | 1, "SilverStar", kKindStray);
        return false;
    });
    // a Silver Star rescued (StrayTico::startGlad: its bubble broken), here or applied
    hook("startGlad__9StrayTicoFv", [this, w](CpuContext& c) {
        const auto it = w->actors.find(c.gpr[3]);
        if (it == w->actors.end() || !w->stage) return false;
        if (!w->rescued.insert(it->second.id).second || mCoopApplying || !coopNet->active()) return false;
        Bytes b;
        b.u8_(kWorldStray), b.u32_(w->stage), b.u32_(it->second.id);
        coopNet->sendWorld(b.b);
        if (trace) {
            char m[64];
            std::snprintf(m, sizeof m, "[world] sent Silver Star %08X rescued", it->second.id);
            log(m);
        }
        return false;
    });

    // The stage's counters, whoever raises them (coins: MR::incCoin(n, actor), which also heals n;
    // decCoin(n); MR::incPurpleCoin(), whose 100th makes the star appear; lives: addPlayerLeft(n)):
    // noted for late joiners, and this player's own sent. A coin's 100th life comes with the coin.
    auto counter = [this, w](s32 coins, u32 purple, s32 lives, const char* what) {
        if (!w->stage) return;
        w->coinSum += coins, w->purpleSum += purple;
        if (mCoopApplying || !coopNet->active()) return;
        Bytes b;
        b.u8_(kWorldCounter), b.u32_(w->stage), b.u32_(static_cast<u32>(coins)), b.u32_(purple), b.u32_(static_cast<u32>(lives));
        coopNet->sendWorld(b.b);
        if (trace) log(std::string("[world] sent ") + what);
    };
    // G2C_WORLD_COUNT=1 (testing): the stage's coin and purple coin counts, as the game gives them
    // (MR::getCoinNum / getPurpleCoinNum, asked by the HUD or the "count" test), logged on change
    if (std::getenv("G2C_WORLD_COUNT")) {
        for (const char* fn : {"getCoinNum__2MRFv", "getPurpleCoinNum__2MRFv", "getStarPieceNum__2MRFv"}) {
            const int k = fn[3] == 'P' ? 1 : fn[3] == 'S' ? 2 : 0;
            hookAfter(fn, [this, k](CpuContext& c) {
                static s32 last[3] = {-1, -1, -1};
                static const char* what[3] = {"coins ", "purple coins ", "star bits "};
                if (static_cast<s32>(c.gpr[3]) != last[k]) last[k] = static_cast<s32>(c.gpr[3]), log(std::string("[world] count: ") + what[k] + std::to_string(last[k]));
            });
        }
    }
    hook("incCoin__2MRFiP9LiveActor", [counter](CpuContext& c) {
        const s32 n = static_cast<s32>(c.gpr[3]);
        if (n > 0) counter(n, 0, 0, ("coins +" + std::to_string(n)).c_str());
        return false;
    });
    // Star bits (MR::addStarPiece: picked up, shot, fed to a Luma, dropped when hurt) and the Chimp's
    // points (fn_803769F0: ScoreAttackCounter's add, under every ScoreAttackFunction::score*): one
    // count for everyone. A coin's or star bit's own points aren't sent: they come with it.
    auto quiet = std::make_shared<int>(0);
    for (const char* fn : {"incCoin__2MRFiP9LiveActor", "addStarPiece__2MRFi"}) {
        hook(fn, [quiet](CpuContext&) { ++*quiet; return false; });
        hookAfter(fn, [quiet](CpuContext&) { --*quiet; });
    }
    hook("addStarPiece__2MRFi", [w, send](CpuContext& c) {
        if (const s32 n = static_cast<s32>(c.gpr[3]); n && w->stage) w->bitsSum += n;
        if (const s32 n = static_cast<s32>(c.gpr[3])) send(kWorldStarBits, {static_cast<u32>(n)}, "star bits " + std::to_string(n));
        return false;
    });
    hook("fn_803769F0", [send, quiet](CpuContext& c) {
        if (const s32 n = static_cast<s32>(c.gpr[4]); n > 0 && !*quiet) send(kWorldScore, {static_cast<u32>(n)}, "points +" + std::to_string(n));
        return false;
    });
    // A checkpoint flag (RestartObj::exeCollect, and the Chimp's challenge start) sets the restart
    // point: everyone in the stage gets it. In a round each player keeps their own (a shared one would give
    // a hider away); it is a place to return to.
    hook("setRestartMarioNo__2MRFRC10JMapIdInfo", [this, w, send](CpuContext& c) {
        if (!mMem->isMapped(c.gpr[3], 8)) return false;
        const u32 id = mMem->read32(c.gpr[3]), zone = mMem->read32(c.gpr[3] + 4);
        if (coopPartyRound()) coopPartyFlag(w->playerActor, static_cast<s32>(id), static_cast<s32>(zone));
        else send(kWorldCheckpoint, {id, zone}, "checkpoint " + std::to_string(static_cast<s32>(id)));
        return false;
    });
    hook("decCoin__2MRFi", [counter](CpuContext& c) {
        const s32 n = static_cast<s32>(c.gpr[3]);
        if (n > 0) counter(-n, 0, 0, ("coins -" + std::to_string(n)).c_str());
        return false;
    });
    hook("incPurpleCoin__2MRFv", [counter](CpuContext&) {
        counter(0, 1, 0, "purple coin +1");
        return false;
    });
    // Bosses, the others' side: their boss changes nerve only as the host's does (Spine::setNerve,
    // which every LiveActor / NerveExecutor setNerve ends in, is let through only for the applied
    // ones). A hit this player lands on it goes to the host:
    //   - hits=local: this player's own game decides it (the boss's receiveMessage, or a calls=
    //     function, runs here), and what it asked for is sent: the nerves it was refused here,
    //     its hp= counters' changes, the parts it lost.
    //   - otherwise (LiveActor::receiveMessage with an attack: spin 1, trample 2, ground pound 3 and
    //     4, Star Bit 0xF, the Co-Star Luma's spin 0x13): not applied here, the message sent and
    //     replayed by the host. Other player messages (touching it) stay this player's.
    // A scene's wait for its boss's action to end (MR::isActionEnd: then endDemo, endAnimCamera)
    // never ended for a guest in Peewee's power-up (its model hidden there, so its animation never
    // moved: now its model follows the host's), the guest frozen on its camera. In case anything
    // else stops it: a guest's boss whose animation hasn't moved for 12 s in a scene counts its
    // action as ended, and the game's own code ends the scene and its camera.
    hook("isActionEnd__2MRFPC9LiveActor", [this, w](CpuContext& c) {
        if (!w->followBoss) return false;
        const auto bi = w->bosses.find(c.gpr[3]);
        if (bi == w->bosses.end()) return false;
        u64& since = bi->second.sceneSince;
        if (!bossInScene(*mMem, bi->first, *bi->second.cfg)) {
            since = 0;
            return false;
        }
        const u64 now = mMmio.viFrames();
        if (!since) since = now;
        // (only an animation that stopped moving: Gobblegut's intro plays 1000 frames, about 17 s;
        // its frame from the model manager's animation player, +0x54 / +0x18, frame controller
        // +0x24 + 0x18 * its index (+0x54), frame +0x10)
        const u32 mm = mMem->read32(bi->first + 0x54), xp = mm && mMem->isMapped(mm + 0x18, 4) ? mMem->read32(mm + 0x18) : 0;
        if (xp && mMem->isMapped(xp + 0x54, 1)) {
            const u32 frame = mMem->read32(xp + 0x24 + mMem->read8(xp + 0x54) * 0x18 + 0x10);
            if (frame != bi->second.sceneFrame) bi->second.sceneFrame = frame, since = now;
        }
        if (now - since < 720) return false;
        if (now - since < 722) log("[world] boss " + bi->second.cfg->name + ": its scene's animation stalled here for 12 s, ended");
        c.gpr[3] = 1;
        c.pc = c.lr;
        return true;
    });
    sessionHook("setNerve__5SpineFPC5Nerve", [this, w](CpuContext& c) {
        if (!w->followBoss || mCoopApplying || !w->bossSpines.count(c.gpr[3])) return false;
        const auto si = w->spineIdx.find(c.gpr[3]);
        const auto bi = si != w->spineIdx.end() ? w->bosses.find(si->second.first) : w->bosses.end();
        const bool scene = bi != w->bosses.end() && std::find(bi->second.cfg->demos.begin(), bi->second.cfg->demos.end(), c.gpr[4]) != bi->second.cfg->demos.end();
        // in one of its scenes, the boss runs as it does, its way out included (each player plays a
        // scene out; refused, Peewee's power-up asked to start its cutscene every frame, then
        // couldn't leave it: the guest frozen on its camera)
        if (bi != w->bosses.end() && (bi->second.afterScene || bossInScene(*mMem, bi->first, *bi->second.cfg))) {
            return false;
        }
        if (w->hitDepth > 0 && si != w->spineIdx.end() && si->second.first == w->hitBoss) {
            // a hit's: every change it asks for is the host's to make, a scene too (a hit the host
            // finds stale mustn't end this boss alone); the scene is then followed from the host's
            bool seen = false;
            for (auto& r : w->hitReqs)
                if (r[0] == si->second.second) r[2] = c.gpr[4], seen = true;
            if (!seen) w->hitReqs.push_back({si->second.second, spineNerve(*mMem, c.gpr[3]), c.gpr[4]});
            if (scene) {
                std::vector<u32>& learned = bi->second.learned;
                if (std::find(learned.begin(), learned.end(), c.gpr[4]) == learned.end()) learned.push_back(c.gpr[4]);
            }
        } else if (scene) {
            // a scene (demos=) begins by itself here: each player's boss goes into its scenes on its
            // own (its intro on the switch, a power-up or its defeat as its fight gets there). Never
            // held back for the host's: a boss often starts the scene's cutscene first
            // (MR::tryStartDemo, then setNerve: Prince Pikante's defeat), and a cutscene begun with
            // its nerve refused stops this player's Mario, and this pass with him, for good
            return false;
        }
        c.pc = c.lr;
        return true;
    });
    // a hit begun (hits=local): the boss as it is now
    auto beginHit = [this, w](u32 boss) {
        const auto it = w->bosses.find(boss);
        if (it == w->bosses.end()) return;
        const BossCfg& cfg = *it->second.cfg;
        w->hitBoss = boss, w->hitDepth = 1, w->hitReqs.clear(), w->hitBefore.clear();
        for (const BossField& f : cfg.hp) {
            const u32 at = bossField(*mMem, boss, f);
            w->hitBefore.push_back(at ? readSized(*mMem, at, f.bytes) : 0);
        }
        w->hitPartsBefore = bossPartsDown(*mMem, boss, cfg);
    };
    // ... and ended: what it asked for, to the host
    auto endHit = [this, w](CpuContext&) {
        if (w->hitDepth <= 0 || --w->hitDepth > 0) return;
        const u32 boss = w->hitBoss;
        w->hitBoss = 0;
        const auto it = w->bosses.find(boss);
        if (it == w->bosses.end() || !w->stage) return;
        const BossCfg& cfg = *it->second.cfg;
        std::vector<s32> deltas;
        bool any = !w->hitReqs.empty();
        for (std::size_t i = 0; i < cfg.hp.size() && i < 32; i++) {
            const u32 at = bossField(*mMem, boss, cfg.hp[i]);
            const s64 now = at ? readSized(*mMem, at, cfg.hp[i].bytes) : 0, was = i < w->hitBefore.size() ? w->hitBefore[i] : now;
            // (a 1-byte one is a flag: its value is sent, 0x100 set when it changed)
            deltas.push_back(cfg.hp[i].bytes == 1 ? (now != was ? 0x100 | static_cast<s32>(now & 0xFF) : 0) : static_cast<s32>(now - was));
            any |= now != was;
        }
        const u32 kills = bossPartsDown(*mMem, boss, cfg) & ~w->hitPartsBefore;
        any |= kills != 0;
        // its counters as they were: the host's are the ones that count (they come back with its
        // moves); a hit the host finds stale would otherwise have changed them here only
        for (std::size_t i = 0; i < cfg.hp.size() && i < w->hitBefore.size(); i++)
            if (const u32 at = bossField(*mMem, boss, cfg.hp[i])) writeSized(*mMem, at, cfg.hp[i].bytes, w->hitBefore[i]);
        if (!any || !coopNet->active()) return;
        Bytes b;
        if (w->hitReqs.size() > 48) w->hitReqs.resize(48);  // (what the host reads)
        b.u8_(kWorldBossLocal), b.u32_(w->stage), b.u32_(it->second.id), b.u32_(static_cast<u32>(w->hitReqs.size()));
        for (const auto& r : w->hitReqs) b.u32_(r[0]), b.u32_(r[1]), b.u32_(r[2]);
        b.u32_(static_cast<u32>(deltas.size()));
        for (const s32 d : deltas) b.u32_(static_cast<u32>(d));
        b.u32_(kills);
        coopNet->sendWorld(b.b, w->bossLead, true);
        if (trace) {
            std::string m = "[world] sent a hit on " + cfg.name + " (decided here):";
            char t[64];
            for (const auto& r : w->hitReqs) std::snprintf(t, sizeof t, " nerve %u %08X -> %08X", r[0], r[1], r[2]), m += t;
            for (std::size_t i = 0; i < deltas.size(); i++)
                if (deltas[i]) std::snprintf(t, sizeof t, " hp %zu %+d", i, deltas[i]), m += t;
            if (kills) std::snprintf(t, sizeof t, " parts killed %X", kills), m += t;
            log(m);
        }
        w->hitReqs.clear();
    };
    auto sensorName = [this](u32 actor, u32 sensor) {
        const u32 k = mMem->isMapped(actor + kActorSensors, 4) ? mMem->read32(actor + kActorSensors) : 0;
        if (!mMem->isMapped(k, 12)) return std::string();
        const u32 n = mMem->read32(k), infos = mMem->read32(k + 8);
        for (u32 i = 0; i < n && i < 64 && mMem->isMapped(infos + i * 4, 4); i++) {
            const u32 info = mMem->read32(infos + i * 4);
            if (mMem->isMapped(info, 12) && mMem->read32(info + 8) == sensor) return guest_string(*mMem, mMem->read32(info), 31);
        }
        return std::string();
    };
    hook("receiveMessage__9LiveActorFUlP9HitSensorP9HitSensor", [this, w, sensorName, beginHit](CpuContext& c) {
        if (!w->followBoss || mCoopApplying) return false;
        // hits=local: every message while one is being decided counts (its end is the outermost's)
        if (w->hitDepth > 0) {
            w->hitDepth++;
            return false;
        }
        if (const auto hb = w->hitActors.find(c.gpr[3]); hb != w->hitActors.end()) {
            beginHit(hb->second);
            return false;
        }
        const u32 msg = c.gpr[4];
        if (!(msg == 1 || msg == 2 || msg == 3 || msg == 4 || msg == 0xF || msg == 0x13)) return false;
        const auto it = w->bosses.find(c.gpr[3]);
        if (it == w->bosses.end() || it->second.cfg->local) return false;
        const std::string sensor = sensorName(c.gpr[3], c.gpr[6]);
        Bytes b;
        b.u8_(kWorldBossHit), b.u32_(w->stage), b.u32_(it->second.id), b.u32_(c.gpr[4]);
        b.u8_(static_cast<u8>(sensor.size()));
        for (char ch : sensor) b.u8_(static_cast<u8>(ch));
        for (int i = 0; i < 3; i++) {
            float p = w->mario ? std::bit_cast<float>(mMem->read32(w->mario + kActorPos + i * 4)) : 0.0f;
            if (w->testBehind)  // testing: as if from 200 behind the boss (its front, +0x90)
                p = std::bit_cast<float>(mMem->read32(c.gpr[3] + kActorPos + i * 4)) - 200.0f * std::bit_cast<float>(mMem->read32(c.gpr[3] + 0x90 + i * 4));
            b.u32_(std::bit_cast<u32>(p));
        }
        w->testBehind = false;
        w->hitSender = c.gpr[5];  // (its feedback is played from here if the lead's boss takes it)
        coopNet->sendWorld(b.b, w->bossLead, true);
        if (trace) log("[world] sent a hit on " + it->second.cfg->name + " (message " + std::to_string(c.gpr[4]) + ", " + sensor + ") to " + (w->bossLead == 0 ? std::string("the host") : "player " + std::to_string(w->bossLead)));
        c.gpr[3] = 0, c.pc = c.lr;
        return true;
    });
    // A replayed hit's reaction (the boss's hit effect between the two sensors, its sound, rumble,
    // camera shake and hit stop: its table's entry, picked by the boss's code) belongs to the player
    // who hit. Played on the lead's game it showed at the lead's own character, for a hit made
    // elsewhere; it goes back to the hitter, whose game plays it at theirs.
    hook("fn_80034630", [this, w](CpuContext& c) {
        if (!w->hitHi || !mCoopApplying || c.lr < w->hitLo || c.lr >= w->hitHi) return false;
        const auto r = std::find_if(w->replayed.begin(), w->replayed.end(), [&](const auto& p) { return p.first == c.gpr[6] && p.second.boss == c.gpr[3]; });
        const auto it = w->bosses.find(c.gpr[3]);
        if (r == w->replayed.end() || it == w->bosses.end()) return false;
        const CoopWorldState::Hit h = r->second;
        w->replayed.erase(r);
        Bytes b;
        b.u8_(kWorldBossHitBack), b.u32_(w->stage), b.u32_(it->second.id), b.u32_(h.msg), b.u32_(c.gpr[4]);
        b.u8_(static_cast<u8>(h.sensor.size()));
        for (char ch : h.sensor) b.u8_(static_cast<u8>(ch));
        coopNet->sendWorld(b.b, h.from, true);
        if (trace) {
            char m[32];
            std::snprintf(m, sizeof m, " taken (reaction %08X)", c.gpr[4]);
            log("[world] a hit on " + it->second.cfg->name + m + ": its feedback to player " + std::to_string(h.from));
        }
        c.pc = c.lr;
        return true;
    });
    hookAfter("receiveMessage__9LiveActorFUlP9HitSensorP9HitSensor", endHit, [w] { return w->hitDepth > 0; });
    // hits=local, hits that aren't messages (calls=: Major Burrows' ground pound, polled): the
    // function's this is the boss, a hit part or a sub-actor
    {
        std::set<u32> hooked;
        for (const BossCfg& cfg : w->bossCfgs)
            for (const u32 fn : cfg.calls) {
                const FuncSym* sym = mSyms.containing(fn);
                if (!sym || sym->addr != fn || !hooked.insert(fn).second) continue;
                hook(sym->name, [this, w, beginHit](CpuContext& c) {
                    if (!w->followBoss || mCoopApplying) return false;
                    if (w->hitDepth > 0) {
                        w->hitDepth++;
                        return false;
                    }
                    if (const auto hb = w->hitActors.find(c.gpr[3]); hb != w->hitActors.end()) beginHit(hb->second);
                    return false;
                });
                hookAfter(sym->name, endHit, [w] { return w->hitDepth > 0; });
            }
    }
    // The host replaying a guest's hit: the boss's own code asks where the player is (in front or
    // behind): the guest who hit it.
    // G2C_FORCE_TRUE=<address>,... (testing): those functions answer true (a boss's check on where its
    // hitter stands, or what hit it: Glamdozer's side, Whomp King's weak spot, Megahammer's Bullet
    // Bill), so a scripted hit gets past it as a player's would; what follows is the game's own
    if (const char* e = std::getenv("G2C_FORCE_TRUE"))
        for (std::string v = e; !v.empty();) {
            const std::size_t comma = std::min(v.find(','), v.size());
            const u32 fn = static_cast<u32>(std::strtoul(v.substr(0, comma).c_str(), nullptr, 16));
            v = comma < v.size() ? v.substr(comma + 1) : std::string();
            if (const FuncSym* sym = mSyms.containing(fn); sym && sym->addr == fn)
                hook(sym->name, [](CpuContext& c) {
                    c.gpr[3] = 1, c.pc = c.lr;
                    return true;
                });
        }
    // Digga-Leg (TwoLegs): fn_80107020 brings back the first dead actor of a group of his (+0x10
    // the actors, +0x14 how many) and sets it off as the last live one goes; with none dead it reads
    // a null actor's rail (isRailGoingToEnd) and the game stops. Its own game never calls it so, but
    // on a guest the nerve that calls it is the host's, and the guest's group isn't the host's (seen
    // in the boss regression): with none dead, skipped
    hook("fn_80107020", [this](CpuContext& c) {
        const u32 g = c.gpr[3];
        if (!mMem->isMapped(g + 0x10, 8)) return false;
        const u32 actors = mMem->read32(g + 0x10), n = mMem->read32(g + 0x14);
        for (u32 i = 0; i < n && i < 64; i++) {
            const u32 a = mMem->isMapped(actors + i * 4, 4) ? mMem->read32(actors + i * 4) : 0;
            if (!a || !mMem->isMapped(a + kActorDead, 1) || mMem->read8(a + kActorDead)) return false;
        }
        c.pc = c.lr;
        return true;
    });
    // Major Burrows (Dodoryu): a hit goes to his running state, (+0xD4)[*(+0xD0)]; once the last one
    // ends, nextState moves the index to the count (+0x114) and kills him. On a guest whose copy
    // followed the host's defeat scene, a hit still on its way reached the dead boss and read past
    // the states (the guest's game stopped in the boss regression): refused then, as the game's own
    // dead actor would never get it
    for (const char* fn : {"receiveMsgPlayerAttack__7DodoryuFUlP9HitSensorP9HitSensor", "attackSensor__7DodoryuFP9HitSensorP9HitSensor"}) {
        const bool msg = fn[0] == 'r';
        hook(fn, [this, msg](CpuContext& c) {
            const u32 b = c.gpr[3];
            if (!mMem->isMapped(b + 0x114, 4) || mMem->read32(b + 0xD0) < mMem->read32(b + 0x114)) return false;
            if (msg) c.gpr[3] = 0;
            c.pc = c.lr;
            return true;
        });
    }
    // G2C_NO_DAMAGE=1 (testing): this player loses no life and isn't killed outright (boss tests:
    // players who stand still in a fight), crushed, burnt or knocked into space either: no game-over
    // nerve on this player's MarioActor (its Wait instead: 0x807D4E38-0x807D4E54, as the bubble's),
    // no game-over scene
    if (std::getenv("G2C_NO_DAMAGE")) {
        for (const char* fn : {"decLife__10MarioActorFUs", "forceKill__10MarioActorFUl", "requestStartGameOverDemo__2MRFv"})
            hook(fn, [](CpuContext& c) {
                c.pc = c.lr;
                return true;
            });
        hook("setNerve__9LiveActorFPC5Nerve", [w](CpuContext& c) {
            if (w->mario && c.gpr[3] == w->mario && c.gpr[4] >= 0x807D4E38 && c.gpr[4] <= 0x807D4E54) c.gpr[4] = 0x807D4E34;
            return false;
        });
    }
    // A boss goes for its aim, the nearest player (chosen each frame, below): MR::getPlayerPos and
    // getPlayerCenterPos asked by its code, directly or through MR's player helpers (calcVecToPlayerH,
    // isNearPlayer, turnDirectionToPlayerDegree...), give that teammate's position. Never inside a
    // message or a hit (receiveMsg*, attackSensor, calls=, own=: those are about this player's own Mario)
    // nor in its scenes.
    // what = 0 its feet, 1 its middle (getPlayerCenterPos), 2 its gravity (getPlayerGravity: down
    // from its base matrix), 3 its base matrix (getPlayerBaseMtx), 4 on the ground or not
    // (isOnGroundPlayer: returned as 1 + the answer); 0 when the question isn't the boss's
    auto aimAt = [this, w](CpuContext& c, int what) -> u32 {
        const bool center = what == 1;
        if (w->bosses.empty() || !w->stage || !coopNet || !coopNet->active()) return 0;
        enum : u8 { kOther, kHelper, kMsg, kBossCode };
        auto kindOf = [&](u32 ret) {
            if (const auto it = w->aimFrames.find(ret); it != w->aimFrames.end()) return it->second;
            const FuncSym* f = mSyms.containing(ret);
            const std::string n = f ? f->name : std::string();
            u8 k = kOther;
            bool call = false;
            for (const BossCfg& cfg : w->bossCfgs)
                call = call || (f && (std::find(cfg.calls.begin(), cfg.calls.end(), f->addr) != cfg.calls.end() || std::find(cfg.own.begin(), cfg.own.end(), f->addr) != cfg.own.end()));
            if (call || n.find("receiveMsg") != std::string::npos || n.find("receiveMessage") != std::string::npos || n.find("receiveOtherMsg") != std::string::npos || n.find("attackSensor") != std::string::npos)
                k = kMsg;
            else if (std::any_of(w->bossCfgs.begin(), w->bossCfgs.end(), [ret](const BossCfg& cfg) { return ret >= cfg.codeLo && ret < cfg.codeHi; }))
                k = kBossCode;
            else if (n.find("Player") != std::string::npos && n.find("__2MRF") != std::string::npos)
                for (const char* pre : {"calc", "is", "turn", "moveAndTurn", "escapeFrom"})
                    if (n.starts_with(pre)) k = kHelper;
            return w->aimFrames[ret] = k;
        };
        // up the stack (a frame's caller's return address sits at its back chain +4): MR's helpers,
        // then the boss's code, and no message or hit above it
        const CoopWorldState::Boss* boss = nullptr;
        u32 obj = 0, ret = c.lr, sp = c.gpr[1];
        for (int depth = 0; depth < 10; depth++) {
            const u8 k = kindOf(ret);
            if (k == kMsg || (!boss && k == kOther)) return 0;
            if (!boss && k == kBossCode) {
                for (const auto& [o, b] : w->bosses)
                    if (ret >= b.cfg->codeLo && ret < b.cfg->codeHi) boss = &b, obj = o;
                if (!boss) return 0;
            }
            if (!mMem->isMapped(sp, 4) || !(sp = mMem->read32(sp)) || !mMem->isMapped(sp + 4, 4)) break;
            ret = mMem->read32(sp + 4);
        }
        if (!boss || boss->aim < 0 || bossInScene(*mMem, obj, *boss->cfg)) return 0;
        const CoopRemote& r = coopNet->remotes()[boss->aim];
        if (!r.info.present || r.states.empty()) return 0;
        const PlayerState& s = r.states.back();
        if (what == 4) return (s.actionFlags & kCoopInAir) ? 1u : 2u;
        float p[3] = {s.pos[0], s.pos[1], s.pos[2]};
        const float x = s.rotQuat[0], y = s.rotQuat[1], z = s.rotQuat[2], q = s.rotQuat[3];
        const float up[3] = {2 * (x * y - q * z), 1 - 2 * (x * x + z * z), 2 * (y * z + q * x)};  // (the base matrix's columns)
        if (what == 2) {
            for (int i = 0; i < 3; i++) mMem->write32(kAimPos + 0x20 + i * 4, std::bit_cast<u32>(-up[i]));
            return kAimPos + 0x20;
        }
        if (what == 3) {
            const float side[3] = {1 - 2 * (y * y + z * z), 2 * (x * y + q * z), 2 * (x * z - q * y)}, front[3] = {2 * (x * z + q * y), 2 * (y * z - q * x), 1 - 2 * (x * x + y * y)};
            for (int i = 0; i < 3; i++) {
                const float row[4] = {side[i], up[i], front[i], p[i]};
                for (int j = 0; j < 4; j++) mMem->write32(kAimPos + 0x30 + (i * 4 + j) * 4, std::bit_cast<u32>(row[j]));
            }
            return kAimPos + 0x30;
        }
        if (center)  // its middle: up from its feet
            for (int i = 0; i < 3; i++) p[i] += up[i] * kCoopBubbleRise;
        const u32 at = kAimPos + (center ? 0x10 : 0);
        for (int i = 0; i < 3; i++) mMem->write32(at + i * 4, std::bit_cast<u32>(p[i]));
        return at;
    };
    sessionHook("getPlayerPos__2MRFv", [this, w, aimAt](CpuContext& c) {
        u32 at = w->hitHi && mCoopApplying && c.lr >= w->hitLo && c.lr < w->hitHi ? kHitPos : 0;
        if (!at && !(at = aimAt(c, 0))) return false;
        c.gpr[3] = at, c.pc = c.lr;
        return true;
    });
    sessionHook("getPlayerCenterPos__2MRFv", [aimAt](CpuContext& c) {
        const u32 at = aimAt(c, 1);
        if (!at) return false;
        c.gpr[3] = at, c.pc = c.lr;
        return true;
    });
    // its other questions about the player, asked by the boss's code: the same teammate's gravity,
    // base matrix (which way it faces) and whether it's on the ground
    sessionHook("getPlayerGravity__2MRFv", [aimAt](CpuContext& c) {
        const u32 at = aimAt(c, 2);
        if (!at) return false;
        c.gpr[3] = at, c.pc = c.lr;
        return true;
    });
    sessionHook("getPlayerBaseMtx__2MRFv", [aimAt](CpuContext& c) {
        const u32 at = aimAt(c, 3);
        if (!at) return false;
        c.gpr[3] = at, c.pc = c.lr;
        return true;
    });
    sessionHook("isOnGroundPlayer__2MRFv", [aimAt](CpuContext& c) {
        const u32 v = aimAt(c, 4);
        if (!v) return false;
        c.gpr[3] = v - 1, c.pc = c.lr;
        return true;
    });

    // Spectate: CameraDirector::movement (r3 the director) takes its target from its holder
    // (director +0x3C: {vtable, the target now, the actor target, the player target}). While this
    // player watches a teammate, the director's own matrix target (CameraTargetMtx at director
    // +0x184: its matrix rows at +0x14, "last move forgotten" +0x8C) is put where the teammate
    // is, facing as they face, and made the target. Stopping gives the player target back and
    // resets the camera onto Mario (director +0x1B8: reset next frame). A target the game sets
    // itself (a scene's camera) ends the watching.
    hook("movement__14CameraDirectorFv", [this, w](CpuContext& c) {
        const u32 dir = c.gpr[3];
        if (!mMem->isMapped(dir + kDirectorResetCamera, 4)) return false;
        if (w->resetCamera) mMem->write8(dir + kDirectorResetCamera, 1), w->resetCamera = false;
        const u32 holder = mMem->read32(dir + 0x3C), obj = mMem->read32(dir + 0x184);
        if (!mMem->isMapped(holder, 16)) return false;
        const int want = coopSpectate.load();
        int now = coopSpectating.load();
        const CoopRemote* r = want >= 0 && want < kCoopMaxPlayers && want != coopNet->localId() ? &coopNet->remotes()[want] : nullptr;
        const bool can = r && !coopPartyBlocks(want) && r->info.present && !r->states.empty() && r->info.galaxy == w->galaxy && r->info.scenario == w->scenario && w->stage &&
                         mMem->isMapped(obj, 0x94) && (now >= 0 || mMem->read32(holder + 4) == mMem->read32(holder + 12));
        if (can && now >= 0 && mMem->read32(holder + 4) != obj) {
            coopSpectate = -1;  // the game took the camera (a scene): watching ends
        } else if (can) {
            const PlayerState& s = r->states.back();
            const float x = s.rotQuat[0], y = s.rotQuat[1], z = s.rotQuat[2], q = s.rotQuat[3];
            const float m[3][4] = {{1 - 2 * (y * y + z * z), 2 * (x * y - q * z), 2 * (x * z + q * y), s.pos[0]},
                                   {2 * (x * y + q * z), 1 - 2 * (x * x + z * z), 2 * (y * z - q * x), s.pos[1]},
                                   {2 * (x * z - q * y), 2 * (y * z + q * x), 1 - 2 * (x * x + y * y), s.pos[2]}};
            for (int i = 0; i < 3; i++)
                for (int j = 0; j < 4; j++) mMem->write32(obj + 0x14 + (i * 4 + j) * 4, std::bit_cast<u32>(m[i][j]));
            if (now != want) {
                mMem->write8(obj + 0x8C, 1);  // no "move" from Mario to them (the follow camera would turn)
                w->spectateStarted = true;
                coopNotice("watching " + r->info.name + (coopPartyWatching() ? " (Tab: the next player)" : " (Tab to stop)"));
            }
            mMem->write32(holder + 4, obj);
            coopSpectating = want;
            return false;
        }
        if (now >= 0) {
            // back to this player's Mario, at once (when the camera is still ours: not in a scene)
            if (mMem->read32(holder + 4) == obj) {
                mMem->write32(holder + 4, mMem->read32(holder + 12));
                mMem->write8(obj + 0x8C, 1);
                mMem->write8(dir + kDirectorResetCamera, 1);
            }
            coopSpectating = -1;
            if (want >= 0) coopSpectate = -1;
        }
        return false;
    });

    // G2C_AUTO_YES=1 (testing): a yes/no window (the pause menu's "Play as ...?") is answered yes a
    // second after it appears
    if (std::getenv("G2C_AUTO_YES")) {
        static u64 shownAt = 0;
        static u32 window = 0;
        hook("appear__13SysInfoWindowFPCcQ213SysInfoWindow11SysInfoTypeQ213SysInfoWindow14SysInfoTextPosQ213SysInfoWindow18SysInfoMessageType", [this](CpuContext& c) {
            shownAt = mMmio.viFrames(), window = c.gpr[3];
            return false;
        });
        // (the pause menu waits for the window to be gone, MR::isDead, then reads its answer)
        hook("isDead__2MRFPC11LayoutActor", [this](CpuContext& c) {
            if (!shownAt || c.gpr[3] != window || mMmio.viFrames() <= shownAt + 60) return false;
            c.gpr[3] = 1, c.pc = c.lr;
            return true;
        });
        for (const char* fn : {"isSelectedYes__13SysInfoWindowCFv", "isDisappear__13SysInfoWindowCFv"})
            hookAfter(fn, [this](CpuContext& c) {
                if (shownAt && mMmio.viFrames() > shownAt + 60) c.gpr[3] = 1;
            });
        hook("kill__13SysInfoWindowFv", [](CpuContext&) {
            shownAt = 0;
            return false;
        });
    }

    // the co-op particles (puppets' dust, sparkles), drawn in the 3D scene (coop_interact.cpp)
    hook("executeDrawAfterIndirect__13SceneFunctionFv", [this](CpuContext&) {
        constexpr u32 kJ3DSysView = 0x8072C240;  // j3dSys: its view matrix first
        if (mMem->isMapped(kJ3DSysView, 48)) {
            for (int i = 0; i < 12; i++) mCoopView[i] = mMem->read_f32(kJ3DSysView + i * 4);
            mCoopViewSet = true;
        }
        coopParticlesDraw();
        return false;
    });

    hook("addPlayerLeft__2MRFi", [this, counter](CpuContext& c) {
        const s32 n = static_cast<s32>(c.gpr[3]);
        const FuncSym* by = mSyms.containing(c.lr);
        if (n > 0 && !(by && by->name.find("Coin") != std::string::npos)) counter(0, 0, n, ("lives +" + std::to_string(n)).c_str());
        return false;
    });

    // Stage switches (StageSwitchFunction: every SwitchIdInfo on/off ends here; a SwitchIdInfo is
    // {JMapIdInfo* {id, zone}, bool global}).
    for (const bool on : {true, false}) {
        hook(on ? "onSwitchBySwitchIdInfo__19StageSwitchFunctionFRC12SwitchIdInfo" : "offSwitchBySwitchIdInfo__19StageSwitchFunctionFRC12SwitchIdInfo",
             [this, w, on, send, switchKey, isBossStartSwitch](CpuContext& c) {
                 if (mCoopApplying || !coopNet->active() || !mMem->isMapped(c.gpr[3], 8)) return false;
                 // In a Hide and Seek round no boss starts (its fight would show everyone where a hider is, and its
                 // star would end the stage): a boss's SW_A stays off, whatever turns it on (its arena's SwitchArea,
                 // or a chain of switches, as the Whomp King's)
                 if (on && coopPartySkipping() && isBossStartSwitch(c.gpr[3])) {
                     static u64 told = 0;
                     if (mMmio.viFrames() > told + 600) told = mMmio.viFrames(), log("[party] a boss's switch held off (no bosses in a round)");
                     c.pc = c.lr;
                     return true;
                 }
                 // a SwitchArea's switch is about where this player is (on while they stand in it):
                 // each player's own (shared, two players in different places would turn it back
                 // and forth). A spin area's (SpinSwitchArea: Flip-Swap) is shared.
                 const FuncSym* by = mSyms.containing(c.lr);
                 if (by && by->name.find("__10SwitchArea") != std::string::npos) {
                     // A boss's SW_A (its arena's switch) turned on here, while no boss here has
                     // started anywhere: the bosses run on this player's game from now on (the lead
                     // otherwise is the lowest id here, whose boss would wait for them to come). The
                     // switch itself stays this player's own, so the others' games don't play its
                     // intro (which moves their player into the arena): they follow this one's boss.
                     const u8 me = coopNet->localId();
                     if (on && isBossStartSwitch(c.gpr[3]) && w->bossLead != me && w->leadClaim == 0xFF && w->stage) {
                         bool started = false;
                         for (const auto& [obj, b] : w->bosses)
                             started = started || (b.wantSet && !b.firstNerves.empty() && b.want.size() >= b.firstNerves.size() &&
                                                   !std::equal(b.firstNerves.begin(), b.firstNerves.end(), b.want.begin()));
                         if (!started) {
                             w->bossLead = me, w->leadClaim = me;
                             send(kWorldBossLead, {w->stage}, "the bosses here run on this player's game: their arena's switch went on here first");
                         }
                     }
                     // a clone generator's switch going on is shared (only on: each player's own area
                     // turns it off for them, and the clones of the others stay)
                     const u32 swi = mMem->read32(c.gpr[3]);
                     if (!on || !mMem->isMapped(swi, 4) || !w->cloneSwitches.count(static_cast<s32>(mMem->read32(swi)))) return false;
                 }
                 // Each player's own too: switches set by the music or a timer, which each copy runs
                 // in step on its own (the beat blocks: SoundSyncSwitch, RepeatTimerSwitch and the
                 // RepeatTimerSwitchingBlock nerves at fn_802F0EE0..fn_802F1290), by the time a
                 // player stands in an area (CumulativeTimerSwitchArea), or worked out from other
                 // switches each copy has (SwitchSynchronizer: Flip-Swap's second switch). Sent, the
                 // two copies' beats were applied to each other and the blocks fought
                 static const u32 rtsbLo = mSyms.addressOf("control__25RepeatTimerSwitchingBlockFv");
                 static const u32 rtsbHi = mSyms.addressOf("fn_802F1290") ? mSyms.addressOf("fn_802F1290") + 0x24C : 0;
                 if (rtsbLo && rtsbHi && c.lr >= rtsbLo && c.lr < rtsbHi) return false;
                 if (w->ownSwitches) return false;
                 if (by)
                     for (const char* own : {"15SoundSyncSwitch", "17RepeatTimerSwitch", "25CumulativeTimerSwitchArea", "18SwitchSynchronizer"})
                         if (by->name.find(own) != std::string::npos) return false;
                 const u32 info = mMem->read32(c.gpr[3]);
                 if (!mMem->isMapped(info, 8)) return false;
                 const s32 id = static_cast<s32>(mMem->read32(info)), zone = static_cast<s32>(mMem->read32(info + 4));
                 const u8 global = mMem->read8(c.gpr[3] + 4) ? 1 : 0;
                 u8& known = w->switches.try_emplace(switchKey(zone, id, global), 2).first->second;
                 if (known == (on ? 1 : 0)) return false;
                 known = on ? 1 : 0;
                 char what[160];
                 std::snprintf(what, sizeof what, "switch zone %d id %d%s %s, by %s", zone, id, global ? " (global)" : "", on ? "on" : "off", by ? by->name.c_str() : "?");
                 send(kWorldSwitch, {static_cast<u32>(zone), static_cast<u32>(id), global, on ? 1u : 0u}, what);
                 return false;
             });
    }
    // A star bit crystal's break turns its switch on, which makes its star bits appear: the breaker's
    // alone (the crystal itself goes for everyone: [items]), or every player got a burst of them
    hook("exeBreak__16StarPieceClusterFv", [w](CpuContext&) { ++w->ownSwitches; return false; });
    hookAfter("exeBreak__16StarPieceClusterFv", [w](CpuContext&) { --w->ownSwitches; });
    hook("onGlobalSwitchById__19StageSwitchFunctionFi", [this, w, send, switchKey](CpuContext& c) {
        if (mCoopApplying || !coopNet->active()) return false;
        const s32 bit = static_cast<s32>(c.gpr[3]);
        u8& known = w->switches.try_emplace(switchKey(-2, bit, 0), 2).first->second;
        if (known == 1) return false;
        known = 1;
        send(kWorldGlobalSwitch, {static_cast<u32>(bit)}, "global switch " + std::to_string(bit) + " on");
        return false;
    });

    // Chests opened (TreasureBoxCracked::makeOpen; one of data/coop_sync_actors.txt's): open for
    // everyone (it stays where it is, so the dead flag can't carry it)
    hook("makeOpen__18TreasureBoxCrackedFv", [this, w, send](CpuContext& c) {
        if (mCoopApplying || !coopNet->active()) return false;
        const auto it = w->actors.find(c.gpr[3]);
        if (it != w->actors.end() && w->chestsOpened.insert(it->second.id).second) send(kWorldChestOpen, {it->second.id}, "chest " + it->second.name + " opened");
        return false;
    });

    // Crystal cages broken (by a spin, a spat Spiny, a shell...): broken for everyone. The cage
    // stays as its pieces (CrystalCage::exeBreak, then BreakAfter), so the dead flag can't carry it.
    hook("exeBreak__11CrystalCageFv", [this, w, send](CpuContext& c) {
        if (mCoopApplying || !coopNet->active()) return false;
        const auto it = w->actors.find(c.gpr[3]);
        if (it != w->actors.end() && w->cagesBroken.insert(it->second.id).second) send(kWorldCageBreak, {it->second.id}, "cage " + it->second.name + " broken");
        return false;
    });
    // A Gourmet Luma fed (TicoFatStarPiece: fn_8036A380(this, count) takes count off what it still
    // wants, +0x170, and shows the meter): fed as much on everyone's, so there's one counter
    hook("fn_8036A380", [this, w, send](CpuContext& c) {
        if (mCoopApplying || !coopNet->active() || static_cast<s32>(c.gpr[4]) <= 0) return false;
        const auto it = w->actors.find(c.gpr[3]);
        if (it != w->actors.end() && it->second.kind == kKindFed) send(kWorldFed, {it->second.id, c.gpr[4]}, it->second.name + " fed " + std::to_string(c.gpr[4]));
        return false;
    });

    // ... and in every player's save (the Gourmet Luma storage: fn_804D39D0 adds to the world's record through
    // fn_804DE350): those in another stage, whose Luma isn't here to be fed, get it from this
    hook("fn_804DE350", [this, w, send](CpuContext& c) {
        static const u32 fromFeed = mSyms.addressOf("fn_804D39D0") + 0x40;  // (its call to this)
        if (trace && (c.lr == fromFeed || mCoopApplying)) {
            const u32 arr = mMem->read32(c.gpr[3] + 8);
            log("[world] Gourmet Luma record " + std::to_string(c.gpr[4]) + " was " + std::to_string(mMem->isMapped(arr + c.gpr[4] * 2, 2) ? mMem->read16(arr + c.gpr[4] * 2) : 0) + ", +" + std::to_string(static_cast<s32>(c.gpr[5])) + (mCoopApplying ? " (from a player's feeding)" : ""));
        }
        if (c.lr == fromFeed && static_cast<s32>(c.gpr[5]) > 0) send(kWorldFedSave, {c.gpr[4], c.gpr[5]}, "Gourmet Luma record " + std::to_string(c.gpr[4]) + " fed " + std::to_string(c.gpr[5]));
        return false;
    });

    // A coin Luma that has eaten its fill (TicoFatCoin: fn_803691E0(this, 1) saves it as fed and makes
    // its planet appear, at the end of its transformation): done on everyone's
    hook("fn_803691E0", [this, w, send](CpuContext& c) {
        if (mCoopApplying || !coopNet->active() || !c.gpr[4]) return false;
        const auto it = w->actors.find(c.gpr[3]);
        if (it != w->actors.end() && it->second.kind == kKindLuma && w->lumaDone.insert(it->second.id).second) send(kWorldLumaDone, {it->second.id}, it->second.name + " done");
        return false;
    });

    // Races (a Fluzzard's, against the Jibberjays): each player races in their own game; who
    // reaches the goal, and in what time, is told to everyone in the stage, so they race each other
    // too (the order among the players: who finished first)
    auto ordinal = [](std::size_t n) { return std::to_string(n) + (n == 1 ? "st" : n == 2 ? "nd" : n == 3 ? "rd" : "th"); };
    auto raceTime = [](u32 frames) {
        char b[32];
        std::snprintf(b, sizeof b, "%u:%02u.%02u", frames / 3600, frames / 60 % 60, frames % 60 * 100 / 60);
        return std::string(b);
    };
    hook("startRacer__11PlayerRacerFv", [this, w](CpuContext&) {
        w->raceStart = mMmio.viFrames(), w->raceFinished.clear();
        return false;
    });
    hook("goalRacer__11PlayerRacerFv", [this, w, send, ordinal, raceTime](CpuContext&) {
        if (!w->raceStart || !coopNet->active()) return false;
        const u32 frames = static_cast<u32>(mMmio.viFrames() - w->raceStart);
        w->raceStart = 0;
        w->raceFinished.push_back(coopNet->name());
        send(kWorldRaceGoal, {frames}, "race goal in " + raceTime(frames));
        coopNotice("You finished the race in " + raceTime(frames) + " (" + ordinal(w->raceFinished.size()) + " of the players)");
        return false;
    });

    // Power Stars appearing (PowerStarHolder, this player's) and taken.
    for (const char* fn : {"requestAppearPowerStar__15PowerStarHolderFiPCQ29JGeometry8TVec3<f>bb", "appearPowerStarWithoutDemo__15PowerStarHolderFi"})
        hook(fn, [w, send](CpuContext& c) {
            // once per star (two players reaching 100 purple coins each make it appear)
            if (w->stage && w->starsAppeared.insert(static_cast<s32>(c.gpr[4])).second)
                send(kWorldStarAppear, {c.gpr[4]}, "star " + std::to_string(static_cast<s32>(c.gpr[4])) + " appears");
            return false;
        });
    // The Starship's star return scene (StarReturnDemoStarter) asks about the star just got every
    // frame it flies (PowerStar::requestPointLightAtResultSequence: MR::isPowerStarGreen, then
    // isPowerStarBronze, with GameSequenceFunction::getClearedStageName/getClearedPowerStarId). A
    // guest's ship had that record wiped while its scene still flew (resetPlayResultInStage: name
    // blank, star -1); the blank name found no galaxy and the game faulted on the bad ScenarioData
    // (a player's crash report). With no star or no name the answer is now "no" (a plain star's look).
    for (const char* fn : {"isPowerStarGreen__2MRFPCcl", "isPowerStarBronze__2MRFPCcl", "isGrandStar__13GameDataConstFPCcl"})
        hook(fn, [this](CpuContext& c) {
            if (static_cast<s32>(c.gpr[4]) >= 1 && mMem->isMapped(c.gpr[3], 1) && mMem->read8(c.gpr[3])) return false;
            c.gpr[3] = 0;
            return true;
        });
    hook("setClearedPowerStarNum__20GameSequenceFunctionFl", [this, w, send](CpuContext& c) {
        if (!mCoopApplying && coopNet->active() && w->stage) coopNet->addLocalStar();  // (the Race scoreboard's count)
        send(kWorldStarGot, {c.gpr[3]}, "star " + std::to_string(static_cast<s32>(c.gpr[3])) + " taken");
        return false;
    });
}

// A nerve address a peer sent is used as a pointer the game calls through, so it must be a real Nerve:
// an object in the DOL's data or bss (where the nerves live), whose vtable is in the DOL's data and whose
// execute slot (the first virtual, +8) starts a known function. Anything else, such as low memory a peer
// has written to, is refused.
bool Machine::realNerve(u32 addr) const {
    auto inData = [this](u32 a) {
        if (a & 3) return false;
        for (const DolSection& s : mDol.sections)
            if (!s.isText && a >= s.address && a - s.address < s.size) return true;
        return a >= mDol.bssAddress && a - mDol.bssAddress < mDol.bssSize;
    };
    if (!inData(addr) || !mMem->isMapped(addr, 4)) return false;
    const u32 vt = mMem->read32(addr);
    if (!inData(vt) || !mMem->isMapped(vt, 12)) return false;
    const u32 fn = mMem->read32(vt + 8);
    const FuncSym* sym = mSyms.containing(fn);
    return sym && sym->addr == fn;
}

bool Machine::coopWorldFrame(u32 actor, const std::string& galaxy, s32 scenario, u32 r13, std::vector<GuestChain::Call>& calls) {
    auto w = mCoopWorld;
    if (!w) return false;
    w->playerActor = actor;
    static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
    if (static bool once = false; !once && std::getenv("G2C_NERVE_SELFTEST")) {  // (a check of realNerve, logged once)
        once = true;
        for (const u32 t : {0u, 0x80002F60u, mDol.entryPoint, 0x807D4248u, 0x41414141u}) {
            char m[96];
            std::snprintf(m, sizeof m, "[world] nerve selftest %08X -> %d", t, realNerve(t) ? 1 : 0);
            log(m);
        }
    }
    static const u32 onSwitch = mSyms.addressOf("onSwitchBySwitchIdInfo__19StageSwitchFunctionFRC12SwitchIdInfo");
    static const u32 offSwitch = mSyms.addressOf("offSwitchBySwitchIdInfo__19StageSwitchFunctionFRC12SwitchIdInfo");
    static const u32 onGlobal = mSyms.addressOf("onGlobalSwitchById__19StageSwitchFunctionFi");
    static const u32 starHolder = mSyms.addressOf("getPowerStarHolder__13EventFunctionFv");
    static const u32 starAppear = mSyms.addressOf("appearPowerStarWithoutDemo__15PowerStarHolderFi");
    static const u32 starCleared = mSyms.addressOf("setClearedPowerStarNum__20GameSequenceFunctionFl");
    static const u32 starDemo = mSyms.addressOf("requestPowerStarGetDemo__2MRFv");
    static const u32 change = mSyms.addressOf("requestChangeStage__20GameSequenceFunctionFPCcllRC10JMapIdInfo");
    static const u32 starship = mSyms.addressOf("requestChangeStageMarioFaceShip__20GameSequenceFunctionFll");
    static const u32 setInStage = mSyms.addressOf("setInStage__18GameSequenceInGameFPCc");
    static const u32 restartAt = mSyms.addressOf("setRestartMarioNo__2MRFRC10JMapIdInfo");
    static const u32 setPos =mSyms.addressOf("setPlayerPosAndWait__2MRFRCQ29JGeometry8TVec3<f>b");
    static const u32 gravity = mSyms.addressOf("updateGravityVec__10MarioActorFbb");
    static const u32 chipGet = mSyms.addressOf("requestGet__8ChipBaseFP9HitSensorP9HitSensor");
    static const u32 strayGlad = mSyms.addressOf("startGlad__9StrayTicoFv");
    static const u32 incCoin = mSyms.addressOf("incCoin__2MRFiP9LiveActor");
    static const u32 decCoin = mSyms.addressOf("decCoin__2MRFi");
    static const u32 incPurple = mSyms.addressOf("incPurpleCoin__2MRFv");
    static const u32 addLives = mSyms.addressOf("addPlayerLeft__2MRFi");
    static const u32 coinGet = mSyms.addressOf("noticeGetCoin__4CoinFv");
    static const u32 medalGet = mSyms.addressOf("collectTicoCoinInStage__20GameSequenceFunctionFv");

    // this player's stage (a new one: what was known of the last one goes)
    const u32 stage = galaxy.empty() || galaxy == "FileSelect" ? 0 : stageKey(galaxy, scenario);
    if (stage != w->stage) {
        w->stage = stage, w->galaxy = galaxy, w->scenario = scenario, w->stageSince = mMmio.viFrames();
        w->resetStage();
        if (stage && trace) {
            std::map<std::string, int> kinds;
            for (const auto& [obj, t] : w->actors) kinds[t.name]++;
            std::string list;
            for (const auto& [n, k] : kinds) list += " " + n + "x" + std::to_string(k);
            log("[world] in " + galaxy + " #" + std::to_string(scenario) + ", shared actors:" + (list.empty() ? std::string(" none") : list));
        }
    }

    // events received: this stage's wait to be applied, others' are left
    std::vector<CoopWorldEvent> events;
    coopNet->takeWorld(events);
    {   // players whose mods differ from this one's (CoopNet::setLocalMods)
        std::vector<std::string> notes;
        coopNet->takeNotes(notes);
        for (const std::string& n : notes) coopNotice(n);
    }
    auto& remotes = coopNet->remotes();
    for (const CoopWorldEvent& e : events) {
        Read r{e.payload};
        CoopWorldApply a;
        a.kind = r.u8_(), a.from = e.from;
        const u32 at = r.u32_();
        if (r.ok && a.kind == kWorldFedSave) {
            // (the feeder's stage: those in it have its Luma, which kWorldFed feeds and saves)
            const u32 idx = r.u32_(), n = r.u32_();
            if (r.ok && at != stage && idx < 256 && n > 0 && n <= 10000 && w->fedSaves.size() < 64) w->fedSaves.emplace_back(idx, n);
            continue;
        }
        if (!r.ok || !stage || at != stage) continue;
        if (a.kind == kWorldPoses) {
            // moving enemies: each follows the poses of the player nearest to it who has it in view
            // (each pose says how far its sender is; a nearer one takes over below 0.8 of the
            // driver's distance, or at about the same with a lower id); a pose shown a little later
            // than sent, between two
            const u64 now = mMmio.viFrames();
            const u32 tick = r.u32_();
            const u32 n = r.u8_();
            if (!r.ok || e.from >= kCoopMaxPlayers) continue;
            const double d = static_cast<double>(now) - tick;
            double& off = w->clockOff[e.from];
            if (!w->clockSet[e.from] || d < off || d > off + 600) off = d, w->clockSet[e.from] = true;
            else off += 0.02;  // (a late one: the clock creeps, an early one sets it)
            for (u32 i = 0; i < n && r.ok; i++) {
                const u32 id = r.u32_();
                EnemyPose p;
                for (float& v : p.pos) v = std::bit_cast<float>(r.u32_());
                const u32 pq = r.u32_();
                p.nerve = r.u32_();
                const float dist = std::bit_cast<float>(r.u32_());
                if (!r.ok) break;
                if (!realNerve(p.nerve)) {
                    if (trace) log("[world] pose with a nerve that is not one dropped: " + std::to_string(p.nerve));
                    continue;
                }
                // the rotation: smallest three (the largest's index in the top 2 bits, 10 bits each)
                const u32 big = pq >> 30;
                float sum = 0;
                for (u32 k = 0, j = 0; k < 4; k++) {
                    if (k == big) continue;
                    const float v = (static_cast<float>(pq >> (20 - j * 10) & 0x3FF) / 1023.0f * 2 - 1) * 0.70710678f;
                    p.q[k] = v, sum += v * v, j++;
                }
                p.q[big] = std::sqrt(std::max(0.0f, 1 - sum));
                p.t = tick + off;
                const auto it = w->actorById.find(id);
                if (it == w->actorById.end()) continue;
                CoopWorldState::Tracked& t = w->actors[it->second];
                const bool valid = t.driver != 0xFF && now <= t.driverUntil;
                bool take = !valid || e.from == t.driver || dist < t.driverDist * 0.8f || (dist < t.driverDist * 1.25f && e.from < t.driver);
                if (t.kind == kKindShot && valid && e.from != t.driver) {
                    // once a Bill chases its driver's player, a nearer player doesn't take it over (its aim would snap): only
                    // another chasing one with a lower id does; a chasing sender does take it from one that isn't
                    const u32 own = t.driver == coopNet->localId() ? spineNerve(*mMem, mMem->read32(it->second + kActorSpine)) : t.driverNerve;
                    if (killerYoshi(own)) take = killerYoshi(p.nerve) && e.from < t.driver;
                    else if (killerYoshi(p.nerve)) take = true;
                    else if (killerChasing(own)) take = killerChasing(p.nerve) && e.from < t.driver;
                    else if (killerChasing(p.nerve)) take = true;
                }
                if (take) {
                    if (t.driver != e.from) {
                        t.poses.clear();
                        if (trace && t.kind == kKindShot) {
                            char m[96];
                            std::snprintf(m, sizeof m, "[world] %s %08X driver %u -> %u, nerve %08X (was %08X)", t.name.c_str(), t.id, t.driver, e.from, p.nerve, t.driverNerve);
                            log(m);
                        }
                    }
                    t.driver = e.from, t.driverDist = dist, t.driverUntil = now + 120;
                }
                if (e.from == t.driver) t.driverNerve = p.nerve;
                if (e.from != t.driver || (!t.poses.empty() && p.t <= t.poses.back().t)) continue;
                t.poses.push_back(p);
                while (t.poses.size() > 12) t.poses.pop_front();
            }
            continue;
        }
        if (a.kind == kWorldBossState || a.kind == kWorldBossMove || a.kind == kWorldBossHit || a.kind == kWorldBossLocal || a.kind == kWorldBossHitBack) {
            const auto bi = w->bossById.find(r.u32_());
            if (!r.ok || bi == w->bossById.end()) continue;
            if ((a.kind == kWorldBossState || a.kind == kWorldBossMove) && e.from != w->bossLead) continue;  // (only the lead's)
            CoopWorldState::Boss& boss = w->bosses[bi->second];
            if (a.kind == kWorldBossState) {
                const u32 n = r.u32_();
                std::vector<u32> nerves;
                for (u32 i = 0; i < n && i < 48 && r.ok; i++) nerves.push_back(r.u32_());
                for (u32& nv : nerves)
                    if (nv && !realNerve(nv)) nv = 0;  // (0 is skipped when applied)
                const u32 parts = r.u32_();
                const u8 flags = r.u8_();  // dead (its death plays out from its nerves), model hidden (bit 1)
                if (!r.ok) continue;
                boss.want = nerves, boss.wantParts = parts, boss.wantSet = true, boss.wantHidden = (flags >> 1) & 1;
                if (trace) {
                    char m[128];
                    std::snprintf(m, sizeof m, "[world] boss %s: nerve %08X, state nerves", boss.cfg->name.c_str(), nerves.empty() ? 0 : nerves[0]);
                    std::string s = m;
                    for (std::size_t i = 1; i < nerves.size(); i++) {
                        std::snprintf(m, sizeof m, " %08X", nerves[i]);
                        s += m;
                    }
                    std::snprintf(m, sizeof m, ", parts down %X", parts);
                    log(s + m);
                }
            } else if (a.kind == kWorldBossMove) {
                std::vector<u8> t;
                while (r.at < r.b.size()) t.push_back(r.u8_());
                // its speed from the last two (they come 20 times a second, bunched by the network)
                const u64 now = mMmio.viFrames();
                auto f = [](const std::vector<u8>& v, u32 i) { return std::bit_cast<float>(static_cast<u32>(v[i * 4] << 24 | v[i * 4 + 1] << 16 | v[i * 4 + 2] << 8 | v[i * 4 + 3])); };
                if (t.size() >= 12 && boss.target.size() >= 12 && boss.targetAt) {
                    const float dt = static_cast<float>(std::clamp<u64>(now - boss.targetAt, 1, 10));
                    for (u32 i = 0; i < 3; i++) {
                        const float v = (f(t, i) - f(boss.target, i)) / dt;
                        boss.targetVel[i] = std::fabs(v) < 200.0f ? v : 0.0f;  // (a jump: no speed)
                    }
                }
                boss.target = std::move(t);
                boss.targetAt = now;
            } else if (a.kind == kWorldBossLocal) {
                if (w->bossLead != coopNet->localId()) continue;
                CoopWorldState::LocalHit h;
                h.boss = bi->second, h.from = e.from;
                const u32 nr = r.u32_();
                for (u32 i = 0; i < nr && i < 48 && r.ok; i++) {
                    const u32 x = r.u32_(), y = r.u32_(), z = r.u32_();
                    if (z && !realNerve(z)) continue;  // (a nerve that isn't one: the request is dropped)
                    h.reqs.push_back({x, y, z});
                }
                const u32 nd = r.u32_();
                for (u32 i = 0; i < nd && i < 32 && r.ok; i++) h.deltas.push_back(static_cast<s32>(r.u32_()));
                h.kills = r.u32_();
                if (r.ok) w->localHits.push_back(h);
                while (w->localHits.size() > 256) w->localHits.pop_front();  // (a peer can't make it grow without end)
            } else if (a.kind == kWorldBossHitBack) {
                // this player's own hit, taken by the lead's boss: its feedback is played here
                // (below). The reaction's name is a static string, at the same address on every
                // copy; any other address from a peer is refused
                CoopWorldState::Hit h;
                h.boss = bi->second, h.msg = r.u32_(), h.reaction = r.u32_();
                const u8 len = r.u8_();
                for (u8 i = 0; i < len && r.ok; i++) h.sensor += static_cast<char>(r.u8_());
                const bool inData = std::any_of(mDol.sections.begin(), mDol.sections.end(), [&](const DolSection& s) { return !s.isText && h.reaction >= s.address && h.reaction - s.address < s.size; });
                if (r.ok && inData && e.from == w->bossLead && w->hitsBack.size() < 16) w->hitsBack.push_back(h);
            } else if (w->bossLead == coopNet->localId()) {
                CoopWorldState::Hit h;
                h.boss = bi->second, h.msg = r.u32_(), h.from = e.from;
                const u8 len = r.u8_();
                for (u8 i = 0; i < len && r.ok; i++) h.sensor += static_cast<char>(r.u8_());
                for (float& p : h.pos) p = std::bit_cast<float>(r.u32_());
                if (r.ok) w->hits.push_back(h);
            }
            continue;
        }
        if (a.kind == kWorldBossLead) {
            // someone's arena switch started the bosses here first: they run on their game (two at
            // once: the lower id)
            const u32 st = r.u32_();
            if (r.ok && st == w->stage && w->stage && e.from < kCoopMaxPlayers && (w->leadClaim == 0xFF || e.from < w->leadClaim)) {
                w->bossLead = e.from, w->leadClaim = e.from;
                if (trace) log("[world] the bosses here run on " + coopNet->remotes()[e.from].info.name + "'s game (they reached them first)");
            }
            continue;
        }
        if (a.kind == kWorldBubblePop) {
            if (r.u32_() == coopNet->localId() && r.ok) mBubblePopped = true;
            continue;
        }
        if (a.kind == kWorldBubbleRestart) {
            // (1, from an older build: a death on a ride, now that player's alone)
            if (r.u32_() != 1 || !r.ok) mBubbleRestart = true;
            continue;
        }
        switch (a.kind) {
        case kWorldSwitch:
            a.a = static_cast<s32>(r.u32_()), a.b = static_cast<s32>(r.u32_()), a.c = static_cast<u8>(r.u32_()), a.d = static_cast<u8>(r.u32_());
            break;
        case kWorldGlobalSwitch:
        case kWorldStarAppear:
        case kWorldStarGot:
        case kWorldStarKept:
        case kWorldActorDead:
        case kWorldActorAppear:
        case kWorldStray:
        case kWorldChestOpen:
        case kWorldCageBreak:
        case kWorldLumaDone:
        case kWorldRaceGoal: a.a = static_cast<s32>(r.u32_()); break;
        case kWorldFed:
        case kWorldPanelFlip: a.a = static_cast<s32>(r.u32_()), a.b = static_cast<s32>(r.u32_()); break;
        case kWorldCounter: a.a = static_cast<s32>(r.u32_()), a.b = static_cast<s32>(r.u32_()), a.e = static_cast<s32>(r.u32_()); break;
        case kWorldStarBits:
        case kWorldScore: a.a = static_cast<s32>(r.u32_()); break;
        case kWorldCheckpoint: a.a = static_cast<s32>(r.u32_()), a.b = static_cast<s32>(r.u32_()); break;
        case kWorldSnapshot: {
            // the stage as the host has it: each switch, then each defeated actor
            const u32 nSwitch = r.u32_();
            for (u32 i = 0; i < nSwitch && r.ok && i < 4096; i++) {
                CoopWorldApply s;
                s.from = e.from;
                const s32 zone = static_cast<s32>(r.u32_()), id = static_cast<s32>(r.u32_());
                const u8 global = r.u8_(), on = r.u8_();
                if (global == 2) s.kind = kWorldGlobalSwitch, s.a = id;
                else s.kind = kWorldSwitch, s.a = zone, s.b = id, s.c = global, s.d = on;
                if (r.ok && (global != 2 || on)) w->pending.push_back(s);
            }
            const u32 nDead = r.u32_();
            for (u32 i = 0; i < nDead && r.ok && i < 65536; i++) {
                CoopWorldApply s;
                s.from = e.from, s.kind = kWorldActorDead, s.a = static_cast<s32>(r.u32_());
                if (r.ok) w->pending.push_back(s);
            }
            // the counters (coins, purple coins), the stars out, the Silver Stars rescued
            CoopWorldApply n;
            n.from = e.from, n.kind = kWorldCounter, n.a = static_cast<s32>(r.u32_()), n.b = static_cast<s32>(r.u32_());
            if (r.ok && (n.a || n.b)) w->pending.push_back(n);
            const u32 nStars = r.u32_();
            for (u32 i = 0; i < nStars && r.ok && i < 256; i++) {
                CoopWorldApply s;
                s.from = e.from, s.kind = kWorldStarAppear, s.a = static_cast<s32>(r.u32_());
                if (r.ok) w->pending.push_back(s);
            }
            const u32 nStray = r.u32_();
            for (u32 i = 0; i < nStray && r.ok && i < 256; i++) {
                CoopWorldApply s;
                s.from = e.from, s.kind = kWorldStray, s.a = static_cast<s32>(r.u32_());
                if (r.ok) w->pending.push_back(s);
            }
            if (trace)
                log("[world] snapshot: " + std::to_string(nSwitch) + " switch(es), " + std::to_string(nDead) + " defeated, " + std::to_string(n.a) + " coins, " + std::to_string(n.b) + " purple, " +
                    std::to_string(nStars) + " star(s), " + std::to_string(nStray) + " Silver Star(s)");
            continue;
        }
        default: continue;
        }
        if (r.ok) w->pending.push_back(a);
    }

    while (w->pending.size() > 100000) w->pending.pop_front();  // (a snapshot is about 70,000 at most)
    // apply some (a few calls a frame), noted as known so they aren't sent back
    bool applying = false;
    u32 slot = 0;
    // a Gourmet Luma fed by a player in another stage: added to this save's record (once a stage runs: the save is loaded)
    if (stage && !w->fedSaves.empty()) {
        static const u32 fatStorage = mSyms.addressOf("getCurrentGameDataTicoFatStorage__16GameDataFunctionFv"), addRecord = mSyms.addressOf("fn_804DE350");
        while (!w->fedSaves.empty() && fatStorage && addRecord && calls.size() < 46) {
            const auto [idx, n] = w->fedSaves.front();
            w->fedSaves.pop_front();
            const u32 k = static_cast<u32>(calls.size());
            calls.push_back({fatStorage});
            calls.push_back({addRecord, {GuestChain::chainResult(k), idx, n}});
            if (trace) log("[world] Gourmet Luma record " + std::to_string(idx) + " fed " + std::to_string(n) + " (a player in another stage)");
        }
        applying = true;
    }
    while (!w->pending.empty() && slot < kSwitchSlotCount && calls.size() < 48) {
        const CoopWorldApply a = w->pending.front();
        w->pending.pop_front();
        const std::string name = a.from < kCoopMaxPlayers && remotes[a.from].info.present ? remotes[a.from].info.name : std::string("someone");
        char what[96] = {};
        if (a.kind == kWorldSwitch && onSwitch && offSwitch) {
            w->switches[static_cast<u64>(static_cast<u32>(a.a)) << 32 | static_cast<u32>(a.b) << 1 | a.c] = a.d;
            const u32 at = kSwitchSlots + slot++ * 16;
            mMem->write32(at, static_cast<u32>(a.b)), mMem->write32(at + 4, static_cast<u32>(a.a));  // JMapIdInfo {id, zone}
            mMem->write32(at + 8, at), mMem->write32(at + 12, a.c ? 0x01000000u : 0);                // SwitchIdInfo {info, global}
            calls.push_back({a.d ? onSwitch : offSwitch, {at + 8}});
            std::snprintf(what, sizeof what, "switch zone %d id %d %s (%s)", a.a, a.b, a.d ? "on" : "off", name.c_str());
        } else if (a.kind == kWorldGlobalSwitch && onGlobal) {
            w->switches[static_cast<u64>(0xFFFFFFFEu) << 32 | static_cast<u32>(a.a) << 1] = 1;
            calls.push_back({onGlobal, {static_cast<u32>(a.a)}});
            std::snprintf(what, sizeof what, "global switch %d on (%s)", a.a, name.c_str());
        } else if (a.kind == kWorldStarAppear && starHolder && starAppear) {
            if (!w->starsAppeared.insert(a.a).second) continue;  // out here already
            const u32 k = static_cast<u32>(calls.size());
            calls.push_back({starHolder});
            calls.push_back({starAppear, {GuestChain::chainResult(k), static_cast<u32>(a.a)}});
            std::snprintf(what, sizeof what, "star %d appears (%s)", a.a, name.c_str());
        } else if (a.kind == kWorldChestOpen) {
            static const u32 chestOpen = mSyms.addressOf("makeOpen__18TreasureBoxCrackedFv");
            const auto it = w->actorById.find(static_cast<u32>(a.a));
            if (it == w->actorById.end() || !chestOpen || !w->chestsOpened.insert(static_cast<u32>(a.a)).second) continue;
            mMem->write32(it->second + 0xD0, 0);  // (empty: its 1-Up is the opener's, the lives travel on their own)
            calls.push_back({chestOpen, {it->second}});
            std::snprintf(what, sizeof what, "chest opened (%s)", name.c_str());
        } else if (a.kind == kWorldRaceGoal) {
            if (std::find(w->raceFinished.begin(), w->raceFinished.end(), name) != w->raceFinished.end()) continue;
            w->raceFinished.push_back(name);
            const std::size_t n = w->raceFinished.size();
            const u32 f = static_cast<u32>(a.a);
            char b[32];
            std::snprintf(b, sizeof b, "%u:%02u.%02u", f / 3600, f / 60 % 60, f % 60 * 100 / 60);
            coopNotice(name + " finished the race in " + b + " (" + std::to_string(n) + (n == 1 ? "st" : n == 2 ? "nd" : n == 3 ? "rd" : "th") + " of the players)");
            std::snprintf(what, sizeof what, "race goal (%s)", name.c_str());
        } else if (a.kind == kWorldLumaDone) {
            // the Luma is done here too: the stage's feed saved, then its own already-done start (initAfterPlacement:
            // its planet's group made, its switch on, the Luma gone), no scene played
            static const u32 saveFed = mSyms.addressOf("onTicoCoinFeed__16GameDataFunctionFPCc"), initDone = mSyms.addressOf("initAfterPlacement__11TicoFatCoinFv");
            const auto it = w->actorById.find(static_cast<u32>(a.a));
            if (it == w->actorById.end() || !saveFed || !initDone || !w->lumaDone.insert(static_cast<u32>(a.a)).second || mMem->read8(it->second + kActorDead)) continue;
            for (std::size_t i = 0; i < galaxy.size() && i < 47; i++) mMem->write8(kStageName + static_cast<u32>(i), static_cast<u8>(galaxy[i]));
            mMem->write8(kStageName + static_cast<u32>(std::min<std::size_t>(galaxy.size(), 47)), 0);
            calls.push_back({saveFed, {kStageName}});
            calls.push_back({initDone, {it->second}});
            std::snprintf(what, sizeof what, "Luma done (%s)", name.c_str());
        } else if (a.kind == kWorldCageBreak) {
            static const u32 cageBreak = mSyms.addressOf("forceBreak__11CrystalCageFv");
            const auto it = w->actorById.find(static_cast<u32>(a.a));
            if (it == w->actorById.end() || !cageBreak || !w->cagesBroken.insert(static_cast<u32>(a.a)).second) continue;
            if (mMem->read8(it->second + kActorDead)) continue;
            calls.push_back({cageBreak, {it->second}});
            std::snprintf(what, sizeof what, "cage broken (%s)", name.c_str());
        } else if (a.kind == kWorldPanelFlip) {
            // a panel turned yellow (or back) by someone: its Land nerve does the turn, sound and the group's count
            static const u32 noClip = mSyms.addressOf("invalidateClipping__2MRFP9LiveActor"), setNerve = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve");
            const auto it = w->actorById.find(static_cast<u32>(a.a));
            if (it == w->actorById.end() || !noClip || !setNerve || a.b < 0 || a.b > 1 || mMem->read8(it->second + kActorDead)) continue;
            CoopWorldState::Tracked& t = w->actors[it->second];
            if (t.side == a.b || panelSide(spineNerve(*mMem, mMem->read32(it->second + kActorSpine))) == a.b) continue;
            t.side = static_cast<u8>(a.b), t.quiet = 30;  // (quiet: its nerve changes in this frame's chain)
            mMem->write8(it->second + kPanelPressed, 1);  // (a player on it here must not turn it back at once)
            calls.push_back({noClip, {it->second}});
            calls.push_back({setNerve, {it->second, a.b ? kPanelBackLand : kPanelFrontLand}});
            std::snprintf(what, sizeof what, "panel %08X %s (%s)", a.a, a.b ? "yellow" : "back", name.c_str());
        } else if (a.kind == kWorldFed) {
            // what it still wants (+0x170, and +0x174 alongside) less what they fed (never below 0);
            // its feeding function isn't called: it shows the meter, which is up only while
            // someone feeds it here (it stopped the game otherwise). The meter reads it next time.
            const auto it = w->actorById.find(static_cast<u32>(a.a));
            if (it == w->actorById.end() || a.b <= 0 || a.b > 10000) continue;
            const s32 left = static_cast<s32>(mMem->read32(it->second + 0x170));
            const s32 n = std::min(a.b, left);
            if (trace) log("[world] Gourmet Luma: " + std::to_string(a.b) + " fed by " + name + ", it wants " + std::to_string(left) + " (goal " + std::to_string(static_cast<s32>(mMem->read32(it->second + 0x16C))) + ", +0x174 " + std::to_string(static_cast<s32>(mMem->read32(it->second + 0x174))) + ")");
            if (n <= 0) continue;
            mMem->write32(it->second + 0x170, static_cast<u32>(left - n));
            mMem->write32(it->second + 0x174, static_cast<u32>(std::max(0, static_cast<s32>(mMem->read32(it->second + 0x174)) - n)));
            // and in the save (the world's Gourmet Luma record, +0x184: fn_804D39D0 adds to what it
            // has been fed, which it reads back as the stage loads)
            static const u32 addFed = mSyms.addressOf("fn_804D39D0");
            if (const u32 rec = mMem->read32(it->second + 0x184); rec && addFed) calls.push_back({addFed, {rec, static_cast<u32>(n)}});
            std::snprintf(what, sizeof what, "Gourmet Luma fed %d, %d left (%s)", n, left - n, name.c_str());
        } else if (a.kind == kWorldActorDead) {
            // killed here too (its own kill: a coin vanishes, an enemy goes), noted as dead first
            // so it isn't sent back
            w->deadIds.insert(static_cast<u32>(a.a));
            const auto it = w->actorById.find(static_cast<u32>(a.a));
            if (it == w->actorById.end()) continue;
            CoopWorldState::Tracked& t = w->actors[it->second];
            // a Comet Medal: collected here too (what TicoCoin::exeCollect calls: the stage's play
            // result, saved by the stage clear, or at once by keep_medals' hook on it)
            if (t.name == "TicoCoin" && medalGet) calls.push_back({medalGet});
            const u32 vt = mMem->read32(it->second);
            if (t.dead == 1 || mMem->read8(it->second + kActorDead) || !mMem->isMapped(vt + kVtKill, 4)) {
                t.dead = 1;
                continue;
            }
            t.dead = 1, t.quiet = 90;
            if (t.kind == kKindChip && chipGet && mMem->read32(it->second + kChipHost) == 0) {
                // a star chip: got here too (ChipBase::requestGet: its group counts it), so five
                // shared make the star; one with a host (a chip held by something) just goes
                calls.push_back({chipGet, {it->second, 0, 0}});
            } else {
                calls.push_back({mMem->read32(vt + kVtKill), {it->second}});
            }
            std::snprintf(what, sizeof what, "%s %08X %s (%s)", t.name.c_str(), a.a, t.kind == kKindEnemy || t.kind == kKindShot ? "defeated" : "taken", name.c_str());
        } else if (a.kind == kWorldActorAppear) {
            // an enemy back (respawned) for the one who sent it: back here too, if it's gone here
            w->deadIds.erase(static_cast<u32>(a.a));
            const auto it = w->actorById.find(static_cast<u32>(a.a));
            if (it == w->actorById.end()) continue;
            CoopWorldState::Tracked& t = w->actors[it->second];
            const u32 vt = mMem->read32(it->second);
            if (!mMem->read8(it->second + kActorDead) || !mMem->isMapped(vt + kVtAppear, 4)) continue;
            t.dead = 0, t.quiet = 90;
            calls.push_back({mMem->read32(vt + kVtAppear), {it->second}});
            std::snprintf(what, sizeof what, "%s %08X back (%s)", t.name.c_str(), a.a, name.c_str());
        } else if (a.kind == kWorldStray) {
            // a Silver Star rescued: rescued here too (it follows this player; the last makes the star)
            const auto it = w->actorById.find(static_cast<u32>(a.a));
            if (it == w->actorById.end() || w->rescued.count(static_cast<u32>(a.a)) || !strayGlad) continue;
            w->rescued.insert(static_cast<u32>(a.a));
            calls.push_back({strayGlad, {it->second}});
            std::snprintf(what, sizeof what, "Silver Star %08X rescued (%s)", a.a, name.c_str());
        } else if (a.kind == kWorldCheckpoint) {
            if (coopPartyRound()) continue;  // (each player's own in a round)
            // a teammate's checkpoint is this player's too (JMapIdInfo: id, zone)
            static const u32 setRestart = mSyms.addressOf("setRestartMarioNo__2MRFRC10JMapIdInfo");
            if (!setRestart) continue;
            mMem->write32(kRestartIdInfo, static_cast<u32>(a.a)), mMem->write32(kRestartIdInfo + 4, static_cast<u32>(a.b));
            calls.push_back({setRestart, {kRestartIdInfo}});
            // that flag here shows taken too (RestartObj +0x90: its JMapIdInfo*; changeTexture, its After nerve)
            static const u32 flagTex = mSyms.addressOf("changeTexture__10RestartObjFb"), setNerve = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve");
            for (const auto& [obj, t] : w->actors) {
                const u32 info = t.name == "RestartObj" ? mMem->read32(obj + 0x90) : 0;
                if (!info || !mMem->isMapped(info, 8) || mMem->read32(info) != static_cast<u32>(a.a) || mMem->read32(info + 4) != static_cast<u32>(a.b)) continue;
                if (flagTex) calls.push_back({flagTex, {obj, 1}});
                if (setNerve) calls.push_back({setNerve, {obj, 0x807D4248}});
            }
            coopNotice(name + " reached a checkpoint");
            std::snprintf(what, sizeof what, "checkpoint %d zone %d (%s)", a.a, a.b, name.c_str());
        } else if (a.kind == kWorldStarBits || a.kind == kWorldScore) {
            // star bits as they changed for the sender (their points come with them); points in tens
            // (score10PointsMultiply: nothing outside a score attack)
            static const u32 addBits = mSyms.addressOf("addStarPiece__2MRFi"), addTens = mSyms.addressOf("score10PointsMultiply__19ScoreAttackFunctionFl");
            const bool bits = a.kind == kWorldStarBits;
            if (bits && addBits) calls.push_back({addBits, {static_cast<u32>(a.a)}});
            if (!bits && addTens && a.a > 0) calls.push_back({addTens, {static_cast<u32>(a.a / 10)}});
            std::snprintf(what, sizeof what, "%s %+d (%s)", bits ? "star bits" : "points", a.a, name.c_str());
        } else if (a.kind == kWorldCounter) {
            // the counters as they went up for the one who sent it (coins heal here too)
            if (a.a > 0 && incCoin) calls.push_back({incCoin, {static_cast<u32>(a.a), actor}});
            if (a.a < 0 && decCoin) calls.push_back({decCoin, {static_cast<u32>(-a.a)}});
            for (s32 i = 0; i < a.b && i < 100 && incPurple; i++) calls.push_back({incPurple});
            if (a.e > 0 && addLives) calls.push_back({addLives, {static_cast<u32>(a.e)}});
            std::snprintf(what, sizeof what, "coins %+d, purple +%d, lives +%d (%s)", a.a, a.b, a.e, name.c_str());
        } else if (a.kind == kWorldStarGot) {
            if (coopNet->rules().sharedStars && starCleared && starDemo) {
                calls.push_back({starCleared, {static_cast<u32>(a.a)}});
                calls.push_back({starDemo});
                coopNotice(name + " got the star!");
            } else {
                coopNotice(name + " got a star");
            }
            std::snprintf(what, sizeof what, "star %d taken (%s)", a.a, name.c_str());
        } else if (a.kind == kWorldStarKept) {
            // kept without a clear: into the save only (no stage end, no demo)
            static const u32 stageName = mSyms.addressOf("getCurrentStageName__2MRFv");
            static const u32 setStar = mSyms.addressOf("setPowerStar__16GameDataFunctionFPCcl");
            if (coopNet->rules().sharedStars && stageName && setStar) {
                const u32 k = static_cast<u32>(calls.size());
                calls.push_back({stageName});
                calls.push_back({setStar, {GuestChain::chainResult(k), static_cast<u32>(a.a)}});
            }
            coopNotice(name + " got a star");
            std::snprintf(what, sizeof what, "star %d kept (%s)", a.a, name.c_str());
        } else {
            continue;
        }
        applying = true;
        if (trace) log(std::string("[world] applied ") + what);
    }

    // placed actors defeated or taken here (their dead flag went up since the last frame): for
    // everyone in this stage. An enemy that comes back (respawns) comes back for everyone.
    if (stage && coopNet->active()) {
        for (auto& [obj, t] : w->actors) {
            if (t.kind == kKindPanel) {
                // (a panel is told by which side is up, not by its dead flag)
                if (t.quiet) {
                    t.quiet--;
                    continue;
                }
                const u8 side = panelSide(spineNerve(*mMem, mMem->read32(obj + kActorSpine)));
                if (side == 0xFF || side == t.side) continue;
                if (t.side != 0xFF) {
                    Bytes b;
                    b.u8_(kWorldPanelFlip), b.u32_(stage), b.u32_(t.id), b.u32_(side);
                    coopNet->sendWorld(b.b);
                    if (trace) log("[world] sent panel " + std::to_string(t.id) + (side ? " yellow" : " back"));
                }
                t.side = side;
                continue;
            }
            if (t.kind == kKindStray || t.kind == kKindLauncher || t.kind == kKindFed || t.kind == kKindLuma || t.kind == kKindMarker) continue;  // rescued, never dead: startGlad (a fed Luma: its meter is shared)
            if (t.kind == kKindShot && !hasNerve(*mMem, obj)) continue;  // a launcher's part, not a shot
            const u8 dead = mMem->read8(obj + kActorDead) ? 1 : 0;
            if (t.quiet) {
                // an applied kill or appear settling (a Goomba killed flickers back for a frame)
                t.quiet--, t.dead = dead;
                continue;
            }
            if (dead == t.dead) continue;
            const bool died = t.dead == 0 && dead == 1, back = t.dead == 1 && dead == 0;
            t.dead = dead;
            if (back && t.name == "KeySwitch" && w->deadIds.count(t.id)) {
                // a key that appears after its taking was told (the enemy that makes it gives it later): gone again
                if (const u32 vt = mMem->read32(obj); mMem->isMapped(vt + kVtKill, 4)) calls.push_back({mMem->read32(vt + kVtKill), {obj}}), t.dead = 1, t.quiet = 90, applying = true;
                if (trace) log("[world] applied KeySwitch " + std::to_string(t.id) + " taken (it appeared after)");
                continue;
            }
            if (back && ((t.kind == kKindEnemy && w->deadIds.erase(t.id)) || (t.kind == kKindShot && (w->deadIds.erase(t.id), true)))) {
                Bytes b;
                b.u8_(kWorldActorAppear), b.u32_(stage), b.u32_(t.id);
                coopNet->sendWorld(b.b);
                if (trace) {
                    char what[96];
                    std::snprintf(what, sizeof what, "[world] sent %s %08X back", t.name.c_str(), t.id);
                    log(what);
                }
                continue;
            }
            if (!died || w->deadIds.count(t.id)) continue;
            w->deadIds.insert(t.id);
            Bytes b;
            b.u8_(kWorldActorDead);
            b.u32_(stage);
            b.u32_(t.id);
            coopNet->sendWorld(b.b);
            if (trace) {
                char what[96];
                std::snprintf(what, sizeof what, "[world] sent %s %08X defeated", t.name.c_str(), t.id);
                log(what);
            }
        }
    }

    // Moving enemies and shots ([enemies], [projectiles]): the player nearest to one who has it in
    // view sends where it is (20 a second, shots 30), when it moved; the others
    // show it there, a little behind, between two poses, with its nerve.
    if (stage && coopNet->active()) {
        const u64 now = mMmio.viFrames();
        const u8 me = coopNet->localId();
        w->hostHere = w->bossLead != 0xFF && w->bossLead != me;  // (the stage's lead, as for bosses: its launchers fire)
        static const u32 setNerve = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve");
        Bytes out;
        u32 count = 0, countAt = 0;
        auto flush = [&] {
            if (!count) return;
            out.b[countAt] = static_cast<u8>(count);
            coopNet->sendWorld(out.b, kCoopEveryone, false, false);
            w->poseBytes += out.b.size();
            out.b.clear(), count = 0;
        };
        for (auto& [obj, t] : w->actors) {
            t.shown = false;
            if (t.kind != kKindEnemy && t.kind != kKindShot) continue;
            const u32 spine = mMem->read32(obj + kActorSpine);
            if (!hasNerve(*mMem, obj) || mMem->read8(obj + kActorDead)) continue;
            const bool clipped = mMem->read8(obj + kActorClipped) != 0;
            // this player's distance to it: the nearest player with it in view drives it, so it
            // reacts to whoever is next to it (followed from someone far away, a Piranha Plant near
            // this player stood idle, waiting for its driver to come near)
            float myDist = 0;
            for (u32 i = 0; i < 3; i++) {
                const float v = std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4)) - std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4));
                myDist += v * v;
            }
            myDist = std::sqrt(myDist);
            if (t.driver == me && clipped) t.driver = 0xFF;  // out of view here: someone else's
            if (t.yoshiOwn && !killerYoshi(mMem->read32(spine + kSpineNerve))) t.yoshiOwn = false;
            if (t.yoshiOwn) {
                // a Bullet Bill in this player's Yoshi (tongue, mouth, spat out): this game's alone, whoever is nearer
                if (t.driver != me) t.poses.clear(), t.sentAt = 0;
                t.driver = me, t.driverDist = 0, t.driverUntil = now + 120;
            }
            const bool valid = t.driver != 0xFF && now <= t.driverUntil;
            const bool chased = t.kind == kKindShot && valid && t.driver != me && (killerChasing(t.driverNerve) || killerYoshi(t.driverNerve));  // (not taken over)
            if (!clipped && (!valid || t.driver == me || (!chased && myDist < t.driverDist * 0.8f))) {
                if (t.driver != me) {
                    t.poses.clear(), t.sentAt = 0;
                    if (trace && t.kind == kKindShot && valid) {
                        char m[96];
                        std::snprintf(m, sizeof m, "[world] %s %08X driver %u -> %u (here), was nerve %08X", t.name.c_str(), t.id, t.driver, me, t.driverNerve);
                        log(m);
                    }
                }
                t.driver = me, t.driverDist = myDist, t.driverUntil = now + 120;
            }
            const bool driven = valid && t.driver != me;
            if (t.driver == me) {
                // this player's to send
                const u32 interval = t.kind == kKindShot ? 2 : 3;
                if (now - t.sentAt < interval) continue;
                const u32 mm = mMem->read32(obj + kActorModelManager);
                const u32 model = mMem->isMapped(mm + kMmModel, 4) ? mMem->read32(mm + kMmModel) : 0;
                float pos[3], q[4] = {0, 0, 0, 1};
                for (u32 i = 0; i < 3; i++) pos[i] = std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4));
                if (mMem->isMapped(model + kModelBaseMtx, 0x30)) {
                    float m[3][3];
                    for (u32 i = 0; i < 3; i++)
                        for (u32 j = 0; j < 3; j++) m[i][j] = std::bit_cast<float>(mMem->read32(model + kModelBaseMtx + (i * 4 + j) * 4));
                    for (u32 j = 0; j < 3; j++) {  // (columns made unit: no scale)
                        const float l = std::sqrt(m[0][j] * m[0][j] + m[1][j] * m[1][j] + m[2][j] * m[2][j]);
                        if (l > 1e-6f) m[0][j] /= l, m[1][j] /= l, m[2][j] /= l;
                    }
                    const float tr = m[0][0] + m[1][1] + m[2][2];
                    if (tr > 0) {
                        const float k = std::sqrt(tr + 1) * 2;
                        q[3] = k / 4, q[0] = (m[2][1] - m[1][2]) / k, q[1] = (m[0][2] - m[2][0]) / k, q[2] = (m[1][0] - m[0][1]) / k;
                    } else if (m[0][0] > m[1][1] && m[0][0] > m[2][2]) {
                        const float k = std::sqrt(1 + m[0][0] - m[1][1] - m[2][2]) * 2;
                        q[3] = (m[2][1] - m[1][2]) / k, q[0] = k / 4, q[1] = (m[0][1] + m[1][0]) / k, q[2] = (m[0][2] + m[2][0]) / k;
                    } else if (m[1][1] > m[2][2]) {
                        const float k = std::sqrt(1 + m[1][1] - m[0][0] - m[2][2]) * 2;
                        q[3] = (m[0][2] - m[2][0]) / k, q[0] = (m[0][1] + m[1][0]) / k, q[1] = k / 4, q[2] = (m[1][2] + m[2][1]) / k;
                    } else {
                        const float k = std::sqrt(1 + m[2][2] - m[0][0] - m[1][1]) * 2;
                        q[3] = (m[1][0] - m[0][1]) / k, q[0] = (m[0][2] + m[2][0]) / k, q[1] = (m[1][2] + m[2][1]) / k, q[2] = k / 4;
                    }
                    const float l = std::sqrt(q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]);
                    if (l > 1e-6f)
                        for (float& v : q) v /= l;
                }
                const u32 nerve = mMem->read32(spine + kSpineNerve);
                float moved = 0, dot = 0;
                for (u32 i = 0; i < 3; i++) moved += (pos[i] - t.sentPos[i]) * (pos[i] - t.sentPos[i]);
                for (u32 i = 0; i < 4; i++) dot += q[i] * t.sentQ[i];
                // (moved over 2, turned over 2 degrees, a new nerve, or a second since the last: the
                // others keep it as this player's)
                if (moved < 4.0f && std::fabs(dot) > 0.99985f && nerve == t.sentNerve && now - t.sentAt < 60) continue;
                std::copy(pos, pos + 3, t.sentPos), std::copy(q, q + 4, t.sentQ), t.sentNerve = nerve, t.sentAt = now;
                u32 big = 0;
                for (u32 i = 1; i < 4; i++)
                    if (std::fabs(q[i]) > std::fabs(q[big])) big = i;
                const float sign = q[big] < 0 ? -1.0f : 1.0f;
                u32 pq = big << 30;
                for (u32 i = 0, j = 0; i < 4; i++) {
                    if (i == big) continue;
                    const float v = std::clamp(q[i] * sign / 0.70710678f, -1.0f, 1.0f);
                    pq |= static_cast<u32>(std::lround((v + 1) / 2 * 1023.0f)) << (20 - j * 10), j++;
                }
                if (count == 45) flush();
                if (!count) out.u8_(kWorldPoses), out.u32_(stage), out.u32_(static_cast<u32>(now)), countAt = static_cast<u32>(out.b.size()), out.u8_(0);
                out.u32_(t.id);
                for (float v : pos) out.u32_(std::bit_cast<u32>(v));
                out.u32_(pq), out.u32_(nerve), out.u32_(std::bit_cast<u32>(myDist));
                count++;
                continue;
            }
            // the driver's: shown where it was a little while ago (two of its poses back)
            if (!driven || t.poses.empty() || now < t.holdUntil) continue;
            const double at = static_cast<double>(now) - (t.kind == kKindShot ? 5 : 7);
            while (t.poses.size() > 2 && t.poses[1].t <= at) t.poses.pop_front();
            EnemyPose p = t.poses.front();
            if (t.poses.size() > 1 && at > p.t) {
                const EnemyPose& b = t.poses[1];
                const float f = static_cast<float>(std::min(1.0, (at - p.t) / std::max(1e-3, b.t - p.t)));
                float dot = 0;
                for (u32 i = 0; i < 4; i++) dot += p.q[i] * b.q[i];
                const float sg = dot < 0 ? -1.0f : 1.0f, l0 = 1 - f;
                float len = 0;
                for (u32 i = 0; i < 4; i++) p.q[i] = p.q[i] * l0 + b.q[i] * sg * f, len += p.q[i] * p.q[i];
                len = std::sqrt(len);
                if (len > 1e-6f)
                    for (float& v : p.q) v /= len;
                for (u32 i = 0; i < 3; i++) p.pos[i] += (b.pos[i] - p.pos[i]) * f;
                if (f >= 1) p.nerve = b.nerve;
            }
            t.now = p, t.shown = true, t.shownAt = now;
            for (u32 i = 0; i < 3; i++) mMem->write32(obj + kActorPos + i * 4, std::bit_cast<u32>(p.pos[i])), mMem->write32(obj + kActorVelocity + i * 4, 0);
            w->byModel[mMem->read32(obj + kActorModelManager)] = obj;
            if (t.kind == kKindEnemy) w->drivenSpines[spine] = obj;
            // a Bullet Bill in its driver's Yoshi: in the same nerve here (hidden in his mouth), whatever its own AI did
            if (t.kind == kKindShot) {
                const u32 y = killerYoshi(p.nerve) ? p.nerve : 0;
                if (y != t.nerveIn) {
                    t.nerveIn = y;
                    static const u32 hideModel = mSyms.addressOf("hideModel__2MRFP9LiveActor");
                    if (y && setNerve && y != mMem->read32(spine + kSpineNerve)) calls.push_back({setNerve, {obj, y}}), applying = true;
                    if (y == kKillerEaten && hideModel) calls.push_back({hideModel, {obj}}), applying = true;
                    if (trace) log("[world] " + t.name + " " + std::to_string(t.id) + " in the driver's Yoshi: nerve " + std::to_string(y));
                }
            }
            // its nerve as the driver's, when that changes (an enemy's: a shot keeps its own)
            if (t.kind == kKindEnemy && p.nerve != t.nerveIn) {
                t.nerveIn = p.nerve;
                if (trace) {
                    char m[128];
                    std::snprintf(m, sizeof m, "[world] %s %08X nerve %08X -> %08X (driver %u)", t.name.c_str(), t.id, mMem->read32(spine + kSpineNerve), p.nerve, t.driver);
                    log(m);
                }
                if (setNerve && p.nerve != mMem->read32(spine + kSpineNerve) && mMem->isMapped(p.nerve, 4))
                    calls.push_back({setNerve, {obj, p.nerve}}), applying = true;
            }
        }
        flush();
        if (trace && now % 120 == 0) {
            // (testing: where the moving ones nearest this player are, to compare between players)
            std::vector<std::pair<float, u32>> near;
            for (const auto& [obj, t] : w->actors) {
                if ((t.kind != kKindEnemy && t.kind != kKindShot && t.kind != kKindLauncher) || (t.kind != kKindLauncher && mMem->read8(obj + kActorDead))) continue;
                float d = 0;
                for (u32 i = 0; i < 3; i++) {
                    const float v = std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4)) - std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4));
                    d += v * v;
                }
                near.push_back({d, obj});
            }
            std::sort(near.begin(), near.end());
            static const bool names = std::getenv("G2C_WORLD_NAMES") != nullptr;
            if (now % 600 == 0)
                for (const auto& [obj, t] : w->actors)
                    if (t.kind == kKindLauncher || (names && t.kind == kKindEnemy)) {  // (G2C_WORLD_NAMES: every enemy too)
                        char m[160];
                        std::snprintf(m, sizeof m, "[world] %s %s %08X at %.0f %.0f %.0f", t.kind == kKindLauncher ? "launcher" : "enemy", t.name.c_str(), t.id, std::bit_cast<float>(mMem->read32(obj + kActorPos)),
                                      std::bit_cast<float>(mMem->read32(obj + kActorPos + 4)), std::bit_cast<float>(mMem->read32(obj + kActorPos + 8)));
                        log(m);
                    }
            for (std::size_t k = 0; k < near.size() && k < 4; k++) {
                const u32 obj = near[k].second;
                const auto& t = w->actors[obj];
                char m[200];
                std::snprintf(m, sizeof m, "[world] pose %s %08X at %.0f %.0f %.0f nerve %08X%s%s", t.name.c_str(), t.id, std::bit_cast<float>(mMem->read32(obj + kActorPos)),
                              std::bit_cast<float>(mMem->read32(obj + kActorPos + 4)), std::bit_cast<float>(mMem->read32(obj + kActorPos + 8)),
                              mMem->read32(mMem->read32(obj + kActorSpine) + kSpineNerve), mMem->read8(obj + kActorClipped) ? " clipped" : "",
                              t.shown ? " (followed)" : "");
                log(m);
            }
        }
        if (trace && now - w->poseBytesAt >= 600) {
            if (w->poseBytesAt) {
                char m[96];
                std::snprintf(m, sizeof m, "[world] enemy poses sent: %.0f bytes/s", w->poseBytes * 60.0 / static_cast<double>(now - w->poseBytesAt));
                log(m);
            }
            w->poseBytes = 0, w->poseBytesAt = now;
        }
    }

    // Bosses: the host's, when the host is in this stage too.
    w->mario = actor;
    w->hitLo = w->hitHi = 0, w->replayed.clear();
    static const u32 setNerveActor = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve");
    static const u32 showModel = mSyms.addressOf("showModel__2MRFP9LiveActor"), hideModel = mSyms.addressOf("hideModel__2MRFP9LiveActor");
    static const u32 setNerveState = mSyms.addressOf("setNerve__13NerveExecutorFPC5Nerve");
    static const u32 receiveMsg = mSyms.addressOf("receiveMessage__9LiveActorFUlP9HitSensorP9HitSensor");
    auto nerveOf = [this](u32 spine) {
        if (!mMem->isMapped(spine, 12)) return 0u;
        const u32 next = mMem->read32(spine + kSpineNext);
        return next ? next : mMem->read32(spine + kSpineNerve);
    };
    auto nervesOf = [&](u32 obj, const BossCfg& cfg) { return bossNerves(*mMem, obj, cfg); };
    // the boss's top nerve (its scenes are among them): its own spine's, or, for a boss with none (its
    // logic all in a sequencer: Bouldergeist, Bugaboom), its first listed state's
    auto topNerveOf = [&](u32 obj, const BossCfg& cfg) { return bossTopNerve(*mMem, obj, cfg); };
    // in one of its scenes: its top nerve, or a scenes= state's (a scene inside a level sequence or
    // a state: Bowser's, Boomsday's power-up), is among demos= (only those listed: a state not
    // running keeps its last nerve)
    auto inSceneOf = [&](u32 obj, const BossCfg& cfg) { return bossInScene(*mMem, obj, cfg); };
    auto partsOf = [&](u32 obj, const BossCfg& cfg) { return bossPartsDown(*mMem, obj, cfg); };
    auto sensorOf = [this](u32 obj, const std::string& want) {
        const u32 k = mMem->isMapped(obj + kActorSensors, 4) ? mMem->read32(obj + kActorSensors) : 0;
        if (!mMem->isMapped(k, 12)) return 0u;
        const u32 n = mMem->read32(k), infos = mMem->read32(k + 8);
        for (u32 i = 0; i < n && i < 64 && mMem->isMapped(infos + i * 4, 4); i++) {
            const u32 info = mMem->read32(infos + i * 4);
            if (mMem->isMapped(info, 12) && (want.empty() || guest_string(*mMem, mMem->read32(info), 31) == want)) return mMem->read32(info + 8);
        }
        return 0u;
    };
    {
        // the lead: the lowest id here; after this player's first 10 s here, the one leading already
        // while they stay (someone arriving mid-fight doesn't take the boss over). (The first 10 s:
        // the others' stage, in their info, may come a little after this player's own.)
        const u8 me = coopNet->localId();
        auto here = [&](u8 id) { return id == me || (id < kCoopMaxPlayers && remotes[id].info.present && !remotes[id].info.galaxy.empty() && stageKey(remotes[id].info.galaxy, remotes[id].info.scenario) == stage); };
        // (a lead whose stage reads blank for a moment, in some scenes, hasn't left)
        auto stillHere = [&](u8 id) { return id == me || (id < kCoopMaxPlayers && remotes[id].info.present && (remotes[id].info.galaxy.empty() || here(id))); };
        const bool settled = mMmio.viFrames() > w->stageSince + 600;
        if (w->leadClaim != 0xFF && !stillHere(w->leadClaim)) w->leadClaim = 0xFF;  // (the claimant left)
        if (!stage || !coopNet->active()) w->bossLead = 0xFF;
        else if (w->leadClaim != 0xFF) w->bossLead = w->leadClaim;
        else if (w->bossLead == 0xFF || !stillHere(w->bossLead) || !settled) {
            u8 lead = me;
            for (u8 i = 0; i < kCoopMaxPlayers; i++)
                if (i < lead && (here(i) || (i == w->bossLead && stillHere(i)))) lead = i;
            if (trace && lead != w->bossLead && !w->bosses.empty())
                log("[world] bosses here run on " + (lead == me ? std::string("this player's game") : remotes[lead].info.name + "'s game") + " (here: " + galaxy + " #" +
                    std::to_string(scenario) + "; the host: " + remotes[0].info.galaxy + " #" + std::to_string(remotes[0].info.scenario) + (remotes[0].info.present ? "" : ", not present") + ")");
            w->bossLead = lead;
        }
        w->followBoss = w->bossLead != 0xFF && w->bossLead != me;
        w->bossSpines.clear(), w->spineIdx.clear(), w->hitActors.clear();
        if (w->followBoss)
            for (const auto& [obj, b] : w->bosses) {
                // in a scene (its intro, a power-up, its defeat): this player's own plays out (its
                // end moves the boss on); the host's nerves wait
                if (inSceneOf(obj, *b.cfg)) continue;
                for (std::size_t i = 0; i < bossSpineCount(*b.cfg); i++)
                    if (const u32 sp = bossSpine(*mMem, obj, *b.cfg, i); sp && mMem->isMapped(sp, 12)) w->bossSpines.insert(sp), w->spineIdx[sp] = {obj, static_cast<u32>(i)};
                // hits=local: what a hit on it reaches first (itself, its hit parts, its sub-actors)
                if (!b.cfg->local) continue;
                w->hitActors[obj] = obj;
                for (const auto* list : {&b.cfg->hitparts, &b.cfg->actors})
                    for (const BossPath& hp : *list)
                        if (const u32 o = bossObj(*mMem, obj, hp)) w->hitActors[o] = obj;
            }
    }
    static u32 bossTick = 0;
    bossTick++;
    for (auto& [obj, b] : w->bosses) {
        if (!stage || !coopNet->active()) break;
        const BossCfg& cfg = *b.cfg;
        // its aim (getPlayerPos in its code): the nearest player here not in a bubble; it moves on
        // only to one a quarter nearer, and not within 2 s of the last change, so it doesn't dither
        {
            auto dist = [&](const float* p) {
                float d = 0;
                for (int i = 0; i < 3; i++) d += (p[i] - std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4))) * (p[i] - std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4)));
                return std::sqrt(d);
            };
            constexpr float kNone = 1e30f;
            int best = -2;
            float bestD = kNone, curD = kNone, mid[3];
            if (w->mario && mMem->isMapped(w->mario + kActorPos, 12) && !coopBubbleSelf(mid)) {
                float p[3];
                for (int i = 0; i < 3; i++) p[i] = std::bit_cast<float>(mMem->read32(w->mario + kActorPos + i * 4));
                best = -1, bestD = dist(p);
                if (b.aim == -1) curD = bestD;
            }
            for (int i = 0; i < kCoopMaxPlayers; i++) {
                const CoopRemote& r = remotes[i];
                if (i == coopNet->localId() || !r.info.present || r.states.empty() || r.info.galaxy.empty() || stageKey(r.info.galaxy, r.info.scenario) != stage ||
                    (r.states.back().actionFlags & kCoopBubble))
                    continue;
                const float d = dist(r.states.back().pos);
                if (d < bestD) best = i, bestD = d;
                if (b.aim == i) curD = d;
            }
            if (best != -2 && best != b.aim && (curD == kNone || (bestD < curD * 0.75f && bossTick - b.aimSince > 120))) {
                b.aim = best, b.aimSince = bossTick;
                if (trace) log("[world] boss " + cfg.name + " goes for " + (best < 0 ? std::string("this player") : remotes[best].info.name));
            }
        }
        if (b.firstNerves.empty()) {
            const std::size_t ns = bossSpineCount(cfg);
            for (std::size_t i = 0; i < ns; i++) {
                const u32 sp = bossSpine(*mMem, obj, cfg, i);
                b.firstNerves.push_back(sp && mMem->isMapped(sp, 12) ? spineNerve(*mMem, sp) : 0);
            }
        }
        if (w->bossLead == coopNet->localId()) {
            // A teammate nearer to it than this player: the game here clips it (out of this player's
            // view, it stops running: its start, its fight), and the others follow this game's boss,
            // so it would wait for this player to come. Its clipping goes, and it runs for them.
            if (!b.unclipped && b.aim >= 0) {
                static const u32 noClip = mSyms.addressOf("invalidateClipping__2MRFP9LiveActor");
                if (noClip) {
                    calls.push_back({noClip, {obj}}), b.unclipped = true;
                    if (trace) log("[world] boss " + cfg.name + ": a teammate is by it, so it runs here though this player is far away");
                }
            }
            {  // each spine's last nerves (for the others' hits: lead's late)
                const std::size_t ns = bossSpineCount(cfg);
                b.nerveNow.resize(ns), b.nerveBefore.resize(ns), b.nerveSince.resize(ns), b.nerveLeft.resize(ns);
                for (std::size_t i = 0; i < ns; i++) {
                    const u32 sp = bossSpine(*mMem, obj, cfg, i);
                    const u32 nv = sp && mMem->isMapped(sp, 12) ? spineNerve(*mMem, sp) : 0;
                    if (nv == b.nerveNow[i]) continue;
                    auto& left = b.nerveLeft[i];
                    for (std::size_t k = left.size() - 1; k > 0; k--) left[k] = left[k - 1];
                    left[0] = {b.nerveNow[i], mMmio.viFrames()};
                    b.nerveBefore[i] = b.nerveNow[i], b.nerveNow[i] = nv, b.nerveSince[i] = mMmio.viFrames();
                }
            }
            // the lead: its nerves and parts when they change, where it is 20 times a second
            const std::vector<u32> n = nervesOf(obj, cfg);
            const u32 parts = partsOf(obj, cfg);
            const u8 dead = mMem->read8(obj + kActorDead) ? 1 : 0;
            const u8 hidden = mMem->read8(obj + kActorNoDraw) ? 1 : 0;  // (MR::hideModel)
            if (n != b.sent || parts != b.sentParts || dead != b.sentDead || hidden != b.sentHidden) {
                b.sent = n, b.sentParts = parts, b.sentDead = dead, b.sentHidden = hidden;
                Bytes m;
                const std::size_t count = std::min<std::size_t>(n.size(), 48);  // (what a guest reads)
                m.u8_(kWorldBossState), m.u32_(stage), m.u32_(b.id), m.u32_(static_cast<u32>(count));
                for (std::size_t i = 0; i < count; i++) m.u32_(n[i]);
                m.u32_(parts), m.u8_(static_cast<u8>(dead | hidden << 1));
                coopNet->sendWorld(m.b, kCoopEveryone, true);
                if (trace) {
                    char t[96];
                    std::snprintf(t, sizeof t, "[world] boss %s sent: nerve %08X, parts down %X%s", cfg.name.c_str(), n[0], parts, dead ? ", dead" : "");
                    log(t);
                }
            }
            if (trace && bossTick % 120 == 0) {
                char t[160];
                std::snprintf(t, sizeof t, "[world] boss %s: at %.0f %.0f %.0f, nerves", cfg.name.c_str(), std::bit_cast<float>(mMem->read32(obj + kActorPos)),
                              std::bit_cast<float>(mMem->read32(obj + kActorPos + 4)), std::bit_cast<float>(mMem->read32(obj + kActorPos + 8)));
                std::string line = t;
                for (std::size_t i = 0; i < n.size(); i++) {
                    const u32 sp = bossSpine(*mMem, obj, cfg, i);
                    std::snprintf(t, sizeof t, " %08X/%d", n[i], sp && mMem->isMapped(sp + 0xC, 4) ? static_cast<s32>(mMem->read32(sp + 0xC)) : 0);
                    line += t;
                }
                for (const BossField& f : cfg.hp)
                    if (const u32 at = bossField(*mMem, obj, f)) std::snprintf(t, sizeof t, " hp %lld", static_cast<long long>(readSized(*mMem, at, f.bytes))), line += t;
                log(line);
            }
            if ((!dead || b.sentDead != 1 || !b.lastMoveDead) && bossTick % 3 == 0) {
                b.lastMoveDead = dead;
                Bytes m;
                m.u8_(kWorldBossMove), m.u32_(stage), m.u32_(b.id);
                for (u32 i = 0; i < 6; i++) m.u32_(mMem->read32(obj + kActorPos + i * 4));  // position, rotation
                for (const auto* list : {&cfg.sync, &cfg.hp})  // (its counters too: the host's count)
                    for (const BossField& f : *list) {
                        const u32 at = bossField(*mMem, obj, f);
                        if (f.bytes < 4) m.u32_(at ? static_cast<u32>(readSized(*mMem, at, f.bytes)) : 0);
                        else
                            for (u32 i = 0; i < f.bytes / 4; i++) m.u32_(at ? mMem->read32(at + i * 4) : 0);
                    }
                coopNet->sendWorld(m.b, kCoopEveryone, true);
            }
        } else if (w->followBoss) {
            // the others: the host's nerves (its own first, then its states'), parts gone, place
            const bool inScene = inSceneOf(obj, cfg);
            // its own code runs on for a frame after one of its scenes, where what follows it starts
            // (Fiery Dino Piranha's next battle, whose first nerve its appear sets: refused, the battle
            // ran its last one's end again, took itself for over, and the guest's fight moved on alone)
            b.afterScene = inScene ? 2 : b.afterScene ? b.afterScene - 1 : 0;
            if (trace && bossTick % 120 == 0) {
                std::string line = "[world] boss " + cfg.name + " here" + (inScene ? " (in a scene)" : "") + ": nerves";
                char t[48];
                for (const u32 v : nervesOf(obj, cfg)) std::snprintf(t, sizeof t, " %08X", v), line += t;
                for (const BossField& f : cfg.hp)
                    if (const u32 at = bossField(*mMem, obj, f)) std::snprintf(t, sizeof t, " hp %lld", static_cast<long long>(readSized(*mMem, at, f.bytes))), line += t;
                log(line);
            }
            // a state that moved on by itself (a battle over here, its next one begun, as the host's
            // will once it takes the hit): the host's nerve it left, still on its way, would pull it
            // back and then forward again, running both battles' starts twice (Fiery Dino Piranha's
            // copy then went into its defeat alone). That nerve waits for the host's next, at most 2 s;
            // a scene it played out waits for the host's to end (Peewee Piranha's power-up, ended here
            // first, played twice)
            const u64 now = mMmio.viFrames();
            auto listed = [](const std::vector<u32>& v, u32 x) { return std::find(v.begin(), v.end(), x) != v.end(); };
            const std::vector<u32> cur = nervesOf(obj, cfg);
            b.seen.resize(cur.size()), b.left.resize(cur.size()), b.leftUntil.resize(cur.size());
            for (std::size_t i = 0; i < cur.size(); i++) {
                const u32 hostN = i < b.want.size() ? b.want[i] : 0;
                if (b.left[i] && hostN != b.left[i]) b.left[i] = 0;
                if ((bossSpineIsState(cfg, i) || listed(cfg.demos, b.seen[i])) && b.seen[i] && cur[i] != b.seen[i] && cur[i] != hostN && b.seen[i] == hostN)
                    b.left[i] = b.seen[i], b.leftUntil[i] = listed(cfg.demos, b.seen[i]) ? ~0ull : now + 120;
                b.seen[i] = cur[i];
            }
            // its model shown or hidden as the host's is (hidden only outside its scenes: a scene here
            // may hide it on its own). A boss hidden until its fight begins (Peewee Piranha:
            // MR::hideModel in its init, shown by the code that starts the fight, which a guest whose
            // fight came from the host's nerves may never run) stayed hidden here, and a hidden
            // model's animation never moves: each of its scenes waited on it (MR::isActionEnd)
            // until the 12 s watchdog
            if (b.wantHidden <= 1 && (mMem->read8(obj + kActorNoDraw) ? 1 : 0) != b.wantHidden && showModel && hideModel && (!b.wantHidden || !inScene)) {
                calls.push_back({b.wantHidden ? hideModel : showModel, {obj}}), applying = true;
                if (trace) log("[world] boss " + cfg.name + (b.wantHidden ? ": hidden" : ": shown") + ", as the host's");
            }
            if (b.wantSet && !inScene) {
                const std::vector<u32> n = nervesOf(obj, cfg);
                for (std::size_t i = 0; i < b.want.size() && i < n.size(); i++) {
                    const u32 to = b.want[i], o = bossSpineObj(*mMem, obj, cfg, i);
                    if (!to || to == n[i] || !mMem->isMapped(to, 4) || !o || !mMem->isMapped(bossSpine(*mMem, obj, cfg, i), 12)) continue;
                    if (i < b.left.size() && to == b.left[i] && now < b.leftUntil[i]) continue;
                    // scenes: each its own (a host whose boss started over would pull this one back
                    // into its intro), but for those it's taken into (follow=, or asked for by a hit
                    // of this player's): a power-up or defeat a hit elsewhere started
                    if (std::find(cfg.demos.begin(), cfg.demos.end(), to) != cfg.demos.end() && std::find(cfg.follow.begin(), cfg.follow.end(), to) == cfg.follow.end() &&
                        std::find(b.learned.begin(), b.learned.end(), to) == b.learned.end())
                        continue;
                    if (bossSpineIsState(cfg, i)) {
                        if (setNerveState) calls.push_back({setNerveState, {o, to}});
                    } else if (setNerveActor) {
                        calls.push_back({setNerveActor, {o, to}});
                    }
                    applying = true;
                    if (trace) {
                        char m[96];
                        std::snprintf(m, sizeof m, "[world] boss %s %s %zu nerve %08X -> %08X", cfg.name.c_str(), i == 0 ? "own" : bossSpineIsState(cfg, i) ? "state" : "actor", i, n[i], to);
                        log(m);
                    }
                }
                // its parts down or up as the host's are: this boss skipped its intro, which puts parts on
                // (Peewee Piranha's shells) and takes others away (the egg she hatches from)
                const u32 have = partsOf(obj, cfg);
                for (std::size_t i = 0; i < cfg.parts.size() && i < 32; i++) {
                    const u32 p = bossObj(*mMem, obj, cfg.parts[i]);
                    const bool down = b.wantParts >> i & 1;
                    if (down == ((have >> i & 1) != 0) || !mMem->isMapped(p, 4)) continue;
                    const u32 fn = mMem->read32(p) + (down ? kVtKill : kVtAppear);
                    if (mMem->isMapped(fn, 4)) calls.push_back({mMem->read32(fn), {p}}), applying = true;
                }
            }
            if (inScene) b.shownSet = false;  // (where its scene puts it: see calcAnim above)
            else if (b.target.size() >= 24 && !mMem->read8(obj + kActorDead)) {
                // position eased toward the lead's, carried on at its speed since (up to 0.15 s),
                // the rest as the lead has it
                // (G2C_BOSS_NO_AHEAD=1, testing: eased toward the last one only, as before)
                static const bool noAhead = std::getenv("G2C_BOSS_NO_AHEAD") != nullptr;
                const float ahead = noAhead ? 0.0f : static_cast<float>(std::min<u64>(mMmio.viFrames() - b.targetAt, 9));
                // (G2C_BOSS_TRACK=1, testing: where it is here each frame)
                static const bool track = std::getenv("G2C_BOSS_TRACK") != nullptr;
                if (track) {
                    char m[120];
                    std::snprintf(m, sizeof m, "[bosstrack0] %llu %.1f %.1f %.1f", static_cast<unsigned long long>(mMmio.viFrames()), std::bit_cast<float>(mMem->read32(obj + kActorPos)),
                                  std::bit_cast<float>(mMem->read32(obj + kActorPos + 4)), std::bit_cast<float>(mMem->read32(obj + kActorPos + 8)));
                    log(m);
                }
                // (eased from where it was shown, not from where its own AI put it this frame: a flier's
                // own path pulled it back each frame, and it jumped between the two; it's set again
                // after its own moves, as it's drawn: LiveActor::calcAnim)
                if (!b.shownSet)
                    for (u32 i = 0; i < 3; i++) b.shown[i] = std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4));
                b.shownSet = true;
                for (u32 i = 0; i < 3; i++) {
                    const float want = std::bit_cast<float>(static_cast<u32>(b.target[i * 4] << 24 | b.target[i * 4 + 1] << 16 | b.target[i * 4 + 2] << 8 | b.target[i * 4 + 3])) + b.targetVel[i] * ahead;
                    b.shown[i] = std::fabs(want - b.shown[i]) > 3000.0f ? want : b.shown[i] + (want - b.shown[i]) * 0.35f;  // (far: a warp)
                    mMem->write32(obj + kActorPos + i * 4, std::bit_cast<u32>(b.shown[i]));
                }
                std::size_t at = 12;
                auto copy = [&](u32 off, u32 len) {
                    for (u32 i = 0; i < len / 4 && at + 4 <= b.target.size(); i++, at += 4)
                        mMem->write32(off + i * 4, static_cast<u32>(b.target[at] << 24 | b.target[at + 1] << 16 | b.target[at + 2] << 8 | b.target[at + 3]));
                };
                copy(obj + 0x20, 12);
                for (const auto* list : {&cfg.sync, &cfg.hp})
                    for (const BossField& f : *list) {
                        const u32 to = bossField(*mMem, obj, f);
                        if (f.bytes >= 4) {
                            if (to) copy(to, f.bytes);
                            else at += f.bytes / 4 * 4;
                        } else if (at + 4 <= b.target.size()) {
                            if (to) writeSized(*mMem, to, f.bytes, static_cast<s32>(b.target[at] << 24 | b.target[at + 1] << 16 | b.target[at + 2] << 8 | b.target[at + 3]));
                            at += 4;
                        }
                    }
            }
        }
    }
    // the lead: the others' hits decided by their own game (hits=local), applied if this boss is still
    // where theirs was (each nerve asked for from the one it had there)
    if (w->bossLead == coopNet->localId()) {
        std::vector<u32> hitNow;  // bosses with a hit applied this frame: the next waits for its nerves
        std::deque<CoopWorldState::LocalHit> later;
        for (int k = 0; k < 8 && !w->localHits.empty(); k++) {
            const CoopWorldState::LocalHit h = w->localHits.front();
            w->localHits.pop_front();
            const auto it = w->bosses.find(h.boss);
            if (it == w->bosses.end()) continue;
            if (std::find(hitNow.begin(), hitNow.end(), h.boss) != hitNow.end()) {
                later.push_back(h);
                continue;
            }
            hitNow.push_back(h.boss);
            const BossCfg& cfg = *it->second.cfg;
            // (a boss already defeated here takes no more: a hit decided on its last frames, in
            // its defeat nerve, would put it back in its hurt one)
            bool fits = !(mMem->isMapped(h.boss + kActorDead, 1) && mMem->read8(h.boss + kActorDead));
            // each nerve asked for from the one it had there: this one's is that one, or was until
            // less than 0.5 s ago (the hitter's game is behind this one by the lag) and isn't the
            // one asked for already (a hit landed here as well)
            const CoopWorldState::Boss& lb = it->second;
            int late = 0;
            for (const auto& r : h.reqs) {
                if (r[0] >= bossSpineCount(cfg)) {
                    fits = false;
                    continue;
                }
                const u32 now = spineNerve(*mMem, bossSpine(*mMem, h.boss, cfg, r[0]));
                if (now == r[1]) continue;
                // a state inside a state (Fiery Dino Piranha's B4>14>14): each copy's own, run as its
                // own scene plays; theirs needn't match (its nerve isn't asked for here, below)
                if (!cfg.liveScenes.empty() && bossSpineIsState(cfg, r[0]) && cfg.states[r[0] - 1].size() > 2) continue;
                bool recent = false;
                if (r[0] < lb.nerveLeft.size() && lb.nerveNow[r[0]] == now)
                    for (const auto& [was, leftAt] : lb.nerveLeft[r[0]]) recent |= was == r[1] && mMmio.viFrames() < leftAt + 30;
                if (recent && now != r[2] && !bossInScene(*mMem, h.boss, cfg)) late++;
                else fits = false;
            }
            if (fits && late && trace) log("[world] a hit on " + cfg.name + " from player " + std::to_string(h.from) + " decided on a nerve this boss left " + std::to_string(late) + " step(s) ago: applied");
            if (!fits) {
                if (trace) {
                    std::string m = "[world] a hit on " + cfg.name + " from player " + std::to_string(h.from) + " left: the boss has moved on here (";
                    char t[96];
                    for (const auto& r : h.reqs) {
                        const u32 nowN = r[0] < bossSpineCount(cfg) ? spineNerve(*mMem, bossSpine(*mMem, h.boss, cfg, r[0])) : 0;
                        std::snprintf(t, sizeof t, " %u: theirs %08X, here %08X (before %08X, %llu frames)", r[0], r[1], nowN, r[0] < lb.nerveBefore.size() ? lb.nerveBefore[r[0]] : 0,
                                      r[0] < lb.nerveSince.size() ? static_cast<unsigned long long>(mMmio.viFrames() - lb.nerveSince[r[0]]) : 0ull);
                        m += t;
                    }
                    log(m + ")");
                }
                continue;
            }
            for (const auto& r : h.reqs) {
                const u32 o = bossSpineObj(*mMem, h.boss, cfg, r[0]);
                if (!o || !mMem->isMapped(r[2], 4)) continue;
                if (!cfg.liveScenes.empty() && bossSpineIsState(cfg, r[0]) && cfg.states[r[0] - 1].size() > 2 && spineNerve(*mMem, bossSpine(*mMem, h.boss, cfg, r[0])) != r[1]) continue;
                if (bossSpineIsState(cfg, r[0])) {
                    if (setNerveState) calls.push_back({setNerveState, {o, r[2]}});
                } else if (setNerveActor) {
                    calls.push_back({setNerveActor, {o, r[2]}});
                }
            }
            for (std::size_t i = 0; i < h.deltas.size() && i < cfg.hp.size(); i++) {
                const u32 at = bossField(*mMem, h.boss, cfg.hp[i]);
                if (!at || !h.deltas[i]) continue;
                if (cfg.hp[i].bytes == 1) writeSized(*mMem, at, 1, h.deltas[i] & 0xFF);  // a flag: its value
                else writeSized(*mMem, at, cfg.hp[i].bytes, readSized(*mMem, at, cfg.hp[i].bytes) + h.deltas[i]);
            }
            for (std::size_t i = 0; i < cfg.parts.size() && i < 32; i++) {
                const u32 p = bossObj(*mMem, h.boss, cfg.parts[i]);
                if (!(h.kills >> i & 1) || !p || !mMem->isMapped(p + kActorDead, 1) || mMem->read8(p + kActorDead)) continue;
                const u32 vt = mMem->read32(p);
                if (mMem->isMapped(vt + kVtKill, 4)) calls.push_back({mMem->read32(vt + kVtKill), {p}});
            }
            applying = true;
            if (trace) {
                std::string m = "[world] applied a hit on " + cfg.name + " from player " + std::to_string(h.from) + ":";
                char t[64];
                for (const auto& r : h.reqs) std::snprintf(t, sizeof t, " nerve %u -> %08X", r[0], r[2]), m += t;
                for (std::size_t i = 0; i < h.deltas.size(); i++)
                    if (h.deltas[i]) std::snprintf(t, sizeof t, " hp %zu %+d", i, h.deltas[i]), m += t;
                if (h.kills) std::snprintf(t, sizeof t, " parts killed %X", h.kills), m += t;
                log(m);
            }
        }
        for (auto it = later.rbegin(); it != later.rend(); ++it) w->localHits.push_front(*it);
    }
    // the lead: the others' hits, replayed with this player's sensor (MR::getPlayerPos, asked by the
    // boss's code, is the hitter's)
    if (w->bossLead == coopNet->localId() && receiveMsg)
        while (!w->hits.empty() && calls.size() < 40) {
            const CoopWorldState::Hit h = w->hits.front();
            w->hits.pop_front();
            const auto it = w->bosses.find(h.boss);
            const u32 to = it != w->bosses.end() ? sensorOf(h.boss, h.sensor) : 0, by = sensorOf(actor, "");
            if (!to || !by) continue;
            for (int i = 0; i < 3; i++) mMem->write32(kHitPos + i * 4, std::bit_cast<u32>(h.pos[i]));
            w->hitLo = it->second.cfg->codeLo, w->hitHi = it->second.cfg->codeHi;
            calls.push_back({receiveMsg, {h.boss, h.msg, by, to}});
            w->replayed.push_back({to, h});
            applying = true;
            if (trace) log("[world] applied a hit on " + it->second.cfg->name + " (message " + std::to_string(h.msg) + ", " + h.sensor + ")");
        }
    // the hitter: its hits the lead's boss took, felt here as in a game alone: the boss's reaction
    // between this player's sensor and the boss's, and a spin's own (MarioActor::sendPunch's: the
    // spin hit sound, the hit mark, the short stop and hop)
    static const u32 hitReaction = mSyms.addressOf("fn_80034630"), reactionPunch = mSyms.addressOf("reactionPunch__10MarioActorFP9HitSensor"),
                     spinHitSound = mSyms.addressOf("startSpinHitSound__2MRFPC9LiveActor");
    while (!w->hitsBack.empty() && hitReaction && calls.size() < 44) {
        const CoopWorldState::Hit h = w->hitsBack.front();
        w->hitsBack.pop_front();
        const auto it = w->bosses.find(h.boss);
        const u32 to = it != w->bosses.end() ? sensorOf(h.boss, h.sensor) : 0;
        if (!to || !w->hitSender || !mMem->isMapped(w->hitSender + 0x24, 4)) continue;
        calls.push_back({hitReaction, {h.boss, h.reaction, w->hitSender, to}});
        if (h.msg == 1 && mMem->read32(w->hitSender + 0x24) == actor && reactionPunch && spinHitSound)  // (Mario's own spin: its sensor's host, +0x24)
            calls.push_back({reactionPunch, {actor, to}}), calls.push_back({spinHitSound, {actor}});
        applying = true;
        if (trace) {
            char m[32];
            std::snprintf(m, sizeof m, " taken (reaction %08X)", h.reaction);
            log("[world] this player's hit on " + it->second.cfg->name + m + ": its feedback here");
        }
    }

    // a player arriving in this stage gets what has happened in it (switches, defeated, ...) from the
    // one already here with the lowest id (the host when it's here; not only the host: a host coming
    // into a stage a guest has played in got none, and its comet counter started at 0)
    {
        const u8 me = coopNet->localId();
        const auto before = w->remoteStage;
        for (int i = 0; i < kCoopMaxPlayers; i++) {
            if (i == me) continue;
            const CoopPlayerInfo& p = remotes[i].info;
            const u32 at = p.present && !p.galaxy.empty() && p.galaxy != "FileSelect" ? stageKey(p.galaxy, p.scenario) : 0;
            if (at == w->remoteStage[i]) continue;
            w->remoteStage[i] = at;
            if (trace) log("[world] " + p.name + " now in " + p.galaxy + " #" + std::to_string(p.scenario) + (at == stage ? " (here)" : ""));
            bool keeper = true;
            for (int j = 0; j < me; j++) keeper = keeper && !(j != i && before[j] == stage && remotes[j].info.present);
            if (!at || at != stage || !keeper || (w->switches.empty() && w->deadIds.empty() && !w->coinSum && !w->bitsSum && !w->purpleSum && w->starsAppeared.empty() && w->rescued.empty() && w->cagesBroken.empty() && w->chestsOpened.empty() && w->lumaDone.empty() && std::none_of(w->actors.begin(), w->actors.end(), [](const auto& e) { return e.second.kind == kKindPanel && e.second.side == 1; }))) continue;
            Bytes b;
            b.u8_(kWorldSnapshot);
            b.u32_(stage);
            u32 n = 0;
            for (const auto& [k, v] : w->switches) n += v <= 1;
            b.u32_(n);
            for (const auto& [k, v] : w->switches) {
                if (v > 1) continue;
                const u8 global = static_cast<u8>(k & 1 ? 1 : 0);
                if ((k >> 32) == 0xFFFFFFFEu) {  // a global switch bit (onGlobalSwitchById)
                    b.u32_(0), b.u32_(static_cast<u32>(k) >> 1), b.u8_(2), b.u8_(v);
                } else {
                    b.u32_(static_cast<u32>(k >> 32)), b.u32_(static_cast<u32>(k) >> 1), b.u8_(global), b.u8_(v);
                }
            }
            b.u32_(static_cast<u32>(w->deadIds.size()));
            for (const u32 id : w->deadIds) b.u32_(id);
            b.u32_(static_cast<u32>(w->coinSum)), b.u32_(w->purpleSum);
            b.u32_(static_cast<u32>(w->starsAppeared.size()));
            for (const s32 s : w->starsAppeared) b.u32_(static_cast<u32>(s));
            b.u32_(static_cast<u32>(w->rescued.size()));
            for (const u32 id : w->rescued) b.u32_(id);
            coopNet->sendWorld(b.b, static_cast<u8>(i));
            // the cages broken here (they stay as pieces: not among the defeated)
            for (const u32 id : w->cagesBroken) {
                Bytes cb;
                cb.u8_(kWorldCageBreak), cb.u32_(stage), cb.u32_(id);
                coopNet->sendWorld(cb.b, static_cast<u8>(i));
            }
            if (w->bitsSum) {
                Bytes sb;
                sb.u8_(kWorldStarBits), sb.u32_(stage), sb.u32_(static_cast<u32>(w->bitsSum));
                coopNet->sendWorld(sb.b, static_cast<u8>(i));
            }
            for (const u32 id : w->chestsOpened) {
                Bytes cb;
                cb.u8_(kWorldChestOpen), cb.u32_(stage), cb.u32_(id);
                coopNet->sendWorld(cb.b, static_cast<u8>(i));
            }
            for (const u32 id : w->lumaDone) {
                Bytes lb;
                lb.u8_(kWorldLumaDone), lb.u32_(stage), lb.u32_(id);
                coopNet->sendWorld(lb.b, static_cast<u8>(i));
            }
            for (const auto& [o, t] : w->actors) {
                if (t.kind != kKindPanel || t.side != 1) continue;
                Bytes pb;
                pb.u8_(kWorldPanelFlip), pb.u32_(stage), pb.u32_(t.id), pb.u32_(1);
                coopNet->sendWorld(pb.b, static_cast<u8>(i));
            }
            if (trace) log("[world] sent " + p.name + " this stage's snapshot: " + std::to_string(n) + " switch(es), " + std::to_string(w->deadIds.size()) + " defeated, " + std::to_string(w->cagesBroken.size()) + " cage(s) broken, " + std::to_string(w->chestsOpened.size()) + " chest(s) opened");
        }
    }

    // Shared Campaign: follow the host's stage (a joined player, both in a stage, now and then)
    if (w->followWait > 0) w->followWait--;
    auto goTo = [&](const std::string& g, s32 n) {
        if (g == "MarioFaceShipGalaxy" && starship) {
            // the Starship as this player's own save has it: the game's plain visit (-1) picks its
            // scenario from the story (1 before it turns into the face ship, 2 after; 3 and 4 are the
            // after-Bowser and Grand Star return scenes). Another player's number would load their
            // ship, or play their scene
            calls.push_back({starship, {0, 0xFFFFFFFFu}});
        } else if (change) {
            for (std::size_t i = 0; i <= g.size() && i < 47; i++) mMem->write8(kStageName + static_cast<u32>(i), i < g.size() ? static_cast<u8>(g[i]) : 0);
            mMem->write32(kStageIdInfo, 0), mMem->write32(kStageIdInfo + 4, 0);
            calls.push_back({change, {kStageName, static_cast<u32>(n), static_cast<u32>(n), kStageIdInfo}});
            // the restart point too, the start it's entered at: the game sets it as a galaxy is entered
            // (the star select's PlayResultInStageHolder::reset), and a checkpoint from the last stage
            // isn't in this one (a death here started the stage at it: the game faulted placing Mario)
            if (restartAt) calls.push_back({restartAt, {kStageIdInfo}});
            // as the game's own stage changes set the sequence up (setInStage): without it, the
            // game believes Mario is on the Starship (machine.cpp, installDebugWarp)
            if (setInStage && r13) {
                const u32 sdaAt = r13 - 25980;
                const u32 seqHolder = mMem->isMapped(sdaAt, 4) ? mMem->read32(sdaAt) : 0;
                const u32 seqPtr = seqHolder && mMem->isMapped(seqHolder + 12, 4) ? mMem->read32(seqHolder + 12) : 0;
                const u32 sequence = seqPtr && mMem->isMapped(seqPtr, 4) ? mMem->read32(seqPtr) : 0;
                if (sequence && mMem->isMapped(sequence + 16, 4)) calls.push_back({setInStage, {mMem->read32(sequence + 16), kStageName}});
            }
        }
        w->followWait = 600;
        applying = true;
    };
    // Hide and Seek: a round's stage, the seekers' freeze, catches (coop_party.cpp)
    coopPartyChain(actor, galaxy, scenario, calls, goTo);
    // (nobody is pulled to the host's stage: everyone goes where they like, as far as the save's
    // progress allows; a guest joining in Shared Campaign starts in the host's stage, machine.cpp,
    // and the Tab list warps to anyone)

    // This player set down at a place (pos, and `rise` along up): the game's own put-down (MR::setPlayerPosAndWait, or `setAir`),
    // the gravity worked out for there
    auto putPlayerAt = [&](const float pos[3], const float up[3], float rise, u32 setAir) {
        for (int i = 0; i < 3; i++) mMem->write32(kWarpPos + i * 4, std::bit_cast<u32>(pos[i] + up[i] * rise));
        if (setAir) calls.push_back({setAir, {kWarpPos}});
        else calls.push_back({setPos, {kWarpPos, 1}});
        calls.push_back({gravity, {actor, 1, 1}});
    };
    // a warp to another player (the frontend's player list; G2C_WARP_TO=<id>@<seconds>, testing)
    if (static const char* e = std::getenv("G2C_WARP_TO"); e) {
        static bool done = false;
        const char* at = std::strchr(e, '@');
        // (testing: not through coopWarpTo, which a seeker's warp to a hider doesn't pass)
        if (!done && at && mMmio.viFrames() >= static_cast<u64>(std::atof(at + 1) * 60.0)) done = true, w->warpTo = std::atoi(e), w->warpWait = kWarpWaitFrames;
    }
    if (const int to = coopWarpTo.exchange(-1); to >= 0 && !coopPartyBlocksWarp(to)) w->warpTo = to, w->warpWait = kWarpWaitFrames;
    if (stage && !w->landed) w->landed = coopPlayerStanding(actor);
    if (w->warpTo >= 0 && stage) {
        const CoopRemote& r = remotes[w->warpTo < kCoopMaxPlayers ? w->warpTo : 0];
        if (!r.info.present || w->warpTo == coopNet->localId() || --w->warpWait <= 0) {
            w->warpTo = -1;
        } else if (r.info.galaxy == galaxy && r.info.scenario != scenario && galaxy == "MarioFaceShipGalaxy") {
            // both on the Starship, at different points in the story (each player's ship is their own
            // save's): this one stays on its own, not next to them (their ship is another shape)
            coopNotice(r.info.name + "'s Starship is at another point in the story: you stay on yours");
            log("[world] warp: " + r.info.name + "'s Starship is scenario " + std::to_string(r.info.scenario) + ", this one " + std::to_string(scenario) + ": not done");
            w->warpTo = -1;
        } else if (r.info.galaxy != galaxy || r.info.scenario != scenario) {
            if (!w->followWait && !r.info.galaxy.empty()) coopNotice("going to " + r.info.name + "'s stage"), goTo(r.info.galaxy, r.info.scenario);
        } else if (!w->landed) {
            // the arrival glide and the stage's start would undo it: it waits until this player has landed
        } else if (!r.states.empty() && setPos && gravity) {
            const PlayerState& s = r.states.back();
            // Not onto a Star Ball or Fluzzard (warped onto one, a player sat on the ball or fell from
            // the sky), nor off this player's own (MarioActor +0xE24: carried by it): they wait
            const bool theyRide = std::any_of(s.parts.begin(), s.parts.end(), [](const CoopPart& p) { return p.archive == "Tamakoro" || p.archive == "GliBird"; });
            const bool iRide = mMem->isMapped(actor + 0xE24, 1) && mMem->read8(actor + 0xE24);
            if (theyRide || iRide) {
                coopNotice(iRide ? std::string("Can't warp while riding") : r.info.name + " is riding: can't warp to them now");
                log(std::string("[world] warp not done: ") + (iRide ? "this player rides" : "they ride"));
                w->warpTo = -1;
            } else {
                const float x = s.rotQuat[0], y = s.rotQuat[1], z = s.rotQuat[2], q = s.rotQuat[3];
                const float up[3] = {2 * (x * y - q * z), 1 - 2 * (x * x + z * z), 2 * (y * z + q * x)};  // the base matrix's column 1
                // (dropon: left in the air, MR::setPlayerPos; a warp sets him down, setPlayerPosAndWait)
                static const u32 setPosAir = mSyms.addressOf("setPlayerPos__2MRFRCQ29JGeometry8TVec3<f>");
                putPlayerAt(s.pos, up, w->warpHeight, w->warpHeight > 120.0f ? setPosAir : 0);
                if (!coopPartyRound()) coopNotice("warped to " + r.info.name);
                w->warpTo = -1, w->warpHeight = 120.0f;
                applying = true;
            }
        }
    }

    // Tab list > Return, in a round: to this player's own start or a checkpoint they touched (coop_party.cpp)
    if (const int back = coopReturnTo.exchange(-1); back >= 0 && stage && setPos && gravity) {
        float pos[3], up[3];
        if (coopPartyReturn(back, actor, pos, up)) putPlayerAt(pos, up, 120.0f, 0), w->resetCamera = true, applying = true;
    }

    // spectating just began: the camera eases over to them (MR::startCameraInterpolation, 60 frames)
    static const u32 camInterp = mSyms.addressOf("startCameraInterpolation__2MRFUl");
    if (w->spectateStarted && camInterp) calls.push_back({camInterp, {60}});
    w->spectateStarted = false;

    // players touching each other (head bounce, PvP pushes) and the others' dust (coop_interact.cpp)
    coopInteractFrame(actor, galaxy, scenario, calls);

    // G2C_WORLD_TEST (testing): this player's own actions, as the game would do them (never in a
    // frame that applies others' events, so they are caught and sent)
    if (!w->tests.empty() && stage && !applying) {
        const std::string& t = w->tests.front();
        const std::size_t at = t.find('@');
        if (at != std::string::npos && mMmio.viFrames() >= static_cast<u64>(std::atof(t.c_str() + at + 1) * 60.0)) {
            bool retry = false;  // (a verb that found nothing yet waits)
            try {
            int a = 0, b = 0;
            // the boss the boss verbs act on: the one named by bossname:, else the first
            u32 tb = w->bosses.empty() ? 0 : w->bosses.begin()->first;
            for (const auto& [o, bb] : w->bosses)
                if (bb.cfg->name == w->testBoss) tb = o;
            const BossCfg* tcfg = tb ? w->bosses[tb].cfg : nullptr;
            char stageArg[48] = {};
            if (std::sscanf(t.c_str(), "stage:%47[^:]:%d", stageArg, &a) == 2) {
                // "stage:<galaxy>:<scenario>": this player goes there (as following another does)
                goTo(stageArg, a);
            } else if (std::sscanf(t.c_str(), "feed:%d", &a) == 1) {
                // "feed:<n>": the Gourmet Luma here fed n star bits (its own feeding function, as the
                // star bits it's given call)
                for (const auto& [o, tr] : w->actors)
                    if (tr.kind == kKindFed) {
                        const s32 left = static_cast<s32>(mMem->read32(o + 0x170));
                        mMem->write32(o + 0x170, static_cast<u32>(std::max(0, left - a)));
                        mMem->write32(o + 0x174, static_cast<u32>(std::max(0, static_cast<s32>(mMem->read32(o + 0x174)) - a)));
                        // (as the game's own feeding: sent from here; the chain's calls aren't caught)
                        Bytes fb;
                        fb.u8_(kWorldFed), fb.u32_(stage), fb.u32_(tr.id), fb.u32_(static_cast<u32>(a));
                        coopNet->sendWorld(fb.b);
                        if (trace) log("[world] sent " + tr.name + " fed " + std::to_string(a));
                        applying = true;
                        break;
                    }
            } else if (t.rfind("lumadone", 0) == 0) {
                // "lumadone": the coin Luma here finishes as its transformation's end does (fn_803691E0(this, 1)), told to the others
                static const u32 finish = mSyms.addressOf("fn_803691E0");
                for (const auto& [o, tr] : w->actors)
                    if (tr.kind == kKindLuma && finish && w->lumaDone.insert(tr.id).second) {
                        calls.push_back({finish, {o, 1}});
                        Bytes lb;
                        lb.u8_(kWorldLumaDone), lb.u32_(stage), lb.u32_(tr.id);
                        coopNet->sendWorld(lb.b);
                        if (trace) log("[world] sent " + tr.name + " done");
                        applying = true;
                        break;
                    }
            } else if (t.rfind("breakcage", 0) == 0) {
                // "breakcage": the nearest crystal cage here broken (CrystalCage::forceBreak)
                static const u32 cageBreak = mSyms.addressOf("forceBreak__11CrystalCageFv");
                u32 best = 0;
                float bestD = 1e30f;
                for (const auto& [o, tr] : w->actors) {
                    if (tr.name.rfind("CrystalCage", 0) != 0 || mMem->read8(o + kActorDead)) continue;
                    float d = 0;
                    for (int i = 0; i < 3; i++) d += std::pow(std::bit_cast<float>(mMem->read32(o + kActorPos + i * 4)) - std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4)), 2.0f);
                    if (d < bestD) bestD = d, best = o;
                }
                if (best && cageBreak) calls.push_back({cageBreak, {best}}), applying = true;
            } else if (t.rfind("openchest", 0) == 0 || t.rfind("keyappear", 0) == 0 || t.rfind("keytake", 0) == 0) {
                // "openchest": the nearest chest here not opened yet (makeOpen); "keyappear": the nearest key
                // that's gone, appearing; "keytake": the nearest one out, taken (its own kill)
                static const u32 chestOpen = mSyms.addressOf("makeOpen__18TreasureBoxCrackedFv");
                const bool chest = t[0] == 'o', appear = t[3] == 'a';
                u32 best = 0;
                float bestD = 1e30f;
                for (const auto& [o, tr] : w->actors) {
                    if (chest ? (tr.name.rfind("TreasureBox", 0) != 0 || w->chestsOpened.count(tr.id)) : (tr.name != "KeySwitch" || (mMem->read8(o + kActorDead) != 0) != appear)) continue;
                    float d = 0;
                    for (int i = 0; i < 3; i++) d += std::pow(std::bit_cast<float>(mMem->read32(o + kActorPos + i * 4)) - std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4)), 2.0f);
                    if (d < bestD) bestD = d, best = o;
                }
                const u32 vt = best ? mMem->read32(best) : 0;
                if (best && chest && chestOpen) calls.push_back({chestOpen, {best}});
                else if (best && !chest && mMem->isMapped(vt + kVtKill, 4)) calls.push_back({mMem->read32(vt + (appear ? kVtAppear : kVtKill)), {best}});
                log("[world] test: " + t.substr(0, at) + (best ? " on " + w->actors[best].name : " found none"));
            } else if (t.rfind("appearpanels", 0) == 0) {
                // "appearpanels": every panel that hasn't appeared yet appears (what its group's switch does)
                for (const auto& [o, tr] : w->actors)
                    if (const u32 vt = mMem->read32(o); tr.kind == kKindPanel && mMem->read8(o + kActorDead) && mMem->isMapped(vt + kVtAppear, 4)) calls.push_back({mMem->read32(vt + kVtAppear), {o}});
            } else if (t.rfind("flippanel", 0) == 0) {
                // "flippanel": the nearest panel still front side up turned (its BackLand, as stepping on it does)
                static const u32 noClip = mSyms.addressOf("invalidateClipping__2MRFP9LiveActor"), setNerve = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve");
                u32 best = 0;
                float bestD = 1e30f;
                for (const auto& [o, tr] : w->actors) {
                    if (tr.kind != kKindPanel || mMem->read8(o + kActorDead) || panelSide(spineNerve(*mMem, mMem->read32(o + kActorSpine))) != 0) continue;
                    float d = 0;
                    for (int i = 0; i < 3; i++) d += std::pow(std::bit_cast<float>(mMem->read32(o + kActorPos + i * 4)) - std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4)), 2.0f);
                    if (d < bestD) bestD = d, best = o;
                }
                if (best && noClip && setNerve) {
                    mMem->write8(best + kPanelPressed, 1);
                    calls.push_back({noClip, {best}}), calls.push_back({setNerve, {best, kPanelBackLand}});
                    log("[world] test: flippanel at " + std::to_string(std::bit_cast<float>(mMem->read32(best + kActorPos))) + ":" + std::to_string(std::bit_cast<float>(mMem->read32(best + kActorPos + 4))) + ":" + std::to_string(std::bit_cast<float>(mMem->read32(best + kActorPos + 8))));
                } else {
                    log("[world] test: flippanel found none");
                }
            } else if (std::sscanf(t.c_str(), "restart:%d:%d", &a, &b) == 2) {
                // "restart:<id>:<zone>": the restart point a checkpoint flag sets (MR::setRestartMarioNo)
                static const u32 setRestart = mSyms.addressOf("setRestartMarioNo__2MRFRC10JMapIdInfo");
                mMem->write32(kRestartIdInfo, static_cast<u32>(a)), mMem->write32(kRestartIdInfo + 4, static_cast<u32>(b));
                if (setRestart) calls.push_back({setRestart, {kRestartIdInfo}});
            } else if (t.rfind("worldmap", 0) == 0) {
                // "worldmap": this player to the current world's map (as from the Starship's helm)
                static const u32 worldMap = mSyms.addressOf("requestChangeStageWorldMap__20GameSequenceFunctionFv");
                if (worldMap) calls.push_back({worldMap}), applying = true;
            } else if (std::sscanf(t.c_str(), "resetresult:%d", &a) == 1) {
                // "resetresult:<frames>": on the Starship, that many frames in, the star just got forgotten
                // (resetPlayResultInStage) while its return scene may still fly (a guest's crash)
                static const u32 resetResult = mSyms.addressOf("resetPlayResultInStage__20GameSequenceFunctionFv");
                if (galaxy != "MarioFaceShipGalaxy" || mMmio.viFrames() < w->stageSince + static_cast<u64>(a)) retry = true;
                else if (resetResult) calls.push_back({resetResult}), applying = true, log("[world] test: star result reset");
            } else if (std::sscanf(t.c_str(), "switch:%d:%d", &a, &b) == 2 && onSwitch) {
                const u32 s = kSwitchSlots + (kSwitchSlotCount - 1) * 16;
                mMem->write32(s, static_cast<u32>(b)), mMem->write32(s + 4, static_cast<u32>(a));
                mMem->write32(s + 8, s), mMem->write32(s + 12, b >= 1000 ? 0x01000000u : 0);  // ids from 1000: the galaxy's
                calls.push_back({onSwitch, {s + 8}});
            } else if (std::sscanf(t.c_str(), "starappear:%d", &a) == 1 && starHolder && starAppear) {
                const u32 k = static_cast<u32>(calls.size());
                calls.push_back({starHolder});
                calls.push_back({starAppear, {GuestChain::chainResult(k), static_cast<u32>(a)}});
            } else if (t.rfind("medal", 0) == 0 && medalGet) {
                // "medal": this stage's Comet Medal collected (collectTicoCoinInStage, then its own
                // kill, as TicoCoin::exeCollect does; the medal is usually clipped, so its nerve
                // wouldn't run): the dead flag going up is sent like any pickup
                for (const auto& [o, tr] : w->actors)
                    if (tr.name == "TicoCoin" && !mMem->read8(o + kActorDead) && mMem->isMapped(mMem->read32(o) + kVtKill, 4)) {
                        calls.push_back({medalGet});
                        calls.push_back({mMem->read32(mMem->read32(o) + kVtKill), {o}});
                        break;
                    }
            } else if (std::sscanf(t.c_str(), "feedsave:%d", &a) == 1 || t.rfind("feedlog", 0) == 0) {
                // "feedsave:<n>": the Gourmet Luma here fed n through the game's own record function (sent to
                // every player's save as a feeding is); "feedlog": what it still wants here (the record read back)
                static const u32 addFed = mSyms.addressOf("fn_804D39D0");
                bool found = false;
                for (const auto& [o, tr] : w->actors)
                    if (tr.kind == kKindFed) {
                        found = true;
                        if (t[4] == 's' && addFed) calls.push_back({addFed, {mMem->read32(o + 0x184), static_cast<u32>(a)}});
                        log("[world] test: " + tr.name + " goal " + std::to_string(static_cast<s32>(mMem->read32(o + 0x16C))) + ", wants " + std::to_string(static_cast<s32>(mMem->read32(o + 0x170))));
                    }
                if (!found) log("[world] test: no Gourmet Luma here");
            } else if (std::sscanf(t.c_str(), "killermsg:%d", &a) == 1) {
                // "killermsg:<n>": the nearest living Bullet Bill gets Yoshi's message n (248 tongue, 251 eaten,
                // 250 spat), as his sensor sends it
                static const u32 killerMsg = mSyms.addressOf("receiveOtherMsg__12HomingKillerFUlP9HitSensorP9HitSensor");
                u32 best = 0;
                float bd = 1e30f;
                for (const auto& [o, tr] : w->actors) {
                    if (tr.name.rfind("HomingKiller shot", 0) != 0 || tr.kind != kKindShot || !hasNerve(*mMem, o) || mMem->read8(o + kActorDead)) continue;
                    float d = 0;
                    for (u32 i = 0; i < 3; i++) {
                        const float v = mMem->read_f32(o + kActorPos + i * 4) - mMem->read_f32(actor + kActorPos + i * 4);
                        d += v * v;
                    }
                    if (tr.yoshiOwn) d = -1;  // (the one in his Yoshi already)
                    if (d < bd) bd = d, best = o;
                }
                if (best && killerMsg) calls.push_back({killerMsg, {best, static_cast<u32>(a), 0, 0}});
                else retry = true;
                if (best && trace) log("[world] test: Bullet Bill " + std::to_string(best) + " gets message " + std::to_string(a));
            } else if (std::sscanf(t.c_str(), "stargot:%d", &a) == 1 && starCleared) {
                calls.push_back({starCleared, {static_cast<u32>(a)}});
            } else if (std::sscanf(t.c_str(), "coins:%d", &a) == 1 && incCoin) {
                calls.push_back({incCoin, {static_cast<u32>(a), actor}});
            } else if ((t.rfind("poke:", 0) == 0 || t.rfind("forcenerve:", 0) == 0) && tb) {
                // "poke:<path>:<offset>:<value>": a word set at what the path leads to from the boss
                // (+ offset); "forcenerve:<path>:<nerve>:<step>": that actor's spine put in that nerve
                // at that step (a coconut's rally count, a Bullet Bill Yoshi spat: what a boss checks
                // its hitter for)
                const bool poke = t[0] == 'p';
                const std::size_t c1 = t.find(':'), c2 = t.find(':', c1 + 1), c3 = t.find(':', c2 + 1);
                if (c2 < at && c3 < at) {
                    BossPath via;
                    const std::string v = t.substr(c1 + 1, c2 - c1 - 1);
                    for (std::size_t i = 0; i < v.size();) {
                        const std::size_t j = std::min(v.find('>', i), v.size());
                        if (j > i) via.push_back(static_cast<u32>(std::stoul(v.substr(i, j - i), nullptr, 16)));
                        i = j + 1;
                    }
                    const u32 o = via.empty() ? tb : bossObj(*mMem, tb, via);
                    const u32 x = static_cast<u32>(std::stoul(t.substr(c2 + 1, c3 - c2 - 1), nullptr, 16));
                    const u32 y = static_cast<u32>(std::stoul(t.substr(c3 + 1, at - c3 - 1), nullptr, 16));
                    if (poke && o && mMem->isMapped(o + x, 4)) mMem->write32(o + x, y);
                    const u32 spine = !poke && o && mMem->isMapped(o + kActorSpine, 4) ? mMem->read32(o + kActorSpine) : 0;
                    if (spine && mMem->isMapped(spine, 0x10)) mMem->write32(spine + kSpineNerve, x), mMem->write32(spine + kSpineNext, 0), mMem->write32(spine + 0xC, y);
                }
            } else if (t.rfind("nudge:", 0) == 0 && setPos) {
                // "nudge:<dx>:<dy>:<dz>": this player moved that far from where they are
                float d[3] = {};
                if (std::sscanf(t.c_str(), "nudge:%f:%f:%f", &d[0], &d[1], &d[2]) == 3) {
                    for (u32 i = 0; i < 3; i++) mMem->write32(kWarpPos + i * 4, std::bit_cast<u32>(std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4)) + d[i]));
                    calls.push_back({setPos, {kWarpPos, 1}});
                }
            } else if (t.rfind("die", 0) == 0) {
                // this player dies (MR::forceKillPlayer: a bubble, with a teammate up); "die:gameover",
                // "die:abyss", "die:blackhole": straight into that game over (MarioActor's own nerve),
                // "die:fall": the game-over scene alone. Only with a teammate up (the bubble's
                // tests): uncaught, the black hole's runs with no black hole (a null one) and the
                // scene with no death behind it never ends
                static const u32 killFn = mSyms.addressOf("forceKillPlayer__2MRFv");
                static const u32 overFn = mSyms.addressOf("forceGameOver__10MarioActorFv"), abyssFn = mSyms.addressOf("forceGameOverAbyss__10MarioActorFv");
                static const u32 nerveFn = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve"), demoFn = mSyms.addressOf("requestStartGameOverDemo__2MRFv");
                const std::string how = t.size() > 4 && t[3] == ':' ? t.substr(4, at - 4) : std::string();
                if (how == "gameover" && overFn) calls.push_back({overFn, {actor}});
                else if (how == "abyss" && abyssFn) calls.push_back({abyssFn, {actor}});
                else if (how == "blackhole" && nerveFn) calls.push_back({nerveFn, {actor, 0x807D4E48}});
                else if (how == "fall" && demoFn) calls.push_back({demoFn});
                else if (killFn) calls.push_back({killFn});
            } else if (t.rfind("hurt", 0) == 0) {
                // "hurt[:fire|electric|freeze]": an enemy's hit on this player's Body sensor, as
                // G2C_TEST_DAMAGE gives once (MR::sendMsgEnemyAttack*: the game's own damage, knock-back,
                // bubble and safe frames all as for a real hit)
                const std::string kind = t.size() > 5 && t[4] == ':' ? t.substr(5, at - 5) : std::string();
                static const u32 hit = mSyms.addressOf("sendMsgEnemyAttack__2MRFP9HitSensorP9HitSensor");
                static const u32 fire = mSyms.addressOf("sendMsgEnemyAttackFire__2MRFP9HitSensorP9HitSensor");
                static const u32 elec = mSyms.addressOf("sendMsgEnemyAttackElectric__2MRFP9HitSensorP9HitSensor");
                static const u32 freeze = mSyms.addressOf("sendMsgEnemyAttackFreeze__2MRFP9HitSensorP9HitSensor");
                const u32 fn = kind == "fire" ? fire : kind == "electric" ? elec : kind == "freeze" ? freeze : hit;
                if (const u32 body = sensorOf(actor, "Body"); body && fn) calls.push_back({fn, {body, body}});
                else log("[world] test: hurt skipped (no Body sensor)");
            } else if (t.rfind("bossname:", 0) == 0) {
                w->testBoss = t.substr(9, at - 9);
            } else if (t.rfind("bossnerve:", 0) == 0 && tb && setNerveActor) {
                // the boss set to that nerve, as its own code would (and moving when out of sight, as
                // its fight's start makes it); one with no spine of its own: its first state
                static const u32 noClip = mSyms.addressOf("invalidateClipping__2MRFP9LiveActor");
                if (noClip) calls.push_back({noClip, {tb}});
                const u32 to = static_cast<u32>(std::stoul(t.substr(10, at - 10), nullptr, 16));
                if (bossSpine(*mMem, tb, *tcfg, 0)) calls.push_back({setNerveActor, {tb, to}});
                else if (const u32 s0 = bossSpineObj(*mMem, tb, *tcfg, 1); s0 && setNerveState) calls.push_back({setNerveState, {s0, to}});
            } else if (t.rfind("bossstate:", 0) == 0 && tb) {
                // "bossstate:<index>:<nerve>": its listed state (or sub-actor after them) <index> set to it
                const std::size_t colon = t.find(':', 10);
                const std::size_t i = static_cast<std::size_t>(std::stoul(t.substr(10, colon - 10))) + 1;
                const u32 o = colon < at ? bossSpineObj(*mMem, tb, *tcfg, i) : 0;
                const u32 to = o ? static_cast<u32>(std::stoul(t.substr(colon + 1, at - colon - 1), nullptr, 16)) : 0;
                if (o && bossSpineIsState(*tcfg, i) && setNerveState) calls.push_back({setNerveState, {o, to}});
                else if (o && setNerveActor) calls.push_back({setNerveActor, {o, to}});
            } else if (t.rfind("bossswitch", 0) == 0 && tb) {
                // the boss's SW_A turned on, as what starts its fight would (an area as the player
                // arrives, for most): MR::onSwitchA (caught and sent like any switch)
                static const u32 onA = mSyms.addressOf("onSwitchA__2MRFP9LiveActor");
                if (onA) calls.push_back({onA, {tb}});
            } else if (t.rfind("bosscall:", 0) == 0 && tb) {
                // "bosscall:<function>[:<sub-actor index>[:<nerve>|<nerve>...]]": that function
                // called on the boss (or that sub-actor of it), as its own code would (a calls= one:
                // a hit decided here); with nerves, only while it has one of them (a ground pound
                // polled only as it surfaces)
                const std::size_t colon = t.find(':', 9);
                const u32 fn = static_cast<u32>(std::stoul(t.substr(9, std::min(colon, at) - 9), nullptr, 16));
                u32 self = tb;
                bool when = true;
                if (colon < at) {
                    const std::size_t colon2 = std::min(t.find(':', colon + 1), at);
                    const std::size_t i = 1 + tcfg->states.size() + std::stoul(t.substr(colon + 1, colon2 - colon - 1));
                    self = bossSpineObj(*mMem, tb, *tcfg, i);
                    if (colon2 < at) {
                        // ("<nerve>><step>": only past that step in it)
                        const u32 sp = bossSpine(*mMem, tb, *tcfg, i), now = spineNerve(*mMem, sp);
                        const s32 step = mMem->isMapped(sp + 0xC, 4) ? static_cast<s32>(mMem->read32(sp + 0xC)) : 0;
                        when = false;
                        for (std::size_t p = colon2 + 1; p < at;) {
                            const std::size_t bar = std::min(t.find('|', p), at), gt = std::min(t.find('>', p), bar);
                            when |= static_cast<u32>(std::stoul(t.substr(p, gt - p), nullptr, 16)) == now && (gt == bar || step > std::stol(t.substr(gt + 1, bar - gt - 1)));
                            p = bar + 1;
                        }
                    }
                }
                if (self && when && mSyms.containing(fn)) calls.push_back({fn, {self}});
            } else if (t.rfind("goto:", 0) == 0 && setPos && gravity) {
                // "goto:<x>:<y>:<z>": this player there
                float x = 0, y = 0, z = 0;
                if (std::sscanf(t.c_str(), "goto:%f:%f:%f", &x, &y, &z) == 3) {
                    mMem->write32(kWarpPos, std::bit_cast<u32>(x)), mMem->write32(kWarpPos + 4, std::bit_cast<u32>(y)), mMem->write32(kWarpPos + 8, std::bit_cast<u32>(z));
                    calls.push_back({setPos, {kWarpPos, 1}});
                    calls.push_back({gravity, {actor, 1, 1}});
                }
            } else if (t.rfind("nearstar:", 0) == 0 && setPos && gravity) {
                // "nearstar:<above>:<aside>": this player that far above the nearest Power Star in the
                // stage (one alive: out, not waiting to appear) and that far to its side (along this
                // player's ground)
                float above = 0, aside = 0;
                std::sscanf(t.c_str(), "nearstar:%f:%f", &above, &aside);
                u32 pick = 0;
                float best = 1e30f;
                for (const u32 o : w->stars) {
                    if (!mMem->isMapped(o + kActorDead, 1) || mMem->read8(o + kActorDead)) continue;
                    float d = 0;
                    for (u32 i = 0; i < 3; i++) d += std::pow(mMem->read_f32(o + kActorPos + i * 4) - mMem->read_f32(actor + kActorPos + i * 4), 2.0f);
                    if (d < best) best = d, pick = o;
                }
                if (pick) {
                    float up[3], side[3];
                    for (u32 i = 0; i < 3; i++) up[i] = -mMem->read_f32(actor + 0x44 + i * 4);  // (this player's gravity, +0x44)
                    // aside: across up, from the z axis (the x axis when up is along z)
                    const float ax[3] = {0, 0, std::fabs(up[2]) > 0.9f ? 0.0f : 1.0f};
                    const float bx[3] = {std::fabs(up[2]) > 0.9f ? 1.0f : 0.0f, 0, 0};
                    side[0] = up[1] * (ax[2] + bx[2]) - up[2] * (ax[1] + bx[1]), side[1] = up[2] * (ax[0] + bx[0]) - up[0] * (ax[2] + bx[2]),
                    side[2] = up[0] * (ax[1] + bx[1]) - up[1] * (ax[0] + bx[0]);
                    const float sl = std::sqrt(side[0] * side[0] + side[1] * side[1] + side[2] * side[2]);
                    for (u32 i = 0; i < 3; i++)
                        mMem->write32(kWarpPos + i * 4, std::bit_cast<u32>(mMem->read_f32(pick + kActorPos + i * 4) + up[i] * above + (sl > 1e-3f ? side[i] / sl : 0.0f) * aside));
                    calls.push_back({setPos, {kWarpPos, 1}});
                    calls.push_back({gravity, {actor, 1, 1}});
                }
                log("[world] test: " + t.substr(0, at) + (pick ? " (one of " + std::to_string(w->stars.size()) + ")" : " found none"));
            } else if (t.rfind("setnerve:", 0) == 0) {
                // "setnerve:<name>:<nerve hex>": the nearest living actor of that name set to that nerve
                // (a star bit crystal's Break, 807D44DC: what a player's touch does)
                const std::size_t c2 = t.find(':', 9);
                const std::string kind = t.substr(9, c2 - 9);
                const u32 nerve = c2 < at ? static_cast<u32>(std::stoul(t.substr(c2 + 1, at - c2 - 1), nullptr, 16)) : 0;
                static const u32 setNerve = mSyms.addressOf("setNerve__9LiveActorFPC5Nerve");
                u32 pick = 0;
                float best = 1e30f;
                for (const auto& [obj, tr] : w->actors) {
                    if (tr.name != kind || mMem->read8(obj + kActorDead)) continue;
                    float d = 0;
                    for (int i = 0; i < 3; i++) d += std::pow(std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4)) - std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4)), 2.0f);
                    if (d < best) best = d, pick = obj;
                }
                static const u32 noClip = mSyms.addressOf("invalidateClipping__2MRFP9LiveActor");  // (a far one is paused: its nerve wouldn't run)
                if (pick && nerve && setNerve && noClip) calls.push_back({noClip, {pick}}), calls.push_back({setNerve, {pick, nerve}});
                log("[world] test: " + t.substr(0, at) + (pick ? "" : " found none"));
            } else if (t.rfind("onto:", 0) == 0 && setPos && gravity) {
                // "onto:<name>": this player put on the nearest living actor of that name (a coin: the
                // game's own pickup runs, as when walking into it)
                const std::string kind = t.substr(5, at - 5);
                u32 pick = 0;
                float best = 1e30f;
                for (const auto& [obj, tr] : w->actors) {
                    if (tr.name != kind || mMem->read8(obj + kActorDead)) continue;
                    float d = 0;
                    for (int i = 0; i < 3; i++) d += std::pow(std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4)) - std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4)), 2.0f);
                    if (d < best) best = d, pick = obj;
                }
                if (pick) {
                    for (int i = 0; i < 3; i++) mMem->write32(kWarpPos + i * 4, mMem->read32(pick + kActorPos + i * 4));
                    calls.push_back({setPos, {kWarpPos, 1}});
                    calls.push_back({gravity, {actor, 1, 1}});
                }
                log("[world] test: " + t.substr(0, at) + (pick ? "" : " found none"));
            } else if (t.rfind("gotoboss", 0) == 0 && tb && setPos && gravity) {
                // this player to 400 (or "gotoboss:<height>") above the boss, against its gravity (+0x44);
                // "gotoboss:<height>:<ahead>:<offset>": that far in front of it too, its front turned
                // by its quaternion at that offset (x, y, z, w; Squizzard's +0xCC)
                float up = 400.0f, ahead = 0.0f, front[3] = {0, 0, 0};
                unsigned quat = 0;
                if (t.size() > 9 && t[8] == ':' && at > 9) {
                    const std::string a = t.substr(9, at - 9);
                    std::sscanf(a.c_str(), "%f:%f:%x", &up, &ahead, &quat);
                }
                if (ahead != 0.0f && quat && mMem->isMapped(tb + quat, 16)) {
                    const auto q = [&](u32 i) { return std::bit_cast<float>(mMem->read32(tb + quat + i * 4)); };
                    const float x = q(0), y = q(1), z = q(2), w4 = q(3);
                    front[0] = 2 * (x * z + w4 * y), front[1] = 2 * (y * z - w4 * x), front[2] = 1 - 2 * (x * x + y * y);
                }
                for (u32 i = 0; i < 3; i++)
                    mMem->write32(kWarpPos + i * 4, std::bit_cast<u32>(std::bit_cast<float>(mMem->read32(tb + kActorPos + i * 4)) - up * std::bit_cast<float>(mMem->read32(tb + 0x44 + i * 4)) +
                                                                       ahead * front[i]));
                calls.push_back({setPos, {kWarpPos, 1}});
                calls.push_back({gravity, {actor, 1, 1}});
            } else if ((t.rfind("bosshit:", 0) == 0 || t.rfind("bossparthit:", 0) == 0) && tb && receiveMsg) {
                // "bosshit:<message>:<sensor>[:behind][<from]": this player hits the boss there;
                // "<from": from the first sensor of what that path leads to (its own coconut, its
                // Bullet Bill), not this player's. "bossparthit:<part>:<message>:<sensor>": its
                // hitparts= <part> hit (its actors= after them)
                const bool part = t[4] == 'p';
                std::size_t from = part ? 12 : 8;
                u32 target = tb;
                if (part) {
                    const std::size_t c0 = t.find(':', from);
                    const std::size_t pi = static_cast<std::size_t>(std::stoul(t.substr(from, c0 - from)));
                    target = pi < tcfg->hitparts.size() ? bossObj(*mMem, tb, tcfg->hitparts[pi]) : pi - tcfg->hitparts.size() < tcfg->actors.size() ? bossObj(*mMem, tb, tcfg->actors[pi - tcfg->hitparts.size()]) : 0;
                    from = c0 + 1;
                }
                const std::size_t colon = t.find(':', from);
                const u32 msg = static_cast<u32>(std::stoul(t.substr(from, colon - from), nullptr, 0));
                std::string sensor = colon < at ? t.substr(colon + 1, at - colon - 1) : std::string();
                u32 by = sensorOf(actor, "");
                if (const std::size_t lt = sensor.find('<'); lt != std::string::npos) {
                    BossPath via;
                    std::string v = sensor.substr(lt + 1), fromSensor;  // ("<path#Sensor": that sensor of it)
                    if (const std::size_t hash = v.find('#'); hash != std::string::npos) fromSensor = v.substr(hash + 1), v.resize(hash);
                    for (std::size_t i = 0; i < v.size();) {
                        const std::size_t j = std::min(v.find('>', i), v.size());
                        if (j > i) via.push_back(static_cast<u32>(std::stoul(v.substr(i, j - i), nullptr, 16)));
                        i = j + 1;
                    }
                    const u32 o = bossObj(*mMem, tb, via);
                    by = o ? sensorOf(o, fromSensor) : 0;
                    sensor.resize(lt);
                }
                if (sensor.size() > 7 && sensor.compare(sensor.size() - 7, 7, ":behind") == 0) sensor.resize(sensor.size() - 7), w->testBehind = true;
                const u32 to = target ? sensorOf(target, sensor) : 0;
                // (not on a dead boss: the game never sends a message to an actor whose sensors are off.
                // The boss only: hitparts= can be wrappers, not actors, with no such flag (Boomsday's)
                const bool dead = !part && mMem->isMapped(target + kActorDead, 1) && mMem->read8(target + kActorDead);
                if (to && by && !dead) calls.push_back({receiveMsg, {target, msg, by, to}});
                else log("[world] test: " + t.substr(0, at) + " skipped (" + (!target ? "no target" : dead ? "target dead" : !to ? "no sensor " + sensor : "no sensor of ours") + ")");
            } else if (std::sscanf(t.c_str(), "hs:claim:%d", &a) == 1) {
                // "hs:claim:<id>": this player claims a Hide and Seek catch with that player (coop_party.cpp)
                coopPartyClaim(a);
            } else if (std::sscanf(t.c_str(), "return:%d", &a) == 1) {
                // "return:<n>": the Tab list's Return (0 the start, n the n-th checkpoint)
                coopReturnTo = a;
            } else if (std::sscanf(t.c_str(), "spectate:%d", &a) == 1) {
                coopSpectate = a;  // -1 stops
            } else if (std::sscanf(t.c_str(), "dropon:%d", &a) == 1) {
                // this player dropped onto that player's head (280 above them: the head bounce)
                w->warpTo = a, w->warpWait = 600, w->warpHeight = 280.0f;
            } else if (t.rfind("revive:", 0) == 0) {
                // the nearest dead actor of that name back (its own appear: a respawn)
                const std::string kind = t.substr(7, at - 7);
                for (const auto& [obj, tr] : w->actors) {
                    const u32 vt = mMem->read32(obj);
                    if (tr.name != kind || !mMem->read8(obj + kActorDead) || !mMem->isMapped(vt + kVtAppear, 4)) continue;
                    calls.push_back({mMem->read32(vt + kVtAppear), {obj}});
                    break;
                }
            } else if (t.rfind("count", 0) == 0) {
                static const u32 coinNum = mSyms.addressOf("getCoinNum__2MRFv"), purpleNum = mSyms.addressOf("getPurpleCoinNum__2MRFv"), bitsNum = mSyms.addressOf("getStarPieceNum__2MRFv");
                if (coinNum && purpleNum && bitsNum) calls.push_back({coinNum}), calls.push_back({purpleNum}), calls.push_back({bitsNum});
            } else if (std::sscanf(t.c_str(), "starbits:%d", &a) == 1) {
                // "starbits:<n>": n star bits for this player, as picking them up gives them (MR::addStarPiece)
                static const u32 addBits = mSyms.addressOf("addStarPiece__2MRFi");
                if (addBits) calls.push_back({addBits, {static_cast<u32>(a)}});
            } else if (std::sscanf(t.c_str(), "purple:%d", &a) == 1 && incPurple) {
                for (int i = 0; i < a && i < 100; i++) calls.push_back({incPurple});
            } else if (t.rfind("kill:", 0) == 0 || t.rfind("get:", 0) == 0 || t.rfind("rescue", 0) == 0) {
                // the nearest living actor of that name defeated (its own kill), taken as the
                // game would (get: a coin's noticeGetCoin and kill, a chip's requestGet), or the
                // nearest Silver Star rescued
                const bool get = t[0] == 'g', rescue = t[0] == 'r';
                const std::string kind = rescue ? std::string("SilverStar") : t.substr(get ? 4 : 5, at - (get ? 4 : 5));
                float best = 1e30f;
                u32 pick = 0;
                for (const auto& [obj, tr] : w->actors) {
                    if (tr.name != kind || mMem->read8(obj + kActorDead) || (rescue && w->rescued.count(tr.id))) continue;
                    float d = 0;
                    for (int i = 0; i < 3; i++) {
                        const float v = std::bit_cast<float>(mMem->read32(obj + kActorPos + i * 4)) - std::bit_cast<float>(mMem->read32(actor + kActorPos + i * 4));
                        d += v * v;
                    }
                    if (d < best) best = d, pick = obj;
                }
                const u32 vt = pick ? mMem->read32(pick) : 0;
                if (pick && rescue) {
                    calls.push_back({strayGlad, {pick}});
                } else if (pick && get && w->actors[pick].kind == kKindChip) {
                    calls.push_back({chipGet, {pick, 0, 0}});
                } else if (pick && mMem->isMapped(vt + kVtKill, 4)) {
                    if (get && coinGet) calls.push_back({coinGet, {pick}});
                    calls.push_back({mMem->read32(vt + kVtKill), {pick}});
                }
                if (pick) {
                    char m[96];
                    std::snprintf(m, sizeof m, "[world] test: %s %08X, %.0f away", kind.c_str(), w->actors[pick].id, std::sqrt(best));
                    log(m);
                }
            }
            } catch (const std::exception&) {
                log("[world] test not understood: " + t);
            }
            if (!retry) {
                log("[world] test: " + t.substr(0, at));
                w->testBehind = false;
                w->tests.pop_front();
            }
        }
    }
    return applying;
}

}  // namespace g2c
