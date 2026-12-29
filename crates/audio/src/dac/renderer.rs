//! The program's mixer: renders one 0x50-sample frame at a time from the voice parameter
//! blocks into the main, auxiliary and reverb buffers, and writes the main left and right
//! buffers to the output addresses the game gave.
//!
//! Integer behaviour follows the DSP's fixed-point formats. Two places differ from Dolphin's
//! port on purpose: sums into a mixing buffer saturate (the DSP stores 16-bit results with
//! saturation; wrapping turns loud passages into loud clicks), and the fixed surround fold-down
//! factor 0xB820 is the signed 1.15 value it is on the DSP (-0.56), not 1.44.
//!
//! With the console set to surround, the game mixes sounds by where they are around the player
//! into the back buffers too, which the program then folds into its two outputs at the end of
//! each frame. That step is not known (Dolphin's port leaves it out too); in its place the back
//! buffers are folded as Dolby Pro Logic II ([`Surround::ProLogic`], `prologic.rs`), or handed
//! out beside the front for a device's rear speakers ([`Surround::Rear`]). Set to stereo
//! ([`Surround::Off`]), the program runs as Dolphin has it: the back buffers are kept, a little
//! quieter each frame, and never heard (the game puts nothing in them then).

use super::decode;
use super::prologic::Encoder;
use super::vpb::{self, ReverbPb, Vpb, source};
use sb4_runtime::Mem;

/// Samples per frame (2.5 ms at 32 kHz).
pub const FRAME: usize = 0x50;
type Buffer = [i16; FRAME];

/// Mixing buffers, by the DSP data-memory address the game uses as their id.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
enum Buf {
    FrontLeft,
    FrontRight,
    BackLeft,
    BackRight,
    FrontLeftReverb,
    FrontRightReverb,
    BackLeftReverb,
    BackRightReverb,
    Unk0Reverb,
    Unk1Reverb,
    Unk0,
    Unk1,
    Unk2,
}
const BUFFERS: usize = 13;

impl Buf {
    fn for_id(id: u16) -> Option<Buf> {
        Some(match id {
            0x0D00 => Buf::FrontLeft,
            0x0D60 => Buf::FrontRight,
            0x0F40 => Buf::BackLeft,
            0x0CA0 => Buf::BackRight,
            0x0E80 => Buf::FrontLeftReverb,
            0x0EE0 => Buf::FrontRightReverb,
            0x0C00 => Buf::BackLeftReverb,
            0x0C50 => Buf::BackRightReverb,
            0x0DC0 => Buf::Unk0Reverb,
            0x0E20 => Buf::Unk1Reverb,
            0x09A0 => Buf::Unk0,
            0x0FA0 => Buf::Unk1,
            0x0B00 => Buf::Unk2,
            _ => return None,
        })
    }
}

/// The reverb parameter blocks' buffers, in block order.
const REVERB_BUFFERS: [Buf; 4] = [Buf::Unk0Reverb, Buf::Unk1Reverb, Buf::FrontLeftReverb, Buf::FrontRightReverb];

/// Raw samples one frame can need: a 4:1 ratio of 0xFFFF reads 0x50F, plus a block of slack for
/// decoders that work in 16-sample blocks.
const RAW_MAX: usize = 0x510 + 0x10;

#[inline]
fn sat16(v: i64) -> i16 {
    v.clamp(-0x8000, 0x7FFF) as i16
}

/// Multiplies a buffer by an unsigned fixed-point volume with `int_bits` integer bits.
fn apply_volume(buf: &mut Buffer, vol: u16, int_bits: u32) {
    for s in buf.iter_mut() {
        let v = (*s as i32 * vol as i32) >> (16 - int_bits);
        *s = sat16(v as i64);
    }
}

/// Adds `src` into `dst` with a volume ramp: `vol` and `step` are 16.16, the volume's high half
/// a 1.15 factor applied as `(v * s) >> 16`. Returns the volume after the last sample.
fn add_with_ramp(dst: &mut Buffer, src: &Buffer, mut vol: i32, step: i32) -> i32 {
    if vol == 0 && step == 0 {
        return vol;
    }
    for (d, &s) in dst.iter_mut().zip(src) {
        *d = sat16(*d as i64 + (((vol >> 16) * s as i32) >> 16) as i64);
        vol = vol.wrapping_add(step);
    }
    vol
}

/// Adds `src` into `dst` with a 1.15 volume.
fn add_with_volume(dst: &mut [i16], src: &[i16], vol: i16) {
    for (d, &s) in dst.iter_mut().zip(src) {
        let v = (s as i32 * vol as i32) >> 15;
        *d = sat16(*d as i64 + v.clamp(-0x8000, 0x7FFF) as i64);
    }
}

/// What becomes of the back buffers, which the game mixes into with the console set to surround.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Surround {
    /// The console is set to stereo: as Dolphin has the program, the back buffers are never heard.
    #[default]
    Off,
    /// Folded into the two outputs as Dolby Pro Logic II, for a receiver that decodes it.
    ProLogic,
    /// Handed out beside the two outputs (see [`Renderer::take_rear`]), for a device's rear
    /// speakers.
    Rear,
}

/// A sample as the program renders it with [`Surround::Rear`]: front left and right (as written
/// to the outputs), back left and right.
pub type RearSample = [i16; 4];

/// The most samples of [`RearSample`]s kept for the taking: a second.
const REAR_MAX: usize = 32_000;

