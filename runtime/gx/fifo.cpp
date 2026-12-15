#include "fifo.hpp"
#include "hash.hpp"
#include "profile.hpp"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <emmintrin.h>

namespace g2c {

namespace {

u32 be32(const u8* p) { return (u32(p[0]) << 24) | (u32(p[1]) << 16) | (u32(p[2]) << 8) | u32(p[3]); }
u16 be16(const u8* p) { return static_cast<u16>((p[0] << 8) | p[1]); }

// Attribute descriptor in the VCD: 0 none, 1 direct, 2 8-bit index, 3 16-bit index.
u32 indexSize(u32 type) { return type == 2 ? 1 : type == 3 ? 2 : 0; }
u32 compSize(u32 fmt) { return fmt <= 1 ? 1 : fmt <= 3 ? 2 : 4; }
u32 colorSize(u32 fmt) {
    static constexpr u32 k[8] = {2, 3, 4, 2, 3, 4, 4, 4};  // 565, 888, 888x, 4444, 6666, 8888
    return k[fmt & 7];
}

// Per-VAT attribute formats.
struct VatInfo {
    u32 posCnt, posFmt, posShift;
    u32 nrmNbt, nrmFmt, nrmIdx3;
    u32 colFmt[2];
    u32 texCnt[8], texFmt[8], texShift[8];
    bool byteDequant;
};

VatInfo vatInfo(u32 a, u32 b, u32 c) {
    VatInfo v{};
    v.posCnt = a & 1;
    v.posFmt = (a >> 1) & 7;
    v.posShift = (a >> 4) & 31;
    v.nrmNbt = (a >> 9) & 1;
    v.nrmFmt = (a >> 10) & 7;
    v.colFmt[0] = (a >> 14) & 7;
    v.colFmt[1] = (a >> 18) & 7;
    v.byteDequant = (a >> 30) & 1;
    v.nrmIdx3 = a >> 31;
    const u32 cnt[8] = {(a >> 21) & 1, b & 1, (b >> 9) & 1, (b >> 18) & 1, (b >> 27) & 1, (c >> 5) & 1, (c >> 14) & 1, (c >> 23) & 1};
    const u32 fmt[8] = {(a >> 22) & 7, (b >> 1) & 7, (b >> 10) & 7, (b >> 19) & 7, (b >> 28) & 7, (c >> 6) & 7, (c >> 15) & 7, (c >> 24) & 7};
    const u32 sh[8] = {(a >> 25) & 31, (b >> 4) & 31, (b >> 13) & 31, (b >> 22) & 31, c & 31, (c >> 9) & 31, (c >> 18) & 31, (c >> 27) & 31};
    for (int i = 0; i < 8; i++) {
        v.texCnt[i] = cnt[i];
        v.texFmt[i] = fmt[i];
        v.texShift[i] = sh[i];
    }
    return v;
}

const u8 kZeros[64] = {};

enum : u8 { ColPnMtx, ColTexMtx, ColPos, ColNrm, ColColor, ColTex };

template <u32 Fmt>
inline void readColor(const u8* p, u8* out) {
    if constexpr (Fmt == 0) {  // RGB565
        const u16 v = be16(p);
        out[0] = static_cast<u8>(((v >> 11) << 3) | (v >> 13));
        out[1] = static_cast<u8>((((v >> 5) & 0x3F) << 2) | ((v >> 9) & 3));
        out[2] = static_cast<u8>(((v & 0x1F) << 3) | ((v >> 2) & 7));
        out[3] = 255;
    } else if constexpr (Fmt == 1) {  // RGB888, RGB888x
        out[0] = p[0], out[1] = p[1], out[2] = p[2], out[3] = 255;
    } else if constexpr (Fmt == 3) {  // RGBA4444
        out[0] = static_cast<u8>((p[0] >> 4) * 17);
        out[1] = static_cast<u8>((p[0] & 0xF) * 17);
        out[2] = static_cast<u8>((p[1] >> 4) * 17);
        out[3] = static_cast<u8>((p[1] & 0xF) * 17);
    } else if constexpr (Fmt == 4) {  // RGBA6666
        const u32 v = (u32(p[0]) << 16) | (u32(p[1]) << 8) | p[2];
        for (int i = 0; i < 4; i++) {
            const u32 c = (v >> (18 - i * 6)) & 0x3F;
            out[i] = static_cast<u8>((c << 2) | (c >> 4));
        }
    } else {  // RGBA8888
        out[0] = p[0], out[1] = p[1], out[2] = p[2], out[3] = p[3];
    }
}

// Where one attribute comes from for a whole draw: `s` is its place in the first vertex of the
// stream, `stride` the size of a stream vertex. Indexed attributes read `len` bytes at
// index * arrayStride in the array (zeros when that falls outside mapped memory).
struct ColumnSource {
    const u8* s;
    u32 stride, count, type;
    const u8* host;
    u32 avail, arrayStride, len;
};

// Runs `store(destination, source)` for every vertex; `dst` is the attribute in the first vertex.
template <class Dst, class Store>
inline void column(const ColumnSource& c, Dst* dst, Store store) {
    const u8* s = c.s;
    const auto next = [](Dst* d) { return reinterpret_cast<Dst*>(reinterpret_cast<u8*>(d) + sizeof(GxVertex)); };
    if (c.type == 1) {
        for (u32 n = 0; n < c.count; n++, s += c.stride, dst = next(dst)) store(dst, s);
    } else if (c.type == 2) {
        for (u32 n = 0; n < c.count; n++, s += c.stride, dst = next(dst)) {
            const u32 off = u32(*s) * c.arrayStride;
            store(dst, off + c.len <= c.avail ? c.host + off : kZeros);
        }
    } else {
        for (u32 n = 0; n < c.count; n++, s += c.stride, dst = next(dst)) {
            const u32 off = u32(be16(s)) * c.arrayStride;
            store(dst, off + c.len <= c.avail ? c.host + off : kZeros);
        }
    }
}

// `N` components of one attribute in component format `fmt`.
template <u32 N>
void floatColumn(const ColumnSource& c, u32 fmt, f32 scale, f32* dst) {
    switch (fmt) {
    case 0: column(c, dst, [scale](f32* o, const u8* p) { for (u32 i = 0; i < N; i++) o[i] = p[i] * scale; }); break;
    case 1: column(c, dst, [scale](f32* o, const u8* p) { for (u32 i = 0; i < N; i++) o[i] = static_cast<s8>(p[i]) * scale; }); break;
    case 2: column(c, dst, [scale](f32* o, const u8* p) { for (u32 i = 0; i < N; i++) o[i] = be16(p + i * 2) * scale; }); break;
    case 3: column(c, dst, [scale](f32* o, const u8* p) { for (u32 i = 0; i < N; i++) o[i] = static_cast<s16>(be16(p + i * 2)) * scale; }); break;
    default: column(c, dst, [](f32* o, const u8* p) { for (u32 i = 0; i < N; i++) o[i] = asFloat(be32(p + i * 4)); }); break;
    }
}

void colorColumn(const ColumnSource& c, u32 fmt, u8* dst) {
    switch (fmt) {
    case 0: column(c, dst, [](u8* o, const u8* p) { readColor<0>(p, o); }); break;
    case 1:
    case 2: column(c, dst, [](u8* o, const u8* p) { readColor<1>(p, o); }); break;
    case 3: column(c, dst, [](u8* o, const u8* p) { readColor<3>(p, o); }); break;
    case 4: column(c, dst, [](u8* o, const u8* p) { readColor<4>(p, o); }); break;
    default: column(c, dst, [](u8* o, const u8* p) { readColor<5>(p, o); }); break;
    }
}

}  // namespace

const GxFifo::VtxPlan& GxFifo::plan(u32 vat) const {
    VtxPlan& pl = mPlan[vat];
    if (mPlanValid & (1u << vat)) return pl;
    const VatInfo v = vatInfo(st.cp[0x70 + vat], st.cp[0x80 + vat], st.cp[0x90 + vat]);
    const u32 lo = st.vcdLo(), hi = st.vcdHi();
    pl = VtxPlan{};
    u32 off = 0;
    // `len` bytes are read from the source; the stream holds them (direct) or an index.
    const auto add = [&](u8 kind, u32 type, u32 fmt, u32 n, u32 slot, u32 array, u32 len, f32 scale, u32 streamBytes) {
        pl.cols[pl.numCols++] = {kind, static_cast<u8>(type), static_cast<u8>(fmt), static_cast<u8>(n), static_cast<u8>(slot), static_cast<u8>(array),
                                 static_cast<u16>(off), static_cast<u16>(len), scale};
        if (type != 1) pl.arrayMask |= static_cast<u16>(1u << array);
        off += streamBytes;
    };
    if (lo & 1) add(ColPnMtx, 1, 0, 1, 0, 0, 1, 1.0f, 1);
    for (u32 t = 0; t < 8; t++) {
        if ((lo >> (1 + t)) & 1) add(ColTexMtx, 1, 0, 1, t, 0, 1, 1.0f, 1);
    }
    if (const u32 type = (lo >> 9) & 3) {
        const u32 cs = compSize(v.posFmt), n = v.posCnt ? 3 : 2;
        const f32 scale = (cs == 1 && !v.byteDequant) || cs == 4 ? 1.0f : 1.0f / static_cast<f32>(1u << v.posShift);
        add(ColPos, type, v.posFmt, n, 0, 0, n * cs, scale, type == 1 ? n * cs : indexSize(type));
    }
    if (const u32 type = (lo >> 11) & 3) {
        const u32 cs = compSize(v.nrmFmt), total = (v.nrmNbt ? 9 : 3) * cs;
        const f32 scale = cs == 1 ? 1.0f / 64 : cs == 2 ? 1.0f / 16384 : 1.0f;
        // With three indices only the normal's is followed; the binormal and tangent ones are skipped.
        const bool threeIdx = type != 1 && v.nrmNbt && v.nrmIdx3;
        add(ColNrm, type, v.nrmFmt, 3, 0, 1, threeIdx ? 3 * cs : total, scale, type == 1 ? total : indexSize(type) * (threeIdx ? 3 : 1));
        pl.hasNormal = true;
    }
    for (u32 ci = 0; ci < 2; ci++) {
        if (const u32 type = (lo >> (13 + ci * 2)) & 3) {
            const u32 len = colorSize(v.colFmt[ci]);
            add(ColColor, type, v.colFmt[ci], 4, ci, 2 + ci, len, 1.0f, type == 1 ? len : indexSize(type));
            pl.hasColor[ci] = true;
        }
    }
    for (u32 t = 0; t < 8; t++) {
        if (const u32 type = (hi >> (t * 2)) & 3) {
            const u32 cs = compSize(v.texFmt[t]), n = v.texCnt[t] ? 2 : 1;
            const f32 scale = (cs == 1 && !v.byteDequant) || cs == 4 ? 1.0f : 1.0f / static_cast<f32>(1u << v.texShift[t]);
            add(ColTex, type, v.texFmt[t], n, t, 4 + t, n * cs, scale, type == 1 ? n * cs : indexSize(type));
        }
    }
    pl.stride = off;
    mPlanValid |= 1u << vat;
    return pl;
}

const u8* GxFifo::arrayHost(u32 a, u32& avail) const {
    const u32 bit = 1u << a;
    if (!(mArrayValid & bit)) {
        u32 n = 0;
        const u8* host = mem ? mem->hostRange(st.arrayBase(a) | 0x80000000u, n) : nullptr;
        mArrayHost[a] = host ? host : kZeros;
        mArrayAvail[a] = host ? n : 0;
        mArrayValid |= bit;
    }
    avail = mArrayAvail[a];
    return mArrayHost[a];
}

void GxFifo::decodeVertices(const u8* p, u32 count, u32 vat, GxVertex* out) const {
    const VtxPlan& pl = plan(vat);
    const u32 matA = st.cp[0x30], matB = st.cp[0x40];
    // What every vertex of the draw starts from: the current matrix indices and the defaults.
    GxVertex proto;
    proto.pnmtx = static_cast<u8>(matA & 0x3F);
    {
        const u32 defTex[8] = {(matA >> 6) & 0x3F, (matA >> 12) & 0x3F, (matA >> 18) & 0x3F, (matA >> 24) & 0x3F,
                               matB & 0x3F, (matB >> 6) & 0x3F, (matB >> 12) & 0x3F, (matB >> 18) & 0x3F};
        for (u32 t = 0; t < 8; t++) proto.texmtx[t] = static_cast<u8>(defTex[t]);
    }
    proto.hasNormal = pl.hasNormal;
    proto.hasColor[0] = pl.hasColor[0], proto.hasColor[1] = pl.hasColor[1];
    {
        // Explicit stores: written as a plain loop, the compiler copies vertex 0 forward over the
        // whole draw with an overlapping rep movs, which runs several times slower.
        static_assert(sizeof(GxVertex) == 108, "six 16-byte stores and 12 bytes");
        const u8* const src = reinterpret_cast<const u8*>(&proto);
        const __m128i q0 = _mm_loadu_si128(reinterpret_cast<const __m128i*>(src)), q1 = _mm_loadu_si128(reinterpret_cast<const __m128i*>(src + 16)),
                      q2 = _mm_loadu_si128(reinterpret_cast<const __m128i*>(src + 32)), q3 = _mm_loadu_si128(reinterpret_cast<const __m128i*>(src + 48)),
                      q4 = _mm_loadu_si128(reinterpret_cast<const __m128i*>(src + 64)), q5 = _mm_loadu_si128(reinterpret_cast<const __m128i*>(src + 80));
        u64 t0;
        u32 t1;
        std::memcpy(&t0, src + 96, 8);
        std::memcpy(&t1, src + 104, 4);
        u8* d = reinterpret_cast<u8*>(out);
        for (u32 n = 0; n < count; n++, d += sizeof(GxVertex)) {
            _mm_storeu_si128(reinterpret_cast<__m128i*>(d), q0);
            _mm_storeu_si128(reinterpret_cast<__m128i*>(d + 16), q1);
            _mm_storeu_si128(reinterpret_cast<__m128i*>(d + 32), q2);
            _mm_storeu_si128(reinterpret_cast<__m128i*>(d + 48), q3);
            _mm_storeu_si128(reinterpret_cast<__m128i*>(d + 64), q4);
            _mm_storeu_si128(reinterpret_cast<__m128i*>(d + 80), q5);
            std::memcpy(d + 96, &t0, 8);
            std::memcpy(d + 104, &t1, 4);
        }
    }

    // One attribute at a time, so each loop is specialized for its format.
    for (u32 k = 0; k < pl.numCols; k++) {
        const VtxColumn& col = pl.cols[k];
        ColumnSource c{p + col.offset, pl.stride, count, col.type, kZeros, 0, 0, col.len};
        if (col.type != 1) c.host = arrayHost(col.array, c.avail), c.arrayStride = st.arrayStride(col.array);
        switch (col.kind) {
        case ColPnMtx: column(c, &out->pnmtx, [](u8* o, const u8* s) { *o = *s; }); break;
        case ColTexMtx: column(c, &out->texmtx[col.slot], [](u8* o, const u8* s) { *o = *s; }); break;
        case ColPos:
            if (col.n == 3) floatColumn<3>(c, col.fmt, col.scale, out->pos);
            else floatColumn<2>(c, col.fmt, col.scale, out->pos);
            break;
        case ColNrm: floatColumn<3>(c, col.fmt, col.scale, out->nrm); break;
        case ColColor: colorColumn(c, col.fmt, out->col[col.slot]); break;
        default:
            if (col.n == 2) floatColumn<2>(c, col.fmt, col.scale, out->tex[col.slot]);
            else floatColumn<1>(c, col.fmt, col.scale, out->tex[col.slot]);
            break;
        }
    }
}

u32 GxFifo::commandLength(const u8* p, u32 avail) const {
    const u8 op = p[0];
    u32 need = 1;
    if (op == 0x00 || op == 0x48) {
        need = 1;                                 // NOP, INVALIDATE_VTX_CACHE
    } else if (op == 0x08) {
        need = 6;                                 // LOAD_CP_REG: addr8, value32
    } else if (op == 0x10) {
        if (avail < 5) return 0;
        need = 5 + 4 * ((be32(p + 1) >> 16) + 1); // LOAD_XF_REG: (count-1)<<16 | addr, values
    } else if (op == 0x20 || op == 0x28 || op == 0x30 || op == 0x38) {
        need = 5;                                 // LOAD_INDX_A..D
    } else if (op == 0x40) {
        need = 9;                                 // CALL_DL: addr32, size32
    } else if (op == 0x61) {
        need = 5;                                 // LOAD_BP_REG
    } else if (op >= 0x80 && op < 0xC0) {
        if (avail < 3) return 0;
        need = 3 + be16(p + 1) * vertexSize(op & 7);  // primitive: count16, vertices
    } else {
        return 0xFFFFFFFFu;                       // unknown opcode
    }
    return avail >= need ? need : 0;
}

void GxFifo::writeXf(u32 addr, u32 value) {
    if (addr < 0x1000) {
        if (st.xfMem[addr] != value) {
            st.xfVersion++;
            if (addr >= 0x600 && addr < 0x680) st.xfRegsVersion++;
        }
        st.xfMem[addr] = value;
    } else if (addr < 0x1100) {
        if (st.xfReg[addr - 0x1000] != value) st.xfVersion++, st.xfRegsVersion++;
        st.xfReg[addr - 0x1000] = value;
    }
}

// Tells the sink about XF words just stored (split at the memory / register boundary).
void GxFifo::notifyXf(u32 addr, u32 count) {
    if (!sink) return;
    while (count) {
        if (addr < 0x1000) {
            const u32 n = std::min(count, 0x1000 - addr);
            sink->xfWritten(addr, n, &st.xfMem[addr]);
            addr += n, count -= n;
        } else if (addr < 0x1100) {
            const u32 n = std::min(count, 0x1100 - addr);
            sink->xfWritten(addr, n, &st.xfReg[addr - 0x1000]);
            addr += n, count -= n;
        } else {
            return;
        }
    }
}

void GxFifo::loadIndexed(u32 array, u32 value) {
    const u32 xfAddr = value & 0xFFF;
    const u32 len = ((value >> 12) & 0xF) + 1;
    const u32 idx = value >> 16;
    const u32 src = (st.arrayBase(12 + array) + idx * st.arrayStride(12 + array)) | 0x80000000u;
    u32 avail = 0;
    const u8* host = mem ? mem->hostRange(src, avail) : nullptr;
    if (host && avail >= len * 4) {
        for (u32 i = 0; i < len; i++) writeXf(xfAddr + i, be32(host + i * 4));
        notifyXf(xfAddr, len);
        return;
    }
    for (u32 i = 0; i < len; i++) {
        if (mem && mem->isMapped(src + i * 4, 4)) {
            writeXf(xfAddr + i, mem->read32(src + i * 4));
            notifyXf(xfAddr + i, 1);
        }
    }
}

void GxFifo::writeBp(u32 v) {
    const u32 reg = v >> 24;
    const u32 val = v & 0xFFFFFF;
    if (reg == 0xFE) {  // mask for the next BP write
        st.bpMask = val;
        return;
    }
    const u32 newVal = (st.bp[reg] & ~st.bpMask) | (val & st.bpMask);
    if (newVal != st.bp[reg] || reg == 0x64 || reg == 0x65) st.bpVersion++;
    st.bp[reg] = newVal;
    st.bpMask = 0xFFFFFF;
    if (reg == 0x52 && ((newVal >> 14) & 1)) {  // an XFB copy
        evictSequences();
        mSeqFrame++;
    }
    switch (reg) {
    case 0x45:
        if ((val & 2) && onDrawDone) onDrawDone();
        break;
    case 0x47:
    case 0x48:
        if (onToken) onToken(static_cast<u16>(val & 0xFFFF), reg == 0x48);
        break;
    case 0x65: {  // LOADTLUT1: copy palette from BP 0x64 address into TMEM
        const u32 src = ((st.bp[0x64] & 0xFFFFFF) << 5) | 0x80000000u;
        const u32 tmemAddr = (val & 0x3FF) << 9;
        const u32 bytes = ((val >> 10) & 0x7FF) * 32;
        if (mem && mem->isMapped(src, bytes) && tmemAddr + bytes <= st.tmem.size()) {
            mem->copy_out(st.tmem.data() + tmemAddr, src, bytes);
            if (sink) sink->tmemWritten(tmemAddr, st.tmem.data() + tmemAddr, bytes);
        }
        break;
    }
    default:
        break;
    }
    if (renderer) {
        renderer->bpWritten(st, reg);
    }
}

void GxFifo::execute(const u8* p, u32 len, int depth) {
    const u8 op = p[0];
    switch (op) {
    case 0x08:
        st.cp[p[1]] = be32(p + 2);
        if (p[1] >= 0x50 && p[1] < 0xA0) mPlanValid = 0;                               // VCD, VAT
        else if (p[1] >= 0xA0 && p[1] < 0xB0) mArrayValid &= ~(1u << (p[1] - 0xA0));  // array base
        if (sink) sink->cpWritten(p[1], st.cp[p[1]]);
        break;
    case 0x10: {
        const u32 hdr = be32(p + 1);
        const u32 addr = hdr & 0xFFFF;
        const u32 n = (hdr >> 16) + 1;
        for (u32 i = 0; i < n; i++) {
            writeXf(addr + i, be32(p + 5 + i * 4));
        }
        notifyXf(addr, n);
        break;
    }
    case 0x20: case 0x28: case 0x30: case 0x38:
        loadIndexed((op - 0x20) / 8, be32(p + 1));
        break;
    case 0x40:
        runDisplayList(be32(p + 1), be32(p + 5), depth + 1);
        break;
    case 0x61:
        writeBp(be32(p + 1));
        break;
    default:
        if (op >= 0x80 && op < 0xC0) {
            const u32 count = be16(p + 1);
            drawCalls++;
            vertices += count;
            if (depth == 0) vtxStats.immediateVerts += count;
            if (renderer && count) {
                GxVertex* out = renderer->beginDraw(static_cast<GxPrim>((op >> 3) & 7), count);
                if (!out) {
                    if (mVerts.size() < count) mVerts.resize(count);
                    out = mVerts.data();
                }
                {
                    prof::FineScope ps(prof::GxDecode);
                    decodeVertices(p + 3, count, op & 7, out);
                }
                renderer->draw(st, static_cast<GxPrim>((op >> 3) & 7), GxVertices(out, count));
            }
        }
        break;
    }
    (void)len;
}

void GxFifo::runDisplayList(u32 addr, u32 size, int depth) {
    if (!mem || depth > 4 || size == 0) {
        return;
    }
    const u32 v = addr | 0x80000000u;
    if (!mem->isMapped(v, size)) {
        return;
    }
    displayLists++;
    // Parsed where it lies: the guest is stopped in this call, so the list cannot change under us.
    const u8* const dl = mem->translate(v);
    u32 pos = 0;
    while (pos < size) {
        const u32 n = commandLength(dl + pos, size - pos);
        if (n == 0 || n == 0xFFFFFFFFu) {
            break;  // truncated or padding at the end of the list
        }
        if (mVtxCache && renderer && dl[pos] >= 0x80 && dl[pos] < 0xC0) {
            Sequence s;
            const u32 end = sequenceEnd(dl, pos, size, s);
            if (drawSequence(dl + pos, end - pos, s)) {
                pos = end;
                continue;
            }
            for (u32 k = 0; pos < end; pos += k) {  // one by one
                k = commandLength(dl + pos, end - pos);
                execute(dl + pos, k, depth);
            }
            continue;
        }
        execute(dl + pos, n, depth);
        pos += n;
    }
}

int GxFifo::vtxCacheMode() {
    const char* e = std::getenv("G2C_VTXCACHE");
    return !e ? kCacheOn : std::strcmp(e, "0") == 0 ? kCacheOff : std::strcmp(e, "stats") == 0 ? kCacheStats : kCacheOn;
}

std::size_t GxFifo::vtxCacheBudget() {
    const char* e = std::getenv("G2C_VTXCACHE_MB");
    return static_cast<std::size_t>(e ? std::strtoull(e, nullptr, 10) : 96) << 20;
}

// The consecutive primitive commands from `pos` (at most kMaxSeqRuns of them that draw).
u32 GxFifo::sequenceEnd(const u8* dl, u32 pos, u32 size, Sequence& s) const {
    while (pos < size && s.nRuns < kMaxSeqRuns && dl[pos] >= 0x80 && dl[pos] < 0xC0) {
        const u32 n = commandLength(dl + pos, size - pos);
        if (n == 0) break;  // truncated
        const u32 prim = (dl[pos] >> 3) & 7, count = be16(dl + pos + 1);
        s.primitives++;
        s.vatMask |= static_cast<u8>(1u << (dl[pos] & 7));
        if (prim >= static_cast<u32>(GxPrim::Lines)) s.cacheable = false;
        if (count) {
            s.runs[s.nRuns++] = prim << 24 | count;
            s.verts += count;
        }
        pos += n;
    }
    return pos;
}

GxFifo::SeqKey GxFifo::makeKey(const u8* seq, u32 len, u8 vatMask) {
    SeqKey k{};
    k.streamHash = hashBytes64(seq, len);
    vtxStats.hashedBytes += len;
    k.streamLen = len;
    k.vatMask = vatMask;
    k.vcd[0] = st.cp[0x50], k.vcd[1] = st.cp[0x60];
    k.matIdx[0] = st.cp[0x30], k.matIdx[1] = st.cp[0x40];
    for (u32 v = 0; v < 8; v++) {
        if (!((vatMask >> v) & 1)) continue;
        k.vat[v][0] = st.cp[0x70 + v], k.vat[v][1] = st.cp[0x80 + v], k.vat[v][2] = st.cp[0x90 + v];
        k.arrayMask |= plan(v).arrayMask;
    }
    for (u32 a = 0; a < 12; a++) {
        if ((k.arrayMask >> a) & 1) k.base[a] = st.cp[0xA0 + a], k.stride[a] = st.cp[0xB0 + a];
    }
    return k;
}

// The part of each array the sequence's indices read, and its hash (what decodeVertices reads; bytes
// past the mapped ones decode as zeros, which only the base decides). False when checking it would
// cost more than decoding (a few vertices spread over a huge array).
bool GxFifo::arraySpans(const u8* seq, u32 len, u32 verts, SeqEntry& e) {
    u32 lo[12], hi[12] = {};
    std::fill(lo, lo + 12, ~0u);
    for (u32 pos = 0; pos < len;) {
        const u8* const p = seq + pos;
        const u32 count = be16(p + 1);
        const VtxPlan& pl = plan(p[0] & 7);
        for (u32 k = 0; k < pl.numCols && count; k++) {
            const VtxColumn& col = pl.cols[k];
            if (col.type == 1) continue;
            const u8* s = p + 3 + col.offset;
            u32 mn = 0xFFFF, mx = 0;
            if (col.type == 2) {
                for (u32 n = 0; n < count; n++, s += pl.stride) mn = std::min<u32>(mn, *s), mx = std::max<u32>(mx, *s);
            } else {
                for (u32 n = 0; n < count; n++, s += pl.stride) mn = std::min<u32>(mn, be16(s)), mx = std::max<u32>(mx, be16(s));
            }
            const u32 stride = st.arrayStride(col.array);
            lo[col.array] = std::min(lo[col.array], mn * stride);
            hi[col.array] = std::max(hi[col.array], mx * stride + col.len);
        }
        pos += 3 + count * pl.stride;
    }
    u64 total = 0;
    for (u32 a = 0; a < 12; a++) {
        if (!hi[a]) continue;
        u32 avail;
        arrayHost(a, avail);
        hi[a] = std::min(hi[a], avail);
        lo[a] = std::min(lo[a], hi[a]);
        total += hi[a] - lo[a];
    }
    if (total > 4ull * verts * 32 + 4096) return false;
    e.nSpans = 0;
    for (u32 a = 0; a < 12; a++) {
        if (!hi[a] || hi[a] == lo[a]) continue;
        u32 avail;
        const u8* const host = arrayHost(a, avail);
        e.spans[e.nSpans++] = {lo[a], hi[a], hashBytes64(host + lo[a], hi[a] - lo[a]), static_cast<u8>(a)};
        vtxStats.hashedBytes += hi[a] - lo[a];
    }
    return true;
}

bool GxFifo::spansMatch(const SeqEntry& e) {
    for (u32 i = 0; i < e.nSpans; i++) {
        const ArraySpan& s = e.spans[i];
        u32 avail;  // the same as when hashed: the base is in the key
        const u8* const host = arrayHost(s.array, avail);
        vtxStats.hashedBytes += s.hi - s.lo;
        if (hashBytes64(host + s.lo, s.hi - s.lo) != s.hash) return false;
    }
    return true;
}

// Every primitive of a sequence, one after the other into `out`.
void GxFifo::decodeSequence(const u8* seq, u32 len, GxVertex* out) const {
    for (u32 pos = 0; pos < len;) {
        const u32 count = be16(seq + pos + 1), vat = seq[pos] & 7;
        if (count) decodeVertices(seq + pos + 3, count, vat, out);
        out += count;
        pos += 3 + count * vertexSize(vat);
    }
}

std::shared_ptr<const GxVtxBlock> GxFifo::decodeBlock(const u8* seq, u32 len, const Sequence& s, bool reused) {
    auto b = std::make_shared<GxVtxBlock>();
    b->id = mNextBlockId++;
    b->count = s.verts;
    b->reused = reused;
    b->runs.assign(s.runs, s.runs + s.nRuns);
    b->words.reset(new u32[std::size_t(s.verts) * (sizeof(GxVertex) / 4)]);
    prof::FineScope ps(prof::GxDecode);
    decodeSequence(seq, len, b->data());
    return b;
}

// G2C_VTXCACHE_VERIFY=1: a reused block must be what decoding the sequence now gives.
void GxFifo::checkHit(const u8* seq, u32 len, const Sequence& s, const GxVtxBlock& b) {
    if (mVerts.size() < s.verts) mVerts.resize(s.verts);
    decodeSequence(seq, len, mVerts.data());
    if (b.count == s.verts && std::equal(b.runs.begin(), b.runs.end(), s.runs, s.runs + s.nRuns) &&
        std::memcmp(mVerts.data(), b.data(), std::size_t(s.verts) * sizeof(GxVertex)) == 0) {
        return;
    }
    if (vtxStats.mismatches++ < 20 && log) {
        char t[160];
        std::snprintf(t, sizeof(t), "[gx] vertex cache mismatch: block %llu, %u vertices in %u runs, VCD %08X/%08X", static_cast<unsigned long long>(b.id),
                      s.verts, s.nRuns, st.vcdLo(), st.vcdHi());
        log(t);
    }
}

// Draws a sequence through the cache: its block from before when nothing it was decoded from has
// changed, else a new one. False when the commands should run one by one instead (lines and points,
// only zero-vertex primitives, G2C_VTXCACHE=stats).
bool GxFifo::drawSequence(const u8* seq, u32 len, const Sequence& s) {
    if (!s.verts) return false;
    vtxStats.sequences++;
    if (!s.cacheable) {
        vtxStats.misses++, vtxStats.missVerts += s.verts, vtxStats.notKept++;
        return false;
    }
    std::shared_ptr<const GxVtxBlock> block;
    SeqKey key;
    u64 h = 0;
    SeqEntry fresh;
    bool store = false;
    {
        prof::FineScope ps(prof::GxVtxCache);
        key = makeKey(seq, len, s.vatMask);
        h = hashBytes64(reinterpret_cast<const u8*>(&key), sizeof(key));
        const auto it = mSeq.find(h);
        SeqEntry* const e = it != mSeq.end() && it->second.key == key ? &it->second : nullptr;
        if (e) e->lastFrame = mSeqFrame;
        if (e && e->kept && spansMatch(*e)) {
            e->failStreak = 0;
            vtxStats.hits++, vtxStats.hitVerts += s.verts;
            if (mVtxCache != kCacheOn) return false;
            block = e->block;
        } else {
            vtxStats.misses++, vtxStats.missVerts += s.verts;
            fresh.key = key;
            fresh.lastFrame = mSeqFrame;
            // The arrays are hashed before the decode: a change in between then fails the next check.
            if ((!e || mSeqFrame >= e->skipUntil) && arraySpans(seq, len, s.verts, fresh)) {
                store = true;
                if (e && e->kept) fresh.failStreak = e->failStreak + 1;  // its check failed
                if (fresh.failStreak >= 3) fresh.failStreak = 0, fresh.nSpans = 0, fresh.skipUntil = mSeqFrame + 30;
                else fresh.kept = true;
            }
            if (!fresh.kept) vtxStats.notKept++;
        }
    }
    if (block) {
        if (mVtxVerify) checkHit(seq, len, s, *block);
    } else {
        if (mVtxCache == kCacheOn) block = decodeBlock(seq, len, s, fresh.kept);
        if (store) {
            if (fresh.kept) {
                fresh.block = block;
                fresh.bytes = std::size_t(s.verts) * sizeof(GxVertex) + s.nRuns * 4 + sizeof(SeqEntry);
            }
            SeqEntry& slot = mSeq[h];
            mSeqBytes += fresh.bytes - slot.bytes;
            slot = std::move(fresh);
        }
        if (!block) return false;
    }
    drawCalls += s.primitives;
    vertices += s.verts;
    renderer->drawBlock(st, block);
    return true;
}

// At an XFB copy: over budget, the entries used longest ago go (none of this frame's or the last's),
// down to three quarters of it. A block still queued for the renderer lives until it is drawn.
void GxFifo::evictSequences() {
    if (mSeqBytes <= mSeqBudget) return;
    std::vector<std::pair<u64, u64>> old;  // last frame used, key hash
    for (const auto& [h, e] : mSeq) {
        if (e.lastFrame + 1 < mSeqFrame) old.push_back({e.lastFrame, h});
    }
    std::sort(old.begin(), old.end());
    for (const auto& [f, h] : old) {
        if (mSeqBytes <= mSeqBudget / 4 * 3) break;
        const auto it = mSeq.find(h);
        mSeqBytes -= it->second.bytes;
        mSeq.erase(it);
    }
}

std::string GxFifo::historyLine(std::size_t i) const {
    const HistoryEntry& h = mHistory[i];
    char b[96];
    std::snprintf(b, sizeof(b), "%02X len %u: %02X %02X %02X %02X %02X %02X", h.bytes[0], h.length, h.bytes[1], h.length > 2 ? h.bytes[2] : 0,
                  h.length > 3 ? h.bytes[3] : 0, h.length > 4 ? h.bytes[4] : 0, h.length > 5 ? h.bytes[5] : 0, h.length > 6 ? h.bytes[6] : 0);
    return b;
}

void GxFifo::consume(std::vector<u8>& bytes) {
    prof::Scope profScope(prof::GxConsume);
    if (bytes.empty()) {
        return;
    }
    // Parse the new bytes in place when no partial command is waiting from the last slice.
    const bool inPlace = mPending.empty();
    if (!inPlace) {
        mPending.insert(mPending.end(), bytes.begin(), bytes.end());
    }
    const u8* const data = inPlace ? bytes.data() : mPending.data();
    const u32 size = static_cast<u32>(inPlace ? bytes.size() : mPending.size());
    u32 pos = 0;
    while (pos < size) {
        const u32 n = commandLength(data + pos, size - pos);
        if (n == 0) {
            break;  // wait for the rest of this command
        }
        if (n == 0xFFFFFFFFu) {
            if (log && badOpcodes < 4) {
                char b[160];
                const u8* q = data + pos;
                std::snprintf(b, sizeof(b), "[gx] unknown FIFO opcode 0x%02X (next %02X %02X %02X %02X %02X %02X %02X) VCD %08X/%08X",
                              q[0], q[1], q[2], q[3], q[4], q[5], q[6], q[7], st.vcdLo(), st.vcdHi());
                log(b);
                if (badOpcodes == 0) {
                    for (std::size_t i = 0; i < mHistory.size(); i++) log("[gx]   recent: " + historyLine((mHistoryPos + i) % mHistory.size()));
                }
            }
            badOpcodes++;
            pos++;
            continue;
        }
        HistoryEntry& h = mHistory[mHistoryPos];
        h.length = n;
        std::memcpy(h.bytes, data + pos, std::min<std::size_t>(sizeof(h.bytes), size - pos));
        mHistoryPos = (mHistoryPos + 1) % mHistory.size();
        execute(data + pos, n, 0);
        pos += n;
    }
    if (inPlace) {
        mPending.assign(bytes.begin() + pos, bytes.end());
    } else {
        mPending.erase(mPending.begin(), mPending.begin() + pos);
    }
    bytes.clear();
    if (sink) sink->endBatch();
    if (mPending.size() > (1u << 20) && log && !mDesyncLogged) {
        mDesyncLogged = true;
        char b[256];
        std::snprintf(b, sizeof(b), "[gx] FIFO stalled on opcode %02X %02X %02X %02X %02X %02X (%zu bytes pending) VCD %08X/%08X VAT%u %08X %08X %08X",
                      mPending[0], mPending[1], mPending[2], mPending[3], mPending[4], mPending[5], mPending.size(),
                      st.vcdLo(), st.vcdHi(), mPending[0] & 7, st.cp[0x70 + (mPending[0] & 7)], st.cp[0x80 + (mPending[0] & 7)], st.cp[0x90 + (mPending[0] & 7)]);
        log(b);
        for (std::size_t i = 0; i < mHistory.size(); i++) log("[gx]   recent: " + historyLine((mHistoryPos + i) % mHistory.size()));
    }
}

}  // namespace g2c
