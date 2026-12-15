// Online co-op in the game (coop_net.hpp carries the session):
//   - Every frame, what this player shows is read and sent: the base matrix of Mario's model
//     (where he stands and which way he faces) and the joint matrices of each model drawn for him
//     (Mario's body and face, a costume, or Yoshi), relative to that base matrix. Sending the final
//     pose rather than an animation's name means costumes (posed from Mario's skeleton every frame,
//     character_looks.cpp) and Yoshi look exactly as their player sees them.
//   - The other players are puppets: no second MarioActor, just parts models (the game's own
//     MR::createPartsModelNpc, as costumes are made) built from the same archives, hosted by this
//     player's Mario while he builds his models, so at the start of each stage. Each follows a
//     matrix of its own that the network moves, and right after J3D has posed it (calcAnmMtx) its
//     joints are set from the other player's, two frames behind and interpolated.
//   - A name tag above each one: where their head is on screen (MR::calcScreenPosition), drawn by
//     the frontend.
// Models can only be made while a stage loads (the game sizes its draw lists then), so spare
// puppets are made with it too: Mario's body and face, out of sight. A player with no puppet of
// their own here (they joined, or changed character, while the stage was under way) is shown by a
// spare, and is asked (CoopPlayerInfo::standIns) to send Mario's skeleton as well as their own
// models, so the spare moves as they do; from the next stage on they have their own puppet.

#include "characters.hpp"
#include "coop_net.hpp"
#include "gx/texture.hpp"
#include "hle/disc_patch.hpp"
#include "machine.hpp"
#include "mods.hpp"
#include "recolor.hpp"

#include <algorithm>
#include <bit>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <set>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

namespace {

constexpr u32 kActorPosition = 0x14;              // LiveActor::mPosition
constexpr u32 kActorModelManager = 0x54;          // LiveActor::mModelManager
constexpr u32 kActorEffectKeeper = 0x68, kActorSoundHolder = 0x6C;
constexpr u32 kMmXanime = 0x18, kMmModel = 0x1C;  // ModelManager: XanimePlayer* (its J3DModel* first), J3DModel*
// XanimePlayer: the frame control playing (J3DFrameCtrl, its frame at +0x10) and the name of the
// BCK playing (XanimePlayer::getCurrentBckName: "Wait", "Run", ...; the animation groups'
// own names, +0x60, are Japanese)
constexpr u32 kXanimeFrameCtrl = 0x20, kXanimeBckName = 0x58, kFrameCtrlFrame = 0x10;
constexpr u32 kModelData = 0x04, kModelBaseMtx = 0x24, kModelMtxBuffer = 0x84;  // J3DModel
constexpr u32 kMtxBufScaleFlags = 0x04;           // J3DMtxBuffer: a byte per joint, 1 when it has no scale
constexpr u32 kMtxBufAnmMtx = 0x0C;               // J3DMtxBuffer
constexpr u32 kDataJointNum = 0x10 + 0x1C;        // J3DModelData: J3DJointTree (+0x10), its joint count (u16)
constexpr u32 kPlayerMode = 0x6F8;                // MarioActor: u16 player mode (10 riding Yoshi)
constexpr u32 kMarioMario = 0x584;                // MarioActor: Mario*
constexpr u32 kMarioFlags = 0x08;                 // Mario: status bits (bit 31: in the air)
constexpr u32 kFacePiece = 0xF38;                 // MarioActor: his face (a ModelHolder posed on his head)
constexpr u32 kMarioYoshiHolder = 0xEE4;          // MarioActor: YoshiHolder* (Yoshi* first)
constexpr u16 kModeYoshi = 10;
constexpr u32 kFaceVariantNo = 0xF3C;             // MarioActor: u8, the face's expression shown (updateFace)

// Mario's face (MarioFace / LuigiFace): one joint per expression after its root, each drawn with
// the body's "Face0" material (MarioActor::initFace, copyMaterial); only one is shown at a time.
constexpr u32 kDataJointNodes = 0x28, kDataMaterialNum = 0x5C, kDataMaterialNodes = 0x60;  // J3DModelData
constexpr u32 kDataTexture = 0x6C, kDataTextureName = 0x70;
constexpr u32 kModelMatPackets = 0xC0, kModelShapePackets = 0xC4;  // J3DModel: J3DMatPacket[] (0x40 each), J3DShapePacket[] (0x3C each)
constexpr u32 kMatPacketDL = 0x20, kMatPacketInitShape = 0x28, kMatPacketShapes = 0x2C, kMatPacketMaterial = 0x30, kMatPacketTexture = 0x38;
constexpr u32 kShapePacketNext = 0x04;
constexpr u32 kJointMesh = 0x58, kMaterialNext = 0x04, kMaterialShape = 0x08, kMaterialIndex = 0x14, kMaterialSharedDL = 0x48;
constexpr u32 kShapeFlags = 0x0C;                 // J3DShape: bit 0 set, not drawn (MR::hideJoint)
constexpr u32 kTreeNameTab = 0x10 + 0x44, kNameTabRes = 0x04;  // J3DModelData: the joints' JUTNameTab*, its ResNTAB*
constexpr u32 kExecuterBuffer = 0x10;             // DrawBufferExecuter: DrawBuffer* (its J3DModelData* first)

// Free low memory: the puppets' name, the archive being built and an animation name.
constexpr u32 kName = 0x80002E00, kArchive = 0x80002E10, kAnim = 0x80002E30, kStarAnim = 0x80002E40;  // (kStarAnim: "Star", up to 0x80002E48)
// this player's bubble (coop_bubble.cpp): its centre, and where it is on screen
constexpr u32 kSelfHead = 0x80002E80, kSelfScreen = 0x80002E90;
// free low memory: the World Map icons the other players' heads go over (0x20 each: the point, then
// its place on screen at +0x10), up to 16
constexpr u32 kMapIconAt = 0x80002500;
// A model made mid-stage: its archive is loaded into the stage's file cache (MR::mountArchive with
// MR::getFileCacheHeap) with its resources (ResourceHolder, the model data), and the model itself
// comes out of the stage's MEM2 heap. Both are solid heaps (what is made stays until the stage
// ends), so it is made only when the file cache has its archives unpacked and a margin (their
// resources) left, and the MEM2 heap has room. At most kLateParts models a stage:
// the room each actor list gets as the stage loads (allocateBuffer below).
constexpr u32 kLateHeapNeeded = 1u << 20, kLateCacheMargin = 1u << 20;
constexpr int kLateParts = 16;  // (MEM2 is 128 MiB: room for a costume or two and their Yoshis)
// Each puppet's guest block (made with operator new while the stage loads): the matrix its models
// follow, the point above its head, where that is on screen, and where its shadow drops from and
// which way (the game's shadow reads them through pointers).
// Its sounds come from kBlockSoundPos (its sound object follows that point; kBlockZero is the
// offset its sound object is made with), and each frame's sound IDs are written to kBlockSoundIds
// for the calls that start them.
constexpr u32 kBlockMtx = 0x00, kBlockHead = 0x30, kBlockScreen = 0x40, kBlockShadowPos = 0x50, kBlockShadowDir = 0x60;
constexpr u32 kBlockSoundPos = 0x70, kBlockZero = 0x7C, kBlockSoundIds = 0x88, kBlockSoundSlots = 16;
constexpr u32 kBlockSize = kBlockSoundIds + kBlockSoundSlots * 4;
// A chain argument that stands for an address in the block the chain allocates (filled in once it is).
constexpr u32 blockArg(u32 offset) { return 0xFFFFFD00u | offset; }
// The name MR::initShadowVolumeSphere gives the shadow it makes (a string in the game's data).
constexpr u32 kShadowSphereName = 0x8065D224;
constexpr float kShadowLift = 60.0f, kShadowLength = 2000.0f;
// The sound name MarioActor makes his sound object with (in a normal stage): "Mario".
constexpr u32 kMarioSoundName = 0x806C5298;
constexpr u32 kSoundHolderAnimSync = 0x04;  // ActorSoundHolder: its sound object first, then the BCK sound checker
// MarioActor's hands: ModelHolders of MarioHandL / MarioHandR (each 8 poses, joints 1..8; Luigi
// uses them too), and the pose each shows (u8, 0xFF none), as MarioActor::initHand / updateHand
// set them. Their materials come from the body's HandL0 / HandR0 joints, which stay hidden.
constexpr u32 kMarioHandL = 0xF24, kMarioHandR = 0xF28, kHandPoseL = 0xF35, kHandPoseR = 0xF36;
// Yoshi's hands: his hand set (Yoshi +0x100, made by fn_8040B440): its PartsModels of YoshiHandL /
// YoshiHandR (+0x08 / +0x0C, 3 poses each, joints 1..3) and their pose controllers (+0x10 / +0x14:
// the pose shown at +0x0D, 0xFF none, when Yoshi's own hand joint shows instead).
constexpr u32 kYoshiHands = 0x100, kYoshiHandL = 0x08, kYoshiHandR = 0x0C, kYoshiHandCtlL = 0x10, kYoshiHandCtlR = 0x14, kHandCtlPose = 0x0D;

// This player's colour choices, as sent to the others (CoopPlayerInfo).
u8 toadColourOf(const Machine& m) { return static_cast<u8>(std::clamp(m.qolValue(Qol::ToadColor), 0, 4)); }
u8 yoshiColourOf(const Machine& m) { return static_cast<u8>(std::clamp(m.qolValue(Qol::YoshiColor), 0, static_cast<int>(std::size(kYoshiColours)) - 1)); }
// Toad's colours (Qol::ToadColor order: red, blue, yellow, green, purple) as frames of Kinopio's
// ColorChange.brk (0 blue, 1 green, 2 purple, 3 red, 4 yellow), as character_looks.cpp shows them.
float toadFrame(int colour) {
    static const float kFrame[5] = {3, 0, 4, 1, 2};
    return kFrame[std::clamp(colour, 0, 4)];
}
// Toad's model (the disc's, or the player's own in mods/).
// A costume of the mods folder (characters.hpp: own outfit or fire outfit): puppets get a copy of their
// own per player slot (coopCostumeArchive), painted in their player's power-up look.
bool isModsCostume(const std::string& a) {
    for (int k = 0; k < static_cast<int>(Character::Count); k++) {
        const CharacterInfo& ch = characterInfo(k);
        for (const char* n : {ch.fromMods ? ch.costume : nullptr, ch.modCostume, ch.modFire})
            if (n && a == n) return true;
    }
    return false;
}
// A costume puppets paint in power-up colours: the mods ones, and Toad's and the Chimp's disc models
// (in their copies, kCoopBodyArchives)
bool paintsLook(const std::string& a) { return isModsCostume(a) || a == "Kinopio" || a == "ScoreAttackMan"; }
// Mario's or Luigi's body, or a power-up body with their skeleton (MarioAllModel: Bee, Spring, Cloud,
// Rock), which a puppet of the other can show until it has its own
bool isPowerBody(const std::string& a) {
    for (int m : {4, 5, 12, 13})
        for (bool l : {false, true})
            if (a == coopPowerBodyArchive(m, l)) return true;
    return false;
}

// A model a costume's Boo wears besides the Boo (characters.hpp booCrownOf: a crown, Wario's or
// Waluigi's face) or Toad's and the Chimp's disc models (their mushroom and glasses on it)
bool isBooExtra(const std::string& a) {
    for (int c = 0; c < static_cast<int>(Character::Count); c++)
        if (const char* n = booCrownOf(static_cast<Character>(c)); n && a == n) return true;
    return a == "Kinopio" || a == "ScoreAttackMan";
}

bool isToadArchive(const std::string& a) {
    const CharacterInfo& t = characterInfo(static_cast<int>(Character::Toad));
    return (t.costume && a == t.costume) || (t.modCostume && a == t.modCostume);
}

struct M34 {
    float m[3][4];
};

M34 mul(const M34& a, const M34& b) {
    M34 r;
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < 4; j++)
            r.m[i][j] = a.m[i][0] * b.m[0][j] + a.m[i][1] * b.m[1][j] + a.m[i][2] * b.m[2][j] + (j == 3 ? a.m[i][3] : 0.0f);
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

// A rotation matrix (orthonormal columns) as a quaternion x y z w.
void toQuat(const float r[3][4], float q[4]) {
    const float tr = r[0][0] + r[1][1] + r[2][2];
    if (tr > 0) {
        const float s = std::sqrt(tr + 1.0f) * 2;
        q[3] = 0.25f * s, q[0] = (r[2][1] - r[1][2]) / s, q[1] = (r[0][2] - r[2][0]) / s, q[2] = (r[1][0] - r[0][1]) / s;
    } else if (r[0][0] > r[1][1] && r[0][0] > r[2][2]) {
        const float s = std::sqrt(1.0f + r[0][0] - r[1][1] - r[2][2]) * 2;
        q[3] = (r[2][1] - r[1][2]) / s, q[0] = 0.25f * s, q[1] = (r[0][1] + r[1][0]) / s, q[2] = (r[0][2] + r[2][0]) / s;
    } else if (r[1][1] > r[2][2]) {
        const float s = std::sqrt(1.0f + r[1][1] - r[0][0] - r[2][2]) * 2;
        q[3] = (r[0][2] - r[2][0]) / s, q[0] = (r[0][1] + r[1][0]) / s, q[1] = 0.25f * s, q[2] = (r[1][2] + r[2][1]) / s;
    } else {
        const float s = std::sqrt(1.0f + r[2][2] - r[0][0] - r[1][1]) * 2;
        q[3] = (r[1][0] - r[0][1]) / s, q[0] = (r[0][2] + r[2][0]) / s, q[1] = (r[1][2] + r[2][1]) / s, q[2] = 0.25f * s;
    }
}

void fromQuat(const float q[4], float r[3][4]) {
    const float x = q[0], y = q[1], z = q[2], w = q[3];
    r[0][0] = 1 - 2 * (y * y + z * z), r[0][1] = 2 * (x * y - z * w), r[0][2] = 2 * (x * z + y * w);
    r[1][0] = 2 * (x * y + z * w), r[1][1] = 1 - 2 * (x * x + z * z), r[1][2] = 2 * (y * z - x * w);
    r[2][0] = 2 * (x * z - y * w), r[2][1] = 2 * (y * z + x * w), r[2][2] = 1 - 2 * (x * x + y * y);
}

// A matrix as scale (per local axis), rotation and translation.
void decompose(const M34& a, float q[4], float t[3], float s[3]) {
    float r[3][4] = {};
    for (int j = 0; j < 3; j++) {
        s[j] = std::sqrt(a.m[0][j] * a.m[0][j] + a.m[1][j] * a.m[1][j] + a.m[2][j] * a.m[2][j]);
        for (int i = 0; i < 3; i++) r[i][j] = s[j] > 1e-6f ? a.m[i][j] / s[j] : (i == j ? 1.0f : 0.0f);
    }
    toQuat(r, q);
    for (int i = 0; i < 3; i++) t[i] = a.m[i][3];
}

M34 compose(const float q[4], const float t[3], const float s[3]) {
    M34 m;
    float r[3][4];
    fromQuat(q, r);
    for (int i = 0; i < 3; i++) {
        for (int j = 0; j < 3; j++) m.m[i][j] = r[i][j] * s[j];
        m.m[i][3] = t[i];
    }
    return m;
}

CoopJoint packJoint(const M34& rel) {
    float q[4], t[3], s[3];
    decompose(rel, q, t, s);
    CoopJoint j{};
    if (q[3] < 0)
        for (float& v : q) v = -v;
    for (int i = 0; i < 4; i++) j.q[i] = static_cast<s16>(std::lround(std::clamp(q[i], -1.0f, 1.0f) * 32767.0f));
    for (int i = 0; i < 3; i++) {
        j.t[i] = static_cast<s16>(std::lround(std::clamp(t[i] * 16.0f, -32767.0f, 32767.0f)));
        j.s[i] = static_cast<u16>(std::lround(std::clamp(s[i] * 4096.0f, 0.0f, 65535.0f)));
    }
    return j;
}

M34 unpackJoint(const CoopJoint& j) {
    float q[4], t[3], s[3];
    float l = 0;
    for (int i = 0; i < 4; i++) q[i] = j.q[i] / 32767.0f, l += q[i] * q[i];
    l = std::sqrt(l);
    for (float& v : q) v = l > 1e-6f ? v / l : 0.0f;
    if (l <= 1e-6f) q[3] = 1;
    for (int i = 0; i < 3; i++) t[i] = j.t[i] / 16.0f, s[i] = j.s[i] / 4096.0f;
    return compose(q, t, s);
}

struct PuppetPart {
    std::string archive;
    u32 actor = 0, model = 0;
    int joints = 0;
    std::vector<M34> rel;  // this frame's joints relative to the base matrix, when `posed`
    bool posed = false;
    int expressions = 0;   // a face: its expression joints (1..n), one shown
    u8 expression = 0;
    bool warned = false;
    std::string file;      // the archive it is made from, when not `archive` (Yoshi in another colour)
    int colour = -1;       // Toad: the colour his ColorChange animation shows (-1: not Toad)
    std::vector<int> hideJoints;  // joints never shown (Mario's body: HandL0 / HandR0, the hands are their own models)
    u64 hidden = 0;        // the shapes their model hides now (CoopPart::hidden), applied as it draws when
                           // only puppets use its model data (`file`: Yoshi's copies)
    bool drawn = true;     // the game draws it (MR::showModel / MR::hideModel; made shown)
    int look = -1;         // a costume copy: the player mode whose look its textures wear (paintCostumeLook)
    bool undressed = false;  // a face or hand with no Mario or Luigi body to take its textures from: never drawn
    int accessoryJoint = -1;   // a Boo accessory's copy: its joint, moved out by BooAccessory::puppetForward
    float accessoryForward = 0;
};

// A puppet's models: those a player sends (kCoopMaxParts), and the ones added here, never sent (the
// water bubble a player in a co-op bubble floats in)
constexpr std::size_t kPuppetMaxParts = kCoopMaxParts + 2;

struct Puppet {
    bool spare = false;  // Mario's models, for whoever has no puppet of their own
    bool stale = false;  // its Yoshi isn't its player's colour any more (they changed it): never picked again
    bool selfBubble = false;  // only the water bubble, round this player when they are in a co-op bubble (never anyone's)
    bool bound = false;  // showing `player` (by id, and their name: ids are reused)
    u8 player = 0;
    std::string name;
    u32 block = 0;
    std::vector<PuppetPart> parts;
    bool shown = false;
    bool bubble = false;  // its player is in a bubble (coop_bubble.cpp): seen floating in it, the bubble drawn over them
    bool placed = false;  // posed this frame
    bool screenAsked = false;
    float head[3] = {};
    float distance = 0;
    u32 anim = 0;         // their animation (coopAnimHash) and its frame, this frame
    float animFrame = 0;
    u32 soundActor = 0;   // the model with a sound object (its first), at kBlockSoundPos
};

struct Job {
    std::size_t puppet, part;
};

// Catching this player's sounds (installCoop): which AudSoundObject calls in progress are Mario's
// or his Yoshi's, their sound objects' position pointers (learnt as they start sounds; per scene),
// and whether JAISoundStarter::startLevelSound is under way (its own start isn't a one-shot sound).
struct SoundCapture {
    std::vector<bool> mine;
    std::vector<u32> positions;
    int inLevel = 0;
    u32 ownHandle = 0, ownId = 0;  // a one-shot sound of this player's being started: its handle
};

// A started one-shot sound still playing (a JAISound its handle still holds): this player's own
// (to tell the others it goes on) or a puppet's (stopped when its player's has ended: a loop, as
// the warp pad's hum or the flight's wind, otherwise never ends)
struct LiveSe {
    u32 handle = 0, sound = 0, id = 0;
    u32 source = 0;            // a puppet's: its sound position
    u64 started = 0, alive = 0;  // VI frames
};
constexpr u8 kSoundAlive = 2;  // CoopSound::level: "still playing" (one-shot sounds over 0.75 s)

struct CoopState {
    u32 actor = 0;            // this player's MarioActor
    std::map<u32, const char*> rides;  // this scene's ride actors (a Star Ball, a Fluzzard): their archives
    std::vector<const char*> stageRides;  // the rides this stage places (on every puppet)
    bool built = false;       // puppets made for this scene
    GuestChain build;         // making them (from initHand)
    std::vector<Job> jobs;
    std::size_t job = 0;
    bool jobAllocs = false;   // the running job's first call is the block's allocation
    bool probing = false;     // the running chain asks for the stage's name
    std::vector<Puppet> puppets;
    u32 calcModel = 0;
    // each frame (from updateBehavior): the stage, the screen and the tags
    GuestChain frame;
    std::vector<std::size_t> asked;  // puppets whose head was projected, in call order
    std::string galaxy;
    s32 scenario = 0;
    bool luigi = false;       // the game plays Luigi (his model and face), asked each frame
    float lastPos[3] = {};
    bool haveLast = false;
    u32 sent = 0;
    SoundCapture capture;                  // this player's sounds being caught (see installCoop)
    int spareYoshiColour = 0;              // the colour the spares' Yoshi (one model data) is painted
    std::map<u32, std::vector<u8>> spareYoshiGreen;  // its textures as they came (green), by address
    std::vector<CoopSound> pendingSounds;  // started since the last state was sent
    std::vector<CoopSound> recentSounds;   // sent, with their tick (one-shot ones are sent three times)
    std::vector<LiveSe> ownSes, puppetSes;  // one-shot sounds still playing (LiveSe)
    u32 soundsSent = 0, soundsPlayed = 0;
    std::map<u32, std::string> animNames;  // animation names by coopAnimHash (the ones this player's Mario played)
    u32 lastAnim = 0;
    u32 standIns = 0;         // the players shown by a spare (bits by id)
    std::array<u64, kCoopMaxPlayers> lateUntil{};  // VI frame until which a spare stays hidden: their own model is being made mid-stage
    std::vector<u32> faceData;                     // the puppets' face and hand models' data (joints 1..n: one shows)
    // Faces' and hands' model data as dressed in earlier scenes, by archive (kept across scenes):
    // the data stays loaded while the player's own character still uses it (Luigi's hands are
    // MarioHandL / R), but the body whose textures it was dressed with may be gone (Mario's, after
    // the pause menu's switch to Luigi). Before such a part is made again it is dressed in the new
    // body's first: making it read the freed body's texture names (JUTNameTab::getIndex, a fault).
    struct Dressed {
        u32 data = 0;
        std::string joint0;  // its first joint's name (the same data still there?)
    };
    std::map<std::string, Dressed> dressed;
    std::vector<std::pair<u32, u64>> drawMasks;    // model data only puppets draw, and the shapes to hide in it
    std::vector<std::pair<u32, u32>> shapeFlags;   // shapes shown while the puppets' faces draw, and their flags
    bool sendingBase = false; // another player asks this one for Mario's skeleton
    // Models made mid-stage, for a player who changed character (their new costume): the stage's
    // draw lists get room for them as it loads (co-op), they are made from the stage's MEM2 heap,
    // then connected as the game connects what it places (NameObjExecuteInfo, deferred).
    bool roomMade = false;    // this stage loaded with that room (in a session)
    bool late = false;        // the running jobs are mid-stage ones
    bool lateStart = false;   // mid-stage jobs waiting to start
    bool soloWhere = false;   // the running chain asks only this stage and mission (no session: Discord's status)
    u64 soloWhereVi = 0;
    u32 allocAt = 0;          // the running job's block allocation: its call's index
    u32 heapGddr = 0;         // the stage's MEM2 heap (MR::getSceneHeapGDDR3), asked as it loads
    u32 fileCache = 0;        // the stage's file cache (MR::getFileCacheHeap), asked as it loads
    u32 drawHolder = 0, execHolder = 0;  // DrawBufferHolder, NameObjExecuteHolder (seen as it loads)
    u32 regType = 0;          // the draw buffer type being registered
    int lateMade = 0;
    std::set<std::pair<u8, std::string>> lateTried;  // (player, their first model) made or tried this stage
    std::vector<u32> lateConnect;                    // actors made mid-stage, to connect next frame
    // FileLoader's file requests before a mid-stage build made its own (see undoLateRequests)
    u32 requestLoader = 0, requestsBefore = 0;
    bool requestsMarked = false;
    std::vector<Puppet> latePending;                 // puppets to make mid-stage, from the next frame
    bool selfAsked = false;                          // this player's bubble's screen position asked
    std::vector<std::pair<u8, u32>> mapAsked;        // the World Map: (player, its galaxy's slot) asked, after the bubble
};

// Mario's and Luigi's models share a skeleton: a spare Mario shows a Luigi as he moves.
bool sameSkeleton(const std::string& a, const std::string& b) {
    auto body = [](const std::string& s) { return s == "Mario" || s == "Luigi" || isPowerBody(s); };
    auto face = [](const std::string& s) { return s == "MarioFace" || s == "LuigiFace"; };
    return a == b || (body(a) && body(b)) || (face(a) && face(b));
}

// The part of a state a puppet's model shows: the one of its archive, else one of the same skeleton.
const CoopPart* partFor(const PuppetPart& part, const PlayerState& s) {
    const CoopPart* alike = nullptr;
    for (const CoopPart& sp : s.parts) {
        if (sp.archive == part.archive) return &sp;
        if (!alike && sameSkeleton(sp.archive, part.archive)) alike = &sp;
    }
    return alike;
}

// How well a puppet shows a state: the model they show first (a costume, Yoshi, or Mario's body)
// counts most, the same archive twice as much as one of the same skeleton.
int fit(const Puppet& p, const PlayerState& s) {
    int score = 0;
    for (std::size_t k = 0; k < s.parts.size(); k++) {
        const int weight = k == 0 ? 4 : 1;
        int best = 0;
        for (const PuppetPart& part : p.parts) {
            if (part.archive == s.parts[k].archive) best = 2 * weight;
            else if (sameSkeleton(part.archive, s.parts[k].archive)) best = std::max(best, weight);
        }
        score += best;
    }
    return score;
}

void writeM34(WiiMemory& mem, u32 at, const M34& m) {
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < 4; j++) mem.write32(at + (i * 4 + j) * 4, std::bit_cast<u32>(m.m[i][j]));
}

