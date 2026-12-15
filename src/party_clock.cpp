#include "party_clock.hpp"

#include "machine.hpp"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>

namespace g2c {

namespace {
bool gDrawn = false;
std::u16string toU16(const char* s) {
    std::u16string o;
    for (; *s; s++) o += static_cast<char16_t>(static_cast<unsigned char>(*s));
    return o;
}
}  // namespace

void setPartyClockDrawn(bool on) { gDrawn = on; }
bool partyClockDrawn() { return gDrawn; }

bool PartyClock::init(const std::filesystem::path& gameData, Canvas2D* canvas) {
    const std::filesystem::path files = gameData / "files";
    if (!canvas || !mRes.loadFonts(files / "LocalizeData" / "UsEnglish" / "LayoutData" / "Font.arc")) return false;
    mArc = mRes.archive(files / "LayoutData" / "TimeLimit.arc");
    if (!mArc || !mInst.load(mArc, "TimeLimit.brlyt") || !mInst.layout.find("TimeLimit") || !mRes.font("MessageFont26.brfnt") || !mRes.font("PictureFont.brfnt"))
        return false;
    // "Hiders are hiding...": a copy of the digits and their shadow, drawn on its own
    lyt::Pane* msg = mInst.layout.clonePane("TxtNumber", "TxtMsg");
    lyt::Pane* sha = mInst.layout.clonePane("ShaNumber", "ShaMsg");
    if (!msg || !sha) return false;
    for (lyt::Pane* p : {msg, sha}) p->w = 600, p->tx = 0, p->ty = 0, p->sx = p->sy = 1, p->origin = 4, p->textPos = 4, p->setVisible(false);
    sha->tx = 2, sha->ty = -2;
    mCanvas = canvas;
    mLr = std::make_unique<lyt::Renderer>(canvas);
    const lyt::Resources res = mRes.forArchive(mArc);
    // the stopwatch: the picture font's "g", as the comet timer shows it
    mInst.setText(*mLr, res, "TxtTime", u"g");
    mInst.setText(*mLr, res, "ShaTime", u"g");
    mInst.setText(*mLr, res, "TxtMsg", u"Hiders are hiding...");
    mInst.setText(*mLr, res, "ShaMsg", u"Hiders are hiding...");
    return true;
}

void PartyClock::render(Machine& machine, const SDL_FRect& r, bool paused) {
    gDrawn = mLr != nullptr;
    if (!mLr) return;
    const Machine::CoopPartyView v = machine.coopPartyView();
    if (v.phase != 3 && v.phase != 4) {  // Hide, Seek
        mPhase = 0;
        return;
    }
    const u64 now = static_cast<u64>(std::chrono::steady_clock::now().time_since_epoch() / std::chrono::milliseconds(1));
    const float left = v.endMs > now ? static_cast<float>(v.endMs - now) : 0.0f;  // ms
    if (v.phase != mPhase || v.round != mRound) {
        mPhase = v.phase, mRound = v.round, mAppear = 0, mLastMs = now, mPhaseMs = left;
        mInst.play("Wait", 6);  // the digits' yellow and the stopwatch's white (the last seconds' red undone)
    }
    const int secs = static_cast<int>((left + 999.0f) / 1000.0f);
    char clock[16];
    std::snprintf(clock, sizeof clock, "%02d:%02d", secs / 60, secs % 60);  // as MR::makeMinuteAndSecondString writes it
    const lyt::Resources res = mRes.forArchive(mArc);
    if (const std::u16string t = toU16(clock); t != mShown) {
        mInst.setText(*mLr, res, "TxtNumber", t);
        mInst.setText(*mLr, res, "ShaNumber", t);
        mShown = t;
    }
    // As TimeLimitLayout moves it: Appear as a phase begins (up, big, blinking); 1.5x with TimeSignal's blink
    // for 100 frames at 5:00, 3:00, 1:00 and 0:30; 1.5x from 0:10 on, TimeLimit's red pulse with it
    constexpr float kFrame = 1000.0f / 60.0f, kRamp = 8 * kFrame, kKeep = 100 * kFrame;
    auto ease = [](float t) { return 0.5f - 0.5f * std::cos(std::clamp(t, 0.0f, 1.0f) * 3.14159265f); };
    // (Appear goes by the frames drawn, 3 at most each: a stall as the phase begins doesn't swallow it)
    mAppear += static_cast<float>(std::min<u64>(now - mLastMs, 50)) / kFrame, mLastMs = now;
    mInst.play("Appear", mAppear);  // (its last frame: the clock at rest)
    float grow = 0;
    for (const float at : {300000.0f, 180000.0f, 60000.0f, 30000.0f}) {
        const float e = at - left;
        if (e < 0 || e >= 2 * kRamp + kKeep || at > mPhaseMs - 500) continue;  // (not as the phase begins)
        grow = e < kRamp ? ease(e / kRamp) : e < kRamp + kKeep ? 1 : 1 - ease((e - kRamp - kKeep) / kRamp);
        if (e >= kRamp && e < kRamp + kKeep) mInst.play("TimeSignal", (e - kRamp) / kFrame);
    }
    if (left <= 10000) grow = ease((10000 - left) / kRamp), mInst.play("TimeLimit", (10000 - left) / kFrame);
    lyt::Pane* tl = mInst.layout.find("TimeLimit");
    tl->sx *= 1 + 0.5f * grow, tl->sy *= 1 + 0.5f * grow;
    const lyt::View view{r.x + r.w * 0.5f, r.y + r.h * 0.5f, r.h / 456.0f};
    if (v.phase == 3 && v.myRole == 2) {
        // a seeker waits blind while the hiders hide: a black screen, the clock big in the middle
        const SDL_FColor k{0.0f, 0.0f, 0.03f, 1.0f};
        const SDL_Vertex q[4] = {{{r.x, r.y}, k, {0, 0}}, {{r.x + r.w, r.y}, k, {0, 0}}, {{r.x, r.y + r.h}, k, {0, 0}}, {{r.x + r.w, r.y + r.h}, k, {0, 0}}};
        const int idx[6] = {0, 1, 2, 2, 1, 3};
        mCanvas->geometry(nullptr, q, 4, idx, 6);
        mLr->drawAt(mInst.layout, res, view, *tl, -3 * tl->tx, 40 - 3 * tl->ty, 3);
        mInst.play("Wait", 6);  // (the message shares the digits' material: yellow, not the last seconds' red)
        for (const char* n : {"ShaMsg", "TxtMsg"})
            if (lyt::Pane* p = mInst.layout.find(n)) {
                p->setVisible(true);
                mLr->drawAt(mInst.layout, res, view, *p, 0, -60, 1.4f);
                p->setVisible(false);
            }
    } else if (!paused) {
        mLr->drawAt(mInst.layout, res, view, *tl, 0, 0, 1);  // where the game puts its comet timer
    }
    mLr->endFrame();
}

}  // namespace g2c
