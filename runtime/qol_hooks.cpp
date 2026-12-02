// Settings > Gameplay: the hooks behind the optional conveniences in qol.hpp. Each hook checks its
// option every time it runs, so a change in the menu applies at once, and with an option at its
// default the hook lets the game's own code run untouched.

#include "characters.hpp"
#include "machine.hpp"
#include "hle/disc_patch.hpp"
#include "hle/dsp_mixer.hpp"
#include "hle/ios.hpp"
#include "ppc/jit.hpp"

#include <algorithm>
#include <array>
#include <bit>
#include <cstdio>
#include <cstdlib>
#include <cmath>
#include <cstring>
#include <fstream>
#include <iterator>
#include <memory>
#include <map>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

namespace {
// Free low memory (the port's other scratch records sit at 0x80002000-0x800022FF).
constexpr u32 kMusicParams = 0x80002800;  // a JASSoundParams (0x14 bytes)
constexpr u32 kSeParams = 0x80002840;     // a JASSoundParams (0x14 bytes)
}  // namespace

void Machine::installQol() {
    auto need = [this](const char* name, HookFn fn) {
        if (!hook(name, std::move(fn))) log(std::string("[qol] symbol not found, option inactive: ") + name);
    };

    // Testing: G2C_AIR=<0..1> (or -1: a 20 s drain) forces the air meter's ratio (what the game passes to setOxygenRatio).
    if (const char* air = std::getenv("G2C_AIR")) {
        const double r = std::atof(air);
        hook("setOxygenRatio__21GameSceneLayoutHolderFf", [this, r](CpuContext& c) {
            // a negative value drains from full to empty over 20 s (1200 VI frames), then holds empty
            c.fpr[1].ps0 = r >= 0 ? r : std::max(0.0, 1.0 - static_cast<double>(mMmio.viFrames() % 1500) / 1200.0);
            return false;
        });
    }

    // The name tag in the power-up messages and NPC lines ("Fire Mario"): the character's own name, for
    // those the game has no name for (exeLocalizeGroupPlayerName: r3 the 16-bit text out, returns its length).
    need("exeLocalizeGroupPlayerName__19ReplaceTagProcessorFPwUc", [this](CpuContext& c) {
        const int who = qolValue(Qol::Character);
        if (who == static_cast<int>(Character::Mario) || who == static_cast<int>(Character::Luigi) || who == static_cast<int>(Character::Yoshi)) return false;
        const char* name = characterInfo(who).name;
        u32 n = 0;
        for (; name[n] && n < 31; ++n) mMem->write16(c.gpr[3] + n * 2, static_cast<u8>(name[n]));
        mMem->write16(c.gpr[3] + n * 2, 0);
        static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
        if (trace) log(std::string("[qol] player name tag: ") + name);
        c.gpr[3] = n, c.pc = c.lr;
        return true;
    });

    // The pause menu's Save and Quit (Starship or World Map) saves and quits without asking first:
    // its save sequence is started with no "Save your progress and quit?" (the second flag, as
    // every other save the game starts has it: PauseMenu::exeGameDataSave's call returns to
    // 80487D00), and the question after the save is taken as yes (PauseMenu::exeConfirm: its
    // SysInfoWindow with the quit text, 806F5FE4; "back to the World Map?" in a galaxy still asks).
    need("startGameDataSaveSequence__20GameSequenceFunctionFbbb", [](CpuContext& c) {
        if (c.lr == 0x80487D00) c.gpr[4] = 0;
        return false;
    });
    {
        auto skipQuit = std::make_shared<bool>(false);
        need("appear__13SysInfoWindowFPCcQ213SysInfoWindow11SysInfoTypeQ213SysInfoWindow14SysInfoTextPosQ213SysInfoWindow18SysInfoMessageType", [skipQuit](CpuContext& c) {
            if (c.lr != 0x80487C60 || c.gpr[4] != 0x806F5FE4) return false;
            *skipQuit = true;
            c.pc = c.lr;  // (not shown)
            return true;
        });
        for (const auto& [name, at] : {std::pair<const char*, u32>{"isDead__2MRFPC11LayoutActor", 0x80487C68}, {"isSelectedYes__13SysInfoWindowCFv", 0x80487C78}})
            need(name, [skipQuit, at](CpuContext& c) {
                if (c.lr != at || !*skipQuit) return false;
                if (at == 0x80487C78) *skipQuit = false;  // (answered: yes)
                c.gpr[3] = 1, c.pc = c.lr;
                return true;
            });
    }

    // Where the pause menu is (observe only; added first so it runs before the pause shortcuts below,
    // which can take over exeSelecting): the launcher shows its Settings button while it is up.
    need("exeSelecting__9PauseMenuFv", [this](CpuContext&) {
        pauseMenuVi.store(mMmio.viFrames(), std::memory_order_relaxed);
        return false;
    });

    // Cosmic Guide off. After enough deaths in a scenario the Cosmic Guide (Dreamer) and its Super
    // Guide form (SuperDreamer) offer to finish the level; both ask
    // GameSequenceFunction::isAllowDreamerMissNum(needed) whether the scenario's miss count is high
    // enough. Answering "no" keeps them away. A guide the player already accepted is a separate
    // check (isPadMode*AndStartId) and keeps working.
    need("isAllowDreamerMissNum__20GameSequenceFunctionFl", [this](CpuContext& c) {
        if (qolValue(Qol::CosmicGuide) == 0) return false;
        c.gpr[3] = 0;
        return true;
    });

    // Music and sound effect volume. Each JAudio2 sound manager mixes its sounds through its own
    // master parameters: JAIStreamMgr (streamed music, the .ast files) and JAISeqMgr (sequenced
    // music) pass a JASSoundParams to every sound's mixOut. The hooks hand those calls a scaled
    // copy instead (volume is the first float), so the game's own fades and pause dimming still
    // apply and nothing it stores is changed.
    auto scaled = [this](CpuContext& c, Qol option, u32 scratch, u32 bytes) {
        const int percent = qolValue(option) * 10;
        if (percent >= 100 || !mMem->isMapped(c.gpr[4], bytes)) return false;
        for (u32 i = 0; i < bytes; i += 4) mMem->write32(scratch + i, mMem->read32(c.gpr[4] + i));
        const float volume = std::bit_cast<float>(mMem->read32(scratch)) * static_cast<float>(percent) / 100.0f;
        mMem->write32(scratch, std::bit_cast<u32>(volume));
        c.gpr[4] = scratch;
        return false;
    };
    need("JAIStreamMgr_mixOut___9JAIStreamFRC14JASSoundParams16JAISoundActivity",
         [scaled](CpuContext& c) { return scaled(c, Qol::MusicVolume, kMusicParams, 0x14); });
    need("JAISeqMgr_mixOut___6JAISeqFRC14JASSoundParams16JAISoundActivity",
         [scaled](CpuContext& c) { return scaled(c, Qol::MusicVolume, kMusicParams + 0x20, 0x14); });
    // Skip galaxy intros. A galaxy's opening (the camera fly-in, ScenarioStarter) and the
    // scenario's opening camera (GameSceneScenarioOpeningCameraState) can already be skipped with
    // A, but only in a scenario visited before: both trySkipTrigger functions ask
    // MR::isAlreadyVisitedCurrentStageAndScenario, then MR::testSystemPadTriggerDecide. With the
    // option on, inside those two functions only (judged by the caller's return address), the
    // first answers yes and the second also takes Start (held). Their other conditions stay: the
    // fly-in still can't be skipped in its first frames, in stages without a pause menu, or where
    // the starter is marked unskippable (+0x159; the very first Sky Station intro is one).
    {
        auto range = [this](const char* name) {
            const u32 a = mSyms.addressOf(name);
            const FuncSym* f = a ? mSyms.containing(a) : nullptr;
            return f ? std::pair<u32, u32>{f->addr, f->addr + f->size} : std::pair<u32, u32>{0, 0};
        };
        const auto starter = range("trySkipTrigger__15ScenarioStarterCFv");
        const auto opening = range("trySkipTrigger__35GameSceneScenarioOpeningCameraStateCFv");
        auto fromSkip = [starter, opening](u32 lr) {
            return (lr >= starter.first && lr < starter.second) || (lr >= opening.first && lr < opening.second);
        };
        need("isAlreadyVisitedCurrentStageAndScenario__2MRFv", [this, fromSkip](CpuContext& c) {
            if (qolValue(Qol::SkipIntros) == 0 || !fromSkip(c.lr)) return false;
            c.gpr[3] = 1;
            return true;
        });
        need("testSystemPadTriggerDecide__2MRFv", [this, fromSkip](CpuContext& c) {
            constexpr u32 kButtonPlus = 0x10;
            if (qolValue(Qol::SkipIntros) == 0 || !fromSkip(c.lr) || !(mPrevButtons & kButtonPlus)) return false;
            c.gpr[3] = 1;
            return true;
        });

        // Skip cutscenes. A cutscene the game allows to be skipped (a DemoExecutor whose JMap
        // entry has DemoSkip set, and the boss demos: Peewee Piranha, Bugaboom, Bowser, Bowser
        // Jr.'s robot, ...) is skipped with A in fn_80020690, but only once it was seen in this
        // play (fn_800249E0, the record fn_80024960 adds to when a demo ends), or once the
        // stage's star was won. With the option on, inside fn_80020690 only, that record answers
        // yes and Start (held) counts as A. The game's own skip then runs as usual (the blank
        // cinema frame, then the demo's end), and cutscenes it never lets you skip stay unskippable:
        // forcing its skip on one (Peach's letter in the prologue, tried) leaves the game on a black
        // screen, because what the scene does when its talk ends (there, the stage change) never runs.
        const auto demoSkip = range("fn_80020690");
        auto fromDemoSkip = [demoSkip](u32 lr) { return lr >= demoSkip.first && lr < demoSkip.second; };
        need("fn_800249E0", [this, fromDemoSkip](CpuContext& c) {
            if (qolValue(Qol::SkipCutscenes) == 0 || !fromDemoSkip(c.lr)) return false;
            c.gpr[3] = 1;
            return true;
        });
        need("testCorePadTriggerA__2MRFl", [this, fromDemoSkip](CpuContext& c) {
            constexpr u32 kButtonPlus = 0x10;
            if (qolValue(Qol::SkipCutscenes) == 0 || !fromDemoSkip(c.lr) || !(mPrevButtons & kButtonPlus)) return false;
            c.gpr[3] = 1;
            return true;
        });

        // The rest can be fast-forwarded instead: see cutsceneFastForward below. These hooks only
        // watch what the game is doing (all return false).
        need("movement__12DemoDirectorFv", [this](CpuContext& c) {
            mDemoDirector = c.gpr[3], mDemoDirVi = mMmio.viFrames();
            return false;
        });
        // Only a talk that holds Mario counts (MR::isPlayerInRush, asked through a GuestChain carried
        // by exeTalk): NPCs on the Starship and in stages also show speech balloons while he walks
        // around, and holding + there used to fast-forward play itself (and press A).
        {
            const u32 talkSelf = mSyms.addressOf("exeTalk__12TalkDirectorFv");
            const u32 inRush = mSyms.addressOf("isPlayerInRush__2MRFv");
            auto talkChain = std::make_shared<GuestChain>();
            need("exeTalk__12TalkDirectorFv", [this, talkSelf, inRush, talkChain](CpuContext& c) {
                if (!inRush) {
                    mTalkVi = mMmio.viFrames();
                    return false;
                }
                if (!talkChain->running) {
                    constexpr u32 kButtonPlus = 0x10;
                    if (qolValue(Qol::SkipCutscenes) == 0 || !(mPrevButtons & kButtonPlus)) return false;  // only asked while + is held
                    talkChain->start({{inRush}});
                }
                if (talkChain->step(c, talkSelf)) return true;
                if (!talkChain->results.empty() && (talkChain->results[0] & 0xFF)) mTalkVi = mMmio.viFrames();
                return false;
            });
        }
        need("exeSlct__12TalkDirectorFv", [this](CpuContext&) {
            mSelectVi = mMmio.viFrames();
            return false;
        });
    }

    // Fast text. TalkTextFormer::updateTalking advances a balloon's text by one step a frame
    // (MR::nextStepTagProcessorRecursive on its layout and text pane: the next characters, and
    // the countdown of the message's wait tags). While B is held it takes kExtraSteps more steps
    // first, through a GuestChain carried by updateTalking itself, so text runs about 5x as fast,
    // pauses included. Pages still turn with A, so choices can't be skipped by accident. A
    // cutscene fast-forward (below) speeds text up the same way.
    {
        const u32 self = mSyms.addressOf("updateTalking__14TalkTextFormerFv");
        const u32 step = mSyms.addressOf("nextStepTagProcessorRecursive__2MRFP11LayoutActorPCc");
        auto chain = std::make_shared<GuestChain>();
        if (self && step) {
            hook("updateTalking__14TalkTextFormerFv", [this, self, step, chain](CpuContext& c) {
                if (chain->running) return chain->step(c, self);
                constexpr u32 kButtonB = 0x400;
                constexpr int kExtraSteps = 4;
                const bool held = qolValue(Qol::FastText) != 0 && (mPrevButtons & kButtonB);
                if (!held && !mCutsceneTurbo.load(std::memory_order_relaxed)) return false;  // or a fast-forward
                const u32 former = c.gpr[3];
                if (!mMem->isMapped(former, 0x10)) return false;
                const u32 layout = mMem->read32(former), pane = mMem->read32(former + 0xC);
                std::vector<GuestChain::Call> calls(kExtraSteps, GuestChain::Call{step, {layout, pane}});
                chain->start(std::move(calls));
                return chain->step(c, self);
            });
        } else {
            log("[qol] symbol not found, option inactive: updateTalking / nextStepTagProcessorRecursive");
        }
    }

    // Detail distance. LodCtrl::update swaps an actor's full model for its middle and low ones
    // as LodCtrl::calcDistanceToCamera grows past mDistToMiddle / mDistToLow; dividing that distance
    // pushes the swaps out (High: 3x as far; Maximum: the full model always). ShadowController
    // hides shadows past the holder's far clip distance (7000 by default, or the zone's
    // FarClipDistance), which grows the same way. Actor clipping is left alone: a clipped actor
    // also stops moving, so changing it would change the game.
    auto needAfter = [this](const char* name, std::function<void(CpuContext&)> after, std::function<bool()> active) {
        if (!hookAfter(name, std::move(after), std::move(active))) log(std::string("[qol] symbol not found, option inactive: ") + name);
    };
    needAfter(
        "calcDistanceToCamera__7LodCtrlCFv",
        [this](CpuContext& c) {
            if (qolValue(Qol::LodDetail) == 1) c.fpr[1].ps0 /= 3.0;
            else c.fpr[1].ps0 = 0.0;
        },
        [this] { return qolValue(Qol::LodDetail) != 0; });
    need("updateFarClipping__16ShadowControllerFf", [this](CpuContext& c) {
        const int level = qolValue(Qol::LodDetail);
        if (level == 1) c.fpr[1].ps0 *= 3.0;
        else if (level == 2) c.fpr[1].ps0 *= 1000.0;
        return false;
    });

    // Pointer aim assist, for a gamepad aiming with the right stick (armed by the frontend).
    // StarPointerTarget::isPointing(pointer, zMargin, radiusMargin) is how Pull Stars, enemies and
    // the other pointer targets ask whether the pointer is on them: its radiusMargin (f2, screen
    // pixels) grows by 20 (Light) or 40 (Strong). Each target's screen position, which isPointing
    // gets from calcScreenPositionFromView, is gathered for the frontend, which pulls the resting
    // pointer toward the nearest one.
    // The star pointer's mode, for the frontend's mouse buttons (Machine::pointerMode): the one
    // StarPointerOnOffController::updateMode leaves set up (+0xCC, -1 for none).
    {
        auto ctl = std::make_shared<u32>(0);
        hook("updateMode__26StarPointerOnOffControllerFv", [ctl](CpuContext& c) {
            *ctl = c.gpr[3];
            return false;
        });
        hookAfter("updateMode__26StarPointerOnOffControllerFv", [this, ctl](CpuContext&) {
            constexpr u32 kModeNow = 0xCC;
            if (!*ctl || !mMem->isMapped(*ctl + kModeNow, 4)) return;
            const int mode = static_cast<s32>(mMem->read32(*ctl + kModeNow));
            if (pointerMode.exchange(mode, std::memory_order_relaxed) != mode) {
                char b[80];
                std::snprintf(b, sizeof b, "[input] pointer mode 0x%X: left click is %s", static_cast<unsigned>(mode), pointerModeIsPlay(mode) ? "B (play)" : "A (menu)");
                log(b);
            }
        });
    }
    {
        const u32 isPointing = mSyms.addressOf("isPointing__17StarPointerTargetCFRCQ29JGeometry8TVec2<f>ff");
        const u32 fromIsPointing = isPointing ? isPointing + 0xAC : 0;  // return address of its calcScreenPositionFromView call
        auto armed = [this] { return aimAssistArmed.load(std::memory_order_relaxed) && qolValue(Qol::AimAssist) != 0; };
        need("isPointing__17StarPointerTargetCFRCQ29JGeometry8TVec2<f>ff", [armed, this](CpuContext& c) {
            if (armed()) c.fpr[2].ps0 += qolValue(Qol::AimAssist) == 1 ? 20.0 : 40.0;
            return false;
        });
        auto pushed = std::make_shared<bool>(false);
        need("calcScreenPositionFromView__17StarPointerTargetCFPQ29JGeometry8TVec2<f>RCQ29JGeometry8TVec3<f>",
             [this, armed, pushed, fromIsPointing](CpuContext& c) {
                 *pushed = c.lr == fromIsPointing && armed() && mAimOut.size() < 64;
                 if (*pushed) mAimOut.push_back(c.gpr[4]);
                 return false;
             });
        needAfter(
            "calcScreenPositionFromView__17StarPointerTargetCFPQ29JGeometry8TVec2<f>RCQ29JGeometry8TVec3<f>",
            [this](CpuContext& c) {
                if (mAimOut.empty()) return;
                const u32 out = mAimOut.back();
                mAimOut.pop_back();
                if (c.gpr[3] == 0 || !mMem->isMapped(out, 8) || mAimBuild.size() >= 256) return;
                const float x = std::bit_cast<float>(mMem->read32(out)), y = std::bit_cast<float>(mMem->read32(out + 4));
                // StarPointerController maps the pointer as screen = (pos + 1) * size / 2.
                mAimBuild.push_back({x / (mScreenW * 0.5f) - 1.0f, y / (mScreenH * 0.5f) - 1.0f});
            },
            [pushed] { return *pushed; });
        // Both return integers (608 or 812 wide in 16:9; the frame's height).
        needAfter("getScreenWidth__2MRFv", [this](CpuContext& c) { if (c.gpr[3] > 0 && c.gpr[3] < 4096) mScreenW = static_cast<float>(c.gpr[3]); }, armed);
        needAfter("getScreenHeight__2MRFv", [this](CpuContext& c) { if (c.gpr[3] > 0 && c.gpr[3] < 4096) mScreenH = static_cast<float>(c.gpr[3]); }, armed);
    }

    // Smooth camera turning. The follow camera (CameraFollow) turns 45 degrees per D-pad press:
    // checkShiftStateToRound asks CameraLocalUtil::testCameraPadTriggerRoundLeft/Right (which ask
    // MR::testCorePadTriggerLeft/Right after ruling out demos and first person), takes the
    // camera's angle with MR::crossToPolar, and calls startRound(angle +- 45 degrees, 0.08 rad a
    // frame). With the option on, a press still turns 45 degrees; once the D-pad has been held
    // for kHoldFrames, the trigger test inside those two functions answers "pressed" every frame
    // and startRound gets a target just kStep ahead of the current angle, so the camera keeps
    // turning at kStep a frame (about 120 degrees a second) and stops when the D-pad is let go.
    // Cameras that don't turn (fixed, 2D) and the follow camera's wall checks are unchanged.
    // Only the follow and tower cameras turn at all (Starship Mario's, for one); most stages
    // use cameras placed by the level designers, which ignore the D-pad either way.
    {
        auto range = [this](const char* name) {
            const u32 a = mSyms.addressOf(name);
            const FuncSym* f = a ? mSyms.containing(a) : nullptr;
            return f ? std::pair<u32, u32>{f->addr, f->addr + f->size} : std::pair<u32, u32>{0, 0};
        };
        auto in = [](std::pair<u32, u32> r, u32 lr) { return lr >= r.first && lr < r.second; };
        const auto testLeft = range("testCameraPadTriggerRoundLeft__15CameraLocalUtilFv");
        const auto testRight = range("testCameraPadTriggerRoundRight__15CameraLocalUtilFv");
        const auto shift = range("checkShiftStateToRound__12CameraFollowFRCQ29JGeometry8TVec3<f>RCQ29JGeometry8TVec3<f>");
        struct Turn {
            u64 pressedAt[2] = {~0ull, ~0ull};  // VI frame of the real press, per side
            bool repeat = false;                // this frame's trigger is a held repeat
            bool fromShift = false;             // the trigger test was asked by checkShiftStateToRound
            u32 angleOut = 0;                   // crossToPolar's angleY output
            float angle = 0;                    // the camera's current angle around the target
        };
        auto turn = std::make_shared<Turn>();
        auto on = [this] { return qolValue(Qol::FreeCamera) != 0; };
        constexpr u64 kHoldFrames = 12;
        constexpr double kStep = 0.035;
        // Only the turn itself repeats: CameraDirector::controlCameraSE asks the same trigger tests
        // to play the turn (or "can't turn") sound and icon, and keeps its one-per-press behaviour.
        for (const char* fn : {"testCameraPadTriggerRoundLeft__15CameraLocalUtilFv", "testCameraPadTriggerRoundRight__15CameraLocalUtilFv"}) {
            need(fn, [on, in, shift, turn](CpuContext& c) {
                turn->fromShift = on() && in(shift, c.lr);
                return false;
            });
        }
        for (int side = 0; side < 2; side++) {
            const char* fn = side == 0 ? "testCorePadTriggerLeft__2MRFl" : "testCorePadTriggerRight__2MRFl";
            const auto from = side == 0 ? testLeft : testRight;
            auto active = std::make_shared<bool>(false);
            need(fn, [on, in, from, active](CpuContext& c) {
                *active = on() && in(from, c.lr);
                return false;
            });
            needAfter(
                fn,
                [this, side, turn](CpuContext& c) {
                    const u32 held = mPrevButtons & (side == 0 ? 0x1u : 0x2u);  // Wii Remote D-pad left / right
                    const u64 now = mMmio.viFrames();
                    if (c.gpr[3]) {
                        turn->pressedAt[side] = now, turn->repeat = false;
                    } else if (held && turn->fromShift && turn->pressedAt[side] != ~0ull && now >= turn->pressedAt[side] + kHoldFrames) {
                        c.gpr[3] = 1, turn->repeat = true;
                    } else if (!held) {
                        turn->pressedAt[side] = ~0ull;
                    }
                },
                [active] { return *active; });
        }
        auto polarActive = std::make_shared<bool>(false);
        need("crossToPolar__2MRFRCQ29JGeometry8TVec3<f>RCQ29JGeometry8TVec3<f>PfPfPf", [on, in, shift, turn, polarActive](CpuContext& c) {
            *polarActive = on() && in(shift, c.lr) && turn->repeat;
            if (*polarActive) turn->angleOut = c.gpr[7];
            return false;
        });
        needAfter(
            "crossToPolar__2MRFRCQ29JGeometry8TVec3<f>RCQ29JGeometry8TVec3<f>PfPfPf",
            [this, turn](CpuContext&) {
                if (mMem->isMapped(turn->angleOut, 4)) turn->angle = std::bit_cast<float>(mMem->read32(turn->angleOut));
            },
            [polarActive] { return *polarActive; });
        need("startRound__12CameraFollowFff", [on, in, shift, turn](CpuContext& c) {
            if (!on() || !in(shift, c.lr) || !turn->repeat) return false;
            turn->repeat = false;
            const double direction = c.fpr[1].ps0 > turn->angle ? 1.0 : -1.0;  // the game passed angle +- 45 degrees
            c.fpr[1].ps0 = turn->angle + direction * kStep;
            return false;
        });
    }

    // Pause menu shortcuts: in a stage's pause menu, - asks "Restart this stage?" and 1 asks to
    // switch between Mario and Luigi (D-pad down no longer does: it was too easy to press by accident), in the menu's own yes/no box (the one "Return to the World
    // Map" uses). PauseMenu::exeSelecting, on the press: GameSequence-side checks first
    // (isInvalidBackMarioFaceShipOrWorldMap: not on the Starship or the World Map; and
    // isLuigiPlayer), then forceToWaitAllButton and setNerve(Confirm), as the menu does itself.
    // exeConfirm shows the box with SysInfoWindow::appear; right after, the box's text is
    // replaced (MR::setTextBoxMessageRecursive on "TxtConfirm"). On "yes" exeConfirm starts its
    // wipe and calls requestChangeStageWorldMap, which becomes
    // GameSequenceFunction::restartCurrentStageAndClearAfterMiss (the game's own scenario retry)
    // or prepareStageResetLuigiIntrusively (what the Luigi NPC uses: switch, then restart).
    //
    // On the World Map and the Starship the switch works too (restart doesn't). There the menu's
    // yes/no box is the game's "quit" question and "yes" calls
    // notifyToGameSequenceProgressToEndScene; for the switch that becomes forceLuigiPlayer or
    // forceMarioPlayer, then the place is loaded again with the new character:
    // requestChangeStageWorldMap, or requestChangeStageMarioFaceShip(0, -1) (the Starship's plain
    // visit). A scene loads the player's model archive from that choice (fn_800602B0).
    //
    // Before the ending the game turns Luigi back into Mario on every return to the World Map or
    // the Starship (if (!isOnGameEventFlagNormalEnding()) forceMarioPlayer() in
    // requestChangeStageWorldMap, fn_804D6670 and fn_804D5DF0). A switch to Luigi made here
    // sticks: those three calls are skipped until a switch back to Mario, a return to the title
    // or the file select, or the option being turned off.
    {
        constexpr u32 kConfirmNerve = 0x807D5734;                     // PauseMenu's Confirm nerve (.sbss)
        constexpr u32 kPaneName = 0x80002880, kText = 0x80002890;     // scratch: "TxtConfirm", UTF-16 text
        constexpr u32 kButtonMinus = 0x1000, kButtonOne = 0x200;
        struct Shortcut {
            GuestChain chain;
            int stage = 0;  // 1: checks running, 2: opening the box
            int mode = 0;   // 0 none, 1 restart, 2 switch Mario / Luigi, 3 play as `target` (the launcher's character list)
            int target = 0;
            bool luigi = false, prevMinus = false, prevOne = false;
            bool hub = false, ship = false;  // the press came on the World Map / the Starship
            bool sticky = false;             // Luigi chosen here: keep him on returns to the map
            GuestChain hubChain;
            u32 menu = 0, player = 0;
        };
        auto sc = std::make_shared<Shortcut>();
        auto range = [this](const char* name) {
            const u32 a = mSyms.addressOf(name);
            const FuncSym* f = a ? mSyms.containing(a) : nullptr;
            return f ? std::pair<u32, u32>{f->addr, f->addr + f->size} : std::pair<u32, u32>{0, 0};
        };
        const auto confirm = range("exeConfirm__9PauseMenuFv");
        auto fromConfirm = [confirm](u32 lr) { return lr >= confirm.first && lr < confirm.second; };
        const u32 selecting = mSyms.addressOf("exeSelecting__9PauseMenuFv");
        const u32 isInvalid = mSyms.addressOf("isInvalidBackMarioFaceShipOrWorldMap__23@unnamed@PauseMenu_cpp@Fv");
        const u32 isLuigi = mSyms.addressOf("isLuigiPlayer__16GameDataFunctionFv");
        const u32 forceWait = mSyms.addressOf("forceToWaitAllButton__9PauseMenuFv");
        const u32 setNerve = mSyms.addressOf("setNerve__11LayoutActorCFPC5Nerve");
        const u32 setText = mSyms.addressOf("setTextBoxMessageRecursive__2MRFP11LayoutActorPCcPCw");
        const u32 restart = mSyms.addressOf("restartCurrentStageAndClearAfterMiss__20GameSequenceFunctionFv");
        const u32 switchChar = mSyms.addressOf("prepareStageResetLuigiIntrusively__20GameSequenceFunctionFbRCQ29JGeometry8TVec3<f>");
        const u32 isShip = mSyms.addressOf("isStageMarioFaceShip__2MRFv");
        const u32 notifyEnd = mSyms.addressOf("notifyToGameSequenceProgressToEndScene__20GameSequenceFunctionFv");
        const u32 forceLuigi = mSyms.addressOf("forceLuigiPlayer__16GameDataFunctionFv");
        const u32 forceMario = mSyms.addressOf("forceMarioPlayer__16GameDataFunctionFv");
        const u32 toWorldMap = mSyms.addressOf("requestChangeStageWorldMap__20GameSequenceFunctionFv");
        const u32 toStarship = mSyms.addressOf("requestChangeStageMarioFaceShip__20GameSequenceFunctionFll");
        const std::array<std::pair<u32, u32>, 3> keepLuigi = {range("requestChangeStageWorldMap__20GameSequenceFunctionFv"), range("fn_804D6670"),
                                                             range("fn_804D5DF0")};
        const bool hubSwitch = isShip && notifyEnd && forceLuigi && forceMario && toWorldMap && toStarship;
        if (!hubSwitch) log("[qol] Mario/Luigi switch on the World Map and the Starship inactive: a symbol was not found");
        if (selecting && isInvalid && isLuigi && forceWait && setNerve && setText && restart && switchChar && confirm.first) {
            hook("control__10MarioActorFv", [this, sc](CpuContext& c) {
                sc->player = mVoiceListener = c.gpr[3];
                return false;
            });
            hook("exeSelecting__9PauseMenuFv", [this, sc, selecting, isInvalid, isLuigi, isShip, hubSwitch, forceWait, setNerve](CpuContext& c) {
                if (sc->chain.running) {
                    if (sc->chain.step(c, selecting)) return true;
                    if (sc->stage == 1) {
                        const auto& r = sc->chain.results;
                        const bool invalid = r.size() > 0 && r[0] != 0;  // on the World Map or the Starship
                        sc->luigi = r.size() > 1 && r[1] != 0;
                        sc->hub = invalid, sc->ship = invalid && r.size() > 2 && r[2] != 0;
                        if (invalid && (sc->mode == 1 || !hubSwitch)) {
                            sc->stage = sc->mode = 0;
                            return false;
                        }
                        sc->stage = 2;
                        sc->chain.start({{forceWait, {sc->menu}}, {setNerve, {sc->menu, kConfirmNerve}}});
                        return sc->chain.step(c, selecting);
                    }
                    sc->stage = 0;
                    c.pc = c.lr;  // the menu is in Confirm now: skip this frame's selection
                    return true;
                }
                sc->mode = 0;
                const bool minus = (mPrevButtons & kButtonMinus) != 0, one = (mPrevButtons & kButtonOne) != 0;
                int want = 0;
                // Testing: G2C_PICK=<VI frame>:<character id>[;<VI frame>:<character id>...] picks that
                // character from the list (as the launcher's Character list does) once the pause menu
                // is up after that frame, each in turn.
                static std::string pick = std::getenv("G2C_PICK") ? std::getenv("G2C_PICK") : "";
                if (!pick.empty()) {
                    const u64 at = std::strtoull(pick.c_str(), nullptr, 10);
                    const std::size_t colon = pick.find(':'), semi = pick.find(';');
                    if (colon != std::string::npos && mMmio.viFrames() >= at) {
                        const std::string id = pick.substr(colon + 1, semi == std::string::npos ? std::string::npos : semi - colon - 1);
                        const QolInfo& q = qolInfo(Qol::Character);
                        for (int i = 0; i < q.count; i++)
                            if (id == q.ids[i]) requestCharacter = i;
                        pick = semi == std::string::npos ? std::string() : pick.substr(semi + 1);
                    }
                }
                const bool asked = requestCharacterSwitch.exchange(false);  // a launcher request for Mario <-> Luigi
                const int picked = requestCharacter.exchange(-1);           // the launcher's character list
                if (picked >= 0 && picked < static_cast<int>(Character::Count)) want = 3, sc->target = picked;
                else if (minus && !sc->prevMinus && qolValue(Qol::PauseRestart) != 0) want = 1;
                else if (asked || (one && !sc->prevOne && qolValue(Qol::PauseSwitch) != 0)) want = 2;
                sc->prevMinus = minus, sc->prevOne = one;
                if (!want) return false;
                sc->mode = want, sc->menu = c.gpr[3], sc->stage = 1;
                if (isShip) sc->chain.start({{isInvalid, {}}, {isLuigi, {}}, {isShip, {}}});
                else sc->chain.start({{isInvalid, {}}, {isLuigi, {}}});
                return sc->chain.step(c, selecting);
            });
            needAfter(
                "appear__13SysInfoWindowFPCcQ213SysInfoWindow11SysInfoTypeQ213SysInfoWindow14SysInfoTextPosQ213SysInfoWindow18SysInfoMessageType",
                [this, sc, setText](CpuContext& c) {
                    const std::string ask = std::string("Play as ") + characterInfo(sc->target).name + "?";
                    const char* text = sc->mode == 1 ? "Restart this stage?" : sc->mode == 3 ? ask.c_str() : sc->luigi ? "Switch to Mario?" : "Switch to Luigi?";
                    const char* pane = "TxtConfirm";
                    for (u32 i = 0; i <= std::strlen(pane); i++) mMem->write8(kPaneName + i, static_cast<u8>(pane[i]));
                    for (u32 i = 0; i <= std::strlen(text); i++) mMem->write16(kText + i * 2, static_cast<u8>(text[i]));
                    for (u32 i = 0; i < 12; i += 4) mMem->write32(0x800028F0u + i, 0);  // a zero TVec3f
                    c.gpr[3] = mMem->read32(sc->menu + 0x54);  // PauseMenu's SysInfoWindow
                    c.gpr[4] = kPaneName, c.gpr[5] = kText;
                    c.pc = setText;  // tail call; returns to exeConfirm
                },
                [sc, fromConfirm, this] { return sc->mode != 0 && fromConfirm(mCpu->lr); });
            need("requestChangeStageWorldMap__20GameSequenceFunctionFv", [this, sc, fromConfirm, restart, switchChar](CpuContext& c) {
                if (sc->mode == 0 || !fromConfirm(c.lr)) return false;
                if (sc->mode == 1) {
                    c.pc = restart;
                } else {
                    // The character now played: Mario <-> Luigi for the shortcut, the picked one for
                    // the list. Its look and movement are made as the stage starts again.
                    const int now = sc->mode == 3 ? sc->target : sc->luigi ? static_cast<int>(Character::Mario) : static_cast<int>(Character::Luigi);
                    const bool toLuigi = characterInfo(now).luigiBase;
                    qol.v[static_cast<int>(Qol::Character)].store(now);
                    characterSwitched.store(now);
                    if (repaintIcons) repaintIcons();
                    voices.play(now, VoiceAction::Select);
                    sc->sticky = toLuigi;
                    if (toLuigi == sc->luigi) {
                        c.pc = restart;  // same brother underneath: the game's own stage retry
                    } else {
                        c.gpr[3] = toLuigi ? 1 : 0;
                        // The wipe closes on Mario (LiveActor::mPosition), or on the origin if he wasn't seen.
                        c.gpr[4] = sc->player ? sc->player + 0x14 : 0x800028F0u;  // SMG2: mPosition at 0x14
                        c.pc = switchChar;
                    }
                }
                sc->mode = 0;
                return true;
            });
            if (hubSwitch) {
                need("notifyToGameSequenceProgressToEndScene__20GameSequenceFunctionFv",
                     [this, sc, fromConfirm, notifyEnd, forceLuigi, forceMario, toWorldMap, toStarship](CpuContext& c) {
                         if (!sc->hubChain.running) {
                             if (sc->mode < 2 || !sc->hub || !fromConfirm(c.lr)) return false;
                             const int now = sc->mode == 3 ? sc->target : sc->luigi ? static_cast<int>(Character::Mario) : static_cast<int>(Character::Luigi);
                             const bool toLuigi = characterInfo(now).luigiBase;
                             qol.v[static_cast<int>(Qol::Character)].store(now);
                             characterSwitched.store(now);
                             if (repaintIcons) repaintIcons();
                             voices.play(now, VoiceAction::Select);
                             sc->sticky = toLuigi;
                             sc->hubChain.start({{toLuigi ? forceLuigi : forceMario, {}}});
                         }
                         if (sc->hubChain.step(c, notifyEnd)) return true;
                         // Switched (registers and LR are exeConfirm's again): load the place anew.
                         if (sc->ship) c.gpr[3] = 0, c.gpr[4] = ~0u, c.pc = toStarship;
                         else c.pc = toWorldMap;
                         sc->mode = 0;
                         return true;
                     });
                hook("forceMarioPlayer__16GameDataFunctionFv", [this, sc, keepLuigi](CpuContext& c) {
                    if (!sc->sticky) return false;
                    if (qolValue(Qol::PauseSwitch) != 0) {
                        for (const auto& k : keepLuigi) {
                            if (c.lr >= k.first && c.lr < k.second) {
                                c.pc = c.lr;  // keep Luigi
                                return true;
                            }
                        }
                    }
                    sc->sticky = false;  // any other switch to Mario (title, file select, the Luigi NPC, ...)
                    return false;
                });
            }
        } else {
            log("[qol] pause menu shortcuts inactive: a symbol was not found");
        }
    }

    // Luigi chosen (or a character with Luigi underneath) while the game plays Mario: a reloaded save
    // starts as Mario, as the game does, so Luigi's choice from an earlier session would play Mario's
    // model and voice. Each scene picks its player's voice set (Mario's or Luigi's wave sets) in
    // GameSystemSceneController::exeChangeWaveBank (MR::isPlayerLuigi -> AudSystemWrapper::
    // loadStageWaveData) and his model after it, so on that nerve's first step the game is made
    // Luigi first (GameDataFunction::forceLuigiPlayer, as the pause menu's switch does). Never the
    // other way: a Luigi of the game's own (its Luigi NPC) stays.
    {
        const u32 waveBank = mSyms.addressOf("exeChangeWaveBank__25GameSystemSceneControllerFv");
        const u32 created = mSyms.addressOf("isCreatedGameDataHolder__18GameSystemFunctionFv");
        const u32 isLuigi = mSyms.addressOf("isLuigiPlayer__16GameDataFunctionFv");
        const u32 forceLuigi = mSyms.addressOf("forceLuigiPlayer__16GameDataFunctionFv");
        struct Sync {
            GuestChain chain;
            int stage = 0;  // 1: is there a save, 2: is it Luigi, 3: making it Luigi
        };
        auto sy = std::make_shared<Sync>();
        if (waveBank && created && isLuigi && forceLuigi) {
            hook("exeChangeWaveBank__25GameSystemSceneControllerFv", [this, sy, waveBank, created, isLuigi, forceLuigi](CpuContext& c) {
                if (!sy->chain.running) {
                    const u32 spine = mMem->isMapped(c.gpr[3] + 0x118, 4) ? mMem->read32(c.gpr[3] + 0x118) : 0;
                    if (!mMem->isMapped(spine + 0xC, 4) || mMem->read32(spine + 0xC) != 0) return false;  // its first step only
                    if (!characterInfo(qolValue(Qol::Character)).luigiBase) return false;
                    // a stage only (+0x8C the scene, +0xCC its stage: "Logo", "Game" "FileSelect"...):
                    // made Luigi at the file select, the game ran out of memory on the Starship
                    const std::string scene = guest_string(*mMem, c.gpr[3] + 0x8C, 31), stage = guest_string(*mMem, c.gpr[3] + 0xCC, 63);
                    if (scene != "Game" || stage.empty() || stage == "FileSelect") return false;
                    sy->stage = 1;
                    sy->chain.start({{created, {}}});
                }
                if (sy->chain.step(c, waveBank)) return true;
                const bool yes = !sy->chain.results.empty() && (sy->chain.results[0] & 0xFF) != 0;
                if (sy->stage == 1 && yes) {
                    sy->stage = 2;
                    sy->chain.start({{isLuigi, {}}});
                    return sy->chain.step(c, waveBank);
                }
                if (sy->stage == 2 && !yes) {
                    sy->stage = 3;
                    log("[chars] Luigi chosen, the game plays Mario: switched to Luigi for this stage");
                    sy->chain.start({{forceLuigi, {}}});
                    return sy->chain.step(c, waveBank);
                }
                sy->stage = 0;
                return false;
            });
        }
    }

    // A teammate's puppet's voice: as loud as it is near this player's Mario, full up to 500
    // units, gone at 4000
    auto puppetLoud = [this](u32 from) {
        if (!from || !mMem->isMapped(from, 12) || !mMem->isMapped(mVoiceListener + 0x14, 12)) return 1.0f;
        float d = 0;
        for (u32 k = 0; k < 12; k += 4) {
            const float e = std::bit_cast<float>(mMem->read32(from + k)) - std::bit_cast<float>(mMem->read32(mVoiceListener + 0x14 + k));
            d += e * e;
        }
        return std::clamp(1.0f - (std::sqrt(d) - 500.0f) / 3500.0f, 0.0f, 1.0f);
    };
    // Teammates' Mario and Luigi voices. This player's game has only its own player's voice waves
    // loaded (Mario's, or Luigi's: AudSystem::switchToLuigi turns a voice to Luigi's through its
    // track's port 0xC while the game plays Luigi). A Mario teammate's voice heard by a Luigi
    // player is left Mario's here, and a Luigi teammate's heard by a Mario player turned Luigi's;
    // the game then asks its wave bank for a wave it hasn't loaded and plays nothing, and that wave
    // is read from its .aw file on the disc and played for the teammate instead: on the PC, no Wii
    // memory used. A teammate whose character has its own voice pack clip keeps that clip.
    {
        auto restoreMode = std::make_shared<u32>(0);
        need("switchToLuigi__9AudSystemF10JAISoundIDP14JAISoundHandle", [this, restoreMode, puppetLoud](CpuContext& c) {
            if (mCoopSes.empty() || !mMem->isMapped(c.gpr[4], 4) || !mMem->isMapped(c.gpr[5], 4)) return false;
            const u32 id = mMem->read32(c.gpr[4]);
            if (((id >> 16) & 0xFF) != 1) return false;
            const u32 sound = mMem->read32(c.gpr[5]);
            auto e = std::find_if(mCoopSes.begin(), mCoopSes.end(), [&](const CoopSe& s) { return s.se + 0x10 == sound && s.id == id; });
            if (e == mCoopSes.end() || e->character < 0 || (voiceActionOf(id) != VoiceAction::Count && voices.owns(e->character))) return false;
            const u32 mgr = mMem->read32(c.gpr[3] + 0x95C);
            if (!mMem->isMapped(mgr + 8, 4)) return false;
            const bool luigiHere = mMem->read32(mgr + 8) == 2, luigiThem = characterInfo(e->character).luigiBase;
            if (luigiHere == luigiThem) return false;
            e->cross = true;
            mCrossVoices.push_back({e->source ? e->source : 1, puppetLoud(e->source), mMmio.viFrames()});
            while (mCrossVoices.size() > 8) mCrossVoices.pop_front();
            if (luigiHere) {  // a Mario teammate: Mario's
                c.pc = c.lr;
                return true;
            }
            mMem->write32(mgr + 8, 2), *restoreMode = mgr + 8;  // a Luigi teammate: Luigi's, just for this one
            return false;
        });
        hookAfter("switchToLuigi__9AudSystemF10JAISoundIDP14JAISoundHandle", [this, restoreMode](CpuContext&) {
            if (*restoreMode) mMem->write32(*restoreMode, 1), *restoreMode = 0;
        }, [restoreMode] { return *restoreMode != 0; });
        need("getWaveHandle__16JASBasicWaveBankCFUl", [this](CpuContext& c) {
            if (!mCrossVoices.empty()) mWaveAskBank = c.gpr[3], mWaveAskId = c.gpr[4];
            return false;
        });
        hookAfter("getWaveHandle__16JASBasicWaveBankCFUl", [this](CpuContext& c) {
            const u64 vi = mMmio.viFrames();
            while (!mCrossVoices.empty() && vi > mCrossVoices.front().vi + 20) mCrossVoices.pop_front();
            if (c.gpr[3] != 0 || mCrossVoices.empty() || !mIos) return;
            // the wave among the bank's groups (JASBasicWaveBank: groups +0x24, count +0x28; a group:
            // its TWaveInfo array +0x78 (0x3C each: the JASWaveInfo at +4, the wave's ID at +0x30),
            // count +0x7C, and its .aw file's disc entry number +0x50)
            const u32 bank = mWaveAskBank, want = mWaveAskId;
            const u32 groups = mMem->read32(bank + 0x24), n = mMem->read32(bank + 0x28);
            u32 info = 0, entry = 0;
            for (u32 g = 0; g < n && g < 256 && !info && mMem->isMapped(groups + g * 4, 4); g++) {
                const u32 grp = mMem->read32(groups + g * 4);
                if (!mMem->isMapped(grp + 0x78, 8)) continue;
                const u32 arr = mMem->read32(grp + 0x78), cnt = mMem->read32(grp + 0x7C);
                for (u32 i = 0; i < cnt && i < 4096 && mMem->isMapped(arr + i * 0x3C, 0x3C); i++)
                    if (mMem->read32(arr + i * 0x3C + 0x30) == want) {
                        info = arr + i * 0x3C + 4, entry = mMem->read32(grp + 0x50);
                        break;
                    }
            }
            if (!info) return;
            const CrossVoice v = mCrossVoices.front();
            mCrossVoices.pop_front();
            const int format = mMem->read8(info);
            const float rate = std::bit_cast<float>(mMem->read32(info + 4));
            const u32 off = mMem->read32(info + 8), len = mMem->read32(info + 0xC);
            const u64 key = static_cast<u64>(entry) << 32 | off;
            std::vector<u8> bytes;
            std::string file;
            if (!voices.hasWave(key)) {
                auto f = mAwFiles.find(entry);
                if (f == mAwFiles.end()) {
                    std::string rel;
                    walkFst(mIos->fst, [&](u32 index, const std::string& path, u32, u32) {
                        if (index == entry) rel = path;
                    });
                    std::vector<u8> all;
                    if (!rel.empty()) {
                        std::ifstream in(discHostPath(mIos->gameData, mIos->patchRoots, rel), std::ios::binary);
                        all.assign(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
                    }
                    file = rel.empty() ? std::string("no file") : rel;
                    f = mAwFiles.emplace(entry, std::move(all)).first;
                }
                if (static_cast<u64>(off) + len <= f->second.size()) bytes.assign(f->second.begin() + off, f->second.begin() + off + len);
            }
            const bool played = mDsp && voices.playWave(key, bytes.empty() ? nullptr : &bytes, format, rate, mDsp->coefs(), v.speaker, v.gain);
            static int told = 0;
            if (told < 12 || !played) {
                told++;
                char b[224];
                std::snprintf(b, sizeof b, "[coop] a teammate's voice from the other wave set: wave %u (%s, offset %X, %u bytes, format %d, %.0f Hz)%s", want,
                              file.empty() ? "file read before" : file.c_str(), off, len, format, rate, played ? "" : ": not played");
                log(b);
            }
        }, [this] { return !mCrossVoices.empty(); });
    }

    // testing: G2C_CHIMP_PROBE=1 turns each small jump's voice, as it starts, into the next of the
    // Chimp's (SE_SV_SASURAI_*), and logs every wave the wave banks are asked for in the 30 frames
    // after: its .aw file, offset, size, format and rate. That's how his voice's waves were found.
    if (std::getenv("G2C_CHIMP_PROBE")) {
        struct Probe {
            int next = 0;
            u64 vi = 0;
            u32 bank = 0, wave = 0;
        };
        auto pr = std::make_shared<Probe>();
        static constexpr u32 kChimp[] = {0xA0183, 0xA0184, 0xA0185, 0xA0186, 0xA0187, 0xA0188, 0xA0189, 0xA018A, 0xA018B, 0xA018C, 0xA0198};
        need("startSound__8JAISeMgrF10JAISoundIDP14JAISoundHandlePCQ29JGeometry8TVec3<f>", [this, pr](CpuContext& c) {
            if (!mMem->isMapped(c.gpr[4], 4)) return false;
            const u32 id = mMem->read32(c.gpr[4]);
            if (id != 0x10000) return false;  // the small jump's voice only: one Chimp voice per jump
            const u32 to = kChimp[pr->next++ % std::size(kChimp)];
            mMem->write32(c.gpr[4], to);
            pr->vi = mMmio.viFrames();
            char b[96];
            std::snprintf(b, sizeof b, "[chimp] voice 0x%08X played as 0x%08X", id, to);
            log(b);
            return false;
        });
        need("getWaveHandle__16JASBasicWaveBankCFUl", [this, pr](CpuContext& c) {
            pr->bank = c.gpr[3], pr->wave = c.gpr[4];
            return false;
        });
        hookAfter("getWaveHandle__16JASBasicWaveBankCFUl", [this, pr](CpuContext& c) {
            if (mMmio.viFrames() > pr->vi + 30 || !mIos) return;
            const u32 bank = pr->bank, want = pr->wave;
            const u32 groups = mMem->read32(bank + 0x24), n = mMem->read32(bank + 0x28);
            for (u32 g = 0; g < n && g < 256 && mMem->isMapped(groups + g * 4, 4); g++) {
                const u32 grp = mMem->read32(groups + g * 4);
                if (!mMem->isMapped(grp + 0x78, 8)) continue;
                const u32 arr = mMem->read32(grp + 0x78), cnt = mMem->read32(grp + 0x7C);
                for (u32 i = 0; i < cnt && i < 4096 && mMem->isMapped(arr + i * 0x3C, 0x3C); i++) {
                    if (mMem->read32(arr + i * 0x3C + 0x30) != want) continue;
                    const u32 info = arr + i * 0x3C + 4, entry = mMem->read32(grp + 0x50);
                    std::string file = "?";
                    walkFst(mIos->fst, [&](u32 index, const std::string& path, u32, u32) {
                        if (index == entry) file = path;
                    });
                    char b[256];
                    std::snprintf(b, sizeof b, "[chimp] wave %u: %s offset %X, %u bytes, format %d, %.0f Hz, %s", want, file.c_str(), mMem->read32(info + 8),
                                  mMem->read32(info + 0xC), mMem->read8(info), std::bit_cast<float>(mMem->read32(info + 4)), c.gpr[3] ? "loaded" : "not loaded");
                    log(b);
                    return;
                }
            }
            char b[96];
            std::snprintf(b, sizeof b, "[chimp] wave %u asked of bank %08X: not found among its groups", want, bank);
            log(b);
        });
    }

    // Sound effects go one by one (JAISe::JAISeCategoryMgr_mixOut_, with the category's combined
    // parameters in r5). The title and file select theme is a system sound effect (IDs 0x117 and
    // 0x118, category 0) rather than a stream, so it follows the music volume; muting those two IDs
    // silenced the title and file select music and left their other sounds.
    need("JAISeCategoryMgr_mixOut___5JAISeFbRC14JASSoundParams16JAISoundActivity", [this, puppetLoud](CpuContext& c) {
        constexpr u32 kSoundId = 0x28;  // JAISe: JSULink (0x10), then JAISound with its ID at +0x18
        const u32 id = mMem->isMapped(c.gpr[3] + kSoundId, 4) ? mMem->read32(c.gpr[3] + kSoundId) : 0;
        const bool music = id == 0x117 || id == 0x118;
        // The low-health beep: system sound 0x125, started over and over while Mario has 1 HP
        // (the only sound that differed from a 3 HP run on the same route).
        const bool lowHealthBeep = id == 0x125 && qolValue(Qol::LowHpBeep) == 1;
        // testing: G2C_VOICE_ONLY=1 mutes every sound but Mario's and Luigi's voice clips (with
        // G2C_CHIMP_PROBE, every sound but the supporters' voices: the Chimp's)
        static const bool voiceOnly = std::getenv("G2C_VOICE_ONLY") != nullptr;
        static const int kept = std::getenv("G2C_CHIMP_PROBE") ? 0xA : 1;
        const int percent = lowHealthBeep || (voiceOnly && static_cast<int>((id >> 16) & 0xFF) != kept) ? 0 : qolValue(music ? Qol::MusicVolume : Qol::SfxVolume) * 10;
        // Mario's and Luigi's voice clips (sound IDs 0x0001xxxx, the category AudSystem::switchToLuigi
        // also recognises) play at the chosen character's pitch (JASSoundParams::mPitch, +0x08,
        // multiplied into the sound's own pitch).
        // Another player's puppet's sound (coop_players.cpp): their character, not this player's.
        int coopWho = -1;
        u32 coopFrom = 0;
        bool cross = false;
        if (!mCoopSes.empty()) {
            const u64 vi = mMmio.viFrames();
            for (CoopSe& e : mCoopSes)
                if (e.se == c.gpr[3] && e.id == id) coopWho = e.character, coopFrom = e.source, e.seen = vi, cross = e.cross;
            std::erase_if(mCoopSes, [vi](const CoopSe& e) { return vi > e.seen + 8; });
        }
        const int voiceOf = coopWho >= 0 ? coopWho : qolValue(Qol::Character);
        if (coopWho >= 0 && ((id >> 16) & 0xFF) == 1) {
            static bool told = false;
            if (!told) told = true, log(std::string("[coop] another player's voice, as ") + characterInfo(coopWho).name);
        }
        float pitch = ((id >> 16) & 0xFF) == 1 ? characterInfo(voiceOf).voicePitch : 1.0f;
        // The character's own voice clip for this action, if the voice pack has one: played once when
        // the sound starts (a JAISe seen for the first time, or with a new ID), and Mario's clip is
        // silenced for as long as it lasts.
        int finalPercent = percent;
        if (((id >> 16) & 0xFF) == 1) {  // testing: G2C_VOICE_LOG lists each of Mario's voice IDs once, with its action
            static const bool voiceLog = std::getenv("G2C_VOICE_LOG") != nullptr;
            static std::vector<u32> heard;
            if (voiceLog && std::find(heard.begin(), heard.end(), id) == heard.end()) {
                heard.push_back(id);
                const VoiceAction a = voiceActionOf(id);
                char b[96];
                std::snprintf(b, sizeof b, "[voice] 0x%08X at vi=%llu: %s", id, static_cast<unsigned long long>(mMmio.viFrames()),
                              a == VoiceAction::Count ? "not mapped" : kVoiceActionFolders[static_cast<int>(a)]);
                log(b);
            }
        }
        // Another player's puppet: their character's clip, from their own speaker (a clip each, so
        // theirs and this player's don't cut each other off), as loud as the game plays the voice
        // it replaces there (the sound's volume, +0x00 of the parameters), fading with its distance
        // from this player's Mario: full up to 500 units, gone at 4000 (the parameters don't carry
        // the game's own fading with distance).
        if (cross) {
            // a teammate's voice from the wave set this player hasn't loaded: played from the disc
            // (switchToLuigi above), as loud as the game has it here, fading with distance
            const float vol = mMem->isMapped(c.gpr[5], 4) ? std::clamp(std::bit_cast<float>(mMem->read32(c.gpr[5])), 0.0f, 1.0f) : 1.0f;
            voices.setGain(coopFrom ? coopFrom : 1, vol * puppetLoud(coopFrom));
            finalPercent = 0, pitch = 1.0f;
        } else if (((id >> 16) & 0xFF) == 1 && voices.clipCount() > 0) {
            const int who = voiceOf;
            const u32 speaker = coopWho >= 0 ? (coopFrom ? coopFrom : 1) : 0;
            float loud = coopWho < 0 || !mMem->isMapped(c.gpr[5], 4) ? 1.0f : std::clamp(std::bit_cast<float>(mMem->read32(c.gpr[5])), 0.0f, 1.0f);
            if (coopWho >= 0 && coopFrom && mMem->isMapped(coopFrom, 12) && mMem->isMapped(mVoiceListener + 0x14, 12)) {
                float d = 0;
                for (u32 k = 0; k < 12; k += 4) {
                    const float e = std::bit_cast<float>(mMem->read32(coopFrom + k)) - std::bit_cast<float>(mMem->read32(mVoiceListener + 0x14 + k));
                    d += e * e;
                }
                loud *= std::clamp(1.0f - (std::sqrt(d) - 500.0f) / 3500.0f, 0.0f, 1.0f);
            }
            const VoiceAction action = voiceActionOf(id);
            if (action != VoiceAction::Count && voices.has(who, action)) {
                const u64 vi = mMmio.viFrames();
                auto& live = mVoiceSounds;
                live.erase(std::remove_if(live.begin(), live.end(), [vi](const VoiceSound& v) { return vi > v.seen + 4; }), live.end());
                auto it = std::find_if(live.begin(), live.end(), [&](const VoiceSound& v) { return v.se == c.gpr[3]; });
                if (it == live.end() || it->id != id) {
                    voices.play(who, action, speaker, loud);
                    static const bool probe = std::getenv("G2C_CHAR_PROBE") != nullptr;
                    if (probe) std::printf("[chars] voice 0x%08X -> clip of %s (%s, speaker %08X, loudness %.2f)\n", id, kVoiceActionFolders[static_cast<int>(voices.resolve(who, action))],
                                           characterInfo(who).name, speaker, loud);
                    if (it == live.end()) live.push_back({c.gpr[3], id, vi});
                    else it->id = id;
                } else {
                    it->seen = vi;
                    if (coopWho >= 0) voices.setGain(speaker, loud);
                }
                finalPercent = 0, pitch = 1.0f;
            } else if (action != VoiceAction::Count && voices.owns(who)) {
                // a character with a voice pack but no clip for this action (nor its fallbacks):
                // silent rather than Mario's voice
                static const bool probe = std::getenv("G2C_CHAR_PROBE") != nullptr;
                static std::vector<u32> told;
                if (probe && std::find(told.begin(), told.end(), id) == told.end())
                    told.push_back(id), std::printf("[chars] voice 0x%08X (%s) silenced: %s has no clip for it\n", id, kVoiceActionFolders[static_cast<int>(action)],
                                                    characterInfo(who).name);
                finalPercent = 0, pitch = 1.0f;
            }
        }
        // Playing as Yoshi, Mario sits hidden on the saddle: his voice isn't heard (Yoshi's own
        // sounds are Yoshi's), unless a voice pack clip took its place above.
        if (((id >> 16) & 0xFF) == 1 && finalPercent > 0 && voiceOf == static_cast<int>(Character::Yoshi)) finalPercent = 0, pitch = 1.0f;
        if ((finalPercent >= 100 && pitch == 1.0f) || !mMem->isMapped(c.gpr[5], 0x14)) return false;
        for (u32 k = 0; k < 0x14; k += 4) mMem->write32(kSeParams + k, mMem->read32(c.gpr[5] + k));
        if (finalPercent < 100)
            mMem->write32(kSeParams, std::bit_cast<u32>(std::bit_cast<float>(mMem->read32(kSeParams)) * static_cast<float>(finalPercent) / 100.0f));
        if (pitch != 1.0f) {
            mMem->write32(kSeParams + 8, std::bit_cast<u32>(std::bit_cast<float>(mMem->read32(kSeParams + 8)) * pitch));
            static const bool probe = std::getenv("G2C_CHAR_PROBE") != nullptr;  // testing: each voice clip pitched, once
            static std::vector<u32> seen;
            if (probe && std::find(seen.begin(), seen.end(), id) == seen.end()) {
                seen.push_back(id);
                std::printf("[chars] voice 0x%08X at pitch %.2f\n", id, pitch);
            }
        }
        c.gpr[5] = kSeParams;
        return false;
    });
    // Fast Star Bit bank. The Banktoad's bank (StarPieceBank, a layout) moves Star Bits while one
    // of its two arrow buttons is held, all in one unnamed function (fn_80497AC0, the "pressed" and
    // "held" nerves): the press moves one, then after 20 frames it moves a batch every 5 frames
    // (MR::isIntervalStep(5)), of 1, then 6 after 60 frames (MR::isGreaterStep), 11 after 150 and
    // 71 after 240. 9999 Star Bits take about 15 seconds. With the option on, inside that function
    // only (judged by the caller's return address), the interval answers every frame and the three
    // thresholds come 5x sooner (12, 30, 48), so the same hold runs 5x as fast: about 3.5 seconds
    // for 9999. The tap, the 20-frame wait before the repeat, the clamps (the bank's and Mario's
    // counts, 9999) and the OK/Cancel commit are the game's. Its transfer sound and light rumble
    // stay at their usual pace (every 4th frame at most) instead of sounding every frame.
    {
        const u32 bankStart = mSyms.addressOf("fn_80497AC0");
        const FuncSym* bankFn = bankStart ? mSyms.containing(bankStart) : nullptr;
        const u32 bankEnd = bankFn ? bankFn->addr + bankFn->size : 0;
        // The batch's sound and rumble calls sit after the threshold checks (0x80497C3C on).
        auto fromBank = [bankStart, bankEnd](u32 lr) { return bankStart && lr >= bankStart && lr < bankEnd; };
        auto fromBatch = [bankStart, bankEnd](u32 lr) { return bankStart && lr >= bankStart + 0x17C && lr < bankEnd; };
        need("isIntervalStep__2MRFPC11LayoutActorl", [this, fromBank](CpuContext& c) {
            if (qolValue(Qol::FastBank) == 0 || !fromBank(c.lr)) return false;
            c.gpr[3] = 1;
            return true;
        });
        need("isGreaterStep__2MRFPC11LayoutActorl", [this, fromBank](CpuContext& c) {
            if (qolValue(Qol::FastBank) == 0 || !fromBank(c.lr)) return false;
            c.gpr[4] = static_cast<u32>(static_cast<s32>(c.gpr[4]) / 5);
            return false;
        });
        auto throttled = [this, fromBatch, &need](const char* name) {
            need(name, [this, fromBatch, last = u64(0)](CpuContext& c) mutable {
                if (qolValue(Qol::FastBank) == 0 || !fromBatch(c.lr)) return false;
                const u64 vi = mMmio.viFrames();
                if (vi >= last + 4 || vi < last) { last = vi; return false; }
                return true;  // skipped this frame (both calls return nothing the bank reads)
            });
        };
        throttled("fn_800085C0");
        throttled("tryRumblePadVeryWeak__2MRFPCvl");

        // Testing: G2C_BANK=<VI frame> opens the bank screen of the Starship's Banktoad at that
        // frame (StarPieceBank::appear on the bank layout he builds, called in place of one
        // MarioActor::control, so it works wherever he stands), and logs the bank's and Mario's
        // counts after every move (fn_80498000 redraws them; StarPieceBank +0x40 bank, +0x44 Mario).
        if (const char* at = std::getenv("G2C_BANK")) {
            const u64 openAt = std::strtoull(at, nullptr, 10);
            const u32 appear = mSyms.addressOf("appear__13StarPieceBankFv");
            auto bank = std::make_shared<u32>(0);
            need("__ct__13StarPieceBankFPCc", [this, bank](CpuContext& c) {
                *bank = c.gpr[3];
                log("[bank] bank screen built");
                return false;
            });
            need("control__10MarioActorFv", [this, openAt, appear, bank, done = false](CpuContext& c) mutable {
                if (done || !*bank || !appear || mMmio.viFrames() < openAt) return false;
                done = true;
                log("[bank] opening the bank screen at VI " + std::to_string(mMmio.viFrames()));
                c.gpr[3] = *bank;
                c.pc = appear;
                return true;
            });
            need("fn_80498000", [this](CpuContext& c) {
                if (mMem->isMapped(c.gpr[3] + 0x40, 8))
                    log("[bank] VI " + std::to_string(mMmio.viFrames()) + " bank " + std::to_string(static_cast<s32>(mMem->read32(c.gpr[3] + 0x40))) +
                        " mario " + std::to_string(static_cast<s32>(mMem->read32(c.gpr[3] + 0x44))));
                return false;
            });
        }
    }

    // Star Bit bank limit. The bank is a u16 in the SysConfig save (SysConfigFile +0x18 -> +0, and the
    // highest it has ever been at +2), so it can hold 65,535; the game clamps it to 9,999 where it is
    // read (fn_804DE9D0, and fn_804DEA50 for the highest) and written (fn_804DE9F0), and the bank
    // screen (StarPieceBank: bank +0x40, Mario's Star Bits +0x44) stops a deposit at 9,999. With the
    // option on, the three accessors are answered here with 65,535 as the cap, and four instructions
    // of the bank screen are patched while it is open (put back when the option is off): in
    // fn_80497AC0, "bank >= 9999: no deposit" (cmpwi -> cmplwi 0xFFFF) and the room left
    // (subfic 9999 - bank -> xori 0xFFFF, which is 65535 - bank); in fn_80498000, its redraw, the
    // bank's clamp (li 9999 -> lis 1) and the "bank full" arrow check. Mario still carries at most
    // 9,999 (GameDataPlayerStatus), as the HUD counter shows four digits. A save with more than
    // 9,999 in the bank reads as 9,999 with the option off.
    {
        struct Patch { u32 at, orig, raised; };
        static constexpr Patch kPatches[] = {
            {0x80497D50, 0x2C00270F, 0x2800FFFF},  // cmpwi r0, 9999 (bank, before a deposit)
            {0x80497DEC, 0x2000270F, 0x6800FFFF},  // subfic r0, r0, 9999 (the bank's room)
            {0x8049800C, 0x38A0270F, 0x3CA00001},  // li r5, 9999 (clamp of the bank on redraw)
            {0x8049808C, 0x2C00270F, 0x2800FFFF},  // cmpwi r0, 9999 (the deposit arrow)
        };
        auto applied = std::make_shared<int>(-1);  // -1: not checked yet; 0 the game's; 1 raised; 2 unknown code, left alone
        auto sync = [this, applied] {
            const int want = qolValue(Qol::BankLimit) == 0 ? 1 : 0;
            if (*applied == want || *applied == 2) return;
            for (const Patch& p : kPatches) {
                const u32 w = mMem->read32(p.at);
                if (w != p.orig && w != p.raised) {
                    *applied = 2;
                    log("[qol] Star Bit bank limit: unexpected code at " + std::to_string(p.at) + ", left at 9,999");
                    return;
                }
            }
            for (const Patch& p : kPatches) {
                mMem->write32(p.at, want ? p.raised : p.orig);
                if (Jit* j = mInterp->jit()) j->invalidateRange(p.at, 4);
            }
            *applied = want;
        };
        need("appear__13StarPieceBankFv", [sync](CpuContext&) {
            sync();
            return false;
        });
        constexpr u32 kMax = 0xFFFF;
        auto bankData = [this](u32 sys) {
            const u32 d = mMem->isMapped(sys + 0x18, 4) ? mMem->read32(sys + 0x18) : 0;
            return mMem->isMapped(d, 4) ? d : 0u;
        };
        need("fn_804DE9D0", [this, bankData](CpuContext& c) {  // the bank
            const u32 d = bankData(c.gpr[3]);
            if (qolValue(Qol::BankLimit) != 0 || !d) return false;
            c.gpr[3] = mMem->read16(d), c.pc = c.lr;
            return true;
        });
        need("fn_804DEA50", [this, bankData](CpuContext& c) {  // the highest the bank has been
            const u32 d = bankData(c.gpr[3]);
            if (qolValue(Qol::BankLimit) != 0 || !d) return false;
            c.gpr[3] = mMem->read16(d + 2), c.pc = c.lr;
            return true;
        });
        need("fn_804DE9F0", [this, bankData](CpuContext& c) {  // set the bank (and the highest)
            const u32 d = bankData(c.gpr[3]);
            if (qolValue(Qol::BankLimit) != 0 || !d) return false;
            const u32 v = static_cast<u32>(std::clamp(static_cast<s32>(c.gpr[4]), 0, static_cast<s32>(kMax)));
            mMem->write16(d, static_cast<u16>(v));
            if (mMem->read16(d + 2) < v) mMem->write16(d + 2, static_cast<u16>(v));
            c.pc = c.lr;
            return true;
        });
    }

    // Pause on a quick press. The game opens the pause menu only once + (or -) has been held for
    // exactly 12 frames (PauseButtonCheckerInGame::update counts held frames at +0x00 and +0x04;
    // isPermitToPlusPause / isPermitToMinusPause want 12), and not while A or B is held or the
    // remote is shaken (isPermitToPause, MR::isOperatingWPad). A keyboard tap is shorter than 0.2 s,
    // so it never pauses. With the option on, a count of 1 right after update (the first frame the
    // button is seen held) becomes 12: the menu opens at once, once per press, with the game's other
    // conditions unchanged. The count then goes on from 12 and never meets 12 again in that press.
    {
        auto checker = std::make_shared<u32>(0);
        need("update__24PauseButtonCheckerInGameFv", [checker](CpuContext& c) {
            *checker = c.gpr[3];
            return false;
        });
        needAfter(
            "update__24PauseButtonCheckerInGameFv",
            [this, checker](CpuContext&) {
                for (u32 off : {0u, 4u})
                    if (mMem->isMapped(*checker + off, 4) && mMem->read32(*checker + off) == 1) mMem->write32(*checker + off, 12);
            },
            [this] { return qolValue(Qol::QuickPause) != 0; });
    }

    // Comet Medals count at once, and non-stop Green Stars.
    {
        auto fn = [this](const char* name) {
            const u32 a = mSyms.addressOf(name);
            if (!a) log(std::string("[qol] symbol not found, option inactive: ") + name);
            return a;
        };
        const u32 fnStage = fn("getCurrentStageName__2MRFv");
        const u32 fnHasStar = fn("hasPowerStar__16GameDataFunctionFPCcl");
        const u32 fnSetStar = fn("setPowerStar__16GameDataFunctionFPCcl");
        const u32 fnIsNerve = fn("isNerve__9LiveActorCFPC5Nerve");
        const u32 fnLife = fn("getPlayerLife__2MRFv");
        const u32 fnSound = fn("startActionSound__2MRFPC9LiveActorPCclll");
        const u32 fnKill = fn("kill__9LiveActorFv");
        const u32 fnMedal = fn("onGalaxyFlagTicoCoin__16GameDataFunctionFPCc");
        const u32 fnHasMedal = fn("isOnGalaxyFlagTicoCoin__16GameDataFunctionFPCc");
        const u32 collect = fn("collectTicoCoinInStage__20GameSequenceFunctionFv");
        const u32 rushMsg = fn("receiveOtherMsg__9PowerStarFUlP9HitSensorP9HitSensor");
        const bool ready = fnStage && fnHasStar && fnSetStar && fnIsNerve && fnLife && fnSound && fnKill && fnMedal &&
                           fnHasMedal && collect && rushMsg;

        // Comet Medals count at once. Picking up a medal (TicoCoin::exeCollect) calls
        // GameSequenceFunction::collectTicoCoinInStage, which only marks it in the stage's play
        // result (PlayResultInStageHolder +0x60; a checkpoint keeps it through a death, +0x61). The
        // save data gets it (GameDataFunction::onGalaxyFlagTicoCoin) only when a star ends the stage
        // (fn_804D8690, the stage clear). With the option on, the pickup also calls
        // onGalaxyFlagTicoCoin(current stage) right away, through a GuestChain carried by
        // collectTicoCoinInStage itself, which then runs as usual. The medal is in the game's data
        // from then on and is written with the next save (the next star finished, or Save and Quit
        // on the World Map or the Starship), even if the stage is left without a star.
        struct Medal {
            GuestChain chain;
            int phase = 0;
        };
        auto medal = std::make_shared<Medal>();
        if (ready)
            need("collectTicoCoinInStage__20GameSequenceFunctionFv", [this, medal, collect, fnStage, fnMedal, fnHasMedal](CpuContext& c) {
                if (medal->chain.running) {
                    if (medal->chain.step(c, collect)) return true;
                } else {
                    if (qolValue(Qol::KeepMedals) == 0) return false;
                    medal->phase = 1;
                    medal->chain.start({{fnStage}});
                    return medal->chain.step(c, collect);
                }
                const std::vector<u32> r = medal->chain.results;
                if (medal->phase == 1 && !r.empty() && r[0]) {
                    medal->phase = 2;
                    medal->chain.start({{fnMedal, {r[0]}}, {fnHasMedal, {r[0]}}});
                    return medal->chain.step(c, collect);
                }
                if (medal->phase == 2)
                    log(std::string("[qol] comet medal kept at once (in save data: ") + (r.size() > 1 && r[1] ? "yes" : "no") + ")");
                medal->phase = 0;
                return false;
            });

        // Non-stop Green Stars. After the ending, a Green Star mission loads the layers of the
        // mission its star sits in (getPlacedHiddenStarScenarioNo), so the stage can hold more than
        // one Green Star (Sky Station's first mission holds Green Stars 1 and 2;
        // PowerStarEventKeeper::initStarInfoTableAfterPlacement removes green placements outside a
        // Green Star mission). Touching a star sends PowerStar::receiveOtherMsg "auto rush begin"
        // (0x93): the star asks for the star-get demo, Mario takes the star-get pose and the stage
        // ends (GameStageClearSequence, then the stage clear, which puts the star in the save data
        // with GameDataFunction::setPowerStar).
        // With the option on, when the touched star is a Green Star (+0x135, placed as "GreenStar")
        // and another Green Star the save doesn't have yet is still in the stage (+0x70, the dead
        // flag, clear), the hook takes the message instead, in three GuestChain steps carried by
        // receiveOtherMsg:
        //   1. the game's own conditions for the rush (the star is in its waiting nerve, the one
        //      PowerStar::init starts it in, and Mario is alive) and the stage's name;
        //   2. hasPowerStar for this star and for the other Green Stars still in the stage;
        //   3. setPowerStar (if new), the star's "SyStarGet" sound, LiveActor::kill (the star goes
        //      away), then hasPowerStar again for the log;
        // then answers "not taken", so Mario doesn't take the pose and play goes on. The last new
        // Green Star in the stage goes the game's way: star-get demo, stage clear and save, which
        // also writes the ones kept before. Leaving the stage without it, they stay in the game's
        // data and are written with the next save. Anything unexpected (a condition not met, a star
        // the hook didn't see placed) falls back to the game's own star get.
        // Without the star-get demo nothing catches a Mario who jumped off a ledge for the star, so
        // for 6 s after a kept star a fall death is undone and he is put back on his last ground.
        struct Green {
            GuestChain chain;
            int phase = 0;
            u32 star = 0, id = 0, stage = 0;
            bool odyssey = false;     // this touch is kept by Odyssey mode (any star), not as a Green Star
            std::vector<u32> placed;  // every PowerStar built in the current scene
            std::vector<u32> others;  // other Green Stars still in the stage
            u32 mario = 0;              // this scene's MarioActor
            int guard = 0, rescue = 0;  // frames a fall death is undone after a kept star; 2/1: put-back steps left
            bool ground = false;        // kGuardPos holds a ground position from this scene
        };
        auto green = std::make_shared<Green>();
        need("__ct__9GameSceneFv", [green](CpuContext&) {
            green->placed.clear();
            return false;
        });
        need("init__9PowerStarFRC12JMapInfoIter", [green](CpuContext& c) {
            if (std::find(green->placed.begin(), green->placed.end(), c.gpr[3]) == green->placed.end()) green->placed.push_back(c.gpr[3]);
            return false;
        });
        need("__ct__10MarioActorFPCc", [green](CpuContext& c) {  // co-op puppets aren't MarioActors, so this is this player's
            green->mario = c.gpr[3], green->guard = green->rescue = 0, green->ground = false;
            return false;
        });
        constexpr u32 kMsgAutoRushBegin = 0x93;
        constexpr u32 kPowerStarGreen = 0x135, kPowerStarId = 0x90, kLiveActorDead = 0x70;
        constexpr u32 kNrvPowerStarWait = 0x807D40F4;  // PowerStar::init's first nerve; the rush starts only from it
        constexpr u32 kSyStarGet = 0x806A84F0;         // "SyStarGet", PowerStar's own sound (its strings at 0x806A83B8 + 0x138)
        const bool soundOk = mMem->isMapped(kSyStarGet, 10) && mMem->read32(kSyStarGet) == 0x53795374u;  // "SySt"
        auto starAlive = [this](u32 a) {
            return mMem->isMapped(a, 0x140) && mMem->read8(a + kLiveActorDead) == 0 && static_cast<s32>(mMem->read32(a + kPowerStarId)) > 0;
        };
        const u32 fnGrand = fn("isGrandStarInCurrentStage__2MRFl");
        const u32 fnSave = fn("startGameDataSaveSequence__20GameSequenceFunctionFbbb");
        auto greenAlive = [this](u32 a) {
            return mMem->isMapped(a, 0x140) && mMem->read8(a + kPowerStarGreen) != 0 && mMem->read8(a + kLiveActorDead) == 0 &&
                   static_cast<s32>(mMem->read32(a + kPowerStarId)) > 0;
        };
        if (ready)
            need("receiveOtherMsg__9PowerStarFUlP9HitSensorP9HitSensor",
                 [this, green, greenAlive, starAlive, rushMsg, fnIsNerve, fnLife, fnStage, fnHasStar, fnSetStar, fnSound, fnKill, fnGrand, fnSave,
                  soundOk](CpuContext& c) {
                     if (green->chain.running) {
                         if (green->chain.step(c, rushMsg)) return true;
                     } else {
                         if (c.gpr[4] != kMsgAutoRushBegin) return false;
                         const u32 star = c.gpr[3];
                         const bool odyssey = qolValue(Qol::Odyssey) != 0 && fnGrand && fnSave && starAlive(star);
                         green->others.clear();
                         if (!odyssey) {
                             if (qolValue(Qol::NonStopGreen) == 0 || !greenAlive(star)) return false;
                             green->others.clear();
                             for (u32 g : green->placed)
                                 if (g != star && greenAlive(g)) green->others.push_back(g);
                             if (green->others.empty()) return false;
                         }
                         green->odyssey = odyssey;
                         green->star = star, green->id = mMem->read32(star + kPowerStarId), green->phase = 1;
                         std::vector<GuestChain::Call> calls{{fnIsNerve, {star, kNrvPowerStarWait}}, {fnLife}, {fnStage}};
                         if (odyssey) calls.push_back({fnGrand, {green->id}});
                         green->chain.start(std::move(calls));
                         return green->chain.step(c, rushMsg);
                     }
                     // A chain ended; the registers are back as the game passed them.
                     const std::vector<u32> r = green->chain.results;
                     if (green->phase == 1) {
                         if (r.size() < 3 || r[0] == 0 || static_cast<s32>(r[1]) <= 0 || r[2] == 0 || (green->odyssey && (r.size() < 4 || (r[3] & 0xFF)))) {
                             green->phase = 0;  // not in its waiting state, Mario down, or a Grand Star: the game's own star get
                             return false;
                         }
                         green->stage = r[2];
                         std::vector<GuestChain::Call> calls{{fnHasStar, {green->stage, green->id}}};
                         for (u32 g : green->others) calls.push_back({fnHasStar, {green->stage, mMem->read32(g + kPowerStarId)}});
                         green->phase = 2;
                         green->chain.start(std::move(calls));
                         return green->chain.step(c, rushMsg);
                     }
                     if (green->phase == 2) {
                         bool anotherNew = false;
                         for (std::size_t i = 1; i < r.size(); i++) anotherNew = anotherNew || r[i] == 0;
                         if (r.empty() || (!green->odyssey && !anotherNew)) {  // the last new one: the game's own star get
                             green->phase = 0;
                             return false;
                         }
                         std::vector<GuestChain::Call> calls;
                         if (r[0] == 0) {
                             calls.push_back({fnSetStar, {green->stage, green->id}});
                             coopWorldSend(kWorldStarKeptKind, green->id);  // co-op: teammates get it too, nobody's stage ends
                         }
                         if (soundOk) calls.push_back({fnSound, {green->star, kSyStarGet, ~0u, ~0u, ~0u}});
                         calls.push_back({fnKill, {green->star}});
                         // Odyssey mode: the save the game makes after a star (no question asked), so the
                         // star is kept even if the stage is left without another.
                         if (green->odyssey && r[0] == 0) calls.push_back({fnSave, {1, 0, 0}});
                         calls.push_back({fnHasStar, {green->stage, green->id}});
                         green->phase = 3;
                         green->chain.start(std::move(calls));
                         return green->chain.step(c, rushMsg);
                     }
                     if (green->phase == 3)
                         log(std::string("[qol] ") + (green->odyssey ? "star " : "green star ") + std::to_string(green->id) + " kept, play goes on (in save data: " +
                             (!r.empty() && r.back() ? "yes" : "no") + ")");
                     if (green->phase == 3 && green->ground) green->guard = 360;  // 6 s: a fall after the grab is undone
                     green->phase = 0;
                     c.gpr[3] = 0;  // not taken: no star-get pose, no demo
                     return true;
                 });

        // Green Star radar. While a Green Star the save doesn't have yet is in the stage (one of the
        // placed PowerStars above: green, alive, hasPowerStar no), a soft chime (the star tally's
        // SE_SY_RESULT_POW_STAR_INC, through MR::startSystemSE) sounds within kRange of it, faster as
        // Mario gets closer: every 90 frames at the edge down to every 8 next to it. Which stars
        // are owned is asked once per star and scene (getCurrentStageName, then hasPowerStar for
        // each, chained on the result). Both run in a GuestChain carried by MarioActor::control,
        // Mario at +0x14 and the stars' positions at +0x14 (LiveActor::mPosition).
        {
            constexpr u32 kChime = 0x806F7A3C;  // "SE_SY_RESULT_POW_STAR_INC"
            constexpr float kRange = 3500.0f;
            const u32 fnSe = fn("startSystemSE__2MRFPCcll");
            const u32 control = fn("control__10MarioActorFv");
            const bool chimeOk = mMem->isMapped(kChime, 26) && mMem->read32(kChime) == 0x53455F53u;  // "SE_S"
            struct Radar {
                GuestChain chain;
                std::map<u32, int> owned;  // star actor -> 1 owned, 0 not, absent: not asked yet
                std::vector<u32> asked;    // the stars the running chain asks about
                u64 lastChime = 0;
            };
            auto radar = std::make_shared<Radar>();
            need("__ct__9GameSceneFv", [radar](CpuContext&) {
                radar->owned.clear();
                return false;
            });
            if (fnSe && control && fnStage && fnHasStar && chimeOk)
                need("control__10MarioActorFv", [this, radar, green, greenAlive, fnSe, control, fnStage, fnHasStar](CpuContext& c) {
                    if (radar->chain.running) {
                        if (radar->chain.step(c, control)) return true;
                        const auto& r = radar->chain.results;
                        int fresh = 0;
                        for (std::size_t i = 0; i < radar->asked.size() && i + 1 < r.size(); i++) {
                            radar->owned[radar->asked[i]] = r[i + 1] != 0 ? 1 : 0;
                            fresh += r[i + 1] == 0;
                        }
                        if (!radar->asked.empty())
                            log("[radar] " + std::to_string(radar->asked.size()) + " Green Star(s) found, " + std::to_string(fresh) + " not collected yet");
                        radar->asked.clear();
                        return false;
                    }
                    if (qolValue(Qol::GreenRadar) == 0) return false;
                    const u32 mario = c.gpr[3];
                    if (!mMem->isMapped(mario + 0x14, 12)) return false;
                    std::vector<GuestChain::Call> ask;
                    float best = kRange;
                    for (u32 g : green->placed) {
                        if (!greenAlive(g)) continue;
                        const auto it = radar->owned.find(g);
                        if (it == radar->owned.end()) {
                            if (ask.empty()) ask.push_back({fnStage});
                            ask.push_back({fnHasStar, {GuestChain::chainResult(0), mMem->read32(g + kPowerStarId)}});
                            radar->asked.push_back(g);
                            continue;
                        }
                        if (it->second) continue;
                        float d2 = 0;
                        for (u32 k = 0; k < 12; k += 4) {
                            const float d = mMem->read_f32(g + 0x14 + k) - mMem->read_f32(mario + 0x14 + k);
                            d2 += d * d;
                        }
                        best = std::min(best, std::sqrt(d2));
                    }
                    if (!ask.empty()) {
                        radar->chain.start(std::move(ask));
                        return radar->chain.step(c, control);
                    }
                    if (best >= kRange) return false;
                    const u64 vi = mMmio.viFrames(), every = 8 + static_cast<u64>(82.0f * best / kRange);
                    if (vi < radar->lastChime + every && vi >= radar->lastChime) return false;
                    radar->lastChime = vi;
                    radar->chain.start({{fnSe, {kChime, ~0u, ~0u}}});
                    return radar->chain.step(c, control);
                });
        }

        // Kept-star guard: the game's star demo would have caught Mario over a pit; without it, a
        // fall death in the 6 s after a kept star is undone and he is put back on his last ground.
        // Added before the co-op bubble's hooks on the same functions, so no bubble and no life lost.
        {
            constexpr u32 kGuardPos = 0x80002860;  // free low memory: a TVec3f, the last ground position
            // as coop_bubble.cpp: MarioActor's Wait nerve and its game-over nerves, health, death count, later nerve
            constexpr u32 kNrvWait = 0x807D4E34, kNrvOverFirst = 0x807D4E38, kNrvOverLast = 0x807D4E54;
            constexpr u32 kLife = 0x6B0, kDeathCount = 0x6B4, kLaterNerve = 0x54C, kLaterSteps = 0x550, kPress = 0x6BC;
            const u32 fnPut = fn("setPlayerPosAndWait__2MRFRCQ29JGeometry8TVec3<f>b"), fnGrav = fn("updateGravityVec__10MarioActorFbb");
            auto undo = [this, green](const char* how) {
                const u32 m = green->mario;
                if (green->guard <= 0 || !m || !mMem->isMapped(m + kPress, 4)) return false;
                // what coop_bubble.cpp restores on a caught death: health, no death counting down, no game over pending
                if (static_cast<s32>(mMem->read32(m + kLife)) < 1) mMem->write32(m + kLife, 1);
                mMem->write32(m + kDeathCount, 0), mMem->write32(m + kLaterNerve, 0), mMem->write16(m + kLaterSteps, 0);
                if (!green->rescue) green->rescue = 2, log(std::string("[qol] kept-star guard: ") + how + " undone, back to the last ground");
                return true;
            };
            if (fnPut && fnGrav) {
                need("control__10MarioActorFv", [this, green, fnPut, fnGrav](CpuContext& c) {
                    const u32 m = c.gpr[3];
                    if (m != green->mario) return false;
                    if (green->rescue == 2) { green->rescue = 1, c.gpr[3] = kGuardPos, c.gpr[4] = 1, c.pc = fnPut; return true; }
                    if (green->rescue == 1) { green->rescue = 0, c.gpr[4] = 1, c.gpr[5] = 1, c.pc = fnGrav; return true; }
                    if (green->guard > 0) { green->guard--; return false; }
                    const u32 inner = mMem->read32(m + 0x584);  // Mario*; +0x0C bit 0x40000000: on the ground
                    if (mMem->isMapped(inner + 0x0C, 4) && (mMem->read32(inner + 0x0C) & 0x40000000u) && mMem->isMapped(m + 0x50, 12)) {
                        for (u32 k = 0; k < 12; k += 4)  // 30 units up (against gravity, +0x44)
                            mMem->write32(kGuardPos + k, std::bit_cast<u32>(mMem->read_f32(m + 0x14 + k) - 30.0f * mMem->read_f32(m + 0x44 + k)));
                        green->ground = true;
                    }
                    return false;
                });
                need("forceKill__10MarioActorFUl", [green, undo](CpuContext& c) {
                    if (c.gpr[3] != green->mario || !undo("a kill")) return false;
                    c.pc = c.lr;
                    return true;
                });
                need("setNerve__9LiveActorFPC5Nerve", [green, undo](CpuContext& c) {
                    if (green->guard > 0 && c.gpr[3] == green->mario && c.gpr[4] >= kNrvOverFirst && c.gpr[4] <= kNrvOverLast && undo("a game over")) c.gpr[4] = kNrvWait;
                    return false;
                });
                need("requestStartGameOverDemo__2MRFv", [undo](CpuContext& c) {
                    if (!undo("a fall")) return false;
                    c.pc = c.lr;
                    return true;
                });
            }
        }

        // Testing: G2C_TOUCH=<VI frame>:<star id or "medal">,... touches that Power Star (sends it
        // the auto rush message, as Mario does) or collects a Comet Medal (what TicoCoin::exeCollect
        // calls, GameSequenceFunction::collectTicoCoinInStage; the medal itself is usually clipped,
        // so its nerve wouldn't run) at that frame, in place of one MarioActor::control.
        // "<VI>:<star id>!" first puts Mario on the star (MR::setPlayerPosAndWait to its place) and
        // touches it 20 frames later if he hasn't taken it himself, so the star-get pose is seen.
        // "<VI>:abyss" kills Mario by a fall then (MarioActor::forceGameOverAbyss), to test the kept-star guard.
        // "<VI>:guard" arms that guard then as a kept star would (if the ground is known), Mario's control running on.
        // G2C_ENDING=1 makes GameDataFunction::isOnGameEventFlagEnding120Stars answer yes, so Green
        // Stars appear on a fresh save (in a Green Star mission: G2C_WARP=<galaxy>:<n>).
        if (const char* touch = std::getenv("G2C_TOUCH")) {
            struct Touch {
                u64 vi;
                int star;  // 0: the medal, kAbyss: a fall death, kGuard: arm the guard
            };
            constexpr int kAbyss = -1000000, kGuard = -1000001;
            auto touches = std::make_shared<std::vector<Touch>>();
            for (const char* p = touch; *p;) {
                char* end = nullptr;
                const u64 vi = std::strtoull(p, &end, 10);
                p = end;
                if (*p != ':') break;
                ++p;
                const int star = std::strncmp(p, "medal", 5) == 0 ? 0 : std::strncmp(p, "abyss", 5) == 0 ? kAbyss : std::strncmp(p, "guard", 5) == 0 ? kGuard : std::atoi(p);
                while (*p && *p != ',' && *p != '!') ++p;
                if (*p == '!' && star > 0) {
                    touches->push_back({vi, -star});  // bring Mario to it first
                    touches->push_back({vi + 20, star});
                    ++p;
                } else {
                    touches->push_back({vi, star});
                }
                while (*p && *p != ',') ++p;
                if (*p == ',') ++p;
            }
            const u32 setPos = fn("setPlayerPosAndWait__2MRFRCQ29JGeometry8TVec3<f>b"), abyss = fn("forceGameOverAbyss__10MarioActorFv");
            need("control__10MarioActorFv", [this, touches, green, rushMsg, collect, setPos, abyss](CpuContext& c) {
                const u64 vi = mMmio.viFrames();
                for (auto it = touches->begin(); it != touches->end(); ++it) {
                    if (vi < it->vi) continue;
                    const Touch t = *it;
                    touches->erase(it);
                    if (t.star == 0) {
                        log("[touch] collecting the comet medal at VI " + std::to_string(vi));
                        c.pc = collect;
                        return true;
                    }
                    if (t.star == kGuard) {
                        if (green->ground) green->guard = 360;
                        log("[touch] kept-star guard armed at VI " + std::to_string(vi) + " (ground known: " + (green->ground ? "yes" : "no") + ")");
                        return false;
                    }
                    if (t.star == kAbyss) {
                        if (!abyss) return false;
                        log("[touch] Mario falls to his death at VI " + std::to_string(vi));
                        c.pc = abyss;  // r3: the actor
                        return true;
                    }
                    if (t.star < 0) {
                        for (u32 s : green->placed)
                            if (mMem->isMapped(s, 0x140) && static_cast<int>(mMem->read32(s + kPowerStarId)) == -t.star && setPos) {
                                constexpr u32 kPos = 0x80002200u;  // free low memory
                                for (u32 k = 0; k < 12; k += 4) mMem->write32(kPos + k, mMem->read32(s + 0x0C + k));  // LiveActor translation
                                log("[touch] Mario to star " + std::to_string(-t.star) + " at VI " + std::to_string(vi));
                                c.gpr[3] = kPos, c.gpr[4] = 0, c.pc = setPos;
                                return true;
                            }
                        return false;
                    }
                    for (u32 s : green->placed)
                        if (mMem->isMapped(s, 0x140) && static_cast<int>(mMem->read32(s + kPowerStarId)) == t.star &&
                            mMem->read8(s + kLiveActorDead) == 0) {
                            log("[touch] touching star " + std::to_string(t.star) + " at VI " + std::to_string(vi));
                            c.gpr[3] = s, c.gpr[4] = kMsgAutoRushBegin, c.gpr[5] = 0, c.gpr[6] = 0, c.pc = rushMsg;
                            return true;
                        }
                    {
                        std::string seen;
                        for (u32 s : green->placed)
                            if (mMem->isMapped(s, 0x140))
                                seen += " " + std::to_string(static_cast<int>(mMem->read32(s + kPowerStarId))) + (mMem->read8(s + kLiveActorDead) ? "(dead)" : "");
                        log("[touch] star " + std::to_string(t.star) + " isn't in this scene (or is gone); placed:" + (seen.empty() ? " none" : seen));
                    }
                    return false;
                }
                return false;
            });
        }
        // Testing: G2C_GOTO=<VI frame>:<creeper|trapeze>[:<n>[:<below>]] puts Mario <below> units under
        // (along his gravity, Mario +0x1D8) the stage's n-th flower vine: a Creeper's flower end (its
        // last CreeperPoint, +0x94 -> [+0x90 - 1] -> position at +0) or a Trapeze's top (its place),
        // with MR::setPlayerPosAndWait in place of one MarioActor::control, so a run can grab it.
        if (const char* gc = std::getenv("G2C_GOTO")) {
            const u64 at = std::strtoull(gc, nullptr, 10);
            const std::string spec = gc;
            const std::size_t c1 = spec.find(':'), c2 = spec.find(':', c1 + 1), c3 = c2 == std::string::npos ? c2 : spec.find(':', c2 + 1);
            const bool trapeze = spec.compare(c1 + 1, 7, "trapeze") == 0;
            // any other name is an actor class with an init(JMapInfoIter) (ItemDrill, Tamakoro,
            // GliBirdNpc...): Mario is put at its place (LiveActor::mPosition, +0x14)
            const std::string cls = spec.substr(c1 + 1, (c2 == std::string::npos ? spec.size() : c2) - c1 - 1);
            const bool other = !trapeze && cls != "creeper";
            const std::string initName = other ? "init__" + std::to_string(cls.size()) + cls + "FRC12JMapInfoIter" : std::string();
            const int which = c2 == std::string::npos ? 0 : std::atoi(spec.c_str() + c2 + 1);
            const float below = c3 == std::string::npos ? 0.0f : static_cast<float>(std::atof(spec.c_str() + c3 + 1));
            auto vines = std::make_shared<std::vector<u32>>();
            auto done = std::make_shared<bool>(false);
            need("__ct__9GameSceneFv", [vines](CpuContext&) {
                vines->clear();
                return false;
            });
            need(other ? initName.c_str() : trapeze ? "init__7TrapezeFRC12JMapInfoIter" : "init__7CreeperFRC12JMapInfoIter", [vines](CpuContext& c) {
                vines->push_back(c.gpr[3]);
                return false;
            });
            const u32 setPos = fn("setPlayerPosAndWait__2MRFRCQ29JGeometry8TVec3<f>b");
            need("control__10MarioActorFv", [this, at, trapeze, other, cls, which, below, vines, done, setPos](CpuContext& c) {
                if (*done || mMmio.viFrames() < at || !setPos || which >= static_cast<int>(vines->size())) return false;
                *done = true;
                const u32 v = (*vines)[which];
                u32 point = v + (other ? 0x14 : 0x0C);  // LiveActor translation
                if (!trapeze && !other) {
                    const u32 n = mMem->read32(v + 0x90), pts = mMem->read32(v + 0x94);
                    if (!n || !mMem->isMapped(pts + (n - 1) * 4, 4)) return false;
                    point = mMem->read32(pts + (n - 1) * 4);
                }
                if (!mMem->isMapped(point, 12)) return false;
                constexpr u32 kPos = 0x80002200u;  // free low memory
                const u32 mario = mMem->read32(c.gpr[3] + 0x584);
                for (u32 k = 0; k < 12; k += 4) {
                    const float g = mario && mMem->isMapped(mario + 0x1D8, 12) ? mMem->read_f32(mario + 0x1D8 + k) : 0.0f;
                    mMem->write32(kPos + k, std::bit_cast<u32>(mMem->read_f32(point + k) + g * below));
                }
                log("[goto] Mario to " + (other ? cls + " " : std::string(trapeze ? "trapeze " : "flower vine ")) + std::to_string(which) + " of " + std::to_string(vines->size()));
                c.gpr[3] = kPos, c.gpr[4] = 0, c.pc = setPos;
                return true;
            });
        }
        if (std::getenv("G2C_ENDING"))
            need("isOnGameEventFlagEnding120Stars__16GameDataFunctionFv", [](CpuContext& c) {
                c.gpr[3] = 1;
                return true;
            });
    }

    // Comet mode: a mission without a comet of its own plays as a Daredevil and/or Speedy comet.
    // A stage's comet is its ScenarioData "Comet" name, which CometEventKeeper::initCometStatus
    // keeps at +0xC; everything that asks about a comet goes through it
    // (EventFunction::isStartCometEvent -> CometEventKeeper::isStartEvent). So the hook puts a name
    // there when the mission has none, and the game's own code does the rest:
    //   - "Dark" (Daredevil): MarioActor's constructor sets health and max health to 1
    //     (MR::isGalaxyDarkCometAppearInCurrentStage), coins don't heal, Life Mushrooms become
    //     1-Ups, and the comet's screen filter shows;
    //   - "Red" (Speedy): CometEventKeeper::init makes a CometEventExecutorTimeLimit when
    //     getTimeLimitFromScenarioData (ScenarioData "CometLimitTimer", seconds) isn't 0, which
    //     the hook answers with the chosen time; at 0 the player is lost, as in a real Speedy comet.
    // Not on the World Map, the Starship, the title / file select or the storybook (MR::isStage...,
    // asked through a GuestChain carried by CometEventKeeper::init itself, before it runs).
    {
        const u32 self = mSyms.addressOf("init__16CometEventKeeperFv");
        const u32 isHub = mSyms.addressOf("isStageMarioFaceShipOrWorldMap__2MRFv");
        const u32 isFileSelect = mSyms.addressOf("isStageFileSelect__2MRFv");
        const u32 isStoryBook = mSyms.addressOf("isStageStoryBook__2MRFv");
        const u32 stageName = mSyms.addressOf("getCurrentStageName__2MRFv");
        constexpr u32 kDark = 0x8065D900;  // the game's own "Dark" (MR::isGalaxyDarkCometAppearInCurrentStage)
        constexpr u32 kRed = 0x80002D40;   // free low memory: "Red"
        struct Comet {
            GuestChain chain;
            u32 keeper = 0;
            bool hub = true, timer = false;
            std::string stage;
        };
        auto st = std::make_shared<Comet>();
        if (self && isHub && isFileSelect && isStoryBook && stageName) {
            hook("init__16CometEventKeeperFv", [this, self, isHub, isFileSelect, isStoryBook, stageName, st](CpuContext& c) {
                if (!st->chain.running) {
                    st->keeper = 0, st->timer = false;
                    if (qolValue(Qol::CometMode) == 0) return false;
                    st->chain.start({{isHub, {}}, {isFileSelect, {}}, {isStoryBook, {}}, {stageName, {}}});
                }
                if (st->chain.step(c, self)) return true;
                const auto& r = st->chain.results;
                if (r.size() < 4) return false;
                st->keeper = c.gpr[3];
                st->hub = (r[0] & 0xFF) || (r[1] & 0xFF) || (r[2] & 0xFF);
                st->stage.clear();
                for (u32 a = r[3], n = 0; n < 48 && mMem->isMapped(a, 1) && mMem->read8(a); a++, n++) st->stage += static_cast<char>(mMem->read8(a));
                return false;
            });
            needAfter(
                "initCometStatus__16CometEventKeeperFv",
                [this, st, kDark, kRed](CpuContext&) {
                    const u32 k = st->keeper;
                    const int mode = qolValue(Qol::CometMode);
                    if (!k || st->hub || mode == 0 || !mMem->isMapped(k + 0xC, 4) || mMem->read32(k + 0xC) != 0) return;
                    const bool dark = mode == 1 || mode == 3, speedy = mode >= 2;
                    if (!dark) {
                        const char red[4] = {'R', 'e', 'd', 0};
                        for (u32 i = 0; i < 4; i++) mMem->write8(kRed + i, static_cast<u8>(red[i]));
                    }
                    mMem->write32(k + 0xC, dark ? kDark : kRed);
                    st->timer = speedy;
                    log("[comet] " + st->stage + " played as " + qolInfo(Qol::CometMode).names[mode]);
                },
                [st] { return st->keeper != 0; });
            needAfter(
                "getTimeLimitFromScenarioData__16CometEventKeeperFv",
                [this, st](CpuContext& c) {
                    if (!st->timer) return;
                    c.gpr[3] = static_cast<u32>(std::atoi(qolInfo(Qol::CometTime).ids[qolValue(Qol::CometTime)]));
                },
                [st] { return st->timer; });
        } else {
            log("[qol] symbol not found, option inactive: init__16CometEventKeeper / MR::isStage...");
        }
    }
}

// Hold Start to fast-forward a cutscene or a talk (part of Settings > Gameplay > Skip cutscenes).
// Called from KPADReadEx each frame with the buttons the game is about to read. While Start is
// held and, last frame, a cutscene was running (DemoDirector +0x12, what MR::isDemoActive reads)
// or a talk was showing text (TalkDirector::exeTalk):
//   - frames aren't paced to 60 per second (paceFrame, as when Tab is held), so everything,
//     the cutscene's timing included, runs as fast as the PC allows;
//   - text appears 5x as fast (the fast text hook);
//   - A is pressed for 2 frames out of every 4, which completes a page of text and then turns
//     it (talk balloons, and the prologue's storybook pages, which aren't TalkDirector talks). Two
//     frames because an event talk (TalkStateEvent::talk) turns its page only when A is still
//     held the frame after it was pressed. Never while
//     a choice is up (TalkDirector::exeSlct) or for 30 frames after one, so a question waits for
//     the player. Player control is off during cutscenes, so A does nothing else there.
// When the fast-forward ends with Start still held, Start is hidden from the game until it is
// released, so the scene's end doesn't open the pause menu.
// The scene still plays through, so whatever it does (stage changes, events in its talk) happens
// as usual; nothing is skipped.
void Machine::cutsceneFastForward(u32& buttons) {
    constexpr u32 kButtonPlus = 0x10, kButtonA = 0x800;
    const u64 vi = mMmio.viFrames();
    bool on = false;
    // + must be held a third of a second first (a press to pause never speeds anything up), and
    // never while the pause menu is open.
    constexpr u64 kHoldFrames = 20;
    if (!(buttons & kButtonPlus)) mPlusSinceVi = 0;
    else if (!mPlusSinceVi) mPlusSinceVi = vi;
    const bool longHold = mPlusSinceVi && vi >= mPlusSinceVi + kHoldFrames;
    const bool paused = vi <= pauseMenuVi.load(std::memory_order_relaxed) + 2;
    if (qolValue(Qol::SkipCutscenes) != 0 && (buttons & kButtonPlus) && (longHold || mCutsceneTurbo.load(std::memory_order_relaxed)) && !paused) {
        const bool demo = mDemoDirector && vi <= mDemoDirVi + 2 && mMem->isMapped(mDemoDirector + 0x12, 1) &&
                          mMem->read8(mDemoDirector + 0x12) != 0;
        const bool talk = vi <= mTalkVi + 2;
        on = demo || talk;
        if (on && vi > mSelectVi + 30 && (vi & 3) < 2) buttons |= kButtonA;
    }
    // When it ends with Start still held, the game would see a fresh Start press after the scene
    // change and open the pause menu: Start is hidden from it until released.
    if (on) mCutsceneStartHeld = true;
    else if (mCutsceneStartHeld && (buttons & kButtonPlus)) buttons &= ~kButtonPlus;
    else mCutsceneStartHeld = false;
    if (on != mCutsceneTurbo.load(std::memory_order_relaxed)) {
        const bool demo = on && mDemoDirector && vi <= mDemoDirVi + 2 && mMem->read8(mDemoDirector + 0x12) != 0;
        log(std::string("[qol] fast-forward ") + (on ? (demo ? "on (cutscene)" : "on (talk)") : "off") + " at VI " + std::to_string(vi));
    }
    mCutsceneTurbo.store(on, std::memory_order_relaxed);
}

}  // namespace g2c
