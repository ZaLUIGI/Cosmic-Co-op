#pragma once

// Pictures of the power-up items for the power-up bar, rendered from the item models on the player's
// own disc (ObjectData/PowerUpFire.arc and so on) when the bar is first opened. Nothing of the
// game's is shipped: the models are read and drawn here, in a small software renderer.

#include "memory.hpp"

#include <filesystem>
#include <string>
#include <utility>
#include <vector>

namespace g2c {

struct ItemIcon {
    int w = 0, h = 0;
    std::vector<u32> rgba;  // packRgba order, w*h, transparent background
};

// The bar's items left to right (Normal, Cloud, Rock, Bee, Boo, Fire, Spring, Rainbow, Ice, Flying): the
// model's archive and its tint. The disc has no Ice Flower or Red Star: the Fire Flower and Power Star, tinted.
inline constexpr std::pair<const char*, int> kItemIconModels[] = {{"MarioCap", 0},     {"PowerUpCloud", 4},  {"PowerUpRock", 0},
                                                                  {"PowerUpBee", 0},   {"PowerUpTeresa", 0}, {"PowerUpFire", 0},
                                                                  {"PowerUpHopper", 0}, {"PowerUpInvincible", 3}, {"PowerUpFire", 1},
                                                                  {"PowerStar", 2}};

// tint: 0 none, 1 icy (the Fire Flower made an Ice Flower), 2 red (the Power Star made a Red Star),
// 3 rainbow (the Rainbow Star, whose colour the game animates), 4 the Cloud Flower (its cloud's colour register, set by the game, white).
// Empty on failure (no such archive, or a model this reader can't follow).
ItemIcon renderItemIcon(const std::filesystem::path& discFiles, const std::string& archive, int size, int tint = 0, std::string* log = nullptr);

}  // namespace g2c
