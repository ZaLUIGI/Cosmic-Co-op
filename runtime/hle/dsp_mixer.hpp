#pragma once

// Native replacement for the DSP program JAudio2 uses. The game keeps a table of 64 channels in
// main memory (JASDsp::TChannel, 0x180 bytes each, big-endian); each DSP subframe (80 samples at
// 32 kHz) this reads the table, decodes and resamples every active voice, mixes the result into
// the left and right buffers the game supplied, and updates the fields the game watches:
//   +0x000 active, +0x002 finished, +0x004 pitch (0x1000 = 1.0), +0x008 start flag, +0x00C pause,
//   +0x010 six mixer entries {bus, target volume, current volume, flags},
//   +0x050..+0x058 auto mixer: pan in the top byte of +0x050, current and target volume, enable,
//   +0x064 samples per block, +0x068 PCM start skip, +0x070 current address, +0x074 samples left,
//   +0x100 bytes per block, +0x102 loop flag, +0x104/+0x106 loop predictor history,
//   +0x10A forced stop, +0x110 loop start, +0x114 loop end, +0x118 start address,
//   +0x108 filter mode (bit 0x20: IIR, low bits: FIR8), +0x120 FIR8 taps, +0x148 IIR coefficients,
//   +0x150 distance low-pass.
//
// Effects (setEffects): the four FX lines (JASDsp::FxBuf, 0x20 bytes each: +0 enable, +2 delay in
// 80-sample blocks, +4 delay buffer, +8/+A and +C/+E two output buses and volumes, +0x10 eight FIR
// taps), which take the send buses 0x0DC0, 0x0E20, 0x0E80 and 0x0EE0 as their inputs; per-voice
// FIR8 and IIR filters; and the oscillator voices (+0x100 = 0 square, 1 saw, 3 25% square).

#include "memory.hpp"

#include <array>

namespace g2c {

class DspMixer {
public:
    explicit DspMixer(WiiMemory& mem) : mMem(mem) {}

    void setVaram(u32 base) { mVaram = base; }
    void setupTable(u32 channels, u32 channelTable, u32 adpcmFilter, u32 fxTable = 0);
    void setEffects(bool on) { mEffects = on; }
    void setLevel(float level) { mLevel = level; }
    void startFrame(u32 leftBuffer, u32 rightBuffer) { mLeft = leftBuffer, mRight = rightBuffer; }

    // Mixes subframe `index` of the current frame into the game's buffers.
    void renderSubframe(u32 index);

    // The ADPCM filter pairs the game gave (AFC: 16 of them, as setupTable found them).
    const s16* coefs() const { return mCoef; }

private:
    static constexpr int kSubframe = 80;
    struct Voice {
        s16 block[16] = {};
        int blockLeft = 0, blockPos = 0;
        int skip = 0;                  // decoded samples to drop after a loop
        s32 hist1 = 0, hist2 = 0;      // ADPCM predictor
        s32 window[4] = {};            // resampler history
        u32 frac = 0;                  // resampler position, 12 fractional bits
        u32 phase = 0;                 // oscillator position
        s32 fir[8] = {};               // FIR8 input history (newest first)
        s32 x1 = 0, x2 = 0, y1 = 0, y2 = 0;  // IIR history
        s32 dist = 0;                  // distance low-pass state
    };
    // The mix buses of one subframe (JASDsp's DSP memory addresses, 0x60 apart). The back buses
    // go straight into the front ones (stereo has no back speakers).
    enum Bus { FrontL, FrontR, Send0, Send1, Send2, Send3, BusCount };
    static int busOf(u32 address);

    bool fetch(u32 base, Voice& v, s32& out);
    bool decodeBlock(u32 base, Voice& v);

    WiiMemory& mMem;
    u32 mVaram = 0, mChannels = 0, mTable = 0, mLeft = 0, mRight = 0;
    float mLevel = 1.0f;
    u32 mFx = 0;
    bool mEffects = true;
    u32 mFxIndex[4] = {};       // each FX line's current delay block
    s32 mFxHistory[4][8] = {};  // the last 8 samples read from each line
    s16 mCoef[32] = {};
    std::array<Voice, 64> mVoices;
};

}  // namespace g2c
