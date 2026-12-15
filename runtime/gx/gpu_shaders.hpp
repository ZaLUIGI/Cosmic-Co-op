#pragma once

// HLSL source of the GX ubershader (compiled at runtime; see gpu_renderer.cpp). The pixel
// shader is a direct port of SoftRenderer::shadePixel so both backends agree.

namespace g2c::gpu_shaders {

inline constexpr const char* kVertex = R"HLSL(
// NTC (defined by the host) = texture coordinates present in the vertex buffer (2, 4 or 8).
struct VSIn {
    float4 pos : TEXCOORD0;
    float4 c0 : TEXCOORD1;
    float4 c1 : TEXCOORD2;
    float3 t0 : TEXCOORD3;
    float3 t1 : TEXCOORD4;
#if NTC > 2
    float3 t2 : TEXCOORD5;
    float3 t3 : TEXCOORD6;
#endif
#if NTC > 4
    float3 t4 : TEXCOORD7;
    float3 t5 : TEXCOORD8;
    float3 t6 : TEXCOORD9;
    float3 t7 : TEXCOORD10;
#endif
};
struct V2P {
    float4 c0 : TEXCOORD0;
    float4 c1 : TEXCOORD1;
    float3 t0 : TEXCOORD2;
    float3 t1 : TEXCOORD3;
    float3 t2 : TEXCOORD4;
    float3 t3 : TEXCOORD5;
    float3 t4 : TEXCOORD6;
    float3 t5 : TEXCOORD7;
    float3 t6 : TEXCOORD8;
    float3 t7 : TEXCOORD9;
    float4 pos : SV_Position;
};
V2P main(VSIn i) {
    V2P o;
    o.pos = i.pos;
    o.c0 = i.c0; o.c1 = i.c1;
    o.t0 = i.t0; o.t1 = i.t1;
#if NTC > 2
    o.t2 = i.t2; o.t3 = i.t3;
#else
    o.t2 = float3(0, 0, 1); o.t3 = float3(0, 0, 1);
#endif
#if NTC > 4
    o.t4 = i.t4; o.t5 = i.t5; o.t6 = i.t6; o.t7 = i.t7;
#else
    o.t4 = float3(0, 0, 1); o.t5 = float3(0, 0, 1); o.t6 = float3(0, 0, 1); o.t7 = float3(0, 0, 1);
#endif
    return o;
}
)HLSL";

inline constexpr const char* kPixel = R"HLSL(
// Vulkan (SDL GPU) binds each texture and its sampler as one combined image sampler.
#ifdef __spirv__
#define CIS [[vk::combinedImageSampler]]
#else
#define CIS
#endif
cbuffer Tev : register(b0, space3) {
    uint4 gGen;          // numStages, alpha test word, mode (0 TEV, 1 clear)
    int4 gReg[4];
    int4 gKonst[4];
    uint4 gSwap[4];
    uint4 gStage[16];    // cEnv, aEnv, tref | indirect command (BP 0x10 + stage) << 10, kc | ka << 8
    float4 gTcMul[16];   // per stage: SU scale / texture size, SU scale
    uint4 gInd;          // IREF | indirect stage count << 24, RAS1_SS0 | RAS1_SS1 << 16, any stage indirect
    int4 gIndMtx[6];     // indirect matrices, two rows each: elements (s.10), 17 - scale exponent
    float4 gIndMul[4];   // per indirect stage: SU scale / texture size, SU scale
};
CIS Texture2D<float4> T0 : register(t0, space2);
CIS Texture2D<float4> T1 : register(t1, space2);
CIS Texture2D<float4> T2 : register(t2, space2);
CIS Texture2D<float4> T3 : register(t3, space2);
CIS Texture2D<float4> T4 : register(t4, space2);
CIS Texture2D<float4> T5 : register(t5, space2);
CIS Texture2D<float4> T6 : register(t6, space2);
CIS Texture2D<float4> T7 : register(t7, space2);
CIS SamplerState S0 : register(s0, space2);
CIS SamplerState S1 : register(s1, space2);
CIS SamplerState S2 : register(s2, space2);
CIS SamplerState S3 : register(s3, space2);
CIS SamplerState S4 : register(s4, space2);
CIS SamplerState S5 : register(s5, space2);
CIS SamplerState S6 : register(s6, space2);
CIS SamplerState S7 : register(s7, space2);

// SPEC (defined by the host with SPEC_STAGES, SPEC_AFN, SPEC_MODE, kSpecStage and kSpecSwap): the
// draw's TEV structure is compiled in, so the stage loop unrolls and every selection below folds
// to a constant. Without it this is the ubershader, reading the same words from the cbuffer.
#ifdef SPEC
#define NUM_STAGES SPEC_STAGES
#define STAGE(s) kSpecStage[s]
#define SWAP(t) kSpecSwap[t]
#define GEN_Y ((gGen.y & 0xFFFFu) | SPEC_AFN)
#define GEN_Z ((gGen.z & 0xFF00u) | SPEC_MODE)
#define IND_CFG SPEC_IND
#define IND_TRACK true
#else
#define NUM_STAGES gGen.x
#define STAGE(s) gStage[s]
#define SWAP(t) gSwap[t]
#define GEN_Y gGen.y
#define GEN_Z gGen.z
#define IND_CFG gInd.x
#define IND_TRACK (gInd.z != 0u)
#endif

struct V2P {
    float4 c0 : TEXCOORD0;
    float4 c1 : TEXCOORD1;
    float3 t0 : TEXCOORD2;
    float3 t1 : TEXCOORD3;
    float3 t2 : TEXCOORD4;
    float3 t3 : TEXCOORD5;
    float3 t4 : TEXCOORD6;
    float3 t5 : TEXCOORD7;
    float3 t6 : TEXCOORD8;
    float3 t7 : TEXCOORD9;
    float4 pos : SV_Position;
};
struct PSOut {
    float4 color : SV_Target0;
    float depth : SV_Target1;
#ifdef ZTEX
    float zout : SV_Depth;
#endif
};