/// Things worth telling the user about, reported once each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Notice {
    UnknownSource(u16),
    /// A voice mixed into a buffer the program does not have.
    UnknownBuffer(u16),
    /// A reverb block returned into a buffer the program does not have.
    UnknownReverbDestination(u16),
}

pub struct Renderer {
    prepared: bool,
    output_left: u32,
    output_right: u32,
    output_volume: u16,
    bufs: [Buffer; BUFFERS],
    vpb_base: u32,
    sine_table: [i16; 0x80],
    const_patterns: [i16; 0x100],
    resampling_coeffs: [i16; 0x100],
    afc_coeffs: [i16; 0x20],
    aram_base: u32,
    reverb_pb_base: u32,
    reverb_frames: [u16; 4],
    reverb_last8: [[i16; 8]; 4],
    pub notices: Vec<Notice>,
    /// Off: voices play dry (no reverb return, filters or made tones); the delay lines keep running.
    effects: bool,
    surround: Surround,
    encoder: Encoder,
    /// With [`Surround::Rear`]: the samples rendered since they were last taken.
    rear: Vec<RearSample>,
}

impl Default for Renderer {
    fn default() -> Self {
        Renderer {
            prepared: false,
            output_left: 0,
            output_right: 0,
            output_volume: 0,
            bufs: [[0; FRAME]; BUFFERS],
            vpb_base: 0,
            sine_table: [0; 0x80],
            const_patterns: [0; 0x100],
            resampling_coeffs: [0; 0x100],
            afc_coeffs: [0; 0x20],
            aram_base: 0,
            reverb_pb_base: 0,
            reverb_frames: [0; 4],
            reverb_last8: [[0; 8]; 4],
            notices: Vec::new(),
            effects: true,
            surround: Surround::Off,
            encoder: Encoder::default(),
            rear: Vec::new(),
        }
    }
}

fn read_words<const N: usize>(mem: Mem, addr: u32) -> [i16; N] {
    let mut out = [0i16; N];
    if let Some(bytes) = mem.bytes(addr, (N * 2) as u32) {
        decode::pcm16(bytes, &mut out);
    }
    out
}

impl Renderer {
    pub fn set_vpb_base(&mut self, addr: u32) {
        self.vpb_base = addr;
    }

    /// Command 01's tables: resampling filter (0x100 words), then 4 x 0x40 constant patterns,
    /// then the 0x80-entry sine table, all at `tables`; AFC coefficients at `afc`.
    pub fn load_tables(&mut self, mem: Mem, tables: u32, afc: u32) {
        self.resampling_coeffs = read_words(mem, tables);
        self.const_patterns = read_words(mem, tables.wrapping_add(0x200));
        self.sine_table = read_words(mem, tables.wrapping_add(0x400));
        self.afc_coeffs = read_words(mem, afc);
    }

    pub fn set_reverb_pb_base(&mut self, addr: u32) {
        self.reverb_pb_base = addr;
    }

    pub fn set_effects(&mut self, on: bool) {
        self.effects = on;
    }

    pub fn set_aram_base(&mut self, addr: u32) {
        self.aram_base = addr;
    }

    pub fn set_surround(&mut self, surround: Surround) {
        self.surround = surround;
        self.rear.clear();
    }

    /// With [`Surround::Rear`]: the samples rendered since the last call, oldest first.
    pub fn take_rear(&mut self) -> Vec<RearSample> {
        std::mem::take(&mut self.rear)
    }

    pub fn set_output(&mut self, volume: u16, left: u32, right: u32) {
        self.output_volume = volume;
        self.output_left = left;
        self.output_right = right;
    }

    fn notice(&mut self, notice: Notice) {
        if !self.notices.contains(&notice) {
            self.notices.push(notice);
        }
    }

    pub fn prepare_frame(&mut self, mem: Mem) {
        if self.prepared {
            return;
        }
        self.bufs[Buf::FrontLeft as usize] = [0; FRAME];
        self.bufs[Buf::FrontRight as usize] = [0; FRAME];
        if self.surround == Surround::Off {
            apply_volume(&mut self.bufs[Buf::BackLeft as usize], 0x6784, 1);
            apply_volume(&mut self.bufs[Buf::BackRight as usize], 0x6784, 1);
        } else {
            // Heard: each frame's own, as the front's.
            self.bufs[Buf::BackLeft as usize] = [0; FRAME];
            self.bufs[Buf::BackRight as usize] = [0; FRAME];
        }

        // Reverb returns from the delay lines, then last frame's surround reverb sends folded
        // into the front reverb buffers.
        self.apply_reverb(mem, false);
        let back_left = self.bufs[Buf::BackLeftReverb as usize];
        let back_right = self.bufs[Buf::BackRightReverb as usize];
        let fold = 0xB820u16 as i16;
        add_with_volume(&mut self.bufs[Buf::FrontLeftReverb as usize], &back_left, 0x7FFF);
        add_with_volume(&mut self.bufs[Buf::FrontRightReverb as usize], &back_left, fold);
        add_with_volume(&mut self.bufs[Buf::FrontLeftReverb as usize][..0x28], &back_right[0x28..], fold);
        add_with_volume(&mut self.bufs[Buf::FrontRightReverb as usize][..0x28], &back_right[0x28..], 0x7FFF);
        self.bufs[Buf::BackLeftReverb as usize] = [0; FRAME];
        self.bufs[Buf::BackRightReverb as usize] = [0; FRAME];

        // Patterns 2 and 3 change every frame.
        let p2 = &mut self.const_patterns[0x80..0xC0];
        let (mut yn2, mut yn1) = (p2[0x3E] as i32, p2[0x3F] as i32);
        for i in (0..0x40).step_by(2) {
            let v = yn2.wrapping_mul(yn1).wrapping_sub((p2[i] as i32) << 16);
            yn2 = yn1;
            yn1 = p2[i] as i32;
            p2[i] = (v >> 16) as i16;
            let v = yn2.wrapping_mul(yn1).wrapping_add((p2[i + 1] as i32) << 16).wrapping_mul(2);
            yn2 = yn1;
            yn1 = p2[i + 1] as i32;
            p2[i + 1] = (v >> 16) as i16;
        }
        let p3 = &mut self.const_patterns[0xC0..0x100];
        let (yn2, yn1) = (p3[0x3E] as i32, p3[0x3F] as i32);
        let acc = yn1 as i16;
        let mut step = (p3[0] as i32).wrapping_add(yn1.wrapping_mul(yn2).wrapping_add((yn2 << 16).wrapping_add(yn1)) >> 16) as i16;
        step = (step & 0x1FF) | 0x2000;
        for (i, s) in p3.iter_mut().enumerate() {
            *s = acc.wrapping_add(((i as i32 + 1) * step as i32) as i16);
        }
        self.prepared = true;
    }

