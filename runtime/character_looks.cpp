// Playable characters (characters.hpp): how they look. While MarioActor builds his models
// (initDrawAndModel), a costume model is made and hosted by him; every frame, right after J3D has
// posed it (J3DModel::calcAnmMtx, before the skin is computed from the joint matrices), its joints
// are set from Mario's skeleton.

#include "characters.hpp"
#include "coop_net.hpp"

#include "gx/texture.hpp"
#include "hle/disc_patch.hpp"
#include "machine.hpp"
#include "mods.hpp"
#include "png.hpp"
#include "recolor.hpp"

#include <bit>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <map>
#include <set>
#include <algorithm>
#include <array>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

namespace {

// --- J3D in guest memory (SMG2 offsets; JSystem headers in the decomp) ---
constexpr u32 kActorModelManager = 0x54;  // LiveActor::mModelManager
constexpr u32 kMmXanime = 0x18, kMmModel = 0x1C;  // ModelManager: XanimePlayer* (its J3DModel* first), J3DModel*
constexpr u32 kMmBrk = 0x04, kBrkFrame = 0x0C + 0x10;  // ModelManager: BrkPlayer*; its J3DFrameCtrl (+0xC)'s frame
constexpr float kBooFadeHide = 4.0f;  // a Boo's crown or accessory hidden past this fade frame (half of 8) as it vanishes
constexpr u32 kModelData = 0x04, kModelBaseMtx = 0x24, kModelMtxBuffer = 0x84;  // J3DModel
constexpr u32 kMtxBufScaleFlags = 0x04, kMtxBufAnmMtx = 0x0C;                    // J3DMtxBuffer
constexpr u32 kPlayerMode = 0x6F8;     // MarioActor: u16 player mode (2 Fire, 4 Bee, 5 Spring, 6 Boo, 12 Cloud, 13 Rock)
constexpr u32 kTeresaHolder = 0xE98;   // MarioActor: the Boo body's holder (its MarioParts first)
constexpr u32 kHandL = 0xF24, kHandR = 0xF28;  // MarioActor: his hands (models of their own, on his wrists)
constexpr u32 kHeadPiece = 0xF38;      // MarioActor: a LiveActor drawn after his body (his separate face)
constexpr u32 kCrownMtx = 0x80002D00;   // free low memory: the matrix the Boo's crown follows (0x30 bytes)
constexpr u32 kHopperHolder = 0xEDC;   // MarioActor: Spring Mario's ModelHolder (HopperMario)
constexpr u32 kDataMaterialTable = 0x58, kDataShapeTable = 0x78;  // J3DModelData: J3DMaterialTable, J3DShapeTable (num +4, nodes +8; material names +0xC)
constexpr u32 kShapeMaterial = 0x04, kShapeFlags = 0x0C, kShapeHidden = 0x01;  // J3DShape (J3DShpFlag_Visible set: not drawn)
constexpr u32 kDataJointTree = 0x10;                                           // J3DModelData: J3DJointTree (inline)
constexpr u32 kTreeJointNodes = 0x18, kTreeJointNum = 0x1C, kTreeJointName = 0x44;
constexpr u32 kJointChild = 0x0C, kJointYounger = 0x10, kJointNo = 0x14;  // J3DJoint
constexpr u32 kNameTabRes = 0x04;                                          // JUTNameTab: ResNTAB*
// J3DModelData's J3DMaterialTable (inline at +0x58): J3DTexture* at +0x14 (u16 count, ResTIMG*
// array of 0x20-byte headers), its JUTNameTab* at +0x18.
constexpr u32 kDataTexture = 0x58 + 0x14, kDataTextureName = 0x58 + 0x18;

struct M34 {
    float m[3][4];
};

M34 mul(const M34& a, const M34& b) {
    M34 r;
    for (int i = 0; i < 3; i++) {
        for (int j = 0; j < 4; j++) {
            r.m[i][j] = a.m[i][0] * b.m[0][j] + a.m[i][1] * b.m[1][j] + a.m[i][2] * b.m[2][j] + (j == 3 ? a.m[i][3] : 0.0f);
        }
    }
    return r;
}

M34 inverse(const M34& a) {
    const float(*m)[4] = a.m;
    const float c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1], c01 = m[1][2] * m[2][0] - m[1][0] * m[2][2], c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    const float det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    const float d = std::fabs(det) > 1e-12f ? 1.0f / det : 0.0f;
    M34 r;
    r.m[0][0] = c00 * d, r.m[0][1] = (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * d, r.m[0][2] = (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * d;
    r.m[1][0] = c01 * d, r.m[1][1] = (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * d, r.m[1][2] = (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * d;
    r.m[2][0] = c02 * d, r.m[2][1] = (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * d, r.m[2][2] = (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * d;
    for (int i = 0; i < 3; i++) r.m[i][3] = -(r.m[i][0] * m[0][3] + r.m[i][1] * m[1][3] + r.m[i][2] * m[2][3]);
    return r;
}

// Scales the matrix's three local axes (its columns 0..2).
M34 scaled(M34 a, const float s[3]) {
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < 3; j++) a.m[i][j] *= s[j];
    return a;
}



struct Skeleton {
    u32 model = 0;
    int count = 0;
    std::vector<int> parent;
    std::vector<std::string> names;
    std::vector<M34> local;  // each joint's rest pose relative to its parent (J3DJoint's transform info)
    std::vector<M34> rest;   // ... and relative to the model (its base matrix)
};

// A J3D rest pose: scale, then rotation X, Y, Z (s16 angles), then translation.
M34 restPose(const float sc[3], const s16 rot[3], const float tr[3]) {
    const float k = 3.14159265f / 32768.0f;
    const float sx = std::sin(rot[0] * k), cx = std::cos(rot[0] * k), sy = std::sin(rot[1] * k), cy = std::cos(rot[1] * k);
    const float sz = std::sin(rot[2] * k), cz = std::cos(rot[2] * k);
    M34 m;
    m.m[0][0] = cy * cz, m.m[0][1] = sx * sy * cz - cx * sz, m.m[0][2] = cx * sy * cz + sx * sz;
    m.m[1][0] = cy * sz, m.m[1][1] = sx * sy * sz + cx * cz, m.m[1][2] = cx * sy * sz - sx * cz;
    m.m[2][0] = -sy, m.m[2][1] = sx * cy, m.m[2][2] = cx * cy;
    for (int i = 0; i < 3; i++) {
        for (int j = 0; j < 3; j++) m.m[i][j] *= sc[j];
        m.m[i][3] = tr[i];
    }
    return m;
}

// The rotation of a matrix with its scale taken out (columns normalised), no translation.
M34 rotationOf(const M34& a) {
    M34 r = a;
    for (int j = 0; j < 3; j++) {
        const float l = std::sqrt(a.m[0][j] * a.m[0][j] + a.m[1][j] * a.m[1][j] + a.m[2][j] * a.m[2][j]);
        for (int i = 0; i < 3; i++) r.m[i][j] = l > 1e-6f ? a.m[i][j] / l : (i == j ? 1.0f : 0.0f);
    }
    for (int i = 0; i < 3; i++) r.m[i][3] = 0;
    return r;
}

// Costume joints that follow a Mario joint of another name (the rest follow the joint of the same
// name, if Mario has one). Toad's feet hang from his body, so they swing with Mario's thighs.
// `follow`: how much of the Mario joint's turn (relative to its parent's) the costume joint takes.
// Peach's and Rosalina's legs are long and hidden under their dresses: at Mario's full leg swing they
// came out through the dress in double jumps and long jumps, so their thighs and knees take a part.
struct JointLink {
    const char* costume;
    const char* mario;
    float follow = 1;
};
std::vector<JointLink> costumeLinks(Character c) {
    switch (c) {
    case Character::Toad:  // (his body is his pelvis: it follows Mario's, below)
        return {{"body", "Spine1"}, {"head", "Head"}, {"FootL", "LegL1"}, {"FootR", "LegR1"},
                // his shoulder joint is the root of his whole short arm: it swings with Mario's upper arm
                {"ShoulderL", "ArmL1"}, {"ArmL", "ArmL2"}, {"ShoulderR", "ArmR1"}, {"ArmR", "ArmR2"}};
    case Character::Chimp:
        return {{"Spine", "Spine1"}, {"AllRoot", "All_Root"}};
    case Character::Waluigi:  // a Mario Kart 8 rip's skeleton (tools/model2arc.py keeps it)
        return {{"LegL", "LegL1"}, {"KneeL", "LegL2"}, {"LegR", "LegR1"}, {"KneeR", "LegR2"},
                {"ArmL", "ArmL1"}, {"ElbowL", "ArmL2"}, {"ArmR", "ArmR1"}, {"ElbowR", "ArmR2"}};
    case Character::Peach:
        return {{"LegL1", "LegL1", 0.25f}, {"LegR1", "LegR1", 0.25f}, {"LegL2", "LegL2", 0.35f}, {"LegR2", "LegR2", 0.35f}};
    case Character::Daisy:  // a Mario Kart 8 rip's skeleton, as Waluigi's; her legs under her dress as Peach's
        return {{"LegL", "LegL1", 0.25f}, {"KneeL", "LegL2", 0.35f}, {"LegR", "LegR1", 0.25f}, {"KneeR", "LegR2", 0.35f},
                {"ArmL", "ArmL1"}, {"ElbowL", "ArmL2"}, {"ArmR", "ArmR1"}, {"ElbowR", "ArmR2"}};
    case Character::Rosalina:  // her dress's side panels go a little way with her legs
        return {{"LegL1", "LegL1", 0.25f}, {"LegR1", "LegR1", 0.25f}, {"LegL2", "LegL2", 0.35f}, {"LegR2", "LegR2", 0.35f},
                {"SkirtL1", "LegL1", 0.2f}, {"SkirtR1", "LegR1", 0.2f}, {"SkirtL2", "LegL2", 0.2f}, {"SkirtR2", "LegR2", 0.2f}};
    default:
        return {};
    }
}

// Arms: Mario's hang well out from his round body. A character's arms (from the upper arm down) are
// turned by this many degrees towards (negative) or away from (positive) its sides, in its chest's
// frame, as far as the arm hangs down (none when raised level or above): slim characters' arms then
// hang by their sides, and Toad's short ones clear his vest.
float armSpread(Character c) {
    switch (c) {
    case Character::Toad: return 40;
    case Character::Waluigi: return -24;
    case Character::Peach: return -5;
    case Character::PrincessLuigi: return -5;
    case Character::Rosalina: return -5;
    case Character::Daisy: return -5;
    case Character::Wario: return 8;
    default: return 0;
    }
}

// Dresses: Peach's and Rosalina's whole pose is kept within this many degrees of upright (Mario's
// flips and tumbles turn her less), so her dress never ends up over her head. 180: no limit.
float maxTilt(Character c) {
    return c == Character::Peach || c == Character::Rosalina || c == Character::Daisy || c == Character::PrincessLuigi ? 35.0f : 180.0f;
}

// Power-ups on a costume: Mario's suit isn't drawn (his model is hidden), so the costume's own
// textures take the power-up's colours, by brightness from a dark to a light colour (MarioActor
// player mode: 2 Fire, 3 Ice, 4 Bee, 6 Boo, 7 Flying, 12 Cloud, 13 Rock). Skin keeps its colour except as Rock
// and Boo, which cover the whole body; textures named for skin, eyes, hair or metal (the material
// names tools/model2arc.py gives them) always keep theirs. Spring (5) isn't a colour: the costume
// wears the Spring model's coil.
struct Tint {
    u8 dark[3], light[3];
    float amount;
    bool skin;  // skin is tinted too
};
const Tint* tintOf(int mode) {
    static const Tint fire{{200, 30, 28}, {252, 250, 248}, 0.75f, false};
    static const Tint ice{{50, 120, 225}, {225, 245, 255}, 0.75f, true};  // (the whole body is ice, as Ice Mario's)
    static const Tint bee{{55, 32, 12}, {255, 205, 25}, 0.7f, false};
    static const Tint boo{{150, 140, 200}, {255, 255, 255}, 0.85f, true};
    static const Tint cloud{{105, 165, 235}, {255, 255, 255}, 0.75f, false};
    static const Tint rock{{78, 70, 62}, {196, 186, 172}, 0.94f, true};
    static const Tint flying{{16, 16, 20}, {84, 84, 92}, 0.85f, false};
    switch (mode) {
    case 2: return &fire;
    case 3: return &ice;
    case 4: return &bee;
    case 6: return &boo;
    case 7: return &flying;
    case 12: return &cloud;
    case 13: return &rock;
    default: return nullptr;
    }
}
// Flying on the Chimp: his fur (its own texture) black, his clothes their own colours
constexpr const char* kChimpFur = "ScoreAttackManFur";
const Tint kFurBlack{{14, 13, 16}, {64, 62, 68}, 1.0f, true};
u32 tintPixel(u32 px, const Tint& t) {
    const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
    const float mx = std::max({r, g, b}), mn = std::min({r, g, b}), d = mx - mn;
    if (!t.skin && mx > 0.45f && d > 0) {  // skin: orange hues, moderately saturated
        float hue = mx == r ? 60 * std::fmod((g - b) / d + 6, 6.0f) : mx == g ? 60 * ((b - r) / d + 2) : 60 * ((r - g) / d + 4);
        const float sat = d / mx;
        if (hue >= 8 && hue <= 45 && sat >= 0.15f && sat <= 0.65f) return px;
    }
    const float l = std::clamp(0.299f * r + 0.587f * g + 0.114f * b, 0.0f, 1.0f);
    auto ch = [&](float orig, int k) {
        const float target = (t.dark[k] + (t.light[k] - t.dark[k]) * l) / 255.0f;
        return static_cast<u32>(std::lround(std::clamp(orig + (target - orig) * t.amount, 0.0f, 1.0f) * 255.0f));
    };
    return packRgba(ch(r, 0), ch(g, 1), ch(b, 2), chA(px));
}

// A character's own look under a power-up: each part of its outfit (found in its textures by hue,
// saturation and brightness, and for parts of one colour by where they are in the texture: u, v in
// 0..1) takes a colour of its own, as Mario's suit does (Fire: white cap and shirt, red overalls).
// Shading is kept: a pixel as bright as the part's usual brightness `ref` takes the colour, darker
// ones go towards a fifth of it, brighter ones towards white. What no part covers keeps its colour.
struct Region {
    float hueLo, hueHi;  // degrees (lo > hi: through red)
    float satLo, satHi, valLo, valHi;
    float ref;
    float u0 = 0, v0 = 0, u1 = 1, v1 = 1;
};
struct Swap {
    const Region* region;
    u8 to[3];
};
using Swaps = std::vector<Swap>;

namespace looks {
constexpr u8 kWhite[3] = {250, 250, 246}, kBeeYellow[3] = {255, 196, 16}, kBeeBlack[3] = {38, 28, 22}, kBeeBrown[3] = {70, 40, 20};
constexpr u8 kCloudBlue[3] = {160, 184, 216}, kCloudGrey[3] = {205, 212, 224};
// Rock: Rock Mario's stone (his overalls and helmet), grained; kStone marks it in a Swap
constexpr u8 kStone[3] = {1, 2, 3};
// Wario: yellow cap and shirt, purple overalls, green shoes
const Region warioYellow{38, 75, 0.40f, 1, 0.30f, 1, 0.95f}, warioPurple{255, 330, 0.25f, 1, 0, 1, 0.55f}, warioGreen{80, 170, 0.30f, 1, 0, 1, 0.60f};
// Waluigi: purple cap and shirt, dark navy overalls, orange shoes
const Region waluigiPurple{244, 320, 0.30f, 1, 0.30f, 1, 0.62f}, waluigiNavy{200, 244, 0.20f, 1, 0, 1, 0.38f}, waluigiOrange{12, 48, 0.60f, 1, 0.30f, 1, 0.90f};
// Daisy: yellow dress; its orange trims (the hem strip and the puffs) are her hair's colour, told
// apart by where they are in her texture (her crown's gold is above v 0.2)
const Region daisyYellow{30, 62, 0.45f, 1, 0.40f, 1, 0.90f, 0, 0.2f, 1, 1}, daisyHem{0, 30, 0.50f, 1, 0.30f, 1, 0.80f, 0, 0.78f, 1, 1},
             daisyPuffs{0, 30, 0.50f, 1, 0.30f, 1, 0.80f, 0.45f, 0.45f, 0.82f, 0.78f};
// Peach: light pink dress, deeper pink panniers and hem (her red lips are more saturated)
const Region peachPink{295, 355, 0.25f, 0.56f, 0.45f, 1, 1.0f}, peachDeep{295, 355, 0.56f, 0.90f, 0.30f, 1, 0.84f};
// ... and two bands round her skirt (its texture runs down the skirt from v 0.45): Bee's stripes
const Region peachStripe1{295, 355, 0.25f, 0.90f, 0.30f, 1, 1.0f, 0, 0.60f, 1, 0.68f}, peachStripe2{295, 355, 0.25f, 0.90f, 0.30f, 1, 1.0f, 0, 0.80f, 1, 0.88f};
// Rosalina: turquoise dress (deeper bands and lighter ones)
const Region rosalinaTeal{150, 205, 0.15f, 1, 0, 0.66f, 0.58f}, rosalinaCyan{150, 205, 0.08f, 1, 0.66f, 1, 0.92f};
const Region rosalinaDeep{150, 205, 0.45f, 1, 0, 0.72f, 0.65f};  // Bee: her deeper turquoise bands
// the Chimp: blue shirt and cap, purple shorts, yellow trims
const Region chimpBlue{185, 225, 0.45f, 1, 0, 1, 0.90f}, chimpPurple{250, 300, 0.35f, 1, 0, 1, 0.70f}, chimpYellow{45, 65, 0.60f, 1, 0.50f, 1, 1.0f};
// Princess Luigi: Peach's dress (the same pinks as hers) and Luigi's green cap
const Region luigiGreen{85, 160, 0.45f, 1, 0.20f, 1, 0.62f};
// Toad: his white cap, body and trousers (his spots and vest are one TEV colour, set apart)
const Region toadWhite{0, 360, 0, 0.18f, 0.60f, 1, 0.96f};
}  // namespace looks

// The swaps for a character in a power-up (player mode), or nullptr: the power-up's Tint, by
// brightness, as before (Rock's granite).
const Swaps* swapsOf(Character c, int mode) {
    using namespace looks;
    static const std::map<std::pair<int, int>, Swaps> table = [] {
        std::map<std::pair<int, int>, Swaps> t;
        auto put = [&t](Character ch, int m, std::initializer_list<std::pair<const Region*, const u8*>> l) {
            Swaps s;
            for (const auto& [r, col] : l) s.push_back({r, {col[0], col[1], col[2]}});
            t[{static_cast<int>(ch), m}] = std::move(s);
        };
        static constexpr u8 warioGold[3] = {236, 172, 16}, waluigiDeep[3] = {112, 40, 172}, daisyOrange[3] = {240, 116, 24};
        static constexpr u8 chimpRed[3] = {214, 40, 30};
        // Fire: Mario's rule, the top white and the overalls in the character's own colour
        put(Character::Wario, 2, {{&warioYellow, kWhite}, {&warioPurple, warioGold}});
        put(Character::Waluigi, 2, {{&waluigiPurple, kWhite}, {&waluigiNavy, waluigiDeep}});
        put(Character::Daisy, 2, {{&daisyYellow, kWhite}});  // white dress, orange trims and hair kept
        put(Character::Chimp, 2, {{&chimpBlue, kWhite}, {&chimpPurple, chimpRed}, {&chimpYellow, chimpRed}});
        static constexpr u8 luigiGreenFire[3] = {40, 168, 52};
        put(Character::PrincessLuigi, 2, {{&peachPink, kWhite}, {&peachDeep, luigiGreenFire}, {&luigiGreen, kWhite}});  // Fire Luigi's white and green
        // Bee: yellow and black, the browns dark
        put(Character::Wario, 4, {{&warioYellow, kBeeYellow}, {&warioPurple, kBeeBlack}, {&warioGreen, kBeeBrown}});
        put(Character::Waluigi, 4, {{&waluigiPurple, kBeeYellow}, {&waluigiNavy, kBeeBlack}, {&waluigiOrange, kBeeBrown}});
        put(Character::Daisy, 4, {{&daisyYellow, kBeeBlack}, {&daisyHem, kBeeYellow}, {&daisyPuffs, kBeeYellow}});  // her dress is yellow already: black, with yellow trims
        put(Character::Peach, 4, {{&peachStripe1, kBeeBlack}, {&peachStripe2, kBeeBlack}, {&peachPink, kBeeYellow}, {&peachDeep, kBeeBlack}});
        put(Character::Rosalina, 4, {{&rosalinaDeep, kBeeBlack}, {&rosalinaCyan, kBeeYellow}, {&rosalinaTeal, kBeeYellow}});
        put(Character::Chimp, 4, {{&chimpBlue, kBeeYellow}, {&chimpPurple, kBeeBlack}, {&chimpYellow, kBeeBlack}});
        put(Character::Toad, 4, {{&toadWhite, kBeeYellow}});
        put(Character::PrincessLuigi, 4, {{&peachPink, kBeeYellow}, {&peachDeep, kBeeBlack}, {&luigiGreen, kBeeYellow}});
        // Cloud: white and pale grey-blue
        put(Character::Wario, 12, {{&warioYellow, kWhite}, {&warioPurple, kCloudBlue}, {&warioGreen, kCloudGrey}});
        put(Character::Waluigi, 12, {{&waluigiPurple, kWhite}, {&waluigiNavy, kCloudBlue}, {&waluigiOrange, kCloudGrey}});
        put(Character::Daisy, 12, {{&daisyYellow, kWhite}, {&daisyHem, kCloudBlue}, {&daisyPuffs, kCloudBlue}});
        put(Character::Peach, 12, {{&peachPink, kWhite}, {&peachDeep, kCloudBlue}});
        put(Character::Rosalina, 12, {{&rosalinaCyan, kWhite}, {&rosalinaTeal, kCloudBlue}});
        put(Character::Chimp, 12, {{&chimpBlue, kWhite}, {&chimpPurple, kCloudBlue}, {&chimpYellow, kCloudBlue}});
        put(Character::PrincessLuigi, 12, {{&peachPink, kWhite}, {&peachDeep, kCloudBlue}, {&luigiGreen, kWhite}});
        // Rock: as Rock Mario, the lower clothes (overalls, a dress) stone and the top its own colours;
        // the mods costumes also wear his stone helmet (character_looks.cpp, Rock helmet)
        put(Character::Wario, 13, {{&warioPurple, kStone}, {&warioGreen, kStone}});
        put(Character::Waluigi, 13, {{&waluigiNavy, kStone}, {&waluigiOrange, kStone}});
        put(Character::Daisy, 13, {{&daisyYellow, kStone}, {&daisyHem, kStone}, {&daisyPuffs, kStone}});
        put(Character::Peach, 13, {{&peachPink, kStone}, {&peachDeep, kStone}});
        put(Character::Rosalina, 13, {{&rosalinaCyan, kStone}, {&rosalinaTeal, kStone}});
        put(Character::Chimp, 13, {{&chimpBlue, kStone}, {&chimpPurple, kStone}, {&chimpYellow, kStone}});
        put(Character::Toad, 13, {{&toadWhite, kStone}});  // (his cap a stone helmet; spots and vest the register's stone grey)
        // Flying: as Flying Mario's black suit (his cap and overalls; his shirt keeps its red), the
        // clothes black and the character's own colour kept on the top
        static constexpr u8 kFlyBlack[3] = {34, 32, 38};
        put(Character::Wario, 7, {{&warioPurple, kFlyBlack}, {&warioGreen, kFlyBlack}});
        put(Character::Waluigi, 7, {{&waluigiNavy, kFlyBlack}, {&waluigiOrange, kFlyBlack}});
        put(Character::Daisy, 7, {{&daisyYellow, kFlyBlack}});
        put(Character::Peach, 7, {{&peachPink, kFlyBlack}});
        put(Character::Rosalina, 7, {{&rosalinaTeal, kFlyBlack}, {&rosalinaCyan, kFlyBlack}});
        put(Character::Toad, 7, {{&toadWhite, kFlyBlack}});
        put(Character::PrincessLuigi, 7, {{&peachPink, kFlyBlack}, {&luigiGreen, kFlyBlack}});
        put(Character::Chimp, 7, {});  // (his fur, kChimpFur)
        return t;
    }();
    const auto it = table.find({static_cast<int>(c), mode});
    return it == table.end() ? nullptr : &it->second;
}

// Rock's stone is a texture of its own (per texel), not a colour: those swaps repaint every texel.
bool hasStone(const Swaps& s) {
    for (const Swap& w : s)
        if (w.to[0] == looks::kStone[0] && w.to[1] == looks::kStone[1] && w.to[2] == looks::kStone[2]) return true;
    return false;
}

bool inHue(float h, float lo, float hi) { return lo <= hi ? h >= lo && h <= hi : h >= lo || h <= hi; }

// Rock Mario's stone: his own texture's (RockMarioBody's left half, 128 x 128 of plain stone, read from
// the disc once: loadStone), tiled, shaded by k (1: as it is). Until it is read, a plain grey-brown.
std::vector<u32> gStone;
void loadStone(const std::vector<u8>& bdl) {
    if (!gStone.empty() || bdl.size() < 0x40) return;
    auto be16 = [&](std::size_t o) { return o + 2 <= bdl.size() ? static_cast<u32>(bdl[o] << 8 | bdl[o + 1]) : 0u; };
    auto be32 = [&](std::size_t o) { return o + 4 <= bdl.size() ? (be16(o) << 16 | be16(o + 2)) : 0u; };
    for (std::size_t p = 0x20; p + 8 <= bdl.size() && be32(p + 4);) {
        if (std::memcmp(&bdl[p], "TEX1", 4) == 0) {
            const u32 n = be16(p + 8);
            const std::size_t hdrs = p + be32(p + 0x0C), names = p + be32(p + 0x10);
            for (u32 i = 0; i < n; i++) {
                const std::size_t at = names + be16(names + 4 + i * 4 + 2), hdr = hdrs + i * 0x20;
                if (at + 13 > bdl.size() || std::memcmp(&bdl[at], "RockMarioBody", 13) != 0 || hdr + 0x20 > bdl.size() || bdl[hdr] != CMPR) continue;
                const u32 w = be16(hdr + 2), h = be16(hdr + 4);
                const std::size_t img = hdr + be32(hdr + 0x1C), bytes = textureByteSize(w, h, CMPR);
                if (w < 128 || h < 128 || img + bytes > bdl.size()) return;
                std::vector<u32> px;
                decodeTextureBytes(&bdl[img], bytes, w, h, CMPR, nullptr, 0, px);
                if (px.size() < static_cast<std::size_t>(w) * h) return;
                gStone.resize(128 * 128);
                for (u32 y = 0; y < 128; y++)
                    for (u32 x = 0; x < 128; x++) gStone[y * 128 + x] = px[y * w + x];
                return;
            }
            return;
        }
        p += be32(p + 4);
    }
}
u32 stonePixel(u32 x, u32 y, float k, u32 a) {
    const float l = 0.25f + 0.85f * std::min(k, 1.15f);
    if (gStone.empty()) {
        auto ch = [&](float c) { return static_cast<u32>(std::lround(std::clamp(c * l, 0.0f, 255.0f))); };
        return packRgba(ch(138), ch(128), ch(114), a);
    }
    const u32 s = gStone[(y % 128) * 128 + (x % 128)];
    auto ch = [&](u32 c) { return static_cast<u32>(std::lround(std::clamp(c * l, 0.0f, 255.0f))); };
    return packRgba(ch(chR(s)), ch(chG(s)), ch(chB(s)), a);
}

u32 swapPixel(u32 px, u32 x, u32 y, u32 w, u32 h, const Swaps& swaps) {
    const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
    const float mx = std::max({r, g, b}), mn = std::min({r, g, b}), d = mx - mn;
    const float sat = mx > 0 ? d / mx : 0;
    const float hue = d <= 0 ? 0 : mx == r ? 60 * std::fmod((g - b) / d + 6, 6.0f) : mx == g ? 60 * ((b - r) / d + 2) : 60 * ((r - g) / d + 4);
    const float u = (x + 0.5f) / w, v = (y + 0.5f) / h;
    for (const Swap& s : swaps) {
        const Region& q = *s.region;
        if (sat < q.satLo || sat > q.satHi || mx < q.valLo || mx > q.valHi || !inHue(hue, q.hueLo, q.hueHi)) continue;
        if (u < q.u0 || u > q.u1 || v < q.v0 || v > q.v1) continue;
        const float k = std::min(mx / q.ref, 1.15f);
        if (s.to[0] == looks::kStone[0] && s.to[1] == looks::kStone[1] && s.to[2] == looks::kStone[2]) return stonePixel(x, y, k, chA(px));
        auto ch = [&](int i) {
            const float c = s.to[i];
            const float o = k <= 1 ? c * (0.2f + 0.8f * k) : c + (255 - c) * (k - 1) / 0.15f * 0.5f;
            return static_cast<u32>(std::lround(std::clamp(o, 0.0f, 255.0f)));
        };
        return packRgba(ch(0), ch(1), ch(2), chA(px));
    }
    return px;
}

// Fire Toad (the owner's reference picture, Fire Yellow Toad's look): a yellow cap with red spots, a
// red vest and red trousers, whatever his colour. His Clothes_v material draws 2 x (texture^2 + C0)
// (C0: the colour his ColorChange animation sets, which tints spots and vest, grey in the texture,
// together), so for Fire C0 is 0 (below) and the colours are painted into his PinokioBody texture
// (64 x 128: the cap and its spots above v 0.39, the vest below it to v 0.69, the trousers' white
// below that): each as the texture value that gives it.
const u8 kToadColours[5][3] = {{220, 30, 30}, {40, 90, 230}, {245, 205, 30}, {50, 175, 60}, {140, 60, 200}};  // Qol::ToadColor
// (c0: the colour C0 adds, 0..1 units, when it isn't 0: a puppet keeps its ColorChange colour, and the
// texture is painted so that texture^2 + c0 gives the colour)
u32 toadFirePixel(u32 px, u32 y, u32 h, int toadColour, const float* c0 = nullptr) {
    const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
    const float mx = std::max({r, g, b}), mn = std::min({r, g, b});
    const float v = (y + 0.5f) / h;
    if (mx - mn > 0.12f) return px;  // trims, shoes, skin: as they are
    static constexpr u8 kRed[3] = {214, 32, 26}, kYellow[3] = {250, 200, 24};
    (void)toadColour;
    const u8* want = nullptr;
    if (v < 0.39f) want = mx > 0.8f ? kYellow : kRed;  // the cap (white), its spots (grey)
    else if (v < 0.69f && mx < 0.75f) want = kRed;    // the vest (grey)
    else if (v >= 0.58f && mx > 0.8f) want = kRed;    // the trousers (white)
    if (!want) return px;
    auto tex = [&](int k) {
        const float t2 = std::max(0.0f, want[k] / 255.0f / 2.0f - (c0 ? c0[k] : 0.0f));
        return static_cast<u32>(std::lround(std::sqrt(t2) * 255.0f * (0.75f + 0.25f * mx / (mx > 0.8f ? 0.97f : 0.58f))));
    };
    return packRgba(std::min(tex(0), 255u), std::min(tex(1), 255u), std::min(tex(2), 255u), chA(px));
}

// The Boo's moustache and brows in Wario's and Waluigi's own hair colour.
constexpr u8 kWarioHair[3] = {58, 34, 16}, kWaluigiHair[3] = {44, 30, 40};

// A princess's Boo eye (TeresaMarioEye.0 open, .1 half shut; 64 x 64, the eye an oval at x 19-46,
// y 10-52, the half-shut lid a line at y 26-31): lashes fanning out of the upper rim (or the lid's
// ends) and a lilac eyeshadow above it.
u32 booEyeMakeup(u32 px, u32 x, u32 y, u32 w, u32 h, int which) {
    const float fx = (x + 0.5f) * 64.0f / w, fy = (y + 0.5f) * 64.0f / h;
    const float cx = 32.5f, cy = 31.0f, rx = 13.5f, ry = 21.0f;
    auto segDist = [](float px0, float py0, float ax, float ay, float bx, float by) {
        const float vx = bx - ax, vy = by - ay, t = std::clamp(((px0 - ax) * vx + (py0 - ay) * vy) / (vx * vx + vy * vy), 0.0f, 1.0f);
        return std::hypot(px0 - ax - vx * t, py0 - ay - vy * t);
    };
    float lash = 1e9f;
    if (which == 0) {
        for (float deg : {-62.0f, -38.0f, -14.0f, 14.0f, 38.0f, 62.0f}) {  // from straight up
            const float a = deg * 3.14159265f / 180.0f, sx = cx + rx * std::sin(a), sy = cy - ry * std::cos(a);
            const float dx = std::sin(a * 1.25f), dy = -std::cos(a * 1.25f);
            lash = std::min(lash, segDist(fx, fy, sx, sy, sx + dx * 8.0f, sy + dy * 8.0f));
        }
    } else {
        for (const float side : {-1.0f, 1.0f})
            for (const float k : {0.0f, 1.0f}) {
                const float sx = cx + side * (16.5f - 4.5f * k), sy = 28.0f;
                lash = std::min(lash, segDist(fx, fy, sx, sy, sx + side * (5.0f - k), sy - 7.0f + k));
            }
    }
    if (lash < 1.1f) return packRgba(20, 12, 24, chA(px));
    // eyeshadow: above the eye (or the lid), fading out upwards
    const float e = std::hypot((fx - cx) / (rx + 7.0f), (fy - cy) / (ry + 7.0f));
    const float top = which == 0 ? cy - 4.0f : 28.0f;
    if (fy < top && e < 1.0f && std::max({chR(px), chG(px), chB(px)}) > 200) {
        const float t = std::clamp((1.0f - e) * 2.2f, 0.0f, 1.0f) * std::clamp((top - fy) / 10.0f, 0.0f, 1.0f) * 0.75f;
        auto mix = [&](u32 c, float to) { return static_cast<u32>(std::lround(c + (to - c) * t)); };
        return packRgba(mix(chR(px), 196), mix(chG(px), 146), mix(chB(px), 226), chA(px));
    }
    return px;
}

// Toad's ColorChange colours (Kinopio's ColorChange.brk at the frames characters use, Qol::ToadColor
// order; S10 units / 255): what C0 adds on a Toad puppet.
const float kToadC0[5][3] = {{211 / 255.0f, -103 / 255.0f, -107 / 255.0f}, {-74 / 255.0f, -46 / 255.0f, 380 / 255.0f}, {244 / 255.0f, 49 / 255.0f, -88 / 255.0f},
                             {-103 / 255.0f, 315 / 255.0f, -103 / 255.0f}, {68 / 255.0f, -98 / 255.0f, 263 / 255.0f}};

// The princesses' Boo, the Boo enemy (Teresa.bdl's teresa.0..3, 256 x 128, one per expression: .0 open
// eyes, .1 half shut, .2 squinting, .3 sleepy). On .0 its one eye is at x 199-228, y 77-108 (the face's
// middle at the texture's right edge, mirrored); on all four its thick, worried brow is an arc hugging the
// eye's top (the dark texels at y 40-86). That brow is taken out (each of its texels, and two round them,
// the average of the nearest clean texels in the eight directions, so a blush under it carries on), then
// she's made up: a thin arched brow higher up (in her hair's colour), and on the open eye an eyeliner with
// a wing, lashes, two sparkles and a lilac eyeshadow; a blush below the eye. (Its mouth's rim samples the
// top right corner, which the body's top and bottom sample too: lipstick there made pink bands round it.)
void ladyBooFace(std::vector<u32>& px, u32 w, u32 h, int which, const u8* browColour) {
    if (px.size() < static_cast<std::size_t>(w) * h) return;
    const float sx = 256.0f / w, sy = 128.0f / h;
    const float cx = 213.5f, cy = 92.5f, rx = 15.0f, ry = 16.0f;
    auto lum = [](u32 p) { return std::max({chR(p), chG(p), chB(p)}); };
    auto eyeIn = [&](float fx, float fy, float r2) {
        const float a = (fx - cx) / rx, b = (fy - cy) / ry;
        return which == 0 && a * a + b * b < r2;
    };
    // the old brow and the texels round it
    std::vector<u8> old(px.size()), mask(px.size());
    for (u32 y = 0; y < h; y++)
        for (u32 x = 0; x < w; x++) {
            const float fx = (x + 0.5f) * sx, fy = (y + 0.5f) * sy;
            old[y * w + x] = fy >= 40.0f && fy <= 86.0f && fx >= 140.0f && !eyeIn(fx, fy, 0.85f) && (which == 0 || fy <= 80.0f) &&
                             lum(px[y * w + x]) < 226;
        }
    const int r = std::max(1, static_cast<int>(std::lround(2.0f / sx)));
    for (int y = 0; y < static_cast<int>(h); y++)
        for (int x = 0; x < static_cast<int>(w); x++)
            for (int dy = -r; dy <= r && !mask[y * w + x]; dy++)
                for (int dx = -r; dx <= r; dx++) {
                    const int xx = x + dx, yy = y + dy;
                    if (xx >= 0 && yy >= 0 && xx < static_cast<int>(w) && yy < static_cast<int>(h) && old[yy * w + xx]) {
                        mask[y * w + x] = 1;
                        break;
                    }
                }
    std::vector<u32> out = px;
    static constexpr int kDir[8][2] = {{1, 0}, {-1, 0}, {0, 1}, {0, -1}, {1, 1}, {1, -1}, {-1, 1}, {-1, -1}};
    for (int y = 0; y < static_cast<int>(h); y++)
        for (int x = 0; x < static_cast<int>(w); x++) {
            if (!mask[y * w + x]) continue;
            float acc[3] = {}, wt = 0.0f;
            for (const auto& d : kDir)
                for (int k = 1; k < 24; k++) {
                    const int xx = x + d[0] * k, yy = y + d[1] * k;
                    if (xx < 0 || yy < 0 || xx >= static_cast<int>(w) || yy >= static_cast<int>(h)) break;
                    if (mask[yy * w + xx]) continue;
                    const u32 q = px[yy * w + xx];
                    if (lum(q) < 226) break;  // the eye: not sampled
                    const float f = 1.0f / (k * (d[0] && d[1] ? 1.414f : 1.0f));
                    acc[0] += chR(q) * f, acc[1] += chG(q) * f, acc[2] += chB(q) * f, wt += f;
                    break;
                }
            if (wt > 0.0f)
                out[y * w + x] = packRgba(static_cast<u32>(std::lround(acc[0] / wt)), static_cast<u32>(std::lround(acc[1] / wt)),
                                          static_cast<u32>(std::lround(acc[2] / wt)), chA(px[y * w + x]));
        }
    // the makeup
    auto seg = [](float px0, float py0, float ax, float ay, float bx, float by, float& t) {
        const float vx = bx - ax, vy = by - ay;
        t = std::clamp(((px0 - ax) * vx + (py0 - ay) * vy) / (vx * vx + vy * vy), 0.0f, 1.0f);
        return std::hypot(px0 - ax - vx * t, py0 - ay - vy * t);
    };
    auto mix = [](u32 p, const u8* c, float t) {
        auto ch = [&](u32 v, int k) { return static_cast<u32>(std::lround(v + (c[k] - static_cast<float>(v)) * t)); };
        return packRgba(ch(chR(p), 0), ch(chG(p), 1), ch(chB(p), 2), chA(p));
    };
    static constexpr u8 kLiner[3] = {22, 12, 26}, kShadow[3] = {206, 150, 230}, kBlush[3] = {250, 140, 172}, kWhite[3] = {255, 255, 255};
    // the brow: a quadratic arc from its inner end (by the face's middle) over its peak to its tail, thinning
    float brow[41][2];
    for (int i = 0; i <= 40; i++) {
        const float t = i / 40.0f, a = (1 - t) * (1 - t), b = 2 * (1 - t) * t, c = t * t;
        brow[i][0] = a * 236.0f + b * 214.0f + c * 190.0f, brow[i][1] = a * 69.0f + b * 52.0f + c * 68.0f;
    }
    for (u32 y = 0; y < h; y++)
        for (u32 x = 0; x < w; x++) {
            u32& p = out[y * w + x];
            const float fx = (x + 0.5f) * sx, fy = (y + 0.5f) * sy;
            if (fy > 50.0f && fy < 74.0f && fx > 186.0f && fx < 240.0f) {
                float best = 1e9f, bt = 0.0f, t;
                for (int i = 0; i < 40; i++) {
                    const float d = seg(fx, fy, brow[i][0], brow[i][1], brow[i + 1][0], brow[i + 1][1], t);
                    if (d < best) best = d, bt = (i + t) / 40.0f;
                }
                const float thick = 2.1f - 1.3f * bt;
                if (best < thick) {
                    p = mix(p, browColour, std::min(1.0f, (thick - best) * 1.5f));
                    continue;
                }
            }
            if (which == 0) {
                const float e = std::hypot((fx - cx) / rx, (fy - cy) / ry);
                if (std::hypot(fx - 218.5f, fy - 86.0f) < 3.6f || std::hypot(fx - 209.0f, fy - 100.0f) < 1.9f) {  // sparkles
                    p = mix(p, kWhite, 1.0f);
                    continue;
                }
                // eyeliner: the upper rim, thicker outwards (smaller x), and a wing at the outer corner
                const float ang = std::atan2(fx - cx, -(fy - cy));  // 0 straight up, negative outwards
                float t;
                if ((fy < cy + 2.0f && e >= 0.9f && e < 1.1f + 0.06f * std::max(0.0f, -ang)) ||
                    seg(fx, fy, cx - rx * 0.98f, cy - 3.0f, cx - rx - 6.0f, cy - 8.0f, t) < 1.4f - t * 0.8f) {
                    p = mix(p, kLiner, 1.0f);
                    continue;
                }
                float lash = 1e9f;
                for (const float deg : {-80.0f, -58.0f, -36.0f}) {
                    const float a = deg * 3.14159265f / 180.0f, lx = cx + rx * 1.06f * std::sin(a), ly = cy - ry * 1.06f * std::cos(a);
                    const float d = seg(fx, fy, lx, ly, lx + std::sin(a * 1.35f) * 8.5f, ly - std::cos(a * 1.35f) * 8.5f, t);
                    lash = std::min(lash, d + t * 0.7f);
                }
                if (lash < 1.2f) {
                    p = mix(p, kLiner, 1.0f);
                    continue;
                }
                if (e < 1.0f || lum(p) < 200) continue;
                if (fy < cy - 4.0f && e < 1.55f) {  // eyeshadow: above the eye, below the brow
                    p = mix(p, kShadow, std::min(1.0f, (1.55f - e) * 1.6f) * std::min(1.0f, (cy - 4.0f - fy) / 8.0f) * 0.6f);
                    continue;
                }
            }
            if (lum(p) < 200) continue;
            const float b = std::hypot((fx - 192.0f) / 17.0f, (fy - 113.0f) / 10.0f);
            if (b < 1.0f) p = mix(p, kBlush, (1.0f - b) * 0.6f);
        }
    // no fangs: they alone sample u 0.375-0.44, v 0-0.06 (found in game by painting the texture in a
    // grid of colours), painted the mouth's red so they sink into it
    for (u32 y = 0; y < h; y++)
        for (u32 x = 0; x < w; x++) {
            const float u = (x + 0.5f) / w, v = (y + 0.5f) / h;
            if (u >= 0.37f && u <= 0.445f && v <= 0.07f) out[y * w + x] = packRgba(173, 0, 0, chA(out[y * w + x]));
        }
    px = std::move(out);
}

// Textures a power-up's tint leaves alone (by name): skin, face, eyes, hair, metal and glass.
bool keepsOwnColour(const std::string& name) {
    std::string n;
    for (char ch : name) n += static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
    for (const char* k : {"skin", "face", "eye", "hair", "metal", "glass", "mouth", "teeth", "tongue", "crown"})
        if (n.find(k) != std::string::npos) return true;
    return false;
}
// (Ice, player mode 3: skin and hair are ice too, as Ice Mario's whole body is; the eyes and mouth stay)
bool keepsOwnColour(const std::string& name, int mode) {
    if (mode != 3) return keepsOwnColour(name);
    std::string n;
    for (char ch : name) n += static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
    for (const char* k : {"eye", "mouth", "teeth", "tongue"})
        if (n.find(k) != std::string::npos) return true;
    return false;
}

// Yoshi's star tint: the pixel's hue turned to a rainbow (a hue wheel that moves with `phase` and runs
// along the texture), bright and fairly saturated; dark outlines stay.
u32 rainbowPixel(u32 px, float phase, u32 x, u32 y, u32 w, u32 h) {
    const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
    const float mx = std::max({r, g, b}), mn = std::min({r, g, b});
    if (mx < 0.2f) return px;
    const float sat = (mx - mn) / mx;
    const float hue = std::fmod(phase + 0.6f * (x + y) / static_cast<float>(w + h), 1.0f) * 6.0f;
    const float s = std::clamp(0.35f + 0.5f * sat, 0.0f, 1.0f), v = 0.55f + 0.45f * mx;
    const int sector = static_cast<int>(hue) % 6;
    const float f = hue - std::floor(hue), p = v * (1 - s), q = v * (1 - s * f), t = v * (1 - s * (1 - f));
    const float rgb[6][3] = {{v, t, p}, {q, v, p}, {p, v, t}, {p, q, v}, {t, p, v}, {v, p, q}};
    auto ch = [&](int k) { return static_cast<u32>(std::lround(std::clamp(rgb[sector][k], 0.0f, 1.0f) * 255.0f)); };
    return packRgba(ch(0), ch(1), ch(2), chA(px));
}

// Rainbow Star on a costume: the colour cycle's hue at `phase` (0..1) added over the whole
// costume, as Mario's own star flashes (he glows through the colours). tintMode kRainbowKey + step.
constexpr int kRainbowKey = 100;
constexpr u16 kStarBrkFrames = 1234;  // Star.brk's length (tools/model2arc.py STAR_BRK_FRAMES)
u32 starPixel(u32 px, float phase) {
    const float hue = std::fmod(phase, 1.0f) * 6.0f;
    const int sector = static_cast<int>(hue) % 6;
    const float f = hue - std::floor(hue);
    const float rgb[6][3] = {{1, f, 0}, {1 - f, 1, 0}, {0, 1, f}, {0, 1 - f, 1}, {f, 0, 1}, {1, 0, 1 - f}};
    auto ch = [&](u32 v, int k) { return static_cast<u32>(std::clamp(static_cast<float>(v) * 0.55f + rgb[sector][k] * 150.0f + 40.0f, 0.0f, 255.0f)); };
    return packRgba(ch(chR(px), 0), ch(chG(px), 1), ch(chB(px), 2), chA(px));
}

// Peach's Boo: Mario's red cap in her pink (by brightness; the white oval and the outline stay), with a
// gold crown in the oval for the M.
u32 peachCapPaint(u32 px, bool daisy = false) {
    const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
    const float mx = std::max({r, g, b}), mn = std::min({r, g, b}), d = mx - mn;
    if (mx < 0.12f || d / mx < 0.35f) return px;
    const float hue = mx == r ? 60 * std::fmod((g - b) / d + 6, 6.0f) : mx == g ? 60 * ((b - r) / d + 2) : 60 * ((r - g) / d + 4);
    if (hue > 25 && hue < 335) return px;
    auto ch = [mx](float dark, float light) { return static_cast<u32>(std::lround(std::clamp(dark + (light - dark) * mx, 0.0f, 255.0f))); };
    if (daisy) return packRgba(ch(170, 255), ch(80, 200), ch(10, 60), chA(px));  // Daisy's orange
    return packRgba(ch(150, 255), ch(40, 175), ch(95, 210), chA(px));
}
const Glyph kCrown = {{{{-0.55f, 0.42f}, {-0.62f, -0.30f}, {-0.30f, 0.02f}, {0.0f, -0.50f}, {0.30f, 0.02f}, {0.62f, -0.30f}, {0.55f, 0.42f}, {-0.55f, 0.42f}}}, 0.17f};

// A rotation (3x3 part) as a quaternion and back, and a part of it: nlerp from no turn.
void toQuat(const M34& m, float q[4]) {
    const float t = m.m[0][0] + m.m[1][1] + m.m[2][2];
    if (t > 0) {
        const float s = std::sqrt(t + 1.0f) * 2;
        q[3] = 0.25f * s, q[0] = (m.m[2][1] - m.m[1][2]) / s, q[1] = (m.m[0][2] - m.m[2][0]) / s, q[2] = (m.m[1][0] - m.m[0][1]) / s;
    } else if (m.m[0][0] > m.m[1][1] && m.m[0][0] > m.m[2][2]) {
        const float s = std::sqrt(1.0f + m.m[0][0] - m.m[1][1] - m.m[2][2]) * 2;
        q[3] = (m.m[2][1] - m.m[1][2]) / s, q[0] = 0.25f * s, q[1] = (m.m[0][1] + m.m[1][0]) / s, q[2] = (m.m[0][2] + m.m[2][0]) / s;
    } else if (m.m[1][1] > m.m[2][2]) {
        const float s = std::sqrt(1.0f + m.m[1][1] - m.m[0][0] - m.m[2][2]) * 2;
        q[3] = (m.m[0][2] - m.m[2][0]) / s, q[0] = (m.m[0][1] + m.m[1][0]) / s, q[1] = 0.25f * s, q[2] = (m.m[1][2] + m.m[2][1]) / s;
    } else {
        const float s = std::sqrt(1.0f + m.m[2][2] - m.m[0][0] - m.m[1][1]) * 2;
        q[3] = (m.m[1][0] - m.m[0][1]) / s, q[0] = (m.m[0][2] + m.m[2][0]) / s, q[1] = (m.m[1][2] + m.m[2][1]) / s, q[2] = 0.25f * s;
    }
}
// The shortest turn taking direction a to direction b (both non-zero), at most maxAngle radians.
M34 turnBetween(const float a0[3], const float b0[3], float maxAngle) {
    M34 r{{{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, 0}}};
    float a[3] = {a0[0], a0[1], a0[2]}, b[3] = {b0[0], b0[1], b0[2]};
    const float la = std::sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2]), lb = std::sqrt(b[0] * b[0] + b[1] * b[1] + b[2] * b[2]);
    if (la < 1e-5f || lb < 1e-5f) return r;
    for (int q = 0; q < 3; q++) a[q] /= la, b[q] /= lb;
    float ax[3] = {a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]};
    const float s = std::sqrt(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]), c = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    if (s < 1e-6f) return r;
    for (float& v : ax) v /= s;
    const float ang = std::min(std::atan2(s, c), maxAngle), cs = std::cos(ang), sn = std::sin(ang), ic = 1 - cs;
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < 3; j++) r.m[i][j] = ic * ax[i] * ax[j] + (i == j ? cs : 0);
    r.m[0][1] -= sn * ax[2], r.m[0][2] += sn * ax[1], r.m[1][0] += sn * ax[2], r.m[1][2] -= sn * ax[0], r.m[2][0] -= sn * ax[1], r.m[2][1] += sn * ax[0];
    return r;
}

