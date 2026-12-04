#pragma once

// Flat host-side model of the Wii's physical RAM as seen through the
// PowerPC's default BAT mappings:
//   MEM1  24 MiB  0x80000000-0x817FFFFF (cached)   0xC0000000-0xC17FFFFF (uncached)
//   MEM2 128 MiB  0x90000000-0x97FFFFFF (cached)   0xD0000000-0xD7FFFFFF (uncached)
// (MEM2 is 64 MiB on a retail Wii and 128 MiB on a development kit; the PC gives the game the
// kit's size. Hollywood's address registers reach it: texture bases are 24 bits of a 32-byte
// unit, up to physical 0x1FFFFFFF, vertex arrays 30 bits.)
// All multi-byte accessors are big-endian, like the guest.

#include <bit>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>

#if defined(_MSC_VER)
#include <stdlib.h>
#endif

namespace g2c {

using u8 = std::uint8_t;
using u16 = std::uint16_t;
using u32 = std::uint32_t;
using u64 = std::uint64_t;
using s8 = std::int8_t;
using s16 = std::int16_t;
using s32 = std::int32_t;
using s64 = std::int64_t;
using f32 = float;
using f64 = double;

inline u16 bswap16(u16 v) {
#if defined(_MSC_VER)
    return _byteswap_ushort(v);
#else
    return __builtin_bswap16(v);
#endif
}

inline u32 bswap32(u32 v) {
#if defined(_MSC_VER)
    return _byteswap_ulong(v);
#else
    return __builtin_bswap32(v);
#endif
}

inline u64 bswap64(u64 v) {
#if defined(_MSC_VER)
    return _byteswap_uint64(v);
#else
    return __builtin_bswap64(v);
#endif
}

// The JIT's gather-pipe path: a store to 0xCC008000 appends its bytes (big-endian) at `cur` while
// they fit before `end` (null while the path is off), and counts itself in `writes`. Mmio moves the
// bytes into its GX FIFO, and the PI write pointer on, before anything else can see them.
struct GatherPipeFast {
    u8* cur = nullptr;
    u8* end = nullptr;
    u64 writes = 0;
};

// Hardware register window 0xCC000000-0xCDFFFFFF (Flipper/Hollywood MMIO, write-gather pipe).
class MmioHandler {
public:
    virtual ~MmioHandler() = default;
    virtual u32 mmioRead(u32 addr, u32 size) = 0;
    virtual void mmioWrite(u32 addr, u32 value, u32 size) = 0;
};

struct GuestFault {
    u32 addr;
};

class WiiMemory {
public:
    static constexpr u32 MEM1_SIZE = 24u * 1024 * 1024;
    static constexpr u32 MEM2_SIZE = 128u * 1024 * 1024;

    static constexpr u32 LOCKED_CACHE_SIZE = 16u * 1024;

    // Each buffer has 8 spare bytes: an access is checked at its first byte only, so one that starts
    // in the last bytes of a region must not run past the allocation.
    WiiMemory() : mMem1(new u8[MEM1_SIZE + 8]()), mMem2(new u8[MEM2_SIZE + 8]()), mLc(new u8[LOCKED_CACHE_SIZE + 8]()) {}

    // Hardware registers (0xCC/0xCD) and the CPU's direct EFB window (0xC8: GXPeek*/GXPoke*).
    static bool isMmio(u32 a) { return (a & 0xFE000000u) == 0xCC000000u || (a & 0xFF000000u) == 0xC8000000u; }
    void setMmio(MmioHandler* h) { mMmio = h; }

    WiiMemory(const WiiMemory&) = delete;
    WiiMemory& operator=(const WiiMemory&) = delete;

    // Returns true if [addr, addr+len) lies inside one mapped region.
    bool isMapped(u32 addr, u32 len = 1) const {
        u32 off;
        u32 size;
        return region(addr, off, size) != nullptr && off + len <= size && off + len >= off;
    }

    // Host pointer for a guest address; faults on unmapped addresses.
    u8* translate(u32 addr) {
        u32 off;
        u32 size;
        u8* base = region(addr, off, size);
        if (base == nullptr) {
            fault(addr);
        }
        return base + off;
    }

    const u8* translate(u32 addr) const { return const_cast<WiiMemory*>(this)->translate(addr); }

    // Host pointer for a guest address and the bytes mapped after it; nullptr if unmapped.
    const u8* hostRange(u32 addr, u32& avail) const {
        u32 off, size;
        u8* base = const_cast<WiiMemory*>(this)->region(addr, off, size);
        if (!base || isMmio(addr)) return nullptr;
        avail = size - off;
        return base + off;
    }

