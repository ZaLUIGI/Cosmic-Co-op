// Online co-op: players touching each other, and their puppets' dust (phase 2, step 5).
//   - Head bounce (lobby: Co-op or PvP): this player falling onto a teammate's head (feet in the
//     cylinder above it, moving down along the teammate's up) bounces off as off a stomped enemy
//     (MarioActor::trampleJump: the jump, its animation, voice and dust), a bit higher.
//   - Push (lobby setting; "PvP" in settings.ini): a teammate spinning or ground-pounding close by
//     pushes this player away a little, and a ground pound onto this player's head knocks them
//     away harder while the pounder bounces off it (Mario's reaction velocity, fn_803966C0:
//     Mario +0x92C += v; no damage).
//   - Puppet dust and sparkles: a teammate landing or running fast raises soft dust puffs at their
//     feet, spinning or ground-pounding golden sparkles. They are the port's own particles, never
//     the game's effect system (hosting Mario's effects for a puppet faulted in it): simulated
//     here each frame, handed to the renderer in view space when the game draws its 3D scene
//     (SceneFunction::executeDrawAfterIndirect: after the world and its effects, before bloom and
//     the HUD), and drawn there as camera-facing quads in the 3D pass, depth-tested
//     (GpuRenderer::drawNativeSprites, at a GX marker this writes in the frame's stream).
// Runs from coop_world.cpp's frame (MarioActor::updateBehavior), adding calls to its chain.