    /// Before rendering: reads each reverb block's delay line into its buffer (filtered) and
    /// mixes it to the block's destinations. After rendering: writes the buffers back to the
    /// delay lines.
    fn apply_reverb(&mut self, mem: Mem, post_rendering: bool) {
        if self.reverb_pb_base == 0 {
            return;
        }
        for idx in 0..4 {
            let Some(rpb) = ReverbPb::load(mem, self.reverb_pb_base.wrapping_add(idx as u32 * 0x20)) else {
                continue;
            };
            if rpb.enabled() == 0 {
                continue;
            }
            let block = self.reverb_frames[idx] as u32;
            let mram = rpb.circular_buffer_base().wrapping_add(block * FRAME as u32 * 2);
            let target = REVERB_BUFFERS[idx] as usize;
            if !post_rendering {
                // Eight samples of history for the 8-tap filter.
                let mut buffer = [0i16; FRAME + 8];
                buffer[..8].copy_from_slice(&self.reverb_last8[idx]);
                if let Some(bytes) = mem.bytes(mram, (FRAME * 2) as u32) {
                    decode::pcm16(bytes, &mut buffer[8..]);
                }
                self.reverb_last8[idx].copy_from_slice(&buffer[FRAME..]);
                let filter = |buffer: &mut [i16; FRAME + 8]| {
                    for i in 0..FRAME {
                        let mut sample = 0i64;
                        for j in 0..8 {
                            sample += buffer[i + j] as i64 * rpb.filter_coeff(j) as i64;
                        }
                        buffer[i] = sat16(sample >> 15);
                    }
                };
                if rpb.enabled() & 1 != 0 {
                    filter(&mut buffer);
                }
                for d in 0..2 {
                    let (id, volume) = rpb.destination(d);
                    if id == 0 || !self.effects {
                        continue;
                    }
                    match Buf::for_id(id) {
                        Some(dest) => add_with_volume(&mut self.bufs[dest as usize], &buffer[..FRAME], volume),
                        // Eight samples into a reverb buffer: the game cross-feeds its reverb
                        // blocks this way (0 into 1, 2 into 3 and back). Where that lands against
                        // each block's own delay-line read is not known; dropped, as Dolphin does.
                        None if matches!(id, 0x0DC8 | 0x0E28 | 0x0E88 | 0x0EE8) => {}
                        None => self.notice(Notice::UnknownReverbDestination(id)),
                    }
                }
                if rpb.enabled() & 2 != 0 {
                    filter(&mut buffer);
                }
                self.bufs[target].copy_from_slice(&buffer[..FRAME]);
            } else {
                if Mem::is_ram(mram, (FRAME * 2) as u32) {
                    let mut bytes = [0u8; FRAME * 2];
                    for (pair, s) in bytes.chunks_exact_mut(2).zip(&self.bufs[target]) {
                        pair.copy_from_slice(&s.to_be_bytes());
                    }
                    mem.write_bytes(mram, &bytes);
                }
                let size = rpb.circular_buffer_size();
                self.reverb_frames[idx] = if size == 0 { 0 } else { ((block + 1) % size as u32) as u16 };
            }
        }
    }

    fn vpb_addr(&self, voice: u16) -> u32 {
        self.vpb_base.wrapping_add(voice as u32 * (vpb::WORDS as u32 * 2))
    }

    pub fn add_voice(&mut self, mem: Mem, voice: u16) {
        let addr = self.vpb_addr(voice);
        let Some(mut vpb) = Vpb::load(mem, addr) else { return };
        if !vpb.flag(vpb::ENABLED) || vpb.flag(vpb::DONE) {
            return;
        }
        let mut input = [0i16; FRAME];
        self.load_input_samples(mem, &mut input, &mut vpb);

        if self.effects && vpb.w[vpb::LOW_PASS_COEFF] != 0 {
            low_pass(&mut input, &mut vpb);
        }
        let biquad = vpb.w[vpb::FILTERS] & 0x20 != 0;
        if self.effects
            && biquad
            && (vpb.s(vpb::BIQUAD_AN2) != 0
                || vpb.s(vpb::BIQUAD_AN1) != 0
                || vpb.s(vpb::BIQUAD_BN2) != 0
                || vpb.s(vpb::BIQUAD_BN1) != 0x7FFF)
        {
            biquad_filter(&mut input, &mut vpb);
        }

        if vpb.flag(vpb::USE_DOLBY_VOLUME) {
            self.mix_surround(&input, &mut vpb);
        } else {
            self.mix_channels(&input, &mut vpb);
        }

        // The reset request is consumed, except while the voice is held on a constant sample.
        if !vpb.flag(vpb::USE_CONSTANT_SAMPLE) {
            vpb.w[vpb::RESET] = 0;
        }
        vpb.store(mem, addr);
    }