static const int kFrac[8] = {255, 223, 191, 159, 128, 96, 64, 32};

float4 sampleMap(uint m, float2 uv, float2 dx, float2 dy) {
    switch (m) {
    case 0: return T0.SampleGrad(S0, uv, dx, dy);
    case 1: return T1.SampleGrad(S1, uv, dx, dy);
    case 2: return T2.SampleGrad(S2, uv, dx, dy);
    case 3: return T3.SampleGrad(S3, uv, dx, dy);
    case 4: return T4.SampleGrad(S4, uv, dx, dy);
    case 5: return T5.SampleGrad(S5, uv, dx, dy);
    case 6: return T6.SampleGrad(S6, uv, dx, dy);
    default: return T7.SampleGrad(S7, uv, dx, dy);
    }
}

bool compareFn(uint f, int a, int b) {
    switch (f & 7) {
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

int konstVal(uint sel, uint comp) {
    if (sel < 8) return kFrac[sel & 7];
    if (sel >= 12 && sel < 16) return gKonst[(sel - 12) & 3][comp & 3];
    if (sel >= 16) return gKonst[(sel - 16) & 3][((sel - 16) >> 2) & 3];
    return 0;
}

int lerpOp(int a, int b, int c, int d, uint bias, bool sub, uint scale, bool clampOn) {
    a &= 255; b &= 255; c &= 255;
    int cc = c + (c >> 7);
    int l = (a * (256 - cc) + b * cc) >> 8;
    int r = sub ? d - l : d + l;
    r += bias == 1 ? 128 : (bias == 2 ? -128 : 0);
    r = scale == 1 ? r * 2 : (scale == 2 ? r * 4 : (scale == 3 ? (r >= 0 ? r >> 1 : -((-r) >> 1)) : r));
    return clampOn ? clamp(r, 0, 255) : clamp(r, -1024, 1023);
}

bool cmpComposite(uint mode, int3 a, int3 b) {
    uint sz = mode >> 1;
    uint va = uint(a.x), vb = uint(b.x);
    if (sz >= 1) { va |= uint(a.y) << 8; vb |= uint(b.y) << 8; }
    if (sz >= 2) { va |= uint(a.z) << 16; vb |= uint(b.z) << 16; }
    return (mode & 1) ? va == vb : va > vb;
}

// Every lookup below picks from registers by a value that is the same for the whole draw
// (switches and selects). Local arrays indexed at run time would live in scratch memory on many
// GPUs, which made this shader ~15x slower than a flat one on a small integrated GPU.
int comp(int4 v, uint k) { return k == 0 ? v.x : (k == 1 ? v.y : (k == 2 ? v.z : v.w)); }
int4 swz(int4 v, uint4 sw) { return int4(comp(v, sw.x), comp(v, sw.y), comp(v, sw.z), comp(v, sw.w)); }

int3 colorIn(uint k, int4 r0, int4 r1, int4 r2, int4 r3, int4 tex, int4 rc, int3 kc) {
    switch (k) {
    case 0: return r0.rgb;
    case 1: return r0.aaa;
    case 2: return r1.rgb;
    case 3: return r1.aaa;
    case 4: return r2.rgb;
    case 5: return r2.aaa;
    case 6: return r3.rgb;
    case 7: return r3.aaa;
    case 8: return tex.rgb;
    case 9: return tex.aaa;
    case 10: return rc.rgb;
    case 11: return rc.aaa;
    case 12: return int3(255, 255, 255);
    case 13: return int3(128, 128, 128);
    case 14: return kc;
    default: return int3(0, 0, 0);
    }
}

int alphaIn(uint k, int4 r0, int4 r1, int4 r2, int4 r3, int4 tex, int4 rc, int ka) {
    switch (k) {
    case 0: return r0.a;
    case 1: return r1.a;
    case 2: return r2.a;
    case 3: return r3.a;
    case 4: return tex.a;
    case 5: return rc.a;
    case 6: return ka;
    default: return 0;
    }
}

int4 pickReg(uint k, int4 r0, int4 r1, int4 r2, int4 r3) { return k == 0 ? r0 : (k == 1 ? r1 : (k == 2 ? r2 : r3)); }

// Texture coordinate k and its screen derivatives (named members, picked by switch: see above).
struct Grads { float3 x0, y0, x1, y1, x2, y2, x3, y3, x4, y4, x5, y5, x6, y6, x7, y7; };
void pickTc(uint k, V2P i, Grads g, out float3 tc, out float3 gx, out float3 gy) {
    switch (k) {
    case 0: tc = i.t0; gx = g.x0; gy = g.y0; break;
    case 1: tc = i.t1; gx = g.x1; gy = g.y1; break;
    case 2: tc = i.t2; gx = g.x2; gy = g.y2; break;
    case 3: tc = i.t3; gx = g.x3; gy = g.y3; break;
    case 4: tc = i.t4; gx = g.x4; gy = g.y4; break;
    case 5: tc = i.t5; gx = g.x5; gy = g.y5; break;
    case 6: tc = i.t6; gx = g.x6; gy = g.y6; break;
    default: tc = i.t7; gx = g.x7; gy = g.y7; break;
    }
}
// The TEV's fixed-point texel coordinate (1/128 texel) of a projected coordinate.
int2 fixedTc(float3 tc, float2 suScale) {
    float q = tc.z;
    if (abs(q) < 1e-20) q = 1e-20;
    return int2(tc.xy / q * suScale * 128.0);
}

// Indirect texture lookup (GX indirect stage b): the texture's alpha, blue and green are the
// offset's S, T and U.
int3 indSample(uint b, V2P i, Grads g) {
    uint cfg = IND_CFG;
    uint m = (cfg >> (b * 6)) & 7, k = (cfg >> (b * 6 + 3)) & 7;
    float3 tc, gx, gy;
    pickTc(k, i, g, tc, gx, gy);
    float4 mul = gIndMul[b];
    if (mul.z == 0.0) return int3(0, 0, 0);
    uint ss = gInd.y >> (b * 8);
    uint shS = ss & 15, shT = (ss >> 4) & 15;
    int2 c = fixedTc(tc, mul.zw) >> int2(shS, shT);
    float q = tc.z;
    if (abs(q) < 1e-20) q = 1e-20;
    float2 sc = mul.xy / float2(1u << shS, 1u << shT);
    float2 dx = (gx.xy * q - tc.xy * gx.z) / (q * q) * sc, dy = (gy.xy * q - tc.xy * gy.z) / (q * q) * sc;
    int4 raw = int4(round(sampleMap(m, float2(c) / 128.0 * (mul.xy / mul.zw), dx, dy) * 255.0));
    return int3(raw.a, raw.b, raw.g);
}

)HLSL"
// (Split in two: MSVC limits one string literal to 16 KB.)
R"HLSL(PSOut main(V2P i) {
    PSOut o;
    o.depth = saturate(i.pos.z);
#ifdef ZTEX
    o.zout = o.depth;
#endif
    if ((GEN_Z & 0xF) == 1) {
        o.color = float4(gReg[0]) / 255.0;
        return o;
    }
    // Texture-coordinate derivatives, taken outside flow control (for mip selection).
    const float3 dX0 = ddx(i.t0), dY0 = ddy(i.t0), dX1 = ddx(i.t1), dY1 = ddy(i.t1);
    const float3 dX2 = ddx(i.t2), dY2 = ddy(i.t2), dX3 = ddx(i.t3), dY3 = ddy(i.t3);
    const float3 dX4 = ddx(i.t4), dY4 = ddy(i.t4), dX5 = ddx(i.t5), dY5 = ddy(i.t5);
    const float3 dX6 = ddx(i.t6), dY6 = ddy(i.t6), dX7 = ddx(i.t7), dY7 = ddy(i.t7);
    Grads grads;
    grads.x0 = dX0; grads.y0 = dY0; grads.x1 = dX1; grads.y1 = dY1; grads.x2 = dX2; grads.y2 = dY2; grads.x3 = dX3; grads.y3 = dY3;
    grads.x4 = dX4; grads.y4 = dY4; grads.x5 = dX5; grads.y5 = dY5; grads.x6 = dX6; grads.y6 = dY6; grads.x7 = dX7; grads.y7 = dY7;
    int2 tevcoord = int2(0, 0);  // the TEV's texture coordinate, kept for indirect stages that add to it
    int alphabump = 0;
    int4 reg0 = gReg[0], reg1 = gReg[1], reg2 = gReg[2], reg3 = gReg[3];
    const int4 ras0 = clamp(int4(i.c0 + 0.5), 0, 255);
    const int4 ras1 = clamp(int4(i.c1 + 0.5), 0, 255);
    uint lastDest = 0, lastADest = 0;
    int4 lastTex = int4(0, 0, 0, 0);
#ifdef SPEC
    [unroll]
#endif
    for (uint s = 0; s < NUM_STAGES; s++) {
        uint4 ts = STAGE(s);
        uint tref = ts.z;
        uint texmap = tref & 7, texcoord = (tref >> 3) & 7, chan = (tref >> 7) & 7;
        uint ind = tref >> 10;
        int4 tex = int4(255, 255, 255, 255);
        float3 tc, gx, gy;
        pickTc(texcoord, i, grads, tc, gx, gy);
        // Indirect stage: an offset from an indirect texture (through a matrix), coordinate wrapping
        // and adding to the previous stage's coordinate, all in the TEV's fixed point.
        if (ind != 0u) {
            uint bt = ind & 3, fmt = (ind >> 2) & 3, bias = (ind >> 4) & 7, bs = (ind >> 7) & 3, mid = (ind >> 9) & 15;
            uint sw = (ind >> 13) & 7, tw = (ind >> 16) & 7;
            int2 uvF = fixedTc(tc, gTcMul[s].zw);
            int2 trans = int2(0, 0);
            if (bt < ((IND_CFG >> 24) & 7) && (bs != 0u || (mid & 3) != 0u)) {
                int3 it = indSample(bt, i, grads);
                int3 crd = it & (fmt == 0 ? 255 : (fmt == 1 ? 31 : (fmt == 2 ? 15 : 7)));
                int add = fmt == 0 ? -128 : 1;
                if (bias & 1) crd.x += add;
                if (bias & 2) crd.y += add;
                if (bias & 4) crd.z += add;
                if (bs != 0u) alphabump = (bs == 1 ? it.x : (bs == 2 ? it.y : it.z)) & (fmt == 1 ? 224 : (fmt == 2 ? 240 : 248));
                uint mi = mid & 3;
                if (mi != 0u) {
                    int4 r0 = gIndMtx[(mi - 1) * 2], r1 = gIndMtx[(mi - 1) * 2 + 1];
                    if (mid < 4) trans = int2(dot(r0.xyz, crd), dot(r1.xyz, crd)) >> 3;
                    else if (mid < 8) trans = (uvF * crd.xx) >> 8;
                    else trans = (uvF * crd.yy) >> 8;
                    if (r0.w >= 0) trans = trans >> r0.w;
                    else trans = trans << (-r0.w);
                }
            }
            int2 wc;
            wc.x = sw == 0u ? uvF.x : (sw >= 6u ? 0 : (uvF.x & ((256 >> (sw - 1)) * 128 - 1)));
            wc.y = tw == 0u ? uvF.y : (tw >= 6u ? 0 : (uvF.y & ((256 >> (tw - 1)) * 128 - 1)));
            if ((ind >> 20) & 1) tevcoord = tevcoord + wc + trans;
            else tevcoord = wc + trans;
            tevcoord = (tevcoord << 8) >> 8;
        } else if (IND_TRACK && ((tref >> 6) & 1)) {
            tevcoord = fixedTc(tc, gTcMul[s].zw);
        }
        if ((tref >> 6) & 1) {
            float q = tc.z;
            if (abs(q) < 1e-20) q = 1e-20;
            float2 mul = gTcMul[s].xy;
            float2 uv = tc.xy / q * mul;
            if (ind != 0u && gTcMul[s].z != 0.0) uv = float2(tevcoord) / 128.0 * (mul / gTcMul[s].zw);
            float2 duvx = (gx.xy * q - tc.xy * gx.z) / (q * q) * mul;
            float2 duvy = (gy.xy * q - tc.xy * gy.z) / (q * q) * mul;
            int4 raw = int4(round(sampleMap(texmap, uv, duvx, duvy) * 255.0));
            tex = swz(raw, SWAP((ts.y >> 2) & 3));
            lastTex = tex;
        }
        int4 rc = int4(0, 0, 0, 0);
        if (chan <= 1) rc = swz(chan == 0 ? ras0 : ras1, SWAP(ts.y & 3));
        else if (chan == 5) rc = int4(alphabump, alphabump, alphabump, alphabump);
        else if (chan == 6) rc = int4(alphabump, alphabump, alphabump, alphabump) | (alphabump >> 5);
        uint kcs = ts.w & 0x1F, kas = (ts.w >> 8) & 0x1F;
        int3 kc = int3(konstVal(kcs, 0), konstVal(kcs, 1), konstVal(kcs, 2));
        // if/else, not ?: (HLSL evaluates both sides, and with the setup compiled in the unused one
        // would index out of bounds).
        int ka = 0;
        if (kas < 8) ka = kFrac[kas & 7];
        else if (kas >= 16) ka = gKonst[(kas - 16) & 3][((kas - 16) >> 2) & 3];

        uint ce = ts.x, ae = ts.y;
        uint cd = ce & 0xF, ccs = (ce >> 4) & 0xF, cb = (ce >> 8) & 0xF, ca = (ce >> 12) & 0xF;
        uint cbias = (ce >> 16) & 3, cscale = (ce >> 20) & 3;
        bool csub = (ce >> 18) & 1, cclamp = (ce >> 19) & 1;
        int3 A = colorIn(ca, reg0, reg1, reg2, reg3, tex, rc, kc) & 255, B = colorIn(cb, reg0, reg1, reg2, reg3, tex, rc, kc) & 255;
        int3 C = colorIn(ccs, reg0, reg1, reg2, reg3, tex, rc, kc), D = colorIn(cd, reg0, reg1, reg2, reg3, tex, rc, kc);
        int3 outC;
        if (cbias == 3) {
            uint mode = (cscale << 1) | (csub ? 1 : 0);
            int lo = cclamp ? 0 : -1024, hi = cclamp ? 255 : 1023;
            [unroll] for (int k = 0; k < 3; k++) {
                bool ok = mode >= 6 ? ((mode & 1) ? A[k] == B[k] : A[k] > B[k]) : cmpComposite(mode, A, B);
                outC[k] = clamp(D[k] + (ok ? (C[k] & 255) : 0), lo, hi);
            }
        } else {
            [unroll] for (int k = 0; k < 3; k++) outC[k] = lerpOp(A[k], B[k], C[k], D[k], cbias, csub, cscale, cclamp);
        }
        uint ad = (ae >> 4) & 7, ac = (ae >> 7) & 7, ab = (ae >> 10) & 7, aa = (ae >> 13) & 7;
        uint abias = (ae >> 16) & 3, ascale = (ae >> 20) & 3;
        bool asub = (ae >> 18) & 1, aclamp = (ae >> 19) & 1;
        int ia = alphaIn(aa, reg0, reg1, reg2, reg3, tex, rc, ka), ib = alphaIn(ab, reg0, reg1, reg2, reg3, tex, rc, ka);
        int ic = alphaIn(ac, reg0, reg1, reg2, reg3, tex, rc, ka), id = alphaIn(ad, reg0, reg1, reg2, reg3, tex, rc, ka);
        int outA;
        if (abias == 3) {
            uint mode = (ascale << 1) | (asub ? 1 : 0);
            int a = ia & 255, b = ib & 255;
            bool ok = mode >= 6 ? ((mode & 1) ? a == b : a > b) : cmpComposite(mode, A, B);
            outA = clamp(id + (ok ? (ic & 255) : 0), aclamp ? 0 : -1024, aclamp ? 255 : 1023);
        } else {
            outA = lerpOp(ia, ib, ic, id, abias, asub, ascale, aclamp);
        }
        uint cdst = (ce >> 22) & 3, adst = (ae >> 22) & 3;
        if (cdst == 0) reg0.rgb = outC; else if (cdst == 1) reg1.rgb = outC; else if (cdst == 2) reg2.rgb = outC; else reg3.rgb = outC;
        if (adst == 0) reg0.a = outA; else if (adst == 1) reg1.a = outA; else if (adst == 2) reg2.a = outA; else reg3.a = outA;
        lastDest = cdst;
        lastADest = adst;
    }
    // The TEV's output is the low 8 bits of the (10-bit signed) register: an unclamped last stage
    // wraps instead of saturating, which materials rely on (Mario's eyelid alpha test, for one).
    int4 outp = int4(pickReg(lastDest, reg0, reg1, reg2, reg3).rgb & 255, pickReg(lastADest, reg0, reg1, reg2, reg3).a & 255);
    uint at = GEN_Y;
    bool r0 = compareFn((at >> 16) & 7, outp.a, int(at & 0xFF));
    bool r1 = compareFn((at >> 19) & 7, outp.a, int((at >> 8) & 0xFF));
    uint logic = (at >> 22) & 3;
    bool passed = logic == 0 ? (r0 && r1) : (logic == 1 ? (r0 || r1) : (logic == 2 ? (r0 != r1) : (r0 == r1)));
    if (!passed) discard;
    o.color = float4(outp) / 255.0;
    if ((GEN_Z >> 16) & 1) o.color.a = float((GEN_Z >> 8) & 255) / 255.0;  // destination alpha constant
#ifdef ZTEX
    {
        uint ztype = (GEN_Z >> 4) & 3, zop = (GEN_Z >> 6) & 3;
        int zt = ztype == 0 ? lastTex.r : (ztype == 1 ? lastTex.r + lastTex.a * 256 : lastTex.r * 65536 + lastTex.g * 256 + lastTex.b);
        int zr = int(saturate(i.pos.z) * 16777215.0 + 0.5);
        int zf = zop == 2 ? ((zt + int(gGen.w)) & 0xFFFFFF) : ((zr + zt + int(gGen.w)) & 0xFFFFFF);
        o.zout = float(zf) / 16777215.0;
        o.depth = o.zout;
    }
#endif
    return o;
}
)HLSL";