M34 partOfTurn(const M34& r, float k) {
    if (k >= 1.0f) return r;
    float q[4];
    toQuat(r, q);
    if (q[3] < 0) for (float& v : q) v = -v;
    float x = q[0] * k, y = q[1] * k, z = q[2] * k, w = 1.0f - k + q[3] * k;
    const float l = std::sqrt(x * x + y * y + z * z + w * w);
    x /= l, y /= l, z /= l, w /= l;
    M34 m{};
    m.m[0][0] = 1 - 2 * (y * y + z * z), m.m[0][1] = 2 * (x * y - z * w), m.m[0][2] = 2 * (x * z + y * w);
    m.m[1][0] = 2 * (x * y + z * w), m.m[1][1] = 1 - 2 * (x * x + z * z), m.m[1][2] = 2 * (y * z - x * w);
    m.m[2][0] = 2 * (x * z - y * w), m.m[2][1] = 2 * (y * z + x * w), m.m[2][2] = 1 - 2 * (x * x + y * y);
    return m;
}

// One costume model and how it follows Mario's skeleton. A character may have two (its own outfit
// and its fire outfit): the one drawn is the Looks itself, the other is kept in Looks::fire.
struct Rig {
    u32 costume = 0, costumeModel = 0;
    std::string archive;  // the costume's ObjectData archive (online co-op builds the same model)
    Skeleton costumeSk;
    std::vector<int> map;       // per costume joint: the Mario joint it follows, or -1
    std::vector<float> follow;  // per costume joint: the part of its Mario joint's own turn it takes
    std::vector<M34> align;     // per costume joint: turns its rest pose so its bone points like its Mario joint's
    bool sameSkeleton = false;  // a costume on Mario's own skeleton (marioSkeleton): matrices copied as they are
    // A model rebuilt on Mario's skeleton layout (tools/model2arc.py --mario-rig: every one of his
    // joints, his rest orientations, the character's own proportions): each joint just takes Mario's
    // turn, with no per-character joint links.
    bool marioLayout = false;
    // Hair on a spring: costume joints that follow no Mario joint and are named for hair (long hair,
    // ponytails, kept as joints by model2arc --keep). Each one's tip (its first child, or its bone's
    // end) is simulated in the world and lags behind where the head carries it; the joint turns
    // towards it.
    std::vector<int> springChild;           // per joint: its first child, -1 none; -2 not a spring joint
    std::vector<std::array<float, 6>> spring;  // tip position and velocity (world)
    std::vector<bool> springLive;
    int rootJoint = -1;         // the costume's pelvis: carries the body's movement (Mario's pelvis's, scaled)
    int marioPelvis = -1;       // Mario's pelvis (JointRoot: the joint above both his legs and his spine)
    float heightRatio = 1;
    std::vector<int> armSide;   // per costume joint: +1 / -1 on an arm (upper arm down) on the +X / -X side, else 0
    int marioArm[2] = {-1, -1}, marioElbow[2] = {-1, -1}, marioChest = -1;  // Mario's upper arms, forearms (+X side first), Spine2
};