    /// Positional mixing: a volume per quadrant from the sine table, to the four main and
    /// four reverb buffers.
    fn mix_surround(&mut self, input: &Buffer, vpb: &mut Vpb) {
        // This program's version doubles the positional volumes.
        const SHIFT: u32 = 15;
        if vpb.flag(vpb::END_REQUESTED) {
            let target = vpb.s(vpb::DOLBY_VOLUME_CURRENT) / 2;
            vpb.set_s(vpb::DOLBY_VOLUME_TARGET, target);
            if target == 0 {
                vpb.set_flag(vpb::DONE, true);
            }
        }
        let position = vpb.w[vpb::DOLBY_POSITION];
        let (x, y) = (((position >> 8) & 0x7F) as usize, (position & 0x7F) as usize);
        let right = self.sine_table[x] as i32;
        let back = self.sine_table[y] as i32;
        let left = self.sine_table[x ^ 0x7F] as i32;
        let front = self.sine_table[y ^ 0x7F] as i32;
        let mut quadrants = [
            ((left * front) >> SHIFT) as i16,
            ((left * back) >> SHIFT) as i16,
            ((right * front) >> SHIFT) as i16,
            ((right * back) >> SHIFT) as i16,
        ];
        let current = vpb.s(vpb::DOLBY_VOLUME_CURRENT) as i32;
        let target = vpb.s(vpb::DOLBY_VOLUME_TARGET) as i32;
        let delta = (target - current) as i16 as i32;
        let mut deltas = [0i16; 4];
        for i in 0..4 {
            deltas[i] = (((quadrants[i] as u16) as i32 * delta) >> SHIFT) as i16;
        }
        for q in quadrants.iter_mut() {
            *q = ((*q as i32 * current) >> SHIFT) as i16;
        }
        let factor = vpb.s(vpb::DOLBY_REVERB_FACTOR) as i32;
        let mut reverb = [0i16; 4];
        let mut reverb_deltas = [0i16; 4];
        for i in 0..4 {
            reverb[i] = ((quadrants[i] as i32 * factor) >> SHIFT) as i16;
            reverb_deltas[i] = ((deltas[i] as i32 * factor) >> SHIFT) as i16;
        }
        let targets = [
            (Buf::FrontLeft, quadrants[0], deltas[0]),
            (Buf::BackLeft, quadrants[1], deltas[1]),
            (Buf::FrontRight, quadrants[2], deltas[2]),
            (Buf::BackRight, quadrants[3], deltas[3]),
            (Buf::FrontLeftReverb, reverb[0], reverb_deltas[0]),
            (Buf::BackLeftReverb, reverb[1], reverb_deltas[1]),
            (Buf::FrontRightReverb, reverb[2], reverb_deltas[2]),
            (Buf::BackRightReverb, reverb[3], reverb_deltas[3]),
        ];
        for (buf, volume, volume_delta) in targets {
            add_with_ramp(&mut self.bufs[buf as usize], input, (volume as i32) << 16, ((volume_delta as i32) << 16) / FRAME as i32);
        }
        vpb.w[vpb::DOLBY_VOLUME_CURRENT] = vpb.w[vpb::DOLBY_VOLUME_TARGET];
    }

    /// Plain mixing: up to six destinations, each ramping from its current to its target
    /// volume over the frame.
    fn mix_channels(&mut self, input: &Buffer, vpb: &mut Vpb) {
        const CHANNELS: usize = 6;
        if vpb.flag(vpb::END_REQUESTED) {
            let mut all_mute = true;
            for i in 0..CHANNELS {
                let target = vpb.s(Vpb::channel(i, 2)) / 2;
                vpb.set_s(Vpb::channel(i, 1), target);
                all_mute &= target == 0;
            }
            if all_mute {
                vpb.set_flag(vpb::DONE, true);
            }
        }
        for i in 0..CHANNELS {
            let id = vpb.w[Vpb::channel(i, 0)];
            if id == 0 {
                continue;
            }
            let current = vpb.s(Vpb::channel(i, 2)) as i32;
            let delta = (vpb.s(Vpb::channel(i, 1)) as i32 - current) as i16 as i32;
            let step = (delta << 16) / FRAME as i32;
            if current == 0 && step == 0 {
                continue;
            }
            let Some(buf) = Buf::for_id(id) else {
                self.notice(Notice::UnknownBuffer(id));
                continue;
            };
            let volume = add_with_ramp(&mut self.bufs[buf as usize], input, current << 16, step);
            vpb.set_s(Vpb::channel(i, 2), (volume >> 16) as i16);
        }
    }