// EFB copy: reads the copy rectangle of the EFB (colour or depth), applies the optional
// 2x2 box filter and converts each pixel exactly as encodeTexture() followed by decodeTexture()
// would, so GPU-resident copies sample like the RAM path.
inline constexpr const char* kCopyVertex = R"HLSL(
float4 main(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
)HLSL";

// The window's 2D layer (menus, the game picture): coloured, textured triangles in window pixels.
inline constexpr const char* kCanvasVertex = R"HLSL(
cbuffer View : register(b0, space1) {
    float4 gView;  // 2 / width, -2 / height
};
struct In {
    float2 pos : TEXCOORD0;
    float4 col : TEXCOORD1;
    float2 uv : TEXCOORD2;
};
struct Out {
    float4 pos : SV_Position;
    float4 col : TEXCOORD0;
    float2 uv : TEXCOORD1;
};
Out main(In i) {
    Out o;
    o.pos = float4(i.pos.x * gView.x - 1.0, i.pos.y * gView.y + 1.0, 0.0, 1.0);
    o.col = i.col;
    o.uv = i.uv;
    return o;
}
)HLSL";

inline constexpr const char* kCanvasPixel = R"HLSL(
#ifdef __spirv__
#define CIS [[vk::combinedImageSampler]]
#else
#define CIS
#endif
CIS Texture2D<float4> T : register(t0, space2);
CIS SamplerState S : register(s0, space2);
cbuffer Scale : register(b0, space3) {
    float4 gScale;  // colour scale
};
float4 main(float4 pos : SV_Position, float4 col : TEXCOORD0, float2 uv : TEXCOORD1) : SV_Target0 {
    float4 c = T.Sample(S, uv) * col;
    c.rgb *= gScale.x;
    return c;
}
)HLSL";