#include "characters.hpp"
#include "coop_net.hpp"
#include "machine.hpp"

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstdlib>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace g2c {

namespace {

constexpr u32 kActorPos = 0x14, kActorVelocity = 0x38;
constexpr u32 kMarioMario = 0x584;    // MarioActor: Mario*
constexpr u32 kMarioGround = 0x0C;    // Mario: status bits (0x40000000: on the ground, MarioAccess::isOnGround)
constexpr u32 kMarioConst = 0x590;    // MarioActor: its constants (a table of tables)
constexpr u32 kTrampleJump = 0x120;   // that table: a stomp's jump (f32), and its extra with A held

// Free low memory: the push vector.
constexpr u32 kPushVec = 0x80002EE0;
// J3D's system (j3dSys): its first member is the view matrix the 3D scene draws with
// (MR::loadViewMtx copies the camera's there at the start of GameScene::draw3D).
constexpr u32 kJ3DSysViewMtx = 0x8072C240;

struct V3 {
    float x = 0, y = 0, z = 0;
};
V3 operator-(V3 a, V3 b) { return {a.x - b.x, a.y - b.y, a.z - b.z}; }
V3 operator+(V3 a, V3 b) { return {a.x + b.x, a.y + b.y, a.z + b.z}; }
V3 operator*(V3 a, float s) { return {a.x * s, a.y * s, a.z * s}; }
float dot(V3 a, V3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
float len(V3 a) { return std::sqrt(dot(a, a)); }

// A player's up: their base matrix's column 1, from its rotation.
V3 upOf(const PlayerState& s) {
    const float x = s.rotQuat[0], y = s.rotQuat[1], z = s.rotQuat[2], w = s.rotQuat[3];
    return {2 * (x * y - w * z), 1 - 2 * (x * x + z * z), 2 * (y * z + w * x)};
}

}  // namespace

struct CoopInteractState {
    V3 lastPos;
    bool hasLast = false;
    int bounceWait = 0, pushWait = 0, ballWait = 0;
    std::array<u8, kCoopMaxPlayers> lastFlags{};
    std::array<u32, kCoopMaxPlayers> lastTick{};
    std::array<int, kCoopMaxPlayers> dustWait{};
    std::array<u32, kCoopMaxPlayers> pushTick{};   // their newest state looked at for a push
    std::array<int, kCoopMaxPlayers> poundOver{};  // frames left: they were ground-pounding over this player
    V3 pushedFrom;                                 // (G2C_COOP_LOG: how far a push took this player)
    int pushedFrames = -1;
    // the port's own particles (world space)
    struct Particle {
        V3 pos, vel, up;
        float size = 10, grow = 0;
        int life = 0, maxLife = 1;
        u8 kind = 0;  // 0 dust puff, 1 sparkle
        u8 rgb[3] = {255, 255, 255};
    };
    std::vector<Particle> particles;
    u32 rng = 0x2545F491u, serial = 0;
    float rand01() {
        rng ^= rng << 13, rng ^= rng >> 17, rng ^= rng << 5;
        return static_cast<float>(rng & 0xFFFFFF) / 16777216.0f;
    }
};

bool Machine::coopInteractFrame(u32 actor, const std::string& galaxy, s32 scenario, std::vector<GuestChain::Call>& calls) {
    if (!mCoopInteract) mCoopInteract = std::make_shared<CoopInteractState>();
    CoopInteractState& st = *mCoopInteract;
    static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
    static const u32 trample = mSyms.addressOf("trampleJump__10MarioActorFff");
    static const u32 reaction = mSyms.addressOf("fn_803966C0");
    const u8 mode = coopNet->rules().interaction;
    if (!coopNet->active() || galaxy.empty() || galaxy == "FileSelect" || !mMem->isMapped(actor + kMarioConst, 4)) {
        st.hasLast = false, st.particles.clear();
        return false;
    }
    // the particles move: puffs spread, slow and rise a little; sparkles burst and slow
    for (CoopInteractState::Particle& p : st.particles) {
        p.pos = p.pos + p.vel;
        p.vel = p.vel * (p.kind ? 0.88f : 0.90f) + p.up * (p.kind ? 0.0f : 0.06f);
        p.size += p.grow, p.life--;
    }
    std::erase_if(st.particles, [](const CoopInteractState::Particle& p) { return p.life <= 0; });
    if (st.bounceWait > 0) st.bounceWait--;
    if (st.pushWait > 0) st.pushWait--;
    if (st.ballWait > 0) st.ballWait--;

    // this player: where, how fast (this frame's move), in the air?
    const V3 me{mMem->read_f32(actor + kActorPos), mMem->read_f32(actor + kActorPos + 4), mMem->read_f32(actor + kActorPos + 8)};
    const V3 vel = st.hasLast ? me - st.lastPos : V3{};
    st.lastPos = me, st.hasLast = true;
    const u32 mario = mMem->read32(actor + kMarioMario);
    const bool inAir = mMem->isMapped(mario + kMarioGround, 4) && !(mMem->read32(mario + kMarioGround) & 0x40000000u);
    if (st.pushedFrames >= 0 && ++st.pushedFrames == 40) {
        if (trace) log("[interact] 40 frames after the push: moved " + std::to_string(static_cast<int>(len(me - st.pushedFrom))) + " units");
        st.pushedFrames = -1;
    }

    bool acted = false;
    // a direction across the ground (perpendicular to up), at random
    auto across = [&](V3 up) {
        const V3 a = std::fabs(up.y) < 0.9f ? V3{0, 1, 0} : V3{1, 0, 0};
        V3 t = a - up * dot(a, up);
        t = t * (1.0f / std::max(len(t), 1e-4f));
        const V3 b{up.y * t.z - up.z * t.y, up.z * t.x - up.x * t.z, up.x * t.y - up.y * t.x};
        const float ang = st.rand01() * 6.2831853f;
        return t * std::cos(ang) + b * std::sin(ang);
    };
    auto puffs = [&](V3 at, V3 up, int n, float speed, float size) {
        for (int i = 0; i < n && st.particles.size() < 400; i++) {
            CoopInteractState::Particle p;
            p.up = up, p.kind = 0;
            p.pos = at + up * (6.0f + st.rand01() * 8.0f);
            p.vel = across(up) * (speed * (0.6f + st.rand01() * 0.8f)) + up * (0.4f + st.rand01() * 0.8f);
            p.size = size * (0.7f + st.rand01() * 0.6f), p.grow = size * 0.025f;
            p.maxLife = p.life = 26 + static_cast<int>(st.rand01() * 14);
            const u8 g = static_cast<u8>(205 + st.rand01() * 35);
            p.rgb[0] = g, p.rgb[1] = static_cast<u8>(g - 8), p.rgb[2] = static_cast<u8>(g - 24);
            st.particles.push_back(p);
        }
    };
    auto sparkles = [&](V3 at, V3 up, int n, float height) {
        for (int i = 0; i < n && st.particles.size() < 400; i++) {
            CoopInteractState::Particle p;
            p.up = up, p.kind = 1;
            p.pos = at + up * (height * (0.3f + st.rand01() * 0.5f)) + across(up) * (20.0f + st.rand01() * 30.0f);
            p.vel = across(up) * (2.0f + st.rand01() * 3.0f) + up * (st.rand01() * 2.0f - 0.5f);
            p.size = 9.0f + st.rand01() * 8.0f, p.grow = -0.15f;
            p.maxLife = p.life = 22 + static_cast<int>(st.rand01() * 14);
            p.rgb[0] = 255, p.rgb[1] = static_cast<u8>(200 + st.rand01() * 40), p.rgb[2] = static_cast<u8>(60 + st.rand01() * 60);
            st.particles.push_back(p);
        }
    };

    for (const CoopRemote& r : coopNet->remotes()) {
        if (!r.info.present || r.info.id == coopNet->localId() || r.states.empty() || r.info.galaxy != galaxy || r.info.scenario != scenario) continue;
        const PlayerState& s = r.states.back();
        const u8 id = r.info.id < kCoopMaxPlayers ? r.info.id : 0;
        const V3 them{s.pos[0], s.pos[1], s.pos[2]};
        const V3 up = upOf(s);
        const V3 rel = me - them;
        const float h = dot(rel, up);
        const float side = len(rel - up * h);

        // their dust and sparkles, on a change in what they do (each state once)
        if (s.tick != st.lastTick[id]) {
            const u8 was = st.lastFlags[id], now = s.actionFlags;
            const float height = 150.0f * characterInfo(r.info.characterId).height * (s.scale > 0 ? s.scale : 1.0f);
            const bool landed = (was & kCoopInAir) && !(now & kCoopInAir);
            if (landed && (was & kCoopGroundPound)) puffs(them, up, 14, 4.5f, 30.0f), sparkles(them, up, 10, height * 0.4f);
            else if (landed) puffs(them, up, 7, 2.5f, 22.0f);
            if ((now & kCoopSpinning) && !(was & kCoopSpinning)) sparkles(them, up, 12, height);
            const float speed = len(V3{s.vel[0], s.vel[1], s.vel[2]});
            if (st.dustWait[id] > 0) st.dustWait[id]--;
            if (!(now & kCoopInAir) && speed > 10.0f && !st.dustWait[id]) puffs(them, up, 2, 1.0f, 14.0f), st.dustWait[id] = 6;
            st.lastFlags[id] = now, st.lastTick[id] = s.tick;
            // G2C_COOP_FX_TEST=1 (testing): bursts all the time around each teammate
            static const bool fxTest = std::getenv("G2C_COOP_FX_TEST") != nullptr;
            if (fxTest && s.tick % 12 == 0) puffs(them, up, 4, 3.0f, 30.0f), sparkles(them, up, 4, height);
        }
        if (mode == 0 || (s.actionFlags & kCoopBubble)) continue;  // (a bubble: only its pop, coop_bubble.cpp)

        // Star Balls: this player's and theirs bump off each other (each player's game moves its own
        // ball; both push apart, so it's even). Their ball's centre: below them by as much as this
        // player stands above their own ball (one size of ball).
        if (mCoopRide && mCoopRideName == "Tamakoro" && !st.ballWait &&
            std::any_of(s.parts.begin(), s.parts.end(), [](const CoopPart& p) { return p.archive == "Tamakoro"; })) {
            const u32 ball = mCoopRide;
            const V3 mine{mMem->read_f32(ball + kActorPos), mMem->read_f32(ball + kActorPos + 4), mMem->read_f32(ball + kActorPos + 8)};
            const float rise = std::clamp(len(me - mine), 40.0f, 400.0f);  // Mario's height over his ball's centre
            const V3 theirs = them - up * rise;
            V3 n = mine - theirs;
            n = n - up * dot(n, up);  // across the ground
            const float d = len(n);
            const float reach = rise * 1.9f;  // two balls' radii (Mario stands on top: about one radius up)
            if (d < reach && d > 1.0f) {
                n = n * (1.0f / d);
                const V3 myVel{mMem->read_f32(ball + kActorVelocity), mMem->read_f32(ball + kActorVelocity + 4), mMem->read_f32(ball + kActorVelocity + 8)};
                const V3 theirVel{s.vel[0], s.vel[1], s.vel[2]};
                const float closing = -dot(myVel - theirVel, n);  // how fast they come together
                const V3 kick = n * (std::max(closing, 0.0f) * 0.9f + 4.0f + (reach - d) * 0.05f);
                const V3 v = myVel + kick;
                mMem->write32(ball + kActorVelocity, std::bit_cast<u32>(v.x)), mMem->write32(ball + kActorVelocity + 4, std::bit_cast<u32>(v.y)),
                    mMem->write32(ball + kActorVelocity + 8, std::bit_cast<u32>(v.z));
                st.ballWait = 12, acted = true;
                if (trace) log("[interact] Star Ball bumped " + r.info.name + "'s (" + std::to_string(static_cast<int>(d)) + " apart, closing " + std::to_string(closing) + ")");
            }
        }

        // head bounce: falling (down along their up) with this player's feet just over their head
        const float height = (s.actionFlags & kCoopRidingYoshi ? 200.0f : 150.0f) * characterInfo(r.info.characterId).height * (s.scale > 0 ? s.scale : 1.0f);
        // (not off one going up themselves: two players on one spot would bounce off each other for good)
        const bool theyRise = dot(V3{s.vel[0], s.vel[1], s.vel[2]}, up) > 2.0f;
        // (along this frame's move, not only where it ends: a ground pound falls up to about 100 units
        // a frame, as much as that window is tall, and went through it now and then without a bounce)
        const float fall = -dot(vel, up), hWas = h + fall;
        const bool onHead = h < height + 25.0f && (h > height * 0.55f || (hWas > height * 0.55f && h > -30.0f && fall < 200.0f));
        if (trample && inAir && !theyRise && !st.bounceWait && side < 70.0f && onHead && fall > 0.5f) {
            const u32 table = mMem->read32(actor + kMarioConst);
            const u32 consts = mMem->isMapped(table + 12, 4) ? mMem->read32(table + mMem->read32(table + 12) * 4) : 0;
            float jump = mMem->isMapped(consts + kTrampleJump, 8) ? mMem->read_f32(consts + kTrampleJump) : 19.0f;
            float extra = mMem->isMapped(consts + kTrampleJump, 8) ? mMem->read_f32(consts + kTrampleJump + 4) : 4.0f;
            if (!(jump > 5.0f && jump < 80.0f)) jump = 19.0f;
            if (!(extra >= 0.0f && extra < 40.0f)) extra = 4.0f;
            GuestChain::Call c{trample, {actor}};
            c.hasF1 = true, c.f1 = jump * 1.3f, c.hasF2 = true, c.f2 = extra;
            calls.push_back(c);
            st.bounceWait = 10, acted = true;  // each landing on their head bounces again, as on an NPC's (only the rise is skipped)
            if (trace) log("[interact] bounced off " + r.info.name + "'s head (jump " + std::to_string(jump * 1.3f) + ", " + std::to_string(static_cast<int>(h)) + " over their feet)");
        }

        // Push: their spin or ground pound close by pushes this player away, and so does their ground
        // pound onto this player's head (they bounce off it, on their side). Every state of theirs
        // since the last frame is looked at, not only the newest: on their side the bounce ends the
        // pound at once, well over this player's feet (out of the 140 units a spin needs), so the
        // pound onto a head shows in a state or two at most, and two states can come in one frame.
        // Not while they hang in the air spinning before the drop (still, the pound's start): this
        // player would be gone from under them before they come down, and they wouldn't bounce.
        if (mode == 2 && reaction) {
            if (st.poundOver[id] > 0) st.poundOver[id]--;
            const u32 since = s.tick < st.pushTick[id] ? 0 : st.pushTick[id];  // (lower: they restarted)
            st.pushTick[id] = s.tick;
            const float myHeight = (mCoopPowerUp == 10 ? 200.0f : 150.0f) * characterInfo(qolValue(Qol::Character)).height;  // (10: on Yoshi)
            int how = 0;  // 1 their spin, 2 their ground pound close by, 3 their ground pound onto this player
            V3 from = them, fromUp = up;
            for (const PlayerState& q : r.states) {
                if (q.tick <= since || q.tick + 30 < s.tick) continue;  // (the new ones, of the last half second)
                const V3 at{q.pos[0], q.pos[1], q.pos[2]};
                const V3 qup = upOf(q);
                const V3 d = me - at;
                const float over = -dot(d, qup);       // their feet over this player's
                const float off = len(d + qup * over);  // and to the side
                const bool pounding = q.actionFlags & kCoopGroundPound;
                const bool still = std::fabs(dot(V3{q.vel[0], q.vel[1], q.vel[2]}, qup)) < 3.0f;
                if (pounding && over > 0.0f && off < 100.0f) st.poundOver[id] = 20;  // a pound over this player
                int now = 0;
                // their feet down at this player's head (where they bounce: up to 25 over it), coming down or just bounced off it
                if (st.poundOver[id] && over > -30.0f && over < myHeight + 40.0f && off < 75.0f && !(pounding && still)) now = 3;
                else if (pounding && len(d) < 140.0f) now = 2;
                else if ((q.actionFlags & kCoopSpinning) && len(d) < 140.0f) now = 1;
                if (now > how) how = now, from = at, fromUp = qup;
            }
            if (how && !st.pushWait) {
                V3 away = me - from;
                away = away - fromUp * dot(away, fromUp);  // along the ground
                const float l = len(away);
                away = l > 1.0f ? away * (1.0f / l) : V3{fromUp.y, fromUp.z, fromUp.x};  // right on top: any side
                // (the game takes a fifth off it each frame, Mario::pushedByReaction: it carries this player
                // about 5 times as far, 200 units for a pound onto the head, 50 and 35 for the others)
                const V3 push = away * (how == 3 ? 40.0f : how == 2 ? 10.0f : 7.0f);
                mMem->write32(kPushVec, std::bit_cast<u32>(push.x)), mMem->write32(kPushVec + 4, std::bit_cast<u32>(push.y)), mMem->write32(kPushVec + 8, std::bit_cast<u32>(push.z));
                calls.push_back({reaction, {mario, kPushVec}});
                st.pushWait = 20, st.poundOver[id] = 0, acted = true;
                st.pushedFrom = me, st.pushedFrames = 0;
                if (trace) log(std::string("[interact] pushed by ") + r.info.name + "'s " + (how == 3 ? "ground pound onto this player" : how == 2 ? "ground pound" : "spin") + " (" +
                               std::to_string(static_cast<int>(dot(from - me, fromUp))) + " over, " + std::to_string(static_cast<int>(l)) + " to the side)");
            }
        }
    }
    return acted;
}

// A bubble popped (coop_bubble.cpp): a ring of sparkles and soft puffs where it was.
void Machine::coopParticleBurst(const float at[3], const float up[3]) {
    if (!mCoopInteract) return;
    CoopInteractState& st = *mCoopInteract;
    const V3 c{at[0], at[1], at[2]}, u{up[0], up[1], up[2]};
    // two directions across up
    V3 t = std::fabs(u.y) < 0.9f ? V3{0, 1, 0} : V3{1, 0, 0};
    t = t - u * dot(t, u);
    t = t * (1.0f / std::max(len(t), 1e-4f));
    const V3 bx{u.y * t.z - u.z * t.y, u.z * t.x - u.x * t.z, u.x * t.y - u.y * t.x};
    for (int i = 0; i < 24 && st.particles.size() < 400; i++) {
        const float ang = 6.2831853f * (static_cast<float>(i) + st.rand01() * 0.5f) / 24.0f;
        const V3 out = t * std::cos(ang) + bx * std::sin(ang);
        CoopInteractState::Particle p;
        p.up = u, p.kind = i % 3 == 0 ? 0 : 1;
        p.pos = c + out * 60.0f;
        p.vel = out * (3.5f + st.rand01() * 2.5f) + u * (st.rand01() * 2.0f - 0.5f);
        p.size = p.kind ? 12.0f + st.rand01() * 8.0f : 26.0f, p.grow = p.kind ? -0.2f : 0.5f;
        p.maxLife = p.life = 24 + static_cast<int>(st.rand01() * 14);
        if (p.kind) p.rgb[0] = 200, p.rgb[1] = 240, p.rgb[2] = 255;
        else p.rgb[0] = 220, p.rgb[1] = 240, p.rgb[2] = 255;
        st.particles.push_back(p);
    }
}

// The 3D scene is drawn (SceneFunction::executeDrawAfterIndirect, from GameScene::draw3D, on this
// thread): this frame's particles go to the renderer in the camera's view space, and a GX marker
// (BP kNativeSpriteBp with their serial) goes into the frame's command stream, in order, where the
// renderer draws them.
void Machine::coopParticlesDraw() {
    if (!mCoopInteract || mCoopInteract->particles.empty() || !mRenderer || !mMem->isMapped(kJ3DSysViewMtx, 48)) return;
    CoopInteractState& st = *mCoopInteract;
    f32 m[12];
    for (int i = 0; i < 12; i++) m[i] = mMem->read_f32(kJ3DSysViewMtx + i * 4);
    std::vector<NativeSprite> sprites;
    sprites.reserve(st.particles.size());
    for (const CoopInteractState::Particle& p : st.particles) {
        NativeSprite s{};
        s.view[0] = m[0] * p.pos.x + m[1] * p.pos.y + m[2] * p.pos.z + m[3];
        s.view[1] = m[4] * p.pos.x + m[5] * p.pos.y + m[6] * p.pos.z + m[7];
        s.view[2] = m[8] * p.pos.x + m[9] * p.pos.y + m[10] * p.pos.z + m[11];
        s.size = std::max(p.size, 1.0f);
        const float age = static_cast<float>(p.maxLife - p.life), left = static_cast<float>(p.life);
        const float fade = std::min({1.0f, age / 3.0f + 0.2f, left / 10.0f});  // in fast, out slowly
        s.rgba[0] = p.rgb[0], s.rgba[1] = p.rgb[1], s.rgba[2] = p.rgb[2];
        s.rgba[3] = static_cast<u8>(std::clamp(fade * (p.kind ? 255.0f : 150.0f), 0.0f, 255.0f));
        s.kind = p.kind;
        sprites.push_back(s);
    }
    st.serial = (st.serial + 1) & 0xFFFFFF;
    static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
    if (trace && st.serial % 30 == 0) {
        char t[200];
        std::snprintf(t, sizeof t, "[interact] %zu particle(s) drawn, first at view %.0f %.0f %.0f (view row 0: %.2f %.2f %.2f %.0f)", sprites.size(), sprites[0].view[0], sprites[0].view[1],
                      sprites[0].view[2], m[0], m[1], m[2], m[3]);
        log(t);
    }
    mRenderer->submitNativeSprites(st.serial, std::move(sprites));
    // the marker: a BP write through the write-gather pipe (0x61, register, 24-bit value)
    mMem->write8(0xCC008000, 0x61);
    mMem->write8(0xCC008000, static_cast<u8>(kNativeSpriteBp));
    mMem->write8(0xCC008000, static_cast<u8>(st.serial >> 16));
    mMem->write8(0xCC008000, static_cast<u8>(st.serial >> 8));
    mMem->write8(0xCC008000, static_cast<u8>(st.serial));
}

}  // namespace g2c
