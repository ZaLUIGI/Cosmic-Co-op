#pragma once

// Playable characters (Settings > Gameplay "Character", or the pause menu's Character list).
// Mario's own MarioActor always runs underneath: every move, Yoshi, the power-ups and the hit box
// are the game's. A character changes how he looks and a few of his movement values:
//   - Mario, Luigi: the game as it is.
//   - Toad, Peach, Rosalina, the Chimp: another model from the player's own disc (a
//     "costume") drawn in Mario's place and posed from Mario's skeleton every frame
//     (character_looks.cpp).
//   - Wario, Waluigi: the same, with a model the player supplies: mods/ObjectData/Wario.arc and
//     Waluigi.arc next to the executable (tools/model2arc.py makes them from a .glb or .dae, keeping
//     the model's own skeleton or fitting one to a T-posed mesh). Not offered until the file is there.
//   - Yoshi: Mario rides the game's own Yoshi in every stage, hidden on the saddle, and gets back
//     on by himself after anything that took him off (character_yoshi.cpp). Ten colours.
//   - Daisy: a costume from the player's mods folder (mods/ObjectData/PlayerDaisy.arc, a Mario Kart
//     rip converted with tools/model2arc.py); plays as Peach does, float included.
//   - Princess Luigi: Luigi in Peach's dress, a costume shipped with the game (costumes/ObjectData/
//     PlayerPrincessLuigi.arc, from "Princesse Luigi" by KidpaddleetcieGlin, CC BY 4.0,
//     https://skfb.ly/6XCoO); Luigi underneath (his voice and movement), a dress and float as Peach's.

#include <cstddef>
#include <iterator>