// Peek snapshot at a scaled internal resolution: colour and depth of each EFB pixel's centre, at
// 640x528, so the CPU reads the same amount as without scaling.
inline constexpr const char* kUnscalePixel = R"HLSL(
#ifdef __spirv__
#define CIS [[vk::combinedImageSampler]]
#else
#define CIS
#endif
cbuffer Unscale : register(b0, space3) {
    float4 gScale;  // scale x, scale y, last column, last row (at the internal resolution)
};
CIS Texture2D<float4> EfbC : register(t0, space2);
CIS Texture2D<float4> EfbZ : register(t1, space2);
CIS SamplerState S0 : register(s0, space2);
CIS SamplerState S1 : register(s1, space2);
struct Out {
    float4 c : SV_Target0;
    float z : SV_Target1;
};
Out main(float4 pos : SV_Position) {
    int x = min(int((floor(pos.x) + 0.5) * gScale.x), int(gScale.z));
    int y = min(int((floor(pos.y) + 0.5) * gScale.y), int(gScale.w));
    Out o;
    o.c = EfbC.Load(int3(x, y, 0));
    o.z = EfbZ.Load(int3(x, y, 0)).r;
    return o;
}
)HLSL";

// Depth read-back: the EFB depth buffer (D32, sampled) as R32F, pixel for pixel from (gOff.x, gOff.y)
// on, for CPU reads of the EFB (direct peeks, G2C_EFB_COPY_RAM) now that passes write no R32F copy.
inline constexpr const char* kDepthPixel = R"HLSL(
#ifdef __spirv__
#define CIS [[vk::combinedImageSampler]]
#else
#define CIS
#endif
cbuffer DepthRead : register(b0, space3) {
    int4 gOff;  // where target pixel (0, 0) reads (at the internal resolution)
};
CIS Texture2D<float4> EfbZ : register(t0, space2);
CIS SamplerState S0 : register(s0, space2);
float main(float4 pos : SV_Position) : SV_Target0 {
    return EfbZ.Load(int3(int(pos.x) + gOff.x, int(pos.y) + gOff.y, 0)).r;
}
)HLSL";