struct Looks : Rig {
    u32 actor = 0;       // the MarioActor being built (initDrawAndModel)
    u32 calcModel = 0;   // the J3DModel in calcAnmMtx
    Character character = Character::Mario;  // chosen when Mario was built
    Skeleton mario;
    u64 probeFrame = 0;
    int probeCalls = 0;
    // Textures changed in guest memory: their disc bytes and what was written, by address, so that
    // another character (or the same archive loaded again) starts from the disc's bytes.
    struct Changed {
        std::vector<u8> original, written;
    };
    std::map<u32, Changed> textures;
    std::set<u32> touched;  // textures offered since Mario started building his models
    // Yoshi's textures (his named CMPR textures in every model loaded, by data address), their
    // disc bytes kept in `textures`, and the look painted last (character, colour, power-up tint,
    // rainbow step).
    struct YoshiTex {
        u32 hdr, addr, w, h, nameAt;
        std::string name;
    };
    struct YoshiKey {
        int character = -1, colour = -1, tint = -1, phase = -1;
    };
    std::map<u32, YoshiTex> yoshiTex;
    YoshiKey yoshiKey;
    bool yoshiTintLogged = false;
    // Costume: another model drawn in Mario's place (a PartsModel hosted by Mario), posed from
    // Mario's skeleton every frame. map[i]: the Mario joint costume joint i follows, or -1.
    GuestChain chain;
    int chainStage = 0;
    int costumeCalls = 1;
    // The crown worn as a Boo (booCrownOf): a parts model that follows kCrownMtx, set each frame from the
    // Boo's cap joint; and which call of the build chain made it.
    u32 crown = 0, crownModel = 0;
    int crownCall = -1;
    // its long hair's swing (a crown with a second joint, HairBack: tools/model2arc.py "joint"): the turn
    // about its root's x (back) and z (sideways), their speeds, and where the crown was the last frames
    float hairTurn[2] = {}, hairSpin[2] = {}, hairLast[3] = {}, hairVel[3] = {};
    bool hairLive = false;
    // A princess's Boo: the plain Boo enemy (a copy of Teresa.arc, CoopTeresa: the stage's own Boos
    // keep their face) in her makeup, posed each frame from Mario's Boo (TeresaMario), which is then
    // not drawn. Its model, which call of the build chain made it, both skeletons' rest poses, and
    // Mario's Boo's joint matrices as last posed.
    u32 ladyBoo = 0, ladyBooModel = 0;
    int ladyBooCall = -1;
    bool ladyFaded = false;  // (logged when it starts and stops fading, and how far)
    float ladyFadeMax = 0;
    Skeleton ladySk, booSk;
    std::vector<M34> booNow;
    // Rock Mario's stone helmet on a costume on Mario's skeleton layout: his Rock model (the source, the
    // animations drive it as Rock) drawn with only its Cap_v shapes, its Cap0 joint set to the costume's
    // Cap0; the shapes hidden for that (shown again for Mario and Luigi), and the model data done.
    std::set<u32> rockHidden;
    u32 rockData = 0;
    // The Rock model's matrices are made into draw matrices before the costume is posed, so its Cap0 is
    // set as it is calculated (its own calcAnmMtx): Mario's Cap0 then, times rockRel, the costume's
    // Cap0 (sized for the helmet) relative to Mario's as last seen (one frame before).
    M34 rockMarioCap{}, rockRel{};
    bool rockMarioValid = false, rockRelValid = false;
    int rockJoint = -1;
    Rig fire;                   // the costume not drawn now (the fire outfit, or the own one while on fire)
    bool fireActive = false;    // the fire outfit is the one drawn
    // The model Mario's animations drive now: his own, or a power-up's whole-body model with the
    // same skeleton (Spring, Bee, Cloud, Rock: MarioAllModel; the animation player is moved to it
    // and Mario's own model keeps its last pose). The costume follows this one.
    u32 source = 0;
    M34 marioBase{};            // the source's base matrix when its joint matrices were last made
    bool marioBaseValid = false;
    int tintMode = 0;           // the power-up whose tint the costume wears (MarioActor player mode), 0 none
    u32 iceModel = 0;           // Ice: the costume model made clear ice (clearIceModel), 0 none
    u32 coilData = 0;           // the Spring model's data, all but its coil hidden (the costume wears it)
    u32 coilModel = 0;          // the Spring model
    u32 lastStatus = 0;         // testing (G2C_CHAR_PROBE): Mario's status last seen
    // The Boo's cap joint (world matrix, before it is hidden) as last posed, for a Boo accessory
    // (booAccessoryOf), and the costume's shapes hidden while one is worn.
    M34 booCap{};
    bool booCapValid = false;
    // The costume's Star.brk (tools/model2arc.py) is playing: the Rainbow Star cycles its C0 colour
    // (getTevColorReg) instead of repainting the textures.
    bool starBrk = false;
    std::set<u32> accessoryHidden;
    std::set<u32> coilHidden;   // its shapes hidden for that (shown again for Mario and Luigi)
    std::vector<u32> coilOthers;  // all its shapes but the coil's
};

// The Boo enemy's expression textures (teresa.0-3) in a princess's face (ladyBooFace): this player's own
// princess Boo and a princess's puppet (paintBooLook). Returns whether it was edited.
bool ladyBooTexture(Character ch, const std::string& name, u32 w, u32 h, std::vector<u8>& d) {
    if (name.rfind("teresa.", 0) != 0 || name.size() < 8 || d.size() < textureByteSize(w, h, CMPR)) return false;
    static constexpr u8 kPeachBrow[3] = {120, 72, 36}, kDaisyBrow[3] = {140, 64, 28}, kRosalinaBrow[3] = {104, 90, 112};
    const u8* browColour = ch == Character::Daisy ? kDaisyBrow : ch == Character::Rosalina ? kRosalinaBrow : kPeachBrow;
    std::vector<u32> px;
    decodeTextureBytes(d.data(), textureByteSize(w, h, CMPR), w, h, CMPR, nullptr, 0, px);
    ladyBooFace(px, w, h, name[7] - '0', browColour);
    if (px.size() < static_cast<std::size_t>(w) * h) return false;
    cmprRepaint(d.data(), w, h, [&px, w](u32 x, u32 y, u32) { return px[y * w + x]; });
    return true;
}

// A Boo body's texture in a character's look (MarioCap: the cap's colours and emblem; TeresaMarioBody:
// no tooth, a princess's lipstick and blush, Wario's and Waluigi's nose; TeresaMarioEye: a princess's
// makeup): this player's own Boo (initTeresaMario) and another player's puppet copy (paintBooLook).
// princess: a princess on Mario's Boo (not the Boo enemy body). Returns whether it was edited.
bool booTexture(Character ch, bool princess, const std::string& name, u32 w, u32 h, std::vector<u8>& d, Oval& oval) {
    // a saturated pixel within the hue range becomes `rgb`, shaded by its brightness
    auto recolour = [](u32 px, float hueLo, float hueHi, const u8* rgb) {
        const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
        const float mx = std::max({r, g, b}), mn = std::min({r, g, b}), dd = mx - mn;
        if (mx < 0.12f || dd / mx < 0.3f) return px;
        const float hue = mx == r ? 60 * std::fmod((g - b) / dd + 6, 6.0f) : mx == g ? 60 * ((b - r) / dd + 2) : 60 * ((r - g) / dd + 4);
        const bool in = hueLo <= hueHi ? hue >= hueLo && hue <= hueHi : hue >= hueLo || hue <= hueHi;
        if (!in) return px;
        auto c = [mx](u8 v) { return static_cast<u32>(std::lround(std::clamp(v * (0.35f + 0.75f * mx), 0.0f, 255.0f))); };
        return packRgba(c(rgb[0]), c(rgb[1]), c(rgb[2]), chA(px));
    };
    static const Glyph kW = {{{{-0.62f, -0.48f}, {-0.32f, 0.5f}, {0.0f, -0.12f}, {0.32f, 0.5f}, {0.62f, -0.48f}}}, 0.30f};
    static const Glyph kGamma = {{{{-0.38f, 0.58f}, {-0.38f, -0.48f}, {0.48f, -0.48f}}}, 0.32f};
    if (name.rfind("TeresaMarioEye", 0) == 0 && ch == Character::Chimp) {
        // the Chimp: his purple sunglasses painted on the eyes (a lens over the eye's oval in a purple
        // frame, a shine at its top). His own Boo wears his real glasses over them; a puppet's shows these.
        cmprRepaint(d.data(), w, h, [w, h](u32 x, u32 y, u32 px) {
            const float fx = (x + 0.5f) * 64.0f / w, fy = (y + 0.5f) * 64.0f / h;
            const float e = std::hypot((fx - 32.5f) / 17.0f, (fy - 31.0f) / 24.0f);
            if (e > 1.0f) return px;
            if (e > 0.8f) return packRgba(150, 90, 215, chA(px));  // the frame
            const float shine = std::hypot((fx - 27.0f) / 4.0f, (fy - 18.0f) / 6.0f);
            if (shine < 1.0f) return packRgba(200, 170, 240, chA(px));
            const float k = 0.75f + 0.25f * (fy / 64.0f);
            return packRgba(static_cast<u32>(70 * k), static_cast<u32>(30 * k), static_cast<u32>(100 * k), chA(px));
        });
        return true;
    }
    if (name.rfind("TeresaMarioEye", 0) == 0) {
        if (!princess) return false;  // (Wario's and Waluigi's Boo keep its own eyes, as Mario's and Luigi's)
        // the princesses: long lashes and a lilac eyeshadow on the open and half-shut eyes
        const int which = name.size() > 15 ? name[15] - '0' : 0;
        if (which > 1) return false;
        cmprRepaint(d.data(), w, h, [w, h, which](u32 x, u32 y, u32 px) { return booEyeMakeup(px, x, y, w, h, which); });
        return true;
    }
    if (name == "TeresaMarioBody") {
        // its UV layout (TeresaMario.bdl, found from its vertices): the one tooth, under the nose
        // between the moustache's halves, samples u 0.34-0.42, v 0.90-0.98 (shared only with
        // the moustache's middle); the moustache (joints Hige*) u 0.165-0.34, v 0.79-0.98; the
        // brows (Mayu*) u 0.165-0.505, v 0.68-0.84; the cheeks u 0.925-1, v 0-0.085. A princess's
        // tooth becomes a lipsticked upper lip and her cheeks blush, Toad's and the Chimp's tooth is
        // the mouth's pink; Wario's and Waluigi's moustache and brows take their hair's colour.
        const bool noTooth = princess || ch == Character::Toad || ch == Character::Chimp;
        const bool hair = ch == Character::Wario || ch == Character::Waluigi;
        if (!noTooth && !hair) return false;
        const u8* hairColour = ch == Character::Wario ? kWarioHair : kWaluigiHair;
        const bool luigiBoo = characterInfo(static_cast<int>(ch)).luigiBase;  // TeresaLuigi: its moustache at u, v 0.375-0.625
        cmprRepaint(d.data(), w, h, [=](u32 x, u32 y, u32 px) {
            const float u = (x + 0.5f) / w, v = (y + 0.5f) / h;
            const float k = std::max({chR(px), chG(px), chB(px)}) / 247.0f;  // the white's shading
            auto shade = [&](const u8* c) { return packRgba(std::min(255u, static_cast<u32>(c[0] * k)), std::min(255u, static_cast<u32>(c[1] * k)), std::min(255u, static_cast<u32>(c[2] * k)), chA(px)); };
            static constexpr u8 kLipstick[3] = {226, 44, 112}, kMouth[3] = {232, 80, 122};
            // (the tooth's lower half samples v 0.90-0.945, seen in game painting the box green)
            if (noTooth && u >= 0.34f && u <= 0.42f && v >= (princess ? 0.945f : 0.90f) && v <= 0.98f) return shade(princess ? kLipstick : kMouth);
            // the tooth on the tongue: the white band above the mouth strip (u < 0.125, v < 0.115),
            // which the tongue's tip, at v 0.12, picks up through filtering
            if (noTooth && u < 0.13f && v < 0.115f) return packRgba(kMouth[0], kMouth[1], kMouth[2], chA(px));
            if (princess && u >= 0.925f && (v <= 0.085f || v >= 0.985f)) {  // blush: the cheeks alone sample this corner
                const float dv = v >= 0.985f ? v - 1.0f - 0.03f : v - 0.03f;
                const float t = std::clamp(1.0f - std::hypot((u - 0.962f) / 0.04f, dv / 0.055f), 0.0f, 1.0f) * 0.65f;
                auto mix = [&](u32 c, float to) { return static_cast<u32>(std::lround(c + (to * k - c) * t)); };
                return packRgba(mix(chR(px), 250), mix(chG(px), 140), mix(chB(px), 172), chA(px));
            }
            const bool moustache = luigiBoo ? u >= 0.375f && u <= 0.625f && v >= 0.375f && v <= 0.625f : u >= 0.165f && u <= 0.34f && v >= 0.79f && v <= 0.98f;
            if (hair && (moustache || (u >= 0.165f && u <= 0.505f && v >= 0.68f && v <= 0.84f))) return shade(hairColour);
            // their nose (joint Nose1 alone samples u 0.439-0.576, v 0.01-0.16, in both Boos): pink
            static constexpr u8 kNosePink[3] = {242, 150, 164};
            if (hair && u >= 0.435f && u <= 0.58f && v <= 0.165f) return shade(kNosePink);
            return px;
        });
        return true;
    }
    if (name.rfind("MarioCap", 0) != 0) return false;
    static const u8 yellow[3] = {255, 214, 20}, purple[3] = {120, 45, 185}, white[3] = {250, 250, 245};
    static const u8 spots[5][3] = {{225, 35, 35}, {40, 90, 230}, {245, 200, 20}, {50, 170, 60}, {140, 60, 200}};  // Toad colours
    switch (ch) {
    case Character::Wario:
        cmprRepaint(d.data(), w, h, [&](u32, u32, u32 px) { return recolour(recolour(px, 330, 20, yellow), 75, 170, yellow); });
        cmprDrawEmblem(d.data(), w, h, kW, packRgba(40, 70, 210, 255), packRgba(250, 250, 250, 255), oval);
        return true;
    case Character::Waluigi:
        cmprRepaint(d.data(), w, h, [&](u32, u32, u32 px) { return recolour(recolour(px, 75, 170, purple), 330, 20, purple); });
        cmprDrawEmblem(d.data(), w, h, kGamma, packRgba(95, 30, 150, 255), 0, oval);
        // his patch is yellow: the oval's white (bright, unsaturated) turned yellow, in the oval
        // only (the texture's other white is on the Boo's face, beside its brow)
        cmprRepaint(d.data(), w, h, [&](u32 x, u32 y, u32 px) {
            if (oval.valid && std::hypot((x + 0.5f - oval.cx) / (oval.rx * 1.15f), (y + 0.5f - oval.cy) / (oval.ry * 1.15f)) > 1.0f) return px;
            const u32 mx = std::max({chR(px), chG(px), chB(px)}), mn = std::min({chR(px), chG(px), chB(px)});
            if (mx < 150 || mx - mn > 40) return px;
            const float k = mx / 255.0f;
            return packRgba(static_cast<u32>(255 * k), static_cast<u32>(212 * k), static_cast<u32>(30 * k), chA(px));
        });
        return true;
    default:
        return false;  // (Princess Luigi: Luigi's own Boo; the others: no cap, Toad's mushroom or the Chimp's glasses instead)
    }
}

// A checkpoint flag's taken face (RestartObj: Flag.1 the M on red, Flag.2 the L on green) in a
// character's colour and emblem, as Super Mario 3D World's flags: the colour all over, a white
// circle, the emblem (a letter, or `pic`, pw x ph: a picture of its own, the Chimp's icon).
bool flagTexture(Character ch, int yoshiColour, const std::vector<u32>& pic, int pw, int ph, const std::string& name, u32 w, u32 h, std::vector<u8>& d) {
    if ((name != "Flag.1" && name != "Flag.2") || ch == Character::Mario || ch == Character::Luigi) return false;
    static const Glyph kW = {{{{-0.62f, -0.48f}, {-0.32f, 0.5f}, {0.0f, -0.12f}, {0.32f, 0.5f}, {0.62f, -0.48f}}}, 0.30f};
    static const Glyph kGamma = {{{{-0.38f, 0.58f}, {-0.38f, -0.48f}, {0.48f, -0.48f}}}, 0.32f};
    static const Glyph kL = {{{{-0.30f, -0.55f}, {-0.30f, 0.50f}, {0.42f, 0.50f}}}, 0.32f};
    static const Glyph kNone = {{}, 0.0f};  // (a drawn emblem: the old letter only painted out)
    struct Look { const Glyph* glyph; u8 bg[3], ink[3]; };
    Look look;
    const u8* yoshi = kYoshiColours[std::clamp(yoshiColour, 0, 12)];
    switch (ch) {
    case Character::Wario: look = {&kW, {250, 205, 20}, {40, 70, 210}}; break;
    case Character::Waluigi: look = {&kGamma, {110, 40, 170}, {110, 40, 170}}; break;
    case Character::PrincessLuigi: look = {&kL, {240, 120, 175}, {30, 150, 50}}; break;
    case Character::Toad: look = {&kNone, {40, 90, 230}, {}}; break;
    case Character::Peach: look = {&kNone, {240, 120, 175}, {}}; break;
    case Character::Daisy: look = {&kNone, {250, 150, 10}, {}}; break;
    case Character::Rosalina: look = {&kNone, {40, 200, 210}, {}}; break;
    case Character::Chimp: look = {&kNone, {150, 95, 50}, {}}; break;
    case Character::Yoshi: look = {&kNone, {yoshi[0], yoshi[1], yoshi[2]}, {}}; break;
    default: return false;
    }
    // the flag's colour (red or green, every texel that isn't the circle's white) becomes theirs, kept as dark
    cmprRepaint(d.data(), w, h, [&](u32, u32, u32 px) {
        const u32 mx = std::max({chR(px), chG(px), chB(px)}), mn = std::min({chR(px), chG(px), chB(px)});
        if (mx - mn < 60) return px;
        const float k = mx / 255.0f;
        return packRgba(static_cast<u32>(look.bg[0] * k), static_cast<u32>(look.bg[1] * k), static_cast<u32>(look.bg[2] * k), chA(px));
    });
    // its white circle, the same on both faces (x 19-105, y 20-106 of 128): wider than half the
    // texture, which cmprDrawEmblem's own search (made for caps) passes over
    Oval oval;
    oval.cx = 62.5f * w / 128, oval.cy = 63.5f * h / 128, oval.rx = 43.5f * w / 128, oval.ry = 43.5f * h / 128, oval.valid = true;
    if (!cmprDrawEmblem(d.data(), w, h, *look.glyph, packRgba(look.ink[0], look.ink[1], look.ink[2], 255), 0, oval)) return false;
    if (look.glyph != &kNone) return true;
    // the emblem's picture in the circle (its see-through parts the circle's white): the emblems
    // drawn in a circle of their own (data/flags) fill it, the Chimp's icon sits inside it; Yoshi's
    // egg's green spots take his colour
    if (pic.empty()) return true;
    const float scale = ch == Character::Chimp ? 1.5f : 1.0f;  // (the circle's edge at 1: the icon a bit inside it)
    cmprRepaint(d.data(), w, h, [&](u32 x, u32 y, u32 px) {
        const float u = (x + 0.5f - oval.cx) / oval.rx, v = (y + 0.5f - oval.cy) / oval.ry;
        if (std::hypot(u, v) > (ch == Character::Chimp ? 0.92f : 1.0f)) return px;
        const float fx = (u * scale + 1.0f) * 0.5f, fy = (v * scale + 1.0f) * 0.5f;
        if (fx < 0.0f || fx >= 1.0f || fy < 0.0f || fy >= 1.0f) return px;
        const int ix = std::min(static_cast<int>(fx * pw), pw - 1), iy = std::min(static_cast<int>(fy * ph), ph - 1);
        u32 c = pic[static_cast<std::size_t>(iy) * pw + ix];
        if (ch == Character::Yoshi && yoshiColour > 0 && chG(c) > chR(c) + 30 && chG(c) > chB(c) + 30) {
            const float k = chG(c) / 190.0f;
            c = packRgba(std::min(255u, static_cast<u32>(yoshi[0] * k)), std::min(255u, static_cast<u32>(yoshi[1] * k)), std::min(255u, static_cast<u32>(yoshi[2] * k)), chA(c));
        }
        const float al = chA(c) / 255.0f;
        auto mix = [&](u32 p0, u32 p1) { return static_cast<u32>(std::lround(p0 * al + p1 * (1.0f - al))); };
        return packRgba(mix(chR(c), chR(px)), mix(chG(c), chG(px)), mix(chB(c), chB(px)), chA(px));
    });
    return true;
}

}  // namespace

int Machine::paintCostumeLook(u32 model, int character, int playerMode, int toadColour) {
    if (!model || !mMem->isMapped(model + kModelData, 4)) return 0;
    const u32 data = mMem->read32(model + kModelData);
    if (!mMem->isMapped(data + kDataTextureName, 4)) return 0;
    const u32 tex = mMem->read32(data + kDataTexture), names = mMem->read32(data + kDataTextureName);
    if (!mMem->isMapped(tex, 8) || !mMem->isMapped(names + kNameTabRes, 4)) return 0;
    const Character ch = static_cast<Character>(character);
    // (Fire for Peach and Rosalina is their fire outfit, a model of its own; Boo the game's Boo; a costume
    // with Star.brk flashes through its colour register)
    const bool ownFire = playerMode == 2 && characterInfo(character).modFire;
    const Tint* tint = ownFire || ownPowerBody(ch, playerMode) ? nullptr : tintOf(playerMode);
    const Swaps* swaps = ownFire ? nullptr : swapsOf(ch, playerMode);
    if (playerMode == 13 && gStone.empty()) loadStone(discArchive("ObjectData/RockMario.arc", "RockMario.bdl"));
    const bool rainbow = playerMode == 1 && !characterInfo(character).fromMods;
    const u32 n = mMem->read16(tex), res = mMem->read32(tex + 4), ntab = mMem->read32(names + kNameTabRes);
    std::set<u32> seen;
    int changed = 0;
    for (u32 i = 0; i < n && i < 64; i++) {
        const u32 hdr = res + i * 0x20;
        if (!mMem->isMapped(hdr, 0x20) || !mMem->isMapped(ntab + 4 + i * 4, 4) || mMem->read8(hdr) != CMPR) continue;
        std::string name;
        for (u32 at = ntab + mMem->read16(ntab + 4 + i * 4 + 2), q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
            const char c = static_cast<char>(mMem->read8(at + q));
            if (!c) break;
            name += c;
        }
        const u32 w = mMem->read16(hdr + 2), h = mMem->read16(hdr + 4);
        const u32 addr = hdr + mMem->read32(hdr + 0x1C), bytes = textureByteSize(w, h, CMPR);
        if (!seen.insert(addr).second || !mMem->isMapped(addr, bytes)) continue;
        std::vector<u8> now(bytes);
        for (u32 k = 0; k < bytes; k++) now[k] = mMem->read8(addr + k);
        auto it = mPuppetTex.find(addr);
        if (it == mPuppetTex.end() || (now != it->second.second && now != it->second.first)) it = mPuppetTex.insert_or_assign(addr, std::make_pair(now, now)).first;  // new to us
        std::vector<u8> out = it->second.first;
        if (!keepsOwnColour(name, playerMode)) {
            if (ch == Character::Toad && playerMode == 2) {
                if (name == "PinokioBody") {
                    const int k = std::clamp(toadColour, 0, 4);
                    cmprRepaint(out.data(), w, h, [k, h](u32, u32 y, u32 px) { return toadFirePixel(px, y, h, k, kToadC0[k]); });
                }
            } else if (ch == Character::Chimp && playerMode == 7) {
                if (name == kChimpFur) cmprRepaint(out.data(), w, h, [](u32, u32, u32 px) { return tintPixel(px, kFurBlack); });
            } else if (rainbow) {
                cmprRepaint(out.data(), w, h, [w, h](u32 x, u32 y, u32 px) { return rainbowPixel(px, 0.0f, x, y, w, h); });
            } else if (swaps) {
                (hasStone(*swaps) ? cmprRepaint : cmprRepaintEnds)(out.data(), w, h, [swaps, w, h](u32 x, u32 y, u32 px) { return swapPixel(px, x, y, w, h, *swaps); });
            } else if (tint) {
                cmprRepaint(out.data(), w, h, [tint](u32, u32, u32 px) { return tintPixel(px, *tint); });
            }
        }
        if (out != now) {
            for (u32 k = 0; k < bytes; k++) mMem->write8(addr + k, out[k]);
            changed++;
        }
        it->second.second = std::move(out);
    }
    return changed;
}

