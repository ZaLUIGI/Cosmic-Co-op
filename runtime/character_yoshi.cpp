// Playing as Yoshi (characters.hpp): Mario rides the game's own Yoshi in every stage.
//
// SMG2's Yoshi lives inside Mario: MarioActor::initYoshi makes a YoshiHolder (Yoshi, his tongue,
// lock-on, arrow and fruit counter) when the scene has asked for Yoshi's resources
// (MR::enablePlayerResourceYoshi, which a Yoshi egg in the stage calls while the scene loads: a flag
// in MarioHolder, scene object 0x15). An egg hatching puts Yoshi at the egg (fn_8041BA20, with the
// egg's matrix), and jumping on him calls the ride start (fn_8040CC40: Yoshi's ride nerve, then
// MR::changePlayerModeYoshi, MarioActor player mode 10). Everything Yoshi does from there is the
// game's: flutter jump, tongue, spitting, the fruits, Launch Stars and pipes, getting knocked off.
//
// With Yoshi chosen:
//   - every scene asks for Yoshi's resources, so every stage has him;
//   - while Mario stands on the ground in his normal mode, not swimming, not held by anything
//     (a pipe, a Launch Star: MR::isPlayerInRush), not in a cutscene or a talk, and not on Yoshi, he gets back
//     on: at once if Yoshi is waiting to be ridden (moved to Mario first); otherwise (Yoshi not out
//     yet, or still running about after a hit) after a while Yoshi appears under Mario as from an
//     egg, already ridden;
//   - Mario isn't drawn while he rides (Yoshi looks unridden);
//   - 2, while riding, switches B between Yoshi's tongue (the game's) and Star Bits:
//     the Star Pointer is set up as on foot (StarPointerOnOffController's normal mode instead of its
//     two Yoshi modes, so the pointer is the Star Bit one and shooting is allowed) and the tongue's
//     B press isn't seen.
//
// For every character riding Yoshi, Yoshi's moves get Mario's: Z + A (the game's way to get off,
// fn_803B0E60 calling fn_803B0EF0) is, on the ground only, a backflip standing or a long jump running;
// in the air it does nothing. The get-off is skipped, the next frame Mario::tryForceJumpDelay (what
// springs use) throws them: a backflip high up and a little back, with Yoshi's model and the rider's
// (Mario's base matrix, which a costume follows) turning once backwards about Yoshi's middle; a long
// jump fast and low along the way they run. Z alone in the air is a ground pound: held in the air a
// moment, then thrown straight down. Getting off is Z twice quickly on the ground (not when playing
// Yoshi himself: then Yoshi is the character). A shake while riding counts as a spin for the
// things that watch for one (Flip-Swap's red and blue blocks).

#include "characters.hpp"
#include "machine.hpp"

#include <algorithm>
#include <bit>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <map>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

namespace {

const auto kProcessStart = std::chrono::steady_clock::now();  // (testing: G2C_TEST_MODE's seconds)
constexpr u32 kActorPosition = 0x14;        // LiveActor::mPosition
constexpr u32 kActorModelManager = 0x54;    // LiveActor::mModelManager
constexpr u32 kMmXanime = 0x18, kMmModel = 0x1C;  // ModelManager: XanimePlayer* (its J3DModel* first), J3DModel*
constexpr u32 kModelBaseMtx = 0x24;         // J3DModel
constexpr u32 kMarioPlayerMode = 0x6F8;     // MarioActor: u16 player mode (0 normal, 10 Yoshi; MR::isPlayerElementMode*)
constexpr u32 kMarioPowerTimer = 0x700;    // MarioActor: u16 frames left of a timed power-up (fn_803CBC50)
constexpr u16 kModeNormal = 0, kModeYoshi = 10;
// The power-up switcher's forms in order (Settings > Gameplay, Qol::PowerUps): the player mode, the
// change the item makes (Normal is MarioAccess::changeItemStatus(0); changePlayerModeFoo is Flying
// Mario in this game) and the resource switch its item turns on (MarioHolder; MR::enablePlayerResource*).
// Ice only when its models are there (iceReady): this game has none, a mod can add SMG1's. Flying
// is his black suit (he doesn't take off in this game). Yoshi's player gets neither.
struct SwitchForm {
    const char* name;
    u16 mode;
    const char* change;
    u32 resource;
};
constexpr u16 kModeCloud = 12, kModeIce = 3, kModeFoo = 7, kModeRock = 13;
constexpr u32 kRollingRockSize = 0x128;    // sizeof(RollingRock) (MorphItemRock's ctor)
constexpr u32 kRollingRockName = 0x806A6FC8;  // its name, as MorphItemRock gives it
constexpr u32 kPowerUpSe = 0x806C641C;     // "SE_SY_POWER_UP": fn_803CB510 plays it for Cloud only; the items play the others'
constexpr u32 kRockIter = 0x80002B80;      // free low memory: the JMapInfoIter it's made with (8 bytes)
constexpr SwitchForm kSwitchForms[] = {
    {"Normal", 0, "changeItemStatus__11MarioAccessFl", 0},     {"Fire", 2, "changePlayerModeFire__2MRFv", 0x1A},
    {"Ice", kModeIce, "changePlayerModeIce__2MRFv", 0x1B},
    {"Bee", 4, "changePlayerModeBee__2MRFv", 0x18},            {"Spring", 5, "changePlayerModeHopper__2MRFv", 0x19},
    {"Boo", 6, "changePlayerModeTeresa__2MRFv", 0x1D},         {"Cloud", kModeCloud, "changePlayerModeCloud__2MRFv", 0x22},
    {"Rock", kModeRock, "changePlayerModeRock__2MRFv", 0x23},         {"Flying", kModeFoo, "changePlayerModeFoo__2MRFv", 0},
    {"Rainbow Star", 1, "changePlayerModeInvincible__2MRFv", 0x1C},
};
constexpr u32 kButton1 = 0x200, kButton2 = 0x100;  // Wii Remote buttons (mPrevButtons)
constexpr u32 kMarioYoshiHolder = 0xEE4;    // MarioActor: YoshiHolder*, or 0 when the scene has no Yoshi
constexpr u32 kHolderYoshi = 0x00;          // YoshiHolder: Yoshi*
constexpr u32 kResourceYoshi = 0x20;        // MarioHolder: Yoshi's resources asked for
constexpr u32 kPointerModeNow = 0xCC;       // StarPointerOnOffController: the mode set up last, -1 for none
constexpr u32 kAppearMtx = 0x80002B00;      // free low memory: the matrix Yoshi appears with (0x30 bytes)
constexpr u32 kFlipVec = 0x80002B40;        // ... and the backflip's take-off velocity (TVec3f)
constexpr u32 kMarioMario = 0x584;          // MarioActor: Mario*
constexpr u32 kMarioShadowModel = 0xF04;    // MarioActor: ModelHolder of his shadow model (MarioShadow / LuigiShadow)

constexpr u32 kSwitchButtons = 0x100;  // Wii Remote 2 (D-pad down is the free camera now)
constexpr u32 kButtonZ = 0x2000, kButtonA = 0x800;
constexpr float kFlipUp = 30, kFlipBack = 4;  // backflip take-off speed: up, back (about twice a Yoshi jump's height)
constexpr int kFlipFrames = 40;
constexpr float kLongJumpSpeed = 3;           // running faster than this, Z + A is a long jump
constexpr float kLongJumpFwd = 30, kLongJumpUp = 15;
constexpr int kPoundStall = 10;               // ground pound: frames held in the air before the slam
constexpr float kPoundDown = 45;
constexpr int kDoubleTapZ = 18;               // frames between two Z presses to get off
constexpr float kWallUp = 26, kWallOut = 16;   // wall jump: speed up, and away from the wall
constexpr u32 kMarioWallFlags = 1u << 23 | 1u << 6 | 1u << 5;  // Mario +0xC: touching a wall in front, at the side, behind
constexpr u32 kWallFront = 0x80002B50;        // free low memory: the way to face after a wall jump (TVec3f)
constexpr u32 kMarioFlags = 0x0C;             // Mario: flags, top bit set while in the air (jumping)
constexpr u32 kActorVelocity = 0x38;          // LiveActor::mVelocity               // frames for the one turn
constexpr float kFlipPivot = 55;              // the turn's centre above Yoshi's feet
constexpr int kMountWait = 6;                 // frames on the ground off Yoshi before getting back on
constexpr int kFirstAppearWait = 30;          // ... before Yoshi appears when he isn't out (a talk may start on landing)
constexpr int kAppearWait = 150;              // ... before Yoshi is brought back if he can't be ridden
constexpr u32 kMarioFireDelay = 0xF94;        // MarioActor: frames until the next fireball (shootFireBall throws when it counts down to 0)
constexpr u32 kMarioFireBalls = 0xF80;        // MarioActor: the five FireMarioBall actors
constexpr u32 kActorModelHidden = 0x72;       // LiveActor: 0 while the model is shown
constexpr int kPowerFrames = 1200;            // Fire / Star Yoshi: the game's power-up time (MarioActor +0x700 is set to 1200 frames)
constexpr int kPowerBlink = 180;              // ... the last 3 s the tint blinks
constexpr int kPowerNone = 0, kPowerFire = 1, kPowerStar = 2;
constexpr int kRemountWait = 2;               // after a foot power ends: frames before Mario is put back on Yoshi
constexpr int kAsideGiveUp = 300;             // stepped aside for an on-foot item never taken: frames before Yoshi comes back

}  // namespace