    pub fn finalize_frame(&mut self, mem: Mem) {
        let mut sides = [Buf::FrontLeft, Buf::FrontRight].to_vec();
        if self.surround != Surround::Off {
            sides.extend([Buf::BackLeft, Buf::BackRight]);
        }
        for buf in sides {
            apply_volume(&mut self.bufs[buf as usize], self.output_volume, 4);
        }
        match self.surround {
            Surround::Off => {}
            Surround::ProLogic => {
                let [fl, fr, bl, br] =
                    self.bufs.get_disjoint_mut([Buf::FrontLeft as usize, Buf::FrontRight as usize, Buf::BackLeft as usize, Buf::BackRight as usize]).unwrap();
                self.encoder.encode(fl, fr, bl, br);
            }
            Surround::Rear => {
                let b = &self.bufs;
                let (fl, fr, bl, br) = (Buf::FrontLeft as usize, Buf::FrontRight as usize, Buf::BackLeft as usize, Buf::BackRight as usize);
                self.rear.extend((0..FRAME).map(|i| [b[fl][i], b[fr][i], b[bl][i], b[br][i]]));
                // Nobody taking them: the oldest go.
                let excess = self.rear.len().saturating_sub(REAR_MAX);
                self.rear.drain(..excess);
            }
        }
        for (addr, buf) in [(self.output_left, Buf::FrontLeft), (self.output_right, Buf::FrontRight)] {
            if Mem::is_ram(addr, (FRAME * 2) as u32) {
                let mut bytes = [0u8; FRAME * 2];
                for (pair, s) in bytes.chunks_exact_mut(2).zip(&self.bufs[buf as usize]) {
                    pair.copy_from_slice(&s.to_be_bytes());
                }
                mem.write_bytes(addr, &bytes);
            }
        }
        self.output_left = self.output_left.wrapping_add((FRAME * 2) as u32);
        self.output_right = self.output_right.wrapping_add((FRAME * 2) as u32);
        self.apply_reverb(mem, true);
        self.prepared = false;
    }

    /// The voice's 0x50 input samples: generated, or decoded and resampled.
    fn load_input_samples(&mut self, mem: Mem, buffer: &mut Buffer, vpb: &mut Vpb) {
        if vpb.flag(vpb::USE_CONSTANT_SAMPLE) {
            buffer.fill(vpb.s(vpb::CONSTANT_SAMPLE));
            return;
        }
        // Raw samples after the four kept from the previous frame.
        let mut raw = [0i16; 4 + RAW_MAX];
        for i in 0..4 {
            raw[i] = vpb.s(vpb::RESAMPLE_HISTORY + i);
        }
        let ratio = vpb.w[vpb::RESAMPLING_RATIO] as u32;
        match vpb.w[vpb::SOURCE] {
            // The voice still runs its course, silent, so it ends when the game ends it.
            source::SQUARE_WAVE | source::SQUARE_WAVE_25PCT | source::SAW_WAVE if !self.effects => buffer.fill(0),
            s @ (source::SQUARE_WAVE | source::SQUARE_WAVE_25PCT) => {
                let shift = if s == source::SQUARE_WAVE { 1 } else { 2 };
                let mask = (1u32 << shift) - 1;
                let step = ratio << (shift - 1);
                let mut pos = (vpb.w[vpb::POSITION_FRACTION] as u32) << shift;
                for sample in buffer.iter_mut() {
                    *sample = if (pos >> 16) & mask != 0 { 0xC000u16 as i16 } else { 0x4000 };
                    pos = pos.wrapping_add(step);
                }
                vpb.w[vpb::POSITION_FRACTION] = (pos >> shift) as u16;
            }
            source::SAW_WAVE => {
                let mut pos = vpb.w[vpb::POSITION_FRACTION] as u32;
                for sample in buffer.iter_mut() {
                    *sample = pos as u16 as i16;
                    pos = pos.wrapping_add(ratio >> 1);
                }
                vpb.w[vpb::POSITION_FRACTION] = pos as u16;
            }
            s @ (source::CONST_PATTERN_0
            | source::CONST_PATTERN_0_VARIABLE_STEP
            | source::CONST_PATTERN_1
            | source::CONST_PATTERN_2
            | source::CONST_PATTERN_3) => {
                const PATTERN: u32 = 0x40;
                let (index, variable) = match s {
                    source::CONST_PATTERN_0 => (0, false),
                    source::CONST_PATTERN_0_VARIABLE_STEP => (0, true),
                    source::CONST_PATTERN_1 => (1, false),
                    source::CONST_PATTERN_2 => (2, false),
                    _ => (3, false),
                };
                let offset = index * PATTERN as usize;
                let mut pos = (vpb.w[vpb::POSITION_FRACTION] as u32) << 6;
                let step = ratio << 5;
                let back_right = self.bufs[Buf::BackRight as usize];
                for (i, sample) in buffer.iter_mut().enumerate() {
                    *sample = self.const_patterns.get(offset + (pos >> 16) as usize).copied().unwrap_or(0);
                    pos = pos.wrapping_add(step) % (PATTERN << 16);
                    if variable {
                        pos = (pos << 10).wrapping_add((back_right[i] as i32 * ratio as i32) as u32) >> 10;
                    }
                }
                vpb.w[vpb::POSITION_FRACTION] = (pos >> 6) as u16;
            }
            source::PCM8 => {
                let needed = needed_raw_samples(vpb);
                self.download_pcm(mem, &mut raw[4..], vpb, needed, 1);
                self.resample(vpb, &raw, buffer);
            }
            source::PCM16 => {
                let needed = needed_raw_samples(vpb);
                self.download_pcm(mem, &mut raw[4..], vpb, needed, 2);
                self.resample(vpb, &raw, buffer);
            }
            source::AFC_HQ | source::AFC_LQ => {
                let needed = needed_raw_samples(vpb);
                self.download_afc(mem, &mut raw[4..], vpb, needed);
                self.resample(vpb, &raw, buffer);
            }
            source::PCM16_MRAM => {
                let needed = needed_raw_samples(vpb);
                download_from_mram(mem, &mut raw[4..], vpb, needed);
                self.resample(vpb, &raw, buffer);
            }
            other => {
                self.notice(Notice::UnknownSource(other));
                buffer.fill(0);
            }
        }
    }

