#pragma once

// Hide and Seek's scoreboard at a round's end, in the game's own look: the pause screen's teal panel
// (LayoutData/PauseMenu.arc) as its frame, the comet timer's text panes (TimeLimit.arc: the message
// font's digits and the picture font's icons, each with its shadow) for the words and the Power Star, and
// the players' head icons from the Tab list. Drawn through the launcher's layout runtime on the window's
// canvas, under the race's words (PartyResult) and under ImGui.

#include "canvas2d.hpp"
#include "layout/nw4r_layout.hpp"

#include <SDL3/SDL.h>

#include <cstdint>
#include <filesystem>
#include <memory>
#include <string>
#include <vector>

namespace g2c {

class Machine;
class GpuCanvas;

class PartyBoard {
public:
    struct Row {
        std::string name, result;  // result: "never caught!", "caught at 1:23, 2 catches", ...
        int role = 0;              // 0 none, 1 hider, 2 seeker
        int gain = 0, total = 0;
        bool local = false, leader = false;
        Canvas2D::Texture* icon = nullptr;  // the head (none: a plain disc)
    };
    struct Board {
        std::string title;  // "Round 2 - Puzzle Plank Galaxy"
        bool seekersWon = false;
        std::vector<Row> rows;  // best first
    };

    bool init(const std::filesystem::path& gameData, Canvas2D* canvas);
    bool ready() const { return mLr != nullptr; }
    // This frame's board (a round's end only, a moment after the race's words come), over `gameRect` (window pixels)
    void render(Machine& machine, GpuCanvas& canvas, const SDL_FRect& gameRect);
    // (testing: `board` at `view`, `alpha` in)
    void drawAt(const lyt::View& view, const Board& board, float alpha);

private:
    struct Text {
        lyt::Pane *txt = nullptr, *sha = nullptr;  // a text pane and its shadow
        float size = 0;                            // the authored font height
    };
    void text(const lyt::View& view, const lyt::Resources& res, const Text& pane, const std::u16string& s, float x, float y, float height, int align, const lyt::Color& colour,
              float maxWidth, float alpha);

    Canvas2D* mCanvas = nullptr;
    lyt::ResourceCache mRes;
    std::shared_ptr<DiscArchive> mTimeArc, mFrameArc;
    lyt::LayoutInstance mTime, mFrame;
    std::unique_ptr<lyt::Renderer> mLr;
    Text mWords, mIcons;                   // the message font's, the picture font's
    lyt::Color mYellow;                    // the comet timer's digits
    std::uint8_t mRound = 0;               // the round end on screen (0: none)
    std::uint64_t mSeenMs = 0;             // ... when it came
};

// PartyBoard draws the round's scoreboard (the ImGui one stays for when it can't)
void setPartyBoardDrawn(bool on);
bool partyBoardDrawn();

// --render-party-board <game_data> <out.png> <seekers 0/1> <players>: the board with sample rows, offscreen
int runRenderPartyBoard(char** argv);

}  // namespace g2c