void Machine::installYoshi() {
    // Ice Mario's archives (initIceMario: his or Luigi's body, the ice steps on water; the hands): a
    // scene that asks for Ice without them can't load. MarioFreezeIce goes with it.
    const auto iceReady = [this] {
        static const bool ready = [this] {
            for (const char* a : {"IceMario", "IceLuigi", "IceMarioHandL", "IceMarioHandR", "IceStep"})
                if (!discHasFile(std::string("ObjectData/") + a + ".arc")) return false;
            return true;
        }();
        return ready;
    };
    // The game's own name for Rock Mario's boulder (MorphItemRock's RollingRock, Shift-JIS "Iwa Mario"),
    // kept by the actor as its name: checked once, as the address is this build's.
    const auto rockNameOk = [this] {
        static const bool ok = [this] {
            static const u8 kName[] = {0x8A, 0xE2, 0x83, 0x7D, 0x83, 0x8A, 0x83, 0x49, 0x00};
            for (u32 i = 0; i < sizeof kName; i++)
                if (!mMem->isMapped(kRollingRockName + i, 1) || mMem->read8(kRollingRockName + i) != kName[i]) return false;
            return true;
        }();
        return ok;
    };
    // Ice's and Flying's first-time messages: their event flags may not be in this game's table
    // (Flying's isn't, and reading it faults), so they read as seen.
    if (kPowerUpSwitcher)
        for (const char* f : {"IceMario", "FlyingMario"}) {
            hook(std::string("isOnGameEventFlag") + f + "AtFirst__2MRFv", [](CpuContext& c) { c.gpr[3] = 1; return true; });
            hook(std::string("onGameEventFlag") + f + "AtFirst__2MRFv", [](CpuContext&) { return true; });
        }
    struct State {
        bool on = false;     // Yoshi was the character when this scene began
        bool swimming = false;  // MarioSwim is running (start .. close)
        u32 actionActor = 0;    // isActionOk asked with the normal mode's table (restored after)
        u32 heldShell = 0;      // the Koopa shell (JetTurtle) Yoshi holds under water
        u32 shellNow = 0;       // that shell's calcAndSetBaseMtx is running
        GuestChain chain;
        int stage = 0;       // 1: asking about Mario and Yoshi, 2: acting
        u32 actor = 0, holder = 0, yoshi = 0;
        int offFrames = 0;   // frames Mario could have been riding and wasn't
        int cooldown = 0;    // frames to leave alone after a ride start or an appearance
        bool shoot = false;  // B shoots Star Bits instead of the tongue
        u32 lastButtons = 0;
        u32 pointerCtl = 0;  // the StarPointerOnOffController
        // Backflip on Yoshi
        u32 flipMario = 0;   // a backflip asked for (Mario*), made on the next frame
        u64 flipStart = 0;   // VI frame it took off, 0 for none
        int flipLen = kFlipFrames;  // frames for the turn
        float flipSign = -1;        // -1 backwards (the backflip), +1 forwards (the ground pound's somersault)
        u32 flipYoshi = 0;   // Yoshi in calcAndSetBaseMtx
        float flipW[3][4] = {};  // this frame's turn about Yoshi's middle (world space)
        bool flipWValid = false;
        bool offFromAir = false; // fn_803B0E60 was called from Mario's in-air step
        bool longJump = false;   // the asked Z + A move is a long jump
        int pound = 0;           // ground pound frame (1..kPoundStall+1), 0 for none
        u64 slamAt = 0, landAt = 0;  // VI frames the slam was thrown down and it landed (0: not yet)
        u64 wallJumpAt = 0;      // VI frame of the last wall jump
        u32 getWallNorm = 0;     // Mario::getWallNorm
        u32 yoshiSensor = 0;
        u32 groundSensor = 0;    // what Yoshi stood on when the slam landed (its hit sensor)
        bool floorPending = false;
        u32 slamGround = 0;      // the last ground sensor under Yoshi during the slam  // the landing's floor message is still to be sent     // a hit sensor of Yoshi's (the one Mario messages every frame he rides)
        u32 movesButtons = 0;
        u32 switchButtons = 0;   // the power-up switcher: last frame's buttons
        u64 switchReady = 0;     // VI frame it may switch again
        int switchTo = -1;       // the power-up asked for (kSwitchForms), while the game is asked if Mario may change
        u32 rollingRock = 0;     // this scene's Rock Mario boulder (RollingRock), 0 for none yet
        GuestChain rockChain;    // making that boulder, as the stage loads
        int rockPhase = 0;       // 1: allocating it, 2: making it
        u32 marioIter[2] = {};   // Mario's placement entry (JMapInfoIter: JMapInfo*, index), what it's made with
        bool switcherRock = false;  // Rock came from the switcher (no item showed the boulder)
        bool switcherCloud = false; // Cloud came from the switcher: his clouds still to give
        u32 marioHolder = 0;     // this scene's MarioHolder (its resource flags: the forms the stage loaded)
        bool switching = false;  // the switcher's change is running: the game's power-up music is skipped (as brkirch's Gecko code does)
        u16 switcherMode = 0;    // the form the switcher gave: no timer while he keeps it (as the Gecko code)
        u64 rockRetry = 0;       // VI frame the boulder may be shown again
        u64 zTapAt = 0;         // VI frame of the last Z press on the ground while riding
        u32 lastActor = 0;       // the MarioActor in control
        std::vector<u32> hideForCostume;  // Mario's own power-up parts a costume replaces (cloud cap, Boo body)
        u32 flipActor = 0;   // MarioActor in calcAndSetBaseMtx
        // Power-ups taken while riding. Fire and Rainbow Star stay on Yoshi (the game would throw Mario
        // off and give him the power on foot); the foot ones (Bee, Spring, Boo, Cloud, Rock, Ice) are
        // Mario's on foot while Yoshi is put away.
        int power = kPowerNone;      // kPowerFire / kPowerStar
        int powerFrames = 0;
        bool footPower = false;
        bool yoshiHidden = false;    // Yoshi put away (hidden, sensors off) for a foot power
        bool stopBgm = false;        // the power's music to fade out
        u32 touchActor = 0;          // MarioActor whose mode reads 1 during Mario's touch attack (Star)
        u64 shakeSeen = ~0ull;
        bool firePending = false;    // a shake asked for a fireball
        // Stepping aside for something only Mario on foot can use (the Spin Drill): Mario gets off,
        // Yoshi is put away as for a foot power, and comes back once it is over.
        u32 shadowHidden = 0;        // Mario's shadow model, while it is hidden by us
        u32 asideAsk = 0;            // Mario* to take off Yoshi on the next frame
        bool aside = false;
        bool asideRush = false;      // Mario has taken it
        u32 asideItem = 0;           // the ItemDrill
        int asideFrames = 0;         // frames off Yoshi without it
    };
    auto st = std::make_shared<State>();
    st->getWallNorm = mSyms.addressOf("getWallNorm__5MarioCFv");
    auto addr = [this](const char* n) { return mSyms.addressOf(n); };
    const u32 control = addr("control__10MarioActorFv");
    const u32 onGround = addr("isOnGroundPlayer__2MRFv"), swimming = addr("isPlayerSwimming__2MRFv"), inRush = addr("isPlayerInRush__2MRFv");
    const u32 playerDead = addr("isPlayerDead__2MRFv"), demo = addr("isDemoActive__2MRFv"), isDead = addr("isDead__2MRFPC9LiveActor");
    const u32 talking = addr("isNormalTalking__2MRFv"), systemTalking = addr("isSystemTalking__2MRFv");
    const u32 rideable = addr("fn_8040FEE0");  // Yoshi: in a nerve he can be ridden from (waiting, walking about; 30 frames into hatching)
    const u32 rideStart = addr("fn_8040CC40"); // Yoshi: start being ridden
    const u32 appear = addr("fn_8041BA20");    // YoshiHolder: appear at a matrix (from an egg, here none)
    const u32 setPosition = addr("setPosition__2MRFP9LiveActorRCQ29JGeometry8TVec3<f>");
    const u32 normalPointer = addr("fn_804CD6A0");  // StarPointerOnOffController: on-foot setup (Star Bits allowed)
    const u32 tongueWait = addr("fn_8041DFD0");     // Yoshi's tongue, waiting for B
    const FuncSym* tongueFn = tongueWait ? mSyms.containing(tongueWait) : nullptr;
    if (!control || !onGround || !swimming || !inRush || !playerDead || !demo || !isDead || !talking || !systemTalking || !rideable || !rideStart || !appear || !setPosition || !normalPointer || !tongueFn) {
        log("[yoshi] playable Yoshi unavailable: a symbol was not found");
        return;
    }

    // Swimming as Yoshi. Ridden into water, Yoshi swims (the game has his swim animations, and
    // YoshiAnimator maps Mario's swim moves onto them), but MarioSwim asks
    // MarioModule::isPlayerModeYoshi in about twenty places and swims him its own way: he floats
    // back up and can't stay under. Playing Yoshi himself, the swim code is answered "not Yoshi"
    // (only for calls from MarioSwim's own code, 0x803F7590-0x804036D0), so he dives, stays under
    // and swims down like every other character, still ridden and drawn as Yoshi.
    // G2C_YOSHI_SWIM_RAW=1 (testing) leaves the game's Yoshi swimming as it is.
    {
        constexpr u32 kSwimStart = 0x803F7590, kSwimEnd = 0x804036D0;
        static const bool raw = std::getenv("G2C_YOSHI_SWIM_RAW") != nullptr;
        // Called about 476 times a frame, so hooked only while Yoshi is played (st->on, set as a scene
        // begins; the hook goes in or out at the next VI frame).
        hookWhile(
            "isPlayerModeYoshi__11MarioModuleCFv",
            [st](CpuContext& c) {
                if (!st->on || c.lr < kSwimStart || c.lr >= kSwimEnd) return false;
                c.gpr[3] = 0, c.pc = c.lr;
                return true;
            },
            [st] { return !raw && st->on; });
    }

    // Shells under water. A Koopa shell (JetTurtle) is grabbed through MarioActor's item handler:
    // fn_803CD0A0 asks MarioActor::isActionOk for the grab, which looks it up in the action table of
    // the player mode (+0x6F8), and Yoshi's forbids it. Playing Yoshi himself, while he swims, that
    // one question is asked with the normal mode's table (the mode reads 0 for the call and is put
    // back to 10 when it returns), so he takes the shell and swims with it as the others do
    // (the game has Yoshi's animations for it: YoshiSwimFlutterboard...).
    {
        constexpr u32 kGrabCheck = 0x803CD118;  // return address of the isActionOk call in fn_803CD0A0
        hook("start__9MarioSwimFv", [st](CpuContext&) {
            st->swimming = true;
            return false;
        });
        hook("close__9MarioSwimFv", [st](CpuContext&) {
            st->swimming = false;
            return false;
        });
        hook("isActionOk__10MarioActorCFPCc", [this, st](CpuContext& c) {
            if (!st->on || !st->swimming || c.lr != kGrabCheck || !mMem->isMapped(c.gpr[3] + 0x10, 4)) return false;
            const u32 actor = mMem->read32(c.gpr[3] + 0x10);
            if (!mMem->isMapped(actor + kMarioPlayerMode, 2) || mMem->read16(actor + kMarioPlayerMode) != kModeYoshi) return false;
            mMem->write16(actor + kMarioPlayerMode, kModeNormal);
            st->actionActor = actor;
            return false;
        });
        hookAfter(
            "isActionOk__10MarioActorCFPCc",
            [this, st](CpuContext&) {
                if (st->actionActor) mMem->write16(st->actionActor + kMarioPlayerMode, kModeYoshi), st->actionActor = 0;
            },
            [st] { return st->actionActor != 0; });
    }

    // Rock Mario rolls inside a boulder of the stage's (a RollingRock named "Iwa Mario", his rush actor),
    // which each Rock Mushroom makes with itself. Which ones the scene has, for the switcher (below).
    if (kPowerUpSwitcher) {
        hook("__ct__9GameSceneFv", [st](CpuContext&) {
            st->rollingRock = 0, st->rockChain = GuestChain{}, st->rockPhase = 0, st->marioIter[0] = st->marioIter[1] = 0;
            st->switcherRock = false, st->switcherCloud = false, st->rockRetry = 0;
            return false;
        });
        hook("__ct__11RollingRockFPCc", [st](CpuContext& c) {
            st->rollingRock = c.gpr[3];
            return false;
        });
        // With the switcher on, a stage without a Rock Mushroom gets a boulder of its own, made as the
        // item makes its: placed in the main zone, left hidden (shown when the switcher makes Mario Rock).
        // Made as the stage loads, after its placement (MarioActor::initAfterPlacement): its archive
        // can only be read in then (mid-play the game waits for a load that never starts). Its init
        // reads its placement entry with no check (an empty one faults): it gets Mario's.
        hook("init__10MarioActorFRC12JMapInfoIter", [this, st](CpuContext& c) {
            if (mMem->isMapped(c.gpr[4], 8)) st->marioIter[0] = mMem->read32(c.gpr[4]), st->marioIter[1] = mMem->read32(c.gpr[4] + 4);
            return false;
        });
        const u32 afterPlacement = mSyms.addressOf("initAfterPlacement__10MarioActorFv");
        hook("initAfterPlacement__10MarioActorFv", [this, st, rockNameOk, afterPlacement](CpuContext& c) {
            static const u32 alloc = mSyms.addressOf("__nw__FUl"), rockCt = mSyms.addressOf("__ct__11RollingRockFPCc");
            static const u32 rockInit = mSyms.addressOf("init__11RollingRockFRC12JMapInfoIter");
            static const u32 setZone = mSyms.addressOf("setCurrentPlacementZoneId__2MRFl"), clearZone = mSyms.addressOf("clearCurrentPlacementZoneId__2MRFv");
            if (st->rockChain.running) {
                if (st->rockChain.step(c, afterPlacement)) return true;
                const u32 rock = st->rockPhase != 1 || st->rockChain.results.empty() ? 0 : st->rockChain.results[0];
                if (st->rockPhase == 1 && rock) {
                    st->rockPhase = 2;
                    log("[powerup] a boulder for Rock (the stage has no Rock Mushroom)");
                    mMem->write32(kRockIter, st->marioIter[0]), mMem->write32(kRockIter + 4, st->marioIter[1]);
                    st->rockChain.start({{setZone, {0}}, {rockCt, {rock, kRollingRockName}}, {rockInit, {rock, kRockIter}}, {clearZone}});
                    return st->rockChain.step(c, afterPlacement);
                }
                st->rockPhase = 0;
                return false;
            }
            // Cloud Mario's cloud platforms too (a SpinCloudBlockGroup, which a stage with a Cloud Flower
            // makes as it loads; made again it's left as it is): made mid-play it would never run (no
            // platform when he spins), as nothing made after the stage loads joins its update lists.
            static const u32 cloudGroup = mSyms.addressOf("createSpinCloudBlockGroup__2MRFv");
            if (!qolValue(Qol::PowerUps) || coopNet->active() || phase.load() != static_cast<int>(GamePhase::InGame) || !setZone || !clearZone) return false;
            const bool needRock = !st->rollingRock && st->marioIter[0] && rockNameOk() && alloc && rockCt && rockInit;
            if (!needRock && !cloudGroup) return false;
            std::vector<GuestChain::Call> calls;
            if (needRock) calls.push_back({alloc, {kRollingRockSize}});  // (first: its result is the boulder)
            if (cloudGroup) calls.insert(calls.end(), {{setZone, {0}}, {cloudGroup}, {clearZone}});
            st->rockPhase = needRock ? 1 : 3;
            st->rockChain.start(std::move(calls));
            return st->rockChain.step(c, afterPlacement);
        });
        // brkirch's Gecko code: the switcher's forms start no music of their own (the Flying star's
        // stage BGM was never undone, and sped up as its timer ran out) ...
        for (const char* bgm : {"startSubBGM__2MRFPCcb", "startStageBGM__2MRFPCcb", "startPlayFireMorphBGM__2MRFv"})
            hook(bgm, [this, st, bgm](CpuContext& c) {
                if (!st->switching) return false;
                log(std::string("[powerup] its music skipped: ") + bgm);
                c.pc = c.lr;
                return true;
            });
        // ... and keep theirs with no timer: MarioActor's power-up timer (fn_803CBC50 counts +0x700 down to
        // 0, then makes him Normal) is put back up each frame while he is still the switcher's form.
        hook("fn_803CBC50", [this, st](CpuContext& c) {
            if (!st->switcherMode || !mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2) || !mMem->isMapped(c.gpr[3] + kMarioPowerTimer, 2)) return false;
            if (mMem->read16(c.gpr[3] + kMarioPlayerMode) != st->switcherMode) st->switcherMode = 0;
            else if (const u16 t = mMem->read16(c.gpr[3] + kMarioPowerTimer); t && t < 0xFFFF) mMem->write16(c.gpr[3] + kMarioPowerTimer, t + 1);
            return false;
        });
    }

    // A new scene (MarioHolder is made with it): ask for Yoshi's resources.
    hookAfter("__ct__11MarioHolderFv", [this, st, iceReady](CpuContext& c) {
        // (G2C_YOSHI_ANY=1, testing: any character gets Yoshi the same way)
        static const bool anyone = std::getenv("G2C_YOSHI_ANY") != nullptr;
        st->on = anyone || qolValue(Qol::Character) == static_cast<int>(Character::Yoshi);
        st->chain = GuestChain{}, st->stage = 0, st->offFrames = 0, st->cooldown = 0, st->pointerCtl = 0;
        st->flipMario = 0, st->flipStart = 0, st->flipWValid = false;
        st->hideForCostume.clear();
        st->power = kPowerNone, st->powerFrames = 0, st->footPower = false, st->firePending = false;
        st->yoshiHidden = false, st->stopBgm = false, st->touchActor = 0, st->shakeSeen = ~0ull;
        st->shadowHidden = 0, st->yoshiSensor = 0, st->groundSensor = 0, st->floorPending = false;
        st->asideAsk = 0, st->aside = false, st->asideRush = false, st->asideFrames = 0, st->asideItem = 0;
        yoshiTint = 0;
        if (st->on && mMem->isMapped(c.gpr[3] + kResourceYoshi, 1)) mMem->write8(c.gpr[3] + kResourceYoshi, 1);
        // Yoshi's death poses. The game's two tables of Yoshi animations (action name -> file, 337
        // entries of 16 bytes) name files for a death that Yoshi.arc doesn't have (YoshiDieFire,
        // YoshiDieElectric, YoshiDieSit, YoshiDieOver, YoshiDieUnder, YoshiDieBury, YoshiDieSwimEvent):
        // the game takes Mario off Yoshi before he can die, so it never plays them, and a played Yoshi
        // died standing as he was. Those entries now name files he does have, picked from the ones
        // the tables already name elsewhere: the shocked fall for electricity
        // (YoshiDamageElectricDisappear), YoshiDieEvent for the swimming race, and for the rest the
        // hop and fall flat of YoshiDamageFireDisappear (it has no flames of its own).
        // (G2C_YOSHI_DIE=<file>, testing: that file for all of them.)
        if (static bool done = false; st->on && !done) {
            done = true;
            static const char* force = std::getenv("G2C_YOSHI_DIE");
            for (const u32 table : {0x806D45D0u, 0x806E2490u}) {
                if (!mMem->isMapped(table, 337 * 16)) continue;
                std::map<std::string, u32> have;
                for (u32 e = table; e < table + 337 * 16; e += 16)
                    if (const u32 f = mMem->read32(e + 4); f && mMem->isMapped(f, 4)) have[guest_string(*mMem, f, 48)] = f;
                int n = 0;
                for (u32 e = table; e < table + 337 * 16; e += 16) {
                    const u32 f = mMem->read32(e + 4);
                    if (!f || !mMem->isMapped(f, 4)) continue;
                    const std::string name = guest_string(*mMem, f, 48);
                    if (name.rfind("YoshiDie", 0) != 0 || name == "YoshiDieEvent") continue;
                    const std::string to = force ? force : name == "YoshiDieElectric" ? "YoshiDamageElectricDisappear" : name == "YoshiDieSwimEvent" ? "YoshiDieEvent" : "YoshiDamageFireDisappear";
                    if (const auto it = have.find(to); it != have.end()) mMem->write32(e + 4, it->second), n++;
                }
                log("[yoshi] death poses: " + std::to_string(n) + " entries");
            }
        }
        st->switchTo = -1, st->switchReady = 0;
        st->marioHolder = c.gpr[3], st->switching = false, st->switcherMode = 0;
        // The power-up switcher (below): every form's resources, as each item asks for its own. Solo
        // only: hosting or joined, it's off.
        if (kPowerUpSwitcher && qolValue(Qol::PowerUps) && !coopNet->active()) {
            for (const SwitchForm& f : kSwitchForms)
                if (f.resource && (f.mode != kModeIce || iceReady()) && mMem->isMapped(c.gpr[3] + f.resource, 1)) mMem->write8(c.gpr[3] + f.resource, 1);
            if (iceReady() && discHasFile("ObjectData/MarioFreezeIce.arc") && mMem->isMapped(c.gpr[3] + 0x25, 1)) mMem->write8(c.gpr[3] + 0x25, 1);
        }
        // G2C_TEST_MODE (testing, below): that power-up's resources too, as the item in a stage asks
        // for them (MR::enablePlayerResource*: MarioHolder +0x18 Bee, +0x19 Hopper, +0x1A Fire,
        // +0x1B Ice, +0x1C Invincible, +0x1D Teresa, +0x22 Cloud, +0x23 Rock).
        if (const char* tm = std::getenv("G2C_TEST_MODE")) {
            static const std::pair<const char*, u32> kFlag[] = {{"Bee", 0x18}, {"Hopper", 0x19}, {"Fire", 0x1A}, {"Ice", 0x1B},
                                                                {"Invincible", 0x1C}, {"Teresa", 0x1D}, {"Cloud", 0x22}, {"Rock", 0x23}};
            const std::string list = std::string(",") + tm;
            for (const auto& [name, off] : kFlag)
                if (list.find(std::string(",") + name + "@") != std::string::npos && mMem->isMapped(c.gpr[3] + off, 1)) mMem->write8(c.gpr[3] + off, 1);
        }
    });

    auto modelOf = [this](u32 actor) -> u32 {
        if (!mMem->isMapped(actor + kActorModelManager, 4)) return 0;
        const u32 mm = mMem->read32(actor + kActorModelManager);
        if (!mMem->isMapped(mm + kMmModel, 4)) return 0;
        const u32 xp = mMem->read32(mm + kMmXanime);
        return xp && mMem->isMapped(xp, 4) ? mMem->read32(xp) : mMem->read32(mm + kMmModel);
    };

    // A held shell is placed from Mario's hand animation and his base matrix, which riding is Yoshi's
    // saddle. Mario's own base matrix pitches forward 90 degrees as he swims, but Yoshi's stays upright
    // (his swim animation lays his body down), so the shell stood on end in front of him. Playing
    // Yoshi, the held shell (remembered from MarioActor::receiveMsgTaken: the sender's host, when it
    // is a JetTurtle) gets that pitch: right after its LiveActor::calcAndSetBaseMtx, its model's
    // rotation is turned 90 degrees about Yoshi's side axis, front to up, dome up as Mario holds it (its
    // position stays where the game puts it).
    {
        constexpr u32 kJetTurtleVtable = 0x806A3B38;
        hook("receiveMsgTaken__10MarioActorFP9HitSensorP9HitSensor", [this, st](CpuContext& c) {
            if (!st->on || !mMem->isMapped(c.gpr[4] + 0x24, 4)) return false;
            const u32 host = mMem->read32(c.gpr[4] + 0x24);
            if (mMem->isMapped(host, 4) && mMem->read32(host) == kJetTurtleVtable) st->heldShell = host;
            return false;
        });
        hook("calcAndSetBaseMtx__9LiveActorFv", [st](CpuContext& c) {
            if (st->heldShell && c.gpr[3] == st->heldShell) st->shellNow = c.gpr[3];
            return false;
        });
        hookAfter(
            "calcAndSetBaseMtx__9LiveActorFv",
            [this, st, modelOf](CpuContext&) {
                const u32 shell = st->shellNow;
                st->shellNow = 0;
                const u32 actor = st->lastActor;
                const u32 holder = actor && mMem->isMapped(actor + kMarioYoshiHolder, 4) ? mMem->read32(actor + kMarioYoshiHolder) : 0;
                const u32 yoshi = holder && mMem->isMapped(holder + kHolderYoshi, 4) ? mMem->read32(holder + kHolderYoshi) : 0;
                const bool riding = actor && mMem->isMapped(actor + kMarioPlayerMode, 2) && mMem->read16(actor + kMarioPlayerMode) == kModeYoshi;
                const u32 sm = modelOf(shell), ym = yoshi ? modelOf(yoshi) : 0;
                if (!st->swimming || !riding || !sm || !ym || !mMem->isMapped(sm + kModelBaseMtx, 48) || !mMem->isMapped(ym + kModelBaseMtx, 48)) {
                    if (!st->swimming || !riding) st->heldShell = 0;
                    return;
                }
                float d2 = 0;
                for (u32 r = 0; r < 3; r++) {
                    const float d = mMem->read_f32(sm + kModelBaseMtx + r * 16 + 12) - mMem->read_f32(ym + kModelBaseMtx + r * 16 + 12);
                    d2 += d * d;
                }
                if (d2 > 400.0f * 400.0f) {  // let go of (thrown, dropped)
                    st->heldShell = 0;
                    return;
                }
                // Rodrigues: each column of the shell's rotation turned -90 degrees about Yoshi's side
                // axis (his model's X column), which takes his front to his up: dome up, as Mario holds it.
                float ax[3], m[3][3];
                for (u32 r = 0; r < 3; r++) ax[r] = mMem->read_f32(ym + kModelBaseMtx + r * 16);
                const float len = std::sqrt(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]);
                if (len < 1e-4f) return;
                for (float& a : ax) a /= len;
                for (u32 r = 0; r < 3; r++)
                    for (u32 k = 0; k < 3; k++) m[r][k] = mMem->read_f32(sm + kModelBaseMtx + r * 16 + k * 4);
                for (u32 k = 0; k < 3; k++) {
                    const float v[3] = {m[0][k], m[1][k], m[2][k]};
                    const float dot = ax[0] * v[0] + ax[1] * v[1] + ax[2] * v[2];
                    const float cr[3] = {ax[1] * v[2] - ax[2] * v[1], ax[2] * v[0] - ax[0] * v[2], ax[0] * v[1] - ax[1] * v[0]};
                    for (u32 r = 0; r < 3; r++) mMem->write_f32(sm + kModelBaseMtx + r * 16 + k * 4, -cr[r] + ax[r] * dot);  // cos -90 = 0, sin -90 = -1
                }
            },
            [st] { return st->shellNow != 0; });
    }

    // Each frame, before Mario's control: get back on Yoshi when Mario can.
    const u32 forceJump = addr("tryForceJumpDelay__5MarioFRCQ29JGeometry8TVec3<f>");
    const u32 getOff = addr("fn_803B0EF0");  // Mario: get off Yoshi
    hook("control__10MarioActorFv", [=, this](CpuContext& c) {
        // Yoshi's extra moves (any character riding him): the up and front axes of Mario's model.
        auto axes = [this, &modelOf](u32 a, float* up, float* front) {
            const u32 model = modelOf(a);
            if (!model || !mMem->isMapped(model + kModelBaseMtx, 0x30)) return false;
            for (int r = 0; r < 3; r++) {
                up[r] = std::bit_cast<float>(mMem->read32(model + kModelBaseMtx + r * 16 + 4));
                front[r] = std::bit_cast<float>(mMem->read32(model + kModelBaseMtx + r * 16 + 8));
            }
            for (float* v : {up, front}) {
                const float l = std::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
                if (l < 1e-6f) return false;
                v[0] /= l, v[1] /= l, v[2] /= l;
            }
            return true;
        };
        auto throwMario = [this, forceJump](u32 mario, const float* v) {
            for (int r = 0; r < 3; r++) mMem->write32(kFlipVec + r * 4, std::bit_cast<u32>(v[r]));
            return std::vector<GuestChain::Call>{{forceJump, {mario, kFlipVec}}};
        };
        st->lastActor = c.gpr[3];
        // A costume character's power-ups: Mario's Boo body (with his cap) and his cloud cap aren't
        // shown; the costume wears the power-up's colours instead (character_looks.cpp).
        static const u32 hideModel = mSyms.addressOf("hideModel__2MRFP9LiveActor");
        if (!st->chain.running && hideModel && characterInfo(qolValue(Qol::Character)).costume) {
            for (const u32 part : st->hideForCostume)
                if (mMem->isMapped(part + 0x72, 1) && mMem->read8(part + 0x72) == 0) {  // LiveActor: model shown
                    st->stage = 5;
                    st->chain.start({{hideModel, {part}}});
                    return st->chain.step(c, control);
                }
        }
        // Mario's own shadow (his shadow model, MarioActor +0xF04: a hull of his shape and size) is
        // hidden while it would be wrong: under a costume, which casts its own (character_looks.cpp),
        // and playing Yoshi while riding, when Mario isn't seen and Yoshi casts his.
        if (!st->chain.running && mMem->isMapped(c.gpr[3] + kMarioShadowModel, 4) && mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2)) {
            static const u32 showModel = mSyms.addressOf("showModel__2MRFP9LiveActor");
            const u32 shadow = mMem->read32(c.gpr[3] + kMarioShadowModel);
            const bool riding = mMem->read16(c.gpr[3] + kMarioPlayerMode) == kModeYoshi;
            const bool want = costumeShadowSize(static_cast<Character>(qolValue(Qol::Character))) != nullptr || (st->on && riding);
            if (shadow && mMem->isMapped(shadow, 4) && hideModel && showModel && want != (st->shadowHidden == shadow)) {
                st->shadowHidden = want ? shadow : 0;
                st->stage = 5;
                st->chain.start({{want ? hideModel : showModel, {shadow}}});
                return st->chain.step(c, control);
            }
        }
        // G2C_TEST_DAMAGE=<VI frame> (testing): an enemy's hit on Mario's body sensor at that frame
        // (G2C_TEST_DAMAGE_EVERY=<frames>: and again every so many frames after it, G2C_TEST_DAMAGE_COUNT=<n> times in all).
        static const u64 damageAt = std::getenv("G2C_TEST_DAMAGE") ? std::strtoull(std::getenv("G2C_TEST_DAMAGE"), nullptr, 10) : 0;
        if (damageAt && !st->chain.running) {
            static u64 at = damageAt;
            static const u64 every = std::getenv("G2C_TEST_DAMAGE_EVERY") ? std::strtoull(std::getenv("G2C_TEST_DAMAGE_EVERY"), nullptr, 10) : 0;
            static const u32 getSensor = mSyms.addressOf("getSensor__9LiveActorCFPCc"), attack = mSyms.addressOf("sendMsgEnemyAttack__2MRFP9HitSensorP9HitSensor");
            if (mMmio.viFrames() >= at && getSensor && attack) {
                const char* body = "Body";
                for (u32 q = 0; q < 5; q++) mMem->write8(0x80002B60 + q, static_cast<u8>(body[q]));
                static int left = std::getenv("G2C_TEST_DAMAGE_COUNT") ? std::atoi(std::getenv("G2C_TEST_DAMAGE_COUNT")) : 1 << 30;
                at = every && --left > 0 ? at + every : ~0ull, st->stage = 4;
                st->chain.start({{getSensor, {c.gpr[3], 0x80002B60}}});
                return st->chain.step(c, control);
            }
        }
        // G2C_TEST_MODE=<Bee|Hopper|Teresa|Ice|Fire|Cloud|Rock|Invincible|Normal>@<VI frame or seconds>,... (testing):
        // those power-ups at those frames, in order (MR::changePlayerMode<name>).
        if (const char* tm = std::getenv("G2C_TEST_MODE"); tm && !st->chain.running) {
            static std::size_t next = 0;
            const std::string list = tm;
            std::size_t at = 0;
            for (std::size_t i = 0; i < next && at != std::string::npos; i++) at = list.find(',', at) == std::string::npos ? std::string::npos : list.find(',', at) + 1;
            if (at != std::string::npos && at < list.size()) {
                const std::size_t end = list.find(',', at);
                const std::string item = list.substr(at, end == std::string::npos ? std::string::npos : end - at);
                const std::size_t a2 = item.find('@');
                // (<n>s: n seconds after the process started, the clock G2C_SCREENSHOTS uses, rather than a VI frame)
                char* unit = nullptr;
                const double when = a2 == std::string::npos ? 0 : std::strtod(item.c_str() + a2 + 1, &unit);
                const bool due = unit && *unit == 's' ? std::chrono::duration<double>(std::chrono::steady_clock::now() - kProcessStart).count() >= when
                                                      : mMmio.viFrames() >= static_cast<u64>(when);
                if (a2 != std::string::npos && due) {
                    next++;
                    const u32 fn = mSyms.addressOf("changePlayerMode" + item.substr(0, a2) + "__2MRFv");
                    if (fn) {
                        log("[yoshi] test power-up " + item.substr(0, a2));
                        st->stage = 5;
                        st->chain.start({{fn}});
                        return st->chain.step(c, control);
                    }
                }
            }
        }
        // Rock from the switcher: the boulder he rolls in is shown, as the Rock Mushroom shows its when
        // taken. Its waiting part follows Rock Mario and starts the roll when he spins, and stops for good
        // the first frame it sees him not Rock, so it's shown only once he is (and again if it stopped).
        // Moved onto him first: far from the camera it would be clipped before it ever ran.
        if (kPowerUpSwitcher && st->switcherRock && !st->chain.running) {
            const u32 rock = st->rollingRock;
            const u32 state = rock && mMem->isMapped(rock + 0x98, 4) ? mMem->read32(rock + 0x98) : 0;
            if (mMem->read16(c.gpr[3] + kMarioPlayerMode) != kModeRock) {
                if (mMmio.viFrames() >= st->switchReady) st->switcherRock = false;  // (not before the change has had its frames)
            } else if (state && mMem->isMapped(state + 8, 1) && mMem->read8(state + 8) != 0 && mMmio.viFrames() >= st->rockRetry) {
                static const u32 playerPos = mSyms.addressOf("getPlayerPos__2MRFv"), resetPos = mSyms.addressOf("resetPosition__2MRFP9LiveActorRCQ29JGeometry8TVec3<f>");
                static const u32 appear = mSyms.addressOf("makeActorAppeared__11RollingRockFv");
                st->rockRetry = mMmio.viFrames() + 30;
                if (playerPos && resetPos && appear) {
                    log("[powerup] Rock's boulder shown at VI " + std::to_string(mMmio.viFrames()));
                    st->stage = 5;
                    st->chain.start({{playerPos}, {resetPos, {rock, GuestChain::chainResult(0)}}, {appear, {rock}}});
                    return st->chain.step(c, control);
                }
            }
        }
        // Cloud from the switcher: his three clouds (the puffs he makes platforms of) are given, as the
        // Cloud Flower gives them the frame after it changes him (fn_8030B200: fills the stage's
        // SpinCloudBlockGroup up to 3; it only does once he is Cloud). Without them a spin makes none.
        if (kPowerUpSwitcher && st->switcherCloud && !st->chain.running) {
            static const u32 giveClouds = mSyms.addressOf("fn_8030B200");
            if (mMem->read16(c.gpr[3] + kMarioPlayerMode) != kModeCloud) {
                if (mMmio.viFrames() >= st->switchReady) st->switcherCloud = false;
            } else {
                st->switcherCloud = false;
                if (giveClouds) {
                    log("[powerup] Cloud's clouds given");
                    st->stage = 5;
                    st->chain.start({{giveClouds}});
                    return st->chain.step(c, control);
                }
            }
        }
        // The power-up switcher (test builds' Settings > Gameplay, off by default; the host's choice in co-op): 2
        // steps forward and 1 back through kSwitchForms. The game is asked first whether Mario may
        // change now (not launching, dying, in a cutscene or a talk); then the change is the item's
        // own. Another form (Flying, Yoshi on foot's) goes back to Normal first; riding Yoshi keeps
        // 1 and 2 for him.
        {
            const u32 buttons = mPrevButtons, pressed = buttons & ~st->switchButtons;
            st->switchButtons = buttons;
            const u32 step = pressed & (kButton1 | kButton2);
            const bool usable = kPowerUpSwitcher && qolValue(Qol::PowerUps) && !coopNet->active() && mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2) && mMem->read16(c.gpr[3] + kMarioPlayerMode) != kModeYoshi;
            const u16 mode = usable ? mMem->read16(c.gpr[3] + kMarioPlayerMode) : 0;
            constexpr int n = static_cast<int>(std::size(kSwitchForms));
            // Forms whose files this stage didn't load (the switcher turned on mid-stage) are skipped, as in brkirch's
            // Gecko code: their objects were never made (Bee's change then read a null one, a player's crash).
            const auto skip = [&](const SwitchForm& f) {
                return (f.mode == kModeIce && (!iceReady() || st->on)) || (f.mode == kModeFoo && st->on) ||
                       (f.resource && (!st->marioHolder || !mMem->isMapped(st->marioHolder + f.resource, 1) || !mMem->read8(st->marioHolder + f.resource)));
            };
            u32 modes = 0;
            if (usable)
                for (const SwitchForm& f : kSwitchForms)
                    if (!skip(f)) modes |= 1u << f.mode;
            gPowerUpModes = modes;
            if (usable) gPowerUpNow = mode, gPowerUpTick = mMmio.viFrames();
            // A form picked on the power-up bar goes the same way as a button step.
            const int pick = gPowerUpPick.exchange(-1);
            int pickTo = -1;
            if (usable && pick >= 0 && pick != mode)
                for (int i = 0; i < n; i++)
                    if (kSwitchForms[i].mode == pick && !skip(kSwitchForms[i])) pickTo = i;
            if (kPowerUpSwitcher && ((step && step != (kButton1 | kButton2)) || pickTo >= 0) && !st->chain.running && usable && mMmio.viFrames() >= st->switchReady) {
                int at = -1;
                for (int i = 0; i < n; i++)
                    if (kSwitchForms[i].mode == mode) at = i;
                int to = at < 0 ? 0 : at;
                if (pickTo >= 0)
                    to = pickTo;
                else if (at >= 0)
                    do to = (to + (step == kButton2 ? 1 : n - 1)) % n;
                    while (skip(kSwitchForms[to]));
                st->switchTo = to;
                static const std::vector<u32> checks = [this] {
                    std::vector<u32> v;
                    for (const char* f : {"isPlayerInRush__2MRFv", "isPlayerDead__2MRFv", "isDemoActive__2MRFv", "isNormalTalking__2MRFv", "isSystemTalking__2MRFv"})
                        if (const u32 a = mSyms.addressOf(f)) v.push_back(a);
                    return v;
                }();
                std::vector<GuestChain::Call> calls;
                for (const u32 f : checks) calls.push_back({f});
                st->stage = 20;
                st->chain.start(std::move(calls));
                return st->chain.step(c, control);
            }
        }
        if (st->chain.running && st->stage == 20) {
            if (st->chain.step(c, control)) return true;
            st->stage = 0;
            const bool busy = std::any_of(st->chain.results.begin(), st->chain.results.end(), [](u32 r) { return (r & 0xFF) != 0; });
            const SwitchForm& to = kSwitchForms[std::clamp(st->switchTo, 0, static_cast<int>(std::size(kSwitchForms)) - 1)];
            const u16 from = mMem->read16(c.gpr[3] + kMarioPlayerMode);
            st->switchTo = -1;
            static const u32 cloudGroup = mSyms.addressOf("createSpinCloudBlockGroup__2MRFv"), systemSe = mSyms.addressOf("startSystemSE__2MRFPCcll");
            static const u32 setZone = mSyms.addressOf("setCurrentPlacementZoneId__2MRFl"), clearZone = mSyms.addressOf("clearCurrentPlacementZoneId__2MRFv");
            const u32 fn = mSyms.addressOf(to.change);
            if (busy || !fn || !setZone || !clearZone) {
                st->switchReady = mMmio.viFrames() + 10;
            } else {
                log(std::string("[powerup] ") + to.name);
                st->switchReady = mMmio.viFrames() + 30;
                // Cloud's exit clears the stage's cloud platforms (its SpinCloudBlockGroup), made as the stage
                // loads (above); if it wasn't (the switcher turned on mid-stage), made here when Cloud is either
                // side (they won't work then, but leaving Cloud is safe). In the stage's main zone, as its placement would: after placement the zone
                // is cleared to -1, and their collision then took the word before the zone list as its zone
                // (a fault in Yoshi Star Galaxy, a player's crash report).
                std::vector<GuestChain::Call> calls;
                if (cloudGroup && (from == kModeCloud || to.mode == kModeCloud)) calls.insert(calls.end(), {{setZone, {0}}, {cloudGroup}, {clearZone}});
                calls.push_back({fn});
                if (systemSe && to.mode != kModeCloud) calls.push_back({systemSe, {kPowerUpSe, 0xFFFFFFFFu, 0xFFFFFFFFu}});
                st->switcherCloud = to.mode == kModeCloud && cloudGroup;
                st->switcherRock = to.mode == kModeRock, st->rockRetry = mMmio.viFrames() + 60;  // (after his change: during it the boulder gives up)
                st->switching = true, st->switcherMode = to.mode;
                st->stage = 5;
                st->chain.start(std::move(calls));
                return st->chain.step(c, control);
            }
        }
        // G2C_CALL=<VI frame>:<symbol>[:<r4 argument>] (testing): calls that function once at that
        // frame, with r3 = 1 (or the argument as r3 when no r4 is wanted: <symbol>:=<value>).
        if (const char* call = std::getenv("G2C_CALL"); call && !st->chain.running) {
            static bool done = false;
            const std::string spec = call;
            const std::size_t c1 = spec.find(':'), c2 = c1 == std::string::npos ? c1 : spec.find(':', c1 + 1);
            if (!done && c1 != std::string::npos && mMmio.viFrames() >= std::strtoull(call, nullptr, 10)) {
                done = true;
                const std::string name = spec.substr(c1 + 1, c2 == std::string::npos ? std::string::npos : c2 - c1 - 1);
                const u32 arg = c2 == std::string::npos ? 1 : static_cast<u32>(std::strtol(spec.c_str() + c2 + 1, nullptr, 0));
                if (const u32 fn = mSyms.addressOf(name)) {
                    log("[test] call " + name);
                    st->stage = 5;
                    // (G2C_CALL_ARGS=<hex>,<hex>,...: those arguments instead)
                    GuestChain::Call one{fn, {arg}};
                    std::size_t na = 0;
                    if (const char* e = std::getenv("G2C_CALL_ARGS")) {
                        for (const char* q = e; *q;) {
                            char* end = nullptr;
                            if (na < 7) one.a[na++] = static_cast<u32>(std::strtoul(q, &end, 16));
                            else break;
                            q = *end ? end + 1 : end;
                        }
                    }
                    st->chain.start({one});
                    return st->chain.step(c, control);
                }
            }
        }
        if (st->chain.running && st->stage == 4) {
            if (st->chain.step(c, control)) return true;
            // G2C_TEST_DAMAGE_KIND=fire|electric|freeze|strong|explosion (testing): that kind of hit
            static const char* kind = std::getenv("G2C_TEST_DAMAGE_KIND");
            static const u32 attack = mSyms.addressOf(!kind ? "sendMsgEnemyAttack__2MRFP9HitSensorP9HitSensor"
                                                      : std::string(kind) == "fire" ? "sendMsgEnemyAttackFire__2MRFP9HitSensorP9HitSensor"
                                                      : std::string(kind) == "electric" ? "sendMsgEnemyAttackElectric__2MRFP9HitSensorP9HitSensor"
                                                      : std::string(kind) == "strong" ? "sendMsgEnemyAttackStrong__2MRFP9HitSensorP9HitSensor"
                                                      : std::string(kind) == "explosion" ? "sendMsgEnemyAttackExplosion__2MRFP9HitSensorP9HitSensor"
                                                      : "sendMsgEnemyAttackFreeze__2MRFP9HitSensorP9HitSensor");
            const u32 sensor = st->chain.results.empty() ? 0 : st->chain.results[0];
            st->stage = 5;
            if (sensor) {
                log("[yoshi] test damage");
                st->chain.start({{attack, {sensor, sensor}}});
                return st->chain.step(c, control);
            }
        }
        if (st->chain.running && st->stage == 5) {
            if (st->chain.step(c, control)) return true;
            st->stage = 0;
            st->switching = false;
        }
        // G2C_TRACK_SCREEN=<n> (testing): every n VI frames, where Mario's middle (60 units above his
        // feet, along the model's up axis) is on screen (MR::calcScreenPosition), logged as
        // "[track] <vi> <x> <y>", so tests can crop frame dumps around the character.
        if (static const int trackEvery = std::getenv("G2C_TRACK_SCREEN") ? std::atoi(std::getenv("G2C_TRACK_SCREEN")) : 0; trackEvery > 0) {
            static const u32 screenPos = mSyms.addressOf("calcScreenPosition__2MRFPQ29JGeometry8TVec2<f>RCQ29JGeometry8TVec3<f>");
            constexpr u32 kTrackIn = 0x80002C00, kTrackOut = 0x80002C10;
            if (st->chain.running && st->stage == 7) {
                if (st->chain.step(c, control)) return true;
                st->stage = 0;
                char b[96];
                std::snprintf(b, sizeof b, "[track] %llu %.1f %.1f", static_cast<unsigned long long>(mMmio.viFrames()), mMem->read_f32(kTrackOut), mMem->read_f32(kTrackOut + 4));
                log(b);
            } else if (!st->chain.running && screenPos && mMmio.viFrames() % trackEvery == 0) {
                const u32 model = modelOf(c.gpr[3]);
                if (model && mMem->isMapped(model + kModelBaseMtx, 0x30)) {
                    for (int r = 0; r < 3; r++) {
                        const float up = std::bit_cast<float>(mMem->read32(model + kModelBaseMtx + r * 16 + 4));
                        const float at = std::bit_cast<float>(mMem->read32(model + kModelBaseMtx + r * 16 + 12));
                        mMem->write32(kTrackIn + r * 4, std::bit_cast<u32>(at + up * 60));
                    }
                    st->stage = 7;
                    st->chain.start({{screenPos, {kTrackOut, kTrackIn}}});
                    return st->chain.step(c, control);
                }
            }
        }
        if (!st->chain.running && st->on && forceJump && mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2)) {  // playing Yoshi: his extra moves
            const u32 a = c.gpr[3], mario = mMem->read32(a + kMarioMario);
            const bool riding = mMem->read16(a + kMarioPlayerMode) == kModeYoshi;
            const bool inAir = mMem->isMapped(mario + kMarioFlags, 4) && (mMem->read32(mario + kMarioFlags) >> 31) != 0;
            const u32 buttons = mPrevButtons, pressed = buttons & ~st->movesButtons;
            st->movesButtons = buttons;
            // What Yoshi stands on during a slam (his collision binder's ground sensor, Yoshi +0x60 ->
            // +0x44, which MR::getGroundSensor reads): set only on the frames he touches it, so the
            // latest one is kept for the landing's floor message.
            if (st->slamAt) {
                const u32 holder = mMem->isMapped(a + kMarioYoshiHolder, 4) ? mMem->read32(a + kMarioYoshiHolder) : 0;
                const u32 yo = holder && mMem->isMapped(holder, 4) ? mMem->read32(holder + kHolderYoshi) : 0;
                const u32 binder = yo && mMem->isMapped(yo + 0x60, 4) ? mMem->read32(yo + 0x60) : 0;
                const u32 gs = binder && mMem->isMapped(binder + 0x44, 4) ? mMem->read32(binder + 0x44) : 0;
                if (gs && mMem->isMapped(gs + 0x24, 4)) st->slamGround = gs;
            }
            float up[3], front[3], v[3];
            std::vector<GuestChain::Call> act;
            if (st->flipMario && st->flipMario == mario && axes(a, up, front)) {
                // Z + A on the ground: a long jump when running, else a backflip.
                float vel[3], dot = 0;
                for (int r = 0; r < 3; r++) vel[r] = std::bit_cast<float>(mMem->read32(a + kActorVelocity + r * 4)), dot += vel[r] * up[r];
                for (int r = 0; r < 3; r++) vel[r] -= dot * up[r];
                const float speed = std::sqrt(vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]);
                if (speed > kLongJumpSpeed) {
                    for (int r = 0; r < 3; r++) v[r] = vel[r] / speed * kLongJumpFwd + up[r] * kLongJumpUp;
                    log("[yoshi] long jump");
                } else {
                    for (int r = 0; r < 3; r++) v[r] = up[r] * kFlipUp - front[r] * kFlipBack;
                    st->flipStart = mMmio.viFrames(), st->flipLen = kFlipFrames, st->flipSign = -1;
                    log("[yoshi] backflip");
                }
                act = throwMario(mario, v);
            } else if (riding && st->pound > 0 && axes(a, up, front)) {
                // ground pound: held in the air, then straight down
                const bool slam = st->pound > kPoundStall;
                for (int r = 0; r < 3; r++) v[r] = slam ? -up[r] * kPoundDown : up[r] * 0.5f;
                st->pound = slam ? 0 : st->pound + 1;
                if (slam) log("[yoshi] ground pound"), st->slamAt = mMmio.viFrames(), st->landAt = 0, st->slamGround = 0;
                act = throwMario(mario, v);
            } else if (riding && inAir && (pressed & kButtonA) && !(buttons & kButtonZ) && !st->flipStart && !st->pound &&
                       mMmio.viFrames() > st->wallJumpAt + 20 && st->getWallNorm &&
                       (mMem->read32(mario + kMarioFlags) & kMarioWallFlags)) {
                // A wall jump: A in the air while touching a wall (Mario's flags this frame: front, side
                // or back wall, as Mario::getWallNorm reads them); the wall's normal from
                // Mario::getWallNorm, the jump made in stage 10 (below).
                st->stage = 10;
                st->chain.start({{st->getWallNorm, {mario}}});
                st->movesButtons = buttons;
                return st->chain.step(c, control);
            } else if (riding && (pressed & kButtonZ) && (inAir || !(buttons & kButtonA))) {
                // (in the air A may be held, Yoshi's flutter: Z still pounds, as Mario's does; on the
                // ground Z with A held is the backflip's Z + A, left to it)
                if (inAir && !st->flipStart) {
                    // a ground pound: a quick forward somersault while he hangs in the air (as
                    // Mario's own), then the slam
                    st->pound = 1;
                    st->flipStart = mMmio.viFrames(), st->flipLen = kPoundStall + 2, st->flipSign = 1;
                } else if (!inAir) {
                    const u64 vi = mMmio.viFrames();
                    if (st->zTapAt && vi < st->zTapAt + kDoubleTapZ && !st->on && getOff) {
                        act = {{getOff, {mario}}};  // the game's own get-off
                        log("[yoshi] Mario gets off (Z twice)");
                        st->zTapAt = 0;
                    } else {
                        st->zTapAt = vi;
                    }
                }
            }
            // The slam lands: Mario's own ground-pound landing (its dust ring and smoke on Mario's
            // effects, its sound), a camera shake and a strong rumble. Its hit is below.
            if (act.empty() && st->slamAt && !st->landAt && riding && !inAir && mMmio.viFrames() > st->slamAt + 1) {
                st->landAt = mMmio.viFrames();
                // (Mario's effects and sounds go through his own: MarioActor::playEffect and
                // Mario::playSoundJ; MR::emitEffect on MarioActor reads a holder he doesn't have and faulted)
                static const u32 emit = mSyms.addressOf("playEffect__10MarioActorFPCc"), sound = mSyms.addressOf("playSoundJ__5MarioFPCcl"),
                                 shake = mSyms.addressOf("shakeCameraNormal__2MRFv"), rumble = mSyms.addressOf("tryRumblePadStrong__2MRFPCvl");
                constexpr u32 kLand = 0x80002C40, kSmoke = 0x80002C60, kSound = 0x80002C80;  // free low memory
                auto put = [this](u32 at, const char* s) {
                    for (u32 i = 0; i <= std::strlen(s); i++) mMem->write8(at + i, static_cast<u8>(s[i]));
                };
                put(kLand, "HipDropLand"), put(kSmoke, "HipDropSmoke"), put(kSound, "SE_PM_HIPDROP");
                // (no dust: Mario's HipDropLand / HipDropSmoke, played on him while he rides, faulted
                // inside the effect system, MR::emitEffect and MarioActor::playEffect alike)
                (void)emit, (void)kLand, (void)kSmoke;
                if (sound) act.push_back({sound, {mario, kSound, 0xFFFFFFFFu}});
                if (shake) act.push_back({shake});
                if (rumble) act.push_back({rumble, {a, 0}});
                // and the ground pound's floor message to what Yoshi lands on (MR::isMsgPlayerHipDropFloor,
                // SMG2's message 4: ground-pound switches answer it when the player is on top), sent
                // from Yoshi's own sensor, as MR::sendMsgToGroundSensor finds the ground under its owner
                st->floorPending = true, st->groundSensor = 0;
                log("[yoshi] ground pound lands");
            }
            if (st->slamAt && (st->landAt ? mMmio.viFrames() > st->landAt + 6 : mMmio.viFrames() > st->slamAt + 90)) st->slamAt = st->landAt = 0;
            st->flipMario = 0;
            if (!riding) st->pound = 0;
            if (!act.empty()) {
                st->stage = 3;
                st->chain.start(std::move(act));
                return st->chain.step(c, control);
            }
        }
        // The landing's floor message (4, MR::isMsgPlayerHipDropFloor): to the hit sensor of what Yoshi
        // stands on (MR::getGroundSensor on Yoshi), from Mario's body sensor, as Mario's own landing sends
        // it to his ground: ground-pound switches, Puzzle Plank's wooden blocks and cylinders
        // (HipDropMoveBlock), rocks that sink. Asked first (stage 12), sent when both sensors exist.
        if (st->chain.running && st->stage == 12) {
            if (st->chain.step(c, control)) return true;
            st->stage = 0;
            const std::vector<u32>& r = st->chain.results;
            static const u32 sendMsg = mSyms.addressOf("sendArbitraryMsg__2MRFUlP9HitSensorP9HitSensor");
            static const bool floorProbe = std::getenv("G2C_YOSHI_PROBE") != nullptr;
            if (floorProbe) {
                char b[96];
                std::snprintf(b, sizeof b, "[yoshi] floor: ground sensor %08X, during the slam %08X, body %08X", r.size() > 0 ? r[0] : 0, st->slamGround, r.size() > 1 ? r[1] : 0);
                log(b);
            }
            // (Yoshi's ground, or Mario's grounding polygon's sensor (Triangle +8), as MR::isOnPlayer reads it)
            // (Yoshi's ground; or the last one under him during the slam; or Mario's grounding polygon's
            // sensor, Triangle +8, which MR::isOnPlayer reads: a ridden Yoshi's own binder often has none)
            u32 ground = r.size() >= 1 && r[0] ? r[0] : st->slamGround;
            if (!ground && r.size() == 3 && r[2] && mMem->isMapped(r[2] + 8, 4)) ground = mMem->read32(r[2] + 8);
            if (ground && r.size() >= 2 && r[1] && sendMsg && mMem->isMapped(ground + 0x24, 4) && mMem->isMapped(r[1] + 0x24, 4)) {
                st->groundSensor = ground;
                log("[yoshi] ground pound floor message");
                st->stage = 5;
                st->chain.start({{sendMsg, {4, ground, r[1]}}});
                return st->chain.step(c, control);
            }
            if (st->landAt && mMmio.viFrames() <= st->landAt + 4) st->floorPending = true;  // not touching yet: again next frame
            return false;
        }
        if (!st->chain.running && st->floorPending && st->on) {
            st->floorPending = false;
            static const u32 groundOf = mSyms.addressOf("getGroundSensor__2MRFPC9LiveActor"), getSensor = mSyms.addressOf("getSensor__9LiveActorCFPCc");
            const u32 holder = mMem->isMapped(c.gpr[3] + kMarioYoshiHolder, 4) ? mMem->read32(c.gpr[3] + kMarioYoshiHolder) : 0;
            const u32 yoshi = holder && mMem->isMapped(holder, 4) ? mMem->read32(holder + kHolderYoshi) : 0;
            if (groundOf && getSensor && yoshi) {
                constexpr u32 kBodyName = 0x80002CA0;
                for (u32 q = 0; q < 5; q++) mMem->write8(kBodyName + q, static_cast<u8>("Body"[q]));
                st->stage = 12;
                static const u32 marioGround = mSyms.addressOf("getGroundingPolygon__11MarioAccessFUl");
                if (marioGround) st->chain.start({{groundOf, {yoshi}}, {getSensor, {c.gpr[3], kBodyName}}, {marioGround, {0}}});
                else st->chain.start({{groundOf, {yoshi}}, {getSensor, {c.gpr[3], kBodyName}}});
                return st->chain.step(c, control);
            }
        }
        if (st->chain.running && st->stage == 10) {
            if (st->chain.step(c, control)) return true;
            st->stage = 0;
            // The wall jump: kicked up and away from the wall (the wall's normal without its part along
            // Mario's up), and turned to face away from it over 6 frames (MR::setPlayerFrontTargetVec),
            // as Mario turns in his own.
            const u32 at = st->chain.results.empty() ? 0 : st->chain.results[0];
            const bool beside = true;  // (checked before asking)
            static const bool wallProbe = std::getenv("G2C_YOSHI_PROBE") != nullptr;
            if (wallProbe && at) {
                char b[128];
                std::snprintf(b, sizeof b, "[yoshi] wall check: normal %08X (%.2f %.2f %.2f)", at,
                              at && mMem->isMapped(at, 12) ? mMem->read_f32(at) : 0.0f, at && mMem->isMapped(at, 12) ? mMem->read_f32(at + 4) : 0.0f,
                              at && mMem->isMapped(at, 12) ? mMem->read_f32(at + 8) : 0.0f);
                log(b);
            }
            float up[3], front[3], n[3];
            static const u32 frontTo = mSyms.addressOf("setPlayerFrontTargetVec__2MRFRCQ29JGeometry8TVec3<f>l");
            if (beside && at && mMem->isMapped(at, 12) && axes(c.gpr[3], up, front)) {
                float dot = 0, len = 0;
                for (int r = 0; r < 3; r++) n[r] = mMem->read_f32(at + r * 4), dot += n[r] * up[r];
                for (int r = 0; r < 3; r++) n[r] -= dot * up[r], len += n[r] * n[r];
                len = std::sqrt(len);
                if (len > 0.7f) {  // a wall, mostly upright (not a slope underfoot)
                    const u32 mario = mMem->read32(c.gpr[3] + kMarioMario);
                    float v[3];
                    for (int r = 0; r < 3; r++) n[r] /= len, v[r] = up[r] * kWallUp + n[r] * kWallOut;
                    for (int r = 0; r < 3; r++) mMem->write32(kWallFront + r * 4, std::bit_cast<u32>(n[r]));
                    std::vector<GuestChain::Call> act = throwMario(mario, v);
                    if (frontTo) act.push_back({frontTo, {kWallFront, 6}});
                    st->wallJumpAt = mMmio.viFrames();
                    log("[yoshi] wall jump");
                    st->stage = 3;
                    st->chain.start(std::move(act));
                    return st->chain.step(c, control);
                }
            }
            return false;
        }
        if (st->chain.running && st->stage == 3) {
            if (st->chain.step(c, control)) return true;
            st->stage = 0;
            return false;
        }
        // (From here on only when playing Yoshi. Anyone else riding a Yoshi has the game's own Yoshi:
        // only his colour is shared, character_looks.cpp.)
        if (!st->on) return false;
        // Fire / Star Yoshi: the timer (it counts the frames Mario's control runs, so it stands still
        // while the game is paused or a text box is up, as the game's own does), the shake that throws
        // a fireball, the blink at the end.
        // (Not on a re-entry of a call chain: r3 is then a call's result, not Mario.)
        if (!st->chain.running && st->stopBgm) {
            // The power's music (a sub BGM) fades out, as the game's own exit does.
            static const u32 stopSub = mSyms.addressOf("stopSubBGM__2MRFUl");
            st->stopBgm = false;
            if (stopSub) {
                st->stage = 5;
                st->chain.start({{stopSub, {0x1E}}});
                return st->chain.step(c, control);
            }
        }
        if (!st->chain.running && st->power != kPowerNone && mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2)) {
            if (mMem->read16(c.gpr[3] + kMarioPlayerMode) != kModeYoshi || --st->powerFrames <= 0) {
                st->power = kPowerNone, yoshiTint = 0, st->firePending = false, st->stopBgm = true;
                log("[yoshi] power ends");
            } else {
                const int tint = st->power == kPowerFire ? 2 : 1;
                yoshiTint = st->powerFrames < kPowerBlink && ((st->powerFrames / 8) & 1) ? 0 : tint;
                if (st->power == kPowerFire && mShakeVi != ~0ull && mShakeVi != st->shakeSeen) st->firePending = true;
            }
        }
        st->shakeSeen = mShakeVi;
        if (st->chain.running) {
            if (st->chain.step(c, control)) return true;
            if (st->stage == 6) {
                // stepped aside: [the drill taken by Mario (ItemDrill::isTakenByPlayer), on the ground]
                const std::vector<u32>& r = st->chain.results;
                const bool rush = r.size() == 2 && r[0], ground = r.size() == 2 && r[1];
                if (rush) st->asideRush = true, st->asideFrames = 0;
                else if (ground && (st->asideRush || ++st->asideFrames > kAsideGiveUp)) {
                    st->aside = false, st->offFrames = kMountWait - kRemountWait, st->cooldown = 0;
                    log(st->asideRush ? "[yoshi] on-foot item over: Yoshi comes back" : "[yoshi] on-foot item not taken: Yoshi comes back");
                }
                st->stage = 0;
                return false;
            }
            if (st->stage == 1) {
                const std::vector<u32>& r = st->chain.results;
                const bool asked = r.size() == 9;
                const bool free = asked && r[0] && !r[1] && !r[2] && !r[3] && !r[4] && !r[7] && !r[8];
                const bool yoshiDead = asked && r[5], canRide = asked && r[6];
                // (G2C_YOSHI_ANY_AT=<VI frame>, testing: with G2C_YOSHI_ANY, not on Yoshi before then)
                static const u64 anyAt = std::getenv("G2C_YOSHI_ANY_AT") ? std::strtoull(std::getenv("G2C_YOSHI_ANY_AT"), nullptr, 10) : 0;
                st->offFrames = free && mMmio.viFrames() >= anyAt ? st->offFrames + 1 : 0;
                std::vector<GuestChain::Call> act;
                if (free && !yoshiDead && canRide && st->offFrames >= kMountWait) {
                    act = {{setPosition, {st->yoshi, st->actor + kActorPosition}}, {rideStart, {st->yoshi}}};
                    st->cooldown = 30;
                    log("[yoshi] Mario gets on Yoshi");
                } else if (free && st->offFrames >= (yoshiDead ? kFirstAppearWait : kAppearWait)) {
                    // Yoshi appears under Mario already ridden (the ride start right after the
                    // appearance, which skips his hatching pose).
                    const u32 model = modelOf(st->actor);
                    if (model && mMem->isMapped(model + kModelBaseMtx, 0x30)) {
                        for (u32 k = 0; k < 0x30; k += 4) mMem->write32(kAppearMtx + k, mMem->read32(model + kModelBaseMtx + k));
                        for (u32 i = 0; i < 3; i++) mMem->write32(kAppearMtx + 0x0C + i * 0x10, mMem->read32(st->actor + kActorPosition + i * 4));
                        act = {{appear, {st->holder, kAppearMtx, 0}}, {rideStart, {st->yoshi}}};
                        st->offFrames = 0, st->cooldown = 30;
                        log(std::string("[yoshi] Yoshi appears under Mario") + (yoshiDead ? "" : " (he couldn't be ridden)"));
                    }
                }
                if (!act.empty()) {
                    st->stage = 2;
                    st->chain.start(std::move(act));
                    return st->chain.step(c, control);
                }
            }
            st->stage = 0;
            return false;
        }
        const u32 a = c.gpr[3];
        if (!mMem->isMapped(a + kMarioYoshiHolder, 4)) return false;
        const u32 holder = mMem->read32(a + kMarioYoshiHolder);
        if (!holder || !mMem->isMapped(holder, 4)) return false;
        const u32 yoshi = mMem->read32(holder + kHolderYoshi);
        if (!yoshi) return false;
        // G2C_YOSHI_FORM=<VI>:<form>,... (testing): Yoshi's colour form from that frame (his colour
        // controller at Yoshi +0x104, its form at +8: 0 none, 1 Dash red, 2 Blimp blue, 3 Bulb yellow).
        if (static const char* forms = std::getenv("G2C_YOSHI_FORM"); forms) {
            static std::size_t next = 0;
            const std::string list = forms;
            std::size_t at = 0;
            for (std::size_t i = 0; at != std::string::npos; i++) {
                const std::size_t end = list.find(',', at);
                const std::string item = list.substr(at, end == std::string::npos ? std::string::npos : end - at);
                at = end == std::string::npos ? end : end + 1;
                const std::size_t colon = item.find(':');
                if (i != next || colon == std::string::npos || mMmio.viFrames() < std::strtoull(item.c_str(), nullptr, 10)) continue;
                const u32 ctl = mMem->isMapped(yoshi + 0x104, 4) ? mMem->read32(yoshi + 0x104) : 0;
                if (ctl && mMem->isMapped(ctl + 8, 4)) {
                    mMem->write32(ctl + 8, static_cast<u32>(std::atoi(item.c_str() + colon + 1)));
                    log("[yoshi] test form " + item.substr(colon + 1));
                }
                next++;
                break;
            }
        }
        const u32 buttons = mPrevButtons, pressed = buttons & ~st->lastButtons;
        st->lastButtons = buttons;
        const u16 mode = mMem->read16(a + kMarioPlayerMode);
        if (st->asideAsk) {
            // Mario touched an item only he can use on foot: off Yoshi, with the game's get-off.
            const u32 mario = st->asideAsk;
            st->asideAsk = 0;
            if (mode == kModeYoshi && getOff && mario == mMem->read32(a + kMarioMario)) {
                // (playing Yoshi: he is put away and comes back after; riding as anyone else: off,
                // and Yoshi waits where he is, as after the game's own get-off)
                st->aside = true, st->asideRush = false, st->asideFrames = 0;
                log("[yoshi] Mario steps off for an on-foot item");
                st->stage = 5;
                st->chain.start({{getOff, {mario}}});
                return st->chain.step(c, control);
            }
        }
        if (st->aside) {
            if (mode == kModeYoshi) {
                st->aside = false;  // back on (the game's own mount)
            } else {
                static const u32 invalidate = mSyms.addressOf("invalidateHitSensors__2MRFP9LiveActor");
                const bool shown = mMem->isMapped(yoshi + kActorModelHidden, 1) && mMem->read8(yoshi + kActorModelHidden) == 0;
                if (shown && hideModel && invalidate) {
                    st->stage = 5, st->yoshiHidden = true;
                    st->chain.start({{hideModel, {yoshi}}, {invalidate, {yoshi}}});
                    return st->chain.step(c, control);
                }
                st->offFrames = 0;
                static const u32 taken = mSyms.addressOf("isTakenByPlayer__9ItemDrillCFv");
                st->stage = 6;
                if (taken && st->asideItem) st->chain.start({{taken, {st->asideItem}}, {onGround}});
                else st->chain.start({{inRush}, {onGround}});
                return st->chain.step(c, control);
            }
        }
        if (st->footPower) {
            // Mario has a power-up on foot: Yoshi stays put away (hidden). The game hides nothing of
            // its own here: Yoshi idles where Mario left him, and shows again when something asks.
            // His hit sensors are off too while he is away (nothing hits or mounts him).
            static const u32 invalidate = mSyms.addressOf("invalidateHitSensors__2MRFP9LiveActor");
            const bool shown = mMem->isMapped(yoshi + kActorModelHidden, 1) && mMem->read8(yoshi + kActorModelHidden) == 0;
            if (mode == kModeYoshi) st->footPower = false;
            if (mode != kModeNormal && mode != kModeYoshi) {
                if (shown && hideModel && invalidate) {
                    st->stage = 5, st->yoshiHidden = true;
                    st->chain.start({{hideModel, {yoshi}}, {invalidate, {yoshi}}});
                    return st->chain.step(c, control);
                }
                st->offFrames = 0;
                return false;
            }
            if (mode == kModeNormal) {
                // The power ran out: Yoshi back, and Mario on him again soon.
                st->footPower = false;
                st->offFrames = kMountWait - kRemountWait, st->cooldown = 0;
                log("[yoshi] foot power ended");
            }
        }
        if (st->yoshiHidden && !st->footPower && !st->aside) {
            // Yoshi back: shown, and his sensors on again, unless he was mounted (by the game, the
            // same frame the power ended): then only shown, a ridden Yoshi's sensors stay off.
            static const u32 showModel = mSyms.addressOf("showModel__2MRFP9LiveActor"), validate = mSyms.addressOf("validateHitSensors__2MRFP9LiveActor");
            st->yoshiHidden = false;
            if (showModel && validate) {
                st->stage = 5;
                if (mode == kModeYoshi) st->chain.start({{showModel, {yoshi}}});
                else st->chain.start({{showModel, {yoshi}}, {validate, {yoshi}}});
                return st->chain.step(c, control);
            }
        }
        if (mode == kModeYoshi) {
            st->offFrames = 0;
            if (pressed & kSwitchButtons) {
                st->shoot = !st->shoot;
                // The pointer's mode is set up again on the next frame (the controller only sets it
                // up when it changes).
                if (st->pointerCtl && mMem->isMapped(st->pointerCtl + kPointerModeNow, 4)) mMem->write32(st->pointerCtl + kPointerModeNow, 0xFFFFFFFFu);
                log(st->shoot ? "[yoshi] B: Star Bits" : "[yoshi] B: tongue");
                // G2C_YOSHI_PROBE (testing): 50 Star Bits to shoot with.
                static const u32 addStarBits = std::getenv("G2C_YOSHI_PROBE") ? mSyms.addressOf("addStarPiece__2MRFi") : 0;
                if (st->shoot && addStarBits) {
                    st->stage = 2;
                    st->chain.start({{addStarBits, {50}}});
                    return st->chain.step(c, control);
                }
            }
            return false;
        }
        if (st->cooldown > 0) {
            st->cooldown--;
            return false;
        }
        if (mode != kModeNormal) {
            st->offFrames = 0;
            return false;
        }
        st->actor = a, st->holder = holder, st->yoshi = yoshi, st->stage = 1;
        st->chain.start({{onGround}, {swimming}, {inRush}, {playerDead}, {demo}, {isDead, {yoshi}}, {rideable, {yoshi}}, {talking}, {systemTalking}});
        return st->chain.step(c, control);
    });

    // A power-up taken while riding (MR::changePlayerMode*: MarioActor::setPlayerMode(mode, ...) with the
    // old mode 10 still set). Fire (2) and Star (1): the call is skipped, so Mario stays on Yoshi, who
    // keeps the power (red, rainbow) for the game's time (the per-player table the real call reads it
    // from) and with its music (the call that would have started it is what the skipped one makes). Anything else is
    // let through (Mario takes it on foot): Yoshi is then put away (control hook), and the game's
    // own mount by touching him is skipped below until the power ends, as it would throw the power away.
    const u32 fireBgm = addr("startPlayFireMorphBGM__2MRFv"), startSub = addr("startSubBGM__2MRFPCcb");
    constexpr u32 kStarBgmName = 0x806C62C0;     // the string startSubBGM gets for Star Mario (fn_803CB510)
    constexpr u32 kMarioPowerTable = 0x590, kTableIndex = 0x0C, kEntryStar = 0x78C, kEntryFire = 0x78E;
    hook("setPlayerMode__10MarioActorFUsbb", [=, this](CpuContext& c) {
        if (!st->on || !mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2)) return false;
        const u32 actor = c.gpr[3];
        const u16 old = mMem->read16(actor + kMarioPlayerMode), req = static_cast<u16>(c.gpr[4]);
        if (old == kModeYoshi && (req == 1 || req == 2)) {
            st->power = req == 2 ? kPowerFire : kPowerStar, st->powerFrames = kPowerFrames, st->firePending = false;
            if (const u32 tbl = mMem->read32(actor + kMarioPowerTable); tbl && mMem->isMapped(tbl, 0x20)) {
                const u32 entry = mMem->read32(tbl + mMem->read32(tbl + kTableIndex) * 4);
                if (entry && mMem->isMapped(entry + kEntryStar, 4)) {
                    const int frames = mMem->read16(entry + (req == 2 ? kEntryFire : kEntryStar));
                    if (frames > 0) st->powerFrames = frames;
                }
            }
            yoshiTint = req == 2 ? 2 : 1;
            log(req == 2 ? "[yoshi] Yoshi has Fire" : "[yoshi] Yoshi has Rainbow Star");
            c.pc = c.lr;
            if (req == 2 && fireBgm) c.pc = fireBgm;  // a tail call: it returns to this call's caller
            if (req == 1 && startSub) c.gpr[3] = kStarBgmName, c.gpr[4] = 0, c.pc = startSub;
            return true;
        }
        if (req != kModeNormal && req != kModeYoshi) {
            st->footPower = true, yoshiTint = 0;
            if (st->power != kPowerNone) st->power = kPowerNone, st->stopBgm = true;
            log("[yoshi] foot power " + std::to_string(req));
        } else if (req != kModeYoshi && st->power != kPowerNone) {
            st->power = kPowerNone, yoshiTint = 0, st->stopBgm = true;
        }
        return false;
    });
    // The game's own mount (a trample, hip drop or spin on Yoshi: Yoshi::receiveMsgPlayerAttack calls
    // this, which sets him up as ridden and only then makes Mario's mode 10): skipped while Mario has a
    // foot power (the power would be lost). The host's own mount runs once the power is over.
    // Another Yoshi egg broken while the player rides: the game has one Yoshi, and the egg's hatching
    // puts that one at the egg (the rider went with him: a jump across the stage). The egg just
    // breaks. Off Yoshi (a hit, a holder) it hatches as usual, and Mario gets on him there.
    hook("fn_8041BA20", [this, st](CpuContext& c) {
        const u32 a = st->lastActor;
        if (!st->on || c.gpr[4] == kAppearMtx || !a || !mMem->isMapped(a + kMarioPlayerMode, 2) || mMem->read16(a + kMarioPlayerMode) != kModeYoshi) return false;
        log("[yoshi] an egg hatches while riding: Yoshi stays under the player");
        c.pc = c.lr;
        return true;
    });
    if (rideStart) {
        hook("fn_8040CC40", [this, st](CpuContext& c) {
            if (!st->on || !st->footPower) return false;
            c.pc = c.lr;
            return true;
        });
    }
    // The Spin Drill refuses a Mario on Yoshi (ItemDrill::receiveMsgItemGet: MR::isPlayerElementModeYoshi
    // gives "no"), and drill stages need it: when Mario touches it riding, he steps off (control
    // hook), takes it on foot at the next touch, and Yoshi comes back once Mario no longer has it
    // (ItemDrill::isTakenByPlayer: it is lost to a hit, water or the end of the drilling area).
    hook("receiveMsgItemGet__9ItemDrillFP9HitSensorP9HitSensor", [this, st](CpuContext& c) {
        const u32 a = st->lastActor;
        if (!st->on || st->aside || st->footPower || !a || !mMem->isMapped(a + kMarioPlayerMode, 2) || mMem->read16(a + kMarioPlayerMode) != kModeYoshi) return false;
        st->asideAsk = mMem->read32(a + kMarioMario), st->asideItem = c.gpr[3];
        return false;
    });
    // A tube slide (Tall Trunk's) carries Mario on foot only: on Yoshi it held him still. Its
    // rush (message 0x93, auto rush begin) is refused while riding; Mario steps off, the slide takes
    // him at the next touch, and Yoshi comes back once the ride is over (as for the drill).
    hook("receiveOtherMsg__10TubeSliderFUlP9HitSensorP9HitSensor", [this, st](CpuContext& c) {
        const u32 a = st->lastActor;
        if (c.gpr[4] != 0x93 || !st->on || st->aside || st->footPower || !a || !mMem->isMapped(a + kMarioPlayerMode, 2) || mMem->read16(a + kMarioPlayerMode) != kModeYoshi) return false;
        if (!st->asideAsk) log("[yoshi] a tube slide: Mario steps off Yoshi for it");
        st->asideAsk = mMem->read32(a + kMarioMario), st->asideItem = 0;
        c.gpr[3] = 0, c.pc = c.lr;
        return true;
    });
    // Fire Yoshi's fireball: shootFireBall (called every frame from the swing action) throws one when
    // the delay at MarioActor +0xF94 counts down to 0; a shake sets it to 1.
    hook("shootFireBall__10MarioActorFv", [this, st](CpuContext& c) {
        if (!st->firePending || st->power != kPowerFire || !mMem->isMapped(c.gpr[3] + kMarioFireDelay, 4)) return false;
        st->firePending = false;
        if (mMem->read32(c.gpr[3] + kMarioFireBalls) && mMem->read32(c.gpr[3] + kMarioFireDelay) == 0) mMem->write32(c.gpr[3] + kMarioFireDelay, 1);
        return false;
    });
    // Playing Yoshi, a hit is Yoshi's own. The game takes Mario off Yoshi when a hit's state starts
    // (Yoshi runs off and the player mode goes back to 0), which showed Mario for a moment. Four
    // small functions of MarioActor do it, one per kind of leaving:
    //   - fn_803BE8D0: MarioDamage::start and MarioFaint::start (an enemy's hit, the last one too);
    //   - fn_803BE960: fn_80394940, the burn (fire attacks, lava: damageFloorCheck and the others);
    //   - fn_803BE9E0: MarioParalyze::start (electric);
    //   - fn_803BE840: the damage file's fn_80394A60 and fn_80394B40 (damageWallCheck,
    //     damageFloorCheck, damagePolygonCheck), fn_803AB500 (from the damage file too) and
    //     fn_803E4E00 (MarioDamage::start); its one other caller, fn_803972D0 (from
    //     MarioActor::receiveOtherMsg, not a hit), is left alone.
    // Those calls are skipped, so the hit's health loss, knock-back and safe time all happen with
    // Yoshi still ridden.
    for (const char* fn : {"fn_803BE8D0", "fn_803BE960", "fn_803BE9E0", "fn_803BE840"})
        hook(fn, [this, st, other = std::string(fn) == "fn_803BE840"](CpuContext& c) {
            if (!st->on || !mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2) || mMem->read16(c.gpr[3] + kMarioPlayerMode) != kModeYoshi) return false;
            if (other && c.lr >= 0x803972D0 && c.lr < 0x80397390) return false;
            static const bool old = std::getenv("G2C_YOSHI_KNOCKOFF") != nullptr;  // testing: the game's own knock-off, as before
            if (old) return false;
            log("[yoshi] a hit: Yoshi takes it");
            c.pc = c.lr;
            return true;
        });
    // Something that takes hold of Mario (a "rush": a Sproutle Vine flower, ...) can ask, by the game's
    // table of holders per player mode, for Mario off Yoshi first (fn_803CB130 with 2). The game does
    // that on the touch alone, before the holder has taken him, and a played Yoshi then got back on
    // and off for as long as he stood there. Playing Yoshi, that step is skipped (he stays ridden)
    // unless the player has just spun: then Mario steps off for it as for an on-foot item (Yoshi put
    // away, and back once the holder lets go, or after a while when it never took him).
    hook("fn_803CB130", [this, st](CpuContext& c) {
        if (!st->on || c.gpr[4] != 2 || !mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2) || mMem->read16(c.gpr[3] + kMarioPlayerMode) != kModeYoshi) return false;
        static const bool old = std::getenv("G2C_YOSHI_KNOCKOFF") != nullptr;
        if (old) return false;
        if (mShakeVi != ~0ull && mMmio.viFrames() <= mShakeVi + 12) {
            st->aside = true, st->asideRush = false, st->asideFrames = 0, st->asideItem = 0;
            log("[yoshi] a spin at a holder: Mario steps off for it");
            return false;
        }
        static u64 last = 0;
        if (mMmio.viFrames() - last > 120) log("[yoshi] a holder asks Mario off Yoshi: stays on");
        last = mMmio.viFrames();
        c.pc = c.lr;
        return true;
    });
    // A Magikoopa swallowed by Yoshi. Beaten any other way it dies through LiveActor::kill, which
    // turns its "dead" switch on; swallowed (or spat out: Yoshi's release and cancel messages, 0xFA
    // and 0xFC) Kameck::receiveOtherMsg calls makeActorDead directly and the switch stays off. The
    // game never needed it: the one Magikoopa with such a switch holds the dome over Yoshi Star
    // Galaxy's egg, where there is no Yoshi yet. With a player who is Yoshi there is: the dome
    // stayed up and nobody else could get the egg. After the message the switch is turned on as
    // kill would (StageSwitchCtrl at +0x84 valid, the actor's flag at +0x10), and 1 returned as before.
    {
        static const u32 onSwitchDead = mSyms.addressOf("onSwitchDead__2MRFP9LiveActor");
        static u32 eaten = 0;
        const char* const recv = "receiveOtherMsg__6KameckFUlP9HitSensorP9HitSensor";
        if (onSwitchDead && hook(recv, [](CpuContext& c) {
                eaten = c.gpr[4] == 0xFA || c.gpr[4] == 0xFC ? c.gpr[3] : 0;
                return false;
            })) {
            static u32 returnOne = 0;
            hookAfter(recv, [this](CpuContext& c) {
                const u32 actor = eaten;
                eaten = 0;
                if (!actor || c.gpr[3] != 1 || !mMem->isMapped(actor + 0x84, 4)) return;
                const u32 sw = mMem->read32(actor + 0x84);
                if (!sw || !mMem->isMapped(sw + 0xC, 8) || !mMem->read32(sw + 0xC) || !mMem->read8(sw + 0x10)) return;
                log("[yoshi] a Magikoopa swallowed: its switch goes on as if it was beaten");
                mReturns.push_back({c.lr, c.gpr[1], returnOne});
                c.lr = kReturnTrampoline, c.gpr[3] = actor, c.pc = onSwitchDead;
            });
            returnOne = static_cast<u32>(mAfters.size());
            mAfters.push_back([](CpuContext& c) { c.gpr[3] = 1; });
        }
    }
    // A flip panel under a played Yoshi. The panel asks MR::isOnPlayer, and MarioAccess::isOnActor
    // only looks at the ground polygon (Mario +0x460) while a flag is set (Mario +0x20, 0x1000). Riding
    // Yoshi that flag is off for the first four to eight frames on a new floor, and with it off the
    // game reads another polygon (+0x458), which is still the floor he came from. A panel he had just
    // reached counted him that much later than it counts Mario on foot (who is counted on the first
    // frame), so a quick hop over a panel left it unturned: the same steps turned 7 panels where they
    // now turn 9. For the panel's own calls the answer is the ground polygon's owner whenever the game
    // has a floor under him at all. (G2C_YOSHI_PANEL_OLD=1, testing: as before.) The hook is on
    // MR::isOnPlayer, which the panel calls: that one only jumps on to isActorOnPlayer, and a hook
    // there was not reached from the panel's compiled code.
    {
        static const bool old = std::getenv("G2C_YOSHI_PANEL_OLD") != nullptr;
        static const u32 panelFrom = mSyms.addressOf("__ct__9FlipPanelFPCc"), panelTo = mSyms.addressOf("__ct__17FlipPanelObserverFPCc");
        static const bool trace = std::getenv("G2C_PANEL_TRACE") != nullptr;  // (tests) every call's panel, its count, the flags and the answer
        if (panelFrom && panelTo) hook("isOnPlayer__2MRFPC9LiveActor", [this, st](CpuContext& c) {
            const u32 a = st->lastActor, pan = c.gpr[3];
            if (!st->on || c.lr < panelFrom || c.lr >= panelTo || !a || !mMem->isMapped(a + 0x584, 4) || mMem->read16(a + kMarioPlayerMode) != kModeYoshi) return false;
            const u32 mario = mMem->read32(a + 0x584);
            if (!mario || !mMem->isMapped(mario + 0x460, 4)) return false;
            const u32 flags = mMem->read32(mario + 0x20), tri = mMem->read32(mario + 0x460);
            const u32 sensor = tri && mMem->isMapped(tri, 12) && mMem->read32(tri + 4) != 0xFFFFFFFFu ? mMem->read32(tri + 8) : 0;
            const u32 host = sensor && mMem->isMapped(sensor + 0x24, 4) ? mMem->read32(sensor + 0x24) : 0;
            // (0x1000 or 0x800 at +0x20: one of the two polygons is in use, which is never so in the air)
            const bool ours = !old && (flags & 0x1800) && host == pan;
            if (trace && host) {
                char b[160];
                std::snprintf(b, sizeof b, "[panel] vi %llu %08X count %u pressed %u flags %08X ground %08X %s", static_cast<unsigned long long>(mMmio.viFrames()), pan, mMem->read32(pan + 0xDC), mMem->read8(pan + 0xD8), flags, host, ours ? "ON" : host == pan ? "on, left to the game" : "");
                if (host == pan || mMem->read32(pan + 0xDC)) log(b);
            }
            if (!ours) return false;
            if (!(flags & 0x1000)) {  // (the frames the game would have missed)
                static u64 last = 0;
                if (mMmio.viFrames() - last > 600) log("[yoshi] on a flip panel: counted by the ground polygon");
                last = mMmio.viFrames();
            }
            c.gpr[3] = 1, c.pc = c.lr;
            return true;
        });
    }
    // Star Yoshi is invincible. The game checks Mario's mode 1 in a few places directly (not through
    // MarioModule::isPlayerModeInvincible), so each is dealt with where it reads it:
    //   - fn_8038BF40 (Mario: the damage gate): true;
    //   - MR::isPlayerElementModeInvincible (what enemies and morph items ask): true;
    //   - MarioActor's touch attack fn_803BAAB0 sends the invincible attack (the touch kill) when the
    //     mode is 1: it sees 1 for the length of the call;
    //   - receiveMsgEnemyAttack's damage messages: refused. SMG2's message numbers are SMG1's
    //     (Petari's ActorSensorUtil.hpp) plus 0xE: 0x5A-0x60 the flips, 0x61 MR::sendMsgEnemyAttack,
    //     0x62-0x6B strong, explosion, fire, electric, heat beam, acid, freeze, 0x6D extra damage,
    //     0x6E-0x6F the counters. 0x6C (crushed between walls) is let through, as for Star Mario.
    auto starOn = [st] { return st->on && st->power == kPowerStar; };
    hookAfter("fn_8038BF40", [](CpuContext& c) { c.gpr[3] = 1; }, starOn);
    hookAfter("isPlayerElementModeInvincible__2MRFv", [](CpuContext& c) { c.gpr[3] = 1; }, starOn);
    hook("fn_803BAAB0", [this, st](CpuContext& c) {
        if (!st->on || st->power != kPowerStar || !mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2) || mMem->read16(c.gpr[3] + kMarioPlayerMode) != kModeYoshi) return false;
        st->touchActor = c.gpr[3];
        mMem->write16(c.gpr[3] + kMarioPlayerMode, 1);
        return false;
    });
    hookAfter("fn_803BAAB0", [this, st](CpuContext&) {
        if (st->touchActor && mMem->read16(st->touchActor + kMarioPlayerMode) == 1) mMem->write16(st->touchActor + kMarioPlayerMode, kModeYoshi);
        st->touchActor = 0;
    });
    hook("receiveMsgEnemyAttack__10MarioActorFUlP9HitSensorP9HitSensor", [st](CpuContext& c) {
        const u32 msg = c.gpr[4];
        if (!st->on || st->power != kPowerStar || msg < 0x5A || msg > 0x6F || msg == 0x6C) return false;
        c.gpr[3] = 0;
        c.pc = c.lr;
        return true;
    });
    // ... and runs faster, as Star Mario does: Mario::updateWalkSpeed multiplies the target speed by the
    // constants table's dash factor (+0x274) when getPlayerMode() is 1, which it now answers there.
    // The "metal dash" run animation it then puts on Mario (hidden on Yoshi) is skipped.
    {
        const u32 walk = addr("updateWalkSpeed__5MarioFv"), getMode = addr("getPlayerMode__11MarioModuleCFv");
        constexpr u32 kModeAsk = 0x2C0, kDashAnim = 0x344;  // the calls' offsets in updateWalkSpeed
        auto isCall = [this](u32 at, u32 to) { return at && to && mMem->isMapped(at, 4) && mMem->read32(at) == (0x48000001u | ((to - at) & 0x03FFFFFCu)); };
        const u32 trackAnim = addr("changeTrackAnim__13MarioAnimatorFUcPCc");
        if (isCall(walk + kModeAsk, getMode) && isCall(walk + kDashAnim, trackAnim)) {
            hook("getPlayerMode__11MarioModuleCFv", [st, walk](CpuContext& c) {
                if (c.lr != walk + kModeAsk + 4 || !st->on || st->power != kPowerStar) return false;
                c.gpr[3] = 1, c.pc = c.lr;
                return true;
            });
            hook("changeTrackAnim__13MarioAnimatorFUcPCc", [st, walk](CpuContext& c) {
                if (c.lr != walk + kDashAnim + 4 || !st->on || st->power != kPowerStar) return false;
                c.pc = c.lr;
                return true;
            });
        } else {
            log("[yoshi] Star Yoshi's speed unavailable: Mario::updateWalkSpeed isn't as expected");
        }
    }

    // Backflip: Z + A on Yoshi doesn't get off. fn_803B0E60 (Mario*) checks Yoshi mode, A pressed
    // and Z held, then calls fn_803B0EF0 and sets Mario +0xA91; here the call returns straight to its
    // epilogue (skipping that flag too) and the backflip is made on the next frame.
    {
        const u32 tryOff = addr("fn_803B0E60"), getOff = addr("fn_803B0EF0");
        const u32 callSite = tryOff ? tryOff + 0x64 : 0;
        const u32 want = callSite && getOff ? (0x48000001u | ((getOff - callSite) & 0x03FFFFFCu)) : 0;  // bl fn_803B0EF0
        if (callSite && mMem->isMapped(callSite, 4) && mMem->read32(callSite) == want && forceJump) {
            // Mario's per-frame step calls fn_803B0E60 from its in-air part or its on-the-ground part.
            const u32 step = addr("fn_80388DB0");
            const u32 airCall = step ? step + 0xBC : 0;
            const bool airKnown = airCall && mMem->isMapped(airCall, 4) && mMem->read32(airCall) == (0x48000001u | ((tryOff - airCall) & 0x03FFFFFCu));
            hook("fn_803B0E60", [st, airCall, airKnown](CpuContext& c) {
                if (!st->on) return false;
                st->offFromAir = airKnown && c.lr == airCall + 4;
                return false;
            });
            hook("fn_803B0EF0", [st, callSite](CpuContext& c) {
                if (!st->on || c.lr != callSite + 4) return false;  // riding as anyone else: the game's get-off
                if (!st->offFromAir) st->flipMario = c.gpr[3];  // in the air: nothing (no flip after flip)
                c.pc = callSite + 0xC;  // fn_803B0E60's epilogue
                return true;
            });
        } else {
            log("[yoshi] backflip unavailable: Yoshi's get-off check isn't where it was expected");
        }
        // The turn: Yoshi's model base matrix (and, below, Mario's) turned about Yoshi's right
        // axis through a point kFlipPivot above his feet, head going back first.
        hook("calcAndSetBaseMtx__5YoshiFv", [st](CpuContext& c) {
            st->flipYoshi = c.gpr[3];
            return false;
        });
        auto applyW = [this, st](u32 model) {
            float b[3][4], o[3][4];
            for (int i = 0; i < 12; i++) b[i / 4][i % 4] = std::bit_cast<float>(mMem->read32(model + kModelBaseMtx + i * 4));
            for (int r = 0; r < 3; r++)
                for (int k = 0; k < 4; k++) {
                    float v = k == 3 ? st->flipW[r][3] : 0;
                    for (int j = 0; j < 3; j++) v += st->flipW[r][j] * b[j][k];
                    o[r][k] = v;
                }
            for (int i = 0; i < 12; i++) mMem->write32(model + kModelBaseMtx + i * 4, std::bit_cast<u32>(o[i / 4][i % 4]));
        };
        hookAfter("calcAndSetBaseMtx__5YoshiFv", [this, st, modelOf, applyW](CpuContext&) {
            st->flipWValid = false;
            if (!st->flipStart) return;
            const u64 t = mMmio.viFrames() - st->flipStart;
            if (t >= static_cast<u64>(st->flipLen)) {
                st->flipStart = 0;
                return;
            }
            const u32 model = st->flipYoshi ? modelOf(st->flipYoshi) : 0;
            if (!model || !mMem->isMapped(model + kModelBaseMtx, 0x30)) return;
            float b[3][4];
            for (int i = 0; i < 12; i++) b[i / 4][i % 4] = std::bit_cast<float>(mMem->read32(model + kModelBaseMtx + i * 4));
            float ax[3] = {b[0][0], b[1][0], b[2][0]};
            const float l = std::sqrt(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]);
            if (l < 1e-6f) return;
            for (float& v : ax) v /= l;
            const float u = static_cast<float>(t + 1) / st->flipLen;
            const float ang = st->flipSign * 6.2831853f * (u * u * (3 - 2 * u));  // eased: slow start and finish
            // Rodrigues: rotation about the unit axis ax
            const float cs = std::cos(ang), sn = std::sin(ang), ic = 1 - cs;
            float rm[3][3];
            for (int i = 0; i < 3; i++)
                for (int j = 0; j < 3; j++) rm[i][j] = ic * ax[i] * ax[j] + (i == j ? cs : 0);
            rm[0][1] -= sn * ax[2], rm[0][2] += sn * ax[1], rm[1][0] += sn * ax[2], rm[1][2] -= sn * ax[0], rm[2][0] -= sn * ax[1], rm[2][1] += sn * ax[0];
            float piv[3];
            const float upLen = std::sqrt(b[0][1] * b[0][1] + b[1][1] * b[1][1] + b[2][1] * b[2][1]);
            for (int r = 0; r < 3; r++) piv[r] = b[r][3] + b[r][1] / (upLen > 1e-6f ? upLen : 1) * kFlipPivot;
            for (int r = 0; r < 3; r++) {
                float v = piv[r];
                for (int j = 0; j < 3; j++) st->flipW[r][j] = rm[r][j], v -= rm[r][j] * piv[j];
                st->flipW[r][3] = v;
            }
            st->flipWValid = true;
            applyW(model);
        });
        hookAfter("calcAndSetBaseMtx__10MarioActorFv", [this, st, modelOf, applyW](CpuContext&) {
            if (!st->flipStart || !st->flipWValid) return;
            const u32 marioModel = st->flipActor ? modelOf(st->flipActor) : 0;
            if (marioModel && mMem->isMapped(marioModel + kModelBaseMtx, 0x30)) applyW(marioModel);
        });
        hook("calcAndSetBaseMtx__10MarioActorFv", [st](CpuContext& c) {
            st->flipActor = c.gpr[3];
            return false;
        });
    }

    // Standing on things while playing Yoshi: MR::isOnPlayer(sensor) answers from Mario's ground
    // polygon (or a rush actor's ground), but on Yoshi only Yoshi touches the ground. Ridden, it is
    // answered from Yoshi's (MR::isBindedGround and MR::getGroundSensor on Yoshi, as the game's own
    // rush branch does for a carrying actor), and MR::getPlayerGroundNormal from Yoshi's ground normal.
    // Ground-pound switches ask both (HipDropSwitch::isPlayerOnTop), and so do floors that react to
    // the player standing on them.
    {
        auto onChain = std::make_shared<GuestChain>();
        const u32 isOnPlayer = addr("isOnPlayer__2MRFPC9HitSensor"), binded = addr("isBindedGround__2MRFPC9LiveActor"),
                  groundSensor = addr("getGroundSensor__2MRFPC9LiveActor");
        auto ridingYoshi = [this, st]() -> u32 {
            const u32 a = st->lastActor;
            if (!st->on || !a || !mMem->isMapped(a + kMarioPlayerMode, 2) || mMem->read16(a + kMarioPlayerMode) != kModeYoshi) return 0;
            const u32 holder = mMem->isMapped(a + kMarioYoshiHolder, 4) ? mMem->read32(a + kMarioYoshiHolder) : 0;
            return holder && mMem->isMapped(holder, 4) ? mMem->read32(holder + kHolderYoshi) : 0;
        };
        if (isOnPlayer && binded && groundSensor) {
            hook("isOnPlayer__2MRFPC9HitSensor", [onChain, isOnPlayer, binded, groundSensor, ridingYoshi](CpuContext& c) {
                if (!onChain->running) {
                    const u32 yoshi = ridingYoshi();
                    if (!yoshi) return false;
                    onChain->start({{binded, {yoshi}}, {groundSensor, {yoshi}}});
                }
                if (onChain->step(c, isOnPlayer)) return true;
                const std::vector<u32>& r = onChain->results;
                c.gpr[3] = r.size() == 2 && (r[0] & 0xFF) && r[1] == c.gpr[3];
                c.pc = c.lr;
                return true;
            });
        }
        static const u32 groundNormal = addr("getGroundNormal__2MRFPC9LiveActor");
        auto normalChain = std::make_shared<GuestChain>();
        const u32 playerNormal = addr("getPlayerGroundNormal__2MRFv");
        if (groundNormal && playerNormal) {
            hook("getPlayerGroundNormal__2MRFv", [this, st, normalChain, playerNormal, ridingYoshi](CpuContext& c) {
                if (!normalChain->running) {
                    const u32 yoshi = ridingYoshi();
                    if (!yoshi) return false;
                    normalChain->start({{groundNormal, {yoshi}}});
                }
                if (normalChain->step(c, playerNormal)) return true;
                u32 n = normalChain->results.empty() ? 0 : normalChain->results[0];
                // A ridden Yoshi's binder often has no ground at all (a zero normal): then the way up,
                // against Mario's gravity (Mario +0x1D8), which is the ground's normal on flat ground.
                // (Puzzle Plank's blocks pick the way they sink from this; zero refused the ground pound.)
                float len = 0;
                for (int r = 0; r < 3 && n && mMem->isMapped(n, 12); r++) len += mMem->read_f32(n + r * 4) * mMem->read_f32(n + r * 4);
                const u32 mario = st->lastActor && mMem->isMapped(st->lastActor + kMarioMario, 4) ? mMem->read32(st->lastActor + kMarioMario) : 0;
                if (len < 0.25f && mario && mMem->isMapped(mario + 0x1D8, 12)) {
                    constexpr u32 kUp = 0x80002CC0;  // free low memory (a TVec3f)
                    for (int r = 0; r < 3; r++) mMem->write32(kUp + r * 4, std::bit_cast<u32>(-mMem->read_f32(mario + 0x1D8 + r * 4)));
                    n = kUp;
                }
                c.gpr[3] = n;
                c.pc = c.lr;
                return true;
            });
        }
    }
    // A ground-pound switch asks whether the player is on top when the floor message arrives, a frame
    // after the landing, when Yoshi has already bounced off it: one that saw him on top during the 4
    // landing frames keeps that answer until they are over.
    {
        auto onTop = std::make_shared<std::pair<u32, u32>>(0, 0);  // (switch asking now, switch that saw him)
        hook("isPlayerOnTop__13HipDropSwitchFv", [onTop](CpuContext& c) {
            onTop->first = c.gpr[3];
            return false;
        });
        hookAfter("isPlayerOnTop__13HipDropSwitchFv", [this, st, onTop](CpuContext& c) {
            const bool window = st->on && st->landAt && mMmio.viFrames() <= st->landAt + 4;
            if (!window) {
                onTop->second = 0;
                return;
            }
            if (c.gpr[3] & 0xFF) onTop->second = onTop->first;
            else if (onTop->second == onTop->first) c.gpr[3] = 1;
        });
    }
    if (std::getenv("G2C_YOSHI_PROBE")) {  // testing: the ground-pound switch's checks around a slam
        hook("receiveMsgPlayerAttack__13HipDropSwitchFUlP9HitSensorP9HitSensor", [this, st](CpuContext& c) {
            if (st->landAt && c.gpr[4] == 4) {
                const u32 keeper = mMem->read32(c.gpr[3] + 0x9C);
                char b[128];
                std::snprintf(b, sizeof b, "[yoshi] switch gets 4: receiver %08X, its sensor %08X", c.gpr[6], keeper && mMem->isMapped(keeper + 0xC8, 4) ? mMem->read32(keeper + 0xC8) : 0);
                log(b);
            }
            return false;
        });
        hookAfter("isPlayerOnTop__13HipDropSwitchFv", [this, st](CpuContext& c) {
            if (st->landAt) log("[yoshi] switch: player on top " + std::to_string(c.gpr[3] & 0xFF));
        });
    }
    // What things ask about Mario's ground pound (ground-pound switches, stakes, breakable floors and
    // boxes: MR::isPlayerHipDropFalling / isPlayerHipDropLand, MarioAccess underneath): yes during
    // Yoshi's slam, and "landed" for 4 frames after it lands.
    hookAfter("isHipDropFalling__11MarioAccessFv", [](CpuContext& c) { c.gpr[3] = 1; }, [this, st] { return st->on && st->slamAt && !st->landAt; });
    hookAfter("isHipDropLand__11MarioAccessFv", [](CpuContext& c) { c.gpr[3] = 1; },
              [this, st] { return st->on && st->landAt && mMmio.viFrames() <= st->landAt + 4; });
    // The ground pound's hit: from the slam until a few frames after it lands, a trample sent by
    // Yoshi or Mario (HitSensor::receiveMessage(receiver, message, sender); SMG2's message 2, as
    // MR::sendMsgPlayerTrample sends) arrives as a ground pound (3, MR::isMsgPlayerHipDrop): what
    // Yoshi lands on takes Mario's ground-pound hit, ground-pound switches and stakes included.
    hook("receiveMessage__9HitSensorFUlP9HitSensor", [this, st](CpuContext& c) {
        if (!st->on || !st->lastActor || !mMem->isMapped(c.gpr[5] + 0x24, 4)) return false;
        const u32 host = mMem->read32(c.gpr[5] + 0x24);
        const u32 holder = mMem->isMapped(st->lastActor + kMarioYoshiHolder, 4) ? mMem->read32(st->lastActor + kMarioYoshiHolder) : 0;
        const u32 yoshi = holder && mMem->isMapped(holder, 4) ? mMem->read32(holder + kHolderYoshi) : 0;
        // An enemy's attack on Yoshi or Mario in the landing frames (SMG2's enemy attacks, 0x5A-0x6F) is
        // turned around: the enemy takes the ground pound's hit (3) from the sensor it touched, as one
        // under the slam would; the slam wins against what it lands beside.
        if (st->landAt && mMmio.viFrames() <= st->landAt + 6 && c.gpr[4] >= 0x5A && c.gpr[4] <= 0x6F && c.gpr[4] != 0x6C && mMem->isMapped(c.gpr[3] + 0x24, 4)) {
            const u32 target = mMem->read32(c.gpr[3] + 0x24);
            if (target == st->lastActor || (yoshi && target == yoshi)) {
                std::swap(c.gpr[3], c.gpr[5]);
                c.gpr[4] = 3;
                static const bool hitProbe = std::getenv("G2C_YOSHI_PROBE") != nullptr;
                if (hitProbe) log("[yoshi] enemy attack at the landing -> ground pound hit");
                return false;
            }
        }
        if (c.gpr[4] == 0xAD && host == st->lastActor && yoshi && mMem->isMapped(c.gpr[3] + 0x24, 4) && mMem->read32(c.gpr[3] + 0x24) == yoshi)
            st->yoshiSensor = c.gpr[3];  // Mario's message to Yoshi each frame he rides: that sensor is Yoshi's
        if (!st->slamAt || (host != st->lastActor && host != yoshi)) return false;
        static const bool msgProbe = std::getenv("G2C_YOSHI_PROBE") != nullptr;
        if (msgProbe) {
            char b[96];
            std::snprintf(b, sizeof b, "[yoshi] slam message 0x%X from %s to sensor %08X", c.gpr[4], host == yoshi ? "Yoshi" : "Mario", c.gpr[3]);
            log(b);
        }
        // Landed (the first 4 frames): what Mario's body touches (Mario's own contact message 6, which
        // he sends every frame he rides to what Yoshi stands on) takes the ground pound's floor message
        // (4, MR::isMsgPlayerHipDropFloor), as Mario's own landing sends it to his ground: ground-pound
        // switches, stakes and breakable floors react.
        // ... and what else Mario's body touches in those frames (an enemy Yoshi lands on or beside)
        // takes the ground pound's hit (3, MR::isMsgPlayerHipDrop), the attack enemies take damage from.
        if (st->landAt && mMmio.viFrames() <= st->landAt + 4 && host == st->lastActor && (c.gpr[4] == 6 || c.gpr[4] == 2)) {
            const bool ground = !st->groundSensor || c.gpr[3] == st->groundSensor;
            c.gpr[4] = ground ? 4 : 3;
            if (msgProbe) log(ground ? "[yoshi] contact -> ground pound floor" : "[yoshi] contact -> ground pound hit");
            return false;
        }
        if (c.gpr[4] != 2) return false;
        c.gpr[4] = 3;
        static const bool probe = std::getenv("G2C_YOSHI_PROBE") != nullptr;
        if (probe) log("[yoshi] trample -> ground pound");
        return false;
    });

    // A shake on Yoshi counts as a spin for what watches for one (MR::isPlayerSwingAction:
    // SwingActionWatcher, which SpinSwitchArea uses for Flip-Swap's red and blue blocks, and spin
    // cloud blocks): the game only sets Mario's spinning flag on foot. True for a few frames after the
    // shake, so the watcher sees it start once.
    hookAfter("isSwingAction__11MarioAccessFv", [this, st](CpuContext& c) {
        if (!st->on || c.gpr[3] || !st->lastActor || mShakeVi == ~0ull || mMmio.viFrames() > mShakeVi + 12) return;
        if (mMem->isMapped(st->lastActor + kMarioPlayerMode, 2) && mMem->read16(st->lastActor + kMarioPlayerMode) == kModeYoshi) c.gpr[3] = 1;
    });

    // Mario's power-up parts a costume replaces: the Boo body (a MarioParts from TeresaMario /
    // TeresaLuigi), noted as it is made (hidden above), forgotten with the scene.
    // The cloud cap is shown again by the game every frame: it is shrunk to nothing instead, right
    // after it is placed (its model's base matrix, rotation part zeroed).
    auto hat = std::make_shared<u32>(0);
    hook("calcAndSetBaseMtx__13CloudMarioHatFv", [hat](CpuContext& c) {
        *hat = c.gpr[3];
        return false;
    });
    hookAfter("calcAndSetBaseMtx__13CloudMarioHatFv", [this, hat, modelOf](CpuContext&) {
        if (!*hat || !characterInfo(qolValue(Qol::Character)).costume) return;
        const u32 model = modelOf(*hat);
        if (!model || !mMem->isMapped(model + kModelBaseMtx, 0x30)) return;
        for (int r = 0; r < 3; r++)
            for (int k = 0; k < 3; k++) mMem->write32(model + kModelBaseMtx + r * 16 + k * 4, 0);
    });
    // Mario's hair and cap for the star-get pose and some cutscenes (MarioHairAndHatModel, an actor
    // of its own at MarioActor +0x1090: the cap comes off and flies) are shrunk the same way.
    auto hairHat = std::make_shared<u32>(0);
    hook("calcAndSetBaseMtx__20MarioHairAndHatModelFv", [hairHat](CpuContext& c) {
        *hairHat = c.gpr[3];
        return false;
    });
    hookAfter("calcAndSetBaseMtx__20MarioHairAndHatModelFv", [this, hairHat, modelOf](CpuContext&) {
        if (!*hairHat || !characterInfo(qolValue(Qol::Character)).costume) return;
        const u32 model = modelOf(*hairHat);
        if (!model || !mMem->isMapped(model + kModelBaseMtx, 0x30)) return;
        for (int r = 0; r < 3; r++)
            for (int k = 0; k < 3; k++) mMem->write32(model + kModelBaseMtx + r * 16 + k * 4, 0);
    });
    hook("__ct__10MarioPartsFP9LiveActorPCcPCcPA4_f", [this, st](CpuContext& c) {
        for (const u32 at : {c.gpr[5], c.gpr[6]}) {
            std::string n;
            for (u32 q = 0; q < 24 && mMem->isMapped(at + q, 1); q++) {
                const char ch = static_cast<char>(mMem->read8(at + q));
                if (!ch) break;
                n += ch;
            }
            if (n == "TeresaMario" || n == "TeresaLuigi") {
                if (!hasBooLook(static_cast<Character>(qolValue(Qol::Character)))) st->hideForCostume.push_back(c.gpr[3]);
                break;
            }
        }
        return false;
    });

    // Mario isn't drawn on Yoshi's saddle.
    hook("draw__10MarioActorCFv", [this, st](CpuContext& c) {
        if (!st->on || !mMem->isMapped(c.gpr[3] + kMarioPlayerMode, 2) || mMem->read16(c.gpr[3] + kMarioPlayerMode) != kModeYoshi) return false;
        c.pc = c.lr;
        return true;
    });

    // Tongue or Star Bits.
    hook("updateMode__26StarPointerOnOffControllerFv", [st](CpuContext& c) {
        st->pointerCtl = c.gpr[3];
        return false;
    });
    for (const char* yoshiMode : {"fn_804CD5A0", "fn_804CD620"}) {  // the two Yoshi pointer setups
        hook(yoshiMode, [st, normalPointer](CpuContext& c) {
            if (!st->on || !st->shoot) return false;
            c.pc = normalPointer;
            return true;
        });
    }
    const u32 tongueLo = tongueFn->addr, tongueHi = tongueFn->addr + tongueFn->size;
    static const bool probe = std::getenv("G2C_YOSHI_PROBE") != nullptr;  // testing: who asks for B while it's held
    if (probe) {
        for (const char* fn : {"fn_8041BFD0", "fn_801EFB40", "fn_8041E140"})
            hook(fn, [fn](CpuContext&) {
                std::printf("[yoshi] %s\n", fn);
                return false;
            });
    }
    hook("testCorePadTriggerB__2MRFl", [this, st, tongueLo, tongueHi](CpuContext& c) {
        if (probe && st->on && (mPrevButtons & 0x400)) {
            const FuncSym* f = mSyms.containing(c.lr);
            std::printf("[yoshi] B asked from %08X (%s)\n", c.lr, f ? f->name.c_str() : "?");
        }
        if (!st->on || !st->shoot || c.lr < tongueLo || c.lr >= tongueHi) return false;
        c.gpr[3] = 0;
        c.pc = c.lr;
        return true;
    });
}

}  // namespace g2c