    u8 read8(u32 a) const { return isMmio(a) ? static_cast<u8>(mmioRead(a, 1)) : *translate(a); }
    u16 read16(u32 a) const { return isMmio(a) ? static_cast<u16>(mmioRead(a, 2)) : bswap16(load<u16>(a)); }
    u32 read32(u32 a) const { return isMmio(a) ? mmioRead(a, 4) : bswap32(load<u32>(a)); }
    u64 read64(u32 a) const {
        return isMmio(a) ? (static_cast<u64>(mmioRead(a, 4)) << 32) | mmioRead(a + 4, 4) : bswap64(load<u64>(a));
    }
    f32 read_f32(u32 a) const { return std::bit_cast<f32>(read32(a)); }
    f64 read_f64(u32 a) const { return std::bit_cast<f64>(read64(a)); }

    void write8(u32 a, u8 v) {
        if (isMmio(a)) {
            return mmioWrite(a, v, 1);
        }
        *translate(a) = v;
    }
    void write16(u32 a, u16 v) {
        if (isMmio(a)) {
            return mmioWrite(a, v, 2);
        }
        store<u16>(a, bswap16(v));
    }
    void write32(u32 a, u32 v) {
        if (isMmio(a)) {
            return mmioWrite(a, v, 4);
        }
        store<u32>(a, bswap32(v));
    }
    void write64(u32 a, u64 v) {
        if (isMmio(a)) {
            mmioWrite(a, static_cast<u32>(v >> 32), 4);
            return mmioWrite(a + 4, static_cast<u32>(v), 4);
        }
        store<u64>(a, bswap64(v));
    }
    void write_f32(u32 a, f32 v) { write32(a, std::bit_cast<u32>(v)); }
    void write_f64(u32 a, f64 v) { write64(a, std::bit_cast<u64>(v)); }

    void copy_in(u32 dst, const void* src, u32 len) {
        if (len == 0) {
            return;
        }
        check(dst, len);
        std::memcpy(translate(dst), src, len);
    }

    void copy_out(void* dst, u32 src, u32 len) const {
        if (len == 0) {
            return;
        }
        check(src, len);
        std::memcpy(dst, translate(src), len);
    }

    void fill(u32 dst, u8 value, u32 len) {
        if (len == 0) {
            return;
        }
        check(dst, len);
        std::memset(translate(dst), value, len);
    }

    // Unmapped guest access (a DSI on hardware): thrown so the CPU core can stop cleanly.
    [[noreturn]] static void fault(u32 addr) { throw GuestFault{addr}; }

private:
    u32 mmioRead(u32 a, u32 size) const {
        if (mMmio == nullptr) {
            fault(a);
        }
        return mMmio->mmioRead(a, size);
    }
    void mmioWrite(u32 a, u32 v, u32 size) {
        if (mMmio == nullptr) {
            fault(a);
        }
        mMmio->mmioWrite(a, v, size);
    }

    // Region lookup by the top nibble: 8/C -> MEM1, 9/D -> MEM2, E -> locked cache.
    u8* region(u32 addr, u32& off, u32& size) const {
        switch (addr >> 28) {
        case 0x0:  // physical MEM1 (real-mode accesses: BAT setup, exception prologues)
            off = addr;
            size = MEM1_SIZE;
            return off < MEM1_SIZE ? mMem1.get() : nullptr;
        case 0x1:  // physical MEM2
            off = addr & 0x0FFFFFFF;
            size = MEM2_SIZE;
            return off < MEM2_SIZE ? mMem2.get() : nullptr;
        case 0xE:
            off = addr & 0x0FFFFFFF;
            size = LOCKED_CACHE_SIZE;
            return off < LOCKED_CACHE_SIZE ? mLc.get() : nullptr;
        case 0x8:
        case 0xC:
            off = addr & 0x0FFFFFFF;
            size = MEM1_SIZE;
            return off < MEM1_SIZE ? mMem1.get() : nullptr;
        case 0x9:
        case 0xD:
            off = addr & 0x0FFFFFFF;
            size = MEM2_SIZE;
            return off < MEM2_SIZE ? mMem2.get() : nullptr;
        default:
            return nullptr;
        }
    }

    void check(u32 addr, u32 len) const {
        if (!isMapped(addr, len)) {
            fault(addr);
        }
    }

    template <typename T>
    T load(u32 a) const {
        T v;
        std::memcpy(&v, translate(a), sizeof(T));
        return v;
    }

    template <typename T>
    void store(u32 a, T v) {
        std::memcpy(translate(a), &v, sizeof(T));
    }

    std::unique_ptr<u8[]> mMem1;
    std::unique_ptr<u8[]> mMem2;
    std::unique_ptr<u8[]> mLc;
    MmioHandler* mMmio = nullptr;
};

}  // namespace g2c
