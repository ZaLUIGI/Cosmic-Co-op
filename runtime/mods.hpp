#pragma once

// Mods (MODDING.md). The mods folder next to the executable holds the game's own character pack
// (ObjectData, icons, voices) and the player's mods, one folder each: mods/<Name>/, laid out like the
// mods folder itself (files that replace or add disc files, icons/, voices/, textures/). Every mod
// that is on is served over the mods folder, in the player's order: a later mod wins.
// A mod with a character.ini is a new playable character (up to kCustomCharacters of them).

#include <filesystem>
#include <string>
#include <vector>

namespace g2c {

struct ModFolder {
    std::string name;            // its folder's name
    std::filesystem::path dir;
    bool on = true;
    std::string character;       // the name of the character it adds, or ""
};

// The mod folders in `mods`, in load order: the names in `order` ('|'-separated) first, then the
// others by name. Folders the disc also has (ObjectData, LayoutData, ...) and icons, voices,
// textures and textures_dump are the mods folder's own, not mods. `off` lists the mods turned off.
std::vector<ModFolder> listMods(const std::filesystem::path& mods, const std::filesystem::path& discFiles, const std::string& order, const std::string& off);
// The mods that are on, as patch roots (after the mods folder itself), and their characters loaded.
std::vector<std::filesystem::path> modRoots(const std::vector<ModFolder>& mods);

// The mods folder or one of its mods (a patch root where icons/, voices/ and textures/ are looked for).
inline bool isModRoot(const std::filesystem::path& root) {
    return root.filename() == "mods" || root.parent_path().filename() == "mods";
}
// The folder of the mod whose character is in Custom slot `c` (characters.hpp), or empty.
std::filesystem::path customCharacterFolder(int c);
// The names of the mods that are on among `roots`, '|'-separated in order (co-op compares them).
std::string modNames(const std::vector<std::filesystem::path>& roots);

}  // namespace g2c