int Machine::paintPuppetTextures(u32 model, const std::function<void(const std::string& name, u32 w, u32 h, std::vector<u8>& data)>& edit) {
    if (!model || !mMem->isMapped(model + kModelData, 4)) return 0;
    const u32 data = mMem->read32(model + kModelData);
    if (!mMem->isMapped(data + kDataTextureName, 4)) return 0;
    const u32 tex = mMem->read32(data + kDataTexture), names = mMem->read32(data + kDataTextureName);
    if (!mMem->isMapped(tex, 8) || !mMem->isMapped(names + kNameTabRes, 4)) return 0;
    const u32 n = mMem->read16(tex), res = mMem->read32(tex + 4), ntab = mMem->read32(names + kNameTabRes);
    std::set<u32> seen;
    int changed = 0;
    for (u32 i = 0; i < n && i < 64; i++) {
        const u32 hdr = res + i * 0x20;
        if (!mMem->isMapped(hdr, 0x20) || !mMem->isMapped(ntab + 4 + i * 4, 4) || mMem->read8(hdr) != CMPR) continue;
        std::string name;
        for (u32 at = ntab + mMem->read16(ntab + 4 + i * 4 + 2), q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
            const char c = static_cast<char>(mMem->read8(at + q));
            if (!c) break;
            name += c;
        }
        const u32 w = mMem->read16(hdr + 2), h = mMem->read16(hdr + 4);
        const u32 addr = hdr + mMem->read32(hdr + 0x1C), bytes = textureByteSize(w, h, CMPR);
        if (!seen.insert(addr).second || !mMem->isMapped(addr, bytes)) continue;
        std::vector<u8> now(bytes);
        for (u32 k = 0; k < bytes; k++) now[k] = mMem->read8(addr + k);
        auto it = mPuppetTex.find(addr);
        if (it == mPuppetTex.end() || (now != it->second.second && now != it->second.first)) it = mPuppetTex.insert_or_assign(addr, std::make_pair(now, now)).first;  // new to us
        std::vector<u8> out = it->second.first;  // (from its own colours: painted for another player before)
        edit(name, w, h, out);
        if (out != now) {
            for (u32 k = 0; k < bytes; k++) mMem->write8(addr + k, out[k]);
            changed++;
        }
        it->second.second = std::move(out);
    }
    return changed;
}

int Machine::paintBooLook(u32 model, int character) {
    const Character ch = static_cast<Character>(character);
    // (a princess's puppet shows the Boo enemy in her makeup when there is its copy: this one is hidden)
    const bool princess = booLadyOf(ch) && !discHasFile("ObjectData/CoopTeresa.arc");
    Oval oval;
    return paintPuppetTextures(model, [&](const std::string& name, u32 w, u32 h, std::vector<u8>& d) {
        if (name.rfind("teresa.", 0) == 0) {  // the Boo enemy's copy (CoopTeresa<slot>): a princess's face
            if (booLadyOf(ch)) ladyBooTexture(ch, name, w, h, d);
        } else {
            booTexture(ch, princess, name, w, h, d, oval);
        }
    });
}

int Machine::paintRockHelmet(u32 model, bool helmet) {
    return paintPuppetTextures(model, [helmet](const std::string& name, u32 w, u32 h, std::vector<u8>& d) {
        if (!helmet || name.find("Cap") == std::string::npos) return;
        cmprRepaint(d.data(), w, h, [](u32 x, u32 y, u32 px) {  // the M and its white oval: stone (as rockHelmet)
            const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
            const float mx = std::max({r, g, b}), mn = std::min({r, g, b});
            return mx > 0.72f || (mx > 0.2f && (mx - mn) / mx > 0.45f) ? stonePixel(x, y, 0.9f, chA(px)) : px;
        });
    });
}

int Machine::paintMarioSuit(u32 model, int suit) {
    if (!model || !mMem->isMapped(model + kModelData, 4)) return 0;
    const u32 data = mMem->read32(model + kModelData);
    if (!mMem->isMapped(data + kDataTextureName, 4)) return 0;
    const u32 tex = mMem->read32(data + kDataTexture), names = mMem->read32(data + kDataTextureName);
    if (!mMem->isMapped(tex, 8) || !mMem->isMapped(names + kNameTabRes, 4)) return 0;
    const u32 n = mMem->read16(tex), res = mMem->read32(tex + 4), ntab = mMem->read32(names + kNameTabRes);
    std::map<std::string, std::pair<u32, u32>> byName;  // name -> (pixels, bytes)
    for (u32 i = 0; i < n && i < 64; i++) {
        const u32 hdr = res + i * 0x20;
        if (!mMem->isMapped(hdr, 0x20) || !mMem->isMapped(ntab + 4 + i * 4, 4) || mMem->read8(hdr) != CMPR) continue;
        std::string name;
        for (u32 at = ntab + mMem->read16(ntab + 4 + i * 4 + 2), q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
            const char c = static_cast<char>(mMem->read8(at + q));
            if (!c) break;
            name += c;
        }
        byName[name] = {hdr + mMem->read32(hdr + 0x1C), textureByteSize(mMem->read16(hdr + 2), mMem->read16(hdr + 4), CMPR)};
    }
    int changed = 0;
    for (const char* base : {"MarioBody", "MarioCap"}) {
        const auto to = byName.find(std::string(base) + ".0"), from = byName.find(std::string(base) + "." + std::to_string(suit ? suit : 2));
        if (to == byName.end() || from == byName.end() || to->second.second != from->second.second) continue;
        const u32 addr = to->second.first, bytes = to->second.second;
        if (!mMem->isMapped(addr, bytes) || !mMem->isMapped(from->second.first, bytes)) continue;
        std::vector<u8> now(bytes);
        for (u32 k = 0; k < bytes; k++) now[k] = mMem->read8(addr + k);
        auto it = mPuppetTex.find(addr);
        if (it == mPuppetTex.end() || (now != it->second.second && now != it->second.first)) it = mPuppetTex.insert_or_assign(addr, std::make_pair(now, now)).first;
        std::vector<u8> out = it->second.first;
        if (suit)
            for (u32 k = 0; k < bytes; k++) out[k] = mMem->read8(from->second.first + k);
        if (out != now) {
            for (u32 k = 0; k < bytes; k++) mMem->write8(addr + k, out[k]);
            changed++;
        }
        it->second.second = std::move(out);
    }
    return changed;
}

// Clear ice: the model data's materials' display lists (J3DMaterial +0x48: two buffers at +0 and +4,
// their size +8) blend (BP 0x41: source alpha over the rest) with every TEV stage's konst alpha 3/4
// (BP 0xF6-0xFD; their alpha is KONST x KONST, about 0.56), and the DrawBuffer made for that model data
// (+0x00) draws them all in the translucent pass (+0x20: how many draw opaque). Off: every byte back.
// (Every model made from that data is clear: a costume's, or a puppet's slot copy.)
bool Machine::clearIceModel(u32 model, bool on) {
    auto putBack = [this](const ClearIce& c) {
        for (auto it = c.bytes.rbegin(); it != c.bytes.rend(); ++it) mMem->write8(it->first, it->second);
        mMem->write32(c.buffer + 0x20, c.opaque);
    };
    if (!model) {
        for (const auto& [data, c] : mClearIce) putBack(c);
        mClearIce.clear();
        return true;
    }
    const u32 data = mMem->isMapped(model + kModelData, 4) ? mMem->read32(model + kModelData) : 0;
    const auto was = mClearIce.find(data);
    if (!on) {
        if (was != mClearIce.end()) putBack(was->second), mClearIce.erase(was);
        return true;
    }
    if (was != mClearIce.end()) return true;
    const auto buf = mDrawBuffers.find(data);
    if (!data || buf == mDrawBuffers.end() || !mMem->isMapped(data + kDataMaterialTable + 0xC, 4)) return false;
    ClearIce c;
    const u32 n = mMem->read16(data + kDataMaterialTable + 4), mats = mMem->read32(data + kDataMaterialTable + 8);
    for (u32 i = 0; i < n && i < 64 && mMem->isMapped(mats + i * 4, 4); i++) {
        const u32 mat = mMem->read32(mats + i * 4);
        const u32 dlo = mat && mMem->isMapped(mat + 0x48, 4) ? mMem->read32(mat + 0x48) : 0;
        if (!dlo || !mMem->isMapped(dlo, 0xC)) continue;
        const u32 size = mMem->read32(dlo + 8);
        for (u32 b = 0; b < 2; b++) {
            const u32 dl = mMem->read32(dlo + b * 4);
            if (!dl || size > 0x4000 || !mMem->isMapped(dl, size)) continue;
            for (u32 at = dl; at + 5 <= dl + size;) {
                const u8 op = mMem->read8(at);
                if (op == 0x61) {  // BP: register, 24-bit value
                    const u8 reg = mMem->read8(at + 1);
                    u32 v = mMem->read8(at + 2) << 16 | mMem->read8(at + 3) << 8 | mMem->read8(at + 4);
                    const u32 before = v;
                    if (reg == 0x41) v = (v & 0x1C) | 1 | 5 << 5 | 4 << 8;  // blend on: dst 1 - src alpha, src src alpha
                    else if (reg >= 0xF6 && reg <= 0xFD) v = (v & ~(0x1Fu << 9 | 0x1Fu << 19)) | 2u << 9 | 2u << 19;  // konst alpha 3/4
                    for (u32 k = 0; k < 3 && v != before; k++) {
                        c.bytes.push_back({at + 2 + k, mMem->read8(at + 2 + k)});
                        mMem->write8(at + 2 + k, static_cast<u8>(v >> (16 - 8 * k)));
                    }
                    at += 5;
                } else if (op == 0x00) at += 1;                // NOP
                else if (op == 0x08) at += 6;                  // CP
                else if (op == 0x10) at += 5 + 4 * ((mMem->read8(at + 1) << 8 | mMem->read8(at + 2)) + 1);  // XF
                else if ((op & 0xE7) == 0x20) at += 5;         // indexed XF
                else break;                                    // (a material's list has nothing else)
            }
        }
    }
    c.buffer = buf->second, c.opaque = mMem->read32(buf->second + 0x20);
    mMem->write32(buf->second + 0x20, 0);
    char m[96];
    std::snprintf(m, sizeof m, "[chars] model data %08X as clear ice: %zu display-list bytes", data, c.bytes.size());
    log(m);
    mClearIce.emplace(data, std::move(c));
    return true;
}

