#include "soft_renderer.hpp"

#include <algorithm>
#include <xmmintrin.h>
#include <cmath>
#include <cstring>

namespace g2c {

namespace {

s32 sext11(u32 v) { return static_cast<s32>(v << 21) >> 21; }
s32 clampi(s32 v, s32 lo, s32 hi) { return v < lo ? lo : v > hi ? hi : v; }

bool compare(u32 func, s32 a, s32 b) {
    switch (func & 7) {
    case 0: return false;
    case 1: return a < b;
    case 2: return a == b;
    case 3: return a <= b;
    case 4: return a > b;
    case 5: return a != b;
    case 6: return a >= b;
    default: return true;
    }
}

}  // namespace

SoftRenderer::SoftRenderer(WiiMemory& mem) : GxBackend(mem), mColor(EFB_W * EFB_H, 0), mDepth(EFB_W * EFB_H, 0xFFFFFF) {}

// ------------------------------------------------------------------ textures
const SoftRenderer::Texture* SoftRenderer::texture(const GxState& st, u32 map) {
    const GxTexSource src = GxTexSource::of(st, map);
    Texture& t = mTextures[src.key];
    if (t.validFrame == mFrameSerial && t.w == src.w) {
        return &t;
    }
    // Hash the source (and palette) to detect changes since the last decode.
    const u64 hash = src.hash(mMem);
    if (t.w != src.w || t.h != src.h || t.hash != hash || t.px.empty()) {
        decodeTexture(mMem, src.addr, src.w, src.h, src.fmt, src.pal, src.tlutFmt, t.px);
        t.w = src.w;
        t.h = src.h;
        t.hash = hash;
    }
    t.validFrame = mFrameSerial;
    return &t;
}

u32 SoftRenderer::sample(const DrawState& ds, u32 map, f32 s, f32 t) const {
    const Texture* tx = ds.tex[map];
    if (!tx || tx->px.empty()) {
        return packRgba(255, 255, 255, 255);
    }
    const u32 mode = ds.texMode0[map];
    const s32 w = static_cast<s32>(tx->w), h = static_cast<s32>(tx->h);
    auto wrap = [](s32 c, s32 n, u32 m) {
        if (m == 1) { c %= n; return c < 0 ? c + n : c; }
        if (m == 2) { const s32 p = n * 2; c %= p; if (c < 0) c += p; return c >= n ? p - 1 - c : c; }
        return clampi(c, 0, n - 1);
    };
    const u32 ws = mode & 3, wt = (mode >> 2) & 3;
    const f32 u = s * w, v = t * h;
    if (!((mode >> 4) & 1)) {  // nearest
        const s32 x = wrap(static_cast<s32>(std::floor(u)), w, ws), y = wrap(static_cast<s32>(std::floor(v)), h, wt);
        return tx->px[static_cast<std::size_t>(y) * w + x];
    }
    const f32 fu = u - 0.5f, fv = v - 0.5f;
    const s32 x0 = static_cast<s32>(std::floor(fu)), y0 = static_cast<s32>(std::floor(fv));
    const f32 ax = fu - x0, ay = fv - y0;
    const s32 xa = wrap(x0, w, ws), xb = wrap(x0 + 1, w, ws), ya = wrap(y0, h, wt), yb = wrap(y0 + 1, h, wt);
    const u32 p00 = tx->px[ya * w + xa], p10 = tx->px[ya * w + xb], p01 = tx->px[yb * w + xa], p11 = tx->px[yb * w + xb];
    u32 out = 0;
    for (u32 sh = 0; sh < 32; sh += 8) {
        const f32 c = ((p00 >> sh) & 0xFF) * (1 - ax) * (1 - ay) + ((p10 >> sh) & 0xFF) * ax * (1 - ay) +
                      ((p01 >> sh) & 0xFF) * (1 - ax) * ay + ((p11 >> sh) & 0xFF) * ax * ay;
        out |= static_cast<u32>(std::lround(c)) << sh;
    }
    return out;
}

// ------------------------------------------------------------------ pixel pipeline
void SoftRenderer::shadePixel(const DrawState& ds, u32 x, u32 y, const ScreenVert& p) {
    const std::size_t idx = static_cast<std::size_t>(y) * EFB_W + x;
    u32 z = static_cast<u32>(std::clamp(p.z, 0.0f, 16777215.0f));
    const bool lateZ = ds.ztexOp != 0;  // the Z texture decides depth after the TEV
    if (ds.zEnable && !lateZ && !compare(ds.zFunc, static_cast<s32>(z), static_cast<s32>(mDepth[idx]))) {
        return;
    }
    s32 lastTex[4] = {0, 0, 0, 0};
    pixelsShaded++;
    const f32 w = 1.0f / p.invw;
    s32 reg[4][4];
    std::memcpy(reg, mTevReg, sizeof(reg));
    s32 ras[2][4];
    for (int c = 0; c < 2; c++) {
        for (int i = 0; i < 4; i++) {
            ras[c][i] = clampi(static_cast<s32>(p.col[c][i] * w + 0.5f), 0, 255);
        }
    }
    static const s32 kFrac[8] = {255, 223, 191, 159, 128, 96, 64, 32};
    u32 lastDest = 0;
    for (u32 s = 0; s < ds.numStages; s++) {
        const GxTevStage& ts = ds.stage[s];
        // Texture and rasterized colour inputs (with swap tables)
        s32 tex[4] = {255, 255, 255, 255};
        if (ts.texEnable) {
            const f32* tc = p.tc[ts.texcoord];
            f32 q = tc[2] * w;
            if (std::fabs(q) < 1e-20f) q = 1e-20f;
            const f32 ss = tc[0] * w / q * ds.tcScale[ts.texcoord][0], tt = tc[1] * w / q * ds.tcScale[ts.texcoord][1];
            const u32 t = sample(ds, ts.texmap, ss / static_cast<f32>(ds.tex[ts.texmap] ? ds.tex[ts.texmap]->w : 1),
                                 tt / static_cast<f32>(ds.tex[ts.texmap] ? ds.tex[ts.texmap]->h : 1));
            const s32 raw[4] = {static_cast<s32>(chR(t)), static_cast<s32>(chG(t)), static_cast<s32>(chB(t)), static_cast<s32>(chA(t))};
            const u32* sw = ds.swap[(ts.aEnv >> 2) & 3];
            for (int i = 0; i < 4; i++) tex[i] = raw[sw[i]];
            std::memcpy(lastTex, tex, sizeof(lastTex));
        }
        s32 rc[4] = {0, 0, 0, 0};
        if (ts.chan <= 1) {
            const u32* sw = ds.swap[ts.aEnv & 3];
            for (int i = 0; i < 4; i++) rc[i] = ras[ts.chan][sw[i]];
        }
        // Konst
        s32 kc[3], ka;
        auto konstVal = [&](u32 sel, int comp) -> s32 {
            if (sel < 8) return kFrac[sel];
            if (sel >= 12 && sel < 16) return mKonst[sel - 12][comp];
            if (sel >= 16) return mKonst[(sel - 16) & 3][(sel - 16) >> 2];
            return 0;
        };
        for (int i = 0; i < 3; i++) kc[i] = konstVal(ts.kc, i);
        ka = ts.ka < 8 ? kFrac[ts.ka] : ts.ka >= 16 ? mKonst[(ts.ka - 16) & 3][(ts.ka - 16) >> 2] : 0;

        auto colorIn = [&](u32 sel, int i) -> s32 {
            switch (sel) {
            case 0: return reg[0][i];
            case 1: return reg[0][3];
            case 2: return reg[1][i];
            case 3: return reg[1][3];
            case 4: return reg[2][i];
            case 5: return reg[2][3];
            case 6: return reg[3][i];
            case 7: return reg[3][3];
            case 8: return tex[i];
            case 9: return tex[3];
            case 10: return rc[i];
            case 11: return rc[3];
            case 12: return 255;
            case 13: return 128;
            case 14: return kc[i];
            default: return 0;
            }
        };
        auto alphaIn = [&](u32 sel) -> s32 {
            switch (sel) {
            case 0: return reg[0][3];
            case 1: return reg[1][3];
            case 2: return reg[2][3];
            case 3: return reg[3][3];
            case 4: return tex[3];
            case 5: return rc[3];
            case 6: return ka;
            default: return 0;
            }
        };
        auto lerpOp = [](s32 a, s32 b, s32 c, s32 d, u32 bias, bool sub, u32 scale, bool clamp) {
            a &= 255, b &= 255, c &= 255;
            const s32 cc = c + (c >> 7);
            const s32 l = (a * (256 - cc) + b * cc) >> 8;
            s32 r = sub ? d - l : d + l;
            r += bias == 1 ? 128 : bias == 2 ? -128 : 0;
            r = scale == 1 ? r * 2 : scale == 2 ? r * 4 : scale == 3 ? r / 2 : r;
            return clamp ? clampi(r, 0, 255) : clampi(r, -1024, 1023);
        };
        const u32 ce = ts.cEnv, ae = ts.aEnv;
        s32 outC[3];
        const u32 cd = ce & 0xF, cc = (ce >> 4) & 0xF, cb = (ce >> 8) & 0xF, ca = (ce >> 12) & 0xF;
        const u32 cbias = (ce >> 16) & 3, cscale = (ce >> 20) & 3;
        const bool csub = (ce >> 18) & 1, cclamp = (ce >> 19) & 1;
        s32 A[3], B[3];
        for (int i = 0; i < 3; i++) A[i] = colorIn(ca, i) & 255, B[i] = colorIn(cb, i) & 255;
        auto cmpComposite = [&](u32 mode, const s32* a, const s32* b) {
            const u32 sz = mode >> 1;  // 0 R8, 1 GR16, 2 BGR24
            u32 va = static_cast<u32>(a[0]), vb = static_cast<u32>(b[0]);
            if (sz >= 1) va |= static_cast<u32>(a[1]) << 8, vb |= static_cast<u32>(b[1]) << 8;
            if (sz >= 2) va |= static_cast<u32>(a[2]) << 16, vb |= static_cast<u32>(b[2]) << 16;
            return (mode & 1) ? va == vb : va > vb;
        };
        if (cbias == 3) {
            const u32 mode = (cscale << 1) | (csub ? 1 : 0);
            for (int i = 0; i < 3; i++) {
                bool ok = mode >= 6 ? ((mode & 1) ? A[i] == B[i] : A[i] > B[i]) : cmpComposite(mode, A, B);
                outC[i] = clampi(colorIn(cd, i) + (ok ? (colorIn(cc, i) & 255) : 0), cclamp ? 0 : -1024, cclamp ? 255 : 1023);
            }
        } else {
            for (int i = 0; i < 3; i++) {
                outC[i] = lerpOp(A[i], B[i], colorIn(cc, i), colorIn(cd, i), cbias, csub, cscale, cclamp);
            }
        }
        const u32 ad = (ae >> 4) & 7, ac = (ae >> 7) & 7, ab = (ae >> 10) & 7, aa = (ae >> 13) & 7;
        const u32 abias = (ae >> 16) & 3, ascale = (ae >> 20) & 3;
        const bool asub = (ae >> 18) & 1, aclamp = (ae >> 19) & 1;
        s32 outA;
        if (abias == 3) {
            const u32 mode = (ascale << 1) | (asub ? 1 : 0);
            const s32 a = alphaIn(aa) & 255, b = alphaIn(ab) & 255;
            const bool ok = mode >= 6 ? ((mode & 1) ? a == b : a > b) : cmpComposite(mode, A, B);
            outA = clampi(alphaIn(ad) + (ok ? (alphaIn(ac) & 255) : 0), aclamp ? 0 : -1024, aclamp ? 255 : 1023);
        } else {
            outA = lerpOp(alphaIn(aa), alphaIn(ab), alphaIn(ac), alphaIn(ad), abias, asub, ascale, aclamp);
        }
        const u32 cdst = (ce >> 22) & 3, adst = (ae >> 22) & 3;
        for (int i = 0; i < 3; i++) reg[cdst][i] = outC[i];
        reg[adst][3] = outA;
        lastDest = cdst;
    }
    // The output is the low 8 bits of the register: an unclamped last stage wraps (see the shader).
    s32 out[4] = {reg[lastDest][0] & 255, reg[lastDest][1] & 255, reg[lastDest][2] & 255, reg[ds.stage[ds.numStages - 1].aEnv >> 22 & 3][3] & 255};
    // Alpha test
    const bool r0 = compare(ds.alphaComp[0], out[3], static_cast<s32>(ds.alphaRef[0]));
    const bool r1 = compare(ds.alphaComp[1], out[3], static_cast<s32>(ds.alphaRef[1]));
    bool pass = true;
    switch (ds.alphaLogic) {
    case 0: pass = r0 && r1; break;
    case 1: pass = r0 || r1; break;
    case 2: pass = r0 != r1; break;
    default: pass = r0 == r1; break;
    }
    if (!pass) {
        return;
    }
    if (lateZ) {
        const u32 zt = ds.ztexType == 0 ? static_cast<u32>(lastTex[0])
                     : ds.ztexType == 1 ? static_cast<u32>(lastTex[0] + lastTex[3] * 256)
                                        : static_cast<u32>(lastTex[0] * 65536 + lastTex[1] * 256 + lastTex[2]);
        z = ds.ztexOp == 2 ? (zt + ds.ztexBias) & 0xFFFFFF : (z + zt + ds.ztexBias) & 0xFFFFFF;
        if (ds.zEnable && !compare(ds.zFunc, static_cast<s32>(z), static_cast<s32>(mDepth[idx]))) {
            return;
        }
    }
    if (ds.zEnable && ds.zUpdate) {
        mDepth[idx] = z;
    }
    // Blend
    const u32 dst = mColor[idx];
    const s32 d[4] = {static_cast<s32>(chR(dst)), static_cast<s32>(chG(dst)), static_cast<s32>(chB(dst)), ds.hasAlpha ? static_cast<s32>(chA(dst)) : 255};
    s32 res[4] = {out[0], out[1], out[2], out[3]};
    if (ds.blendEnable) {
        if (ds.blendSub) {
            for (int i = 0; i < 4; i++) res[i] = clampi(d[i] - out[i], 0, 255);
        } else {
            auto factor = [&](u32 f, bool isSrc, int i) -> s32 {
                switch (f) {
                case 0: return 0;
                case 1: return 255;
                case 2: return isSrc ? d[i] : out[i];
                case 3: return 255 - (isSrc ? d[i] : out[i]);
                case 4: return out[3];
                case 5: return 255 - out[3];
                case 6: return d[3];
                default: return 255 - d[3];
                }
            };
            for (int i = 0; i < 4; i++) {
                res[i] = clampi((out[i] * factor(ds.blendSrc, true, i) + d[i] * factor(ds.blendDst, false, i) + 127) / 255, 0, 255);
            }
        }
    } else if (ds.logicEnable) {
        for (int i = 0; i < 4; i++) {
            const u32 s = static_cast<u32>(out[i]), t = static_cast<u32>(d[i]);
            u32 r = s;
            switch (ds.logicOp) {
            case 0: r = 0; break;
            case 1: r = s & t; break;
            case 2: r = s & ~t; break;
            case 3: r = s; break;
            case 4: r = ~s & t; break;
            case 5: r = t; break;
            case 6: r = s ^ t; break;
            case 7: r = s | t; break;
            case 8: r = ~(s | t); break;
            case 9: r = ~(s ^ t); break;
            case 10: r = ~t; break;
            case 11: r = s | ~t; break;
            case 12: r = ~s; break;
            case 13: r = ~s | t; break;
            case 14: r = ~(s & t); break;
            default: r = 0xFF; break;
            }
            res[i] = static_cast<s32>(r & 0xFF);
        }
    }
    const u32 nr = ds.colorUpdate ? res[0] : d[0], ng = ds.colorUpdate ? res[1] : d[1], nb = ds.colorUpdate ? res[2] : d[2];
    const u32 na = ds.alphaUpdate && ds.hasAlpha ? (ds.dstAlphaEnable ? ds.dstAlphaValue : static_cast<u32>(res[3])) : chA(dst);
    mColor[idx] = packRgba(nr, ng, nb, na);
}

void SoftRenderer::rasterize(const DrawState& ds, const ScreenVert& a, const ScreenVert& b, const ScreenVert& c) {
    const f32 area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
    if (std::fabs(area) < 1e-8f) {
        return;
    }
    trianglesDrawn++;
    const s32 minX = std::max<s32>(ds.scLeft, static_cast<s32>(std::floor(std::min({a.x, b.x, c.x}))));
    const s32 maxX = std::min<s32>(ds.scRight, static_cast<s32>(std::ceil(std::max({a.x, b.x, c.x}))));
    const s32 minY = std::max<s32>(ds.scTop, static_cast<s32>(std::floor(std::min({a.y, b.y, c.y}))));
    const s32 maxY = std::min<s32>(ds.scBottom, static_cast<s32>(std::ceil(std::max({a.y, b.y, c.y}))));
    const s32 x0 = std::max(minX, 0), x1 = std::min(maxX, static_cast<s32>(EFB_W) - 1);
    const s32 y0 = std::max(minY, 0), y1 = std::min(maxY, static_cast<s32>(EFB_H) - 1);
    const f32 inv = 1.0f / area;
    ScreenVert p;
    for (s32 y = y0; y <= y1; y++) {
        const f32 py = y + 0.5f;
        for (s32 x = x0; x <= x1; x++) {
            const f32 px = x + 0.5f;
            f32 w0 = ((b.x - px) * (c.y - py) - (c.x - px) * (b.y - py)) * inv;
            f32 w1 = ((c.x - px) * (a.y - py) - (a.x - px) * (c.y - py)) * inv;
            f32 w2 = 1.0f - w0 - w1;
            if (w0 < 0 || w1 < 0 || w2 < 0) {
                continue;
            }
            p.z = a.z * w0 + b.z * w1 + c.z * w2;
            p.invw = a.invw * w0 + b.invw * w1 + c.invw * w2;
            for (int ch = 0; ch < 2; ch++)
                for (int i = 0; i < 4; i++) p.col[ch][i] = a.col[ch][i] * w0 + b.col[ch][i] * w1 + c.col[ch][i] * w2;
            for (u32 g = 0; g < ds.numTexGens; g++)
                for (int i = 0; i < 3; i++) p.tc[g][i] = a.tc[g][i] * w0 + b.tc[g][i] * w1 + c.tc[g][i] * w2;
            shadePixel(ds, static_cast<u32>(x), static_cast<u32>(y), p);
        }
    }
}

void SoftRenderer::triangle(const GxState& st, const DrawState& ds, const GxClipVert& a, const GxClipVert& b, const GxClipVert& c) {
    GxClipVert out[9];
    const int m = gxClipNear(a, b, c, out);
    ScreenVert sv[9];
    for (int i = 0; i < m; i++) {
        const GxClipVert& v = out[i];
        const GxWindowPos wp = gxWindow(st, v, ds.offX, ds.offY);
        const f32 iw = 1.0f / wp.w;
        ScreenVert& s = sv[i];
        s.x = wp.x, s.y = wp.y, s.z = wp.z;
        s.invw = iw;
        for (int ch = 0; ch < 2; ch++)
            for (int k = 0; k < 4; k++) s.col[ch][k] = v.col[ch][k] * iw;
        for (int g = 0; g < 8; g++)
            for (int k = 0; k < 3; k++) s.tc[g][k] = v.tc[g][k] * iw;
    }
    for (int i = 1; i + 1 < m; i++) {
        rasterize(ds, sv[0], sv[i], sv[i + 1]);
    }
}

void SoftRenderer::draw(const GxState& st, GxPrim prim, GxVertices verts) {
    if (prim == GxPrim::Lines || prim == GxPrim::LineStrip || prim == GxPrim::Points) {
        return;  // TODO: lines and points (BP 0x22 widths)
    }
    DrawState ds{};
    ds.decode(st);
    u32 texSize[8][2] = {};
    for (u32 m = 0; m < 8; m++) {
        ds.tex[m] = ds.texUsed[m] ? texture(st, m) : nullptr;
        if (ds.tex[m]) texSize[m][0] = ds.tex[m]->w, texSize[m][1] = ds.tex[m]->h;
    }
    // Texel-space coordinates are divided by the texture size in sample().
    ds.fixTexScale(st, texSize);
    std::vector<GxClipVert> cv(verts.size());
    GxXform xf;
    xf.setup(st);
    const unsigned csr = _mm_getcsr();
    _mm_setcsr(csr | 0x8040);  // FTZ/DAZ like the GPU backend (denormals are ~100x slower)
    for (std::size_t i = 0; i < verts.size(); i++) {
        xf.transform(verts[i], cv[i]);
    }
    _mm_setcsr(csr);
    gxForEachTriangle(prim, cv.size(), [&](std::size_t i0, std::size_t i1, std::size_t i2) { triangle(st, ds, cv[i0], cv[i1], cv[i2]); });
}

u32 SoftRenderer::peek(u32 x, u32 y, bool z) {
    if (x >= EFB_W || y >= EFB_H) return 0;
    const std::size_t i = static_cast<std::size_t>(y) * EFB_W + x;
    if (z) return mDepth[i];
    const u32 c = mColor[i];
    return (chA(c) << 24) | (chR(c) << 16) | (chG(c) << 8) | chB(c);
}

void SoftRenderer::poke(u32 x, u32 y, bool z, u32 v) {
    if (x >= EFB_W || y >= EFB_H) return;
    const std::size_t i = static_cast<std::size_t>(y) * EFB_W + x;
    if (z) mDepth[i] = v & 0xFFFFFF;
    else mColor[i] = packRgba((v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF, v >> 24);
}

// ------------------------------------------------------------------ BP side effects
void SoftRenderer::bpWritten(const GxState& st, u32 reg) {
    if (reg >= 0xE0 && reg <= 0xE7) {
        const u32 v = st.bp[reg];
        const u32 i = (reg - 0xE0) / 2;
        const bool konst = (v >> 23) & 1;
        s32 (*dst)[4] = konst ? mKonst : mTevReg;
        if ((reg & 1) == 0) {  // lo: R, A
            dst[i][0] = konst ? static_cast<s32>(v & 0xFF) : sext11(v & 0x7FF);
            dst[i][3] = konst ? static_cast<s32>((v >> 12) & 0xFF) : sext11((v >> 12) & 0x7FF);
        } else {  // hi: B, G
            dst[i][2] = konst ? static_cast<s32>(v & 0xFF) : sext11(v & 0x7FF);
            dst[i][1] = konst ? static_cast<s32>((v >> 12) & 0xFF) : sext11((v >> 12) & 0x7FF);
        }
    } else if (reg == 0x52) {
        efbCopy(st);
    }
}

void SoftRenderer::efbCopy(const GxState& st) {
    const u32 ctl = st.bp[0x52];
    const u32 src0 = st.bp[0x49], size = st.bp[0x4A];
    const u32 sx = src0 & 0x3FF, sy = (src0 >> 10) & 0x3FF;
    const u32 w = (size & 0x3FF) + 1, h = ((size >> 10) & 0x3FF) + 1;
    const bool depthFmt = (st.bp[0x43] & 7) == 3;
    const u32 dst = finishCopy(st, [&](u32 x, u32 y) -> u32 {
        x = std::min(sx + x, EFB_W - 1), y = std::min(sy + y, EFB_H - 1);
        const std::size_t i = static_cast<std::size_t>(y) * EFB_W + x;
        if (depthFmt) {
            const u32 z = mDepth[i];
            return packRgba(z >> 16, (z >> 8) & 0xFF, z & 0xFF, 255);
        }
        return mColor[i];
    });
    if (dst == 0) {
        mFrameSerial++;
    } else {
        // The copy changed guest texture memory: force re-validation.
        for (auto& [k, t] : mTextures) {
            if (static_cast<u32>(k >> 32) == dst) t.validFrame = ~0ull;
        }
    }
    if ((ctl >> 11) & 1) {  // clear the source rectangle
        const u32 ar = st.bp[0x4F], gb = st.bp[0x50];
        const u32 clr = packRgba(ar & 0xFF, (gb >> 8) & 0xFF, gb & 0xFF, (ar >> 8) & 0xFF);
        const u32 bm = st.bp[0x41];
        const bool cu = (bm >> 3) & 1, au = (bm >> 4) & 1, zu = (st.bp[0x40] >> 4) & 1;
        const u32 z = st.bp[0x51] & 0xFFFFFF;
        for (u32 y = sy; y < std::min(sy + h, EFB_H); y++) {
            for (u32 x = sx; x < std::min(sx + w, EFB_W); x++) {
                const std::size_t i = static_cast<std::size_t>(y) * EFB_W + x;
                u32 c = mColor[i];
                if (cu) c = (c & 0xFF000000u) | (clr & 0x00FFFFFFu);
                if (au) c = (c & 0x00FFFFFFu) | (clr & 0xFF000000u);
                mColor[i] = c;
                if (zu) mDepth[i] = z;
            }
        }
    }
}

}  // namespace g2c
