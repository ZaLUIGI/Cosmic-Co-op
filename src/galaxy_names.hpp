#pragma once

// Galaxies as the game shows them in English: "YosshiHomeGalaxy" is "Yoshi Star Galaxy" in "World 1",
// its star 1 "Saddle Up with Yoshi". nullptr: not one the game names (the Starship, the menus, ...).

#include <string>

namespace g2c {

const char* galaxyName(const std::string& file);
const char* galaxyWorld(const std::string& file);  // "World 1" .. "World 6", "World S"
const char* starName(const std::string& file, int scenario);

}  // namespace g2c
