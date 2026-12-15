#include "item_icons.hpp"

#include "disc_archive.hpp"
#include "gx/texture.hpp"

#include <algorithm>
#include <array>
#include <cctype>
#include <cmath>
#include <cstring>
#include <map>

// A J3D model (.bdl / .bmd) is read far enough to draw it in its bind pose: the joints (JNT1, laid out by
// INF1's tree), the vertex arrays (VTX1), the triangles (SHP1, with each packet's matrices through DRW1),
// and for each material (MAT3) its first TEV stage's texture (TEX1), its colour channel and its texture
// coordinate source. The TEV is taken as "texture times colour", which is what the item models use;
// skinned vertices are already in the bind pose, so only rigid ones are moved by their joint.

namespace g2c {

namespace {

namespace fs = std::filesystem;

struct Mtx {
    float m[3][4] = {{1, 0, 0, 0}, {0, 1, 0, 0}, {0, 0, 1, 0}};
    Mtx operator*(const Mtx& b) const {
        Mtx r;
        for (int i = 0; i < 3; i++)
            for (int j = 0; j < 4; j++) r.m[i][j] = m[i][0] * b.m[0][j] + m[i][1] * b.m[1][j] + m[i][2] * b.m[2][j] + (j == 3 ? m[i][3] : 0.0f);
        return r;
    }
};
struct V3 {
    float x = 0, y = 0, z = 0;
};
V3 xform(const Mtx& a, V3 v) { return {a.m[0][0] * v.x + a.m[0][1] * v.y + a.m[0][2] * v.z + a.m[0][3], a.m[1][0] * v.x + a.m[1][1] * v.y + a.m[1][2] * v.z + a.m[1][3], a.m[2][0] * v.x + a.m[2][1] * v.y + a.m[2][2] * v.z + a.m[2][3]}; }
V3 rot(const Mtx& a, V3 v) { return {a.m[0][0] * v.x + a.m[0][1] * v.y + a.m[0][2] * v.z, a.m[1][0] * v.x + a.m[1][1] * v.y + a.m[1][2] * v.z, a.m[2][0] * v.x + a.m[2][1] * v.y + a.m[2][2] * v.z}; }
V3 norm(V3 v) {
    const float l = std::sqrt(v.x * v.x + v.y * v.y + v.z * v.z);
    return l > 1e-12f ? V3{v.x / l, v.y / l, v.z / l} : V3{0, 0, 1};
}
float rdF(const u8* p) {
    const u32 v = rdBe32(p);
    float f;
    std::memcpy(&f, &v, 4);
    return f;
}

struct Texture {
    int w = 0, h = 0, wrapS = 1, wrapT = 1;
    std::string name;
    std::vector<u32> px;
    u32 sample(float u, float v) const {
        auto wrap = [](float t, int n, int mode) {
            int i = static_cast<int>(std::floor(t * n));
            if (mode == 0) return std::clamp(i, 0, n - 1);
            if (mode == 2) {
                const int p = ((i % (2 * n)) + 2 * n) % (2 * n);
                return p < n ? p : 2 * n - 1 - p;
            }
            return ((i % n) + n) % n;
        };
        return px[static_cast<std::size_t>(wrap(v, h, wrapT)) * w + wrap(u, w, wrapS)];
    }
};

struct Rgbaf {
    float r = 0, g = 0, b = 0, a = 0;
};
Rgbaf rgbaf(u32 p) { return {chR(p) / 255.0f, chG(p) / 255.0f, chB(p) / 255.0f, chA(p) / 255.0f}; }

struct Stage {
    int coord = 0xFF, map = 0xFF, chan = 0xFF;
    u8 c[10] = {}, a[9] = {};  // TEV colour: a b c d op bias scale clamp reg; alpha the same
    int kc = 0x0C, ka = 0x1C;  // konst selections
    int rasSwap = 0, texSwap = 0;  // swap tables for the rasterised colour and the texture
};
struct TexGen {
    int src = 4, mtx = 60;  // GX texgen source (1: normal; 4..11: TEX0..7) and matrix (60: identity)
};
struct TexMtx {
    float cu = 0.5f, cv = 0.5f, su = 1, sv = 1, tu = 0, tv = 0;
};
struct Material {
    std::vector<Stage> stages;
    TexGen gens[8];
    TexMtx mtx[10];
    int maps[8] = {-1, -1, -1, -1, -1, -1, -1, -1};  // TEX1 index for each texture map
    Rgbaf reg[4], konst[4];                              // TEV registers C0..C2 and PREV, konst colours
    Rgbaf matColor{1, 1, 1, 1}, ambColor{0, 0, 0, 0};
    bool lit = false, vtxColor = false, litA = false, vtxAlpha = false;
    int cmp0 = 7, ref0 = 0, cmpOp = 0, cmp1 = 7, ref1 = 0;  // alpha compare (7: always)
    bool blend = false, zWrite = true;
    std::string name;
    bool mirror = false;  // a stage reads IndDummy: the game puts the screen behind there (a chrome reflection)
    u8 swap[4][4] = {{0, 1, 2, 3}, {0, 1, 2, 3}, {0, 1, 2, 3}, {0, 1, 2, 3}};  // channel selections (R, G, B, A) of each swap table
};

struct Vert {
    V3 p, n;
    float u[3] = {}, v[3] = {};
    u32 c = 0xFFFFFFFFu;
};
struct Tri {
    Vert v[3];
    int mat = -1;
};

struct Model {
    std::vector<Tri> tris;
    std::vector<Material> mats;
    std::vector<Texture> texs;
};

struct Section {
    const u8* p = nullptr;
    std::size_t size = 0;
};

bool readModel(const u8* d, std::size_t size, Model& out, std::string& why) {
    if (size < 0x20 || std::memcmp(d, "J3D2", 4) != 0) return why = "not a J3D model", false;
    std::map<std::string, Section> sec;
    for (std::size_t o = 0x20; o + 8 <= size;) {
        const u32 len = rdBe32(d + o + 4);
        if (len < 8 || o + len > size) break;
        sec[std::string(reinterpret_cast<const char*>(d + o), 4)] = {d + o, len};
        o += len;
    }
    for (const char* need : {"INF1", "VTX1", "DRW1", "JNT1", "SHP1", "MAT3"})
        if (!sec.count(need)) return why = std::string("no ") + need, false;
    const u8* inf = sec["INF1"].p;
    const u8* vtx = sec["VTX1"].p;
    const u8* drw = sec["DRW1"].p;
    const u8* jnt = sec["JNT1"].p;
    const u8* shp = sec["SHP1"].p;
    const u8* mat = sec["MAT3"].p;

    // Joints: local matrices, then world matrices down INF1's tree (with each shape's material).
    const int jointCount = rdBe16(jnt + 8);
    const u8* jointData = jnt + rdBe32(jnt + 0x0C);
    const u8* jointRemap = jnt + rdBe32(jnt + 0x10);
    std::vector<Mtx> local(jointCount), world(jointCount);
    for (int j = 0; j < jointCount; j++) {
        const u8* e = jointData + rdBe16(jointRemap + j * 2) * 0x40;
        const float sx = rdF(e + 4), sy = rdF(e + 8), sz = rdF(e + 12);
        const float k = 3.14159265f / 32768.0f;
        const float rx = static_cast<s16>(rdBe16(e + 16)) * k, ry = static_cast<s16>(rdBe16(e + 18)) * k, rz = static_cast<s16>(rdBe16(e + 20)) * k;
        const float cx = std::cos(rx), snx = std::sin(rx), cy = std::cos(ry), sny = std::sin(ry), cz = std::cos(rz), snz = std::sin(rz);
        Mtx& m = local[j];  // T * Rz * Ry * Rx * S
        m.m[0][0] = cy * cz * sx, m.m[0][1] = (snx * sny * cz - cx * snz) * sy, m.m[0][2] = (cx * sny * cz + snx * snz) * sz, m.m[0][3] = rdF(e + 24);
        m.m[1][0] = cy * snz * sx, m.m[1][1] = (snx * sny * snz + cx * cz) * sy, m.m[1][2] = (cx * sny * snz - snx * cz) * sz, m.m[1][3] = rdF(e + 28);
        m.m[2][0] = -sny * sx, m.m[2][1] = snx * cy * sy, m.m[2][2] = cx * cy * sz, m.m[2][3] = rdF(e + 32);
    }
    std::map<int, int> shapeMat;
    {
        std::vector<int> stack;
        int lastJoint = -1, curMat = -1;
        for (const u8* n = inf + rdBe32(inf + 0x14); n + 4 <= inf + sec["INF1"].size; n += 4) {
            const int type = rdBe16(n), idx = rdBe16(n + 2);
            if (type == 0) break;
            if (type == 1) stack.push_back(lastJoint);
            else if (type == 2) { if (!stack.empty()) lastJoint = stack.back(), stack.pop_back(); }
            else if (type == 0x10 && idx < jointCount) {
                const int parent = stack.empty() ? -1 : stack.back();
                world[idx] = parent >= 0 ? world[parent] * local[idx] : local[idx];
                lastJoint = idx;
            } else if (type == 0x11) curMat = idx;
            else if (type == 0x12) shapeMat[idx] = curMat;
        }
    }
    // DRW1: rigid entries take their joint's matrix; skinned ones are already in the bind pose.
    const int drwCount = rdBe16(drw + 8);
    const u8* drwWeighted = drw + rdBe32(drw + 0x0C);
    const u8* drwIndex = drw + rdBe32(drw + 0x10);
    auto drwMtx = [&](int i) {
        if (i < 0 || i >= drwCount || drwWeighted[i]) return Mtx{};
        const int j = rdBe16(drwIndex + i * 2);
        return j < jointCount ? world[j] : Mtx{};
    };

    // VTX1: the attribute formats and arrays.
    struct Arr {
        const u8* data = nullptr;
        int count = 0, type = 0, frac = 0;
    };
    std::array<Arr, 32> arr{};
    const std::size_t vtxSize = sec["VTX1"].size;
    const u32 offs[13] = {rdBe32(vtx + 0x0C), rdBe32(vtx + 0x10), rdBe32(vtx + 0x14), rdBe32(vtx + 0x18), rdBe32(vtx + 0x1C), rdBe32(vtx + 0x20), rdBe32(vtx + 0x24),
                          rdBe32(vtx + 0x28), rdBe32(vtx + 0x2C), rdBe32(vtx + 0x30), rdBe32(vtx + 0x34), rdBe32(vtx + 0x38), rdBe32(vtx + 0x3C)};
    for (const u8* f = vtx + rdBe32(vtx + 8); f + 16 <= vtx + vtxSize; f += 16) {
        const u32 attr = rdBe32(f);
        if (attr == 0xFF) break;
        const int slot = attr == 9 ? 0 : attr == 10 ? 1 : attr == 25 ? 2 : attr == 11 ? 3 : attr == 12 ? 4 : attr >= 13 && attr <= 20 ? 5 + static_cast<int>(attr - 13) : -1;
        if (slot < 0 || !offs[slot] || attr >= arr.size()) continue;
        arr[attr].data = vtx + offs[slot];
        arr[attr].type = static_cast<int>(rdBe32(f + 8)), arr[attr].frac = f[12];
    }
    auto comp = [](const Arr& a, std::size_t i) -> float {
        const float s = 1.0f / static_cast<float>(1 << a.frac);
        switch (a.type) {
        case 0: return a.data[i] * s;
        case 1: return static_cast<s8>(a.data[i]) * s;
        case 2: return rdBe16(a.data + i * 2) * s;
        case 3: return static_cast<s16>(rdBe16(a.data + i * 2)) * s;
        default: return rdF(a.data + i * 4);
        }
    };
    auto color = [](const Arr& a, std::size_t i) -> u32 {
        const u8* p = a.data;
        switch (a.type) {
        case 0: { const u16 v = rdBe16(p + i * 2); return packRgba(((v >> 11) & 31) * 255 / 31, ((v >> 5) & 63) * 255 / 63, (v & 31) * 255 / 31, 255); }
        case 1: return packRgba(p[i * 3], p[i * 3 + 1], p[i * 3 + 2], 255);
        case 2: return packRgba(p[i * 4], p[i * 4 + 1], p[i * 4 + 2], 255);
        case 3: { const u16 v = rdBe16(p + i * 2); return packRgba((v >> 12) * 17, ((v >> 8) & 15) * 17, ((v >> 4) & 15) * 17, (v & 15) * 17); }
        case 4: { const u32 v = (u32(p[i * 3]) << 16) | (u32(p[i * 3 + 1]) << 8) | p[i * 3 + 2]; return packRgba((v >> 18) * 255 / 63, ((v >> 12) & 63) * 255 / 63, ((v >> 6) & 63) * 255 / 63, (v & 63) * 255 / 63); }
        default: return packRgba(p[i * 4], p[i * 4 + 1], p[i * 4 + 2], p[i * 4 + 3]);
        }
    };

    // MAT3: everything the TEV needs, for each material.
    {
        const int count = rdBe16(mat + 8);
        auto off = [&](int i) { return rdBe32(mat + 0x0C + i * 4); };
        const u8* init = mat + off(0);
        const u8* remap = mat + off(1);
        auto s10 = [](const u8* q) { return Rgbaf{static_cast<s16>(rdBe16(q)) / 255.0f, static_cast<s16>(rdBe16(q + 2)) / 255.0f, static_cast<s16>(rdBe16(q + 4)) / 255.0f, static_cast<s16>(rdBe16(q + 6)) / 255.0f}; };
        auto rgba = [](const u8* q) { return Rgbaf{q[0] / 255.0f, q[1] / 255.0f, q[2] / 255.0f, q[3] / 255.0f}; };
        out.mats.resize(count);
        for (int i = 0; i < count; i++) {
            const u8* e = init + rdBe16(remap + i * 2) * 0x14C;
            Material& m = out.mats[i];
            if (off(2)) {  // its name, for the register animation
                const u8* names = mat + off(2);
                if (i < rdBe16(names)) m.name = reinterpret_cast<const char*>(names + rdBe16(names + 4 + i * 4 + 2));
            }
            if (const u16 c = rdBe16(e + 0x08); c != 0xFFFF && off(5)) m.matColor = rgba(mat + off(5) + c * 4);
            if (const u16 c = rdBe16(e + 0x14); c != 0xFFFF && off(8)) m.ambColor = rgba(mat + off(8) + c * 4);
            if (const u16 c = rdBe16(e + 0x0C); c != 0xFFFF && off(7)) m.lit = (mat + off(7) + c * 8)[0] != 0, m.vtxColor = (mat + off(7) + c * 8)[1] == 1;
            if (const u16 c = rdBe16(e + 0x0E); c != 0xFFFF && off(7)) m.litA = (mat + off(7) + c * 8)[0] != 0, m.vtxAlpha = (mat + off(7) + c * 8)[1] == 1;
            for (int k = 0; k < 8; k++)
                if (const u16 g = rdBe16(e + 0x28 + k * 2); g != 0xFFFF && off(11)) m.gens[k] = {(mat + off(11) + g * 4)[1], (mat + off(11) + g * 4)[2]};
            for (int k = 0; k < 10; k++)
                if (const u16 t = rdBe16(e + 0x48 + k * 2); t != 0xFFFF && off(13)) {
                    const u8* q = mat + off(13) + t * 0x64;
                    m.mtx[k] = {rdF(q + 4), rdF(q + 8), rdF(q + 0x10), rdF(q + 0x14), rdF(q + 0x1C), rdF(q + 0x20)};
                }
            for (int k = 0; k < 8; k++)
                if (const u16 t = rdBe16(e + 0x84 + k * 2); t != 0xFFFF && off(15)) m.maps[k] = rdBe16(mat + off(15) + t * 2);
            for (int k = 0; k < 4; k++) {
                if (const u16 t = rdBe16(e + 0xDC + k * 2); t != 0xFFFF && off(17)) m.reg[k] = s10(mat + off(17) + t * 8);
                if (const u16 t = rdBe16(e + 0x94 + k * 2); t != 0xFFFF && off(18)) m.konst[k] = rgba(mat + off(18) + t * 4);
            }
            const int stages = e[4] != 0xFF && off(19) ? (mat + off(19))[e[4]] : 1;
            for (int k = 0; k < stages && k < 16; k++) {
                Stage st;
                if (const u16 o = rdBe16(e + 0xBC + k * 2); o != 0xFFFF && off(16)) st.coord = (mat + off(16) + o * 4)[0], st.map = (mat + off(16) + o * 4)[1], st.chan = (mat + off(16) + o * 4)[2];
                const u16 t = rdBe16(e + 0xE4 + k * 2);
                if (t == 0xFFFF || !off(20)) break;
                const u8* q = mat + off(20) + t * 20;
                std::memcpy(st.c, q + 1, 9), std::memcpy(st.a, q + 10, 9);
                st.kc = e[0x9C + k], st.ka = e[0xAC + k];
                if (const u16 sw = rdBe16(e + 0x104 + k * 2); sw != 0xFFFF && off(21)) st.rasSwap = (mat + off(21) + sw * 4)[0] & 3, st.texSwap = (mat + off(21) + sw * 4)[1] & 3;
                m.stages.push_back(st);
            }
            for (int k = 0; k < 4; k++)
                if (const u16 t = rdBe16(e + 0x124 + k * 2); t != 0xFFFF && off(22)) std::memcpy(m.swap[k], mat + off(22) + t * 4, 4);
            if (const u16 t = rdBe16(e + 0x146); t != 0xFFFF && off(24)) {
                const u8* q = mat + off(24) + t * 8;
                m.cmp0 = q[0], m.ref0 = q[1], m.cmpOp = q[2], m.cmp1 = q[3], m.ref1 = q[4];
            }
            if (const u16 t = rdBe16(e + 0x148); t != 0xFFFF && off(25)) m.blend = (mat + off(25) + t * 4)[0] == 1;
            if (e[6] != 0xFF && off(26)) m.zWrite = (mat + off(26) + e[6] * 4)[2] != 0;
        }
    }
    // TEX1
    if (sec.count("TEX1")) {
        const u8* tex = sec["TEX1"].p;
        const int count = rdBe16(tex + 8);
        out.texs.resize(count);
        for (int i = 0; i < count; i++) {
            const u8* h = tex + rdBe32(tex + 0x0C) + i * 0x20;
            Texture& t = out.texs[i];
            if (const u32 no = rdBe32(tex + 0x10); no && i < rdBe16(tex + no)) t.name = reinterpret_cast<const char*>(tex + no + rdBe16(tex + no + 4 + i * 4 + 2));
            t.w = rdBe16(h + 2), t.h = rdBe16(h + 4), t.wrapS = h[6], t.wrapT = h[7];
            const u32 fmt = h[0];
            const u8* pal = rdBe16(h + 0x0A) ? h + rdBe32(h + 0x0C) : nullptr;
            if (t.w <= 0 || t.h <= 0) continue;
            decodeTextureBytes(h + rdBe32(h + 0x1C), textureByteSize(t.w, t.h, fmt), t.w, t.h, fmt, pal, h[9], t.px);
            if (t.px.size() != static_cast<std::size_t>(t.w) * t.h) t.px.assign(static_cast<std::size_t>(t.w) * t.h, 0xFFFFFFFFu);
        }
    }

    // SHP1: the triangles.
    const int shapeCount = rdBe16(shp + 8);
    const u8* shapes = shp + rdBe32(shp + 0x0C);
    const u8* shapeRemap = shp + rdBe32(shp + 0x10);
    const u8* attribs = shp + rdBe32(shp + 0x18);
    const u8* mtxTable = shp + rdBe32(shp + 0x1C);
    const u8* prims = shp + rdBe32(shp + 0x20);
    const u8* mtxData = shp + rdBe32(shp + 0x24);
    const u8* packets = shp + rdBe32(shp + 0x28);
    for (int si = 0; si < shapeCount; si++) {
        const u8* s = shapes + rdBe16(shapeRemap + si * 2) * 0x28;
        const int packetCount = rdBe16(s + 2), firstMtx = rdBe16(s + 6), firstPacket = rdBe16(s + 8);
        std::vector<std::pair<u32, u32>> al;
        for (const u8* a = attribs + rdBe16(s + 4); rdBe32(a) != 0xFF; a += 8) al.push_back({rdBe32(a), rdBe32(a + 4)});
        const int matIndex = shapeMat.count(si) ? shapeMat[si] : -1;
        std::vector<int> slots(10, 0);
        for (int pk = 0; pk < packetCount; pk++) {
            const u8* md = mtxData + (firstMtx + pk) * 8;
            const int mcount = rdBe16(md + 2);
            const u32 mfirst = rdBe32(md + 4);
            if (static_cast<int>(slots.size()) < mcount) slots.resize(mcount, 0);
            for (int k = 0; k < mcount; k++)
                if (const u16 v = rdBe16(mtxTable + (mfirst + k) * 2); v != 0xFFFF) slots[k] = v;
            const u8* loc = packets + (firstPacket + pk) * 8;
            const u8* p = prims + rdBe32(loc + 4);
            const u8* end = p + rdBe32(loc);
            while (p < end) {
                const u8 op = *p;
                if (op != 0x90 && op != 0x98 && op != 0xA0) break;
                const int n = rdBe16(p + 1);
                p += 3;
                std::vector<Vert> vs(n);
                for (int vi = 0; vi < n; vi++) {
                    int slot = 0;
                    Vert& v = vs[vi];
                    u32 pi = 0, ni = ~0u, ci = ~0u, ti[3] = {~0u, ~0u, ~0u};
                    for (const auto& [attr, type] : al) {
                        u32 val = 0;
                        if (type == 1) val = *p++;
                        else if (type == 2) val = *p++;
                        else if (type == 3) val = rdBe16(p), p += 2;
                        if (attr == 0) slot = static_cast<int>(val / 3);
                        else if (attr == 9) pi = val;
                        else if (attr == 10) ni = val;
                        else if (attr == 11) ci = val;
                        else if (attr >= 13 && attr <= 15) ti[attr - 13] = val;
                    }
                    const Mtx m = drwMtx(slot < static_cast<int>(slots.size()) ? slots[slot] : 0);
                    if (arr[9].data) v.p = xform(m, {comp(arr[9], pi * 3), comp(arr[9], pi * 3 + 1), comp(arr[9], pi * 3 + 2)});
                    if (arr[10].data && ni != ~0u) v.n = norm(rot(m, {comp(arr[10], ni * 3), comp(arr[10], ni * 3 + 1), comp(arr[10], ni * 3 + 2)}));
                    if (arr[11].data && ci != ~0u) v.c = color(arr[11], ci);
                    for (int k = 0; k < 3; k++)
                        if (arr[13 + k].data && ti[k] != ~0u) v.u[k] = comp(arr[13 + k], ti[k] * 2), v.v[k] = comp(arr[13 + k], ti[k] * 2 + 1);
                }
                auto add = [&](int a, int b, int c) { out.tris.push_back({{vs[a], vs[b], vs[c]}, matIndex}); };
                if (op == 0x90) for (int i = 0; i + 2 < n; i += 3) add(i, i + 1, i + 2);
                else if (op == 0x98) for (int i = 0; i + 2 < n; i++) i % 2 ? add(i + 1, i, i + 2) : add(i, i + 1, i + 2);
                else for (int i = 1; i + 1 < n; i++) add(0, i, i + 1);
            }
        }
    }
    if (out.tris.empty()) return why = "no triangles", false;
    return true;
}

// A register colour animation (.brk, TRK1): its first frame's colour and konst registers, put into the
// materials it names (the game animates some items' colours: the Cloud Flower's cloud, the Rainbow Star).
void applyBrkFrame(const u8* d, std::size_t size, Model& model, int frame) {
    if (size < 0x20 + 0x58 || std::memcmp(d + 4, "brk1", 4) != 0 || std::memcmp(d + 0x20, "TRK1", 4) != 0) return;
    const u8* t = d + 0x20;
    auto o = [&](int k) { return t + rdBe32(t + 0x20 + k * 4); };  // 0 reg table, 1 konst table, 2/3 remaps, 4/5 names, 6..9 reg RGBA, 10..13 konst RGBA
    for (int kind = 0; kind < 2; kind++) {
        const int count = rdBe16(t + 0x0C + kind * 2);
        const u8* table = o(kind);
        const u8* names = o(4 + kind);
        for (int i = 0; i < count && i < rdBe16(names); i++) {
            const std::string name = reinterpret_cast<const char*>(names + rdBe16(names + 4 + i * 4 + 2));
            const u8* e = table + i * 28;
            float ch[4];
            for (int c = 0; c < 4; c++) {
                const int n = rdBe16(e + c * 6), idx = rdBe16(e + c * 6 + 2), stride = rdBe16(e + c * 6 + 4) ? 4 : 3;
                const u8* vals = o(6 + kind * 4 + c);
                auto at = [&](int k) { return static_cast<s16>(rdBe16(vals + (idx + k) * 2)); };
                // one value, or the last key at or before the frame (keys: time, value, tangent(s))
                int v = n <= 1 ? at(0) : at(1);
                for (int k = 0; n > 1 && k < n; k++)
                    if (at(k * stride) <= frame) v = at(k * stride + 1);
                ch[c] = v / 255.0f;
            }
            const int reg = e[24] & 3;
            for (Material& m : model.mats)
                if (m.name == name) (kind == 0 ? m.reg[reg] : m.konst[reg]) = {ch[0], ch[1], ch[2], ch[3]};
        }
    }
}

// Hue in degrees, saturation and value of a pixel.
void hsv(u32 px, float& h, float& s, float& v) {
    const float r = chR(px) / 255.0f, g = chG(px) / 255.0f, b = chB(px) / 255.0f;
    const float mx = std::max({r, g, b}), mn = std::min({r, g, b}), d = mx - mn;
    v = mx, s = mx > 0 ? d / mx : 0;
    h = d <= 0 ? 0 : mx == r ? 60 * std::fmod((g - b) / d + 6, 6.0f) : mx == g ? 60 * ((b - r) / d + 2) : 60 * ((r - g) / d + 4);
}
u32 fromHsv(float h, float s, float v, u32 a) {
    const float c = v * s, x = c * (1 - std::fabs(std::fmod(h / 60, 2.0f) - 1)), m = v - c;
    float r = 0, g = 0, b = 0;
    if (h < 60) r = c, g = x; else if (h < 120) r = x, g = c; else if (h < 180) g = c, b = x;
    else if (h < 240) g = x, b = c; else if (h < 300) r = x, b = c; else r = c, b = x;
    return packRgba(static_cast<u32>((r + m) * 255), static_cast<u32>((g + m) * 255), static_cast<u32>((b + m) * 255), a);
}
u32 tintPixel(u32 px, int tint) {
    float h, s, v;
    hsv(px, h, s, v);
    if (s < 0.3f) return px;
    if (tint == 1 && (h < 70 || h > 320)) return fromHsv(185 + std::min(h < 70 ? h : 0.0f, 60.0f) * 0.25f, s * 0.75f, std::min(1.0f, v * 1.05f), chA(px));
    return px;
}

}  // namespace

ItemIcon renderItemIcon(const fs::path& discFiles, const std::string& archive, int size, int tint, std::string* log) {
    ItemIcon icon;
    if (log) log->clear();
    DiscArchive arc;
    if (!arc.load(discFiles / "ObjectData" / (archive + ".arc"))) {
        if (log) *log = archive + ": no archive";
        return icon;
    }
    // The archive's model named after it (PowerUpFire.bdl), else its first model.
    std::string lower = archive;
    for (char& ch : lower) ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
    const u8* data = nullptr;
    std::size_t dataSize = 0;
    for (const auto& [name, e] : arc.files) {
        std::string n = name;
        for (char& ch : n) ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
        const bool model = n.size() > 4 && (n.compare(n.size() - 4, 4, ".bdl") == 0 || n.compare(n.size() - 4, 4, ".bmd") == 0);
        if (!model) continue;
        const std::size_t slash = n.find_last_of('/');
        const std::string stem = n.substr(slash == std::string::npos ? 0 : slash + 1, n.size() - 4 - (slash == std::string::npos ? 0 : slash + 1));
        if (!data || stem == lower) data = arc.data.data() + e.off, dataSize = e.size;
        if (stem == lower) break;
    }
    Model model;
    std::string why;
    const bool read = data && readModel(data, dataSize, model, why);
    if (read) {
        auto texNamed = [&](const char* n) {
            for (std::size_t i = 0; i < model.texs.size(); i++)
                if (model.texs[i].name == n) return static_cast<int>(i);
            return -1;
        };
        const int dummy = texNamed("IndDummy");
        // The Power Star's colours are its PowerStar.N textures (the game picks one per star); the Red Star
        // is drawn with the reddest of them.
        auto isStarColour = [&](int t) { return t >= 0 && model.texs[t].name.rfind("PowerStar.", 0) == 0; };
        int red = -1;
        float best = 0;
        for (int i = 0; tint == 2 && i < static_cast<int>(model.texs.size()); i++) {
            if (!isStarColour(i) || model.texs[i].px.empty()) continue;
            float score = 0;
            for (u32 p : model.texs[i].px) score += chR(p) - 0.5f * (chG(p) + chB(p));
            score /= static_cast<float>(model.texs[i].px.size());
            if (score > best) best = score, red = i;
        }
        for (Material& m : model.mats)
            for (int& t : m.maps) {
                if (t >= 0 && t == dummy) m.mirror = true;
                if (red >= 0 && isStarColour(t)) t = red;
            }
    }
    if (read)
        for (const auto& [name, e] : arc.files)
            if (name.size() > 4 && (name.compare(name.size() - 4, 4, ".brk") == 0 || name.compare(name.size() - 4, 4, ".BRK") == 0)) {
                applyBrkFrame(arc.data.data() + e.off, e.size, model, 0);
                if (log) *log += " " + name;
                break;
            }
    if (!read) {
        if (log) *log = archive + ": " + (data ? why : "no model");
        return icon;
    }

    // A three-quarter view from a little above: turned 25 degrees, tilted 15.
    const float yaw = 0.44f, pitch = 0.26f;
    Mtx view;
    {
        const float cy = std::cos(yaw), sy = std::sin(yaw), cp = std::cos(pitch), sp = std::sin(pitch);
        Mtx ry, rx;
        ry.m[0][0] = cy, ry.m[0][2] = sy, ry.m[2][0] = -sy, ry.m[2][2] = cy;
        rx.m[1][1] = cp, rx.m[1][2] = -sp, rx.m[2][1] = sp, rx.m[2][2] = cp;
        view = rx * ry;
    }
    V3 lo{1e30f, 1e30f, 1e30f}, hi{-1e30f, -1e30f, -1e30f};
    for (Tri& t : model.tris)
        for (Vert& v : t.v) {
            v.p = xform(view, v.p), v.n = norm(rot(view, v.n));
            lo = {std::min(lo.x, v.p.x), std::min(lo.y, v.p.y), std::min(lo.z, v.p.z)}, hi = {std::max(hi.x, v.p.x), std::max(hi.y, v.p.y), std::max(hi.z, v.p.z)};
        }
    constexpr int kSs = 3;  // supersampling
    const int S = size * kSs;
    const float extent = std::max(hi.x - lo.x, hi.y - lo.y), scale = extent > 0 ? S * 0.9f / extent : 1.0f;
    const float cx = (lo.x + hi.x) * 0.5f, cyy = (lo.y + hi.y) * 0.5f;
    std::vector<float> color(static_cast<std::size_t>(S) * S * 4, 0.0f), depth(static_cast<std::size_t>(S) * S, -1e30f);
    const V3 light = norm({-0.45f, 0.65f, 0.6f});
    // One pixel through the material's TEV stages; false when the alpha compare drops it.
    auto shadePixel = [&](const Material& m, const Tri& t, float w0, float w1, float w2, const V3& n, int x, int y, Rgbaf& out) {
        const float diffuse = std::max(0.0f, n.x * light.x + n.y * light.y + n.z * light.z);
        Rgbaf src = m.matColor;
        if (m.vtxColor || m.vtxAlpha) {
            const Rgbaf a = rgbaf(t.v[0].c), b = rgbaf(t.v[1].c), c = rgbaf(t.v[2].c);
            const Rgbaf v{w0 * a.r + w1 * b.r + w2 * c.r, w0 * a.g + w1 * b.g + w2 * c.g, w0 * a.b + w1 * b.b + w2 * c.b, w0 * a.a + w1 * b.a + w2 * c.a};
            if (m.vtxColor) src.r = v.r, src.g = v.g, src.b = v.b;
            if (m.vtxAlpha) src.a = v.a;
        }
        auto lit = [&](float c, float amb) { return std::min(1.0f, c * std::min(1.0f, amb + 0.85f * diffuse)); };
        const float ambL = std::max({m.ambColor.r, m.ambColor.g, m.ambColor.b, 0.35f});
        const Rgbaf ras{m.lit ? lit(src.r, ambL) : src.r, m.lit ? lit(src.g, ambL) : src.g, m.lit ? lit(src.b, ambL) : src.b, m.litA ? lit(src.a, ambL) : src.a};
        Rgbaf R[4] = {m.reg[3], m.reg[0], m.reg[1], m.reg[2]};  // PREV, REG0..2 (J3D: C0..C2, then PREV)
        if (tint == 4) R[2] = {1, 1, 1, R[2].a};             // the Cloud Flower's cloud: C1, which the game sets itself, white
        if (tint == 3) {                                      // the Rainbow Star: its animated colour register, spread over the picture
            const float h = std::fmod((x + y) * 360.0f / (2.0f * S) * 1.5f + 300.0f, 360.0f);
            const u32 rc = fromHsv(h, 1.0f, 1.0f, 255);
            R[1] = {chR(rc) / 255.0f * 0.75f, chG(rc) / 255.0f * 0.75f, chB(rc) / 255.0f * 0.75f, R[1].a};
        }
        if (m.mirror) {  // chrome: grey metal, lit, with the material's shine texture (Env4) over it as a sphere map
            const V3 h = norm({light.x, light.y, light.z + 1.0f});
            const float spec = std::pow(std::max(0.0f, n.x * h.x + n.y * h.y + n.z * h.z), 24.0f);
            float v = 0.22f + 0.5f * diffuse + 0.6f * spec;
            for (const Stage& st : m.stages)
                if (st.map != 0xFF && m.maps[st.map] >= 0 && model.texs[m.maps[st.map]].name == "Env4") {
                    const Rgbaf e = rgbaf(model.texs[m.maps[st.map]].sample(n.x * 0.5f + 0.5f, -n.y * 0.5f + 0.5f));
                    v += 0.5f * e.a;
                }
            v = std::min(v, 1.0f);
            out = {v * 0.95f, v * 0.97f, v, 1.0f};
            return true;
        }
        int last = 0;
        for (const Stage& st : m.stages) {
            Rgbaf tex{1, 1, 1, 1};
            if (st.map != 0xFF && st.coord < 8 && m.maps[st.map] >= 0 && m.maps[st.map] < static_cast<int>(model.texs.size()) && !model.texs[m.maps[st.map]].px.empty()) {
                const TexGen& g = m.gens[st.coord];
                float u = 0, v = 0;
                if (g.src == 1) u = n.x * 0.5f + 0.5f, v = -n.y * 0.5f + 0.5f;
                else if (g.src >= 4 && g.src < 7) {
                    const int k = g.src - 4;
                    u = w0 * t.v[0].u[k] + w1 * t.v[1].u[k] + w2 * t.v[2].u[k], v = w0 * t.v[0].v[k] + w1 * t.v[1].v[k] + w2 * t.v[2].v[k];
                    if (g.mtx >= 30 && g.mtx < 60 && (g.mtx - 30) % 3 == 0) {
                        const TexMtx& tm = m.mtx[(g.mtx - 30) / 3];
                        u = (u - tm.cu) * tm.su + tm.cu + tm.tu, v = (v - tm.cv) * tm.sv + tm.cv + tm.tv;
                    }
                }
                tex = rgbaf(model.texs[m.maps[st.map]].sample(u, v));
            }
            auto swizzle = [](const Rgbaf& c, const u8* sel) {
                const float v[4] = {c.r, c.g, c.b, c.a};
                return Rgbaf{v[sel[0] & 3], v[sel[1] & 3], v[sel[2] & 3], v[sel[3] & 3]};
            };
            tex = swizzle(tex, m.swap[st.texSwap]);
            const Rgbaf rs = st.chan == 0xFF ? Rgbaf{} : swizzle(ras, m.swap[st.rasSwap]);
            auto kfrac = [](int s) { return (8 - s) / 8.0f; };
            auto kch = [&](int s, int base) { const Rgbaf& k = m.konst[(s - base) & 3]; return base == 0x10 ? k.r : base == 0x14 ? k.g : base == 0x18 ? k.b : k.a; };
            Rgbaf K;
            if (st.kc < 8) K.r = K.g = K.b = kfrac(st.kc);
            else if (st.kc >= 0x0C && st.kc < 0x10) K = m.konst[st.kc - 0x0C];
            else if (st.kc >= 0x10) K.r = K.g = K.b = kch(st.kc, st.kc & ~3);
            K.a = st.ka < 8 ? kfrac(st.ka) : st.ka >= 0x10 ? kch(st.ka, st.ka & ~3) : 1.0f;
            auto inC = [&](int i, int ch) -> float {
                auto pick = [ch](const Rgbaf& c) { return ch == 0 ? c.r : ch == 1 ? c.g : c.b; };
                switch (i) {
                case 0: return pick(R[0]); case 1: return R[0].a; case 2: return pick(R[1]); case 3: return R[1].a;
                case 4: return pick(R[2]); case 5: return R[2].a; case 6: return pick(R[3]); case 7: return R[3].a;
                case 8: return pick(tex); case 9: return tex.a; case 10: return pick(rs); case 11: return rs.a;
                case 12: return 1.0f; case 13: return 0.5f; case 14: return pick(K); default: return 0.0f;
                }
            };
            auto inA = [&](int i) -> float {
                switch (i) { case 0: return R[0].a; case 1: return R[1].a; case 2: return R[2].a; case 3: return R[3].a; case 4: return tex.a; case 5: return rs.a; case 6: return K.a; default: return 0.0f; }
            };
            auto combine = [](float a, float b, float c, float d, const u8* f) {
                c = std::clamp(c, 0.0f, 1.0f);
                const float lerp = (1 - c) * a + c * b;
                float v = (f[4] == 1 ? d - lerp : d + lerp) + (f[5] == 1 ? 0.5f : f[5] == 2 ? -0.5f : 0.0f);
                v *= f[6] == 1 ? 2.0f : f[6] == 2 ? 4.0f : f[6] == 3 ? 0.5f : 1.0f;
                return f[7] ? std::clamp(v, 0.0f, 1.0f) : std::clamp(v, -4.0f, 4.0f);
            };
            Rgbaf o;
            o.r = combine(inC(st.c[0], 0), inC(st.c[1], 0), inC(st.c[2], 0), inC(st.c[3], 0), st.c);
            o.g = combine(inC(st.c[0], 1), inC(st.c[1], 1), inC(st.c[2], 1), inC(st.c[3], 1), st.c);
            o.b = combine(inC(st.c[0], 2), inC(st.c[1], 2), inC(st.c[2], 2), inC(st.c[3], 2), st.c);
            o.a = combine(inA(st.a[0]), inA(st.a[1]), inA(st.a[2]), inA(st.a[3]), st.a);
            const int cr = st.c[8] & 3, ar = st.a[8] & 3;
            R[cr].r = o.r, R[cr].g = o.g, R[cr].b = o.b, R[ar].a = o.a;
            last = cr;
        }
        out = {std::clamp(R[last].r, 0.0f, 1.0f), std::clamp(R[last].g, 0.0f, 1.0f), std::clamp(R[last].b, 0.0f, 1.0f), std::clamp(R[0].a, 0.0f, 1.0f)};
        if (m.stages.empty()) out = ras;
        auto test = [](float a, int cmp, int ref) {
            const float r = ref / 255.0f;
            switch (cmp) { case 0: return false; case 1: return a < r; case 2: return std::fabs(a - r) < 0.002f; case 3: return a <= r; case 4: return a > r; case 5: return std::fabs(a - r) >= 0.002f; case 6: return a >= r; default: return true; }
        };
        const bool t0 = test(out.a, m.cmp0, m.ref0), t1 = test(out.a, m.cmp1, m.ref1);
        return m.cmpOp == 0 ? t0 && t1 : m.cmpOp == 1 ? t0 || t1 : m.cmpOp == 2 ? t0 != t1 : t0 == t1;
    };
    for (int pass = 0; pass < 2; pass++)
        for (const Tri& t : model.tris) {
            if (t.mat < 0 || t.mat >= static_cast<int>(model.mats.size())) continue;
            const Material& m = model.mats[t.mat];
            if (m.blend != (pass == 1)) continue;
            float sx[3], sy[3];
            for (int i = 0; i < 3; i++) sx[i] = S * 0.5f + (t.v[i].p.x - cx) * scale, sy[i] = S * 0.5f - (t.v[i].p.y - cyy) * scale;
            const float area = (sx[1] - sx[0]) * (sy[2] - sy[0]) - (sx[2] - sx[0]) * (sy[1] - sy[0]);
            if (std::fabs(area) < 1e-6f) continue;
            const int x0 = std::max(0, static_cast<int>(std::floor(std::min({sx[0], sx[1], sx[2]})))), x1 = std::min(S - 1, static_cast<int>(std::ceil(std::max({sx[0], sx[1], sx[2]}))));
            const int y0 = std::max(0, static_cast<int>(std::floor(std::min({sy[0], sy[1], sy[2]})))), y1 = std::min(S - 1, static_cast<int>(std::ceil(std::max({sy[0], sy[1], sy[2]}))));
            for (int y = y0; y <= y1; y++)
                for (int x = x0; x <= x1; x++) {
                    const float px = x + 0.5f, py = y + 0.5f;
                    const float w0 = ((sx[1] - px) * (sy[2] - py) - (sx[2] - px) * (sy[1] - py)) / area;
                    const float w1 = ((sx[2] - px) * (sy[0] - py) - (sx[0] - px) * (sy[2] - py)) / area;
                    const float w2 = 1 - w0 - w1;
                    if (w0 < 0 || w1 < 0 || w2 < 0) continue;
                    const float z = w0 * t.v[0].p.z + w1 * t.v[1].p.z + w2 * t.v[2].p.z;
                    const std::size_t at = static_cast<std::size_t>(y) * S + x;
                    if (z <= depth[at]) continue;
                    const V3 n = norm({w0 * t.v[0].n.x + w1 * t.v[1].n.x + w2 * t.v[2].n.x, w0 * t.v[0].n.y + w1 * t.v[1].n.y + w2 * t.v[2].n.y, w0 * t.v[0].n.z + w1 * t.v[1].n.z + w2 * t.v[2].n.z});
                    Rgbaf c;
                    if (!shadePixel(m, t, w0, w1, w2, n, x, y, c)) continue;
                    float* d = &color[at * 4];
                    if (m.blend) {
                        const float a = c.a, da = d[3];
                        d[0] = c.r * a + d[0] * (1 - a), d[1] = c.g * a + d[1] * (1 - a), d[2] = c.b * a + d[2] * (1 - a), d[3] = a + da * (1 - a);
                    } else {
                        d[0] = c.r, d[1] = c.g, d[2] = c.b, d[3] = 1.0f;
                    }
                    if (m.zWrite || !m.blend) depth[at] = z;
                }
        }
    icon.w = icon.h = size;
    icon.rgba.resize(static_cast<std::size_t>(size) * size);
    for (int y = 0; y < size; y++)
        for (int x = 0; x < size; x++) {
            float r = 0, g = 0, b = 0, a = 0;
            for (int j = 0; j < kSs; j++)
                for (int i = 0; i < kSs; i++) {
                    const std::size_t at = (static_cast<std::size_t>(y * kSs + j) * S + x * kSs + i) * 4;
                    r += color[at], g += color[at + 1], b += color[at + 2], a += color[at + 3];  // (premultiplied)
                }
            const float n = static_cast<float>(kSs * kSs);
            u32 px = a > 0 ? packRgba(static_cast<u32>(std::min(1.0f, r / a) * 255), static_cast<u32>(std::min(1.0f, g / a) * 255), static_cast<u32>(std::min(1.0f, b / a) * 255), static_cast<u32>(std::min(1.0f, a / n) * 255)) : 0;
            if (tint == 1 && a > 0) px = tintPixel(px, tint);
            icon.rgba[static_cast<std::size_t>(y) * size + x] = px;
        }
    if (log) *log = archive + ":" + *log + " " + std::to_string(model.tris.size()) + " triangles, " + std::to_string(model.mats.size()) + " materials, " + std::to_string(model.texs.size()) + " textures";
    return icon;
}

}  // namespace g2c