inline constexpr const char* kCopyPixel = R"HLSL(
// Vulkan (SDL GPU) binds each texture and its sampler as one combined image sampler.
#ifdef __spirv__
#define CIS [[vk::combinedImageSampler]]
#else
#define CIS
#endif
cbuffer Copy : register(b0, space3) {
    int4 gSrc;   // sx, sy, half, depth source
    uint4 gFmt;  // copy format, force alpha 255, EFB width - 1, EFB height - 1
};
CIS Texture2D<float4> EfbC : register(t0, space2);
CIS Texture2D<float4> EfbZ : register(t1, space2);
CIS SamplerState S0 : register(s0, space2);
CIS SamplerState S1 : register(s1, space2);

int4 px(int x, int y) {
    x = min(gSrc.x + x, int(gFmt.z));  // the EFB's last column and row (at the internal resolution)
    y = min(gSrc.y + y, int(gFmt.w));
    if (gSrc.w != 0) {
        uint z = (uint)round(saturate(EfbZ.Load(int3(x, y, 0)).r) * 16777215.0);
        return int4(z >> 16, (z >> 8) & 255, z & 255, 255);
    }
    return int4(round(EfbC.Load(int3(x, y, 0)) * 255.0));
}
int luma(int4 p) { return min(255, (66 * p.r + 129 * p.g + 25 * p.b + 128) / 256 + 16); }
int x3(int v) { return (v << 5) | (v << 2) | (v >> 1); }
int x4(int v) { return (v << 4) | v; }
int x5(int v) { return (v << 3) | (v >> 2); }
int x6(int v) { return (v << 2) | (v >> 4); }

