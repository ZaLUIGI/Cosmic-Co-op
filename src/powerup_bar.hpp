#pragma once

// The power-up bar of the solo switcher (test builds): a row of round buttons along the bottom of the game picture.

#include "gpu_canvas.hpp"
#include "memory.hpp"

#include <imgui.h>

#include <filesystem>

namespace g2c {

// Starts rendering the items' pictures from the disc in the background (once; cheap to call every frame).
void preparePowerUpBar(const std::filesystem::path& discFiles);

// Draws the power-up bar along the bottom of the game picture (g0..g1) and returns the player mode
// clicked (-1: none). pointerX/Y: the game's pointer, -1..1 over the picture; click: A or a left click this frame.
int drawPowerUpBar(ImDrawList* dl, GpuCanvas& canvas, const std::filesystem::path& discFiles, ImVec2 g0, ImVec2 g1, float pointerX, float pointerY, bool click, u32 modes, int now, const char* hint = nullptr);

}  // namespace g2c