M34 readM34(WiiMemory& mem, u32 at) {
    M34 m;
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < 4; j++) m.m[i][j] = std::bit_cast<float>(mem.read32(at + (i * 4 + j) * 4));
    return m;
}

// A joint not drawn: its matrix collapsed to the point where the joint is (no area, so nothing
// drawn). Zero matrices put every vertex on the stage's origin, often behind the camera, where
// the GPU transform can't take them: each such draw went through the CPU's every frame.
M34 collapsed(M34 m) {
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < 3; j++) m.m[i][j] = 0;
    return m;
}

// Out of sight: a speck far below the stage.
M34 hiddenMtx() {
    M34 m{};
    for (int i = 0; i < 3; i++) m.m[i][i] = 0.001f;
    m.m[1][3] = -1.0e6f;
    return m;
}

}  // namespace

void Machine::installCoop() {
    coopNet->setLocalMods(modNames(patchRoots));  // (co-op warns of players with other mods)
    auto st = std::make_shared<CoopState>();
    const u32 initHand = mSyms.addressOf("initHand__10MarioActorFv");
    const u32 behavior = mSyms.addressOf("updateBehavior__10MarioActorFv");
    const u32 alloc = mSyms.addressOf("__nw__FUl");
    const u32 makeNpc = mSyms.addressOf("createPartsModelNpc__2MRFP9LiveActorPCcPCcPA4_f");
    const u32 initLight = mSyms.addressOf("initLightCtrl__2MRFP9LiveActor");
    const u32 startBrk = mSyms.addressOf("startBrk__2MRFPC9LiveActorPCc");
    const u32 brkFrame = mSyms.addressOf("setBrkFrameAndStop__2MRFPC9LiveActorf");
    const u32 startBva = mSyms.addressOf("startBva__2MRFPC9LiveActorPCc");
    const u32 initSound = mSyms.addressOf("initSound__9LiveActorFlPCcPCQ29JGeometry8TVec3<f>RCQ29JGeometry8TVec3<f>");
    const u32 startSound = mSyms.addressOf("startSound__2MRFPC9LiveActor10JAISoundIDll");
    const u32 startLevelSound = mSyms.addressOf("startLevelSound__2MRFPC9LiveActor10JAISoundIDlll");
    const u32 stageName = mSyms.addressOf("getCurrentStageName__2MRFv");
    const u32 scenarioNo = mSyms.addressOf("getCurrentScenarioNo__2MRFv");
    const u32 screenPos = mSyms.addressOf("calcScreenPosition__2MRFPQ29JGeometry8TVec2<f>RCQ29JGeometry8TVec3<f>");
    const u32 screenW = mSyms.addressOf("getScreenWidth__2MRFv"), screenH = mSyms.addressOf("getScreenHeight__2MRFv");
    const u32 isLuigi = mSyms.addressOf("isLuigiPlayer__16GameDataFunctionFv");
    const u32 shadowSphere = mSyms.addressOf("initShadowVolumeSphere__2MRFP9LiveActorf");
    const u32 shadowPos = mSyms.addressOf("setShadowDropPositionPtr__2MRFP9LiveActorPCcPCQ29JGeometry8TVec3<f>");
    const u32 shadowDir = mSyms.addressOf("setShadowDropDirectionPtr__2MRFP9LiveActorPCcPCQ29JGeometry8TVec3<f>");
    const u32 shadowLength = mSyms.addressOf("setShadowDropLength__2MRFP9LiveActorPCcf");
    const u32 shadowCalc = mSyms.addressOf("onCalcShadow__2MRFP9LiveActorPCc");
    if (!initHand || !behavior || !alloc || !makeNpc || !initLight || !startBrk || !brkFrame || !startBva || !initSound || !startSound || !startLevelSound || !stageName || !scenarioNo || !screenPos || !screenW || !screenH || !isLuigi || !shadowSphere || !shadowPos ||
        !shadowDir || !shadowLength || !shadowCalc) {
        log("[coop] a symbol was not found: online co-op unavailable in game");
        return;
    }

    auto modelOf = [this](u32 actor) -> u32 {
        if (!actor || !mMem->isMapped(actor + kActorModelManager, 4)) return 0;
        const u32 mm = mMem->read32(actor + kActorModelManager);
        if (!mMem->isMapped(mm + kMmModel, 4)) return 0;
        const u32 xp = mMem->read32(mm + kMmXanime);
        const u32 model = xp && mMem->isMapped(xp, 4) ? mMem->read32(xp) : mMem->read32(mm + kMmModel);
        return mMem->isMapped(model + kModelMtxBuffer, 4) ? model : 0;
    };
    auto jointsOf = [this](u32 model) -> int {
        if (!model) return 0;
        const u32 data = mMem->read32(model + kModelData);
        return mMem->isMapped(data + kDataJointNum, 2) ? mMem->read16(data + kDataJointNum) : 0;
    };
    auto anmOf = [this](u32 model) -> u32 {
        const u32 buf = model ? mMem->read32(model + kModelMtxBuffer) : 0;
        return mMem->isMapped(buf + kMtxBufAnmMtx, 4) ? mMem->read32(buf + kMtxBufAnmMtx) : 0;
    };
    auto putString = [this](u32 at, const std::string& text, u32 room) {
        const u32 len = static_cast<u32>(std::min<std::size_t>(text.size(), room - 1));
        for (u32 i = 0; i < len; i++) mMem->write8(at + i, static_cast<u8>(text[i]));
        mMem->write8(at + len, 0);
    };
    // The models this player shows now, each with its archive.
    // Mario's hands (his own models, Luigi's too), after his body and face.
    auto addHands = [this, modelOf](u32 actor, std::vector<std::pair<u32, std::string>>& out) {
        for (const auto& [at, name] : {std::pair<u32, const char*>{kMarioHandL, "MarioHandL"}, {kMarioHandR, "MarioHandR"}}) {
            const u32 holder = mMem->isMapped(actor + at, 4) ? mMem->read32(actor + at) : 0;
            if (const u32 m = modelOf(holder)) out.push_back({m, name});
        }
    };
    // A model data's shapes, joint by joint, material by material (the order CoopPart::hidden counts in).
    auto shapesOf = [this](u32 data) {
        std::vector<u32> shapes;
        if (!data || !mMem->isMapped(data + kDataJointNodes, 4)) return shapes;
        const u32 nodes = mMem->read32(data + kDataJointNodes);
        const int n = mMem->read16(data + kDataJointNum);
        for (int i = 0; i < n && i < 256 && mMem->isMapped(nodes + i * 4, 4); i++) {
            const u32 joint = mMem->read32(nodes + i * 4);
            for (u32 m = mMem->isMapped(joint + kJointMesh, 4) ? mMem->read32(joint + kJointMesh) : 0, guard = 0; m && guard < 32 && mMem->isMapped(m, 0x18); m = mMem->read32(m + kMaterialNext), guard++) {
                const u32 shape = mMem->read32(m + kMaterialShape);
                if (mMem->isMapped(shape + kShapeFlags, 4)) shapes.push_back(shape);
            }
        }
        return shapes;
    };
    auto localParts = [this, st, modelOf, addHands](u32 actor, std::vector<std::pair<u32, std::string>>& out) {
        out.clear();
        mCoopRide = 0, mCoopRideName.clear();
        const Character ch = static_cast<Character>(qolValue(Qol::Character));
        const bool riding = mMem->isMapped(actor + kPlayerMode, 2) && mMem->read16(actor + kPlayerMode) == kModeYoshi;
        const u32 holder = mMem->isMapped(actor + kMarioYoshiHolder, 4) ? mMem->read32(actor + kMarioYoshiHolder) : 0;
        const u32 yoshi = holder && mMem->isMapped(holder, 4) ? mMem->read32(holder) : 0;
        const u32 yoshiModel = riding ? modelOf(yoshi) : 0;
        // Yoshi's hands (their own models), after his body
        auto yoshiHands = [&] {
            const u32 set = mMem->isMapped(yoshi + kYoshiHands, 4) ? mMem->read32(yoshi + kYoshiHands) : 0;
            if (!set || !mMem->isMapped(set + kYoshiHandCtlR, 4)) return;
            for (const auto& [at, name] : {std::pair<u32, const char*>{kYoshiHandL, "YoshiHandL"}, {kYoshiHandR, "YoshiHandR"}})
                if (const u32 m = modelOf(mMem->read32(set + at))) out.push_back({m, name});
        };
        if (ch == Character::Yoshi && yoshiModel) {  // Mario rides hidden on the saddle
            out.push_back({yoshiModel, "Yoshi"});
            yoshiHands();
            return;
        }
        u32 costume = 0;
        std::string archive;
        if (coopCostume && coopCostume(costume, archive)) {
            out.push_back({costume, archive});
        } else {
            const bool luigi = st->luigi;  // the game's own Luigi (GameDataFunction::isLuigiPlayer), not the setting
            // In a power-up the body is its own model, sent under its own name so puppets show the suit:
            // Bee, Spring, Cloud and Rock are whole-body models the animations move to (the animation
            // player's model, not his own one at ModelManager +0x1C); Boo is the Boo alone (MarioActor
            // +0xE98 -> its MarioParts; his body is hidden)
            const int mode = mMem->isMapped(actor + kPlayerMode, 2) ? mMem->read16(actor + kPlayerMode) : 0;
            const char* power = coopPowerBodyArchive(mode, luigi);
            const u32 teresaHolder = mode == 6 && mMem->isMapped(actor + 0xE98, 4) ? mMem->read32(actor + 0xE98) : 0;
            const u32 teresa = teresaHolder && mMem->isMapped(teresaHolder, 4) ? modelOf(mMem->read32(teresaHolder)) : 0;
            if (teresa && power) {
                out.push_back({teresa, power});
            } else {
                const u32 mm = mMem->isMapped(actor + kActorModelManager, 4) ? mMem->read32(actor + kActorModelManager) : 0;
                const u32 own = mm && mMem->isMapped(mm + kMmModel, 4) ? mMem->read32(mm + kMmModel) : 0;
                const u32 body = modelOf(actor);
                // (a suit is the whole of him, head and hands included: no face or hands of their own,
                // which a puppet dresses in a Mario or Luigi body it then wouldn't have)
                const bool suit = body && power && mode != 6 && body != own;
                if (body) out.push_back({body, suit ? power : luigi ? "Luigi" : "Mario"});
                if (!suit) {
                    const u32 face = mMem->isMapped(actor + kFacePiece, 4) ? mMem->read32(actor + kFacePiece) : 0;
                    if (const u32 fm = modelOf(face)) out.push_back({fm, luigi ? "LuigiFace" : "MarioFace"});
                    addHands(actor, out);
                }
            }
        }
        // the costume look's other models now (a Boo's crown, a costume's coil or Rock helmet...)
        if (coopExtraParts) coopExtraParts(out);
        if (yoshiModel) out.push_back({yoshiModel, "Yoshi"}), yoshiHands();
        // the ride carrying Mario (its model, posed where it is: a part's joints are relative to Mario)
        if (mMem->isMapped(actor + 0xE24, 1) && mMem->read8(actor + 0xE24) && mMem->isMapped(actor + 0xE14, 4)) {
            const u32 rush = mMem->read32(actor + 0xE14);
            const u32 ride = rush && mMem->isMapped(rush + 0x24, 4) ? mMem->read32(rush + 0x24) : 0;
            if (const auto it = st->rides.find(ride); it != st->rides.end()) {
                mCoopRide = ride, mCoopRideName = it->second;
                if (const u32 m = modelOf(ride)) out.push_back({m, it->second});
            } else if (static u32 told = 0; std::getenv("G2C_COOP_LOG") && ride != told) {
                told = ride;
                char m[96];
                std::snprintf(m, sizeof m, "[ride] carried by %08X, not a ride shown on puppets (%zu known)", ride, st->rides.size());
                log(m);
            }
        }
    };
    // The archives a player's puppet is made of: those they last sent, else their character's.
    auto puppetArchives = [this](const CoopRemote& r) {
        std::vector<std::string> arcs;
        // A Yoshi player shows Mario until Yoshi appears (and in the file select): build Yoshi; but one
        // on foot in a power-up (Yoshi put away, character_yoshi.cpp) shows Mario in its suit: that
        const bool yoshiPlayer = r.info.characterId == static_cast<int>(Character::Yoshi);
        const bool suit = yoshiPlayer && !r.states.empty() && !r.states.back().parts.empty() &&
                          (isPowerBody(r.states.back().parts[0].archive) || r.states.back().parts[0].archive.rfind("Teresa", 0) == 0);
        if (!r.states.empty() && (!yoshiPlayer || suit))
            for (const CoopPart& p : r.states.back().parts) arcs.push_back(p.archive);
        if (arcs.empty()) {
            const int ch = r.info.characterId;
            const CharacterInfo& info = characterInfo(ch);
            if (ch == static_cast<int>(Character::Yoshi)) arcs = {"Yoshi", "YoshiHandL", "YoshiHandR"};
            else if (info.costume) arcs = {info.modCostume ? info.modCostume : info.costume};
            else arcs = info.luigiBase ? std::vector<std::string>{"Luigi", "LuigiFace", "MarioHandL", "MarioHandR"} : std::vector<std::string>{"Mario", "MarioFace", "MarioHandL", "MarioHandR"};
        }
        // not on this player's disc (another player's own model), or a mods costume the game can't make a
        // model from (mods.hpp costumeArchiveProblem): the disc's model for the character
        auto usable = [this](const std::string& a) {
            const std::string rel = "ObjectData/" + a + ".arc";
            return discHasFile(rel) && (!isModsCostume(a) || costumeArchiveProblem(discHostPath(gameData, patchRoots, rel), a).empty());
        };
        for (std::string& a : arcs) {
            if (usable(a)) continue;
            const CharacterInfo& info = characterInfo(r.info.characterId);
            const std::string fallback = info.costume && usable(info.costume) ? info.costume : "";
            log("[coop] " + r.info.name + ": ObjectData/" + a + ".arc not here or not usable" + (fallback.empty() ? ", shown as Mario" : ", using " + fallback));
            a = fallback;
        }
        arcs.erase(std::remove(arcs.begin(), arcs.end(), std::string()), arcs.end());
        return arcs;
    };

    // Room for models made mid-stage (a player who changes character), made as the stage loads in a
    // session. The game sizes its lists exactly then: each actor category's array to the actors
    // counted (NameObjCategoryList::allocateBuffer, allocateByCheck), each draw group's executers
    // (one per model) to a fixed count (DrawBufferGroup::init), each executer's actors to the ones
    // registered (DrawBufferExecuter::allocateActorListBuffer); adding to them later writes past them.
    hook("allocateBuffer__19NameObjCategoryListFv", [this, st](CpuContext& c) {
        const u32 list = c.gpr[3];
        if (!coopNet->active() || !mMem->isMapped(list, 0x10) || !mMem->read8(list + 0xD)) return false;
        const u32 arr = mMem->read32(list), n = mMem->read32(list + 4);
        for (u32 i = 0; i < n && i < 256; i++)
            if (mMem->isMapped(arr + i * 0x14 + 0x10, 4)) mMem->write32(arr + i * 0x14 + 0x10, mMem->read32(arr + i * 0x14 + 0x10) + 8);
        st->roomMade = true;
        return false;
    });
    hook("init__15DrawBufferGroupFl", [this](CpuContext& c) {
        if (coopNet->active()) c.gpr[4] += 16;
        return false;
    });
    hook("registerDrawBuffer__16DrawBufferHolderFP9LiveActorl", [st](CpuContext& c) {
        st->drawHolder = c.gpr[3], st->regType = c.gpr[5];
        return false;
    });
    // a parts model's executer (NPC parts: type 17, 28 see-through), as its model first registers:
    // room for three more of it (another player's each)
    hookAfter("registerDrawBuffer__16DrawBufferHolderFP9LiveActorl", [this, st](CpuContext& c) {
        if (st->regType != 17 && st->regType != 28) return;
        const u32 g = mMem->read32(st->drawHolder) + st->regType * 0x24, idx = c.gpr[3];
        if (!mMem->isMapped(g, 0x24) || idx >= mMem->read32(g + 8)) return;
        const u32 exec = mMem->read32(mMem->read32(g) + idx * 4);
        if (mMem->isMapped(exec + 0x18, 4) && mMem->read32(exec + 0x18) == 1) mMem->write32(exec + 0x18, 4);
    }, [this] { return coopNet->active(); });
    hook("registerActor__20NameObjExecuteHolderFP7NameObjiiii", [st](CpuContext& c) {
        st->execHolder = c.gpr[3];
        return false;
    });
    // A model made mid-stage whose archive this stage hasn't loaded: ResourceHolderManager::
    // createAndAddInner mounts it, then makes its resources "on the main thread"
    // (FunctionAsyncExecutor::startOnMainThread), and waits for that job (waitForEnd). Called on the
    // main thread (as a stage loads, it is called from the scene's loading thread), the job runs at
    // once and none is queued, so waitForEnd finds none by that name and waits on what lies past its
    // list: forever. While a model is made mid-stage, a wait for a job that isn't there returns.
    hook("waitForEnd__21FunctionAsyncExecutorFPCc", [this, st](CpuContext& c) {
        if (!st->late || !st->build.running) return false;
        const u32 ex = c.gpr[3], name = c.gpr[4];
        const u32 n = mMem->isMapped(ex + 0x40C, 4) ? mMem->read32(ex + 0x40C) : 0;
        const std::string want = mMem->isMapped(name, 1) ? guest_string(*mMem, name, 127) : std::string();
        auto lower = [](std::string s) {
            for (char& ch : s) ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
            return s;
        };
        for (u32 i = 0; i < n && i < 256; i++) {
            const u32 info = mMem->read32(ex + 0xC + i * 4);
            const u32 at = mMem->isMapped(info + 8, 4) ? mMem->read32(info + 8) : 0;
            if (at && mMem->isMapped(at, 1) && lower(guest_string(*mMem, at, 127)) == lower(want)) return false;
        }
        c.pc = c.lr;
        return true;
    });

    // A mid-stage build's file requests. Each archive mounted goes through FileLoader::
    // requestMountArchive, which adds a request (its name, and its FileHolder entry: SMG2's
    // FileLoader +0x1C holds them, 0x90 bytes each with the name at +0x08, +0x20 their count). The
    // game clears them once a scene is made (GameSystemSceneController::initializeScene: init, then
    // clearFileLoaderRequestFileInfo), so one made mid-stage lived on into the next scene's init,
    // after the stage's end had deleted its FileHolder entry: the next scene making that costume
    // found it (isNeedToLoad: no load; receiveArchive: the freed entry) and halted on the garbage
    // (getResIndex, a ResTable at 0x5E000000). The count is noted as a mid-stage build first asks
    // for a file, and put back when the build ends, if every request since is one of the puppets'.
    for (const char* fn : {"requestMountArchive__10FileLoaderFPCcP7JKRHeapQ212JKRDvdRipper15EAllocDirectionb",
                           "requestLoadToMainRAM__10FileLoaderFPCcPUcP7JKRHeapQ212JKRDvdRipper15EAllocDirectionb"})
        hook(fn, [this, st](CpuContext& c) {
            if (!st->late || st->requestsMarked || !mMem->isMapped(c.gpr[3] + 0x20, 4)) return false;
            st->requestLoader = c.gpr[3], st->requestsBefore = mMem->read32(c.gpr[3] + 0x20), st->requestsMarked = true;
            return false;
        });
    auto undoLateRequests = [this, st]() {
        if (!st->requestsMarked) return;
        st->requestsMarked = false;
        const u32 loader = st->requestLoader, before = st->requestsBefore;
        if (!mMem->isMapped(loader + 0x1C, 8)) return;
        const u32 infos = mMem->read32(loader + 0x1C), n = mMem->read32(loader + 0x20);
        if (n <= before || n > 0x140 || !mMem->isMapped(infos, n * 0x90)) return;
        auto lower = [](std::string t) {
            for (char& ch : t) ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
            return t;
        };
        for (u32 i = before; i < n; i++) {
            const std::string name = lower(guest_string(*mMem, infos + i * 0x90 + 8, 0x7F));
            bool ours = false;
            for (const Puppet& p : st->puppets)
                for (const PuppetPart& part : p.parts)
                    ours = ours || name == lower("/ObjectData/" + (part.file.empty() ? part.archive : part.file) + ".arc");
            if (!ours) {
                log("[coop] mid-stage file requests left as they are: " + name + " isn't a puppet's");
                return;
            }
        }
        mMem->write32(loader + 0x20, before);
        log("[coop] " + std::to_string(n - before) + " mid-stage file request(s) done with (the next scene would have found them stale)");
    };
    // Rides that carry Mario (a "rush": MarioActor +0xE24, the actor at +0xE14 -> +0x24): a Star
    // Ball (Tamakoro) or a Fluzzard (GliBird). The player's puppet shows it too (localParts)
    for (const auto& [ctor, archive] : {std::pair<const char*, const char*>{"__ct__8TamakoroFPCc", "Tamakoro"}, {"__ct__7GliBirdFPCc", "GliBird"}})
        hook(ctor, [st, archive](CpuContext& c) {
            st->rides[c.gpr[3]] = archive;
            return false;
        });
    hook("__dt__9GameSceneFv", [this](CpuContext&) {  // the stage's scene gone (a loading screen, the title next)
        mCoopInStage = false;
        return false;
    });
    hook("__ct__9GameSceneFv", [this, st](CpuContext&) {  // a new scene: the puppets of the last one are gone
        mCoopViewSet = false;  // (its view: once it draws)
        mCoopInStage = false;
        st->roomMade = false, st->late = st->lateStart = false, st->allocAt = 0, st->heapGddr = 0, st->drawHolder = st->execHolder = 0;
        st->lateMade = 0, st->fileCache = 0, st->lateUntil.fill(0), st->lateTried.clear(), st->lateConnect.clear(), st->latePending.clear();
        st->actor = 0, st->built = false, st->probing = false, st->rides.clear();
        st->galaxy.clear(), st->scenario = 0;  // (the next frame's chain reads the new stage's)
        st->puppets.clear(), st->jobs.clear(), st->job = 0;
        st->faceData.clear(), st->shapeFlags.clear();
        st->haveLast = false;
        st->capture = {}, st->pendingSounds.clear(), st->recentSounds.clear();
        st->spareYoshiColour = 0, st->spareYoshiGreen.clear();
        return false;
    });

    // A puppet's face dressed as MarioActor::initFace dresses Mario's: its material packets drawn
    // with its body's "Face0" material and textures (copyMaterial; the face's own materials are
    // only placeholders: drawn as they are, its nose and moustache came out black). Returns how
    // many expressions it has.
    // A joint of a model by name (-1 if it has none).
    auto jointIndex = [this, jointsOf](u32 model, const char* name) -> int {
        const u32 data = mMem->read32(model + kModelData);
        if (!mMem->isMapped(data + kTreeNameTab, 4)) return -1;
        const int n = jointsOf(model);
        const u32 nameTab = mMem->read32(data + kTreeNameTab);
        const u32 res = mMem->isMapped(nameTab + kNameTabRes, 4) ? mMem->read32(nameTab + kNameTabRes) : 0;
        for (int i = 0; i < n && res; i++) {
            if (!mMem->isMapped(res + 4 + i * 4, 4)) break;
            const u32 at = res + mMem->read16(res + 4 + i * 4 + 2);
            if (mMem->isMapped(at, 2) && guest_string(*mMem, at, 15) == name) return i;
        }
        return -1;
    };
    // The same for a hand (MarioActor::initHand: the body's "HandL0" / "HandR0" material). `from`:
    // the body's joint whose material it takes.
    auto dressFace = [this, jointsOf, jointIndex](u32 body, u32 face, const char* from) -> int {
        const u32 bodyData = mMem->read32(body + kModelData), faceData = mMem->read32(face + kModelData);
        if (!mMem->isMapped(bodyData + kDataTextureName, 4) || !mMem->isMapped(faceData + kDataTextureName, 4)) return 0;
        const int face0 = jointIndex(body, from);
        if (face0 < 0) return 0;
        const u32 joint = mMem->read32(mMem->read32(bodyData + kDataJointNodes) + face0 * 4);
        const u32 mat = mMem->isMapped(joint + kJointMesh, 4) ? mMem->read32(joint + kJointMesh) : 0;
        if (!mat || !mMem->isMapped(mat + kMaterialIndex, 2)) return 0;
        const u32 node = mMem->read32(mMem->read32(bodyData + kDataMaterialNodes) + mMem->read16(mat + kMaterialIndex) * 4u);
        const u32 tex = mMem->read32(bodyData + kDataTexture);
        mMem->write32(faceData + kDataTexture, tex);
        mMem->write32(faceData + kDataTextureName, mMem->read32(bodyData + kDataTextureName));
        const int expressions = std::min(jointsOf(face) - 1, static_cast<int>(mMem->read16(faceData + kDataMaterialNum)));
        const u32 mats = mMem->read32(face + kModelMatPackets), shapes = mMem->read32(face + kModelShapePackets);
        for (int i = 0; i < expressions; i++) {
            const u32 pk = mats + i * 0x40, sp = shapes + i * 0x3C;
            if (!mMem->isMapped(pk, 0x40) || !mMem->isMapped(sp, 0x3C)) return 0;
            mMem->write32(pk + kMatPacketMaterial, node);
            mMem->write32(pk + kMatPacketInitShape, sp);
            // J3DMatPacket::addShapePacket, unless it is in the list already (no loop of one)
            bool listed = false;
            for (u32 q = mMem->read32(pk + kMatPacketShapes), guard = 0; q && guard < 64 && mMem->isMapped(q, 8); q = mMem->read32(q + kShapePacketNext), guard++) listed |= q == sp;
            if (!listed) {
                if (const u32 first = mMem->read32(pk + kMatPacketShapes)) mMem->write32(sp + kShapePacketNext, first);
                mMem->write32(pk + kMatPacketShapes, sp);
            }
            mMem->write32(pk + kMatPacketTexture, tex);
            mMem->write32(pk + kMatPacketDL, mMem->read32(node + kMaterialSharedDL));
        }
        return std::max(expressions, 0);
    };

    // Building the puppets: one chain per model (the archive's name is written between them).
    auto startJob = [this, st, alloc, makeNpc, initLight, startBrk, startBva, brkFrame, initSound, shadowSphere, shadowPos, shadowDir, shadowLength, shadowCalc, putString]() {
        while (st->job < st->jobs.size()) {
            const Job& j = st->jobs[st->job];
            Puppet& p = st->puppets[j.puppet];
            PuppetPart& part = p.parts[j.part];
            const std::string& arc = part.archive;
            putString(kArchive, part.file.empty() ? arc : part.file, 0x20);
            static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
            if (trace) log("[coop] making " + (p.spare ? std::string("a spare's ") : p.name + "'s ") + (part.file.empty() ? arc : part.file) + (st->late ? " (mid-stage)" : ""));
            std::vector<GuestChain::Call> calls;
            // mid-stage: made from the stage's MEM2 heap (as the game makes what it creates while
            // playing: MR::CurrentHeapRestorer(MR::getSceneHeapGDDR3())), the heap put back after
            static const u32 becomeHeap = mSyms.addressOf("becomeCurrentHeap__7JKRHeapFv");
            const bool switchHeap = st->late && st->heapGddr && becomeHeap;
            if (switchHeap) calls.push_back({becomeHeap, {st->heapGddr}});
            st->jobAllocs = p.block == 0;
            st->allocAt = static_cast<u32>(calls.size());
            const u32 mtx = st->jobAllocs ? GuestChain::chainResult(st->allocAt) : p.block + kBlockMtx;
            if (st->jobAllocs) calls.push_back({alloc, {kBlockSize}});
            const u32 made = GuestChain::chainResult(static_cast<u32>(calls.size()));
            static const bool noPredress = std::getenv("G2C_NO_PREDRESS") != nullptr;  // testing
            if (const auto d = st->dressed.find(arc); !noPredress && d != st->dressed.end()) {
                // a face or hand dressed in an earlier scene: in this puppet's body's textures now
                // (its body is made first), if the data is still what it was
                const u32 data = d->second.data;
                const u32 nameTab = mMem->isMapped(data + kTreeNameTab, 4) ? mMem->read32(data + kTreeNameTab) : 0;
                const u32 res = mMem->isMapped(nameTab + kNameTabRes, 4) ? mMem->read32(nameTab + kNameTabRes) : 0;
                const u32 name0 = mMem->isMapped(res + 6, 2) ? res + mMem->read16(res + 6) : 0;
                const bool same = name0 && mMem->isMapped(name0, 1) && guest_string(*mMem, name0, 15) == d->second.joint0;
                u32 bodyData = 0;
                for (const PuppetPart& bp : p.parts)
                    if (bp.model && (bp.archive == "Mario" || bp.archive == "Luigi")) bodyData = mMem->read32(bp.model + kModelData);
                if (std::getenv("G2C_COOP_LOG")) {
                    char m[200];
                    std::snprintf(m, sizeof m, "[coop] pre-dress %s: data %08X (%s, was tex %08X names %08X), body data %08X (tex %08X names %08X)", arc.c_str(), data, same ? "same" : "gone",
                                  mMem->isMapped(data + kDataTextureName, 4) ? mMem->read32(data + kDataTexture) : 0, mMem->isMapped(data + kDataTextureName, 4) ? mMem->read32(data + kDataTextureName) : 0,
                                  bodyData, mMem->isMapped(bodyData + kDataTextureName, 4) ? mMem->read32(bodyData + kDataTexture) : 0, mMem->isMapped(bodyData + kDataTextureName, 4) ? mMem->read32(bodyData + kDataTextureName) : 0);
                    log(m);
                }
                if (same && bodyData && mMem->isMapped(bodyData + kDataTextureName, 4) && mMem->isMapped(data + kDataTextureName, 4)) {  // (none: a suit's puppet)
                    mMem->write32(data + kDataTexture, mMem->read32(bodyData + kDataTexture));
                    mMem->write32(data + kDataTextureName, mMem->read32(bodyData + kDataTextureName));
                } else if (!same) {
                    st->dressed.erase(d);
                }
            }
            calls.push_back({makeNpc, {st->actor, kName, kArchive, mtx}});
            calls.push_back({initLight, {made}});
            // Rosalina's materials read the screen until her "Normal" colour animation runs (as the costume does)
            // a costume copy's Rainbow Star colour animation (character_looks.cpp follows its slot's player)
            if (isModsCostume(arc) && !part.file.empty() && !discArchive(("ObjectData/" + part.file + ".arc").c_str(), "Star.brk").empty()) {
                putString(kStarAnim, "Star", 0x10);
                calls.push_back({startBrk, {made, kStarAnim}});
            }
            if (arc == "Rosetta") {
                putString(kAnim, "Normal", 0x10);
                calls.push_back({startBrk, {made, kAnim}});
            }
            // a princess's Boo (the Boo enemy's copy): see-through until its "Erase" colour animation
            // stands at frame 0 (opaque), as her own one does (character_looks.cpp)
            if (arc == "Teresa") {
                putString(kAnim, "Erase", 0x10);
                calls.push_back({startBrk, {made, kAnim}});
                GuestChain::Call frame{brkFrame, {made}};
                frame.hasF1 = true, frame.f1 = 0.0f;
                calls.push_back(frame);
            }
            // Yoshi's eyes: open, blinking now and then (Blink.bva, his eyes' shape visibility; with
            // none playing, his shut eyelids covered them)
            if (arc == "Yoshi" && !part.file.empty()) {
                putString(kAnim, "Blink", 0x10);
                calls.push_back({startBva, {made, kAnim}});
            }
            // Toad in his player's colour: a frame of Kinopio's ColorChange (as the costume shows it)
            if (part.colour >= 0) {
                putString(kAnim, "ColorChange", 0x10);
                calls.push_back({startBrk, {made, kAnim}});
                GuestChain::Call frame{brkFrame, {made}};
                frame.hasF1 = true, frame.f1 = toadFrame(part.colour);
                calls.push_back(frame);
            }
            if (st->jobAllocs) {
                // its shadow, as an NPC's: a round one cast on the ground below it (its first model
                // carries it; where from and which way are in the block, moved with the player)
                GuestChain::Call sphere{shadowSphere, {made}};
                sphere.hasF1 = true, sphere.f1 = arc == "Yoshi" ? 70.0 : 45.0;
                calls.push_back(sphere);
                calls.push_back({shadowPos, {made, kShadowSphereName, blockArg(kBlockShadowPos)}});
                calls.push_back({shadowDir, {made, kShadowSphereName, blockArg(kBlockShadowDir)}});
                GuestChain::Call length{shadowLength, {made, kShadowSphereName}};
                length.hasF1 = true, length.f1 = kShadowLength;
                calls.push_back(length);
                calls.push_back({shadowCalc, {made, kShadowSphereName}});
                // its sounds (the other player's, replayed): a sound object as Mario's (16 sounds,
                // named "Mario") that follows the point in the block
                calls.push_back({initSound, {made, 16, kMarioSoundName, blockArg(kBlockSoundPos), blockArg(kBlockZero)}});
            }
            if (switchHeap) calls.push_back({becomeHeap, {GuestChain::chainResult(0)}});  // the heap that was current
            st->build.start(std::move(calls));
            return true;
        }
        return false;
    };
    auto finishJob = [this, st, modelOf, jointsOf, dressFace, jointIndex]() {
        const Job& j = st->jobs[st->job];
        Puppet& p = st->puppets[j.puppet];
        PuppetPart& part = p.parts[j.part];
        const std::vector<u32>& r = st->build.results;
        std::size_t at = st->allocAt;
        if (st->jobAllocs) p.block = r.size() > at ? r[at++] : 0;
        part.actor = r.size() > at ? r[at] : 0;
        if (st->late && part.actor) st->lateConnect.push_back(part.actor);
        if (part.actor && mMem->isMapped(part.actor + kActorSoundHolder, 4)) {
            // no effects or sounds of its own (an NPC's follow its animations, which a puppet never
            // plays), but the first model's sound object made above, for the other player's sounds
            mMem->write32(part.actor + kActorEffectKeeper, 0);
            // That one's animation-sound checker (ActorSoundHolder +0x04, for the sounds a BCK
            // plays: ActorSoundHolder::update skips it when there is none) goes, as a puppet plays no
            // BCK (it read freed memory).
            const u32 holder = mMem->read32(part.actor + kActorSoundHolder);
            if (st->jobAllocs && holder && mMem->isMapped(holder, 8) && mMem->read32(holder)) {
                mMem->write32(holder + kSoundHolderAnimSync, 0);
                p.soundActor = part.actor;
            } else {
                mMem->write32(part.actor + kActorSoundHolder, 0);
            }
        }
        part.model = modelOf(part.actor);
        part.joints = jointsOf(part.model);
        log("[coop] " + (p.spare ? std::string("spare puppet") : "puppet for " + p.name) + ": "  + part.archive + (part.file.empty() ? "" : " (" + part.file + ")") + (part.model ? " made, " + std::to_string(part.joints) + " joints" : " not made"));
        // a face or a hand: dressed in its body's material (Mario's, or Luigi's)
        const bool face = part.archive == "MarioFace" || part.archive == "LuigiFace";
        const bool hand = part.archive == "MarioHandL" || part.archive == "MarioHandR";
        if (part.model && (face || hand)) {
            const char* from = face ? "Face0" : part.archive == "MarioHandL" ? "HandL0" : "HandR0";
            const std::string faceBody = part.archive == "MarioFace" ? "Mario" : "Luigi";
            for (const PuppetPart& b : p.parts)
                if (b.model && (b.archive == "Mario" || b.archive == "Luigi") && (!face || b.archive == faceBody))
                    part.expressions = dressFace(b.model, part.model, from);
            // none to dress it in (a puppet made for a suit): never drawn, its textures being a body's
            part.undressed = part.expressions <= 0 && std::none_of(p.parts.begin(), p.parts.end(), [](const PuppetPart& b) { return b.model && (b.archive == "Mario" || b.archive == "Luigi"); });
            if (part.expressions > 0) {
                const u32 data = mMem->read32(part.model + kModelData);
                if (std::find(st->faceData.begin(), st->faceData.end(), data) == st->faceData.end()) st->faceData.push_back(data);
                CoopState::Dressed d;
                d.data = data;
                const u32 nameTab = mMem->isMapped(data + kTreeNameTab, 4) ? mMem->read32(data + kTreeNameTab) : 0;
                const u32 res = mMem->isMapped(nameTab + kNameTabRes, 4) ? mMem->read32(nameTab + kNameTabRes) : 0;
                if (mMem->isMapped(res + 6, 2)) d.joint0 = guest_string(*mMem, res + mMem->read16(res + 6), 15);
                if (!d.joint0.empty()) st->dressed[part.archive] = d;
                log("[coop]   its " + std::string(face ? "face" : "hand") + " dressed as Mario's: " + std::to_string(part.expressions) + (face ? " expressions" : " poses"));
            }
        }
        // Yoshi's hands: one of their poses shows (joints 1..n), as Mario's
        if (part.model && (part.archive == "YoshiHandL" || part.archive == "YoshiHandR")) {
            part.expressions = std::max(part.joints - 1, 0);
            const u32 data = mMem->read32(part.model + kModelData);
            if (std::find(st->faceData.begin(), st->faceData.end(), data) == st->faceData.end()) st->faceData.push_back(data);
        }
        // G2C_COOP_TEXLOG=1 (testing): a body's textures (data address, pixel address, a checksum of
        // the first 64 bytes), as made
        if (std::getenv("G2C_COOP_TEXLOG") && part.model && (part.archive == "Mario" || part.archive == "Luigi")) {
            const u32 data = mMem->read32(part.model + kModelData);
            const u32 tex = mMem->isMapped(data + kDataTextureName, 4) ? mMem->read32(data + kDataTexture) : 0;
            const u32 n = mMem->isMapped(tex, 8) ? mMem->read16(tex) : 0, res = n ? mMem->read32(tex + 4) : 0;
            std::string line = "[coop] texlog " + part.archive + " data " + std::to_string(data) + ":";
            for (u32 i = 0; i < n && i < 4; i++) {
                const u32 hdr = res + i * 0x20;
                if (!mMem->isMapped(hdr, 0x20)) break;
                const u32 px = hdr + mMem->read32(hdr + 0x1C);
                u32 sum = 0;
                for (u32 k = 0; k < 64 && mMem->isMapped(px + k, 1); k++) sum = sum * 31 + mMem->read8(px + k);
                char t[48];
                std::snprintf(t, sizeof t, " %08X=%08X", px, sum);
                line += t;
            }
            log(line);
        }
        // a Boo accessory (its slot copy: Coop<archive><slot>): its joint moved out of the Boo's face
        if (part.model && isBooExtra(part.archive) && part.file.size() > part.archive.size() + 4)
            for (int c = 0; c < static_cast<int>(Character::Count); c++) {
                const CharacterInfo& info = characterInfo(c);
                const BooAccessory* acc = booAccessoryOf(static_cast<Character>(c));
                if (!acc || !info.costume || part.archive != info.costume) continue;
                part.accessoryJoint = jointIndex(part.model, acc->joint), part.accessoryForward = acc->puppetForward;
            }
        // Mario's body: its own hands never show (his hands are their own models)
        if (part.model && (part.archive == "Mario" || part.archive == "Luigi"))
            for (const char* h : {"HandL0", "HandR0"})
                if (const int j = jointIndex(part.model, h); j >= 0) part.hideJoints.push_back(j);
        st->job++;
    };
    // Puppets only in a stage that is played: not in the file select, which has a Mario of its own
    // (an extra model there kept its Start button from answering). So the stage's name is asked
    // first (MR::getCurrentStageName), then the models are made.
    // A puppet for each other player (none is anyone's yet: each frame a player takes the free one
    // that fits them best), and spares for those to come, up to the session's size (at most 3).
    // A player's puppet's models: their archives, in their colours, from the copies made for puppets.
    // the stage's rides (a Star Ball, a Fluzzard): every puppet gets their models too, from the
    // puppets' own copies, shown only while its player rides one (a part a state doesn't carry
    // stays hidden, as a spare's Yoshi). The rides are made after Mario's hands, where puppets are
    // planned, so they come from the stage: the disc's placement data has a Star Ball (Tamakoro)
    // only in TamakoroPlanetGalaxy and TamakoroSliderGalaxy and a Fluzzard (GliBird) only in
    // JungleGliderGalaxy and ChallengeGliderGalaxy (no zone places either)
    // ... and the water cannon's bubble (WaterBullet), shown while its player is in a co-op bubble
    // (in the character's colour, from its tinted copy; a spare, whose player isn't known yet, the
    // water's own colour)
    auto addBubble = [this](std::vector<PuppetPart>& parts, int character) {
        PuppetPart part{kCoopBubbleArchive};
        if (character >= 0 && discHasFile("ObjectData/" + coopBubbleArchive(character) + ".arc")) part.file = coopBubbleArchive(character);
        else if (discHasFile("ObjectData/" + coopBodyArchive(kCoopBubbleArchive) + ".arc")) part.file = coopBodyArchive(kCoopBubbleArchive);
        parts.push_back(std::move(part));
    };
    auto addRides = [this, st](std::vector<PuppetPart>& parts) {
        for (const char* archive : st->stageRides) {
            if (std::any_of(parts.begin(), parts.end(), [&](const PuppetPart& q) { return q.archive == archive; })) continue;
            PuppetPart part{archive};
            if (discHasFile("ObjectData/" + coopBodyArchive(archive) + ".arc")) part.file = coopBodyArchive(archive);
            parts.push_back(std::move(part));
        }
    };
    auto partsOf = [this, puppetArchives, addRides, addBubble](const CoopRemote& r) {
        std::vector<PuppetPart> parts;
        const std::vector<std::string> arcs = puppetArchives(r);
        for (const std::string& a : arcs) {
            PuppetPart part{a};
            // their colours: Yoshi from his copy in that colour (when the launcher made it),
            // Toad by his colour animation
            if (a == "Yoshi" && r.info.yoshiColour < std::size(kYoshiColours) && discHasFile("ObjectData/" + coopYoshiArchive(r.info.yoshiColour) + ".arc"))
                part.file = coopYoshiArchive(r.info.yoshiColour);
            if ((a == "YoshiHandL" || a == "YoshiHandR") && r.info.yoshiColour < std::size(kYoshiColours) &&
                discHasFile("ObjectData/" + coopYoshiHandArchive(a == "YoshiHandR", r.info.yoshiColour) + ".arc"))
                part.file = coopYoshiHandArchive(a == "YoshiHandR", r.info.yoshiColour);
            if (isToadArchive(a)) part.colour = std::clamp<int>(r.info.toadColour, 0, 4);
            // a mods costume: from its copy for this player's slot (their power-up colours on it)
            if (isModsCostume(a) && discHasFile("ObjectData/" + coopCostumeArchive(a, coopSlotOf(r.info.id)) + ".arc")) part.file = coopCostumeArchive(a, coopSlotOf(r.info.id));
            // Mario's and Luigi's models: from the puppets' own copies
            for (const char* b : kCoopBodyArchives)
                if (a == b && discHasFile("ObjectData/" + coopBodyArchive(a) + ".arc")) part.file = coopBodyArchive(a);
            // a Boo body, the Boo enemy, Rock's body: from its copy for this player's slot (painted for them);
            // Toad's and the Chimp's model too, but only as their Boo's accessory (as themselves, their
            // own copy above)
            const bool boo = std::any_of(arcs.begin(), arcs.end(), [](const std::string& x) { return x.rfind("Teresa", 0) == 0; });
            for (const char* b : kCoopSlotArchives)
                if (a == b && (boo || !isBooExtra(a)) && discHasFile("ObjectData/" + coopCostumeArchive(a, coopSlotOf(r.info.id)) + ".arc")) part.file = coopCostumeArchive(a, coopSlotOf(r.info.id));
            parts.push_back(std::move(part));
        }
        addRides(parts);
        addBubble(parts, r.info.bubbleCharacter);  // (the character they chose: Luigi green from the start)
        return parts;
    };
    auto planPuppets = [this, st, partsOf, addRides, addBubble](const std::string& stage) {
        st->puppets.clear(), st->jobs.clear(), st->job = 0;
        st->stageRides.clear();
        if (stage == "TamakoroPlanetGalaxy" || stage == "TamakoroSliderGalaxy") st->stageRides.push_back("Tamakoro");
        if (stage == "JungleGliderGalaxy" || stage == "ChallengeGliderGalaxy") st->stageRides.push_back("GliBird");
        if (!st->stageRides.empty()) log(std::string("[coop] puppets carry the stage's ride: ") + st->stageRides[0]);
        auto add = [st](Puppet&& p) {
            for (std::size_t k = 0; k < p.parts.size() && k < kPuppetMaxParts; k++) st->jobs.push_back({st->puppets.size(), k});
            st->puppets.push_back(std::move(p));
        };
        int others = 0;
        for (const CoopRemote& r : coopNet->remotes()) {
            if (!r.info.present || r.info.id == coopNet->localId()) continue;
            Puppet p;
            p.player = r.info.id, p.name = r.info.name;
            p.parts = partsOf(r);
            if (p.parts.empty()) continue;
            add(std::move(p));
            others++;
        }
        const int spares = std::clamp(std::min(coopNet->maxPlayers(), 4) - 1 - others, 0, 3);
        for (int k = 0; k < spares; k++) {
            Puppet p;
            p.spare = true;
            p.parts = {{"Mario"}, {"MarioFace"}, {"MarioHandL"}, {"MarioHandR"}};
            for (PuppetPart& part : p.parts)
                if (discHasFile("ObjectData/" + coopBodyArchive(part.archive) + ".arc")) part.file = coopBodyArchive(part.archive);
            // and a Yoshi, for whoever rides one (or plays as him): green, from his copy (a spare
            // doesn't know its player's colour; the disc's Yoshi would take this player's own)
            PuppetPart yoshi{"Yoshi"};
            if (discHasFile("ObjectData/" + coopYoshiArchive(0) + ".arc")) yoshi.file = coopYoshiArchive(0);
            p.parts.push_back(std::move(yoshi));
            for (const bool right : {false, true}) {
                PuppetPart hand{right ? "YoshiHandR" : "YoshiHandL"};
                if (discHasFile("ObjectData/" + coopYoshiHandArchive(right, 0) + ".arc")) hand.file = coopYoshiHandArchive(right, 0);
                p.parts.push_back(std::move(hand));
            }
            addRides(p.parts);
            addBubble(p.parts, -1);
            add(std::move(p));
        }
        // and a Luigi spare: a player who switches between Mario and Luigi mid-stage (the pause
        // menu's switch reloads only their own stage) is shown as themself, not as the Mario spare
        // or their old puppet, until this stage loads again
        {
            Puppet p;
            p.spare = true;
            p.parts = {{"Luigi"}, {"LuigiFace"}, {"MarioHandL"}, {"MarioHandR"}};
            for (PuppetPart& part : p.parts)
                if (discHasFile("ObjectData/" + coopBodyArchive(part.archive) + ".arc")) part.file = coopBodyArchive(part.archive);
            addBubble(p.parts, -1);
            add(std::move(p));
        }
        // and the water bubble round this player, when they are in a co-op bubble
        {
            Puppet p;
            p.selfBubble = true;
            addBubble(p.parts, qolValue(Qol::Character));  // (the chosen character's, as the others show it)
            add(std::move(p));
        }
    };
    // the block just allocated (a job's first model): out of sight until the network places it, and
    // the job's calls that refer to it (blockArg) given its address
    auto patchBlock = [this, st](CpuContext& c) {
        if (st->jobAllocs && st->build.next == st->allocAt + 1 && st->build.results.size() == st->allocAt && mMem->isMapped(c.gpr[3], kBlockSize)) {
            for (u32 q = 0; q < kBlockSize; q += 4) mMem->write32(c.gpr[3] + q, 0);
            writeM34(*mMem, c.gpr[3] + kBlockMtx, hiddenMtx());
            mMem->write32(c.gpr[3] + kBlockShadowPos + 4, std::bit_cast<u32>(-1.0e6f));
            mMem->write32(c.gpr[3] + kBlockShadowDir + 4, std::bit_cast<u32>(-1.0f));
            for (GuestChain::Call& call : st->build.calls)
                for (u32& a : call.a)
                    if ((a & 0xFFFFFF00u) == 0xFFFFFD00u) a = c.gpr[3] + (a & 0xFF);
        }
    };
    hook("initHand__10MarioActorFv", [this, st, initHand, stageName, startJob, finishJob, planPuppets, putString, patchBlock](CpuContext& c) {
        if (st->build.running && st->probing) {
            if (st->build.step(c, initHand)) return true;
            st->probing = false;
            const u32 at = st->build.results.empty() ? 0 : st->build.results[0];
            st->heapGddr = st->build.results.size() > 1 ? st->build.results[1] : 0;
            st->fileCache = st->build.results.size() > 2 ? st->build.results[2] : 0;
            const std::string stage = at && mMem->isMapped(at, 1) ? guest_string(*mMem, at, kCoopGalaxyLen - 1) : std::string();
            if (stage.empty() || stage == "FileSelect") return false;
            planPuppets(stage);
            if (st->jobs.empty()) return false;
            putString(kName, "CoopPlayer", 0x10);
            log("[coop] making " + std::to_string(st->puppets.size()) + " puppet(s) in " + stage);
            if (startJob()) return st->build.step(c, initHand);
            return false;
        }
        if (st->build.running) {
            // the block was just allocated: out of sight until the network places it
            patchBlock(c);
            if (st->build.step(c, initHand)) return true;
            finishJob();
            if (startJob()) return st->build.step(c, initHand);
            return false;
        }
        if (st->built || !coopNet->active()) return false;
        st->built = true;
        st->actor = c.gpr[3];
        st->puppets.clear(), st->jobs.clear(), st->job = 0;
        st->probing = true;  // (alone too: the spares are for players who join)
        static const u32 sceneHeapGddr = mSyms.addressOf("getSceneHeapGDDR3__2MRFv");
        static const u32 fileCacheHeap = mSyms.addressOf("getFileCacheHeap__2MRFv");
        st->build.start({{stageName}, {sceneHeapGddr}, {fileCacheHeap}});
        return st->build.step(c, initHand);
    });

    // Every frame, while this player's Mario runs: send his state, place the puppets, then (a chain
    // of game calls) read the stage and project the name tags.
    // The spares' Yoshi (coopYoshiArchive(0): his textures renamed, "yoshiGreen" and so on) painted
    // in colour k (0: his green back).
    auto paintSpareYoshi = [this, st](u32 model, int k) {
        k = std::clamp(k, 0, static_cast<int>(std::size(kYoshiColours)) - 1);
        st->spareYoshiColour = k;
        const u32 data = mMem->read32(model + kModelData);
        if (!mMem->isMapped(data + kDataTextureName, 4)) return;
        const u32 tex = mMem->read32(data + kDataTexture), names = mMem->read32(data + kDataTextureName);
        if (!mMem->isMapped(tex, 8) || !mMem->isMapped(names + kNameTabRes, 4)) return;
        const u32 n = mMem->read16(tex), res = mMem->read32(tex + 4), ntab = mMem->read32(names + kNameTabRes);
        static const char* const kNames[] = {"yoshiGreen", "yoshiHand", "yoshiEtc", "yoshiShoes", "yoshiWhite", "yoshiEgg"};
        int painted = 0;
        for (u32 i = 0; i < n && i < 64 && mMem->isMapped(ntab + 4 + i * 4, 4); i++) {
            const u32 hdr = res + i * 0x20;
            if (!mMem->isMapped(hdr, 0x20) || mMem->read8(hdr) != CMPR) continue;
            const std::string name = guest_string(*mMem, ntab + mMem->read16(ntab + 4 + i * 4 + 2), 31);
            if (std::none_of(std::begin(kNames), std::end(kNames), [&](const char* y) { return name == y; })) continue;
            const u32 w = mMem->read16(hdr + 2), h = mMem->read16(hdr + 4), addr = hdr + mMem->read32(hdr + 0x1C), bytes = textureByteSize(w, h, CMPR);
            if (!mMem->isMapped(addr, bytes)) continue;
            std::vector<u8>& green = st->spareYoshiGreen[addr];
            if (green.size() != bytes) {
                green.resize(bytes);
                for (u32 q = 0; q < bytes; q++) green[q] = mMem->read8(addr + q);
            }
            std::vector<u8> out = green;
            if (k > 0) cmprRepaint(out.data(), w, h, [k](u32, u32, u32 px) { return yoshiPaint(px, k); });
            for (u32 q = 0; q < bytes; q++) mMem->write8(addr + q, out[q]);
            painted++;
        }
        log("[coop] the spares' Yoshi painted in colour " + std::to_string(k) + " (" + std::to_string(painted) + " textures)");
    };
    hook("updateBehavior__10MarioActorFv", [this, st, undoLateRequests, paintSpareYoshi, addHands, shapesOf, brkFrame, startSound, startLevelSound, behavior, modelOf, jointsOf, anmOf, localParts, stageName, scenarioNo, screenW, screenH, screenPos, isLuigi, startJob, finishJob, patchBlock, partsOf](CpuContext& c) {
        // models made mid-stage: their jobs' chains, between frames
        if (st->late && st->build.running && !st->frame.running) {
            patchBlock(c);
            if (st->build.step(c, behavior)) return true;
            finishJob();
            if (startJob()) return st->build.step(c, behavior);
            st->late = false;
            undoLateRequests();
            return false;
        }
        if (st->lateStart && !st->frame.running && !st->build.running) {
            st->lateStart = false, st->late = true;
            for (Puppet& np : st->latePending) {
                for (std::size_t k = 0; k < np.parts.size() && k < kPuppetMaxParts; k++) st->jobs.push_back({st->puppets.size(), k});
                st->puppets.push_back(std::move(np));
            }
            st->latePending.clear();
            if (startJob()) return st->build.step(c, behavior);
            st->late = false;
            undoLateRequests();
        }
        if (st->frame.running) {
            if (st->frame.step(c, behavior)) return true;
            mCoopApplying = false;
            const std::vector<u32>& r = st->frame.results;
            if (st->soloWhere) {
                st->soloWhere = false;
                if (r.size() == 2) {
                    const std::string g = r[0] && mMem->isMapped(r[0], 1) ? guest_string(*mMem, r[0], kCoopGalaxyLen - 1) : std::string();
                    coopNet->setLocalInfo(static_cast<u8>(qolValue(Qol::Character)), g, static_cast<s32>(r[1]), 0, toadColourOf(*this), yoshiColourOf(*this), static_cast<u8>(qolValue(Qol::Character)));
                }
                return false;
            }
            if (r.size() >= 5) {
                st->luigi = r[4] != 0;
                st->galaxy = r[0] && mMem->isMapped(r[0], 1) ? guest_string(*mMem, r[0], kCoopGalaxyLen - 1) : std::string();
                st->scenario = static_cast<s32>(r[1]);
                const float w = r[2] > 0 && r[2] < 4096 ? static_cast<float>(r[2]) : 640.0f, h = r[3] > 0 && r[3] < 4096 ? static_cast<float>(r[3]) : 456.0f;
                std::vector<CoopTag> tags;
                for (std::size_t k = 0; k < st->asked.size() && 5 + k < r.size(); k++) {
                    const Puppet& p = st->puppets[st->asked[k]];
                    if (!p.block || !p.bound) continue;
                    if (coopPartyBlocks(p.player)) continue;  // a seeker's screen has no hider's tag (Hide and Seek)
                    if (coopPartyRound() && !coopPartyRole(p.player)) continue;  // (nor anyone's of a player only watching)
                    float x = mMem->read_f32(p.block + kBlockScreen) / (w * 0.5f) - 1.0f, y = mMem->read_f32(p.block + kBlockScreen + 4) / (h * 0.5f) - 1.0f;
                    if (!r[5 + k]) {
                        // behind the camera: only which way they are, far off the picture (for the arrow at its edge)
                        if (!mCoopViewSet) continue;
                        const float* v = mCoopView;
                        const float vx = (v[0] * p.head[0] + v[1] * p.head[1] + v[2] * p.head[2] + v[3]) * h / w;
                        const float vy = -(v[4] * p.head[0] + v[5] * p.head[1] + v[6] * p.head[2] + v[7]);
                        const float big = std::max(std::fabs(vx), std::fabs(vy));
                        x = big > 0 ? vx / big * 10.0f : 0.0f, y = big > 0 ? vy / big * 10.0f : 10.0f;
                    }
                    if (!std::isfinite(x) || !std::isfinite(y)) continue;
                    CoopTag t;
                    t.name = p.name;
                    const CoopPlayerInfo& info = coopNet->remotes()[p.player].info;
                    t.character = info.characterId, t.toadColour = info.toadColour, t.yoshiColour = info.yoshiColour;
                    t.x = x, t.y = y;
                    t.distance = p.distance;
                    t.bubble = p.bubble;
                    t.role = static_cast<u8>(coopPartyRole(p.player));
                    t.depth = -(mCoopView[8] * p.head[0] + mCoopView[9] * p.head[1] + mCoopView[10] * p.head[2] + mCoopView[11]);
                    tags.push_back(std::move(t));
                }
                // this player's own bubble
                if (const std::size_t k = 5 + st->asked.size(); st->selfAsked && k < r.size() && r[k]) {
                    const float x = mMem->read_f32(kSelfScreen), y = mMem->read_f32(kSelfScreen + 4);
                    float at[3];
                    if (std::isfinite(x) && std::isfinite(y) && coopBubbleSelf(at)) {
                        CoopTag t;
                        t.self = t.bubble = true;
                        t.character = qolValue(Qol::Character), t.toadColour = toadColourOf(*this), t.yoshiColour = yoshiColourOf(*this);
                        t.x = x / (w * 0.5f) - 1.0f, t.y = y / (h * 0.5f) - 1.0f;
                        t.depth = -(mCoopView[8] * at[0] + mCoopView[9] * at[1] + mCoopView[10] * at[2] + mCoopView[11]);
                        tags.push_back(std::move(t));
                    }
                }
                // G2C_COOP_LOG=1 (testing): every 2 seconds, where each other player is and their tag
                static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
                if (trace && mMmio.viFrames() % 120 == 0) {
                    char b[320];
                    std::snprintf(b, sizeof b, "[coop] stage %s #%d, %zu other player(s), %zu tag(s), sounds sent %u, played %u", st->galaxy.c_str(), st->scenario, st->puppets.size(),
                                  tags.size(), st->soundsSent, st->soundsPlayed);
                    log(b);
                    for (const Puppet& p : st->puppets) {
                        if (!p.bound) continue;
                        // their animation by name when this player's Mario has played it too (same game, same names)
                        char anim[80];
                        auto known = st->animNames.find(p.anim);
                        if (!p.anim) std::snprintf(anim, sizeof anim, "unknown");
                        else if (known != st->animNames.end()) std::snprintf(anim, sizeof anim, "%s %.1f", known->second.c_str(), p.animFrame);
                        else std::snprintf(anim, sizeof anim, "#%08X %.1f", p.anim, p.animFrame);
                        std::snprintf(b, sizeof b, "[coop]   player %d %s (%s): %s, head at %.0f %.0f %.0f, %.0f away, posed %d, animation %s", p.player, p.name.c_str(),
                                      p.spare ? "spare" : p.parts[0].archive.c_str(), p.shown ? "shown" : "hidden", p.head[0], p.head[1], p.head[2], p.distance,
                                      static_cast<int>(std::count_if(p.parts.begin(), p.parts.end(), [](const PuppetPart& q) { return q.posed && q.model; })), anim);
                        log(b);
                    }
                    for (const CoopTag& t : tags) {
                        std::snprintf(b, sizeof b, "[coop]   tag %s at %.2f %.2f", t.name.c_str(), t.x, t.y);
                        log(b);
                    }
                }
                // the World Map: each other player's head icon over their galaxy's (two in one galaxy side by side)
                {
                    std::size_t k = 5 + st->asked.size() + (st->selfAsked ? 1 : 0);
                    std::unordered_map<u32, int> perIcon;
                    for (const auto& [player, slot] : st->mapAsked) {
                        const bool front = k < r.size() && r[k];
                        k++;
                        if (!front) continue;
                        const float x = mMem->read_f32(slot + 0x10), y = mMem->read_f32(slot + 0x14);
                        if (!std::isfinite(x) || !std::isfinite(y)) continue;
                        const CoopPlayerInfo& info = coopNet->remotes()[player].info;
                        CoopTag t;
                        t.mapIcon = true;
                        t.name = info.name, t.character = info.characterId, t.toadColour = info.toadColour, t.yoshiColour = info.yoshiColour;
                        const u32 at = mMem->read32(slot) ^ mMem->read32(slot + 8);
                        t.x = x / (w * 0.5f) - 1.0f + 0.07f * static_cast<float>(perIcon[at]++), t.y = y / (h * 0.5f) - 1.0f;
                        tags.push_back(std::move(t));
                    }
                }
                std::lock_guard<std::mutex> g(mCoopTagLock);
                mCoopTags = std::move(tags);
            }
            // the character shown: Luigi chosen while the game still plays Mario (chosen before it
            // started: the pause menu's switch makes him Luigi) is Mario to the others, tag and model alike
            int shownCharacter = qolValue(Qol::Character);
            if (shownCharacter == static_cast<int>(Character::Luigi) && !st->luigi) shownCharacter = static_cast<int>(Character::Mario);
            mCoopShownCharacter = shownCharacter;
            // (G2C_YOSHI_COLOUR_AT=<VI frame>:<colour index>, testing: Yoshi's colour changed then, as in Settings)
            if (static const char* yc = std::getenv("G2C_YOSHI_COLOUR_AT"); yc && std::strchr(yc, ':')) {
                static bool done = false;
                if (!done && mMmio.viFrames() >= std::strtoull(yc, nullptr, 10))
                    done = true, qol.v[static_cast<int>(Qol::YoshiColor)].store(std::atoi(std::strchr(yc, ':') + 1));
            }
            coopNet->setLocalInfo(static_cast<u8>(shownCharacter), st->galaxy, st->scenario, st->standIns, toadColourOf(*this), yoshiColourOf(*this), static_cast<u8>(qolValue(Qol::Character)));
            return false;
        }
        const u32 actor = c.gpr[3];
        if (st->actor && actor != st->actor) return false;
        mCoopBehaviorVi = mMmio.viFrames();
        mCoopInStage = true;
        if (!coopNet->active()) {
            // a seeker frozen for Hide and Seek when the session ended (the host quit, a disconnect): free again
            static const u32 onCtl = mSyms.addressOf("onPlayerControl__2MRFb");
            if (onCtl && coopPartyUnfreeze()) {
                st->frame.start({{onCtl, {1}}});
                return st->frame.step(c, behavior);
            }
            // this stage and mission, once a second (CoopNet::localWhere: Discord's status, solo too)
            if (mMmio.viFrames() >= st->soloWhereVi + 60) {
                st->soloWhereVi = mMmio.viFrames(), st->soloWhere = true;
                st->frame.start({{stageName}, {scenarioNo}});
                return st->frame.step(c, behavior);
            }
            for (Puppet& p : st->puppets)
                if (p.block && p.shown) writeM34(*mMem, p.block + kBlockMtx, hiddenMtx()), p.shown = false;
            std::lock_guard<std::mutex> g(mCoopTagLock);
            mCoopTags.clear();
            return false;
        }
        // --- this player: last frame's final pose (every model's joints are done by now)
        const u32 body = modelOf(actor);
        float myPos[3] = {};
        if (body && mMem->isMapped(body + kModelBaseMtx, 0x30)) {
            M34 base = readM34(*mMem, body + kModelBaseMtx);
            // in a bubble the joints are measured from its centre, the place both sides draw the pose
            // from (riding Yoshi, Mario's base is the saddle, off the centre)
            float bubbleAt[3];
            const bool inBubble = coopBubbleSelf(bubbleAt);
            if (inBubble)
                for (int i = 0; i < 3; i++) base.m[i][3] = bubbleAt[i];
            const M34 inv = inverse(base);
            PlayerState s;
            s.tick = static_cast<u32>(mMmio.viFrames());
            s.characterId = static_cast<u8>(qolValue(Qol::Character));
            const u16 mode = mMem->read16(actor + kPlayerMode);
            s.powerUpId = static_cast<u8>(mode);
            mCoopPowerUp = mode;
            const u32 mario = mMem->read32(actor + kMarioMario);
            // in the air: Mario +0x0C without 0x40000000 (on the ground, what MarioAccess::isOnGround reads)
            const bool inAir = mMem->isMapped(mario + 0x0C, 4) && !(mMem->read32(mario + 0x0C) & 0x40000000u);
            s.actionFlags = static_cast<u8>((mode == kModeYoshi ? kCoopRidingYoshi : 0) | (inAir ? kCoopInAir : 0));
            // spinning: Mario +0x0C bit 0x10000 (what MR::isPlayerSwingAction tests)
            if (mMem->isMapped(mario + 0x0C, 4) && (mMem->read32(mario + 0x0C) & 0x10000u)) s.actionFlags |= kCoopSpinning;
            s.faceVariant = mMem->read8(actor + kFaceVariantNo);
            // his animation and its frame (XanimePlayer::getCurrentBckName, and its frame control)
            {
                const u32 mm = mMem->read32(actor + kActorModelManager);
                const u32 xp = mMem->isMapped(mm + kMmXanime, 4) ? mMem->read32(mm + kMmXanime) : 0;
                const u32 nameAt = xp && mMem->isMapped(xp + kXanimeBckName, 4) ? mMem->read32(xp + kXanimeBckName) : 0;
                if (nameAt && mMem->isMapped(nameAt, 1)) {
                    const std::string name = guest_string(*mMem, nameAt, 63);
                    s.bckAnimHash = coopAnimHash(name);
                    // spinning, ground-pounding (the others' dust; PvP pushes)
                    if (name.find("Spin") != std::string::npos) s.actionFlags |= kCoopSpinning;
                    if (name.rfind("HipDrop", 0) == 0) s.actionFlags |= kCoopGroundPound;
                    if (st->animNames.size() < 4096) st->animNames.emplace(s.bckAnimHash, name);
                    const u32 fc = mMem->read32(xp + kXanimeFrameCtrl);
                    if (fc && mMem->isMapped(fc + kFrameCtrlFrame, 4)) s.bckFrame = mMem->read_f32(fc + kFrameCtrlFrame);
                }
            }
            float q[4], t[3], sc[3];
            decompose(base, q, t, sc);
            for (int i = 0; i < 3; i++) s.pos[i] = myPos[i] = t[i];
            if (inBubble) s.actionFlags |= kCoopBubble;  // (s.pos is its centre, from base)
            for (int i = 0; i < 4; i++) s.rotQuat[i] = q[i];
            s.scale = sc[1];
            for (int i = 0; i < 3; i++) s.vel[i] = st->haveLast ? t[i] - st->lastPos[i] : 0.0f, st->lastPos[i] = t[i];
            st->haveLast = true;
            std::vector<std::pair<u32, std::string>> parts;
            localParts(actor, parts);
            // Someone shows this player with a spare Mario: Mario's own models too (a costume and
            // Yoshi are posed from his skeleton, so it moves as they do), unless they are sent already.
            bool asked = false;
            for (const CoopRemote& r : coopNet->remotes()) asked |= r.info.present && r.info.id != coopNet->localId() && ((r.info.standIns >> coopNet->localId()) & 1);
            bool haveBase = false;
            for (const auto& pr : parts) haveBase |= pr.second == "Mario" || pr.second == "Luigi";
            if (asked && !haveBase) {
                if (const u32 b = modelOf(actor)) parts.push_back({b, st->luigi ? "Luigi" : "Mario"});
                const u32 face = mMem->isMapped(actor + kFacePiece, 4) ? mMem->read32(actor + kFacePiece) : 0;
                if (const u32 fm = modelOf(face)) parts.push_back({fm, st->luigi ? "LuigiFace" : "MarioFace"});
                addHands(actor, parts);
            }
            if (asked != st->sendingBase) log(asked ? "[coop] sending Mario's skeleton too (another player shows this one with a spare)" : "[coop] no longer sending Mario's skeleton");
            st->sendingBase = asked;
            for (const auto& [model, archive] : parts) {
                const int n = jointsOf(model);
                const u32 anm = anmOf(model);
                if (n <= 0 || n > kCoopMaxJoints || !anm || !mMem->isMapped(anm, n * 0x30u)) continue;
                CoopPart part;
                part.archive = archive;
                // the face's expression and the hands' poses (which of their joints 1..n shows)
                if (archive == "MarioFace" || archive == "LuigiFace") part.select = s.faceVariant;
                else if (archive == "MarioHandL") part.select = mMem->read8(actor + kHandPoseL);
                else if (archive == "MarioHandR") part.select = mMem->read8(actor + kHandPoseR);
                else if (archive == "YoshiHandL" || archive == "YoshiHandR") {
                    const u32 holder = mMem->isMapped(actor + kMarioYoshiHolder, 4) ? mMem->read32(actor + kMarioYoshiHolder) : 0;
                    const u32 yoshi = holder && mMem->isMapped(holder, 4) ? mMem->read32(holder) : 0;
                    const u32 set = yoshi && mMem->isMapped(yoshi + kYoshiHands, 4) ? mMem->read32(yoshi + kYoshiHands) : 0;
                    const u32 ctl = set && mMem->isMapped(set + kYoshiHandCtlR, 4) ? mMem->read32(set + (archive == "YoshiHandL" ? kYoshiHandCtlL : kYoshiHandCtlR)) : 0;
                    if (ctl && mMem->isMapped(ctl + kHandCtlPose, 1)) part.select = mMem->read8(ctl + kHandCtlPose);
                }
                // the shapes it hides now (Yoshi's eyes blink by hiding and showing shapes)
                const std::vector<u32> shapes = shapesOf(mMem->read32(model + kModelData));
                for (std::size_t k = 0; k < shapes.size() && k < 64; k++)
                    if (mMem->read32(shapes[k] + kShapeFlags) & 1) part.hidden |= u64(1) << k;
                {  // G2C_COOP_LOG=1 (testing): each part's hidden shapes, when they change
                    static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
                    static std::map<std::string, u64> last;
                    if (trace && (!last.count(archive) || last[archive] != part.hidden)) {
                        last[archive] = part.hidden;
                        char b[128];
                        std::snprintf(b, sizeof b, "[coop] sending %s: %zu shapes, hidden %016llX", archive.c_str(), shapes.size(), static_cast<unsigned long long>(part.hidden));
                        log(b);
                    }
                }
                part.joints.reserve(n);
                for (int i = 0; i < n; i++) part.joints.push_back(packJoint(mul(inv, readM34(*mMem, anm + i * 0x30))));
                s.parts.push_back(std::move(part));
            }
            // its sounds: the ones started since the last state, and the one-shot ones of the last
            // two states again (each is played once, by its tick)
            for (CoopSound& snd : st->pendingSounds) snd.tick = s.tick, st->recentSounds.push_back(snd);
            st->soundsSent += static_cast<u32>(st->pendingSounds.size());
            st->pendingSounds.clear();
            std::erase_if(st->recentSounds, [&](const CoopSound& x) { return x.tick + 2 < s.tick || (x.level && x.tick != s.tick); });
            const std::size_t skip = st->recentSounds.size() > kCoopMaxSounds ? st->recentSounds.size() - kCoopMaxSounds : 0;
            s.sounds.assign(st->recentSounds.begin() + static_cast<std::ptrdiff_t>(skip), st->recentSounds.end());
            // this player's one-shot sounds still playing after 0.75 s: said again, so the others' go on
            {
                const u64 now = mMmio.viFrames();
                std::erase_if(st->ownSes, [&](const LiveSe& e) { return !mMem->isMapped(e.handle, 4) || mMem->read32(e.handle) != e.sound || now > e.started + 60 * 60 * 10; });
                for (const LiveSe& e : st->ownSes)
                    if (now > e.started + 45 && s.sounds.size() < static_cast<std::size_t>(kCoopMaxSounds)) {
                        CoopSound a;
                        a.tick = s.tick, a.id = e.id, a.level = kSoundAlive;
                        s.sounds.push_back(a);
                    }
            }
            coopNet->sendState(s);
            if (st->sent++ == 0) {
                std::string what;
                for (const CoopPart& p : s.parts) what += " " + p.archive + "(" + std::to_string(p.joints.size()) + ")";
                log("[coop] sending this player's state:" + what + ", " + std::to_string(CoopNet::encodeState(s).size()) + " bytes, animation " +
                    (s.bckAnimHash ? st->animNames[s.bckAnimHash] : std::string("unknown")));
            }
        }
        // --- the other players
        st->asked.clear();
        std::vector<GuestChain::Call> calls = {{stageName}, {scenarioNo}, {screenW}, {screenH}, {isLuigi}};
        auto& remotes = coopNet->remotes();
        auto isHere = [st](const CoopRemote& r) { return r.info.present && !st->galaxy.empty() && r.info.galaxy == st->galaxy && r.info.scenario == st->scenario; };
        // puppets whose player left (or whose id is someone else's now) or is in another stage: free
        for (Puppet& p : st->puppets) {
            p.placed = false;
            if (p.bound && (!isHere(remotes[p.player]) || remotes[p.player].info.name != p.name)) p.bound = false;
        }
        st->standIns = 0;
        for (int& m : mCoopSlotMode) m = -1;
        st->drawMasks.clear();
        mCoopSoundSources.clear();
        std::vector<GuestChain::Call> soundCalls;  // the other players' sounds (after the screen positions)
        std::vector<CoopSound> heard;
        for (u8 id = 0; id < kCoopMaxPlayers; id++) {
            const CoopRemote& r = remotes[id];
            if (id == coopNet->localId() || !isHere(r)) continue;
            if (coopPartyRound() && !coopPartyRole(id)) continue;  // (Hide and Seek: joined mid-round, only watching: unseen)
            PlayerState s;
            if (!coopNet->sample(id, s)) continue;
            // Their puppet: the one they have, unless a free one shows them better (they changed
            // character, or Yoshi came). With none that fits, a spare: they are asked for Mario's
            // skeleton, and it fits from the next frames on.
            Puppet* cur = nullptr;
            for (Puppet& p : st->puppets)
                if (p.bound && p.player == id) cur = &p;
            // (a spare that fits counts a little less: a puppet of their own that fits as well takes
            // over, as when a Yoshi player who started on foot gets on Yoshi)
            auto score = [&](const Puppet& q, const PlayerState& st2) { const int f = fit(q, st2); return f > 0 ? f * 2 - (q.spare ? 1 : 0) : 0; };
            Puppet* pick = cur && !cur->stale ? cur : nullptr;
            int pickFit = pick ? score(*pick, s) : -1;
            for (Puppet& p : st->puppets) {
                if (p.bound || !p.block || p.selfBubble || p.stale) continue;
                // made for another player who is here: theirs (painted for them), not for whoever asks first
                if (!p.spare && p.player != id && isHere(remotes[p.player]) && remotes[p.player].info.name == p.name) continue;
                const int f = score(p, s);
                // on a tie, a fitting puppet of their own before a spare, and a spare before an unfitting one
                const bool better = f > pickFit || (pick && pick != cur && f == pickFit && (f > 0 ? pick->spare && !p.spare : !pick->spare && p.spare));
                if (better) pick = &p, pickFit = f;
            }
            if (!pick) continue;
            if (pick != cur) {
                if (cur) cur->bound = false;
                pick->bound = true, pick->player = id, pick->name = r.info.name;
                for (PuppetPart& part : pick->parts) part.warned = false;
                log("[coop] " + r.info.name + " shown by " + (pick->spare ? std::string("a spare (Mario, or Yoshi) until the next stage") : "their puppet (" + pick->parts[0].archive + ")") + " at VI " + std::to_string(mMmio.viFrames()));
            }
            Puppet& p = *pick;
            // (a spare is hidden while their own model is being made: a Mario for a moment would be wrong)
            bool waiting = p.spare && mMmio.viFrames() < st->lateUntil[id];
            if (p.spare && !waiting) st->standIns |= 1u << id;
            // their power-up's look on a costume of their own (a copy only puppets use)
            for (PuppetPart& part : p.parts) {
                // Mario's and Luigi's suits on their body (its slot's copy): Fire's, Flying's black, and Ice
                // as clear ice in the ice tint (without Ice Mario's own model, which a teammate may not have)
                if (part.model && !part.file.empty() && (part.archive == "Mario" || part.archive == "Luigi")) {
                    clearIceModel(part.model, s.powerUpId == 3);
                    if (part.look != s.powerUpId) {
                        part.look = s.powerUpId;
                        const Character body = part.archive == "Luigi" ? Character::Luigi : Character::Mario;
                        paintCostumeLook(part.model, static_cast<int>(body), s.powerUpId == 3 ? 3 : 0, 0);  // (else as they came)
                        if (s.powerUpId == 2 || s.powerUpId == 7) paintMarioSuit(part.model, s.powerUpId == 2 ? 2 : 1);
                    }
                }
                // a Boo body in their character's Boo look (their slot's copy; the Boo enemy's copy is
                // shared, and this player's own princess Boo has painted it already)
                const bool booBody = std::any_of(std::begin(kCoopBooArchives), std::end(kCoopBooArchives), [&](const char* b) { return part.archive == b; });
                const bool ladyBody = part.archive == "Teresa", rockBody = part.archive == "RockMario" || part.archive == "RockLuigi";
                const bool slotCopy = !part.file.empty() && part.file.size() > part.archive.size() + 4;  // (Coop<archive><slot>)
                if (part.model && slotCopy && (booBody || ladyBody || rockBody)) {
                    // (Rock: a costume's helmet, the costume sent with it, without Mario's M)
                    const bool helmet = rockBody && std::any_of(s.parts.begin(), s.parts.end(), [](const CoopPart& q) { return isModsCostume(q.archive); });
                    const int want = rockBody ? 2000 + helmet : 1000 + r.info.characterId;
                    if (part.look != want) {
                        part.look = want;
                        const int n = rockBody ? paintRockHelmet(part.model, helmet) : paintBooLook(part.model, r.info.characterId);
                        if (std::getenv("G2C_COOP_LOG")) log("[coop] " + r.info.name + "'s " + part.archive + " in their look: " + std::to_string(n) + " textures");
                    }
                    continue;
                }
                if (!part.model || part.file.empty() || !paintsLook(part.archive)) continue;
                if (isModsCostume(part.archive)) mCoopSlotMode[coopSlotOf(id)] = s.powerUpId;
                // (as Boo a costume shows only its Boo accessory, Toad's mushroom or the Chimp's glasses: in
                // its own colours, not the Boo's ghost tint, as this player's own)
                const int mode = s.powerUpId == 6 && booAccessoryOf(static_cast<Character>(r.info.characterId)) ? 0 : s.powerUpId;
                clearIceModel(part.model, mode == 3);  // Ice: clear ice, as this player's own
                if (part.look == mode) continue;
                part.look = mode;
                const int n = paintCostumeLook(part.model, r.info.characterId, mode, r.info.toadColour);
                if (std::getenv("G2C_COOP_LOG")) log("[coop] " + r.info.name + "'s " + part.archive + " in the look of player mode " + std::to_string(s.powerUpId) + ": " + std::to_string(n) + " textures");
            }
            // A spare that doesn't show the model they show first (a costume picked mid-stage): theirs
            // made now, when this stage loaded with room for it and has the memory for it (what is
            // made stays until the stage ends)
            // (G2C_NO_LATE_MODELS=1, testing: none made mid-stage, a spare until the next stage. A
            // mid-stage build's file requests are put back as it ends: undoLateRequests.)
            static const bool lateModels = std::getenv("G2C_NO_LATE_MODELS") == nullptr;
            // A puppet of their own without the Yoshi they ride now (they got on him mid-stage): theirs
            // with him made the same way (their Yoshi wasn't drawn before: nothing showed it)
            // (the same for a ride: a Star Ball or a Fluzzard, a spare too)
            std::string lacks;
            if (!s.parts.empty())
                for (const CoopPart& sp : s.parts)
                    if (lacks.empty() && ((!p.spare && sp.archive.rfind("Yoshi", 0) == 0) || sp.archive == "Tamakoro" || sp.archive == "GliBird" ||
                                          isPowerBody(sp.archive) || sp.archive.rfind("Teresa", 0) == 0 || (!p.spare && isModsCostume(sp.archive)) ||
                                          isBooExtra(sp.archive)) &&
                        std::none_of(p.parts.begin(), p.parts.end(), [&](const PuppetPart& q) { return q.archive == sp.archive; }))
                        lacks = sp.archive;
            // or whose Yoshi is another colour than theirs now (changed mid-stage)
            if (!p.spare && lacks.empty() && r.info.yoshiColour < std::size(kYoshiColours))
                for (const PuppetPart& q : p.parts)
                    if (q.archive == "Yoshi" && !q.file.empty() && q.file != coopYoshiArchive(r.info.yoshiColour) && discHasFile("ObjectData/" + coopYoshiArchive(r.info.yoshiColour) + ".arc"))
                        lacks = coopYoshiArchive(r.info.yoshiColour), p.stale = true;
            if (lateModels && st->roomMade && st->heapGddr && st->fileCache && !s.parts.empty() &&
                ((p.spare && std::none_of(p.parts.begin(), p.parts.end(), [&](const PuppetPart& q) { return q.archive == s.parts[0].archive; })) || !lacks.empty()) &&
                st->lateTried.insert({id, s.parts[0].archive + (lacks.empty() ? "" : "+" + lacks)}).second) {
                Puppet np;
                np.player = id, np.name = r.info.name;
                np.parts = partsOf(r);
                const int parts = static_cast<int>(std::min<std::size_t>(np.parts.size(), kPuppetMaxParts));
                const u32 free = mMem->isMapped(st->heapGddr + 0x6C, 4) ? mMem->read32(st->heapGddr + 0x6C) : 0;
                // what the file cache has left (a solid heap too), and what the archives take unpacked
                const u32 block = mMem->isMapped(st->fileCache + 0x6C, 4) ? mMem->read32(st->fileCache + 0x6C) : 0;
                u32 need = kLateCacheMargin;
                for (int k = 0; k < parts; k++)
                    need += discFileLoadedSize("ObjectData/" + (np.parts[k].file.empty() ? np.parts[k].archive : np.parts[k].file) + ".arc");
                const std::string what = r.info.name + "'s " + s.parts[0].archive;
                const std::string mem = std::to_string(block / 1024) + " KB free in the file cache (" + std::to_string(need / 1024) + " KB wanted), " + std::to_string(free / 1024) + " KB in the stage's MEM2 heap";
                if (np.parts.empty() || st->lateMade + parts > kLateParts) {
                    log("[coop] " + what + " can't be made mid-stage: this stage's room for new models is taken");
                } else if (block < need || free < kLateHeapNeeded) {
                    log("[coop] " + what + " can't be made mid-stage: " + mem);
                } else {
                    st->lateMade += parts, st->lateStart = true;
                    log("[coop] making " + what + " mid-stage at VI " + std::to_string(mMmio.viFrames()) + " (" + mem + ")");
                    st->latePending.push_back(std::move(np));
                    if (p.spare) st->lateUntil[id] = mMmio.viFrames() + 300, waiting = true;
                }
            }
            // a spare's Yoshi in their Yoshi colour (every spare's Yoshi shares one model data, made
            // from the green copy: its textures repainted from their green)
            if (p.spare && r.info.yoshiColour != st->spareYoshiColour)
                for (const PuppetPart& part : p.parts)
                    if ((part.archive == "Yoshi" || part.archive == "YoshiHandL" || part.archive == "YoshiHandR") && !part.file.empty() && part.model)
                        paintSpareYoshi(part.model, r.info.yoshiColour);
            p.placed = true;
            const float one[3] = {s.scale, s.scale, s.scale};
            M34 base = compose(s.rotQuat, s.pos, one);
            // (in a bubble the state carries its centre: their base is there, the pose round it)
            // G2C_COOP_TURN=<degrees> (testing): every puppet turned about its up axis (to see its face)
            static const float turn = std::getenv("G2C_COOP_TURN") ? std::strtof(std::getenv("G2C_COOP_TURN"), nullptr) * 3.14159265f / 180.0f : 0.0f;
            if (turn != 0.0f) {
                const float c = std::cos(turn), sn = std::sin(turn);
                for (int i = 0; i < 3; i++) {
                    const float x = base.m[i][0], z = base.m[i][2];
                    base.m[i][0] = x * c - z * sn, base.m[i][2] = x * sn + z * c;
                }
            }
            bool anyPosed = false;
            // a Yoshi player on Yoshi: Mario sits hidden on the saddle (a spare is sent his skeleton too)
            bool yoshiSent = false;
            for (const CoopPart& sp : s.parts) yoshiSent |= sp.archive == "Yoshi";
            const bool riderHidden = yoshiSent && r.info.characterId == static_cast<int>(Character::Yoshi);
            p.bubble = (s.actionFlags & kCoopBubble) != 0;
            for (PuppetPart& part : p.parts) {
                part.posed = false;
                if (waiting) continue;
                if (part.archive == kCoopBubbleArchive) {  // the water bubble: round them while they are in one
                    if (p.bubble && part.joints > 0) {
                        const float k = bubbleScaleOf(r.info.bubbleCharacter);  // (its 2 joints at its centre, unrotated)
                        part.rel.assign(part.joints, M34{{{k, 0, 0, 0}, {0, k, 0, 0}, {0, 0, k, 0}}});
                        part.posed = true, part.hidden = 0, part.expression = 0xFF;
                        anyPosed = true;
                    }
                    continue;
                }
                if (riderHidden && part.archive.rfind("Yoshi", 0) != 0) continue;  // (Yoshi's hands show: they are his)
                const CoopPart* sp = partFor(part, s);
                if (!sp) continue;
                if (static_cast<int>(sp->joints.size()) != part.joints) {
                    if (!part.warned) log("[coop] " + part.archive + ": " + std::to_string(sp->joints.size()) + " joints sent, " + std::to_string(part.joints) + " here: not shown");
                    part.warned = true;
                    continue;
                }
                part.rel.resize(sp->joints.size());
                for (std::size_t i = 0; i < sp->joints.size(); i++) part.rel[i] = unpackJoint(sp->joints[i]);
                part.posed = true;
                part.expression = sp->select != 0xFF ? sp->select : (part.archive == "MarioFace" || part.archive == "LuigiFace") ? s.faceVariant : 0xFF;
                part.hidden = sp->hidden;
                if (!part.file.empty() && part.model) st->drawMasks.push_back({mMem->read32(part.model + kModelData), part.hidden});
                anyPosed = true;
            }
            // None of its models is what they show now: out of sight rather than standing in its
            // rest pose; the tag stays. (Its models not shown now are hidden when posed, below.)
            writeM34(*mMem, p.block + kBlockMtx, anyPosed ? base : hiddenMtx());
            // its shadow: dropped from a little above its feet, down its own up axis (towards the
            // planet it stands on)
            {
                float up[3], len = 0;
                for (int i = 0; i < 3; i++) up[i] = base.m[i][1], len += up[i] * up[i];
                len = std::sqrt(len);
                for (int i = 0; i < 3; i++) up[i] = len > 1e-6f ? up[i] / len : (i == 1 ? 1.0f : 0.0f);
                for (int i = 0; i < 3; i++) {
                    const float from = anyPosed ? base.m[i][3] + up[i] * kShadowLift * s.scale : (i == 1 ? -1.0e6f : 0.0f);
                    mMem->write32(p.block + kBlockShadowPos + i * 4, std::bit_cast<u32>(from));
                    mMem->write32(p.block + kBlockShadowDir + i * 4, std::bit_cast<u32>(-up[i]));
                }
            }
            p.shown = anyPosed;
            p.anim = s.bckAnimHash, p.animFrame = s.bckFrame;
            // their sounds, from where they are (Mario's own and the Yoshi he rides)
            for (int i = 0; i < 3; i++) mMem->write32(p.block + kBlockSoundPos + i * 4, std::bit_cast<u32>(base.m[i][3]));
            coopNet->takeSounds(id, heard);
            if (p.soundActor) {
                mCoopSoundSources.push_back({p.block + kBlockSoundPos, r.info.characterId});
                u32 slot = 0;
                const u64 now = mMmio.viFrames();
                for (const CoopSound& snd : heard) {
                    if (snd.level == kSoundAlive) {  // still playing there: theirs here goes on
                        for (LiveSe& e : st->puppetSes)
                            if (e.source == p.block + kBlockSoundPos && e.id == snd.id) e.alive = now;
                        continue;
                    }
                    if (!anyPosed || slot >= kBlockSoundSlots) break;
                    const u32 at = p.block + kBlockSoundIds + slot++ * 4;
                    mMem->write32(at, snd.id);
                    const u32 a0 = static_cast<u32>(snd.arg[0]), a1 = static_cast<u32>(snd.arg[1]), a2 = static_cast<u32>(snd.arg[2]);
                    if (snd.level) soundCalls.push_back({startLevelSound, {p.soundActor, at, a0, a1, a2}});
                    else soundCalls.push_back({startSound, {p.soundActor, at, a0, a1}});
                    st->soundsPlayed++;
                }
            }
            // the name tag: above the head, along the player's up axis
            const float height = (s.actionFlags & kCoopRidingYoshi ? 200.0f : 150.0f) * characterInfo(r.info.characterId).height;
            for (int i = 0; i < 3; i++) p.head[i] = p.bubble ? s.pos[i] : base.m[i][3] + base.m[i][1] * height;
            for (int i = 0; i < 3; i++) mMem->write32(p.block + kBlockHead + i * 4, std::bit_cast<u32>(p.head[i]));
            const float dx = s.pos[0] - myPos[0], dy = s.pos[1] - myPos[1], dz = s.pos[2] - myPos[2];
            p.distance = std::sqrt(dx * dx + dy * dy + dz * dz);
            st->asked.push_back(static_cast<std::size_t>(&p - st->puppets.data()));
            calls.push_back({screenPos, {p.block + kBlockScreen, p.block + kBlockHead}});
        }
        // the puppets' one-shot sounds that ended where they were started (over 1.3 s old, not said
        // to go on for 0.3 s), or whose puppet is gone: stopped (JAISound::stop, a short fade)
        {
            static const u32 seStop = mSyms.addressOf("stop__8JAISoundFUl");
            const u64 now = mMmio.viFrames();
            std::erase_if(st->puppetSes, [&](const LiveSe& e) {
                if (!mMem->isMapped(e.handle, 4) || mMem->read32(e.handle) != e.sound) return true;  // ended by itself
                const bool sourceHere = std::any_of(mCoopSoundSources.begin(), mCoopSoundSources.end(), [&](const CoopSoundSource& x) { return x.pos == e.source; });
                if (sourceHere && (now < e.started + 80 || now < std::max(e.alive, e.started) + 20)) return false;
                if (seStop) soundCalls.push_back({seStop, {e.sound, 6}});
                static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
                if (trace) {
                    char b[96];
                    std::snprintf(b, sizeof b, "[coop] a puppet's sound 0x%08X stopped (%s)", e.id, sourceHere ? "ended there" : "its player left");
                    log(b);
                }
                return true;
            });
        }
        // this player's bubble: where it is on screen (after the puppets', read by place)
        // this player's own water bubble, round them (its 2 joints at its centre)
        for (Puppet& p : st->puppets) {
            float at[3];
            if (!p.selfBubble || !p.block || !coopBubbleSelf(at)) continue;
            M34 m{{{1, 0, 0, at[0]}, {0, 1, 0, at[1]}, {0, 0, 1, at[2]}}};
            writeM34(*mMem, p.block + kBlockMtx, m);
            const float k = bubbleScaleOf(qolValue(Qol::Character));
            for (PuppetPart& part : p.parts)
                if (part.joints > 0) part.rel.assign(part.joints, M34{{{k, 0, 0, 0}, {0, k, 0, 0}, {0, 0, k, 0}}}), part.posed = true, part.expression = 0xFF;
            p.placed = p.shown = true;
        }
        st->selfAsked = false;
        if (float at[3]; coopBubbleSelf(at)) {
            for (int i = 0; i < 3; i++) mMem->write32(kSelfHead + i * 4, std::bit_cast<u32>(at[i]));
            calls.push_back({screenPos, {kSelfScreen, kSelfHead}});
            st->selfAsked = true;
        }
        // on the World Map: where on screen each other player's galaxy is (its point on this map)
        st->mapAsked.clear();
        if (st->galaxy.rfind("WorldMap", 0) == 0 && coopNet->active()) {
            if (mMapWorld != st->galaxy) loadMapPoints(st->galaxy);
            for (const CoopRemote& r : coopNet->remotes()) {
                if (!r.info.present || r.info.id == coopNet->localId() || st->mapAsked.size() >= 16) continue;
                const auto at = mMapPoints.find(r.info.galaxy);
                if (at == mMapPoints.end()) continue;
                const u32 slot = kMapIconAt + static_cast<u32>(st->mapAsked.size()) * 0x20;
                for (u32 i = 0; i < 3; i++) mMem->write32(slot + i * 4, std::bit_cast<u32>(at->second[i]));
                calls.push_back({screenPos, {slot + 0x10, slot}});
                st->mapAsked.push_back({r.info.id, slot});
            }
        }
        // Toad puppets whose player changed colour (after the screen positions, whose results are
        // read by place)
        for (Puppet& p : st->puppets) {
            if (!p.bound || p.player == coopNet->localId()) continue;
            const int want = std::clamp<int>(remotes[p.player].info.toadColour, 0, 4);
            for (PuppetPart& part : p.parts) {
                if (part.colour < 0 || part.colour == want || !part.actor) continue;
                part.colour = want;
                GuestChain::Call frame{brkFrame, {part.actor}};
                frame.hasF1 = true, frame.f1 = toadFrame(want);
                calls.push_back(frame);
                log("[coop] " + p.name + "'s Toad now in colour " + std::to_string(want));
            }
        }
        // puppets showing no one this frame: out of sight
        for (Puppet& p : st->puppets) {
            if (p.placed || !p.block) continue;
            if (p.shown) writeM34(*mMem, p.block + kBlockMtx, hiddenMtx()), p.shown = false;
            mMem->write32(p.block + kBlockShadowPos, 0), mMem->write32(p.block + kBlockShadowPos + 8, 0);
            mMem->write32(p.block + kBlockShadowPos + 4, std::bit_cast<u32>(-1.0e6f));
            for (PuppetPart& part : p.parts) part.posed = false;
        }
        // Only what shows is drawn. Parts models follow their host (this player's Mario), so the game
        // never leaves them out by itself: a puppet showing no one (far below the stage), a model
        // its player doesn't show now (Yoshi not ridden) and a puppet wholly behind the camera were
        // drawn every frame, through the CPU transform (behind the eye, the GPU's can't take them):
        // with one other player, some 8000 draws a frame in Star Creek, 15000 with a Peach puppet.
        // Those are hidden as the game hides a model (MR::hideModel: not entered into the draw
        // buffer, no animation), and shown again (MR::showModel) when they show.
        {
            static const u32 hideFn = mSyms.addressOf("hideModel__2MRFP9LiveActor");
            static const u32 showFn = mSyms.addressOf("showModel__2MRFP9LiveActor");
            static const bool keepAll = std::getenv("G2C_PUPPET_DRAW_ALL") != nullptr;  // testing: the old way
            // the 3D scene's last view (copied as it drew: during movement j3dSys may hold another's)
            const float* view = mCoopView;
            for (Puppet& p : st->puppets) {
                bool inFront = true;
                if (p.shown && p.block && mCoopViewSet) {
                    // its middle (halfway to the head) against the eye's plane, with room for its size
                    const M34 at = readM34(*mMem, p.block + kBlockMtx);
                    float c[3], r2 = 0;
                    for (int i = 0; i < 3; i++) c[i] = (at.m[i][3] + p.head[i]) * 0.5f, r2 += (p.head[i] - at.m[i][3]) * (p.head[i] - at.m[i][3]);
                    const float radius = std::sqrt(r2) * 0.5f + 250.0f;
                    const float vz = view[8] * c[0] + view[9] * c[1] + view[10] * c[2] + view[11];
                    inFront = vz < radius;  // (the camera looks down -z)
                }
                for (PuppetPart& part : p.parts) {
                    if (!part.actor || !hideFn || !showFn) continue;
                    const bool want = !part.undressed && (keepAll || (p.shown && part.posed && inFront));
                    if (want == part.drawn) continue;
                    part.drawn = want;
                    calls.push_back({want ? showFn : hideFn, {part.actor}});
                }
            }
        }
        calls.insert(calls.end(), soundCalls.begin(), soundCalls.end());
        // the shared world's calls (coop_world.cpp): other players' events applied, the host's
        // stage followed, a warp
        // Models made mid-stage, connected as the game connects what it places, deferred: each one's
        // NameObjExecuteInfo (+4 movement, +5 draw: 1 "waiting" after the model's own connectToScene)
        // set to "disconnected" (5) and asked to connect (MR::connectToSceneTemporarily /
        // connectToDrawTemporarily: 5 -> 4, the holder's flag), so the game adds it to its lists at its
        // own point for that (NameObjExecuteHolder::executeRequirementConnect*). A model new to this
        // stage gets its executer's actor list first (made as the stage loads for the others).
        if (!st->lateConnect.empty() && st->execHolder && st->drawHolder) {
            static const u32 allocList = mSyms.addressOf("allocateActorListBuffer__18DrawBufferExecuterFv");
            static const u32 connScene = mSyms.addressOf("connectToSceneTemporarily__2MRFP7NameObj");
            static const u32 connDraw = mSyms.addressOf("connectToDrawTemporarily__2MRFP7NameObj");
            for (const u32 a : st->lateConnect) {
                const s32 ei = static_cast<s16>(mMem->read16(a + 0xA));
                const u32 infos = mMem->read32(st->execHolder + 0x14), count = mMem->read32(st->execHolder + 0x1C);
                if (ei < 0 || static_cast<u32>(ei) >= count) continue;
                const u32 info = infos + static_cast<u32>(ei) * 0xC;
                if (!mMem->isMapped(info, 0xC) || mMem->read32(info) != a) {
                    log("[coop]   a model made mid-stage isn't where it was registered: left alone");
                    continue;
                }
                const u32 type = mMem->read8(info + 9);
                const s32 di = static_cast<s16>(mMem->read16(info + 0xA));
                const u32 g = mMem->read32(st->drawHolder) + type * 0x24;
                if (di >= 0 && mMem->isMapped(g, 0x24)) {
                    const u32 n = mMem->read32(g + 8), max = mMem->read32(g + 4);
                    if (n > max) log("[coop]   draw group " + std::to_string(type) + " over its room: " + std::to_string(n) + " of " + std::to_string(max));
                    const u32 exec = static_cast<u32>(di) < n ? mMem->read32(mMem->read32(g) + static_cast<u32>(di) * 4) : 0;
                    if (exec && mMem->isMapped(exec, 0x1C) && mMem->read32(exec) == 0 && allocList) calls.push_back({allocList, {exec}});
                }
                if (mMem->read8(info + 4) == 1) mMem->write8(info + 4, 5);
                if (mMem->read8(info + 5) == 1) mMem->write8(info + 5, 5);
                if (connScene) calls.push_back({connScene, {a}});
                // Its draw lists only if it shows: a model MR::hideModel has hidden since it was made
                // (a co-op bubble no one is in) keeps its hidden flag and no animation, so connected it
                // was drawn in its rest pose where it was made, at full size, and later hides did
                // nothing (one more dark bubble with each costume made mid-stage). MR::showModel
                // connects it when it shows.
                bool hidden = false;
                for (const Puppet& p : st->puppets)
                    for (const PuppetPart& part : p.parts)
                        if (part.actor == a && !part.drawn) hidden = true;
                if (connDraw && !hidden) calls.push_back({connDraw, {a}});
            }
            log("[coop]   " + std::to_string(st->lateConnect.size()) + " model(s) made mid-stage connected");
            st->lateConnect.clear();
        }
        coopBubbleFrame(actor, st->galaxy, st->scenario, calls);
        mCoopApplying = coopWorldFrame(actor, st->galaxy, st->scenario, c.gpr[13], calls);
        st->frame.start(std::move(calls));
        return st->frame.step(c, behavior);
    });

    // This player's sounds: every sound effect started where Mario's or his Yoshi's sound object is
    // (their position pointer, learnt as their sound objects start one), whoever starts it: his
    // code (Mario::playSoundJ, through MR::startSound and AudSoundObject) and the animations'
    // sound data (JAUSoundAnimator: steps, jumps, Yoshi's sounds), which go to the mixer directly.
    // One-shot sounds are caught as JAISeMgr::startSound starts them, held ones every frame
    // JAISoundStarter::startLevelSound keeps them up. They go with the next state, and the others
    // start them on his puppet.
    SoundCapture* cap = &st->capture;  // (st outlives every hook)
    auto soundObjOf = [this](u32 actor) -> u32 {
        const u32 holder = actor && mMem->isMapped(actor + kActorSoundHolder, 4) ? mMem->read32(actor + kActorSoundHolder) : 0;
        return holder && mMem->isMapped(holder, 4) ? mMem->read32(holder) : 0;
    };
    auto capturing = [this, st] { return st->actor != 0 && coopNet->active(); };
    auto isMine = [this, st, soundObjOf](u32 obj) {
        if (!obj) return false;
        if (obj == soundObjOf(st->actor)) return true;
        const u32 holder = mMem->isMapped(st->actor + kMarioYoshiHolder, 4) ? mMem->read32(st->actor + kMarioYoshiHolder) : 0;
        const u32 yoshi = holder && mMem->isMapped(holder, 4) ? mMem->read32(holder) : 0;
        return yoshi && obj == soundObjOf(yoshi);
    };
    auto note = [this, st](u32 idAt, bool level) {
        if (st->pendingSounds.size() >= kCoopMaxSounds || !mMem->isMapped(idAt, 4)) return;
        CoopSound snd;
        snd.id = mMem->read32(idAt), snd.level = level ? 1 : 0;
        if (level)  // a held sound: once a frame
            for (const CoopSound& o : st->pendingSounds)
                if (o.level && o.id == snd.id) return;
        st->pendingSounds.push_back(snd);
        // G2C_COOP_LOG=1 (testing): each sound ID caught, once
        static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
        static std::vector<u32> seen;
        if (trace && seen.size() < 200 && std::find(seen.begin(), seen.end(), snd.id) == seen.end()) {
            seen.push_back(snd.id);
            char b[64];
            std::snprintf(b, sizeof b, "[coop] sending sound 0x%08X%s", snd.id, level ? " (held)" : "");
            log(b);
        }
    };
    for (const char* fn : {"startSound__14AudSoundObjectF10JAISoundID", "startLevelSound__14AudSoundObjectF10JAISoundID"}) {
        hook(fn, [cap, capturing, isMine](CpuContext& c) {
            if (capturing()) cap->mine.push_back(isMine(c.gpr[3]));
            return false;
        });
        hookAfter(fn, [cap](CpuContext&) {
            if (!cap->mine.empty()) cap->mine.pop_back();
        }, capturing);
    }
    auto learn = [cap](u32 pos) {
        if (!cap->mine.empty() && cap->mine.back() && pos && cap->positions.size() < 8 &&
            std::find(cap->positions.begin(), cap->positions.end(), pos) == cap->positions.end())
            cap->positions.push_back(pos);
        return std::find(cap->positions.begin(), cap->positions.end(), pos) != cap->positions.end();
    };
    const char* levelStart = "startLevelSound__15JAISoundStarterF10JAISoundIDP14JAISoundHandlePCQ29JGeometry8TVec3<f>";
    hook(levelStart, [cap, capturing, learn, note](CpuContext& c) {
        if (!capturing()) return false;
        if (learn(c.gpr[6])) note(c.gpr[4], true);
        cap->inLevel++;
        return false;
    });
    hookAfter(levelStart, [cap](CpuContext&) {
        if (cap->inLevel > 0) cap->inLevel--;
    }, capturing);
    hook("startSound__8JAISeMgrF10JAISoundIDP14JAISoundHandlePCQ29JGeometry8TVec3<f>", [this, cap, capturing, learn, note](CpuContext& c) {
        cap->ownHandle = 0;
        if (capturing() && learn(c.gpr[6]) && cap->inLevel == 0) {
            note(c.gpr[4], false);
            if (mMem->isMapped(c.gpr[4], 4) && mMem->isMapped(c.gpr[5], 4)) cap->ownHandle = c.gpr[5], cap->ownId = mMem->read32(c.gpr[4]);
        }
        return false;
    });
    hookAfter("startSound__8JAISeMgrF10JAISoundIDP14JAISoundHandlePCQ29JGeometry8TVec3<f>", [this, cap, st](CpuContext&) {
        const u32 h = cap->ownHandle;
        cap->ownHandle = 0;
        const u32 sound = h ? mMem->read32(h) : 0;
        if (!sound || st->ownSes.size() >= 16) return;
        st->ownSes.push_back({h, sound, cap->ownId, 0, mMmio.viFrames(), 0});
    }, [cap] { return cap->ownHandle != 0; });
    // The puppets' sound effects as they start (JAISeMgr::startSound(id, handle, position): the
    // position is a puppet's, kBlockSoundPos), noted with their player's character for
    // qol_hooks.cpp's mixing (their voices at that character's pitch, never this player's voice
    // pack). The handle then holds the sound (JAISound, 0x10 into its JAISe).
    struct SeStart {
        u32 handle = 0, id = 0;
        int character = -1;
        u32 source = 0;
    };
    auto seStart = std::make_shared<SeStart>();
    const char* seMgrStart = "startSound__8JAISeMgrF10JAISoundIDP14JAISoundHandlePCQ29JGeometry8TVec3<f>";
    hook(seMgrStart, [this, seStart](CpuContext& c) {
        seStart->handle = 0;
        for (const CoopSoundSource& src : mCoopSoundSources)
            if (src.pos == c.gpr[6] && mMem->isMapped(c.gpr[4], 4)) {
                *seStart = {c.gpr[5], mMem->read32(c.gpr[4]), src.character, src.pos};
                break;
            }
        return false;
    });
    hookAfter(seMgrStart, [this, seStart, st](CpuContext&) {
        const SeStart s = *seStart;
        seStart->handle = 0;
        if (!s.handle || !mMem->isMapped(s.handle, 4)) return;
        const u32 sound = mMem->read32(s.handle);
        if (!sound) return;
        mCoopSes.push_back({sound - 0x10, s.id, s.character, mMmio.viFrames(), s.source});
        if (st->puppetSes.size() < 32) st->puppetSes.push_back({s.handle, sound, s.id, s.source, mMmio.viFrames(), 0});
        static int told = 0;
        if (told < 3) {
            told++;
            char b[96];
            std::snprintf(b, sizeof b, "[coop] a puppet's sound started: 0x%08X", s.id);
            log(b);
        }
        if (mCoopSes.size() > 64) mCoopSes.erase(mCoopSes.begin());
    }, [this] { return !mCoopSoundSources.empty(); });

    // Posing: right after J3D has made a puppet model's joint matrices (its rest pose at the matrix
    // it follows), they are set from the other player's, relative to that matrix.
    hook("calcAnmMtx__8J3DModelFv", [st](CpuContext& c) {
        if (!st->puppets.empty()) st->calcModel = c.gpr[3];
        return false;
    });
    hookAfter("calcAnmMtx__8J3DModelFv", [this, st, anmOf](CpuContext&) {
        const u32 model = st->calcModel;
        st->calcModel = 0;
        if (!model) return;
        for (const Puppet& p : st->puppets) {
            if (!p.shown) continue;
            for (const PuppetPart& part : p.parts) {
                if (part.model != model) continue;
                const u32 anm = anmOf(model);
                if (!anm || !mMem->isMapped(anm, part.joints * 0x30u)) return;
                const M34 base = readM34(*mMem, model + kModelBaseMtx);
                if (!part.posed) {  // not what they show now (hidden too, below): collapsed, nothing drawn
                    for (int i = 0; i < part.joints; i++) writeM34(*mMem, anm + i * 0x30, collapsed(base));
                    return;
                }
                for (int i = 0; i < part.joints; i++) writeM34(*mMem, anm + i * 0x30, mul(base, part.rel[i]));
                if (part.accessoryForward != 0 && part.accessoryJoint >= 0 && part.accessoryJoint < part.joints) {
                    const M34 out{{{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, part.accessoryForward}}};
                    writeM34(*mMem, anm + part.accessoryJoint * 0x30, mul(mul(base, part.rel[part.accessoryJoint]), out));
                }
                // a face or a hand: only their expression or pose (the others' joints collapsed, so
                // not drawn); a body: never its own hands
                for (int e = 0; e < part.expressions && e + 1 < part.joints; e++)
                    if (e != part.expression) writeM34(*mMem, anm + (e + 1) * 0x30, collapsed(mul(base, part.rel[e + 1])));
                for (int j : part.hideJoints)
                    if (j < part.joints) writeM34(*mMem, anm + j * 0x30, collapsed(mul(base, part.rel[j])));
                // a Boo accessory (Toad's mushroom, the Chimp's glasses: one joint sized up, the rest
                // collapsed): every joint marked as scaled, as this player's own (character_looks.cpp
                // poseAccessory), or the Chimp's glasses weren't drawn
                if (isBooExtra(part.archive)) {
                    const u32 buf = mMem->read32(model + kModelMtxBuffer);
                    const u32 flags = mMem->isMapped(buf + kMtxBufScaleFlags, 4) ? mMem->read32(buf + kMtxBufScaleFlags) : 0;
                    if (flags && mMem->isMapped(flags, part.joints))
                        for (int i = 0; i < part.joints; i++) mMem->write8(flags + i, 0);
                }
                return;
            }
        }
    }, [st] { return !st->puppets.empty(); });

    // The face's expressions are shown and hidden by flags on its model data's shapes, which every
    // model made from it shares (this player's own face too: MarioActor::updateFace hides all but
    // the one he shows). While the draw buffer draws the puppets' faces, all of them are let
    // through; each puppet's joint matrices (above) leave just its player's expression.
    // Model data only puppets draw (Yoshi's copies) shows the shapes their player's model shows
    // (CoopPart::hidden: Yoshi's eyes open or shut).
    auto faceDraw = [this, st, shapesOf](CpuContext& c) {
        st->shapeFlags.clear();
        const u32 buffer = mMem->isMapped(c.gpr[3] + kExecuterBuffer, 4) ? mMem->read32(c.gpr[3] + kExecuterBuffer) : 0;
        const u32 data = buffer && mMem->isMapped(buffer, 4) ? mMem->read32(buffer) : 0;
        if (!data) return false;
        for (const auto& [masked, hidden] : st->drawMasks) {
            if (masked != data) continue;
            const std::vector<u32> shapes = shapesOf(data);
            {  // G2C_COOP_LOG=1 (testing): each mask applied, when it changes
                static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
                static u64 last = ~u64(0);
                if (trace && hidden != last) {
                    last = hidden;
                    char b[128];
                    std::snprintf(b, sizeof b, "[coop] drawing a puppet's model data %08X: %zu shapes, hidden %016llX", data, shapes.size(), static_cast<unsigned long long>(hidden));
                    log(b);
                }
            }
            for (std::size_t k = 0; k < shapes.size() && k < 64; k++) {
                const u32 flags = mMem->read32(shapes[k] + kShapeFlags);
                st->shapeFlags.push_back({shapes[k], flags});
                mMem->write32(shapes[k] + kShapeFlags, (hidden >> k) & 1 ? flags | 1u : flags & ~1u);
            }
            return false;
        }
        if (std::find(st->faceData.begin(), st->faceData.end(), data) == st->faceData.end()) return false;
        const u32 nodes = mMem->read32(data + kDataJointNodes);
        const int n = mMem->read16(data + kDataJointNum);
        for (int i = 1; i < n && i <= 16; i++) {
            const u32 joint = mMem->read32(nodes + i * 4);
            for (u32 m = mMem->isMapped(joint + kJointMesh, 4) ? mMem->read32(joint + kJointMesh) : 0, guard = 0; m && guard < 16 && mMem->isMapped(m, 0x18); m = mMem->read32(m + kMaterialNext), guard++) {
                const u32 shape = mMem->read32(m + kMaterialShape);
                if (!mMem->isMapped(shape + kShapeFlags, 4)) continue;
                const u32 flags = mMem->read32(shape + kShapeFlags);
                st->shapeFlags.push_back({shape, flags});
                mMem->write32(shape + kShapeFlags, flags & ~1u);
            }
        }
        return false;
    };
    auto faceDrawn = [this, st](CpuContext&) {
        for (const auto& [shape, flags] : st->shapeFlags) mMem->write32(shape + kShapeFlags, flags);
        st->shapeFlags.clear();
    };
    auto anyFace = [st] { return !st->faceData.empty() || !st->drawMasks.empty(); };
    hook("drawOpa__18DrawBufferExecuterCFv", [anyFace, faceDraw](CpuContext& c) { return anyFace() && faceDraw(c); });
    hookAfter("drawOpa__18DrawBufferExecuterCFv", faceDrawn, anyFace);
    hook("drawXlu__18DrawBufferExecuterCFv", [anyFace, faceDraw](CpuContext& c) { return anyFace() && faceDraw(c); });
    hookAfter("drawXlu__18DrawBufferExecuterCFv", faceDrawn, anyFace);
}

