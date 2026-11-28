// Log-only probes for the Yoshi power-up / Star Bit work (plan workstream P). Nothing here changes
// the game: every hook returns false and writes only to the log. Active only when G2C_YOSHI_PROBE2
// is set, a comma list of: star, mode, item, fire, inv.
//
//   star  [probe star] <fn> vi=N shooter=.. goal14=(x,y,z) goal0C=(x,y,z) lock90=.. host90=.. lock98=.. host98=..
//                      a4=.. a8=.. mario=(x,y,z)        (fn: tryShoot, shoot, goalAfter = after calcShootGoal...)
//   mode  [probe mode] setPlayerMode vi=N actor=.. old=.. req=.. r5=.. r6=.. lr=..   (then "-> new=.. t700=..")
//         [probe mode] tick vi=N mode=.. t700=.. holder=.. yoshi=..                  (every 60 VI)
//   item  [probe item] <fn> vi=N this=.. lr=.. msg=..
//   fire  [probe fire] tick vi=N mode=.. balls=[5 pointers] delay94=..               (every 30 VI)
//         [probe fire] shootFireBall vi=N actor=.. delay94=..
//   inv   [probe inv] vi=N <fn> callers, then "calls (true count) lr" rows, top 10    (every 300 VI)

#include "machine.hpp"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <map>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

namespace {

constexpr u32 kPlayerMode = 0x6F8, kModeTimer = 0x700, kYoshiHolder = 0xEE4, kFireBalls = 0xF80, kFireDelay = 0xF94;
constexpr u32 kActorPos = 0x14;     // LiveActor position in this build (see character_yoshi.cpp)
constexpr u32 kSensorHost = 0x24;   // HitSensor::mHost (Petari)

}  // namespace

