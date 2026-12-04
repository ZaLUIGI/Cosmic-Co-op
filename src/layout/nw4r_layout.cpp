#include "nw4r_layout.hpp"

#include "gx/texture.hpp"

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <cstring>

namespace g2c::lyt {

namespace {

struct Reader {
    const std::uint8_t* p;
    std::size_t n;
    bool ok(std::size_t o, std::size_t len) const { return o <= n && len <= n - o; }
    std::uint8_t u8(std::size_t o) const { return ok(o, 1) ? p[o] : 0; }
    std::uint16_t u16(std::size_t o) const { return ok(o, 2) ? rdBe16(p + o) : 0; }
    std::uint32_t u32(std::size_t o) const { return ok(o, 4) ? rdBe32(p + o) : 0; }
    std::int16_t s16(std::size_t o) const { return static_cast<std::int16_t>(u16(o)); }
    float f32(std::size_t o) const {
        const std::uint32_t v = u32(o);
        float f;
        std::memcpy(&f, &v, 4);
        return f;
    }
    std::string str(std::size_t o, std::size_t maxLen) const {
        if (o >= n) return {};
        const char* s = reinterpret_cast<const char*>(p + o);
        return std::string(s, strnlen(s, std::min(maxLen, n - o)));
    }
    Color rgba8(std::size_t o) const { return {u8(o) / 255.0f, u8(o + 1) / 255.0f, u8(o + 2) / 255.0f, u8(o + 3) / 255.0f}; }
};

constexpr std::uint32_t fourcc(const char* s) {
    return (std::uint32_t(std::uint8_t(s[0])) << 24) | (std::uint32_t(std::uint8_t(s[1])) << 16) | (std::uint32_t(std::uint8_t(s[2])) << 8) |
           std::uint8_t(s[3]);
}

float curveValue(const AnimTarget& t, float frame) {
    const auto& k = t.keys;
    if (k.empty()) return 0;
    if (frame <= k.front()[0] || k.size() == 1) return k.front()[1];
    if (frame >= k.back()[0]) return k.back()[1];
    std::size_t i = 0;
    while (i + 1 < k.size() && k[i + 1][0] <= frame) i++;
    const auto& k0 = k[i];
    const auto& k1 = k[i + 1];
    if (t.curve == 1) return k0[1];  // step
    const float span = k1[0] - k0[0];
    if (span <= 0) return k1[1];
    // nw4r hermite (slopes per frame)
    const float t1 = frame - k0[0], t2 = 1.0f / span;
    const float t1t1t2 = t1 * t1 * t2, t1t1t2t2 = t1t1t2 * t2, t1t1t1t2t2 = t1 * t1t1t2t2, t1t1t1t2t2t2 = t1t1t1t2t2 * t2;
    const float v0 = k0[1], v1 = k1[1], s0 = k0[2], s1 = k1[2];
    return v0 - 3 * v0 * t1t1t2t2 + 2 * v0 * t1t1t1t2t2t2 + 3 * v1 * t1t1t2t2 - 2 * v1 * t1t1t1t2t2t2 + s0 * t1 - 2 * s0 * t1t1t2 + s0 * t1t1t1t2t2 -
           s1 * t1t1t2 + s1 * t1t1t1t2t2;
}

float* colorComp(Color& c, int i) {
    switch (i & 3) {
    case 0: return &c.r;
    case 1: return &c.g;
    case 2: return &c.b;
    default: return &c.a;
    }
}

}  // namespace

// ---------------------------------------------------------------- TPL
bool decodeTpl(const std::uint8_t* data, std::size_t size, Image& out) {
    const Reader r{data, size};
    if (r.u32(0) != 0x0020AF30 || r.u32(4) == 0) return false;
    const std::size_t table = r.u32(8);
    const std::size_t img = r.u32(table), pal = r.u32(table + 4);
    const int h = r.u16(img), w = r.u16(img + 2);
    const std::uint32_t fmt = r.u32(img + 4);
    const std::size_t off = r.u32(img + 8);
    if (!w || !h || off >= size) return false;
    const std::uint8_t* tlut = nullptr;
    std::uint32_t tlutFmt = 0;
    if (pal && (fmt == C4 || fmt == C8 || fmt == C14X2)) {
        tlutFmt = r.u32(pal + 4);
        const std::size_t po = r.u32(pal + 8);
        if (po < size) tlut = data + po;
    }
    std::vector<std::uint32_t> px;
    decodeTextureBytes(data + off, size - off, static_cast<u32>(w), static_cast<u32>(h), fmt, tlut, tlutFmt, px);
    out.w = w, out.h = h, out.px = std::move(px);
    return true;
}

// ---------------------------------------------------------------- BRLYT
bool Layout::load(const std::uint8_t* data, std::size_t size) {
    const Reader r{data, size};
    if (size < 16 || std::memcmp(data, "RLYT", 4) != 0) return false;
    std::size_t off = r.u16(12);
    const int nsec = r.u16(14);
    std::vector<Pane*> parents{nullptr};
    Pane* last = nullptr;
    auto readUvs = [](const Reader& d, std::size_t o, int count, std::vector<std::array<float, 8>>& uvs) {
        for (int i = 0; i < count; i++) {
            std::array<float, 8> uv{};
            for (int k = 0; k < 8; k++) uv[k] = d.f32(o + i * 32 + k * 4);
            uvs.push_back(uv);
        }
    };
    auto readVtx = [](const Reader& d, std::size_t o, std::array<Color, 4>& v) {
        for (int i = 0; i < 4; i++) v[i] = d.rgba8(o + i * 4);
    };
    for (int s = 0; s < nsec && r.ok(off, 8); s++) {
        const std::uint32_t magic = r.u32(off), sz = r.u32(off + 4);
        if (sz < 8 || !r.ok(off, sz)) break;
        const Reader d{data + off, sz};
        if (magic == fourcc("lyt1")) {
            width = d.f32(12), height = d.f32(16);
        } else if (magic == fourcc("txl1") || magic == fourcc("fnl1")) {
            auto& names = magic == fourcc("txl1") ? texNames : fontNames;
            const int n = d.u16(8);
            for (int i = 0; i < n; i++) names.push_back(d.str(12 + d.u32(12 + i * 8), 256));
        } else if (magic == fourcc("mat1")) {
            const int n = d.u16(8);
            for (int i = 0; i < n; i++) {
                const std::size_t mo = d.u32(12 + i * 4);
                Material m;
                m.name = d.str(mo, 20);
                for (int k = 0; k < 3; k++)
                    m.tev[k] = {d.s16(mo + 0x14 + k * 8) / 255.0f, d.s16(mo + 0x16 + k * 8) / 255.0f, d.s16(mo + 0x18 + k * 8) / 255.0f,
                                d.s16(mo + 0x1A + k * 8) / 255.0f};
                for (int k = 0; k < 4; k++) m.konst[k] = d.rgba8(mo + 0x2C + k * 4);
                const std::uint32_t fl = d.u32(mo + 0x3C);
                std::size_t p = mo + 0x40;
                for (std::uint32_t k = 0; k < (fl & 15); k++, p += 4) m.maps.push_back({d.u16(p), d.u8(p + 2), d.u8(p + 3)});
                for (std::uint32_t k = 0; k < ((fl >> 4) & 15); k++, p += 20)
                    m.srts.push_back({d.f32(p), d.f32(p + 4), d.f32(p + 8), d.f32(p + 12), d.f32(p + 16)});
                for (std::uint32_t k = 0; k < ((fl >> 8) & 15); k++, p += 4) m.gens.push_back({d.u8(p), d.u8(p + 1), d.u8(p + 2)});
                if ((fl >> 25) & 1) m.colorSrc = d.u8(p), m.alphaSrc = d.u8(p + 1), p += 4;
                if ((fl >> 27) & 1) m.matColor = d.rgba8(p), p += 4;
                if ((fl >> 12) & 1) {
                    for (int k = 0; k < 4; k++) {
                        const std::uint8_t v = d.u8(p + k);
                        for (int c = 0; c < 4; c++) m.swap[k][c] = (v >> (c * 2)) & 3;
                    }
                    p += 4;
                }
                p += 20 * ((fl >> 13) & 3);
                p += 4 * ((fl >> 15) & 7);
                for (std::uint32_t k = 0; k < ((fl >> 18) & 31); k++, p += 16) {
                    TevStage t;
                    t.texCoord = d.u8(p), t.colChan = d.u8(p + 1), t.texMap = d.u8(p + 2);
                    t.rasSwap = d.u8(p + 3) & 3, t.texSwap = (d.u8(p + 3) >> 2) & 3;
                    const std::uint8_t cab = d.u8(p + 4), ccd = d.u8(p + 5), cop = d.u8(p + 6), ccl = d.u8(p + 7);
                    t.c[0] = cab & 15, t.c[1] = cab >> 4, t.c[2] = ccd & 15, t.c[3] = ccd >> 4;
                    t.cOp = cop & 15, t.cBias = (cop >> 4) & 3, t.cScale = (cop >> 6) & 3;
                    t.cClamp = ccl & 1, t.cOut = (ccl >> 1) & 3, t.kSel = ccl >> 3;
                    const std::uint8_t aab = d.u8(p + 8), acd = d.u8(p + 9), aop = d.u8(p + 10), acl = d.u8(p + 11);
                    t.a[0] = aab & 15, t.a[1] = aab >> 4, t.a[2] = acd & 15, t.a[3] = acd >> 4;
                    t.aOp = aop & 15, t.aBias = (aop >> 4) & 3, t.aScale = (aop >> 6) & 3;
                    t.aClamp = acl & 1, t.aOut = (acl >> 1) & 3, t.kaSel = acl >> 3;
                    m.stages.push_back(t);
                }
                if ((fl >> 23) & 1) p += 4;
                if ((fl >> 24) & 1) m.blendType = d.u8(p), m.blendSrc = d.u8(p + 1), m.blendDst = d.u8(p + 2), p += 4;
                materials.push_back(std::move(m));
            }
        } else if (magic == fourcc("pan1") || magic == fourcc("pic1") || magic == fourcc("txt1") || magic == fourcc("wnd1") ||
                   magic == fourcc("bnd1")) {
            auto pane = std::make_unique<Pane>();
            Pane& p = *pane;
            p.kind = magic == fourcc("pic1")   ? PaneKind::Picture
                     : magic == fourcc("txt1") ? PaneKind::Text
                     : magic == fourcc("wnd1") ? PaneKind::Window
                     : magic == fourcc("bnd1") ? PaneKind::Bounding
                                               : PaneKind::Null;
            p.flags = d.u8(8), p.origin = d.u8(9), p.alpha = d.u8(10) / 255.0f;
            p.name = d.str(0x0C, 16);
            p.tx = d.f32(0x24), p.ty = d.f32(0x28), p.rz = d.f32(0x38);
            p.sx = d.f32(0x3C), p.sy = d.f32(0x40), p.w = d.f32(0x44), p.h = d.f32(0x48);
            if (p.kind == PaneKind::Picture) {
                readVtx(d, 0x4C, p.vtx);
                p.mat = d.u16(0x5C);
                readUvs(d, 0x60, d.u8(0x5E), p.uvs);
            } else if (p.kind == PaneKind::Text) {
                p.mat = d.u16(0x50), p.font = d.u16(0x52), p.textPos = d.u8(0x54), p.textAlign = d.u8(0x55);
                const std::size_t so = d.u32(0x58);
                const int len = d.u16(0x4E) / 2;
                for (int i = 0; i < len; i++) {
                    const char16_t c = static_cast<char16_t>(d.u16(so + i * 2));
                    if (!c) break;
                    p.text.push_back(c);
                }
                p.textTop = d.rgba8(0x5C), p.textBottom = d.rgba8(0x60);
                p.fontW = d.f32(0x64), p.fontH = d.f32(0x68), p.charSpace = d.f32(0x6C), p.lineSpace = d.f32(0x70);
            } else if (p.kind == PaneKind::Window) {
                p.inflL = d.f32(0x4C), p.inflR = d.f32(0x50), p.inflT = d.f32(0x54), p.inflB = d.f32(0x58);
                const int nf = d.u8(0x5C);
                const std::size_t co = d.u32(0x60), fo = d.u32(0x64);
                readVtx(d, co, p.vtx);
                p.mat = d.u16(co + 16);
                readUvs(d, co + 20, d.u8(co + 18), p.uvs);
                for (int i = 0; i < nf; i++) {
                    const std::size_t f = d.u32(fo + i * 4);
                    p.frames.push_back({d.u16(f), d.u8(f + 2)});
                }
            }
            p.parent = parents.back();
            if (p.parent) p.parent->children.push_back(&p);
            else if (!root) root = &p;
            last = &p;
            panes.push_back(std::move(pane));
        } else if (magic == fourcc("pas1")) {
            parents.push_back(last);
        } else if (magic == fourcc("pae1")) {
            if (parents.size() > 1) parents.pop_back();
        }
        off += sz;
    }
    return root != nullptr;
}

Pane* Layout::find(const std::string& name) const {
    for (const auto& p : panes)
        if (p->name == name) return p.get();
    return nullptr;
}

Pane* Layout::clonePane(const std::string& src, const std::string& name) {
    Pane* s = find(src);
    if (!s || !s->parent) return nullptr;
    auto copy = std::make_unique<Pane>(*s);
    copy->name = name;
    copy->children.clear();
    Pane* p = copy.get();
    auto& siblings = s->parent->children;
    siblings.insert(std::find(siblings.begin(), siblings.end(), s) + 1, p);
    panes.push_back(std::move(copy));
    return p;
}

Material* Layout::material(const std::string& name) {
    for (auto& m : materials)
        if (m.name == name) return &m;
    return nullptr;
}

// ---------------------------------------------------------------- BRLAN
bool Animation::load(const std::uint8_t* data, std::size_t size) {
    const Reader r{data, size};
    if (size < 16 || std::memcmp(data, "RLAN", 4) != 0) return false;
    std::size_t off = r.u16(12);
    const int nsec = r.u16(14);
    for (int s = 0; s < nsec && r.ok(off, 8); s++) {
        const std::uint32_t magic = r.u32(off), sz = r.u32(off + 4);
        if (sz < 8 || !r.ok(off, sz)) break;
        if (magic == fourcc("pai1")) {
            const Reader d{data + off, sz};
            frames = d.u16(8), loop = d.u8(10) != 0;
            const int ntex = d.u16(12), ncont = d.u16(14);
            const std::size_t contTable = d.u32(16);
            for (int i = 0; i < ntex; i++) texNames.push_back(d.str(20 + d.u32(20 + i * 4), 256));
            for (int i = 0; i < ncont; i++) {
                const std::size_t co = d.u32(contTable + i * 4);
                AnimContent c;
                c.name = d.str(co, 20);
                const int ninfo = d.u8(co + 20);
                c.type = d.u8(co + 21);
                for (int k = 0; k < ninfo; k++) {
                    const std::size_t io = co + d.u32(co + 24 + k * 4);
                    AnimInfo info;
                    info.kind = d.u32(io);
                    const int nt = d.u8(io + 4);
                    for (int t = 0; t < nt; t++) {
                        const std::size_t to = io + d.u32(io + 8 + t * 4);
                        AnimTarget at;
                        at.id = d.u8(to), at.target = d.u8(to + 1), at.curve = d.u8(to + 2);
                        const int nk = d.u16(to + 4);
                        const std::size_t ko = to + d.u32(to + 8);
                        for (int j = 0; j < nk; j++) {
                            if (at.curve == 1) at.keys.push_back({d.f32(ko + j * 8), static_cast<float>(d.u16(ko + j * 8 + 4)), 0.0f});
                            else at.keys.push_back({d.f32(ko + j * 12), d.f32(ko + j * 12 + 4), d.f32(ko + j * 12 + 8)});
                        }
                        info.targets.push_back(std::move(at));
                    }
                    c.infos.push_back(std::move(info));
                }
                contents.push_back(std::move(c));
            }
        }
        off += sz;
    }
    return !contents.empty();
}

void Animation::apply(Layout& layout, float frame) const {
    for (const AnimContent& c : contents) {
        if (c.type == 0) {
            Pane* p = layout.find(c.name);
            if (!p) continue;
            for (const AnimInfo& info : c.infos) {
                for (const AnimTarget& t : info.targets) {
                    const float v = curveValue(t, frame);
                    if (info.kind == fourcc("RLPA")) {
                        switch (t.target) {
                        case 0: p->tx = v; break;
                        case 1: p->ty = v; break;
                        case 5: p->rz = v; break;
                        case 6: p->sx = v; break;
                        case 7: p->sy = v; break;
                        case 8: p->w = v; break;
                        case 9: p->h = v; break;
                        default: break;
                        }
                    } else if (info.kind == fourcc("RLVC")) {
                        if (t.target == 16) {
                            p->alpha = std::clamp(v / 255.0f, 0.0f, 1.0f);
                        } else if (t.target < 16) {
                            const int corner = t.target / 4;
                            const float val = std::clamp(v / 255.0f, 0.0f, 1.0f);
                            if (p->kind == PaneKind::Text) {
                                *colorComp(corner < 2 ? p->textTop : p->textBottom, t.target) = val;
                            } else {
                                *colorComp(p->vtx[corner], t.target) = val;
                            }
                        }
                    } else if (info.kind == fourcc("RLVI")) {
                        p->setVisible(v != 0);
                    }
                }
            }
        } else {
            Material* m = layout.material(c.name);
            if (!m) continue;
            for (const AnimInfo& info : c.infos) {
                for (const AnimTarget& t : info.targets) {
                    const float v = curveValue(t, frame);
                    if (info.kind == fourcc("RLMC")) {
                        Color* col = t.target < 4 ? &m->matColor : t.target < 16 ? &m->tev[(t.target - 4) / 4] : t.target < 32 ? &m->konst[(t.target - 16) / 4] : nullptr;
                        if (col) *colorComp(*col, t.target) = v / 255.0f;
                    } else if (info.kind == fourcc("RLTS")) {
                        if (t.id >= static_cast<int>(m->srts.size())) continue;
                        TexSrt& s = m->srts[t.id];
                        switch (t.target) {
                        case 0: s.tx = v; break;
                        case 1: s.ty = v; break;
                        case 2: s.rot = v; break;
                        case 3: s.sx = v; break;
                        case 4: s.sy = v; break;
                        default: break;
                        }
                    } else if (info.kind == fourcc("RLTP")) {
                        const int idx = static_cast<int>(v);
                        if (t.id >= static_cast<int>(m->maps.size()) || idx < 0 || idx >= static_cast<int>(texNames.size())) continue;
                        const std::string& name = texNames[idx];
                        auto it = std::find(layout.texNames.begin(), layout.texNames.end(), name);
                        if (it == layout.texNames.end()) it = layout.texNames.insert(layout.texNames.end(), name);
                        m->maps[t.id].tex = static_cast<int>(it - layout.texNames.begin());
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- BRFNT
bool Font::load(const std::uint8_t* data, std::size_t size) {
    const Reader r{data, size};
    if (size < 16 || std::memcmp(data, "RFNT", 4) != 0) return false;
    std::size_t off = r.u16(12);
    const int nsec = r.u16(14);
    std::size_t widthAt = 0, mapAt = 0;
    for (int s = 0; s < nsec && r.ok(off, 8); s++) {
        const std::uint32_t magic = r.u32(off), sz = r.u32(off + 4);
        if (sz < 8 || !r.ok(off, sz)) break;
        if (magic == fourcc("FINF")) {
            lineFeed = static_cast<std::int8_t>(r.u8(off + 9));
            alt = r.u16(off + 10);
            defLeft = static_cast<std::int8_t>(r.u8(off + 12)), defGlyph = r.u8(off + 13), defChar = static_cast<std::int8_t>(r.u8(off + 14));
            widthAt = r.u32(off + 20), mapAt = r.u32(off + 24);
            height = r.u8(off + 28), width = r.u8(off + 29), ascent = r.u8(off + 30);
        } else if (magic == fourcc("TGLP")) {
            cellW = r.u8(off + 8), cellH = r.u8(off + 9), baseline = static_cast<std::int8_t>(r.u8(off + 10));
            const std::uint32_t sheetSize = r.u32(off + 12);
            const int n = r.u16(off + 16), fmt = r.u16(off + 18);
            sheetRow = std::max<int>(1, r.u16(off + 20)), sheetLine = std::max<int>(1, r.u16(off + 22));
            const int sw = r.u16(off + 24), sh = r.u16(off + 26);
            const std::size_t img = r.u32(off + 28);
            if (fmt & 0x8000) return false;  // compressed sheets: not used by the menu fonts
            for (int i = 0; i < n; i++) {
                if (!r.ok(img + i * sheetSize, sheetSize)) break;
                Image im;
                im.w = sw, im.h = sh;
                decodeTextureBytes(data + img + i * sheetSize, sheetSize, static_cast<u32>(sw), static_cast<u32>(sh), static_cast<u32>(fmt), nullptr, 0, im.px);
                sheets.push_back(std::move(im));
            }
        }
        off += sz;
    }
    for (int guard = 0; widthAt && r.ok(widthAt, 8) && guard < 256; guard++) {
        const int b = r.u16(widthAt), e = r.u16(widthAt + 2);
        if (static_cast<int>(widths.size()) <= e) widths.resize(static_cast<std::size_t>(e) + 1);
        for (int i = b; i <= e; i++) {
            const std::size_t w = widthAt + 8 + (i - b) * 3;
            widths[i] = {static_cast<std::int8_t>(r.u8(w)), r.u8(w + 1), static_cast<std::int8_t>(r.u8(w + 2))};
        }
        widthAt = r.u32(widthAt + 4);
    }
    for (int guard = 0; mapAt && r.ok(mapAt, 12) && guard < 256; guard++) {
        const std::uint32_t b = r.u16(mapAt), e = r.u16(mapAt + 2);
        const int method = r.u16(mapAt + 4);
        const std::size_t info = mapAt + 12;
        if (method == 0) {
            const int base = r.u16(info);
            for (std::uint32_t c = b; c <= e; c++) map[c] = static_cast<int>(c - b) + base;
        } else if (method == 1) {
            for (std::uint32_t c = b; c <= e; c++) {
                const int idx = r.u16(info + (c - b) * 2);
                if (idx != 0xFFFF) map[c] = idx;
            }
        } else {
            const int n = r.u16(info);
            for (int i = 0; i < n; i++) map[r.u16(info + 2 + i * 4)] = r.u16(info + 4 + i * 4);
        }
        mapAt = r.u32(mapAt + 8);
    }
    return !sheets.empty() && !map.empty();
}

int Font::glyph(std::uint32_t code) const {
    auto it = map.find(code);
    return it == map.end() ? -1 : it->second;
}

Font::Width Font::widthOf(int g) const {
    if (g >= 0 && g < static_cast<int>(widths.size())) return widths[g];
    return {defLeft, defGlyph, defChar};
}

// ---------------------------------------------------------------- renderer
namespace {

struct Rgba {
    float r, g, b, a;
};

Rgba sample(const Image* im, float u, float v, int wrapS, int wrapT) {
    if (!im || im->w <= 0 || im->h <= 0) return {1, 1, 1, 1};
    auto wrap = [](int i, int n, int mode) {
        if (mode == 1) return ((i % n) + n) % n;
        if (mode == 2) {
            const int p = ((i % (2 * n)) + 2 * n) % (2 * n);
            return p < n ? p : 2 * n - 1 - p;
        }
        return std::clamp(i, 0, n - 1);
    };
    const float x = u * im->w - 0.5f, y = v * im->h - 0.5f;
    const int x0 = static_cast<int>(std::floor(x)), y0 = static_cast<int>(std::floor(y));
    const float fx = x - x0, fy = y - y0;
    Rgba out{0, 0, 0, 0};
    for (int j = 0; j < 2; j++)
        for (int i = 0; i < 2; i++) {
            const std::uint32_t p = im->px[static_cast<std::size_t>(wrap(y0 + j, im->h, wrapT)) * im->w + wrap(x0 + i, im->w, wrapS)];
            const float wgt = (i ? fx : 1 - fx) * (j ? fy : 1 - fy);
            out.r += (p & 0xFF) / 255.0f * wgt, out.g += ((p >> 8) & 0xFF) / 255.0f * wgt;
            out.b += ((p >> 16) & 0xFF) / 255.0f * wgt, out.a += (p >> 24) / 255.0f * wgt;
        }
    return out;
}

float konstC(const Material& m, int sel, int ch) {
    if (sel <= 7) return (8 - sel) / 8.0f;  // 1, 7/8, ... 1/8
    if (sel >= 0x0C && sel <= 0x0F) {
        const Color& k = m.konst[sel - 0x0C];
        return ch == 0 ? k.r : ch == 1 ? k.g : k.b;
    }
    if (sel >= 0x10) {
        const Color& k = m.konst[(sel - 0x10) & 3];
        const int comp = (sel - 0x10) >> 2;
        return comp == 0 ? k.r : comp == 1 ? k.g : comp == 2 ? k.b : k.a;
    }
    return 1;
}

bool isFinalRasMultiply(const TevStage& t) {
    return t.c[0] == 15 && t.c[1] == 0 && t.c[2] == 10 && t.c[3] == 15 && t.cOp == 0 && t.cBias == 0 && t.a[0] == 7 && t.a[1] == 0 && t.a[2] == 5 &&
           t.a[3] == 7 && t.aOp == 0 && t.aBias == 0 && t.aScale == 0 && t.cOut == 0 && t.aOut == 0;
}

float tevScale(int s) { return s == 1 ? 2.0f : s == 2 ? 4.0f : s == 3 ? 0.5f : 1.0f; }

Canvas2D::Blend blendOf(const Material& m) {
    if (m.blendType == 0) return Canvas2D::Blend::Alpha;  // the menu layouts draw alpha even with blending "off"
    if (m.blendType == 1 && m.blendDst == 1) return Canvas2D::Blend::Add;
    return Canvas2D::Blend::Alpha;
}

}  // namespace

Renderer::~Renderer() {
    for (auto& [k, b] : mCache)
        if (b.tex) mC->destroyTexture(b.tex);
    if (mWhite) mC->destroyTexture(mWhite);
}

void Renderer::fillCapsule(const View& v, float x, float yTop, float yBottom, float radius, Color c, float alpha) {
    if (!mWhite) {
        const std::uint32_t white = 0xFFFFFFFFu;
        mWhite = mC->createTexture(1, 1, &white, Canvas2D::Blend::Alpha);
    }
    if (yBottom > yTop - 2 * radius) yBottom = yTop - 2 * radius;
    constexpr int kSeg = 8;  // per rounded end
    std::vector<SDL_Vertex> vert;
    std::vector<int> idx;
    auto add = [&](float lx, float ly) {
        SDL_Vertex vx{};
        vx.position = {v.cx + lx * v.scale, v.cy - ly * v.scale};
        vx.color = {c.r, c.g, c.b, c.a * alpha};
        vx.tex_coord = {0.5f, 0.5f};
        vert.push_back(vx);
        return static_cast<int>(vert.size()) - 1;
    };
    const float top = yTop - radius, bottom = yBottom + radius;  // centres of the rounded ends
    const int a = add(x - radius, top), b = add(x + radius, top), cc = add(x + radius, bottom), d = add(x - radius, bottom);
    idx.insert(idx.end(), {a, b, cc, a, cc, d});
    for (int end = 0; end < 2; end++) {
        const float cy = end == 0 ? top : bottom;
        const int centre = add(x, cy);
        int prev = -1;
        for (int i = 0; i <= kSeg; i++) {
            const float ang = 3.14159265f * i / kSeg;
            const int cur = add(x + std::cos(ang) * radius, cy + (end == 0 ? 1.0f : -1.0f) * std::sin(ang) * radius);
            if (prev >= 0) idx.insert(idx.end(), {centre, prev, cur});
            prev = cur;
        }
    }
    mC->geometry(mWhite, vert.data(), static_cast<int>(vert.size()), idx.data(), static_cast<int>(idx.size()));
}

void Renderer::endFrame() {
    mFrame++;
    for (auto it = mCache.begin(); it != mCache.end();) {
        if (mFrame - it->second.lastUse > 600) {
            if (it->second.tex) mC->destroyTexture(it->second.tex);
            it = mCache.erase(it);
        } else {
            ++it;
        }
    }
}

Canvas2D::Texture* Renderer::bake(const Layout& l, const Resources& res, const Material& mat, float w, float h, const std::array<float, 8>& uv,
                            int texels, float& colorScale, bool& rasMultiply) {
    const int bw = std::clamp(static_cast<int>(std::lround(std::fabs(w) * texels)), 1, 2048);
    const int bh = std::clamp(static_cast<int>(std::lround(std::fabs(h) * texels)), 1, 2048);
    // Which part of the TEV is baked, and what is left for the draw.
    std::size_t stages = mat.stages.size();
    rasMultiply = true;
    colorScale = 1;
    if (!mat.stages.empty()) {
        if (isFinalRasMultiply(mat.stages.back())) {
            colorScale = tevScale(mat.stages.back().cScale);
            stages--;
        } else {
            rasMultiply = false;
        }
    }
    // Cache key: everything the baked texels depend on.
    std::string key;
    auto addRaw = [&](const void* p, std::size_t n) { key.append(static_cast<const char*>(p), n); };
    key = mat.name;
    key.push_back('\0');
    addRaw(&bw, 4), addRaw(&bh, 4), addRaw(uv.data(), 32), addRaw(mat.tev, sizeof mat.tev), addRaw(mat.konst, sizeof mat.konst);
    for (const TexSrt& s : mat.srts) addRaw(&s, sizeof s);
    for (const TexMap& m : mat.maps) {
        addRaw(&m, sizeof m);
        if (m.tex >= 0 && m.tex < static_cast<int>(l.texNames.size())) key += l.texNames[m.tex];
    }
    addRaw(&l, sizeof(void*));
    auto it = mCache.find(key);
    if (it != mCache.end()) {
        it->second.lastUse = mFrame;
        return it->second.tex;
    }
    std::vector<const Image*> images;
    for (const TexMap& m : mat.maps) images.push_back(m.tex >= 0 && m.tex < static_cast<int>(l.texNames.size()) ? res.texture(l.texNames[m.tex]) : nullptr);
    std::vector<std::uint32_t> px(static_cast<std::size_t>(bw) * bh);
    auto texCoord = [&](int gen, float s, float t, float& u, float& v) {
        u = s, v = t;
        const TexGen g = gen >= 0 && gen < static_cast<int>(mat.gens.size()) ? mat.gens[gen] : TexGen{};
        const int set = g.src >= 4 && g.src <= 11 ? g.src - 4 : 0;
        (void)set;  // the menu layouts use one coordinate set; others fall back to it
        if (g.mtx >= 30 && g.mtx < 60 && (g.mtx - 30) / 3 < static_cast<int>(mat.srts.size())) {
            const TexSrt& m = mat.srts[(g.mtx - 30) / 3];
            const float rad = m.rot * 3.14159265f / 180.0f, cr = std::cos(rad), sr = std::sin(rad);
            const float a0 = cr * m.sx, a1 = -sr * m.sy, b0 = sr * m.sx, b1 = cr * m.sy;
            const float du = u - 0.5f, dv = v - 0.5f;
            u = a0 * du + a1 * dv + 0.5f + m.tx;
            v = b0 * du + b1 * dv + 0.5f + m.ty;
        }
    };
    for (int j = 0; j < bh; j++) {
        for (int i = 0; i < bw; i++) {
            const float s = (i + 0.5f) / bw, t = (j + 0.5f) / bh;
            // pane coordinates -> texture coordinate set 0 (bilinear over the 4 corners)
            const float u0 = uv[0] + (uv[2] - uv[0]) * s, v0 = uv[1] + (uv[3] - uv[1]) * s;
            const float u1 = uv[4] + (uv[6] - uv[4]) * s, v1 = uv[5] + (uv[7] - uv[5]) * s;
            const float cu = u0 + (u1 - u0) * t, cv = v0 + (v1 - v0) * t;
            Rgba out{1, 1, 1, 1};
            if (mat.stages.empty()) {
                if (!images.empty()) {
                    float u, v;
                    texCoord(0, cu, cv, u, v);
                    const Rgba tx = sample(images[0], u, v, mat.maps[0].wrapS, mat.maps[0].wrapT);
                    const Color& c0 = mat.tev[0];
                    const Color& c1 = mat.tev[1];
                    out = {c0.r + (c1.r - c0.r) * tx.r, c0.g + (c1.g - c0.g) * tx.g, c0.b + (c1.b - c0.b) * tx.b, c0.a + (c1.a - c0.a) * tx.a};
                }
            } else {
                Rgba reg[4] = {{0, 0, 0, 0},
                               {mat.tev[0].r, mat.tev[0].g, mat.tev[0].b, mat.tev[0].a},
                               {mat.tev[1].r, mat.tev[1].g, mat.tev[1].b, mat.tev[1].a},
                               {mat.tev[2].r, mat.tev[2].g, mat.tev[2].b, mat.tev[2].a}};
                for (std::size_t k = 0; k < stages; k++) {
                    const TevStage& st = mat.stages[k];
                    Rgba tex{1, 1, 1, 1};
                    if (st.texMap != 0xFF && st.texMap < static_cast<int>(images.size())) {
                        float u, v;
                        texCoord(st.texCoord == 0xFF ? 0 : st.texCoord, cu, cv, u, v);
                        const Rgba raw = sample(images[st.texMap], u, v, mat.maps[st.texMap].wrapS, mat.maps[st.texMap].wrapT);
                        const float ch[4] = {raw.r, raw.g, raw.b, raw.a};
                        const auto& sw = mat.swap[st.texSwap];
                        tex = {ch[sw[0]], ch[sw[1]], ch[sw[2]], ch[sw[3]]};
                    }
                    const Rgba ras{1, 1, 1, 1};
                    auto cin = [&](int a, int ch) -> float {
                        auto pick = [&](const Rgba& c) { return ch == 0 ? c.r : ch == 1 ? c.g : c.b; };
                        switch (a) {
                        case 0: return pick(reg[0]);
                        case 1: return reg[0].a;
                        case 2: return pick(reg[1]);
                        case 3: return reg[1].a;
                        case 4: return pick(reg[2]);
                        case 5: return reg[2].a;
                        case 6: return pick(reg[3]);
                        case 7: return reg[3].a;
                        case 8: return pick(tex);
                        case 9: return tex.a;
                        case 10: return pick(ras);
                        case 11: return ras.a;
                        case 12: return 1.0f;
                        case 13: return 0.5f;
                        case 14: return konstC(mat, st.kSel, ch);
                        default: return 0.0f;
                        }
                    };
                    auto ain = [&](int a) -> float {
                        switch (a) {
                        case 0: return reg[0].a;
                        case 1: return reg[1].a;
                        case 2: return reg[2].a;
                        case 3: return reg[3].a;
                        case 4: return tex.a;
                        case 5: return ras.a;
                        case 6: return konstC(mat, st.kaSel, 3);
                        default: return 0.0f;
                        }
                    };
                    auto combine = [](float a, float b, float c, float d, int op, int bias, int scale, bool clamp) {
                        a = std::clamp(a, 0.0f, 1.0f), b = std::clamp(b, 0.0f, 1.0f), c = std::clamp(c, 0.0f, 1.0f);
                        const float l = a * (1 - c) + b * c;
                        float v = (op & 1) ? d - l : d + l;
                        v += bias == 1 ? 0.5f : bias == 2 ? -0.5f : 0.0f;
                        v *= tevScale(scale);
                        return clamp ? std::clamp(v, 0.0f, 1.0f) : std::clamp(v, -4.0f, 4.0f);
                    };
                    Rgba res4;
                    res4.r = combine(cin(st.c[0], 0), cin(st.c[1], 0), cin(st.c[2], 0), cin(st.c[3], 0), st.cOp, st.cBias, st.cScale, st.cClamp);
                    res4.g = combine(cin(st.c[0], 1), cin(st.c[1], 1), cin(st.c[2], 1), cin(st.c[3], 1), st.cOp, st.cBias, st.cScale, st.cClamp);
                    res4.b = combine(cin(st.c[0], 2), cin(st.c[1], 2), cin(st.c[2], 2), cin(st.c[3], 2), st.cOp, st.cBias, st.cScale, st.cClamp);
                    res4.a = combine(ain(st.a[0] & 7), ain(st.a[1] & 7), ain(st.a[2] & 7), ain(st.a[3] & 7), st.aOp, st.aBias, st.aScale, st.aClamp);
                    reg[st.cOut].r = res4.r, reg[st.cOut].g = res4.g, reg[st.cOut].b = res4.b;
                    reg[st.aOut].a = res4.a;
                }
                out = stages ? reg[0] : Rgba{1, 1, 1, 1};
            }
            auto q = [](float v) { return static_cast<std::uint32_t>(std::lround(std::clamp(v, 0.0f, 1.0f) * 255)); };
            px[static_cast<std::size_t>(j) * bw + i] = q(out.r) | (q(out.g) << 8) | (q(out.b) << 16) | (q(out.a) << 24);
        }
    }
    Canvas2D::Texture* tex = mC->createTexture(bw, bh, px.data(), blendOf(mat));
    mCache[key] = {tex, mFrame};
    return tex;
}

Canvas2D::Texture* Renderer::glyphSheet(const Font& f, int sheet, const Material* mat) {
    const Color c0 = mat ? mat->tev[0] : Color{0, 0, 0, 0};
    const Color c1 = mat ? mat->tev[1] : Color{1, 1, 1, 1};
    std::string key = "font";
    const void* fp = &f;
    key.append(static_cast<const char*>(static_cast<const void*>(&fp)), sizeof fp);
    key.append(reinterpret_cast<const char*>(&sheet), 4);
    key.append(reinterpret_cast<const char*>(&c0), sizeof c0);
    key.append(reinterpret_cast<const char*>(&c1), sizeof c1);
    auto it = mCache.find(key);
    if (it != mCache.end()) {
        it->second.lastUse = mFrame;
        return it->second.tex;
    }
    const Image& im = f.sheets[sheet];
    std::vector<std::uint32_t> px(im.px.size());
    auto q = [](float v) { return static_cast<std::uint32_t>(std::lround(std::clamp(v, 0.0f, 1.0f) * 255)); };
    for (std::size_t i = 0; i < px.size(); i++) {
        const std::uint32_t s = im.px[i];
        const float r = (s & 0xFF) / 255.0f, g = ((s >> 8) & 0xFF) / 255.0f, b = ((s >> 16) & 0xFF) / 255.0f, a = (s >> 24) / 255.0f;
        px[i] = q(c0.r + (c1.r - c0.r) * r) | (q(c0.g + (c1.g - c0.g) * g) << 8) | (q(c0.b + (c1.b - c0.b) * b) << 16) | (q(c0.a + (c1.a - c0.a) * a) << 24);
    }
    Canvas2D::Texture* tex = mC->createTexture(im.w, im.h, px.data(), mat ? blendOf(*mat) : Canvas2D::Blend::Alpha);
    mCache[key] = {tex, mFrame};
    return tex;
}

void Renderer::draw(const Layout& layout, const Resources& res, const View& view, const Pane* pane, float offX, float offY, float alpha) {
    if (!pane) pane = layout.root;
    if (!pane) return;
    Affine m;
    // The parent chain's transform (so a subtree draws where it sits in the layout).
    std::vector<const Pane*> chain;
    for (const Pane* p = pane->parent; p; p = p->parent) chain.push_back(p);
    float parentAlpha = alpha;
    bool inherit = false;
    for (auto it = chain.rbegin(); it != chain.rend(); ++it) {
        const Pane& p = **it;
        const float rad = p.rz * 3.14159265f / 180.0f, c = std::cos(rad), s = std::sin(rad);
        const Affine L{c * p.sx, s * p.sx, -s * p.sy, c * p.sy, p.tx, p.ty};
        m = {m.a * L.a + m.c * L.b, m.b * L.a + m.d * L.b, m.a * L.c + m.c * L.d, m.b * L.c + m.d * L.d, m.a * L.tx + m.c * L.ty + m.tx,
             m.b * L.tx + m.d * L.ty + m.ty};
        parentAlpha = inherit ? parentAlpha * p.alpha : parentAlpha;
        inherit = (p.flags & 2) != 0;
    }
    m.tx += offX, m.ty += offY;
    drawPane(layout, res, view, *pane, m, parentAlpha, inherit);
}

void Renderer::drawAt(const Layout& layout, const Resources& res, const View& view, const Pane& pane, float x, float y, float s, float alpha) {
    drawPane(layout, res, view, pane, Affine{s, 0, 0, s, x, y}, alpha, true);
}

void Renderer::drawPane(const Layout& l, const Resources& res, const View& v, const Pane& p, const Affine& parent, float parentAlpha, bool inherit) {
    if (!p.visible()) return;
    const float rad = p.rz * 3.14159265f / 180.0f, c = std::cos(rad), s = std::sin(rad);
    const Affine L{c * p.sx, s * p.sx, -s * p.sy, c * p.sy, p.tx, p.ty};
    const Affine m{parent.a * L.a + parent.c * L.b,
                   parent.b * L.a + parent.d * L.b,
                   parent.a * L.c + parent.c * L.d,
                   parent.b * L.c + parent.d * L.d,
                   parent.a * L.tx + parent.c * L.ty + parent.tx,
                   parent.b * L.tx + parent.d * L.ty + parent.ty};
    const float alpha = p.alpha * (inherit ? parentAlpha : 1.0f);
    const int oh = p.origin % 3, ov = p.origin / 3;
    const float x0 = oh == 0 ? 0 : oh == 1 ? -p.w / 2 : -p.w;
    const float y0 = ov == 0 ? 0 : ov == 1 ? p.h / 2 : p.h;
    if (alpha > 0.002f) {
        if (p.kind == PaneKind::Picture) {
            std::array<float, 8> uv = p.uvs.empty() ? std::array<float, 8>{0, 0, 1, 0, 0, 1, 1, 1} : p.uvs[0];
            drawQuad(l, res, v, m, p.mat, x0, y0, p.w, p.h, uv, p.vtx, alpha);
        } else if (p.kind == PaneKind::Text) {
            drawText(l, res, v, m, p, alpha);
        } else if (p.kind == PaneKind::Window) {
            drawWindow(l, res, v, m, p, x0, y0, alpha);
        }
    }
    for (const Pane* child : p.children) drawPane(l, res, v, *child, m, alpha, (p.flags & 2) != 0);
}

void Renderer::drawQuad(const Layout& l, const Resources& res, const View& v, const Affine& m, int matIdx, float x0, float y0, float w, float h,
                        const std::array<float, 8>& uv, const std::array<Color, 4>& vtx, float alpha) {
    const float lx[4] = {x0, x0 + w, x0, x0 + w}, ly[4] = {y0, y0, y0 - h, y0 - h};
    SDL_Vertex vert[4];
    const Material* mat = matIdx >= 0 && matIdx < static_cast<int>(l.materials.size()) ? &l.materials[matIdx] : nullptr;
    for (int i = 0; i < 4; i++) {
        const float X = m.a * lx[i] + m.c * ly[i] + m.tx, Y = m.b * lx[i] + m.d * ly[i] + m.ty;
        vert[i].position = {v.cx + X * v.scale, v.cy - Y * v.scale};
        Color c = vtx[i];
        if (mat && mat->colorSrc == 0) c.r = mat->matColor.r, c.g = mat->matColor.g, c.b = mat->matColor.b;
        if (mat && mat->alphaSrc == 0) c.a = mat->matColor.a;
        vert[i].color = {c.r, c.g, c.b, c.a * alpha};
        vert[i].tex_coord = {(i & 1) ? 1.0f : 0.0f, (i & 2) ? 1.0f : 0.0f};
    }
    Canvas2D::Texture* tex = nullptr;
    float scale = 1;
    if (mat) {
        const float axis = std::max(std::hypot(m.a, m.b), std::hypot(m.c, m.d));
        const int texels = std::clamp(static_cast<int>(std::ceil(v.scale * axis)), 1, 4);
        bool rasMul = true;
        tex = bake(l, res, *mat, w, h, uv, texels, scale, rasMul);
        if (!rasMul) {
            for (auto& vv : vert) vv.color = {1, 1, 1, vv.color.a};
        }
    }
    const int idx[6] = {0, 1, 2, 2, 1, 3};
    mC->geometry(tex, vert, 4, idx, 6, scale);
    const bool ok = true;
    static const bool debug = std::getenv("G2C_LYT_DEBUG") != nullptr;
    if (debug) {
        SDL_Log("[lyt] quad mat %s tex %p scale %.1f ok %d (%.0f,%.0f)-(%.0f,%.0f) col %.2f %.2f %.2f %.2f %s", mat ? mat->name.c_str() : "-", static_cast<void*>(tex), scale,
                ok, vert[0].position.x, vert[0].position.y, vert[3].position.x, vert[3].position.y, vert[0].color.r, vert[0].color.g, vert[0].color.b,
                vert[0].color.a, ok ? "" : SDL_GetError());
    }
}

float Renderer::textWidth(const Layout& l, const Resources& res, const Pane& p, const std::u16string& s) const {
    const Font* f = p.font >= 0 && p.font < static_cast<int>(l.fontNames.size()) ? res.font(l.fontNames[p.font]) : nullptr;
    const Font* fb = res.font("MessageFont26.brfnt");
    if (!f) f = fb;
    if (!f) return 0;
    float w = 0, best = 0;
    for (char16_t ch : s) {
        if (ch == u'\n') {
            best = std::max(best, w), w = 0;
            continue;
        }
        const Font* use = f;
        int g = f->glyph(ch);
        if (g < 0 && res.fallback)
            if (const Font* x = res.fallback(ch)) use = x, g = x->glyph(ch);
        if (g < 0 && fb) use = fb, g = fb->glyph(ch);
        const float sx = p.fontW / std::max(1, use->width);
        w += use->widthOf(g).chr * sx + p.charSpace;
    }
    return std::max(best, w - (s.empty() ? 0 : p.charSpace));
}

void Renderer::drawText(const Layout& l, const Resources& res, const View& v, const Affine& m, const Pane& p, float alpha) {
    const Font* f = p.font >= 0 && p.font < static_cast<int>(l.fontNames.size()) ? res.font(l.fontNames[p.font]) : nullptr;
    const Font* fb = res.font("MessageFont26.brfnt");
    if (!f) f = fb;
    if (!f || p.text.empty()) return;
    const Material* mat = p.mat >= 0 && p.mat < static_cast<int>(l.materials.size()) ? &l.materials[p.mat] : nullptr;
    const float sy = p.fontH / std::max(1, f->height);
    const float lineH = f->lineFeed * sy + p.lineSpace;
    // split lines
    std::vector<std::u16string> lines(1);
    for (char16_t ch : p.text) {
        if (ch == u'\n') lines.emplace_back();
        else lines.back().push_back(ch);
    }
    std::vector<float> widths;
    float blockW = 0;
    for (const auto& ln : lines) widths.push_back(textWidth(l, res, p, ln)), blockW = std::max(blockW, widths.back());
    const float blockH = (lines.size() - 1) * lineH + f->height * sy;
    const int oh = p.origin % 3, ov = p.origin / 3;
    const float px0 = oh == 0 ? 0 : oh == 1 ? -p.w / 2 : -p.w;
    const float py0 = ov == 0 ? 0 : ov == 1 ? p.h / 2 : p.h;
    const int th = p.textPos % 3, tv = p.textPos / 3;
    const float bx = px0 + (th == 0 ? 0 : th == 1 ? (p.w - blockW) / 2 : p.w - blockW);
    const float by = py0 - (tv == 0 ? 0 : tv == 1 ? (p.h - blockH) / 2 : p.h - blockH);
    const int align = p.textAlign == 0 ? th : p.textAlign - 1;
    for (std::size_t li = 0; li < lines.size(); li++) {
        float pen = bx + (align == 0 ? 0 : align == 1 ? (blockW - widths[li]) / 2 : blockW - widths[li]);
        const float top = by - li * lineH;
        for (char16_t ch : lines[li]) {
            const Font* use = f;
            int g = f->glyph(ch);
            if (g < 0 && res.fallback)
                if (const Font* x = res.fallback(ch)) use = x, g = x->glyph(ch);
            if (g < 0 && fb && fb != f) use = fb, g = fb->glyph(ch);
            const float gsx = p.fontW / std::max(1, use->width), gsy = p.fontH / std::max(1, use->height);
            const Font::Width wd = use->widthOf(g);
            if (g >= 0 && wd.glyph > 0) {
                const int per = use->sheetRow * use->sheetLine;
                const int sheet = g / per, r = g % per;
                if (sheet < static_cast<int>(use->sheets.size())) {
                    const Image& im = use->sheets[sheet];
                    const float cx = static_cast<float>((r % use->sheetRow) * (use->cellW + 1)), cy = static_cast<float>((r / use->sheetRow) * (use->cellH + 1));
                    const float gx0 = pen + wd.left * gsx, gw = wd.glyph * gsx, gh = use->cellH * gsy;
                    // baseline-align a fallback glyph with the main font
                    const float gtop = top - (use == f ? 0.0f : (f->baseline * sy - use->baseline * gsy));
                    const float lx[4] = {gx0, gx0 + gw, gx0, gx0 + gw}, ly[4] = {gtop, gtop, gtop - gh, gtop - gh};
                    const float u0 = cx / im.w, u1 = (cx + wd.glyph) / im.w, v0 = cy / im.h, v1 = (cy + use->cellH) / im.h;
                    SDL_Vertex vert[4];
                    for (int i = 0; i < 4; i++) {
                        const float X = m.a * lx[i] + m.c * ly[i] + m.tx, Y = m.b * lx[i] + m.d * ly[i] + m.ty;
                        vert[i].position = {v.cx + X * v.scale, v.cy - Y * v.scale};
                        const Color& c = i < 2 ? p.textTop : p.textBottom;
                        vert[i].color = {c.r, c.g, c.b, c.a * alpha};
                        vert[i].tex_coord = {(i & 1) ? u1 : u0, (i & 2) ? v1 : v0};
                    }
                    const int idx[6] = {0, 1, 2, 2, 1, 3};
                    mC->geometry(glyphSheet(*use, sheet, mat), vert, 4, idx, 6);
                }
            }
            pen += wd.chr * gsx + p.charSpace;
        }
    }
}

void Renderer::drawWindow(const Layout& l, const Resources& res, const View& v, const Affine& m, const Pane& p, float x0, float y0, float alpha) {
    // content
    {
        const float cx = x0 - p.inflL, cy = y0 + p.inflT, cw = p.w + p.inflL + p.inflR, ch = p.h + p.inflT + p.inflB;
        const std::array<float, 8> uv = p.uvs.empty() ? std::array<float, 8>{0, 0, 1, 0, 0, 1, 1, 1} : p.uvs[0];
        drawQuad(l, res, v, m, p.mat, cx, cy, cw, ch, uv, p.vtx, alpha);
    }
    if (p.frames.empty()) return;
    auto texSize = [&](int matIdx, float& tw, float& th) {
        tw = th = 16;
        if (matIdx < 0 || matIdx >= static_cast<int>(l.materials.size())) return;
        const Material& mt = l.materials[matIdx];
        if (mt.maps.empty() || mt.maps[0].tex < 0 || mt.maps[0].tex >= static_cast<int>(l.texNames.size())) return;
        if (const Image* im = res.texture(l.texNames[mt.maps[0].tex])) tw = static_cast<float>(im->w), th = static_cast<float>(im->h);
    };
    // Corner frames: LT, RT, RB, LB (one material mirrored, or four materials).
    const bool one = p.frames.size() < 4;
    const int matLT = p.frames[0].mat, matRT = one ? matLT : p.frames[1].mat, matLB = one ? matLT : p.frames[2].mat, matRB = one ? matLT : p.frames[3].mat;
    float lw, lh, rw, rh, bw_, bh_, lbw, lbh;
    texSize(matLT, lw, lh), texSize(matRT, rw, rh), texSize(matRB, bw_, bh_), texSize(matLB, lbw, lbh);
    const float fl = lw, ft = lh, fr = rw, fb = bh_;
    const float X0 = x0, X1 = x0 + fl, X2 = x0 + p.w - fr, X3 = x0 + p.w;
    const float Y0 = y0, Y1 = y0 - ft, Y2 = y0 - p.h + fb, Y3 = y0 - p.h;
    std::array<Color, 4> white;
    for (auto& c : white) c = {1, 1, 1, 1};
    // Each corner piece samples its texture from the window's outer corner inwards (texel 0,0 is
    // the rounded corner of the LT frame); clamped edge texels stretch along the sides.
    // corner: 0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right
    auto uvAt = [](int corner, float pw, float ph, float tw, float th) {
        const float us = pw / tw, vs = ph / th;
        switch (corner) {
        case 1: return std::array<float, 8>{us, 0, 0, 0, us, vs, 0, vs};
        case 2: return std::array<float, 8>{0, vs, us, vs, 0, 0, us, 0};
        case 3: return std::array<float, 8>{us, vs, 0, vs, us, 0, 0, 0};
        default: return std::array<float, 8>{0, 0, us, 0, 0, vs, us, vs};
        }
    };
    // LT spans to the right frame, RT down to the bottom frame, RB left to the left frame, LB up to the top frame.
    drawQuad(l, res, v, m, matLT, X0, Y0, X2 - X0, ft, uvAt(0, X2 - X0, ft, lw, lh), white, alpha);
    drawQuad(l, res, v, m, matRT, X2, Y0, fr, Y0 - Y2, uvAt(1, fr, Y0 - Y2, rw, rh), white, alpha);
    drawQuad(l, res, v, m, matRB, X1, Y2, X3 - X1, fb, uvAt(3, X3 - X1, fb, bw_, bh_), white, alpha);
    drawQuad(l, res, v, m, matLB, X0, Y1, fl, Y1 - Y3, uvAt(2, fl, Y1 - Y3, lbw, lbh), white, alpha);
}

// ---------------------------------------------------------------- resources
bool ResourceCache::loadFonts(const std::filesystem::path& fontArc) {
    mFontArc = archive(fontArc);
    return mFontArc != nullptr;
}

std::shared_ptr<DiscArchive> ResourceCache::archive(const std::filesystem::path& p) {
    const std::string key = p.generic_string();
    auto it = mArchives.find(key);
    if (it != mArchives.end()) return it->second;
    auto arc = std::make_shared<DiscArchive>();
    if (!arc->load(p)) return nullptr;  // not remembered: the file may be there later (the first run imports the game)
    mArchives[key] = arc;
    return arc;
}

const Font* ResourceCache::font(const std::string& name) {
    auto it = mFonts.find(name);
    if (it != mFonts.end()) return it->second.get();
    std::unique_ptr<Font> f;
    std::size_t size = 0;
    if (mFontArc) {
        if (const std::uint8_t* d = mFontArc->find(name, &size)) {
            f = std::make_unique<Font>();
            if (!f->load(d, size)) f.reset();
        }
    }
    const Font* out = f.get();
    mFonts[name] = std::move(f);
    return out;
}

Resources ResourceCache::forArchive(const std::shared_ptr<DiscArchive>& arc) {
    Resources r;
    DiscArchive* a = arc.get();
    r.texture = [this, a](const std::string& name) -> const Image* {
        const std::string key = std::to_string(reinterpret_cast<std::uintptr_t>(a)) + "/" + name;
        auto it = mImages.find(key);
        if (it != mImages.end()) return it->second.get();
        std::unique_ptr<Image> im;
        std::size_t size = 0;
        const std::uint8_t* d = a ? a->find("timg/" + name, &size) : nullptr;
        if (!d && a) d = a->find(name, &size);
        if (d) {
            im = std::make_unique<Image>();
            if (!decodeTpl(d, size, *im)) im.reset();
        }
        const Image* out = im.get();
        mImages[key] = std::move(im);
        return out;
    };
    r.font = [this](const std::string& name) { return font(name); };
    return r;
}

// ---------------------------------------------------------------- instances
bool LayoutInstance::load(std::shared_ptr<DiscArchive> arc, const std::string& brlytName) {
    archive = std::move(arc);
    if (!archive) return false;
    std::size_t size = 0;
    const std::uint8_t* p = archive->find(brlytName, &size);
    if (!p || !layout.load(p, size)) return false;
    // The game shows one language's panes; this build shows US English (the unsuffixed panes).
    static const char* const kLangs[] = {"JpJa", "UsSp", "UsFr", "EuEn", "EuSp", "EuFr", "EuGe", "EuIt", "EuDu", "KrKo", "CnSi", "CnTr"};
    for (const auto& pane : layout.panes) {
        for (const char* lang : kLangs) {
            if (pane->name.size() > 4 && pane->name.compare(pane->name.size() - 4, 4, lang) == 0) pane->setVisible(false);
        }
    }
    for (const auto& [path, e] : archive->files) {
        if (path.size() > 6 && path.compare(path.size() - 6, 6, ".brlan") == 0) {
            Animation a;
            if (a.load(archive->data.data() + e.off, e.size)) {
                const std::size_t slash = path.rfind('/');
                anims[path.substr(slash == std::string::npos ? 0 : slash + 1, path.size() - 6 - (slash == std::string::npos ? 0 : slash + 1))] = std::move(a);
            }
        }
    }
    return true;
}

bool LayoutInstance::play(const std::string& name, float frame) {
    const Animation* a = anim(name);
    if (!a) return false;
    const float last = static_cast<float>(std::max(0, a->frames - 1));
    if (a->loop && a->frames > 0) frame = std::fmod(frame, static_cast<float>(a->frames));
    a->apply(layout, std::clamp(frame, 0.0f, last));
    return true;
}

void LayoutInstance::setText(Renderer& r, const Resources& res, const std::string& name, const std::u16string& text, float grow) {
    Pane* p = layout.find(name);
    if (!p) return;
    // remember the authored size the first time (fontW/H are rescaled below)
    auto it = mFontSize.find(name);
    if (it == mFontSize.end()) it = mFontSize.emplace(name, std::make_pair(p->fontW, p->fontH)).first;
    p->fontW = it->second.first * grow, p->fontH = it->second.second * grow;
    p->text = text;
    const float w = r.textWidth(layout, res, *p, text);
    if (w > p->w * 0.96f && w > 0) {
        const float k = p->w * 0.96f / w;
        p->fontW *= k, p->fontH *= k;
    }
}

const Animation* LayoutInstance::anim(const std::string& name) const {
    auto it = anims.find(name);
    return it == anims.end() ? nullptr : &it->second;
}

}  // namespace g2c::lyt
