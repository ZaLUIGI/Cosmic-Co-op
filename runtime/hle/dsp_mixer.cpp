#include "dsp_mixer.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <map>
#include <string>

namespace g2c {

namespace {

constexpr u32 kChannelSize = 0x180;
constexpr double kBackFold = 0x6784 / 32768.0;  // level at which the back buses reach the front

s32 clamp16(s32 v) { return std::clamp(v, -32768, 32767); }

// Catmull-Rom through four samples; t in 0..1 (12 bits).
s32 interpolate(const s32* w, u32 frac) {
    const s64 t = frac, a = w[0], b = w[1], c = w[2], d = w[3];
    const s64 t2 = (t * t) >> 12, t3 = (t2 * t) >> 12;
    const s64 v = 2 * b * 4096 + (c - a) * t + (2 * a - 5 * b + 4 * c - d) * t2 + (3 * b - a - 3 * c + d) * t3;
    return clamp16(static_cast<s32>(v >> 13));
}

}  // namespace

int DspMixer::busOf(u32 a) {
    switch (a) {
    case 0x0D00: case 0x0F40: return FrontL;  // front left, back left
    case 0x0D60: case 0x0CA0: return FrontR;  // front right, back right
    case 0x0DC0: case 0x0DC8: return Send0;
    case 0x0E20: case 0x0E28: return Send1;
    case 0x0E80: case 0x0E88: return Send2;
    case 0x0EE0: case 0x0EE8: return Send3;
    default: return -1;
    }
}

void DspMixer::setupTable(u32 channels, u32 channelTable, u32 adpcmFilter, u32 fxTable) {
    mChannels = std::min<u32>(channels, static_cast<u32>(mVoices.size()));
    mTable = channelTable;
    mFx = fxTable;
    if (mMem.isMapped(adpcmFilter, sizeof(mCoef))) {
        for (int i = 0; i < 32; i++) mCoef[i] = static_cast<s16>(mMem.read16(adpcmFilter + i * 2));
    }
}

// Decodes the block at the channel's current address and advances it. False at the end of the
// wave; a looping wave jumps back first.
bool DspMixer::decodeBlock(u32 base, Voice& v) {
    const u32 samplesPerBlock = mMem.read16(base + 0x64), bytesPerBlock = mMem.read16(base + 0x100);
    if (samplesPerBlock == 0 || samplesPerBlock > 16) return false;
    if (static_cast<s32>(mMem.read32(base + 0x74)) <= 0) {
        if (mMem.read16(base + 0x102) == 0) return false;
        const u32 loopStart = mMem.read32(base + 0x110), loopEnd = mMem.read32(base + 0x114);
        const u32 firstBlock = loopStart / samplesPerBlock;
        // For PCM, +0x100 is the sample format (8 or 16 bits), not the bytes a block takes. Using
        // it as a size sent streamed music 8x past its ring buffer at its loop point; the stream
        // then flooded its loader and set JASAramStream's global error flag, which silences every
        // music stream until the game restarts.
        const u32 blockBytes = bytesPerBlock == 16 ? 2 : bytesPerBlock == 8 ? 1 : bytesPerBlock;
        mMem.write32(base + 0x70, mMem.read32(base + 0x118) + firstBlock * blockBytes);
        mMem.write32(base + 0x74, loopEnd - firstBlock * samplesPerBlock);
        v.skip = static_cast<int>(loopStart % samplesPerBlock);
        v.hist1 = static_cast<s16>(mMem.read16(base + 0x104));
        v.hist2 = static_cast<s16>(mMem.read16(base + 0x106));
        if (static_cast<s32>(mMem.read32(base + 0x74)) <= 0) return false;
    }
    const u32 offset = mMem.read32(base + 0x70);
    const u32 addr = offset >= 0x80000000u ? offset : mVaram + offset;
    if (!mMem.isMapped(addr, bytesPerBlock)) return false;
    const u8* p = mMem.translate(addr);
    switch (bytesPerBlock) {
    case 9:
    case 5: {  // AFC: one header byte, then 4-bit (9-byte blocks) or 2-bit (5-byte blocks) deltas
        const s32 delta = 1 << (p[0] >> 4);
        const int idx = p[0] & 15;
        s32 nibbles[16];
        if (bytesPerBlock == 9) {
            for (int i = 0; i < 16; i++) {
                const s32 n = (i & 1) ? (p[1 + i / 2] & 15) : (p[1 + i / 2] >> 4);
                nibbles[i] = n >= 8 ? n - 16 : n;
            }
        } else {
            for (int i = 0; i < 16; i++) {
                const s32 n = (p[1 + i / 4] >> (6 - (i & 3) * 2)) & 3;
                nibbles[i] = (n >= 2 ? n - 4 : n) * 4;
            }
        }
        for (int i = 0; i < 16; i++) {
            const s64 s = (static_cast<s64>(delta * nibbles[i]) * 2048 + static_cast<s64>(v.hist1) * mCoef[idx * 2] + static_cast<s64>(v.hist2) * mCoef[idx * 2 + 1]) >> 11;
            const s32 out = clamp16(static_cast<s32>(s));
            v.block[i] = static_cast<s16>(out);
            v.hist2 = v.hist1;
            v.hist1 = out;
        }
        break;
    }
    case 8:  // PCM8
        v.block[0] = static_cast<s16>(static_cast<s8>(p[0]) * 256);
        break;
    case 16:  // PCM16 big-endian
        v.block[0] = static_cast<s16>((p[0] << 8) | p[1]);
        break;
    default:
        return false;
    }
    mMem.write32(base + 0x70, offset + (bytesPerBlock == 16 ? 2 : bytesPerBlock == 8 ? 1 : bytesPerBlock));
    mMem.write32(base + 0x74, mMem.read32(base + 0x74) - samplesPerBlock);
    v.blockLeft = static_cast<int>(samplesPerBlock);
    v.blockPos = 0;
    return true;
}

bool DspMixer::fetch(u32 base, Voice& v, s32& out) {
    for (;;) {
        if (v.blockLeft == 0 && !decodeBlock(base, v)) return false;
        v.blockLeft--;
        const s32 s = v.block[v.blockPos++];
        if (v.skip > 0) {
            v.skip--;
            continue;
        }
        out = s;
        return true;
    }
}

void DspMixer::renderSubframe(u32 index) {
    if (!mTable || !mLeft || !mRight) return;
    s32 bus[BusCount][kSubframe] = {};
    s32* left = bus[FrontL];
    s32* right = bus[FrontR];

    // FX lines, first half (as the DSP does it before the voices): each line's delayed block (the
    // oldest of its ring) is read, run through its 8-tap FIR (the 8 samples before it as history,
    // taps in 1.15) and mixed into its two output buses at their volumes (1.15). The filtered block
    // also starts the line's send bus, so the voices' sends add to it and the sum goes back into the
    // ring after them: that is the echo's feedback.
    struct Line {
        bool on = false;
        u32 slot = 0;
    };
    Line lines[4];
    if (mEffects && mFx && mMem.isMapped(mFx, 4 * 0x20)) {
        for (u32 n = 0; n < 4; n++) {
            const u32 fb = mFx + n * 0x20;
            const u32 enable = mMem.read16(fb), blocks = mMem.read16(fb + 2), buffer = mMem.read32(fb + 4);
            if (!enable || !blocks || !mMem.isMapped(buffer, blocks * kSubframe * 2)) continue;
            if (mFxIndex[n] >= blocks) mFxIndex[n] = 0;
            const u32 slot = buffer + mFxIndex[n] * kSubframe * 2;
            s32 work[8 + kSubframe];
            for (int i = 0; i < 8; i++) work[i] = mFxHistory[n][i];
            for (int i = 0; i < kSubframe; i++) work[8 + i] = static_cast<s16>(mMem.read16(slot + i * 2));
            for (int i = 0; i < 8; i++) mFxHistory[n][i] = work[kSubframe + i];
            s32 taps[8];
            for (int j = 0; j < 8; j++) taps[j] = static_cast<s16>(mMem.read16(fb + 0x10 + j * 2));
            auto filter = [&] {
                for (int i = 0; i < kSubframe; i++) {
                    s64 acc = 0;
                    for (int j = 0; j < 8; j++) acc += static_cast<s64>(work[i + j]) * taps[j];
                    work[i] = clamp16(static_cast<s32>(acc >> 15));
                }
            };
            if (enable & 1) filter();
            for (u32 d = 0; d < 2; d++) {
                const int b = busOf(mMem.read16(fb + 8 + d * 4));
                const s32 volume = static_cast<s16>(mMem.read16(fb + 0xA + d * 4));
                if (b < 0 || volume == 0) continue;
                for (int i = 0; i < kSubframe; i++) bus[b][i] += static_cast<s32>((static_cast<s64>(work[i]) * volume) >> 15);
            }
            if (enable & 2) filter();
            for (int i = 0; i < kSubframe; i++) bus[Send0 + n][i] = work[i];
            lines[n].on = true, lines[n].slot = slot;
        }
    }
    for (u32 c = 0; c < mChannels; c++) {
        const u32 base = mTable + c * kChannelSize;
        if (mMem.read16(base) == 0 || mMem.read16(base + 2) != 0) continue;  // inactive, or finished and awaiting the game
        if (mMem.read16(base + 0x10A) != 0) {  // forced stop
            mMem.write16(base + 2, 1);
            continue;
        }
        Voice& v = mVoices[c];
        if (mMem.read16(base + 0x08) != 0) {  // just started
            mMem.write16(base + 0x08, 0);
            v = Voice{};
            const u32 bytes = mMem.read16(base + 0x100);
            const u32 skip = mMem.read32(base + 0x68);
            const u32 pcmSkip = bytes == 8 ? skip : bytes == 16 ? skip * 2 : 0;
            mMem.write32(base + 0x70, mMem.read32(base + 0x118) + pcmSkip);
            mMem.write32(base + 0x74, mMem.read32(base + 0x114) - (pcmSkip ? skip : 0));
        }
        if (mMem.read16(base + 0x0C) != 0) continue;  // paused

        // Decode and resample one subframe.
        const u32 bytes = mMem.read16(base + 0x100);
        const bool osc = bytes == 0 || bytes == 1 || bytes == 3;
        if (bytes != 9 && bytes != 5 && bytes != 8 && bytes != 16 && !(osc && mEffects)) continue;  // other sources: not made
        const u32 pitch = mMem.read16(base + 0x04);
        s32 samples[kSubframe];
        bool ended = false;
        if (osc) {
            // Oscillators: a square (50% or 25%) at +-0x4000, or a full-scale saw; one period is
            // 131072 / pitch samples (32 at pitch 1.0). They play until the game stops them.
            for (int i = 0; i < kSubframe; i++) {
                const u32 p = v.phase & 0x1FFFF;
                samples[i] = bytes == 1 ? static_cast<s16>(static_cast<u16>(p >> 1)) : (bytes == 0 ? p < 0x10000 : p < 0x8000) ? 0x4000 : -0x4000;
                v.phase += pitch;
            }
        } else {
            for (int i = 0; i < kSubframe; i++) {
                samples[i] = ended ? 0 : interpolate(v.window, v.frac);
                v.frac += pitch;
                while (v.frac >= 4096 && !ended) {
                    v.frac -= 4096;
                    s32 next = 0;
                    if (!fetch(base, v, next)) ended = true;
                    v.window[0] = v.window[1], v.window[1] = v.window[2], v.window[2] = v.window[3], v.window[3] = next;
                }
            }
        }

        // The voice's own filters (JASTrack::updateChannel): FIR8 when the mode's low bits are set
        // (8 taps, 1.15, identity by default), then IIR when bit 0x20 is (y = b0 x + b1 x1 + a1 y1 +
        // a2 y2, 1.15: JASCalc's cutoff table has unity gain at DC in that form), then the distance
        // low-pass (+0x150, 0 = off).
        if (mEffects) {
            const u32 mode = mMem.read16(base + 0x108);
            if (mode & 0x1F) {
                s32 h[8];
                for (int k = 0; k < 8; k++) h[k] = static_cast<s16>(mMem.read16(base + 0x120 + k * 2));
                for (int i = 0; i < kSubframe; i++) {
                    for (int k = 7; k > 0; k--) v.fir[k] = v.fir[k - 1];
                    v.fir[0] = samples[i];
                    s64 acc = 0;
                    for (int k = 0; k < 8; k++) acc += static_cast<s64>(v.fir[k]) * h[k];
                    samples[i] = clamp16(static_cast<s32>(acc >> 15));
                }
            }
            if (mode & 0x20) {
                const s32 b0 = static_cast<s16>(mMem.read16(base + 0x148)), b1 = static_cast<s16>(mMem.read16(base + 0x14A));
                const s32 a1 = static_cast<s16>(mMem.read16(base + 0x14C)), a2 = static_cast<s16>(mMem.read16(base + 0x14E));
                for (int i = 0; i < kSubframe; i++) {
                    const s64 acc = static_cast<s64>(b0) * samples[i] + static_cast<s64>(b1) * v.x1 + static_cast<s64>(a1) * v.y1 + static_cast<s64>(a2) * v.y2;
                    const s32 y = clamp16(static_cast<s32>(acc >> 15));
                    v.x2 = v.x1, v.x1 = samples[i], v.y2 = v.y1, v.y1 = y;
                    samples[i] = y;
                }
            }
            const s32 dist = static_cast<s16>(mMem.read16(base + 0x150));
            if (dist > 0) {
                for (int i = 0; i < kSubframe; i++) {
                    v.dist += static_cast<s32>((static_cast<s64>(samples[i] - v.dist) * (32768 - dist)) >> 15);
                    samples[i] = v.dist;
                }
            }
        }

        // Auto-mixer voices (streamed music) carry one volume and a position; the others use mixer
        // entries. Volumes are 1.15, and a voice mixes in at (sample * volume) >> 16.
        if (mMem.read16(base + 0x58) != 0) {
            const s32 target = static_cast<s16>(mMem.read16(base + 0x56)), current = static_cast<s16>(mMem.read16(base + 0x54));
            mMem.write16(base + 0x54, static_cast<u16>(target));
            const u32 position = mMem.read16(base + 0x50);
            const double quarter = 1.5707963267948966 / 127.0;
            const double x = ((position >> 8) & 0x7F) * quarter, y = (position & 0x7F) * quarter;
            const double fold = std::cos(y) + std::sin(y) * kBackFold;  // stereo has no back speakers
            const s64 gainL = static_cast<s64>(std::cos(x) * fold * 32768), gainR = static_cast<s64>(std::sin(x) * fold * 32768);
            for (int i = 0; i < kSubframe; i++) {
                const s64 volume = current + (target - current) * i / kSubframe;
                left[i] += static_cast<s32>((samples[i] * volume * gainL) >> 31);
                right[i] += static_cast<s32>((samples[i] * volume * gainR) >> 31);
            }
        } else {
            // Each mixer entry ramps from its current volume to its target over the subframe.
            for (u32 m = 0; m < 6; m++) {
                const u32 e = base + 0x10 + m * 8;
                const int b = busOf(mMem.read16(e));
                const s32 target = static_cast<s16>(mMem.read16(e + 2)), current = static_cast<s16>(mMem.read16(e + 4));
                mMem.write16(e + 4, static_cast<u16>(target));
                if (b < 0 || (target == 0 && current == 0) || (b >= Send0 && !lines[b - Send0].on)) continue;
                s32* out = bus[b];
                for (int i = 0; i < kSubframe; i++) {
                    const s32 gain = current + (target - current) * i / kSubframe;
                    out[i] += static_cast<s32>((static_cast<s64>(samples[i]) * gain) >> 16);
                }
            }
        }
        if (ended) mMem.write16(base + 2, 1);
    }

    // G2C_DSP_LOG=1 (testing): every 2000 subframes, the FX lines and what the voices use.
    static const bool dspLog = std::getenv("G2C_DSP_LOG") != nullptr;
    if (dspLog) {
        static u32 tick = 0;
        if (++tick % 2000 == 0) {
            std::string fx;
            for (u32 n = 0; n < 4 && mFx && mMem.isMapped(mFx, 0x80); n++) {
                const u32 fb = mFx + n * 0x20;
                char b[96];
                std::snprintf(b, sizeof(b), " [%u: en %X blk %u buf %08X out %X/%d %X/%d]", n, mMem.read16(fb), mMem.read16(fb + 2), mMem.read32(fb + 4), mMem.read16(fb + 8),
                              static_cast<s16>(mMem.read16(fb + 0xA)), mMem.read16(fb + 0xC), static_cast<s16>(mMem.read16(fb + 0xE)));
                fx += b;
            }
            std::map<u32, int> busUse, modes, kinds;
            for (u32 c = 0; c < mChannels; c++) {
                const u32 base = mTable + c * kChannelSize;
                if (mMem.read16(base) == 0) continue;
                kinds[mMem.read16(base + 0x100)]++;
                modes[mMem.read16(base + 0x108)]++;
                for (u32 m = 0; m < 6; m++)
                    if (mMem.read16(base + 0x12 + m * 8)) busUse[mMem.read16(base + 0x10 + m * 8)]++;
            }
            std::string t = "[dsp] fx table " + std::to_string(mFx) + fx + " | buses";
            for (auto& [k, v] : busUse) { char b[32]; std::snprintf(b, sizeof(b), " %04X:%d", k, v); t += b; }
            t += " | modes";
            for (auto& [k, v] : modes) { char b[32]; std::snprintf(b, sizeof(b), " %X:%d", k, v); t += b; }
            t += " | sources";
            for (auto& [k, v] : kinds) { char b[32]; std::snprintf(b, sizeof(b), " %u:%d", k, v); t += b; }
            std::fprintf(stderr, "%s%c", t.c_str(), 10);
        }
    }

    // FX lines, second half: each line's send bus (its filtered echo plus the voices' sends) goes
    // into the slot read above, and the ring moves on one block.
    for (u32 n = 0; n < 4; n++) {
        if (!lines[n].on) continue;
        for (int i = 0; i < kSubframe; i++) mMem.write16(lines[n].slot + i * 2, static_cast<u16>(clamp16(bus[Send0 + n][i])));
        mFxIndex[n] = (mFxIndex[n] + 1) % std::max<u32>(1, mMem.read16(mFx + n * 0x20 + 2));
    }

    const u32 l = mLeft + index * kSubframe * 2, r = mRight + index * kSubframe * 2;
    if (!mMem.isMapped(l, kSubframe * 2) || !mMem.isMapped(r, kSubframe * 2)) return;
    for (int i = 0; i < kSubframe; i++) {
        mMem.write16(l + i * 2, static_cast<u16>(clamp16(static_cast<s32>(left[i] * mLevel))));
        mMem.write16(r + i * 2, static_cast<u16>(clamp16(static_cast<s32>(right[i] * mLevel))));
    }
}

}  // namespace g2c