void Machine::installCharacterLooks() {
    auto st = std::make_shared<Looks>();
    const bool probe = std::getenv("G2C_CHAR_PROBE") != nullptr;

    // Checkpoint flags show this player's emblem when taken, not Mario's M or Luigi's L (their
    // textures are shared by every flag in the stage: painted as each one is set up)
    auto flag = std::make_shared<u32>(0);
    hook("init__10RestartObjFRC12JMapInfoIter", [flag](CpuContext& c) { *flag = c.gpr[3]; return false; });
    hookAfter("init__10RestartObjFRC12JMapInfoIter", [this, flag, probe](CpuContext&) {
        const Character ch = static_cast<Character>(qolValue(Qol::Character));
        const int yoshi = qolValue(Qol::YoshiColor), toad = qolValue(Qol::ToadColor);
        const u32 actor = *flag, mm = mMem->isMapped(actor + kActorModelManager, 4) ? mMem->read32(actor + kActorModelManager) : 0;
        // (ModelManager::getJ3DModel: its Xanime player's model when it has one, else its own)
        const u32 xp = mm && mMem->isMapped(mm + kMmXanime, 8) ? mMem->read32(mm + kMmXanime) : 0;
        const u32 model = xp && mMem->isMapped(xp, 4) ? mMem->read32(xp) : mm ? mMem->read32(mm + kMmModel) : 0;
        if (!model) return;
        int iw = 0, ih = 0;  // the emblem's picture (the Chimp's: his icon)
        static const char* kPics[] = {nullptr, nullptr, nullptr, nullptr, "toad", nullptr, "peach", "rosalina", nullptr, "yoshi", "daisy"};
        const int c = static_cast<int>(ch);
        const std::string pic = c >= 0 && c < 11 && kPics[c] ? std::string(kPics[c]) + (ch == Character::Toad ? std::to_string(std::clamp(toad, 0, 4)) : "") : "";
        const std::vector<u32> icon = ch == Character::Chimp ? coopCharacterIcon(c, toad, yoshi, iw, ih) : pic.empty() ? std::vector<u32>() : flagEmblem(pic, iw, ih);
        const int n = paintPuppetTextures(model, [&](const std::string& name, u32 w, u32 h, std::vector<u8>& d) {
            if (!flagTexture(ch, yoshi, icon, iw, ih, name, w, h, d)) return;
            // G2C_FLAG_DUMP=<file prefix> (testing): the painted flag as a 32-bit TGA
            if (const char* dump = std::getenv("G2C_FLAG_DUMP")) {
                std::vector<u32> px;
                decodeTextureBytes(d.data(), d.size(), w, h, CMPR, nullptr, 0, px);
                std::vector<u8> tga(18 + px.size() * 4);
                tga[2] = 2, tga[12] = static_cast<u8>(w), tga[13] = static_cast<u8>(w >> 8), tga[14] = static_cast<u8>(h), tga[15] = static_cast<u8>(h >> 8), tga[16] = 32, tga[17] = 0x28;
                for (std::size_t i = 0; i < px.size(); i++) tga[18 + i * 4] = chB(px[i]), tga[19 + i * 4] = chG(px[i]), tga[20 + i * 4] = chR(px[i]), tga[21 + i * 4] = chA(px[i]);
                if (FILE* f = std::fopen((std::string(dump) + name + ".tga").c_str(), "wb")) std::fwrite(tga.data(), 1, tga.size(), f), std::fclose(f);
            }
        });
        if (probe) log("[chars] checkpoint flag: " + std::to_string(n) + " texture(s) painted");
    });

    auto readSkeleton = [this](u32 model, Skeleton& sk) {
        sk = Skeleton{};
        if (!mMem->isMapped(model + kModelData, 4)) return false;
        const u32 data = mMem->read32(model + kModelData);
        const u32 tree = data + kDataJointTree;
        if (!mMem->isMapped(tree + kTreeJointName, 4)) return false;
        const u32 nodes = mMem->read32(tree + kTreeJointNodes);
        const int n = mMem->read16(tree + kTreeJointNum);
        const u32 nameTab = mMem->read32(tree + kTreeJointName);
        if (n <= 0 || n > 256 || !mMem->isMapped(nodes, n * 4u) || !mMem->isMapped(nameTab + kNameTabRes, 4)) return false;
        const u32 res = mMem->read32(nameTab + kNameTabRes);
        sk.model = model, sk.count = n;
        sk.parent.assign(n, -1);
        sk.names.assign(n, {});
        for (int i = 0; i < n; i++) {
            const u32 j = mMem->read32(nodes + i * 4);
            if (!mMem->isMapped(j, 0x18)) return false;
            for (u32 ch = mMem->read32(j + kJointChild), guard = 0; ch && guard < 256 && mMem->isMapped(ch, 0x18); ch = mMem->read32(ch + kJointYounger), guard++) {
                const int k = mMem->read16(ch + kJointNo);
                if (k >= 0 && k < n) sk.parent[k] = i;
            }
            {  // J3DJoint::mTransformInfo (+0x18): scale f32[3], rotation s16[3], pad, translation f32[3]
                float sc[3], tr[3];
                s16 rot[3];
                for (int k = 0; k < 3; k++) {
                    sc[k] = std::bit_cast<float>(mMem->read32(j + 0x18 + k * 4));
                    rot[k] = static_cast<s16>(mMem->read16(j + 0x24 + k * 2));
                    tr[k] = std::bit_cast<float>(mMem->read32(j + 0x2C + k * 4));
                }
                sk.local.push_back(restPose(sc, rot, tr));
            }
            if (mMem->isMapped(res + 4 + i * 4, 4)) {
                const u32 at = res + mMem->read16(res + 4 + i * 4 + 2);
                std::string name;
                for (u32 q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
                    const char ch = static_cast<char>(mMem->read8(at + q));
                    if (!ch) break;
                    name += ch;
                }
                sk.names[i] = name;
            }
        }
        sk.rest.resize(n);
        for (int i = 0; i < n; i++) sk.rest[i] = sk.parent[i] >= 0 && sk.parent[i] < i ? mul(sk.rest[sk.parent[i]], sk.local[i]) : sk.local[i];
        return true;
    };
    auto modelOf = [this](u32 actor) -> u32 {
        if (!mMem->isMapped(actor + kActorModelManager, 4)) return 0;
        const u32 mm = mMem->read32(actor + kActorModelManager);
        if (!mMem->isMapped(mm + kMmModel, 4)) return 0;
        const u32 xp = mMem->read32(mm + kMmXanime);
        return xp && mMem->isMapped(xp, 4) ? mMem->read32(xp) : mMem->read32(mm + kMmModel);
    };

    // Mario's model: found once MarioActor::initDrawAndModel has built it (and everything that
    // hangs off it: face, hands, power-up suits, shadow).
    hook("initDrawAndModel__10MarioActorFv", [this, st](CpuContext& c) {
        st->actor = c.gpr[3];
        st->character = static_cast<Character>(qolValue(Qol::Character));
        st->costume = st->costumeModel = 0;
        st->chainStage = 0;
        st->marioBaseValid = false;
        st->touched.clear();
        return false;
    });
    // Textures of a model, changed in guest memory: every CMPR texture of the model's data is
    // offered to `edit` (name, size, the disc's bytes to change in place). The disc's bytes are kept
    // by address, so another character, or the same archive loaded again, starts from them; a
    // texture changed before and not offered again is put back.
    using TextureEdit = std::function<bool(const std::string& name, u32 w, u32 h, std::vector<u8>& data)>;
    // force: offer textures already offered since the build (a power-up's tint, again).
    auto paintData = [this, st](u32 data, const TextureEdit& edit, bool force = false) {
        int changed = 0;
        std::set<u32> seen;
        if (!mMem->isMapped(data + kDataTextureName, 4)) return changed;
        const u32 tex = mMem->read32(data + kDataTexture), names = mMem->read32(data + kDataTextureName);
        if (!mMem->isMapped(tex, 8) || !mMem->isMapped(names + kNameTabRes, 4)) return changed;
        const u32 n = mMem->read16(tex), res = mMem->read32(tex + 4), ntab = mMem->read32(names + kNameTabRes);
        for (u32 i = 0; i < n && i < 64; i++) {
            const u32 hdr = res + i * 0x20;
            if (!mMem->isMapped(hdr, 0x20) || !mMem->isMapped(ntab + 4 + i * 4, 4) || mMem->read8(hdr) != CMPR) continue;
            std::string name;
            for (u32 at = ntab + mMem->read16(ntab + 4 + i * 4 + 2), q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
                const char ch = static_cast<char>(mMem->read8(at + q));
                if (!ch) break;
                name += ch;
            }
            const u32 w = mMem->read16(hdr + 2), h = mMem->read16(hdr + 4);
            const u32 addr = hdr + mMem->read32(hdr + 0x1C), bytes = textureByteSize(w, h, CMPR);
            if ((force ? seen.count(addr) : st->touched.count(addr)) || !mMem->isMapped(addr, bytes)) continue;  // listed twice (same pixels)
            seen.insert(addr);
            st->touched.insert(addr);
            std::vector<u8> now(bytes);
            for (u32 k = 0; k < bytes; k++) now[k] = mMem->read8(addr + k);
            auto it = st->textures.find(addr);
            if (it == st->textures.end() || it->second.written != now) it = st->textures.insert_or_assign(addr, Looks::Changed{now, {}}).first;
            std::vector<u8> out = it->second.original;
            edit(name, w, h, out);
            if (out != now) {
                for (u32 k = 0; k < bytes; k++) mMem->write8(addr + k, out[k]);
                changed++;
            }
            it->second.written = out;
            if (const char* dir = std::getenv("G2C_CHAR_DUMP")) {  // testing: the textures as written, as PNG
                std::vector<u32> px;
                decodeTextureBytes(out.data(), bytes, w, h, CMPR, nullptr, 0, px);
                writePng(std::string(dir) + "/" + name + ".png", w, h, px);
            }
        }
        return changed;
    };
    auto setTextures = [this, paintData](u32 model, const TextureEdit& edit, bool force = false) {
        return mMem->isMapped(model + kModelData, 4) ? paintData(mMem->read32(model + kModelData), edit, force) : 0;
    };
    // The costume's textures in the power-up's look for Mario's player mode `mode` (none for 0),
    // always from the disc's pixels.
    auto paintCostume = [this, st, setTextures](int mode, bool force) {
        if (!st->costumeModel) return 0;
        const Tint* tint = tintOf(mode);
        if (!tint && mode < kRainbowKey && !force) return 0;
        const Swaps* swaps = swapsOf(st->character, mode);
        if (mode == 13 && gStone.empty()) loadStone(discArchive("ObjectData/RockMario.arc", "RockMario.bdl"));
        const bool rainbow = mode >= kRainbowKey;
        const float phase = (mode - kRainbowKey) / 12.0f;
        return setTextures(st->costumeModel, [&](const std::string& name, u32 w, u32 h, std::vector<u8>& d) {
            if (rainbow) cmprRepaint(d.data(), w, h, [phase](u32, u32, u32 px) { return starPixel(px, phase); });
            else if (st->character == Character::Toad && mode == 2) {
                if (name == "PinokioBody") {
                    const int k = qolValue(Qol::ToadColor);
                    cmprRepaint(d.data(), w, h, [k, h](u32, u32 y, u32 px) { return toadFirePixel(px, y, h, k); });
                }
            }
            else if (st->character == Character::Chimp && mode == 7) {
                if (name == kChimpFur) cmprRepaint(d.data(), w, h, [](u32, u32, u32 px) { return tintPixel(px, kFurBlack); });
            }
            else if (swaps && !keepsOwnColour(name)) (hasStone(*swaps) ? cmprRepaint : cmprRepaintEnds)(d.data(), w, h, [swaps, w, h](u32 x, u32 y, u32 px) { return swapPixel(px, x, y, w, h, *swaps); });
            else if (tint && !keepsOwnColour(name, mode)) cmprRepaint(d.data(), w, h, [tint](u32, u32, u32 px) { return tintPixel(px, *tint); });
            return true;
        }, force);
    };

    // Textures changed for an earlier character and not offered this time go back to the disc's.
    // (Return hooks on one function run newest first: this runs after the costume's, below.)
    hookAfter("initDrawAndModel__10MarioActorFv", [this, st](CpuContext&) {
        for (auto& [addr, t] : st->textures) {
            if (st->touched.count(addr) || st->yoshiTex.count(addr) || t.written.empty() ||
                !mMem->isMapped(addr, static_cast<u32>(t.written.size())))
                continue;
            bool ours = true;
            for (u32 k = 0; k < t.written.size() && ours; k++) ours = mMem->read8(addr + k) == t.written[k];
            if (ours && t.written != t.original)
                for (u32 k = 0; k < t.original.size(); k++) mMem->write8(addr + k, t.original[k]);
            t.written = t.original;
        }
    });
    // Yoshi's colour. His textures come from several archives that are loaded at different times:
    // Yoshi.arc (body; with the stage), YoshiHandL / YoshiHandR (stationed: loaded once, before any
    // Yoshi exists, so a switch to Yoshi or a colour change can't be seen at load time), YoshiBalloon
    // (the Blimp fruit form, on demand) and the eggs. So every J3DModelLoader load, whatever character
    // is played, records the Yoshi-green textures it returns (address, size, disc bytes) in
    // st->yoshiTex, and paintYoshi repaints that registry whenever the look (character, colour,
    // power-up tint) changes: always from the disc bytes, never from stale memory.
    auto texName = [this](u32 at) {
        std::string name;
        for (u32 q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
            const char ch = static_cast<char>(mMem->read8(at + q));
            if (!ch) break;
            name += ch;
        }
        return name;
    };
    // Rainbow step for Yoshi's star tint: 6 a second (a repaint re-encodes whole textures).
    auto rainbowPhase = [this] { return static_cast<int>((mMmio.viFrames() / 10) % 12); };
    // One registry texture: validated (still the same CMPR texture of the same model data, bytes
    // either the disc's or what was written), then the disc bytes, yoshiPaint, and the tint.
    auto paintEntry = [this, st, texName](const Looks::YoshiTex& e, int colour, int tint, int phase) {
        const u32 bytes = textureByteSize(e.w, e.h, CMPR);
        if (!mMem->isMapped(e.hdr, 0x20) || mMem->read8(e.hdr) != CMPR || mMem->read16(e.hdr + 2) != e.w || mMem->read16(e.hdr + 4) != e.h ||
            e.hdr + mMem->read32(e.hdr + 0x1C) != e.addr || !mMem->isMapped(e.addr, bytes) || texName(e.nameAt) != e.name)
            return false;
        auto it = st->textures.find(e.addr);
        if (it == st->textures.end() || it->second.original.size() != bytes || it->second.written.size() != bytes) return false;
        auto& t = it->second;
        std::vector<u8> now(bytes);
        for (u32 k = 0; k < bytes; k++) now[k] = mMem->read8(e.addr + k);
        if (now != t.written && now != t.original) return false;  // the memory was reused: not ours any more
        std::vector<u8> out = t.original;
        if (colour > 0 || tint) {
            // Fire Yoshi is a red Yoshi (his green in the red Yoshi's colour, whatever colour he had:
            // the costumes' dark-to-light Fire tint turned his light green beige; a red one turns orange)
            const bool fire = tint == 2;
            const bool keep = keepsOwnColour(e.name);
            const float hue = phase / 12.0f;
            const u32 w = e.w, h = e.h;
            cmprRepaint(out.data(), w, h, [=](u32 x, u32 y, u32 px) {
                if (fire) return keep ? px : yoshiPaint(px, colour == 1 ? 7 : 1);
                if (colour > 0) px = yoshiPaint(px, colour);
                if (keep) return px;
                if (tint == 1) return rainbowPixel(px, hue, x, y, w, h);
                return px;
            });
        }
        if (out != now)
            for (u32 k = 0; k < bytes; k++) mMem->write8(e.addr + k, out[k]);
        t.written = out;
        return true;
    };
    // The look Yoshi should have now (not Yoshi: none, which puts the disc bytes back).
    auto wantedLook = [this, st, rainbowPhase]() {
        Looks::YoshiKey k;
        // (every Yoshi takes the chosen colour, ridden by any character)
        k.character = static_cast<int>(st->character);
        k.colour = qolValue(Qol::YoshiColor);
        if (k.colour < 0 || k.colour >= static_cast<int>(std::size(kYoshiColours))) k.colour = 0;
        k.tint = yoshiTint;
        k.phase = k.tint == 1 ? rainbowPhase() : 0;
        return k;
    };
    auto paintYoshi = [this, st, probe, paintEntry, wantedLook]() {
        const Looks::YoshiKey k = wantedLook();
        const auto t0 = std::chrono::steady_clock::now();
        int painted = 0;
        for (auto it = st->yoshiTex.begin(); it != st->yoshiTex.end();) {
            if (paintEntry(it->second, k.colour, k.tint, k.phase)) painted++, ++it;
            else st->textures.erase(it->second.addr), it = st->yoshiTex.erase(it);  // stale: never paint memory that isn't ours, nor restore it later
        }
        const bool changed = k.character != st->yoshiKey.character || k.colour != st->yoshiKey.colour || k.tint != st->yoshiKey.tint;
        st->yoshiKey = k;
        if ((changed && k.tint != 1) || (probe && k.tint == 1 && !st->yoshiTintLogged)) {
            const double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
            log("[chars] Yoshi: " + std::to_string(painted) + " textures, colour " + qolInfo(Qol::YoshiColor).ids[k.colour] + ", tint " + std::to_string(k.tint) +
                (probe ? ", " + std::to_string(ms) + " ms" : ""));
            if (k.tint == 1) st->yoshiTintLogged = true;
        }
    };
    auto registerYoshi = [this, st, texName, paintEntry, wantedLook](CpuContext& c) {
        const u32 data = c.gpr[3];
        if (!data || !mMem->isMapped(data + kDataTextureName, 4)) return;
        const u32 names = mMem->read32(data + kDataTextureName), tex = mMem->read32(data + kDataTexture);
        if (!mMem->isMapped(names + kNameTabRes, 4) || !mMem->isMapped(tex, 8)) return;
        const u32 ntab = mMem->read32(names + kNameTabRes), n = mMem->read16(tex), res = mMem->read32(tex + 4);
        static const char* const kNames[] = {"YoshiGreen", "YoshiHand", "YoshiEtc", "YoshiShoes", "YoshiWhite", "YoshiEgg"};
        std::vector<u32> added;
        for (u32 i = 0; i < n && i < 64 && mMem->isMapped(ntab + 4 + i * 4, 4); i++) {
            const u32 hdr = res + i * 0x20;
            if (!mMem->isMapped(hdr, 0x20) || mMem->read8(hdr) != CMPR) continue;
            const u32 nameAt = ntab + mMem->read16(ntab + 4 + i * 4 + 2);
            const std::string name = texName(nameAt);
            bool yoshi = false;
            for (const char* k : kNames) yoshi |= name == k;
            if (!yoshi) continue;
            const u32 w = mMem->read16(hdr + 2), h = mMem->read16(hdr + 4), addr = hdr + mMem->read32(hdr + 0x1C), bytes = textureByteSize(w, h, CMPR);
            if (!mMem->isMapped(addr, bytes)) continue;
            std::vector<u8> now(bytes);
            for (u32 k = 0; k < bytes; k++) now[k] = mMem->read8(addr + k);
            auto it = st->textures.find(addr);
            // a fresh load gives the disc's bytes; memory still holding what we wrote (the same file
            // loaded again in place) keeps the disc bytes saved before
            if (it == st->textures.end() || it->second.original.size() != bytes || (now != it->second.written && now != it->second.original))
                st->textures.insert_or_assign(addr, Looks::Changed{now, now});
            // (refreshed and painted again even when the address is known: a restart loads the same
            // file at the same place with fresh disc bytes; painting starts from those, so memory
            // already holding our paint gets no write)
            st->yoshiTex[addr] = Looks::YoshiTex{hdr, addr, w, h, nameAt, name};
            added.push_back(addr);
        }
        if (added.empty()) return;
        // a texture loaded while Yoshi is already played in a colour (the Blimp fruit's balloon) is
        // painted at once; a plain load needs nothing (the disc bytes)
        const Looks::YoshiKey k = wantedLook();
        if (k.colour > 0 || k.tint)
            for (u32 addr : added)
                if (!paintEntry(st->yoshiTex[addr], k.colour, k.tint, k.phase)) st->yoshiTex.erase(addr);
    };
    hookAfter("load__14J3DModelLoaderFPCvUl", registerYoshi);
    hookAfter("loadBinaryDisplayList__14J3DModelLoaderFPCvUl", registerYoshi);
    // His body (and the hands, if their archives were loaded earlier) once the YoshiHolder exists.
    hookAfter("initYoshi__10MarioActorFv", [paintYoshi](CpuContext&) { paintYoshi(); });
    // Every frame: the look key (character, colour, tint, rainbow step) against the one painted.
    hook("calcViewAndEntry__10MarioActorFv", [st, wantedLook, paintYoshi](CpuContext& c) {
        if (c.gpr[3] != st->actor || st->yoshiTex.empty()) return false;
        const Looks::YoshiKey k = wantedLook();
        const Looks::YoshiKey& p = st->yoshiKey;
        if (k.character != p.character || k.colour != p.colour || k.tint != p.tint || k.phase != p.phase) paintYoshi();
        return false;
    });
    // Yoshi's colour forms (the Dash pepper's red, the Blimp fruit's blue, the Bulb berry's yellow,
    // and the flashes of a hit or a bomb) are TEV colour animations (Yoshi.arc, YoshiHandL/R.arc:
    // Red.brk, GreenToRed.brk, ...). His body and hand materials compute C0 + lerp(C1, texture,
    // light), and the animations move C0 by offsets made for his disc green: on a repainted Yoshi
    // (white plus the pepper's +107 red is pink, blue plus the fruit's +200 blue is pale) the form
    // barely shows. So, where J3D reads one of those registers for one of his green materials
    // (J3DAnmTevRegKey::getTevColorReg), C0 also gets the difference between his green and the
    // painted colour, in the share the form has reached (the register's value against the
    // animation's furthest key: 0 in his normal green state, 1 once the form is on, in between
    // while it changes). Each form then looks as the game makes it, on every colour, hands included.
    {
        struct TevRead {
            u32 anim = 0, idx = 0, out = 0;
        };
        auto tr = std::make_shared<TevRead>();
        // the painted colour's difference from his green, per channel (0 when unpainted)
        auto formDelta = [this, wantedLook](float d[3]) {
            const Looks::YoshiKey k = wantedLook();
            const int target = k.tint == 2 ? (k.colour == 1 ? 7 : 1) : k.colour;  // Fire Yoshi is painted red (paintEntry)
            if (target <= 0 || target >= static_cast<int>(std::size(kYoshiColours)) || k.tint == 1) return false;
            // the painted texture is the colour times the texel's shade, which the material adds
            // times the light, as it adds C0 (then both doubled by its second stage): measured on
            // white and blue Yoshi against green, the texture weighs 0.45 of C0 where he is lit
            constexpr float kLight = 0.45f;
            for (int ch = 0; ch < 3; ch++) d[ch] = (kYoshiColours[0][ch] - kYoshiColours[target][ch]) * kLight;
            return true;
        };
        static const bool raw = std::getenv("G2C_YOSHI_FORM_RAW") != nullptr;  // testing: the game's offsets as they are
        auto active = [st]() { return !raw && (st->yoshiKey.colour > 0 || st->yoshiKey.tint == 2); };
        hook("getTevColorReg__15J3DAnmTevRegKeyCFUsP11_GXColorS10", [tr, active](CpuContext& c) {
            if (active()) tr->anim = c.gpr[3], tr->idx = c.gpr[4] & 0xFFFF, tr->out = c.gpr[5];
            return false;
        });
        hookAfter("getTevColorReg__15J3DAnmTevRegKeyCFUsP11_GXColorS10", [this, tr, formDelta, texName](CpuContext&) {
            const u32 anim = tr->anim, idx = tr->idx, out = tr->out;
            tr->anim = 0;
            // J3DAnmTevRegKey: C-register material names (JUTNameTab +0x24), key tables (+0x48,
            // 0x1C each: R, G, B, A as count / first value / tangent kind, then the register id), the
            // s16 values per channel (+0x50.. +0x5C)
            if (!anim || !mMem->isMapped(anim + 0x60, 4) || !mMem->isMapped(out, 8) || idx >= mMem->read16(anim + 0x0C)) return;
            const u32 table = mMem->read32(anim + 0x48) + idx * 0x1C;
            if (!mMem->isMapped(table, 0x1C) || mMem->read8(table + 0x18) != 0) return;  // C0 only
            const u32 res = mMem->read32(anim + 0x24 + kNameTabRes);
            if (!mMem->isMapped(res + 4 + idx * 4, 4)) return;
            const std::string mat = texName(res + mMem->read16(res + 4 + idx * 4 + 2));
            if (mat.rfind("YoshiGreen_v", 0) != 0 && mat.rfind("YoshiHand_v", 0) != 0) return;
            float d[3];
            if (!formDelta(d)) return;
            // how far the form has come: the register now against the key furthest from 0
            float t = 0;
            for (int ch = 0; ch < 3; ch++) {
                const u32 key = table + ch * 6, data = mMem->read32(anim + 0x50 + ch * 4);
                const u32 count = mMem->read16(key), first = mMem->read16(key + 2), stride = mMem->read16(key + 4) == 0 ? 3 : 4;
                int far = 0;
                for (u32 k = 0; k < (count ? count : 1) && k < 64; k++) {
                    const u32 at = data + (count <= 1 ? first : first + k * stride + 1) * 2;
                    if (!mMem->isMapped(at, 2)) return;
                    const int v = static_cast<s16>(mMem->read16(at));
                    if (std::abs(v) > std::abs(far)) far = v;
                }
                if (std::abs(far) < 8) continue;
                const float now = static_cast<s16>(mMem->read16(out + ch * 2));
                t = std::max(t, std::clamp(now / far, 0.0f, 1.0f));
            }
            if (t <= 0) return;
            for (int ch = 0; ch < 3; ch++) {
                const int v = static_cast<s16>(mMem->read16(out + ch * 2)) + static_cast<int>(std::lround(d[ch] * t));
                mMem->write16(out + ch * 2, static_cast<u16>(static_cast<s16>(std::clamp(v, -1024, 1023))));
            }
        }, active);
    }
    // Toad's spots and vest under a power-up: one TEV colour (C0 of his Clothes_v material, which his
    // ColorChange animation sets; the texture is grey there), so the power-up's texture tint never
    // reached it. While a tint is on, that register takes the power-up's colour instead: its dark colour
    // for Fire and Ice, its dark one for Rock too (the register shows brighter than its value), its light one for Bee, Boo and Cloud. (The register maps
    // 0..255 to about -103..211, as his own red, 211 -103 -107, shows.)
    {
        struct Read {
            u32 anim = 0, idx = 0, out = 0;
        };
        auto rd = std::make_shared<Read>();
        auto toadTint = [st]() { return st->character == Character::Toad && st->tintMode > 0 && tintOf(st->tintMode) != nullptr; };
        hook("getTevColorReg__15J3DAnmTevRegKeyCFUsP11_GXColorS10", [rd, toadTint](CpuContext& c) {
            if (toadTint()) rd->anim = c.gpr[3], rd->idx = c.gpr[4] & 0xFFFF, rd->out = c.gpr[5];
            return false;
        });
        hookAfter("getTevColorReg__15J3DAnmTevRegKeyCFUsP11_GXColorS10", [this, st, rd, texName](CpuContext&) {
            const Read r = *rd;
            *rd = Read{};
            if (!r.anim || !mMem->isMapped(r.anim + 0x48, 4) || !mMem->isMapped(r.out, 8) || r.idx >= mMem->read16(r.anim + 0x0C)) return;
            const u32 table = mMem->read32(r.anim + 0x48) + r.idx * 0x1C;
            if (!mMem->isMapped(table, 0x1C) || mMem->read8(table + 0x18) != 0) return;  // C0 only
            const u32 res = mMem->read32(r.anim + 0x24 + kNameTabRes);
            if (!mMem->isMapped(res + 4 + r.idx * 4, 4) || texName(res + mMem->read16(res + 4 + r.idx * 4 + 2)) != "Clothes_v") return;
            const Tint* tint = tintOf(st->tintMode);
            if (!tint) return;
            const int m = st->tintMode;
            if (m == 2) {  // Fire: no colour added, it is painted into his texture (toadFirePixel)
                for (int ch = 0; ch < 3; ch++) mMem->write16(r.out + ch * 2, 0);
                return;
            }
            const float k = m == 3 || m == 13 ? 0.0f : 1.0f;  // dark .. light (the register comes out brighter than its value)
            // Bee: black spots and vest on a yellow cap; Cloud: pale grey-blue ones
            static constexpr u8 kBee[3] = {30, 24, 20}, kCloud[3] = {150, 176, 212};
            for (int ch = 0; ch < 3; ch++) {
                float col = tint->dark[ch] + (tint->light[ch] - tint->dark[ch]) * k;
                if (m == 4) col = kBee[ch];
                if (m == 12) col = kCloud[ch];
                mMem->write16(r.out + ch * 2, static_cast<u16>(static_cast<s16>(std::lround(col / 255.0f * 314.0f - 103.0f))));
            }
        }, toadTint);
    }
    // Rainbow Star on a costume with Star.brk: its C0 (added to every material's colour, Mario's face
    // material's TEV: 2 x (C0 (1 + light) + ...)) runs through the colours, as Mario's star flashes.
    // The animation is told apart by its length (STAR_BRK_FRAMES in tools/model2arc.py).
    {
        struct Read {
            u32 anim = 0, out = 0;
        };
        auto rd = std::make_shared<Read>();
        // (another player's puppet in a costume copy: its Star.brk is kCoopStarFramesBase + slot frames
        // long, and follows that slot's player, mCoopSlotMode)
        auto starOn = [this, st]() {
            const bool mine = st->starBrk && st->actor && mMem->isMapped(st->actor + kPlayerMode, 2) && mMem->read16(st->actor + kPlayerMode) == 1;
            return mine || std::any_of(std::begin(mCoopSlotMode), std::end(mCoopSlotMode), [](int m) { return m == 1; });
        };
        hook("getTevColorReg__15J3DAnmTevRegKeyCFUsP11_GXColorS10", [this, st, rd, starOn](CpuContext& c) {
            if (!starOn() || !mMem->isMapped(c.gpr[3] + 6, 2)) return false;
            const u16 frames = mMem->read16(c.gpr[3] + 6);
            const bool mine = frames == kStarBrkFrames && st->starBrk && mMem->read16(st->actor + kPlayerMode) == 1;
            const int slot = static_cast<int>(frames) - static_cast<int>(kCoopStarFramesBase);
            if (mine || (slot >= 0 && slot < kCoopCostumeSlots && mCoopSlotMode[slot] == 1)) rd->anim = c.gpr[3], rd->out = c.gpr[5];
            return false;
        });
        hookAfter("getTevColorReg__15J3DAnmTevRegKeyCFUsP11_GXColorS10", [this, rd](CpuContext&) {
            const Read r = *rd;
            *rd = Read{};
            if (!r.anim || !mMem->isMapped(r.out, 8)) return;
            const float hue = std::fmod(mMmio.viFrames() / 36.0f, 1.0f) * 6.0f;
            const int sector = static_cast<int>(hue) % 6;
            const float f = hue - std::floor(hue);
            const float rgb[6][3] = {{1, f, 0}, {1 - f, 1, 0}, {0, 1, f}, {0, 1 - f, 1}, {f, 0, 1}, {1, 0, 1 - f}};
            for (int ch = 0; ch < 3; ch++)
                mMem->write16(r.out + ch * 2, static_cast<u16>(static_cast<s16>(std::lround((rgb[sector][ch] * 0.32f - 0.10f) * 255.0f))));
        }, starOn);
    }
    // Costume: made while Mario builds his models (at the start of MarioActor::initHand, which
    // initDrawAndModel calls once his own model exists), with the game's own helper for an NPC part
    // model hosted by another actor: MR::createPartsModelNpc(host, name, archive, matrix). The matrix
    // it follows is Mario's model's base matrix.
    {
        constexpr u32 kName = 0x80002A00, kArchive = 0x80002A20, kAnim = 0x80002A40, kFireArchive = 0x80002A80, kCrownArchive = 0x80002AC0;  // free low memory
        constexpr u32 kStarAnim = 0x80002AE0, kLadyArchive = 0x80002AE8, kLadyAnim = 0x80002AF4;  // (free low memory, as above: "Star", "CoopTeresa", "Erase")
        const u32 initHand = mSyms.addressOf("initHand__10MarioActorFv");
        const u32 makeNpc = mSyms.addressOf("createPartsModelNpc__2MRFP9LiveActorPCcPCcPA4_f");
        const u32 noSensors = mSyms.addressOf("invalidateHitSensors__2MRFP9LiveActor");
        const u32 startBrk = mSyms.addressOf("startBrk__2MRFPC9LiveActorPCc");
        const u32 initLight = mSyms.addressOf("initLightCtrl__2MRFP9LiveActor");
        const u32 brkFrame = mSyms.addressOf("setBrkFrameAndStop__2MRFPC9LiveActorf");
        // A costume archive the game can make a model from (ObjectData/<a>.arc there, holding <a>.bdl
        // or .bmd: mods.hpp costumeArchiveProblem). A bad one is said once in the log and not used.
        auto costumeUsable = [this](const std::string& a) {
            const std::string rel = "ObjectData/" + a + ".arc";
            if (!discHasFile(rel)) return false;
            const std::filesystem::path file = discHostPath(gameData, patchRoots, rel);
            const std::string bad = costumeArchiveProblem(file, a);
            if (bad.empty()) return true;
            static std::set<std::string> told;
            if (told.insert(file.string()).second) log("[chars] costume " + file.string() + " not used: it " + bad);
            return false;
        };
        // The costume archive: the player's own (mods) model when there is one, else the disc's.
        auto costumeArchive = [costumeUsable](const CharacterInfo& ch) -> const char* {
            return ch.modCostume && costumeUsable(ch.modCostume) ? ch.modCostume : ch.costume;
        };
        auto putString = [this](u32 at, const char* text) {
            const u32 len = static_cast<u32>(std::min<std::size_t>(std::strlen(text), 30));
            for (u32 i = 0; i < len; i++) mMem->write8(at + i, static_cast<u8>(text[i]));
            mMem->write8(at + len, 0);
        };
        if (initHand && makeNpc && startBrk && initLight && brkFrame) {
            hook("initHand__10MarioActorFv", [this, st, initHand, makeNpc, noSensors, startBrk, initLight, brkFrame, putString, modelOf, costumeArchive, costumeUsable](CpuContext& c) {
                const CharacterInfo& ch = characterInfo(static_cast<int>(st->character));
                if (st->chain.running) {
                    if (st->chain.step(c, initHand)) return true;
                    if (st->chainStage == 1) {
                        const std::vector<u32>& r = st->chain.results;
                        const std::size_t fireAt = static_cast<std::size_t>(st->costumeCalls);
                        st->costume = r.empty() ? 0 : r[0];
                        st->fire.costume = r.size() > fireAt && static_cast<int>(fireAt) != st->crownCall && static_cast<int>(fireAt) != st->ladyBooCall ? r[fireAt] : 0;
                        st->ladyBoo = st->ladyBooCall >= 0 && r.size() > static_cast<std::size_t>(st->ladyBooCall) ? r[st->ladyBooCall] : 0;
                        st->ladyBooModel = 0, st->ladySk = Skeleton{}, st->booSk = Skeleton{}, st->booNow.clear();
                        if (st->ladyBoo && mMem->isMapped(st->ladyBoo + 0x68, 8)) {  // (no effects or sounds of its own)
                            mMem->write32(st->ladyBoo + 0x68, 0);
                            mMem->write32(st->ladyBoo + 0x6C, 0);
                        }
                        st->archive = costumeArchive(ch);
                        st->fire.archive = st->fire.costume && ch.modFire ? ch.modFire : "";
                        st->crown = st->crownCall >= 0 && r.size() > static_cast<std::size_t>(st->crownCall) ? r[st->crownCall] : 0;
                        st->crownModel = 0;
                        if (st->crown && mMem->isMapped(st->crown + 0x68, 8)) {
                            mMem->write32(st->crown + 0x68, 0);
                            mMem->write32(st->crown + 0x6C, 0);
                        }
                        for (const u32 m : {st->costume, st->fire.costume})  // as createPartsModelNpc leaves it
                            if (m && mMem->isMapped(m + 0x9D, 1)) mMem->write8(m + 0x9D, 1);
                        log(std::string("[chars] costume ") + costumeArchive(ch) + (st->costume ? " made" : " not made") + (st->fire.costume ? ", with its fire outfit" : ""));
                        if (st->fire.costume && mMem->isMapped(st->fire.costume + 0x68, 8)) {
                            mMem->write32(st->fire.costume + 0x68, 0);
                            mMem->write32(st->fire.costume + 0x6C, 0);
                        }
                        // No particle effects or sounds of its own: an NPC's follow its own animations
                        // (SyncBckEffectChecker), which a costume never plays; Peach's sounds faulted
                        // on the first frame. LiveActor::mEffectKeeper (+0x68) and mSoundHolder
                        // (+0x6C) cleared: the actor skips both. Mario keeps his own.
                        if (st->costume && mMem->isMapped(st->costume + 0x68, 8)) {
                            mMem->write32(st->costume + 0x68, 0);
                            mMem->write32(st->costume + 0x6C, 0);
                        }
                        if (st->costume) {
                            // Its own light, from the light areas it stands in, as an NPC has
                            // (MR::initLightCtrl): without one it was drawn with whatever light the
                            // last model loaded, and Rosalina turned dark and see-through.
                            std::vector<GuestChain::Call> calls = {{initLight, {st->costume}}};
                            if (st->fire.costume) calls.push_back({initLight, {st->fire.costume}});
                            if (st->crown) calls.push_back({initLight, {st->crown}});
                            if (st->ladyBoo) {  // (opaque, as Teresa::setTransparency(1) leaves it: its Erase colour animation at frame 0)
                                calls.push_back({initLight, {st->ladyBoo}});
                                putString(kLadyAnim, "Erase");
                                calls.push_back({startBrk, {st->ladyBoo, kLadyAnim}});
                                GuestChain::Call opaque{brkFrame, {st->ladyBoo}};
                                opaque.hasF1 = true, opaque.f1 = 0;
                                calls.push_back(opaque);
                            }
                            // Its own shadow: an oval shadow volume the character's size (the game's
                            // MR::initShadowVolumeOval, following the costume's base matrix, which is
                            // Mario's); Mario's own shadow model, his shape and size, is hidden
                            // meanwhile (character_yoshi.cpp).
                            static const u32 oval = mSyms.addressOf("initShadowVolumeOval__2MRFP9LiveActorRCQ29JGeometry8TVec3<f>");
                            if (const float* sz = costumeShadowSize(st->character); oval && sz) {
                                constexpr u32 kShadowSize = 0x80002A60;  // free low memory (a TVec3f)
                                for (int q = 0; q < 3; q++) mMem->write32(kShadowSize + q * 4, std::bit_cast<u32>(sz[q]));
                                calls.push_back({oval, {st->costume, kShadowSize}});
                            }
                            // The material colour animation the game starts on the disc's Rosalina:
                            // "Normal" (every material of hers has a
                            // screen-reading indirect stage, for her "Erase" fade; until "Normal" turns
                            // it off she showed as a dark, see-through shape).
                            const bool discRosalina = st->character == Character::Rosalina && std::string(costumeArchive(ch)) == "Rosetta";
                            const char* brk = discRosalina ? "Normal" : nullptr;
                            if (brk) {
                                putString(kAnim, brk);
                                calls.push_back({startBrk, {st->costume, kAnim}});
                            }
                            // the Rainbow Star's colour animation, where the archive has one (both outfits)
                            st->starBrk = !discArchive(("ObjectData/" + st->archive + ".arc").c_str(), "Star.brk").empty();
                            if (st->starBrk) {
                                putString(kStarAnim, "Star");
                                calls.push_back({startBrk, {st->costume, kStarAnim}});
                                if (st->fire.costume && !discArchive(("ObjectData/" + st->fire.archive + ".arc").c_str(), "Star.brk").empty())
                                    calls.push_back({startBrk, {st->fire.costume, kStarAnim}});
                            }
                            // Toad's colour: the game's own Toad colours are the frames of Kinopio's
                            // ColorChange.brk, one TEV colour for his spots and vest together (the
                            // texture is grey there): 0 blue, 1 green, 2 purple, 3 red, 4 yellow.
                            const int toad = qolValue(Qol::ToadColor);
                            if (st->character == Character::Toad && toad >= 0 && toad < 5) {  // (red too: the power-up tints act on it, below)
                                static const float kFrame[5] = {3, 0, 4, 1, 2};  // red, blue, yellow, green, purple
                                putString(kAnim, "ColorChange");
                                calls.push_back({startBrk, {st->costume, kAnim}});
                                GuestChain::Call frame{brkFrame, {st->costume}};
                                frame.hasF1 = true, frame.f1 = kFrame[toad];
                                calls.push_back(frame);
                            }
                            st->chainStage = 2;
                            st->chain.start(std::move(calls));
                            return st->chain.step(c, initHand);
                        }
                    }
                    st->chainStage = 3;
                    return false;
                }
                if (!ch.costume || st->chainStage != 0 || st->actor != c.gpr[3]) return false;
                const char* archive = costumeArchive(ch);
                if (!discHasFile(std::string("ObjectData/") + archive + ".arc")) {
                    st->chainStage = 3;
                    log(std::string("[chars] ") + ch.name + ": ObjectData/" + archive + ".arc not found (mods folder); Mario's own look");
                    return false;
                }
                if (!costumeUsable(archive)) {  // (said in the log)
                    st->chainStage = 3;
                    log(std::string("[chars] ") + ch.name + ": ObjectData/" + archive + ".arc can't be used; Mario's own look");
                    return false;
                }
                const u32 model = modelOf(st->actor);
                if (!model) return false;
                putString(kName, "CharacterCostume");
                putString(kArchive, archive);
                st->chainStage = 1;
                // Built as MR::createPartsModelNpc builds one (a 0xA0-byte PartsModel hosted by Mario,
                // following his base matrix, then initWithoutIter, with the flag at +0x9D it sets), in
                // the draw buffer kDraw. (G2C_COSTUME_DRAW=<n>, testing: another buffer.)
                using GC = GuestChain;
                static const u32 kDraw = std::getenv("G2C_COSTUME_DRAW") ? static_cast<u32>(std::strtoul(std::getenv("G2C_COSTUME_DRAW"), nullptr, 0)) : 0x11;
                static const u32 alloc = mSyms.addressOf("__nw__FUl"), ctor = mSyms.addressOf("__ct__10PartsModelFP9LiveActorPCcPCcPA4_fib"),
                                 initNoIter = mSyms.addressOf("initWithoutIter__7NameObjFv");
                std::vector<GuestChain::Call> make;
                auto build = [&](u32 arc) {
                    const u32 at = static_cast<u32>(make.size());
                    if (kDraw == 0x11 || !alloc || !ctor || !initNoIter) {
                        make.push_back({makeNpc, {st->actor, kName, arc, model + kModelBaseMtx}});
                    } else {
                        make.push_back({alloc, {0xA0}});
                        make.push_back({ctor, {GC::chainResult(at), st->actor, kName, arc, model + kModelBaseMtx, kDraw, 0}});
                        make.push_back({initNoIter, {GC::chainResult(at)}});
                    }
                    // The disc's own NPC models (Toad's Kinopio, the Chimp's ScoreAttackMan) come with
                    // their NPC's body sensors, which sit on Mario and push him: Boo Mario, who floats,
                    // was pushed up and rose into the sky with no button held. A costume touches nothing.
                    if (noSensors) make.push_back({noSensors, {GC::chainResult(at)}});
                };
                build(kArchive);
                st->costumeCalls = static_cast<int>(make.size());
                // the fire outfit too, made now and drawn while Mario has a Fire Flower
                if (ch.modFire && archive == std::string(ch.modCostume) && costumeUsable(ch.modFire)) {
                    putString(kFireArchive, ch.modFire);
                    build(kFireArchive);
                }
                st->crownCall = -1;
                if (const char* crownArc = booCrownOf(st->character); crownArc && costumeUsable(crownArc)) {
                    putString(kCrownArchive, crownArc);
                    for (u32 q = 0; q < 0x30; q += 4) mMem->write32(kCrownMtx + q, 0);  // nothing shown until a Boo places it
                    st->crownCall = static_cast<int>(make.size());
                    make.push_back({makeNpc, {st->actor, kName, kCrownArchive, kCrownMtx}});
                }
                // a princess's Boo (booLadyOf): the Boo enemy's copy, posed by hand (it follows Mario's base matrix)
                st->ladyBooCall = -1;
                if (booLadyOf(st->character) && discHasFile("ObjectData/CoopTeresa.arc")) {
                    putString(kLadyArchive, "CoopTeresa");
                    st->ladyBooCall = static_cast<int>(make.size());
                    make.push_back({makeNpc, {st->actor, kName, kLadyArchive, model + kModelBaseMtx}});
                }
                st->chain.start(std::move(make));
                return st->chain.step(c, initHand);
            });
        } else {
            log("[chars] costumes unavailable: a symbol was not found");
        }
        // After the build: the costume's skeleton, and which of Mario's joints each joint follows.
        hookAfter("initDrawAndModel__10MarioActorFv", [this, st, readSkeleton, modelOf, setTextures, paintCostume](CpuContext&) {
            if (!st->costume) return;
            // (return hooks on one function run newest first: this runs before the one above
            // that reads Mario's skeleton, so it reads it too)
            const u32 marioModel = modelOf(st->actor);
            if (st->mario.model != marioModel) readSkeleton(marioModel, st->mario);
            // (for the costume drawn now; the fire outfit's is built the same way, below)
            auto buildRig = [&]() {
            st->costumeModel = modelOf(st->costume);
            if (!readSkeleton(st->costumeModel, st->costumeSk) || st->mario.count == 0) {
                st->costumeModel = 0;
                log("[chars] costume model not readable");
                return;
            }
            st->map.assign(st->costumeSk.count, -1);
            int mapped = 0;
            auto marioJoint = [st](const std::string& name) {
                for (int k = 0; k < st->mario.count; k++)
                    if (st->mario.names[k] == name) return k;
                return -1;
            };
            st->marioLayout = true;
            for (int k = 0; k < st->mario.count && st->marioLayout; k++) {
                bool has = false;
                for (int i = 0; i < st->costumeSk.count && !has; i++) has = st->costumeSk.names[i] == st->mario.names[k];
                st->marioLayout = has;
            }
            if (st->marioLayout) log("[chars] costume on Mario's skeleton layout");
            {
                const Skeleton& cs = st->costumeSk;
                st->springChild.assign(cs.count, -2);
                st->spring.assign(cs.count, {});
                st->springLive.assign(cs.count, false);
                int springs = 0;
                for (int i = 0; i < cs.count; i++) {
                    if (marioJoint(cs.names[i]) >= 0 || cs.names[i].find("Hair") == std::string::npos) continue;
                    st->springChild[i] = -1;
                    for (int c = i + 1; c < cs.count && st->springChild[i] < 0; c++)
                        if (cs.parent[c] == i) st->springChild[i] = c;
                    springs++;
                }
                if (springs) log("[chars] " + std::to_string(springs) + " hair joints swing");
            }
            // On Mario's layout only a dress needs a link: the legs under it swing part of the way
            // (the dress hem, model2arc --skirt, takes a little more), so the feet stay inside.
            const bool dress = st->character == Character::Peach || st->character == Character::Rosalina || st->character == Character::Daisy ||
                               st->character == Character::PrincessLuigi;
            const std::vector<JointLink> links = !st->marioLayout ? costumeLinks(st->character)
                                                 : dress ? std::vector<JointLink>{{"LegL1", "LegL1", 0.4f}, {"LegR1", "LegR1", 0.4f}, {"LegL2", "LegL2", 0.5f}, {"LegR2", "LegR2", 0.5f}}
                                                         : std::vector<JointLink>{};
            st->follow.assign(st->costumeSk.count, 1.0f);
            for (int i = 0; i < st->costumeSk.count; i++) {
                int k = marioJoint(st->costumeSk.names[i]);
                for (const JointLink& l : links)
                    if (st->costumeSk.names[i] == l.costume) k = marioJoint(l.mario), st->follow[i] = l.follow;
                // Mario's hands are separate models on his wrist joints, which roll freely in his
                // animations; a costume's hand takes only a third of the wrist's own turn, so its
                // forearm skin doesn't twist.
                bool linked = false;
                for (const JointLink& l : links) linked = linked || st->costumeSk.names[i] == l.costume;
                if (k >= 0 && !linked && (st->mario.names[k] == "HandL" || st->mario.names[k] == "HandR")) st->follow[i] = 0.35f;
                st->map[i] = k;
                if (k >= 0) mapped++;
            }
            // The pelvis: in each skeleton, the joint above both the legs and the spine (Mario's
            // JointRoot; Waluigi's Skl_Root, whose spine doesn't hang from his Hip; Toad's body). The
            // costume's follows Mario's: its rotation, and Mario's pelvis's movement from its rest
            // place times the ratio of their rest heights, so the whole body bobs, crouches and flips
            // together. Every other joint keeps its own bone lengths and only turns.
            {
                const Skeleton& cs = st->costumeSk;
                const Skeleton& ms = st->mario;
                auto isUnder = [](const Skeleton& sk, int j, int top) {  // j is top or below it
                    for (int a = j, guard = 0; a >= 0 && guard < 256; a = sk.parent[a], guard++)
                        if (a == top) return true;
                    return false;
                };
                auto common = [&isUnder](const Skeleton& sk, int a, int b) {
                    for (int x = a, guard = 0; x >= 0 && guard < 256; x = sk.parent[x], guard++)
                        if (isUnder(sk, b, x)) return x;
                    return -1;
                };
                const int mLeg = marioJoint("LegL1"), mSpine = marioJoint("Spine1");
                st->rootJoint = -1, st->marioPelvis = -1, st->heightRatio = 1;
                if (mLeg >= 0 && mSpine >= 0) {
                    int cLeg = -1, cSpine = -1;
                    for (int i = 0; i < cs.count; i++) {
                        if (st->map[i] < 0) continue;
                        if (cLeg < 0 && isUnder(ms, st->map[i], mLeg)) cLeg = i;
                        if (cSpine < 0 && isUnder(ms, st->map[i], mSpine)) cSpine = i;
                    }
                    const int mp = common(ms, mLeg, mSpine), cp = cLeg >= 0 && cSpine >= 0 ? common(cs, cLeg, cSpine) : -1;
                    if (mp >= 0 && cp >= 0 && cs.rest[cp].m[1][3] > 1.0f && ms.rest[mp].m[1][3] > 1.0f) {
                        if (st->map[cp] < 0) mapped++;
                        st->map[cp] = mp, st->follow[cp] = 1.0f;
                        st->rootJoint = cp, st->marioPelvis = mp;
                        st->heightRatio = cs.rest[cp].m[1][3] / ms.rest[mp].m[1][3];
                        log("[chars] pelvis: " + cs.names[cp] + " follows " + ms.names[mp]);
                    }
                }
                // Arms, for armSpread: the costume joints following Mario's upper arm, forearm or hand.
                st->armSide.assign(cs.count, 0);
                st->marioChest = marioJoint("Spine2");
                const char* arm[2][2] = {{"ArmL1", "ArmL2"}, {"ArmR1", "ArmR2"}};
                for (int s2 = 0; s2 < 2; s2++) {
                    const int a1 = marioJoint(arm[s2][0]);
                    if (a1 < 0) continue;
                    const int side = ms.rest[a1].m[0][3] >= 0 ? 0 : 1;  // +X side first
                    st->marioArm[side] = a1, st->marioElbow[side] = marioJoint(arm[s2][1]);
                    for (int i = 0; i < cs.count; i++)
                        if (st->map[i] >= 0 && isUnder(ms, st->map[i], a1)) st->armSide[i] = side == 0 ? 1 : -1;
                }
            }
            st->sameSkeleton = characterInfo(static_cast<int>(st->character)).marioSkeleton;
            // Rest poses differ (a model made in a T-pose against Mario's lowered arms): each followed
            // joint's rest pose is turned so that its bone (towards its first followed child whose
            // Mario joint is under its own) points the way its Mario joint's does at rest. A joint
            // with no such child takes its parent's turn (a hand carries on along the forearm).
            {
                const Skeleton& cs = st->costumeSk;
                const Skeleton& ms = st->mario;
                auto under = [&ms](int k, int ancestor) {
                    for (int a = ms.parent[k], guard = 0; a >= 0 && guard < 64; a = ms.parent[a], guard++)
                        if (a == ancestor) return true;
                    return false;
                };
                auto pos = [](const M34& m) { return std::array<float, 3>{m.m[0][3], m.m[1][3], m.m[2][3]}; };
                st->align.assign(cs.count, M34{{{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, 0}}});
                for (int i = 0; i < cs.count; i++) {
                    const int k = st->map[i], p = cs.parent[i];
                    if (p >= 0 && p < i) st->align[i] = st->align[p];
                    if (k < 0) continue;
                    // The pelvis, and any joint where Mario's skeleton branches (his hips to two legs,
                    // his chest to head and shoulders, his head to cap, eyes and face), keep the
                    // costume's own rest orientation: pointing them at one child (a leg, an arm)
                    // tilted Peach's dress and upper body sideways.
                    int marioChildren = 0;
                    for (int c = 0; c < ms.count; c++) marioChildren += ms.parent[c] == k;
                    if (i == st->rootJoint || marioChildren >= 2) {
                        st->align[i] = M34{{{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, 0}}};
                        continue;
                    }
                    int child = -1;
                    for (int c = i + 1; c < cs.count && child < 0; c++) {
                        int a = cs.parent[c];
                        while (a >= 0 && a != i) a = cs.parent[a];
                        if (a == i && st->map[c] >= 0 && under(st->map[c], k)) child = c;
                    }
                    if (child < 0) continue;
                    const auto ci = pos(cs.rest[i]), cc = pos(cs.rest[child]), mk = pos(ms.rest[k]), mc = pos(ms.rest[st->map[child]]);
                    float a[3] = {cc[0] - ci[0], cc[1] - ci[1], cc[2] - ci[2]}, b[3] = {mc[0] - mk[0], mc[1] - mk[1], mc[2] - mk[2]};
                    const float la = std::sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2]), lb = std::sqrt(b[0] * b[0] + b[1] * b[1] + b[2] * b[2]);
                    if (la < 1e-3f || lb < 1e-3f) continue;
                    for (int q = 0; q < 3; q++) a[q] /= la, b[q] /= lb;
                    // the shortest turn from a to b (Rodrigues)
                    const float v[3] = {a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]};
                    const float cosv = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                    M34 r{{{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, 0}}};
                    if (cosv > -0.999f) {
                        const float vx[3][3] = {{0, -v[2], v[1]}, {v[2], 0, -v[0]}, {-v[1], v[0], 0}};
                        const float f = 1.0f / (1.0f + cosv);
                        for (int x = 0; x < 3; x++)
                            for (int y = 0; y < 3; y++) {
                                float vv = 0;
                                for (int z = 0; z < 3; z++) vv += vx[x][z] * vx[z][y];
                                r.m[x][y] += vx[x][y] + vv * f;
                            }
                    }
                    st->align[i] = r;
                }
            }
            log("[chars] costume: " + std::to_string(mapped) + " of " + std::to_string(st->costumeSk.count) + " joints follow Mario's");
            if (mapped == 0)  // (a statue sliding about: said in words a model's author can act on)
                log("[chars] costume: none of its joints has one of Mario's joint names (JointRoot, Spine1, Spine2, Head, ArmL1, ArmL2, HandL, LegL1, LegL2, FootL, and R for L), "
                    "so it won't move with him (docs/MODDING_RIGGING.md)");
            };
            buildRig();
            st->fireActive = false;
            if (st->fire.costume) {
                std::swap(static_cast<Rig&>(*st), st->fire);
                buildRig();
                std::swap(static_cast<Rig&>(*st), st->fire);
            }
            st->tintMode = 0;
        });
        // Mario himself isn't drawn while a costume is on (his calculation, collision, shadow and
        // effects go on): MarioActor::draw draws his body, face and hands. As Spring Mario it draws
        // the Spring model, of which only the coil is left (below): the costume wears it.
        hook("draw__10MarioActorCFv", [this, st](CpuContext& c) {
            if (!st->costumeModel || c.gpr[3] != st->actor) return false;
            if (st->coilData && mMem->read16(st->actor + kPlayerMode) == 5) return false;
            if (ownPowerBody(st->character, mMem->read16(st->actor + kPlayerMode))) return false;  // (Rock Luigi)
            if (st->rockData && st->marioLayout && mMem->read16(st->actor + kPlayerMode) == 13) return false;  // (his helmet, below)
            c.pc = c.lr;
            return true;
        });
        // Ice Mario's body and hands are drawn apart from that, in the translucent pass
        // (MarioActor::drawIndirectModel, only when he is Ice). Under a costume they aren't: the costume
        // itself is the ice (clearIceModel, below), so every character is ice in their own shape.
        hook("drawIndirectModel__10MarioActorCFv", [this, st](CpuContext& c) {
            if (!st->costumeModel || c.gpr[3] != st->actor) return false;
            const int mode = mMem->read16(st->actor + kPlayerMode);
            if (mode != 3 || ownPowerBody(st->character, mode)) return false;
            c.pc = c.lr;
            return true;
        });
        // Bee Mario's collar is fur (FurCtrl, layers drawn in a pass of their own, at Mario's own neck). Under a costume that fur hung in the air where Mario's
        // would be: on a taller character's chest, in front of a shorter one's belly. It isn't drawn.
        hook("drawFur__7FurCtrlFv", [this, st](CpuContext& c) {
            if (!st->costumeModel || !st->actor || !mMem->isMapped(c.gpr[3], 0x40)) return false;
            if (ownPowerBody(st->character, mMem->read16(st->actor + kPlayerMode))) return false;
            // (the fur's actor, its first field, is the Bee model's holder: one of MarioActor's own parts)
            const u32 owner = mMem->read32(c.gpr[3]);
            bool marios = owner == st->actor;
            for (u32 off = 0; off < 0x1100 && !marios && owner; off += 4) marios = mMem->isMapped(st->actor + off, 4) && mMem->read32(st->actor + off) == owner;
            if (std::getenv("G2C_FUR_LOG")) {
                static std::set<u32> said;
                if (said.insert(c.gpr[3]).second) {
                    char m[160];
                    std::snprintf(m, sizeof m, "[chars] fur %08X: %08X %08X %08X %08X (Mario %08X)%s", c.gpr[3], mMem->read32(c.gpr[3]), mMem->read32(c.gpr[3] + 4), mMem->read32(c.gpr[3] + 8), mMem->read32(c.gpr[3] + 12), st->actor, marios ? " Mario's: not drawn" : "");
                    log(m);
                }
            }
            if (!marios) return false;
            c.pc = c.lr;
            return true;
        });
    }
    // Spring Mario is a whole-body model (HopperMario, MarioActor +0xEDC) whose coil is its own
    // material ("Snake_v"). While a costume is on, every other shape of it is hidden, so drawing it
    // over the costume shows just the coil; for Mario and Luigi the shapes hidden that way are shown
    // again (the model data may be the one built for the costume, kept in the stage's file cache).
    hookAfter("initDrawAndModel__10MarioActorFv", [this, st, modelOf](CpuContext&) {
        st->coilData = 0;
        const u32 holder = mMem->isMapped(st->actor + kHopperHolder, 4) ? mMem->read32(st->actor + kHopperHolder) : 0;
        const u32 model = holder ? modelOf(holder) : 0;
        const u32 data = model && mMem->isMapped(model + kModelData, 4) ? mMem->read32(model + kModelData) : 0;
        if (!data || !mMem->isMapped(data + kDataShapeTable, 0x10)) return;
        const bool wear = characterInfo(static_cast<int>(st->character)).costume != nullptr && st->costume;
        const u32 mats = data + kDataMaterialTable;
        const int nMat = mMem->read16(mats + 4), nShape = mMem->read16(data + kDataShapeTable + 4);
        const u32 matNodes = mMem->read32(mats + 8), nameTab = mMem->read32(mats + 0xC), shapes = mMem->read32(data + kDataShapeTable + 8);
        if (nMat <= 0 || nShape <= 0 || !mMem->isMapped(matNodes, nMat * 4u) || !mMem->isMapped(shapes, nShape * 4u) || !mMem->isMapped(nameTab + kNameTabRes, 4)) return;
        const u32 res = mMem->read32(nameTab + kNameTabRes);
        auto matName = [&](u32 mat) {
            for (int i = 0; i < nMat; i++) {
                if (mMem->read32(matNodes + i * 4) != mat || !mMem->isMapped(res + 4 + i * 4, 4)) continue;
                std::string n;
                for (u32 at = res + mMem->read16(res + 4 + i * 4 + 2), q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
                    const char ch = static_cast<char>(mMem->read8(at + q));
                    if (!ch) break;
                    n += ch;
                }
                return n;
            }
            return std::string();
        };
        int changed = 0;
        st->coilOthers.clear();
        for (int i = 0; i < nShape; i++) {
            const u32 shape = mMem->read32(shapes + i * 4);
            if (!mMem->isMapped(shape + kShapeFlags, 4)) continue;
            const u32 flags = mMem->read32(shape + kShapeFlags);
            if (wear) {
                if (matName(mMem->read32(shape + kShapeMaterial)) == "Snake_v") continue;
                st->coilOthers.push_back(shape);
                if (flags & kShapeHidden) continue;  // hidden by the game itself (its face): left to it
                mMem->write32(shape + kShapeFlags, flags | kShapeHidden);
                st->coilHidden.insert(shape);
                changed++;
            } else if (st->coilHidden.erase(shape)) {
                mMem->write32(shape + kShapeFlags, flags & ~kShapeHidden);
                changed++;
            }
        }
        if (wear) st->coilData = data, st->coilModel = model;
        // Rock Mario's shapes hidden for a helmet: shown again when no costume is worn (the same model
        // data may come back from the stage's file cache)
        if (!wear) {
            for (const u32 shape : st->rockHidden)
                if (mMem->isMapped(shape + kShapeFlags, 4)) mMem->write32(shape + kShapeFlags, mMem->read32(shape + kShapeFlags) & ~kShapeHidden);
            st->rockHidden.clear();
        }
        st->rockData = 0;
        if (changed) log(std::string("[chars] Spring model: ") + std::to_string(changed) + (wear ? " shapes hidden, the coil is worn" : " shapes shown again"));
    });

    // The game shows some of the Spring model's parts again (its face: showJoint "Face0"), so they are
    // hidden again each frame before Mario's models are entered for drawing.
    hook("calcViewAndEntry__10MarioActorFv", [this, st](CpuContext& c) {
        if (c.gpr[3] != st->actor) return false;
        if (st->coilData && mMem->read16(st->actor + kPlayerMode) == 5)
            for (const u32 shape : st->coilOthers) mMem->write32(shape + kShapeFlags, mMem->read32(shape + kShapeFlags) | kShapeHidden);
        if (st->rockData && mMem->read16(st->actor + kPlayerMode) == 13)
            for (const u32 shape : st->rockHidden) mMem->write32(shape + kShapeFlags, mMem->read32(shape + kShapeFlags) | kShapeHidden);
        return false;
    });

    // MarioActor::draw also draws Mario's separate head piece (MarioActor +0xF38) after his body:
    // as Spring Mario in a costume, only the Spring model (its coil) is drawn.
    hook("directDraw__9J3DModelXFP8J3DModel", [this, st, modelOf](CpuContext& c) {
        // (and as Rock, with Rock Mario's helmet worn, only his Rock model: the helmet)
        const int mode = st->costumeModel && st->actor ? mMem->read16(st->actor + kPlayerMode) : -1;
        const bool spring = st->coilData && mode == 5 && c.gpr[3] != st->coilModel, rock = st->rockData && mode == 13 && c.gpr[3] != st->source;
        if (!spring && !rock) return false;
        // (as Rock his two hands too: stone fists, over the costume's own hands)
        auto piece = [&](u32 off) {
            const u32 holder = mMem->isMapped(st->actor + off, 4) ? mMem->read32(st->actor + off) : 0;
            return holder && c.gpr[3] == modelOf(holder);
        };
        if (!piece(kHeadPiece) && !(rock && (piece(kHandL) || piece(kHandR)))) return false;
        c.pc = c.lr;
        return true;
    });

    // A Boo look (hasBooLook): the Boo body (a MarioParts made in initTeresaMario, kept at
    // MarioActor +0xE98 -> +0) wears the character's cap, or, below, a crown or nothing.
    hookAfter("initTeresaMario__10MarioActorFv", [this, st, modelOf, setTextures](CpuContext&) {
        if (!hasBooLook(st->character)) return;
        const u32 holder = mMem->isMapped(st->actor + kTeresaHolder, 4) ? mMem->read32(st->actor + kTeresaHolder) : 0;
        const u32 body = holder && mMem->isMapped(holder, 4) ? mMem->read32(holder) : 0;
        const u32 model = body ? modelOf(body) : 0;
        if (!model) return;
        Oval oval;
        const Character ch = st->character;
        const bool princess = (ch == Character::Peach || ch == Character::Daisy || ch == Character::Rosalina) && !st->ladyBoo;
        const int n = setTextures(model, [&](const std::string& name, u32 w, u32 h, std::vector<u8>& d) { return booTexture(ch, princess, name, w, h, d, oval); });
        log("[chars] Boo body in the character's colours: " + std::to_string(n) + " textures");
    });

    // Online co-op (coop_players.cpp): the costume drawn now and its archive; none in Boo mode.
    coopCostume = [this, st](u32& model, std::string& archive) {
        const int mode = st->costumeModel && st->actor && mMem->isMapped(st->actor + kPlayerMode, 2) ? mMem->read16(st->actor + kPlayerMode) : -1;
        model = mode >= 0 && mode != 6 && !ownPowerBody(st->character, mode) ? st->costumeModel : 0;
        archive = model ? st->archive : std::string();
        return model != 0;
    };
    // ... and the other models the look draws now (machine.hpp coopExtraParts)
    coopExtraParts = [this, st](std::vector<std::pair<u32, std::string>>& out) {
        if (!st->actor || !mMem->isMapped(st->actor + kPlayerMode, 2)) return;
        const int mode = mMem->read16(st->actor + kPlayerMode);
        const Character ch = st->character;
        if (mode == 6) {
            if (const char* crown = booCrownOf(ch); crown && st->crownModel) out.push_back({st->crownModel, crown});
            if (st->ladyBooModel) out.push_back({st->ladyBooModel, "Teresa"});  // (puppets: their copy CoopTeresa)
            if (booAccessoryOf(ch) && st->costumeModel) out.push_back({st->costumeModel, st->archive});  // (only its accessory's shapes shown)
        } else if (st->costumeModel && !ownPowerBody(ch, mode)) {
            const bool luigi = characterInfo(static_cast<int>(ch)).luigiBase;
            // (the costume follows the Spring or Rock model, its source, when its skeleton is Mario's)
            if (mode == 5 && st->coilModel) out.push_back({st->coilModel, luigi ? "HopperLuigi" : "HopperMario"});
            if (mode == 13 && st->rockData && st->source && mMem->isMapped(st->source + kModelData, 4) && mMem->read32(st->source + kModelData) == st->rockData)
                out.push_back({st->source, luigi ? "RockLuigi" : "RockMario"});
        }
    };

    hook("__ct__9GameSceneFv", [this, st](CpuContext&) {  // a new scene: the old model is gone
        st->mario = Skeleton{};
        st->source = 0, st->marioBaseValid = false;
        st->coilData = 0, st->coilOthers.clear();
        st->costume = st->costumeModel = 0;
        st->fire = Rig{}, st->fireActive = false;
        st->crown = st->crownModel = 0, st->crownCall = -1;
        st->ladyBoo = st->ladyBooModel = 0, st->ladyBooCall = -1, st->booNow.clear();
        st->booCapValid = false, st->accessoryHidden.clear(), st->starBrk = false;
        st->iceModel = 0, mDrawBuffers.clear(), mClearIce.clear();
        return false;
    });
    hookAfter("__ct__10DrawBufferFP8J3DModel", [this](CpuContext& c) { mDrawBuffers[mMem->read32(c.gpr[3])] = c.gpr[3]; });
    // (the model data may be kept in the stage's file cache for the next scene: back to solid first)
    hook("__dt__9GameSceneFv", [this](CpuContext&) { clearIceModel(0, false); return false; });

    // Every frame, right after J3D has computed the joint matrices (world space, in the model's
    // J3DMtxBuffer) and before the skin is built from them.
    // The costume's joints: each mapped joint takes the matrix of the Mario joint it follows;
    // the others keep their own pose relative to their parent.
    auto poseCostume = [this, st](u32 model) {
        const u32 marioModel = st->source ? st->source : st->mario.model;
        if (!marioModel) return;
        const u32 mbuf = mMem->read32(marioModel + kModelMtxBuffer), cbuf = mMem->read32(model + kModelMtxBuffer);
        if (!mMem->isMapped(mbuf + kMtxBufAnmMtx, 4) || !mMem->isMapped(cbuf + kMtxBufAnmMtx, 4)) return;
        const u32 manm = mMem->read32(mbuf + kMtxBufAnmMtx), canm = mMem->read32(cbuf + kMtxBufAnmMtx);
        const int n = st->costumeSk.count;
        if (!mMem->isMapped(manm, st->mario.count * 0x30u) || !mMem->isMapped(canm, n * 0x30u)) return;
        auto load = [this](u32 a) {
            M34 r;
            for (int i = 0; i < 12; i++) r.m[i / 4][i % 4] = std::bit_cast<float>(mMem->read32(a + i * 4));
            return r;
        };
        std::vector<M34> old(n), out(n);
        for (int i = 0; i < n; i++) old[i] = load(canm + i * 0x30);
        // The costume may be posed before Mario in a frame: his joint matrices are then the last
        // frame's, made with the base matrix he had then (kept in marioBase). They are taken back
        // into his model's own space with that matrix, and the costume is placed with the current
        // one, so it never trails behind him.
        const M34 base = load(marioModel + kModelBaseMtx);
        const M34 toLocal = inverse(st->marioBaseValid ? st->marioBase : base);
        const M34 baseRot = rotationOf(base);
        const Skeleton& cs = st->costumeSk;
        const Skeleton& ms = st->mario;
        struct Applied {
            M34 turn{};
            bool valid = false;
        };
        std::vector<Applied> applied(n);  // the turn each followed costume joint took
        auto marioNow = [&](int k) { return mul(toLocal, load(manm + k * 0x30)); };
        static const bool rootProbe = std::getenv("G2C_CHAR_PROBE") != nullptr;
        if (rootProbe && mMmio.viFrames() % 10 == 0 && ms.count > 2) {
            for (int k = 0; k < 3; k++) {
                const M34 m = marioNow(k);
                const float sx = std::sqrt(m.m[0][0] * m.m[0][0] + m.m[1][0] * m.m[1][0] + m.m[2][0] * m.m[2][0]);
                std::printf("[chars] root vi=%llu %s scale %.2f at %.0f %.0f %.0f\n", static_cast<unsigned long long>(mMmio.viFrames()), ms.names[k].c_str(), sx, m.m[0][3], m.m[1][3], m.m[2][3]);
            }
        }
        // maxTilt: a correction turning the whole pose so Mario's pelvis is at most that far from upright.
        M34 tilt{{{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, 0}}};
        const u32 marioObj = mMem->isMapped(st->actor + 0x584, 4) ? mMem->read32(st->actor + 0x584) : 0;  // MarioActor: Mario*
        // Only in Mario's ordinary moves (jumps and flips, where it keeps a dress from flying up):
        // not while he has a status of his own (Mario::getCurrentStatus: Mario +0x980 -> +0xC, 0
        // without one: hanging from a ledge, climbing, swimming, sliding) and not while an object
        // carries him ("rush", MarioActor +0xE24, MR::isPlayerInRush: a flower vine, a rope, a
        // Launch Star, a cannon), where the body has to lean with what he holds; and not as Spring
        // Mario (the costume wears his coil, which turns with him). (Probe value: status | 0x100 in rush.)
        const bool spring = mMem->isMapped(st->actor + kPlayerMode, 2) && mMem->read16(st->actor + kPlayerMode) == 5;
        const u32 state = marioObj && mMem->isMapped(marioObj + 0x980, 4) ? mMem->read32(marioObj + 0x980) : 0;
        const u32 status = (state && mMem->isMapped(state + 0xC, 4) ? mMem->read32(state + 0xC) : 0) | (mMem->read8(st->actor + 0xE24) ? 0x100u : 0u);
        static const bool statusProbe = std::getenv("G2C_CHAR_PROBE") != nullptr;
        if (statusProbe && status != st->lastStatus) {
            std::printf("[chars] Mario status %u -> %u at vi=%llu\n", st->lastStatus, status, static_cast<unsigned long long>(mMmio.viFrames()));
            st->lastStatus = status;
        }
        // (not on Mario's skeleton layout: the dress goes with the hips and thighs there, so the
        // character turns over in flips and the triple jump's somersault as Mario does)
        if (const float lim = st->marioLayout ? 180.0f : maxTilt(st->character); lim < 180.0f && !spring && status == 0 && st->marioPelvis >= 0 && marioObj && mMem->isMapped(marioObj + 0x1D8, 12)) {
            // Measured in the world against gravity (Mario's flips turn his base matrix as well as
            // his joints): the pelvis's up axis there, and the way up (-Mario's gravity, Mario +0x1D8,
            // what Mario::getGravityVec gives most of the time; it points at a planet's centre).
            const M34 tp = mul(baseRot, mul(rotationOf(marioNow(st->marioPelvis)), inverse(rotationOf(ms.rest[st->marioPelvis]))));
            float g[3];
            for (int r = 0; r < 3; r++) g[r] = -std::bit_cast<float>(mMem->read32(marioObj + 0x1D8 + r * 4));
            const float gl = std::sqrt(g[0] * g[0] + g[1] * g[1] + g[2] * g[2]);
            const float u[3] = {tp.m[0][1], tp.m[1][1], tp.m[2][1]};
            const float ul = std::sqrt(u[0] * u[0] + u[1] * u[1] + u[2] * u[2]);
            const float cosA = gl > 1e-6f && ul > 1e-6f ? (u[0] * g[0] + u[1] * g[1] + u[2] * g[2]) / (gl * ul) : 1.0f;
            const float ang = std::acos(std::clamp(cosA, -1.0f, 1.0f)), maxAng = lim * 3.14159265f / 180.0f;
            float ax[3] = {u[1] * g[2] - u[2] * g[1], u[2] * g[0] - u[0] * g[2], u[0] * g[1] - u[1] * g[0]};  // u x up
            const float al = std::sqrt(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]);
            if (ang > maxAng && al > 1e-6f) {
                for (float& v : ax) v /= al;
                const float t = ang - maxAng, c = std::cos(t), sn = std::sin(t), ic = 1 - c;
                for (int a = 0; a < 3; a++)
                    for (int b = 0; b < 3; b++) tilt.m[a][b] = ic * ax[a] * ax[b] + (a == b ? c : 0);
                tilt.m[0][1] -= sn * ax[2], tilt.m[0][2] += sn * ax[1], tilt.m[1][0] += sn * ax[2];
                tilt.m[1][2] -= sn * ax[0], tilt.m[2][0] -= sn * ax[1], tilt.m[2][1] += sn * ax[0];
                tilt = mul(inverse(baseRot), mul(tilt, baseRot));  // into the model's space
            }
            static const bool tiltProbe = std::getenv("G2C_CHAR_PROBE") != nullptr;
            if (tiltProbe && mMmio.viFrames() % 5 == 0) std::printf("[chars] tilt vi=%llu pelvis %.0f deg from up\n", static_cast<unsigned long long>(mMmio.viFrames()), ang * 57.3f);
        }
        auto turnOf = [&](int k) { return mul(tilt, mul(rotationOf(marioNow(k)), inverse(rotationOf(ms.rest[k])))); };
        // Arm spread (armSpread): a turn about the chest's forward axis, per side, as far as Mario's
        // upper arm hangs below level in his chest's frame.
        M34 spread[2];
        for (int sd = 0; sd < 2; sd++) spread[sd] = M34{{{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, 0}}};
        // (kept for a model on Mario's layout too: it is the body's shape, not the skeleton's. Mario's
        // animations hold his arms out round his belly, which a slim character doesn't have.)
        const float spreadDeg = armSpread(st->character);
        if (spreadDeg != 0 && st->marioChest >= 0) {
            const M34 chest = turnOf(st->marioChest);
            for (int sd = 0; sd < 2; sd++) {
                if (st->marioArm[sd] < 0 || st->marioElbow[sd] < 0) continue;
                const M34 a = marioNow(st->marioArm[sd]), e = marioNow(st->marioElbow[sd]);
                float d[3] = {e.m[0][3] - a.m[0][3], e.m[1][3] - a.m[1][3], e.m[2][3] - a.m[2][3]};
                const float l = std::sqrt(d[0] * d[0] + d[1] * d[1] + d[2] * d[2]);
                if (l < 1e-3f) continue;
                // the arm's downward part in the chest's rest frame (chest^-1 = its transpose)
                const float down = -(chest.m[0][1] * d[0] + chest.m[1][1] * d[1] + chest.m[2][1] * d[2]) / l;
                const float ang = spreadDeg * 3.14159265f / 180.0f * std::clamp(down, 0.0f, 1.0f) * (sd == 0 ? 1.0f : -1.0f);
                M34 rz{{{std::cos(ang), -std::sin(ang), 0, 0}, {std::sin(ang), std::cos(ang), 0, 0}, {0, 0, 1, 0}}};
                spread[sd] = mul(chest, mul(rz, inverse(chest)));
            }
        }
        float carry[3] = {0, 0, 0};  // the pelvis's movement beyond the body's own (model space): the size scales about it
        for (int i = 0; i < n; i++) {
            const int p = cs.parent[i], k = st->map[i];
            if (st->sameSkeleton && k >= 0) {
                out[i] = mul(base, mul(toLocal, load(manm + k * 0x30)));
                continue;
            }
            // Its own bone: the parent's pose times the joint's rest offset.
            M34 pose = p >= 0 && p < i ? mul(out[p], cs.local[i]) : mul(base, cs.rest[i]);
            if (k >= 0 && k < ms.count) {
                // A followed joint turns as Mario's joint has turned from its rest pose (in his
                // model's space): turn = his rotation now x his rest rotation^-1, applied to the
                // costume joint's own rest rotation, then to the base matrix's rotation.
                const M34 now = mul(toLocal, load(manm + k * 0x30));
                M34 turn = turnOf(k);
                const int kp = ms.parent[k];
                if (st->follow[i] < 1.0f && kp >= 0) {
                    // only part of the turn it makes beyond its parent's, on top of the turn the
                    // costume's own parent took (itself maybe only a part)
                    const M34 parentTurn = turnOf(kp);
                    const M34& under = p >= 0 && p < i && applied[p].valid ? applied[p].turn : parentTurn;
                    turn = mul(under, partOfTurn(mul(inverse(parentTurn), turn), st->follow[i]));
                }
                applied[i] = {turn, true};
                const M34 armTurn = !st->armSide.empty() && st->armSide[i] ? mul(spread[st->armSide[i] > 0 ? 0 : 1], turn) : turn;
                const M34 rot = mul(baseRot, mul(armTurn, mul(st->align[i], rotationOf(cs.rest[i]))));
                for (int r = 0; r < 3; r++)
                    for (int c2 = 0; c2 < 3; c2++) pose.m[r][c2] = rot.m[r][c2];
                if (i == st->rootJoint) {
                    // placed on its own: its rest place plus Mario's pelvis's movement, scaled
                    // (the height ratio applies to the body's own movement: crouches, bobs, jumps
                    // drawn into the animation; a movement far beyond that, an animation carrying the
                    // whole body across the scene as the World Map's dive into a galaxy does, about
                    // 1,500 units, is taken 1:1, or the costume was thrown 40% too far, off screen)
                    float t[3], d[3], len = 0;
                    for (int r = 0; r < 3; r++) d[r] = now.m[r][3] - ms.rest[k].m[r][3], len += d[r] * d[r];
                    len = std::sqrt(len);
                    constexpr float kBodyMove = 120;
                    const float scaled = len > kBodyMove ? kBodyMove / len : 1.0f;
                    for (int r = 0; r < 3; r++) t[r] = cs.rest[i].m[r][3] + d[r] + (st->heightRatio - 1) * d[r] * scaled, carry[r] = d[r] * (1 - scaled);
                    for (int r = 0; r < 3; r++) pose.m[r][3] = base.m[r][3] + base.m[r][0] * t[0] + base.m[r][1] * t[1] + base.m[r][2] * t[2];
                }
            }
            if (k < 0 && i < static_cast<int>(st->springChild.size()) && st->springChild[i] > -2) {
                // Hair: where the head carries the tip now (rigid), and where it has got to (a damped
                // spring that also sags a little along Mario's gravity); the joint turns towards it.
                float bone[3];
                const int ch = st->springChild[i];
                if (ch >= 0) {
                    for (int r = 0; r < 3; r++) bone[r] = cs.local[ch].m[r][3];
                } else {
                    for (int r = 0; r < 3; r++) bone[r] = cs.local[i].m[r][3];  // a chain's end: as long as the link above it
                }
                float joint[3], tip[3];
                for (int r = 0; r < 3; r++) {
                    joint[r] = pose.m[r][3];
                    tip[r] = pose.m[r][3] + pose.m[r][0] * bone[0] + pose.m[r][1] * bone[1] + pose.m[r][2] * bone[2];
                }
                auto& sp = st->spring[i];
                float jump = 0;
                for (int r = 0; r < 3; r++) jump += (tip[r] - sp[r]) * (tip[r] - sp[r]);
                if (!st->springLive[i] || jump > 150.0f * 150.0f) {  // first frame, or carried far at once (a warp): start at rest
                    for (int r = 0; r < 3; r++) sp[r] = tip[r], sp[3 + r] = 0;
                    st->springLive[i] = true;
                }
                float g[3] = {0, -1, 0};
                if (marioObj && mMem->isMapped(marioObj + 0x1D8, 12))
                    for (int r = 0; r < 3; r++) g[r] = std::bit_cast<float>(mMem->read32(marioObj + 0x1D8 + r * 4));
                constexpr float kStiff = 0.22f, kDamp = 0.72f, kSag = 0.35f;
                for (int r = 0; r < 3; r++) {
                    sp[3 + r] = (sp[3 + r] + (tip[r] - sp[r]) * kStiff + g[r] * kSag) * kDamp;
                    sp[r] += sp[3 + r];
                }
                // kept at the bone's length from the joint
                float d[3], want[3], len = 0, bl = 0;
                for (int r = 0; r < 3; r++) d[r] = sp[r] - joint[r], want[r] = tip[r] - joint[r], len += d[r] * d[r], bl += want[r] * want[r];
                len = std::sqrt(len), bl = std::sqrt(bl);
                if (len > 1e-4f && bl > 1e-4f)
                    for (int r = 0; r < 3; r++) sp[r] = joint[r] + d[r] / len * bl;
                for (int r = 0; r < 3; r++) d[r] = sp[r] - joint[r];
                const M34 turn = turnBetween(want, d, 1.0f);  // at most about 57 degrees from where the head holds it
                const M34 rot = mul(turn, rotationOf(pose));
                for (int r = 0; r < 3; r++)
                    for (int c2 = 0; c2 < 3; c2++) pose.m[r][c2] = rot.m[r][c2];
            }
            out[i] = pose;
        }
        static const bool heights = std::getenv("G2C_CHAR_PROBE") != nullptr;
        if (heights && mMmio.viFrames() % 25 == 0) {  // testing: joint heights above the base
            const M34 inv = inverse(base);
            std::string line = "[chars] costume heights vi=" + std::to_string(mMmio.viFrames());
            for (int i = 0; i < n; i++) {
                const M34 l = mul(inv, out[i]);
                char buf[64];
                std::snprintf(buf, sizeof buf, " %s=%.0f", cs.names[i].c_str(), l.m[1][3]);
                line += buf;
            }
            std::printf("%s\n", line.c_str());
        }
        static const bool scaleProbe = std::getenv("G2C_CHAR_PROBE") != nullptr;
        if (scaleProbe && mMmio.viFrames() % 25 == 0)
            std::printf("[chars] Mario base scale vi=%llu %.3f %.3f %.3f\n", static_cast<unsigned long long>(mMmio.viFrames()), mMem->read_f32(marioModel + 0x18),
                        mMem->read_f32(marioModel + 0x1C), mMem->read_f32(marioModel + 0x20));
        const CharacterInfo& sizeOf = characterInfo(static_cast<int>(st->character));
        // the mods model's own size when that model is worn (it is rarely the disc's size)
        const float size = sizeOf.modCostume && sizeOf.modSize > 0 && st->archive == sizeOf.modCostume ? sizeOf.modSize : sizeOf.costumeSize;
        if (size != 1.0f) {  // scaled about the base matrix (the feet stay on the ground)
            const float s3[3] = {size, size, size};
            M34 pivot = base;
            for (int r = 0; r < 3; r++) pivot.m[r][3] += base.m[r][0] * carry[0] + base.m[r][1] * carry[1] + base.m[r][2] * carry[2];
            const M34 grow = mul(scaled(pivot, s3), inverse(pivot));
            for (M34& m : out) m = mul(grow, m);
        }
        for (int i = 0; i < n; i++)
            for (int k = 0; k < 12; k++) mMem->write32(canm + i * 0x30 + k * 4, std::bit_cast<u32>(out[i].m[k / 4][k % 4]));
        const u32 flags = mMem->read32(cbuf + kMtxBufScaleFlags);
        if (mMem->isMapped(flags, n))
            for (int i = 0; i < n; i++) mMem->write8(flags + i, 0);
    };
    // First person: MarioFpView::start .. close / forceClose (the state that starts and ends the
    // subjective camera).
    auto fpView = std::make_shared<bool>(false);
    hook("start__11MarioFpViewFv", [fpView](CpuContext&) { *fpView = true; return false; });
    hook("close__11MarioFpViewFv", [fpView](CpuContext&) { *fpView = false; return false; });
    hook("forceClose__11MarioFpViewFv", [fpView](CpuContext&) { *fpView = false; return false; });
    hook("__ct__9GameSceneFv", [fpView](CpuContext&) { *fpView = false; return false; });
    hook("calcAnmMtx__8J3DModelFv", [st](CpuContext& c) {
        st->calcModel = c.gpr[3];
        return false;
    });
    // A model drawn as nothing: every joint matrix zero.
    auto hideAll = [this, st](u32 model) {
        const u32 buf = mMem->read32(model + kModelMtxBuffer);
        const u32 anm = mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
        const u32 n = static_cast<u32>(st->costumeSk.count);
        if (anm && mMem->isMapped(anm, n * 0x30))
            for (u32 k = 0; k < n * 12; k++) mMem->write32(anm + k * 4, 0);
    };
    // The costume's shapes not of a Boo accessory's materials hidden while it is worn (acc), shown
    // again after (the model data's own J3DShape flags).
    auto accessoryShapes = [this, st](const BooAccessory* acc) {
        if (!acc && st->accessoryHidden.empty()) return;
        const u32 data = mMem->isMapped(st->costumeModel + kModelData, 4) ? mMem->read32(st->costumeModel + kModelData) : 0;
        if (!data || !mMem->isMapped(data + kDataShapeTable, 0x10)) return;
        const u32 mats = data + kDataMaterialTable;
        const int nMat = mMem->read16(mats + 4), nShape = mMem->read16(data + kDataShapeTable + 4);
        const u32 matNodes = mMem->read32(mats + 8), nameTab = mMem->read32(mats + 0xC), shapes = mMem->read32(data + kDataShapeTable + 8);
        if (nMat <= 0 || nShape <= 0 || !mMem->isMapped(matNodes, nMat * 4u) || !mMem->isMapped(shapes, nShape * 4u) || !mMem->isMapped(nameTab + kNameTabRes, 4)) return;
        const u32 res = mMem->read32(nameTab + kNameTabRes);
        auto matName = [&](u32 mat) {
            for (int i = 0; i < nMat; i++) {
                if (mMem->read32(matNodes + i * 4) != mat || !mMem->isMapped(res + 4 + i * 4, 4)) continue;
                std::string nm;
                for (u32 at = res + mMem->read16(res + 4 + i * 4 + 2), q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
                    const char ch = static_cast<char>(mMem->read8(at + q));
                    if (!ch) break;
                    nm += ch;
                }
                return nm;
            }
            return std::string();
        };
        for (int i = 0; i < nShape; i++) {
            const u32 shape = mMem->read32(shapes + i * 4);
            if (!mMem->isMapped(shape + kShapeFlags, 4)) continue;
            const u32 flags = mMem->read32(shape + kShapeFlags);
            if (acc) {
                const std::string nm = matName(mMem->read32(shape + kShapeMaterial));
                const bool keep = nm == acc->materials[0] || (acc->materials[1] && nm == acc->materials[1]);
                if (!keep && !(flags & kShapeHidden)) {
                    mMem->write32(shape + kShapeFlags, flags | kShapeHidden);
                    st->accessoryHidden.insert(shape);
                }
            } else if (st->accessoryHidden.erase(shape)) {
                mMem->write32(shape + kShapeFlags, flags & ~kShapeHidden);
            }
        }
        if (!acc) st->accessoryHidden.clear();
    };
    // The accessory's joint placed on the Boo's cap: cap x offset x scale x (the joint's rest turn) x
    // (minus its centre); every other joint collapsed to that place (no area: nothing drawn).
    auto poseAccessory = [this, st](u32 model, const BooAccessory& acc) {
        const int j = static_cast<int>(std::find(st->costumeSk.names.begin(), st->costumeSk.names.end(), acc.joint) - st->costumeSk.names.begin());
        const int n = st->costumeSk.count;
        if (j >= n || static_cast<int>(st->costumeSk.rest.size()) <= j) return false;
        const u32 buf = mMem->read32(model + kModelMtxBuffer);
        const u32 anm = mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
        if (!anm || !mMem->isMapped(anm, n * 0x30u)) return false;
        const M34 off{{{1, 0, 0, acc.offset[0]}, {0, 1, 0, acc.offset[1]}, {0, 0, 1, acc.offset[2]}}};
        const M34 sc{{{acc.scale, 0, 0, 0}, {0, acc.scale, 0, 0}, {0, 0, acc.scale, 0}}};
        const M34 back{{{1, 0, 0, -acc.centre[0]}, {0, 1, 0, -acc.centre[1]}, {0, 0, 1, -acc.centre[2]}}};
        const M34 w = mul(mul(mul(st->booCap, off), sc), mul(rotationOf(st->costumeSk.rest[j]), back));
        if (static u64 told = 0; std::getenv("G2C_CHAR_PROBE") && mMmio.viFrames() - told > 120) {
            told = mMmio.viFrames();
            char m[200];
            std::snprintf(m, sizeof m, "[chars] Boo accessory joint %d (%s): at %.1f %.1f %.1f, cap at %.1f %.1f %.1f", j, acc.joint, w.m[0][3], w.m[1][3], w.m[2][3],
                          st->booCap.m[0][3], st->booCap.m[1][3], st->booCap.m[2][3]);
            log(m);
        }
        M34 none = w;
        for (int r = 0; r < 3; r++)
            for (int c = 0; c < 3; c++) none.m[r][c] = 0;
        for (int i = 0; i < n; i++) {
            const M34& m = i == j ? w : none;
            for (int k = 0; k < 12; k++) mMem->write32(anm + i * 0x30 + k * 4, std::bit_cast<u32>(m.m[k / 4][k % 4]));
        }
        const u32 flags = mMem->read32(buf + kMtxBufScaleFlags);
        if (mMem->isMapped(flags, n))
            for (int i = 0; i < n; i++) mMem->write8(flags + i, 0);
        return true;
    };
    auto rockHelmet = [this, st, setTextures](u32 model) {
        const u32 src = st->source;
        if (!src || src == st->mario.model || !mMem->isMapped(src + kModelData, 4)) return;
        const u32 data = mMem->read32(src + kModelData);
        if (data != st->rockData) {  // its shapes but the helmet's hidden, its M painted out
            if (!mMem->isMapped(data + kDataShapeTable, 0x10)) return;
            const u32 mats = data + kDataMaterialTable;
            const int nMat = mMem->read16(mats + 4), nShape = mMem->read16(data + kDataShapeTable + 4);
            const u32 matNodes = mMem->read32(mats + 8), nameTab = mMem->read32(mats + 0xC), shapes = mMem->read32(data + kDataShapeTable + 8);
            if (nMat <= 0 || nShape <= 0 || !mMem->isMapped(matNodes, nMat * 4u) || !mMem->isMapped(shapes, nShape * 4u) || !mMem->isMapped(nameTab + kNameTabRes, 4)) return;
            const u32 res = mMem->read32(nameTab + kNameTabRes);
            bool helmet = false;
            std::vector<u32> others;
            for (int i = 0; i < nShape; i++) {
                const u32 shape = mMem->read32(shapes + i * 4);
                if (!mMem->isMapped(shape + kShapeFlags, 4)) continue;
                const u32 mat = mMem->read32(shape + kShapeMaterial);
                std::string nm;
                for (int k = 0; k < nMat; k++)
                    if (mMem->read32(matNodes + k * 4) == mat && mMem->isMapped(res + 4 + k * 4, 4))
                        for (u32 at = res + mMem->read16(res + 4 + k * 4 + 2), q = 0; q < 32 && mMem->isMapped(at + q, 1); q++) {
                            const char ch = static_cast<char>(mMem->read8(at + q));
                            if (!ch) break;
                            nm += ch;
                        }
                if (nm == "Cap_v") helmet = true;
                else others.push_back(shape);
            }
            if (!helmet) return;  // not Rock Mario's model
            for (const u32 shape : others) {
                const u32 flags = mMem->read32(shape + kShapeFlags);
                if (flags & kShapeHidden) continue;
                mMem->write32(shape + kShapeFlags, flags | kShapeHidden);
                st->rockHidden.insert(shape);
            }
            setTextures(src, [](const std::string& name, u32 w, u32 h, std::vector<u8>& d) {
                if (name.find("Cap") == std::string::npos) return false;
                cmprRepaint(d.data(), w, h, [](u32 x, u32 y, u32 px) {  // the M and its white oval: stone
                    const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
                    const float mx = std::max({r, g, b}), mn = std::min({r, g, b});
                    return mx > 0.72f || (mx > 0.2f && (mx - mn) / mx > 0.45f) ? stonePixel(x, y, 0.9f, chA(px)) : px;
                });
                return true;
            }, true);
            st->rockData = data;
            log("[chars] Rock Mario's helmet worn: " + std::to_string(others.size()) + " shapes hidden");
        }
        // its Cap0 joint on the costume's Cap0
        const auto mi = std::find(st->mario.names.begin(), st->mario.names.end(), "Cap0");
        const auto ci = std::find(st->costumeSk.names.begin(), st->costumeSk.names.end(), "Cap0");
        if (mi == st->mario.names.end() || ci == st->costumeSk.names.end()) return;
        const u32 sbuf = mMem->read32(src + kModelMtxBuffer), cbuf = mMem->read32(model + kModelMtxBuffer);
        const u32 sanm = mMem->isMapped(sbuf + kMtxBufAnmMtx, 4) ? mMem->read32(sbuf + kMtxBufAnmMtx) : 0;
        const u32 canm = mMem->isMapped(cbuf + kMtxBufAnmMtx, 4) ? mMem->read32(cbuf + kMtxBufAnmMtx) : 0;
        const u32 sj = static_cast<u32>(mi - st->mario.names.begin()), cj = static_cast<u32>(ci - st->costumeSk.names.begin());
        if (!sanm || !canm || !mMem->isMapped(sanm + sj * 0x30, 0x30) || !mMem->isMapped(canm + cj * 0x30, 0x30)) return;
        // sized and placed for the character's head, from its model (its Head joint's vertices in Cap0's
        // space: tools bdlpos): the helmet (Mario's Cap0 space: x -32..31, y -14..58, z -35..40, his face
        // reaching z 43) as wide as the head, its rim at the head's bottom, its front 3 units behind the
        // face's (these faces sit further back than Mario's: unmoved, the helmet's front covered them)
        float scale = 1.0f, d[3] = {0, 0, 0};
        switch (st->character) {
        case Character::Wario: scale = 1.32f, d[1] = 2.0f, d[2] = -9.0f; break;  // (over his big cap)
        case Character::Waluigi: scale = 0.85f, d[1] = 2.0f, d[2] = -6.0f; break;
        case Character::Peach: scale = 1.0f, d[1] = 8.0f, d[2] = -20.0f; break;  // (above her eyes: her bangs reach forward)
        case Character::Rosalina: scale = 1.15f, d[1] = 6.0f, d[2] = -22.0f; break;
        case Character::Daisy: scale = 0.85f, d[1] = 4.0f, d[2] = -17.0f; break;
        case Character::PrincessLuigi: scale = 0.87f, d[1] = -7.1f, d[2] = -14.8f; break;
        default: break;
        }
        M34 cap;
        for (int k = 0; k < 12; k++) cap.m[k / 4][k % 4] = mMem->read_f32(canm + cj * 0x30 + k * 4);
        const M34 adj{{{scale, 0, 0, d[0]}, {0, scale, 0, d[1]}, {0, 0, scale, d[2]}}};
        st->rockJoint = static_cast<int>(sj);
        if (st->rockMarioValid) st->rockRel = mul(inverse(st->rockMarioCap), mul(cap, adj)), st->rockRelValid = true;
        (void)sanm;
    };
    // Vanishing as a Boo (a spin): Mario's Boo fades by its colour animation's frame (MarioTeresa, 0
    // solid up to 8 faint). brkOf: an actor's BrkPlayer (its frame at +kBrkFrame), 0 when none.
    auto brkOf = [this](u32 actor) -> u32 {
        const u32 mm = actor && mMem->isMapped(actor + kActorModelManager, 4) ? mMem->read32(actor + kActorModelManager) : 0;
        const u32 brk = mm && mMem->isMapped(mm + kMmBrk, 4) ? mMem->read32(mm + kMmBrk) : 0;
        return brk && mMem->isMapped(brk + kBrkFrame, 4) ? brk : 0;
    };
    auto booFade = [this, st, brkOf]() -> float {
        if (!st->actor || !mMem->isMapped(st->actor + kPlayerMode, 2) || mMem->read16(st->actor + kPlayerMode) != 6) return 0.0f;
        const u32 holder = mMem->isMapped(st->actor + kTeresaHolder, 4) ? mMem->read32(st->actor + kTeresaHolder) : 0;
        const u32 brk = brkOf(holder && mMem->isMapped(holder, 4) ? mMem->read32(holder) : 0);
        return brk ? std::clamp(mMem->read_f32(brk + kBrkFrame), 0.0f, 9.0f) : 0.0f;
    };
    hookAfter("calcAnmMtx__8J3DModelFv", [this, st, probe, poseCostume, paintCostume, modelOf, fpView, hideAll, accessoryShapes, poseAccessory, readSkeleton, setTextures, rockHelmet, brkOf, booFade](CpuContext&) {
        const u32 model = st->calcModel;
        // The Boo (hasBooLook): its cap and moustache hidden for some characters (each joint's turn
        // and size taken away, so its skin shrinks to the joint), and the crown placed on its cap joint.
        if (model && hasBooLook(st->character) && st->actor) {
            const u32 holder = mMem->isMapped(st->actor + kTeresaHolder, 4) ? mMem->read32(st->actor + kTeresaHolder) : 0;
            const u32 body = holder && mMem->isMapped(holder, 4) ? mMem->read32(holder) : 0;
            if (body && model == modelOf(body)) {
                const u32 buf = mMem->read32(model + kModelMtxBuffer);
                const u32 anm = mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
                constexpr u32 kCap = 7, kHige[4] = {11, 12, 13, 14};  // TeresaMario / TeresaLuigi joints
                if (anm && mMem->isMapped(anm, 19 * 0x30)) {
                    auto shrink = [this, anm](u32 j) {
                        for (int r = 0; r < 3; r++)
                            for (int k = 0; k < 3; k++) mMem->write32(anm + j * 0x30 + (r * 4 + k) * 4, 0);
                    };
                    float cap[12];
                    for (int i = 0; i < 12; i++) cap[i] = mMem->read_f32(anm + kCap * 0x30 + i * 4);
                    for (int i = 0; i < 12; i++) st->booCap.m[i / 4][i % 4] = cap[i];
                    st->booCapValid = true;
                    // a princess's Boo is the Boo enemy (below): Mario's Boo's joints kept for it, then all collapsed
                    if (st->ladyBoo) {
                        if (st->booSk.model != model) readSkeleton(model, st->booSk);
                        st->booNow.resize(19);
                        for (u32 j = 0; j < 19; j++)
                            for (int i = 0; i < 12; i++) st->booNow[j].m[i / 4][i % 4] = mMem->read_f32(anm + j * 0x30 + i * 4);
                    }
                    if (booWithoutCap(st->character)) shrink(kCap);
                    if (booWithoutMoustache(st->character))
                        for (u32 j : kHige) shrink(j);
                    if (booOwnFace(st->character)) {  // (their own brows instead: the Boo's, MayuL and MayuR, hidden)
                        shrink(15);
                        shrink(16);
                    }
                    // Wario's big round nose, Waluigi's long thin one: the Boo's nose joint scaled (its
                    // own x points forward out of the face, y across, z down; the nose starts at the joint)
                    if (st->character == Character::Wario || st->character == Character::Waluigi) {
                        constexpr u32 kNose = 17;
                        // (from the front the length doesn't show: Waluigi's is narrow and droops long downwards)
                        const bool wario = st->character == Character::Wario;
                        const float k[3] = {wario ? 1.25f : 1.7f, wario ? 1.4f : 0.6f, wario ? 1.4f : 1.45f};
                        for (int c = 0; c < 3; c++)
                            for (int r = 0; r < 3; r++) {
                                const u32 at = anm + kNose * 0x30 + (r * 4 + c) * 4;
                                mMem->write32(at, std::bit_cast<u32>(mMem->read_f32(at) * k[c]));
                            }
                    }
                    if (st->crown) {
                        constexpr float kUp = 4, kSize = 1.7f;
                        for (int r = 0; r < 3; r++) {
                            for (int k = 0; k < 3; k++) mMem->write32(kCrownMtx + (r * 4 + k) * 4, std::bit_cast<u32>(cap[r * 4 + k] * kSize));
                            mMem->write32(kCrownMtx + (r * 4 + 3) * 4, std::bit_cast<u32>(cap[r * 4 + 3] + cap[r * 4 + 1] * kUp));
                        }
                    }
                    if (st->ladyBoo)  // (the princess's Boo is drawn instead: Mario's collapsed, joint by joint, where it is)
                        for (u32 j = 0; j < 19; j++)
                            for (int r = 0; r < 3; r++)
                                for (int k = 0; k < 3; k++) mMem->write32(anm + j * 0x30 + (r * 4 + k) * 4, 0);
                }
            }
        }
        // A princess's Boo: in Boo mode each of its joints takes the turn Mario's Boo's joint of the same
        // name has from its rest pose (the two bodies set on each other at SklRoot); else nothing drawn.
        if (model && st->ladyBoo && st->actor) {
            if (!st->ladyBooModel) {
                st->ladyBooModel = modelOf(st->ladyBoo);
                // her face on the copy (ladyBooFace): a thin brow in her hair's colour, eyeliner, lashes,
                // sparkles, eyeshadow and blush
                const Character ch = st->character;
                const int m = st->ladyBooModel ? setTextures(st->ladyBooModel, [&](const std::string& name, u32 w, u32 h, std::vector<u8>& d) { return ladyBooTexture(ch, name, w, h, d); }, true) : 0;
                log("[chars] the princess's Boo made up: " + std::to_string(m) + " textures");
            }
            if (model == st->ladyBooModel) {
                const u32 buf = mMem->read32(model + kModelMtxBuffer);
                const u32 anm = mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
                if (st->ladySk.model != model) readSkeleton(model, st->ladySk);
                const int n = st->ladySk.count;
                if (!anm || n <= 0 || !mMem->isMapped(anm, n * 0x30u)) return;
                const int mode = mMem->isMapped(st->actor + kPlayerMode, 2) ? mMem->read16(st->actor + kPlayerMode) : 0;
                // vanishing: Mario's Boo's fade on hers, the same frame of its Erase (0 solid, 9 gone)
                if (const u32 ladyBrk = brkOf(st->ladyBoo)) {
                    const float fade = booFade();
                    mMem->write32(ladyBrk + kBrkFrame, std::bit_cast<u32>(fade));
                    st->ladyFadeMax = std::max(st->ladyFadeMax, fade);
                    if ((fade > 0) != st->ladyFaded) {
                        st->ladyFaded = fade > 0;
                        log(fade > 0 ? std::string("[chars] the princess's Boo fading") : "[chars] the princess's Boo solid again (faded to frame " + std::to_string(st->ladyFadeMax) + ")");
                        if (fade <= 0) st->ladyFadeMax = 0;
                    }
                }
                auto idx = [](const Skeleton& sk, const std::string& nm) {
                    const auto it = std::find(sk.names.begin(), sk.names.end(), nm);
                    return it == sk.names.end() ? -1 : static_cast<int>(it - sk.names.begin());
                };
                const int bs = idx(st->booSk, "SklRoot"), ls = idx(st->ladySk, "SklRoot");
                const bool show = mode == 6 && !*fpView && bs >= 0 && ls >= 0 && static_cast<int>(st->booNow.size()) >= st->booSk.count &&
                                  static_cast<int>(st->booSk.rest.size()) == st->booSk.count && static_cast<int>(st->ladySk.rest.size()) == n;
                for (int j = 0; j < n; j++) {
                    M34 m{};
                    const int b = show ? idx(st->booSk, st->ladySk.names[j]) : -1;
                    if (b >= 0) {
                        M34 shift{{{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, 0}}};
                        for (int r = 0; r < 3; r++) shift.m[r][3] = st->booSk.rest[bs].m[r][3] - st->ladySk.rest[ls].m[r][3];
                        m = mul(mul(st->booNow[b], inverse(st->booSk.rest[b])), mul(shift, st->ladySk.rest[j]));
                    } else if (show) {
                        m = st->booNow[bs];
                        for (int r = 0; r < 3; r++)
                            for (int c = 0; c < 3; c++) m.m[r][c] = 0;
                    }
                    for (int k = 0; k < 12; k++) mMem->write32(anm + j * 0x30 + k * 4, std::bit_cast<u32>(m.m[k / 4][k % 4]));
                }
                return;
            }
        }
        if (model && st->crown) {
            if (!st->crownModel) st->crownModel = modelOf(st->crown);
            if (model == st->crownModel) {
                // shown only as a Boo, and not past half its fade when it vanishes (no colour animation of its own)
                const int mode = mMem->isMapped(st->actor + kPlayerMode, 2) && booFade() <= kBooFadeHide ? mMem->read16(st->actor + kPlayerMode) : 0;
                const u32 buf = mMem->read32(model + kModelMtxBuffer);
                const u32 anm = mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
                const u32 data = mMem->read32(model + kModelData);
                const u32 joints = mMem->isMapped(data + kDataJointTree + kTreeJointNum, 2) ? std::min<u32>(mMem->read16(data + kDataJointTree + kTreeJointNum), 8) : 1;
                if (!anm || !mMem->isMapped(anm, joints * 0x30)) return;
                if (mode != 6) {
                    for (u32 k = 0; k < joints * 12; k++) mMem->write32(anm + k * 4, 0);
                    st->hairLive = false;
                    return;
                }
                if (joints < 2) return;
                // the long hair (joint 1) swings: it trails behind as the Boo moves and sways as it speeds up,
                // turns or stops, on a damped spring, in the crown's own axes
                auto get = [&](u32 j) { M34 m; for (int i = 0; i < 12; i++) m.m[i / 4][i % 4] = mMem->read_f32(anm + j * 0x30 + i * 4); return m; };
                const M34 root = get(0);
                float pos[3], ax[3][3];
                for (int i = 0; i < 3; i++) pos[i] = root.m[i][3];
                for (int c = 0; c < 3; c++) {  // its axes, unit length (it is the Boo's size times 1.7)
                    const float len = std::max(1e-6f, std::sqrt(root.m[0][c] * root.m[0][c] + root.m[1][c] * root.m[1][c] + root.m[2][c] * root.m[2][c]));
                    for (int i = 0; i < 3; i++) ax[c][i] = root.m[i][c] / len;
                }
                float vel[3] = {}, acc[3] = {};
                if (st->hairLive)
                    for (int i = 0; i < 3; i++) vel[i] = pos[i] - st->hairLast[i], acc[i] = vel[i] - st->hairVel[i];
                if (!st->hairLive) st->hairTurn[0] = st->hairTurn[1] = st->hairSpin[0] = st->hairSpin[1] = 0;
                for (int i = 0; i < 3; i++) st->hairLast[i] = pos[i], st->hairVel[i] = vel[i];
                st->hairLive = true;
                auto along = [&](const float* v, int c) { return v[0] * ax[c][0] + v[1] * ax[c][1] + v[2] * ax[c][2]; };
                // (a jump in place, a warp: no swing from it)
                const float speed = std::sqrt(vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]);
                const bool jump = speed > 60.0f;
                constexpr float kSpring = 0.06f, kDamp = 0.18f, kTrail = 0.010f, kKick = 0.05f;
                // (Daisy's short bob less: turned as far as the long hair, its ends lift off the Boo's back)
                const float reach = st->character == Character::Daisy ? 0.4f : 1.0f, kMax = 0.6f * reach;
                // back (+x turn) as it goes forward, to the other side as it goes sideways
                const float push[2] = {jump ? 0.0f : reach * (kTrail * along(vel, 2) + kKick * along(acc, 2)), jump ? 0.0f : -reach * (kTrail * along(vel, 0) + kKick * along(acc, 0))};
                for (int k = 0; k < 2; k++) {
                    st->hairSpin[k] += -kSpring * st->hairTurn[k] - kDamp * st->hairSpin[k] + kSpring * push[k];
                    st->hairTurn[k] = std::clamp(st->hairTurn[k] + st->hairSpin[k], -kMax, kMax);
                }
                const float cx = std::cos(st->hairTurn[0]), sx = std::sin(st->hairTurn[0]), cz = std::cos(st->hairTurn[1]), sz = std::sin(st->hairTurn[1]);
                const M34 turn = mul(M34{{{1, 0, 0, 0}, {0, cx, -sx, 0}, {0, sx, cx, 0}}}, M34{{{cz, -sz, 0, 0}, {sz, cz, 0, 0}, {0, 0, 1, 0}}});
                const M34 hair = mul(get(1), turn);
                for (int i = 0; i < 12; i++) mMem->write32(anm + 0x30 + i * 4, std::bit_cast<u32>(hair.m[i / 4][i % 4]));
                return;
            }
        }
        if (model && model == st->fire.costumeModel) {
            // the outfit not worn: every joint matrix zero, so nothing of it is drawn
            const u32 buf = mMem->read32(model + kModelMtxBuffer);
            const u32 anm = mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
            const u32 n = static_cast<u32>(st->fire.costumeSk.count);
            if (anm && mMem->isMapped(anm, n * 0x30))
                for (u32 k = 0; k < n * 12; k++) mMem->write32(anm + k * 4, 0);
            return;
        }
        if (model && model == st->costumeModel) {
            const int mode = mMem->isMapped(st->actor + kPlayerMode, 2) ? mMem->read16(st->actor + kPlayerMode) : 0;
            // Not drawn when the game wouldn't draw Mario: his model hidden (LiveActor +0x74,
            // MR::isHiddenModel), MarioActor::isAllHidden (+0x769, +0x76A, +0x76B: inside Rock
            // Mario's boulder, some cutscenes), or what MarioActor::draw itself checks off Yoshi
            // (+0xF40 -> first byte, +0x56E). And as a Boo look's Boo, the game's Boo is shown instead.
            // In first person (MarioFpView, below) the camera sits in Mario's head: a costume, taller
            // and wider than him, would fill the view, so it isn't drawn.
            const u32 a = st->actor;
            // A Boo accessory: the costume shows only those parts, on the Boo's cap joint.
            const BooAccessory* acc = mode == 6 ? booAccessoryOf(st->character) : nullptr;
            accessoryShapes(acc);
            if (acc) {
                if (st->tintMode != 0) st->tintMode = 0, paintCostume(0, true);  // the accessory in its own colours
                if (*fpView || !st->booCapValid || booFade() > kBooFadeHide || !poseAccessory(model, *acc)) hideAll(model);  // (vanished: as the crown)
                return;
            }
            // (as Boo, +0x76B hides Mario's body for the game's Boo model; a costume without a Boo look
            // is the ghost itself, tinted, so that flag doesn't hide it then)
            const bool booCostume = mode == 6 && !hasBooLook(st->character);
            bool hidden = *fpView || mMem->read8(a + 0x74) || mMem->read8(a + 0x769) || mMem->read8(a + 0x76A) || (mMem->read8(a + 0x76B) && !booCostume);
            if (!hidden && mode != 10) {
                const u32 f40 = mMem->read32(a + 0xF40);
                hidden = (f40 && mMem->isMapped(f40, 1) && mMem->read8(f40)) || mMem->read8(a + 0x56E);
            }
            if (probe && hidden && mMmio.viFrames() % 25 == 0) {
                const u32 f40 = mMem->read32(a + 0xF40);
                std::printf("[chars] costume hidden vi=%llu fp=%d 74=%d 769=%d 76A=%d 76B=%d f40=%d 56E=%d\n", static_cast<unsigned long long>(mMmio.viFrames()), *fpView ? 1 : 0,
                            mMem->read8(a + 0x74), mMem->read8(a + 0x769), mMem->read8(a + 0x76A), mMem->read8(a + 0x76B),
                            f40 && mMem->isMapped(f40, 1) ? mMem->read8(f40) : -1, mMem->read8(a + 0x56E));
            }
            if (hidden || (mode == 6 && hasBooLook(st->character)) || ownPowerBody(st->character, mode)) {
                const u32 buf = mMem->read32(model + kModelMtxBuffer);
                const u32 anm = mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
                const u32 n = static_cast<u32>(st->costumeSk.count);
                if (anm && mMem->isMapped(anm, n * 0x30))
                    for (u32 k = 0; k < n * 12; k++) mMem->write32(anm + k * 4, 0);
                return;
            }
            // a Fire Flower with a fire outfit: that outfit is worn (the two rigs change places)
            if (st->fire.costumeModel && (mode == 2) != st->fireActive) {
                std::swap(static_cast<Rig&>(*st), st->fire);
                st->fireActive = !st->fireActive;
                st->tintMode = -1;  // the outfit now worn gets the right tint (or none)
                log(std::string("[chars] ") + (st->fireActive ? "fire outfit on" : "fire outfit off"));
                return;  // posed from the next frame
            }
            // a power-up taken or lost: the costume's tint follows Mario's player mode
            // (Rainbow Star, mode 1: kRainbowKey + a step of the colour cycle, 6 steps a second)
            int tintKey = tintOf(mode) && !(mode == 2 && st->fireActive) ? mode : 0;
            if (mode == 1) tintKey = st->starBrk ? 0 : kRainbowKey + static_cast<int>((mMmio.viFrames() / 10) % 12);
            if ((mode == 6 && booAccessoryOf(st->character)) || ownPowerBody(st->character, mode)) tintKey = 0;  // its own colours / not drawn
            // Ice: the costume clear ice (another model, as Peach's fire outfit, back as it came)
            if (const u32 ice = mode == 3 ? st->costumeModel : 0; ice != st->iceModel) {
                if (st->iceModel) clearIceModel(st->iceModel, false);
                st->iceModel = ice && clearIceModel(ice, true) ? ice : 0;
            }
            if (tintKey != st->tintMode) {
                const bool cycle = tintKey >= kRainbowKey && st->tintMode >= kRainbowKey;
                st->tintMode = tintKey;
                const auto t0 = std::chrono::steady_clock::now();
                const int n = paintCostume(tintKey, true);
                if (!cycle || probe)
                    log("[chars] costume tint for player mode " + std::to_string(mode) + ": " + std::to_string(n) + " textures, " +
                        std::to_string(std::chrono::duration_cast<std::chrono::microseconds>(std::chrono::steady_clock::now() - t0).count()) + " us");
            }
            // the model Mario's animations drive now (a power-up's body or his own), if its
            // skeleton is his (same joints, same order)
            u32 source = modelOf(st->actor);
            if (source != st->mario.model) {
                const u32 data = mMem->isMapped(source + kModelData, 4) ? mMem->read32(source + kModelData) : 0;
                if (!data || !mMem->isMapped(data + kDataJointTree + kTreeJointNum, 2) || mMem->read16(data + kDataJointTree + kTreeJointNum) != st->mario.count) source = st->mario.model;
            }
            if (source != st->source) {
                if (st->source) log("[chars] costume follows " + std::string(source == st->mario.model ? "Mario's own model" : "a power-up's model"));
                st->source = source;
                st->marioBaseValid = false;  // recorded for the other model
            }
            static const bool restOnly = std::getenv("G2C_COSTUME_REST") != nullptr;  // testing: the costume's own rest pose
            if (!restOnly) poseCostume(model);
            if (mode == 13 && st->marioLayout) rockHelmet(model);
            return;
        }
        if (!model || model != (st->source ? st->source : st->mario.model)) return;
        // Rock Mario's helmet on a costume (rockHelmet): his Cap0 kept, then set where the costume's is
        if (st->rockData && st->rockJoint >= 0 && model == st->source && st->actor && mMem->read16(st->actor + kPlayerMode) == 13) {
            const u32 buf = mMem->read32(model + kModelMtxBuffer);
            const u32 anm = mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
            const u32 at = anm + static_cast<u32>(st->rockJoint) * 0x30;
            if (anm && mMem->isMapped(at, 0x30)) {
                for (int i = 0; i < 12; i++) st->rockMarioCap.m[i / 4][i % 4] = mMem->read_f32(at + i * 4);
                st->rockMarioValid = true;
                if (st->rockRelValid) {
                    const M34 m = mul(st->rockMarioCap, st->rockRel);
                    for (int i = 0; i < 12; i++) mMem->write32(at + i * 4, std::bit_cast<u32>(m.m[i / 4][i % 4]));
                }
            }
        } else {
            st->rockMarioValid = st->rockRelValid = false;
        }
        if (st->costumeModel) {  // the base matrix Mario's joint matrices were just made with
            for (int i = 0; i < 12; i++) st->marioBase.m[i / 4][i % 4] = std::bit_cast<float>(mMem->read32(model + kModelBaseMtx + i * 4));
            st->marioBaseValid = true;
        }
        if (probe) {
            st->probeCalls++;
            const u64 vi = mMmio.viFrames();
            if (vi / 120 != st->probeFrame / 120) {
                std::printf("[chars] Mario's calcAnmMtx: %d calls in the last 120 VI\n", st->probeCalls);
                st->probeCalls = 0;
            }
            st->probeFrame = vi;
        }
    }, [st, probe] { return probe || st->costumeModel; });  // only while a costume is on  // only while a character needs it
}

}  // namespace g2c