    /// Resamples `src` (four history samples, then the raw samples) to one frame. Up to 4:1 the
    /// program interpolates with a four-tap filter chosen by the top six bits of the fraction;
    /// beyond that it picks samples.
    fn resample(&self, vpb: &mut Vpb, src: &[i16], dst: &mut Buffer) {
        let ratio = vpb.w[vpb::RESAMPLING_RATIO] as u32;
        let mut pos = vpb.w[vpb::POSITION_FRACTION] as u32;
        let at = |i: u32| src.get(i as usize).copied().unwrap_or(0);
        if ratio >> 12 >= 4 {
            for d in dst.iter_mut() {
                pos += ratio;
                *d = at(pos >> 12);
            }
        } else {
            for d in dst.iter_mut() {
                let coeffs = ((pos & 0xFFF) >> 6) as usize * 4;
                let base = pos >> 12;
                let mut sum = 0i64;
                for i in 0..4 {
                    sum += 2 * self.resampling_coeffs[coeffs + i] as i64 * at(base + i as u32) as i64;
                }
                *d = sat16(sum >> 16);
                pos += ratio;
            }
        }
        for i in 0..4 {
            vpb.set_s(vpb::RESAMPLE_HISTORY + i, at((pos >> 12) + i as u32));
        }
        vpb.set_s(vpb::CONSTANT_SAMPLE, dst[FRAME - 1]);
        vpb.w[vpb::POSITION_FRACTION] = (pos & 0xFFF) as u16;
    }

    /// 8- or 16-bit PCM from the "ARAM" area (main memory from the base command 0E set),
    /// following the loop when the end is reached.
    fn download_pcm(&self, mem: Mem, dst: &mut [i16], vpb: &mut Vpb, count: u16, bytes: u32) {
        let count = count as usize;
        if vpb.flag(vpb::DONE) {
            dst[..count].fill(0);
            return;
        }
        if vpb.flag(vpb::RESET) {
            let position = vpb.get32(vpb::CURRENT_POSITION);
            vpb.set32(vpb::REMAINING_LENGTH, vpb.get32(vpb::LOOP_START_POSITION).wrapping_sub(position));
            vpb.set32(vpb::CURRENT_ARAM_ADDRESS, vpb.get32(vpb::BASE_ADDRESS).wrapping_add(position.wrapping_mul(bytes)));
        }
        vpb.set_flag(vpb::END_REACHED, false);
        let mut out = 0usize;
        let mut idle = 0;
        while out < count {
            if vpb.flag(vpb::END_REACHED) {
                vpb.set_flag(vpb::END_REACHED, false);
                if !vpb.flag(vpb::LOOPING) {
                    dst[out..count].fill(0);
                    vpb.set_flag(vpb::DONE, true);
                    break;
                }
                let position = vpb.get32(vpb::LOOP_ADDRESS);
                vpb.set32(vpb::CURRENT_POSITION, position);
                vpb.set32(vpb::REMAINING_LENGTH, vpb.get32(vpb::LOOP_START_POSITION).wrapping_sub(position));
                vpb.set32(vpb::CURRENT_ARAM_ADDRESS, vpb.get32(vpb::BASE_ADDRESS).wrapping_add(position.wrapping_mul(bytes)));
            }
            let n = (vpb.get32(vpb::REMAINING_LENGTH) as usize).min(count - out);
            // A loop of no length would spin forever; the program would hang, so stop the voice.
            idle = if n == 0 { idle + 1 } else { 0 };
            if idle > 2 {
                dst[out..count].fill(0);
                vpb.set_flag(vpb::DONE, true);
                break;
            }
            let addr = self.aram_base.wrapping_add(vpb.get32(vpb::CURRENT_ARAM_ADDRESS));
            match mem.bytes(addr, n as u32 * bytes) {
                Some(src) if bytes == 1 => decode::pcm8(src, &mut dst[out..out + n]),
                Some(src) => decode::pcm16(src, &mut dst[out..out + n]),
                None => dst[out..out + n].fill(0),
            }
            vpb.set32(vpb::REMAINING_LENGTH, vpb.get32(vpb::REMAINING_LENGTH) - n as u32);
            vpb.set32(vpb::CURRENT_ARAM_ADDRESS, vpb.get32(vpb::CURRENT_ARAM_ADDRESS).wrapping_add(n as u32 * bytes));
            out += n;
            if vpb.get32(vpb::REMAINING_LENGTH) == 0 {
                vpb.set_flag(vpb::END_REACHED, true);
            }
        }
    }

