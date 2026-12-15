// Online co-op: the bubble (as in Super Mario 3D World). A player who would die while a teammate in
// the same stage is still up doesn't: they lose a life and float in a bubble, which they steer
// (the stick, along the ground as the camera sees it; A rises, B sinks). A teammate's touch pops
// it (either player's game finds the touch): they come out there, safe for two seconds. A bubble
// far from every teammate is taken to the nearest. With no teammate up (all in bubbles, or the
// last one died for good) the bubble's player dies for good too, and everyone in the stage starts
// it again.
//   - The death, caught where it starts: health reaching 0 (fn_803CA210 then fn_803D9740, from the
//     damage that takes the last point or MarioActor::decLife) and MarioActor::forceKill (death
//     areas, drowning: MR::forceKillPlayer and the like). Both skipped, health back to 3 (or to his
//     maximum when that is lower: 1 under Daredevil).
//   - And the game over itself, for the deaths that never pass there: a black hole, sinking in sand
//     or poison, freezing, a crush's game over (set for 60 frames later, +0x54C / +0x550): Mario's
//     game-over nerves, set by forceGameOver*, forceGameOverAbyss, forceGameOverNonStop and his own
//     message handling, are turned into his Wait nerve. The game-over scene (MarioAbyssDamage's,
//     after a forceKill already caught) is skipped too, in case.
//   - A death caught also clears a game over waiting to happen (+0x54C / +0x550) and the crush
//     counter (+0x6BC, which keeps him flat), and a game over in the two safe seconds after a pop is
//     nothing (a crush's, popped before its 60 frames, was a second bubble and a second life)
//   - In the bubble, Mario is hidden as a scene hides him (MR::hidePlayer: no model, no touching,
//     MR::offPlayerControl) and put where the bubble is each frame (MR::setPlayerPos), so the
//     camera follows it. The bubble itself is drawn over the game (coop_panel.cpp: a bubble with
//     the character's head in it), for this player and the others (PlayerState's kCoopBubble).
//   - Kept out of the map: a fall into a pit starts the bubble where he last stood (it started far
//     under the stage, rose into its rock and stayed there, camera and all, out of every teammate's
//     reach); it moves only where a line against the map is clear and sinks no lower than his feet
//     on the ground; left alone out of the nearest teammate's sight (under the ground, in a wall) for
//     three seconds, it is taken to them; popped, he comes out on the ground under it, or at the
//     popper's feet when the map was between them.
#include "characters.hpp"
#include "coop_net.hpp"
#include "machine.hpp"

#include <algorithm>
#include <bit>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