void Machine::coopFrame() {
    coopNet->poll();
    if (!mSessionHooksOn && coopNet->active()) {  // a session started: the hooks that wait for one (sessionHook)
        mSessionHooksOn = true;
        for (auto& [name, fn] : mSessionHooks) hook(name, std::move(fn));
        mSessionHooks.clear();
    }
    coopPartyTick();
    {   // hosting: my choices, for the players who follow them (qol.v, not qolValue: my own)
        std::array<int, kQolCount> mine;
        for (int i = 0; i < kQolCount; i++) mine[i] = qol.v[i].load(std::memory_order_relaxed);
        coopNet->setHostQol(mine);
    }
    // Not in a stage (title screen, file select, a loading screen): tell the others. (A Mario that
    // stopped in a stage still up is paused or reading a message: the others keep showing them,
    // where they were; they vanished for as long as it lasted.) Either way no name tags: over the
    // pause menu or a message they don't belong.
    if (mMmio.viFrames() > mCoopBehaviorVi + 30) {
        if (!mCoopInStage)
            coopNet->setLocalInfo(static_cast<u8>(qolValue(Qol::Character)), "", 0, 0, toadColourOf(*this), yoshiColourOf(*this), static_cast<u8>(qolValue(Qol::Character)));
        std::lock_guard<std::mutex> g(mCoopTagLock);
        mCoopTags.clear();
    }
    // Stopped in a stage still up (paused, reading a message): their last pose said again twice a
    // second, or the others take them for gone after 3 s (CoopNet::poll) and hide their puppet
    static u64 lastResend = 0;
    if (mCoopInStage && mMmio.viFrames() > mCoopBehaviorVi + 30 && mMmio.viFrames() >= lastResend + 30) {
        lastResend = mMmio.viFrames();
        coopNet->resendState();
    }
}

