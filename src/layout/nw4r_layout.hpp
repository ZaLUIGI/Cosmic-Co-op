#pragma once

// A small NW4R layout ("lyt") runtime for the launcher: it reads the game's own 2D layouts
// (BRLYT panes and materials, BRLAN animations, BRFNT fonts, TPL textures) from the user's disc
// and draws them through a Canvas2D (the window's GPU canvas), so the launcher's menus use the game's own buttons, windows,
// fonts and animations. Nothing here contains game data.
//
// Materials are evaluated on the CPU: for each quad, the texture coordinates, texture matrix,
// wrap modes and TEV stages up to the final "x rasterized colour" stage are baked into an RGBA
// texture (cached), and the vertex colours, pane alpha, TEV scale and blend mode are applied when
// the quad is drawn.

#include "../canvas2d.hpp"
#include "../disc_archive.hpp"

#include <SDL3/SDL.h>

#include <array>
#include <cstdint>
#include <filesystem>
#include <functional>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

namespace g2c::lyt {

struct Color {
    float r = 1, g = 1, b = 1, a = 1;  // 0..1 (TEV registers may go beyond)
};

struct Image {
    int w = 0, h = 0;
    std::vector<std::uint32_t> px;  // RGBA8, byte 0 = R
};
bool decodeTpl(const std::uint8_t* data, std::size_t size, Image& out);

struct TexMap {
    int tex = -1;  // index into Layout::texNames
    int wrapS = 0, wrapT = 0;  // 0 clamp, 1 repeat, 2 mirror
};
struct TexSrt {
    float tx = 0, ty = 0, rot = 0, sx = 1, sy = 1;
};
struct TexGen {
    int type = 1, src = 4, mtx = 60;
};
struct TevStage {
    int texCoord = 0xFF, colChan = 0xFF, texMap = 0xFF;
    int rasSwap = 0, texSwap = 0;
    int c[4] = {15, 15, 15, 15}, cOp = 0, cBias = 0, cScale = 0, cClamp = 1, cOut = 0, kSel = 0x0C;
    int a[4] = {7, 7, 7, 7}, aOp = 0, aBias = 0, aScale = 0, aClamp = 1, aOut = 0, kaSel = 0x1C;
};

struct Material {
    std::string name;
    Color tev[3];  // C0 ("black"), C1 ("white"), C2
    Color konst[4];
    std::vector<TexMap> maps;
    std::vector<TexSrt> srts;
    std::vector<TexGen> gens;
    Color matColor;
    int colorSrc = 1, alphaSrc = 1;  // 1 vertex colour, 0 material colour
    std::uint8_t swap[4][4] = {{0, 1, 2, 3}, {0, 1, 2, 3}, {0, 1, 2, 3}, {0, 1, 2, 3}};
    std::vector<TevStage> stages;
    int blendType = 1, blendSrc = 4, blendDst = 5;
};

enum class PaneKind { Null, Picture, Text, Window, Bounding };

struct WindowFrame {
    int mat = -1;
    int flip = 0;  // 0 none, 1 flip H, 2 flip V, 3 rot 90, 4 rot 180, 5 rot 270
};

struct Pane {
    PaneKind kind = PaneKind::Null;
    std::string name;
    std::uint8_t flags = 1;  // bit 0 visible, bit 1 children inherit alpha
    std::uint8_t origin = 4;
    float alpha = 1;
    float tx = 0, ty = 0, rz = 0, sx = 1, sy = 1, w = 0, h = 0;
    Pane* parent = nullptr;
    std::vector<Pane*> children;
    // picture / window content
    std::array<Color, 4> vtx;  // TL, TR, BL, BR
    int mat = -1;
    std::vector<std::array<float, 8>> uvs;  // per set: TL, TR, BL, BR (u, v)
    // text
    std::u16string text;
    int font = -1, textPos = 4, textAlign = 0;
    Color textTop, textBottom;
    float fontW = 0, fontH = 0, charSpace = 0, lineSpace = 0;
    // window
    float inflL = 0, inflR = 0, inflT = 0, inflB = 0;
    std::vector<WindowFrame> frames;

    bool visible() const { return flags & 1; }
    void setVisible(bool v) { flags = static_cast<std::uint8_t>(v ? (flags | 1) : (flags & ~1)); }
};

struct Layout {
    Layout() = default;
    Layout(const Layout&) = delete;
    Layout& operator=(const Layout&) = delete;
    Layout(Layout&&) noexcept = default;
    Layout& operator=(Layout&&) noexcept = default;

    float width = 608, height = 456;
    std::vector<std::string> texNames, fontNames;
    std::vector<Material> materials;
    std::vector<std::unique_ptr<Pane>> panes;
    Pane* root = nullptr;