namespace g2c {

namespace {
constexpr u32 kActorPos = 0x14, kActorGravity = 0x44;
constexpr u32 kMarioLife = 0x6B0;    // MarioActor: health (MR::getPlayerLife)
constexpr u32 kMarioLifeMax = 0x1AC; // MarioActor: maximum health (3, 6, or 1 under Daredevil)
constexpr u32 kMarioDeathCount = 0x6B4;  // MarioActor: frames to a death under way (0: none; decLife sets it)
constexpr u32 kMarioCenter = 0x5F4;  // MarioActor: its centre (MR::getPlayerCenterPos)
constexpr u32 kMarioLaterNerve = 0x54C, kMarioLaterSteps = 0x550;  // MarioActor: a nerve set that many frames later (u16)
constexpr u32 kMarioPress = 0x6BC;    // MarioActor: frames left flattened (a crush sets 1000)
constexpr u32 kBubbleAt = 0x80002E60;  // free low memory: where Mario is put (MR::setPlayerPos's argument)
constexpr u32 kBubbleAnim = 0x80002E6C;  // ... and the name of his pose in the bubble (up to 0x80002E80)
constexpr const char* kBubblePose = "WaterBulletWait";  // Mario's own pose inside a water cannon's bubble (WaterPressureBullet)
// The map's walls and ground, seen with MR::getFirstPolyOnLineToMap(hit, 0, start, line): a line from
// the bubble along its next move, one down from it, and one from the nearest teammate's middle to it
// (the map seen from their side: from under or inside it, a line meets nothing). Their results are
// read the frame after (the calls run in the frame's chain): a move is made the frame after it was
// asked, once its line was clear. Free low memory: the lines' start and length, and where they hit
// (written only on a hit: kNoHit before the call means none)
constexpr u32 kRayFrom = 0x80002EA0, kRayMove = 0x80002EAC, kRayDown = 0x80002EB8;
constexpr u32 kHitMove = 0x80002EC4, kHitDown = 0x80002ED0;
constexpr u32 kSeeFrom = 0x80002D80, kSeeLine = 0x80002D8C, kSeeHit = 0x80002D98;
constexpr float kNoHit = 3.0e38f;
constexpr float kRadius = 60.0f;  // walls are kept this far from the bubble's centre (times its size)
constexpr float kRise = kCoopBubbleRise;  // a player's middle above their feet (where a bubble reaches them)
constexpr float kFloat = 120.0f;  // a bubble's centre above the feet of the player in it (Mario's water bubble is ~105 round; times the character's bubble size)
constexpr float kPopReach = 190.0f;    // a teammate's centre this close to it pops it
constexpr float kTooFar = 2500.0f;     // farther than this from every teammate: taken to the nearest
constexpr float kSpeed = 11.0f;        // steering, a frame
// MarioActor's nerves (static objects): Wait, its usual one, and its game overs (GameOver, Abyss,
// Abyss2, Fire, BlackHole, NonStop and the two after; TimeWait, 0x807D4E58, only leads to one)
constexpr u32 kMarioNrvWait = 0x807D4E34, kMarioNrvGameOverFirst = 0x807D4E38, kMarioNrvGameOverLast = 0x807D4E54;

struct V3 {
    float x = 0, y = 0, z = 0;
};
V3 operator+(V3 a, V3 b) { return {a.x + b.x, a.y + b.y, a.z + b.z}; }
V3 operator-(V3 a, V3 b) { return {a.x - b.x, a.y - b.y, a.z - b.z}; }
V3 operator*(V3 a, float k) { return {a.x * k, a.y * k, a.z * k}; }
float dot(V3 a, V3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
float len(V3 a) { return std::sqrt(dot(a, a)); }
// the stages with a Star Ball or a Fluzzard (coop_players.cpp: the only ones that place one)
bool rideStage(const std::string& g) {
    return g == "TamakoroPlanetGalaxy" || g == "TamakoroSliderGalaxy" || g == "JungleGliderGalaxy" || g == "ChallengeGliderGalaxy";
}
V3 norm(V3 a, V3 fallback) {
    const float l = len(a);
    return l > 1e-4f ? a * (1.0f / l) : fallback;
}

// A teammate in this stage, as their newest state has them.
struct Mate {
    u8 id = 0;
    std::string name;
    V3 pos, up;
    bool bubble = false;
};
}  // namespace

struct CoopBubbleState {
    bool active = false;  // this player is in a bubble
    bool enter = false;   // a death was just caught: into the bubble this frame
    bool skipDead = false;  // fn_803CA210 skipped: skip the fn_803D9740 after it too
    bool dying = false;   // dying for good (no one left to pop it): the game's own death runs
    bool timeUp = false;  // a comet's timer ran out while in the bubble: out of it and dying for good
    int grace = 0;        // frames safe after coming out
    int noOne = 0;        // frames with no teammate up
    int age = 0;          // frames in the bubble (it rises a moment before it can be popped)
    u32 idle = 0, frame = 0;
    u32 rideAt = 0;       // frame last carried by something (MarioActor +0xE24: a Star Ball, a Fluzzard)
    int lastHealth = -1;  // testing: health as last logged ([health] lines with G2C_COOP_LOG)
    u32 mario = 0;        // this player's MarioActor (as the frame pass last had it; 0: none yet)
    V3 pos, up{0, 1, 0};
    V3 lastPut;           // where he was put last frame (putLast: there was one)
    bool putLast = false;
    bool rays = false;    // lines sent last frame (their hits read this frame)
    bool popDue = false;  // popped: out the next frame, where the lines show it is safe
    V3 pending;           // the move asked last frame (made if its line was clear)
    V3 popFeet, popUp;    // the popper's feet and up (out there if the bubble is behind the map from them)
    int stuck = 0;        // frames drifting to a teammate with the way blocked
    int hidden = 0;       // frames left alone with the map between it and the nearest teammate
    bool fell = false;    // the death caught was a fall (a pit): the bubble starts where he last stood
    V3 ground, groundUp;  // where he last stood (on the ground, out of a bubble), at frame groundAt
    u32 groundAt = 0;
    u32 popSent[kCoopMaxPlayers] = {};
    std::string galaxy;
    s32 scenario = 0;
    std::vector<Mate> mates;
};

void Machine::installCoopBubble() {
    mCoopBubble = std::make_shared<CoopBubbleState>();
    auto b = mCoopBubble;
    static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
    // A black hole's game over with no black hole behind it (Mario's nerve set straight to it, as the
    // die:blackhole test does): BlackHole::tryStartDemoCamera reads its camera from address 0 and the
    // game halted. No black hole: no camera (it returns false, as for one without a camera)
    hook("tryStartDemoCamera__9BlackHoleFv", [](CpuContext& c) {
        if (c.gpr[3] >= 0x80000000u) return false;
        c.gpr[3] = 0, c.pc = c.lr;
        return true;
    });
    // a teammate up in this stage (as last seen)
    auto canBubble = [this, b] {
        if (!coopNet || !coopNet->active() || b->galaxy.empty() || b->galaxy == "FileSelect") return false;
        return std::any_of(b->mates.begin(), b->mates.end(), [](const Mate& m) { return !m.bubble; });
    };
    // a death caught: into a bubble, unless no one could pop it (or it's the bubble's own end); the
    // caller skips or changes what it was going to do. `mario`: the MarioActor (0: r3 is)
    auto caught = [this, b, canBubble](CpuContext& c, const char* how, u32 mario = 0) {
        if (!mario) mario = c.gpr[3];
        if (b->dying) return false;
        // in a Hide and Seek party: no bubble (nobody pops it), the game's own death and restart with no
        // life lost (coop_party.cpp); a hider dying in Seek is out, a seeker now
        if (coopPartyOn()) {
            coopPartyDied();
            return false;
        }
        // on a Star Ball or a Fluzzard (or just thrown off one): no bubble, it got stuck there. The
        // game's own death for this player alone (a life less, the stage again); the others ride on
        if (!b->active && b->rideAt && rideStage(b->galaxy) && b->frame - b->rideAt < 120) {
            b->dying = true;
            if (trace) log(std::string("[bubble] died on a ride (") + how + "): no bubble, this player starts again");
            return false;
        }
        if (!b->active && b->grace <= 0 && !canBubble()) {
            // dying for good (no teammate up): teammates in bubbles start the stage again with it
            b->dying = true;
            if (std::any_of(b->mates.begin(), b->mates.end(), [](const Mate& m) { return m.bubble; })) {
                coopWorldSend(kWorldBubbleRestartKind, 0);
                if (trace) log(std::string("[bubble] died for good (") + how + ") with teammates in bubbles: everyone starts again");
            }
            return false;
        }
        if (!b->active && !b->enter) {
            b->enter = true;
            if (trace) {
                const FuncSym* by = mSyms.containing(c.lr);
                char m[160];
                std::snprintf(m, sizeof m, "[bubble] a death caught (%s, from %s, health %d): into a bubble", how, by ? by->name.c_str() : "?",
                              mMem->isMapped(mario + kMarioLife, 4) ? static_cast<int>(mMem->read32(mario + kMarioLife)) : -1);
                log(m);
            }
        }
        // health back, no death counting down, no game over waiting to happen, not flattened
        if (mMem->isMapped(mario + kMarioPress, 4)) {
            const u32 maxLife = mMem->read32(mario + kMarioLifeMax);
            mMem->write32(mario + kMarioLife, maxLife >= 1 && maxLife < 3 ? maxLife : 3), mMem->write32(mario + kMarioDeathCount, 0);
            mMem->write32(mario + kMarioLaterNerve, 0), mMem->write16(mario + kMarioLaterSteps, 0), mMem->write32(mario + kMarioPress, 0);
        }
        return true;
    };
    // fn_803CA210 takes one health point (MarioActor +0x6B0, if above 0), on every hit
    // (MarioActor::decLife, fn_803C34F0): only the last point's is a death. Each hit was taken for
    // one before, so the first hit at full health put a player in a bubble
    hook("fn_803CA210", [this, b, caught](CpuContext& c) {
        if (mMem->isMapped(c.gpr[3] + kMarioLife, 4) && static_cast<s32>(mMem->read32(c.gpr[3] + kMarioLife)) > 1) return false;
        if (!caught(c, "health")) return false;
        b->skipDead = true;
        c.pc = c.lr;
        return true;
    });
    hook("fn_803D9740", [b](CpuContext& c) {
        if (!b->skipDead) return false;
        b->skipDead = false;
        c.pc = c.lr;
        return true;
    });
    hook("forceKill__10MarioActorFUl", [b, caught](CpuContext& c) {
        if (!caught(c, "instant")) return false;
        if (c.gpr[4] == 0) b->fell = true;  // (kind 0: a pit)
        c.pc = c.lr;
        return true;
    });
    // in the bubble: no Power Star (its touch, AutoRushBegin; refused as by a star not ready)
    hook("receiveOtherMsg__9PowerStarFUlP9HitSensorP9HitSensor", [this, b](CpuContext& c) {
        if (c.gpr[4] != 0x93 || !b->active) return false;
        if (trace && b->frame % 30 == 0) log("[bubble] a Power Star's touch refused (in a bubble)");
        c.gpr[3] = 0, c.pc = c.lr;
        return true;
    });
    // the game over itself: this player's MarioActor into a game-over nerve. It goes to its Wait
    // nerve instead (skipping the call would leave it in TimeWait, which leads to one, for good)
    hook("setNerve__9LiveActorFPC5Nerve", [b, caught](CpuContext& c) {
        if (!b->mario || c.gpr[3] != b->mario || c.gpr[4] < kMarioNrvGameOverFirst || c.gpr[4] > kMarioNrvGameOverLast) return false;
        // (in the safe seconds after a pop: nothing, as damage is then)
        const bool abyss = c.gpr[4] == 0x807D4E3C || c.gpr[4] == 0x807D4E40;  // (Abyss, Abyss2: a pit)
        if (!b->active && b->grace > 0) c.gpr[4] = kMarioNrvWait;
        else if (caught(c, "game over")) c.gpr[4] = kMarioNrvWait, b->fell = b->fell || abyss;
        return false;
    });
    // the game-over scene (MarioAbyssDamage's, after a forceKill already caught: in case)
    hook("requestStartGameOverDemo__2MRFv", [b, caught](CpuContext& c) {
        if (!b->mario || !caught(c, "a fall", b->mario)) return false;
        b->fell = true;
        c.pc = c.lr;
        return true;
    });
    // A comet's timer run out (Speedy Comet, Purple Coin and Exterminate comets, the bomb timer): the game
    // kills the player every frame while it reads 0, so a bubble was killed again at once and its
    // player stuck in it. No bubble then: the game's own death (from a bubble: out of it first)
    {
        const u32 timer = mSyms.addressOf("exeStartEvent__27CometEventExecutorTimeLimitFv");
        const u32 bomb = mSyms.addressOf("exeStartEvent__34CometEventExecutorTimeLimitDestroyFv");
        for (const char* fn : {"forceKillPlayer__2MRFv", "forceKillPlayerByGroundRace__2MRFv"})
            hook(fn, [this, b, timer, bomb](CpuContext& c) {
                const bool timeUp = (timer && c.lr - timer < 0x80) || (bomb && c.lr - bomb < 0xC0);
                if (!timeUp || b->dying) return false;
                if (b->active) b->timeUp = true;
                else b->dying = true;
                if (trace && (b->timeUp || b->dying)) log("[bubble] the comet's timer ran out: no bubble, the game's own death");
                return false;
            });
    }
    // in the bubble and just out of it: no damage
    for (const char* fn : {"fn_803C34F0", "decLife__10MarioActorFUs"})
        hook(fn, [b](CpuContext& c) {
            if (!b->active && b->grace <= 0) return false;
            c.pc = c.lr;
            return true;
        });
    // G2C_COOP_LOG=1 (testing): the lives count as the game reads it, when it changes
    if (trace)
        hookAfter("getPlayerLeft__16GameDataFunctionFv", [this](CpuContext& c) {
            static s32 last = -1000;
            if (static_cast<s32>(c.gpr[3]) != last) last = static_cast<s32>(c.gpr[3]), log("[bubble] lives: " + std::to_string(last));
        });
    // G2C_COOP_LOG=1 (testing): every change to the lives count, with what made it
    if (trace)
        for (const char* fn : {"addPlayerLeft__16GameDataFunctionFi", "addPlayerLeft__2MRFi", "decPlayerLeft__2MRFv"})
            hook(fn, [this, fn](CpuContext& c) {
                const FuncSym* by = mSyms.containing(c.lr);
                log(std::string("[bubble] lives call ") + fn + (fn[0] == 'd' ? std::string() : " " + std::to_string(static_cast<s32>(c.gpr[3]))) + " from " + (by ? by->name : "?"));
                return false;
            });
    // a new scene: the bubble (or the death) is over
    hook("__ct__9GameSceneFv", [b](CpuContext&) {
        b->active = b->enter = b->skipDead = b->dying = b->timeUp = false, b->grace = 0, b->noOne = 0, b->mario = 0;
        b->rays = b->popDue = b->fell = false, b->groundAt = 0;
        return false;
    });
}

bool Machine::coopBubbleSelf(float center[3]) const {
    if (!mCoopBubble || !mCoopBubble->active) return false;
    center[0] = mCoopBubble->pos.x, center[1] = mCoopBubble->pos.y, center[2] = mCoopBubble->pos.z;
    return true;
}

void Machine::coopBubbleFrame(u32 actor, const std::string& galaxy, s32 scenario, std::vector<GuestChain::Call>& calls) {
    if (!mCoopBubble) return;
    CoopBubbleState& b = *mCoopBubble;
    static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
    static const u32 hide = mSyms.addressOf("hidePlayer__2MRFv"), show = mSyms.addressOf("showPlayer__2MRFv");
    static const u32 offCtl = mSyms.addressOf("offPlayerControl__2MRFv"), onCtl = mSyms.addressOf("onPlayerControl__2MRFb");
    static const u32 setPos = mSyms.addressOf("setPlayerPos__2MRFRCQ29JGeometry8TVec3<f>");
    static const u32 gravity = mSyms.addressOf("updateGravityVec__10MarioActorFbb");
    static const u32 decLeft = mSyms.addressOf("decPlayerLeft__2MRFv"), kill = mSyms.addressOf("forceKillPlayer__2MRFv");
    // (lives straight in the game's data: MR::addPlayerLeft is a 1-Up, shared with the others)
    static const u32 addLeft = mSyms.addressOf("addPlayerLeft__16GameDataFunctionFi");
    // in the bubble he is seen floating in it, as in a water cannon's bubble (his WaterBulletWait, his
    // base at its centre: WaterPressureBullet::updateSuffererMtx), but touches nothing (his sensors off)
    static const u32 startBck = mSyms.addressOf("startBckPlayer__2MRFPCcPCc");
    static const u32 sensorsOff = mSyms.addressOf("invalidateHitSensors__2MRFP9LiveActor"), sensorsOn = mSyms.addressOf("validateHitSensors__2MRFP9LiveActor");
    static const u32 lineHit = mSyms.addressOf("getFirstPolyOnLineToMap__2MRFPQ29JGeometry8TVec3<f>P8TriangleRCQ29JGeometry8TVec3<f>RCQ29JGeometry8TVec3<f>");
    b.frame++;
    if (b.grace > 0) b.grace--;
    // (a pop or a restart counts only for a bubble that's there)
    const bool popped = mBubblePopped.exchange(false), restart = mBubbleRestart.exchange(false);
    if (b.galaxy != galaxy || b.scenario != scenario) b.dying = false;
    b.galaxy = galaxy, b.scenario = scenario;
    // the teammates in this stage
    b.mates.clear();
    if (coopNet && coopNet->active())
        for (const CoopRemote& r : coopNet->remotes()) {
            if (!r.info.present || r.info.id == coopNet->localId() || r.states.empty() || r.info.galaxy != galaxy || r.info.scenario != scenario) continue;
            const PlayerState& s = r.states.back();
            Mate m;
            m.id = r.info.id, m.name = r.info.name, m.bubble = (s.actionFlags & kCoopBubble) != 0;
            m.pos = {s.pos[0], s.pos[1], s.pos[2]};
            const float x = s.rotQuat[0], y = s.rotQuat[1], z = s.rotQuat[2], w = s.rotQuat[3];
            m.up = norm({2 * (x * y - w * z), 1 - 2 * (x * x + z * z), 2 * (y * z + w * x)}, {0, 1, 0});
            b.mates.push_back(m);
        }
    if (!mMem->isMapped(actor + kMarioLife, 4)) return;
    // testing (G2C_COOP_LOG): every change of this player's health, so a run shows each hit taken
    if (trace) {
        const int hp = static_cast<int>(mMem->read32(actor + kMarioLife));
        if (hp != b.lastHealth) {
            if (b.lastHealth >= 0) log("[health] " + std::to_string(b.lastHealth) + " -> " + std::to_string(hp) + (b.active ? " (in a bubble)" : b.grace > 0 ? " (safe after a pop)" : ""));
            b.lastHealth = hp;
        }
    }
    b.mario = actor;
    if (mMem->read8(actor + 0xE24)) b.rideAt = b.frame;
    auto readV = [this](u32 at) { return V3{mMem->read_f32(at), mMem->read_f32(at + 4), mMem->read_f32(at + 8)}; };
    auto put = [&](V3 feet) {
        mMem->write32(kBubbleAt, std::bit_cast<u32>(feet.x)), mMem->write32(kBubbleAt + 4, std::bit_cast<u32>(feet.y)), mMem->write32(kBubbleAt + 8, std::bit_cast<u32>(feet.z));
        if (setPos) calls.push_back({setPos, {kBubbleAt}});
    };
    auto writeV = [this](u32 at, V3 v) {
        mMem->write32(at, std::bit_cast<u32>(v.x)), mMem->write32(at + 4, std::bit_cast<u32>(v.y)), mMem->write32(at + 8, std::bit_cast<u32>(v.z));
    };
    // a line against the map (read the next frame with hitOf)
    auto line = [&](u32 from, u32 dir, u32 hit, V3 start, V3 along) {
        if (!lineHit) return;
        writeV(from, start), writeV(dir, along), writeV(hit, {kNoHit, 0, 0});
        calls.push_back({lineHit, {hit, 0, from, dir}});
    };
    auto hitOf = [&](u32 hit, V3& at) {
        if (!b.rays || mMem->read_f32(hit) == kNoHit) return false;
        at = readV(hit);
        return true;
    };
    const float scale = bubbleScaleOf(static_cast<int>(qolValue(Qol::Character)));
    const float lift = kFloat * scale;  // the bubble's centre above his feet

    // where he last stood (a fall's bubble starts there): on the ground, not carried, not in a bubble
    if (!b.active && !b.enter && b.grace <= 0) {
        const u32 inner = mMem->read32(actor + 0x584);  // Mario*; +0x0C bit 0x40000000: on the ground
        if (mMem->isMapped(inner + 0x0C, 4) && (mMem->read32(inner + 0x0C) & 0x40000000u) && !mMem->read8(actor + 0xE24))
            b.ground = readV(actor + kActorPos), b.groundUp = norm(readV(actor + kActorGravity) * -1.0f, {0, 1, 0}), b.groundAt = b.frame;
    }

    // teammates' bubbles: this player's touch pops them
    if (!b.active) {
        const V3 me = readV(actor + kMarioCenter);
        for (const Mate& m : b.mates) {
            if (!m.bubble || len(m.pos - me) > kPopReach || b.frame - b.popSent[m.id % kCoopMaxPlayers] < 30) continue;
            b.popSent[m.id % kCoopMaxPlayers] = b.frame;
            coopWorldSend(kWorldBubblePopKind, m.id);
            const float at[3] = {m.pos.x, m.pos.y, m.pos.z}, up[3] = {m.up.x, m.up.y, m.up.z};
            coopParticleBurst(at, up);
            coopNotice("you popped " + m.name + "'s bubble");
            if (trace) log("[bubble] popped " + m.name + "'s bubble");
        }
    }

    // into the bubble: a life less, Mario hidden where he was
    if (b.enter) {
        b.enter = false, b.active = true, b.idle = 0, b.noOne = 0, b.age = 0, b.stuck = b.hidden = 0, b.rays = b.popDue = false, b.pending = {}, b.putLast = false;
        b.up = norm(readV(actor + kActorGravity) * -1.0f, {0, 1, 0});
        b.pos = readV(actor + kActorPos) + b.up * lift;
        // a fall into a pit: from where he last stood (the bubble deep under the stage, its camera
        // left at the edge, couldn't be reached)
        if (b.fell && b.groundAt && b.frame - b.groundAt < 900 && len(b.ground - readV(actor + kActorPos)) > 400.0f) {
            b.up = b.groundUp, b.pos = b.ground + b.up * lift;
            if (trace) log("[bubble] a fall: the bubble starts where he last stood");
        }
        if (decLeft) calls.push_back({decLeft});
        if (offCtl) calls.push_back({offCtl});
        if (sensorsOff) calls.push_back({sensorsOff, {actor}});
        coopNotice("In a bubble: a teammate's touch pops it");
        if (trace) log("[bubble] into a bubble (a life less)");
    }
    b.fell = false;
    if (!b.active) return;

    b.age++;
    // his pose: started again whenever his own moves put another (he is in the air, with no control)
    if (startBck && mMem->isMapped(actor + 0x54, 4)) {
        const u32 mm = mMem->read32(actor + 0x54);  // LiveActor::mModelManager -> XanimePlayer (+0x18) -> its bck's name (+0x58)
        const u32 xp = mMem->isMapped(mm + 0x18, 4) ? mMem->read32(mm + 0x18) : 0;
        const u32 nameAt = xp && mMem->isMapped(xp + 0x58, 4) ? mMem->read32(xp + 0x58) : 0;
        if (!nameAt || !mMem->isMapped(nameAt, 1) || guest_string(*mMem, nameAt, 31) != kBubblePose) {
            for (std::size_t i = 0; i <= std::strlen(kBubblePose); i++) mMem->write8(kBubbleAnim + static_cast<u32>(i), static_cast<u8>(kBubblePose[i]));
            calls.push_back({startBck, {kBubbleAnim, 0}});
        }
    }
    const Mate* nearest = nullptr;
    float nearDist = 1e30f;
    for (const Mate& m : b.mates)
        if (!m.bubble && len(m.pos - b.pos) < nearDist) nearest = &m, nearDist = len(m.pos - b.pos);
    // no one up to pop it (or the others started the stage again): dying for good, as the game does
    b.noOne = nearest ? 0 : b.noOne + 1;
    if (restart || b.noOne > 30 || b.timeUp) {
        const bool timeUp = b.timeUp && !restart && b.noOne <= 30;
        b.active = b.timeUp = false, b.dying = true;
        if (show) calls.push_back({show});
        if (sensorsOn) calls.push_back({sensorsOn, {actor}});
        if (onCtl) calls.push_back({onCtl, {1}});
        if (addLeft) calls.push_back({addLeft, {1}});  // the bubble's life back: this death takes it
        if (kill) calls.push_back({kill});
        if (timeUp) {
            if (trace) log("[bubble] out of time in the bubble: dying for good");
            return;
        }
        coopWorldSend(kWorldBubbleRestartKind, 0);
        coopNotice("No one left to pop the bubble: starting again");
        if (trace) log("[bubble] no one up: dying for good, the stage starts again");
        return;
    }
    // last frame's lines: its move's way, the ground under it, the nearest teammate's view of it
    V3 wayHit, groundHit, seeHit;
    const bool wayBlocked = hitOf(kHitMove, wayHit), groundSeen = hitOf(kHitDown, groundHit), seeBlocked = hitOf(kSeeHit, seeHit);
    b.rays = false;
    if (trace && b.frame % 60 == 0)
        log(std::string("[bubble] lines: way ") + (wayBlocked ? "blocked" : "clear") + ", ground " +
            (groundSeen ? std::to_string(static_cast<int>(dot(b.pos - groundHit, b.up))) + " below" : "not near") + ", seen by the nearest " + (seeBlocked ? "no" : "yes"));
    // popped last frame: out where it's safe. Behind the map from the popper (sunk into the ground,
    // in a wall): at the popper's feet. Else on the ground under it when his feet would be in it,
    // or where his feet are in the bubble
    if (b.popDue) {
        b.popDue = false, b.active = false, b.grace = 120, b.pending = {};
        V3 feet = b.pos - b.up * lift;
        const char* where = "where it was";
        if (seeBlocked) feet = b.popFeet + b.popUp * 30.0f, where = "at the popper's feet (it was behind the map from them)";
        else if (groundSeen && dot(b.pos - groundHit, b.up) < lift) feet = groundHit + b.up * 5.0f, where = "on the ground under it";
        put(feet);
        if (gravity) calls.push_back({gravity, {actor, 1, 1}});
        if (show) calls.push_back({show});
        if (sensorsOn) calls.push_back({sensorsOn, {actor}});
        if (onCtl) calls.push_back({onCtl, {1}});
        const float at[3] = {b.pos.x, b.pos.y, b.pos.z}, up[3] = {b.up.x, b.up.y, b.up.z};
        coopParticleBurst(at, up);
        coopNotice("Popped!");
        if (trace) log(std::string("[bubble] popped: out of the bubble, ") + where);
        return;
    }
    // popped: by a teammate's touch (their game or this one's). Out the next frame, once lines from
    // the popper to it and down from it show where it's safe (not in its first half second: a
    // teammate who died at the same moment may not show as a bubble here yet, and it rises off the
    // spot first; a teammate's game sends the pop again)
    if (b.age > 30 && (popped || (nearest && len(nearest->pos + nearest->up * kRise - b.pos) < kPopReach))) {
        b.popDue = b.rays = true, b.pending = {};
        b.popFeet = nearest ? nearest->pos : b.pos - b.up * lift, b.popUp = nearest ? nearest->up : b.up;
        writeV(kHitMove, {kNoHit, 0, 0});
        if (nearest) line(kSeeFrom, kSeeLine, kSeeHit, nearest->pos + nearest->up * kRise, b.pos - (nearest->pos + nearest->up * kRise));
        else writeV(kSeeHit, {kNoHit, 0, 0});
        line(kRayFrom, kRayDown, kHitDown, b.pos, b.up * -(lift + 60.0f));
        put(b.pos);
        return;
    }
    // too far from everyone, or for three seconds stuck on its way to a teammate or left alone out of
    // the nearest one's sight (under the ground, in a wall): to the nearest teammate, just above them
    b.hidden = seeBlocked && b.idle > 90 ? b.hidden + 1 : 0;
    if (nearest && (nearDist > kTooFar || b.stuck > 180 || b.hidden > 180)) {
        if (trace) log("[bubble] taken to " + nearest->name + (b.stuck > 180 ? " (stuck)" : b.hidden > 180 ? " (out of their sight)" : " (too far)"));
        b.pos = nearest->pos + nearest->up * (kRise + 160.0f), b.up = nearest->up, b.pending = {}, b.stuck = b.hidden = 0;
        put(b.pos);
        if (gravity) calls.push_back({gravity, {actor, 1, 1}});
        return;
    }
    // last frame's move, made if nothing of the map was in its way
    if (!wayBlocked) b.pos = b.pos + b.pending;
    // steered: along the ground as the camera sees it (its right and forward, flattened against
    // the bubble's up); A rises, B sinks; left alone, it drifts towards the nearest teammate
    if (b.frame % 15 == 0) {
        const V3 g = readV(actor + kActorGravity);
        if (len(g) > 0.5f) b.up = norm(norm(g * -1.0f, b.up) + b.up * 3.0f, b.up);
    }
    V3 right{1, 0, 0}, fwd{0, 0, -1};
    if (mCoopViewSet) right = {mCoopView[0], mCoopView[1], mCoopView[2]}, fwd = {-mCoopView[8], -mCoopView[9], -mCoopView[10]};
    right = norm(right - b.up * dot(right, b.up), {1, 0, 0});
    fwd = norm(fwd - b.up * dot(fwd, b.up), {0, 0, -1});
    const float sx = pad.stickX.load(), sy = pad.stickY.load();
    const u32 buttons = pad.buttons.load() | pad.inject.load();
    V3 move = (right * sx + fwd * sy) * kSpeed;
    if (buttons & 0x800) move = move + b.up * 6.0f;  // A
    if (buttons & 0x400) move = move - b.up * 6.0f;  // B
    if (std::fabs(sx) + std::fabs(sy) < 0.2f && !(buttons & 0xC00)) b.idle++;
    else b.idle = 0;
    // left alone, it drifts to the nearest teammate and waits just out of their reach: only their
    // touch pops it (measured as the pop is, from their middle; from their feet it stopped right at
    // the edge, and a teammate standing still popped it or not by chance)
    bool drifting = false;
    if (b.idle > 90 && nearest) {
        V3 to = nearest->pos + nearest->up * kRise - b.pos;
        if (len(to) > kPopReach + 60.0f) {
            // (never down: it goes through the ground, and a teammate further down a slope drew it
            // into the sand; up to a teammate higher up it may)
            if (const float d = dot(to, b.up); d < 0) to = to - b.up * d;
            move = move + norm(to, {0, 0, 0}) * 4.0f;
            drifting = true;
        }
    }
    b.stuck = drifting && wayBlocked ? b.stuck + 1 : 0;
    // the ground under it: B sinks it no lower than his feet on the ground, and it rises out when
    // the ground under it is higher (a slope it moved over)
    if (groundSeen) {
        const float room = dot(b.pos - groundHit, b.up) - lift, v = dot(move, b.up);
        const float want = room < 0 ? std::min(6.0f, -room) : std::max(v, -room);
        if (v < want) move = move + b.up * (want - v);
    }
    // asked now, made the next frame: the lines along it (to a bubble's edge past it) and down
    b.pending = move, b.rays = true;
    if (len(move) > 0.01f) line(kRayFrom, kRayMove, kHitMove, b.pos, move + norm(move, {0, 0, 0}) * (kRadius * scale));
    else writeV(kHitMove, {kNoHit, 0, 0});
    line(kRayFrom, kRayDown, kHitDown, b.pos, b.up * -(lift + 60.0f));
    if (nearest) line(kSeeFrom, kSeeLine, kSeeHit, nearest->pos + nearest->up * kRise, b.pos - (nearest->pos + nearest->up * kRise));
    else writeV(kSeeHit, {kNoHit, 0, 0});
    // he settles a frame's fall under where he is put: put that much higher (measured from last
    // frame's put, so water and other gravity are covered too)
    const V3 target = b.pos - b.up * bubbleDropOf(static_cast<int>(qolValue(Qol::Character)));
    float settle = b.putLast ? dot(readV(actor + kActorPos) - b.lastPut, b.up) : 0.0f;
    if (std::fabs(settle) > 100.0f) settle = 0.0f;
    b.lastPut = target - b.up * settle, b.putLast = true;
    put(b.lastPut);
    if (gravity && b.frame % 15 == 0) calls.push_back({gravity, {actor, 1, 1}});
}

}  // namespace g2c
