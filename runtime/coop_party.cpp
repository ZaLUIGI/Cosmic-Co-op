// Online co-op: Hide and Seek, a party mode instead of plain co-op (HIDE_AND_SEEK_PLAN.md, phase 1).
// The host runs a round on one stage and tells everyone its whole state (kMsgParty: on every change and
// every 5 s, so a late packet or a late joiner catches up); a player asks the host for what only it
// decides (kMsgPartyReq: "loaded", a catch claim) and the host tells everyone a catch (kMsgPartyEvent).
// They travel on the Session channel, not as world events: those are only for players in the same stage.
//   Lobby -> Loading (everyone goes to the stage, the host waits for each "loaded" or 30 s) -> Hide
//   (seekers frozen, MR::offPlayerControl every frame, and blinded: the frontend's overlay) -> Seek
//   (control back) -> Round over (all hiders caught: seekers win; time out: hiders win) -> Lobby.
// A caught hider becomes a seeker. Either side finds a catch (a seeker's middle within kCatchReach of
// a hider's, from the newest states, as a bubble's pop is found) and claims it; the host checks it.
// While a party is on, a death is the game's own (no co-op bubble: coop_bubble.cpp asks coopPartyOn) and takes
// no life; a hider who dies in Seek is out: a seeker from then on (in Hide they just start again).
// The round's end looks like a race's end (the Fluzzard races): its Goal and sparkle for the winning side, its
// lose for the other, with the race's jingles; the words in the race's font are the frontend's (party_result.cpp).
#include "coop_net.hpp"
#include "machine.hpp"

#include <algorithm>
#include <bit>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

