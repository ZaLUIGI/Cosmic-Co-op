// Playable characters (characters.hpp): the hooks that change Mario's movement values and looks.

#include "characters.hpp"

#include "machine.hpp"
#include "mods.hpp"

#include <bit>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

namespace {

// MarioConst (SMG2): built by fn_803E26E0 in MarioActor::init, 0x10 bytes: three table pointers
// (Mario, Luigi, Yoshi) and the index of the one in use. Each table (0x7D8 bytes, in .bss) is read
// from MarioConst.arc (MarioConst.bin, LuigiConst.bin) by that constructor, so a scene start always
// begins from the disc's values and the multipliers below never stack. Offsets from matching the
// .bin values against Petari's table (SMG2's layout is SMG1's up to 0x234, then 4 bytes later).
constexpr u32 kJumpSpeeds = 0x000;       // f32[9]: the jump kinds' take-off speeds (single, double, triple, back flip, ...)
constexpr u32 kGravityHipDrop = 0x0A8;   // f32
constexpr u32 kLimitSpeedHipDrop = 0x0AC;
constexpr u32 kMaxBackJumpSpeed = 0x0F4;
constexpr u32 kWalkSpeed = 0x224;        // the top running speed
constexpr u32 kTurnSpeeds = 0x25C;       // f32[4]
constexpr u32 kSpinJumpSpeed = 0x42C;
constexpr u32 kSpinInterval = 0x42A;     // u16: frames between two spins (MarioActor counts it down at +0xE3E)

}  // namespace

