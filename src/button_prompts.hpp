#pragma once

// Button prompts that match the controller. The game draws its Wii Remote button icons (A, B, C,
// Z, 1, 2, +, -) as glyphs of its picture font (LocalizeData/<language>/LayoutData/Font.arc,
// picturefont.brfnt), whose sheets the GX texture cache uploads like any texture. This builds, from
// the user's own disc, copies of those sheets with each of those glyphs redrawn as the button the
// player's binds put that Wii button on (Xbox, PlayStation, Switch or keyboard), keyed by the
// original sheet's texture hash, for GpuRenderer::setTextureReplacements. The art is drawn here:
// plain circles, pills and key caps with the game's own message font for letters.

#include "input_binds.hpp"
#include "memory.hpp"

#include <filesystem>
#include <string>
#include <unordered_map>
#include <vector>

namespace g2c {

enum class PromptStyle { Wii, Xbox, PlayStation, Switch, Keyboard };

const char* promptStyleName(PromptStyle s);

// Replacement sheets for every language's picture font on the disc (empty for PromptStyle::Wii).
// `log` collects what was done.
std::unordered_map<u64, std::vector<u32>> buildPromptSheets(const std::filesystem::path& discFiles, PromptStyle style, const InputBinds& binds,
                                                           std::vector<std::string>* log = nullptr);

}  // namespace g2c
