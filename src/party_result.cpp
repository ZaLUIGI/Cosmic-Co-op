#include "party_result.hpp"

#include "machine.hpp"

#include <algorithm>
#include <chrono>
#include <cmath>

namespace g2c {

namespace {
bool gDrawn = false;
using lyt::Font;
using lyt::Image;

// a glyph's cell in its sheet (sheet pixels), and its widths
struct Cell {
    const Image* im = nullptr;
    int x = 0, y = 0;
    Font::Width wd;
};
Cell cellOf(const Font& f, char16_t ch) {
    Cell c;
    const int g = f.glyph(ch), per = f.sheetRow * f.sheetLine;
    if (g < 0 || g / per >= static_cast<int>(f.sheets.size())) return c;
    c.im = &f.sheets[static_cast<std::size_t>(g / per)];
    c.x = (g % per % f.sheetRow) * (f.cellW + 1), c.y = (g % per / f.sheetRow) * (f.cellH + 1);
    c.wd = f.widthOf(g);
    return c;
}
// a pixel as the big race font has it (I4: the same in every channel; 136 its border, 255 its fill); the small
// one's IA4 (a black border and a white fill, both opaque) put the same way
float level(std::uint32_t px) {
    const float i = static_cast<float>(px & 0xFF), a = static_cast<float>(px >> 24);
    return i == a ? i : a * (136.0f + 119.0f * i / 255.0f) / 255.0f;
}
// ... at (x, y) in a glyph's cell (bilinear; nothing outside it)
float sample(const Font& f, const Cell& c, float x, float y) {
    const int x0 = static_cast<int>(std::floor(x - 0.5f)), y0 = static_cast<int>(std::floor(y - 0.5f));
    const float fx = x - 0.5f - static_cast<float>(x0), fy = y - 0.5f - static_cast<float>(y0);
    float sum = 0;
    for (int j = 0; j < 2; j++)
        for (int i = 0; i < 2; i++) {
            const int px = x0 + i, py = y0 + j;
            if (px < 0 || py < 0 || px >= c.wd.glyph || py >= f.cellH || c.x + px >= c.im->w || c.y + py >= c.im->h) continue;
            sum += (i ? fx : 1 - fx) * (j ? fy : 1 - fy) * level(c.im->px[static_cast<std::size_t>(c.y + py) * static_cast<std::size_t>(c.im->w) + static_cast<std::size_t>(c.x + px)]);
        }
    return sum;
}
// where a glyph draws in its cell: columns [x0, x1), rows [y0, y1)
struct Extent {
    int x0 = 1 << 20, x1 = 0, y0 = 1 << 20, y1 = 0;
    bool empty() const { return x1 <= x0 || y1 <= y0; }
};
Extent extentOf(const Font& f, const Cell& c) {
    Extent e;
    for (int y = 0; y < f.cellH; y++)
        for (int x = 0; x < c.wd.glyph; x++)
            if (sample(f, c, static_cast<float>(x) + 0.5f, static_cast<float>(y) + 0.5f) > 32)
                e.x0 = std::min(e.x0, x), e.x1 = std::max(e.x1, x + 1), e.y0 = std::min(e.y0, y), e.y1 = std::max(e.y1, y + 1);
    return e;
}
std::u16string toU16(const std::string& s) {
    std::u16string o;
    for (unsigned char ch : s) o += static_cast<char16_t>(ch < 0x80 ? ch : u'?');  // (UTF-8 past ASCII: the message font's "?")
    return o;
}
}  // namespace

void setPartyResultDrawn(bool on) { gDrawn = on; }
bool partyResultDrawn() { return gDrawn; }

bool PartyResult::init(const std::filesystem::path& gameData, Canvas2D* canvas) {
    const std::filesystem::path files = gameData / "files", loc = files / "LocalizeData";
    if (!canvas || !mRes.loadFonts(loc / "UsEnglish" / "LayoutData" / "Font.arc")) return false;
    mArc = mRes.archive(files / "LayoutData" / "Race.arc");
    if (!mArc || !mInst.load(mArc, "Race.brlyt") || !mInst.layout.find("Goal") || !mInst.layout.find("Lose") || !mRes.font("MenuFont96.brfnt") ||
        !mRes.font("MessageFont26.brfnt"))
        return false;
    // The letters the race font lacks: its French and Spanish copies' (I, N, P, R, F, H, V, Q, z), then its
    // small size's C, X, j and digits at the big size (scaled by an I's height, on the same baseline), and a K:
    // the big I with the right half of that X against it. J and Z show as j and z; the rest are the message font's.
    mFr.loadFonts(loc / "UsFrench" / "LayoutData" / "Font.arc");
    mEs.loadFonts(loc / "UsSpanish" / "LayoutData" / "Font.arc");
    const Font* es96 = mEs.font("MenuFont96.brfnt");
    const Font* fr96 = mFr.font("MenuFont96.brfnt");
    const Font* es64 = mEs.font("MenuFont64.brfnt");
    if (es96 && es64) {
        const Font &big = *es96, &small = *es64;
        const Cell bi = cellOf(big, u'I'), si = cellOf(small, u'I'), sx = cellOf(small, u'X');
        const Extent ei = bi.im ? extentOf(big, bi) : Extent{}, esi = si.im ? extentOf(small, si) : Extent{}, ex = sx.im ? extentOf(small, sx) : Extent{};
        if (!ei.empty() && !esi.empty() && !ex.empty()) {
            const float s = static_cast<float>(ei.y1 - ei.y0) / static_cast<float>(esi.y1 - esi.y0);
            std::vector<std::pair<char16_t, Cell>> taken;
            for (char16_t ch : std::u16string(u"CXj06789"))
                if (const Cell c = cellOf(small, ch); c.im) taken.push_back({ch, c});
            // K: the X's right half from its middle, put against the I's right side (over its border)
            const float mid = 0.5f * static_cast<float>(ex.x0 + ex.x1), kAt = static_cast<float>(ei.x1) - 0.3f * static_cast<float>(ei.x1 - ei.x0);
            const int kW = static_cast<int>(std::ceil(kAt + (static_cast<float>(ex.x1) - mid) * s)) + 1;
            int w = kW;
            for (const auto& [ch, c] : taken) w = std::max(w, static_cast<int>(std::ceil(static_cast<float>(c.wd.glyph) * s)) + 1);
            const int n = static_cast<int>(taken.size()) + 1;
            mMore.lineFeed = big.lineFeed, mMore.height = big.height, mMore.width = big.width, mMore.ascent = big.ascent;
            mMore.cellW = w, mMore.cellH = big.cellH, mMore.baseline = big.baseline, mMore.sheetRow = n, mMore.sheetLine = 1;
            Image im;
            im.w = n * (w + 1), im.h = big.cellH;
            im.px.assign(static_cast<std::size_t>(im.w) * static_cast<std::size_t>(im.h), 0);
            mMore.sheets.push_back(std::move(im));
            // draws columns [col0, col1) of a glyph, `scale`d, into cell `slot` from column `dx` on (the brighter wins)
            auto put = [&](int slot, float dx, const Font& sf, const Cell& c, float scale, float col0, float col1) {
                Image& out = mMore.sheets[0];
                const int ox = slot * (w + 1), x1 = std::min(w, static_cast<int>(std::ceil(dx + (col1 - col0) * scale)));
                for (int y = 0; y < big.cellH; y++)
                    for (int x = std::max(0, static_cast<int>(std::floor(dx))); x < x1; x++) {
                        const float v = sample(sf, c, col0 + (static_cast<float>(x) + 0.5f - dx) / scale,
                                               static_cast<float>(sf.baseline) + (static_cast<float>(y) + 0.5f - static_cast<float>(big.baseline)) / scale);
                        const std::uint32_t q = static_cast<std::uint32_t>(std::lround(std::clamp(v, 0.0f, 255.0f)));
                        std::uint32_t& p = out.px[static_cast<std::size_t>(y) * static_cast<std::size_t>(out.w) + static_cast<std::size_t>(ox + x)];
                        if (q > (p & 0xFF)) p = q | q << 8 | q << 16 | q << 24;
                    }
            };
            int slot = 0;
            for (const auto& [ch, c] : taken) {
                put(slot, 0, small, c, s, 0, static_cast<float>(c.wd.glyph));
                mMore.widths.push_back({static_cast<int>(std::lround(static_cast<float>(c.wd.left) * s)), static_cast<int>(std::ceil(static_cast<float>(c.wd.glyph) * s)),
                                        static_cast<int>(std::lround(static_cast<float>(c.wd.chr) * s))});
                mMore.map[ch] = slot++;
            }
            put(slot, 0, big, bi, 1, 0, static_cast<float>(bi.wd.glyph));
            put(slot, kAt, small, sx, s, mid, static_cast<float>(ex.x1));
            mMore.widths.push_back({bi.wd.left, kW, bi.wd.left + kW + (bi.wd.chr - bi.wd.left - bi.wd.glyph)});
            mMore.map[u'K'] = slot;
        }
    }
    for (const Font* f : {es96, fr96, static_cast<const Font*>(mMore.sheets.empty() ? nullptr : &mMore)})
        if (f) mFallback.push_back(f);
    mLr = std::make_unique<lyt::Renderer>(canvas);
    return true;
}

const lyt::Font* PartyResult::fallback(char16_t ch) const {
    for (const Font* f : mFallback)
        if (f->glyph(ch) >= 0) return f;
    return nullptr;
}

void PartyResult::drawAt(const lyt::View& view, const std::string& text, bool won, float ms) {
    if (!mLr) return;
    lyt::Resources res = mRes.forArchive(mArc);
    res.fallback = [this](char16_t ch) { return fallback(ch); };
    const char* pane = won ? "Goal" : "Lose";
    if (text != mShown || won != mShownWon) {
        // the words at the pane's own size, all of it smaller to fit its width (the letter gap too: the Goal's
        // is tight, and kept as it is the letters of a long name would run into each other)
        std::u16string t = toU16(text);
        const Font* big = mRes.font("MenuFont96.brfnt");
        auto has = [&](char16_t c) { return (big && big->glyph(c) >= 0) || fallback(c); };
        for (char16_t& c : t)
            if (const char16_t o = c >= u'A' && c <= u'Z' ? c + 32 : c >= u'a' && c <= u'z' ? c - 32 : c; !has(c) && has(o)) c = o;
        for (const char* n : {won ? "TxtGoal" : "TxtLose", won ? "ShaGoal" : "ShaLose"})
            if (lyt::Pane* p = mInst.layout.find(n)) {
                const std::array<float, 3>& own = mAuthored.try_emplace(n, std::array<float, 3>{p->fontW, p->fontH, p->charSpace}).first->second;
                p->text = t, p->fontW = own[0], p->fontH = own[1], p->charSpace = own[2];
                const float w = mLr->textWidth(mInst.layout, res, *p, t);
                if (w > p->w * 0.96f) {
                    const float k = p->w * 0.96f / w;
                    p->fontW *= k, p->fontH *= k, p->charSpace *= k;
                }
            }
        mShown = text, mShownWon = won;
    }
    // the race's own: Goal (a pop, then at rest) or Lose, by frames
    mInst.play(pane, ms * 60.0f / 1000.0f);
    if (lyt::Pane* p = mInst.layout.find(pane)) {
        p->setVisible(true);
        mLr->draw(mInst.layout, res, view, p);
    }
    mLr->endFrame();
}

void PartyResult::render(Machine& machine, const SDL_FRect& r) {
    gDrawn = mLr != nullptr;
    if (!mLr) return;
    const Machine::CoopPartyView v = machine.coopPartyView();
    if (v.phase != 5 || v.result.empty()) {  // a round's end only
        mRound = 0;
        return;
    }
    const std::uint64_t now = static_cast<std::uint64_t>(std::chrono::steady_clock::now().time_since_epoch() / std::chrono::milliseconds(1));
    if (v.round != mRound) mRound = v.round, mMs = 0, mLastMs = now;
    // (by the frames drawn, 50 ms at most each: a stall as the end comes doesn't swallow the pop)
    mMs += static_cast<float>(std::min<std::uint64_t>(now - mLastMs, 50)), mLastMs = now;
    drawAt({r.x + r.w * 0.5f, r.y + r.h * 0.5f, r.h / 456.0f}, v.result, v.won, mMs);
}

}  // namespace g2c