void Machine::installCharacters() {
    auto need = [this](const char* name, HookFn fn) {
        if (!hook(name, std::move(fn))) log(std::string("[chars] symbol not found, characters incomplete: ") + name);
    };

    // Movement values: after MarioConst's constructor has read the tables, both the Mario and the
    // Luigi table are scaled for the chosen character (the game picks one right after).
    {
        auto obj = std::make_shared<u32>(0);
        need("fn_803E26E0", [obj](CpuContext& c) {
            *obj = c.gpr[3];
            return false;
        });
        const bool ok = hookAfter("fn_803E26E0", [this, obj](CpuContext&) {
            const CharacterInfo& ch = characterInfo(qolValue(Qol::Character));
            auto mul = [this](u32 table, u32 off, float k) {
                if (k == 1.0f || !mMem->isMapped(table + off, 4)) return;
                mMem->write32(table + off, std::bit_cast<u32>(std::bit_cast<float>(mMem->read32(table + off)) * k));
            };
            for (u32 t = 0; t < 2; t++) {
                const u32 table = mMem->isMapped(*obj + t * 4, 4) ? mMem->read32(*obj + t * 4) : 0;
                if (!mMem->isMapped(table, 0x7D8)) continue;
                for (u32 i = 0; i < 9; i++) mul(table, kJumpSpeeds + i * 4, ch.jumpSpeed);
                mul(table, kSpinJumpSpeed, ch.jumpSpeed);
                mul(table, kMaxBackJumpSpeed, ch.jumpSpeed);
                mul(table, kGravityHipDrop, ch.groundPound);
                mul(table, kLimitSpeedHipDrop, ch.groundPound);
                mul(table, kWalkSpeed, ch.run);
                for (u32 i = 0; i < 4; i++) mul(table, kTurnSpeeds + i * 4, ch.turn);
                const int spin = spinIntervalOf(static_cast<Character>(qolValue(Qol::Character)));
                if (spin >= 0) mMem->write16(table + kSpinInterval, static_cast<u16>(spin)), log("[chars] spin interval " + std::to_string(spin) + " frames");
            }
            if (ch.run != 1.0f || ch.jumpSpeed != 1.0f || ch.groundPound != 1.0f || ch.turn != 1.0f)
                log(std::string("[chars] movement set for ") + ch.name);
        });
        if (!ok) log("[chars] movement values unchanged: MarioConst's constructor was not found");
    }

    // Peach's float (hasFloat): while she falls after a jump's peak with A held, the part of Mario's
    // jump vector (Mario +0x2D4) along gravity (Mario +0x1D8) is taken away before each
    // MarioActor::control, so each frame she sinks only by that frame's gravity: a hover of up to 54
    // frames per time in the air (as in Super Mario 3D World), counted again after landing. Only in
    // Mario's ordinary moves: no status (Mario +0x980 -> +0xC), nothing carrying him (rush, +0xE24),
    // on foot or with a Fire Flower, star, cloud or rock (player mode 0, 1, 2, 12, 13), Z not held.
    {
        struct Float {
            int used = 0;
            bool floating = false;
        };
        auto fl = std::make_shared<Float>();
        need("control__10MarioActorFv", [this, fl](CpuContext& c) {
            if (!hasFloat(static_cast<Character>(qolValue(Qol::Character)))) return false;
            const u32 actor = c.gpr[3];
            const u32 mario = mMem->isMapped(actor + 0x584, 4) ? mMem->read32(actor + 0x584) : 0;
            if (!mario || !mMem->isMapped(mario + 0x2D4, 12) || !mMem->isMapped(mario + 0x1D8, 12)) return false;
            const bool inAir = (mMem->read32(mario + 0xC) >> 31) != 0;
            if (!inAir) {
                fl->used = 0, fl->floating = false;
                return false;
            }
            const u16 mode = mMem->read16(actor + 0x6F8);
            const u32 state = mMem->isMapped(mario + 0x980, 4) ? mMem->read32(mario + 0x980) : 0;
            const u32 status = state && mMem->isMapped(state + 0xC, 4) ? mMem->read32(state + 0xC) : 0;
            const bool ordinary = status == 0 && !mMem->read8(actor + 0xE24) && (mode == 0 || mode == 1 || mode == 2 || mode == 12 || mode == 13);
            const bool aHeld = (mPrevButtons & 0x800) != 0, zHeld = (mPrevButtons & 0x2000) != 0;
            float v[3], g[3], dot = 0, gl = 0;
            for (int k = 0; k < 3; k++) {
                v[k] = mMem->read_f32(mario + 0x2D4 + k * 4), g[k] = mMem->read_f32(mario + 0x1D8 + k * 4);
                dot += v[k] * g[k], gl += g[k] * g[k];
            }
            const bool falling = gl > 1e-6f && dot > 0;  // moving along gravity: past the peak
            constexpr int kFloatFrames = 54;
            if (ordinary && aHeld && !zHeld && falling && fl->used < kFloatFrames) {
                const float k = dot / gl;
                for (int i = 0; i < 3; i++) mMem->write32(mario + 0x2D4 + i * 4, std::bit_cast<u32>(v[i] - g[i] * k));
                fl->used++;
                if (!fl->floating) log("[chars] float");
                fl->floating = true;
            } else if (fl->floating && (!aHeld || fl->used >= kFloatFrames)) {
                fl->floating = false;
                fl->used = kFloatFrames;  // one float per time in the air
            }
            return false;
        });
    }

    installCharacterLooks();
    installYoshi();
    installYoshiProbe();
    installCharacterIcons();
    installCoop();
    installCoopWorld();
    installCoopBubble();
    installCoopParty();

    // Voice clips: voices/<character>/<action>/*.wav in the mods folder or a mod (patch roots; a later
    // mod's folder for a character wins), a mod character's voices/<action>/ in its own folder.
    {
        namespace fs = std::filesystem;
        const QolInfo& q = qolInfo(Qol::Character);
        std::vector<fs::path> dirs(q.count);
        std::error_code ec;
        for (int c = 0; c < q.count; c++) {
            for (const fs::path& r : patchRoots)
                if (isModRoot(r) && fs::is_directory(r / "voices" / q.ids[c], ec)) dirs[c] = r / "voices" / q.ids[c];
            if (const fs::path own = customCharacterFolder(c); !own.empty() && fs::is_directory(own / "voices", ec)) dirs[c] = own / "voices";
            if (const char* e = std::getenv("G2C_VOICES")) dirs[c] = fs::path(e) / q.ids[c];
        }
        voices.load(dirs);
        if (voices.clipCount()) log("[chars] voice clips: " + std::to_string(voices.clipCount()));
    }

    // G2C_J3D_DEBUG=1 (testing): the model loader's steps, for checking a converted model.
    if (std::getenv("G2C_J3D_DEBUG")) {
        for (const char* fn : {"load__14J3DModelLoaderFPCvUl", "readInformation__14J3DModelLoaderFPC17J3DModelInfoBlockUl", "readJoint__14J3DModelLoaderFPC13J3DJointBlock",
                               "readShape__14J3DModelLoaderFPC13J3DShapeBlockUl", "readMaterial__18J3DModelLoader_v26FPC16J3DMaterialBlockUl", "setupBBoardInfo__14J3DModelLoaderFv"}) {
            hook(fn, [this, fn](CpuContext& c) {
                std::printf("[j3d] %s this=%08X a=%08X b=%08X lr=%08X f0C=%08X\n", fn, c.gpr[3], c.gpr[4], c.gpr[5], c.lr,
                            mMem->isMapped(c.gpr[3] + 0xC, 4) ? mMem->read32(c.gpr[3] + 0xC) : 0);
                if (std::strstr(fn, "setupBBoard")) {
                    const u32 md = mMem->read32(c.gpr[3] + 4), nodes = mMem->read32(md + 0x28), n = mMem->read16(md + 0x2C);
                    for (u32 i = 0; i < n && i < 64; i++) {
                        const u32 j = mMem->read32(nodes + i * 4), mesh = mMem->isMapped(j + 0x58, 4) ? mMem->read32(j + 0x58) : 0;
                        if (mesh) std::printf("[j3d]   joint %u %08X mesh %08X shape %08X\n", i, j, mesh, mMem->isMapped(mesh + 8, 4) ? mMem->read32(mesh + 8) : 0);
                    }
                }
                return false;
            });
        }
    }

    // G2C_LOG_MARIO=1 (testing): Mario's position, velocity and gravity (LiveActor +0x14, +0x38, +0x44) every frame.
    if (std::getenv("G2C_LOG_MARIO")) {
        hook("control__10MarioActorFv", [this](CpuContext& c) {
            const u32 a = c.gpr[3];
            if (!mMem->isMapped(a + 0x14, 0x3C)) return false;
            auto f = [this, a](u32 o) { return std::bit_cast<float>(mMem->read32(a + o)); };
            std::printf("[mario] vi=%llu pos=%.2f,%.2f,%.2f vel=%.2f,%.2f,%.2f grav=%.3f,%.3f,%.3f\n", static_cast<unsigned long long>(mMmio.viFrames()), f(0x14), f(0x18),
                        f(0x1C), f(0x38), f(0x3C), f(0x40), f(0x44), f(0x48), f(0x4C));
            return false;
        });
    }
}

}  // namespace g2c