float4 main(float4 pos : SV_Position) : SV_Target0 {
    int x = int(pos.x), y = int(pos.y);
    int4 c;
    if (gSrc.z != 0) {
        c = (px(x * 2, y * 2) + px(x * 2 + 1, y * 2) + px(x * 2, y * 2 + 1) + px(x * 2 + 1, y * 2 + 1)) / 4;
    } else {
        c = px(x, y);
    }
    uint cf = gFmt.x;
    int4 o;
    if (cf == 0 || cf == 0x100) {            // R4 / I4
        int i = x4(((cf == 0x100) ? luma(c) : c.r) >> 4);
        o = int4(i, i, i, i);
    } else if (cf == 2 || cf == 0x102) {     // RA4 / IA4
        int i = x4(((cf == 0x102) ? luma(c) : c.r) >> 4);
        o = int4(i, i, i, x4(c.a >> 4));
    } else if (cf == 3 || cf == 0x103 || cf == 11 || cf == 12) {  // RA8 / IA8 / RG8 / GB8
        int hi = c.a, lo = (cf == 0x103) ? luma(c) : c.r;
        if (cf == 11) { hi = c.g; lo = c.r; }
        if (cf == 12) { hi = c.b; lo = c.g; }
        o = int4(lo, lo, lo, hi);
    } else if (cf == 4) {                    // RGB565
        o = int4(x5(c.r >> 3), x6(c.g >> 2), x5(c.b >> 3), 255);
    } else if (cf == 5) {                    // RGB5A3
        if (c.a >= 0xE0) o = int4(x5(c.r >> 3), x5(c.g >> 3), x5(c.b >> 3), 255);
        else o = int4(x4(c.r >> 4), x4(c.g >> 4), x4(c.b >> 4), x3(c.a >> 5));
    } else if (cf == 6) {                    // RGBA8
        o = c;
    } else {                                 // R8 family / A8 / G8 / B8 / I8
        int v = cf == 7 ? c.a : cf == 9 ? c.g : cf == 10 ? c.b : cf == 0x101 ? luma(c) : c.r;
        o = int4(v, v, v, v);
    }
    if (gFmt.y != 0) o.a = 255;
    return float4(o) / 255.0;
}
)HLSL";


// GPU XF: transform, lighting, texgen, projection and viewport mapping in the vertex shader
// (a port of GxXform::transform). Per-draw data lives in a storage buffer of 16-byte rows:
//   regs block (58 rows): proj[2] vp[2] ctrl[1] mat[2] amb[2] genHdr[1] genInfo[8] light[40]
//   matrix block: position rows (numPos*3), normal rows (numPos*3), texture rows (numTex*3),
//                 post-texgen rows (numGens*3, when dual-tex is on)
// NTEX (defined by the host) = raw texture coordinates in the vertex (0, 2, 4 or 8).
inline constexpr const char* kVertexXf = R"HLSL(
// SDL storage buffers are raw views (ByteAddressBuffer): rows are read with Load4.
ByteAddressBuffer XF : register(t0, space0);
#ifdef DRAWROW
// DRAWROW: each draw's two header rows sit in the XF data after its blocks; the draw passes the row
// (relative to the pass) as first_instance, which an instance-rate input reads. gPass.x = the pass's
// first row in the buffer.
cbuffer XfPass : register(b0, space1) {
    uint4 gPass;
};
static uint4 gHdr;   // matrix base row, numPos, numTex, post base row
static uint4 gHdr2;  // regs base row
// The draw row comes after the vertex's other inputs: location = TEXCOORD index = 7 + NTEX
// (what buildPipeline uses; DXC numbers SPIR-V inputs in declaration order).
#if NTEX == 0
#define DRAWROW_SEM TEXCOORD7
#elif NTEX == 2
#define DRAWROW_SEM TEXCOORD9
#elif NTEX == 4
#define DRAWROW_SEM TEXCOORD11
#else
#define DRAWROW_SEM TEXCOORD15
#endif
#else
cbuffer Hdr : register(b0, space1) {
    uint4 gHdr;   // matrix base row, numPos, numTex, post base row (relative)
    uint4 gHdr2;  // regs base row
};
#endif
struct VSIn {
    float4 pos4 : TEXCOORD0;
    float4 nrm4 : TEXCOORD1;
    uint4 c0 : TEXCOORD2;
    uint4 c1 : TEXCOORD3;
    uint4 idx : TEXCOORD4;   // position-matrix slot, has normal
    uint4 ti0 : TEXCOORD5;   // texture-matrix slot per texgen 0-3
    uint4 ti1 : TEXCOORD6;   // 4-7
#if NTEX > 0
    float4 x0 : TEXCOORD7;
    float4 x1 : TEXCOORD8;
#endif
#if NTEX > 2
    float4 x2 : TEXCOORD9;
    float4 x3 : TEXCOORD10;
#endif
#if NTEX > 4
    float4 x4 : TEXCOORD11;
    float4 x5 : TEXCOORD12;
    float4 x6 : TEXCOORD13;
    float4 x7 : TEXCOORD14;
#endif
#ifdef DRAWROW
#ifdef __spirv__
    uint drawRow : DRAWROW_SEM;
#define DRAWROW_VAL i.drawRow
#else
    uint4 drawRow4 : DRAWROW_SEM;  // FXC fails (X8000) on a lone uint as the 16th input register
#define DRAWROW_VAL i.drawRow4.x
#endif
#endif
};
struct V2P {
    float4 c0 : TEXCOORD0;
    float4 c1 : TEXCOORD1;
    float3 t0 : TEXCOORD2;
    float3 t1 : TEXCOORD3;
    float3 t2 : TEXCOORD4;
    float3 t3 : TEXCOORD5;
    float3 t4 : TEXCOORD6;
    float3 t5 : TEXCOORD7;
    float3 t6 : TEXCOORD8;
    float3 t7 : TEXCOORD9;
    float4 pos : SV_Position;
    float3 clip : SV_ClipDistance0;
};