    /// Decodes `blocks` AFC blocks at the voice's current address into `dst`.
    fn decode_afc(&self, mem: Mem, vpb: &mut Vpb, dst: &mut [i16], blocks: usize) {
        let bytes_per_block = vpb.w[vpb::SOURCE] as usize;
        let addr = vpb.get32(vpb::CURRENT_ARAM_ADDRESS);
        let len = blocks * bytes_per_block;
        vpb.set32(vpb::CURRENT_ARAM_ADDRESS, addr.wrapping_add(len as u32));
        let src = mem.bytes(self.aram_base.wrapping_add(addr), len as u32).unwrap_or(&[]);
        let (mut yn1, mut yn2) = (vpb.s(vpb::AFC_YN1), vpb.s(vpb::AFC_YN2));
        decode::decode_afc(src, blocks, bytes_per_block, &self.afc_coeffs, &mut yn1, &mut yn2, dst);
        vpb.set_s(vpb::AFC_YN1, yn1);
        vpb.set_s(vpb::AFC_YN2, yn2);
    }

    /// AFC samples, decoded a block at a time; samples decoded past what a frame needs wait in
    /// the block for the next frame. Loops restart from the loop block with the saved history.
    fn download_afc(&self, mem: Mem, dst: &mut [i16], vpb: &mut Vpb, count: u16) {
        if vpb.flag(vpb::RESET) {
            vpb.w[vpb::AFC_YN1] = 0;
            vpb.w[vpb::AFC_YN2] = 0;
            vpb.w[vpb::AFC_REMAINING_DECODED] = 0;
            vpb.set32(vpb::REMAINING_LENGTH, vpb.get32(vpb::LOOP_START_POSITION));
            vpb.set32(vpb::CURRENT_ARAM_ADDRESS, vpb.get32(vpb::BASE_ADDRESS));
        }
        if vpb.flag(vpb::DONE) {
            dst[..count as usize].fill(0);
            return;
        }
        if vpb.w[vpb::AFC_REMAINING_DECODED] > 0x10 {
            vpb.w[vpb::AFC_REMAINING_DECODED] = 0x10;
        }
        let mut d = 0usize;
        let mut requested = count as u32;
        loop {
            // Samples already decoded.
            let cached = vpb.w[vpb::AFC_REMAINING_DECODED] as u32;
            let n = cached.min(requested);
            let base = vpb::AFC_SAMPLES + 0x10 - cached as usize;
            for i in 0..n as usize {
                dst[d + i] = vpb.s(base + i);
            }
            d += n as usize;
            vpb.w[vpb::AFC_REMAINING_DECODED] = (cached - n) as u16;
            requested -= n;

            let remaining = vpb.get32(vpb::REMAINING_LENGTH);
            if requested == 0 {
                return;
            } else if requested <= remaining {
                let blocks = (requested + 0xF) >> 4;
                let decoded = blocks << 4;
                if decoded < remaining {
                    vpb.w[vpb::AFC_REMAINING_DECODED] = (decoded - requested) as u16;
                    vpb.set32(vpb::REMAINING_LENGTH, remaining - decoded);
                } else {
                    vpb.w[vpb::AFC_REMAINING_DECODED] = (remaining - requested) as u16;
                    vpb.set32(vpb::REMAINING_LENGTH, 0);
                }
                self.decode_afc(mem, vpb, &mut dst[d..], blocks as usize);
                let left_over = vpb.w[vpb::AFC_REMAINING_DECODED] as usize;
                if left_over != 0 {
                    let last = d + decoded as usize - 0x10;
                    for i in 0..0x10 {
                        vpb.set_s(vpb::AFC_SAMPLES + i, dst[last + i]);
                    }
                    let loop_start = vpb.get32(vpb::LOOP_START_POSITION);
                    if vpb.get32(vpb::REMAINING_LENGTH) == 0 && loop_start != 0 {
                        // Line the kept samples up with the loop: the samples past the end of
                        // the sound are dropped. Reads may run back into the words before the
                        // block, as the program's do.
                        let mut from = (vpb::AFC_SAMPLES + ((loop_start as usize + 0xF) & 0xF)) as isize;
                        for i in 0..left_over {
                            let value = if from >= 0 { vpb.w[from as usize] } else { 0 };
                            vpb.w[vpb::AFC_SAMPLES + 0x10 - i - 1] = value;
                            from -= 1;
                        }
                    }
                }
                return;
            } else {
                // More asked than left: play out the rest, then end or loop.
                if remaining != 0 {
                    requested -= remaining;
                    let blocks = ((remaining + 0xF) >> 4) as usize;
                    self.decode_afc(mem, vpb, &mut dst[d..], blocks);
                    d += remaining as usize;
                }
                if !vpb.flag(vpb::LOOPING) {
                    vpb.set_flag(vpb::DONE, true);
                    dst[d..d + requested as usize].fill(0);
                    return;
                }
                let loop_address = vpb.get32(vpb::LOOP_ADDRESS);
                // The source number is also the block size in bytes.
                let loop_offset = (loop_address >> 4).wrapping_mul(vpb.w[vpb::SOURCE] as u32);
                vpb.set32(vpb::CURRENT_ARAM_ADDRESS, vpb.get32(vpb::BASE_ADDRESS).wrapping_add(loop_offset));
                vpb.w[vpb::AFC_YN2] = vpb.w[vpb::LOOP_YN2];
                vpb.w[vpb::AFC_YN1] = vpb.w[vpb::LOOP_YN1];
                let mut block = [0i16; 0x10];
                self.decode_afc(mem, vpb, &mut block, 1);
                for (i, s) in block.into_iter().enumerate() {
                    vpb.set_s(vpb::AFC_SAMPLES + i, s);
                }
                let cached = 0x10 - (loop_address & 0xF);
                vpb.w[vpb::AFC_REMAINING_DECODED] = cached as u16;
                let remaining = vpb.get32(vpb::LOOP_START_POSITION).wrapping_sub(cached).wrapping_sub(loop_address);
                vpb.set32(vpb::REMAINING_LENGTH, remaining);
            }
        }
    }
}

