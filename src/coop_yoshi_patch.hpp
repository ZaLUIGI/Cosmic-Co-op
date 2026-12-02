#pragma once

// Yoshi in each of his colours (Qol::YoshiColor) for the online co-op puppets. Every model the game
// makes from one archive shares that archive's textures, so another player's Yoshi in his own
// colour needs an archive of his own: ObjectData/CoopYoshi<NN>.arc (coopYoshiArchive), Yoshi's model
// alone from the user's own disc (ObjectData/Yoshi.arc), renamed to match, with his green repainted
// in colour NN as the game's own Yoshi is (recolor.hpp yoshiPaint). Those textures are renamed too
// (first letter in lower case), so the player's own Yoshi colour (character_looks.cpp, which finds
// Yoshi's textures by name) leaves them alone. Written to a patch root (hle/disc_patch.hpp), once
// per disc file; the user's game folder is never modified.

#include <filesystem>
#include <string>
#include <vector>

namespace g2c {

// %APPDATA%/Galaxy2Coop/patches/coop-yoshi
std::filesystem::path coopYoshiPatchRoot();

// Makes sure patchRoot/ObjectData/CoopYoshi00.arc .. (one per kYoshiColours colour) are there for gameData's disc.
// Returns false with err set when Yoshi's archive is missing or unexpected.
bool ensureCoopYoshis(const std::filesystem::path& gameData, const std::filesystem::path& patchRoot, std::string& err);

// The costumes of the mods folder and the mods that are on (`modRoots`, a later one wins; characters.hpp)
// for other players' puppets: patchRoot/ObjectData/Coop<name><slot>.arc (coopCostumeArchive), one copy
// per player slot, so each puppet has textures of its own to show its player's power-up in. Written
// when the mods archives change.
bool ensureCoopCostumes(const std::vector<std::filesystem::path>& modRoots, const std::filesystem::path& patchRoot, std::string& err);

}  // namespace g2c
