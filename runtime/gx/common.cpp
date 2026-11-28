#include "common.hpp"
#include "backend.hpp"

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <cstring>

namespace g2c {

namespace {
// a[0] + a[1] * t + a[2] * t * t without the zero-coefficient terms (see poly2 in gpu_shaders.hpp:
// an uninitialised light direction makes t huge, and 0 * inf would be NaN).
f32 poly2(const f32* a, f32 t) {
    f32 v = a[0];
    if (a[1] != 0.0f) v += a[1] * t;
    if (a[2] != 0.0f) v += a[2] * t * t;
    return v;
}
}  // namespace


namespace {

f32 dot3(const f32* a, const f32* b) { return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; }

void normalize3(f32* v) {
    const f32 l = std::sqrt(dot3(v, v));
    if (l > 1e-20f) {
        v[0] /= l, v[1] /= l, v[2] /= l;
    }
}

// XF colour registers are RGBA with R in the top byte.
void unpackXfColor(u32 v, f32* out) {
    out[0] = static_cast<f32>(v >> 24);
    out[1] = static_cast<f32>((v >> 16) & 0xFF);
    out[2] = static_cast<f32>((v >> 8) & 0xFF);
    out[3] = static_cast<f32>(v & 0xFF);
}

void light(const GxState& st, u32 chan, const f32* vp, const f32* vn, const u8* vcol, f32* out) {
    // chan 0/1: colour channels; each has a colour control and an alpha control.
    for (u32 part = 0; part < 2; part++) {  // 0 = colour (rgb), 1 = alpha
        const u32 ctrl = st.xfReg[(part ? 0x10 : 0x0E) + chan];
        f32 mat[4], amb[4];
        if (ctrl & 1) {
            for (int i = 0; i < 4; i++) mat[i] = vcol[i];
        } else {
            unpackXfColor(st.xfReg[0x0C + chan], mat);
        }
        f32 res[4];
        if (!(ctrl & 2)) {
            std::memcpy(res, mat, sizeof(res));
        } else {
            if (ctrl & 0x40) {
                for (int i = 0; i < 4; i++) amb[i] = vcol[i];
            } else {
                unpackXfColor(st.xfReg[0x0A + chan], amb);
            }
            f32 lit[4] = {amb[0], amb[1], amb[2], amb[3]};
            const u32 mask = ((ctrl >> 2) & 0xF) | (((ctrl >> 11) & 0xF) << 4);
            const u32 diffFn = (ctrl >> 7) & 3;
            const bool attnOn = (ctrl >> 9) & 1, spot = (ctrl >> 10) & 1;
            for (u32 l = 0; l < 8; l++) {
                if (!(mask & (1u << l))) continue;
                const u32 base = 0x600 + l * 0x10;
                f32 lc[4];
                unpackXfColor(st.xfMem[base + 3], lc);
                const f32 cosA[3] = {st.xfMemF(base + 4), st.xfMemF(base + 5), st.xfMemF(base + 6)};
                const f32 distK[3] = {st.xfMemF(base + 7), st.xfMemF(base + 8), st.xfMemF(base + 9)};
                const f32 lpos[3] = {st.xfMemF(base + 10), st.xfMemF(base + 11), st.xfMemF(base + 12)};
                const f32 ldirL[3] = {st.xfMemF(base + 13), st.xfMemF(base + 14), st.xfMemF(base + 15)};
                f32 ldir[3] = {lpos[0] - vp[0], lpos[1] - vp[1], lpos[2] - vp[2]};
                f32 attn = 1.0f;
                if (attnOn && spot) {
                    const f32 d2 = dot3(ldir, ldir), d = std::sqrt(d2);
                    if (d > 1e-20f) ldir[0] /= d, ldir[1] /= d, ldir[2] /= d;
                    const f32 cs = std::max(0.0f, dot3(ldir, ldirL));
                    const f32 num = std::max(0.0f, poly2(cosA, cs));
                    const f32 den = poly2(distK, d);
                    attn = den != 0.0f ? num / den : 0.0f;
                } else if (attnOn) {  // specular
                    std::memcpy(ldir, lpos, sizeof(ldir));
                    normalize3(ldir);
                    f32 a = dot3(vn, ldir) >= 0.0f ? std::max(0.0f, dot3(vn, ldirL)) : 0.0f;
                    const f32 num = std::max(0.0f, poly2(cosA, a));
                    const f32 den = poly2(distK, a);
                    attn = den != 0.0f ? num / den : 0.0f;
                } else {
                    normalize3(ldir);
                }
                f32 diff = 1.0f;
                if (diffFn == 1) diff = dot3(vn, ldir);
                else if (diffFn == 2) diff = std::max(0.0f, dot3(vn, ldir));
                const f32 k = attn * diff;
                for (int i = 0; i < 4; i++) lit[i] += k * lc[i];
            }
            for (int i = 0; i < 4; i++) {
                res[i] = mat[i] * std::clamp(lit[i], 0.0f, 255.0f) / 255.0f;
            }
        }
        if (part == 0) {
            out[0] = res[0], out[1] = res[1], out[2] = res[2];
        } else {
            out[3] = res[3];
        }
    }
}

}  // namespace

// ------------------------------------------------------------------ transform
void gxTransform(const GxState& st, const GxVertex& v, GxClipVert& out) {
    const u32 m = v.pnmtx * 4u;
    f32 view[3];
    for (int r = 0; r < 3; r++) {
        view[r] = st.xfMemF(m + r * 4) * v.pos[0] + st.xfMemF(m + r * 4 + 1) * v.pos[1] + st.xfMemF(m + r * 4 + 2) * v.pos[2] + st.xfMemF(m + r * 4 + 3);
    }
    f32 nrm[3] = {0, 0, 1};
    if (v.hasNormal) {
        const u32 nb = 0x400 + (v.pnmtx & 31u) * 3;
        for (int r = 0; r < 3; r++) {
            nrm[r] = st.xfMemF(nb + r * 3) * v.nrm[0] + st.xfMemF(nb + r * 3 + 1) * v.nrm[1] + st.xfMemF(nb + r * 3 + 2) * v.nrm[2];
        }
        normalize3(nrm);
    }
    // Projection
    const f32 p[6] = {st.xfRegF(0x20), st.xfRegF(0x21), st.xfRegF(0x22), st.xfRegF(0x23), st.xfRegF(0x24), st.xfRegF(0x25)};
    if (st.xfReg[0x26] == 0) {  // perspective
        out.c[0] = p[0] * view[0] + p[1] * view[2];
        out.c[1] = p[2] * view[1] + p[3] * view[2];
        out.c[2] = p[4] * view[2] + p[5];
        out.c[3] = -view[2];
    } else {  // orthographic
        out.c[0] = p[0] * view[0] + p[1];
        out.c[1] = p[2] * view[1] + p[3];
        out.c[2] = p[4] * view[2] + p[5];
        out.c[3] = 1.0f;
    }
    // Colour channels
    for (u32 ch = 0; ch < 2; ch++) {
        light(st, ch, view, nrm, v.col[ch], out.col[ch]);
    }
    // Texture coordinate generation
    const u32 numGens = std::min<u32>(st.xfReg[0x3F] & 0xF, 8);
    const bool dual = st.xfReg[0x12] & 1;
    for (u32 g = 0; g < 8; g++) {
        f32* tc = out.tc[g];
        tc[0] = tc[1] = 0.0f;
        tc[2] = 1.0f;
        if (g >= numGens) continue;
        const u32 info = st.xfReg[0x40 + g];
        const bool stq = (info >> 1) & 1;
        const u32 type = (info >> 4) & 7;
        const u32 row = (info >> 7) & 31;
        f32 src[4] = {0, 0, 1, 1};
        if (row == 0) std::memcpy(src, v.pos, sizeof(f32) * 3);
        else if (row == 1) std::memcpy(src, nrm, sizeof(f32) * 3);
        else if (row >= 5 && row <= 12) src[0] = v.tex[row - 5][0], src[1] = v.tex[row - 5][1];
        if (!((info >> 2) & 1)) src[2] = 1.0f;  // AB11
        if (type == 0) {
            const u32 tm = v.texmtx[g] * 4u;
            auto rowDot = [&](u32 r) { return st.xfMemF(tm + r * 4) * src[0] + st.xfMemF(tm + r * 4 + 1) * src[1] + st.xfMemF(tm + r * 4 + 2) * src[2] + st.xfMemF(tm + r * 4 + 3) * src[3]; };
            tc[0] = rowDot(0);
            tc[1] = rowDot(1);
            tc[2] = stq ? rowDot(2) : 1.0f;
        } else if (type == 1) {  // emboss: reuse the source generator's coordinates
            const u32 srcGen = (info >> 12) & 7;
            if (srcGen < g) std::memcpy(tc, out.tc[srcGen], sizeof(f32) * 3);
        } else {  // colour texgen
            tc[0] = out.col[0][0] / 255.0f;
            tc[1] = out.col[0][1] / 255.0f;
        }
        if (dual) {
            const u32 post = st.xfReg[0x50 + g];
            f32 vin[3] = {tc[0], tc[1], tc[2]};
            if ((post >> 8) & 1) normalize3(vin);
            const u32 pm = 0x500 + (post & 0x3F) * 4;
            f32 r[3];
            for (int k = 0; k < 3; k++) {
                r[k] = st.xfMemF(pm + k * 4) * vin[0] + st.xfMemF(pm + k * 4 + 1) * vin[1] + st.xfMemF(pm + k * 4 + 2) * vin[2] + st.xfMemF(pm + k * 4 + 3);
            }
            std::memcpy(tc, r, sizeof(r));
        }
    }
}

int gxClipNear(const GxClipVert& a, const GxClipVert& b, const GxClipVert& c, GxClipVert out[9]) {
    // GX clips depth to -w <= z <= 0 (near and far planes), as the hardware and Dolphin do; the
    // tiny scale on z matches Dolphin's clip-depth fudge.
    GxClipVert buf[9];
    GxClipVert* src = buf;
    int n = 3;
    buf[0] = a, buf[1] = b, buf[2] = c;
    auto clipPlane = [](const GxClipVert* in, int count, GxClipVert* res, bool farPlane) {
        auto dist = [farPlane](const GxClipVert& v) {
            const f32 z = v.c[2] * (1.0f - 1e-7f);
            return farPlane ? -z : z + v.c[3];
        };
        int m = 0;
        for (int i = 0; i < count; i++) {
            const GxClipVert& p = in[i];
            const GxClipVert& q = in[(i + 1) % count];
            const f32 dp = dist(p), dq = dist(q);
            if (dp >= 0) res[m++] = p;
            if ((dp >= 0) != (dq >= 0)) {
                const f32 t = dp / (dp - dq);
                GxClipVert& r = res[m++];
                const f32* pf = reinterpret_cast<const f32*>(&p);
                const f32* qf = reinterpret_cast<const f32*>(&q);
                f32* rf = reinterpret_cast<f32*>(&r);
                for (std::size_t k = 0; k < sizeof(GxClipVert) / sizeof(f32); k++) rf[k] = pf[k] + (qf[k] - pf[k]) * t;
            }
        }
        return m;
    };
    n = clipPlane(src, n, out, false);
    if (n < 3) return 0;
    n = clipPlane(out, n, buf, true);
    if (n < 3) return 0;
    for (int i = 0; i < n; i++) out[i] = buf[i];
    return n;
}

GxWindowPos gxWindow(const GxState& st, const GxClipVert& v, f32 offX, f32 offY) {
    const f32 sx = st.xfRegF(0x1A), sy = st.xfRegF(0x1B), sz = st.xfRegF(0x1C);
    const f32 ox = st.xfRegF(0x1D), oy = st.xfRegF(0x1E), oz = st.xfRegF(0x1F);
    const f32 w = v.c[3] > 1e-7f ? v.c[3] : 1e-7f;
    const f32 iw = 1.0f / w;
    return {v.c[0] * iw * sx + ox - offX, v.c[1] * iw * sy + oy - offY, v.c[2] * iw * sz + oz, w};
}

// ------------------------------------------------------------------ per-draw transform
extern u64 gXfVerts, gXfLightEvals, gXfDraws;
extern u64 gXfDraws;
void GxXform::setup(const GxState& st) {
    gXfDraws++;
    if (mSt == &st && mVersion == st.xfVersion) {
        return;  // XF unchanged since the previous draw: keep the decode and matrix caches
    }
    mVersion = st.xfVersion;
    mSt = &st;
    for (int i = 0; i < 6; i++) mProj[i] = st.xfRegF(0x20 + i);
    mOrtho = st.xfReg[0x26] != 0;
    mNeedNormal = false;
    for (u32 ch = 0; ch < 2; ch++) {
        for (u32 part = 0; part < 2; part++) {
            Part& p = mPart[ch][part];
            const u32 ctrl = st.xfReg[(part ? 0x10 : 0x0E) + ch];
            p.ctrl = ctrl;
            p.matVtx = ctrl & 1;
            p.lit = (ctrl & 2) != 0;
            p.ambVtx = (ctrl & 0x40) != 0;
            p.mask = ((ctrl >> 2) & 0xF) | (((ctrl >> 11) & 0xF) << 4);
            p.diffFn = (ctrl >> 7) & 3;
            p.attn = (ctrl >> 9) & 1;
            p.spot = (ctrl >> 10) & 1;
            unpackXfColor(st.xfReg[0x0C + ch], p.mat);
            unpackXfColor(st.xfReg[0x0A + ch], p.amb);
            if (p.lit && p.mask && (p.diffFn || (p.attn && !p.spot))) mNeedNormal = true;
        }
    }
    for (u32 l = 0; l < 8; l++) {
        const u32 base = 0x600 + l * 0x10;
        Light& L = mLight[l];
        unpackXfColor(st.xfMem[base + 3], L.col);
        for (int k = 0; k < 3; k++) {
            L.cosA[k] = st.xfMemF(base + 4 + k);
            L.distK[k] = st.xfMemF(base + 7 + k);
            L.pos[k] = st.xfMemF(base + 10 + k);
            L.dir[k] = st.xfMemF(base + 13 + k);
        }
    }
    mNumGens = std::min<u32>(st.xfReg[0x3F] & 0xF, 8);
    mDual = st.xfReg[0x12] & 1;
    for (u32 g = 0; g < mNumGens; g++) {
        Gen& G = mGen[g];
        const u32 info = st.xfReg[0x40 + g];
        G.stq = (info >> 1) & 1;
        G.ab11 = !((info >> 2) & 1);
        G.type = (info >> 4) & 7;
        G.row = (info >> 7) & 31;
        G.srcGen = (info >> 12) & 7;
        if (G.type == 0 && G.row == 1) mNeedNormal = true;
        const u32 post = st.xfReg[0x50 + g];
        G.postNorm = (post >> 8) & 1;
        const u32 pm = 0x500 + (post & 0x3F) * 4;
        for (int k = 0; k < 12; k++) G.post[k] = st.xfMemF(pm + k);
        mTexIdx[g] = ~0u;
    }
    mPosIdx = ~0u;
}

const f32* GxXform::matrix(u32 idx, u32* cacheIdx, f32* cache) {
    if (*cacheIdx != idx) {
        const u32 m = idx * 4u;
        for (u32 k = 0; k < 12; k++) cache[k] = mSt->xfMemF(m + k);
        *cacheIdx = idx;
    }
    return cache;
}

void GxXform::light(u32 chan, const f32* vp, const f32* vn, const u8* vcol, f32* out) const {
    for (u32 part = 0; part < 2; part++) {
        const Part& p = mPart[chan][part];
        f32 mat[4], amb[4];
        if (p.matVtx) {
            for (int i = 0; i < 4; i++) mat[i] = vcol[i];
        } else {
            std::memcpy(mat, p.mat, sizeof(mat));
        }
        f32 res[4];
        if (!p.lit) {
            std::memcpy(res, mat, sizeof(res));
        } else {
            if (p.ambVtx) {
                for (int i = 0; i < 4; i++) amb[i] = vcol[i];
            } else {
                std::memcpy(amb, p.amb, sizeof(amb));
            }
            f32 lit[4] = {amb[0], amb[1], amb[2], amb[3]};
            for (u32 l = 0; l < 8; l++) {
                if (!(p.mask & (1u << l))) continue;
                const Light& L = mLight[l];
                gXfLightEvals++;
                f32 ldir[3] = {L.pos[0] - vp[0], L.pos[1] - vp[1], L.pos[2] - vp[2]};
                f32 attn = 1.0f;
                if (p.attn && p.spot) {
                    const f32 d2 = dot3(ldir, ldir), d = std::sqrt(d2);
                    if (d > 1e-20f) ldir[0] /= d, ldir[1] /= d, ldir[2] /= d;
                    const f32 cs = std::max(0.0f, dot3(ldir, L.dir));
                    const f32 num = std::max(0.0f, poly2(L.cosA, cs));
                    const f32 den = poly2(L.distK, d);
                    attn = den != 0.0f ? num / den : 0.0f;
                } else if (p.attn) {  // specular
                    std::memcpy(ldir, L.pos, sizeof(ldir));
                    normalize3(ldir);
                    f32 a = dot3(vn, ldir) >= 0.0f ? std::max(0.0f, dot3(vn, L.dir)) : 0.0f;
                    const f32 num = std::max(0.0f, poly2(L.cosA, a));
                    const f32 den = poly2(L.distK, a);
                    attn = den != 0.0f ? num / den : 0.0f;
                } else {
                    normalize3(ldir);
                }
                f32 diff = 1.0f;
                if (p.diffFn == 1) diff = dot3(vn, ldir);
                else if (p.diffFn == 2) diff = std::max(0.0f, dot3(vn, ldir));
                const f32 k = attn * diff;
                for (int i = 0; i < 4; i++) lit[i] += k * L.col[i];
            }
            for (int i = 0; i < 4; i++) {
                res[i] = mat[i] * std::clamp(lit[i], 0.0f, 255.0f) / 255.0f;
            }
        }
        if (part == 0) {
            out[0] = res[0], out[1] = res[1], out[2] = res[2];
        } else {
            out[3] = res[3];
        }
    }
}

u64 gXfVerts = 0, gXfLightEvals = 0, gXfDraws = 0;

void GxXform::transform(const GxVertex& v, GxClipVert& out) {
    gXfVerts++;
    const f32* m = matrix(v.pnmtx, &mPosIdx, mPos);
    f32 view[3];
    for (int r = 0; r < 3; r++) {
        view[r] = m[r * 4] * v.pos[0] + m[r * 4 + 1] * v.pos[1] + m[r * 4 + 2] * v.pos[2] + m[r * 4 + 3];
    }
    f32 nrm[3] = {0, 0, 1};
    if (v.hasNormal) {
        const u32 nb = 0x400 + (v.pnmtx & 31u) * 3;
        const GxState& st = *mSt;
        for (int r = 0; r < 3; r++) {
            nrm[r] = st.xfMemF(nb + r * 3) * v.nrm[0] + st.xfMemF(nb + r * 3 + 1) * v.nrm[1] + st.xfMemF(nb + r * 3 + 2) * v.nrm[2];
        }
        normalize3(nrm);
    }
    const f32* p = mProj;
    if (!mOrtho) {
        out.c[0] = p[0] * view[0] + p[1] * view[2];
        out.c[1] = p[2] * view[1] + p[3] * view[2];
        out.c[2] = p[4] * view[2] + p[5];
        out.c[3] = -view[2];
    } else {
        out.c[0] = p[0] * view[0] + p[1];
        out.c[1] = p[2] * view[1] + p[3];
        out.c[2] = p[4] * view[2] + p[5];
        out.c[3] = 1.0f;
    }
    for (u32 ch = 0; ch < 2; ch++) {
        light(ch, view, nrm, v.col[ch], out.col[ch]);
    }
    for (u32 g = 0; g < 8; g++) {
        f32* tc = out.tc[g];
        tc[0] = tc[1] = 0.0f;
        tc[2] = 1.0f;
        if (g >= mNumGens) continue;
        const Gen& G = mGen[g];
        f32 src[4] = {0, 0, 1, 1};
        if (G.row == 0) std::memcpy(src, v.pos, sizeof(f32) * 3);
        // the normal as the vertex has it (the texture matrix turns it, as for an environment map: the
        // XF's texgen takes the untransformed normal, like the position; lighting takes the turned one)
        else if (G.row == 1 && v.hasNormal) std::memcpy(src, v.nrm, sizeof(f32) * 3);
        else if (G.row >= 5 && G.row <= 12) src[0] = v.tex[G.row - 5][0], src[1] = v.tex[G.row - 5][1];
        if (G.ab11) src[2] = 1.0f;
        if (G.type == 0) {
            const f32* t = matrix(v.texmtx[g], &mTexIdx[g], mTex[g]);
            auto rowDot = [&](u32 r) { return t[r * 4] * src[0] + t[r * 4 + 1] * src[1] + t[r * 4 + 2] * src[2] + t[r * 4 + 3] * src[3]; };
            tc[0] = rowDot(0);
            tc[1] = rowDot(1);
            tc[2] = G.stq ? rowDot(2) : 1.0f;
        } else if (G.type == 1) {
            if (G.srcGen < g) std::memcpy(tc, out.tc[G.srcGen], sizeof(f32) * 3);
        } else {
            tc[0] = out.col[0][0] / 255.0f;
            tc[1] = out.col[0][1] / 255.0f;
        }
        if (mDual) {
            f32 vin[3] = {tc[0], tc[1], tc[2]};
            if (G.postNorm) normalize3(vin);
            const f32* pm = G.post;
            f32 r[3];
            for (int k = 0; k < 3; k++) {
                r[k] = pm[k * 4] * vin[0] + pm[k * 4 + 1] * vin[1] + pm[k * 4 + 2] * vin[2] + pm[k * 4 + 3];
            }
            std::memcpy(tc, r, sizeof(r));
        }
    }
}

// ------------------------------------------------------------------ raster state
void GxRasterState::decode(const GxState& st) {
    const u32 gen = st.bp[0x00];
    numStages = ((gen >> 10) & 0xF) + 1;
    numTexGens = gen & 0xF;
    numIndStages = (gen >> 16) & 7;
    cullMode = (gen >> 14) & 3;
    iref = st.bp[0x27] & 0xFFFFFF;
    for (u32 s = 0; s < 16; s++) {
        GxTevStage& ts = stage[s];
        const u32 tref = st.bp[0x28 + s / 2] >> ((s & 1) ? 12 : 0);
        ts.texmap = tref & 7;
        ts.texcoord = (tref >> 3) & 7;
        ts.texEnable = (tref >> 6) & 1;
        ts.chan = (tref >> 7) & 7;
        ts.cEnv = st.bp[0xC0 + s * 2];
        ts.aEnv = st.bp[0xC1 + s * 2];
        const u32 ksel = st.bp[0xF6 + s / 2];
        ts.kc = (ksel >> ((s & 1) ? 14 : 4)) & 0x1F;
        ts.ka = (ksel >> ((s & 1) ? 19 : 9)) & 0x1F;
        // A stage's indirect command counts only when it names an enabled indirect stage (leftover
        // commands stay in the registers while the indirect stage count is 0).
        ts.ind = (st.bp[0x10 + s] & 3) < numIndStages ? st.bp[0x10 + s] & 0x1FFFFF : 0;
    }
    for (u32 t = 0; t < 4; t++) {
        const u32 k0 = st.bp[0xF6 + t * 2], k1 = st.bp[0xF7 + t * 2];
        swap[t][0] = k0 & 3;
        swap[t][1] = (k0 >> 2) & 3;
        swap[t][2] = k1 & 3;
        swap[t][3] = (k1 >> 2) & 3;
    }
    const u32 ac = st.bp[0xF3];
    alphaRef[0] = ac & 0xFF, alphaRef[1] = (ac >> 8) & 0xFF;
    alphaComp[0] = (ac >> 16) & 7, alphaComp[1] = (ac >> 19) & 7;
    alphaLogic = (ac >> 22) & 3;
    const u32 zm = st.bp[0x40];
    zEnable = zm & 1, zFunc = (zm >> 1) & 7, zUpdate = (zm >> 4) & 1;
    const u32 bm = st.bp[0x41];
    blendEnable = bm & 1, logicEnable = (bm >> 1) & 1;
    colorUpdate = (bm >> 3) & 1, alphaUpdate = (bm >> 4) & 1;
    blendDst = (bm >> 5) & 7, blendSrc = (bm >> 8) & 7;
    blendSub = (bm >> 11) & 1, logicOp = (bm >> 12) & 0xF;
    hasAlpha = (st.bp[0x43] & 7) == 1;
    dstAlphaEnable = (st.bp[0x42] >> 8) & 1, dstAlphaValue = st.bp[0x42] & 0xFF;
    ztexBias = st.bp[0xF4] & 0xFFFFFF;
    ztexType = st.bp[0xF5] & 3;
    ztexOp = (st.bp[0xF5] >> 2) & 3;
    if (ztexOp == 3) ztexOp = 0;
    const u32 off = st.bp[0x59];
    offX = static_cast<f32>((off & 0x3FF) * 2);
    offY = static_cast<f32>(((off >> 10) & 0x3FF) * 2);
    const u32 tl = st.bp[0x20], br = st.bp[0x21];
    scTop = static_cast<s32>(tl & 0x7FF) - static_cast<s32>(offY);
    scLeft = static_cast<s32>((tl >> 12) & 0x7FF) - static_cast<s32>(offX);
    scBottom = static_cast<s32>(br & 0x7FF) - static_cast<s32>(offY);
    scRight = static_cast<s32>((br >> 12) & 0x7FF) - static_cast<s32>(offX);
    for (u32 m = 0; m < 8; m++) {
        texUsed[m] = false;
        texMode0[m] = st.bp[gxTexReg(m, 0)];
    }
    for (u32 s = 0; s < numStages; s++) {
        if (stage[s].texEnable) texUsed[stage[s].texmap] = true;
    }
    if (anyIndirect()) {
        for (u32 i = 0; i < std::min(numIndStages, 4u); i++) texUsed[(iref >> (i * 6)) & 7] = true;
    }
    for (u32 t = 0; t < 8; t++) {
        tcScale[t][0] = static_cast<f32>((st.bp[0x30 + t * 2] & 0xFFFF) + 1);
        tcScale[t][1] = static_cast<f32>((st.bp[0x31 + t * 2] & 0xFFFF) + 1);
    }
}

bool GxRasterState::anyIndirect() const {
    for (u32 s = 0; s < numStages; s++) {
        if (stage[s].ind) return true;
    }
    return false;
}

void GxRasterState::fixTexScale(const GxState& st, const u32 texSize[8][2]) {
    auto fix = [&](u32 map, u32 coord) {
        if (texSize[map][0] && (st.bp[0x30 + coord * 2] & 0xFFFF) == 0) {
            tcScale[coord][0] = static_cast<f32>(texSize[map][0]);
            tcScale[coord][1] = static_cast<f32>(texSize[map][1]);
        }
    };
    for (u32 s = 0; s < numStages; s++) {
        const GxTevStage& ts = stage[s];
        if (ts.texEnable) fix(ts.texmap, ts.texcoord);
    }
    if (anyIndirect()) {
        for (u32 i = 0; i < std::min(numIndStages, 4u); i++) fix((iref >> (i * 6)) & 7, (iref >> (i * 6 + 3)) & 7);
    }
}

// ------------------------------------------------------------------ texture sources
GxTexSource GxTexSource::of(const GxState& st, u32 map) {
    GxTexSource s{};
    const u32 img0 = st.bp[gxTexReg(map, 2)];
    const u32 img3 = st.bp[gxTexReg(map, 5)];
    s.tlut = st.bp[gxTexReg(map, 6)];
    s.w = (img0 & 0x3FF) + 1, s.h = ((img0 >> 10) & 0x3FF) + 1, s.fmt = (img0 >> 20) & 0xF;
    s.addr = ((img3 & 0xFFFFFF) << 5) | 0x80000000u;
    s.ci = s.fmt == C4 || s.fmt == C8 || s.fmt == C14X2;
    // Mipmaps: used when the min filter has a mip mode; MODE1 max LOD (u4.4) bounds the chain.
    const u32 mode0 = st.bp[gxTexReg(map, 0)], mode1 = st.bp[gxTexReg(map, 1)];
    s.levels = 1;
    if (((mode0 >> 5) & 3) != 0) {
        const u32 maxLod = (mode1 >> 8) & 0xFF;
        u32 full = 1;
        while ((s.w >> full) || (s.h >> full)) full++;
        s.levels = std::min(full, (maxLod + 15) / 16 + 1);
    }
    s.key = (u64(s.addr) << 32) ^ (u64(s.fmt) << 28) ^ (u64(s.w) << 14) ^ s.h ^ (s.ci ? u64(s.tlut) << 40 : 0) ^ (u64(s.levels) << 24);
    s.pal = nullptr;
    s.tlutFmt = (s.tlut >> 10) & 3;
    const u32 tlutOff = (s.tlut & 0x3FF) << 9;
    if (s.ci && tlutOff + 0x8000 <= st.tmem.size()) {
        s.pal = st.tmem.data() + tlutOff;
    }
    return s;
}

u32 GxTexSource::levelAddr(u32 lvl) const {
    u32 a = addr;
    for (u32 l = 0; l < lvl; l++) a += textureByteSize(levelW(l), levelH(l), fmt);
    return a;
}

// Only compared within a run (texture cache, EFB copy checks), so any good mix will do. Four
// FNV-style lanes over 8-byte words straight from host memory: a single differing word always
// changes the result, as with the one-word-at-a-time version this replaces.
u64 hashTextureBytes(const u8* p, u32 size) {
    constexpr u64 kPrime = 1099511628211ull;
    const u64 hv = 1469598103934665603ull ^ size;
    u64 lane[4] = {hv, hv ^ 1, hv ^ 2, hv ^ 3};
    u32 i = 0;
    for (; i + 32 <= size; i += 32) {
        for (u32 k = 0; k < 4; k++) {
            u64 w;
            std::memcpy(&w, p + i + k * 8, 8);
            lane[k] = (lane[k] ^ w) * kPrime;
        }
    }
    for (; i + 4 <= size; i += 4) {
        u32 w;
        std::memcpy(&w, p + i, 4);
        lane[0] = (lane[0] ^ w) * kPrime;
    }
    return ((lane[0] * kPrime ^ lane[1]) * kPrime ^ lane[2]) * kPrime ^ lane[3];
}

u64 GxTexSource::hash(const WiiMemory& mem) const {
    constexpr u64 kPrime = 1099511628211ull;
    const u32 size = levelAddr(levels) - addr;
    u64 hv = 1469598103934665603ull ^ size;
    u32 avail = 0;
    const u8* p = mem.hostRange(addr, avail);
    if (p && avail >= size) {
        hv = hashTextureBytes(p, size);
    } else if (mem.isMapped(addr, size)) {
        for (u32 i = 0; i + 4 <= size; i += 4) {
            hv = (hv ^ mem.read32(addr + i)) * kPrime;
        }
    }
    if (pal) {
        const u32 palBytes = fmt == C4 ? 32 : fmt == C8 ? 512 : 0x8000;
        for (u32 i = 0; i < palBytes; i += 8) {
            u64 w;
            std::memcpy(&w, pal + i, 8);
            hv = (hv ^ w) * kPrime;
        }
    }
    return hv;
}

// ------------------------------------------------------------------ EFB copies
u32 GxBackend::finishCopy(const GxState& st, const std::function<u32(u32, u32)>& px) {
    const u32 ctl = st.bp[0x52];
    const u32 size = st.bp[0x4A];
    const u32 w = (size & 0x3FF) + 1, h = ((size >> 10) & 0x3FF) + 1;
    if ((ctl >> 14) & 1) {  // to XFB
        {
            std::lock_guard<std::mutex> g(frameLock);
            frame.resize(static_cast<std::size_t>(w) * h);
            for (u32 y = 0; y < h; y++)
                for (u32 x = 0; x < w; x++) frame[static_cast<std::size_t>(y) * w + x] = px(x, y) | 0xFF000000u;
            frameW = w, frameH = h;
            frameCount++;
        }
        if (onFrame) onFrame();
        return 0;
    }
    const u32 tpf = (ctl >> 3) & 0xF;
    u32 fmt = tpf / 2 + (tpf & 1) * 8;
    if ((ctl >> 15) & 1) {  // intensity formats
        if (fmt == CF_R4) fmt = CF_I4;
        else if (fmt == CF_R8 || fmt == CF_R8_1) fmt = CF_I8;
        else if (fmt == CF_RA4) fmt = CF_IA4;
        else if (fmt == CF_RA8) fmt = CF_IA8;
    }
    const bool half = (ctl >> 9) & 1;
    const u32 ow = half ? std::max(1u, w / 2) : w, oh = half ? std::max(1u, h / 2) : h;
    const u32 dst = ((st.bp[0x4B] & 0xFFFFFF) << 5) | 0x80000000u;
    const u32 stride = (st.bp[0x4D] & 0x3FF) * 32;
    encodeTexture(mMem, dst, ow, oh, fmt, stride, [&](u32 x, u32 y) {
        if (!half) return px(x, y);
        const u32 a = px(x * 2, y * 2), b = px(x * 2 + 1, y * 2), c = px(x * 2, y * 2 + 1), d = px(x * 2 + 1, y * 2 + 1);
        u32 r = 0;
        for (u32 s = 0; s < 32; s += 8) {
            r |= ((((a >> s) & 0xFF) + ((b >> s) & 0xFF) + ((c >> s) & 0xFF) + ((d >> s) & 0xFF)) / 4) << s;
        }
        return r;
    });
    return dst;
}

}  // namespace g2c
