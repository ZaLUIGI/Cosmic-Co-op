#pragma once

// Hide and Seek's clock in the game's own look: the comet timer's layout (LayoutData/TimeLimit.arc:
// the picture font's stopwatch and the message font's digits, each with its shadow), drawn through
// the launcher's layout runtime on the window's canvas, over the game picture and under ImGui. A
// blinded seeker's black screen is drawn here too, under the big clock and "Hiders are hiding...".

#include "canvas2d.hpp"
#include "layout/nw4r_layout.hpp"

#include <SDL3/SDL.h>

#include <cstdint>
#include <filesystem>
#include <memory>
#include <string>

namespace g2c {

class Machine;

class PartyClock {
public:
    bool init(const std::filesystem::path& gameData, Canvas2D* canvas);
    bool ready() const { return mLr != nullptr; }
    // This frame's clock (Hide and Seek's Hide and Seek phases only), over `gameRect` (window pixels);
    // `paused`: the game's pause menu is up, and the clock stays off its buttons
    void render(Machine& machine, const SDL_FRect& gameRect, bool paused);

private:
    Canvas2D* mCanvas = nullptr;
    lyt::ResourceCache mRes;
    std::shared_ptr<DiscArchive> mArc;
    lyt::LayoutInstance mInst;
    std::unique_ptr<lyt::Renderer> mLr;
    std::u16string mShown;
    std::uint8_t mPhase = 0, mRound = 0;  // the phase on screen
    float mAppear = 0;                    // ... its Appear's frame
    std::uint64_t mLastMs = 0;            // (the last frame drawn)
    float mPhaseMs = 0;  // ... and how long it was then
};

// PartyClock draws the clock and the black screen (the ImGui HUD leaves them out)
void setPartyClockDrawn(bool on);
bool partyClockDrawn();

}  // namespace g2c