namespace g2c {

//   - Custom 1-4: characters from the player's mods (a mod folder with a character.ini, mods.hpp):
//     a costume as Wario's, with the name, model, icon, voices and movement the mod gives. Not
//     offered unless a mod that is on fills the slot.

enum class Character : int { Mario, Luigi, Wario, Waluigi, Toad, PrincessLuigi, Peach, Rosalina, Chimp, Yoshi, Daisy, Custom1, Custom2, Custom3, Custom4, Count };
inline constexpr int kFirstCustomCharacter = static_cast<int>(Character::Custom1);
inline constexpr int kCustomCharacters = static_cast<int>(Character::Count) - kFirstCustomCharacter;

struct CharacterInfo {
    const char* name;
    bool luigiBase;       // the game's Luigi underneath (his model, voice and movement table)
    const char* costume;  // ObjectData archive drawn instead of Mario's model, or nullptr
    bool fromMods = false;      // the costume archive comes from the player's mods folder, not the disc
    bool marioSkeleton = false; // the costume has Mario's own skeleton: his joint matrices are copied as they are
    // Movement: multipliers on the movement table the game loads (MarioConst): top running speed,
    // ground-pound speed, take-off speed of every jump (and the back flip's), turning speed. Jump
    // height doesn't follow take-off speed simply (a held jump keeps rising), so the jump speed
    // multipliers were measured to give the wanted height (comment: wanted -> measured, for a full
    // standing jump on the same spot, Mario 251.3 units).
    float run = 1, groundPound = 1, jumpSpeed = 1, turn = 1;
    float voicePitch = 1;  // Mario's / Luigi's voice clips play at this pitch (where no voice pack clip replaces them)
    float costumeSize = 1; // the costume model's size (Peach and Rosalina are much taller than Mario)
    // The player's own model for the character, used instead of `costume` when it is in the mods
    // folder (ObjectData/<name>.arc, from tools/model2arc.py; a name of its own, as the game's NPCs use
    // the disc's archive), and its fire outfit, worn while Mario has a Fire Flower.
    const char* modCostume = nullptr;
    const char* modFire = nullptr;
    // The mods model's own size (0: costumeSize): a model of the player's own is rarely the disc's size.
    float modSize = 0;
    // How tall the character stands, Mario 1 (the series' proportions): what costumeSize / modSize
    // give each model (measured from its vertices: Mario 136.5 units, the disc's Peach 211.7 and
    // Rosalina 244.8, the mods' PlayerPeach 162.9, PlayerRosetta 197.5, PlayerDaisy 160.0, Wario
    // 111.4, Waluigi 149.3, Kinopio 75.4). Name tags and the head bounce use it.
    float height = 1;
};

inline constexpr CharacterInfo kCharacters[] = {
    {"Mario", false, nullptr},
    {"Luigi", true, nullptr, false, false, 1, 1, 1, 1, 1, 1, nullptr, nullptr, 0, 1.10f},
    {"Wario", false, "Wario", true, false, 1.08f, 1.30f, 0.988f, 1, 0.78f, 1.29f, nullptr, nullptr, 0, 1.05f},          // jump x0.94; a bit taller than Mario
    {"Waluigi", true, "Waluigi", true, false, 1, 1, 1.070f, 1, 0.92f, 1.19f, nullptr, nullptr, 0, 1.30f},               // jump x1.12; the tallest of the men
    {"Toad", false, "Kinopio", false, false, 1.18f, 1, 1.046f, 1.25f, 1.22f, 1.27f, nullptr, nullptr, 0, 0.70f},       // jump x0.93
    {"Princess Luigi", true, "PlayerPrincessLuigi", true, false, 1, 1, 1, 1, 1.12f, 1.0f, nullptr, nullptr, 0, 1.25f},  // Luigi underneath; Peach's height
    {"Peach", false, "Peach", false, false, 1, 1, 1, 1, 1.30f, 0.81f, "PlayerPeach", "PlayerPeachFire", 1.05f, 1.25f},
    {"Rosalina", false, "Rosetta", false, false, 1, 1, 1, 1, 1.12f, 0.81f, "PlayerRosetta", "PlayerRosettaFire", 1.00f, 1.45f},
    {"Chimp", false, "ScoreAttackMan", false, false, 1, 1, 1, 1, 1.35f},
    {"Yoshi", false, nullptr},  // Mario riding the game's own Yoshi everywhere (character_yoshi.cpp)
    {"Daisy", false, "PlayerDaisy", true, false, 1, 1, 1, 1, 1.25f, 1.02f, nullptr, nullptr, 0, 1.20f},  // the player's model (mods), a little shorter than Peach
    {"Custom 1", false, nullptr}, {"Custom 2", false, nullptr}, {"Custom 3", false, nullptr}, {"Custom 4", false, nullptr},  // from mods (customCharacter)
};
static_assert(sizeof(kCharacters) / sizeof(kCharacters[0]) == static_cast<int>(Character::Count));

// As Boo Mario, every costume character is the game's own Boo (as Mario and Luigi are), and the costume
// isn't shown: Wario's and Waluigi's caps in their colours and letters, with their dark moustache and
// brows; Princess Luigi is Luigi's own Boo; the princesses wear a crown instead of the cap, no
// moustache, eyelashes, eyeshadow and lipstick; Toad wears his own mushroom (his costume's, in his
// colour) and the Chimp his own sunglasses (booAccessoryOf) (character_looks.cpp).
inline bool hasBooLook(Character c) {
    return c == Character::Wario || c == Character::Waluigi || c == Character::Toad || c == Character::PrincessLuigi || c == Character::Peach ||
           c == Character::Rosalina || c == Character::Chimp || c == Character::Daisy;
}
// The Boo's cap hidden (a crown instead for the princesses, nothing for the Chimp), its moustache hidden.
inline bool booWithoutCap(Character c) {
    return c == Character::Peach || c == Character::Daisy || c == Character::Rosalina || c == Character::Chimp || c == Character::Toad;
}
// Wario's and Waluigi's Boo wear their own brows and moustache, cut from their models and painted as the
// Boo's relief (the "crown" archive below), with the Boo's own eyes: its own moustache and brows are hidden.
inline bool booOwnFace(Character c) { return c == Character::Wario || c == Character::Waluigi; }
inline bool booWithoutMoustache(Character c) { return booWithoutCap(c) || booOwnFace(c); }
// The crown worn as a Boo, with the princess's own hair round the Boo's head (mods/ObjectData/<name>.arc,
// made by tools/model2arc.py --part --part-piece from the player's own model: Rosalina's bang over one of
// the Boo's eyes), or nullptr.
inline const char* booCrownOf(Character c) {
    switch (c) {
    case Character::Peach: return "PeachCrown";
    case Character::Daisy: return "DaisyCrown";
    case Character::Rosalina: return "RosettaCrown";
    case Character::Wario: return "WarioFace";  // (booOwnFace: his brows and moustache, placed as a crown is)
    case Character::Waluigi: return "WaluigiFace";
    default: return nullptr;
    }
}

// A part of the costume itself worn by the Boo (Toad's mushroom, the Chimp's sunglasses): while a Boo,
// the costume is drawn with only these materials' shapes, its joint `joint` placed on the Boo's cap
// joint (scaled by `scale`, the point `centre` of that joint's space moved to `offset` in the cap's).
// `puppetForward`: on another player's puppet, that joint moved this far along its own z (out of the
// Boo's face). This player's Boo is drawn after a copy of the screen holding the accessory, and blends
// it in where the accessory dips into the Boo; a puppet's Boo is drawn earlier, from the last frame's
// copy, so there the Boo's front hid the Chimp's glasses.
struct BooAccessory {
    const char* joint;
    const char* materials[2];
    float scale, centre[3], offset[3];
    float puppetForward = 0;
};
inline const BooAccessory* booAccessoryOf(Character c) {
    static const BooAccessory toad{"head", {"Clothes_v", nullptr}, 2.0f, {0, 9.7f, -8.3f}, {0, -22, 4}};
    static const BooAccessory chimp{"Head", {"ScoreAttackManFrame_v", "ScoreAttackManGlass_v"}, 1.4f, {37.5f, 0, 17.9f}, {0, -50, 68}, 8.0f};  // (the Boo's eyes: about (+-20, -50, 89) from its cap joint)
    return c == Character::Toad ? &toad : c == Character::Chimp ? &chimp : nullptr;
}

// The princesses' Boo is the plain Boo enemy (Teresa.arc, in the puppets' copy CoopTeresa) in her
// makeup, wearing her crown, not Mario's Boo with his nose (character_looks.cpp).
inline bool booLadyOf(Character c) { return c == Character::Peach || c == Character::Daisy || c == Character::Rosalina; }

// Power-ups a costume character takes in the game's own shape instead of the costume's: Princess Luigi
// is Rock Luigi as Rock (and Luigi's own Boo, hasBooLook). The costume isn't drawn then; Mario (Luigi) is.
inline bool ownPowerBody(Character c, int playerMode) { return c == Character::PrincessLuigi && playerMode == 13; }

// Peach's float from Super Mario 3D World: holding A after a jump's peak, she hovers for about a
// second (characters.cpp).
inline bool hasFloat(Character c) { return c == Character::Peach || c == Character::Daisy || c == Character::PrincessLuigi; }

// Frames between two spins (Mario's movement table, 45 in SMG2's), or -1 to keep the game's.
// Rosalina spins as in Super Mario 3D World, again at once.
inline int spinIntervalOf(Character c) { return c == Character::Rosalina ? 4 : -1; }

// The oval shadow volume a costume casts instead of Mario's own (half sizes: across, height,
// front to back), or nullptr to keep Mario's: wide for Wario, slim for Waluigi, a dress's round
// hem for Peach, Daisy and Rosalina, as drawn (costumeSize applied).
inline const float* costumeShadowSize(Character c) {
    static const float wario[3] = {46, 38, 36}, waluigi[3] = {26, 48, 21}, dress[3] = {39, 52, 37}, rosalina[3] = {49, 65, 45},
                       toad[3] = {33, 30, 30}, chimp[3] = {24, 30, 22};
    switch (c) {
    case Character::Wario: return wario;
    case Character::Waluigi: return waluigi;
    case Character::Peach: case Character::Daisy: case Character::PrincessLuigi: return dress;
    case Character::Rosalina: return rosalina;
    case Character::Toad: return toad;
    case Character::Chimp: return chimp;
    default: return nullptr;
    }
}

// A mod's character in a Custom slot (mods.cpp): the slot's placeholder until a mod fills it.
const CharacterInfo& customCharacter(int c);
inline bool isCustomCharacter(int c) { return c >= kFirstCustomCharacter && c < static_cast<int>(Character::Count); }

inline const CharacterInfo& characterInfo(int c) {
    if (isCustomCharacter(c)) return customCharacter(c);
    return kCharacters[c >= 0 && c < static_cast<int>(Character::Count) ? c : 0];
}

// Each character's colour (name tags, the player list, their co-op bubble): Mario red, Luigi green...
inline constexpr unsigned char kCharacterColours[][3] = {
    {230, 50, 45},    // Mario
    {40, 175, 70},    // Luigi
    {245, 200, 30},   // Wario
    {120, 60, 170},   // Waluigi
    {60, 120, 230},   // Toad
    {225, 110, 175},  // Princess Luigi
    {245, 130, 185},  // Peach
    {80, 205, 225},   // Rosalina
    {150, 100, 60},   // Chimp
    {90, 200, 60},    // Yoshi
    {245, 150, 40},   // Daisy
    {235, 90, 30},    // Custom 1
    {40, 190, 175},   // Custom 2
    {200, 70, 200},   // Custom 3
    {150, 150, 160},  // Custom 4
};
static_assert(std::size(kCharacterColours) == static_cast<std::size_t>(Character::Count));

// The co-op bubble's size for a character, Mario 1 (the water cannon's bubble, ~105 units round,
// holds Mario curled up): their height, Wario his width (his gloves stuck out of Mario's bubble),
// Yoshi a little more (he stands in it)
inline float bubbleScaleOf(int c) {
    if (c == static_cast<int>(Character::Yoshi)) return 1.15f;
    const float h = characterInfo(c).height;
    return c == static_cast<int>(Character::Wario) ? 1.3f : h < 1 ? 0.9f : h;
}

// How far under the bubble's centre a character's base is put: Yoshi stands in it, so his base goes
// half his height under the centre; the others' pose holds them round it
inline float bubbleDropOf(int c) { return c == static_cast<int>(Character::Yoshi) ? 90.0f : 0.0f; }

}  // namespace g2c