    bool load(const std::uint8_t* data, std::size_t size);
    Pane* find(const std::string& name) const;
    Material* material(const std::string& name);
    // Adds a copy of pane `src` (without its children) named `name`, drawn right after it under the
    // same parent, and returns it (nullptr if `src` is missing). The copy shares the material, so
    // material animations reach it; pane animations target names and don't.
    Pane* clonePane(const std::string& src, const std::string& name);
};

struct AnimTarget {
    int id = 0, target = 0, curve = 2;
    std::vector<std::array<float, 3>> keys;  // frame, value, slope
};
struct AnimInfo {
    std::uint32_t kind = 0;  // 'RLPA', 'RLVC', 'RLMC', 'RLTS', 'RLTP', 'RLVI'
    std::vector<AnimTarget> targets;
};
struct AnimContent {
    std::string name;
    int type = 0;  // 0 pane, 1 material
    std::vector<AnimInfo> infos;
};
struct Animation {
    int frames = 0;
    bool loop = false;
    std::vector<std::string> texNames;
    std::vector<AnimContent> contents;
    bool load(const std::uint8_t* data, std::size_t size);
    // Applies the animation at `frame` to the matching panes and materials of `layout`.
    void apply(Layout& layout, float frame) const;
};

struct Font {
    int lineFeed = 0, height = 0, width = 0, ascent = 0;
    int cellW = 0, cellH = 0, baseline = 0, sheetRow = 1, sheetLine = 1;
    int defLeft = 0, defGlyph = 0, defChar = 0, alt = 0;
    std::vector<Image> sheets;
    struct Width {
        int left = 0, glyph = 0, chr = 0;
    };
    std::vector<Width> widths;  // by glyph index
    std::unordered_map<std::uint32_t, int> map;  // code -> glyph index
    bool load(const std::uint8_t* data, std::size_t size);
    int glyph(std::uint32_t code) const;  // -1 if absent
    Width widthOf(int glyph) const;
};

// Textures and fonts for a layout: from its archive's timg/ folder and the localized Font.arc.
struct Resources {
    std::function<const Image*(const std::string&)> texture;
    std::function<const Font*(const std::string&)> font;
    // a font for a character the pane's font lacks, tried before MessageFont26 (none: straight to it)
    std::function<const Font*(char16_t)> fallback;
};

// Screen placement: layout point (x, y) (origin at the centre, y up) -> pixel (cx + x*scale, cy - y*scale).
struct View {
    float cx = 0, cy = 0, scale = 1;
};

class Renderer {
public:
    explicit Renderer(Canvas2D* c) : mC(c) {}
    ~Renderer();
    // Draws `pane` (default: the root) and its subtree. `offX/offY` (layout units) move it.
    void draw(const Layout& layout, const Resources& res, const View& view, const Pane* pane = nullptr, float offX = 0, float offY = 0,
              float alpha = 1);
    // Draws `pane` and its subtree as if its parent's transform were translate(x, y) * scale(s).
    void drawAt(const Layout& layout, const Resources& res, const View& view, const Pane& pane, float x, float y, float s, float alpha = 1);
    // Text extent (layout units) of a text pane's string at its font size.
    float textWidth(const Layout& layout, const Resources& res, const Pane& pane, const std::u16string& s) const;
    // Drops baked textures not used for a while; call once per frame.
    void endFrame();
    // A plain vertical capsule (a scroll bar's track or thumb): centre x, from yTop down to yBottom
    // (layout units, y up), `radius` wide on each side, in colour `c`.
    void fillCapsule(const View& view, float x, float yTop, float yBottom, float radius, Color c, float alpha = 1);

private:
    struct Affine {
        float a = 1, b = 0, c = 0, d = 1, tx = 0, ty = 0;  // x' = a x + c y + tx, y' = b x + d y + ty
    };
    struct Baked {
        Canvas2D::Texture* tex = nullptr;
        std::uint64_t lastUse = 0;
    };
    void drawPane(const Layout& l, const Resources& res, const View& v, const Pane& p, const Affine& parent, float parentAlpha, bool inherit);
    void drawQuad(const Layout& l, const Resources& res, const View& v, const Affine& m, int matIdx, float x0, float y0, float w, float h,
                  const std::array<float, 8>& uv, const std::array<Color, 4>& vtx, float alpha);
    void drawText(const Layout& l, const Resources& res, const View& v, const Affine& m, const Pane& p, float alpha);
    void drawWindow(const Layout& l, const Resources& res, const View& v, const Affine& m, const Pane& p, float x0, float y0, float alpha);
    Canvas2D::Texture* bake(const Layout& l, const Resources& res, const Material& mat, float w, float h, const std::array<float, 8>& uv, int texels,
                      float& colorScale, bool& rasMultiply);
    Canvas2D::Texture* glyphSheet(const Font& f, int sheet, const Material* mat);

    Canvas2D* mC;
    Canvas2D::Texture* mWhite = nullptr;  // 1x1 white, for fillCapsule
    std::unordered_map<std::string, Baked> mCache;
    std::uint64_t mFrame = 0;
};

// Decoded textures and fonts, shared by layout instances.
class ResourceCache {
public:
    // Fonts come from the localized Font.arc (LocalizeData/<language>/LayoutData/Font.arc).
    bool loadFonts(const std::filesystem::path& fontArc);
    std::shared_ptr<DiscArchive> archive(const std::filesystem::path& p);  // loaded once
    Resources forArchive(const std::shared_ptr<DiscArchive>& arc);
    const Font* font(const std::string& name);

private:
    std::shared_ptr<DiscArchive> mFontArc;
    std::unordered_map<std::string, std::unique_ptr<Font>> mFonts;
    std::unordered_map<std::string, std::unique_ptr<Image>> mImages;
    std::unordered_map<std::string, std::shared_ptr<DiscArchive>> mArchives;
};

// A layout loaded from a LayoutData archive with its animations, for one on-screen instance.
struct LayoutInstance {
    std::shared_ptr<DiscArchive> archive;
    Layout layout;
    std::unordered_map<std::string, Animation> anims;  // by name without extension
    // Loads the layout and its animations; panes for other languages (…JpJa, …KrKo, …) are hidden.
    bool load(std::shared_ptr<DiscArchive> arc, const std::string& brlytName);
    // Advances `name` to `frame` (clamped, or wrapped when the animation loops). False if absent.
    bool play(const std::string& name, float frame);
    // Sets a text pane's string, shrinking its font to fit the pane width.
    // `grow` scales the authored font size first.
    void setText(Renderer& r, const Resources& res, const std::string& pane, const std::u16string& text, float grow = 1);
    const Animation* anim(const std::string& name) const;

private:
    std::unordered_map<std::string, std::pair<float, float>> mFontSize;
};

}  // namespace g2c::lyt
