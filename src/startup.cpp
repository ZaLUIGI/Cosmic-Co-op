#include "startup.hpp"

namespace g2c {

namespace {
constexpr u32 kA = 0x800, kB = 0x400;
}

const char* appStateName(AppState s) {
    switch (s) {
    case AppState::Intro: return "INTRO";
    case AppState::TitleReveal: return "TITLE_REVEAL";
    case AppState::MainMenu: return "MAIN_MENU";
    case AppState::Game: return "GAME";
    default: return "INITIALIZING";
    }
}

void StartupSequenceManager::press(u32 buttons, int holdFrames, int releaseFrames) {
    mQueue.push_back({buttons, holdFrames});
    mQueue.push_back({0, releaseFrames});
}

void StartupSequenceManager::setState(AppState s) {
    if (s != mState) {
        mState = s;
        mStateFrames = 0;
    }
}

void StartupSequenceManager::playSolo() {
    if (mState == AppState::MainMenu) press(kA | kB, 10, 10);
}

void StartupSequenceManager::update(GamePhase phase, const LauncherSettings& settings, bool skipPressed, PadInput& pad, u64 viFrames) {
    const int dv = mLastVi == 0 ? 0 : static_cast<int>(viFrames - mLastVi);
    mLastVi = viFrames;
    mStateFrames++;
    if (phase != mLastPhase) {
        mLastPhase = phase;
        mPhaseFrames = 0;
        mSkipping = false;
    } else {
        mPhaseFrames += dv;
    }
    switch (phase) {
    case GamePhase::Boot:
        setState(AppState::Initializing);
        break;
    case GamePhase::Strap:
        // The Wii Remote strap reminder is not part of the intro: dismiss it.
        setState(AppState::Initializing);
        if (mQueue.empty() && mPhaseFrames >= 40) {
            press(kA);
            mPhaseFrames = 0;
        }
        break;
    case GamePhase::Intro:
        setState(AppState::Intro);
        // Skip when asked, when the intro is disabled, or when it already played this session.
        if (skipPressed || !settings.playIntro || mIntroSeen) mSkipping = true;
        if (mSkipping && mQueue.empty() && mPhaseFrames >= 20) {
            press(kA);
            mPhaseFrames = 0;
        }
        break;
    case GamePhase::TitleReveal:
    case GamePhase::TitleWait:
        setState(AppState::TitleReveal);
        mIntroSeen = true;
        break;
    case GamePhase::Title:
        setState(AppState::MainMenu);
        mIntroSeen = true;
        break;
    case GamePhase::Decide:
    case GamePhase::InGame:
        setState(AppState::Game);
        mIntroSeen = true;
        break;
    }
    // Feed the queued presses to the game.
    u32 inject = 0;
    if (!mQueue.empty()) {
        Press& p = mQueue.front();
        inject = p.buttons;
        p.frames -= dv;
        if (p.frames <= 0) mQueue.pop_front();
    }
    pad.inject.store(inject);
}

}  // namespace g2c
