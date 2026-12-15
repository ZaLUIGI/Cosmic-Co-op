#include "party_board.hpp"

#include "coop_panel.hpp"
#include "gpu_canvas.hpp"
#include "machine.hpp"
#include "png.hpp"

#include <algorithm>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <cstdio>

namespace g2c {

namespace {
bool gDrawn = false;

constexpr char16_t kStar = u'7';  // the picture font's Power Star, the one the HUD's counter shows

// Layout units (the game picture is 456 high), the board's own space: x from its middle, y down from its top
constexpr float kWidth = 480, kTopMargin = 10, kBottomMargin = 8, kRowHeight = 26;
constexpr float kPad = 18, kTitleY = -19, kColumnsY = -45, kFirstRow = -58, kLegendGap = 17;
constexpr float kRankX = -222, kIconX = -197, kNameX = -180, kRoleX = -56, kRoundX = 0, kGainX = 168, kTotalX = 226;
constexpr float kPanelHeight = 140;  // the pause screen panel's own
constexpr float kStarGap = 14, kTitleSize = 26, kRowSize = 19, kSmallSize = 14;

std::u16string toU16(const std::string& s) {
    std::u16string o;
    for (std::size_t i = 0; i < s.size();) {
        const unsigned char c = static_cast<unsigned char>(s[i]);
        const int n = c < 0x80 ? 1 : (c >> 5) == 6 ? 2 : (c >> 4) == 14 ? 3 : 1;
        char32_t cp = n == 1 ? c : c & (0xFF >> (n + 1));
        for (int k = 1; k < n && i + static_cast<std::size_t>(k) < s.size(); k++) cp = cp << 6 | (static_cast<unsigned char>(s[i + static_cast<std::size_t>(k)]) & 0x3F);
        o += cp < 0x10000 ? static_cast<char16_t>(cp) : u'?';
        i += static_cast<std::size_t>(n);
    }
    return o;
}
}  // namespace

void setPartyBoardDrawn(bool on) { gDrawn = on; }
bool partyBoardDrawn() { return gDrawn; }

bool PartyBoard::init(const std::filesystem::path& gameData, Canvas2D* canvas) {
    const std::filesystem::path files = gameData / "files";
    if (!canvas || !mRes.loadFonts(files / "LocalizeData" / "UsEnglish" / "LayoutData" / "Font.arc")) return false;
    mTimeArc = mRes.archive(files / "LayoutData" / "TimeLimit.arc");
    mFrameArc = mRes.archive(files / "LayoutData" / "PauseMenu.arc");
    if (!mTimeArc || !mFrameArc || !mTime.load(mTimeArc, "TimeLimit.brlyt") || !mFrame.load(mFrameArc, "PauseMenu.brlyt") || !mFrame.layout.find("WinBase") ||
        !mRes.font("MessageFont26.brfnt") || !mRes.font("PictureFont.brfnt"))
        return false;
    // a text pane and its shadow from the timer's digits (message font) and its stopwatch (picture font)
    auto makeText = [this](const char* txt, const char* sha, const char* name, Text& out) {
        const lyt::Pane* t = mTime.layout.find(txt);
        if (!t) return false;
        out.size = t->fontH;
        out.txt = mTime.layout.clonePane(txt, std::string("Txt") + name);
        out.sha = mTime.layout.clonePane(sha, std::string("Sha") + name);
        if (!out.txt || !out.sha) return false;
        for (lyt::Pane* p : {out.txt, out.sha}) p->tx = p->ty = 0, p->w = 1000, p->h = out.size * 2, p->sx = p->sy = 1, p->textAlign = 0, p->setVisible(false);
        return true;
    };
    if (!makeText("TxtNumber", "ShaNumber", "Board", mWords) || !makeText("TxtTime", "ShaTime", "Star", mIcons)) return false;
    lyt::Pane* panel = mFrame.layout.find("WinBase");
    for (lyt::Pane* child : panel->children) child->setVisible(false);
    for (lyt::Pane* p = panel; p; p = p->parent) p->tx = p->ty = 0, p->sx = p->sy = 1;
    // a darker fill than the pause screen's teal, so the text stands out of any picture; the panel's own fill
    // is a texture that breaks when the panel is resized, so its colour is a plain one
    const lyt::Color fill{0.0f, 0.36f, 0.4f, 1};
    panel->mat = -1;
    panel->inflL = panel->inflR = panel->inflT = panel->inflB = -14;  // (inside the rounded corners)
    for (lyt::Color& c : panel->vtx) c = fill;
    for (const lyt::WindowFrame& f : panel->frames) mFrame.layout.materials[static_cast<std::size_t>(f.mat)].tev[1] = fill;
    mYellow = mTime.layout.materials[static_cast<std::size_t>(mWords.txt->mat)].tev[1];
    mCanvas = canvas;
    mLr = std::make_unique<lyt::Renderer>(canvas);
    return true;
}

// One line of text (`align` 0 left, 1 centred, 2 right of x), its middle at y, squeezed to `maxWidth`. The
// timer's digits take their colour from their material, so `colour` goes there (the picture font's icons keep their own).
void PartyBoard::text(const lyt::View& view, const lyt::Resources& res, const Text& t, const std::u16string& s, float x, float y, float height, int align, const lyt::Color& colour,
                      float maxWidth, float alpha) {
    float k = height / t.size;
    for (lyt::Pane* p : {t.txt, t.sha}) p->text = s, p->origin = p->textPos = static_cast<std::uint8_t>(3 + align);
    if (maxWidth > 0)
        if (const float w = mLr->textWidth(mTime.layout, res, *t.txt, s) * k; w > maxWidth) k *= maxWidth / w;
    if (&t == &mWords) {
        lyt::Material& mat = mTime.layout.materials[static_cast<std::size_t>(t.txt->mat)];
        mat.tev[0] = {colour.r, colour.g, colour.b, 0}, mat.tev[1] = colour;
    }
    for (lyt::Pane* p : {t.sha, t.txt}) {
        p->setVisible(true);
        const float o = p == t.sha ? k : 0;
        mLr->drawAt(mTime.layout, res, view, *p, x + 2 * o, y - 2 * o, k, alpha);
        p->setVisible(false);
    }
}

void PartyBoard::drawAt(const lyt::View& screen, const Board& board, float alpha) {
    if (!mLr || board.rows.empty()) return;
    const float n = static_cast<float>(board.rows.size());
    const float height = -kFirstRow + n * kRowHeight + kLegendGap + 20;
    // the whole board shrinks to fit under the race's words when there are many players
    const float fit = std::min(1.0f, (456.0f * 0.5f - kTopMargin - kBottomMargin) / height);
    const lyt::View view{screen.cx, screen.cy + kTopMargin * screen.scale, screen.scale * fit};
    const lyt::Resources res = mRes.forArchive(mTimeArc), frameRes = mRes.forArchive(mFrameArc);
    const lyt::Color white{1, 1, 1, 1}, seeker{1.0f, 0.42f, 0.32f, 1}, hider{0.62f, 1.0f, 0.5f, 1};

    // the frame: the pause screen's panel at its own height, scaled to the board's (a taller window's frame stretches badly)
    lyt::Pane* panel = mFrame.layout.find("WinBase");
    panel->w = kWidth, panel->h = kPanelHeight, panel->sx = 1, panel->sy = height / kPanelHeight;
    mLr->draw(mFrame.layout, frameRes, view, panel, 0, 0, alpha);

    text(view, res, mWords, toU16(board.title), 0, kTitleY, kTitleSize, 1, white, kWidth - 2 * kPad, alpha);
    const lyt::Color muted{0.82f, 0.86f, 0.95f, 1};
    text(view, res, mWords, u"Player", kNameX, kColumnsY, kSmallSize, 0, muted, 0, alpha);
    text(view, res, mWords, u"This round", kRoundX, kColumnsY, kSmallSize, 0, muted, 0, alpha);
    text(view, res, mWords, u"Points", kGainX, kColumnsY, kSmallSize, 2, muted, 0, alpha);
    text(view, res, mWords, u"Total", kTotalX, kColumnsY, kSmallSize, 2, muted, 0, alpha);

    for (std::size_t i = 0; i < board.rows.size(); i++) {
        const Row& r = board.rows[i];
        const float y = kFirstRow - kRowHeight * (static_cast<float>(i) + 0.5f);
        if (r.local) {
            // the player's own row, lit
            const float x0 = view.cx + (-kWidth * 0.5f + kPad * 0.5f) * view.scale, x1 = view.cx + (kWidth * 0.5f - kPad * 0.5f) * view.scale;
            const float y0 = view.cy - (y + kRowHeight * 0.5f) * view.scale, y1 = view.cy - (y - kRowHeight * 0.5f) * view.scale;
            const SDL_FColor c{1, 1, 1, 0.16f * alpha};
            const SDL_Vertex q[4] = {{{x0, y0}, c, {0, 0}}, {{x1, y0}, c, {0, 0}}, {{x0, y1}, c, {0, 0}}, {{x1, y1}, c, {0, 0}}};
            const int idx[6] = {0, 1, 2, 2, 1, 3};
            mCanvas->geometry(nullptr, q, 4, idx, 6);
        }
        const lyt::Color& tag = r.role == 2 ? seeker : hider;
        text(view, res, mWords, toU16("#" + std::to_string(i + 1)), kRankX, y, kRowSize, 1, r.leader ? mYellow : white, 0, alpha);
        if (r.icon) {
            const float half = 11.5f * view.scale, cx = view.cx + kIconX * view.scale, cy = view.cy - y * view.scale;
            const SDL_FColor c{1, 1, 1, alpha};
            const SDL_Vertex q[4] = {{{cx - half, cy - half}, c, {0, 0}}, {{cx + half, cy - half}, c, {1, 0}}, {{cx - half, cy + half}, c, {0, 1}}, {{cx + half, cy + half}, c, {1, 1}}};
            const int idx[6] = {0, 1, 2, 2, 1, 3};
            mCanvas->geometry(r.icon, q, 4, idx, 6);
        }
        text(view, res, mWords, toU16(r.name), kNameX, y, kRowSize, 0, white, kRoleX - kNameX - 6, alpha);
        if (r.role) text(view, res, mWords, r.role == 2 ? u"Seeker" : u"Hider", kRoleX, y, kSmallSize + 1, 0, tag, kRoundX - kRoleX - 6, alpha);
        text(view, res, mWords, toU16(r.result), kRoundX, y, kSmallSize, 0, white, kGainX - kRoundX - 52, alpha);
        text(view, res, mWords, toU16("+" + std::to_string(r.gain)), kGainX, y, kRowSize, 2, mYellow, 0, alpha);
        const std::u16string total = toU16(std::to_string(r.total));
        const float starX = kTotalX - mLr->textWidth(mTime.layout, res, *mWords.txt, total) * kRowSize / mWords.size - kStarGap;
        text(view, res, mIcons, std::u16string(1, kStar), starX, y, kRowSize, 1, white, 0, alpha);
        text(view, res, mWords, total, kTotalX, y, kRowSize, 2, r.leader ? mYellow : white, 0, alpha);
    }
    const lyt::Color muted2{0.88f, 0.9f, 0.96f, 1};
    text(view, res, mWords, u"Catch +3  \u00B7  Every 30 s free +1  \u00B7  Never caught +5", 0, kFirstRow - n * kRowHeight - kLegendGap, kSmallSize, 1, muted2, kWidth - 2 * kPad, alpha);
    mLr->endFrame();
}

void PartyBoard::render(Machine& machine, GpuCanvas& canvas, const SDL_FRect& r) {
    gDrawn = mLr != nullptr;
    if (!mLr) return;
    const Machine::CoopPartyView v = machine.coopPartyView();
    if (v.phase != 5) {  // a round's end only
        mRound = 0;
        return;
    }
    const std::uint64_t now = static_cast<std::uint64_t>(std::chrono::steady_clock::now().time_since_epoch() / std::chrono::milliseconds(1));
    if (v.round != mRound) mRound = v.round, mSeenMs = now;
    // under the race's words, which come first
    constexpr std::uint64_t kWait = 1300, kFade = 300;
    if (now < mSeenMs + kWait) return;
    const float alpha = std::min(1.0f, static_cast<float>(now - mSeenMs - kWait) / static_cast<float>(kFade));

    const CoopStatus st = machine.coopNet->status();
    std::vector<const CoopPlayerInfo*> order;
    for (const CoopPlayerInfo& p : st.players) order.push_back(&p);
    std::stable_sort(order.begin(), order.end(), [&](const CoopPlayerInfo* a, const CoopPlayerInfo* b) { return v.score[a->id % kCoopMaxPlayers] > v.score[b->id % kCoopMaxPlayers]; });
    Board board;
    board.title = "Round " + std::to_string(v.round) + " \xC2\xB7 " + v.mapName;
    board.seekersWon = v.winner == 1;
    const u16 best = order.empty() ? 0 : v.score[order.front()->id % kCoopMaxPlayers];
    for (const CoopPlayerInfo* p : order) {
        const int id = p->id % kCoopMaxPlayers;
        Row row;
        row.name = p->name, row.role = v.freeSecs[id] == 0 ? 2 : 1, row.gain = v.gain[id], row.total = v.score[id];
        row.local = p->id == st.localId, row.leader = best > 0 && v.score[id] == best;
        row.icon = coopPlayerIconTexture(machine, canvas, *p);
        const u16 f = v.freeSecs[id];
        const int n = v.catches[id];
        const std::string got = n == 1 ? "1 catch" : std::to_string(n) + " catches";
        if (f == 0xFFFF) {
            row.result = "never caught!";
        } else if (f == 0) {
            row.result = n ? got : "no catches";
        } else {
            char b[48];
            std::snprintf(b, sizeof b, "caught at %d:%02d", (f - 1) / 60, (f - 1) % 60);
            row.result = std::string(b) + (n ? ", " + got : "");
        }
        board.rows.push_back(std::move(row));
    }
    drawAt({r.x + r.w * 0.5f, r.y + r.h * 0.5f, r.h / 456.0f}, board, alpha);
}

// --render-party-board <game_data> <out.png> <seekers 0/1> <players>: Hide and Seek's scoreboard with sample
// rows, offscreen (2x, 16:9, software renderer)
int runRenderPartyBoard(char** argv) {
    SDL_Surface* surf = SDL_CreateSurface(1620, 912, SDL_PIXELFORMAT_ABGR8888);
    SDL_Renderer* r = surf ? SDL_CreateSoftwareRenderer(surf) : nullptr;
    if (!r) {
        std::fprintf(stderr, "cannot create a software renderer: %s\n", SDL_GetError());
        return 1;
    }
    SDL_SetRenderDrawBlendMode(r, SDL_BLENDMODE_BLEND);
    SDL_SetRenderDrawColor(r, 150, 190, 230, 255);
    SDL_RenderClear(r);
    SdlRendererCanvas sc(r);
    PartyBoard pb;
    if (!pb.init(argv[2], &sc)) {
        std::fprintf(stderr, "cannot load the board layouts\n");
        return 1;
    }
    PartyBoard::Board board;
    board.title = "Round 2 \xC2\xB7 Puzzle Plank Galaxy";
    board.seekersWon = std::atoi(argv[4]) != 0;
    const char* names[] = {"ClientLuigi", "HostMario", "Waluigi_The_Great", "Toad"};
    const char* results[] = {"never caught!", "caught at 0:41, 2 catches", "1 catch", "no catches"};
    for (int i = 0; i < std::atoi(argv[5]); i++) {
        PartyBoard::Row row;
        row.name = names[i % 4], row.result = results[i % 4], row.role = i % 2 + 1, row.gain = 8 - i, row.total = 21 - 3 * i, row.local = i == 1, row.leader = i == 0;
        board.rows.push_back(row);
    }
    pb.drawAt({810.0f, 456.0f, 2.0f}, board, 1.0f);
    SDL_FlushRenderer(r);
    std::vector<u32> px(static_cast<std::size_t>(surf->w) * surf->h);
    for (int y = 0; y < surf->h; y++) std::memcpy(&px[static_cast<std::size_t>(y) * surf->w], static_cast<const char*>(surf->pixels) + y * surf->pitch, surf->w * 4);
    writePng(argv[3], static_cast<u32>(surf->w), static_cast<u32>(surf->h), px);
    SDL_DestroyRenderer(r);
    SDL_DestroySurface(surf);
    return 0;
}

}  // namespace g2c
