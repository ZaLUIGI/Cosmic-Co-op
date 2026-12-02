#pragma once

// The first-run screen: shown while the player's own copy of the game hasn't been imported yet.
// It can't use the game's own menus (those come from the disc), so it draws its own: a night sky,
// the Cosmic Co-op title and a card with the two ways in (an RVZ disc image or a folder extracted
// with Dolphin), drag and drop onto the window, and the import's progress or error.

#include "title_menu.hpp"

#include <string>
#include <vector>

struct ImFont;

namespace g2c {

enum class FirstRunAction { None, PickImage, PickFolder };

struct FirstRunStatus {
    enum class Kind { Waiting, Working, Failed, Done };
    Kind kind = Kind::Waiting;
    float progress = 0;       // 0..1 while working
    std::string message;      // the importer's last message
    bool pickerOpen = false;  // a file or folder dialog is up
    bool converting = false;  // Dolphin is reading an .iso / .wbfs: no percentage, just a sign of life
};

class FirstRunScreen {
public:
    // Adds the screen's fonts (a system font where there is one, else ImGui's own). Call once,
    // right after ImGui::CreateContext and before the first frame.
    void loadFonts();

    // Draws the screen over the whole window (ImGui points) and returns what the player picked.
    // `in` gives keyboard / gamepad navigation; the mouse is read from ImGui.
    FirstRunAction frame(const MenuInput& in, const FirstRunStatus& status);
    // The system UI font loaded for this screen (nullptr: none found), for other ImGui pages.
    ImFont* bodyFont() const { return mBody; }
    ImFont* titleFont() const { return mTitle; }

private:
    ImFont* mTitle = nullptr;  // large bold
    ImFont* mBody = nullptr;   // body text and buttons
    int mSel = 0;              // 0: disc image, 1: folder
    int mTicks = 0;
    bool mMouseUsed = false;   // the mouse has moved over the window
    struct Star {
        float x, y, size, phase;
    };
    std::vector<Star> mStars;
};

}  // namespace g2c