int Machine::coopSlotOf(int playerId) {
    for (int k = 0; k < kCoopCostumeSlots; k++)
        if (mCoopSlotPlayer[k] == playerId) return k;
    // (a slot whose player left, or is this player now, is free)
    const auto& remotes = coopNet->remotes();
    for (int k = 0; k < kCoopCostumeSlots; k++) {
        const int h = mCoopSlotPlayer[k];
        if (h < 0 || h >= kCoopMaxPlayers || h == coopNet->localId() || !remotes[h].info.present) {
            mCoopSlotPlayer[k] = playerId;
            return k;
        }
    }
    return playerId % kCoopCostumeSlots;  // (more than 4 others: two share one)
}

// A World Map's galaxies, where each is on it ("WorldMap02Galaxy": ObjectData/WorldMap02.arc).
// Galaxy.bcsv: StageName, PointPosIndex (a row of PointPos.bcsv, by its Index), PosOffset (its
// model above the point); PointPos.bcsv: Index, then the point's x, y, z (fields 0xD4B13A14..16).
// The icon goes a little above the galaxy's model.
void Machine::loadMapPoints(const std::string& world) {
    mMapWorld = world, mMapPoints.clear();
    if (world.size() < 10) return;
    const std::string arc = "ObjectData/" + world.substr(0, 10) + ".arc";
    const std::vector<u8> gal = discArchive(arc.c_str(), "Galaxy.bcsv"), pts = discArchive(arc.c_str(), "PointPos.bcsv");
    auto be32 = [](const std::vector<u8>& d, std::size_t o) { return o + 4 <= d.size() ? static_cast<u32>(d[o] << 24 | d[o + 1] << 16 | d[o + 2] << 8 | d[o + 3]) : 0u; };
    auto hash = [](const char* s) {
        u32 h = 0;
        while (*s) h = h * 31 + static_cast<u8>(*s++);
        return h;
    };
    // a row's field (by its name's hash): its word, masked and shifted for an integer; ~0u if not there
    auto get = [&](const std::vector<u8>& d, u32 row, u32 h, bool raw) -> u32 {
        const u32 n = be32(d, 0), nf = be32(d, 4), off = be32(d, 8), size = be32(d, 12);
        if (row >= n || nf > 256) return ~0u;
        for (u32 f = 0; f < nf; f++) {
            const std::size_t at = 16 + f * 12;
            if (at + 12 > d.size() || be32(d, at) != h) continue;
            const u32 mask = be32(d, at + 4), fo = static_cast<u32>(d[at + 8] << 8 | d[at + 9]);
            const u32 v = be32(d, off + row * size + fo);
            return raw ? v : (v & mask) >> d[at + 10];
        }
        return ~0u;
    };
    auto str = [&](const std::vector<u8>& d, u32 row, u32 h) {
        const u32 o = get(d, row, h, true);
        const std::size_t at = static_cast<std::size_t>(be32(d, 8)) + static_cast<std::size_t>(be32(d, 0)) * be32(d, 12) + o;
        std::string s;
        for (std::size_t p = at; o != ~0u && p < d.size() && d[p]; p++) s += static_cast<char>(d[p]);
        return s;
    };
    const u32 nPts = be32(pts, 0), nGal = be32(gal, 0);
    for (u32 g = 0; g < nGal && g < 256; g++) {
        const std::string name = str(gal, g, hash("StageName"));
        const u32 point = get(gal, g, hash("PointPosIndex"), false);
        for (u32 p = 0; p < nPts && p < 1024 && !name.empty(); p++) {
            if (get(pts, p, hash("Index"), false) != point) continue;
            std::array<float, 3> at{};
            const char* off[3] = {"PosOffsetX", "PosOffsetY", "PosOffsetZ"};
            for (u32 i = 0; i < 3; i++) at[i] = std::bit_cast<float>(get(pts, p, 0xD4B13A14u + i, true)) + std::bit_cast<float>(get(gal, g, hash(off[i]), true));
            at[1] += 900.0f;
            mMapPoints[name] = at;
            break;
        }
    }
    log("[coop] " + world + ": " + std::to_string(mMapPoints.size()) + " galaxies on this map (" + arc + ")");
}

}  // namespace g2c
