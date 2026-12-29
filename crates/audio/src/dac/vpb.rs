//! Voice parameter blocks: one 0xC0-word block per voice in main memory, written by the game
//! and updated by the program. The first 0x80 words are the program's working state and are
//! written back after each frame; the rest is read-only parameters.

use sb4_runtime::Mem;

/// Words in a block.
pub const WORDS: usize = 0xC0;
/// Words the program writes back.
pub const WRITTEN_WORDS: usize = 0x80;

// Working state (words 0x00-0x7F).
pub const ENABLED: usize = 0x00;
pub const DONE: usize = 0x01;
/// Raw samples per output sample, 4.12 fixed point.
pub const RESAMPLING_RATIO: usize = 0x02;
pub const RESET: usize = 0x04;
pub const END_REACHED: usize = 0x05;
pub const USE_CONSTANT_SAMPLE: usize = 0x06;
/// Six mixing destinations of four words: buffer id, target volume, current volume, unused.
pub const CHANNELS: usize = 0x08;
/// Surround position: `0XXXXXXX0YYYYYYY`, 0x7F = fully left / front.
pub const DOLBY_POSITION: usize = 0x28;
pub const DOLBY_REVERB_FACTOR: usize = 0x29;
pub const DOLBY_VOLUME_CURRENT: usize = 0x2A;
pub const DOLBY_VOLUME_TARGET: usize = 0x2B;
pub const USE_DOLBY_VOLUME: usize = 0x2C;
/// Fractional sample position, 0.12 fixed point.
pub const POSITION_FRACTION: usize = 0x30;
pub const AFC_REMAINING_DECODED: usize = 0x32;
pub const CONSTANT_SAMPLE: usize = 0x33;
pub const CURRENT_POSITION: usize = 0x34;
pub const SAMPLES_BEFORE_LOOP: usize = 0x36;
pub const CURRENT_ARAM_ADDRESS: usize = 0x38;
pub const REMAINING_LENGTH: usize = 0x3A;
/// The last four resampled inputs, kept for the next frame's interpolation.
pub const RESAMPLE_HISTORY: usize = 0x3C;
pub const BIQUAD_XN1: usize = 0x54;
pub const BIQUAD_XN2: usize = 0x55;
pub const BIQUAD_YN1: usize = 0x56;
pub const BIQUAD_YN2: usize = 0x57;
/// The last decoded AFC block; its last two samples are the decoder's history.
pub const AFC_SAMPLES: usize = 0x58;
pub const AFC_YN2: usize = 0x66;
pub const AFC_YN1: usize = 0x67;
pub const LOW_PASS_YN1: usize = 0x68;
pub const LOW_PASS_XN1: usize = 0x69;

// Parameters (words 0x80-0xBF).
pub const SOURCE: usize = 0x80;
pub const LOOPING: usize = 0x81;
pub const LOOP_YN1: usize = 0x82;
pub const LOOP_YN2: usize = 0x83;
/// Bits 0-4: variable FIR size; bit 5: biquad filter on.
pub const FILTERS: usize = 0x84;
pub const END_REQUESTED: usize = 0x85;
pub const LOOP_ADDRESS: usize = 0x88;
pub const LOOP_START_POSITION: usize = 0x8A;
pub const BASE_ADDRESS: usize = 0x8C;
pub const BIQUAD_BN1: usize = 0xA4;
pub const BIQUAD_BN2: usize = 0xA5;
pub const BIQUAD_AN1: usize = 0xA6;
pub const BIQUAD_AN2: usize = 0xA7;
pub const LOW_PASS_COEFF: usize = 0xA8;

/// Where a voice's raw samples come from.
pub mod source {
    pub const SQUARE_WAVE: u16 = 0;
    pub const SAW_WAVE: u16 = 1;
    pub const SQUARE_WAVE_25PCT: u16 = 3;
    pub const CONST_PATTERN_1: u16 = 4;
    /// Two-bit AFC ADPCM, 16 samples in 5 bytes.
    pub const AFC_LQ: u16 = 5;
    pub const CONST_PATTERN_0: u16 = 7;
    pub const PCM8: u16 = 8;
    /// Four-bit AFC ADPCM, 16 samples in 9 bytes.
    pub const AFC_HQ: u16 = 9;
    pub const CONST_PATTERN_0_VARIABLE_STEP: u16 = 10;
    pub const CONST_PATTERN_2: u16 = 11;
    pub const CONST_PATTERN_3: u16 = 12;
    pub const PCM16: u16 = 16;
    /// 16-bit samples read straight from main memory (no "ARAM" base).
    pub const PCM16_MRAM: u16 = 33;
}