namespace g2c {

namespace {

enum Phase : u8 { kOff = 0, kLobby, kLoading, kHide, kSeek, kEnd };
enum Role : u8 { kNone = 0, kHider, kSeeker };
enum Req : u8 { kReqLoaded = 1, kReqCatch = 2, kReqOut = 3 };  // kMsgPartyReq: loaded (round), catch (hider, seeker), died (round)
enum Ev : u8 { kEvCaught = 1, kEvOut = 2 };                     // kMsgPartyEvent: caught (hider, seeker), out (a hider who died in Seek)

constexpr float kCatchReach = 190.0f;   // a seeker's middle this close to a hider's catches them (the bubble's kPopReach)
constexpr float kCatchSlack = 300.0f;   // the host's allowance for the lag between two players' positions
constexpr u64 kGraceMs = 2000, kEndMs = 8000, kSendMs = 5000;
// Tab list > Return: a hider's returns a round, a seeker's wait between them, and how close a seeker may be to a hider's
constexpr int kReturnsPerRound = 3;
constexpr u64 kSeekerReturnWaitMs = 5000;
constexpr float kReturnSeekerReach = 600.0f;
constexpr u32 kActorPos = 0x14, kActorGravity = 0x44;               // LiveActor: position, gravity (down)
constexpr u32 kMarioLife = 0x6B0, kMarioDeathCount = 0x6B4, kMarioRush = 0xE24;  // MarioActor: health, frames to a death under way, carried (MR::isPlayerInRush)
constexpr u32 kMarioMario = 0x584, kMarioStatus = 0x0C, kStatusOnGround = 0x40000000;  // MarioActor: its Mario; Mario's status bits (MarioAccess::isOnGround)
constexpr u32 kDemoActive = 0x12;                                   // DemoDirector: a cutscene is running (MR::isDemoActive)
constexpr const char* kPartyGalaxy = "TropicalResortGalaxy";  // Starshine Beach, mission 1 (no boss, no hungry Luma)
constexpr s32 kPartyScenario = 1;
// The stages a round can be on (HIDE_AND_SEEK_PLAN.md's tier A: open, mission 1, nothing forced to scroll),
// unlocked or not: the host picks one or Random (never the same twice in a row). Not Spin-Dig: Digga-Leg
// starts when a player comes into its view (no switch to hold off), so a hider there would start its fight
struct PartyMap {
    const char* galaxy;
    s32 scenario;
    const char* name;
};
constexpr PartyMap kPartyMaps[] = {
    {"TropicalResortGalaxy", 1, "Starshine Beach"}, {"YosshiHomeGalaxy", 1, "Yoshi Star"},       {"IslandFleetGalaxy", 1, "Sky Station"},
    {"MokumokuValleyGalaxy", 1, "Fluffy Bluff"},    {"HomeCenterGalaxy", 1, "Puzzle Plank"},
    {"GoroRockGalaxy", 1, "Boulder Bowl"},          {"StarCreekGalaxy", 1, "Cosmic Cove"},       {"BigTree2Galaxy", 1, "Tall Trunk"},
    {"CloudGardenGalaxy", 1, "Cloudy Court"},       {"WhiteSnowGalaxy", 1, "Freezy Flake"},      {"BigGalaxy", 1, "Supermassive"},
    {"WanwanFactoryGalaxy", 1, "Chompworks"},       {"HoneyBeeVillageGalaxy", 1, "Honeyhop"},    {"KachikochiLavaGalaxy", 1, "Shiverburn"},
    {"LongForCastleGalaxy", 1, "Throwback"},
};
constexpr int kPartyMapCount = static_cast<int>(sizeof kPartyMaps / sizeof kPartyMaps[0]);
int partyMapOf(const std::string& galaxy) {  // its index in kPartyMaps (-1: not a party stage)
    for (int i = 0; i < kPartyMapCount; i++)
        if (galaxy == kPartyMaps[i].galaxy) return i;
    return -1;
}

u64 nowMs() { return static_cast<u64>(std::chrono::steady_clock::now().time_since_epoch() / std::chrono::milliseconds(1)); }

struct V3 {
    float x = 0, y = 0, z = 0;
};
float dist(V3 a, V3 b) { return std::sqrt((a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y) + (a.z - b.z) * (a.z - b.z)); }

struct W {
    std::vector<u8> b;
    void u8_(u8 v) { b.push_back(v); }
    void u16_(u16 v) { u8_(static_cast<u8>(v)), u8_(static_cast<u8>(v >> 8)); }
    void u32_(u32 v) { u16_(static_cast<u16>(v)), u16_(static_cast<u16>(v >> 16)); }
    void str(const std::string& s) {
        u8_(static_cast<u8>(std::min<std::size_t>(s.size(), kCoopGalaxyLen - 1)));
        for (std::size_t i = 0; i < s.size() && i < kCoopGalaxyLen - 1; i++) u8_(static_cast<u8>(s[i]));
    }
};
struct R {
    const std::vector<u8>& b;
    std::size_t at = 0;
    bool ok = true;
    u8 u8_() {
        if (at >= b.size()) return ok = false, 0;
        return b[at++];
    }
    u16 u16_() {
        const u16 lo = u8_();
        return static_cast<u16>(lo | u8_() << 8);
    }
    u32 u32_() {
        const u32 lo = u16_();
        return lo | static_cast<u32>(u16_()) << 16;
    }
    std::string str() {
        std::string s;
        for (u8 n = u8_(); n > 0 && ok; n--) s += static_cast<char>(u8_());
        return s;
    }
};

}  // namespace

struct CoopPartyState {
    u8 phase = kOff, round = 0, winner = 0;
    std::string galaxy = kPartyGalaxy;
    s32 scenario = kPartyScenario;
    u64 endMs = 0;  // the phase ends (this machine's clock)
    std::array<u8, kCoopMaxPlayers> role{};
    std::array<u16, kCoopMaxPlayers> score{};        // the party's points (until the host switches back to Co-op)
    std::array<u8, kCoopMaxPlayers> gain{}, catches{};  // this round's points and catches
    std::array<u16, kCoopMaxPlayers> freeSecs{};     // this round: a hider's seconds free in Seek (0xFFFF: never caught)
    // the host's
    int map = 0;           // its pick: 0 Random, i + 1 kPartyMaps[i]
    int lastMap = -1;      // (Random: not the same twice in a row)
    bool enabled = false;  // the host chose a party (the Host page, the player list, or G2C_PARTY)
    bool seeded = false;   // (the Host page's choice taken once per session)
    std::vector<std::pair<int, double>> switches;  // G2C_PARTY_SWITCH="1@<s>;0@<s>" (testing): the mode switches the player list makes, at those seconds
    u32 loaded = 0;        // bit i: player i reported (round's Loading)
    u64 seekStart = 0, lastSend = 0, loadStart = 0;
    std::array<u64, kCoopMaxPlayers> caughtAt{};
    std::array<u64, kCoopMaxPlayers> claimAt{};  // (a player's claims, once a second at most)
    u32 lastSeekers = 0;                         // bit i: seeker last round (not twice in a row)
    int hideSecs = 45, seekSecs = 300, loadSecs = 30;  // (loadSecs: G2C_PARTY load=<s>, for a slow PC running two copies)
    int forceSeeker = -1;                        // the next round's seeker: the host's pick in the player list (or G2C_PARTY seeker=<id>)
    int nextRule = 0;                            // who seeks after round 1: 0 at random, 1 the first hider caught, 2 the last hider found
    double autoStart = -1;                       // G2C_PARTY start=<s>: the first round starts by itself then (-1: never)
    int autoRounds = 1;                          // G2C_PARTY rounds=<n>: that many rounds start by themselves (the next from the lobby)
    bool dirty = false;
    struct Claim {
        u8 hider, seeker;
    };
    std::vector<Claim> claims;
    // every player's
    u8 travelRound = 0;  // the round this machine went to the stage for
    u32 sceneGen = 0, travelGen = 0;
    u64 sceneVi = 0, travelVi = 0;
    std::string homeGalaxy;  // where this player was when the round took them to its stage: back there after it
    s32 homeScenario = 0;    // (the round's stage may not be unlocked on their save: its stars must not be theirs)
    bool loadedSent = false, frozen = false;
    bool watching = false;  // this player joined mid-round: it watches the others until the next round
    int watchLast = -1;     // ... the player it watched last (Tab: the next one)
    u64 claimSent[kCoopMaxPlayers] = {};
    V3 myCentre;          // this player's middle, as the frame chain last saw it (the host's claim checks)
    u64 myCentreMs = 0;   // ... when (0: never)
    std::string myGalaxy; // ... and its stage
    s32 myScenario = 0;
    // this player's own places to return to this round: where the first Hide frame found them, and each flag touched
    struct Spot {
        V3 pos, up;
        s32 flagId = 0, flagZone = 0;
    };
    u8 spotsRound = 0;
    bool haveStart = false;
    Spot start;
    std::vector<Spot> flags;
    int returnsLeft = kReturnsPerRound;
    u64 returnReadyMs = 0;  // a seeker's next return (this machine's clock)
    u8 lastPhase = kOff;
    u8 jingleRound = 0;    // the round whose end played its jingle here
    bool jingleOn = false; // ... and the stage's music is still to come back
    u8 tickPhase = kOff;   // the comet timer's sounds: the phase and seconds last heard
    int tickLeft = 0;
    std::vector<u8> outs;  // the host's: hiders who died in Seek, to be made seekers
    u32 diedGen = ~0u;     // the scene this player last died in (the death hooks see one death more than once)
    // the race's layout (RaceLayout) made with this scene, and the round whose end it played
    GuestChain raceChain;
    u32 raceLayout = 0, raceGen = ~0u;
    u8 raceShown = 0;
    bool raceKilled = false;
};

namespace {
u32 presentMask(const CoopNet& net) {
    u32 m = 1u << net.localId();
    for (const CoopRemote& r : const_cast<CoopNet&>(net).remotes())
        if (r.info.present && r.info.id < kCoopMaxPlayers) m |= 1u << r.info.id;
    return m;
}
const char* phaseName(u8 p) {
    static const char* n[] = {"off", "lobby", "loading", "hide", "seek", "round over"};
    return n[p % 6];
}
// The race layout's names, as RaceLayout uses them (strings in the game's data: RaceLayout.cpp's)
constexpr u32 kRaceName = 0x806F6A80, kRaceGoal = 0x806F6A88, kRaceScoreTime = 0x806F6AA0, kRaceGoalEffect = 0x806F6AD0;  // "Race", "Goal", "ScoreTime", "RaceGoal"
// (the string the game has at `at` is `want`: this game's data)
bool gameString(WiiMemory& m, u32 at, const char* want) {
    for (u32 i = 0;; i++) {
        if (!m.isMapped(at + i, 1) || m.read8(at + i) != static_cast<u8>(want[i])) return false;
        if (!want[i]) return true;
    }
}
// this player is on the round's winning side (the seekers who never hid, or the hiders still free); one
// only watching counts as a winner (it sees the winners' end)
bool sideWon(const CoopPartyState& s, u8 me) {
    const u8 mine = me < kCoopMaxPlayers ? s.role[me] : kNone;
    return mine == kNone || (s.winner == 1 ? mine == kSeeker && s.freeSecs[me] == 0 : mine == kHider);
}
}  // namespace

void Machine::installCoopParty() {
    mCoopParty = std::make_shared<CoopPartyState>();
    auto s = mCoopParty;
    std::srand(static_cast<unsigned>(nowMs()));
    // G2C_PARTY="hideseek:<galaxy>:<scenario>;hide=<s>;seek=<s>;seeker=<id>;start=<s>;load=<s>" (testing): the host
    // starts a party by itself, its first round at `start` seconds (default 15) once a player is here
    if (const char* e = std::getenv("G2C_PARTY")) {
        std::string v = e;
        char g[48] = {};
        int n = kPartyScenario;
        if (std::sscanf(v.c_str(), "hideseek:%47[^:;]:%d", g, &n) >= 1) {
            s->enabled = v.find(";off") == std::string::npos, s->galaxy = g, s->scenario = n, s->autoStart = 15;
            s->map = partyMapOf(g) + 1;  // ("random", or any other name: Random)
            for (std::size_t i = v.find(';'); i != std::string::npos && i < v.size(); i = v.find(';', i + 1)) {
                const std::string kv = v.substr(i + 1, v.find(';', i + 1) - i - 1);
                const int x = std::atoi(kv.c_str() + std::min(kv.size(), kv.find('=') + 1));
                if (kv.rfind("hide=", 0) == 0) s->hideSecs = x;
                else if (kv.rfind("seek=", 0) == 0) s->seekSecs = x;
                else if (kv.rfind("seeker=", 0) == 0) s->forceSeeker = x;
                else if (kv.rfind("start=", 0) == 0) s->autoStart = x;
                else if (kv.rfind("load=", 0) == 0) s->loadSecs = x;
                else if (kv.rfind("rounds=", 0) == 0) s->autoRounds = x;
                else if (kv.rfind("next=", 0) == 0) s->nextRule = std::clamp(x, 0, 2);
            }
        }
    }
    if (const char* e = std::getenv("G2C_PARTY_SWITCH")) {
        for (std::string v = e; !v.empty();) {
            int m = 0;
            double at = 0;
            if (std::sscanf(v.c_str(), "%d@%lf", &m, &at) == 2) s->switches.push_back({m, at});
            v = v.find(';') == std::string::npos ? std::string() : v.substr(v.find(';') + 1);
        }
    }
    // in a round nobody talks (it would stop the player mid-hunt): TalkDirector's own "no talking now" (as in
    // first person or with the Star Pointer's blue star) says so for every talk, near, forced or a short balloon
    hook("isInvalidTalk__12TalkDirectorCFv", [this, s](CpuContext& c) {
        if (!coopPartySkipping() && s->phase != kEnd) return false;  // (nor over the round's end)
        c.gpr[3] = 1, c.pc = c.lr;
        return true;
    });
    // ... and the whole map is open: every Launch Star and Sling Star there from the start and awake, whatever
    // would bring it (an appear switch, a Luma's talk, a demo, a group of star chips). A Launch Star skips its
    // initAppearState for makeActorAppeared (LiveActor vtable +0x30), back to its init; a Sling Star's switch
    // helper the same, back after it in SpinDriver::init; neither waits for an awake switch.
    constexpr u32 kSlingSync = 0x8030BBCC, kSlingAfter = 0x8030BBE4;  // init__10SpinDriver: useStageSwitchSyncAppear's return, past it
    constexpr u32 kSlingAwake = 0x8030BBF0, kLaunchAwake = 0x8031E388;  // ... and useStageSwitchAwake's returns (SpinDriver, SuperSpinDriver)
    // (G2C_PARTY_CLOSED=1, testing: the map as the game has it)
    static const bool closed = std::getenv("G2C_PARTY_CLOSED") != nullptr;
    auto appearNow = [this](CpuContext& c, u32 back) {
        const u32 a = c.gpr[3], vt = mMem->isMapped(a, 4) ? mMem->read32(a) : 0;
        if (closed || !vt || !mMem->isMapped(vt + 0x30, 4) || !mMem->isMapped(a + 0x14, 12)) return false;
        char at[64];
        std::snprintf(at, sizeof at, "%.0f %.0f %.0f", mMem->read_f32(a + 0x14), mMem->read_f32(a + 0x18), mMem->read_f32(a + 0x1C));
        log(std::string("[party] ") + (back == kSlingAfter ? "Sling" : "Launch") + " Star at " + at + " out from the start");
        c.lr = back, c.pc = mMem->read32(vt + 0x30);
        return true;
    };
    hook("initAppearState__15SuperSpinDriverFRC12JMapInfoIter", [this, appearNow](CpuContext& c) { return coopPartySkipping() && appearNow(c, c.lr); });
    hook("useStageSwitchSyncAppear__2MRFP9LiveActorRC12JMapInfoIter", [this, appearNow](CpuContext& c) {
        return c.lr == kSlingSync && coopPartySkipping() && appearNow(c, kSlingAfter);
    });
    hook("useStageSwitchAwake__2MRFP9LiveActorRC12JMapInfoIter", [this](CpuContext& c) {
        if ((c.lr != kSlingAwake && c.lr != kLaunchAwake) || closed || !coopPartySkipping()) return false;
        c.gpr[3] = 0, c.pc = c.lr;
        return true;
    });
    // in a round no one takes a Power Star (it would end the stage for everyone): its touch (AutoRushBegin, 0x93) refused
    hook("receiveOtherMsg__9PowerStarFUlP9HitSensorP9HitSensor", [this](CpuContext& c) {
        if (c.gpr[4] != 0x93 || !coopPartyRound()) return false;
        c.gpr[3] = 0, c.pc = c.lr;
        return true;
    });
    // A party takes no lives: a death starts the stage again (or the player is out, coopPartyDied), with no
    // game over coming. MR::decPlayerLeft is a miss's (GameScene's), GameDataFunction::addPlayerLeft any change
    for (const char* fn : {"decPlayerLeft__2MRFv", "addPlayerLeft__16GameDataFunctionFi"})
        hook(fn, [this, fn](CpuContext& c) {
            if (!coopPartyOn() || (fn[0] == 'a' && static_cast<s32>(c.gpr[3]) >= 0)) return false;
            log("[party] no life lost");
            c.pc = c.lr;
            return true;
        });
    // The race's layout (LayoutData/Race.arc) for the round's end, made with each of a round's scenes (and its end's) as a
    // race makes its own (RaceManager::init: new RaceLayout, then its init) and where the game makes its own
    // scene pieces (GameScene::init's initSequences: new, then initWithoutIter), so its archive and lists are
    // a stage load's. Its text is left blank: the race font has only the letters its words need (no K)
    {
        const u32 seqs = mSyms.addressOf("initSequences__9GameSceneFv"), alloc = mSyms.addressOf("__nw__FUl");
        const u32 ctor = mSyms.addressOf("__ct__10RaceLayoutFPCc"), init = mSyms.addressOf("initWithoutIter__7NameObjFv");
        if (seqs && alloc && ctor && init)
            hook("initSequences__9GameSceneFv", [this, s, seqs, alloc, ctor, init](CpuContext& c) {
                GuestChain& ch = s->raceChain;
                if (!ch.running) {
                    if (!coopNet->active() || s->phase < kLoading || s->phase > kEnd || !gameString(*mMem, kRaceName, "Race")) return false;
                    s->raceLayout = 0, s->raceGen = ~0u, s->raceShown = 0, s->raceKilled = false;
                    ch.start({{alloc, {0x2C}}, {ctor, {GuestChain::chainResult(0), kRaceName}}, {init, {GuestChain::chainResult(0)}}});
                } else if (ch.next == 1 && c.gpr[3] == 0) {
                    ch.calls.resize(1);  // (no room: no layout, as the race would have none)
                }
                if (ch.step(c, seqs)) return true;
                if (ch.calls.size() == 3 && ch.results.size() == 3 && ch.results[0]) {
                    s->raceLayout = ch.results[0], s->raceGen = s->sceneGen;
                    char b[64];
                    std::snprintf(b, sizeof b, "[party] the race's layout made: %08X", static_cast<unsigned>(s->raceLayout));
                    log(b);
                }
                return false;
            });
    }
    // a new scene: its control state is the game's again (a frozen seeker is not frozen in it)
    hook("__ct__9GameSceneFv", [this, s](CpuContext&) {
        s->sceneGen++, s->sceneVi = mMmio.viFrames(), s->frozen = false;
        return false;
    });
}

int Machine::coopPartyMapCount() { return kPartyMapCount; }
const char* Machine::coopPartyMapName(int i) { return i >= 0 && i < kPartyMapCount ? kPartyMaps[i].name : "Random"; }

bool Machine::coopPartyUnfreeze() {
    if (!mCoopParty || !mCoopParty->frozen) return false;
    mCoopParty->frozen = false;
    return true;
}

bool Machine::coopPartyRound() const { return mCoopParty && (mCoopParty->phase == kHide || mCoopParty->phase == kSeek); }
bool Machine::coopPartyWatching() const { return mCoopParty && mCoopParty->watching; }
bool Machine::coopPartySkipping() const { return mCoopParty && mCoopParty->phase >= kLoading && mCoopParty->phase <= kSeek; }
bool Machine::coopPartyOn() const { return mCoopParty && mCoopParty->phase != kOff; }

// This player died (once a scene: the death hooks see one death more than once). In Hide nothing comes of it
// (the stage again, still a hider); in Seek a hider is out: a seeker now, as if caught (the host's say)
void Machine::coopPartyDied() {
    if (!mCoopParty || !coopNet->active()) return;
    CoopPartyState& s = *mCoopParty;
    const u8 me = coopNet->localId();
    if (s.diedGen == s.sceneGen || me >= kCoopMaxPlayers) return;
    s.diedGen = s.sceneGen;
    const bool out = s.phase == kSeek && s.role[me] == kHider;
    log(std::string("[party] died in ") + phaseName(s.phase) + (out ? ": out, a seeker now" : ": no change"));
    if (!out) return;
    if (coopNet->hosting()) s.outs.push_back(me);
    else coopNet->sendParty(CoopNet::kMsgPartyReq, {kReqOut, s.round});
}

int Machine::coopPartyRole(int id) const {
    return mCoopParty && coopPartyRound() && id >= 0 && id < kCoopMaxPlayers ? mCoopParty->role[id] : 0;
}

// A seeker neither warps to nor watches a hider (their place would give them away)
bool Machine::coopPartyBlocks(int target) const { return coopPartyRole(coopNet->localId()) == kSeeker && coopPartyRole(target) == kHider; }

bool Machine::coopPartyBlocksWarp(int target) const {
    return coopPartyBlocks(target) || (coopPartyRole(coopNet->localId()) == kHider && coopPartyRole(target) == kSeeker);
}

bool Machine::coopPlayerStanding(u32 actor) const {
    const u32 mario = mMem->isMapped(actor + kMarioMario, 4) ? mMem->read32(actor + kMarioMario) : 0;
    return mario && mMem->isMapped(mario + kMarioStatus, 4) && (mMem->read32(mario + kMarioStatus) & kStatusOnGround) && !mMem->read8(actor + kMarioRush);
}

namespace {
CoopPartyState::Spot spotOf(WiiMemory& mem, u32 actor) {
    CoopPartyState::Spot s;
    s.pos = {mem.read_f32(actor + kActorPos), mem.read_f32(actor + kActorPos + 4), mem.read_f32(actor + kActorPos + 8)};
    const V3 down = {mem.read_f32(actor + kActorGravity), mem.read_f32(actor + kActorGravity + 4), mem.read_f32(actor + kActorGravity + 8)};
    const float len = std::sqrt(down.x * down.x + down.y * down.y + down.z * down.z);
    s.up = len > 1e-3f ? V3{-down.x / len, -down.y / len, -down.z / len} : V3{0, 1, 0};
    return s;
}
}  // namespace

// A checkpoint flag this player touched in a round: a place to return to
void Machine::coopPartyFlag(u32 actor, s32 id, s32 zone) {
    if (!mCoopParty || !coopPartyRound() || mCoopParty->watching || !mMem->isMapped(actor + kActorGravity, 12)) return;
    CoopPartyState& s = *mCoopParty;
    for (const CoopPartyState::Spot& f : s.flags)
        if (f.flagId == id && f.flagZone == zone) return;
    s.flags.push_back(spotOf(*mMem, actor));
    s.flags.back().flagId = id, s.flags.back().flagZone = zone;
    log("[party] checkpoint " + std::to_string(s.flags.size()) + " kept");
}

// Tab list > Return (0: the start, n: the n-th checkpoint): this player's own place, where they land (pos, up),
// or false with the reason told to them alone
bool Machine::coopPartyReturn(int which, u32 actor, float pos[3], float up[3]) {
    if (!mCoopParty || !coopPartyRound() || mCoopParty->watching) return false;
    CoopPartyState& s = *mCoopParty;
    const u8 me = coopNet->localId();
    const u64 now = nowMs();
    auto refuse = [&](const std::string& why) {
        coopNotice(why);
        log("[party] return refused: " + why);
        return false;
    };
    const bool seeker = s.role[me] == kSeeker;
    if (seeker && s.phase != kSeek) return refuse("Seekers can return once Seek begins");
    if (seeker && now < s.returnReadyMs) return refuse("Return again in " + std::to_string((s.returnReadyMs - now + 999) / 1000) + " s");
    if (!seeker && s.returnsLeft <= 0) return refuse("No returns left this round");
    const bool dead = mMem->read32(actor + kMarioLife) == 0 || mMem->read32(actor + kMarioDeathCount) != 0;
    const bool cutscene = mDemoDirector && mMmio.viFrames() <= mDemoDirVi + 2 && mMem->read8(mDemoDirector + kDemoActive) != 0;
    if (dead || cutscene || mMem->read8(actor + kMarioRush)) return refuse("Can't return right now");
    if (which < 0 || (which == 0 ? !s.haveStart : which > static_cast<int>(s.flags.size()))) return refuse("That place isn't known yet");
    const CoopPartyState::Spot& to = which == 0 ? s.start : s.flags[static_cast<std::size_t>(which - 1)];
    if (!seeker) {
        const V3 here = spotOf(*mMem, actor).pos;
        for (int i = 0; i < kCoopMaxPlayers; i++) {
            const CoopRemote& r = coopNet->remotes()[i];
            if (i == me || s.role[i] != kSeeker || !r.info.present || r.states.empty() || r.info.galaxy != s.galaxy) continue;
            const PlayerState& p = r.states.back();
            if (dist(here, {p.pos[0], p.pos[1], p.pos[2]}) < kReturnSeekerReach) return refuse("A seeker is too close to return");
        }
        s.returnsLeft--;
    } else {
        s.returnReadyMs = now + kSeekerReturnWaitMs;
    }
    log(which == 0 ? "[party] return to start" : "[party] return to checkpoint " + std::to_string(which));
    pos[0] = to.pos.x, pos[1] = to.pos.y, pos[2] = to.pos.z;
    up[0] = to.up.x, up[1] = to.up.y, up[2] = to.up.z;
    return true;
}

void Machine::coopPartyClaim(int other) {
    if (!mCoopParty || other < 0 || other >= kCoopMaxPlayers) return;
    CoopPartyState& s = *mCoopParty;
    const u8 me = coopNet->localId();
    const CoopPartyState::Claim c = s.role[me] == kSeeker ? CoopPartyState::Claim{static_cast<u8>(other), me} : CoopPartyState::Claim{me, static_cast<u8>(other)};
    if (coopNet->hosting()) {
        s.claims.push_back(c);
    } else {
        coopNet->sendParty(CoopNet::kMsgPartyReq, {kReqCatch, c.hider, c.seeker});
    }
    log("[party] claim: " + std::to_string(c.seeker) + " caught " + std::to_string(c.hider));
}

void Machine::coopPartyTick() {
    if (!mCoopParty) return;
    CoopPartyState& s = *mCoopParty;
    const bool active = coopNet->active();
    const bool hosting = active && coopNet->hosting();
    const u64 now = nowMs();
    const u8 me = coopNet->localId();
    auto nameOf = [&](int id) { return id == me ? coopNet->name() : id >= 0 && id < kCoopMaxPlayers ? coopNet->remotes()[id].info.name : std::string("?"); };
    auto count = [&](u8 r) {
        int n = 0;
        for (u8 x : s.role) n += x == r;
        return n;
    };
    auto setPhase = [&](u8 p, u64 ms) {
        s.phase = p, s.endMs = now + ms, s.dirty = true;
        if (p == kLoading) s.loaded = 0, s.loadStart = now;
        if (p == kSeek) s.seekStart = now;
        if (p == kLobby) s.role.fill(kNone), s.claims.clear();
    };
    if (!active) {
        if (s.phase != kOff) log("[party] over (no session)");
        s.phase = kOff, s.role.fill(kNone), s.score.fill(0), s.round = 0, s.claims.clear(), s.seeded = s.enabled = false;
    }
    if (hosting && !s.seeded) {
        // the Host page's choice is the starting value (a G2C_PARTY has its own)
        s.seeded = true;
        if (!s.enabled && coopNet->rules().party)
            s.enabled = true, s.hideSecs = coopNet->rules().hideSecs, s.seekSecs = coopNet->rules().seekSecs, s.nextRule = std::min<int>(coopNet->rules().partyNext, 2);
    }
    if (hosting) {
        // the host's live choices (the player list, or G2C_PARTY_SWITCH): the mode and its times, any time between rounds
        for (; !s.switches.empty() && mMmio.viFrames() >= static_cast<u64>(s.switches.front().second * 60.0); s.switches.erase(s.switches.begin()))
            coopPartyWant = s.switches.front().first;
        if (const int h = coopPartyHideSet.exchange(0)) s.hideSecs = h;
        if (const int m = coopPartyMapSet.exchange(-1); m >= 0 && m <= kPartyMapCount) s.map = m;
        if (const int k = coopPartySeekSet.exchange(0)) s.seekSecs = k;
        if (const int r = coopPartyNextSet.exchange(-1); r >= 0 && r <= 2) s.nextRule = r;
        if (const int k = coopPartySeekerSet.exchange(-2); k >= -1 && k < kCoopMaxPlayers) s.forceSeeker = k;
        const int want = coopPartyWant.exchange(-1);
        if (want == 1 && !s.enabled) s.enabled = true, s.score.fill(0), s.round = 0, log("[party] on: Hide and Seek");
        if (want == 0 && s.enabled) {
            // back to plain co-op: roles, scores and the round gone, told to everyone; each copy undoes the rest from the phase
            s.enabled = false, s.phase = kOff, s.role.fill(kNone), s.claims.clear(), s.dirty = true;
            log("[party] off: back to co-op");
        }
    }
    if (hosting && s.enabled && s.phase == kOff) setPhase(kLobby, 0), s.score.fill(0), s.round = 0;
    if (s.phase <= kLobby) s.travelRound = 0, s.loadedSent = false;

    // messages
    std::vector<CoopNet::PartyMsg> msgs;
    if (active) coopNet->takeParty(msgs);
    for (const CoopNet::PartyMsg& m : msgs) {
        R r{m.payload};
        if (hosting && m.type == CoopNet::kMsgPartyReq) {
            const u8 kind = r.u8_();
            if (kind == kReqLoaded) {
                if (r.u8_() == s.round && r.ok) s.loaded |= 1u << m.from;
            } else if (kind == kReqCatch) {
                const u8 h = r.u8_(), k = r.u8_();
                // (a player claims for itself only: as the hider or as the seeker)
                if (r.ok && (m.from == h || m.from == k) && h < kCoopMaxPlayers && k < kCoopMaxPlayers && s.claims.size() < 64) s.claims.push_back({h, k});
            } else if (kind == kReqOut) {
                if (r.u8_() == s.round && r.ok && m.from < kCoopMaxPlayers && s.outs.size() < 64) s.outs.push_back(m.from);
            }
        } else if (!hosting && m.type == CoopNet::kMsgParty) {
            const u8 phase = r.u8_(), round = r.u8_(), winner = r.u8_();
            const std::string galaxy = r.str();
            const s32 scenario = static_cast<s32>(r.u32_());
            const u32 left = r.u32_();
            const u8 n = r.u8_();
            // (only the party's own stage and a mission number: no host sends a joiner anywhere else)
            if (!r.ok || phase > kEnd || partyMapOf(galaxy) < 0 || scenario < 1 || scenario > 7) continue;
            std::array<u8, kCoopMaxPlayers> role{}, gain{}, catches{};
            std::array<u16, kCoopMaxPlayers> score{}, freeSecs{};
            for (u8 i = 0; i < n && r.ok; i++) {
                const u8 id = r.u8_(), ro = r.u8_();
                const u16 sc = r.u16_();
                const u8 ga = r.u8_(), ca = r.u8_();
                const u16 fr = r.u16_();
                if (id < kCoopMaxPlayers) role[id] = ro, score[id] = sc, gain[id] = ga, catches[id] = ca, freeSecs[id] = fr;
            }
            if (!r.ok) continue;
            s.phase = phase, s.round = round, s.winner = winner, s.galaxy = galaxy, s.scenario = scenario, s.endMs = now + left;
            s.role = role, s.score = score, s.gain = gain, s.catches = catches, s.freeSecs = freeSecs;
            if (phase == kSeek && s.lastPhase != kSeek) s.seekStart = now;
        } else if (!hosting && m.type == CoopNet::kMsgPartyEvent) {
            const u8 ev = r.u8_();
            if (ev == kEvCaught) {
                const u8 h = r.u8_(), k = r.u8_();
                if (r.ok) {
                    coopNotice(nameOf(h) + " was caught by " + nameOf(k) + "!");
                    log("[party] caught " + nameOf(h) + " by " + nameOf(k));
                }
            } else if (ev == kEvOut) {
                const u8 h = r.u8_();
                if (r.ok) coopNotice(nameOf(h) + " is out: a seeker now!"), log("[party] out: " + nameOf(h));
            }
        }
    }

    const u32 here = presentMask(*coopNet);
    auto roles = [&] {  // bit i: player i has a role this round
        u32 m = 0;
        for (int i = 0; i < kCoopMaxPlayers; i++) m |= (s.role[i] != kNone ? 1u : 0u) << i;
        return m;
    };
    if (hosting && s.enabled) {
        // players who left (or never were): no role
        for (int i = 0; i < kCoopMaxPlayers; i++)
            if (!(here >> i & 1) && s.role[i]) s.role[i] = kNone, s.dirty = true;
        auto endRound = [&](u8 winner) {
            s.winner = winner;
            // a hider: 1 point for every 30 s free in Seek, and 5 more for never being caught
            for (int i = 0; i < kCoopMaxPlayers; i++) {
                const bool free = s.role[i] == kHider;
                if (!free && !s.caughtAt[i]) continue;
                const u64 secs = ((free ? now : s.caughtAt[i]) - s.seekStart) / 1000;
                const int pts = static_cast<int>(secs / 30) + (free ? 5 : 0);
                s.score[i] = static_cast<u16>(s.score[i] + pts), s.gain[i] = static_cast<u8>(std::min(255, s.gain[i] + pts));
                s.freeSecs[i] = free ? 0xFFFF : static_cast<u16>(std::min<u64>(secs + 1, 0xFFFE));  // (0: a seeker all round)
            }
            log(std::string("[party] round ") + std::to_string(s.round) + " over: " + (winner == 1 ? "seekers" : "hiders") + " win");
            setPhase(kEnd, kEndMs);
        };
        if (s.phase != kLobby) coopPartyStart = false;
        const bool autoGo = s.autoStart >= 0 && mMmio.viFrames() >= static_cast<u64>(s.autoStart * 60.0);
        if (s.phase == kLobby && (coopPartyStart.exchange(false) || (autoGo && s.round < s.autoRounds)) && std::popcount(here) >= 2) {
            // roles: one seeker (two from six players): the host's pick, else by the rule from last round's
            // hiders here (the first caught, or the last found: free longest; ties at random), else at random
            // but not the same as last round's
            const int want = std::popcount(here) >= 6 ? 2 : 1;
            std::vector<int> byRule;
            if (s.nextRule && s.round > 0) {
                for (int i = 0; i < kCoopMaxPlayers; i++)
                    if ((here >> i & 1) && s.freeSecs[i] && (s.nextRule == 2 || s.freeSecs[i] != 0xFFFF)) byRule.push_back(i);
                for (std::size_t i = byRule.size(); i > 1; i--) std::swap(byRule[i - 1], byRule[static_cast<std::size_t>(std::rand()) % i]);
                std::stable_sort(byRule.begin(), byRule.end(), [&](int a, int b) { return s.nextRule == 1 ? s.freeSecs[a] < s.freeSecs[b] : s.freeSecs[a] > s.freeSecs[b]; });
            }
            s.round++;
            s.winner = 0, s.caughtAt.fill(0), s.gain.fill(0), s.catches.fill(0), s.freeSecs.fill(0);
            // the map: the host's pick, or Random (not last round's)
            int pick = s.map - 1;
            if (pick < 0 || pick >= kPartyMapCount) {
                pick = std::rand() % kPartyMapCount;
                if (pick == s.lastMap) pick = (pick + 1 + std::rand() % (kPartyMapCount - 1)) % kPartyMapCount;
            }
            s.lastMap = pick, s.galaxy = kPartyMaps[pick].galaxy, s.scenario = kPartyMaps[pick].scenario;
            std::vector<int> pool, any;
            for (int i = 0; i < kCoopMaxPlayers; i++)
                if (here >> i & 1) any.push_back(i), s.role[i] = kHider;
            for (int i : any)
                if (!(s.lastSeekers >> i & 1)) pool.push_back(i);
            u32 seekers = 0;
            for (int k = 0; k < want; k++) {
                if (pool.size() < static_cast<std::size_t>(want - k) && pool.empty()) pool = any;
                std::erase_if(pool, [&](int i) { return seekers >> i & 1; });
                if (pool.empty()) break;
                int pick = pool[static_cast<std::size_t>(std::rand()) % pool.size()];
                std::erase_if(byRule, [&](int i) { return seekers >> i & 1; });
                if (!byRule.empty()) pick = byRule.front();
                if (k == 0 && s.forceSeeker >= 0 && (here >> s.forceSeeker & 1)) pick = s.forceSeeker;
                seekers |= 1u << pick, s.role[pick] = kSeeker;
            }
            s.lastSeekers = seekers, s.forceSeeker = -1;
            log("[party] round " + std::to_string(s.round) + " starting in " + s.galaxy + " #" + std::to_string(s.scenario) + ", seeker(s):" + [&] {
                std::string t;
                for (int i = 0; i < kCoopMaxPlayers; i++) t += s.role[i] == kSeeker ? " " + nameOf(i) : "";
                return t;
            }());
            setPhase(kLoading, static_cast<u64>(s.loadSecs) * 1000);
        } else if (s.phase == kLoading && ((s.loaded & roles()) == roles() || now >= s.endMs)) {
            // (a player who never got there is a seeker, joining the hunt late; not the last hider)
            for (int i = 0; i < kCoopMaxPlayers; i++)
                if ((here >> i & 1) && !(s.loaded >> i & 1) && s.role[i] == kHider && count(kHider) > 1) s.role[i] = kSeeker, log("[party] " + nameOf(i) + " was too slow to load: a seeker");
            setPhase(kHide, static_cast<u64>(s.hideSecs) * 1000);
        } else if (s.phase == kHide && now >= s.endMs) {
            setPhase(kSeek, static_cast<u64>(s.seekSecs) * 1000);
        } else if (s.phase == kSeek) {
            if (count(kHider) == 0) endRound(1);
            else if (count(kSeeker) == 0 && count(kHider) < 2) endRound(2);  // the last seeker left with one hider: theirs
            else if (count(kSeeker) == 0) {  // the last seeker left: a hider takes over
                for (int i = 0; i < kCoopMaxPlayers; i++)
                    if (s.role[i] == kHider) {
                        s.role[i] = kSeeker, s.dirty = true;
                        break;
                    }
            } else if (now >= s.endMs) endRound(2);
        } else if (s.phase == kEnd && now >= s.endMs) {
            setPhase(kLobby, 0);
        }
    }
    // hiders who died in Seek: out, seekers now (caught by no one)
    if (hosting) {
        std::vector<u8> outs;
        outs.swap(s.outs);
        for (u8 id : outs) {
            if (s.phase != kSeek || s.role[id] != kHider) continue;
            s.role[id] = kSeeker, s.caughtAt[id] = now, s.dirty = true;
            coopNotice(nameOf(id) + " is out: a seeker now!");
            log("[party] out: " + nameOf(id));
            coopNet->sendParty(CoopNet::kMsgPartyEvent, {kEvOut, id});
        }
    }
    // the host decides the claims: Seek on, the roles right, the two in one stage and close by its own reckoning
    // (its own middle as its frame chain last had it: not while that is old, a pause, a load)
    if (hosting && s.phase == kSeek && now >= s.seekStart + kGraceMs) {
        auto where = [&](int id, V3& at, std::string& g, s32& n) {
            if (id == me) {
                if (!s.myCentreMs || now > s.myCentreMs + 500) return false;
                return at = s.myCentre, g = s.myGalaxy, n = s.myScenario, true;
            }
            const CoopRemote& r = coopNet->remotes()[id];
            if (!r.info.present || r.states.empty()) return false;
            const PlayerState& p = r.states.back();
            const float x = p.rotQuat[0], y = p.rotQuat[1], z = p.rotQuat[2], w = p.rotQuat[3];
            const float up[3] = {2 * (x * y - w * z), 1 - 2 * (x * x + z * z), 2 * (y * z + w * x)};
            at = {p.pos[0] + up[0] * kCoopBubbleRise, p.pos[1] + up[1] * kCoopBubbleRise, p.pos[2] + up[2] * kCoopBubbleRise};
            return g = r.info.galaxy, n = r.info.scenario, true;
        };
        std::vector<CoopPartyState::Claim> claims;
        claims.swap(s.claims);
        for (const CoopPartyState::Claim& c : claims) {
            V3 a, b;
            std::string ga, gb;
            s32 na = 0, nb = 0;
            if (s.role[c.hider] != kHider || s.role[c.seeker] != kSeeker || !where(c.hider, a, ga, na) || !where(c.seeker, b, gb, nb) || ga != gb || na != nb ||
                dist(a, b) > kCatchReach + kCatchSlack)
                continue;
            s.role[c.hider] = kSeeker, s.caughtAt[c.hider] = now, s.score[c.seeker] += 3, s.dirty = true;
            s.gain[c.seeker] = static_cast<u8>(std::min(255, s.gain[c.seeker] + 3)), s.catches[c.seeker]++;
            coopNotice(nameOf(c.hider) + " was caught by " + nameOf(c.seeker) + "!");
            log("[party] caught " + nameOf(c.hider) + " by " + nameOf(c.seeker));
            coopNet->sendParty(CoopNet::kMsgPartyEvent, {kEvCaught, c.hider, c.seeker});
        }
    }
    if (hosting && (s.dirty || (s.enabled && now >= s.lastSend + kSendMs))) {
        W w;
        w.u8_(s.phase), w.u8_(s.round), w.u8_(s.winner), w.str(s.galaxy), w.u32_(static_cast<u32>(s.scenario));
        w.u32_(s.endMs > now ? static_cast<u32>(s.endMs - now) : 0);
        u8 n = 0;
        for (int i = 0; i < kCoopMaxPlayers; i++) n += (here >> i & 1) || s.role[i];
        w.u8_(n);
        for (int i = 0; i < kCoopMaxPlayers; i++)
            if ((here >> i & 1) || s.role[i])
                w.u8_(static_cast<u8>(i)), w.u8_(s.role[i]), w.u16_(s.score[i]), w.u8_(s.gain[i]), w.u8_(s.catches[i]), w.u16_(s.freeSecs[i]);
        coopNet->sendParty(CoopNet::kMsgParty, w.b);
        s.dirty = false, s.lastSend = now;
    }
    if (s.phase != s.lastPhase) {
        log(std::string("[party] ") + phaseName(s.phase) + ", round " + std::to_string(s.round) + (s.phase == kHide || s.phase == kSeek ? ", me " + std::string(s.role[me] == kSeeker ? "seeker" : s.role[me] == kHider ? "hider" : "-") : ""));
        s.lastPhase = s.phase;
    }

    // for the frontend
    CoopPartyView v;
    v.phase = s.phase, v.round = s.round, v.winner = s.winner, v.myRole = s.role[me < kCoopMaxPlayers ? me : 0], v.host = hosting, v.endMs = s.endMs;
    v.role = s.role, v.score = s.score, v.hideSecs = s.hideSecs, v.seekSecs = s.seekSecs;
    v.flags = static_cast<u8>(s.flags.size()), v.returnsLeft = static_cast<u8>(s.returnsLeft), v.returnReadyMs = s.returnReadyMs;
    v.gain = s.gain, v.catches = s.catches, v.freeSecs = s.freeSecs, v.map = s.map, v.nextRule = s.nextRule, v.nextSeeker = s.forceSeeker;
    const int at = partyMapOf(s.galaxy);
    v.mapName = at >= 0 ? kPartyMaps[at].name : "";
    v.nextName = s.map > 0 && s.map <= kPartyMapCount ? kPartyMaps[s.map - 1].name : "Random";
    for (u8 x : s.role) v.hiders += x == kHider;
    v.hidersLeft = v.hiders;
    if (s.phase == kEnd && s.winner) {
        // the round's end, as a race's: "SEEKERS WIN!", "HIDERS WIN!", or the one hider still free: "<NAME> WINS!"
        int free = 0, last = -1;
        for (int i = 0; i < kCoopMaxPlayers; i++)
            if (s.role[i] == kHider) free++, last = i;
        std::string who = s.winner == 1 ? "SEEKERS" : free == 1 ? nameOf(last) : "HIDERS";
        for (char& ch : who) ch = ch >= 'a' && ch <= 'z' ? static_cast<char>(ch - 'a' + 'A') : ch;
        v.result = who + " WIN" + (s.winner == 2 && free == 1 ? "S!" : "!");
        v.won = sideWon(s, me);
    }
    std::lock_guard<std::mutex> g(mCoopPartyLock);
    mCoopPartyView = v;
}

void Machine::coopPartyChain(u32 actor, const std::string& galaxy, s32 scenario, std::vector<GuestChain::Call>& calls, const std::function<void(const std::string&, s32)>& goTo) {
    if (!mCoopParty || !coopNet->active()) return;
    CoopPartyState& s = *mCoopParty;
    static const u32 offCtl = mSyms.addressOf("offPlayerControl__2MRFv"), onCtl = mSyms.addressOf("onPlayerControl__2MRFb");
    static const u32 restart = mSyms.addressOf("restartCurrentStageAndClearAfterMiss__20GameSequenceFunctionFv");
    const u64 now = nowMs(), vi = mMmio.viFrames();
    const u8 me = coopNet->localId();

    // Not from the file select: a stage change there, before the file's own, runs the game out of memory
    // (the round's stage comes once the file's first stage is up, below). Nor before this scene's name is
    // known: a new scene's first frames have none (coop_players.cpp), and one of them can be the file select.
    if (galaxy.empty() || galaxy == "FileSelect") return;
    const bool there = galaxy == s.galaxy && scenario == s.scenario;
    // Loading: to the round's stage (this scene again if it is the one: the game's own restart)
    if (s.phase == kLoading && s.travelRound != s.round) {
        s.travelRound = s.round, s.travelGen = s.sceneGen, s.travelVi = vi, s.loadedSent = false;
        if (s.homeGalaxy.empty()) s.homeGalaxy = galaxy, s.homeScenario = scenario;
        if (there && restart) calls.push_back({restart});
        else goTo(s.galaxy, s.scenario);
        log("[party] going to " + s.galaxy + " #" + std::to_string(s.scenario));
    } else if (s.phase == kLoading && s.sceneGen == s.travelGen && vi > s.travelVi + 900) {
        s.travelRound = 0;  // (nothing happened in 15 s: asked again)
    } else if ((s.phase == kLoading || s.phase == kHide || s.phase == kSeek) && !there && vi > s.travelVi + 900) {
        // in the round but not in its stage (paused through Loading, or a game over or a pipe took them
        // elsewhere): there again, every 15 s at most
        s.travelRound = s.round, s.travelGen = s.sceneGen, s.travelVi = vi;
        goTo(s.galaxy, s.scenario);
        log("[party] not in the round's stage: going to " + s.galaxy + " #" + std::to_string(s.scenario));
    } else if (s.phase <= kLobby && !s.homeGalaxy.empty()) {
        // the round is over (or the party): back where this player was before it
        if (galaxy != s.homeGalaxy || scenario != s.homeScenario) goTo(s.homeGalaxy, s.homeScenario), log("[party] round over: back to " + s.homeGalaxy + " #" + std::to_string(s.homeScenario));
        s.homeGalaxy.clear();
    }
    // ... and there, a moment into the new scene: loaded
    if (s.phase == kLoading && s.travelRound == s.round && !s.loadedSent && s.sceneGen > s.travelGen && galaxy == s.galaxy && scenario == s.scenario && vi > s.sceneVi + 90) {
        s.loadedSent = true;
        if (coopNet->hosting()) s.loaded |= 1u << me;
        else coopNet->sendParty(CoopNet::kMsgPartyReq, {kReqLoaded, s.round});
        log("[party] loaded");
    }
    // A player who joined mid-round (no role in it) watches: the camera on someone in the round (Spectate,
    // coop_world.cpp; Tab: the next one), standing still and out of the others' sight (coop_players.cpp)
    // until the next round, which counts them in
    const bool watch = (s.phase == kLoading || s.phase == kHide || s.phase == kSeek) && s.role[me] == kNone && s.round > 0;
    // (only once the stage's start is over: held still or looked away from while its opening circle
    // opens round this player's Mario, the screen stayed black)
    const bool settled = vi > s.sceneVi + 240;
    if (watch && there && settled && coopSpectating.load() < 0 && coopSpectate.load() < 0) {
        const auto& remotes = coopNet->remotes();
        for (int k = 1; k <= kCoopMaxPlayers; k++) {
            const int id = (s.watchLast + k + kCoopMaxPlayers) % kCoopMaxPlayers;
            const CoopRemote& r = remotes[id];
            if (id == me || s.role[id] == kNone || !r.info.present || r.states.empty() || r.info.galaxy != galaxy || r.info.scenario != scenario) continue;
            if (!s.watching) coopNotice("A round is on: watching until the next one (Tab: the next player)"), log("[party] joined mid-round: watching");
            coopSpectate = id, s.watchLast = id, s.watching = true;
            break;
        }
    } else if (!watch && s.watching) {
        s.watching = false, s.watchLast = -1;
        coopSpectate = -1;
        log("[party] watching over");
    }
    // Each round's own places to return to start over; its start is where this player first stands on the ground in the
    // round (the stage's arrival has Mario glide in from the sky first)
    if (s.spotsRound != s.round) s.spotsRound = s.round, s.haveStart = false, s.flags.clear(), s.returnsLeft = kReturnsPerRound, s.returnReadyMs = 0;
    if ((s.phase == kHide || s.phase == kSeek) && there && !watch && !s.haveStart && s.sceneGen > s.travelGen && coopPlayerStanding(actor)) {
        s.start = spotOf(*mMem, actor), s.haveStart = true;
        log("[party] start kept at " + std::to_string(static_cast<int>(s.start.pos.x)) + " " + std::to_string(static_cast<int>(s.start.pos.y)) + " " + std::to_string(static_cast<int>(s.start.pos.z)));
    }
    // Hide: a seeker stands still, held every frame (a scene's own onPlayerControl would free it)
    const bool freeze = ((s.phase == kHide && s.role[me] == kSeeker) || (watch && settled)) && s.sceneGen > s.travelGen && there;
    if (freeze && offCtl) calls.push_back({offCtl}), s.frozen = true;
    else if (s.frozen) {
        s.frozen = false;
        if (onCtl) calls.push_back({onCtl, {1}});
    }

    // The round's end: the race's jingle, BGM_RACE_WIN for the side that won (the seekers never caught, or the
    // hiders still free), BGM_RACE_LOSE for the rest, as RaceManager::exeGoal plays them (the stage's music
    // faded first); the stage's music again in the lobby
    {
        static const u32 stopBgm = mSyms.addressOf("stopStageBGM__2MRFUl"), subBgm = mSyms.addressOf("startSubBGM__2MRFPCcb");
        static const u32 stopSub = mSyms.addressOf("stopSubBGM__2MRFUl"), lastBgm = mSyms.addressOf("startLastStageBGM__2MRFv");
        constexpr u32 kWin = 0x80699AB8, kLose = 0x80699AA8;  // "BGM_RACE_WIN", "BGM_RACE_LOSE" (exeGoal__11RaceManagerFv's)
        const u8 mine = s.role[me < kCoopMaxPlayers ? me : 0];
        if (s.phase == kOff) s.jingleRound = 0;  // (a new party counts its rounds from 1 again)
        if (s.phase == kEnd && s.jingleRound != s.round && mine != kNone && stopBgm && subBgm) {
            s.jingleRound = s.round;
            const bool won = sideWon(s, me);
            if (gameString(*mMem, won ? kWin : kLose, won ? "BGM_RACE_WIN" : "BGM_RACE_LOSE")) {
                calls.push_back({stopBgm, {30}}), calls.push_back({subBgm, {won ? kWin : kLose, 0}}), s.jingleOn = true;
                log(std::string("[party] jingle: ") + (won ? "won" : "lost") + " at VI " + std::to_string(vi));
            }
        } else if (s.jingleOn && s.phase != kEnd && stopSub && lastBgm) {
            s.jingleOn = false;
            if (s.phase == kLobby) calls.push_back({stopSub, {30}}), calls.push_back({lastBgm}), log("[party] the stage's music again at VI " + std::to_string(vi));
        }
    }

    // ... and the race's goal (RaceLayout, made with the scene: initSequences above) for the side that won: its
    // "Goal" with the race's sparkle (RaceGoal). Its words are the frontend's (party_result.cpp), the pane's own
    // blanked; gone again as the lobby comes
    {
        static const u32 appear = mSyms.addressOf("appear__11LayoutActorFv"), kill = mSyms.addressOf("kill__11LayoutActorFv");
        static const u32 show = mSyms.addressOf("showPane__2MRFP11LayoutActorPCc"), hide = mSyms.addressOf("hidePane__2MRFP11LayoutActorPCc");
        static const u32 anim = mSyms.addressOf("startPaneAnim__2MRFP11LayoutActorPCcPCcUl"), effect = mSyms.addressOf("emitEffect__2MRFP11LayoutActorPCc");
        static const u32 text = mSyms.addressOf("setTextBoxMessageRecursive__2MRFP11LayoutActorPCcPCw");
        constexpr u32 kBlank = 0x80002700;  // (the timer's sound names' room, unused at the end: an empty text)
        const u32 L = s.raceLayout;
        const bool ours = L && s.raceGen == s.sceneGen && mMem->isMapped(L, 0x2C) && mMem->isMapped(kBlank, 2);
        const bool names = gameString(*mMem, kRaceGoal, "Goal") && gameString(*mMem, kRaceScoreTime, "ScoreTime") && gameString(*mMem, kRaceGoalEffect, "RaceGoal");
        if (s.phase == kEnd && s.winner && ours && names && s.raceShown != s.round && appear && show && hide && anim && effect && text) {
            s.raceShown = s.round, s.raceKilled = false;
            const bool won = sideWon(s, me);
            calls.push_back({appear, {L}}), calls.push_back({hide, {L, kRaceScoreTime}});
            if (won) {
                mMem->write16(kBlank, 0);
                calls.push_back({text, {L, kRaceGoal, kBlank}}), calls.push_back({show, {L, kRaceGoal}});
                calls.push_back({anim, {L, kRaceGoal, kRaceGoal, 0}}), calls.push_back({effect, {L, kRaceGoalEffect}});
            }
            log(std::string("[party] the race's end: ") + (won ? "goal" : "lost") + " at VI " + std::to_string(vi));
        } else if (s.phase != kEnd && ours && s.raceShown && !s.raceKilled && kill) {
            s.raceKilled = true;
            calls.push_back({kill, {L}});
        }
    }

    // The comet timer's sounds, as TimeLimitLayout plays them (MR::startSystemSE with its ActionSound names): a
    // tick each second of the last ten (quicker from 6 and 2), and a swell as the clock grows at 5:00, 3:00,
    // 1:00, 0:30 and 0:10 (not as a phase begins)
    {
        static const u32 se = mSyms.addressOf("startSystemSE__2MRFPCcll");
        constexpr u32 kSeNames = 0x80002700;  // free low memory: a name, up to 0x20 bytes each (to 0x80002780)
        static constexpr const char* kNames[4] = {"SE_SY_E3_TIMER_COUNT_1", "SE_SY_E3_TIMER_COUNT_2", "SE_SY_E3_TIMER_COUNT_4", "SE_SY_E3_TIMER_SCALE_UP"};
        const bool timed = s.phase == kHide || s.phase == kSeek;
        const int left = s.endMs > now ? static_cast<int>((s.endMs - now + 999) / 1000) : 0;
        if (timed && s.tickPhase == s.phase && left < s.tickLeft && se && mMem->isMapped(kSeNames, 0x80)) {
            auto play = [&](u32 i) {
                const u32 at = kSeNames + i * 0x20;
                for (u32 k = 0; k < 0x20; k++) mMem->write8(at + k, k < std::strlen(kNames[i]) ? static_cast<u8>(kNames[i][k]) : 0);
                calls.push_back({se, {at, 0xFFFFFFFFu, 0xFFFFFFFFu}});
            };
            if (left == 300 || left == 180 || left == 60 || left == 30 || left == 10) play(3), log("[party] the timer grows at " + std::to_string(left) + " s");
            if (left >= 1 && left <= 10) play(left <= 2 ? 2 : left <= 6 ? 1 : 0);
        }
        s.tickPhase = timed ? s.phase : kOff, s.tickLeft = left;
    }

    if (mMem->isMapped(actor + 0x5F4, 12))
        s.myCentre = {mMem->read_f32(actor + 0x5F4), mMem->read_f32(actor + 0x5F4 + 4), mMem->read_f32(actor + 0x5F4 + 8)}, s.myCentreMs = now, s.myGalaxy = galaxy, s.myScenario = scenario;
    if (s.phase != kSeek || now < s.seekStart + kGraceMs || !mMem->isMapped(actor + 0x5F4 + 12, 4)) {
        if (s.phase != kSeek) s.claims.clear();
        return;
    }
    auto centreOf = [&](int id, V3& out) {
        if (id == me) {
            out = {mMem->read_f32(actor + 0x5F4), mMem->read_f32(actor + 0x5F4 + 4), mMem->read_f32(actor + 0x5F4 + 8)};
            return true;
        }
        const CoopRemote& r = coopNet->remotes()[id];
        if (!r.info.present || r.states.empty()) return false;
        const PlayerState& p = r.states.back();
        const float x = p.rotQuat[0], y = p.rotQuat[1], z = p.rotQuat[2], w = p.rotQuat[3];
        const float up[3] = {2 * (x * y - w * z), 1 - 2 * (x * x + z * z), 2 * (y * z + w * x)};
        out = {p.pos[0] + up[0] * kCoopBubbleRise, p.pos[1] + up[1] * kCoopBubbleRise, p.pos[2] + up[2] * kCoopBubbleRise};
        return true;
    };
    // a catch found here: the seeker's middle on the hider's, in this stage (this player's side of it)
    if (s.role[me] == kSeeker || s.role[me] == kHider) {
        V3 mine;
        for (const CoopRemote& r : coopNet->remotes()) {
            const u8 id = r.info.id;
            if (!r.info.present || id == me || id >= kCoopMaxPlayers || r.info.galaxy != galaxy || r.info.scenario != scenario) continue;
            if (!(s.role[me] == kSeeker && s.role[id] == kHider) && !(s.role[me] == kHider && s.role[id] == kSeeker)) continue;
            V3 them;
            if (!centreOf(me, mine) || !centreOf(id, them) || dist(mine, them) > kCatchReach || now < s.claimSent[id] + 1000) continue;
            s.claimSent[id] = now;
            coopPartyClaim(id);
        }
    }
}

}  // namespace g2c