/// Raw samples needed for one frame at the voice's ratio (both 4.12).
fn needed_raw_samples(vpb: &Vpb) -> u16 {
    let needed = (vpb.w[vpb::POSITION_FRACTION] as u32 + FRAME as u32 * vpb.w[vpb::RESAMPLING_RATIO] as u32) >> 12;
    needed.min(RAW_MAX as u32 - 0x10) as u16
}

/// 16-bit samples straight from main memory: `base + position`, switching to the loop address
/// once the loop point is passed, holding the last sample when the length runs out.
fn download_from_mram(mem: Mem, dst: &mut [i16], vpb: &mut Vpb, count: u16) {
    let read = |addr: u32, out: &mut [i16]| match mem.bytes(addr, out.len() as u32 * 2) {
        Some(src) => decode::pcm16(src, out),
        None => out.fill(0),
    };
    let count = count as usize;
    let position = vpb.w[vpb::CURRENT_POSITION];
    let addr = vpb.get32(vpb::BASE_ADDRESS).wrapping_add(position as u32 * 2);
    let remaining = vpb.get32(vpb::REMAINING_LENGTH) as usize;
    if count > remaining {
        let mut last = 0;
        if remaining != 0 {
            read(addr, &mut dst[..remaining]);
            last = dst[remaining - 1];
        }
        dst[remaining..count].fill(last);
        vpb.w[vpb::CURRENT_POSITION] = position.wrapping_add(remaining as u16);
        vpb.set32(vpb::REMAINING_LENGTH, 0);
        vpb.set_flag(vpb::DONE, true);
    } else {
        vpb.set32(vpb::REMAINING_LENGTH, (remaining - count) as u32);
        let before_loop = vpb.w[vpb::LOOP_START_POSITION].wrapping_sub(position);
        vpb.w[vpb::SAMPLES_BEFORE_LOOP] = before_loop;
        let before_loop = before_loop as usize;
        if count <= before_loop {
            read(addr, &mut dst[..count]);
            vpb.w[vpb::CURRENT_POSITION] = position.wrapping_add(count as u16);
        } else {
            read(addr, &mut dst[..before_loop]);
            let loop_address = vpb.get32(vpb::LOOP_ADDRESS);
            vpb.set32(vpb::BASE_ADDRESS, loop_address);
            let after = count - before_loop;
            vpb.w[vpb::CURRENT_POSITION] = after as u16;
            read(loop_address, &mut dst[before_loop..count]);
        }
    }
}

/// One-pole low-pass: `y = y1 + (x - x1) * coeff >> 7`.
fn low_pass(buf: &mut Buffer, vpb: &mut Vpb) {
    let reset = vpb.flag(vpb::RESET);
    let mut yn1 = if reset { 0 } else { vpb.s(vpb::LOW_PASS_YN1) as i64 };
    let mut xn1 = if reset { 0 } else { vpb.s(vpb::LOW_PASS_XN1) as i64 };
    let coeff = vpb.w[vpb::LOW_PASS_COEFF] as i64;
    for s in buf.iter_mut() {
        let xn0 = *s as i64;
        let y = sat16((((xn0 - xn1) * coeff) >> 7) + yn1);
        *s = y;
        yn1 = y as i64;
        xn1 = xn0;
    }
    vpb.set_s(vpb::LOW_PASS_YN1, yn1 as i16);
    vpb.set_s(vpb::LOW_PASS_XN1, xn1 as i16);
}

/// The biquad as the program runs it: feedback and feed-forward from history only.
fn biquad_filter(buf: &mut Buffer, vpb: &mut Vpb) {
    let (bn1, bn2) = (vpb.s(vpb::BIQUAD_BN1) as i64, vpb.s(vpb::BIQUAD_BN2) as i64);
    let (an1, an2) = (vpb.s(vpb::BIQUAD_AN1) as i64, vpb.s(vpb::BIQUAD_AN2) as i64);
    let (mut xn1, mut xn2) = (vpb.s(vpb::BIQUAD_XN1) as i64, vpb.s(vpb::BIQUAD_XN2) as i64);
    let (mut yn1, mut yn2) = (vpb.s(vpb::BIQUAD_YN1) as i64, vpb.s(vpb::BIQUAD_YN2) as i64);
    for s in buf.iter_mut() {
        let xn0 = *s as i64;
        let y = sat16((bn1 * xn1 + bn2 * xn2 + an1 * yn1 + an2 * yn2) >> 15);
        *s = y;
        xn2 = xn1;
        xn1 = xn0;
        yn2 = yn1;
        yn1 = y as i64;
    }
    vpb.set_s(vpb::BIQUAD_XN1, xn1 as i16);
    vpb.set_s(vpb::BIQUAD_XN2, xn2 as i16);
    vpb.set_s(vpb::BIQUAD_YN1, yn1 as i16);
    vpb.set_s(vpb::BIQUAD_YN2, yn2 as i16);
}

#[cfg(test)]
mod tests;