/// One voice's block, as host-order words.
#[derive(Clone)]
pub struct Vpb {
    pub w: [u16; WORDS],
}

impl Vpb {
    pub fn zeroed() -> Vpb {
        Vpb { w: [0; WORDS] }
    }

    /// Reads a block from guest memory; `None` if it is not in RAM.
    pub fn load(mem: Mem, addr: u32) -> Option<Vpb> {
        let bytes = mem.bytes(addr, (WORDS * 2) as u32)?;
        let mut vpb = Vpb::zeroed();
        for (word, pair) in vpb.w.iter_mut().zip(bytes.chunks_exact(2)) {
            *word = u16::from_be_bytes([pair[0], pair[1]]);
        }
        Some(vpb)
    }

    /// Writes the working-state words back.
    pub fn store(&self, mem: Mem, addr: u32) {
        if !Mem::is_ram(addr, (WRITTEN_WORDS * 2) as u32) {
            return;
        }
        let mut bytes = [0u8; WRITTEN_WORDS * 2];
        for (pair, word) in bytes.chunks_exact_mut(2).zip(&self.w[..WRITTEN_WORDS]) {
            pair.copy_from_slice(&word.to_be_bytes());
        }
        mem.write_bytes(addr, &bytes);
    }

    #[inline]
    pub fn s(&self, at: usize) -> i16 {
        self.w[at] as i16
    }

    #[inline]
    pub fn set_s(&mut self, at: usize, value: i16) {
        self.w[at] = value as u16;
    }

    /// A 32-bit value kept as high word, low word.
    #[inline]
    pub fn get32(&self, at: usize) -> u32 {
        (self.w[at] as u32) << 16 | self.w[at + 1] as u32
    }

    #[inline]
    pub fn set32(&mut self, at: usize, value: u32) {
        self.w[at] = (value >> 16) as u16;
        self.w[at + 1] = value as u16;
    }

    #[inline]
    pub fn flag(&self, at: usize) -> bool {
        self.w[at] != 0
    }

    #[inline]
    pub fn set_flag(&mut self, at: usize, value: bool) {
        self.w[at] = value as u16;
    }

    /// Channel `i`'s word `field` (0 id, 1 target volume, 2 current volume).
    #[inline]
    pub fn channel(i: usize, field: usize) -> usize {
        CHANNELS + 4 * i + field
    }
}

/// A reverb parameter block: 16 words, four of them in a row.
pub struct ReverbPb {
    pub w: [u16; 16],
}

impl ReverbPb {
    pub const WORDS: usize = 16;

    pub fn load(mem: Mem, addr: u32) -> Option<ReverbPb> {
        let bytes = mem.bytes(addr, (Self::WORDS * 2) as u32)?;
        let mut pb = ReverbPb { w: [0; 16] };
        for (word, pair) in pb.w.iter_mut().zip(bytes.chunks_exact(2)) {
            *word = u16::from_be_bytes([pair[0], pair[1]]);
        }
        Some(pb)
    }

    /// Bit 0: filter before mixing to the destinations; bit 1: after.
    pub fn enabled(&self) -> u16 {
        self.w[0]
    }

    /// Size of the delay line in 0x50-sample blocks.
    pub fn circular_buffer_size(&self) -> u16 {
        self.w[1]
    }

    pub fn circular_buffer_base(&self) -> u32 {
        (self.w[2] as u32) << 16 | self.w[3] as u32
    }

    /// Destination `i` (0 or 1): buffer id and 1.15 volume.
    pub fn destination(&self, i: usize) -> (u16, i16) {
        (self.w[4 + 2 * i], self.w[5 + 2 * i] as i16)
    }

    pub fn filter_coeff(&self, i: usize) -> i16 {
        self.w[8 + i] as i16
    }
}
