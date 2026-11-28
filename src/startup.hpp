#pragma once

// Launcher startup flow: INITIALIZING -> INTRO -> TITLE_REVEAL -> MAIN_MENU -> GAME.
// The intro and title are the game's own sequence (DemoTitleAnim, TitleSequenceProduct); this
// class follows them through Machine::phase and steers them only with Wii Remote presses
// (strap screen, intro skip, "Play Solo" = A+B on the title), so nothing is faked.

#include "launcher_settings.hpp"
#include "machine.hpp"

#include <deque>

namespace g2c {

enum class AppState { Initializing, Intro, TitleReveal, MainMenu, Game };
const char* appStateName(AppState s);

class StartupSequenceManager {
public:
    // Once per host frame. skipPressed: A / Enter / Start / Escape this frame. viFrames: the
    // guest's VI frame counter (presses are timed in guest frames, which can be slower).
    void update(GamePhase phase, const LauncherSettings& settings, bool skipPressed, PadInput& pad, u64 viFrames);

    AppState state() const { return mState; }
    // Main menu "Play Solo": confirm the title screen (A+B) and go to the file select.
    void playSolo();
    // True while the intro is being skipped (asked for, disabled, or already seen this session):
    // the launcher hides it, because the game has no skip of its own.
    bool skipping() const { return mState == AppState::Intro && mSkipping; }
    // Frames spent in the current state (for fades).
    int stateFrames() const { return mStateFrames; }

private:
    struct Press {
        u32 buttons;
        int frames;
    };
    void press(u32 buttons, int holdFrames = 8, int releaseFrames = 8);
    void setState(AppState s);

    AppState mState = AppState::Initializing;
    int mStateFrames = 0;
    int mPhaseFrames = 0;
    GamePhase mLastPhase = GamePhase::Boot;
    bool mIntroSeen = false;    // the intro played (or was skipped) once: never replay it
    bool mSkipping = false;
    u64 mLastVi = 0;
    std::deque<Press> mQueue;
};

}  // namespace g2c