float4 R(uint i) { return asfloat(XF.Load4((gHdr2.x + i) * 16)); }
uint4 RU(uint i) { return XF.Load4((gHdr2.x + i) * 16); }
static bool gOob = false;
float4 M(uint i) {
    if (gHdr2.z != 0 && i >= gHdr2.y) gOob = true;  // debug: read past this draw's block
    return asfloat(XF.Load4((gHdr.x + i) * 16));
}

float3 norm3(float3 v) {
    float l = sqrt(dot(v, v));
    return l > 1e-20 ? v / l : v;
}

// a.x + a.y * t + a.z * t * t, leaving out terms whose coefficient is 0. Games leave a light's
// unused direction uninitialised (SMG2 has (4.3, 1.3e27, 0) with angle coefficients (1, 0, 0)):
// t * t then overflows, and if the compiler forms it before multiplying by the zero coefficient
// the term becomes 0 * inf = NaN and the light vanishes (max(0, NaN) is 0). The hardware gives
// a.x there, and so does the CPU path.
float poly2(float3 a, float t) {
    float v = a.x;
    if (a.y != 0.0) v += a.y * t;
    if (a.z != 0.0) v += a.z * t * t;
    return v;
}

float4 lightChan(uint ch, float3 vp, float3 vn, float4 vcol) {
    float4 outc = float4(0, 0, 0, 0);
    uint4 ctrls = RU(4);
    [unroll] for (uint part = 0; part < 2; part++) {
        uint ctrl = ctrls[ch + part * 2];
        float4 mat = (ctrl & 1) ? vcol : R(5 + ch);
        float4 res;
        if (!(ctrl & 2)) {
            res = mat;
        } else {
            float4 lit = (ctrl & 0x40) ? vcol : R(7 + ch);
            uint mask = ((ctrl >> 2) & 0xF) | (((ctrl >> 11) & 0xF) << 4);
            uint diffFn = (ctrl >> 7) & 3;
            bool attnOn = (ctrl >> 9) & 1, spot = (ctrl >> 10) & 1;
            for (uint l = 0; l < 8; l++) {
                if (!(mask & (1u << l))) continue;
                float4 lc = R(18 + l * 5);
                float3 cosA = R(19 + l * 5).xyz, distK = R(20 + l * 5).xyz, lpos = R(21 + l * 5).xyz, ldirL = R(22 + l * 5).xyz;
                float3 ldir = lpos - vp;
                float attn = 1.0;
                if (attnOn && spot) {
                    float d2 = dot(ldir, ldir), d = sqrt(d2);
                    if (d > 1e-20) ldir /= d;
                    float cs = max(0.0, dot(ldir, ldirL));
                    float num = max(0.0, poly2(cosA, cs));
                    float den = poly2(distK, d);
                    attn = den != 0.0 ? num / den : 0.0;
                } else if (attnOn) {
                    ldir = norm3(lpos);
                    float a = dot(vn, ldir) >= 0.0 ? max(0.0, dot(vn, ldirL)) : 0.0;
                    float num = max(0.0, poly2(cosA, a));
                    float den = poly2(distK, a);
                    attn = den != 0.0 ? num / den : 0.0;
                } else {
                    ldir = norm3(ldir);
                }
                float diff = 1.0;
                if (diffFn == 1) diff = dot(vn, ldir);
                else if (diffFn == 2) diff = max(0.0, dot(vn, ldir));
                lit += (attn * diff) * lc;
            }
            res = mat * clamp(lit, 0.0, 255.0) / 255.0;
        }
        if (part == 0) outc.rgb = res.rgb;
        else outc.a = res.a;
    }
    return outc;
}

