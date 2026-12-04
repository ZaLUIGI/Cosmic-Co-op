#pragma once

// Hide and Seek's round end in the look of a race's (LayoutData/Race.arc, as a Fluzzard race ends): the
// winners' "Goal!" (its orange words and pop) and the losers' purple "lost" words, with who won in their
// place: "SEEKERS WIN!", "HIDERS WIN!", or the one hider still free, "<NAME> WINS!". The race font has only
// the letters its own words need, so the others come from its French and Spanish copies and its smaller
// sizes, and K (none has one) is made of an I and half an X. The game plays the race's sparkle and jingle
// (coop_party.cpp); the scoreboard comes under the words (coop_panel.cpp).

#include "canvas2d.hpp"
#include "layout/nw4r_layout.hpp"

#include <SDL3/SDL.h>

#include <array>
#include <cstdint>
#include <filesystem>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

namespace g2c {

class Machine;

class PartyResult {
public:
    bool init(const std::filesystem::path& gameData, Canvas2D* canvas);
    bool ready() const { return mLr != nullptr; }
    // This frame's words (a round's end only), over `gameRect` (window pixels)
    void render(Machine& machine, const SDL_FRect& gameRect);
    // (testing: the words for `text`, won or lost, `ms` into the end, drawn at `view`)
    void drawAt(const lyt::View& view, const std::string& text, bool won, float ms);

private:
    const lyt::Font* fallback(char16_t ch) const;

    lyt::ResourceCache mRes, mFr, mEs;  // the English fonts (and the race's archive), the French and Spanish ones
    std::shared_ptr<DiscArchive> mArc;
    lyt::LayoutInstance mInst;
    std::unique_ptr<lyt::Renderer> mLr;
    lyt::Font mMore;  // letters only the smaller race font has (C, X, digits), at the big one's size, and K
    std::vector<const lyt::Font*> mFallback;  // ... after the French and Spanish big ones
    std::unordered_map<std::string, std::array<float, 3>> mAuthored;  // a text pane's own font width, height and letter gap
    std::string mShown;
    bool mShownWon = false;
    std::uint8_t mRound = 0;  // the round end on screen (0: none)
    float mMs = 0;            // ... how long it has shown
    std::uint64_t mLastMs = 0;
};

// PartyResult draws the round's winners (the ImGui scoreboard leaves out its title and waits for the words)
void setPartyResultDrawn(bool on);
bool partyResultDrawn();

}  // namespace g2c