void Machine::installYoshiProbe() {
    const char* env = std::getenv("G2C_YOSHI_PROBE2");
    if (!env || !*env) return;
    const std::string list = std::string(",") + env + ",";
    auto want = [&](const char* n) { return list.find(std::string(",") + n + ",") != std::string::npos; };

    struct State {
        u32 actor = 0;      // the MarioActor, captured from control
        u32 shooter = 0;    // the StarPieceShooter, captured at tryShoot / shoot (calcShootGoal only runs inside tryShoot)
        u32 modeActor = 0;  // setPlayerMode's `this`, for its hookAfter
        u64 nextMode = 0, nextFire = 0, nextInv = 0;
        std::map<u32, std::pair<u32, u32>> inv[2];  // per function: LR -> (calls, calls returning true)
    };
    auto st = std::make_shared<State>();
    auto vi = [this] { return static_cast<unsigned long long>(mMmio.viFrames()); };
    auto fmt = [](const char* f, auto... a) {
        char b[768];
        std::snprintf(b, sizeof b, f, a...);
        return std::string(b);
    };
    auto vec = [this](u32 a) {
        if (!mMem->isMapped(a, 12)) return std::string("(unmapped)");
        char b[96];
        std::snprintf(b, sizeof b, "(%.1f,%.1f,%.1f)", mMem->read_f32(a), mMem->read_f32(a + 4), mMem->read_f32(a + 8));
        return std::string(b);
    };
    auto u32At = [this](u32 a) -> u32 { return mMem->isMapped(a, 4) ? mMem->read32(a) : 0; };
    auto u16At = [this](u32 a) -> u32 { return mMem->isMapped(a, 2) ? mMem->read16(a) : 0; };
    // "host:name" of the actor hosting a HitSensor (NameObj name is a C string at +4).
    auto hostName = [this, u32At, fmt](u32 sensor) {
        if (!sensor || !mMem->isMapped(sensor + kSensorHost, 4)) return std::string("-");
        const u32 host = mMem->read32(sensor + kSensorHost), np = u32At(host + 4);
        std::string s = fmt("%08X:", host);
        for (u32 i = 0; np && i < 40 && mMem->isMapped(np + i, 1); ++i) {
            const char ch = static_cast<char>(mMem->read8(np + i));
            if (!ch) break;
            s += (ch >= 32 && ch < 127) ? ch : '?';
        }
        return s;
    };
    auto missing = [this](const char* probe, const char* sym) { log(std::string("[probe ") + probe + "] symbol not found, skipped: " + sym); };
    auto hookOrSkip = [&](const char* probe, const char* sym, HookFn fn) {
        if (!hook(sym, std::move(fn))) missing(probe, sym);
    };
    auto afterOrSkip = [&](const char* probe, const char* sym, std::function<void(CpuContext&)> fn) {
        if (!hookAfter(sym, std::move(fn))) missing(probe, sym);
    };

    if (want("star")) {
        auto dump = [=, this](const char* what, u32 shooter) {
            const u32 s90 = u32At(shooter + 0x90), s98 = u32At(shooter + 0x98);
            log(fmt("[probe star] %s vi=%llu shooter=%08X goal14=%s goal0C=%s lock90=%08X host90=%s lock98=%08X host98=%s a4=%08X a8=%08X mario=%s", what, vi(), shooter,
                    vec(shooter + 0x14).c_str(), vec(shooter + 0x0C).c_str(), s90, hostName(s90).c_str(), s98, hostName(s98).c_str(), u32At(shooter + 0xA4), u32At(shooter + 0xA8),
                    st->actor ? vec(st->actor + kActorPos).c_str() : "(no actor yet)"));
        };
        hookOrSkip("star", "tryShoot__16StarPieceShooterFv", [=](CpuContext& c) {
            st->shooter = c.gpr[3];
            dump("tryShoot", c.gpr[3]);
            return false;
        });
        hookOrSkip("star", "shoot__16StarPieceShooterFv", [=](CpuContext& c) {
            st->shooter = c.gpr[3];
            dump("shoot", c.gpr[3]);
            return false;
        });
        // The goal is written by MR::setPosition(this, ...) into the shooter's position; r3 is the
        // return value by then, so use the shooter tryShoot captured.
        afterOrSkip("star", "calcShootGoalUsingPointingDepth__16StarPieceShooterFv", [=](CpuContext&) {
            if (st->shooter) dump("goalAfter", st->shooter);
        });
    }

    const bool wantMode = want("mode"), wantFire = want("fire"), wantInv = want("inv");
    if (wantMode) {
        hookOrSkip("mode", "setPlayerMode__10MarioActorFUsbb", [=](CpuContext& c) {
            st->modeActor = c.gpr[3];
            log(fmt("[probe mode] setPlayerMode vi=%llu actor=%08X old=%u req=%u r5=%u r6=%u lr=%s", vi(), c.gpr[3], u16At(c.gpr[3] + kPlayerMode), c.gpr[4] & 0xFFFF, c.gpr[5],
                    c.gpr[6], mSyms.describe(c.lr).c_str()));
            return false;
        });
        afterOrSkip("mode", "setPlayerMode__10MarioActorFUsbb", [=](CpuContext&) {
            if (const u32 a = st->modeActor) log(fmt("[probe mode]   -> new=%u t700=%u (vi=%llu)", u16At(a + kPlayerMode), u32At(a + kModeTimer), vi()));
        });
    }
    if (want("item")) {
        // MorphItemObjNeo's item-get handler (per research) plus the item objects' message / catch entries.
        static const char* const kItemFns[] = {"fn_802D2F80",
                                               "receiveOtherMsg__15MorphItemObjNeoFUlP9HitSensorP9HitSensor",
                                               "receiveMsgPlayerAttack__15MorphItemObjNeoFUlP9HitSensorP9HitSensor",
                                               "receiveOtherMsg__14BenefitItemObjFUlP9HitSensorP9HitSensor",
                                               "receiveMsgPlayerAttack__14BenefitItemObjFUlP9HitSensorP9HitSensor",
                                               "exeCatch__21BenefitItemInvincibleFv",
                                               "exeCatch__17BenefitItemLifeUpFv"};
        for (const char* fn : kItemFns)
            hookOrSkip("item", fn, [=](CpuContext& c) {
                // r4 is the message id for the receive* handlers (meaningless for exeCatch).
                log(fmt("[probe item] %s vi=%llu this=%08X lr=%s msg=%u", fn, vi(), c.gpr[3], mSyms.describe(c.lr).c_str(), c.gpr[4]));
                return false;
            });
    }
    if (wantFire)
        hookOrSkip("fire", "shootFireBall__10MarioActorFv", [=](CpuContext& c) {
            log(fmt("[probe fire] shootFireBall vi=%llu actor=%08X delay94=%u", vi(), c.gpr[3], u32At(c.gpr[3] + kFireDelay)));
            return false;
        });
    if (wantInv) {
        static const char* const names[2] = {"isPlayerModeInvincible__11MarioModuleCFv", "isPlayerElementModeInvincible__2MRFv"};
        for (int i = 0; i < 2; ++i)
            afterOrSkip("inv", names[i], [=](CpuContext& c) {  // c.lr is the caller's return address here
                auto& e = st->inv[i][c.lr];
                ++e.first;
                if (c.gpr[3] & 0xFF) ++e.second;
            });
    }

    if (wantMode || wantFire || wantInv) {
        hookOrSkip("mode/fire/inv", "control__10MarioActorFv", [=](CpuContext& c) {
            const u32 a = c.gpr[3];
            st->actor = a;
            const u64 now = vi();
            if (wantMode && now >= st->nextMode) {
                st->nextMode = now / 60 * 60 + 60;
                const u32 holder = u32At(a + kYoshiHolder);
                log(fmt("[probe mode] tick vi=%llu mode=%u t700=%u holder=%08X yoshi=%08X", now, u16At(a + kPlayerMode), u32At(a + kModeTimer), holder, holder ? u32At(holder) : 0));
            }
            if (wantFire && now >= st->nextFire) {
                st->nextFire = now / 30 * 30 + 30;
                std::string balls;
                for (u32 i = 0; i < 5; ++i) balls += fmt("%s%08X", i ? "," : "", u32At(a + kFireBalls + i * 4));
                log(fmt("[probe fire] tick vi=%llu mode=%u balls=[%s] delay94=%u", now, u16At(a + kPlayerMode), balls.c_str(), u32At(a + kFireDelay)));
            }
            if (wantInv && now >= st->nextInv) {
                st->nextInv = now / 300 * 300 + 300;
                for (int i = 0; i < 2; ++i) {
                    std::vector<std::pair<u32, std::pair<u32, u32>>> rows(st->inv[i].begin(), st->inv[i].end());
                    std::sort(rows.begin(), rows.end(), [](const auto& x, const auto& y) { return x.second.first > y.second.first; });
                    log(fmt("[probe inv] vi=%llu %s callers (calls, true count, lr):", now, i ? "MR::isPlayerElementModeInvincible" : "MarioModule::isPlayerModeInvincible"));
                    for (std::size_t k = 0; k < rows.size() && k < 10; ++k)
                        log(fmt("[probe inv]   %u (%u true) %s", rows[k].second.first, rows[k].second.second, mSyms.describe(rows[k].first).c_str()));
                }
            }
            return false;
        });
    }
    log(std::string("[probe] G2C_YOSHI_PROBE2=") + env);
}

}  // namespace g2c
