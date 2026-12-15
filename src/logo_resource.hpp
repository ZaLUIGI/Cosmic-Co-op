#pragma once

// LogoResourceManager: builds the "SUPER MARIO GALAXY / COSMIC CO-OP" title logo on the user's
// machine from the user's own disc file (LayoutData/TitleLogo.arc). The "2" is cut out of the
// game's logo texture, the rest is scaled up into place, and "COSMIC CO-OP" is lettered beneath
// it in the style of the "2" (red-to-yellow face, silver rim, dark outline, grey extrusion) with a
// system font. The matching sparkle mask and highlight textures and the sparkle/(TM) pane
// positions are updated too. The result is written to a patch root (see hle/disc_patch.hpp); the
// user's game folder is never modified, and nothing game-derived ships with Galaxy2Coop.

#include <filesystem>
#include <string>

namespace g2c {

class LogoResourceManager {
public:
    // Patch root for the Cosmic Co-op logo: %APPDATA%/Galaxy2Coop/patches/cosmic-logo.
    static std::filesystem::path defaultPatchRoot();

    // Makes sure patchRoot/LayoutData/TitleLogo.arc is the logo built from gameData's disc file
    // (rebuilt when the source or the generator changes). Returns false with err set when the
    // source is missing or unexpected or no usable font is found; the caller then keeps the
    // original logo. previewPng (optional) receives the new logo texture.
    static bool ensure(const std::filesystem::path& gameData, const std::filesystem::path& patchRoot, std::string& err,
                       const std::filesystem::path& previewPng = {});

    // Patch root for the launcher's title-screen changes: %APPDATA%/Galaxy2Coop/patches/launcher-menu.
    static std::filesystem::path menuPatchRoot();
    // Hides the title screen's "Press (A) and (B)." prompt (LayoutData/PressStart.arc, pane
    // "PressStart"), which the launcher's main menu replaces. `mods`: a mod's own PressStart.arc is the one hidden.
    static bool ensurePromptHidden(const std::filesystem::path& gameData, const std::filesystem::path& patchRoot, std::string& err,
                                   const std::vector<std::filesystem::path>& mods = {});
};

}  // namespace g2c