V2P main(VSIn i) {
    V2P o;
#ifdef DRAWROW
    gHdr = XF.Load4((gPass.x + DRAWROW_VAL) * 16) + uint4(gPass.x, 0, 0, 0);
    gHdr2 = XF.Load4((gPass.x + DRAWROW_VAL + 1) * 16) + uint4(gPass.x, 0, 0, 0);
#endif
    float3 ipos = i.pos4.xyz, inrm = i.nrm4.xyz;
    uint ps = i.idx.x, numPos = gHdr.y;
    float4 m0 = M(ps * 3), m1 = M(ps * 3 + 1), m2 = M(ps * 3 + 2);
    // `precise`: identical position/depth in every shader variant (multi-pass effects compare
    // depth with EQUAL across draws that use different variants).
    precise float3 view = float3(m0.x * ipos.x + m0.y * ipos.y + m0.z * ipos.z + m0.w,
                         m1.x * ipos.x + m1.y * ipos.y + m1.z * ipos.z + m1.w,
                         m2.x * ipos.x + m2.y * ipos.y + m2.z * ipos.z + m2.w);
    float3 nrm = float3(0, 0, 1);
    if (i.idx.y != 0) {
        uint nb = numPos * 3 + ps * 3;
        float3 n0 = M(nb).xyz, n1 = M(nb + 1).xyz, n2 = M(nb + 2).xyz;
        nrm = norm3(float3(n0.x * inrm.x + n0.y * inrm.y + n0.z * inrm.z,
                           n1.x * inrm.x + n1.y * inrm.y + n1.z * inrm.z,
                           n2.x * inrm.x + n2.y * inrm.y + n2.z * inrm.z));
    }
    float4 p0 = R(0), p1 = R(1);
    precise float4 c;
    if (p1.z == 0.0) {
        c = float4(p0.x * view.x + p0.y * view.z, p0.z * view.y + p0.w * view.z, p1.x * view.z + p1.y, -view.z);
    } else {
        c = float4(p0.x * view.x + p0.y, p0.z * view.y + p0.w, p1.x * view.z + p1.y, 1.0);
    }
    o.c0 = lightChan(0, view, nrm, float4(i.c0));
    o.c1 = lightChan(1, view, nrm, float4(i.c1));

    float2 rawTex[8] = {float2(0, 0), float2(0, 0), float2(0, 0), float2(0, 0), float2(0, 0), float2(0, 0), float2(0, 0), float2(0, 0)};
#if NTEX > 0
    rawTex[0] = i.x0.xy; rawTex[1] = i.x1.xy;
#endif
#if NTEX > 2
    rawTex[2] = i.x2.xy; rawTex[3] = i.x3.xy;
#endif
#if NTEX > 4
    rawTex[4] = i.x4.xy; rawTex[5] = i.x5.xy; rawTex[6] = i.x6.xy; rawTex[7] = i.x7.xy;
#endif
    uint tslot[8] = {i.ti0.x, i.ti0.y, i.ti0.z, i.ti0.w, i.ti1.x, i.ti1.y, i.ti1.z, i.ti1.w};
    uint4 genHdr = RU(9);
    uint numGens = genHdr.x;
    bool dual = genHdr.y != 0;
    float3 tc[8];
    [unroll] for (uint g = 0; g < 8; g++) {
        tc[g] = float3(0, 0, 1);
        if (g >= numGens) continue;
        uint4 gi = RU(10 + g);
        uint info = gi.x;
        bool stq = (info >> 1) & 1, ab11 = !((info >> 2) & 1);
        uint type = (info >> 4) & 7, row = (info >> 7) & 31, srcGen = (info >> 12) & 7;
        float4 src = float4(0, 0, 1, 1);
        if (row == 0) src.xyz = ipos;
        else if (row == 1) src.xyz = i.idx.y != 0 ? inrm : float3(0, 0, 1);  // (untransformed, as the XF's texgen takes it)
        else if (row >= 5 && row <= 12) src.xy = rawTex[row - 5];
        if (ab11) src.z = 1.0;
        if (type == 0) {
            uint tb = numPos * 6 + tslot[g] * 3;
            float4 t0 = M(tb), t1 = M(tb + 1), t2 = M(tb + 2);
            tc[g].x = t0.x * src.x + t0.y * src.y + t0.z * src.z + t0.w * src.w;
            tc[g].y = t1.x * src.x + t1.y * src.y + t1.z * src.z + t1.w * src.w;
            tc[g].z = stq ? (t2.x * src.x + t2.y * src.y + t2.z * src.z + t2.w * src.w) : 1.0;
        } else if (type == 1) {
            [unroll] for (uint k = 0; k < 8; k++) {
                if (k == srcGen && k < g) tc[g] = tc[k];
            }
        } else {
            tc[g].x = o.c0.x / 255.0;
            tc[g].y = o.c0.y / 255.0;
        }
        if (dual) {
            float3 vin = tc[g];
            if ((gi.y >> 8) & 1) vin = norm3(vin);
            uint pb = gHdr.w + g * 3;
            float4 q0 = M(pb), q1 = M(pb + 1), q2 = M(pb + 2);
            tc[g] = float3(q0.x * vin.x + q0.y * vin.y + q0.z * vin.z + q0.w,
                           q1.x * vin.x + q1.y * vin.y + q1.z * vin.z + q1.w,
                           q2.x * vin.x + q2.y * vin.y + q2.z * vin.z + q2.w);
        }
    }
    if (gOob) { o.c0 = float4(255, 0, 255, 255); o.c1 = o.c0; }
    o.t0 = tc[0]; o.t1 = tc[1]; o.t2 = tc[2]; o.t3 = tc[3];
    o.t4 = tc[4]; o.t5 = tc[5]; o.t6 = tc[6]; o.t7 = tc[7];

    float4 vp0 = R(2), vp1 = R(3);  // sx sy sz ox | oy oz offX offY
    precise float w = c.w;
    precise float4 opos = float4((c.x * vp0.x + (vp0.w - vp1.z) * w) / 320.0 - w,
                   w - (c.y * vp0.y + (vp1.x - vp1.w) * w) / 264.0,
                   (c.z * vp0.z + vp1.y * w) / 16777215.0,
                   w);
    o.pos = opos;
    if (gOob) o.pos = float4(0, 0, 0, -1);  // debug: drop vertices that read outside their block
    float clipDepth = c.z * (1.0 - 1e-7);
    // GX depth clipping (-w <= z <= 0), plus w >= 1e-7: vertices on the camera plane would
    // otherwise divide by zero (the CPU path clamps w to the same bound).
    o.clip = float3(clipDepth + c.w, -clipDepth, c.w - 1e-7);
    return o;
}
)HLSL";

}  // namespace g2c::gpu_shaders
